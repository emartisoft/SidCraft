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
use crate::theme::AccentColor;
use axum::extract::ws::{Message, WebSocket};
use axum::extract::{ConnectInfo, Query, State, WebSocketUpgrade};
use axum::http::header::AUTHORIZATION;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Json, Response};
use axum::routing::get;
use axum::Router;
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Instant;
use tokio::net::TcpListener;

const CONTROL_HTML: &str = include_str!("control.html");

/// Shared theme flag for the remote control web UI.
/// The main window updates it whenever the resolved theme changes, so the
/// control page follows the theme set in Settings.
#[derive(Clone)]
pub struct ThemeSignal(Arc<AtomicBool>, Arc<AtomicU8>);

impl ThemeSignal {
    pub fn new() -> Self {
        Self(Arc::new(AtomicBool::new(false)), Arc::new(AtomicU8::new(0)))
    }

    /// Set the dark flag.
    pub fn set(&self, dark: bool) {
        self.0.store(dark, Ordering::Relaxed);
    }

    /// Read the dark flag.
    pub fn is_dark(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    /// Set the accent hue, so the control page follows the Settings accent.
    pub fn set_accent(&self, accent: AccentColor) {
        let index = AccentColor::ALL
            .iter()
            .position(|a| *a == accent)
            .unwrap_or(0);
        self.1.store(index as u8, Ordering::Relaxed);
    }

    /// The currently published accent.
    pub fn accent(&self) -> AccentColor {
        let index = self.1.load(Ordering::Relaxed) as usize;
        AccentColor::ALL.get(index).copied().unwrap_or_default()
    }
}

/// Token bucket rate limit: max 20 commands per second per WebSocket client.
const MAX_TOKENS: f64 = 20.0;
const REFILL_PER_SEC: f64 = 20.0;

#[derive(Clone)]
struct ControlState {
    player: PlayerHandle,
    config: Arc<ServerConfig>,
    theme: ThemeSignal,
    shutdown: tokio::sync::watch::Receiver<bool>,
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
    theme: ThemeSignal,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) -> Result<(), String> {
    let state = ControlState {
        player,
        config,
        theme,
        shutdown: shutdown.clone(),
    };
    let app = Router::new()
        .route("/", get(index_handler))
        .route("/ws", get(ws_handler))
        .route("/status", get(status_handler))
        .with_state(state);

    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        let _ = shutdown.wait_for(|&stopped| stopped).await;
    })
    .await
    .map_err(|e| format!("Control server error: {e}"))
}

async fn index_handler(
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    State(state): State<ControlState>,
) -> Response {
    if !state.config.is_ip_allowed(peer.ip()) {
        // tracing::warn!(%peer, "Rejected control UI access: IP not in allowlist");
        return StatusCode::FORBIDDEN.into_response();
    }
    // Inject the current theme and accent into the embedded page so it
    // matches the main window's theme setting.
    let theme = if state.theme.is_dark() {
        "dark"
    } else {
        "light"
    };
    let accent = state.theme.accent().config_key();
    let html = CONTROL_HTML
        .replace("__SIDECRAFT_THEME__", theme)
        .replace("__SIDECRAFT_ACCENT__", accent);
    Html(html).into_response()
}

async fn status_handler(
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    State(state): State<ControlState>,
) -> Response {
    if !state.config.is_ip_allowed(peer.ip()) {
        return StatusCode::FORBIDDEN.into_response();
    }

    let now_playing = state.player.state_rx.borrow().track_title.clone();
    let payload = StatusResponse {
        sample_rate: STREAM_SAMPLE_RATE,
        channels: STREAM_CHANNELS,
        format: "s16le",
        listeners: state.player.listeners.load(Ordering::Relaxed),
        uptime_secs: state.player.uptime_secs(),
        now_playing,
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
        // tracing::warn!(%peer, "Rejected WebSocket connection: IP not in allowlist");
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
        // tracing::warn!(%peer, "Rejected unauthorized WebSocket connection (missing or invalid token)");
        return StatusCode::UNAUTHORIZED.into_response();
    }

    let shutdown = state.shutdown.clone();
    ws.on_upgrade(move |socket| {
        handle_ws_connection(socket, peer, state.player, state.theme, shutdown)
    })
}

async fn handle_ws_connection(
    mut socket: WebSocket,
    _peer: SocketAddr,
    player: PlayerHandle,
    theme: ThemeSignal,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) {
    struct WsClientGuard(PlayerHandle);
    impl Drop for WsClientGuard {
        fn drop(&mut self) {
            self.0.remove_ws_client();
        }
    }
    player.add_ws_client();
    let _ws_guard = WsClientGuard(player.clone());

    // tracing::info!(%_peer, "Control WebSocket connected");
    let mut state_rx = player.state_rx.clone();
    let mut bucket = TokenBucket::new();

    // Send initial state immediately on connect.
    let initial = state_rx.borrow_and_update().clone();
    if !send_state_json(&mut socket, &initial, &theme, _peer).await {
        return;
    }

    loop {
        if *shutdown.borrow() {
            let _ = socket.send(Message::Close(None)).await;
            break;
        }
        tokio::select! {
            res = shutdown.changed() => {
                if res.is_err() || *shutdown.borrow() {
                    let _ = socket.send(Message::Close(None)).await;
                    break;
                }
            }
            changed = state_rx.changed() => {
                match changed {
                    Ok(()) => {
                        let next = state_rx.borrow_and_update().clone();
                        if !send_state_json(&mut socket, &next, &theme, _peer).await {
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
                            // tracing::warn!(%_peer, "Rate limit exceeded (>20 cmds/s); dropping command");
                            continue;
                        }
                        match serde_json::from_str::<PlayerCommand>(&text) {
                            Ok(cmd) => {
                                if let Err(_e) = player.cmd_tx.send(cmd).await {
                                    // tracing::error!(%_peer, "Failed to forward PlayerCommand: {_e}");
                                    break;
                                }
                            }
                            Err(_e) => {
                                // Invalid JSON is ignored without closing the connection.
                                // tracing::warn!(%_peer, error = %_e, payload = %text, "Ignoring invalid WebSocket command JSON");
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
                    Some(Err(_e)) => {
                        // tracing::debug!(%_peer, error = %_e, "WebSocket receive error");
                        break;
                    }
                }
            }
        }
    }

    // tracing::info!(%_peer, "Control WebSocket disconnected");
}

/// A `PlayerState` plus the theme the control page should use. The theme is
/// flattened into the same JSON object so a single state message carries
/// both.
#[derive(Serialize)]
struct ControlMessage {
    #[serde(flatten)]
    state: PlayerState,
    theme: String,
    accent: String,
}

fn control_message(state: &PlayerState, theme: &ThemeSignal) -> ControlMessage {
    ControlMessage {
        state: state.clone(),
        theme: if theme.is_dark() { "dark" } else { "light" }.to_string(),
        accent: theme.accent().config_key().to_string(),
    }
}

async fn send_state_json(
    socket: &mut WebSocket,
    state: &PlayerState,
    theme: &ThemeSignal,
    _peer: SocketAddr,
) -> bool {
    match serde_json::to_string(&control_message(state, theme)) {
        Ok(json) => socket.send(Message::Text(json.into())).await.is_ok(),
        Err(_e) => {
            // tracing::error!(%_peer, error = %_e, "Failed to serialize PlayerState");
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

    #[test]
    fn control_message_carries_the_theme_and_state() {
        let state = PlayerState::default();
        let theme = ThemeSignal::new();
        theme.set(false);
        let json = serde_json::to_string(&control_message(&state, &theme)).unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["theme"], "light");
        assert_eq!(value["accent"], "blue");
        assert_eq!(value["playing"], false);
        assert!(value.get("track_title").is_some());
    }

    #[test]
    fn theme_signal_carries_the_accent() {
        let theme = ThemeSignal::new();
        theme.set_accent(AccentColor::Red);
        assert_eq!(theme.accent(), AccentColor::Red);
        assert_eq!(theme.accent().config_key(), "red");
    }
}
