// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 Emarti

//! Portable ratings, play counts and play history.
//!
//! The library lives next to the playlist folder as `library.json`, so the
//! existing "copy the SidCraft folder" backup workflow keeps ratings and the
//! history with the playlists. It is deliberately a plain JSON document: the
//! data set is small (a few thousand ratings and at most 100 history rows), so
//! SQLite would add a native dependency without buying anything.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::engine::playlist;

/// Maximum number of rows kept in the play history.
pub const HISTORY_LIMIT: usize = 100;

fn default_version() -> u32 {
    1
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Rating and play statistics for one SID file (keyed by MD5).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct RatingEntry {
    #[serde(default)]
    pub stars: u8,
    #[serde(default)]
    pub plays: u32,
    #[serde(default)]
    pub last_played: u64,
    #[serde(default)]
    pub subsong: u16,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
}

impl RatingEntry {
    pub fn stars(&self) -> u8 {
        self.stars.min(5)
    }
}

/// One row of the play history. Deduplicated by `(md5, subsong)`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct HistoryEntry {
    #[serde(default)]
    pub md5: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub subsong: u16,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub played_at: u64,
}

impl HistoryEntry {
    pub fn label(&self) -> String {
        let title = if self.title.is_empty() {
            self.path
                .rsplit('/')
                .next()
                .unwrap_or(&self.path)
                .trim_end_matches(".sid")
        } else {
            self.title.as_str()
        };
        if self.artist.is_empty() {
            title.to_string()
        } else {
            format!("{title} — {}", self.artist)
        }
    }
}

/// Persisted library document.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Library {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub ratings: HashMap<String, RatingEntry>,
    #[serde(default)]
    pub history: Vec<HistoryEntry>,
    /// Not serialised; set by mutating methods so the app can debounce writes.
    #[serde(skip)]
    dirty: bool,
}

impl Default for Library {
    fn default() -> Self {
        Self {
            version: default_version(),
            ratings: HashMap::new(),
            history: Vec::new(),
            dirty: false,
        }
    }
}

impl Library {
    /// Default on-disk location: `playlists/library.json`.
    pub fn path() -> PathBuf {
        playlist::playlists_dir().join("library.json")
    }

    /// Loads the library from the default location.
    pub fn load() -> Self {
        Self::load_from(&Self::path()).unwrap_or_default()
    }

    /// Loads the library from an explicit path.
    pub fn load_from(path: &Path) -> io::Result<Self> {
        let content = fs::read_to_string(path)?;
        let mut library: Self = serde_json::from_str(&content)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        library.version = library.version.max(1);
        library.normalize();
        library.dirty = false;
        Ok(library)
    }

    /// Saves the library to the default location when it has changed.
    pub fn save_if_dirty(&mut self) {
        if !self.dirty {
            return;
        }
        if let Err(_e) = self.save_to(&Self::path()) {
            // eprintln!("Failed to save library: {_e}");
        } else {
            self.dirty = false;
        }
    }

    /// Saves the library to the default location unconditionally.
    #[allow(dead_code)] // public API; the app writes through `save_if_dirty` + `set_*`
    pub fn save(&mut self) -> io::Result<()> {
        self.save_to(&Self::path())?;
        self.dirty = false;
        Ok(())
    }

    /// Saves to an explicit path atomically (write a sibling temp file first).
    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let content = serde_json::to_string_pretty(self)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, content)?;
        // Windows refuses to rename over an existing file, so remove it first.
        if path.exists() {
            let _ = fs::remove_file(path);
        }
        fs::rename(&tmp, path)
    }

    /// Returns the rating entry for a SID, if it has been played or rated.
    pub fn rating(&self, md5: &str) -> Option<&RatingEntry> {
        self.ratings.get(md5)
    }

    /// Returns the star rating for a SID (0 = unrated).
    pub fn stars(&self, md5: &str) -> u8 {
        self.ratings.get(md5).map_or(0, RatingEntry::stars)
    }

    /// Sets a 1–5 star rating. Passing 0 clears the rating.
    pub fn set_rating(&mut self, md5: &str, stars: u8) {
        if md5.is_empty() {
            return;
        }
        let stars = stars.min(5);
        if stars == 0 {
            if let Some(entry) = self.ratings.get_mut(md5) {
                entry.stars = 0;
                self.dirty = true;
            }
            return;
        }
        let now = unix_now();
        let entry = self.ratings.entry(md5.to_string()).or_default();
        entry.stars = stars;
        entry.last_played = now;
        self.dirty = true;
    }

    /// Records that a tune started playing. Increments the play counter and
    /// moves/inserts the tune at the top of the history.
    pub fn record_play(
        &mut self,
        md5: &str,
        path: &str,
        subsong: u16,
        title: &str,
        artist: &str,
    ) {
        if md5.is_empty() {
            return;
        }
        let now = unix_now();

        let entry = self.ratings.entry(md5.to_string()).or_default();
        entry.plays = entry.plays.saturating_add(1);
        entry.last_played = now;
        if !path.is_empty() {
            entry.path = path.to_string();
        }
        if !title.is_empty() {
            entry.title = title.to_string();
        }
        if !artist.is_empty() {
            entry.artist = artist.to_string();
        }

        self.history.retain(|row| !(row.md5 == md5 && row.subsong == subsong));
        self.history.insert(
            0,
            HistoryEntry {
                md5: md5.to_string(),
                path: path.to_string(),
                subsong,
                title: title.to_string(),
                artist: artist.to_string(),
                played_at: now,
            },
        );
        self.history.truncate(HISTORY_LIMIT);
        self.dirty = true;
    }

    /// Removes a row from the play history without touching the rating.
    pub fn remove_history(&mut self, md5: &str, subsong: u16) {
        let before = self.history.len();
        self.history
            .retain(|row| !(row.md5 == md5 && row.subsong == subsong));
        if self.history.len() != before {
            self.dirty = true;
        }
    }

    /// Clears the play history.
    pub fn clear_history(&mut self) {
        if !self.history.is_empty() {
            self.history.clear();
            self.dirty = true;
        }
    }

    /// Tunes the user rated with stars (1-5), most recent activity first.
    ///
    /// A rating of `0` drops the tune out of the result, so the caller can turn
    /// this into a playlist that only keeps the starred tracks.
    pub fn rated_entries(&self) -> Vec<HistoryEntry> {
        let mut rows: Vec<HistoryEntry> = self
            .ratings
            .iter()
            .filter(|(_, entry)| entry.stars > 0)
            .map(|(md5, entry)| HistoryEntry {
                md5: md5.clone(),
                subsong: entry.subsong,
                path: entry.path.clone(),
                title: entry.title.clone(),
                artist: entry.artist.clone(),
                played_at: entry.last_played,
            })
            .collect();
        rows.sort_by(|a, b| b.played_at.cmp(&a.played_at).then_with(|| b.title.cmp(&a.title)));
        rows
    }

    #[allow(dead_code)] // public API for callers that persist explicitly
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Drops duplicate/invalid history rows and enforces the cap.
    fn normalize(&mut self) {
        let mut seen = std::collections::HashSet::new();
        self.history
            .retain(|row| !row.md5.is_empty() && seen.insert((row.md5.clone(), row.subsong)));
        self.history.truncate(HISTORY_LIMIT);
        for entry in self.ratings.values_mut() {
            entry.stars = entry.stars.min(5);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "sidcraft-library-{label}-{}-{}.json",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn round_trips_ratings_and_history() {
        let path = temp_path("roundtrip");
        let mut library = Library::default();
        library.set_rating("abc", 4);
        library.record_play("abc", "/MUSICIANS/T/Tune.sid", 2, "Tune", "Artist");
        library.save_to(&path).unwrap();

        let loaded = Library::load_from(&path).unwrap();
        assert_eq!(loaded.stars("abc"), 4);
        assert_eq!(loaded.ratings["abc"].plays, 1);
        assert_eq!(loaded.history.len(), 1);
        assert_eq!(loaded.history[0].subsong, 2);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn history_is_capped_and_deduplicated() {
        let mut library = Library::default();
        for i in 0..(HISTORY_LIMIT + 10) {
            library.record_play(
                &format!("md5-{i}"),
                "/MUSICIANS/T/Tune.sid",
                1,
                "Tune",
                "Artist",
            );
        }
        assert_eq!(library.history.len(), HISTORY_LIMIT);
        assert_eq!(library.history[0].md5, format!("md5-{}", HISTORY_LIMIT + 9));

        library.record_play("md5-5", "/MUSICIANS/T/Tune.sid", 1, "Tune", "Artist");
        assert_eq!(library.history.len(), HISTORY_LIMIT);
        assert_eq!(library.history[0].md5, "md5-5");
        assert_eq!(
            library.history.iter().filter(|row| row.md5 == "md5-5").count(),
            1
        );
    }

    #[test]
    fn clearing_a_rating_keeps_play_stats() {
        let mut library = Library::default();
        library.record_play("abc", "/x.sid", 1, "T", "A");
        library.set_rating("abc", 5);
        library.set_rating("abc", 0);
        let entry = library.rating("abc").unwrap();
        assert_eq!(entry.stars, 0);
        assert_eq!(entry.plays, 1);
    }

    #[test]
    fn rated_entries_keep_only_starred_tracks_sorted_recently_first() {
        let mut library = Library::default();
        library.record_play("abc", "/MUSICIANS/A/Artist/tune.sid", 1, "Alpha", "Artist");
        library.record_play("def", "/MUSICIANS/D/Artist/tune.sid", 1, "Beta", "Artist");
        library.set_rating("abc", 5);
        library.set_rating("def", 3);
        library.set_rating("ghi", 0);
        let rated = library.rated_entries();
        assert_eq!(rated.len(), 2);
        assert_eq!(rated[0].md5, "def");
        assert_eq!(rated[1].md5, "abc");
    }
}
