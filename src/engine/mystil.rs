// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 Emarti

use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MyStilEntry {
    pub source: String,
    pub subsong: u16,
    pub comment: String,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
}

impl MyStilEntry {
    pub fn formatted_created_at(&self) -> String {
        chrono::DateTime::parse_from_rfc3339(&self.created_at)
            .map(|created| created.format("%Y-%m-%d, %H:%M:%S").to_string())
            .unwrap_or_else(|_| self.created_at.clone())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MyStil {
    #[serde(default = "format_version")]
    pub version: u8,
    #[serde(default)]
    pub entries: Vec<MyStilEntry>,
}

fn format_version() -> u8 {
    1
}

impl Default for MyStil {
    fn default() -> Self {
        Self {
            version: format_version(),
            entries: Vec::new(),
        }
    }
}

impl MyStil {
    pub fn load(path: &Path) -> io::Result<Self> {
        let contents = fs::read_to_string(path)?;
        let mut loaded: Self = serde_json::from_str(&contents).map_err(io::Error::other)?;
        if loaded.version > format_version() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unsupported MySTIL version {}", loaded.version),
            ));
        }
        if loaded.entries.iter().any(|entry| {
            entry.source.trim().is_empty()
                || entry.subsong == 0
                || entry.comment.trim().is_empty()
                || entry.created_at.trim().is_empty()
        }) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "MySTIL records require a source, subsong, comment, and creation time",
            ));
        }
        let entries = std::mem::take(&mut loaded.entries);
        loaded.merge(Self {
            version: loaded.version,
            entries,
        });
        Ok(loaded)
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let contents = serde_json::to_string_pretty(self).map_err(io::Error::other)?;
        fs::write(path, contents)
    }

    pub fn find(&self, source: &str, subsong: u16) -> Option<&MyStilEntry> {
        self.entries
            .iter()
            .find(|entry| same_track(&entry.source, entry.subsong, source, subsong))
    }

    pub fn upsert(&mut self, entry: MyStilEntry) {
        if let Some(existing) = self.entries.iter_mut().find(|existing| {
            same_track(
                &existing.source,
                existing.subsong,
                &entry.source,
                entry.subsong,
            )
        }) {
            *existing = entry;
        } else {
            self.entries.push(entry);
        }
        self.sort_entries();
    }

    pub fn remove(&mut self, source: &str, subsong: u16) -> bool {
        let old_len = self.entries.len();
        self.entries
            .retain(|entry| !same_track(&entry.source, entry.subsong, source, subsong));
        old_len != self.entries.len()
    }

    /// Merges by track/subsong, appending distinct imported comments to the
    /// existing entry rather than creating duplicate records.
    pub fn merge(&mut self, imported: Self) -> usize {
        let mut changed = 0;
        for incoming in imported.entries {
            if let Some(existing) = self.entries.iter_mut().find(|entry| {
                same_track(
                    &entry.source,
                    entry.subsong,
                    &incoming.source,
                    incoming.subsong,
                )
            }) {
                let incoming_comment = incoming.comment.trim();
                let already_present = existing
                    .comment
                    .split("\n\n")
                    .any(|note| note.trim() == incoming_comment);
                if !incoming_comment.is_empty() && !already_present {
                    if !existing.comment.trim().is_empty() {
                        existing.comment.push_str("\n\n");
                    }
                    existing.comment.push_str(incoming_comment);
                    existing.updated_at = incoming.updated_at.or(Some(incoming.created_at));
                    changed += 1;
                }
            } else {
                self.entries.push(incoming);
                changed += 1;
            }
        }
        self.sort_entries();
        changed
    }

    fn sort_entries(&mut self) {
        self.entries.sort_by(|a, b| {
            normalized_source(&a.source)
                .cmp(&normalized_source(&b.source))
                .then_with(|| a.subsong.cmp(&b.subsong))
        });
    }

    pub fn to_text(&self) -> String {
        let mut output = String::new();
        for entry in &self.entries {
            output.push_str(&format!(
                "{} (subsong {})\nCreated: {}\n{}\n\n",
                entry.source,
                entry.subsong,
                entry.formatted_created_at(),
                entry.comment
            ));
        }
        output
    }

    pub fn to_markdown(&self) -> String {
        let mut output = String::from("# MySTIL notes\n\n");
        for entry in &self.entries {
            output.push_str(&format!(
                "## {} - subsong {}\n\n- Created: {}\n\n{}\n\n",
                entry.source,
                entry.subsong,
                entry.formatted_created_at(),
                entry.comment
            ));
        }
        output
    }
}

pub fn same_track(a_source: &str, a_subsong: u16, b_source: &str, b_subsong: u16) -> bool {
    a_subsong == b_subsong && normalized_source(a_source) == normalized_source(b_source)
}

fn normalized_source(source: &str) -> String {
    let normalized = source.trim().replace('\\', "/");
    let is_windows_path =
        normalized.as_bytes().get(1) == Some(&b':') || source.starts_with("\\\\") || cfg!(windows);
    if is_windows_path {
        normalized.to_lowercase()
    } else {
        normalized
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimestampMarker {
    pub start: usize,
    pub end: usize,
    pub seconds: u64,
}

/// Finds `[mm:ss]` markers suitable for turning into seek links.
pub fn timestamp_markers(text: &str) -> Vec<TimestampMarker> {
    let mut markers = Vec::new();
    let mut offset = 0;
    while let Some(open_rel) = text[offset..].find('[') {
        let start = offset + open_rel;
        let Some(close_rel) = text[start + 1..].find(']') else {
            break;
        };
        let end = start + 1 + close_rel + 1;
        let value = &text[start + 1..end - 1];
        if let Some((minutes, seconds)) = value.split_once(':')
            && !minutes.is_empty()
            && !seconds.is_empty()
            && minutes.bytes().all(|byte| byte.is_ascii_digit())
            && seconds.bytes().all(|byte| byte.is_ascii_digit())
            && let (Ok(minutes), Ok(seconds)) = (minutes.parse::<u64>(), seconds.parse::<u64>())
            && seconds < 60
            && let Some(total) = minutes.checked_mul(60).and_then(|m| m.checked_add(seconds))
        {
            markers.push(TimestampMarker {
                start,
                end,
                seconds: total,
            });
        }
        offset = end;
    }
    markers
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(source: &str, subsong: u16, comment: &str) -> MyStilEntry {
        MyStilEntry {
            source: source.to_string(),
            subsong,
            comment: comment.to_string(),
            created_at: "2026-01-02T03:04:05+00:00".to_string(),
            updated_at: None,
        }
    }

    #[test]
    fn upsert_uses_source_and_subsong_as_the_unique_key() {
        let mut notes = MyStil::default();
        notes.upsert(entry("C:\\SID\\Tune.sid", 1, "first"));
        notes.upsert(entry("c:/sid/tune.sid", 1, "edited"));
        notes.upsert(entry("c:/sid/tune.sid", 2, "another subsong"));

        assert_eq!(notes.entries.len(), 2);
        assert_eq!(notes.find("C:/SID/TUNE.SID", 1).unwrap().comment, "edited");
    }

    #[test]
    fn merge_appends_unique_comments_without_duplicate_tracks() {
        let mut local = MyStil::default();
        local.upsert(entry("/music/tune.sid", 1, "A note"));
        let imported = MyStil {
            version: 1,
            entries: vec![
                entry("\\music\\tune.sid", 1, "Imported note"),
                entry("/music/other.sid", 1, "Other tune"),
            ],
        };

        assert_eq!(local.merge(imported), 2);
        assert_eq!(local.entries.len(), 2);
        assert!(
            local
                .find("/music/tune.sid", 1)
                .unwrap()
                .comment
                .contains("Imported note")
        );
    }

    #[test]
    fn timestamp_parser_ignores_invalid_seconds() {
        let markers = timestamp_markers("Intro [00:25], bad [1:60], then [01:24]");
        assert_eq!(
            markers
                .iter()
                .map(|marker| marker.seconds)
                .collect::<Vec<_>>(),
            vec![25, 84]
        );
        assert_eq!(
            &"Intro [00:25], bad [1:60], then [01:24]"[markers[0].start..markers[0].end],
            "[00:25]"
        );
    }

    #[test]
    fn json_round_trip_preserves_note_and_creation_time() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory =
            std::env::temp_dir().join(format!("sidcraft-mystil-{}-{unique}", std::process::id()));
        let path = directory.join("MySTIL.json");
        let mut notes = MyStil::default();
        notes.upsert(entry("music/tune.sid", 3, "The filter sweep! [01:20]"));

        notes.save(&path).unwrap();
        let loaded = MyStil::load(&path).unwrap();
        assert_eq!(loaded.entries, notes.entries);
        assert!(!serde_json::to_string(&loaded)
            .unwrap()
            .contains("recorded_at_seconds"));
        assert_eq!(
            loaded.entries[0].formatted_created_at(),
            "2026-01-02, 03:04:05"
        );
        std::fs::remove_dir_all(directory).unwrap();
    }
}
