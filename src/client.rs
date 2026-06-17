//! The thin client: talks to the daemon over the Unix socket, and auto-starts
//! the daemon on first use if it isn't already running.
//!
//! Transport is HTTP/JSON via hyper over a Unix domain socket (`hyperlocal`).
//! Liveness is "can we GET /health", never a PID file — a stale PID never
//! fools us into thinking a dead daemon is alive.

use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use bytes::Bytes;
use futures_util::stream::Stream;
use futures_util::StreamExt;
use http_body_util::{BodyExt, BodyStream, Full};
use hyper::{Method, Request, StatusCode};
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use hyperlocal::{UnixConnector, Uri as UnixUri};
use serde::de::DeserializeOwned;
use serde::Serialize;
use tracing::debug;

use crate::paths::Paths;
use crate::protocol::{routes, ApiError, GlobalStats, Health};

type Body = Full<Bytes>;

/// A connected (or connectable) handle to the daemon socket.
pub struct DaemonClient {
    http: Client<UnixConnector, Body>,
    socket: std::path::PathBuf,
}

impl DaemonClient {
    /// Build a client bound to `paths`' socket. Does not connect yet.
    pub fn new(paths: &Paths) -> Self {
        let http = Client::builder(TokioExecutor::new()).build(UnixConnector);
        Self {
            http,
            socket: paths.socket(),
        }
    }

    /// Return a client to a *running* daemon, auto-starting one if needed.
    ///
    /// Tries `/health`; on failure, re-execs `seeder __daemon` detached and
    /// polls the socket until it answers (or a deadline elapses).
    pub async fn ensure_running(paths: &Paths) -> Result<Self> {
        let client = Self::new(paths);
        if client.is_alive().await {
            return Ok(client);
        }

        debug!("daemon not responding; auto-starting");
        spawn_detached(paths).context("auto-starting daemon")?;

        let deadline = Instant::now() + Duration::from_secs(8);
        let mut backoff = Duration::from_millis(50);
        loop {
            if client.is_alive().await {
                return Ok(client);
            }
            if Instant::now() >= deadline {
                bail!(
                    "daemon did not become ready within 8s; check {}",
                    paths.log_file().display()
                );
            }
            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(Duration::from_millis(400));
        }
    }

    /// Connect only if a daemon is already running; `None` otherwise. Used by
    /// commands (like `config`) that must not force-start the daemon.
    pub async fn connect_existing(paths: &Paths) -> Option<Self> {
        let client = Self::new(paths);
        client.is_alive().await.then_some(client)
    }

    /// Quick liveness probe with a short timeout.
    async fn is_alive(&self) -> bool {
        matches!(
            tokio::time::timeout(Duration::from_millis(750), self.health()).await,
            Ok(Ok(_))
        )
    }

    pub async fn health(&self) -> Result<Health> {
        self.request_json(Method::GET, routes::HEALTH, None::<&()>)
            .await
    }

    /// Ask the daemon to shut down.
    pub async fn shutdown(&self) -> Result<()> {
        let _: serde_json::Value = self
            .request_json(Method::POST, routes::SHUTDOWN, None::<&()>)
            .await?;
        Ok(())
    }

    pub async fn get_config(&self) -> Result<crate::config::Config> {
        self.request_json(Method::GET, routes::CONFIG, None::<&()>)
            .await
    }

    pub async fn set_config(&self, key: &str, value: &str) -> Result<crate::config::Config> {
        let body = crate::protocol::ConfigSetRequest {
            key: key.into(),
            value: value.into(),
        };
        self.request_json(Method::PATCH, routes::CONFIG, Some(&body))
            .await
    }

    pub async fn list_torrents(&self) -> Result<crate::protocol::TorrentList> {
        self.request_json(Method::GET, routes::TORRENTS, None::<&()>)
            .await
    }

    pub async fn add(
        &self,
        req: &crate::protocol::AddRequest,
    ) -> Result<crate::protocol::AddResponse> {
        self.request_json(Method::POST, routes::TORRENTS, Some(req))
            .await
    }

    pub async fn share(
        &self,
        req: &crate::protocol::ShareRequest,
    ) -> Result<crate::protocol::AddResponse> {
        self.request_json(Method::POST, "/share", Some(req)).await
    }

    pub async fn info(&self, id: &str) -> Result<crate::protocol::TorrentInfo> {
        self.request_json(Method::GET, &format!("/torrents/{id}"), None::<&()>)
            .await
    }

    pub async fn pause(&self, id: &str) -> Result<()> {
        let _: serde_json::Value = self
            .request_json(Method::POST, &format!("/torrents/{id}/pause"), None::<&()>)
            .await?;
        Ok(())
    }

    pub async fn resume(&self, id: &str) -> Result<()> {
        let _: serde_json::Value = self
            .request_json(Method::POST, &format!("/torrents/{id}/resume"), None::<&()>)
            .await?;
        Ok(())
    }

    pub async fn remove(&self, id: &str, with_data: bool) -> Result<()> {
        let path = format!("/torrents/{id}?with_data={with_data}");
        let _: serde_json::Value = self
            .request_json(Method::DELETE, &path, None::<&()>)
            .await?;
        Ok(())
    }

    pub async fn set_files(&self, id: &str, changes: Vec<(usize, bool)>) -> Result<()> {
        let body = crate::protocol::FileSelectRequest { changes };
        let _: serde_json::Value = self
            .request_json(Method::POST, &format!("/torrents/{id}/files"), Some(&body))
            .await?;
        Ok(())
    }

    pub async fn magnet(&self, id: &str) -> Result<String> {
        let v: serde_json::Value = self
            .request_json(Method::GET, &format!("/torrents/{id}/magnet"), None::<&()>)
            .await?;
        v.get("magnet")
            .and_then(|m| m.as_str())
            .map(|s| s.to_string())
            .ok_or_else(|| anyhow!("daemon did not return a magnet"))
    }

    pub async fn stats(&self) -> Result<GlobalStats> {
        self.request_json(Method::GET, routes::STATS, None::<&()>)
            .await
    }

    pub async fn relay_start(&self) -> Result<crate::protocol::RelayStatus> {
        self.request_json(Method::POST, "/relay/start", None::<&()>)
            .await
    }

    pub async fn relay_stop(&self) -> Result<crate::protocol::RelayStatus> {
        self.request_json(Method::POST, "/relay/stop", None::<&()>)
            .await
    }

    pub async fn relay_status(&self) -> Result<crate::protocol::RelayStatus> {
        self.request_json(Method::GET, "/relay/status", None::<&()>)
            .await
    }

    pub async fn torrent_stats(&self, id: &str) -> Result<crate::protocol::TorrentTotals> {
        self.request_json(Method::GET, &format!("/torrents/{id}/stats"), None::<&()>)
            .await
    }

    /// Subscribe to the daemon's SSE stats stream, yielding one [`GlobalStats`]
    /// per tick. The stream ends when the connection closes (daemon shutdown).
    pub async fn events(&self) -> Result<impl Stream<Item = Result<GlobalStats>>> {
        let uri = self.uri(routes::EVENTS);
        let req = Request::builder()
            .method(Method::GET)
            .uri(uri)
            .header("accept", "text/event-stream")
            .body(Full::new(Bytes::new()))?;
        let resp = self
            .http
            .request(req)
            .await
            .context("connecting to /events")?;
        if !resp.status().is_success() {
            bail!("/events returned {}", resp.status());
        }

        // Parse the SSE byte stream incrementally: buffer bytes, split on the
        // blank-line event terminator, decode each `data:` payload as JSON.
        let body = BodyStream::new(resp.into_body());
        let state = (body, String::new());
        let stream = futures_util::stream::unfold(state, |(mut body, mut buf)| async move {
            loop {
                if let Some(idx) = buf.find("\n\n") {
                    let raw: String = buf.drain(..idx + 2).collect();
                    if let Some(stats) = parse_sse_event(&raw) {
                        return Some((Ok(stats), (body, buf)));
                    }
                    continue; // comment / keep-alive — keep scanning
                }
                match body.next().await {
                    Some(Ok(frame)) => {
                        if let Ok(data) = frame.into_data() {
                            buf.push_str(&String::from_utf8_lossy(&data));
                        }
                    }
                    Some(Err(_)) | None => return None,
                }
            }
        });
        Ok(stream)
    }

    /// Build a `http://.../path` URI routed at our socket.
    fn uri(&self, path: &str) -> hyper::Uri {
        UnixUri::new(&self.socket, path).into()
    }

    /// Issue a request and decode a JSON response, mapping non-2xx into a
    /// readable error using the daemon's [`ApiError`] body when present.
    async fn request_json<B, T>(&self, method: Method, path: &str, body: Option<&B>) -> Result<T>
    where
        B: Serialize,
        T: DeserializeOwned,
    {
        let payload = match body {
            Some(b) => Bytes::from(serde_json::to_vec(b).context("encoding request body")?),
            None => Bytes::new(),
        };
        let req = Request::builder()
            .method(method)
            .uri(self.uri(path))
            .header("content-type", "application/json")
            .body(Full::new(payload))?;

        let resp = self
            .http
            .request(req)
            .await
            .with_context(|| format!("requesting {path} over {}", self.socket.display()))?;
        let status = resp.status();
        let bytes = resp
            .into_body()
            .collect()
            .await
            .context("reading response")?
            .to_bytes();

        if status.is_success() {
            serde_json::from_slice(&bytes).with_context(|| format!("decoding {path} response"))
        } else {
            // Prefer the structured error message if the daemon sent one.
            let msg = serde_json::from_slice::<ApiError>(&bytes)
                .map(|e| e.message)
                .unwrap_or_else(|_| String::from_utf8_lossy(&bytes).into_owned());
            Err(anyhow!("daemon returned {}: {}", status, msg.trim()))
                .with_context(|| status_hint(status))
        }
    }
}

/// Extract the `data:` payload of one SSE event block and JSON-decode it.
fn parse_sse_event(raw: &str) -> Option<GlobalStats> {
    let mut data = String::new();
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(rest.strip_prefix(' ').unwrap_or(rest));
        }
    }
    if data.is_empty() {
        return None;
    }
    serde_json::from_str(&data).ok()
}

fn status_hint(status: StatusCode) -> String {
    match status {
        StatusCode::NOT_IMPLEMENTED => "this command is not available yet".into(),
        _ => format!("request failed ({status})"),
    }
}

/// Re-exec our own binary as a detached `seeder __daemon` in a new session, so
/// it outlives the spawning shell. stdio is redirected to the logfile.
fn spawn_detached(paths: &Paths) -> Result<()> {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    paths.ensure_dirs()?;
    let exe = std::env::current_exe().context("locating own executable")?;
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(paths.log_file())
        .with_context(|| format!("opening log {}", paths.log_file().display()))?;
    let log_err = log.try_clone()?;

    let mut cmd = Command::new(exe);
    cmd.arg("__daemon")
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(log_err);

    // SAFETY: `setsid` is async-signal-safe; we touch no other shared state in
    // the forked child before exec.
    unsafe {
        cmd.pre_exec(|| {
            rustix::process::setsid()
                .map(|_| ())
                .map_err(|e| std::io::Error::from_raw_os_error(e.raw_os_error()))
        });
    }
    cmd.spawn().context("spawning detached daemon")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_sse_event_decodes_data() {
        let raw = "data: {\"down_bps\":10,\"up_bps\":5,\"num_torrents\":2,\"num_active\":1,\
                   \"all_time_downloaded\":0,\"all_time_uploaded\":0,\"dht_nodes\":null}\n";
        let stats = parse_sse_event(raw).unwrap();
        assert_eq!(stats.down_bps, 10);
        assert_eq!(stats.num_torrents, 2);
    }

    #[test]
    fn parse_sse_event_ignores_comments() {
        assert!(parse_sse_event(": keep-alive\n").is_none());
    }
}
