// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 Emarti

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app_icon;
mod audio;
mod config;
mod control;
mod csdb;
#[cfg(target_os = "linux")]
mod desktop_integration;
mod engine;
mod favourites;
mod media;
mod manual;
mod player;
mod startup;
mod stream;
mod theme;
mod ui;
mod update;
mod visuals;
mod viz;
mod window_alpha;

use csdb::SidRelease;
use chrono::{Local, NaiveDateTime};
use eframe::egui;
use engine::audio::AudioOutput;
use engine::config::Config;
use engine::dj::ModelDownloadProgress;
use engine::export::{ExportFormat, ExportProgress, ExportSettings};
use engine::hvsc::{
    HvscBrowser, HvscCollectionFilter, HvscDownloadProgress, HvscEntry, StilEntry,
    normalize_mirror_location,
};
use engine::library::Library;
use engine::mystil::{self, MyStil, MyStilEntry};
use engine::player::{
    FilterInfo, NoteSample, Player, PlayerError, PlayerOptions, SamplingMethod, SharedPlayer,
    VoiceInfo, lock_player, try_lock_player,
};
use engine::playlist::{self, Playlist, extract_filename};
use engine::sid_file::SidFile;
use engine::sid_meta::{SidMeta, SidMetaIndex};
use engine::sidid::SidIdDb;
use rand::seq::SliceRandom;
use residfp::ChipModel;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, TryRecvError, channel};
use std::time::{Duration, Instant};
use update::ReleaseInfo;
use visuals::{Spectrogram, Spectrum, VoiceScopes, VuMeter};

/// Tracks longer than 30 seconds fade out over their final two seconds.
const TRACK_END_FADE_SECS: f32 = 2.0;
const MIN_FADE_TRACK_SECS: f32 = 30.0;

/// Linear gain for the final mix, from 1.0 down to 0.0 during the fade-out.
fn track_end_fade(elapsed: Duration, timeout: Duration) -> f32 {
    if timeout.as_secs_f32() <= MIN_FADE_TRACK_SECS {
        return 1.0;
    }
    let remaining = timeout.saturating_sub(elapsed).as_secs_f32();
    (remaining / TRACK_END_FADE_SECS).clamp(0.0, 1.0)
}

fn format_sleep_timer_remaining(deadline: Instant, now: Instant) -> String {
    let mut seconds = deadline.saturating_duration_since(now).as_secs();
    let days = seconds / 86_400;
    seconds %= 86_400;
    let hours = seconds / 3_600;
    seconds %= 3_600;
    let minutes = seconds / 60;
    let seconds = seconds % 60;

    if days > 0 {
        format!(
            "Sleep timer: {} day{} {:02}:{:02}:{:02} remaining",
            days,
            if days == 1 { "" } else { "s" },
            hours,
            minutes,
            seconds
        )
    } else {
        format!(
            "Sleep timer: {:02}:{:02}:{:02} remaining",
            hours, minutes, seconds
        )
    }
}

/// The primary views of the shell. The Home view is the equivalent of PdfCraft's
/// Home tab; the rest correspond to a workspace tab and its mode-bar tabs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Home,
    Player,
    Playlist,
    History,
    Hvsc,
    RandomList,
    Export,
    Connect,
    Stats,
    Settings,
    MyStil,
    Manual,
}

/// Active tab inside the `Connect` panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectTab {
    Stream,
    Control,
}

/// Active tab inside the `Settings` panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SettingsTab {
    #[default]
    Appearance,
    Playback,
    MiniPlayer,
    Playlists,
    HvscMirrors,
    DjAnnouncements,
    Updates,
}

impl SettingsTab {
    pub const ALL: [Self; 7] = [
        Self::Appearance,
        Self::Playback,
        Self::MiniPlayer,
        Self::Playlists,
        Self::HvscMirrors,
        Self::DjAnnouncements,
        Self::Updates,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Playback => "Playback",
            Self::MiniPlayer => "Mini player",
            Self::Playlists => "Playlists",
            Self::HvscMirrors => "HVSC mirrors",
            Self::DjAnnouncements => "DJ announcements (Kokoro TTS)",
            Self::Updates => "Updates",
        }
    }
}

impl View {
    pub fn label(self) -> &'static str {
        match self {
            Self::Home => "Home",
            Self::Player => "Player",
            Self::Playlist => "Playlist",
            Self::History => "History",
            Self::Hvsc => "HVSC",
            Self::RandomList => "Random List",
            Self::Export => "Export",
            Self::Connect => "Connect",
            Self::Stats => "Statistics",
            Self::Settings => "Settings",
            Self::MyStil => "MySTIL",
            Self::Manual => "Manual",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::Player => "music",
            Self::Playlist => "list",
            Self::History => "clock",
            Self::Hvsc => "globe",
            Self::RandomList => "shuffle",
            Self::Export => "save",
            Self::Connect => "wifi",
            Self::Stats => "chart",
            Self::Settings => "gear",
            Self::MyStil => "pencil",
            Self::Manual => "book",
        }
    }

    pub fn blurb(self) -> &'static str {
        match self {
            Self::Home => "Overview and recent tunes",
            Self::Player => "Now playing, visualiser and transport",
            Self::Playlist => "Tracks, subsongs and playlist file",
            Self::History => "Recently played tunes, ratings and play counts",
            Self::Hvsc => "Search and browse the High Voltage SID Collection",
            Self::RandomList => "Build a random playlist from HVSC collections",
            Self::Export => "Render a tune, SID file or playlist to WAV, FLAC or MP3",
            Self::Connect => "LAN audio stream and remote control URLs",
            Self::Stats => "Personal SID listening rankings",
            Self::Settings => "Appearance, audio and emulation",
            Self::MyStil => "Personal notes for SID tunes",
            Self::Manual => "Read the SidCraft end-user manual",
        }
    }
}

/// How the visualiser draws the current voices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VizMode {
    /// Envelope history per voice (the original scope).
    Scope,
    /// Per-voice level bars.
    Vu,
    /// Log-spaced FFT spectrum analyser.
    Spectrum,
    /// Scrolling FFT waterfall.
    Spectrogram,
    /// Triggered waveform of the mixed output.
    Oscilloscope,
    /// Note lanes derived from the SID frequency registers.
    PianoRoll,
    /// Filter response curve plus per-voice register cards.
    Filter,
    /// Envelope curves coloured by ADSR stage.
    Adsr,
    /// Scrolling raster bars in the C64 palette.
    RasterBars,
    /// Animated plasma effect.
    Plasma,
    /// Perspective starfield.
    Starfield,
    /// Scrolling C64 checkerboard.
    Checkerboard,
    /// Live SID register dump ($D400–$D418).
    Registers,
    /// Per-voice pitch graph with note names and cent deviation.
    PitchGraph,
    /// 64 KB memory write heat map.
    MemoryHeatMap,
}

impl VizMode {
    /// Every visualiser, in the order shown in the pickers.
    pub const ALL: [Self; 15] = [
        Self::Scope,
        Self::Vu,
        Self::Spectrum,
        Self::Spectrogram,
        Self::Oscilloscope,
        Self::PianoRoll,
        Self::PitchGraph,
        Self::Filter,
        Self::Adsr,
        Self::RasterBars,
        Self::Plasma,
        Self::Starfield,
        Self::Checkerboard,
        Self::Registers,
        Self::MemoryHeatMap,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Scope => "Envelope",
            Self::Vu => "VU meter",
            Self::Spectrum => "Spectrum",
            Self::Spectrogram => "Spectrogram",
            Self::Oscilloscope => "Oscilloscope",
            Self::PianoRoll => "Piano roll",
            Self::Filter => "Filter",
            Self::Adsr => "ADSR",
            Self::RasterBars => "Raster bars",
            Self::Plasma => "Plasma",
            Self::Starfield => "Starfield",
            Self::Checkerboard => "Checkerboard",
            Self::Registers => "SID registers",
            Self::PitchGraph => "Pitch graph",
            Self::MemoryHeatMap => "Memory heat map",
        }
    }

    pub const fn config_key(self) -> &'static str {
        match self {
            Self::Scope => "scope",
            Self::Vu => "vu",
            Self::Spectrum => "spectrum",
            Self::Spectrogram => "spectrogram",
            Self::Oscilloscope => "oscilloscope",
            Self::PianoRoll => "pianoroll",
            Self::Filter => "filter",
            Self::Adsr => "adsr",
            Self::RasterBars => "rasterbars",
            Self::Plasma => "plasma",
            Self::Starfield => "starfield",
            Self::Checkerboard => "checkerboard",
            Self::Registers => "registers",
            Self::PitchGraph => "pitchgraph",
            Self::MemoryHeatMap => "heatmap",
        }
    }

    pub fn from_config(key: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|mode| mode.config_key() == key)
            .unwrap_or(Self::Scope)
    }
}

/// Whether the player restarts the current tune when it reaches the end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepeatMode {
    /// Advance to the next subsong/track (default).
    Off,
    /// Restart the current subsong when it ends.
    One,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SleepTimerMode {
    #[default]
    Duration,
    DateTime,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SleepTimerAction {
    #[default]
    StopPlayback,
    CloseApplication,
}

impl RepeatMode {
    pub fn is_active(self) -> bool {
        self == Self::One
    }
}

/// Smallest size of the full shell window.
/// This keeps the complete mode-bar strip (Player through Manual),
/// search field and right-side controls visible without overlap.
const MIN_WINDOW_SIZE: [f32; 2] = [1180.0, 620.0];
/// Effectively unconstrained maximum while the full shell is open.
const FULL_MAX_SIZE: [f32; 2] = [16384.0, 16384.0];
/// Size used the first time the mini player is opened.
const MINI_DEFAULT_SIZE: [f32; 2] = [400.0, 300.0];
/// Limits the user can resize the mini player to: large enough for the
/// visualiser and controls, but small enough never to take over the desktop.
const MINI_MIN_SIZE: [f32; 2] = [320.0, 200.0];
const MINI_MAX_SIZE: [f32; 2] = [640.0, 480.0];

/// Full-shell geometry saved while the mini player is active, so leaving it
/// restores the window the user came from.
#[derive(Clone, Copy)]
struct MiniRestore {
    inner_size: egui::Vec2,
    outer_pos: egui::Pos2,
    maximized: bool,
}

/// Viewport bounds just sent to the OS during a mini/full switch. Until the
/// viewport reports them back, the values still belong to the old mode and
/// must not be written into the new mode's saved geometry.
struct PendingGeometry {
    inner_size: Option<egui::Vec2>,
    outer_pos: Option<egui::Pos2>,
    maximized: Option<bool>,
    at: Instant,
}

/// Destructive playlist operation waiting for a Yes/No confirmation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmAction {
    /// Delete the active playlist file.
    DeletePlaylist,
    /// Delete one MySTIL note.
    DeleteMyStil,
    /// Delete every MySTIL note.
    DeleteAllMyStil,
    /// Remove the selected track from the active playlist.
    RemoveTrack,
    /// Remove every track from the active playlist.
    ClearTracks,
}

impl ConfirmAction {
    /// Window title for this action.
    pub const fn title(self) -> &'static str {
        match self {
            Self::DeletePlaylist => "Delete playlist",
            Self::DeleteMyStil => "Delete MySTIL note",
            Self::DeleteAllMyStil => "Delete all MySTIL notes",
            Self::RemoveTrack => "Remove track",
            Self::ClearTracks => "Clear playlist",
        }
    }
}

/// Summary of a multi-file drag-and-drop, shown in a modal dialog. A single
/// dropped file is handled directly and reported in the status bar instead.
pub struct DropReport {
    /// Dialog title, which also tells whether the operation succeeded.
    pub title: &'static str,
    /// Result details: counts, skipped files and error messages.
    pub message: String,
}

/// Draft state behind the Settings → HVSC mirrors editor dialog.
#[derive(Clone, Debug, Default)]
pub struct HvscMirrorEditor {
    /// `Some` while editing an existing mirror, `None` when adding one.
    pub id: Option<u64>,
    pub name: String,
    pub location: String,
}

/// Typewriter effect for the player panel's "Last DJ Announce" line.
///
/// A new sentence first erases whatever is on screen from the end, then types
/// itself from the start. The whole transition stays under two seconds.
pub struct DjAnnounceAnimation {
    source: Option<String>,
    previous: String,
    next: String,
    started_at: Option<Instant>,
}

/// Selectable animated background image for the player panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlayerBgImage {
    #[default]
    C64,
    Mos6581,
    Mos8580,
}

impl PlayerBgImage {
    pub const ALL: [Self; 3] = [Self::C64, Self::Mos6581, Self::Mos8580];

    pub fn from_config(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "6581" => Self::Mos6581,
            "8580" => Self::Mos8580,
            _ => Self::C64,
        }
    }

    pub const fn as_config_str(self) -> &'static str {
        match self {
            Self::C64 => "c64",
            Self::Mos6581 => "6581",
            Self::Mos8580 => "8580",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::C64 => "C64",
            Self::Mos6581 => "6581",
            Self::Mos8580 => "8580",
        }
    }
}

/// Bouncing-ball crop animation for the player panel background.
///
/// Moves a viewport rectangle across the source texture at 30 degrees and
/// reflects off the image boundaries so the motion continues indefinitely.
pub struct PlayerBgAnimation {
    pos: egui::Vec2,
    vel: egui::Vec2,
    last_tick: Option<Instant>,
}

impl Default for PlayerBgAnimation {
    fn default() -> Self {
        const SPEED_PX_PER_SEC: f32 = 42.0;
        let angle = std::f32::consts::FRAC_PI_6; // 30 degrees
        Self {
            pos: egui::Vec2::ZERO,
            vel: egui::vec2(SPEED_PX_PER_SEC * angle.cos(), SPEED_PX_PER_SEC * angle.sin()),
            last_tick: None,
        }
    }
}

impl PlayerBgAnimation {
    fn reflect_axis(pos: &mut f32, vel: &mut f32, max: f32) {
        if max <= 0.0 {
            *pos = 0.0;
            return;
        }
        // Reflect at most a couple times even after a stall; dt is already capped.
        for _ in 0..4 {
            if *pos < 0.0 {
                *pos = -*pos;
                *vel = vel.abs();
            } else if *pos > max {
                *pos = 2.0 * max - *pos;
                *vel = -vel.abs();
            } else {
                break;
            }
        }
        *pos = pos.clamp(0.0, max);
    }

    /// Advances the 30-degree bouncing crop window and returns normalised UV bounds.
    pub fn next_uv(&mut self, panel_size: egui::Vec2, tex_size: egui::Vec2, now: Instant) -> egui::Rect {
        self.uv(panel_size, tex_size, now, true)
    }

    /// Computes normalised UV bounds, only advancing position when `advance` is true.
    pub fn uv(
        &mut self,
        panel_size: egui::Vec2,
        tex_size: egui::Vec2,
        now: Instant,
        advance: bool,
    ) -> egui::Rect {
        if panel_size.x <= 0.0 || panel_size.y <= 0.0 || tex_size.x <= 0.0 || tex_size.y <= 0.0 {
            return egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        }

        let aspect = panel_size.x / panel_size.y;
        let mut ch = panel_size.y.min(tex_size.y * 0.65).max(1.0);
        let mut cw = ch * aspect;
        if cw > tex_size.x * 0.75 {
            let scale = (tex_size.x * 0.75) / cw;
            cw *= scale;
            ch *= scale;
        }
        if ch > tex_size.y * 0.75 {
            let scale = (tex_size.y * 0.75) / ch;
            cw *= scale;
            ch *= scale;
        }

        let max_x = (tex_size.x - cw).max(0.0);
        let max_y = (tex_size.y - ch).max(0.0);

        if let Some(last) = self.last_tick {
            if advance {
                let dt = now.saturating_duration_since(last).as_secs_f32().min(0.1);
                self.pos += self.vel * dt;
                Self::reflect_axis(&mut self.pos.x, &mut self.vel.x, max_x);
                Self::reflect_axis(&mut self.pos.y, &mut self.vel.y, max_y);
            } else {
                self.pos.x = self.pos.x.clamp(0.0, max_x);
                self.pos.y = self.pos.y.clamp(0.0, max_y);
            }
            self.last_tick = Some(now);
        } else {
            self.pos = egui::vec2(max_x * 0.5, max_y * 0.5);
            self.last_tick = Some(now);
        }

        egui::Rect::from_min_max(
            egui::pos2(self.pos.x / tex_size.x, self.pos.y / tex_size.y),
            egui::pos2((self.pos.x + cw) / tex_size.x, (self.pos.y + ch) / tex_size.y),
        )
    }
}

impl Default for DjAnnounceAnimation {
    fn default() -> Self {
        Self {
            source: None,
            previous: String::new(),
            next: String::new(),
            started_at: None,
        }
    }
}

impl DjAnnounceAnimation {
    const ERASE_SECS: f32 = 0.55;
    const TYPE_SECS: f32 = 0.85;

    /// Text that should be drawn on this frame.
    pub fn visible(&self) -> String {
        let Some(started_at) = self.started_at else {
            return self.next.clone();
        };
        let elapsed = started_at.elapsed().as_secs_f32();
        let erase_secs = if self.previous.is_empty() {
            0.0
        } else {
            Self::ERASE_SECS
        };
        if elapsed < erase_secs {
            let previous_len = self.previous.chars().count();
            let progress = (elapsed / erase_secs).clamp(0.0, 1.0);
            let removed = (progress * previous_len as f32).ceil() as usize;
            let keep = previous_len.saturating_sub(removed);
            return self.previous.chars().take(keep).collect();
        }

        let next_len = self.next.chars().count();
        let typing = elapsed - erase_secs;
        if typing < Self::TYPE_SECS {
            let progress = (typing / Self::TYPE_SECS).clamp(0.0, 1.0);
            let shown = ((progress * next_len as f32).ceil() as usize).min(next_len);
            return self.next.chars().take(shown).collect();
        }
        self.next.clone()
    }

    /// Starts a new transition when the announcement text changes.
    pub fn update(&mut self, source: Option<&str>) {
        let next = source.map(str::to_string);
        if next == self.source {
            return;
        }
        let previous = self.visible();
        self.source = next.clone();
        self.previous = previous;
        self.next = next.unwrap_or_default();
        self.started_at = Some(Instant::now());
    }

    /// True while the erase/type transition still needs fast repaints.
    pub fn is_animating(&self) -> bool {
        let Some(started_at) = self.started_at else {
            return false;
        };
        let duration = if self.previous.is_empty() {
            Self::TYPE_SECS
        } else {
            Self::ERASE_SECS + Self::TYPE_SECS
        };
        started_at.elapsed().as_secs_f32() < duration
    }

    /// Clears the animation while the panel is hidden.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// State behind the STIL comment modal. The comment is shown on demand so it
/// does not push the Properties list down for every tune.
#[derive(Clone, Debug)]
pub struct StilCommentDialog {
    pub title: String,
    pub comment: String,
}

#[derive(Clone, Debug)]
pub struct MyStilEditor {
    pub source: String,
    pub subsong: u16,
    pub title: String,
    pub comment: String,
}

/// State behind the "Releases Using This SID" dialog.
#[derive(Clone, Debug)]
pub struct CsdbReleasesDialog {
    /// HVSC path sent to CSDb, e.g. `/MUSICIANS/T/Tel_Jeroen/RoboCop_3.sid`.
    pub sid_path: String,
    pub releases: Vec<SidRelease>,
    pub loading: bool,
    pub error: Option<String>,
}

enum CsdbAsyncMsg {
    Loaded {
        generation: u64,
        releases: Vec<SidRelease>,
    },
    Error {
        generation: u64,
        message: String,
    },
}

struct ReleaseArtworkMsg {
    generation: u64,
    lookup_key: String,
    result: Result<Option<image::RgbaImage>, String>,
}

impl CsdbAsyncMsg {
    fn generation(&self) -> u64 {
        match self {
            Self::Loaded { generation, .. } | Self::Error { generation, .. } => *generation,
        }
    }
}

enum HvscAsyncMsg {
    EntriesLoaded {
        generation: u64,
        path: String,
        entries: Vec<HvscEntry>,
    },
    SearchDone {
        generation: u64,
        results: Vec<String>,
    },
    SongDownloaded {
        generation: u64,
        sid: SidFile,
        source: String,
        subsong: u16,
    },
    Error {
        generation: u64,
        message: String,
    },
}

impl HvscAsyncMsg {
    /// Mirrors are switched at runtime; results from an older mirror must be
    /// dropped instead of overwriting the new browser state.
    fn generation(&self) -> u64 {
        match self {
            Self::EntriesLoaded { generation, .. }
            | Self::SearchDone { generation, .. }
            | Self::SongDownloaded { generation, .. }
            | Self::Error { generation, .. } => *generation,
        }
    }
}

/// Progress of a batch job saving every SID file of a playlist to one folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaylistDownloadProgress {
    /// No batch job is active and no result is waiting to be acknowledged.
    Idle,
    /// The worker is downloading/writing tunes. `done` includes failures.
    Running {
        done: usize,
        total: usize,
        current: String,
        failed: usize,
    },
    /// The worker finished; the dialog stays open until acknowledged.
    Finished { total: usize, failed: usize },
}

enum PlaylistDownloadMsg {
    Progress {
        done: usize,
        total: usize,
        current: String,
        failed: usize,
    },
    Finished {
        total: usize,
        failed: usize,
    },
}

/// Source selected at the top of the Export view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportTab {
    /// The tune that is currently loaded in the player.
    Current,
    /// Any SID file chosen from disk.
    File,
    /// Every track of a playlist from the library.
    Playlist,
}

impl ExportTab {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Current => "Current track",
            Self::File => "From file",
            Self::Playlist => "Playlist",
        }
    }
}

/// One track that a single or bulk export could not render.
#[derive(Clone, Debug)]
pub struct ExportFailure {
    pub name: String,
    pub error: String,
}

/// Outcome of a single or bulk export, shown in the result dialog.
#[derive(Clone, Debug)]
pub struct ExportReport {
    /// Folder that received the files.
    pub destination: PathBuf,
    /// Number of tracks the job was asked to render.
    pub total: usize,
    /// Number of tracks that produced a file.
    pub succeeded: usize,
    /// Per-track errors.
    pub failures: Vec<ExportFailure>,
    /// True when the user cancelled before every track was handled.
    pub cancelled: bool,
    /// Last file that was written successfully.
    pub last_output: Option<PathBuf>,
}

/// A single-file or playlist export running in the background.
#[derive(Clone)]
pub enum ExportJob {
    /// No export is active and no result is waiting to be acknowledged.
    Idle,
    /// The worker is rendering, shown with an overall progress bar.
    Running {
        total: usize,
        done: usize,
        current: String,
        failed: usize,
        destination: PathBuf,
        /// Progress of the track that is rendering right now.
        progress: ExportProgress,
        cancel: Arc<AtomicBool>,
    },
    /// The worker finished; the dialog stays open until acknowledged.
    Finished(ExportReport),
}

/// One input of an export worker run. A loaded SID and a playlist source are
/// mutually exclusive; playlist sources are fetched on the worker thread.
struct ExportTrack {
    label: String,
    sid: Option<SidFile>,
    source: Option<String>,
    subsong: Option<u16>,
    output: Option<PathBuf>,
}

enum ExportMsg {
    Track {
        done: usize,
        total: usize,
        current: String,
        failed: usize,
        progress: ExportProgress,
    },
    Finished(ExportReport),
}

/// Normalizes playlist search text the same way the HVSC browser does: folded
/// case, underscores treated as spaces, with surrounding whitespace removed.
/// This lets `tel jeroen` find a path containing `Tel_Jeroen`.
fn normalize_playlist_search(text: &str) -> String {
    text.trim().to_lowercase().replace('_', " ")
}

/// Indices of playlist entries matching `query`, in playlist order.
///
/// Matches against both the display name and the original source path, so a
/// user can find a tune by title or by its HVSC/folder location.
fn playlist_search_indices(entries: &[playlist::PlaylistEntry], query: &str) -> Vec<usize> {
    let needle = normalize_playlist_search(query);
    if needle.is_empty() {
        return Vec::new();
    }
    entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            normalize_playlist_search(&entry.display_name).contains(&needle)
                || normalize_playlist_search(&entry.source).contains(&needle)
        })
        .map(|(index, _)| index)
        .collect()
}

/// Playlist indices that should be rendered for the current search query.
/// With no query every entry is shown; otherwise only the matches are shown.
#[cfg(test)]
fn playlist_rows_for_query(entry_count: usize, query: &str, matches: &[usize]) -> Vec<usize> {
    if query.trim().is_empty() {
        (0..entry_count).collect()
    } else {
        matches.to_vec()
    }
}

/// Turns a playlist display name into a safe SID filename for saving.
fn sid_download_filename(name: &str) -> String {
    let cleaned: String = name
        .trim()
        .chars()
        .map(|c| {
            if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim_end_matches(['.', ' ']);
    if cleaned.is_empty() {
        "tune.sid".to_string()
    } else if cleaned.to_ascii_lowercase().ends_with(".sid") {
        cleaned.to_string()
    } else {
        format!("{cleaned}.sid")
    }
}

/// Extracts the HVSC-relative SID path CSDb expects from a tune source.
///
/// Accepts plain HVSC paths as well as HTTP(S), `file://` and local paths that
/// point into the HVSC tree (`/MUSICIANS/…`, `/GAMES/…`, `/DEMOS/…`, …), and
/// drops an optional `@subsong` suffix. Purely local files such as
/// `/home/me/SIDs/Tune.sid` yield `None`, so the CSDb lookup stays hidden for
/// tunes that HVSC does not know.
fn hvsc_sid_path(source: &str) -> Option<String> {
    let normalized = source.trim().replace('\\', "/");
    let without_subsong = match normalized.rfind('@') {
        Some(at) if normalized[at + 1..].parse::<u16>().is_ok() => &normalized[..at],
        _ => normalized.as_str(),
    };
    let mut path = playlist::hvsc_relative_path(without_subsong)?;
    if let Some(end) = path.find(['?', '#']) {
        path.truncate(end);
    }
    while path.ends_with([' ', '.']) {
        path.pop();
    }
    if path.to_ascii_lowercase().ends_with(".sid") {
        Some(path)
    } else {
        None
    }
}

/// Returns the folder behind a `file://` mirror location, if it exists.
///
/// Remote HTTP(S) mirrors return `None`; header-based random filters only work
/// against a local HVSC tree.
fn local_hvsc_root(location: &str) -> Option<PathBuf> {
    let trimmed = location.trim();
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return None;
    }
    let path = trimmed.strip_prefix("file://").unwrap_or(trimmed);
    let path = PathBuf::from(path);
    path.is_dir().then_some(path)
}

/// Parses the Random List year filter: `1990`, `1985-1995`, or empty for any.
fn parse_year_range(text: &str) -> Result<Option<(u16, u16)>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let parse = |value: &str| {
        value
            .trim()
            .parse::<u16>()
            .map_err(|_| format!("“{text}” is not a year or year range"))
    };
    match text.split_once('-') {
        Some((start, end)) => {
            let (start, end) = (parse(start)?, parse(end)?);
            Ok(Some((start.min(end), start.max(end))))
        }
        None => {
            let year = parse(text)?;
            Ok(Some((year, year)))
        }
    }
}

/// Whether one SID path passes the Random List header filters.
///
/// `header_filters` lists whether any filter that needs header metadata is
/// active, so a missing index entry excludes the tune instead of leaking
/// remote-mirror results into a local-only filter.
#[allow(clippy::too_many_arguments)]
fn random_path_matches(
    path: &str,
    meta: Option<&SidMeta>,
    composer: &str,
    year: Option<(u16, u16)>,
    chips: u8,
    psid_only: bool,
    rsid_only: bool,
    video: u8,
) -> bool {
    if !composer.trim().is_empty() {
        let letter = composer.trim().to_ascii_uppercase();
        let normalized = path.replace('\\', "/").to_ascii_uppercase();
        let needle = format!("/MUSICIANS/{letter}/");
        let at_root = normalized.starts_with(&needle) || normalized.contains(&needle);
        if !at_root {
            return false;
        }
    }

    if year.is_none() && chips == 0 && !psid_only && !rsid_only && video == 0 {
        return true;
    }

    let Some(meta) = meta else {
        return false;
    };
    if let Some((start, end)) = year {
        if !meta.year.is_some_and(|year| (start..=end).contains(&year)) {
            return false;
        }
    }
    if chips != 0 && meta.chips != chips {
        return false;
    }
    if psid_only && meta.magic != "PSID" {
        return false;
    }
    if rsid_only && meta.magic != "RSID" {
        return false;
    }
    match video {
        1 if !meta.pal => return false,
        2 if meta.pal => return false,
        _ => {}
    }
    true
}

/// Whether a tune source can be downloaded again from an HVSC mirror.
///
/// Local files and local HVSC folder roots are deliberately excluded: the
/// bytes are already on disk, so the "Download current SID file" buttons are
/// hidden for those tunes. Legacy HVSC-relative playlist sources are counted
/// only when the configured mirror is itself a remote HTTP(S) location.
fn sid_source_is_from_hvsc_mirror(source: Option<&str>, mirror_location: &str) -> bool {
    let Some(source) = source else {
        return false;
    };
    let source = source.trim();
    if source.starts_with("http://") || source.starts_with("https://") {
        return true;
    }
    let has_windows_drive = source.as_bytes().get(1).is_some_and(|byte| *byte == b':')
        && source
            .as_bytes()
            .get(2)
            .is_some_and(|byte| matches!(byte, b'/' | b'\\'));
    if source.starts_with("file://") || source.starts_with("\\\\") || has_windows_drive {
        return false;
    }
    // A leading `/MUSICIANS/…` is the legacy HVSC path format on every
    // platform, so it must not be mistaken for a Unix absolute local file.
    playlist::hvsc_relative_path(source).is_some()
        && (mirror_location.starts_with("http://") || mirror_location.starts_with("https://"))
}

/// Where the in-app update flow currently is. The release itself is kept
/// separately in [`SidcraftApp::update_release`] so retries do not lose it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdatePhase {
    /// Nothing has been checked in this session.
    Idle,
    /// GitHub is being asked for the newest stable release.
    Checking,
    /// A newer release is waiting for the user to start the download.
    Available,
    /// The asset is being written to the Downloads folder.
    Downloading { received: u64, total: Option<u64> },
    /// Cancelled an active download; the worker is winding down.
    Cancelling,
    /// The verified file is on disk and can be installed.
    Ready(PathBuf),
    /// The check finished and this build is the current stable release.
    UpToDate,
    /// Asking GitHub failed.
    CheckFailed(String),
    /// Downloading or verifying the asset failed.
    DownloadFailed(String),
}

enum UpdateAsyncMsg {
    Checked(Result<Option<ReleaseInfo>, String>),
    Progress { received: u64, total: Option<u64> },
    Downloaded { release: ReleaseInfo, path: PathBuf },
    Cancelled,
    DownloadFailed(String),
}

struct SidLoadMsg {
    generation: u64,
    sid: SidFile,
    song: u16,
    source: Option<String>,
    result: Result<Player, PlayerError>,
}

pub struct SidcraftApp {
    player: SharedPlayer,
    sid_file: SidFile,
    current_song: u16,
    total_songs: u16,
    paused: bool,
    chip_models: Vec<ChipModel>,
    selected_sid: usize,
    sample_rate: u32,
    sampling_method: SamplingMethod,
    ekv_filter: bool,

    // Audio stream handle
    _stream: Option<cpal::Stream>,
    audio_fill: engine::audio::SharedAudioFill,
    audio_device_id: String,
    audio_device_check_at: Instant,
    /// Kokoro DJ announcer; enabled by default and driven by Settings.
    dj: engine::dj::DjController,

    // Visuals
    vu_meter: VuMeter,
    voice_scopes: VoiceScopes,
    /// FFT spectrum analyser for the Spectrum and Spectrogram views.
    spectrum: Spectrum,
    /// Scrolling spectrum columns for the waterfall view.
    spectrogram: Spectrogram,
    /// Newest mixed output samples for the oscilloscope.
    audio_samples: Vec<f32>,
    /// Piano-roll history per voice.
    note_history: Vec<Vec<NoteSample>>,
    /// Pitch-graph and heat-map history, fed by the emulation thread.
    viz_hub: crate::viz::VizHub,
    viz_rx: std::sync::mpsc::Receiver<crate::viz::WriteEvent>,
    viz_tx: SyncSender<crate::viz::WriteEvent>,
    /// Pitch-graph view settings (window, range, voice visibility).
    pitch_view: crate::viz::pitch::PitchView,
    /// Heat-map view settings (texture cache).
    heat_view: crate::viz::heatmap::HeatMapView,
    /// Inclusive address range of the loaded tune, for the heat map.
    viz_tune_range: Option<(u16, u16)>,
    /// Last `Player::viz_generation` seen, to clear history on song changes.
    viz_generation: u64,
    /// Current register state per voice.
    voice_infos: Vec<VoiceInfo>,
    /// Current filter configuration per SID chip.
    filter_infos: Vec<FilterInfo>,
    /// Cached log-spaced frequency grid for the Filter visualizer.
    filter_curve_grid: Vec<(f32, f32)>,
    filter_curve_grid_width: usize,
    /// Last written value of every SID register, for the register viewer.
    registers: Vec<[u8; 25]>,
    /// Previous frame's registers, used to highlight fresh writes.
    registers_prev: Vec<[u8; 25]>,
    /// ADSR stage history per voice.
    envelope_states: Vec<Vec<u8>>,
    /// Raw envelope curves used by the ADSR view.
    envelope_curves: Vec<Vec<f32>>,
    /// Per-voice mute switches mirrored from the player for the mixer UI.
    pub voice_mutes: Vec<bool>,
    /// Reusable buffer for per-frame voice envelope levels.
    voice_levels_buf: Vec<u8>,
    /// Cached GPU texture for the spectrogram waterfall display.
    spectrogram_texture: Option<egui::TextureHandle>,
    /// Reusable pixel buffer for the spectrogram waterfall display.
    spectrogram_pixels: Vec<egui::Color32>,
    /// Row count corresponding to `spectrogram_pixels`.
    spectrogram_rows: usize,
    /// Set whenever a new column is pushed to `spectrogram`.
    spectrogram_dirty: bool,
    /// Cached GPU texture for the plasma demo effect.
    plasma_texture: Option<egui::TextureHandle>,
    /// Reusable pixel buffer for the plasma demo effect.
    plasma_pixels: Vec<egui::Color32>,
    /// Cached tiling texture for the checkerboard demo effect.
    checker_texture: Option<egui::TextureHandle>,
    /// Reusable scratch buffer for polyline visualisers (scope, oscilloscope, ADSR, filter).
    viz_points_scratch: Vec<egui::Pos2>,
    /// Cached active player background texture so unused backgrounds can be freed.
    cached_player_bg: Option<(PlayerBgImage, egui::TextureHandle)>,
    /// Cached filter curve points per chip to skip recomputing when parameters match.
    filter_curve_cache: Vec<((u16, u8, bool, bool, bool, u32, usize), Vec<egui::Pos2>)>,

    // Song timing
    song_elapsed: Duration,
    song_resumed_at: Instant,
    song_timeout: Duration,
    default_timeout: Duration,

    // Seeking (runs off the UI thread because SID has no random access)
    seek_cancel: Arc<AtomicBool>,
    seek_gen: Arc<AtomicU64>,
    seek_tx: Sender<u64>,
    seek_rx: Receiver<u64>,
    seek_target: Duration,
    pub seeking: bool,
    sid_load_tx: Sender<SidLoadMsg>,
    sid_load_rx: Receiver<SidLoadMsg>,
    sid_load_generation: u64,
    sid_load_cancel: Arc<AtomicBool>,
    repaint_ctx: egui::Context,
    pub current_source: Option<String>,
    pub volume: Arc<AtomicU32>,
    pub muted: Arc<AtomicBool>,
    /// Gain applied to the final mix during the last two seconds of a long track.
    track_fade: Arc<AtomicU32>,

    // Playlist
    playlist: Playlist,
    playlist_path: PathBuf,
    selected_playlist_idx: usize,
    /// Row being dragged in the playlist view, for drag-to-reorder.
    playlist_drag_from: Option<usize>,
    /// Scroll the selected playlist row into view on the next render.
    playlist_scroll_to_selected: bool,
    /// Text filter for the playlist track list.
    pub playlist_search: String,
    /// Cursor within the current search matches.
    playlist_search_match: usize,
    /// Cached `(query, playlist_revision, matches)` for `playlist_search_matches`.
    playlist_search_cache: (String, u64, Vec<usize>),
    /// Incremented whenever `playlist` is modified, to invalidate search cache.
    playlist_revision: u64,
    playlist_files: Vec<PathBuf>,
    pub show_new_playlist: bool,
    pub new_playlist_name: String,
    new_playlist_error: Option<String>,
    new_playlist_from_hvsc_results: bool,
    pub show_add_current_playlist_dialog: bool,
    pub add_current_playlist_selected: Option<PathBuf>,
    pub add_current_playlist_name: String,
    pub add_current_playlist_error: Option<String>,
    pub show_rename_playlist: bool,
    pub rename_playlist_name: String,
    rename_playlist_error: Option<String>,
    pub confirm_action: Option<ConfirmAction>,
    /// Progress of the "download all playlist SID files" worker, shown in a dialog.
    pub playlist_download: PlaylistDownloadProgress,
    /// Receives updates from the batch download worker while it is running.
    playlist_download_rx: Option<Receiver<PlaylistDownloadMsg>>,
    /// Progress of the Kokoro-82M model download started from Settings.
    pub dj_download: ModelDownloadProgress,
    /// Receives per-file and per-byte progress from the model download worker.
    dj_download_rx: Option<Receiver<ModelDownloadProgress>>,
    /// Progress of the full HVSC archive download and extraction.
    pub hvsc_download: HvscDownloadProgress,
    /// Receives download and extraction progress from the HVSC worker.
    hvsc_download_rx: Option<Receiver<HvscDownloadProgress>>,

    // Playback behaviour
    pub shuffle: bool,
    pub repeat_mode: RepeatMode,

    // Playlist sleep timer
    pub show_sleep_timer_dialog: bool,
    pub sleep_timer_mode: SleepTimerMode,
    pub sleep_timer_action: SleepTimerAction,
    pub sleep_timer_hours: u32,
    pub sleep_timer_minutes: u32,
    pub sleep_timer_seconds: u32,
    pub sleep_timer_date: String,
    pub sleep_timer_time: String,
    pub sleep_timer_deadline: Option<Instant>,
    pub sleep_timer_error: Option<String>,

    // HVSC Browser
    hvsc_browser: HvscBrowser,
    hvsc_search_query: String,
    hvsc_search_results: Vec<String>,
    hvsc_search_selected: usize,
    hvsc_advanced_search: bool,
    hvsc_advanced_search_completed: bool,
    hvsc_search_error: Option<String>,
    hvsc_loading: bool,
    hvsc_async_tx: Sender<HvscAsyncMsg>,
    hvsc_async_rx: Receiver<HvscAsyncMsg>,
    /// Incremented whenever the selected mirror changes so in-flight results
    /// from the previous mirror can be ignored.
    hvsc_generation: Arc<AtomicU64>,

    // CSDb "Releases using this SID" lookup
    csdb_releases: Option<CsdbReleasesDialog>,
    csdb_async_tx: Sender<CsdbAsyncMsg>,
    csdb_async_rx: Receiver<CsdbAsyncMsg>,
    csdb_generation: Arc<AtomicU64>,
    release_artwork_tx: Sender<ReleaseArtworkMsg>,
    release_artwork_rx: Receiver<ReleaseArtworkMsg>,
    release_artwork_generation: u64,
    release_artwork_lookup_key: Option<String>,
    release_artwork_resolved: bool,
    release_artwork_retry_at: Instant,
    pub release_artwork_texture: Option<(String, egui::TextureHandle)>,
    pub release_artwork_reveal_started_at: Option<Instant>,
    pub release_artwork_reveal_order: Vec<usize>,

    // Random List panel
    random_playlist_name: String,
    random_track_count: u32,
    random_collections: HvscCollectionFilter,
    random_list_error: Option<String>,
    /// Summary of a freshly created random playlist, shown in a confirmation
    /// dialog. Pressing "Ok" reveals the Playlist view.
    random_list_result: Option<String>,
    /// Result of the last multi-file drag-and-drop, shown in a dialog.
    drop_report: Option<DropReport>,

    // Update check and in-app download
    pub update_phase: UpdatePhase,
    /// Newest release returned by GitHub, kept for retries and the dialog.
    pub update_release: Option<ReleaseInfo>,
    /// True when the current check was started by the user, so the result is
    /// also reported in the status bar and the About window.
    pub update_manual: bool,
    /// The startup check runs once per session.
    update_checked_once: bool,
    /// When the automatic check should run; set on the first frame.
    update_auto_at: Option<Instant>,
    update_async_tx: Sender<UpdateAsyncMsg>,
    update_async_rx: Receiver<UpdateAsyncMsg>,
    update_cancel: Arc<AtomicBool>,
    pub show_update_dialog: bool,

    // Shell state
    pub view: View,
    pub theme_pref: theme::ThemePreference,
    /// User-chosen highlight hue, applied to every accent token.
    pub accent: theme::AccentColor,
    applied_theme: Option<(theme::ThemeKind, theme::AccentColor)>,
    /// Shared theme flag for the remote control web UI.
    pub theme_signal: control::ThemeSignal,
    /// Last title sent to the OS title bar, so it is only updated on change.
    window_title: String,
    /// Native handle used to apply OS-level mini-player opacity.
    #[cfg(not(target_arch = "wasm32"))]
    window_handle: Option<raw_window_handle::RawWindowHandle>,
    /// Last alpha actually sent to the OS, to avoid redundant Win32 calls.
    #[cfg(not(target_arch = "wasm32"))]
    last_window_alpha: Option<u8>,
    /// OS media session (SMTC / MPRIS / Now Playing) for media keys and overlay.
    media_session: crate::media::MediaSession,
    pub viz_mode: VizMode,
    /// Last measured height of the player card, used to centre it vertically.
    player_card_height: f32,
    /// Erase/type animation for the player panel's last announcement.
    pub dj_announce_anim: DjAnnounceAnimation,
    /// Timestamp when the current track's STIL comment marquee started.
    pub stil_marquee_started_at: Instant,
    /// Pre-formatted STIL marquee text (`"title, comment"` or `"comment"`),
    /// refreshed only when the track or STIL database changes.
    pub cached_stil_marquee_text: Option<String>,
    pub cached_mystil_marquee_text: Option<String>,
    pub mystil_marquee_started_at: Instant,
    pub left_open: bool,
    pub right_open: bool,
    /// Frameless compact player; the shell is hidden while it is active.
    mini_mode: bool,
    /// Mini-player window opacity, applied to its framebuffer on all platforms.
    pub mini_opacity: f32,
    /// Background opacity for CSDb release artwork (0.0 - 1.0).
    pub artwork_opacity: f32,
    /// Background opacity for SID chip markings (0.0 - 1.0).
    pub marking_opacity: f32,
    /// Whether the animated background behind the player card is enabled.
    pub player_bg_enabled: bool,
    /// Opacity of the animated player background (0.05 - 0.25).
    pub player_bg_opacity: f32,
    /// Selected animated player background image.
    pub player_bg_image: PlayerBgImage,
    /// Bouncing-ball UV animation state for the player background.
    pub player_bg_anim: PlayerBgAnimation,
    /// Open in mini mode on the first rendered frame, then clear the request.
    mini_start_pending: bool,
    /// Open directly in the mini player on every launch.
    pub start_in_mini: bool,
    /// Full-shell geometry saved when the mini player was entered.
    mini_restore: Option<MiniRestore>,
    /// Geometry just sent to the OS while switching between mini and full.
    /// Until it lands (or a short grace period passes) the viewport still
    /// reports the old mode's bounds, so geometry recording is suspended.
    pending_geometry: Option<PendingGeometry>,
    pub show_about: bool,
    pub global_search: String,
    config: Config,

    // Ratings, play history and metadata
    library: Library,
    cached_stats: Option<engine::stats::Stats>,
    stats_panel: ui::stats::StatsPanel,
    /// Parsed SIDId signatures, loaded the first time a tune is inspected.
    sidid: Option<SidIdDb>,
    /// Playroutine identified for the currently loaded SID.
    active_player_name: Option<String>,
    /// Header metadata for a local HVSC folder, used by the random filters.
    sid_meta_index: Option<Arc<SidMetaIndex>>,
    /// STIL comment shown in a modal dialog, when the user asks for it.
    pub stil_comment: Option<StilCommentDialog>,
    pub my_stil: MyStil,
    my_stil_search: String,
    my_stil_load_error: Option<String>,
    pub my_stil_editor: Option<MyStilEditor>,
    last_mystil_scroll_target: Option<(String, u16)>,
    pub pending_mystil_delete: Option<(String, u16)>,
    pending_mystil_seek: Option<u64>,
    /// Random List filters that need a local HVSC folder to answer.
    pub random_composer: String,
    pub random_year: String,
    pub random_chip_filter: u8,
    pub random_format_psid: bool,
    pub random_format_rsid: bool,
    pub random_video: u8,

    // UI state
    pub show_hvsc_mirror_editor: bool,
    pub hvsc_mirror_editor: HvscMirrorEditor,
    pub hvsc_mirror_editor_error: Option<String>,
    pub status_message: String,
    status_timer: Instant,
    /// Window geometry changed and still needs to be written to the config.
    geometry_dirty: bool,
    /// Last time the geometry was persisted (throttles resize writes).
    geometry_saved_at: Option<Instant>,
    /// When set, playback is waiting for a 1s gap before advancing to the next track.
    track_gap_until: Option<Instant>,

    // Export panel
    pub export_settings: ExportSettings,
    pub export_job: ExportJob,
    pub export_tab: ExportTab,
    pub export_output_dir: Option<PathBuf>,
    pub export_last_path: Option<PathBuf>,
    /// SID file chosen on the "From file" tab.
    pub export_file_path: Option<PathBuf>,
    pub export_file_sid: Option<SidFile>,
    pub export_file_subsong: u16,
    pub export_file_error: Option<String>,
    /// Playlist chosen on the "Playlist" tab and its cached entries.
    pub export_playlist_path: Option<PathBuf>,
    pub export_playlist_entries: Vec<playlist::PlaylistEntry>,
    pub export_playlist_error: Option<String>,
    /// Receives per-track progress while an export job runs.
    export_job_rx: Option<Receiver<ExportMsg>>,
    /// Network player handle for WebSocket remote control & state sync.
    player_handle: player::PlayerHandle,
    /// Tokio runtime handle and server configuration for on-demand stream/control servers.
    rt_handle: tokio::runtime::Handle,
    server_config: Arc<config::ServerConfig>,
    audio_broadcast: audio::mixer::AudioBroadcast,
    stream_task: Option<(tokio::sync::watch::Sender<bool>, tokio::task::JoinHandle<()>)>,
    control_task: Option<(tokio::sync::watch::Sender<bool>, tokio::task::JoinHandle<()>)>,
    mdns_daemon: Option<mdns_sd::ServiceDaemon>,
    pub stream_error: Option<String>,
    pub control_error: Option<String>,
    /// Connect panel state: ports, detected LAN IP, active tab, and cached QR textures.
    pub stream_port: u16,
    pub control_port: u16,
    pub connect_tab: ConnectTab,
    pub settings_tab: SettingsTab,
    pub lan_ip: String,
    pub qr_stream_tex: Option<(String, egui::TextureHandle)>,
    pub qr_control_tex: Option<(String, egui::TextureHandle)>,
}

/// Detects the primary local LAN IPv4 address using a non-sending UDP socket
/// connect probe, falling back to `127.0.0.1` when offline.
pub fn detect_lan_ip() -> String {
    if let Ok(socket) = std::net::UdpSocket::bind("0.0.0.0:0") {
        if socket.connect("8.8.8.8:80").is_ok() {
            if let Ok(addr) = socket.local_addr() {
                let ip = addr.ip();
                if !ip.is_loopback() && !ip.is_unspecified() {
                    return ip.to_string();
                }
            }
        }
    }
    "127.0.0.1".to_string()
}

fn default_playlist_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("sidcraft")
        .join("playlist.m3u")
}

/// Creates the default playlist when it is missing and returns its path.
/// A fresh install therefore always has a playlist in the library, even when
/// another playlist is selected.
fn ensure_default_playlist(dir: &Path) -> PathBuf {
    let path = dir.join("Default.m3u");
    if !path.is_file() {
        let _ = Playlist::empty().save(&path);
    }
    path
}

/// Resolves the playlist library at startup.
///
/// Older versions kept a single `playlist.m3u` next to the config file. It is
/// copied (never moved) into `playlists/Default.m3u` so the user's tracks are
/// preserved while the app moves to a playlist library. The playlist recorded
/// in the config wins when it still exists.
fn startup_playlist(config: &Config) -> (Playlist, PathBuf) {
    let dir = playlist::playlists_dir();
    let _ = fs::create_dir_all(&dir);

    let legacy = default_playlist_path();
    let default_path = dir.join("Default.m3u");
    if legacy.is_file() && !default_path.exists() {
        match Playlist::load(&legacy) {
            Ok(playlist) => {
                let _ = playlist.save(&default_path);
            }
            Err(_) => {
                let _ = fs::copy(&legacy, &default_path);
            }
        }
    }
    let _ = ensure_default_playlist(&dir);

    // The default playlist now always exists, so a stale config entry can
    // safely fall back to it instead of creating a file elsewhere.
    let active = config
        .active_playlist
        .as_ref()
        .map(PathBuf::from)
        .filter(|path| path.is_file())
        .unwrap_or(default_path);

    let playlist = Playlist::load(&active).unwrap_or_else(|_| Playlist::empty());
    (playlist, active)
}

/// Loads the playlist entry remembered by the resume setting, falling back to
/// the first entry. Only the track is restored, not the exact playback offset.
fn startup_playlist_tune(
    config: &Config,
    playlist: &Playlist,
    mirror_location: &str,
) -> (SidFile, u16, Option<String>) {
    let index = config
        .last_playlist_index
        .filter(|index| *index < playlist.len())
        .unwrap_or(0);
    let Some(entry) = playlist
        .entries
        .get(index)
        .or_else(|| playlist.entries.first())
    else {
        return (SidFile::silent(), 1, None);
    };
    match entry.load_with_mirror(mirror_location) {
        Ok(sid) => {
            let song = entry
                .subsong
                .or_else(|| {
                    (config.last_playlist_index == Some(index))
                        .then_some(config.last_subsong)
                        .flatten()
                })
                .unwrap_or(sid.start_song);
            (sid, song, Some(entry.source.clone()))
        }
        Err(_) => (SidFile::silent(), 1, None),
    }
}

impl SidcraftApp {
    /// macOS renders the native title bar through the window's alpha channel,
    /// so a transparent viewport makes it see-through. The alpha buffer is still
    /// required for the mini player's opacity, hence toggle the OS window
    /// transparency around mode switches instead of removing it at creation.
    #[cfg(target_os = "macos")]
    fn set_macos_window_transparency(ctx: &egui::Context, transparent: bool) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Transparent(transparent));
    }

    pub fn new(
        cc: &eframe::CreationContext<'_>,
        startup_path: Option<PathBuf>,
        audio_broadcast: audio::mixer::AudioBroadcast,
        player_handle: player::PlayerHandle,
        rt_handle: tokio::runtime::Handle,
        server_config: Arc<config::ServerConfig>,
        theme_signal: control::ThemeSignal,
    ) -> Self {
        let ctx = cc.egui_ctx.clone();
        // Keep the full shell's title bar opaque on macOS. The viewport itself
        // stays transparent so the frameless mini player can still fade.
        #[cfg(target_os = "macos")]
        Self::set_macos_window_transparency(&ctx, false);
        player_handle.set_egui_ctx(ctx.clone());
        startup::set_wakeup(move || ctx.request_repaint());
        let config = Config::load();
        let library = Library::load();
        let active_mirror_location = config.active_hvsc_mirror().location.clone();
        // Remembered filter model: 6581 chips use the EKV transistor model
        // when the user turned it on in Settings or the player panel.
        let ekv_filter = config.ekv_filter;

        let mut startup_error = None;
        let my_stil_path = playlist::playlists_dir().join("MySTIL.json");
        let (my_stil, my_stil_load_error) = if my_stil_path.is_file() {
            match MyStil::load(&my_stil_path) {
                Ok(notes) => (notes, None),
                Err(error) => {
                    let message = format!("Could not load MySTIL.json: {error}");
                    startup_error = Some(message.clone());
                    (MyStil::default(), Some(message))
                }
            }
        } else {
            (MyStil::default(), None)
        };
        // The library always contains a Default playlist, and the optional
        // Favourite Top 100 file follows the saved setting before it is listed.
        if let Err(_e) = favourites::sync(config.show_favourite_top_100, &active_mirror_location) {
            // eprintln!("Could not update favourite playlist: {_e}");
        }
        let (mut playlist, mut playlist_path) = startup_playlist(&config);

        // A file named by the OS ("Open with", Finder, a file manager or the
        // shell) wins over the saved playlist. An M3U becomes the active
        // playlist; a SID is played directly and leaves the playlist alone.
        if let Some(path) = startup_path
            .as_deref()
            .filter(|path| startup::is_playlist(path))
        {
            match Playlist::load(path) {
                Ok(loaded) => {
                    playlist = loaded;
                    playlist_path = path.to_path_buf();
                }
                Err(e) => {
                    startup_error =
                        Some(format!("Could not open playlist {}: {e}", path.display()));
                }
            }
        }

        let mut playlist_files = playlist::list_playlists();
        if !playlist_files.contains(&playlist_path) && playlist_path.is_file() {
            playlist_files.push(playlist_path.clone());
        }

        let (sid_file, initial_song, initial_source) =
            match startup_path.as_deref().filter(|path| startup::is_sid(path)) {
                Some(path) => match SidFile::load(path) {
                    Ok(sid) => {
                        let song = sid.start_song;
                        let source = path.to_string_lossy().to_string();
                        (sid, song, Some(source))
                    }
                    Err(e) => {
                        startup_error = Some(format!(
                            "Could not open {}: {e}; continuing with the playlist",
                            path.display()
                        ));
                        startup_playlist_tune(&config, &playlist, &active_mirror_location)
                    }
                },
                None => startup_playlist_tune(&config, &playlist, &active_mirror_location),
            };

        let audio = match AudioOutput::probe() {
            Ok(a) => a,
            Err(e) => {
                // eprintln!("Audio probe error: {e}");
                panic!("Failed to probe audio device: {e}");
            }
        };
        let sample_rate = audio.sample_rate;
        let audio_device_id = audio.device_id().to_string();
        let sampling_method = SamplingMethod::ResampleTwoPass;

        // The DJ renderer is independent of the SID emulator: it loads Kokoro
        // on a worker thread and mixes finished clips into the same cpal
        // stream.
        let dj = engine::dj::DjController::new(
            sample_rate,
            config.dj_enabled,
            config
                .dj_model_path
                .as_ref()
                .map(|path| PathBuf::from(path.as_str())),
            config.dj_voice.clone(),
            config.dj_speed,
            config.dj_music_volume,
            config.dj_language.clone(),
        );
        let dj_mixer = dj.mixer();
        let dj_speaking = dj.speaking_flag();

        // Start with a silent player so the startup tune's init routine is
        // prepared asynchronously by `load_sid_direct`.
        let silent_sid = SidFile::silent();
        let player_options = PlayerOptions {
            video_standard: config.video_standard_override(),
            pan_positions: config.pan_positions(silent_sid.sid_count()),
            pan_from_file: false,
        };
        let player = engine::player::create_shared_player_with_options(
            &silent_sid,
            1,
            sample_rate,
            None,
            sampling_method,
            player_options,
        )
        .expect("silent player creation failed");

        let chip_models = lock_player(&player).chip_models().to_vec();
        let sid_count = chip_models.len();

        let player_audio = Arc::clone(&player);
        let volume_state = Arc::new(AtomicU32::new(config.volume.to_bits()));
        let muted_state = Arc::new(AtomicBool::new(false));
        let track_fade = Arc::new(AtomicU32::new(1.0f32.to_bits()));
        let vol_handle = Arc::clone(&volume_state);
        let muted_handle = Arc::clone(&muted_state);
        let fade_handle = Arc::clone(&track_fade);
        let voice_active_audio = Arc::clone(&player_handle.voice_active);
        let mut pcm_mixer = audio_broadcast.create_mixer(sample_rate);
        let mut dj_mono = Vec::<f32>::new();
        let mut dj_before = Vec::<f32>::new();
        let audio_fill: engine::audio::SharedAudioFill = Arc::new(std::sync::Mutex::new(Box::new(
            move |left: &mut [f32], right: &mut [f32]| {
                let frames = left.len().min(right.len());
                let mut paused = true;
                if let Some(mut p) = try_lock_player(&player_audio) {
                    paused = p.is_paused();
                    p.fill_buffer_stereo(left, right);
                } else {
                    left[..frames].fill(0.0);
                    right[..frames].fill(0.0);
                }
                // Mix the mono DJ voice over the music. The mixer ducks the SID
                // output while it speaks; the resulting mono delta is applied to
                // both stereo channels so the per-SID panning is preserved.
                let mut speaking = false;
                if dj_speaking.load(Ordering::Acquire) {
                    if let Ok(mut mixer) = dj_mixer.try_lock() {
                        if mixer.is_speaking() {
                            dj_mono.resize(frames, 0.0);
                            dj_before.resize(frames, 0.0);
                            for frame in 0..frames {
                                let mono = (left[frame] + right[frame]) * 0.5;
                                dj_before[frame] = mono;
                                dj_mono[frame] = mono;
                            }
                            mixer.mix(&mut dj_mono, paused);
                            for frame in 0..frames {
                                let delta = dj_mono[frame] - dj_before[frame];
                                left[frame] = (left[frame] + delta).clamp(-0.999_5, 0.999_5);
                                right[frame] = (right[frame] + delta).clamp(-0.999_5, 0.999_5);
                            }
                            speaking = mixer.is_speaking();
                        }
                    }
                }
                voice_active_audio.store(speaking, Ordering::Relaxed);
                let fade = f32::from_bits(fade_handle.load(Ordering::Relaxed));
                let vol = if muted_handle.load(Ordering::SeqCst) {
                    0.0
                } else {
                    f32::from_bits(vol_handle.load(Ordering::Relaxed)) * fade
                };
                if vol != 1.0 {
                    for sample in left[..frames].iter_mut() {
                        *sample *= vol;
                    }
                    for sample in right[..frames].iter_mut() {
                        *sample *= vol;
                    }
                }
                // Broadcast mixed stereo s16le PCM to HTTP stream listeners without blocking.
                pcm_mixer.push_stereo(left, right);
            },
        )));
        let stream = match audio.start_shared(Arc::clone(&audio_fill)) {
            Ok(s) => Some(s),
            Err(e) => {
                eprintln!("Audio start error: {e}");
                None
            }
        };

        let mut hvsc_browser = HvscBrowser::new(&active_mirror_location);
        hvsc_browser.load_stil();

        let (hvsc_async_tx, hvsc_async_rx) = channel();
        let (csdb_async_tx, csdb_async_rx) = channel();
        let (release_artwork_tx, release_artwork_rx) = channel();
        let (seek_tx, seek_rx) = channel();
        let (sid_load_tx, sid_load_rx) = channel();
        let (update_async_tx, update_async_rx) = channel();
        let hvsc_generation = Arc::new(AtomicU64::new(0));
        let csdb_generation = Arc::new(AtomicU64::new(0));

        // Initial fetch of HVSC root directory
        let tx = hvsc_async_tx.clone();
        let browser_clone = hvsc_browser.clone();
        let root_path = browser_clone.current_path.clone();
        std::thread::spawn(move || match browser_clone.list() {
            Ok(entries) => {
                let _ = tx.send(HvscAsyncMsg::EntriesLoaded {
                    generation: 0,
                    path: root_path,
                    entries,
                });
            }
            Err(e) => {
                let _ = tx.send(HvscAsyncMsg::Error {
                    generation: 0,
                    message: e.to_string(),
                });
            }
        });

        // Visualiser write channel. It is bounded and the emulation thread only
        // ever uses `try_send`, so a slow UI can drop events but never stall
        // the audio callback.
        let (viz_tx, viz_rx) = std::sync::mpsc::sync_channel(crate::viz::CHANNEL_CAPACITY);
        let (viz_clock, viz_cpf) = {
            let mut p = lock_player(&player);
            p.attach_viz_channel(Some(viz_tx.clone()));
            (f64::from(p.clock_hz()), u64::from(p.cycles_per_frame()))
        };

        let mut app = Self {
            player,
            sid_file: SidFile::silent(),
            current_song: initial_song,
            total_songs: 1,
            paused: false,
            chip_models,
            selected_sid: 0,
            sample_rate,
            sampling_method,
            ekv_filter,
            _stream: stream,
            audio_fill,
            audio_device_id,
            audio_device_check_at: Instant::now() + Duration::from_secs(2),
            dj,
            vu_meter: VuMeter::with_voice_count(sid_count * 3),
            voice_scopes: VoiceScopes::with_voice_count(sid_count * 3),
            spectrum: Spectrum::new(),
            spectrogram: Spectrogram::new(),
            audio_samples: Vec::new(),
            note_history: Vec::new(),
            viz_hub: crate::viz::VizHub::new(viz_clock, viz_cpf),
            viz_rx,
            viz_tx,
            pitch_view: crate::viz::pitch::PitchView::default(),
            heat_view: crate::viz::heatmap::HeatMapView::default(),
            viz_tune_range: None,
            viz_generation: 0,
            voice_infos: Vec::new(),
            filter_infos: Vec::new(),
            filter_curve_grid: Vec::new(),
            filter_curve_grid_width: 0,
            registers: Vec::new(),
            registers_prev: Vec::new(),
            envelope_states: Vec::new(),
            envelope_curves: Vec::new(),
            voice_mutes: vec![false; sid_count * 3],
            voice_levels_buf: Vec::with_capacity(sid_count * 3),
            spectrogram_texture: None,
            spectrogram_pixels: Vec::new(),
            spectrogram_rows: 0,
            spectrogram_dirty: false,
            plasma_texture: None,
            plasma_pixels: Vec::new(),
            checker_texture: None,
            viz_points_scratch: Vec::new(),
            cached_player_bg: None,
            filter_curve_cache: Vec::new(),
            song_elapsed: Duration::ZERO,
            song_resumed_at: Instant::now(),
            song_timeout: Duration::from_secs(180),
            default_timeout: Duration::from_secs(180),
            seek_cancel: Arc::new(AtomicBool::new(false)),
            seek_gen: Arc::new(AtomicU64::new(0)),
            seek_tx,
            seek_rx,
            seek_target: Duration::ZERO,
            seeking: false,
            sid_load_tx,
            sid_load_rx,
            sid_load_generation: 0,
            sid_load_cancel: Arc::new(AtomicBool::new(true)),
            repaint_ctx: cc.egui_ctx.clone(),
            current_source: None,
            volume: Arc::clone(&volume_state),
            muted: Arc::clone(&muted_state),
            track_fade,
            playlist,
            playlist_path,
            selected_playlist_idx: 0,
            playlist_drag_from: None,
            playlist_scroll_to_selected: false,
            playlist_search: String::new(),
            playlist_search_match: 0,
            playlist_search_cache: (String::new(), 0, Vec::new()),
            playlist_revision: 1,
            playlist_files,
            show_new_playlist: false,
            new_playlist_name: String::new(),
            new_playlist_error: None,
            new_playlist_from_hvsc_results: false,
            show_add_current_playlist_dialog: false,
            add_current_playlist_selected: None,
            add_current_playlist_name: String::new(),
            add_current_playlist_error: None,
            show_rename_playlist: false,
            rename_playlist_name: String::new(),
            rename_playlist_error: None,
            confirm_action: None,
            playlist_download: PlaylistDownloadProgress::Idle,
            playlist_download_rx: None,
            dj_download: ModelDownloadProgress::Idle,
            dj_download_rx: None,
            hvsc_download: HvscDownloadProgress::Idle,
            hvsc_download_rx: None,
            shuffle: false,
            repeat_mode: RepeatMode::Off,
            show_sleep_timer_dialog: false,
            sleep_timer_mode: SleepTimerMode::Duration,
            sleep_timer_action: SleepTimerAction::StopPlayback,
            sleep_timer_hours: 0,
            sleep_timer_minutes: 30,
            sleep_timer_seconds: 0,
            sleep_timer_date: Local::now().format("%Y-%m-%d").to_string(),
            sleep_timer_time: (Local::now() + chrono::Duration::minutes(30))
                .format("%H:%M")
                .to_string(),
            sleep_timer_deadline: None,
            sleep_timer_error: None,
            hvsc_browser,
            hvsc_search_query: String::new(),
            hvsc_search_results: Vec::new(),
            hvsc_search_selected: 0,
            hvsc_advanced_search: false,
            hvsc_advanced_search_completed: false,
            hvsc_search_error: None,
            hvsc_loading: true,
            hvsc_async_tx,
            hvsc_async_rx,
            hvsc_generation,
            csdb_releases: None,
            csdb_async_tx,
            csdb_async_rx,
            csdb_generation,
            release_artwork_tx,
            release_artwork_rx,
            release_artwork_generation: 0,
            release_artwork_lookup_key: None,
            release_artwork_resolved: false,
            release_artwork_retry_at: Instant::now(),
            release_artwork_texture: None,
            release_artwork_reveal_started_at: None,
            release_artwork_reveal_order: Vec::new(),
            random_playlist_name: String::new(),
            random_track_count: 25,
            random_collections: HvscCollectionFilter::default(),
            random_list_error: None,
            random_list_result: None,
            drop_report: None,
            update_phase: UpdatePhase::Idle,
            update_release: None,
            update_manual: false,
            update_checked_once: false,
            update_auto_at: None,
            update_async_tx,
            update_async_rx,
            update_cancel: Arc::new(AtomicBool::new(false)),
            show_update_dialog: false,
            view: View::Home,
            theme_pref: match config.theme.as_str() {
                "light" => theme::ThemePreference::Light,
                "dark" => theme::ThemePreference::Dark,
                _ => theme::ThemePreference::System,
            },
            accent: theme::AccentColor::from_config(&config.accent_color),
            applied_theme: None,
            theme_signal,
            window_title: "SidCraft".to_string(),
            #[cfg(not(target_arch = "wasm32"))]
            window_handle: None,
            #[cfg(not(target_arch = "wasm32"))]
            last_window_alpha: None,
            media_session: crate::media::MediaSession::new(),
            viz_mode: VizMode::from_config(&config.viz_mode),
            player_card_height: 520.0,
            dj_announce_anim: DjAnnounceAnimation::default(),
            stil_marquee_started_at: Instant::now(),
            cached_stil_marquee_text: None,
            cached_mystil_marquee_text: None,
            mystil_marquee_started_at: Instant::now(),
            left_open: config.left_panel,
            right_open: config.right_panel,
            mini_mode: false,
            mini_opacity: config.mini_opacity.clamp(0.25, 1.0),
            artwork_opacity: config.artwork_opacity.clamp(0.0, 1.0),
            marking_opacity: config.marking_opacity.clamp(0.0, 1.0),
            player_bg_enabled: config.player_bg_enabled,
            player_bg_opacity: config.player_bg_opacity.clamp(0.05, 0.25),
            player_bg_image: PlayerBgImage::from_config(&config.player_bg_image),
            player_bg_anim: PlayerBgAnimation::default(),
            mini_start_pending: config.start_in_mini,
            start_in_mini: config.start_in_mini,
            mini_restore: None,
            pending_geometry: None,
            show_about: false,
            global_search: String::new(),
            config,
            library,
            cached_stats: None,
            stats_panel: ui::stats::StatsPanel::default(),
            sidid: None,
            active_player_name: None,
            sid_meta_index: None,
            stil_comment: None,
            my_stil,
            my_stil_search: String::new(),
            my_stil_load_error,
            my_stil_editor: None,
            last_mystil_scroll_target: None,
            pending_mystil_delete: None,
            pending_mystil_seek: None,
            random_composer: String::new(),
            random_year: String::new(),
            random_chip_filter: 0,
            random_format_psid: false,
            random_format_rsid: false,
            random_video: 0,
            show_hvsc_mirror_editor: false,
            hvsc_mirror_editor: HvscMirrorEditor::default(),
            hvsc_mirror_editor_error: None,
            status_message: "Welcome to SidCraft".into(),
            status_timer: Instant::now(),
            geometry_dirty: false,
            geometry_saved_at: None,
            track_gap_until: None,
            export_settings: ExportSettings {
                ekv_filter,
                ..ExportSettings::default()
            },
            export_job: ExportJob::Idle,
            export_tab: ExportTab::Current,
            export_output_dir: None,
            export_last_path: None,
            export_file_path: None,
            export_file_sid: None,
            export_file_subsong: 1,
            export_file_error: None,
            export_playlist_path: None,
            export_playlist_entries: Vec::new(),
            export_playlist_error: None,
            export_job_rx: None,
            stream_port: server_config.stream_addr.port(),
            control_port: server_config.control_addr.port(),
            player_handle,
            rt_handle,
            server_config,
            audio_broadcast,
            stream_task: None,
            control_task: None,
            mdns_daemon: None,
            stream_error: None,
            control_error: None,
            connect_tab: ConnectTab::Stream,
            settings_tab: SettingsTab::Appearance,
            lan_ip: detect_lan_ip(),
            qr_stream_tex: None,
            qr_control_tex: None,
        };

        #[cfg(not(target_arch = "wasm32"))]
        {
            use raw_window_handle::HasWindowHandle;
            app.window_handle = cc.window_handle().ok().map(|h| h.as_raw().clone());
        }

        if !sid_file.name.is_empty() {
            app.load_sid_direct(sid_file, Some(initial_song), initial_source);
            app.view = View::Player;
        } else {
            app.paused = true;
            app.song_elapsed = Duration::ZERO;
            app.song_resumed_at = Instant::now();
            {
                let mut p = lock_player(&app.player);
                if !p.is_paused() {
                    p.toggle_pause();
                }
            }
        }

        // Attach OS media controls (SMTC / MPRIS / Now Playing) for media keys.
        #[cfg(target_os = "windows")]
        {
            let hwnd = app.window_handle.as_ref().and_then(|h| match h {
                raw_window_handle::RawWindowHandle::Win32(h) => {
                    Some(h.hwnd.get() as *mut std::ffi::c_void)
                }
                _ => None,
            });
            app.media_session
                .attach(hwnd, app.player_handle.cmd_tx.clone());
        }
        #[cfg(not(target_os = "windows"))]
        {
            app.media_session
                .attach(None, app.player_handle.cmd_tx.clone());
        }
        if let Some(error) = startup_error {
            app.set_status(error);
        }

        if app.config.stream_enabled {
            app.start_stream_server();
        }
        if app.config.remote_control_enabled {
            app.start_control_server();
        }
        app.refresh_mdns();

        app
    }

    pub fn is_stream_enabled(&self) -> bool {
        self.config.stream_enabled
    }

    pub fn is_remote_control_enabled(&self) -> bool {
        self.config.remote_control_enabled
    }

    pub fn set_stream_enabled(&mut self, enabled: bool) {
        if enabled == self.config.stream_enabled {
            return;
        }
        if enabled {
            if self.start_stream_server() {
                self.config.stream_enabled = true;
                self.config.save();
                self.set_status("Audio stream enabled");
            }
        } else {
            self.stop_stream_server();
            self.config.stream_enabled = false;
            self.stream_error = None;
            self.config.save();
            self.set_status("Audio stream disabled");
        }
        self.refresh_mdns();
    }

    pub fn set_remote_control_enabled(&mut self, enabled: bool) {
        if enabled == self.config.remote_control_enabled {
            return;
        }
        if enabled {
            if self.start_control_server() {
                self.config.remote_control_enabled = true;
                self.config.save();
                self.set_status("Remote control enabled");
            }
        } else {
            self.stop_control_server();
            self.config.remote_control_enabled = false;
            self.control_error = None;
            self.config.save();
            self.set_status("Remote control disabled");
        }
        self.refresh_mdns();
    }

    fn start_stream_server(&mut self) -> bool {
        self.stop_stream_server();
        let cfg = Arc::clone(&self.server_config);
        match self.rt_handle.block_on(stream::bind_stream_listener(&cfg)) {
            Ok(listener) => {
                let bcast = self.audio_broadcast.clone();
                let (tx, rx) = tokio::sync::watch::channel(false);
                let handle = self.rt_handle.spawn(async move {
                    let _ = stream::serve_stream(listener, bcast, cfg, rx).await;
                });
                self.stream_task = Some((tx, handle));
                self.stream_error = None;
                true
            }
            Err(err) => {
                self.stream_error = Some(err.clone());
                self.config.stream_enabled = false;
                self.config.save();
                self.set_status(err);
                false
            }
        }
    }

    fn stop_stream_server(&mut self) {
        if let Some((tx, handle)) = self.stream_task.take() {
            let _ = tx.send(true);
            let abort_handle = handle.abort_handle();
            self.rt_handle.block_on(async move {
                if tokio::time::timeout(Duration::from_millis(250), handle)
                    .await
                    .is_err()
                {
                    abort_handle.abort();
                }
            });
        }
    }

    fn start_control_server(&mut self) -> bool {
        self.stop_control_server();
        let cfg = Arc::clone(&self.server_config);
        match self.rt_handle.block_on(control::bind_control_listener(&cfg)) {
            Ok(listener) => {
                let ph = self.player_handle.clone();
                let theme = self.theme_signal.clone();
                let (tx, rx) = tokio::sync::watch::channel(false);
                let handle = self.rt_handle.spawn(async move {
                    let _ = control::serve_control(listener, ph, cfg, theme, rx).await;
                });
                self.control_task = Some((tx, handle));
                self.control_error = None;
                true
            }
            Err(err) => {
                self.control_error = Some(err.clone());
                self.config.remote_control_enabled = false;
                self.config.save();
                self.set_status(err);
                false
            }
        }
    }

    fn stop_control_server(&mut self) {
        if let Some((tx, handle)) = self.control_task.take() {
            let _ = tx.send(true);
            let abort_handle = handle.abort_handle();
            self.rt_handle.block_on(async move {
                if tokio::time::timeout(Duration::from_millis(250), handle)
                    .await
                    .is_err()
                {
                    abort_handle.abort();
                }
            });
        }
    }

    fn refresh_mdns(&mut self) {
        self.mdns_daemon = None;
        self.mdns_daemon = config::start_mdns(
            &self.server_config,
            self.config.stream_enabled,
            self.config.remote_control_enabled,
        );
    }

    pub fn set_status(&mut self, msg: impl Into<String>) {
        self.status_message = msg.into();
        self.status_timer = Instant::now();
    }

    pub fn check_audio_output_device(&mut self) {
        if Instant::now() < self.audio_device_check_at {
            return;
        }
        self.audio_device_check_at = Instant::now() + Duration::from_secs(5);

        let current_id = match AudioOutput::default_device_id() {
            Ok(id) => id,
            Err(error) => {
                if self._stream.is_some() {
                    self.set_status(format!("Could not check audio output device: {error}"));
                }
                return;
            }
        };
        if current_id == self.audio_device_id {
            return;
        }

        let output = match AudioOutput::probe_at(self.sample_rate) {
            Ok(output) => output,
            Err(error) => {
                self.set_status(format!("Could not switch audio output device: {error}"));
                return;
            }
        };
        let new_id = output.device_id().to_string();
        match output.start_shared(Arc::clone(&self.audio_fill)) {
            Ok(stream) => {
                self._stream = Some(stream);
                self.audio_device_id = new_id;
                self.set_status("Audio output device changed");
            }
            Err(error) => {
                self.set_status(format!("Could not start audio output device: {error}"));
            }
        }
    }

    /// Persist shell preferences whenever the user changes one.
    pub fn sync_config(&mut self) {
        let theme = match self.theme_pref {
            theme::ThemePreference::System => "system",
            theme::ThemePreference::Light => "light",
            theme::ThemePreference::Dark => "dark",
        };
        let accent = self.accent.config_key();
        let viz = self.viz_mode.config_key();
        let active = self.playlist_path.to_string_lossy();
        if self.config.theme != theme
            || self.config.accent_color != accent
            || self.config.left_panel != self.left_open
            || self.config.right_panel != self.right_open
            || self.config.viz_mode != viz
            || self.config.ekv_filter != self.ekv_filter
            || self.config.active_playlist.as_deref() != Some(active.as_ref())
            || (self.config.mini_opacity - self.mini_opacity).abs() > 0.001
            || (self.config.artwork_opacity - self.artwork_opacity).abs() > 0.001
            || (self.config.marking_opacity - self.marking_opacity).abs() > 0.001
            || self.config.player_bg_enabled != self.player_bg_enabled
            || (self.config.player_bg_opacity - self.player_bg_opacity).abs() > 0.001
            || self.config.player_bg_image != self.player_bg_image.as_config_str()
            || self.config.start_in_mini != self.start_in_mini
        {
            self.config.theme = theme.to_string();
            self.config.accent_color = accent.to_string();
            self.config.left_panel = self.left_open;
            self.config.right_panel = self.right_open;
            self.config.viz_mode = viz.to_string();
            self.config.ekv_filter = self.ekv_filter;
            self.config.active_playlist = Some(active.into_owned());
            self.config.mini_opacity = self.mini_opacity;
            self.config.artwork_opacity = self.artwork_opacity;
            self.config.marking_opacity = self.marking_opacity;
            self.config.player_bg_enabled = self.player_bg_enabled;
            self.config.player_bg_opacity = self.player_bg_opacity.clamp(0.05, 0.25);
            self.config.player_bg_image = self.player_bg_image.as_config_str().to_string();
            self.config.start_in_mini = self.start_in_mini;
            self.config.save();
        }
    }

    /// Current HVSC mirror generation, attached to every browser task.
    fn hvsc_generation(&self) -> u64 {
        self.hvsc_generation.load(Ordering::SeqCst)
    }

    /// Validates and normalises a mirror entry before it is persisted.
    fn validate_hvsc_mirror(
        &self,
        name: &str,
        location: &str,
        ignore_id: Option<u64>,
    ) -> Result<(String, String), String> {
        let name = name.trim().to_string();
        if name.is_empty() {
            return Err("Enter a name for the mirror.".to_string());
        }
        let location = normalize_mirror_location(location);
        if location.is_empty() {
            return Err("Enter a mirror URL or local HVSC folder.".to_string());
        }
        let is_remote = location.starts_with("http://") || location.starts_with("https://");
        if !is_remote {
            let local_path = location.strip_prefix("file://").unwrap_or(&location);
            if !Path::new(local_path).is_dir() {
                return Err(format!("Folder does not exist: {local_path}"));
            }
        }
        if self
            .config
            .hvsc_mirrors
            .iter()
            .any(|mirror| Some(mirror.id) != ignore_id && mirror.location == location)
        {
            return Err("That mirror is already in the list.".to_string());
        }
        Ok((name, location))
    }

    /// Opens the Settings mirror dialog for a new or existing mirror.
    pub fn open_hvsc_mirror_editor(&mut self, id: Option<u64>) {
        self.hvsc_mirror_editor =
            match id.and_then(|id| self.config.hvsc_mirrors.iter().find(|m| m.id == id)) {
                Some(mirror) => HvscMirrorEditor {
                    id: Some(mirror.id),
                    name: mirror.name.clone(),
                    location: mirror.location.clone(),
                },
                None => HvscMirrorEditor::default(),
            };
        self.hvsc_mirror_editor_error = None;
        self.show_hvsc_mirror_editor = true;
    }

    /// Prefills the mirror editor with a folder chosen in a native dialog.
    pub fn add_local_hvsc_folder(&mut self, path: PathBuf) {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "Local HVSC".to_string());
        self.hvsc_mirror_editor = HvscMirrorEditor {
            id: None,
            name,
            location: path.to_string_lossy().to_string(),
        };
        self.hvsc_mirror_editor_error = None;
        self.show_hvsc_mirror_editor = true;
    }

    /// Commits the Settings mirror editor. Returns true when it was saved.
    pub fn save_hvsc_mirror_editor(&mut self) -> bool {
        let editor = self.hvsc_mirror_editor.clone();
        let (name, location) =
            match self.validate_hvsc_mirror(&editor.name, &editor.location, editor.id) {
                Ok(value) => value,
                Err(message) => {
                    self.hvsc_mirror_editor_error = Some(message.clone());
                    self.set_status(message);
                    return false;
                }
            };

        let active_id = self.config.active_hvsc_mirror;
        match editor.id {
            Some(id) => {
                let Some(mirror) = self.config.hvsc_mirrors.iter_mut().find(|m| m.id == id) else {
                    let message = "That mirror no longer exists.".to_string();
                    self.hvsc_mirror_editor_error = Some(message.clone());
                    self.set_status(message);
                    return false;
                };
                mirror.name = name;
                mirror.location = location;
            }
            None => {
                let id = self
                    .config
                    .hvsc_mirrors
                    .iter()
                    .map(|mirror| mirror.id)
                    .max()
                    .unwrap_or(0)
                    + 1;
                self.config
                    .hvsc_mirrors
                    .push(engine::config::HvscMirror { id, name, location });
            }
        }

        self.config.save();
        let active_location = self.config.active_hvsc_mirror().location.clone();
        let active_was_edited = editor.id == Some(active_id);
        if active_location != self.hvsc_browser.base_url || active_was_edited {
            self.apply_hvsc_mirror();
        }
        self.show_hvsc_mirror_editor = false;
        self.hvsc_mirror_editor = HvscMirrorEditor::default();
        self.hvsc_mirror_editor_error = None;
        self.set_status("HVSC mirrors updated");
        true
    }

    /// Removes a mirror, falling back to the first one when it was active.
    pub fn remove_hvsc_mirror(&mut self, id: u64) {
        if self.config.hvsc_mirrors.len() <= 1 {
            self.set_status("At least one HVSC mirror is required");
            return;
        }
        let Some(mirror) = self
            .config
            .hvsc_mirrors
            .iter()
            .find(|m| m.id == id)
            .cloned()
        else {
            self.set_status("That mirror no longer exists");
            return;
        };
        self.config.hvsc_mirrors.retain(|m| m.id != id);
        if self.config.active_hvsc_mirror == id {
            self.config.active_hvsc_mirror = self.config.hvsc_mirrors[0].id;
            self.apply_hvsc_mirror();
        } else {
            self.config.save();
        }
        self.set_status(format!("Removed HVSC mirror “{}”", mirror.name));
    }

    /// Makes `id` the active mirror and applies it immediately.
    pub fn select_hvsc_mirror(&mut self, id: u64) {
        if !self.config.hvsc_mirrors.iter().any(|m| m.id == id) {
            return;
        }
        self.config.active_hvsc_mirror = id;
        self.apply_hvsc_mirror();
    }

    /// Applies the configured mirror to the browser, playlists and downloads.
    fn apply_hvsc_mirror(&mut self) {
        let mirror = self.config.active_hvsc_mirror().clone();
        if mirror.location == self.hvsc_browser.base_url {
            self.config.save();
            return;
        }

        self.hvsc_generation.fetch_add(1, Ordering::SeqCst);
        self.hvsc_browser.set_mirror(&mirror.location);
        self.hvsc_loading = true;
        self.hvsc_search_query.clear();
        self.hvsc_search_results.clear();
        self.hvsc_search_selected = 0;
        self.hvsc_browser.load_stil();
        self.refresh_stil_marquee_text();

        self.sync_favourite_playlist();
        self.config.save();
        self.hvsc_open_dir("/");
        self.set_status(format!("Using HVSC mirror “{}”", mirror.name));
    }

    /// Asks for a destination folder and starts the full HVSC download.
    pub fn choose_and_download_hvsc(&mut self) {
        if !matches!(self.hvsc_download, HvscDownloadProgress::Idle) {
            return;
        }
        let Some(folder) = rfd::FileDialog::new()
            .set_title("Choose where to save and extract HVSC")
            .pick_folder()
        else {
            return;
        };
        self.start_hvsc_download(folder);
    }

    /// Downloads the HVSC archive for the active mirror into `folder` and
    /// unpacks it beside the archive.
    fn start_hvsc_download(&mut self, folder: PathBuf) {
        if let Err(error) = engine::hvsc::validate_hvsc_download_folder(&folder) {
            self.set_status(format!("HVSC download: {error}"));
            self.hvsc_download = HvscDownloadProgress::Error(error);
            return;
        }

        let base_url = self.hvsc_browser.base_url.clone();
        let fallback_release = self.hvsc_browser.release;
        let (tx, rx) = channel();
        self.hvsc_download_rx = Some(rx);
        self.hvsc_download = HvscDownloadProgress::Resolving {
            source: base_url.clone(),
        };
        self.set_status(format!("Preparing HVSC download in {}…", folder.display()));

        std::thread::spawn(move || {
            if let Err(error) =
                engine::hvsc::download_hvsc(&base_url, fallback_release, &folder, |event| {
                    let _ = tx.send(event);
                })
            {
                let _ = tx.send(HvscDownloadProgress::Error(error));
            }
        });
    }

    /// Adds the downloaded C64Music folder as the active HVSC mirror.
    fn register_downloaded_hvsc(&mut self, release: u32, root: PathBuf) {
        let location = normalize_mirror_location(&root.to_string_lossy());
        if let Some(id) = self
            .config
            .hvsc_mirrors
            .iter()
            .find(|mirror| mirror.location == location)
            .map(|mirror| mirror.id)
        {
            self.select_hvsc_mirror(id);
            self.set_status(format!("Using HVSC #{release} from {}", root.display()));
            return;
        }

        let id = self
            .config
            .hvsc_mirrors
            .iter()
            .map(|mirror| mirror.id)
            .max()
            .unwrap_or(0)
            + 1;
        self.config.hvsc_mirrors.push(engine::config::HvscMirror {
            id,
            name: format!("HVSC #{release}"),
            location,
        });
        self.config.active_hvsc_mirror = id;
        self.apply_hvsc_mirror();
        self.set_status(format!("HVSC #{release} downloaded to {}", root.display()));
    }

    /// Drains HVSC download events and registers the extracted collection.
    fn handle_hvsc_download_progress(&mut self) {
        let Some(rx) = self.hvsc_download_rx.as_ref() else {
            return;
        };
        let mut finished = None;
        let mut error = None;
        let mut disconnected = false;
        loop {
            match rx.try_recv() {
                Ok(HvscDownloadProgress::Finished { release, root }) => {
                    finished = Some((release, root));
                    break;
                }
                Ok(HvscDownloadProgress::Error(message)) => {
                    error = Some(message);
                    break;
                }
                Ok(HvscDownloadProgress::Idle) => {}
                Ok(progress) => self.hvsc_download = progress,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }

        if let Some((release, root)) = finished {
            self.hvsc_download_rx = None;
            self.register_downloaded_hvsc(release, root.clone());
            self.hvsc_download = HvscDownloadProgress::Finished { release, root };
        } else if let Some(message) = error {
            self.hvsc_download_rx = None;
            self.set_status(format!("HVSC download failed: {message}"));
            self.hvsc_download = HvscDownloadProgress::Error(message);
        } else if disconnected {
            self.hvsc_download_rx = None;
            let message = "The HVSC download worker stopped unexpectedly.".to_string();
            self.set_status(format!("HVSC download failed: {message}"));
            self.hvsc_download = HvscDownloadProgress::Error(message);
        }
    }

    fn cancel_sid_load(&mut self) {
        self.sid_load_cancel.store(true, Ordering::SeqCst);
        self.sid_load_generation = self.sid_load_generation.wrapping_add(1);
    }

    fn stop_for_sid_change(&mut self) {
        self.cancel_seek();
        self.cancel_sid_load();
        self.track_gap_until = None;
        self.dj.stop();
        {
            let mut player = lock_player(&self.player);
            if !player.is_paused() {
                player.toggle_pause();
            }
        }
        self.paused = true;
    }

    pub fn load_sid_direct(&mut self, sid: SidFile, song: Option<u16>, source: Option<String>) {
        self.stop_for_sid_change();
        let generation = self.sid_load_generation;
        let cancel = Arc::new(AtomicBool::new(false));
        self.sid_load_cancel = Arc::clone(&cancel);
        let subsong = song.unwrap_or(sid.start_song);
        self.set_status(format!("Loading: {}", sid.name));

        let options = PlayerOptions {
            video_standard: self.config.video_standard_override(),
            pan_positions: self.config.pan_positions(sid.sid_count()),
            pan_from_file: self.config.pan_mode == "auto",
        };
        let tx = self.sid_load_tx.clone();
        let repaint_ctx = self.repaint_ctx.clone();
        let sample_rate = self.sample_rate;
        let sampling_method = self.sampling_method;
        std::thread::spawn(move || {
            let result = Player::new_with_options_cancellable(
                &sid,
                subsong,
                sample_rate,
                None,
                sampling_method,
                options,
                Some(&cancel),
            );
            if tx
                .send(SidLoadMsg {
                    generation,
                    sid,
                    song: subsong,
                    source,
                    result,
                })
                .is_ok()
            {
                repaint_ctx.request_repaint();
            }
        });
    }

    fn handle_sid_loads(&mut self) {
        while let Ok(msg) = self.sid_load_rx.try_recv() {
            if msg.generation != self.sid_load_generation {
                continue;
            }
            self.sid_load_cancel.store(true, Ordering::SeqCst);
            match msg.result {
                Ok(mut player) => {
                    if self.ekv_filter {
                        player.set_ekv_filter(true);
                    }
                    player.attach_viz_channel(Some(self.viz_tx.clone()));
                    let mut current = lock_player(&self.player);
                    player.set_viz_generation(current.viz_generation().wrapping_add(1));
                    *current = player;
                    drop(current);
                    self.finish_sid_load(msg.sid, msg.song, msg.source);
                }
                Err(PlayerError::Cancelled) => {
                    self.pending_mystil_seek = None;
                }
                Err(error) => {
                    self.paused = true;
                    self.pending_mystil_seek = None;
                    self.set_status(format!("Load failed: {error}"));
                }
            }
        }
    }

    fn finish_sid_load(&mut self, sid: SidFile, subsong: u16, source: Option<String>) {
        self.current_source = source;
        self.current_song = subsong;
        self.total_songs = sid.songs;
        self.song_elapsed = Duration::ZERO;
        self.song_resumed_at = Instant::now();
        self.stil_marquee_started_at = Instant::now();
        self.paused = false;

        // HVSC Songlengths are keyed by the SID file MD5 (the same lookup
        // crabsid uses); fall back to the fixed playtime for unknown tunes.
        let duration = self.hvsc_browser.song_duration(&sid.md5, subsong);
        self.song_timeout = duration.unwrap_or(self.default_timeout);
        self.reset_track_fade();

        self.chip_models = lock_player(&self.player).chip_models().to_vec();
        let sid_count = self.chip_models.len();
        self.vu_meter = VuMeter::with_voice_count(sid_count * 3);
        self.voice_scopes = VoiceScopes::with_voice_count(sid_count * 3);
        self.voice_mutes = vec![false; sid_count * 3];
        self.spectrum = Spectrum::new();
        self.spectrogram.clear();
        self.audio_samples.clear();
        self.note_history.clear();
        self.voice_infos.clear();
        self.filter_infos.clear();
        self.envelope_states.clear();
        self.envelope_curves.clear();
        self.set_status(format!("Playing: {}", sid.name));
        self.sid_file = sid;
        self.viz_hub
            .pitch
            .set_sid_addresses(&self.sid_file.sid_addresses());
        self.refresh_stil_marquee_text();
        self.refresh_mystil_marquee_text();
        // Identify the playroutine from the payload the first time a tune is
        // loaded; the signature table is static.
        if self.sidid.is_none() {
            self.sidid = Some(SidIdDb::load_best(None));
        }
        self.active_player_name = self
            .sidid
            .as_ref()
            .and_then(|db| db.identify(&self.sid_file.data));
        // Remember the play for ratings, play counts and the history.
        if !self.sid_file.md5.is_empty() {
            let path = self.current_source.clone().unwrap_or_default();
            let title = self.sid_file.name.clone();
            let artist = self.sid_file.author.clone();
            self.library
                .record_play(&self.sid_file.md5, &path, subsong, &title, &artist);
            self.cached_stats = None;
            self.library.save_if_dirty();
        }
        self.dj.announce(
            &self.sid_file.name,
            &self.sid_file.author,
            self.song_timeout,
        );
        self.request_release_artwork();
        self.export_settings.subsong = subsong;
        self.export_settings.duration_secs = self.song_timeout.as_secs_f32();
        self.export_settings.ekv_filter = self.ekv_filter;
        self.export_settings.voice_mutes = vec![false; sid_count * 3];
        if let Some(seconds) = self.pending_mystil_seek.take() {
            let fraction = seconds as f32 / self.song_timeout.as_secs_f32().max(1.0);
            self.seek_to_fraction(fraction);
        }
    }

    pub fn toggle_pause(&mut self) {
        if !self.sid_load_cancel.load(Ordering::SeqCst) {
            return;
        }
        self.pending_mystil_seek = None;
        self.cancel_seek();
        let (now_paused, was_paused) = {
            let mut p = lock_player(&self.player);
            p.toggle_pause();
            let was = self.paused;
            (p.is_paused(), was)
        };

        self.paused = now_paused;
        if self.paused && !was_paused {
            self.song_elapsed += self.song_resumed_at.elapsed();
            self.set_status("Playback paused");
        } else if !self.paused && was_paused {
            self.song_resumed_at = Instant::now();
            self.set_status("Playback resumed");
        }
    }

    pub fn stop_playback(&mut self) {
        self.cancel_sid_load();
        self.cancel_seek();
        self.dj.stop();
        {
            let mut p = lock_player(&self.player);
            if !p.is_paused() {
                p.toggle_pause();
            }
        }
        self.paused = true;
        self.song_elapsed = Duration::ZERO;
        self.reset_track_fade();
        self.set_status("Playback stopped");
    }

    pub fn change_subsong(&mut self, song: u16) {
        if song < 1 || song > self.total_songs {
            return;
        }
        self.current_song = song;
        let sid = self.sid_file.clone();
        let source = self.current_source.clone();
        self.load_sid_direct(sid, Some(song), source);
        if self.config.resume_last_track
            && self.config.last_playlist_index == Some(self.selected_playlist_idx)
        {
            self.config.last_subsong = Some(song);
            self.config.save();
        }
    }

    pub fn cycle_chip_model(&mut self) {
        let (model, count) = {
            let mut p = lock_player(&self.player);
            let sid_count = p.sid_count();
            if self.selected_sid >= sid_count {
                self.selected_sid = 0;
            }
            p.switch_chip_model(self.selected_sid);
            self.chip_models = p.chip_models().to_vec();
            (self.chip_models[self.selected_sid], sid_count)
        };

        self.set_status(format!("SID #{} -> {:?}", self.selected_sid + 1, model));
        if count > 1 {
            self.selected_sid = (self.selected_sid + 1) % count;
        }
    }

    pub fn set_ekv_filter(&mut self, enabled: bool) {
        lock_player(&self.player).set_ekv_filter(enabled);
        self.ekv_filter = enabled;
        self.sync_config();
        self.set_status(if enabled {
            "EKV transistor filter enabled"
        } else {
            "EKV transistor filter disabled"
        });
    }

    /// Pushes the persisted PAL/NTSC and stereo-pan preferences into the live
    /// player. The video standard takes effect on the next load, which keeps a
    /// running tune from changing tempo mid-note.
    pub fn apply_audio_preferences(&mut self) {
        let count = self.chip_models.len().max(1);
        let pal = self.config.video_standard_override();
        let pans = self.config.pan_positions(count);
        let mut player = lock_player(&self.player);
        player.set_video_standard(pal);
        match pans {
            Some(positions) => player.set_pan_positions(positions),
            None => player.set_pan_auto(true),
        }
    }

    pub fn play_playlist_index(&mut self, idx: usize) {
        if idx >= self.playlist.len() {
            return;
        }
        self.stop_for_sid_change();
        self.selected_playlist_idx = idx;
        let entry = self.playlist.entries[idx].clone();
        self.set_status(format!("Loading: {}", entry.display_name));
        let mirror = self.hvsc_browser.base_url.clone();
        match entry.load_with_mirror(&mirror) {
            Ok(sid) => {
                let song = entry.subsong.unwrap_or(sid.start_song);
                self.load_sid_direct(sid, Some(song), Some(entry.source));
                if self.config.resume_last_track {
                    self.config.last_playlist_index = Some(idx);
                    self.config.last_subsong = Some(song);
                    self.config.save();
                }
            }
            Err(e) => {
                self.set_status(format!("Playlist load err: {e}"));
            }
        }
    }

    /// Restarts the current tune, whether or not it came from a playlist.
    fn restart_current_song(&mut self) {
        if self.current_song >= 1 {
            self.change_subsong(self.current_song);
        } else if !self.playlist.is_empty() {
            self.play_playlist_index(self.selected_playlist_idx);
        }
    }

    /// Handles the song-length deadline: repeat, next subsong, or next track.
    pub fn handle_track_end(&mut self) {
        self.track_gap_until = None;
        if self.repeat_mode.is_active() {
            self.restart_current_song();
            return;
        }
        if self.current_song < self.total_songs {
            self.change_subsong(self.current_song + 1);
            return;
        }
        if !self.playlist.is_empty() {
            // 1 second silence between playlist track transitions.
            self.dj.stop();
            self.track_gap_until = Some(Instant::now() + Duration::from_secs(1));
            self.paused = true;
            self.song_elapsed = self.song_timeout;
            self.update_track_fade();
            {
                let mut p = lock_player(&self.player);
                if !p.is_paused() {
                    p.toggle_pause();
                }
            }
            return;
        }
        self.next_track();
    }

    pub fn next_track(&mut self) {
        self.track_gap_until = None;
        if !self.playlist.is_empty() {
            let next = if self.shuffle && self.playlist.len() > 1 {
                let len = self.playlist.len();
                let mut idx = self.random_playlist_index(len, self.selected_playlist_idx);
                if idx == self.selected_playlist_idx {
                    idx = (idx + 1) % len;
                }
                idx
            } else {
                (self.selected_playlist_idx + 1) % self.playlist.len()
            };
            self.play_playlist_index(next);
        } else if self.current_song < self.total_songs {
            self.change_subsong(self.current_song + 1);
        }
    }

    pub fn prev_track(&mut self) {
        self.track_gap_until = None;
        if !self.playlist.is_empty() {
            let prev = if self.selected_playlist_idx == 0 {
                self.playlist.len().saturating_sub(1)
            } else {
                self.selected_playlist_idx - 1
            };
            self.play_playlist_index(prev);
        } else if self.current_song > 1 {
            self.change_subsong(self.current_song - 1);
        }
    }

    /// Executes any pending remote-control commands received over WebSocket.
    pub fn handle_remote_commands(&mut self) {
        let cmds = self.player_handle.drain_commands();
        for cmd in cmds {
            match cmd {
                player::PlayerCommand::Play => {
                    if self.paused {
                        self.toggle_pause();
                    }
                }
                player::PlayerCommand::Pause => {
                    if !self.paused {
                        self.toggle_pause();
                    }
                }
                player::PlayerCommand::Toggle => {
                    self.toggle_pause();
                }
                player::PlayerCommand::Next => {
                    self.next_track();
                }
                player::PlayerCommand::Prev => {
                    self.prev_track();
                }
                player::PlayerCommand::Seek { seconds } => {
                    let total = self.song_timeout.as_secs_f32().max(1.0);
                    self.seek_to_fraction((seconds / total).clamp(0.0, 1.0));
                }
                player::PlayerCommand::SetVolume { level } => {
                    let clamped = level.clamp(0.0, 1.0);
                    self.config.volume = clamped;
                    self.volume.store(clamped.to_bits(), Ordering::Relaxed);
                    if clamped > 0.0 {
                        self.muted.store(false, Ordering::SeqCst);
                    }
                    self.config.save();
                }
                player::PlayerCommand::LoadPlaylist { name } => {
                    self.refresh_playlist_files();
                    if let Some(path) = self
                        .playlist_files
                        .iter()
                        .find(|p| {
                            playlist::playlist_display_name(p).eq_ignore_ascii_case(&name)
                                || p.file_name()
                                    .and_then(|n| n.to_str())
                                    .is_some_and(|n| n.eq_ignore_ascii_case(&name))
                        })
                        .cloned()
                    {
                        self.switch_playlist(path);
                    } else {
                        // tracing::warn!(playlist = %name, "Requested playlist not found");
                        let _ = name;
                    }
                }
                player::PlayerCommand::PlayIndex { index } => {
                    self.play_playlist_index(index);
                }
            }
        }
    }

    /// Maps an OS media key (or Now Playing control) onto the player queue.
    ///
    /// The same queue the WebSocket control server drains is used, so the media
    /// key behaves exactly like the in-app transport buttons.
    pub fn media_command(&mut self, command: media::MediaCommand) {
        if crate::media::send_media_command(&self.player_handle.cmd_tx, command) {
            self.set_status(format!("Media: {}", command.label()));
        }
    }

    /// Returns the metadata the OS media session should show for the current
    /// tune, together with the playback state it should reflect.
    pub fn now_playing(&mut self) -> media::NowPlaying {
        let playing = !self.paused;
        media::NowPlaying {
            md5: self.sid_file.md5.clone(),
            title: if !self.sid_file.name.is_empty() {
                self.sid_file.name.clone()
            } else if let Some(entry) = self.playlist.entries.get(self.selected_playlist_idx) {
                entry.display_name.clone()
            } else {
                String::new()
            },
            artist: self.sid_file.author.clone(),
            playing,
        }
    }

    /// Updates the OS media session directly from borrowed strings without allocating.
    pub fn update_media_session(&mut self) {
        let title: &str = if !self.sid_file.name.is_empty() {
            &self.sid_file.name
        } else if let Some(entry) = self.playlist.entries.get(self.selected_playlist_idx) {
            &entry.display_name
        } else {
            ""
        };
        self.media_session
            .update_fields(&self.sid_file.md5, title, &self.sid_file.author, !self.paused);
    }

    /// Publishes the latest playback metadata into `PlayerHandle` so the 250 ms
    /// `PlayerCore` loop can broadcast accurate `PlayerState` updates.
    pub fn sync_network_state(&self) {
        let vol = if self.muted.load(Ordering::Relaxed) {
            0.0
        } else {
            f32::from_bits(self.volume.load(Ordering::Relaxed))
        };
        let track_title: &str = if !self.sid_file.name.is_empty() {
            &self.sid_file.name
        } else if let Some(entry) = self.playlist.entries.get(self.selected_playlist_idx) {
            &entry.display_name
        } else {
            ""
        };
        let playing = !self.paused;
        let track_author = &self.sid_file.author;
        let track_index = self.selected_playlist_idx;
        let song_elapsed = self.song_elapsed;
        let song_resumed_at = self.song_resumed_at;
        let duration_secs = self.song_timeout.as_secs_f32();
        let playlist_entries = &self.playlist.entries;
        let playlist_files = &self.playlist_files;
        let playlist_path = &self.playlist_path;
        let has_ws_clients = self.player_handle.has_ws_clients();

        self.player_handle.update_snapshot_with(|snap| {
            let mut changed = false;
            if snap.playing != playing {
                snap.playing = playing;
                changed = true;
            }
            if snap.track_title != track_title {
                snap.track_title.clear();
                snap.track_title.push_str(track_title);
                changed = true;
            }
            if snap.track_author != *track_author {
                snap.track_author.clear();
                snap.track_author.push_str(track_author);
                changed = true;
            }
            if snap.track_index != track_index {
                snap.track_index = track_index;
                changed = true;
            }
            let playlist_stem = playlist_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("");
            if snap.playlist != playlist_stem {
                let playlist_name = playlist::playlist_display_name(playlist_path);
                if snap.playlist != playlist_name {
                    snap.playlist = playlist_name;
                    changed = true;
                }
            }
            if snap.song_elapsed != song_elapsed || snap.song_resumed_at != song_resumed_at {
                snap.song_elapsed = song_elapsed;
                snap.song_resumed_at = song_resumed_at;
                changed = true;
            }
            if snap.duration_secs != duration_secs {
                snap.duration_secs = duration_secs;
                changed = true;
            }
            if snap.volume != vol {
                snap.volume = vol;
                changed = true;
            }

            // Avoid full playlist scans/allocations every frame when no WS client is connected.
            if has_ws_clients || snap.tracks.len() != playlist_entries.len() {
                if snap.tracks.len() != playlist_entries.len()
                    || snap
                        .tracks
                        .iter()
                        .zip(playlist_entries)
                        .any(|(a, b)| a != &b.display_name)
                {
                    snap.tracks.clear();
                    snap.tracks
                        .extend(playlist_entries.iter().map(|e| e.display_name.clone()));
                    changed = true;
                }
            }
            if has_ws_clients || snap.playlists.len() != playlist_files.len() {
                if snap.playlists.len() != playlist_files.len()
                    || snap
                        .playlists
                        .iter()
                        .zip(playlist_files)
                        .any(|(a, b)| {
                            b.file_stem()
                                .and_then(|s| s.to_str())
                                .map_or(true, |stem| a != stem)
                        })
                {
                    snap.playlists.clear();
                    snap.playlists.extend(
                        playlist_files
                            .iter()
                            .map(|p| playlist::playlist_display_name(p)),
                    );
                    changed = true;
                }
            }
            changed
        });
    }

    /// Picks a pseudo-random playlist index different from `exclude`.
    fn random_playlist_index(&self, len: usize, exclude: usize) -> usize {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as usize)
            .unwrap_or(0);
        let mut state = nanos
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let mut idx = ((state >> 33) as usize) % len;
        let mut guard = 0;
        while idx == exclude && guard < 100 {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            idx = ((state >> 33) as usize) % len;
            guard += 1;
        }
        idx
    }

    /// Toggles repeat-one for the currently playing tune.
    pub fn toggle_repeat(&mut self) {
        self.repeat_mode = match self.repeat_mode {
            RepeatMode::Off => RepeatMode::One,
            RepeatMode::One => RepeatMode::Off,
        };
    }

    pub fn cancel_sleep_timer(&mut self) {
        self.sleep_timer_deadline = None;
    }

    pub fn start_sleep_timer(&mut self) -> Result<(), String> {
        let now = Local::now();
        let deadline = match self.sleep_timer_mode {
            SleepTimerMode::Duration => {
                let total = self.sleep_timer_hours as u64 * 3600
                    + self.sleep_timer_minutes as u64 * 60
                    + self.sleep_timer_seconds as u64;
                if total == 0 {
                    return Err("Set a duration greater than zero.".to_string());
                }
                Instant::now() + Duration::from_secs(total)
            }
            SleepTimerMode::DateTime => {
                let value = format!(
                    "{} {}",
                    self.sleep_timer_date.trim(),
                    self.sleep_timer_time.trim()
                );
                let target = NaiveDateTime::parse_from_str(&value, "%Y-%m-%d %H:%M")
                    .map_err(|_| "Use date YYYY-MM-DD and time HH:MM.".to_string())?;
                let local_target = target
                    .and_local_timezone(Local)
                    .single()
                    .ok_or_else(|| "The selected date and time is not valid locally.".to_string())?;
                let remaining = local_target
                    .signed_duration_since(now)
                    .to_std()
                    .map_err(|_| "The selected date and time must be in the future.".to_string())?;
                Instant::now() + remaining
            }
        };

        self.sleep_timer_deadline = Some(deadline);
        Ok(())
    }

    pub fn handle_sleep_timer(&mut self, ctx: &egui::Context) {
        let expired = self
            .sleep_timer_deadline
            .is_some_and(|deadline| Instant::now() >= deadline);
        if !expired {
            return;
        }

        self.sleep_timer_deadline = None;
        match self.sleep_timer_action {
            SleepTimerAction::StopPlayback => self.stop_playback(),
            SleepTimerAction::CloseApplication => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    /// Enables or disables DJ announcements from either the transport row or
    /// Settings, keeping the controller and the persisted preference in sync.
    pub fn set_dj_enabled(&mut self, enabled: bool) {
        self.dj.set_enabled(enabled);
        self.config.dj_enabled = enabled;
        self.config.save();
        self.set_status(if enabled {
            "DJ announcements enabled"
        } else {
            "DJ announcements disabled"
        });
    }

    pub fn open_file_dialog(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("SID Files", &["sid"])
            .add_filter("Playlists", &["m3u"])
            .pick_file()
        {
            // Loading an .m3u makes it the active playlist and starts its
            // first track; the previous list stays saved on disk.
            if startup::is_playlist(&path) {
                self.switch_playlist(path);
                return;
            }
            let path_str = path.to_string_lossy().to_string();
            match SidFile::load(&path) {
                Ok(sid) => {
                    self.cancel_sleep_timer();
                    if self.playlist.add(&path_str, None) {
                        self.save_playlist();
                    }
                    self.selected_playlist_idx = self.playlist.len().saturating_sub(1);
                    self.load_sid_direct(sid, None, Some(path_str));
                    self.view = View::Player;
                }
                Err(e) => self.set_status(format!("Error: {e}")),
            }
        }
    }

    /// Opens a tune or playlist handed over by the OS or the command line.
    ///
    /// Unlike the file dialog this does not add the tune to the playlist: an
    /// "Open with" request is a one-off request to play that file.
    pub fn open_path(&mut self, path: PathBuf) {
        if startup::is_playlist(&path) {
            self.switch_playlist(path);
            return;
        }
        self.cancel_sleep_timer();
        let path_str = path.to_string_lossy().to_string();
        match SidFile::load(&path) {
            Ok(sid) => {
                self.load_sid_direct(sid, None, Some(path_str));
                self.view = View::Player;
            }
            Err(e) => self.set_status(format!("Could not open {}: {e}", path.display())),
        }
    }

    /// Opens files the OS asked for while the app was already running.
    fn handle_open_requests(&mut self, ctx: &egui::Context) {
        let requests = startup::take_requests();
        if requests.is_empty() {
            return;
        }
        // A forwarded launch is a user action: bring the window forward.
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        for request in requests {
            match request {
                startup::Request::Open(path) => self.open_path(path),
                startup::Request::Focus => {}
            }
        }
        ctx.request_repaint();
    }

    /// True when `path` has the `.sid` extension accepted from drag-and-drop.
    ///
    /// Drag-and-drop deliberately accepts only `.sid` and `.m3u`; other
    /// extensions are ignored without any feedback.
    fn is_dropped_sid(path: &Path) -> bool {
        path.extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("sid"))
    }

    /// Handles files dropped onto the main window or the mini player.
    ///
    /// - One SID: play it directly, leaving the playlist untouched.
    /// - Several SIDs: add them to the active playlist.
    /// - One M3U: make it the active playlist and start its first track.
    /// - Several M3Us: copy every playlist into the playlist library.
    /// - A mix of SID and M3U files: explain that only one type can be handled.
    /// - Anything else: ignore the drop completely.
    ///
    /// Multi-file operations always end in a dialog that reports what happened.
    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|input| {
            input
                .raw
                .dropped_files
                .iter()
                .filter_map(|file| file.path.clone())
                .collect()
        });
        if dropped.is_empty() {
            return;
        }

        let mut sid_paths = Vec::new();
        let mut playlist_paths = Vec::new();
        for path in dropped {
            if !path.is_file() {
                continue;
            }
            if startup::is_playlist(&path) {
                if !playlist_paths.contains(&path) {
                    playlist_paths.push(path);
                }
            } else if Self::is_dropped_sid(&path) && !sid_paths.contains(&path) {
                sid_paths.push(path);
            }
        }

        // Unsupported files alone produce no reaction at all.
        if sid_paths.is_empty() && playlist_paths.is_empty() {
            return;
        }

        if !sid_paths.is_empty() && !playlist_paths.is_empty() {
            self.drop_report = Some(DropReport {
                title: "Mixed file types",
                message: format!(
                    "You dropped {} SID file(s) and {} M3U playlist(s) together.\n\nOnly one file type can be processed at a time. Drop either SID files or M3U playlists.",
                    sid_paths.len(),
                    playlist_paths.len()
                ),
            });
            return;
        }

        if !sid_paths.is_empty() {
            if sid_paths.len() == 1 {
                self.open_path(sid_paths.remove(0));
            } else {
                self.add_dropped_sids(&sid_paths);
            }
        } else if playlist_paths.len() == 1 {
            let path = playlist_paths.remove(0);
            if path == self.playlist_path {
                // The dropped list is already active: (re)start it from the
                // first track instead of ignoring the drop.
                if self.playlist.is_empty() {
                    self.set_status(format!(
                        "Playlist “{}” is empty",
                        playlist::playlist_display_name(&self.playlist_path)
                    ));
                } else {
                    self.play_all();
                    self.set_status(format!(
                        "Playing playlist “{}” — {} tracks",
                        playlist::playlist_display_name(&self.playlist_path),
                        self.playlist.len()
                    ));
                }
            } else {
                self.switch_playlist(path);
            }
        } else {
            self.add_dropped_playlists(&playlist_paths);
        }
    }

    /// Adds dropped SID files to the active playlist and reports the result.
    fn add_dropped_sids(&mut self, paths: &[PathBuf]) {
        let mut added = 0usize;
        let mut duplicates = 0usize;
        let mut failed: Vec<(String, String)> = Vec::new();
        let mut first_added = None;

        for path in paths {
            let source = path.to_string_lossy().to_string();
            match SidFile::load(path) {
                Ok(_) => {
                    if self.playlist.add(&source, None) {
                        if first_added.is_none() {
                            first_added = Some(self.playlist.len() - 1);
                        }
                        added += 1;
                    } else {
                        duplicates += 1;
                    }
                }
                Err(error) => failed.push((
                    path.file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_string(),
                    error.to_string(),
                )),
            }
        }

        if added > 0 {
            self.save_playlist();
            if let Some(index) = first_added {
                self.selected_playlist_idx = index;
                self.playlist_scroll_to_selected = true;
            }
        }

        let playlist_name = playlist::playlist_display_name(&self.playlist_path);
        let mut message = format!(
            "Added {added} of {} SID file(s) to the playlist “{playlist_name}”.",
            paths.len()
        );
        if duplicates > 0 {
            message.push_str(&format!("\n{duplicates} already in the playlist."));
        }
        if !failed.is_empty() {
            message.push_str(&format!("\n{} could not be loaded:", failed.len()));
            for (name, error) in failed.iter().take(5) {
                message.push_str(&format!("\n• {name}: {error}"));
            }
            if failed.len() > 5 {
                message.push_str(&format!("\n…and {} more.", failed.len() - 5));
            }
        }

        self.set_status(if added > 0 {
            format!("Added {added} SID file(s) to the playlist")
        } else {
            "No new SID files were added".to_string()
        });
        self.drop_report = Some(DropReport {
            title: if added > 0 {
                "SID files added"
            } else {
                "No SID files added"
            },
            message,
        });
    }

    /// Copies dropped M3U playlists into the playlist library and reports the
    /// result. Existing library files are left in place and not duplicated.
    fn add_dropped_playlists(&mut self, paths: &[PathBuf]) {
        let library = playlist::playlists_dir();
        if let Err(error) = fs::create_dir_all(&library) {
            let message = format!(
                "Could not create the playlist folder {}: {error}",
                library.display()
            );
            self.set_status(&message);
            self.drop_report = Some(DropReport {
                title: "Playlists not added",
                message,
            });
            return;
        }

        let mut added = 0usize;
        let mut existing = 0usize;
        let mut failed: Vec<(String, String)> = Vec::new();

        for path in paths {
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            let stem = path
                .file_stem()
                .map(|stem| stem.to_string_lossy().to_string())
                .unwrap_or_else(|| "Playlist".to_string());
            let stem = playlist::sanitize_playlist_name(&stem);
            let destination = library.join(format!("{stem}.m3u"));

            // A playlist dropped from the library itself, or one whose name is
            // already used there, is skipped. Drag-and-drop must not create a
            // duplicate copy under a different name.
            if path.parent() == Some(library.as_path()) || destination.exists() {
                existing += 1;
                continue;
            }

            match Playlist::load(path) {
                Ok(list) => match list.save(&destination) {
                    Ok(()) => added += 1,
                    Err(error) => failed.push((name, error.to_string())),
                },
                Err(error) => failed.push((name, error.to_string())),
            }
        }

        self.refresh_playlist_files();

        let mut message = format!(
            "Added {added} of {} playlist(s) to the playlist library.",
            paths.len()
        );
        if existing > 0 {
            message.push_str(&format!("\n{existing} skipped: already in the library."));
        }
        if !failed.is_empty() {
            message.push_str(&format!("\n{} could not be added:", failed.len()));
            for (name, error) in failed.iter().take(5) {
                message.push_str(&format!("\n• {name}: {error}"));
            }
            if failed.len() > 5 {
                message.push_str(&format!("\n…and {} more.", failed.len() - 5));
            }
        }

        self.set_status(if added > 0 {
            format!("Added {added} playlist(s) to the library")
        } else {
            "No new playlists were added".to_string()
        });
        self.drop_report = Some(DropReport {
            title: if added > 0 {
                "Playlists added"
            } else {
                "No playlists added"
            },
            message,
        });
    }

    /// Makes `path` the active playlist, loading its entries and starting the
    /// first track. An empty playlist leaves whatever is playing untouched.
    pub fn switch_playlist(&mut self, path: PathBuf) {
        if path == self.playlist_path {
            return;
        }
        self.cancel_sleep_timer();
        match Playlist::load(&path) {
            Ok(playlist) => {
                self.playlist = playlist;
                self.playlist_revision = self.playlist_revision.wrapping_add(1);
                self.playlist_path = path;
                self.selected_playlist_idx = 0;
                self.reset_playlist_search();
                self.refresh_playlist_files();
                if !self.playlist.is_empty() {
                    self.play_playlist_index(0);
                }
                self.sync_config();
                self.set_status(format!(
                    "Playlist “{}” — {} tracks",
                    playlist::playlist_display_name(&self.playlist_path),
                    self.playlist.len()
                ));
            }
            Err(e) => self.set_status(format!("Could not load playlist: {e}")),
        }
    }

    /// Re-reads the playlist library directory.
    pub fn refresh_playlist_files(&mut self) {
        self.playlist_files = playlist::list_playlists();
        if !self.playlist_files.contains(&self.playlist_path) && self.playlist_path.is_file() {
            self.playlist_files.push(self.playlist_path.clone());
        }
    }

    /// Creates or removes the managed "Favourite Top 100 SIDs" M3U according
    /// to the saved setting. If its file was the active playlist and is being
    /// removed, the Default playlist becomes active instead.
    pub fn sync_favourite_playlist(&mut self) {
        let favourite_path = favourites::playlist_path();
        let was_active = self.playlist_path == favourite_path;
        let enabled = self.config.show_favourite_top_100;
        let mirror = self.hvsc_browser.base_url.clone();

        if let Err(e) = favourites::sync(enabled, &mirror) {
            self.set_status(format!("Could not update favourite playlist: {e}"));
            return;
        }
        self.config.save();

        if !enabled && was_active {
            let default_path = ensure_default_playlist(&playlist::playlists_dir());
            self.playlist = Playlist::load(&default_path).unwrap_or_default();
            self.playlist_revision = self.playlist_revision.wrapping_add(1);
            self.playlist_path = default_path;
            self.selected_playlist_idx = 0;
            self.reset_playlist_search();
            self.sync_config();
        } else if enabled && was_active {
            // The file was regenerated for the selected mirror, so the active
            // playlist's sources need refreshing even though the path is the same.
            match Playlist::load(&favourite_path) {
                Ok(playlist) => {
                    self.playlist = playlist;
                    self.playlist_revision = self.playlist_revision.wrapping_add(1);
                }
                Err(e) => self.set_status(format!("Could not reload favourite playlist: {e}")),
            }
            self.selected_playlist_idx = 0;
            self.reset_playlist_search();
        }
        self.refresh_playlist_files();
        self.set_status(format!(
            "Favourite Top 100 SIDs playlist {}",
            if enabled { "added" } else { "removed" }
        ));
    }

    /// Creates an empty playlist in the library and makes it active.
    /// Returns `false` when the name is already taken or the file cannot be
    /// written.
    pub fn create_playlist(&mut self, name: &str) -> bool {
        self.new_playlist_error = None;
        if playlist::is_protected_playlist_name(name) {
            let message = "This playlist name is reserved and cannot be used.".to_string();
            self.new_playlist_error = Some(message.clone());
            self.set_status(message);
            return false;
        }
        let path = playlist::new_playlist_path(name);
        if path.exists() {
            let message = format!(
                "A playlist named “{}” already exists",
                playlist::playlist_display_name(&path)
            );
            self.new_playlist_error = Some(message.clone());
            self.set_status(message);
            return false;
        }
        if let Err(e) = fs::create_dir_all(playlist::playlists_dir()) {
            let message = format!("Could not create playlist folder: {e}");
            self.new_playlist_error = Some(message.clone());
            self.set_status(message);
            return false;
        }
        if let Err(e) = Playlist::default().save(&path) {
            let message = format!("Could not create playlist: {e}");
            self.new_playlist_error = Some(message.clone());
            self.set_status(message);
            return false;
        }
        self.switch_playlist(path);
        self.set_status(format!(
            "Created playlist “{}”",
            playlist::playlist_display_name(&self.playlist_path)
        ));
        true
    }

    /// Creates and activates a playlist containing every current HVSC search
    /// result.
    pub fn create_hvsc_results_playlist(&mut self, name: &str) -> bool {
        self.new_playlist_error = None;
        if name.trim().is_empty() {
            let message = "Enter a name for the playlist.".to_string();
            self.new_playlist_error = Some(message.clone());
            self.set_status(message);
            return false;
        }
        if self.hvsc_search_results.is_empty() {
            let message = "There are no HVSC search results to save.".to_string();
            self.new_playlist_error = Some(message.clone());
            self.set_status(message);
            return false;
        }
        if playlist::is_protected_playlist_name(name) {
            let message = "This playlist name is reserved and cannot be used.".to_string();
            self.new_playlist_error = Some(message.clone());
            self.set_status(message);
            return false;
        }
        let path = playlist::new_playlist_path(name);
        if path.exists() {
            let message = format!(
                "A playlist named “{}” already exists",
                playlist::playlist_display_name(&path)
            );
            self.new_playlist_error = Some(message.clone());
            self.set_status(message);
            return false;
        }
        if let Err(error) = fs::create_dir_all(playlist::playlists_dir()) {
            let message = format!("Could not create playlist folder: {error}");
            self.new_playlist_error = Some(message.clone());
            self.set_status(message);
            return false;
        }

        let mut list = Playlist::empty();
        for result in &self.hvsc_search_results {
            list.add(&self.hvsc_browser.resource_url(result), None);
        }
        if let Err(error) = list.save(&path) {
            let message = format!("Could not save search results playlist: {error}");
            self.new_playlist_error = Some(message.clone());
            self.set_status(message);
            return false;
        }

        let created = list.len();
        self.playlist = list;
        self.playlist_revision = self.playlist_revision.wrapping_add(1);
        self.playlist_path = path;
        self.selected_playlist_idx = 0;
        self.reset_playlist_search();
        self.refresh_playlist_files();
        self.sync_config();
        self.set_status(format!(
            "Created playlist “{}” — {created} tracks",
            playlist::playlist_display_name(&self.playlist_path)
        ));
        true
    }

    /// Builds a playlist from randomly sampled HVSC paths and activates it
    /// without interrupting the current playback.
    pub fn create_random_playlist(&mut self) {
        self.random_list_error = None;

        let name = self.random_playlist_name.trim().to_string();
        if name.is_empty() {
            self.fail_random_list("Enter a name for the random playlist.");
            return;
        }
        if playlist::is_protected_playlist_name(&name) {
            self.fail_random_list("This playlist name is reserved and cannot be used.");
            return;
        }
        if playlist::is_protected_playlist_name(&name) {
            self.fail_random_list("This playlist name is reserved and cannot be used.");
            return;
        }
        if !self.random_collections.any() {
            self.fail_random_list("Select at least one collection: Demos, Games or Musicians.");
            return;
        }

        let count = self.random_track_count.clamp(5, 100) as usize;
        let psid_only = self.random_format_psid && !self.random_format_rsid;
        let rsid_only = self.random_format_rsid && !self.random_format_psid;
        let year = match parse_year_range(&self.random_year) {
            Ok(year) => year,
            Err(message) => {
                self.fail_random_list(&message);
                return;
            }
        };
        let wants_headers = year.is_some()
            || self.random_chip_filter != 0
            || psid_only
            || rsid_only
            || self.random_video != 0;
        if wants_headers && !self.has_local_hvsc() {
            self.fail_random_list(
                "Year, chip count, PSID/RSID and PAL/NTSC filters need a local HVSC folder. \
                 Pick one in Settings, or clear those filters.",
            );
            return;
        }
        if wants_headers {
            self.ensure_sid_meta_index();
        }
        let meta_index = self.sid_meta_index.clone();
        let mut paths: Vec<String> = self
            .hvsc_browser
            .paths_in(self.random_collections)
            .into_iter()
            .filter(|path| {
                let meta = meta_index.as_ref().and_then(|index| index.get(path));
                random_path_matches(
                    path,
                    meta,
                    &self.random_composer,
                    year,
                    self.random_chip_filter,
                    psid_only,
                    rsid_only,
                    self.random_video,
                )
            })
            .collect();
        if paths.is_empty() {
            self.fail_random_list("No HVSC tunes match the selected filters.");
            return;
        }
        paths.shuffle(&mut rand::rng());
        paths.truncate(count);

        let path = playlist::new_playlist_path(&name);
        if path.exists() {
            let message = format!(
                "A playlist named “{}” already exists",
                playlist::playlist_display_name(&path)
            );
            self.fail_random_list(&message);
            return;
        }
        if let Err(e) = fs::create_dir_all(playlist::playlists_dir()) {
            self.fail_random_list(&format!("Could not create playlist folder: {e}"));
            return;
        }

        let mut list = Playlist::empty();
        for hvsc_path in paths {
            list.add(&self.hvsc_browser.resource_url(&hvsc_path), None);
        }
        if let Err(e) = list.save(&path) {
            self.fail_random_list(&format!("Could not save random playlist: {e}"));
            return;
        }

        let created = list.len();
        self.playlist = list;
        self.playlist_revision = self.playlist_revision.wrapping_add(1);
        self.playlist_path = path;
        self.selected_playlist_idx = 0;
        self.reset_playlist_search();
        self.refresh_playlist_files();
        self.sync_config();
        self.random_playlist_name.clear();

        let mut message = format!(
            "Created random playlist “{}” — {} tracks",
            playlist::playlist_display_name(&self.playlist_path),
            created
        );
        if created < count {
            message.push_str(&format!(" (only {created} available)"));
        }
        self.set_status(message.clone());
        // Report the result in a dialog; the Playlist view is revealed only
        // after the user acknowledges it.
        self.random_list_result = Some(message);
    }

    fn fail_random_list(&mut self, message: &str) {
        self.random_list_error = Some(message.to_string());
        self.set_status(message);
    }

    pub fn save_playlist(&mut self) {
        self.playlist_revision = self.playlist_revision.wrapping_add(1);
        if let Err(e) = self.playlist.save(&self.playlist_path) {
            self.set_status(format!("Could not save playlist: {e}"));
        }
    }

    /// Adds the current tune to the active playlist, or opens a destination
    /// picker if that playlist already contains it.
    pub fn add_current_to_playlist(&mut self) {
        if self.sid_file.name.is_empty() {
            self.set_status("No tune loaded");
            return;
        }
        let Some(source) = self.current_source.clone() else {
            self.set_status("No tune source to add");
            return;
        };
        if self.playlist.entries.iter().any(|e| e.source == source) {
            self.refresh_playlist_files();
            self.add_current_playlist_selected = self
                .playlist_files
                .iter()
                .find(|path| **path != self.playlist_path)
                .cloned();
            self.add_current_playlist_name.clear();
            self.add_current_playlist_error = None;
            self.show_add_current_playlist_dialog = true;
            return;
        }
        if self.playlist.add(&source, Some(self.current_song)) {
            self.save_playlist();
            self.set_status(format!("Added “{}” to the playlist", self.sid_file.name));
        }
    }

    pub fn add_current_to_playlist_target(&mut self, path: &Path) -> bool {
        self.add_current_playlist_error = None;
        let Some(source) = self.current_source.clone() else {
            return self.report_add_current_playlist_error("No tune source to add".to_string());
        };
        let mut target = if path == self.playlist_path {
            self.playlist.clone()
        } else {
            match Playlist::load(path) {
                Ok(playlist) => playlist,
                Err(error) => {
                    return self.report_add_current_playlist_error(format!(
                        "Could not load playlist: {error}"
                    ));
                }
            }
        };
        let name = playlist::playlist_display_name(path);
        if target.entries.iter().any(|entry| entry.source == source) {
            self.set_status(format!("Tune already exists in playlist “{name}”"));
            return true;
        }
        if !target.add(&source, Some(self.current_song)) {
            return self
                .report_add_current_playlist_error("Could not add tune to playlist".to_string());
        }
        if let Err(error) = target.save(path) {
            return self.report_add_current_playlist_error(format!(
                "Could not save playlist: {error}"
            ));
        }
        if path == self.playlist_path {
            self.playlist = target;
            self.playlist_revision = self.playlist_revision.wrapping_add(1);
            self.reset_playlist_search();
        }
        self.refresh_playlist_files();
        self.set_status(format!("Added “{}” to playlist “{name}”", self.sid_file.name));
        true
    }

    pub fn create_playlist_with_current(&mut self, name: &str) -> bool {
        self.add_current_playlist_error = None;
        let name = name.trim();
        if name.is_empty() {
            return self.report_add_current_playlist_error(
                "Enter a name for the playlist.".to_string(),
            );
        }
        if playlist::is_protected_playlist_name(name) {
            return self.report_add_current_playlist_error(
                "This playlist name is reserved and cannot be used.".to_string(),
            );
        }
        let Some(source) = self.current_source.clone() else {
            return self.report_add_current_playlist_error("No tune source to add".to_string());
        };
        let path = playlist::new_playlist_path(name);
        if path.exists() {
            return self.report_add_current_playlist_error(format!(
                "A playlist named “{}” already exists",
                playlist::playlist_display_name(&path)
            ));
        }
        if let Err(error) = fs::create_dir_all(playlist::playlists_dir()) {
            return self.report_add_current_playlist_error(format!(
                "Could not create playlist folder: {error}"
            ));
        }
        let mut playlist = Playlist::default();
        if !playlist.add(&source, Some(self.current_song)) {
            return self
                .report_add_current_playlist_error("Could not add tune to playlist".to_string());
        }
        if let Err(error) = playlist.save(&path) {
            return self
                .report_add_current_playlist_error(format!("Could not create playlist: {error}"));
        }
        self.refresh_playlist_files();
        self.set_status(format!(
            "Added “{}” to playlist “{}”",
            self.sid_file.name,
            playlist::playlist_display_name(&path)
        ));
        true
    }

    fn report_add_current_playlist_error(&mut self, message: String) -> bool {
        self.add_current_playlist_error = Some(message.clone());
        self.set_status(message);
        false
    }

    /// Fetches a SID file and writes it to a destination chosen by the user.
    /// The dialog starts with `suggested_name` so the user only has to pick a folder.
    pub fn download_sid_to_file(&mut self, source: &str, suggested_name: &str) {
        let filename = sid_download_filename(suggested_name);
        let Some(path) = rfd::FileDialog::new()
            .set_file_name(&filename)
            .add_filter("SID Files", &["sid"])
            .save_file()
        else {
            return;
        };
        let mirror = self.hvsc_browser.base_url.clone();
        match playlist::fetch_sid_bytes_with_fallback(source, &mirror) {
            Ok(bytes) => match fs::write(&path, &bytes) {
                Ok(()) => self.set_status(format!("Saved “{filename}” to {}", path.display())),
                Err(e) => self.set_status(format!("Could not save SID file: {e}")),
            },
            Err(e) => self.set_status(format!("Could not download SID file: {e}")),
        }
    }

    /// Whether the playing tune can be downloaded again from a remote mirror.
    /// Local-folder playback must hide the download buttons.
    pub fn can_download_current_sid(&self) -> bool {
        sid_source_is_from_hvsc_mirror(self.current_source.as_deref(), &self.hvsc_browser.base_url)
    }

    /// Whether the selected playlist entry can be fetched from a remote mirror.
    pub fn can_download_selected_playlist_sid(&self) -> bool {
        self.playlist
            .entries
            .get(self.selected_playlist_idx)
            .is_some_and(|entry| {
                sid_source_is_from_hvsc_mirror(
                    Some(entry.source.as_str()),
                    &self.hvsc_browser.base_url,
                )
            })
    }

    /// Saves the currently playing SID file, including when it came from HVSC.
    pub fn download_current_sid(&mut self) {
        let Some(source) = self.current_source.clone() else {
            self.set_status("No tune source to save");
            return;
        };
        let suggested = if self.sid_file.name.trim().is_empty() {
            extract_filename(&source)
        } else {
            self.sid_file.name.clone()
        };
        self.download_sid_to_file(&source, &suggested);
    }

    /// Saves the selected playlist entry's SID file.
    pub fn download_selected_playlist_sid(&mut self) {
        let Some(entry) = self
            .playlist
            .entries
            .get(self.selected_playlist_idx)
            .cloned()
        else {
            self.set_status("Select a track to download");
            return;
        };
        self.download_sid_to_file(&entry.source, &entry.display_name);
    }

    /// Downloads every SID file of the active playlist into a folder chosen by
    /// the user. Progress is reported on a channel and shown in a dialog.
    pub fn download_all_playlist_sids(&mut self) {
        if matches!(
            self.playlist_download,
            PlaylistDownloadProgress::Running { .. }
        ) {
            return;
        }
        if self.playlist.is_empty() {
            self.set_status("Playlist is empty");
            return;
        }
        let Some(dir) = rfd::FileDialog::new().pick_folder() else {
            return;
        };

        // Give each file a distinct name: m3u entries may share a display name.
        let mut used = HashSet::new();
        let mut jobs: Vec<(String, String)> = Vec::with_capacity(self.playlist.len());
        for entry in &self.playlist.entries {
            let mut name = sid_download_filename(&entry.display_name);
            if !used.insert(name.clone()) {
                let stem = name.strip_suffix(".sid").unwrap_or(&name);
                let mut n = 2;
                loop {
                    let candidate = format!("{stem}_{n}.sid");
                    if used.insert(candidate.clone()) {
                        name = candidate;
                        break;
                    }
                    n += 1;
                }
            }
            jobs.push((entry.source.clone(), name));
        }

        let total = jobs.len();
        let (tx, rx) = channel();
        self.playlist_download_rx = Some(rx);
        self.playlist_download = PlaylistDownloadProgress::Running {
            done: 0,
            total,
            current: jobs[0].1.clone(),
            failed: 0,
        };
        let mirror = self.hvsc_browser.base_url.clone();
        self.set_status(format!("Saving {total} SID files to {}…", dir.display()));

        std::thread::spawn(move || {
            let mut failed = 0usize;
            for (index, (source, name)) in jobs.iter().enumerate() {
                let result = playlist::fetch_sid_bytes_with_fallback(source, &mirror)
                    .and_then(|bytes| fs::write(dir.join(name), bytes));
                if result.is_err() {
                    failed += 1;
                }
                let _ = tx.send(PlaylistDownloadMsg::Progress {
                    done: index + 1,
                    total,
                    current: name.clone(),
                    failed,
                });
            }
            let _ = tx.send(PlaylistDownloadMsg::Finished { total, failed });
        });
    }

    /// Drains batch download progress messages so the dialog can show a bar.
    fn handle_playlist_download_progress(&mut self) {
        let Some(rx) = self.playlist_download_rx.as_ref() else {
            return;
        };
        let mut finished = None;
        let mut last = None;
        let mut disconnected = false;
        loop {
            match rx.try_recv() {
                Ok(PlaylistDownloadMsg::Progress {
                    done,
                    total,
                    current,
                    failed,
                }) => {
                    last = Some((done, total, failed));
                    self.playlist_download = PlaylistDownloadProgress::Running {
                        done,
                        total,
                        current,
                        failed,
                    };
                }
                Ok(PlaylistDownloadMsg::Finished { total, failed }) => {
                    finished = Some((total, failed))
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }
        if let Some((total, failed)) = finished {
            self.playlist_download_rx = None;
            self.playlist_download = PlaylistDownloadProgress::Finished { total, failed };
            if failed == 0 {
                self.set_status(format!("Saved {total} SID files"));
            } else {
                self.set_status(format!(
                    "Saved {} of {total} SID files ({failed} failed)",
                    total - failed
                ));
            }
        } else if disconnected {
            // The worker exited without reporting a result (e.g. panicked).
            self.playlist_download_rx = None;
            if let Some((done, total, failed)) = last {
                self.playlist_download = PlaylistDownloadProgress::Finished {
                    total,
                    failed: failed + total.saturating_sub(done),
                };
            } else {
                self.playlist_download = PlaylistDownloadProgress::Idle;
            }
        }
    }

    /// Downloads the Kokoro-82M repository into the folder chosen in Settings.
    ///
    /// The folder is validated before spawning a worker; a missing folder is
    /// reported through the dialog instead of starting a doomed download.
    pub fn download_dj_model(&mut self) {
        if matches!(self.dj_download, ModelDownloadProgress::Running { .. }) {
            return;
        }
        let Some(folder) = self.dj.model_path().map(|path| path.to_path_buf()) else {
            let message = "Choose a model folder before downloading.";
            self.set_status(format!("Kokoro download: {message}"));
            self.dj_download = ModelDownloadProgress::Error(message.into());
            return;
        };
        if let Err(error) = engine::dj::validate_model_folder(&folder) {
            self.set_status(format!("Kokoro download: {error}"));
            self.dj_download = ModelDownloadProgress::Error(error);
            return;
        }

        let (tx, rx) = channel();
        self.dj_download_rx = Some(rx);
        self.dj_download = ModelDownloadProgress::Running {
            done_files: 0,
            total_files: 0,
            current_file: String::new(),
            current_url: engine::dj::MODEL_SOURCE_URL.to_string(),
            failed: 0,
            bytes_done: 0,
            bytes_total: None,
        };
        self.set_status(format!("Downloading Kokoro-82M to {}…", folder.display()));

        std::thread::spawn(move || {
            if let Err(error) = engine::dj::download_model_folder(&folder, |event| {
                let _ = tx.send(event);
            }) {
                let _ = tx.send(ModelDownloadProgress::Error(error));
            }
        });
    }

    /// Drains model download events so the Settings dialog can show live bars.
    fn handle_dj_download_progress(&mut self) {
        let Some(rx) = self.dj_download_rx.as_ref() else {
            return;
        };
        let mut disconnected = false;
        loop {
            match rx.try_recv() {
                Ok(event @ ModelDownloadProgress::Running { .. }) => {
                    self.dj_download = event;
                }
                Ok(ModelDownloadProgress::Finished {
                    total_files,
                    failed,
                }) => {
                    self.dj_download_rx = None;
                    self.dj_download = ModelDownloadProgress::Finished {
                        total_files,
                        failed,
                    };
                    if failed == 0 {
                        self.set_status(format!(
                            "Kokoro-82M download complete: {total_files} files."
                        ));
                    } else {
                        self.set_status(format!(
                            "Kokoro-82M download finished: {total_files} files, {failed} failed."
                        ));
                    }
                    return;
                }
                Ok(ModelDownloadProgress::Error(message)) => {
                    self.dj_download_rx = None;
                    self.dj_download = ModelDownloadProgress::Error(message.clone());
                    self.set_status(format!("Kokoro download failed: {message}"));
                    return;
                }
                Ok(ModelDownloadProgress::Idle) => {}
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }
        if disconnected {
            self.dj_download_rx = None;
            self.dj_download = ModelDownloadProgress::Error(
                "The Kokoro download worker stopped unexpectedly.".into(),
            );
            self.set_status("Kokoro download failed: the worker stopped unexpectedly.");
        }
    }

    /// Clears the track search when the active playlist changes, so a query
    /// typed for one list never silently filters a different one.
    fn reset_playlist_search(&mut self) {
        self.playlist_search.clear();
        self.playlist_search_match = 0;
        self.playlist_search_cache = (String::new(), 0, Vec::new());
        self.playlist_scroll_to_selected = false;
        self.playlist_drag_from = None;
    }

    /// Playlist indices currently matching the search box (cached across frames).
    pub fn playlist_search_matches(&mut self) -> &[usize] {
        if self.playlist_search_cache.0 != self.playlist_search
            || self.playlist_search_cache.1 != self.playlist_revision
        {
            self.playlist_search_cache.0.clear();
            self.playlist_search_cache.0.push_str(&self.playlist_search);
            self.playlist_search_cache.1 = self.playlist_revision;
            self.playlist_search_cache.2 =
                playlist_search_indices(&self.playlist.entries, &self.playlist_search);
        }
        &self.playlist_search_cache.2
    }

    /// Keeps the search cursor aligned when a row is selected directly.
    pub fn sync_playlist_search_cursor(&mut self) {
        let selected = self.selected_playlist_idx;
        let matches = self.playlist_search_matches();
        if let Some(pos) = matches.iter().position(|&idx| idx == selected) {
            self.playlist_search_match = pos;
        }
    }

    /// Selects a search match and scrolls the playlist to that index.
    pub fn goto_playlist_search_match(&mut self, cursor: usize) {
        let matches = self.playlist_search_matches();
        if matches.is_empty() {
            self.playlist_search_match = 0;
            return;
        }
        let cursor = cursor.min(matches.len() - 1);
        let target = matches[cursor];
        self.playlist_search_match = cursor;
        self.selected_playlist_idx = target;
        self.playlist_scroll_to_selected = true;
    }

    /// Starts playback of the whole active playlist from its first track.
    pub fn play_all(&mut self) {
        if !self.playlist.is_empty() {
            self.play_playlist_index(0);
        }
    }

    /// Removes the selected track from the active playlist and persists it.
    pub fn remove_playlist_track(&mut self) {
        if self.playlist.is_empty() {
            return;
        }
        self.playlist.remove(self.selected_playlist_idx);
        if self.selected_playlist_idx >= self.playlist.len() && !self.playlist.is_empty() {
            self.selected_playlist_idx = self.playlist.len() - 1;
        }
        self.save_playlist();
        self.set_status(format!(
            "Removed “{}” from the playlist",
            playlist::playlist_display_name(&self.playlist_path)
        ));
    }

    /// Moves the selected playlist entry to the final index `to`, keeping the
    /// selection on the moved track and persisting the new order.
    pub fn move_selected_playlist_entry(&mut self, to: usize) {
        let from = self.selected_playlist_idx;
        if from >= self.playlist.len() {
            return;
        }
        let name = self.playlist.entries[from].display_name.clone();
        let Some(new_index) = self.playlist.move_entry(from, to) else {
            return;
        };
        self.selected_playlist_idx = new_index;
        self.playlist_scroll_to_selected = true;
        self.save_playlist();
        self.set_status(format!(
            "Moved “{name}” to position {} of {}",
            new_index + 1,
            self.playlist.len()
        ));
    }

    /// Moves the selected track one position up.
    pub fn move_selected_track_up(&mut self) {
        if self.selected_playlist_idx > 0 {
            self.move_selected_playlist_entry(self.selected_playlist_idx - 1);
        }
    }

    /// Moves the selected track one position down.
    pub fn move_selected_track_down(&mut self) {
        let next = self.selected_playlist_idx + 1;
        if next < self.playlist.len() {
            self.move_selected_playlist_entry(next);
        }
    }

    /// Moves the selected track to the top of the playlist.
    pub fn move_selected_track_to_top(&mut self) {
        self.move_selected_playlist_entry(0);
    }

    /// Moves the selected track to the bottom of the playlist.
    pub fn move_selected_track_to_bottom(&mut self) {
        let last = self.playlist.len().saturating_sub(1);
        self.move_selected_playlist_entry(last);
    }

    /// Clears every track of the active playlist and persists it.
    pub fn clear_playlist_tracks(&mut self) {
        self.playlist.entries.clear();
        self.selected_playlist_idx = 0;
        self.playlist_drag_from = None;
        self.save_playlist();
        self.set_status("Playlist cleared");
    }

    /// Deletes the active playlist file and activates the next playlist in the
    /// library, or a fresh empty `Default.m3u` when none is left. Playback keeps
    /// running untouched.
    pub fn delete_active_playlist(&mut self) {
        let path = self.playlist_path.clone();
        let name = playlist::playlist_display_name(&path);
        if playlist::is_protected_playlist_name(&name) {
            self.set_status("This playlist is built in and cannot be deleted.");
            return;
        }
        if let Err(e) = fs::remove_file(&path)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            self.set_status(format!("Could not delete playlist: {e}"));
            return;
        }

        self.playlist_files.retain(|p| *p != path);
        self.selected_playlist_idx = 0;
        self.reset_playlist_search();

        if let Some(next) = self.playlist_files.first().cloned() {
            self.playlist = Playlist::load(&next).unwrap_or_default();
            self.playlist_path = next;
        } else {
            let dir = playlist::playlists_dir();
            let _ = fs::create_dir_all(&dir);
            let fallback = dir.join("Default.m3u");
            let _ = Playlist::default().save(&fallback);
            self.playlist = Playlist::default();
            self.playlist_path = fallback;
        }
        self.playlist_revision = self.playlist_revision.wrapping_add(1);

        self.refresh_playlist_files();
        self.sync_config();
        self.set_status(format!("Deleted playlist “{name}”"));
    }

    /// Renames the active playlist file, keeping it in its own directory.
    /// Returns `false` when the name is empty, already taken or the file cannot
    /// be moved.
    pub fn rename_playlist(&mut self, name: &str) -> bool {
        self.rename_playlist_error = None;
        if name.trim().is_empty() {
            let message = "Playlist name cannot be empty".to_string();
            self.rename_playlist_error = Some(message.clone());
            self.set_status(message);
            return false;
        }
        if playlist::is_protected_playlist_path(&self.playlist_path) {
            let message = "This playlist is built in and cannot be renamed.".to_string();
            self.rename_playlist_error = Some(message.clone());
            self.set_status(message);
            return false;
        }
        if playlist::is_protected_playlist_name(name) {
            let message = "This playlist name is reserved and cannot be used.".to_string();
            self.rename_playlist_error = Some(message.clone());
            self.set_status(message);
            return false;
        }

        let parent = self
            .playlist_path
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(playlist::playlists_dir);
        let new_path = parent.join(format!("{}.m3u", playlist::sanitize_playlist_name(name)));
        if new_path == self.playlist_path {
            return true;
        }
        if new_path.exists() {
            let message = format!(
                "A playlist named “{}” already exists",
                playlist::playlist_display_name(&new_path)
            );
            self.rename_playlist_error = Some(message.clone());
            self.set_status(message);
            return false;
        }
        if let Err(e) = fs::rename(&self.playlist_path, &new_path) {
            let message = format!("Could not rename playlist: {e}");
            self.rename_playlist_error = Some(message.clone());
            self.set_status(message);
            return false;
        }

        self.playlist_path = new_path;
        self.refresh_playlist_files();
        self.sync_config();
        self.set_status(format!(
            "Renamed playlist to “{}”",
            playlist::playlist_display_name(&self.playlist_path)
        ));
        true
    }

    /// Opens the OS file manager on the playlist library folder.
    pub fn open_playlist_folder(&mut self) {
        let dir = playlist::playlists_dir();
        if let Err(error) = fs::create_dir_all(&dir) {
            self.set_status(format!("Could not create playlist folder: {error}"));
            return;
        }

        // macOS has no `xdg-open`: Finder is launched through `/usr/bin/open`.
        // Windows uses Explorer, and other desktops use the freedesktop helper.
        #[cfg(target_os = "macos")]
        let result = std::process::Command::new("/usr/bin/open")
            .arg(&dir)
            .spawn();
        #[cfg(windows)]
        let result = std::process::Command::new("explorer").arg(&dir).spawn();
        #[cfg(not(any(windows, target_os = "macos")))]
        let result = std::process::Command::new("xdg-open").arg(&dir).spawn();

        match result {
            Ok(_) => self.set_status(format!("Opening playlist folder {}", dir.display())),
            Err(error) => self.set_status(format!("Could not open playlist folder: {error}")),
        }
    }

    /// Saves the active playlist to a user-chosen location ("Save As"). A copy
    /// is also placed in the playlist library so the list shows up in the
    /// Library dropdown; that library copy becomes the active playlist.
    pub fn save_playlist_as(&mut self) -> bool {
        let dialog = rfd::FileDialog::new();
        let Some(path) = dialog.add_filter("Playlists", &["m3u"]).save_file() else {
            return false;
        };

        let m3u: String = self
            .playlist
            .entries
            .iter()
            .map(|e| {
                if let Some(sub) = e.subsong {
                    format!("{}@{}\n", e.source, sub)
                } else {
                    format!("{}\n", e.source)
                }
            })
            .collect();
        if let Err(e) = fs::write(&path, m3u) {
            self.set_status(format!("Could not save playlist: {e}"));
            return false;
        }

        let library = playlist::playlists_dir();
        let mut active = path.clone();
        // Saving directly into the library needs no second copy.
        if path.parent() != Some(library.as_path()) {
            if let Err(e) = fs::create_dir_all(&library) {
                self.set_status(format!("Could not create playlist folder: {e}"));
                return false;
            }
            let stem = path
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "Playlist".to_string());
            let stem = playlist::sanitize_playlist_name(&stem);
            let mut copy = library.join(format!("{stem}.m3u"));
            let mut suffix = 2;
            while copy.exists() {
                copy = library.join(format!("{stem} ({suffix}).m3u"));
                suffix += 1;
            }
            if let Err(e) = fs::copy(&path, &copy) {
                self.set_status(format!("Could not copy playlist to library: {e}"));
                return false;
            }
            active = copy;
        }

        self.playlist_path = active.clone();
        self.refresh_playlist_files();
        self.sync_config();
        if active == path {
            self.set_status(format!("Saved playlist to {}", path.display()));
        } else {
            self.set_status(format!(
                "Saved playlist to {} (library copy: {})",
                path.display(),
                active.display()
            ));
        }
        true
    }

    /// Makes `path` the active playlist without starting playback.
    pub fn select_playlist(&mut self, path: PathBuf) {
        if path == self.playlist_path {
            return;
        }
        self.cancel_sleep_timer();
        match Playlist::load(&path) {
            Ok(loaded) => {
                self.playlist = loaded;
                self.playlist_revision = self.playlist_revision.wrapping_add(1);
                self.playlist_path = path.clone();
                self.selected_playlist_idx = 0;
                self.reset_playlist_search();
                self.refresh_playlist_files();
                self.sync_config();
                self.set_status(format!(
                    "Playlist “{}” — {} tracks",
                    playlist::playlist_display_name(&self.playlist_path),
                    self.playlist.len()
                ));
            }
            Err(e) => {
                self.set_status(format!("Could not load playlist: {e}"));
            }
        }
    }

    /// Batch picker for adding several SID files to the playlist at once. Each
    /// newly added track becomes the selected entry; the first added track is
    /// played.
    pub fn add_files_dialog(&mut self) {
        if let Some(paths) = rfd::FileDialog::new()
            .add_filter("SID Files", &["sid"])
            .pick_files()
        {
            let mut added_count = 0usize;
            let mut first: Option<(usize, SidFile, String)> = None;
            for path in paths {
                let path_str = path.to_string_lossy().to_string();
                if let Ok(sid) = SidFile::load(&path) {
                    if self.playlist.add(&path_str, None) {
                        let idx = self.playlist.len() - 1;
                        if first.is_none() {
                            first = Some((idx, sid, path_str));
                        }
                        added_count += 1;
                    }
                }
            }
            if let Some((idx, _sid, _path_str)) = first {
                self.save_playlist();
                self.selected_playlist_idx = idx;
                self.set_status(format!("Added {} files to the playlist", added_count));
            }
        }
    }

    /// Start an HVSC search in the background. The result lands in
    /// [`SidcraftApp::handle_async_hvsc`].
    pub fn start_hvsc_search(&mut self) {
        let query = self.hvsc_search_query.trim().to_string();
        if query.is_empty() {
            return;
        }
        self.hvsc_search_error = None;
        self.hvsc_advanced_search_completed = false;
        self.hvsc_loading = true;
        self.hvsc_search_results.clear();
        let tx = self.hvsc_async_tx.clone();
        let browser = self.hvsc_browser.clone();
        let generation = self.hvsc_generation();
        self.set_status(format!("Searching HVSC for \"{query}\"…"));
        std::thread::spawn(move || match browser.search(&query) {
            Ok(results) => {
                let _ = tx.send(HvscAsyncMsg::SearchDone {
                    generation,
                    results,
                });
            }
            Err(e) => {
                let _ = tx.send(HvscAsyncMsg::Error {
                    generation,
                    message: e.to_string(),
                });
            }
        });
    }

    /// Filters the loaded HVSC index with the same collection and header
    /// criteria used by Random List, without limiting the result count.
    pub fn start_hvsc_advanced_search(&mut self) {
        self.hvsc_search_error = None;
        self.hvsc_advanced_search_completed = false;
        self.hvsc_search_results.clear();
        self.hvsc_search_selected = 0;
        self.hvsc_loading = false;

        if !self.random_collections.any() {
            self.hvsc_search_error =
                Some("Select at least one collection: Demos, Games or Musicians.".into());
            self.set_status("Advanced search needs at least one collection.");
            return;
        }

        let psid_only = self.random_format_psid && !self.random_format_rsid;
        let rsid_only = self.random_format_rsid && !self.random_format_psid;
        let year = match parse_year_range(&self.random_year) {
            Ok(year) => year,
            Err(message) => {
                self.hvsc_search_error = Some(message.clone());
                self.set_status(message);
                return;
            }
        };
        let wants_headers = year.is_some()
            || self.random_chip_filter != 0
            || psid_only
            || rsid_only
            || self.random_video != 0;
        if wants_headers && !self.has_local_hvsc() {
            let message = "Year, chip count, PSID/RSID and PAL/NTSC filters need a local HVSC folder. \
                           Pick one in Settings, or clear those filters.";
            self.hvsc_search_error = Some(message.into());
            self.set_status(message);
            return;
        }
        if wants_headers {
            self.random_list_error = None;
            self.ensure_sid_meta_index();
            if self.sid_meta_index.is_none() {
                let message = self
                    .random_list_error
                    .clone()
                    .unwrap_or_else(|| "Could not load local HVSC header metadata.".into());
                self.hvsc_search_error = Some(message.clone());
                self.set_status(message);
                return;
            }
        }

        let query = self.hvsc_search_query.trim();
        let candidates = if query.is_empty() {
            self.hvsc_browser.paths_in(self.random_collections)
        } else {
            match self.hvsc_browser.search_all(query) {
                Ok(paths) => paths,
                Err(error) => {
                    let message = format!("Could not search the HVSC index: {error}");
                    self.hvsc_search_error = Some(message.clone());
                    self.set_status(message);
                    return;
                }
            }
        };
        let meta_index = self.sid_meta_index.clone();
        self.hvsc_search_results = candidates
            .into_iter()
            .filter(|path| self.random_collections.matches(path))
            .filter(|path| {
                let meta = meta_index.as_ref().and_then(|index| index.get(path));
                random_path_matches(
                    path,
                    meta,
                    &self.random_composer,
                    year,
                    self.random_chip_filter,
                    psid_only,
                    rsid_only,
                    self.random_video,
                )
            })
            .collect();
        self.hvsc_advanced_search_completed = true;
        self.hvsc_loading = false;
        self.set_status(format!(
            "Found {} tunes matching the advanced search",
            self.hvsc_search_results.len()
        ));
    }

    pub fn hvsc_go_up(&mut self) {
        let current = self.hvsc_browser.current_path.trim_end_matches('/');
        if current.is_empty() {
            return;
        }
        let parent = match current.rfind('/') {
            Some(0) | None => "/".to_string(),
            Some(pos) => format!("{}/", &current[..pos]),
        };
        self.hvsc_open_dir(&parent);
    }

    pub fn hvsc_open_dir(&mut self, path: &str) {
        let mut target = if path.is_empty() {
            "/".to_string()
        } else if path.starts_with('/') {
            path.to_string()
        } else {
            format!("/{path}")
        };
        if target.len() > 1 && !target.ends_with('/') {
            target.push('/');
        }

        self.hvsc_loading = true;
        self.hvsc_search_results.clear();
        self.set_status(format!("Browsing {target}…"));

        let tx = self.hvsc_async_tx.clone();
        let mut browser = self.hvsc_browser.clone();
        let generation = self.hvsc_generation();
        std::thread::spawn(move || {
            browser.current_path = target.clone();
            match browser.list() {
                Ok(entries) => {
                    let _ = tx.send(HvscAsyncMsg::EntriesLoaded {
                        generation,
                        path: target,
                        entries,
                    });
                }
                Err(e) => {
                    let _ = tx.send(HvscAsyncMsg::Error {
                        generation,
                        message: e.to_string(),
                    });
                }
            }
        });
    }

    pub fn hvsc_fetch(&mut self, path: &str) {
        // Do not set `hvsc_loading` here: that flag swaps the browser list for
        // a spinner, and fetching a single tune should leave the list in place.
        self.set_status(format!("Loading {path}…"));
        let tx = self.hvsc_async_tx.clone();
        let browser = self.hvsc_browser.clone();
        let generation = self.hvsc_generation();
        let path = path.to_string();
        // Store the full URL in the playlist so entries stay loadable even when
        // they are played outside the HVSC browser.
        let source = browser.resource_url(&path);
        std::thread::spawn(move || match browser.fetch_entry(&path) {
            Ok(sid) => {
                let subsong = sid.start_song;
                let _ = tx.send(HvscAsyncMsg::SongDownloaded {
                    generation,
                    sid,
                    source,
                    subsong,
                });
            }
            Err(e) => {
                let _ = tx.send(HvscAsyncMsg::Error {
                    generation,
                    message: e.to_string(),
                });
            }
        });
    }

    fn handle_async_hvsc(&mut self) {
        let current_generation = self.hvsc_generation();
        while let Ok(msg) = self.hvsc_async_rx.try_recv() {
            // A mirror switch invalidates everything already in flight.
            if msg.generation() != current_generation {
                continue;
            }
            self.hvsc_loading = false;
            match msg {
                HvscAsyncMsg::EntriesLoaded { path, entries, .. } => {
                    self.hvsc_browser.current_path = path;
                    self.hvsc_browser.entries = entries;
                    self.hvsc_browser.selected = 0;
                }
                HvscAsyncMsg::SearchDone { results, .. } => {
                    self.hvsc_search_results = results;
                    self.hvsc_search_selected = 0;
                    self.set_status(format!("Found {} tunes", self.hvsc_search_results.len()));
                }
                HvscAsyncMsg::SongDownloaded {
                    sid,
                    source,
                    subsong,
                    ..
                } => {
                    self.cancel_sleep_timer();
                    // Playing a tune from the HVSC browser must not touch the
                    // playlist: only explicit user actions should add tracks.
                    // Keep the browser open as well; the Player tab is one click
                    // away when the user wants to watch it.
                    self.load_sid_direct(sid, Some(subsong), Some(source));
                }
                HvscAsyncMsg::Error { message, .. } => {
                    self.set_status(format!("HVSC error: {message}"));
                }
            }
        }
    }

    /// HVSC SID path for the tune this lookup applies to.
    ///
    /// While a tune is playing, only its own source is considered so a local
    /// file can never fall back to an unrelated HVSC selection. With no tune
    /// playing, an explicitly selected playlist/HVSC entry may still be used.
    pub fn active_sid_hvsc_path(&self) -> Option<String> {
        if let Some(source) = self.current_source.as_deref() {
            return hvsc_sid_path(source);
        }
        self.playlist
            .entries
            .get(self.selected_playlist_idx)
            .and_then(|entry| hvsc_sid_path(&entry.source))
            .or_else(|| {
                self.hvsc_browser
                    .entries
                    .get(self.hvsc_browser.selected)
                    .filter(|entry| !entry.is_dir)
                    .and_then(|entry| hvsc_sid_path(&entry.path))
            })
    }

    /// STIL entry for the tune that is currently loaded, when it comes from HVSC.
    pub fn active_stil_info(&self) -> Option<&StilEntry> {
        let path = self.active_sid_hvsc_path()?;
        self.hvsc_browser.stil.as_ref()?.get(&path)
    }

    /// Rebuilds the cached single-line STIL marquee string for the active track.
    pub fn refresh_stil_marquee_text(&mut self) {
        self.cached_stil_marquee_text = self.active_stil_info().and_then(|entry| {
            let comment = entry
                .comment
                .as_deref()
                .map(|c| c.split_whitespace().collect::<Vec<_>>().join(" "))
                .filter(|c| !c.is_empty())?;
            let title = entry
                .title
                .as_deref()
                .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
                .filter(|s| !s.is_empty());
            Some(match title {
                Some(title) => format!("{title}, {comment}"),
                None => comment,
            })
        });
    }

    pub fn active_mystil_info(&self) -> Option<&MyStilEntry> {
        let source = self.current_source.as_deref()?;
        self.my_stil.find(source, self.current_song)
    }

    pub fn refresh_mystil_marquee_text(&mut self) {
        self.cached_mystil_marquee_text = self.active_mystil_info().map(|entry| {
            entry
                .comment
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        });
    }

    pub fn open_mystil_editor(&mut self, source: String, subsong: u16) {
        let existing = self.my_stil.find(&source, subsong);
        self.my_stil_editor = Some(MyStilEditor {
            title: extract_filename(&source),
            comment: existing.map_or_else(String::new, |entry| entry.comment.clone()),
            source,
            subsong,
        });
    }

    pub fn save_mystil_editor(&mut self) {
        let Some(editor) = self.my_stil_editor.take() else {
            return;
        };
        if editor.comment.trim().is_empty() {
            self.my_stil_editor = Some(editor);
            self.set_status("MySTIL note cannot be empty");
            return;
        }
        let now = Local::now().to_rfc3339();
        let previous_notes = self.my_stil.clone();
        let previous = self.my_stil.find(&editor.source, editor.subsong).cloned();
        let created_at = previous
            .as_ref()
            .map_or_else(|| now.clone(), |entry| entry.created_at.clone());
        let updated_at = previous.as_ref().map(|_| now.clone());
        self.my_stil.upsert(MyStilEntry {
            source: editor.source.clone(),
            subsong: editor.subsong,
            comment: editor.comment.trim().to_string(),
            created_at,
            updated_at,
        });
        if let Err(error) = self.save_mystil_file() {
            self.my_stil = previous_notes;
            self.my_stil_editor = Some(editor);
            self.set_status(format!("Could not save MySTIL.json: {error}"));
        } else {
            self.my_stil_editor = None;
            self.mystil_marquee_started_at = Instant::now();
            self.refresh_mystil_marquee_text();
            self.set_status("MySTIL note saved");
        }
    }

    fn save_mystil_file(&self) -> std::io::Result<()> {
        if let Some(error) = &self.my_stil_load_error {
            return Err(std::io::Error::other(format!(
                "{error}; fix or remove the file and restart SidCraft before saving"
            )));
        }
        self.my_stil
            .save(&playlist::playlists_dir().join("MySTIL.json"))
    }

    pub fn delete_mystil_entry(&mut self, source: &str, subsong: u16) {
        let previous = self.my_stil.clone();
        if !self.my_stil.remove(source, subsong) {
            return;
        }
        match self.save_mystil_file() {
            Ok(()) => {
                self.refresh_mystil_marquee_text();
                self.set_status("MySTIL note deleted");
            }
            Err(error) => {
                self.my_stil = previous;
                self.set_status(format!("Could not save MySTIL.json: {error}"));
            }
        }
    }

    pub fn delete_all_mystil_entries(&mut self) {
        if self.my_stil.entries.is_empty() {
            return;
        }
        let previous = self.my_stil.clone();
        self.my_stil.entries.clear();
        match self.save_mystil_file() {
            Ok(()) => {
                self.last_mystil_scroll_target = None;
                self.refresh_mystil_marquee_text();
                self.set_status("All MySTIL notes deleted");
            }
            Err(error) => {
                self.my_stil = previous;
                self.set_status(format!("Could not save MySTIL.json: {error}"));
            }
        }
    }

    pub fn import_mystil_json(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("MySTIL JSON", &["json"])
            .pick_file()
        else {
            return;
        };
        match MyStil::load(&path) {
            Ok(imported) => {
                let previous = self.my_stil.clone();
                let count = self.my_stil.merge(imported);
                match self.save_mystil_file() {
                    Ok(()) => {
                        self.refresh_mystil_marquee_text();
                        self.set_status(format!("Merged {count} MySTIL record(s)"));
                    }
                    Err(error) => {
                        self.my_stil = previous;
                        self.set_status(format!("Could not save merged MySTIL notes: {error}"))
                    }
                }
            }
            Err(error) => self.set_status(format!("Could not import MySTIL JSON: {error}")),
        }
    }

    pub fn export_mystil(&mut self, format: &str) {
        let (filter, extension) = match format {
            "json" => ("MySTIL JSON", "json"),
            "txt" => ("Text", "txt"),
            "md" => ("Markdown", "md"),
            _ => return,
        };
        let Some(mut path) = rfd::FileDialog::new()
            .add_filter(filter, &[extension])
            .set_file_name(format!("MySTIL.{extension}"))
            .save_file()
        else {
            return;
        };
        if path.extension().and_then(|value| value.to_str()) != Some(extension) {
            path.set_extension(extension);
        }
        let result = match format {
            "json" => serde_json::to_string_pretty(&self.my_stil)
                .map_err(std::io::Error::other)
                .and_then(|contents| fs::write(&path, contents)),
            "txt" => fs::write(&path, self.my_stil.to_text()),
            "md" => fs::write(&path, self.my_stil.to_markdown()),
            _ => unreachable!(),
        };
        match result {
            Ok(()) => self.set_status(format!("Exported MySTIL to {}", path.display())),
            Err(error) => self.set_status(format!("Could not export MySTIL: {error}")),
        }
    }

    pub fn play_mystil_track(&mut self, source: String, subsong: u16, seconds: u64) {
        self.cancel_sleep_timer();
        if self
            .current_source
            .as_deref()
            .is_some_and(|active| mystil::same_track(active, self.current_song, &source, subsong))
        {
            let fraction = seconds as f32 / self.song_timeout.as_secs_f32().max(1.0);
            self.seek_to_fraction(fraction);
            return;
        }

        if let Some(index) = self.playlist.entries.iter().position(|entry| {
            mystil::same_track(&entry.source, subsong, &source, subsong)
                && entry.subsong.map_or(true, |listed| listed == subsong)
        }) {
            self.selected_playlist_idx = index;
        }

        match playlist::fetch_sid_bytes_with_fallback(&source, &self.hvsc_browser.base_url)
            .and_then(|bytes| SidFile::parse(&bytes).map_err(std::io::Error::other))
        {
            Ok(sid) => {
                self.load_sid_direct(sid, Some(subsong), Some(source));
                self.pending_mystil_seek = Some(seconds);
            }
            Err(error) => self.set_status(format!("Could not play MySTIL track: {error}")),
        }
    }

    /// Sets the star rating for the loaded tune (0 clears it).
    pub fn set_active_rating(&mut self, stars: u8) {
        if self.sid_file.md5.is_empty() {
            return;
        }
        let md5 = self.sid_file.md5.clone();
        self.library.set_rating(&md5, stars);
        self.cached_stats = None;
        self.library.save_if_dirty();
        // Keep the "Rated Tunes" playlist in sync with the new star value, so
        // a cleared rating drops the tune and a new rating re-adds it.
        self.sync_rated_playlist();
    }

    /// Rebuilds the "Rated Tunes" playlist from the current ratings. Tracks
    /// with 0 stars are left out, stars 1-5 are kept, ordered by most recent
    /// rating first.
    pub fn sync_rated_playlist(&mut self) {
        let path = playlist::new_playlist_path("Rated Tunes");
        let rated = self.library.rated_entries();
        let mut list = Playlist::empty();
        for entry in &rated {
            let source = if let Some(rel) = playlist::hvsc_relative_path(&entry.path) {
                self.hvsc_browser.resource_url(&rel)
            } else {
                entry.path.clone()
            };
            list.add(&source, None);
        }
        if let Err(e) = list.save(&path) {
            self.set_status(format!("Could not save the rated playlist: {e}"));
        }
    }

    /// Loads a tune from the play history and starts playback.
    pub fn play_history_entry(&mut self, index: usize) {
        let Some(entry) = self.library.history.get(index).cloned() else {
            return;
        };
        self.cancel_sleep_timer();
        let mirror = self.hvsc_browser.base_url.clone();
        match playlist::fetch_sid_bytes_with_fallback(&entry.path, &mirror) {
            Ok(bytes) => match SidFile::parse(&bytes) {
                Ok(sid) => {
                    self.load_sid_direct(sid, Some(entry.subsong), Some(entry.path));
                }
                Err(e) => self.set_status(format!("Could not open history entry: {e}")),
            },
            Err(e) => self.set_status(format!("Could not fetch history entry: {e}")),
        }
    }

    pub fn play_stats_tune(&mut self, source: String) {
        self.cancel_sleep_timer();
        let mirror = self.hvsc_browser.base_url.clone();
        match playlist::fetch_sid_bytes_with_fallback(&source, &mirror) {
            Ok(bytes) => match SidFile::parse(&bytes) {
                Ok(sid) => self.load_sid_direct(sid, None, Some(source)),
                Err(error) => self.set_status(format!("Could not open statistics tune: {error}")),
            },
            Err(error) => self.set_status(format!("Could not fetch statistics tune: {error}")),
        }
    }

    /// Builds the local HVSC header index the first time a header filter is
    /// used. Remote mirrors cannot answer these filters without downloading
    /// every file, so the controls stay disabled there.
    pub fn ensure_sid_meta_index(&mut self) {
        if self.sid_meta_index.is_some() {
            return;
        }
        let Some(root) = local_hvsc_root(&self.hvsc_browser.base_url) else {
            return;
        };
        self.set_status("Indexing local HVSC headers…");
        match SidMetaIndex::load_or_scan(&root) {
            Ok(index) => {
                let count = index.len();
                self.sid_meta_index = Some(Arc::new(index));
                self.set_status(format!("Indexed headers for {count} SID files"));
            }
            Err(e) => {
                self.random_list_error = Some(format!("Could not index HVSC headers: {e}"));
            }
        }
    }

    /// True when the active mirror is a local folder, so header filters work.
    pub fn has_local_hvsc(&self) -> bool {
        local_hvsc_root(&self.hvsc_browser.base_url).is_some()
    }

    /// Opens the CSDb release dialog for the active HVSC SID.
    pub fn fetch_sid_releases(&mut self) {
        if self
            .csdb_releases
            .as_ref()
            .is_some_and(|dialog| dialog.loading)
        {
            return;
        }
        let Some(sid_path) = self.active_sid_hvsc_path() else {
            self.set_status("Play an HVSC SID file first");
            return;
        };

        self.csdb_releases = Some(CsdbReleasesDialog {
            sid_path: sid_path.clone(),
            releases: Vec::new(),
            loading: true,
            error: None,
        });
        self.set_status(format!("Fetching CSDb releases for {sid_path}…"));
        let generation = self.csdb_generation.fetch_add(1, Ordering::SeqCst) + 1;
        let tx = self.csdb_async_tx.clone();
        std::thread::spawn(move || {
            let message = match csdb::fetch_releases(&sid_path) {
                Ok(releases) => CsdbAsyncMsg::Loaded {
                    generation,
                    releases,
                },
                Err(message) => CsdbAsyncMsg::Error {
                    generation,
                    message,
                },
            };
            let _ = tx.send(message);
        });
    }

    pub fn request_release_artwork(&mut self) {
        let sid_path = self.active_sid_hvsc_path();
        let sid_md5 = self.sid_file.md5.clone();
        let lookup_key = if sid_md5.is_empty() {
            sid_path.as_ref().map(|path| format!("path:{path}"))
        } else {
            Some(format!("md5:{}", sid_md5.to_ascii_lowercase()))
        };
        let changed = lookup_key != self.release_artwork_lookup_key;
        if changed {
            self.release_artwork_generation = self.release_artwork_generation.wrapping_add(1);
            self.release_artwork_lookup_key = lookup_key.clone();
            self.release_artwork_texture = None;
            self.release_artwork_reveal_started_at = None;
            self.release_artwork_reveal_order.clear();
            self.release_artwork_resolved = false;
        }

        let Some(lookup_key) = lookup_key else {
            self.release_artwork_resolved = true;
            return;
        };
        if self.release_artwork_resolved
            || (!changed && Instant::now() < self.release_artwork_retry_at)
        {
            return;
        }

        self.release_artwork_retry_at = Instant::now() + Duration::from_secs(60);
        let generation = self.release_artwork_generation;
        let tx = self.release_artwork_tx.clone();
        let repaint_ctx = self.repaint_ctx.clone();
        std::thread::spawn(move || {
            let result = csdb::fetch_artwork(sid_path.as_deref(), &sid_md5);
            let _ = tx.send(ReleaseArtworkMsg {
                generation,
                lookup_key,
                result,
            });
            repaint_ctx.request_repaint();
        });
    }

    pub fn handle_release_artwork(&mut self, ctx: &egui::Context) {
        while let Ok(message) = self.release_artwork_rx.try_recv() {
            if message.generation != self.release_artwork_generation
                || self.release_artwork_lookup_key.as_deref() != Some(&message.lookup_key)
            {
                continue;
            }
            match message.result {
                Ok(Some(image)) => {
                    let color_image = egui::ColorImage::from_rgba_unmultiplied(
                        [image.width() as usize, image.height() as usize],
                        image.as_raw(),
                    );
                    self.release_artwork_texture = Some((
                        message.lookup_key,
                        ctx.load_texture(
                            "csdb-release-artwork",
                            color_image,
                            egui::TextureOptions::LINEAR,
                        ),
                    ));
                    let mut reveal_order: Vec<usize> = (0..12).collect();
                    reveal_order.shuffle(&mut rand::rng());
                    self.release_artwork_reveal_order = reveal_order;
                    self.release_artwork_reveal_started_at = Some(Instant::now());
                    self.release_artwork_resolved = true;
                }
                Ok(None) => {
                    self.release_artwork_texture = None;
                    self.release_artwork_reveal_started_at = None;
                    self.release_artwork_reveal_order.clear();
                    self.release_artwork_resolved = true;
                }
                Err(_) => {
                    self.release_artwork_resolved = false;
                }
            }
        }

        if !self.release_artwork_resolved && Instant::now() >= self.release_artwork_retry_at {
            self.request_release_artwork();
        }
    }

    fn handle_csdb_async(&mut self) {
        while let Ok(message) = self.csdb_async_rx.try_recv() {
            if message.generation() != self.csdb_generation.load(Ordering::SeqCst) {
                continue;
            }
            let mut status = None;
            if let Some(dialog) = self.csdb_releases.as_mut() {
                match message {
                    CsdbAsyncMsg::Loaded { releases, .. } => {
                        dialog.loading = false;
                        dialog.error = None;
                        status = Some(format!("Found {} CSDb releases", releases.len()));
                        dialog.releases = releases;
                    }
                    CsdbAsyncMsg::Error { message, .. } => {
                        dialog.loading = false;
                        dialog.error = Some(message.clone());
                        status = Some(format!("CSDb error: {message}"));
                    }
                }
            }
            if let Some(status) = status {
                self.set_status(status);
            }
        }
    }

    /// Runs the startup check 30 seconds after launch, once per session.
    fn maybe_auto_check_updates(&mut self) {
        if self.update_checked_once || !self.config.check_updates {
            return;
        }
        let now = Instant::now();
        match self.update_auto_at {
            Some(at) if now >= at => {
                self.update_checked_once = true;
                self.start_update_check(false);
            }
            None => self.update_auto_at = Some(now + Duration::from_secs(30)),
            _ => {}
        }
    }

    /// Asks GitHub for the newest stable release on a worker thread. The UI
    /// stays responsive while the request runs.
    pub fn start_update_check(&mut self, manual: bool) {
        if self.update_busy() {
            return;
        }
        self.update_manual = manual;
        self.update_phase = UpdatePhase::Checking;
        self.update_release = None;
        // A check started by hand also satisfies the once-per-session startup
        // check, so the app does not ask GitHub twice on launch.
        self.update_checked_once = true;
        if manual {
            self.set_status("Checking for updates…");
        }

        let tx = self.update_async_tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(UpdateAsyncMsg::Checked(update::fetch_latest()));
        });
    }

    /// Downloads the asset of the release found by the check. The file is
    /// cached until the user presses Download, so the check alone costs only
    /// one small JSON request.
    pub fn start_update_download(&mut self) {
        let Some(release) = self.update_release.clone() else {
            return;
        };
        let Some(url) = release.download_url.clone() else {
            self.update_phase = UpdatePhase::DownloadFailed(
                "This release has no download for this platform.".to_string(),
            );
            self.show_update_dialog = true;
            return;
        };

        let dest = update::download_path(&release);
        let digest = release.digest.clone();
        self.update_cancel.store(false, Ordering::Relaxed);
        self.show_update_dialog = true;
        self.update_phase = UpdatePhase::Downloading {
            received: 0,
            total: release.download_size,
        };

        let cancel = Arc::clone(&self.update_cancel);
        let tx = self.update_async_tx.clone();
        std::thread::spawn(move || {
            let progress_tx = tx.clone();
            let result = update::download(
                &url,
                digest.as_deref(),
                &dest,
                &cancel,
                |received, total| {
                    let _ = progress_tx.send(UpdateAsyncMsg::Progress { received, total });
                },
            );
            match result {
                Ok(()) => {
                    let _ = tx.send(UpdateAsyncMsg::Downloaded {
                        release,
                        path: dest,
                    });
                }
                Err(error) if error == "cancelled" => {
                    let _ = tx.send(UpdateAsyncMsg::Cancelled);
                }
                Err(error) => {
                    let _ = tx.send(UpdateAsyncMsg::DownloadFailed(error));
                }
            }
        });
    }

    /// Asks the worker to stop. The phase stays `Cancelling` until the worker
    /// confirms, so a fresh download cannot race the old one.
    pub fn cancel_update_download(&mut self) {
        if matches!(self.update_phase, UpdatePhase::Downloading { .. }) {
            self.update_cancel.store(true, Ordering::Relaxed);
            self.update_phase = UpdatePhase::Cancelling;
        }
    }

    /// Applies messages from the update worker.
    fn handle_update_async(&mut self) {
        while let Ok(msg) = self.update_async_rx.try_recv() {
            match msg {
                UpdateAsyncMsg::Checked(Ok(Some(release))) => {
                    let newer = update::is_newer(&release.version, env!("CARGO_PKG_VERSION"));
                    self.update_release = Some(release.clone());
                    if newer {
                        self.update_phase = UpdatePhase::Available;
                        self.show_update_dialog = true;
                        self.set_status(format!("SidCraft {} is available", release.version));
                    } else {
                        self.update_phase = UpdatePhase::UpToDate;
                        if self.update_manual {
                            self.set_status(format!(
                                "SidCraft {} is up to date",
                                env!("CARGO_PKG_VERSION")
                            ));
                        }
                    }
                }
                UpdateAsyncMsg::Checked(Ok(None)) => {
                    self.update_release = None;
                    self.update_phase = UpdatePhase::UpToDate;
                    if self.update_manual {
                        self.set_status("No releases were found on GitHub");
                    }
                }
                UpdateAsyncMsg::Checked(Err(error)) => {
                    self.update_phase = UpdatePhase::CheckFailed(error.clone());
                    if self.update_manual {
                        self.set_status(format!("Update check failed: {error}"));
                    }
                }
                UpdateAsyncMsg::Progress { received, total } => {
                    if matches!(self.update_phase, UpdatePhase::Downloading { .. }) {
                        self.update_phase = UpdatePhase::Downloading { received, total };
                    }
                }
                UpdateAsyncMsg::Downloaded { release, path } => {
                    if matches!(self.update_phase, UpdatePhase::Cancelling) {
                        // The user cancelled while the last chunk was arriving.
                        let _ = fs::remove_file(&path);
                    } else if matches!(self.update_phase, UpdatePhase::Downloading { .. }) {
                        self.update_release = Some(release);
                        self.update_phase = UpdatePhase::Ready(path);
                        self.show_update_dialog = true;
                        self.set_status("Update downloaded");
                    }
                }
                UpdateAsyncMsg::Cancelled => {
                    if matches!(
                        self.update_phase,
                        UpdatePhase::Downloading { .. } | UpdatePhase::Cancelling
                    ) {
                        self.update_phase = UpdatePhase::Available;
                        self.set_status("Download cancelled");
                    }
                }
                UpdateAsyncMsg::DownloadFailed(error) => {
                    if matches!(
                        self.update_phase,
                        UpdatePhase::Downloading { .. } | UpdatePhase::Cancelling
                    ) {
                        self.update_phase = UpdatePhase::DownloadFailed(error);
                        self.show_update_dialog = true;
                    }
                }
            }
        }
    }

    /// True while a check or download keeps the update flow busy.
    pub fn update_busy(&self) -> bool {
        matches!(
            self.update_phase,
            UpdatePhase::Checking | UpdatePhase::Downloading { .. } | UpdatePhase::Cancelling
        )
    }

    /// Status line for the update row in About and Settings.
    pub fn update_status_line(&self) -> Option<String> {
        match &self.update_phase {
            UpdatePhase::Idle => None,
            UpdatePhase::Checking => Some("Checking for updates…".to_string()),
            UpdatePhase::Available => self
                .update_release
                .as_ref()
                .map(|release| format!("SidCraft {} is available.", release.version)),
            UpdatePhase::Downloading { received, total } => {
                let mut line = format!("Downloading update… {}", update::format_size(*received));
                if let Some(total) = total {
                    line.push_str(&format!(" of {}", update::format_size(*total)));
                }
                Some(line)
            }
            UpdatePhase::Cancelling => Some("Cancelling the download…".to_string()),
            UpdatePhase::Ready(path) => Some(format!(
                "Update downloaded to {}.",
                path.file_name().unwrap_or_default().to_string_lossy()
            )),
            UpdatePhase::UpToDate => Some(format!(
                "SidCraft {} is up to date.",
                env!("CARGO_PKG_VERSION")
            )),
            UpdatePhase::CheckFailed(error) => {
                Some(format!("Could not check for updates: {error}"))
            }
            UpdatePhase::DownloadFailed(error) => {
                Some(format!("Could not download the update: {error}"))
            }
        }
    }

    /// The About window only shows results that belong to a manual check;
    /// an automatic check stays quiet unless it found a new release.
    pub fn update_about_line(&self) -> Option<String> {
        if self.update_manual
            || matches!(
                self.update_phase,
                UpdatePhase::Checking
                    | UpdatePhase::Available
                    | UpdatePhase::Downloading { .. }
                    | UpdatePhase::Cancelling
                    | UpdatePhase::Ready(_)
            )
        {
            self.update_status_line()
        } else {
            None
        }
    }

    /// Replaces the running executable with the downloaded one and asks the
    /// helper to start the new version once this process exits. Windows and
    /// Linux only; macOS opens the DMG instead.
    pub fn install_update(&mut self, ctx: &egui::Context) {
        let UpdatePhase::Ready(path) = &self.update_phase else {
            return;
        };
        let path = path.clone();
        match update::install_downloaded(&path) {
            Ok(executable) => match update::relaunch_after_exit(&executable) {
                Ok(()) => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                Err(error) => {
                    self.update_phase = UpdatePhase::DownloadFailed(format!(
                        "The update was installed, but SidCraft could not restart: {error}"
                    ));
                    self.show_update_dialog = true;
                }
            },
            Err(error) => {
                self.update_phase = UpdatePhase::DownloadFailed(error);
                self.show_update_dialog = true;
            }
        }
    }

    pub fn current_elapsed(&self) -> Duration {
        if self.paused || self.seeking {
            self.song_elapsed
        } else {
            self.song_elapsed + self.song_resumed_at.elapsed()
        }
    }

    /// Refreshes the fade-out gain from the playback clock once per UI frame.
    fn update_track_fade(&self) {
        let gain = track_end_fade(self.current_elapsed(), self.song_timeout);
        self.track_fade.store(gain.to_bits(), Ordering::Relaxed);
    }

    fn reset_track_fade(&self) {
        self.track_fade.store(1.0f32.to_bits(), Ordering::Relaxed);
    }

    /// Seek to a fraction of the current song's length.
    ///
    /// The SID has no random access, so seeking restarts the current subsong and
    /// fast-forwards the emulator to the requested position. The jump runs on a
    /// worker thread: the emulator work can take a moment and blocking the UI
    /// thread there makes the whole window freeze.
    pub fn seek_to_fraction(&mut self, fraction: f32) {
        let total = self.song_timeout.as_secs_f32().max(1.0);
        let target = total * fraction.clamp(0.0, 1.0);
        let target_duration = Duration::from_secs_f32(target);
        let song = self.current_song;
        let was_paused = self.paused;
        self.dj.stop();

        // Abandon any seek still running and start a fresh generation.
        self.seek_cancel.store(true, Ordering::SeqCst);
        let cancel = Arc::new(AtomicBool::new(false));
        self.seek_cancel = Arc::clone(&cancel);
        let generation = self.seek_gen.fetch_add(1, Ordering::SeqCst) + 1;

        let player = Arc::clone(&self.player);
        let tx = self.seek_tx.clone();
        std::thread::spawn(move || {
            if !cancel.load(Ordering::SeqCst) {
                let mut p = lock_player(&player);
                if !cancel.load(Ordering::SeqCst) && p.load_song(song).is_ok() {
                    p.fast_forward(target, &cancel);
                    // `load_song` clears the pause flag; carry the UI state
                    // across so seeking while paused stays silent.
                    if p.is_paused() != was_paused {
                        p.toggle_pause();
                    }
                }
            }
            let _ = tx.send(generation);
        });

        self.seeking = true;
        self.seek_target = target_duration;
        self.song_elapsed = target_duration;
        self.song_resumed_at = Instant::now();
        self.reset_track_fade();
        let secs = target as u64;
        self.set_status(format!("Seeking to {:02}:{:02}…", secs / 60, secs % 60));
    }

    /// Cancels a pending seek without waiting for it.
    fn cancel_seek(&mut self) {
        self.seek_cancel.store(true, Ordering::SeqCst);
        self.seeking = false;
    }

    fn handle_seek(&mut self) {
        while let Ok(generation) = self.seek_rx.try_recv() {
            if generation == self.seek_gen.load(Ordering::SeqCst) {
                // The emulator is now at the requested position: restart the
                // clock from there so the bar and the audio stay together.
                let target = self.seek_target;
                self.seek_target = Duration::ZERO;
                self.song_elapsed = target;
                self.song_resumed_at = Instant::now();
                self.seeking = false;
                self.reset_track_fade();
                let secs = target.as_secs();
                let stamp = format!("{:02}:{:02}", secs / 60, secs % 60);
                if self.paused {
                    self.set_status(format!("Paused at {stamp}"));
                } else {
                    self.set_status(format!("Playing from {stamp}"));
                }
            }
        }
    }

    /// Collects finished Kokoro renders and starts each announcement shortly
    /// after playback begins, as soon as the synthesized clip is ready.
    pub fn poll_dj(&mut self) {
        let playback_active = !self.paused && !self.seeking;
        self.dj.poll(playback_active);
        if let Some(message) = self.dj.take_status() {
            self.set_status(message);
        }
    }

    pub fn playlist_display_name(&self, idx: usize) -> String {
        self.playlist
            .entries
            .get(idx)
            .map(|e| extract_filename(&e.source))
            .unwrap_or_default()
    }

    /// Reads the current window geometry in a way that works on every backend.
    ///
    /// winit cannot report window positions on Wayland (`inner_position()` and
    /// `outer_position()` both return `NotSupported`), so egui leaves
    /// `ViewportInfo::inner_rect` and `outer_rect` as `None` there. The size is
    /// still available through `InputState::screen_rect`, which eframe fills
    /// from `Window::inner_size()`. Using that as a fallback keeps size
    /// persistence working on Linux; the position stays unknown and is not saved.
    fn viewport_geometry(
        ctx: &egui::Context,
    ) -> (
        Option<egui::Vec2>,
        Option<egui::Pos2>,
        Option<bool>,
        Option<bool>,
    ) {
        ctx.input(|i| {
            let vp = i.viewport();
            let size = vp.inner_rect.map(|rect| rect.size()).or_else(|| {
                let screen = i.screen_rect;
                (screen.is_finite() && screen.width() > 1.0 && screen.height() > 1.0)
                    .then(|| screen.size())
            });
            (
                size,
                vp.outer_rect.map(|rect| rect.min),
                vp.maximized,
                vp.minimized,
            )
        })
    }

    /// Remembers the OS window geometry so the next launch reopens at the same
    /// size and position. Writes are throttled to once a second while the user
    /// is resizing and flushed once the geometry settles.
    pub fn remember_window(&mut self, ctx: &egui::Context) {
        let (size, pos, maximized, minimized) = Self::viewport_geometry(ctx);
        // While minimized the OS reports bogus bounds; keep the last good ones.
        if minimized == Some(true) {
            return;
        }

        // A mode switch changes decorations, size and position asynchronously.
        // Until the viewport matches what we requested, its bounds still
        // describe the previous mode; recording them would overwrite the saved
        // geometry with stale values (the window then "grows" next switch).
        let mut clear_pending = false;
        let ready = match self.pending_geometry.as_ref() {
            Some(pending) => {
                let size_ok = pending.inner_size.map_or(true, |want| {
                    size.is_some_and(|actual| (actual - want).abs().max_elem() < 2.0)
                });
                let pos_ok = pending.outer_pos.map_or(true, |want| {
                    pos.is_some_and(|actual| (actual - want).abs().max_elem() < 2.0)
                });
                let max_ok = pending
                    .maximized
                    .map_or(true, |want| maximized.is_some_and(|v| v == want));
                if (size_ok && pos_ok && max_ok)
                    || pending.at.elapsed() >= Duration::from_millis(1000)
                {
                    clear_pending = true;
                    true
                } else {
                    false
                }
            }
            None => true,
        };
        if clear_pending {
            self.pending_geometry = None;
        }
        if !ready {
            return;
        }

        let mut changed = false;

        if self.mini_mode {
            if let Some(size) = size {
                let (w, h) = (size.x, size.y);
                if self.config.mini_width.map_or(true, |v| (v - w).abs() > 0.5) {
                    self.config.mini_width = Some(w);
                    changed = true;
                }
                if self
                    .config
                    .mini_height
                    .map_or(true, |v| (v - h).abs() > 0.5)
                {
                    self.config.mini_height = Some(h);
                    changed = true;
                }
            }
            if let Some(pos) = pos {
                let (x, y) = (pos.x, pos.y);
                if self.config.mini_x.map_or(true, |v| (v - x).abs() > 0.5) {
                    self.config.mini_x = Some(x);
                    changed = true;
                }
                if self.config.mini_y.map_or(true, |v| (v - y).abs() > 0.5) {
                    self.config.mini_y = Some(y);
                    changed = true;
                }
            }
        } else {
            if let Some(size) = size {
                let (w, h) = (size.x, size.y);
                if self
                    .config
                    .window_width
                    .map_or(true, |v| (v - w).abs() > 0.5)
                {
                    self.config.window_width = Some(w);
                    changed = true;
                }
                if self
                    .config
                    .window_height
                    .map_or(true, |v| (v - h).abs() > 0.5)
                {
                    self.config.window_height = Some(h);
                    changed = true;
                }
            }
            if let Some(pos) = pos {
                let (x, y) = (pos.x, pos.y);
                if self.config.window_x.map_or(true, |v| (v - x).abs() > 0.5) {
                    self.config.window_x = Some(x);
                    changed = true;
                }
                if self.config.window_y.map_or(true, |v| (v - y).abs() > 0.5) {
                    self.config.window_y = Some(y);
                    changed = true;
                }
            }
            if let Some(maximized) = maximized
                && maximized != self.config.window_maximized
            {
                self.config.window_maximized = maximized;
                changed = true;
            }
        }

        if changed {
            self.geometry_dirty = true;
        }
        if self.geometry_dirty
            && self
                .geometry_saved_at
                .map_or(true, |t| t.elapsed() >= Duration::from_secs(1))
        {
            self.config.save();
            self.geometry_dirty = false;
            self.geometry_saved_at = Some(Instant::now());
        }
    }

    /// Apply OS-level opacity where available. `255` means fully opaque.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn apply_window_alpha(&self, alpha: u8, previous: Option<u8>) {
        if let Some(handle) = &self.window_handle {
            window_alpha::set_alpha(handle, alpha, previous);
        }
    }

    /// Switches to the compact, frameless player. The current window size and
    /// position are saved so [`Self::exit_mini_mode`] can restore them.
    pub fn enter_mini_mode(&mut self, ctx: &egui::Context) {
        if self.mini_mode {
            return;
        }
        let (size, pos, maximized, _) = Self::viewport_geometry(ctx);
        // On the first frame an X11 window can still report (0, 0) before the
        // window manager places it. Prefer the last saved full-shell position
        // in that case so leaving the mini player does not jump to 0, 0.
        let full_pos = pos
            .filter(|p| p.x > 0.0 || p.y > 0.0)
            .or_else(|| match (self.config.window_x, self.config.window_y) {
                (Some(x), Some(y)) => Some(egui::pos2(x, y)),
                _ => None,
            })
            .unwrap_or(egui::pos2(80.0, 80.0));
        let full_size = size.unwrap_or(egui::vec2(MIN_WINDOW_SIZE[0], MIN_WINDOW_SIZE[1]));
        let full_size = egui::vec2(
            full_size.x.clamp(MIN_WINDOW_SIZE[0], FULL_MAX_SIZE[0]),
            full_size.y.clamp(MIN_WINDOW_SIZE[1], FULL_MAX_SIZE[1]),
        );
        self.mini_restore = Some(MiniRestore {
            inner_size: full_size,
            outer_pos: full_pos,
            maximized: maximized.unwrap_or(false),
        });
        self.mini_mode = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
            if self.config.mini_always_on_top {
                egui::WindowLevel::AlwaysOnTop
            } else {
                egui::WindowLevel::Normal
            },
        ));

        let min_size = egui::vec2(MINI_MIN_SIZE[0], MINI_MIN_SIZE[1]);
        let max_size = egui::vec2(MINI_MAX_SIZE[0], MINI_MAX_SIZE[1]);
        let size = match (self.config.mini_width, self.config.mini_height) {
            (Some(w), Some(h)) => egui::vec2(
                w.clamp(MINI_MIN_SIZE[0], MINI_MAX_SIZE[0]),
                h.clamp(MINI_MIN_SIZE[1], MINI_MAX_SIZE[1]),
            ),
            _ => egui::vec2(MINI_DEFAULT_SIZE[0], MINI_DEFAULT_SIZE[1]),
        };
        if self.mini_restore.map_or(false, |restore| restore.maximized) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
        }
        // Remove the frame *before* setting InnerSize. On Windows a style
        // change preserves the outer rect, so resizing first would let the
        // freed title bar/border enlarge the frameless client area.
        ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(false));
        // The frameless player has no native title bar; restore transparency so
        // its opacity setting can still show the desktop through the window.
        #[cfg(target_os = "macos")]
        Self::set_macos_window_transparency(ctx, true);
        ctx.send_viewport_cmd(egui::ViewportCommand::Resizable(true));
        // The full shell has a 760x520 minimum; lower it before resizing or
        // the OS clamps the mini window back to the large size. The upper
        // bound keeps the compact player from covering the desktop.
        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(min_size));
        ctx.send_viewport_cmd(egui::ViewportCommand::MaxInnerSize(max_size));
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));

        // Reopen where the mini player was last left. `remember_window` waits
        // for both this position and the size above before saving again.
        // Wayland cannot report or set a global window position, so skip the
        // position command (and the wait for it) when the backend has none.
        let saved_pos = match (self.config.mini_x, self.config.mini_y) {
            (Some(x), Some(y)) if pos.is_some() => Some(egui::pos2(x, y)),
            _ => None,
        };
        if let Some(pos) = saved_pos {
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
        }
        self.pending_geometry = Some(PendingGeometry {
            inner_size: Some(size),
            outer_pos: saved_pos,
            maximized: Some(false),
            at: Instant::now(),
        });
    }

    /// Leaves the mini player and restores the full shell window.
    pub fn exit_mini_mode(&mut self, ctx: &egui::Context) {
        if !self.mini_mode {
            return;
        }
        self.mini_mode = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(egui::WindowLevel::Normal));
        let restore = self.mini_restore.take().map(|restore| MiniRestore {
            inner_size: egui::vec2(
                restore.inner_size.x.clamp(MIN_WINDOW_SIZE[0], FULL_MAX_SIZE[0]),
                restore.inner_size.y.clamp(MIN_WINDOW_SIZE[1], FULL_MAX_SIZE[1]),
            ),
            ..restore
        });
        // Keep geometry recording suspended until the full shell's bounds are
        // actually reported; otherwise the mini size gets saved as the full
        // window size (and the shell comes back at the wrong size). On Wayland
        // there is no outer position to wait for, so do not block on it.
        let pos_supported = Self::viewport_geometry(ctx).1.is_some();
        self.pending_geometry = Some(PendingGeometry {
            inner_size: restore.filter(|r| !r.maximized).map(|r| r.inner_size),
            outer_pos: restore
                .filter(|r| !r.maximized && pos_supported)
                .map(|r| r.outer_pos),
            maximized: restore.map(|r| r.maximized),
            at: Instant::now(),
        });
        ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(true));
        // The native title bar is back: make it opaque again (macOS only).
        #[cfg(target_os = "macos")]
        Self::set_macos_window_transparency(ctx, false);
        ctx.send_viewport_cmd(egui::ViewportCommand::Resizable(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(egui::vec2(
            MIN_WINDOW_SIZE[0],
            MIN_WINDOW_SIZE[1],
        )));
        ctx.send_viewport_cmd(egui::ViewportCommand::MaxInnerSize(egui::vec2(
            FULL_MAX_SIZE[0],
            FULL_MAX_SIZE[1],
        )));
        if let Some(restore) = restore {
            if restore.maximized {
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(restore.inner_size));
                if pos_supported {
                    ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(restore.outer_pos));
                }
            }
        }
    }

    /// Total number of emulated voices (3 per SID chip).
    pub fn total_voices(&self) -> usize {
        self.chip_models.len() * 3
    }

    /// True while a single or bulk export is running.
    pub fn export_running(&self) -> bool {
        matches!(self.export_job, ExportJob::Running { .. })
    }

    /// Starts the export selected by the active tab.
    pub fn start_export(&mut self) {
        if self.export_running() {
            return;
        }
        match self.export_tab {
            ExportTab::Current => {
                if self.sid_file.name.is_empty() {
                    self.set_status("No active track to export");
                    return;
                }
                let sid = self.sid_file.clone();
                let subsong = self.export_settings.subsong.clamp(1, sid.songs.max(1));
                let label = if sid.name.is_empty() {
                    "Current track".to_string()
                } else {
                    sid.name.clone()
                };
                self.start_single_export(sid, subsong, label);
            }
            ExportTab::File => {
                let Some(sid) = self.export_file_sid.clone() else {
                    self.set_status("Choose a SID file first");
                    return;
                };
                let subsong = self.export_file_subsong.clamp(1, sid.songs.max(1));
                let label = if sid.name.trim().is_empty() {
                    self.export_file_path
                        .as_ref()
                        .and_then(|path| path.file_name())
                        .map(|name| name.to_string_lossy().to_string())
                        .unwrap_or_else(|| "SID file".to_string())
                } else {
                    sid.name.clone()
                };
                self.start_single_export(sid, subsong, label);
            }
            ExportTab::Playlist => self.start_playlist_export(),
        }
    }

    /// Asks for an output file and starts a one-track export.
    fn start_single_export(&mut self, sid: SidFile, subsong: u16, label: String) {
        let ext = self.export_settings.format.extension();
        let suggested =
            engine::export::suggested_filename(&sid, subsong, self.export_settings.format);
        let dialog = rfd::FileDialog::new()
            .add_filter(self.export_settings.format.label(), &[ext])
            .set_file_name(&suggested);
        let dialog = if let Some(ref dir) = self.export_output_dir {
            dialog.set_directory(dir)
        } else {
            dialog
        };

        let Some(mut path) = dialog.save_file() else {
            return;
        };

        // Ensure the file has the extension matching the selected format.
        // Some save dialogs (or manual edits) may omit or keep a previous
        // extension, which would cause ffmpeg to pick the wrong container.
        if path.extension().and_then(|e| e.to_str()) != Some(ext) {
            path.set_extension(ext);
        }

        let destination = path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        self.export_output_dir = Some(destination.clone());
        self.export_last_path = Some(path.clone());

        let mut settings = self.export_settings.clone();
        settings.subsong = subsong;
        let track = ExportTrack {
            label,
            sid: Some(sid),
            source: None,
            subsong: Some(subsong),
            output: Some(path),
        };
        self.begin_export(
            vec![track],
            destination,
            settings,
            self.hvsc_browser.clone(),
            false,
        );
    }

    /// Asks for a destination folder and exports every entry of the selected
    /// playlist into it.
    fn start_playlist_export(&mut self) {
        let path = self
            .export_playlist_path
            .clone()
            .unwrap_or_else(|| self.playlist_path.clone());
        let playlist = match Playlist::load(&path) {
            Ok(playlist) => playlist,
            Err(error) => {
                self.set_status(format!("Could not load playlist: {error}"));
                return;
            }
        };
        if playlist.is_empty() {
            self.set_status("Playlist is empty");
            return;
        }

        let start_dir = self
            .export_output_dir
            .clone()
            .or_else(|| path.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("."));
        let Some(destination) = rfd::FileDialog::new()
            .set_directory(start_dir)
            .pick_folder()
        else {
            return;
        };
        self.export_output_dir = Some(destination.clone());

        let total = playlist.len();
        let tracks: Vec<ExportTrack> = playlist
            .entries
            .iter()
            .map(|entry| ExportTrack {
                label: entry.display_name.clone(),
                sid: None,
                source: Some(entry.source.clone()),
                subsong: entry.subsong,
                output: None,
            })
            .collect();

        self.export_playlist_path = Some(path);
        self.export_playlist_entries = playlist.entries;
        self.export_playlist_error = None;

        let settings = self.export_settings.clone();
        self.begin_export(
            tracks,
            destination,
            settings,
            self.hvsc_browser.clone(),
            true,
        );
        self.set_status(format!("Exporting {total} playlist tracks…"));
    }

    /// Spawns the worker that renders `tracks` and wires up the progress dialog.
    fn begin_export(
        &mut self,
        tracks: Vec<ExportTrack>,
        destination: PathBuf,
        settings: ExportSettings,
        browser: HvscBrowser,
        per_track_duration: bool,
    ) {
        if tracks.is_empty() {
            self.set_status("Nothing to export");
            return;
        }

        let total = tracks.len();
        let (tx, rx) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let mut progress = ExportProgress::new(0);
        progress.cancel = cancel.clone();

        self.export_job_rx = Some(rx);
        self.export_job = ExportJob::Running {
            total,
            done: 0,
            current: tracks[0].label.clone(),
            failed: 0,
            destination: destination.clone(),
            progress,
            cancel: cancel.clone(),
        };

        std::thread::spawn(move || {
            run_export_job(
                tracks,
                settings,
                browser,
                destination,
                tx,
                cancel,
                per_track_duration,
            );
        });
    }

    /// Reloads the playlist shown on the Export view's Playlist tab.
    pub fn reload_export_playlist(&mut self) {
        let path = self
            .export_playlist_path
            .clone()
            .unwrap_or_else(|| self.playlist_path.clone());
        match Playlist::load(&path) {
            Ok(playlist) => {
                self.export_playlist_path = Some(path);
                self.export_playlist_entries = playlist.entries;
                self.export_playlist_error = None;
            }
            Err(error) => {
                self.export_playlist_path = Some(path);
                self.export_playlist_entries.clear();
                self.export_playlist_error = Some(error.to_string());
            }
        }
    }

    /// Drains export worker messages so the dialog can show overall progress.
    fn handle_export_progress(&mut self) {
        let Some(rx) = self.export_job_rx.as_ref() else {
            return;
        };
        let mut finished = None;
        let mut last = None;
        let mut disconnected = false;

        loop {
            match rx.try_recv() {
                Ok(ExportMsg::Track {
                    done,
                    total,
                    current,
                    failed,
                    progress,
                }) => last = Some((done, total, current, failed, progress)),
                Ok(ExportMsg::Finished(report)) => finished = Some(report),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }

        if let Some((done, total, current, failed, progress)) = last
            && let ExportJob::Running {
                done: job_done,
                total: job_total,
                current: job_current,
                failed: job_failed,
                progress: job_progress,
                ..
            } = &mut self.export_job
        {
            *job_done = done;
            *job_total = total;
            *job_current = current;
            *job_failed = failed;
            *job_progress = progress;
        }

        if let Some(report) = finished {
            self.export_job_rx = None;
            if let Some(path) = &report.last_output {
                self.export_last_path = Some(path.clone());
            }
            if report.cancelled {
                self.set_status("Export cancelled");
            } else if report.failures.is_empty() {
                self.set_status(format!(
                    "Exported {} track{} to {}",
                    report.succeeded,
                    if report.succeeded == 1 { "" } else { "s" },
                    report.destination.display()
                ));
            } else {
                self.set_status(format!(
                    "Exported {} of {} tracks; {} failed",
                    report.succeeded,
                    report.total,
                    report.failures.len()
                ));
            }
            self.export_job = ExportJob::Finished(report);
        } else if disconnected {
            self.export_job_rx = None;
            let (total, destination) = match &self.export_job {
                ExportJob::Running {
                    total, destination, ..
                } => (*total, destination.clone()),
                _ => (0, PathBuf::from(".")),
            };
            self.set_status("The export worker stopped unexpectedly");
            self.export_job = ExportJob::Finished(ExportReport {
                destination,
                total,
                succeeded: 0,
                failures: vec![ExportFailure {
                    name: "Export worker".to_string(),
                    error: "The export worker stopped unexpectedly.".to_string(),
                }],
                cancelled: false,
                last_output: None,
            });
        }
    }
}

/// Headless render entry point for `sidcraft render <file>`.
///
/// Renders a single tune, or every tune of a playlist, to WAV/FLAC/MP3 without
/// opening the GUI. Progress and failures are printed to stdout/stderr; the
/// exit code is `0` on success and `1` on any failure.
fn run_render_command(args: &config::RenderArgs) -> i32 {
    let format = args.format();
    let destination = args.output.clone().or_else(|| {
        let dir = args
            .input
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_default();
        (!dir.as_os_str().is_empty()).then_some(dir)
    });
    let destination = destination.unwrap_or_else(|| PathBuf::from("."));
    let browser = HvscBrowser::new(&Config::load().active_hvsc_mirror().location);

    let is_playlist = args
        .input
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("m3u"));
    let tracks = if is_playlist {
        let loaded = match playlist::Playlist::load(&args.input) {
            Ok(loaded) => loaded,
            Err(_e) => {
                // eprintln!("Failed to load playlist: {_e}");
                return 1;
            }
        };
        loaded
            .entries
            .iter()
            .map(|entry| ExportTrack {
                label: entry.display_name.clone(),
                sid: None,
                source: Some(entry.source.clone()),
                subsong: entry.subsong,
                output: None,
            })
            .collect::<Vec<_>>()
    } else {
        let bytes = match fs::read(&args.input) {
            Ok(bytes) => bytes,
            Err(_e) => {
                // eprintln!("Could not read {}: {_e}", args.input.display());
                return 1;
            }
        };
        let Ok(sid) = SidFile::parse(&bytes) else {
            // eprintln!("Could not parse SID file: {}", args.input.display());
            return 1;
        };
        let subsong = args
            .subsong
            .unwrap_or(sid.start_song)
            .clamp(1, sid.songs.max(1));
        let output = destination.join(engine::export::suggested_filename(&sid, subsong, format));
        vec![ExportTrack {
            label: sid.name.clone(),
            sid: Some(sid),
            source: Some(args.input.to_string_lossy().to_string()),
            subsong: Some(subsong),
            output: Some(output),
        }]
    };

    let settings = ExportSettings {
        format,
        duration_secs: args.duration,
        ..ExportSettings::default()
    };

    let (tx, rx) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    std::thread::spawn(move || {
        run_export_job(tracks, settings, browser, destination, tx, cancel, true);
    });

    let mut report = None;
    for msg in rx {
        match msg {
            ExportMsg::Track {
                done: _,
                total: _,
                current: _,
                failed: _,
                ..
            } => {
                // println!("[{done}/{total}] {current} (failed: {failed})");
            }
            ExportMsg::Finished(result) => {
                report = Some(result);
                break;
            }
        }
    }
    let Some(report) = report else {
        // eprintln!("Render worker stopped unexpectedly");
        return 1;
    };
    for _failure in &report.failures {
        // eprintln!("Failed: {} - {}", _failure.name, _failure.error);
    }
    if !report.failures.is_empty() || report.cancelled {
        // eprintln!("Render failed.");
        return 1;
    }
    // println!(
    //     "Rendered {} track{} to {}",
    //     report.succeeded,
    //     if report.succeeded == 1 { "" } else { "s" },
    //     report.destination.display()
    // );
    0
}

/// Worker body for a single or bulk export. Playlist sources are fetched and
/// parsed here so remote playlists do not block the UI thread. When
/// `per_track_duration` is set (playlist exports) every tune is rendered for its
/// own real length from the HVSC duration database, falling back to the shared
/// export duration.
fn run_export_job(
    tracks: Vec<ExportTrack>,
    mut settings: ExportSettings,
    browser: HvscBrowser,
    destination: PathBuf,
    tx: Sender<ExportMsg>,
    cancel: Arc<AtomicBool>,
    per_track_duration: bool,
) {
    let total = tracks.len();
    let mut done = 0usize;
    let mut failed = 0usize;
    let mut succeeded = 0usize;
    let mut failures = Vec::new();
    let mut used_names = HashSet::new();
    let mut last_output = None;

    for track in tracks {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let track_source = track.source.clone();

        let (sid, subsong, output) = if let Some(sid) = track.sid {
            let subsong = track.subsong.unwrap_or(settings.subsong);
            (
                sid,
                subsong,
                track
                    .output
                    .expect("single exports always carry an output path"),
            )
        } else {
            let source = track.source.as_deref().unwrap_or_default();
            match playlist::fetch_sid_bytes_with_fallback(source, &browser.base_url)
                .and_then(|bytes| SidFile::parse(&bytes))
            {
                Ok(sid) => {
                    let subsong = track
                        .subsong
                        .unwrap_or(sid.start_song)
                        .clamp(1, sid.songs.max(1));
                    let filename =
                        unique_export_filename(&sid, subsong, settings.format, &mut used_names);
                    (sid, subsong, destination.join(filename))
                }
                Err(error) => {
                    done += 1;
                    failed += 1;
                    failures.push(ExportFailure {
                        name: track.label.clone(),
                        error: error.to_string(),
                    });
                    let mut progress = ExportProgress::new(0);
                    progress.cancel = cancel.clone();
                    progress.done.store(true, Ordering::Relaxed);
                    let _ = tx.send(ExportMsg::Track {
                        done,
                        total,
                        current: track.label,
                        failed,
                        progress,
                    });
                    continue;
                }
            }
        };

        let voice_count = sid.sid_count() * 3;
        if settings.voice_mutes.len() < voice_count {
            settings.voice_mutes.resize(voice_count, false);
        }

        // Playlist exports render each tune for its own real length when the
        // HVSC duration database knows it; other exports use the shared setting.
        let duration_secs = if per_track_duration {
            browser
                .song_duration(&sid.md5, subsong)
                .map(|duration| duration.as_secs_f32())
                .unwrap_or(settings.duration_secs)
        } else {
            settings.duration_secs
        };

        let total_samples = (duration_secs * settings.sample_rate as f32) as u64;
        let mut progress = ExportProgress::new(total_samples);
        progress.cancel = cancel.clone();

        let _ = tx.send(ExportMsg::Track {
            done,
            total,
            current: track.label.clone(),
            failed,
            progress: progress.clone(),
        });

        settings.subsong = subsong;
        settings.duration_secs = duration_secs;
        let stil = track_source
            .as_deref()
            .and_then(playlist::hvsc_relative_path)
            .and_then(|path| browser.stil.as_ref()?.get(&path));
        settings.metadata = engine::export::metadata_for(&sid, track_source.as_deref(), stil);
        engine::export::render_to_file(&sid, &settings, &output, &progress);

        if let Some(error) = progress.error_message() {
            failed += 1;
            failures.push(ExportFailure {
                name: track.label.clone(),
                error,
            });
        } else if !progress.is_cancelled() {
            succeeded += 1;
            last_output = Some(output);
        }

        done += 1;
        let _ = tx.send(ExportMsg::Track {
            done,
            total,
            current: track.label,
            failed,
            progress,
        });

        if cancel.load(Ordering::Relaxed) {
            break;
        }
    }

    let report = ExportReport {
        destination,
        total,
        succeeded,
        failures,
        cancelled: cancel.load(Ordering::Relaxed),
        last_output,
    };
    let _ = tx.send(ExportMsg::Finished(report));
}

/// Adds a numeric suffix when a playlist contains two tunes with the same
/// title, so a bulk export never overwrites an earlier file.
fn unique_export_filename(
    sid: &SidFile,
    subsong: u16,
    format: ExportFormat,
    used: &mut HashSet<String>,
) -> String {
    let base = engine::export::suggested_filename(sid, subsong, format);
    let path = Path::new(&base);
    let stem = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().to_string())
        .unwrap_or_else(|| "export".to_string());
    let extension = path
        .extension()
        .map(|extension| extension.to_string_lossy().to_string())
        .unwrap_or_else(|| format.extension().to_string());

    let mut name = base;
    if !used.insert(name.to_lowercase()) {
        let mut suffix = 2;
        loop {
            name = format!("{stem} ({suffix}).{extension}");
            if used.insert(name.to_lowercase()) {
                break;
            }
            suffix += 1;
        }
    }
    name
}

/// Selects the Linux display backend before winit creates the event loop.
///
/// winit prefers Wayland whenever `WAYLAND_DISPLAY` is set, even when XWayland
/// is available. Wayland gives applications no way to read or set a toplevel's
/// global position, so the full window and the mini player could not reopen
/// where the user left them. X11 (including XWayland) supports both, so use it
/// by default and let users opt into native Wayland in Settings.
#[cfg(target_os = "linux")]
fn select_linux_backend(prefer_wayland: bool) {
    if prefer_wayland || !x11_display_available() {
        return;
    }
    // SAFETY: this runs before the event loop, any window, or any spawned
    // thread can read the environment.
    unsafe {
        std::env::remove_var("WAYLAND_DISPLAY");
        std::env::remove_var("WAYLAND_SOCKET");
    }
}

/// Returns whether `DISPLAY` points at an X server we can actually reach.
///
/// A stale `DISPLAY` would make winit fail to start once Wayland is disabled,
/// so probe local displays through their Unix socket. Remote displays are
/// trusted; there is no cheap way to check them here.
#[cfg(target_os = "linux")]
pub(crate) fn x11_display_available() -> bool {
    use std::os::unix::net::UnixStream;

    let Some(display) = std::env::var_os("DISPLAY") else {
        return false;
    };
    let display = display.to_string_lossy();
    if display.is_empty() {
        return false;
    }
    let display = display.strip_prefix("unix:").unwrap_or(&display);
    let Some(number) = display.strip_prefix(':') else {
        // Remote/TCP display (`host:0`): assume the user configured it.
        return true;
    };
    let number = number.split('.').next().unwrap_or(number);
    if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    UnixStream::connect(format!("/tmp/.X11-unix/X{number}")).is_ok()
}

/// On Windows GUI-subsystem builds, attach to the parent console so CLI output
/// (e.g. `sidcraft render ...`) is visible.
#[cfg(windows)]
fn attach_parent_console() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn AttachConsole(dw_process_id: u32) -> i32;
        fn GetStdHandle(n_std_handle: u32) -> *mut std::ffi::c_void;
        fn SetStdHandle(n_std_handle: u32, handle: *mut std::ffi::c_void) -> i32;
    }
    const ATTACH_PARENT_PROCESS: u32 = 0xFFFF_FFFF;
    const STD_OUTPUT_HANDLE: u32 = (-11i32) as u32;
    const STD_ERROR_HANDLE: u32 = (-12i32) as u32;
    unsafe {
        if AttachConsole(ATTACH_PARENT_PROCESS) != 0 {
            let out = GetStdHandle(STD_OUTPUT_HANDLE);
            let err = GetStdHandle(STD_ERROR_HANDLE);
            let _ = SetStdHandle(STD_OUTPUT_HANDLE, out);
            let _ = SetStdHandle(STD_ERROR_HANDLE, err);
            // Re-open stdio streams so Rust println!/eprintln! use the console.
            if let Ok(file) = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open("CONOUT$")
            {
                use std::os::windows::io::IntoRawHandle;
                let handle = file.into_raw_handle();
                let _ = SetStdHandle(STD_OUTPUT_HANDLE, handle);
                let _ = SetStdHandle(STD_ERROR_HANDLE, handle);
            }
        }
    }
}

#[cfg(not(windows))]
fn attach_parent_console() {}

/// When a GUI-subsystem app attaches to an existing console, the shell has
/// already printed its prompt. Sending Enter makes the shell print a fresh prompt
/// after our output.
#[cfg(windows)]
fn nudge_console_prompt() {
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct KeyEventRecord {
        key_down: i32,
        repeat_count: u16,
        virtual_key_code: u16,
        virtual_scan_code: u16,
        u_char: u16,
        control_key_state: u32,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    union InputRecordEvent {
        key_event: KeyEventRecord,
        _pad: [u32; 4],
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct InputRecord {
        event_type: u16,
        _pad: u16,
        event: InputRecordEvent,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetStdHandle(n_std_handle: u32) -> *mut std::ffi::c_void;
        fn WriteConsoleInputW(
            handle: *mut std::ffi::c_void,
            buffer: *const InputRecord,
            length: u32,
            written: *mut u32,
        ) -> i32;
    }

    const STD_INPUT_HANDLE: u32 = (-10i32) as u32;
    const KEY_EVENT: u16 = 0x0001;
    unsafe {
        let handle = GetStdHandle(STD_INPUT_HANDLE);
        if handle.is_null() || handle as isize == -1 {
            return;
        }
        let make = |down: i32| InputRecord {
            event_type: KEY_EVENT,
            _pad: 0,
            event: InputRecordEvent {
                key_event: KeyEventRecord {
                    key_down: down,
                    repeat_count: 1,
                    virtual_key_code: 0x0D, // VK_RETURN
                    virtual_scan_code: 0x1C,
                    u_char: b'\r' as u16,
                    control_key_state: 0,
                },
            },
        };
        let records = [make(1), make(0)];
        let mut written = 0u32;
        let _ = WriteConsoleInputW(handle, records.as_ptr(), 2, &mut written);
    }
}

#[cfg(not(windows))]
fn nudge_console_prompt() {}

fn main() -> eframe::Result<()> {
    attach_parent_console();
    // Initialize structured logging for network servers and player core.
    // let env_filter = tracing_subscriber::EnvFilter::try_from_default_env()
    //     .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    // let _ = tracing_subscriber::fmt()
    //     .with_env_filter(env_filter)
    //     .try_init();

    let server_config = match config::ServerConfig::from_cli() {
        Ok(cfg) => Arc::new(cfg),
        Err(msg) => {
            // clap prints --help / --version via Error::to_string()
            // eprintln!("{msg}");
            if msg.contains("Usage:") || msg.starts_with("sidcraft ") {
                std::process::exit(0);
            }
            std::process::exit(1);
        }
    };

    // Headless mode: render audio without opening the GUI.
    if let Some(render_args) = server_config.render.clone() {
        let code = run_render_command(&render_args);
        nudge_console_prompt();
        std::process::exit(code);
    }

    // Keep the user-level desktop entry and icons pointing at this AppImage
    // before the window is mapped, so the dock can match it and pin it.
    #[cfg(target_os = "linux")]
    desktop_integration::integrate_appimage();

    // Must run before the window is created so the task bar button picks up
    // the right identity and icon.
    app_icon::set_app_user_model_id();

    // Load the config before any background threads start. On Linux the
    // backend choice below mutates the environment, which must happen while
    // this is still the only thread.
    let config = Config::load();
    #[cfg(target_os = "linux")]
    select_linux_backend(config.prefer_wayland);

    // Shared theme flag for the remote control web UI: the shell updates it
    // whenever the resolved theme changes, and the control server reads it
    // when serving the control page and its WebSocket state messages.
    let theme_signal = control::ThemeSignal::new();
    // Seed from the saved preference; the shell corrects it on the first
    // frame (System follows the OS).
    match config.theme.as_str() {
        "light" => theme_signal.set(false),
        "dark" => theme_signal.set(true),
        _ => {}
    }

    // On macOS the file from Finder arrives as an AppleEvent after launch;
    // the other platforms pass it on the command line.
    startup::install_open_handler();
    let startup_path = server_config.file.clone().or_else(startup::from_args);

    // Opening another file while SidCraft runs hands it to the existing
    // window instead of starting a second instance and a second audio stream.
    if startup::hand_over_to_running_instance(startup_path.as_deref()) {
        return Ok(());
    }

    // A Windows self-update renames the old executable and leaves it behind;
    // remove it now that the new build is running.
    update::cleanup_previous_install();

    // Start the tokio runtime and bind both HTTP servers before opening the GUI
    // so port conflicts fail immediately with a clear message.
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(_e) => {
            // eprintln!("Failed to start async runtime: {_e}");
            std::process::exit(1);
        }
    };

    let audio_broadcast = audio::mixer::AudioBroadcast::channel();
    let voice_active = Arc::new(AtomicBool::new(false));
    let (player_handle, player_core) =
        player::PlayerHandle::new(audio_broadcast.listeners(), voice_active);

    rt.spawn(player_core.run());

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("SidCraft")
        // On Wayland the app id is what ties the window to `sidcraft.desktop`,
        // which is how the desktop environment finds the icon. On X11 it
        // becomes the WM_CLASS (`StartupWMClass` in the desktop file).
        .with_app_id("sidcraft")
        .with_inner_size([
            config.window_width.unwrap_or(1180.0).max(MIN_WINDOW_SIZE[0]),
            config.window_height.unwrap_or(760.0).max(MIN_WINDOW_SIZE[1]),
        ])
        .with_min_inner_size(MIN_WINDOW_SIZE)
        // Required for the mini player's opacity setting: the OpenGL surface
        // needs an alpha channel. The full shell still clears to opaque, and on
        // macOS its native title bar is made opaque again after startup.
        .with_transparent(true);
    if let (Some(x), Some(y)) = (config.window_x, config.window_y) {
        viewport = viewport.with_position([x, y]);
    }
    if config.window_maximized {
        viewport = viewport.with_maximized(true);
    }
    // Window icon: title bar and the task bar button. On Windows the same
    // artwork is also compiled into the .exe by `build.rs`, which is what
    // Explorer and Alt+Tab show.
    if let Some(icon) = app_icon::icon_data() {
        viewport = viewport.with_icon(icon);
    }

    let native_options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    let rt_handle = rt.handle().clone();
    let res = eframe::run_native(
        "SidCraft",
        native_options,
        Box::new(move |cc| {
            Ok(Box::new(SidcraftApp::new(
                cc,
                startup_path,
                audio_broadcast,
                player_handle,
                rt_handle,
                Arc::clone(&server_config),
                theme_signal,
            )))
        }),
    );

    rt.shutdown_timeout(Duration::from_secs(1));
    res
}

#[cfg(test)]
mod tests {
    use super::{
        DjAnnounceAnimation, hvsc_sid_path, playlist_rows_for_query, playlist_search_indices,
        format_sleep_timer_remaining, sid_download_filename, sid_source_is_from_hvsc_mirror,
        track_end_fade,
        unique_export_filename,
    };
    use crate::engine::export::ExportFormat;
    use crate::engine::playlist::{PlaylistEntry, fetch_sid_bytes};
    use crate::engine::sid_file::SidFile;
    use std::collections::HashSet;
    use std::time::{Duration, Instant};

    #[test]
    fn download_filename_is_safe_and_keeps_sid_extension() {
        assert_eq!(sid_download_filename("Tune: One?.sid"), "Tune_ One_.sid");
        assert_eq!(sid_download_filename("A/B\\C.sid"), "A_B_C.sid");
        assert_eq!(sid_download_filename(" Tune. "), "Tune.sid");
        assert_eq!(sid_download_filename(""), "tune.sid");
    }

    #[test]
    fn bulk_export_names_do_not_overwrite_tracks_with_the_same_title() {
        let mut sid = SidFile::silent();
        sid.name = "Same Tune".to_string();
        sid.songs = 2;
        let mut used = HashSet::new();

        assert_eq!(
            unique_export_filename(&sid, 1, ExportFormat::Wav, &mut used),
            "Same Tune - 01.wav"
        );
        assert_eq!(
            unique_export_filename(&sid, 1, ExportFormat::Wav, &mut used),
            "Same Tune - 01 (2).wav"
        );
        assert_eq!(
            unique_export_filename(&sid, 1, ExportFormat::Flac, &mut used),
            "Same Tune - 01.flac"
        );
    }

    #[test]
    fn dj_announce_animation_erases_then_types() {
        let mut anim = DjAnnounceAnimation::default();
        anim.update(Some("Old announcement"));
        assert!(anim.is_animating());
        assert!(anim.visible().len() <= 1, "{}", anim.visible());

        anim.started_at = Some(Instant::now() - Duration::from_millis(1500));
        assert_eq!(anim.visible(), "Old announcement");
        assert!(!anim.is_animating());

        anim.update(Some("New"));
        assert_eq!(anim.previous, "Old announcement");
        assert_eq!(anim.next, "New");

        anim.started_at = Some(Instant::now() - Duration::from_millis(275));
        let erasing = anim.visible();
        assert!(erasing.starts_with("Old "), "{erasing}");
        assert!(erasing.len() < "Old announcement".len(), "{erasing}");

        anim.started_at = Some(Instant::now() - Duration::from_millis(700));
        let typing = anim.visible();
        assert!(typing.starts_with('N'), "{typing}");
        assert!(typing.len() <= "New".len(), "{typing}");

        anim.started_at = Some(Instant::now() - Duration::from_millis(1500));
        assert_eq!(anim.visible(), "New");
    }

    #[test]
    fn dj_announce_animation_completes_within_two_seconds() {
        let mut anim = DjAnnounceAnimation::default();
        anim.update(Some(
            "Microphone check, one, two, three. Testing levels now.",
        ));
        anim.started_at = Some(Instant::now() - Duration::from_secs(2));
        assert_eq!(
            anim.visible(),
            "Microphone check, one, two, three. Testing levels now."
        );
        assert!(DjAnnounceAnimation::ERASE_SECS + DjAnnounceAnimation::TYPE_SECS <= 2.0);
    }

    #[test]
    fn current_sid_download_button_requires_a_remote_mirror_source() {
        const REMOTE_MIRROR: &str = "https://hvsc.brona.dk/HVSC/C64Music";
        const LOCAL_MIRROR: &str = "file://C:/HVSC/C64Music";
        const HVSC_PATH: &str = "/MUSICIANS/T/Tel_Jeroen/RoboCop_3.sid";
        const REMOTE_URL: &str =
            "https://hvsc.brona.dk/HVSC/C64Music/MUSICIANS/T/Tel_Jeroen/RoboCop_3.sid";

        // HTTP(S) sources are mirror downloads, even if the configured mirror
        // has since been switched to a local folder.
        assert!(sid_source_is_from_hvsc_mirror(
            Some(REMOTE_URL),
            LOCAL_MIRROR
        ));
        assert!(sid_source_is_from_hvsc_mirror(
            Some("https://hvsc.sannic.nl/C64Music/GAMES/A-F/Abyss.sid@2"),
            REMOTE_MIRROR
        ));
        // Legacy HVSC-relative playlist paths are fetched through the mirror,
        // so they are downloadable only while that mirror is remote.
        assert!(sid_source_is_from_hvsc_mirror(
            Some(HVSC_PATH),
            REMOTE_MIRROR
        ));
        assert!(!sid_source_is_from_hvsc_mirror(
            Some(HVSC_PATH),
            LOCAL_MIRROR
        ));
        // Local folders never offer the download button, even when they are a
        // configured HVSC root containing a valid /MUSICIANS/... path.
        assert!(!sid_source_is_from_hvsc_mirror(
            Some("file://C:/HVSC/C64Music/MUSICIANS/T/Tel_Jeroen/RoboCop_3.sid"),
            REMOTE_MIRROR
        ));
        assert!(!sid_source_is_from_hvsc_mirror(
            Some("C:\\HVSC\\C64Music\\MUSICIANS\\T\\Tel_Jeroen\\RoboCop_3.sid"),
            REMOTE_MIRROR
        ));
        assert!(!sid_source_is_from_hvsc_mirror(
            Some("/home/me/tunes/RoboCop_3.sid"),
            REMOTE_MIRROR
        ));
        assert!(!sid_source_is_from_hvsc_mirror(None, REMOTE_MIRROR));
    }

    #[test]
    fn hvsc_sid_path_accepts_every_hvsc_collection_and_subsong_sources() {
        let expected = "/MUSICIANS/T/Tel_Jeroen/RoboCop_3.sid";
        assert_eq!(hvsc_sid_path(expected), Some(expected.to_string()));
        assert_eq!(
            hvsc_sid_path(
                "https://hvsc.brona.dk/HVSC/C64Music/MUSICIANS/T/Tel_Jeroen/RoboCop_3.sid"
            ),
            Some(expected.to_string())
        );
        assert_eq!(
            hvsc_sid_path("file://C:/HVSC/C64Music/MUSICIANS/T/Tel_Jeroen/RoboCop_3.sid@2"),
            Some(expected.to_string())
        );
        assert_eq!(
            hvsc_sid_path("C:\\HVSC\\C64Music\\MUSICIANS\\T\\Tel_Jeroen\\RoboCop_3.sid"),
            Some(expected.to_string())
        );
        // Every HVSC collection counts, not only MUSICIANS.
        assert_eq!(
            hvsc_sid_path("https://hvsc.brona.dk/HVSC/C64Music/GAMES/A-F/Abyss.sid"),
            Some("/GAMES/A-F/Abyss.sid".to_string())
        );
        assert_eq!(
            hvsc_sid_path("https://hvsc.brona.dk/HVSC/C64Music/DEMOS/G-L/Kaiser_Intro.sid@2"),
            Some("/DEMOS/G-L/Kaiser_Intro.sid".to_string())
        );
        assert_eq!(
            hvsc_sid_path("D:\\HVSC\\C64Music\\DEMOS\\A-F\\Demo_I.sid"),
            Some("/DEMOS/A-F/Demo_I.sid".to_string())
        );
        assert_eq!(hvsc_sid_path("/home/me/tunes/RoboCop_3.sid"), None);
        assert_eq!(hvsc_sid_path("/MUSICIANS/T/Tel_Jeroen/"), None);
    }

    #[test]
    fn playlist_search_matches_names_and_sources_case_insensitively() {
        let entries = vec![
            PlaylistEntry {
                source: "/MUSICIANS/T/Tel_Jeroen/Myth.sid".to_string(),
                display_name: "Myth.sid".to_string(),
                subsong: None,
            },
            PlaylistEntry {
                source: "/MUSICIANS/G/Galway_Martin/Arkanoid.sid".to_string(),
                display_name: "Arkanoid.sid".to_string(),
                subsong: None,
            },
            PlaylistEntry {
                source: "/MUSICIANS/M/Martin/Games.sid".to_string(),
                display_name: "Mythological.sid".to_string(),
                subsong: Some(2),
            },
        ];
        assert_eq!(playlist_search_indices(&entries, ""), Vec::<usize>::new());
        assert_eq!(playlist_search_indices(&entries, "MYTH"), vec![0, 2]);
        assert_eq!(playlist_search_indices(&entries, "tel_jeroen"), vec![0]);
        assert_eq!(playlist_search_indices(&entries, "tel jeroen"), vec![0]);
        assert_eq!(playlist_search_indices(&entries, "TEL JEROEN"), vec![0]);
        assert_eq!(playlist_search_indices(&entries, "  arkanoid  "), vec![1]);
        assert!(playlist_search_indices(&entries, "missing").is_empty());
    }

    #[test]
    fn playlist_rows_show_everything_without_a_query_and_matches_with_one() {
        let matches = vec![0, 2];
        assert_eq!(playlist_rows_for_query(4, "", &matches), vec![0, 1, 2, 3]);
        assert_eq!(
            playlist_rows_for_query(4, "   ", &matches),
            vec![0, 1, 2, 3]
        );
        assert_eq!(playlist_rows_for_query(4, "myth", &matches), matches);
    }

    #[test]
    fn playlist_sources_can_be_fetched_from_local_paths_and_file_urls() {
        let path = std::env::temp_dir().join(format!(
            "sidcraft-download-test-{}-{}.sid",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let bytes = b"PSID original bytes";
        std::fs::write(&path, bytes).unwrap();
        let path_string = path.to_string_lossy().into_owned();
        assert_eq!(fetch_sid_bytes(&path_string).unwrap(), bytes);
        assert_eq!(
            fetch_sid_bytes(&format!("file://{path_string}")).unwrap(),
            bytes
        );
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn track_end_fade_skips_short_tracks() {
        use std::time::Duration;
        assert_eq!(
            track_end_fade(Duration::from_secs(29), Duration::from_secs(30)),
            1.0
        );
        assert_eq!(
            track_end_fade(Duration::from_secs(28), Duration::from_secs(29)),
            1.0
        );
        assert_eq!(
            track_end_fade(Duration::from_secs(2), Duration::from_secs(31)),
            1.0
        );
    }

    #[test]
    fn track_end_fade_ramps_down_over_the_final_two_seconds() {
        use std::time::Duration;
        let timeout = Duration::from_secs(40);
        assert!((track_end_fade(Duration::from_secs(38), timeout) - 1.0).abs() < 1e-6);
        assert!((track_end_fade(Duration::from_secs(39), timeout) - 0.5).abs() < 1e-6);
        assert_eq!(track_end_fade(Duration::from_secs(41), timeout), 0.0);
    }

    #[test]
    fn sleep_timer_formats_without_days() {
        let now = Instant::now();
        let deadline = now + Duration::from_secs(765);
        assert_eq!(
            format_sleep_timer_remaining(deadline, now),
            "Sleep timer: 00:12:45 remaining"
        );
    }

    #[test]
    fn sleep_timer_formats_days_and_pluralizes() {
        let now = Instant::now();
        let deadline = now + Duration::from_secs(86_400 + 765);
        assert_eq!(
            format_sleep_timer_remaining(deadline, now),
            "Sleep timer: 1 day 00:12:45 remaining"
        );
    }
}
