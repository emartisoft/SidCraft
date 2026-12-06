// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 Emarti

//! SID playroutine identification.
//!
//! The matcher implements the `sidid.cfg` format used by Cadaver's SIDId:
//! a player name line followed by one or more hexadecimal signatures. `??`
//! matches any byte, `AND` skips an arbitrary number of bytes before the next
//! token, and `END` terminates a signature. A player matches when any of its
//! signatures matches the SID payload.

use std::fs;
use std::path::Path;

/// Signatures bundled with SidCraft (see `assets/sidid-LICENSE.txt`).
const BUNDLED_CFG: &str = include_str!("../../assets/sidid.cfg");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Token {
    Byte(u8),
    Any,
    /// Skip an arbitrary number of bytes, then continue with the next token.
    Gap,
}

#[derive(Debug, Clone)]
struct PlayerSignature {
    name: String,
    patterns: Vec<Vec<Token>>,
}

/// Parsed signature database.
#[derive(Debug, Clone, Default)]
pub struct SidIdDb {
    players: Vec<PlayerSignature>,
}

impl SidIdDb {
    /// Loads the bundled signature table.
    pub fn bundled() -> Self {
        Self::parse(BUNDLED_CFG)
    }

    /// Loads a user/HVSC-provided `sidid.cfg`, falling back to the bundled set.
    pub fn load_best(hvsc_root: Option<&Path>) -> Self {
        let mut candidates = Vec::new();
        if let Some(root) = hvsc_root {
            candidates.push(root.join("DOCUMENTS").join("sidid.cfg"));
        }
        if let Some(config) = dirs::config_dir() {
            candidates.push(config.join("sidcraft").join("sidid.cfg"));
        }
        for path in candidates {
            if path.is_file() {
                if let Ok(content) = fs::read_to_string(&path) {
                    let db = Self::parse(&content);
                    if !db.players.is_empty() {
                        return db;
                    }
                }
            }
        }
        Self::bundled()
    }

    /// Parses a `sidid.cfg` document.
    pub fn parse(content: &str) -> Self {
        let mut players: Vec<PlayerSignature> = Vec::new();
        let mut current_pattern: Option<Vec<Token>> = None;

        for raw_line in content.lines() {
            let line = raw_line.trim();
            if line.is_empty() {
                continue;
            }
            if let Some(tokens) = parse_tokens(line) {
                let Some(player) = players.last_mut() else {
                    continue;
                };
                match current_pattern.as_mut() {
                    Some(pattern) => pattern.extend(tokens.0),
                    None => current_pattern = Some(tokens.0),
                }
                if tokens.1 {
                    if let Some(pattern) = current_pattern.take() {
                        if !pattern.is_empty() {
                            player.patterns.push(pattern);
                        }
                    }
                }
            } else {
                // A new player name closes any signature that was not ENDed.
                if let (Some(player), Some(pattern)) = (players.last_mut(), current_pattern.take())
                    && !pattern.is_empty()
                {
                    player.patterns.push(pattern);
                }
                players.push(PlayerSignature {
                    name: friendly_name(line),
                    patterns: Vec::new(),
                });
            }
        }
        if let (Some(player), Some(pattern)) = (players.last_mut(), current_pattern.take())
            && !pattern.is_empty()
        {
            player.patterns.push(pattern);
        }

        players.retain(|player| !player.patterns.is_empty());
        Self { players }
    }

    #[allow(dead_code)] // public API; the app resolves playroutines through `identify`
    pub fn is_empty(&self) -> bool {
        self.players.is_empty()
    }

    /// Returns the first matching playroutine name, in `sidid.cfg` order.
    ///
    /// `data` is the SID payload (the code loaded into C64 memory), not the
    /// file header; signatures only describe the player code.
    pub fn identify(&self, data: &[u8]) -> Option<String> {
        for player in &self.players {
            if player
                .patterns
                .iter()
                .any(|pattern| pattern_matches(data, pattern))
            {
                return Some(player.name.clone());
            }
        }
        None
    }

    /// Number of loaded signatures, used by tests and diagnostics.
    #[allow(dead_code)] // public API for diagnostics
    pub fn signature_count(&self) -> usize {
        self.players.len()
    }
}

/// Parses one signature line. Returns the tokens and whether the line ended a
/// signature. `None` means the line is a player name.
fn parse_tokens(line: &str) -> Option<(Vec<Token>, bool)> {
    let mut tokens = Vec::new();
    let mut ended = false;
    for part in line.split_whitespace() {
        if part.eq_ignore_ascii_case("END") {
            ended = true;
            continue;
        }
        if part.eq_ignore_ascii_case("AND") {
            tokens.push(Token::Gap);
            continue;
        }
        if part == "??" {
            tokens.push(Token::Any);
            continue;
        }
        if part.len() == 2 {
            if let Ok(byte) = u8::from_str_radix(part, 16) {
                tokens.push(Token::Byte(byte));
                continue;
            }
        }
        return None;
    }
    if tokens.is_empty() && !ended {
        return None;
    }
    Some((tokens, ended))
}

/// Strips the SIDId convention of wrapping sub-players in parentheses and
/// replaces underscores so the result can be shown directly in the inspector.
fn friendly_name(raw: &str) -> String {
    let trimmed = raw.trim();
    let trimmed = trimmed
        .strip_prefix('(')
        .and_then(|s| s.strip_suffix(')'))
        .unwrap_or(trimmed);
    trimmed.replace('_', " ")
}

/// Matches a signature anywhere in `data`, honouring `AND` gaps.
fn pattern_matches(data: &[u8], pattern: &[Token]) -> bool {
    let mut segments: Vec<&[Token]> = Vec::new();
    let mut start = 0;
    for (index, token) in pattern.iter().enumerate() {
        if *token == Token::Gap {
            if index > start {
                segments.push(&pattern[start..index]);
            }
            start = index + 1;
        }
    }
    if start < pattern.len() {
        segments.push(&pattern[start..]);
    }
    if segments.is_empty() {
        return false;
    }

    let mut position = 0;
    for segment in segments {
        let Some(found) = find_segment(data, position, segment) else {
            return false;
        };
        position = found + segment.len();
    }
    true
}

/// Finds `segment` at or after `from`.
fn find_segment(data: &[u8], from: usize, segment: &[Token]) -> Option<usize> {
    if segment.is_empty() {
        return Some(from);
    }
    if from >= data.len() || from + segment.len() > data.len() {
        return None;
    }
    let anchor = segment.iter().enumerate().find_map(|(offset, token)| {
        if let Token::Byte(byte) = *token {
            Some((offset, byte))
        } else {
            None
        }
    });
    let mut index = from;
    while index + segment.len() <= data.len() {
        if let Some((anchor_offset, byte)) = anchor {
            match data[index + anchor_offset..]
                .iter()
                .position(|&candidate| candidate == byte)
            {
                Some(offset) => index += offset,
                None => return None,
            }
            if index + segment.len() > data.len() {
                return None;
            }
        }
        if segment_match_at(data, index, segment) {
            return Some(index);
        }
        index += 1;
    }
    None
}

fn segment_match_at(data: &[u8], start: usize, segment: &[Token]) -> bool {
    for (offset, token) in segment.iter().enumerate() {
        let Some(&byte) = data.get(start + offset) else {
            return false;
        };
        if let Token::Byte(expected) = token
            && byte != *expected
        {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const CFG: &str = r#"
TestPlayer
A9 00 8D ?? ?? 60 END
AnotherPlayer
A9 01 AND 8D 18 D4 END
"#;

    #[test]
    fn parses_bundled_database() {
        let db = SidIdDb::bundled();
        assert!(db.signature_count() > 100);
        assert!(!db.is_empty());
    }

    #[test]
    fn matches_wildcards_and_gaps() {
        let db = SidIdDb::parse(CFG);
        assert_eq!(
            db.identify(&[0xEA, 0xA9, 0x00, 0x8D, 0x34, 0x12, 0x60]),
            Some("TestPlayer".to_string())
        );
        assert_eq!(
            db.identify(&[0xA9, 0x01, 0xAA, 0xBB, 0x8D, 0x18, 0xD4]),
            Some("AnotherPlayer".to_string())
        );
        assert_eq!(db.identify(&[0x00, 0x01, 0x02]), None);
    }

    #[test]
    fn friendly_names_strip_parentheses() {
        assert_eq!(friendly_name("(DMC_V4.x)"), "DMC V4.x");
        assert_eq!(friendly_name("GoatTracker_V2/Mini"), "GoatTracker V2/Mini");
    }
}
