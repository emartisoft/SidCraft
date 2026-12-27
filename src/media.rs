// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 Emarti
//
// OS media-key transport commands and "Now Playing" metadata for SidCraft.

use crate::player::PlayerCommand;
use tokio::sync::mpsc::Sender;
use winit::keyboard::{Key, NamedKey};

use souvlaki::{MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, PlatformConfig};

/// Transport commands derived from OS media keys (play/pause/next/previous).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaCommand {
    Play,
    Pause,
    PlayPause,
    Next,
    Previous,
}

impl MediaCommand {
    /// Maps the command onto the internal player queue, which the WebSocket
    /// control server and the media-key hook both feed.
    pub fn to_player_command(&self) -> PlayerCommand {
        match self {
            Self::Play => PlayerCommand::Play,
            Self::Pause => PlayerCommand::Pause,
            Self::PlayPause => PlayerCommand::Toggle,
            Self::Next => PlayerCommand::Next,
            Self::Previous => PlayerCommand::Prev,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Play => "Play",
            Self::Pause => "Pause",
            Self::PlayPause => "Play/Pause",
            Self::Next => "Next track",
            Self::Previous => "Previous track",
        }
    }
}

/// Translates a winit media-key code into a transport command.
///
/// winit names the media-key codes after the consumer-side function they
/// represent (`MediaPlayPause`, `MediaTrackNext`, …), which is the same naming
/// convention the OS media sessions use, so the mapping stays stable across
/// Windows, Linux and macOS.
#[allow(dead_code)] // consumed by the OS media-key hook once the backend delivers media keys
pub fn media_command_from_winit_key(key: &Key) -> Option<MediaCommand> {
    let winit::keyboard::Key::Named(named) = key else {
        return None;
    };
    Some(match named {
        NamedKey::MediaPlayPause => MediaCommand::PlayPause,
        NamedKey::MediaPlay => MediaCommand::Play,
        NamedKey::MediaPause => MediaCommand::Pause,
        NamedKey::MediaTrackNext => MediaCommand::Next,
        NamedKey::MediaTrackPrevious => MediaCommand::Previous,
        _ => return None,
    })
}

/// Enqueues a media-key transport command into the player command queue.
pub fn send_media_command(tx: &Sender<PlayerCommand>, command: MediaCommand) -> bool {
    tx.try_send(command.to_player_command()).is_ok()
}

/// Metadata about the tune that is currently playing, as reported to the OS
/// media session ("Now Playing"). Empty strings mark "unknown".
#[derive(Debug, Clone, Default)]
pub struct NowPlaying {
    pub md5: String,
    pub title: String,
    pub artist: String,
    pub playing: bool,
}

/// OS media session (SMTC on Windows, MPRIS on Linux, Now Playing on macOS).
///
/// When supported, this makes the hardware media keys and the system's media
/// overlay control SidCraft, and publishes the current track title/artist.
pub struct MediaSession {
    inner: Option<MediaControls>,
    last_md5: String,
    last_title: String,
    last_artist: String,
    last_playing: Option<bool>,
}

impl MediaSession {
    /// Creates a detached session. Call [`attach`] once a window handle exists.
    pub fn new() -> Self {
        Self {
            inner: None,
            last_md5: String::new(),
            last_title: String::new(),
            last_artist: String::new(),
            last_playing: None,
        }
    }

    /// Attaches the OS media controls. Safe to call more than once.
    ///
    /// `hwnd` is required on Windows (SMTC binds to the window). On other
    /// platforms it is ignored.
    pub fn attach(
        &mut self,
        #[cfg(target_os = "windows")] hwnd: Option<*mut std::ffi::c_void>,
        #[cfg(not(target_os = "windows"))] _hwnd: Option<*mut std::ffi::c_void>,
        tx: Sender<PlayerCommand>,
    ) {
        if self.inner.is_some() {
            return;
        }

        #[cfg(target_os = "windows")]
        let hwnd = match hwnd {
            Some(h) => h,
            None => return,
        };

        let config = PlatformConfig {
            dbus_name: "sidcraft",
            display_name: "SidCraft",
            #[cfg(target_os = "windows")]
            hwnd: Some(hwnd),
            #[cfg(not(target_os = "windows"))]
            hwnd: None,
        };

        let mut controls = match MediaControls::new(config) {
            Ok(c) => c,
            Err(_) => return,
        };

        let tx2 = tx.clone();
        let _ = controls.attach(move |event: MediaControlEvent| {
            let cmd = match event {
                MediaControlEvent::Play => PlayerCommand::Play,
                MediaControlEvent::Pause => PlayerCommand::Pause,
                MediaControlEvent::Toggle => PlayerCommand::Toggle,
                MediaControlEvent::Next => PlayerCommand::Next,
                MediaControlEvent::Previous => PlayerCommand::Prev,
                MediaControlEvent::Stop => PlayerCommand::Pause,
                _ => return,
            };
            let _ = tx2.try_send(cmd);
        });

        self.inner = Some(controls);
    }

    /// Publishes the current track to the OS. No-op when not attached.
    #[allow(dead_code)]
    pub fn update(&mut self, now: &NowPlaying) {
        self.update_fields(&now.md5, &now.title, &now.artist, now.playing);
    }

    /// Publishes the current track to the OS without allocating when unchanged.
    pub fn update_fields(&mut self, md5: &str, title: &str, artist: &str, playing: bool) {
        let Some(controls) = self.inner.as_mut() else {
            return;
        };
        if self.last_playing == Some(playing)
            && self.last_md5 == md5
            && self.last_title == title
            && self.last_artist == artist
        {
            return;
        }
        self.last_md5.clear();
        self.last_md5.push_str(md5);
        self.last_title.clear();
        self.last_title.push_str(title);
        self.last_artist.clear();
        self.last_artist.push_str(artist);
        self.last_playing = Some(playing);

        let title = if title.is_empty() {
            "SidCraft"
        } else {
            title
        };
        let artist = if artist.is_empty() {
            "Unknown artist"
        } else {
            artist
        };

        let _ = controls.set_metadata(MediaMetadata {
            title: Some(title),
            artist: Some(artist),
            album: Some("HVSC"),
            ..Default::default()
        });

        let playback = if playing {
            MediaPlayback::Playing { progress: None }
        } else {
            MediaPlayback::Paused { progress: None }
        };
        let _ = controls.set_playback(playback);
    }

    /// Detaches and releases the OS media controls.
    #[allow(dead_code)] // public API; session is released on drop/app exit
    pub fn detach(&mut self) {
        if let Some(mut controls) = self.inner.take() {
            let _ = controls.detach();
        }
        self.last_md5.clear();
        self.last_title.clear();
        self.last_artist.clear();
        self.last_playing = None;
    }
}

impl Default for MediaSession {
    fn default() -> Self {
        Self::new()
    }
}
