//! HTTP routes the daemon serves over the Unix socket.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::stream::Stream;
use serde::Deserialize;

use crate::protocol::{
    routes, AddRequest, AddResponse, ApiError, ConfigSetRequest, GlobalStats, Health, RelayStatus,
    ShareRequest, TorrentInfo, TorrentList,
};

use super::state::AppState;

/// Build the router with all routes wired to shared state.
pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route(routes::HEALTH, get(health))
        .route(routes::SHUTDOWN, post(shutdown))
        .route(routes::CONFIG, get(get_config).patch(set_config))
        .route(routes::TORRENTS, get(list_torrents).post(add_torrent))
        .route("/torrents/{id}", get(info).delete(remove))
        .route("/torrents/{id}/pause", post(pause))
        .route("/torrents/{id}/resume", post(resume))
        .route("/torrents/{id}/magnet", get(magnet))
        .route("/torrents/{id}/stats", get(torrent_stats))
        .route("/torrents/{id}/files", post(set_files))
        .route("/share", post(share))
        .route("/relay/start", post(relay_start))
        .route("/relay/stop", post(relay_stop))
        .route("/relay/status", get(relay_status_route))
        .route(routes::STATS, get(stats))
        .route(routes::EVENTS, get(events))
        .with_state(state)
}

/// Handler error: an HTTP status plus a message, serialized as [`ApiError`].
struct AppError {
    status: StatusCode,
    message: String,
}

impl From<anyhow::Error> for AppError {
    fn from(e: anyhow::Error) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: format!("{e:#}"),
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        (self.status, Json(ApiError::new(self.message))).into_response()
    }
}

type ApiResult<T> = Result<T, AppError>;

async fn health(State(s): State<Arc<AppState>>) -> Json<Health> {
    let cfg = s.config().await;
    Json(Health {
        version: env!("CARGO_PKG_VERSION").to_string(),
        pid: std::process::id(),
        uptime_secs: s.uptime_secs(),
        relay_enabled: cfg.relay.enabled,
        num_torrents: s.engine.list().len(),
        nat: s.nat().await,
    })
}

async fn shutdown(State(s): State<Arc<AppState>>) -> Json<serde_json::Value> {
    s.request_shutdown();
    Json(serde_json::json!({ "ok": true }))
}

async fn get_config(State(s): State<Arc<AppState>>) -> Json<crate::config::Config> {
    Json(s.config().await)
}

async fn set_config(
    State(s): State<Arc<AppState>>,
    Json(req): Json<ConfigSetRequest>,
) -> ApiResult<Json<crate::config::Config>> {
    // The daemon is the sole config writer: apply + persist atomically.
    let cfg = s
        .update_config(|c| c.set_field(&req.key, &req.value))
        .await?;
    Ok(Json(cfg))
}

async fn list_torrents(State(s): State<Arc<AppState>>) -> Json<TorrentList> {
    Json(TorrentList {
        torrents: s.engine.list(),
    })
}

async fn add_torrent(
    State(s): State<Arc<AppState>>,
    Json(req): Json<AddRequest>,
) -> ApiResult<Json<AddResponse>> {
    let cfg = s.config().await;
    let allow_active = cfg.relay.enabled && !cfg.relay.allow.is_empty();
    let permitted = |hash: &str| cfg.relay.allow.iter().any(|a| a.eq_ignore_ascii_case(hash));

    // Relay allow-list: reject a disallowed magnet *before* adding it, using the
    // info-hash parsed from the magnet (no network needed).
    if allow_active {
        if let Some(hash) = crate::engine::Engine::source_infohash(&req.source) {
            if !permitted(&hash) {
                return Err(AppError {
                    status: StatusCode::FORBIDDEN,
                    message: format!("info-hash {hash} is not in the relay allow list"),
                });
            }
        }
    }

    let resp = s.engine.add(req).await?;

    // Fallback for sources whose hash wasn't known up front (URL/.torrent):
    // check after adding and forget if not permitted.
    if allow_active && !resp.info_hash.is_empty() && !permitted(&resp.info_hash) {
        let _ = s.engine.remove(&resp.id.to_string(), false).await;
        return Err(AppError {
            status: StatusCode::FORBIDDEN,
            message: format!(
                "info-hash {} is not in the relay allow list",
                resp.info_hash
            ),
        });
    }
    Ok(Json(resp))
}

async fn relay_start(State(s): State<Arc<AppState>>) -> ApiResult<Json<RelayStatus>> {
    // Enabling the relay role: advertise on the public host, drop UPnP (the
    // cloud firewall is the gate), and keep the daemon up (no idle shutdown).
    s.update_config(|c| {
        c.relay.enabled = true;
        c.nat.upnp = false;
        c.idle_shutdown = "off".into();
        Ok(())
    })
    .await?;
    Ok(Json(relay_status(&s).await))
}

async fn relay_stop(State(s): State<Arc<AppState>>) -> ApiResult<Json<RelayStatus>> {
    s.update_config(|c| {
        c.relay.enabled = false;
        c.nat.upnp = true;
        Ok(())
    })
    .await?;
    // Clear any egress-cap halt and restore uploads.
    s.relay_egress_capped
        .store(false, std::sync::atomic::Ordering::Relaxed);
    s.engine.set_upload_limit(None);
    Ok(Json(relay_status(&s).await))
}

async fn relay_status_route(State(s): State<Arc<AppState>>) -> Json<RelayStatus> {
    Json(relay_status(&s).await)
}

async fn relay_status(s: &Arc<AppState>) -> RelayStatus {
    let cfg = s.config().await;
    let egress_used = s.stats.global_totals().map(|t| t.uploaded).unwrap_or(0);
    RelayStatus {
        enabled: cfg.relay.enabled,
        announce_ip: cfg.relay.announce_ip.clone(),
        bind: cfg.relay.bind.clone(),
        egress_used,
        egress_cap: crate::util::parse_size_bytes(&cfg.relay.egress_cap),
        egress_capped: s
            .relay_egress_capped
            .load(std::sync::atomic::Ordering::Relaxed),
        num_torrents: s.engine.list().len(),
        allow: cfg.relay.allow.clone(),
    }
}

async fn share(
    State(s): State<Arc<AppState>>,
    Json(req): Json<ShareRequest>,
) -> ApiResult<Json<AddResponse>> {
    Ok(Json(s.engine.share(req).await?))
}

async fn info(
    State(s): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<Json<TorrentInfo>> {
    Ok(Json(s.engine.info(&id)?))
}

#[derive(Debug, Deserialize)]
struct RemoveQuery {
    #[serde(default)]
    with_data: bool,
}

async fn remove(
    State(s): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(q): Query<RemoveQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    s.engine.remove(&id, q.with_data).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn pause(
    State(s): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    s.engine.pause(&id).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn resume(
    State(s): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    s.engine.resume(&id).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn magnet(
    State(s): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let magnet = s.engine.magnet(&id)?;
    Ok(Json(serde_json::json!({ "magnet": magnet })))
}

async fn set_files(
    State(s): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<crate::protocol::FileSelectRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    s.engine.set_files(&id, &req.changes).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn stats(State(s): State<Arc<AppState>>) -> Json<GlobalStats> {
    Json(global_stats(&s).await)
}

async fn torrent_stats(
    State(s): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<Json<crate::protocol::TorrentTotals>> {
    // Resolve the id to a durable info-hash, then read lifetime totals.
    let info_hash = s.engine.info(&id)?.summary.info_hash;
    let totals = s
        .stats
        .torrent_totals(&info_hash)
        .map_err(AppError::from)?
        .unwrap_or_default();
    Ok(Json(crate::protocol::TorrentTotals {
        info_hash,
        downloaded: totals.downloaded,
        uploaded: totals.uploaded,
    }))
}

/// SSE stream pushing a [`GlobalStats`] snapshot every `stats.sample_interval`,
/// terminating cleanly when the daemon begins shutting down.
async fn events(
    State(s): State<Arc<AppState>>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let interval_dur = sample_interval(&s).await;

    let stream = futures_util::stream::unfold(s, move |s| async move {
        let mut ticker = tokio::time::interval(interval_dur);
        // The first tick fires immediately; skip it so we wait one interval.
        ticker.tick().await;
        tokio::select! {
            _ = s.shutdown.cancelled() => None,
            _ = ticker.tick() => {
                let snap = global_stats(&s).await;
                let ev = Event::default()
                    .json_data(snap)
                    .unwrap_or_else(|_| Event::default().comment("stats encode error"));
                Some((Ok(ev), s))
            }
        }
    });

    Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}

/// Engine snapshot overlaid with all-time durable totals from the stats store.
async fn global_stats(s: &Arc<AppState>) -> GlobalStats {
    let mut snap = s.engine.global_stats();
    if let Ok(totals) = s.stats.global_totals() {
        snap.all_time_downloaded = totals.downloaded;
        snap.all_time_uploaded = totals.uploaded;
    }
    snap
}

/// Resolve the configured sample interval, falling back to 10s on a bad value.
async fn sample_interval(s: &Arc<AppState>) -> Duration {
    let raw = s.config().await.stats.sample_interval;
    humantime::parse_duration(&raw).unwrap_or_else(|_| Duration::from_secs(10))
}
