//! HTTP routes the daemon serves over the Unix socket.
//!
//! In M1 the engine does not exist yet, so torrent-mutating routes return
//! `501 Not Implemented` with a structured body, while health, shutdown,
//! config, the (empty) torrent list, stats, and the SSE event stream are fully
//! functional. M2 fills in the torrent routes against the librqbit session
//! without changing this surface.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::stream::Stream;

use crate::protocol::{routes, ApiError, ConfigSetRequest, GlobalStats, Health, TorrentList};

use super::state::AppState;

/// Build the router with all routes wired to shared state.
pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route(routes::HEALTH, get(health))
        .route(routes::SHUTDOWN, post(shutdown))
        .route(routes::CONFIG, get(get_config).patch(set_config))
        .route(routes::TORRENTS, get(list_torrents).post(add_torrent))
        .route(routes::STATS, get(stats))
        .route(routes::EVENTS, get(events))
        .route("/share", post(share))
        .with_state(state)
}

/// Handler error: an HTTP status plus a message, serialized as [`ApiError`].
struct AppError {
    status: StatusCode,
    message: String,
}

impl AppError {
    fn unimplemented(what: &str) -> Self {
        Self {
            status: StatusCode::NOT_IMPLEMENTED,
            message: format!("{what} is not implemented yet (lands in a later milestone)"),
        }
    }
}

impl From<anyhow::Error> for AppError {
    fn from(e: anyhow::Error) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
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

async fn health(State(s): State<Arc<AppState>>) -> ApiResult<Json<Health>> {
    let cfg = s.config().await;
    Ok(Json(Health {
        version: env!("CARGO_PKG_VERSION").to_string(),
        pid: std::process::id(),
        uptime_secs: s.uptime_secs(),
        relay_enabled: cfg.relay.enabled,
        num_torrents: 0, // M2: real count from the session
    }))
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

async fn list_torrents(State(_s): State<Arc<AppState>>) -> Json<TorrentList> {
    // M2: enumerate the session. For now the daemon manages no torrents.
    Json(TorrentList::default())
}

async fn add_torrent() -> ApiResult<Response> {
    Err(AppError::unimplemented("add"))
}

async fn share() -> ApiResult<Response> {
    Err(AppError::unimplemented("share"))
}

async fn stats(State(s): State<Arc<AppState>>) -> Json<GlobalStats> {
    Json(global_stats(&s).await)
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

/// Compute the global stats snapshot. M1 returns zeros (no engine); M2 reads
/// the session + the durable stats store.
async fn global_stats(_s: &Arc<AppState>) -> GlobalStats {
    GlobalStats::default()
}

/// Resolve the configured sample interval, falling back to 10s on a bad value.
async fn sample_interval(s: &Arc<AppState>) -> Duration {
    let raw = s.config().await.stats.sample_interval;
    humantime::parse_duration(&raw).unwrap_or_else(|_| Duration::from_secs(10))
}
