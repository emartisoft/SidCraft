// SPDX-License-Identifier: GPL-3.0-only

//! Player command & state model (`PlayerCommand`, `PlayerState`) and the
//! async `PlayerCore` loop that processes commands and publishes state updates
//! over `tokio::sync::watch` every 250 ms.

use eframe::egui;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};

/// Commands accepted from the WebSocket control endpoint.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum PlayerCommand {
    Play,
    Pause,
    Toggle,
    Next,
    Prev,
    Seek { seconds: f32 },
    SetVolume { level: f32 },
    LoadPlaylist { name: String },
    PlayIndex { index: usize },
}

/// Live player state broadcast to WebSocket clients via `tokio::sync::watch`.
#[derive(Debug, Clone, Serialize, Default, PartialEq)]
pub struct PlayerState {
    pub playing: bool,
    pub track_title: String,
    pub track_author: String,
    pub track_index: usize,
    pub playlist: String,
    pub position_secs: f32,
    pub duration_secs: f32,
    pub volume: f32,
    pub voice_active: bool,
    pub listeners: usize,
    pub tracks: Vec<String>,
    pub playlists: Vec<String>,
}

/// Snapshot updated by the UI/player thread so `PlayerCore` can compute
/// accurate 250 ms position updates without touching UI-only structures.
#[derive(Debug, Clone)]
pub struct PlaybackSnapshot {
    pub playing: bool,
    pub track_title: String,
    pub track_author: String,
    pub track_index: usize,
    pub playlist: String,
    pub song_elapsed: Duration,
    pub song_resumed_at: Instant,
    pub duration_secs: f32,
    pub volume: f32,
    pub tracks: Vec<String>,
    pub playlists: Vec<String>,
}

impl Default for PlaybackSnapshot {
    fn default() -> Self {
        Self {
            playing: false,
            track_title: String::new(),
            track_author: String::new(),
            track_index: 0,
            playlist: String::new(),
            song_elapsed: Duration::ZERO,
            song_resumed_at: Instant::now(),
            duration_secs: 0.0,
            volume: 1.0,
            tracks: Vec::new(),
            playlists: Vec::new(),
        }
    }
}

/// Shared bridge between `SidcraftApp` (GUI thread), `PlayerCore` (tokio task),
/// and the HTTP control server.
#[derive(Clone)]
pub struct PlayerHandle {
    pub cmd_tx: mpsc::Sender<PlayerCommand>,
    pub state_rx: watch::Receiver<PlayerState>,
    pub listeners: Arc<AtomicUsize>,
    pub voice_active: Arc<AtomicBool>,
    pub started_at: Instant,
    snapshot: Arc<Mutex<PlaybackSnapshot>>,
    pending_cmds: Arc<Mutex<VecDeque<PlayerCommand>>>,
    egui_ctx: Arc<Mutex<Option<egui::Context>>>,
}

impl PlayerHandle {
    /// Creates a new `PlayerHandle` and returns the `(PlayerHandle, PlayerCore)` pair.
    pub fn new(listeners: Arc<AtomicUsize>, voice_active: Arc<AtomicBool>) -> (Self, PlayerCore) {
        let (cmd_tx, cmd_rx) = mpsc::channel(128);
        let initial_state = PlayerState {
            volume: 1.0,
            ..Default::default()
        };
        let (state_tx, state_rx) = watch::channel(initial_state);
        let snapshot = Arc::new(Mutex::new(PlaybackSnapshot::default()));
        let pending_cmds = Arc::new(Mutex::new(VecDeque::new()));
        let egui_ctx = Arc::new(Mutex::new(None));

        let handle = Self {
            cmd_tx,
            state_rx,
            listeners: Arc::clone(&listeners),
            voice_active: Arc::clone(&voice_active),
            started_at: Instant::now(),
            snapshot: Arc::clone(&snapshot),
            pending_cmds: Arc::clone(&pending_cmds),
            egui_ctx: Arc::clone(&egui_ctx),
        };

        let core = PlayerCore {
            cmd_rx,
            state_tx,
            listeners,
            voice_active,
            snapshot,
            pending_cmds,
            egui_ctx,
        };

        (handle, core)
    }

    /// Registers the `egui::Context` so remote commands immediately wake the UI.
    pub fn set_egui_ctx(&self, ctx: egui::Context) {
        if let Ok(mut guard) = self.egui_ctx.lock() {
            *guard = Some(ctx);
        }
    }

    /// Updates the live playback snapshot from the player/UI thread.
    pub fn update_snapshot(&self, next: PlaybackSnapshot) {
        if let Ok(mut guard) = self.snapshot.lock() {
            *guard = next;
        }
    }

    /// Updates the live playback snapshot in place, avoiding allocations when
    /// track/playlist lists have not changed.
    pub fn update_snapshot_with(&self, f: impl FnOnce(&mut PlaybackSnapshot)) {
        if let Ok(mut guard) = self.snapshot.lock() {
            f(&mut guard);
        }
    }

    /// Drains pending remote commands for execution by `SidcraftApp`.
    pub fn drain_commands(&self) -> Vec<PlayerCommand> {
        let Ok(mut guard) = self.pending_cmds.lock() else {
            return Vec::new();
        };
        guard.drain(..).collect()
    }

    /// Returns server uptime in seconds.
    pub fn uptime_secs(&self) -> u64 {
        self.started_at.elapsed().as_secs()
    }
}

/// Async player core loop: receives `PlayerCommand`s from `mpsc::Receiver` and
/// publishes `PlayerState` via `watch::Sender` every 250 ms (and on commands).
pub struct PlayerCore {
    cmd_rx: mpsc::Receiver<PlayerCommand>,
    state_tx: watch::Sender<PlayerState>,
    listeners: Arc<AtomicUsize>,
    voice_active: Arc<AtomicBool>,
    snapshot: Arc<Mutex<PlaybackSnapshot>>,
    pending_cmds: Arc<Mutex<VecDeque<PlayerCommand>>>,
    egui_ctx: Arc<Mutex<Option<egui::Context>>>,
}

impl PlayerCore {
    /// Runs the single-loop command & 250 ms position-update task until shutdown.
    pub async fn run(mut self) {
        let mut ticker = tokio::time::interval(Duration::from_millis(250));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        loop {
            tokio::select! {
                maybe_cmd = self.cmd_rx.recv() => {
                    match maybe_cmd {
                        Some(cmd) => {
                            self.enqueue_command(cmd);
                            self.publish_state();
                        }
                        None => {
                            tracing::info!("Player command channel closed; stopping player loop");
                            break;
                        }
                    }
                }
                _ = ticker.tick() => {
                    self.publish_state();
                }
            }
        }
    }

    fn enqueue_command(&self, cmd: PlayerCommand) {
        if let Ok(mut guard) = self.pending_cmds.lock() {
            guard.push_back(cmd);
        } else {
            tracing::error!("Failed to lock pending_cmds queue");
        }
        if let Ok(ctx_guard) = self.egui_ctx.lock() {
            if let Some(ctx) = ctx_guard.as_ref() {
                ctx.request_repaint();
            }
        }
    }

    fn publish_state(&self) {
        let snap = match self.snapshot.lock() {
            Ok(g) => g.clone(),
            Err(e) => {
                tracing::warn!("Playback snapshot mutex poisoned: {e}");
                e.into_inner().clone()
            }
        };

        let mut position_secs = snap.song_elapsed.as_secs_f32();
        if snap.playing {
            position_secs += snap.song_resumed_at.elapsed().as_secs_f32();
        }
        if snap.duration_secs > 0.0 {
            position_secs = position_secs.min(snap.duration_secs);
        }
        // Quantize to 0.1s so tiny sub-millisecond jitter doesn't trigger
        // redundant watch updates when paused.
        let position_secs = (position_secs * 10.0).round() / 10.0;

        let next = PlayerState {
            playing: snap.playing,
            track_title: snap.track_title,
            track_author: snap.track_author,
            track_index: snap.track_index,
            playlist: snap.playlist,
            position_secs,
            duration_secs: snap.duration_secs,
            volume: snap.volume,
            voice_active: self.voice_active.load(Ordering::Relaxed),
            listeners: self.listeners.load(Ordering::Relaxed),
            tracks: snap.tracks,
            playlists: snap.playlists,
        };

        self.state_tx.send_if_modified(|current| {
            if *current == next {
                false
            } else {
                *current = next;
                true
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn player_command_deserializes_with_cmd_tag() {
        let play: PlayerCommand =
            serde_json::from_str(r#"{"cmd":"play"}"#).expect("play cmd");
        assert_eq!(play, PlayerCommand::Play);

        let seek: PlayerCommand =
            serde_json::from_str(r#"{"cmd":"seek","seconds":42.5}"#).expect("seek cmd");
        assert_eq!(seek, PlayerCommand::Seek { seconds: 42.5 });

        let vol: PlayerCommand =
            serde_json::from_str(r#"{"cmd":"set_volume","level":0.75}"#).expect("vol cmd");
        assert_eq!(vol, PlayerCommand::SetVolume { level: 0.75 });

        let load: PlayerCommand =
            serde_json::from_str(r#"{"cmd":"load_playlist","name":"Default"}"#)
                .expect("load_playlist cmd");
        assert_eq!(
            load,
            PlayerCommand::LoadPlaylist {
                name: "Default".to_string()
            }
        );

        let idx: PlayerCommand =
            serde_json::from_str(r#"{"cmd":"play_index","index":3}"#).expect("play_index cmd");
        assert_eq!(idx, PlayerCommand::PlayIndex { index: 3 });
    }
}
