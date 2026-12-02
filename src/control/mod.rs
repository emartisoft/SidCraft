// SPDX-License-Identifier: GPL-3.0-only

//! Remote control HTTP + WebSocket server (default port 8580).
//!
//! - `GET /` serves the embedded `control.html` web interface.
//! - `GET /ws` requires `?token=...`, pushes `PlayerState` updates from
//!   `tokio::sync::watch`, and accepts `PlayerCommand` JSON (rate-limited to
//!   20 commands/sec per client).
//! - `GET /status` returns a lightweight JSON status summary for curl/monitoring.

use crate::audio::mixer::{STREAM_CHANNELS, STREAM_SAMPLE_RATE};
use crate::config::ServerConfig;
use crate::player::{PlayerCommand, PlayerHandle, PlayerState};
use axum::extract::ws::{Message, WebSocket};
use axum::extract::{ConnectInfo, Query, State, WebSocketUpgrade};
use axum::http::header::AUTHORIZATION;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Json, Response};
use axum::routing::get;
use axum::Router;
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;
use tokio::net::TcpListener;

const CONTROL_HTML: &str = include_str!("control.html");

/// Token bucket rate limit: max 20 commands per second per WebSocket client.
const MAX_TOKENS: f64 = 20.0;
const REFILL_PER_SEC: f64 = 20.0;

#[derive(Clone)]
struct ControlState {
    player: PlayerHandle,
    config: Arc<ServerConfig>,
}

#[derive(Debug, Deserialize)]
struct WsTokenQuery {
    token: Option<String>,
}

#[derive(Debug, Serialize)]
struct StatusResponse {
    sample_rate: u32,
    channels: u16,
    format: &'static str,
    listeners: usize,
    uptime_secs: u64,
    now_playing: String,
    voice_active: bool,
}

/// Simple token bucket for per-client WebSocket command rate limiting.
struct TokenBucket {
    tokens: f64,
    last_refill: Instant,
}

impl TokenBucket {
    fn new() -> Self {
        Self {
            tokens: MAX_TOKENS,
            last_refill: Instant::now(),
        }
    }

    fn try_consume(&mut self) -> bool {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_refill).as_secs_f64();
        self.last_refill = now;
        self.tokens = (self.tokens + elapsed * REFILL_PER_SEC).min(MAX_TOKENS);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

/// Binds the control TCP listener so port-in-use errors fail fast with a clear message.
pub async fn bind_control_listener(config: &ServerConfig) -> Result<TcpListener, String> {
    TcpListener::bind(config.control_addr).await.map_err(|e| {
        format!(
            "Failed to bind control server on {} (port {}): {e}",
            config.control_addr,
            config.control_addr.port()
        )
    })
}

/// Serves the control HTTP + WebSocket server on the already-bound `TcpListener`.
pub async fn serve_control(
    listener: TcpListener,
    player: PlayerHandle,
    config: Arc<ServerConfig>,
) -> Result<(), String> {
    let state = ControlState { player, config };
    let app = Router::new()
        .route("/", get(index_handler))
        .route("/ws", get(ws_handler))
        .route("/status", get(status_handler))
        .with_state(state);

    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await
    .map_err(|e| format!("Control server error: {e}"))
}

async fn index_handler(
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    State(state): State<ControlState>,
) -> Response {
    if !state.config.is_ip_allowed(peer.ip()) {
        tracing::warn!(%peer, "Rejected control UI access: IP not in allowlist");
        return StatusCode::FORBIDDEN.into_response();
    }
    Html(CONTROL_HTML).into_response()
}

async fn status_handler(
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    State(state): State<ControlState>,
) -> Response {
    if !state.config.is_ip_allowed(peer.ip()) {
        return StatusCode::FORBIDDEN.into_response();
    }

    let snapshot = state.player.state_rx.borrow().clone();
    let payload = StatusResponse {
        sample_rate: STREAM_SAMPLE_RATE,
        channels: STREAM_CHANNELS,
        format: "s16le",
        listeners: state.player.listeners.load(Ordering::Relaxed),
        uptime_secs: state.player.uptime_secs(),
        now_playing: snapshot.track_title,
        voice_active: state.player.voice_active.load(Ordering::Relaxed),
    };
    Json(payload).into_response()
}

async fn ws_handler(
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Query(query): Query<WsTokenQuery>,
    headers: HeaderMap,
    State(state): State<ControlState>,
    ws: WebSocketUpgrade,
) -> Response {
    if !state.config.is_ip_allowed(peer.ip()) {
        tracing::warn!(%peer, "Rejected WebSocket connection: IP not in allowlist");
        return StatusCode::FORBIDDEN.into_response();
    }

    let provided = query.token.as_deref().or_else(|| {
        headers
            .get(AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.strip_prefix("Bearer ").or_else(|| s.strip_prefix("bearer ")))
            .map(str::trim)
    });

    if !state.config.verify_token(provided) {
        tracing::warn!(%peer, "Rejected unauthorized WebSocket connection (missing or invalid token)");
        return StatusCode::UNAUTHORIZED.into_response();
    }

    ws.on_upgrade(move |socket| handle_ws_connection(socket, peer, state.player))
}

async fn handle_ws_connection(mut socket: WebSocket, peer: SocketAddr, player: PlayerHandle) {
    tracing::info!(%peer, "Control WebSocket connected");
    let mut state_rx = player.state_rx.clone();
    let mut bucket = TokenBucket::new();

    // Send initial state immediately on connect.
    let initial = state_rx.borrow_and_update().clone();
    if !send_state_json(&mut socket, &initial, peer).await {
        return;
    }

    loop {
        tokio::select! {
            changed = state_rx.changed() => {
                match changed {
                    Ok(()) => {
                        let next = state_rx.borrow_and_update().clone();
                        if !send_state_json(&mut socket, &next, peer).await {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        if !bucket.try_consume() {
                            tracing::warn!(%peer, "Rate limit exceeded (>20 cmds/s); dropping command");
                            continue;
                        }
                        match serde_json::from_str::<PlayerCommand>(&text) {
                            Ok(cmd) => {
                                if let Err(e) = player.cmd_tx.send(cmd).await {
                                    tracing::error!(%peer, "Failed to forward PlayerCommand: {e}");
                                    break;
                                }
                            }
                            Err(e) => {
                                // Invalid JSON is logged without closing the connection.
                                tracing::warn!(%peer, error = %e, payload = %text, "Ignoring invalid WebSocket command JSON");
                            }
                        }
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        if socket.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => {
                        break;
                    }
                    Some(Ok(_)) => {}
                    Some(Err(e)) => {
                        tracing::debug!(%peer, error = %e, "WebSocket receive error");
                        break;
                    }
                }
            }
        }
    }

    tracing::info!(%peer, "Control WebSocket disconnected");
}

async fn send_state_json(socket: &mut WebSocket, state: &PlayerState, peer: SocketAddr) -> bool {
    match serde_json::to_string(state) {
        Ok(json) => socket.send(Message::Text(json.into())).await.is_ok(),
        Err(e) => {
            tracing::error!(%peer, error = %e, "Failed to serialize PlayerState");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_bucket_limits_to_20_per_second() {
        let mut bucket = TokenBucket::new();
        for _ in 0..20 {
            assert!(bucket.try_consume());
        }
        assert!(!bucket.try_consume());
    }
}
