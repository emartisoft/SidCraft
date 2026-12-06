// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 Emarti
//
// Portions derived from crabsid by Mikael Lund,
// Copyright (c) 2026 Mikael Lund, licensed under the MIT License.
// See licenses/MIT-crabsid.txt for the original license text.

use md5::{Digest, Md5};
use residfp::ChipModel;
use std::fs;
use std::io;
use std::path::Path;


/// Primary SID register base address on the C64 ($D400).
pub const PRIMARY_SID_ADDRESS: u16 = 0xD400;

// PSID/RSID header field offsets (big-endian format)
const HEADER_MIN_SIZE: usize = 0x76;
const OFFSET_VERSION: usize = 0x04;
const OFFSET_DATA: usize = 0x06;
const OFFSET_LOAD: usize = 0x08;
const OFFSET_INIT: usize = 0x0A;
const OFFSET_PLAY: usize = 0x0C;
const OFFSET_SONGS: usize = 0x0E;
const OFFSET_START: usize = 0x10;
const OFFSET_SPEED: usize = 0x12;
const OFFSET_NAME: usize = 0x16;
const OFFSET_AUTHOR: usize = 0x36;
const OFFSET_RELEASED: usize = 0x56;
const OFFSET_FLAGS: usize = 0x76;
const OFFSET_SECOND_SID: usize = 0x7A;
const OFFSET_THIRD_SID: usize = 0x7B;

/// Parsed PSID/RSID file containing a C64 SID tune.
///
/// The PSID format stores 6502 machine code along with metadata
/// (title, author, release info) and playback parameters.
#[derive(Debug, Clone)]
pub struct SidFile {
    /// File format identifier ("PSID" or "RSID"). Read by [`SidFile::is_interrupt_driven`].
    #[allow(dead_code)]
    pub magic: String,
    /// PSID version (1, 2, 3, or 4)
    pub version: u16,
    /// Offset to binary data in original file
    #[allow(dead_code)] // Parsed for completeness
    pub data_offset: u16,
    /// C64 memory address where data is loaded
    pub load_address: u16,
    /// Entry point for song initialization
    pub init_address: u16,
    /// Entry point called each frame during playback
    pub play_address: u16,
    /// Number of songs in the file
    pub songs: u16,
    /// Default song to play (1-indexed)
    pub start_song: u16,
    /// Per-song timing flags (bit set = CIA, clear = VBI)
    pub speed: u32,
    /// Song title from file header
    pub name: String,
    /// Composer/artist name
    pub author: String,
    /// Release year and publisher
    pub released: String,
    /// v2+ flags: video standard, SID model, etc.
    pub flags: u16,
    /// 6502 machine code and data
    pub data: Vec<u8>,
    /// MD5 hash of original file (for Songlengths lookup)
    pub md5: String,
    /// v3+ second SID address (e.g., $D420, $D500)
    pub second_sid_address: Option<u16>,
    /// v3+ third SID address
    pub third_sid_address: Option<u16>,
}

impl SidFile {
    /// Loads and parses a PSID/RSID file from disk.
    pub fn load<P: AsRef<Path>>(path: P) -> io::Result<Self> {
        let bytes = fs::read(path)?;
        Self::parse(&bytes)
    }

    /// Parses PSID/RSID data from a byte slice.
    pub fn parse(bytes: &[u8]) -> io::Result<Self> {
        if bytes.len() < HEADER_MIN_SIZE {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "File too small"));
        }

        // Compute MD5 hash of original file for Songlengths lookup
        let md5 = format!("{:x}", Md5::digest(bytes));

        let magic = String::from_utf8_lossy(&bytes[0..4]).to_string();
        if magic != "PSID" && magic != "RSID" {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Invalid magic: {magic}"),
            ));
        }

        let version = read_u16_be(&bytes[OFFSET_VERSION..]);
        let data_offset = read_u16_be(&bytes[OFFSET_DATA..]);
        let mut load_address = read_u16_be(&bytes[OFFSET_LOAD..]);
        let init_address = read_u16_be(&bytes[OFFSET_INIT..]);
        let play_address = read_u16_be(&bytes[OFFSET_PLAY..]);
        let songs = read_u16_be(&bytes[OFFSET_SONGS..]);
        let start_song = read_u16_be(&bytes[OFFSET_START..]);
        let speed = read_u32_be(&bytes[OFFSET_SPEED..]);

        let name = read_string(&bytes[OFFSET_NAME..OFFSET_AUTHOR]);
        let author = read_string(&bytes[OFFSET_AUTHOR..OFFSET_RELEASED]);
        let released = read_string(&bytes[OFFSET_RELEASED..OFFSET_FLAGS]);

        let flags = if version >= 2 && bytes.len() > OFFSET_FLAGS + 1 {
            read_u16_be(&bytes[OFFSET_FLAGS..])
        } else {
            0
        };

        // Multi-SID layout differs by version:
        // - v3/v4: +7A/+7B are the SID #2/#3 address bytes (v3 has no third SID).
        // - v5: the same offsets hold multiSidConfig/sidAddressConfigStart, and
        //   flag bits 6-9 describe panning instead of per-chip models.
        let (second_sid_address, third_sid_address) =
            if version >= 3 && bytes.len() > OFFSET_THIRD_SID {
                if version >= 5 {
                    parse_v5_sid_addresses(bytes[OFFSET_SECOND_SID], bytes[OFFSET_THIRD_SID])
                } else {
                    (
                        parse_sid_address(bytes[OFFSET_SECOND_SID]),
                        if version >= 4 {
                            parse_sid_address(bytes[OFFSET_THIRD_SID])
                        } else {
                            None
                        },
                    )
                }
            } else {
                (None, None)
            };

        let Some(data_slice) = bytes.get(data_offset as usize..) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Data offset beyond file",
            ));
        };
        let mut data = data_slice.to_vec();

        // PSID spec: load_address == 0 means the actual address is stored
        // in the first two bytes of the data section (little-endian C64 format)
        if load_address == 0 && data.len() >= 2 {
            load_address = u16::from_le_bytes([data[0], data[1]]);
            data.drain(..2);
        }

        Ok(Self {
            magic,
            version,
            data_offset,
            load_address,
            init_address,
            play_address,
            songs,
            start_song,
            speed,
            name,
            author,
            released,
            flags,
            data,
            md5,
            second_sid_address,
            third_sid_address,
        })
    }

    /// Returns true if the tune should use PAL timing (50Hz).
    ///
    /// Most European C64 software used PAL; NTSC (60Hz) was common in North America.
    /// Defaults to PAL for v1 files or when the flag indicates PAL-compatible.
    pub const fn is_pal(&self) -> bool {
        if self.version >= 2 {
            let video_standard = (self.flags >> 2) & 0x03;
            video_standard != 2 // Not NTSC-only
        } else {
            true // Default to PAL
        }
    }

    /// Returns true if the song uses CIA timer-based playback instead of VBI.
    ///
    /// Most tunes sync to the vertical blank interrupt (50/60Hz), but some
    /// use CIA timers for custom playback rates ("2x speed" tunes set this).
    #[allow(dead_code)] // Public API; player caches `speed` raw to avoid borrowing SidFile in load_song.
    pub const fn uses_cia_timing(&self, song: u16) -> bool {
        if song == 0 || song > 32 {
            return false;
        }
        (self.speed >> (song - 1)) & 1 != 0
    }

    /// Returns true if the tune is interrupt-driven (CIA1 IRQ or KERNAL-emulation).
    ///
    /// RSID files always set their own IRQ vector during init; PSID files with
    /// `play_address == 0` are the "PSID with KERNAL emulation" variant and use
    /// the same path. Either way, the player runs with no per-frame `JSR`.
    #[allow(dead_code)] // Public API kept for completeness
    pub fn is_interrupt_driven(&self) -> bool {
        self.magic == "RSID" || self.play_address == 0
    }

    /// Returns the number of SID chips used (1, 2, or 3).
    pub const fn sid_count(&self) -> usize {
        match (self.second_sid_address, self.third_sid_address) {
            (Some(_), Some(_)) => 3,
            (Some(_), None) => 2,
            _ => 1,
        }
    }

    /// Returns the PSID v5 panning hint for each chip, if the file provides one.
    ///
    /// Bits 6-7 select the layout and bits 8-9 the mode. The spec treats the
    /// result as a hint: players may ignore it and use their own stereo setup.
    /// Files before v5 have no panning information.
    pub fn panning_assignment(&self) -> Option<Vec<PanPosition>> {
        if self.version < 5 {
            return None;
        }
        let layout = ((self.flags >> 6) & 0x03) as u8;
        let mode = ((self.flags >> 8) & 0x03) as u8;
        Some(panning_for(self.sid_count(), layout, mode))
    }

    /// Returns the register base addresses for each SID, ordered by chip index.
    pub fn sid_addresses(&self) -> Vec<u16> {
        let mut addrs = vec![PRIMARY_SID_ADDRESS];
        addrs.extend(self.second_sid_address);
        addrs.extend(self.third_sid_address);
        addrs
    }

    /// Returns the preferred chip model per SID, applying `override_model` to all if given.
    ///
    /// Otherwise the header decides (PSID/RSID spec, `flags` at offset 0x76):
    /// - v2+: bits 4-5 give the first SID's model (`10` = 8580).
    /// - v3/v4: bits 6-7 hold the second SID's model and bits 8-9 the third
    ///   SID's model (v4 only); `00` means "same model as the first SID".
    /// - v5: bits 6-9 describe panning, so every chip uses bits 4-5.
    pub fn preferred_chip_models(&self, override_model: Option<ChipModel>) -> Vec<ChipModel> {
        (0..self.sid_count())
            .map(|i| override_model.unwrap_or_else(|| self.chip_model_for_sid(i)))
            .collect()
    }

    fn chip_model_for_sid(&self, index: usize) -> ChipModel {
        if self.version < 2 {
            return ChipModel::Mos6581;
        }
        if self.version >= 5 || index == 0 {
            return chip_model_from_bits((self.flags >> 4) & 0x03);
        }
        let model = (self.flags >> (4 + index * 2)) & 0x03;
        if model == 0 {
            // Unknown: the chip uses the first SID's model.
            self.chip_model_for_sid(0)
        } else {
            chip_model_from_bits(model)
        }
    }

    /// A minimal silent PSID stub used when the player has nothing to play.
    pub fn silent() -> Self {
        Self {
            magic: "PSID".to_string(),
            version: 2,
            data_offset: 0x7c,
            load_address: 0x1000,
            init_address: 0x1000,
            play_address: 0x1003,
            songs: 1,
            start_song: 1,
            speed: 0,
            name: String::new(),
            author: String::new(),
            released: String::new(),
            flags: 0,
            // Three RTS opcodes so init/play return immediately.
            data: vec![0x60, 0x60, 0x60],
            md5: String::new(),
            second_sid_address: None,
            third_sid_address: None,
        }
    }
}

/// Stereo position requested by a PSID v5 panning hint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanPosition {
    Left,
    Center,
    Right,
}

impl PanPosition {
    /// Equal-power stereo gains `(left, right)`.
    pub const fn gains(self) -> (f32, f32) {
        const HALF_SQRT_2: f32 = std::f32::consts::FRAC_1_SQRT_2;
        match self {
            Self::Left => (1.0, 0.0),
            Self::Center => (HALF_SQRT_2, HALF_SQRT_2),
            Self::Right => (0.0, 1.0),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Left => "L",
            Self::Center => "C",
            Self::Right => "R",
        }
    }
}

/// Computes the PSID v5 panning assignment for `count` chips.
///
/// `layout` is flag bits 6-7 and `mode` is bits 8-9. The tables follow the
/// official `SID_file_format.txt` description, including the Group and Spread
/// modes that matter for 1-15 chips.
pub fn panning_for(count: usize, layout: u8, mode: u8) -> Vec<PanPosition> {
    use PanPosition::{Center, Left, Right};

    let count = count.max(1);
    if count == 1 {
        return vec![Center];
    }

    let mut positions: Vec<PanPosition> = match layout & 0x03 {
        // Standard: alternate L/R starting with L.
        0 => (0..count)
            .map(|i| if i % 2 == 0 { Left } else { Right })
            .collect(),
        // L/C/R: repeat L, C, R.
        1 => (0..count)
            .map(|i| match i % 3 {
                0 => Left,
                1 => Center,
                _ => Right,
            })
            .collect(),
        // Center First: C-count chips in the centre, then alternate L/R.
        2 => {
            let centre = count - (count / 3) * 2;
            (0..count)
                .map(|i| {
                    if i < centre {
                        Center
                    } else if (i - centre) % 2 == 0 {
                        Left
                    } else {
                        Right
                    }
                })
                .collect()
        }
        // Fully Centered.
        _ => vec![Center; count],
    };

    match mode & 0x03 {
        // Direct: layout as-is.
        0 => {}
        // Reverse: mirror L/R; Center First also moves the centre to the end.
        1 => {
            for position in &mut positions {
                *position = match *position {
                    Left => Right,
                    Right => Left,
                    Center => Center,
                };
            }
            if layout & 0x03 == 2 {
                let centres = positions.iter().filter(|p| **p == Center).count();
                positions.retain(|p| *p != Center);
                positions.extend(std::iter::repeat_n(Center, centres));
            }
        }
        // Group: consecutive chips share a position.
        2 => {
            positions = match layout & 0x03 {
                0 => {
                    if count == 2 {
                        vec![Left, Right]
                    } else {
                        (0..count)
                            .map(|i| if (i / 2) % 2 == 0 { Left } else { Right })
                            .collect()
                    }
                }
                1 => {
                    if count == 2 {
                        vec![Left, Right]
                    } else {
                        let mut grouped = Vec::with_capacity(count);
                        let mut remaining = count;
                        while remaining > 0 {
                            let group = if remaining > 9 { 6 } else { remaining };
                            let left = (group + 1) / 3;
                            let right = (group + 1) / 3;
                            let centre = group - left - right;
                            grouped.extend(std::iter::repeat_n(Left, left));
                            grouped.extend(std::iter::repeat_n(Center, centre));
                            grouped.extend(std::iter::repeat_n(Right, right));
                            remaining -= group;
                        }
                        grouped
                    }
                }
                2 => {
                    let left = count / 3;
                    let right = count / 3;
                    let centre = count - left - right;
                    let mut grouped = vec![Center; centre];
                    match left {
                        0 => {}
                        1 => {
                            grouped.push(Left);
                            grouped.push(Right);
                        }
                        even if even % 2 == 0 => {
                            for pair in 0..(even / 2) {
                                let position = if pair % 2 == 0 { Left } else { Right };
                                grouped.extend(std::iter::repeat_n(position, 2));
                            }
                        }
                        odd => {
                            grouped.extend(std::iter::repeat_n(Left, 3));
                            grouped.extend(std::iter::repeat_n(Right, 3));
                            for pair in 0..((odd - 3) / 2) {
                                let position = if pair % 2 == 0 { Left } else { Right };
                                grouped.extend(std::iter::repeat_n(position, 2));
                            }
                        }
                    }
                    grouped
                }
                _ => vec![Center; count],
            };
        }
        // Spread: evenly distribute across the layout's positions.
        _ => {
            positions = match layout & 0x03 {
                0 => {
                    let left = (count + 1) / 2;
                    let right = count - left;
                    let mut spread = vec![Left; left];
                    spread.extend(std::iter::repeat_n(Right, right));
                    spread
                }
                1 => {
                    let left = count / 3;
                    let right = count / 3;
                    let centre = count - left - right;
                    let mut spread = vec![Left; left];
                    spread.extend(std::iter::repeat_n(Center, centre));
                    spread.extend(std::iter::repeat_n(Right, right));
                    spread
                }
                2 => {
                    // Centre First: centre chips first, then alternating L/R.
                    let centre = count - (count / 3) * 2;
                    let mut spread = vec![Center; centre];
                    let mut rest = count - centre;
                    let mut index = 0;
                    while rest > 0 {
                        let position = if index % 2 == 0 { Left } else { Right };
                        spread.push(position);
                        rest -= 1;
                        index += 1;
                    }
                    spread
                }
                _ => vec![Center; count],
            };
        }
    }

    positions
}

fn read_u16_be(bytes: &[u8]) -> u16 {
    u16::from_be_bytes([bytes[0], bytes[1]])
}

fn read_u32_be(bytes: &[u8]) -> u32 {
    u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

/// Parses a v3/v4 SID address byte: 0x42 -> $D420, anything invalid -> None.
///
/// The byte encodes (address - $D000) >> 4, so 0x42 means $D420. Only the
/// even values in $D420-$D7E0 and $DE00-$DFE0 are valid; any other value means
/// that the chip is absent (PSID spec).
fn parse_sid_address(byte: u8) -> Option<u16> {
    match byte {
        0x42..=0x7E | 0xE0..=0xFE if byte % 2 == 0 => Some(0xD000 | (u16::from(byte) << 4)),
        _ => None,
    }
}

/// Addresses of the second and third SID in a v5 file.
///
/// In v5, `multiSidConfig` (+7A) holds the chip count in bits 0-3 and the
/// address configuration in bits 4-7; `sidAddressConfigStart` (+7B) optionally
/// moves SID #2. Flag bits 6-9 describe panning and do not affect addresses.
/// Only the first two extra chips are returned: the player emulates at most
/// three SIDs.
fn parse_v5_sid_addresses(multi_sid_config: u8, config_start: u8) -> (Option<u16>, Option<u16>) {
    let count = usize::from(multi_sid_config & 0x0F);
    if count < 2 {
        return (None, None);
    }
    let (steps, default_start): (&[u32], u32) = match multi_sid_config >> 4 {
        0 => (&[0x20], 0xD420),
        1 => (&[0x40], 0xD440),
        2 => (&[0x80], 0xD480),
        3 => (&[0x100], 0xD500),
        4 => (&[0x20, 0x60], 0xD420),
        5 => (&[0x20, 0xE0], 0xD420),
        6 => (&[0x100, 0x300], 0xD500),
        _ => return (None, None), // reserved configuration
    };

    let mut addr = parse_sid_address(config_start).map_or(default_start, u32::from);
    let mut addresses = Vec::with_capacity(2);
    let mut step_index = 0;
    while addresses.len() + 1 < count && addresses.len() < 2 {
        addresses.push(addr as u16);
        let step = steps[step_index % steps.len()];
        step_index += 1;
        let next = addr + step;
        // A step leaving $D400-$D7E0 resumes in $DE00-$DFE0, keeping the
        // overshoot; a step leaving the second window ends the list.
        addr = if (0xD800..0xDE00).contains(&next) {
            0xDE00 + (next - 0xD800)
        } else {
            next
        };
        if addr > 0xDFE0 || (0xD800..0xDE00).contains(&addr) {
            break;
        }
    }
    (addresses.first().copied(), addresses.get(1).copied())
}

/// Converts the PSID `sidModel` bitfield (0 = unknown, 1 = 6581, 2 = 8580,
/// 3 = both). SidCraft uses the 6581 for "unknown" and "both".
fn chip_model_from_bits(bits: u16) -> ChipModel {
    if bits == 2 {
        ChipModel::Mos8580
    } else {
        ChipModel::Mos6581
    }
}

/// Reads a null-terminated Latin-1 string (ISO-8859-1, used in SID headers).
fn read_string(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    // Latin-1 maps directly to Unicode code points; trimming on the byte slice avoids
    // a second String allocation.
    bytes[..end]
        .trim_ascii()
        .iter()
        .map(|&b| b as char)
        .collect()
}


#[cfg(test)]
mod tests {
    use super::PanPosition::{Center as C, Left as L, Right as R};
    use super::panning_for;

    #[test]
    fn direct_layouts_match_spec() {
        assert_eq!(panning_for(3, 0, 0), vec![L, R, L]);
        assert_eq!(panning_for(3, 1, 0), vec![L, C, R]);
        assert_eq!(panning_for(3, 2, 0), vec![C, L, R]);
        assert_eq!(panning_for(3, 3, 0), vec![C, C, C]);
    }

    #[test]
    fn reverse_moves_center_first_centres_to_the_end() {
        assert_eq!(panning_for(3, 2, 1), vec![R, L, C]);
        assert_eq!(panning_for(2, 0, 1), vec![R, L]);
    }

    #[test]
    fn group_and_spread_match_small_configs() {
        assert_eq!(panning_for(3, 0, 2), vec![L, L, R]);
        assert_eq!(panning_for(3, 1, 2), vec![L, C, R]);
        assert_eq!(panning_for(3, 2, 2), vec![C, L, R]);
        assert_eq!(panning_for(3, 0, 3), vec![L, L, R]);
        assert_eq!(panning_for(2, 1, 3), vec![C, C]);
        assert_eq!(panning_for(3, 2, 3), vec![C, L, R]);
    }
}
