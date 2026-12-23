// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 Emarti
//
// Portions derived from crabsid by Mikael Lund,
// Copyright (c) 2026 Mikael Lund, licensed under the MIT License.
// See licenses/MIT-crabsid.txt for the original license text.

//! User configuration persistence.

use crate::engine::dj::{
    DEFAULT_LANGUAGE, DEFAULT_MUSIC_VOLUME_DURING_TALK, DEFAULT_SPEED, DEFAULT_VOICE,
};
use crate::engine::hvsc::{DEFAULT_HVSC_QUERY_URL, DEFAULT_HVSC_URL, normalize_mirror_location};
use crate::engine::sid_file::PanPosition;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

const fn default_true() -> bool {
    true
}

fn default_theme() -> String {
    "system".to_string()
}

fn default_accent() -> String {
    "blue".to_string()
}

fn default_viz_mode() -> String {
    "scope".to_string()
}

const fn default_mini_opacity() -> f32 {
    0.9
}

const fn default_artwork_opacity() -> f32 {
    0.1
}

const fn default_marking_opacity() -> f32 {
    0.05
}

const fn default_player_bg_enabled() -> bool {
    true
}

const fn default_player_bg_opacity() -> f32 {
    0.10
}

fn default_player_bg_image() -> String {
    "c64".to_string()
}

const fn default_volume() -> f32 {
    1.0
}

const fn default_dj_enabled() -> bool {
    true
}

fn default_dj_voice() -> String {
    DEFAULT_VOICE.to_string()
}

const fn default_dj_speed() -> f32 {
    DEFAULT_SPEED
}

const fn default_dj_music_volume() -> f32 {
    DEFAULT_MUSIC_VOLUME_DURING_TALK
}

fn default_dj_language() -> String {
    DEFAULT_LANGUAGE.to_string()
}

fn default_video_standard() -> String {
    "auto".to_string()
}

fn default_pan_mode() -> String {
    "preset".to_string()
}

/// A user-managed HVSC mirror: an HTTP directory root, a `?dir=` lister or a
/// local `file://` folder.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HvscMirror {
    /// Stable id so editing a name or URL cannot break the saved selection.
    pub id: u64,
    /// Short label shown in Settings and the HVSC browser.
    pub name: String,
    /// Mirror location, always normalised by the UI before saving.
    pub location: String,
}

fn default_hvsc_mirrors() -> Vec<HvscMirror> {
    vec![
        HvscMirror {
            id: 1,
            name: "brona.dk".to_string(),
            location: DEFAULT_HVSC_URL.to_string(),
        },
        HvscMirror {
            id: 2,
            name: "SaNNiC".to_string(),
            location: DEFAULT_HVSC_QUERY_URL.to_string(),
        },
    ]
}

const fn default_hvsc_mirror_id() -> u64 {
    1
}

/// User configuration stored in config file.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    /// Theme preference: `system`, `light` or `dark`.
    #[serde(default = "default_theme")]
    pub theme: String,
    /// Accent hue: `blue`, `red`, `green`, `yellow`, `orange` or `turquoise`.
    #[serde(default = "default_accent")]
    pub accent_color: String,
    /// Whether the left tool panel is open.
    #[serde(default = "default_true")]
    pub left_panel: bool,
    /// Whether the right inspector is open.
    #[serde(default = "default_true")]
    pub right_panel: bool,
    /// Visualiser: `scope` or `vu`.
    #[serde(default = "default_viz_mode")]
    pub viz_mode: String,
    /// Master output volume (0.0 - 1.0).
    #[serde(default = "default_volume")]
    pub volume: f32,
    /// Whether the EKV transistor-model filter is enabled (6581 chips only).
    #[serde(default)]
    pub ekv_filter: bool,
    /// Whether SidCraft asks GitHub for a newer release shortly after startup.
    #[serde(default = "default_true")]
    pub check_updates: bool,
    /// Whether the "Favourite Top 100 SIDs" M3U is kept in the playlist library.
    #[serde(default = "default_true")]
    pub show_favourite_top_100: bool,
    /// HVSC mirrors offered in Settings; the first entry is the default.
    #[serde(default = "default_hvsc_mirrors")]
    pub hvsc_mirrors: Vec<HvscMirror>,
    /// Id of the mirror currently used by the browser and saved playlists.
    #[serde(default = "default_hvsc_mirror_id")]
    pub active_hvsc_mirror: u64,
    /// Path of the playlist that was active when the app last closed.
    #[serde(default)]
    pub active_playlist: Option<String>,
    /// Last window width in points.
    #[serde(default)]
    pub window_width: Option<f32>,
    /// Last window height in points.
    #[serde(default)]
    pub window_height: Option<f32>,
    /// Last window x position in points.
    #[serde(default)]
    pub window_x: Option<f32>,
    /// Last window y position in points.
    #[serde(default)]
    pub window_y: Option<f32>,
    /// Whether the window was maximized when the app last closed.
    #[serde(default)]
    pub window_maximized: bool,
    /// Last mini-player x position in points.
    #[serde(default)]
    pub mini_x: Option<f32>,
    /// Last mini-player y position in points.
    #[serde(default)]
    pub mini_y: Option<f32>,
    /// Last mini-player width in points.
    #[serde(default)]
    pub mini_width: Option<f32>,
    /// Last mini-player height in points.
    #[serde(default)]
    pub mini_height: Option<f32>,
    /// Mini-player window opacity, from 0.25 (translucent) to 1.0 (opaque).
    /// Fresh installs start at 0.9 (90%); existing saved values are kept.
    #[serde(default = "default_mini_opacity")]
    pub mini_opacity: f32,
    /// Background opacity for CSDb release artwork (0.0 - 1.0).
    #[serde(default = "default_artwork_opacity")]
    pub artwork_opacity: f32,
    /// Background opacity for SID chip markings (0.0 - 1.0).
    #[serde(default = "default_marking_opacity")]
    pub marking_opacity: f32,
    /// Whether the animated background behind the player card is enabled.
    #[serde(default = "default_player_bg_enabled")]
    pub player_bg_enabled: bool,
    /// Opacity of the animated player background (0.05 - 0.25).
    #[serde(default = "default_player_bg_opacity")]
    pub player_bg_opacity: f32,
    /// Selected animated player background image (`c64`, `6581` or `8580`).
    #[serde(default = "default_player_bg_image")]
    pub player_bg_image: String,
    /// Whether the LAN audio stream HTTP server is enabled.
    #[serde(default)]
    pub stream_enabled: bool,
    /// Whether the WebSocket remote control server is enabled.
    #[serde(default)]
    pub remote_control_enabled: bool,
    /// Show the selected visualiser in the mini player.
    #[serde(default = "default_true")]
    pub mini_show_visualizer: bool,
    /// Keep the mini-player window above other windows.
    #[serde(default = "default_true")]
    pub mini_always_on_top: bool,
    /// Open directly in the frameless mini player on launch.
    #[serde(default)]
    pub start_in_mini: bool,
    /// Use the native Wayland backend on Linux instead of X11/XWayland.
    /// Wayland does not expose window positions to applications, so this
    /// disables remembering where the full window and mini player were left.
    #[serde(default)]
    pub prefer_wayland: bool,
    /// Whether the Kokoro DJ announcements are enabled.
    #[serde(default = "default_dj_enabled")]
    pub dj_enabled: bool,
    /// Folder containing the Kokoro-82M model files (`config.json`,
    /// `kokoro-v1_0.pth` and `voices/*.pt`).
    #[serde(default)]
    pub dj_model_path: Option<String>,
    /// Kokoro voice name used for announcements (for example `af_sarah`).
    #[serde(default = "default_dj_voice")]
    pub dj_voice: String,
    /// Kokoro speaking-rate multiplier.
    #[serde(default = "default_dj_speed")]
    pub dj_speed: f32,
    /// SID volume while the DJ speaks (0.0 - 1.0).
    #[serde(default = "default_dj_music_volume")]
    pub dj_music_volume: f32,
    /// Language code passed to Kokoro's `with_language` (for example `en-us`).
    #[serde(default = "default_dj_language")]
    pub dj_language: String,
    /// Video standard override: `auto`, `pal` or `ntsc`.
    #[serde(default = "default_video_standard")]
    pub video_standard: String,
    /// Stereo panning mode: `auto`, `mono`, `preset` or `custom`.
    #[serde(default = "default_pan_mode")]
    pub pan_mode: String,
    /// Per-SID pan positions (0.0 = left, 0.5 = centre, 1.0 = right).
    #[serde(default)]
    pub sid_pans: Vec<f32>,
    /// Resume the active playlist from the last-played track on startup.
    #[serde(default = "default_true")]
    pub resume_last_track: bool,
    /// Index of the last-played track inside the active playlist.
    #[serde(default)]
    pub last_playlist_index: Option<usize>,
    /// Last played subsong (1-indexed).
    #[serde(default)]
    pub last_subsong: Option<u16>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: default_theme(),
            accent_color: default_accent(),
            left_panel: true,
            right_panel: true,
            viz_mode: default_viz_mode(),
            volume: default_volume(),
            ekv_filter: false,
            check_updates: true,
            show_favourite_top_100: true,
            hvsc_mirrors: default_hvsc_mirrors(),
            active_hvsc_mirror: default_hvsc_mirror_id(),
            active_playlist: None,
            window_width: None,
            window_height: None,
            window_x: None,
            window_y: None,
            window_maximized: false,
            mini_x: None,
            mini_y: None,
            mini_width: None,
            mini_height: None,
            mini_opacity: default_mini_opacity(),
            artwork_opacity: default_artwork_opacity(),
            marking_opacity: default_marking_opacity(),
            player_bg_enabled: default_player_bg_enabled(),
            player_bg_opacity: default_player_bg_opacity(),
            player_bg_image: default_player_bg_image(),
            stream_enabled: false,
            remote_control_enabled: false,
            mini_show_visualizer: true,
            mini_always_on_top: true,
            start_in_mini: false,
            prefer_wayland: false,
            dj_enabled: default_dj_enabled(),
            dj_model_path: None,
            dj_voice: default_dj_voice(),
            dj_speed: default_dj_speed(),
            dj_music_volume: default_dj_music_volume(),
            dj_language: default_dj_language(),
            video_standard: default_video_standard(),
            pan_mode: default_pan_mode(),
            sid_pans: Vec::new(),
            resume_last_track: true,
            last_playlist_index: None,
            last_subsong: None,
        }
    }
}

impl Config {
    /// Loads config from file, returning defaults if not found or invalid.
    pub fn load() -> Self {
        let mut config: Self = config_path()
            .and_then(|p| fs::read_to_string(p).ok())
            .and_then(|s| toml::from_str(&s).ok())
            .unwrap_or_default();
        config.volume = if config.volume.is_finite() {
            config.volume.clamp(0.0, 1.0)
        } else {
            default_volume()
        };
        for mirror in &mut config.hvsc_mirrors {
            mirror.name = mirror.name.trim().to_string();
            mirror.location = normalize_mirror_location(&mirror.location);
        }
        config
            .hvsc_mirrors
            .retain(|mirror| !mirror.name.is_empty() && !mirror.location.is_empty());
        let mut locations = HashSet::new();
        config
            .hvsc_mirrors
            .retain(|mirror| locations.insert(mirror.location.clone()));
        if config.hvsc_mirrors.is_empty() {
            config.hvsc_mirrors = default_hvsc_mirrors();
        }
        if !config
            .hvsc_mirrors
            .iter()
            .any(|mirror| mirror.id == config.active_hvsc_mirror)
        {
            config.active_hvsc_mirror = config.hvsc_mirrors[0].id;
        }
        config
    }

    /// Returns the currently selected HVSC mirror, falling back to the first.
    pub fn active_hvsc_mirror(&self) -> &HvscMirror {
        self.hvsc_mirrors
            .iter()
            .find(|mirror| mirror.id == self.active_hvsc_mirror)
            .or_else(|| self.hvsc_mirrors.first())
            .expect("config always has at least one HVSC mirror")
    }

    /// Saves config to file (best-effort, errors ignored).
    pub fn save(&self) {
        let Some(path) = config_path() else { return };
        let Some(parent) = path.parent() else { return };
        let _ = fs::create_dir_all(parent);
        if let Ok(content) = toml::to_string_pretty(self) {
            let _ = fs::write(&path, content);
        }
    }

    /// Parsed PAL/NTSC override. `None` means "follow the SID header".
    pub fn video_standard_override(&self) -> Option<bool> {
        match self.video_standard.as_str() {
            "pal" => Some(true),
            "ntsc" => Some(false),
            _ => None,
        }
    }

    /// Parsed stereo pan assignment. `None` means "use the PSID v5 hint".
    pub fn pan_positions(&self, sid_count: usize) -> Option<Vec<PanPosition>> {
        let count = sid_count.max(1);
        match self.pan_mode.as_str() {
            "auto" => None,
            "mono" => Some(vec![PanPosition::Center; count]),
            "preset" => Some(default_stereo_preset(count)),
            "custom" => {
                let mut positions = Vec::with_capacity(count);
                for index in 0..count {
                    let position = self.sid_pans.get(index).copied().unwrap_or(0.5);
                    positions.push(if position < 0.33 {
                        PanPosition::Left
                    } else if position > 0.67 {
                        PanPosition::Right
                    } else {
                        PanPosition::Center
                    });
                }
                Some(positions)
            }
            _ => None,
        }
    }
}

/// "SID1 left, SID2 right, SID3 centre" preset.
pub fn default_stereo_preset(sid_count: usize) -> Vec<PanPosition> {
    match sid_count {
        1 => vec![PanPosition::Center],
        2 => vec![PanPosition::Left, PanPosition::Right],
        _ => vec![PanPosition::Left, PanPosition::Right, PanPosition::Center],
    }
}

/// Returns the config file path (~/.config/sidcraft/config.toml).
fn config_path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("sidcraft").join("config.toml"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_has_two_mirrors_with_brona_selected() {
        let config = Config::default();
        assert_eq!(config.hvsc_mirrors.len(), 2);
        assert_eq!(config.hvsc_mirrors[0].id, 1);
        assert_eq!(config.hvsc_mirrors[1].location, DEFAULT_HVSC_QUERY_URL);
        assert_eq!(config.active_hvsc_mirror().id, 1);
        assert_eq!(config.active_hvsc_mirror().location, DEFAULT_HVSC_URL);
    }

    #[test]
    fn default_dj_settings_match_the_requested_config() {
        let config = Config::default();
        assert_eq!(config.dj_voice, "af_jessica");
        assert_eq!(config.dj_speed, 0.9);
        assert_eq!(config.dj_music_volume, 0.35);
        assert_eq!(config.dj_language, "en-us");
        assert_eq!(config.pan_mode, "preset");
    }

    #[test]
    fn configs_without_mirror_fields_still_parse() {
        let config: Config = toml::from_str("theme = \"dark\"\n").unwrap();
        assert_eq!(config.active_hvsc_mirror().id, 1);
        assert_eq!(config.hvsc_mirrors.len(), 2);
        assert_eq!(config.volume, 1.0);
        assert!(config.mini_show_visualizer);
        assert!(config.mini_always_on_top);
    }

    #[test]
    fn mirror_settings_round_trip_through_toml() {
        let mut config = Config::default();
        config.volume = 0.42;
        config.mini_show_visualizer = false;
        config.mini_always_on_top = false;
        config.hvsc_mirrors.push(HvscMirror {
            id: 3,
            name: "Local HVSC".to_string(),
            location: "file://C:/HVSC/C64Music".to_string(),
        });
        config.active_hvsc_mirror = 3;

        let saved = toml::to_string(&config).unwrap();
        let loaded: Config = toml::from_str(&saved).unwrap();
        assert_eq!(loaded.hvsc_mirrors, config.hvsc_mirrors);
        assert_eq!(loaded.active_hvsc_mirror, 3);
        assert_eq!(loaded.volume, 0.42);
        assert!(!loaded.mini_show_visualizer);
        assert!(!loaded.mini_always_on_top);
    }

    #[test]
    fn connect_servers_default_disabled_and_opacities_round_trip() {
        let mut config = Config::default();
        assert!(!config.stream_enabled);
        assert!(!config.remote_control_enabled);
        assert!((config.artwork_opacity - 0.1).abs() < f32::EPSILON);
        assert!((config.marking_opacity - 0.05).abs() < f32::EPSILON);
        assert!(config.player_bg_enabled);
        assert!((config.player_bg_opacity - 0.10).abs() < f32::EPSILON);
        assert_eq!(config.player_bg_image, "c64");

        config.stream_enabled = true;
        config.remote_control_enabled = true;
        config.artwork_opacity = 0.35;
        config.marking_opacity = 0.25;
        config.player_bg_enabled = false;
        config.player_bg_opacity = 0.15;
        config.player_bg_image = "8580".to_string();

        let saved = toml::to_string(&config).unwrap();
        let loaded: Config = toml::from_str(&saved).unwrap();
        assert!(loaded.stream_enabled);
        assert!(loaded.remote_control_enabled);
        assert!((loaded.artwork_opacity - 0.35).abs() < 1e-6);
        assert!((loaded.marking_opacity - 0.25).abs() < 1e-6);
        assert!(!loaded.player_bg_enabled);
        assert!((loaded.player_bg_opacity - 0.15).abs() < 1e-6);
        assert_eq!(loaded.player_bg_image, "8580");
    }
}
