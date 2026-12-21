// SPDX-License-Identifier: GPL-3.0-only

//! Audio streaming HTTP server (default port 6581).
//!
//! Exposes `GET /stream` (infinite 44-byte WAV header + chunked s16le PCM)
//! and `GET /pcm` (raw s16le PCM) over `axum`, protected by token and optional
//! CIDR IP filtering.

use crate::audio::mixer::{AudioBroadcast, STREAM_CHANNELS, STREAM_SAMPLE_RATE};
use crate::config::ServerConfig;
use axum::body::Body;
use axum::extract::{ConnectInfo, Query, State};
use axum::http::header::{AUTHORIZATION, CACHE_CONTROL, CONNECTION, CONTENT_TYPE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use bytes::{BufMut, Bytes, BytesMut};
use serde::Deserialize;
use std::collections::VecDeque;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc};
use tokio_stream::wrappers::ReceiverStream;

/// Maximum `Lagged` events permitted within `LAG_WINDOW` before disconnecting a slow client.
const MAX_LAG_EVENTS_IN_WINDOW: usize = 20;
const LAG_WINDOW: Duration = Duration::from_secs(10);

#[derive(Clone)]
struct StreamState {
    broadcast: AudioBroadcast,
    config: Arc<ServerConfig>,
    shutdown: tokio::sync::watch::Receiver<bool>,
}

#[derive(Debug, Deserialize)]
struct TokenQuery {
    token: Option<String>,
}

/// Drop guard that keeps the active listener count accurate even on abrupt disconnects.
struct ListenerGuard {
    counter: Arc<AtomicUsize>,
    _peer: SocketAddr,
}

impl ListenerGuard {
    fn new(counter: Arc<AtomicUsize>, _peer: SocketAddr) -> Self {
        let _count = counter.fetch_add(1, Ordering::Relaxed) + 1;
        // tracing::info!(%_peer, listeners = _count, "Audio stream listener connected");
        Self { counter, _peer }
    }
}

impl Drop for ListenerGuard {
    fn drop(&mut self) {
        let _count = self.counter.fetch_sub(1, Ordering::Relaxed).saturating_sub(1);
        // tracing::info!(peer = %self.peer, listeners = _count, "Audio stream listener disconnected");
    }
}

/// Binds the stream TCP listener and returns the bound `TcpListener` so bind
/// errors (such as port-in-use) are reported synchronously at startup.
pub async fn bind_stream_listener(config: &ServerConfig) -> Result<TcpListener, String> {
    TcpListener::bind(config.stream_addr).await.map_err(|e| {
        format!(
            "Failed to bind audio stream server on {} (port {}): {e}",
            config.stream_addr,
            config.stream_addr.port()
        )
    })
}

/// Serves the audio stream HTTP server on the already-bound `TcpListener`.
pub async fn serve_stream(
    listener: TcpListener,
    broadcast: AudioBroadcast,
    config: Arc<ServerConfig>,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) -> Result<(), String> {
    let state = StreamState {
        broadcast,
        config,
        shutdown: shutdown.clone(),
    };
    let app = Router::new()
        .route("/stream", get(stream_wav_handler))
        .route("/pcm", get(stream_pcm_handler))
        .with_state(state);

    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        let _ = shutdown.wait_for(|&stopped| stopped).await;
    })
    .await
    .map_err(|e| format!("Audio stream server error: {e}"))
}

fn check_auth(
    config: &ServerConfig,
    peer: SocketAddr,
    query: &TokenQuery,
    headers: &HeaderMap,
) -> Result<(), StatusCode> {
    if !config.is_ip_allowed(peer.ip()) {
        // tracing::warn!(%peer, "Rejected stream connection: IP not in allowlist");
        return Err(StatusCode::FORBIDDEN);
    }

    let provided = query.token.as_deref().or_else(|| {
        headers
            .get(AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.strip_prefix("Bearer ").or_else(|| s.strip_prefix("bearer ")))
            .map(str::trim)
    });

    if config.verify_token(provided) {
        Ok(())
    } else {
        // tracing::warn!(%peer, "Rejected unauthorized stream connection (missing or invalid token)");
        Err(StatusCode::UNAUTHORIZED)
    }
}

async fn stream_wav_handler(
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Query(query): Query<TokenQuery>,
    headers: HeaderMap,
    State(state): State<StreamState>,
) -> Response {
    if let Err(status) = check_auth(&state.config, peer, &query, &headers) {
        return status.into_response();
    }

    build_audio_response(state, peer, true)
}

async fn stream_pcm_handler(
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Query(query): Query<TokenQuery>,
    headers: HeaderMap,
    State(state): State<StreamState>,
) -> Response {
    if let Err(status) = check_auth(&state.config, peer, &query, &headers) {
        return status.into_response();
    }

    build_audio_response(state, peer, false)
}

fn build_audio_response(state: StreamState, peer: SocketAddr, with_wav_header: bool) -> Response {
    let (tx, rx) = mpsc::channel::<Result<Bytes, Infallible>>(16);
    let mut bcast_rx = state.broadcast.subscribe();
    let listeners = state.broadcast.listeners();
    let mut shutdown = state.shutdown;

    tokio::spawn(async move {
        let _guard = ListenerGuard::new(listeners, peer);

        if with_wav_header {
            let header = wav_infinite_header();
            if tx.send(Ok(header)).await.is_err() {
                return;
            }
        }

        let mut lag_timestamps: VecDeque<Instant> = VecDeque::new();

        loop {
            if *shutdown.borrow() {
                break;
            }
            tokio::select! {
                res = shutdown.changed() => {
                    if res.is_err() || *shutdown.borrow() {
                        break;
                    }
                }
                msg = bcast_rx.recv() => match msg {
                    Ok(pcm_bytes) => {
                        if tx.send(Ok(pcm_bytes)).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_skipped)) => {
                        // tracing::warn!(
                        //     %peer,
                        //     skipped_blocks = _skipped,
                        //     "Slow audio stream client lagged"
                        // );
                        let now = Instant::now();
                        lag_timestamps.push_back(now);
                        while let Some(&front) = lag_timestamps.front() {
                            if now.duration_since(front) > LAG_WINDOW {
                                lag_timestamps.pop_front();
                            } else {
                                break;
                            }
                        }
                        if lag_timestamps.len() > MAX_LAG_EVENTS_IN_WINDOW {
                            // tracing::warn!(
                            //     %peer,
                            //     lag_events = lag_timestamps.len(),
                            //     "Closing persistently slow audio stream client"
                            // );
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => {
                        break;
                    }
                }
            }
        }
    });

    let body = Body::from_stream(ReceiverStream::new(rx));
    let mut response = Response::new(body);
    let content_type = if with_wav_header {
        HeaderValue::from_static("audio/wav")
    } else {
        HeaderValue::from_static("application/octet-stream")
    };
    response.headers_mut().insert(CONTENT_TYPE, content_type);
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    response
        .headers_mut()
        .insert(CONNECTION, HeaderValue::from_static("keep-alive"));
    response
}

/// Builds a 44-byte WAV header for 44100 Hz stereo 16-bit signed PCM with
/// `0xFFFFFFFF` RIFF and data chunk sizes to represent an infinite live stream.
pub fn wav_infinite_header() -> Bytes {
    let sample_rate = STREAM_SAMPLE_RATE;
    let channels = STREAM_CHANNELS;
    let bits_per_sample: u16 = 16;
    let block_align: u16 = channels * (bits_per_sample / 8);
    let byte_rate: u32 = sample_rate * u32::from(block_align);

    let mut buf = BytesMut::with_capacity(44);
    buf.put_slice(b"RIFF");
    buf.put_u32_le(0xFFFF_FFFF); // Infinite RIFF size
    buf.put_slice(b"WAVE");
    buf.put_slice(b"fmt ");
    buf.put_u32_le(16); // PCM fmt chunk size
    buf.put_u16_le(1); // AudioFormat = 1 (PCM)
    buf.put_u16_le(channels);
    buf.put_u32_le(sample_rate);
    buf.put_u32_le(byte_rate);
    buf.put_u16_le(block_align);
    buf.put_u16_le(bits_per_sample);
    buf.put_slice(b"data");
    buf.put_u32_le(0xFFFF_FFFF); // Infinite data size
    buf.freeze()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_header_is_44_bytes_with_infinite_sizes() {
        let header = wav_infinite_header();
        assert_eq!(header.len(), 44);
        assert_eq!(&header[0..4], b"RIFF");
        assert_eq!(
            u32::from_le_bytes(header[4..8].try_into().expect("4 bytes")),
            0xFFFF_FFFF
        );
        assert_eq!(&header[8..12], b"WAVE");
        assert_eq!(&header[12..16], b"fmt ");
        assert_eq!(
            u32::from_le_bytes(header[24..28].try_into().expect("4 bytes")),
            44_100
        );
        assert_eq!(&header[36..40], b"data");
        assert_eq!(
            u32::from_le_bytes(header[40..44].try_into().expect("4 bytes")),
            0xFFFF_FFFF
        );
    }
}
