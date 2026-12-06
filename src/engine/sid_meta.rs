// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 Emarti

//! Header-only metadata index for a local HVSC folder.
//!
//! Random-list filters such as year, chip count, PSID/RSID and PAL/NTSC live
//! in the SID header. A remote mirror would require downloading every file to
//! answer them, so the index is only built when the active mirror is a local
//! folder. The result is cached next to the config file.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

const HEADER_BYTES: usize = 0x80;
const OFFSET_FLAGS: usize = 0x76;
const OFFSET_SECOND_SID: usize = 0x7A;
const OFFSET_THIRD_SID: usize = 0x7B;
const OFFSET_RELEASED: usize = 0x56;

/// Header facts used by the random-list filters.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SidMeta {
    #[serde(default)]
    pub year: Option<u16>,
    #[serde(default)]
    pub chips: u8,
    #[serde(default)]
    pub magic: String,
    #[serde(default)]
    pub pal: bool,
}

/// Path-indexed metadata for one local HVSC root.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SidMetaIndex {
    #[serde(default)]
    pub root: String,
    #[serde(default)]
    pub entries: HashMap<String, SidMeta>,
}

impl SidMetaIndex {
    /// Loads the cached index for `root`, or scans it once and caches the result.
    pub fn load_or_scan(root: &Path) -> io::Result<Self> {
        let root_key = root.to_string_lossy().replace('\\', "/");
        let cache = cache_path();
        if let Some(cache) = &cache
            && let Ok(content) = fs::read_to_string(cache)
            && let Ok(index) = serde_json::from_str::<Self>(&content)
            && index.root == root_key
            && !index.entries.is_empty()
        {
            return Ok(index);
        }

        let index = Self::scan(root)?;
        if let Some(cache) = cache
            && let Some(parent) = cache.parent()
        {
            let _ = fs::create_dir_all(parent);
            if let Ok(content) = serde_json::to_string(&index) {
                let _ = fs::write(cache, content);
            }
        }
        Ok(index)
    }

    /// Scans every `.sid` file below `root` without loading the payload.
    pub fn scan(root: &Path) -> io::Result<Self> {
        let mut entries = HashMap::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(directory) = stack.pop() {
            let read = match fs::read_dir(&directory) {
                Ok(read) => read,
                Err(_) => continue,
            };
            for entry in read.flatten() {
                let path = entry.path();
                let Ok(file_type) = entry.file_type() else {
                    continue;
                };
                if file_type.is_dir() {
                    stack.push(path);
                    continue;
                }
                if !path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("sid"))
                {
                    continue;
                }
                let key = relative_key(root, &path);
                if let Some(meta) = read_header(&path) {
                    entries.insert(key, meta);
                }
            }
        }
        Ok(Self {
            root: root.to_string_lossy().replace('\\', "/"),
            entries,
        })
    }

    pub fn get(&self, path: &str) -> Option<&SidMeta> {
        self.entries.get(path)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[allow(dead_code)] // public API; `len` is the preferred accessor
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

fn cache_path() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join("sidcraft").join("hvsc-meta.json"))
}

/// Normalises a file path into the HVSC-style `/MUSICIANS/.../Tune.sid` key.
fn relative_key(root: &Path, path: &Path) -> String {
    let relative = path.strip_prefix(root).unwrap_or(path);
    let text = relative.to_string_lossy().replace('\\', "/");
    if text.starts_with('/') {
        text
    } else {
        format!("/{text}")
    }
}

fn read_header(path: &Path) -> Option<SidMeta> {
    let mut file = fs::File::open(path).ok()?;
    let mut header = [0u8; HEADER_BYTES];
    let read = file.read(&mut header).ok()?;
    if read < 0x60 {
        return None;
    }
    let magic = String::from_utf8_lossy(&header[0..4]).to_string();
    if magic != "PSID" && magic != "RSID" {
        return None;
    }
    let version = u16::from_be_bytes([header[0x04], header[0x05]]);
    let flags = if version >= 2 && read > OFFSET_FLAGS + 1 {
        u16::from_be_bytes([header[OFFSET_FLAGS], header[OFFSET_FLAGS + 1]])
    } else {
        0
    };
    let pal = ((flags >> 2) & 0x03) != 2;
    let chips = chip_count(version, &header, read);
    let year = parse_year(&header[OFFSET_RELEASED..OFFSET_FLAGS.min(read)]);
    Some(SidMeta {
        year,
        chips,
        magic,
        pal,
    })
}

fn chip_count(version: u16, header: &[u8], read: usize) -> u8 {
    if version >= 5 && read > OFFSET_SECOND_SID {
        let count = header[OFFSET_SECOND_SID] & 0x0F;
        return count.clamp(1, 3);
    }
    if version >= 3 && read > OFFSET_SECOND_SID {
        let second = valid_sid_address(header[OFFSET_SECOND_SID]);
        if version >= 4 && read > OFFSET_THIRD_SID && valid_sid_address(header[OFFSET_THIRD_SID]) {
            return 3;
        }
        return if second { 2 } else { 1 };
    }
    1
}

fn valid_sid_address(byte: u8) -> bool {
    matches!(byte, 0x42..=0x7E | 0xE0..=0xFE) && byte % 2 == 0
}

/// Finds the first 4-digit year in the release string.
fn parse_year(bytes: &[u8]) -> Option<u16> {
    let mut digits = Vec::new();
    for &byte in bytes {
        if byte.is_ascii_digit() {
            digits.push(byte);
            if digits.len() == 4 {
                let text = std::str::from_utf8(&digits).ok()?;
                let year = text.parse::<u16>().ok()?;
                if (1970..=2035).contains(&year) {
                    return Some(year);
                }
                digits.clear();
            }
        } else {
            digits.clear();
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_year_from_release_string() {
        assert_eq!(parse_year(b"1990 Artist"), Some(1990));
        assert_eq!(parse_year(b"(c) 1987"), Some(1987));
        assert_eq!(parse_year(b"no year"), None);
    }

    #[test]
    fn normalises_relative_keys() {
        let root = Path::new("C:/HVSC/C64Music");
        let path = Path::new("C:/HVSC/C64Music/MUSICIANS/T/Tune.sid");
        assert_eq!(relative_key(root, path), "/MUSICIANS/T/Tune.sid");
    }
}
