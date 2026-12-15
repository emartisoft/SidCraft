// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 Emarti
//
// Portions derived from crabsid by Mikael Lund,
// Copyright (c) 2026 Mikael Lund, licensed under the MIT License.
// See licenses/MIT-crabsid.txt for the original license text.

//! HVSC (High Voltage SID Collection) browser with STIL metadata support.

use crate::engine::sid_file::SidFile;
use rand::seq::SliceRandom;
use sevenz_rust2::{Archive, decompress_file_with_extract_fn};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::hash::{Hash, Hasher};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

/// Fetches bytes from a URL (http/https), a `file://` URL or a plain local path.
///
/// Shared with the download buttons so a playlist entry can be saved as the
/// original SID file regardless of whether it came from disk or HVSC.
pub fn fetch_bytes(source: &str) -> io::Result<Vec<u8>> {
    if let Some(path) = source.strip_prefix("file://") {
        std::fs::read(Path::new(path))
    } else if source.starts_with("http://") || source.starts_with("https://") {
        let response = ureq::get(source)
            .call()
            .map_err(|e| io::Error::other(e.to_string()))?;
        let mut bytes = Vec::new();
        response.into_body().into_reader().read_to_end(&mut bytes)?;
        Ok(bytes)
    } else {
        std::fs::read(source)
    }
}

/// Latin-1 maps directly to Unicode code points (each byte == codepoint).
fn decode_latin1(bytes: &[u8]) -> String {
    if bytes.is_ascii() {
        // SAFETY: ASCII bytes are valid UTF-8.
        return unsafe { String::from_utf8_unchecked(bytes.to_vec()) };
    }
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        out.push(b as char);
    }
    out
}

/// Fetches text from a URL or local path, treating bytes as Latin-1.
fn fetch_latin1_text(url: &str) -> io::Result<String> {
    Ok(decode_latin1(&fetch_bytes(url)?))
}

/// Fetches text from a URL or local path as UTF-8.
fn fetch_text(url: &str) -> io::Result<String> {
    let bytes = fetch_bytes(url)?;
    String::from_utf8(bytes).map_err(|e| io::Error::other(e.to_string()))
}

/// Default HVSC mirror URL (also used for legacy playlist sources).
pub const DEFAULT_HVSC_URL: &str = "https://hvsc.brona.dk/HVSC/C64Music";
/// Second built-in mirror. Its `?dir=` parameter lists folders; raw files are
/// served from the same path without the query string.
pub const DEFAULT_HVSC_QUERY_URL: &str = "https://hvsc.sannic.nl/?dir=C64Music";

/// How a configured HVSC location has to be addressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HvscMirrorKind {
    /// Plain Apache-style directory listing over HTTP(S).
    Directory,
    /// Directory lister driven by a `?dir=` query parameter (e.g. SaNNiC).
    QueryDirectory,
    /// Local folder, stored as a `file://` URL or an absolute path.
    Local,
}

/// Classifies a configured location.
pub fn mirror_kind(location: &str) -> HvscMirrorKind {
    if location.starts_with("file://") || Path::new(location).is_absolute() {
        HvscMirrorKind::Local
    } else if location.contains("?dir=") {
        HvscMirrorKind::QueryDirectory
    } else {
        HvscMirrorKind::Directory
    }
}

/// Normalises a user-entered mirror location.
///
/// HTTP(S) URLs are kept as-is (minus trailing slashes). Local folders become
/// `file://` URLs with forward slashes so the existing fetch layer can read
/// them on every platform.
pub fn normalize_mirror_location(input: &str) -> String {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let trimmed = trimmed.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return trimmed.to_string();
    }
    if let Some(rest) = trimmed.strip_prefix("file://") {
        let path = rest.replace('\\', "/");
        return format!("file://{}", strip_windows_slash(&path));
    }
    if Path::new(trimmed).is_absolute() {
        return format!(
            "file://{}",
            strip_windows_slash(&trimmed.replace('\\', "/"))
        );
    }
    trimmed.to_string()
}

fn strip_windows_slash(path: &str) -> &str {
    if cfg!(windows) {
        path.trim_start_matches('/')
    } else {
        path
    }
}

/// Ensures an HVSC-relative path starts with exactly one slash.
fn normalized_hvsc_path(path: &str) -> String {
    if path.is_empty() {
        "/".to_string()
    } else {
        format!("/{}", path.trim_start_matches('/'))
    }
}

/// URL used to list a directory on the mirror.
///
/// Both supported HTTP mirror styles accept the HVSC path appended to the
/// configured location; for `?dir=` mirrors that extends the query value.
pub fn mirror_listing_url(location: &str, path: &str) -> String {
    format!(
        "{}{}",
        location.trim_end_matches('/'),
        normalized_hvsc_path(path)
    )
}

/// URL used to fetch a raw file (SID, STIL, Songlengths, release notes).
///
/// A `?dir=` lister only serves HTML for its query URLs, so raw files are
/// requested from the equivalent path on the same host.
pub fn mirror_resource_url(location: &str, path: &str) -> String {
    let path = normalized_hvsc_path(path);
    if let Some((prefix, directory)) = location.split_once("?dir=") {
        format!(
            "{}/{}{}",
            prefix.trim_end_matches('/'),
            directory.trim_matches('/'),
            path
        )
    } else {
        format!("{}{}", location.trim_end_matches('/'), path)
    }
}

/// Fetches the HVSC release number from `DOCUMENTS/hv_sids.txt`.
///
/// That file begins with a stub comment line and then a line such as
/// `Release 85`, which is the collection version shown in the browser title.
pub fn fetch_release(base_url: &str) -> io::Result<Option<u32>> {
    let url = mirror_resource_url(base_url, "/DOCUMENTS/hv_sids.txt");
    let content = fetch_text(&url)?;
    Ok(parse_release(&content))
}

/// Parses the release line, preferring the documented second line but falling
/// back to any `Release N` line if the file gains a header.
fn parse_release(content: &str) -> Option<u32> {
    let from_second_line = content
        .lines()
        .nth(1)
        .and_then(|line| line.trim().strip_prefix("Release"));
    let from_any_line = content
        .lines()
        .find_map(|line| line.trim().strip_prefix("Release"));
    from_second_line
        .or(from_any_line)
        .and_then(|rest| rest.trim().parse::<u32>().ok())
}

/// Hosts the complete HVSC release archives.
pub const HVSC_DOWNLOAD_BASE: &str = "https://hvsc.brona.dk/HVSC";

/// URL of the "all of them" archive for one HVSC release.
pub fn download_archive_url(release: u32) -> String {
    format!("{HVSC_DOWNLOAD_BASE}/HVSC_{release}-all-of-them.7z")
}

/// State of the Settings → HVSC mirrors download task.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HvscDownloadProgress {
    /// No HVSC download is active.
    Idle,
    /// The release number is being read from the active mirror.
    Resolving { source: String },
    /// The full `.7z` archive is being downloaded.
    Downloading {
        release: u32,
        url: String,
        bytes_done: u64,
        bytes_total: Option<u64>,
    },
    /// The archive is being unpacked beside the downloaded file.
    Extracting {
        release: u32,
        entries_done: usize,
        entries_total: usize,
        current: String,
    },
    /// The collection was unpacked and its C64Music folder is ready.
    Finished { release: u32, root: PathBuf },
    /// The download or extraction failed.
    Error(String),
}

/// Finds the `C64Music` folder created by the HVSC archive inside `folder`.
///
/// The archive's root entry is normally `C64Music`, but the check is
/// case-insensitive so archives extracted on case-sensitive systems also work.
pub fn hvsc_root_in(folder: &Path) -> Option<PathBuf> {
    // Prefer the folder the archive created. This also matters when the chosen
    // destination is itself named C64Music: the archive then adds another
    // C64Music folder inside it, and that inner folder is the collection.
    let nested = fs::read_dir(folder).ok()?.flatten().find_map(|entry| {
        let is_c64music = entry
            .file_name()
            .to_string_lossy()
            .eq_ignore_ascii_case("C64Music");
        (is_c64music && entry.path().is_dir()).then(|| entry.path())
    });
    if nested.is_some() {
        return nested;
    }
    folder
        .file_name()
        .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("C64Music"))
        .then(|| folder.to_path_buf())
}

/// Checks that the chosen HVSC destination exists and can be written to.
///
/// A uniquely named probe file catches read-only and missing folders before the
/// large archive download starts.
pub fn validate_hvsc_download_folder(path: &Path) -> Result<(), String> {
    if !path.is_dir() {
        return Err(format!(
            "The selected download folder does not exist: {}",
            path.display()
        ));
    }
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let probe = path.join(format!(
        ".sidcraft-write-test-{}-{nonce}",
        std::process::id()
    ));
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            Ok(())
        }
        Err(error) => Err(format!(
            "The selected download folder is not writable: {} ({error})",
            path.display()
        )),
    }
}

/// Returns the progress step (in tenths of a percent) used to throttle updates.
fn download_step(done: u64, total: Option<u64>) -> u64 {
    match total {
        Some(size) if size > 0 => done.saturating_mul(1000) / size,
        _ => done.saturating_mul(1000) / 1_048_576,
    }
}

/// Downloads one archive to a `.part` file and renames it when complete.
fn download_archive(
    url: &str,
    dest: &Path,
    release: u32,
    mut report: impl FnMut(HvscDownloadProgress),
) -> Result<(), String> {
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .user_agent(concat!("SidCraft/", env!("CARGO_PKG_VERSION")))
            .build(),
    );
    let response = agent
        .get(url)
        .call()
        .map_err(|error| format!("Download request failed: {error}"))?;
    let total = response
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok());
    let mut reader = response.into_body().into_reader();
    let mut tmp_name = dest.as_os_str().to_os_string();
    tmp_name.push(".part");
    let tmp = PathBuf::from(tmp_name);

    let result = (|| -> Result<u64, String> {
        let mut file = File::create(&tmp)
            .map_err(|error| format!("Could not create {}: {error}", tmp.display()))?;
        let mut buffer = vec![0u8; 256 * 1024];
        let mut done = 0u64;
        let mut last_step: Option<u64> = None;
        loop {
            let read = reader
                .read(&mut buffer)
                .map_err(|error| format!("Could not read the HVSC download: {error}"))?;
            if read == 0 {
                break;
            }
            file.write_all(&buffer[..read])
                .map_err(|error| format!("Could not write {}: {error}", tmp.display()))?;
            done += read as u64;
            let step = download_step(done, total);
            if Some(step) != last_step {
                last_step = Some(step);
                report(HvscDownloadProgress::Downloading {
                    release,
                    url: url.to_string(),
                    bytes_done: done,
                    bytes_total: total,
                });
            }
        }
        file.flush()
            .map_err(|error| format!("Could not flush {}: {error}", tmp.display()))?;
        Ok(done)
    })();

    let done = match result {
        Ok(done) => done,
        Err(error) => {
            let _ = fs::remove_file(&tmp);
            return Err(error);
        }
    };
    fs::rename(&tmp, dest)
        .map_err(|error| format!("Could not save {}: {error}", dest.display()))?;
    report(HvscDownloadProgress::Downloading {
        release,
        url: url.to_string(),
        bytes_done: done,
        bytes_total: Some(total.unwrap_or(done)),
    });
    Ok(())
}

/// Maps an archive entry to a path below `root`, rejecting traversal.
///
/// 7z archives created on Windows may use backslashes even when read on
/// another platform, so both separators are treated alike.
fn safe_archive_path(root: &Path, entry_name: &str) -> Option<PathBuf> {
    let entry_name = entry_name.replace('\\', "/");
    let relative = Path::new(&entry_name);
    if entry_name.is_empty()
        || relative
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return None;
    }
    Some(root.join(relative))
}

/// Extracts the HVSC archive into the folder that contains the download.
fn extract_archive(
    archive: &Path,
    folder: &Path,
    release: u32,
    mut report: impl FnMut(HvscDownloadProgress),
) -> Result<(), String> {
    let entries_total = Archive::open(archive)
        .map_err(|error| format!("Could not read {}: {error}", archive.display()))?
        .files
        .len();
    report(HvscDownloadProgress::Extracting {
        release,
        entries_done: 0,
        entries_total,
        current: String::new(),
    });

    let root = folder.to_path_buf();
    let mut done = 0usize;
    let mut last_step: Option<usize> = None;
    decompress_file_with_extract_fn(archive, folder, |entry, reader, _dest| {
        let path = safe_archive_path(&root, entry.name()).ok_or_else(|| {
            sevenz_rust2::Error::from(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Refusing unsafe HVSC path: {}", entry.name()),
            ))
        })?;
        if entry.is_directory() {
            fs::create_dir_all(&path).map_err(sevenz_rust2::Error::from)?;
        } else if entry.is_anti_item() {
            let _ = fs::remove_file(&path);
        } else {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(sevenz_rust2::Error::from)?;
            }
            let mut file = File::create(&path).map_err(sevenz_rust2::Error::from)?;
            io::copy(reader, &mut file).map_err(sevenz_rust2::Error::from)?;
        }
        done += 1;
        let step = if entries_total == 0 {
            0
        } else {
            done.saturating_mul(1000) / entries_total
        };
        if Some(step) != last_step || done == entries_total {
            last_step = Some(step);
            report(HvscDownloadProgress::Extracting {
                release,
                entries_done: done,
                entries_total,
                current: entry.name().to_string(),
            });
        }
        Ok(true)
    })
    .map_err(|error| format!("Could not extract {}: {error}", archive.display()))?;

    if entries_total == 0 {
        report(HvscDownloadProgress::Extracting {
            release,
            entries_done: 0,
            entries_total: 0,
            current: String::new(),
        });
    }
    Ok(())
}

/// Downloads and extracts the complete HVSC collection for `folder`.
///
/// The release number is read from the active mirror with
/// [`fetch_release`]; `fallback_release` is used when that file cannot be read
/// but the browser already knows the version. The archive is written to
/// `folder/HVSC_<release>-all-of-them.7z`, then unpacked beside it. The
/// `C64Music` folder created by the archive is returned in
/// [`HvscDownloadProgress::Finished`].
pub fn download_hvsc(
    base_url: &str,
    fallback_release: Option<u32>,
    folder: &Path,
    mut report: impl FnMut(HvscDownloadProgress),
) -> Result<(), String> {
    validate_hvsc_download_folder(folder)?;
    report(HvscDownloadProgress::Resolving {
        source: base_url.to_string(),
    });

    let release = match fetch_release(base_url) {
        Ok(Some(release)) => release,
        Ok(None) => fallback_release.ok_or_else(|| {
            format!(
                "Could not read the HVSC release number from {base_url}. Choose a mirror with DOCUMENTS/hv_sids.txt and try again."
            )
        })?,
        Err(error) => fallback_release.ok_or_else(|| {
            format!("Could not read the HVSC release number from {base_url}: {error}")
        })?,
    };
    let url = download_archive_url(release);
    let archive = folder.join(format!("HVSC_{release}-all-of-them.7z"));

    if archive.is_file() {
        let size = fs::metadata(&archive).map(|meta| meta.len()).unwrap_or(0);
        report(HvscDownloadProgress::Downloading {
            release,
            url: url.clone(),
            bytes_done: size,
            bytes_total: Some(size),
        });
    } else {
        download_archive(&url, &archive, release, &mut report)?;
    }

    extract_archive(&archive, folder, release, &mut report)?;
    let root = hvsc_root_in(folder).ok_or_else(|| {
        format!(
            "The HVSC archive was extracted, but no C64Music folder was found in {}.",
            folder.display()
        )
    })?;
    report(HvscDownloadProgress::Finished { release, root });
    Ok(())
}

/// Returns the cache directory for crabsid, creating it if needed.
fn cache_dir() -> Option<PathBuf> {
    let dir = dirs::cache_dir()?.join("crabsid");
    fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

/// Clears the HVSC cache files for every configured mirror.
#[allow(dead_code)] // kept for the remote-driven browser API
pub fn clear_cache() {
    let Some(dir) = cache_dir() else { return };
    for name in [StilDatabase::CACHE_NAME, SonglengthsDatabase::CACHE_NAME] {
        // Older SidCraft releases wrote one cache file without a mirror key.
        let _ = fs::remove_file(dir.join(name));
        if let Ok(entries) = fs::read_dir(&dir) {
            let prefix = format!("{name}.");
            for entry in entries.flatten() {
                if entry.file_name().to_string_lossy().starts_with(&prefix) {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
    }
}

/// Gives each mirror its own cache entry so switching mirrors cannot reuse
/// another collection's STIL or song lengths.
fn cache_file_name(base_url: &str, cache_name: &str) -> String {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    base_url.hash(&mut hasher);
    format!("{cache_name}.{:016x}", hasher.finish())
}

/// Reads cached file if present, otherwise fetches from URL and caches result.
fn fetch_with_cache(
    base_url: &str,
    url: &str,
    cache_name: &str,
    latin1: bool,
) -> io::Result<String> {
    let cache_path = cache_dir().map(|d| d.join(cache_file_name(base_url, cache_name)));

    if let Some(ref path) = cache_path {
        match fs::read_to_string(path) {
            Ok(content) => return Ok(content),
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }

    let content = if latin1 {
        fetch_latin1_text(url)?
    } else {
        fetch_text(url)?
    };

    if let Some(path) = cache_path {
        let _ = fs::write(&path, &content);
    }

    Ok(content)
}

/// Metadata for a SID file from STIL.
#[derive(Debug, Clone, Default)]
pub struct StilEntry {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub comment: Option<String>,
}

/// Parsed STIL database mapping paths to metadata.
#[derive(Debug, Default, Clone)]
pub struct StilDatabase {
    entries: HashMap<String, StilEntry>,
}

impl StilDatabase {
    pub const CACHE_NAME: &'static str = "STIL.txt";

    /// Fetches and parses the STIL file from HVSC, using cache if available.
    pub fn fetch(base_url: &str) -> io::Result<Self> {
        let url = mirror_resource_url(base_url, &format!("/DOCUMENTS/{}", Self::CACHE_NAME));
        let content = fetch_with_cache(base_url, &url, Self::CACHE_NAME, true)?;
        Ok(Self::parse(&content))
    }

    fn parse(content: &str) -> Self {
        let mut entries = HashMap::new();
        let mut current_path: Option<String> = None;
        let mut current_entry = StilEntry::default();
        let mut in_comment = false;

        for line in content.lines() {
            if line.starts_with('/') && line.ends_with(".sid") {
                if let Some(path) = current_path.take() {
                    entries.insert(path, current_entry);
                }
                current_path = Some(line.to_string());
                current_entry = StilEntry::default();
                in_comment = false;
                continue;
            }

            let trimmed = line.trim_start();
            if let Some(rest) = trimmed.strip_prefix("TITLE:") {
                current_entry.title = Some(rest.trim().to_string());
                in_comment = false;
            } else if let Some(rest) = trimmed.strip_prefix("ARTIST:") {
                current_entry.artist = Some(rest.trim().to_string());
                in_comment = false;
            } else if let Some(rest) = trimmed.strip_prefix("AUTHOR:") {
                // STIL uses AUTHOR in some sections; keep it as artist when absent.
                if current_entry.artist.is_none() {
                    current_entry.artist = Some(rest.trim().to_string());
                }
                in_comment = false;
            } else if let Some(rest) = trimmed.strip_prefix("COMMENT:") {
                let value = rest.trim();
                match current_entry.comment.as_mut() {
                    Some(existing) if !existing.is_empty() => {
                        existing.push('\n');
                        existing.push_str(value);
                    }
                    _ => current_entry.comment = Some(value.to_string()),
                }
                in_comment = true;
            } else if let Some(rest) = trimmed.strip_prefix("NAME:") {
                if current_entry.title.is_none() {
                    current_entry.title = Some(rest.trim().to_string());
                }
                in_comment = false;
            } else if in_comment {
                // Continuation of a COMMENT field (indented text in STIL).
                let cont = line.trim();
                if cont.is_empty()
                    || cont.starts_with("BUG:")
                    || cont.starts_with("DESIGNATION:")
                    || cont.starts_with("ARTIST:")
                    || cont.starts_with("TITLE:")
                    || cont.starts_with("NAME:")
                    || cont.starts_with("AUTHOR:")
                    || cont.starts_with('#')
                    || cont.starts_with('(')
                {
                    // A blank line or a new tag/subsong marker ends the comment.
                    if cont.is_empty() || cont.starts_with('(') || cont.starts_with('#') {
                        in_comment = false;
                    }
                } else if let Some(existing) = current_entry.comment.as_mut() {
                    existing.push('\n');
                    existing.push_str(cont);
                }
            } else {
                // Non-comment lines end comment continuation mode.
                if trimmed.is_empty() {
                    in_comment = false;
                }
            }
        }

        if let Some(path) = current_path {
            entries.insert(path, current_entry);
        }

        Self { entries }
    }

    /// Returns the number of entries in the database.
    #[allow(dead_code)] // kept for the STIL index API
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns true if the database is empty.
    #[allow(dead_code)] // Required by clippy for len() method
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Looks up STIL info for a given HVSC path.
    pub fn get(&self, path: &str) -> Option<&StilEntry> {
        self.entries.get(path)
    }
}

/// Song lengths database mapping MD5 hashes to per-subsong durations.
#[derive(Debug, Default, Clone)]
pub struct SonglengthsDatabase {
    entries: HashMap<String, Vec<std::time::Duration>>,
    /// Every SID path listed in the file, in file order. The Songlengths file
    /// names all of HVSC, so this doubles as the list of tunes that exist.
    paths: Vec<String>,
}

impl SonglengthsDatabase {
    pub const CACHE_NAME: &'static str = "Songlengths.md5";

    /// Fetches and parses the Songlengths.md5 file from HVSC, using cache if available.
    pub fn fetch(base_url: &str) -> io::Result<Self> {
        let url = mirror_resource_url(base_url, &format!("/DOCUMENTS/{}", Self::CACHE_NAME));
        let content = fetch_with_cache(base_url, &url, Self::CACHE_NAME, false)?;
        Ok(Self::parse(&content))
    }

    fn parse(content: &str) -> Self {
        let mut entries = HashMap::new();
        let mut paths = Vec::new();
        for line in content.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('[') {
                continue;
            }
            // `; /MUSICIANS/S/Shogoon/No_Way_Out.sid` names the file the next
            // MD5 line belongs to; collect these to index the whole collection.
            if let Some(path) = line.strip_prefix(';') {
                let path = path.trim();
                if path.starts_with('/') && path.ends_with(".sid") {
                    paths.push(path.to_string());
                }
                continue;
            }
            // Format: <md5>=<time1> <time2> ...
            if let Some((hash, times)) = line.split_once('=') {
                let durations: Vec<std::time::Duration> = times
                    .split_whitespace()
                    .filter_map(parse_duration)
                    .collect();
                if !durations.is_empty() {
                    entries.insert(hash.to_lowercase(), durations);
                }
            }
        }
        Self { entries, paths }
    }

    /// Every SID path listed in the file.
    pub fn paths(&self) -> &[String] {
        &self.paths
    }

    /// Looks up song durations by MD5 hash. Expects lowercase hex (matches `SidFile::md5`).
    pub fn get(&self, md5: &str) -> Option<&[std::time::Duration]> {
        self.entries.get(md5).map(|v| v.as_slice())
    }

    /// Returns the number of entries in the database.
    #[allow(dead_code)] // May be useful for status display
    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

/// Parses duration string "mm:ss" or "mm:ss.mmm" into Duration.
fn parse_duration(s: &str) -> Option<std::time::Duration> {
    // Strip trailing attributes such as "(G)" or "(M)" that HVSC appends to durations.
    let s = s.split('(').next()?.trim();
    let (mins, rest) = s.split_once(':')?;
    let mins: u64 = mins.parse().ok()?;

    let (secs, millis) = if let Some((s, ms)) = rest.split_once('.') {
        let secs: u64 = s.parse().ok()?;
        let millis: u64 = ms.parse().ok()?;
        (secs, millis)
    } else {
        (rest.parse().ok()?, 0)
    };

    Some(std::time::Duration::from_millis(
        mins * 60_000 + secs * 1000 + millis,
    ))
}

/// An entry in the HVSC browser (directory or file).
#[derive(Debug, Clone)]
pub struct HvscEntry {
    /// Display name
    pub name: String,
    /// Full HVSC path (e.g., "/MUSICIANS/H/Hubbard_Rob/")
    pub path: String,
    /// True if this is a directory
    pub is_dir: bool,
}

#[allow(dead_code)] // kept as the entry-level HVSC API
impl HvscEntry {
    /// Returns the full URL for this entry.
    pub fn url(&self, base_url: &str) -> String {
        mirror_resource_url(base_url, &self.path)
    }

    /// Loads this entry as a SID file (only valid for files).
    pub fn load(&self, base_url: &str) -> io::Result<SidFile> {
        if self.is_dir {
            return Err(io::Error::other("Cannot load directory as SID file"));
        }
        let bytes = fetch_bytes(&self.url(base_url))?;
        SidFile::parse(&bytes)
    }
}

/// Top-level HVSC collections that can be sampled for a random playlist.
#[derive(Clone, Copy, Debug, Default)]
pub struct HvscCollectionFilter {
    pub demos: bool,
    pub games: bool,
    pub musicians: bool,
}

impl HvscCollectionFilter {
    /// True when at least one collection is selected.
    pub const fn any(self) -> bool {
        self.demos || self.games || self.musicians
    }

    /// True when `path` belongs to one of the selected collections.
    pub fn matches(self, path: &str) -> bool {
        let mut segments = path.split(['/', '\\']).filter(|s| !s.is_empty());
        segments.any(|seg| {
            (self.demos && seg.eq_ignore_ascii_case("DEMOS"))
                || (self.games && seg.eq_ignore_ascii_case("GAMES"))
                || (self.musicians && seg.eq_ignore_ascii_case("MUSICIANS"))
        })
    }
}

/// HVSC directory browser state.
#[derive(Clone)]
pub struct HvscBrowser {
    /// Base URL for HVSC mirror
    pub base_url: String,
    /// Current directory path
    pub current_path: String,
    /// Entries in current directory
    pub entries: Vec<HvscEntry>,
    /// Selected index
    pub selected: usize,
    /// STIL database for metadata
    pub stil: Option<Arc<StilDatabase>>,
    /// STIL loading error (persists across navigation)
    pub stil_error: Option<String>,
    /// Songlengths database for durations
    pub songlengths: Option<Arc<SonglengthsDatabase>>,
    /// HVSC release number from `DOCUMENTS/hv_sids.txt`, when available.
    pub release: Option<u32>,
    /// Lowercase "path\ntitle\nartist" haystack per SID, shared across clones.
    search_index: Arc<Vec<(String, String)>>,
    /// Loading state
    pub loading: bool,
    /// Error message if any
    pub error: Option<String>,
}

/// Normalizes search text: case-insensitive, and `_` in file names counts as a
/// space so "No Way Out" matches `No_Way_Out.sid`.
fn normalize_search_text(text: &str) -> String {
    text.to_lowercase().replace('_', " ")
}

/// Builds one lowercase haystack per SID: the path plus any STIL title and
/// artist. Songlengths lists every tune in the collection, while STIL only has
/// metadata for part of it, so the paths decide what is searchable and STIL
/// entries missing from Songlengths are added on top.
fn build_hvsc_search_index(
    songlengths: Option<&SonglengthsDatabase>,
    stil: Option<&StilDatabase>,
) -> Vec<(String, String)> {
    let cap = songlengths.map_or(0, |s| s.paths().len()) + stil.map_or(0, |s| s.entries.len() / 2);
    let mut index = Vec::with_capacity(cap);
    // Paths already indexed, so STIL entries for them are not added twice.
    let mut covered: HashSet<&str> = HashSet::with_capacity(cap);

    if let Some(songlengths) = songlengths {
        for path in songlengths.paths() {
            covered.insert(path.as_str());
            let entry = stil.and_then(|db| db.get(path));
            index.push((path.clone(), search_haystack(path, entry)));
        }
    }

    if let Some(stil) = stil {
        for (path, entry) in &stil.entries {
            if !covered.contains(path.as_str()) {
                index.push((path.clone(), search_haystack(path, Some(entry))));
            }
        }
    }

    index
}

/// Lowercase search text for one SID: path, then title and artist if known.
fn search_haystack(path: &str, entry: Option<&StilEntry>) -> String {
    let mut haystack = normalize_search_text(path);
    if let Some(entry) = entry {
        for value in [&entry.title, &entry.artist].into_iter().flatten() {
            haystack.push('\n');
            haystack.push_str(&normalize_search_text(value));
        }
    }
    haystack
}

/// True if `needle` starts a word (not just a substring of a longer one).
fn contains_at_word_start(haystack: &str, needle: &str) -> bool {
    let mut from = 0;
    while let Some(pos) = haystack[from..].find(needle) {
        let abs = from + pos;
        let starts_word = haystack[..abs]
            .chars()
            .next_back()
            .map_or(true, |c| !c.is_alphanumeric());
        if starts_word {
            return true;
        }
        from = abs + needle.len();
        if from >= haystack.len() {
            return false;
        }
    }
    false
}

/// Ranks a match: exact file names first, then names starting with the query,
/// then path matches, then title/artist mentions.
/// Score a search hit without allocating; `haystack`'s first line is already the normalized path.
fn search_score(haystack: &str, phrase: &str, tokens: &[String]) -> u32 {
    let mut score = 0;
    let norm_path = haystack.split('\n').next().unwrap_or(haystack);
    if let Some(stem) = norm_path.rsplit('/').next() {
        let stem = stem.strip_suffix(".sid").unwrap_or(stem);
        if stem == phrase {
            score += 1000;
        } else if stem.starts_with(phrase) {
            score += 500;
        }
    }
    if norm_path.contains(phrase) {
        score += 100;
    }
    if haystack.contains(phrase) {
        score += 50;
    }
    for token in tokens {
        if contains_at_word_start(haystack, token) {
            score += 10;
        }
    }
    score
}

/// Top-level HVSC categories shown when the browser is at "/".
fn root_entries() -> Vec<HvscEntry> {
    ["MUSICIANS", "GAMES", "DEMOS"]
        .into_iter()
        .map(|name| HvscEntry {
            name: name.to_string(),
            path: format!("/{name}/"),
            is_dir: true,
        })
        .collect()
}

impl HvscBrowser {
    /// Creates a new browser at the root level.
    pub fn new(base_url: &str) -> Self {
        let base_url = normalize_mirror_location(base_url);
        let base_url = if base_url.is_empty() {
            DEFAULT_HVSC_URL.to_string()
        } else {
            base_url
        };
        Self {
            base_url,
            current_path: "/".to_string(),
            entries: root_entries(),
            selected: 0,
            stil: None,
            stil_error: None,
            songlengths: None,
            release: None,
            search_index: Arc::new(Vec::new()),
            loading: false,
            error: None,
        }
    }

    /// Fetches the STIL and Songlengths databases and the release number.
    pub fn load_stil(&mut self) {
        // First-run fetch downloads ~10MB across two URLs; run them in parallel
        // with the tiny release file so startup does not wait three times.
        let base_url = self.base_url.as_str();
        let (stil_result, songlengths_result, release_result) = std::thread::scope(|s| {
            let stil = s.spawn(|| StilDatabase::fetch(base_url));
            let songlengths = s.spawn(|| SonglengthsDatabase::fetch(base_url));
            let release = s.spawn(|| fetch_release(base_url));
            (
                stil.join().expect("STIL thread"),
                songlengths.join().expect("Songlengths thread"),
                release.join().expect("HVSC release thread"),
            )
        });

        match stil_result {
            Ok(db) => self.stil = Some(Arc::new(db)),
            Err(e) => self.stil_error = Some(e.to_string()),
        }
        // Songlengths errors are silently ignored - we just fall back to playtime
        if let Ok(db) = songlengths_result {
            self.songlengths = Some(Arc::new(db));
        }
        // A missing release file simply leaves the title without a version.
        if let Ok(Some(version)) = release_result {
            self.release = Some(version);
        }
        self.rebuild_search_index();
    }

    /// Rebuilds the search index from the databases currently loaded.
    fn rebuild_search_index(&mut self) {
        self.search_index = Arc::new(build_hvsc_search_index(
            self.songlengths.as_deref(),
            self.stil.as_deref(),
        ));
    }

    /// Clears the HVSC cache and reloads STIL and Songlengths databases.
    #[allow(dead_code)] // kept for a future "refresh cache" command
    pub fn refresh_cache(&mut self) {
        clear_cache();
        self.stil = None;
        self.stil_error = None;
        self.songlengths = None;
        self.release = None;
        self.search_index = Arc::new(Vec::new());
        self.load_stil();
    }

    /// Returns STIL info for the selected entry if available.
    #[allow(dead_code)]
    pub fn selected_stil_info(&self) -> Option<&StilEntry> {
        let entry = self.entries.get(self.selected)?;
        if entry.is_dir {
            return None;
        }
        self.stil.as_ref()?.get(&entry.path)
    }

    /// Returns song duration for given MD5 and subsong (1-indexed), if available.
    pub fn song_duration(&self, md5: &str, subsong: u16) -> Option<std::time::Duration> {
        let durations = self.songlengths.as_ref()?.get(md5)?;
        // Subsongs are 1-indexed, array is 0-indexed.
        let duration = durations.get(subsong.saturating_sub(1) as usize).copied()?;
        // HVSC contains a few 00:00 entries. A zero deadline never satisfies the
        // player's end-of-track check, so surface/play those as one-second tunes.
        Some(duration.max(std::time::Duration::from_secs(1)))
    }

    /// Returns true if we can navigate up.
    pub fn can_go_up(&self) -> bool {
        self.current_path != "/"
    }

    /// Searches every SID in the collection by path, title, and artist.
    /// Underscores in file names count as spaces, and all query words must
    /// appear, so both "No Way Out" and "shogoon no way" find
    /// `/MUSICIANS/S/Shogoon/No_Way_Out.sid`. Exact name matches come first.
    pub fn search(&self, query: &str) -> io::Result<Vec<String>> {
        Ok(self.search_paths(query, Some(100)))
    }

    /// Searches the full index by path, title, and artist without a result cap.
    pub fn search_all(&self, query: &str) -> io::Result<Vec<String>> {
        Ok(self.search_paths(query, None))
    }

    fn search_paths(&self, query: &str, limit: Option<usize>) -> Vec<String> {
        let tokens: Vec<String> = query
            .split_whitespace()
            .map(normalize_search_text)
            .filter(|token| !token.is_empty())
            .collect();
        if tokens.is_empty() {
            return Vec::new();
        }
        let phrase = tokens.join(" ");

        let mut matches: Vec<(u32, &str)> = self
            .search_index
            .iter()
            .filter(|(_, haystack)| tokens.iter().all(|token| haystack.contains(token.as_str())))
            .map(|(path, haystack)| (search_score(haystack, &phrase, &tokens), path.as_str()))
            .collect();
        let cmp = |a: &(u32, &str), b: &(u32, &str)| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1));
        if let Some(limit) = limit.filter(|limit| matches.len() > *limit) {
            matches.select_nth_unstable_by(limit - 1, cmp);
            matches.truncate(limit);
        }
        matches.sort_by(cmp);

        matches
            .into_iter()
            .map(|(_, path)| path.to_string())
            .collect()
    }

    /// Number of indexed SID paths in the selected collections.
    pub fn collection_count(&self, collections: HvscCollectionFilter) -> usize {
        self.search_index
            .iter()
            .filter(|(path, _)| collections.matches(path))
            .count()
    }

    /// Picks up to `count` distinct SID paths from the selected collections.
    /// The index is already in memory, so this needs no network access.
    #[allow(dead_code)] // kept as the browser-level entry point; the filtered list lives in the app
    pub fn random_paths(&self, collections: HvscCollectionFilter, count: usize) -> Vec<String> {
        if !collections.any() || count == 0 {
            return Vec::new();
        }

        let mut pool: Vec<&str> = self
            .search_index
            .iter()
            .map(|(path, _)| path.as_str())
            .filter(|path| collections.matches(path))
            .collect();
        let take = count.min(pool.len());
        let mut rng = rand::rng();
        pool.shuffle(&mut rng);
        pool.into_iter().take(take).map(str::to_string).collect()
    }

    /// Iterates the indexed SID paths that belong to the selected collections.
    /// The random-list filters in the UI build on this without cloning the index.
    pub fn paths_in(&self, collections: HvscCollectionFilter) -> Vec<String> {
        self.search_index
            .iter()
            .map(|(path, _)| path.as_str())
            .filter(|path| collections.matches(path))
            .map(str::to_string)
            .collect()
    }

    /// URL used to store and fetch a raw file on the active mirror.
    pub fn resource_url(&self, path: &str) -> String {
        mirror_resource_url(&self.base_url, path)
    }

    /// Points the browser at a different mirror and drops stale derived state.
    /// The caller decides when to reload the metadata databases.
    pub fn set_mirror(&mut self, location: &str) {
        let location = normalize_mirror_location(location);
        if location.is_empty() || location == self.base_url {
            return;
        }
        self.base_url = location;
        self.current_path = "/".to_string();
        self.entries = root_entries();
        self.selected = 0;
        self.stil = None;
        self.stil_error = None;
        self.songlengths = None;
        self.release = None;
        self.search_index = Arc::new(Vec::new());
        self.error = None;
    }

    /// Fetches a specific entry as a SID file from HVSC.
    pub fn fetch_entry(&self, path: &str) -> io::Result<SidFile> {
        let url = self.resource_url(path);
        let bytes = fetch_bytes(&url)?;
        SidFile::parse(&bytes)
    }

    /// Lists entries in the current path.
    pub fn list(&self) -> io::Result<Vec<HvscEntry>> {
        fetch_directory(&self.base_url, &self.current_path)
    }

    #[allow(dead_code)] // kept for the keyboard-driven browser API
    pub fn enter(&mut self) -> Option<HvscEntry> {
        let entry = self.entries.get(self.selected)?.clone();

        if entry.is_dir {
            self.navigate_to(&entry.path);
            None
        } else {
            Some(entry)
        }
    }

    /// Go up one directory level.
    #[allow(dead_code)] // the shell computes the parent path itself
    pub fn go_up(&mut self) {
        if self.current_path == "/" {
            return;
        }

        // Remove trailing slash, find parent
        let path = self.current_path.trim_end_matches('/');
        if let Some(pos) = path.rfind('/') {
            let parent = if pos == 0 {
                "/".to_string()
            } else {
                format!("{}/", &path[..pos])
            };
            self.navigate_to(&parent);
        }
    }

    /// Navigate to a specific path.
    pub fn navigate_to(&mut self, path: &str) {
        if path == "/" {
            // Reset entries to root listing without losing the loaded databases.
            self.entries = root_entries();
            self.current_path = "/".to_string();
            self.selected = 0;
            self.error = None;
            return;
        }

        self.loading = true;
        self.error = None;

        match fetch_directory(&self.base_url, path) {
            Ok(entries) => {
                self.current_path = path.to_string();
                self.entries = entries;
                self.selected = 0;
            }
            Err(e) => {
                self.error = Some(e.to_string());
            }
        }

        self.loading = false;
    }

    #[allow(dead_code)] // kept for the keyboard-driven browser API
    pub fn select_next(&mut self) {
        if !self.entries.is_empty() {
            self.selected = (self.selected + 1).min(self.entries.len() - 1);
        }
    }

    #[allow(dead_code)] // kept for the keyboard-driven browser API
    pub fn select_prev(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    /// Returns the currently selected entry.
    #[allow(dead_code)]
    pub fn selected_entry(&self) -> Option<&HvscEntry> {
        self.entries.get(self.selected)
    }
}

/// Fetches and parses a directory listing from HVSC.
fn fetch_directory(base_url: &str, path: &str) -> io::Result<Vec<HvscEntry>> {
    match mirror_kind(base_url) {
        HvscMirrorKind::Local => {
            let base_path = base_url.strip_prefix("file://").unwrap_or(base_url);
            read_local_directory(base_path, path)
        }
        HvscMirrorKind::QueryDirectory => fetch_query_directory(base_url, path),
        HvscMirrorKind::Directory => fetch_http_directory(base_url, path),
    }
}

/// Reads a local directory and returns HVSC entries.
fn read_local_directory(base_path: &str, path: &str) -> io::Result<Vec<HvscEntry>> {
    let full_path = Path::new(base_path).join(path.trim_start_matches('/'));
    let mut entries: Vec<HvscEntry> = std::fs::read_dir(&full_path)?
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            let is_dir = e.file_type().ok()?.is_dir();

            if !is_browsable(is_dir, &name) {
                return None;
            }

            let entry_path = if is_dir {
                format!("{path}{name}/")
            } else {
                format!("{path}{name}")
            };

            Some(HvscEntry {
                name,
                path: entry_path,
                is_dir,
            })
        })
        .collect();

    sort_entries(&mut entries);
    Ok(entries)
}

/// Sorts entries with directories first, then case-insensitive alphabetical for browsing.
fn sort_entries(entries: &mut [HvscEntry]) {
    entries.sort_by(|a, b| {
        b.is_dir.cmp(&a.is_dir).then_with(|| {
            if a.name.is_ascii() && b.name.is_ascii() {
                a.name
                    .bytes()
                    .map(|c| c.to_ascii_lowercase())
                    .cmp(b.name.bytes().map(|c| c.to_ascii_lowercase()))
            } else {
                a.name.to_lowercase().cmp(&b.name.to_lowercase())
            }
        })
    });
}

/// Browser shows directories and `.sid` files only. HVSC's `DOCUMENTS/` and
/// `update/` directories are housekeeping, not browsable music.
fn is_browsable(is_dir: bool, name: &str) -> bool {
    if is_dir {
        !name.eq_ignore_ascii_case("DOCUMENTS") && !name.eq_ignore_ascii_case("update")
    } else {
        Path::new(name)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("sid"))
    }
}

/// Fetches and parses an Apache-style HTTP directory listing.
fn fetch_http_directory(base_url: &str, path: &str) -> io::Result<Vec<HvscEntry>> {
    let html = fetch_text(&mirror_listing_url(base_url, path))?;
    Ok(parse_directory_listing(&html, path))
}

/// Fetches and parses a `?dir=`-driven directory listing.
fn fetch_query_directory(base_url: &str, path: &str) -> io::Result<Vec<HvscEntry>> {
    let html = fetch_text(&mirror_listing_url(base_url, path))?;
    Ok(parse_query_directory_listing(&html, path))
}

/// Reads a quoted HTML attribute from a listing row.
fn attr_value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let mut search_from = 0;
    while let Some(pos) = line[search_from..].find(key) {
        let after_key = search_from + pos + key.len();
        if let Some(rest) = line[after_key..].strip_prefix("=\"") {
            let (value, _) = rest.split_once('"')?;
            return Some(value);
        }
        search_from = after_key;
    }
    None
}

/// Parses the SaNNiC-style `<li data-name="…" data-href="…">` listing.
fn parse_query_directory_listing(html: &str, base_path: &str) -> Vec<HvscEntry> {
    let mut entries: Vec<HvscEntry> = html
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            if !line.starts_with("<li data-name=") {
                return None;
            }
            let name = attr_value(line, "data-name")?;
            if name == ".." {
                return None;
            }
            let href = attr_value(line, "data-href")?;
            let is_dir = href.starts_with("?dir=");
            if !is_browsable(is_dir, name) {
                return None;
            }
            let entry_path = if is_dir {
                format!("{base_path}{name}/")
            } else {
                format!("{base_path}{name}")
            };
            Some(HvscEntry {
                name: name.to_string(),
                path: entry_path,
                is_dir,
            })
        })
        .collect();

    sort_entries(&mut entries);
    entries
}

/// Extracts href value from an HTML line, filtering navigation/special links.
fn extract_href(line: &str) -> Option<&str> {
    if line.contains("Parent Directory") {
        return None;
    }

    let (_, rest) = line.split_once("href=\"")?;
    let (href, _) = rest.split_once('"')?;

    // Apache listings include sort links and parent refs we don't want.
    let is_navigation =
        href.starts_with('?') || href.starts_with('/') || href.starts_with("http") || href == "../";

    if is_navigation { None } else { Some(href) }
}

/// Parses an Apache-style directory listing HTML.
fn parse_directory_listing(html: &str, base_path: &str) -> Vec<HvscEntry> {
    let mut entries: Vec<HvscEntry> = html
        .lines()
        .filter_map(|line| {
            let href = extract_href(line)?;
            let is_dir = href.ends_with('/');
            let name = href.trim_end_matches('/').to_string();

            if !is_browsable(is_dir, &name) {
                return None;
            }

            Some(HvscEntry {
                name,
                path: format!("{base_path}{href}"),
                is_dir,
            })
        })
        .collect();

    sort_entries(&mut entries);
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_search_returns_more_than_the_standard_result_cap() {
        let mut browser = HvscBrowser::new(DEFAULT_HVSC_URL);
        browser.search_index = Arc::new(
            (0..125)
                .map(|index| {
                    let path = format!("/MUSICIANS/A/Tune_{index}.sid");
                    (path.clone(), path.to_ascii_lowercase())
                })
                .collect(),
        );

        assert_eq!(browser.search("tune").unwrap().len(), 100);
        assert_eq!(browser.search_all("tune").unwrap().len(), 125);
    }

    #[test]
    fn zero_song_lengths_are_clamped_to_one_second() {
        let mut browser = HvscBrowser::new(DEFAULT_HVSC_URL);
        let mut database = SonglengthsDatabase::default();
        database.entries.insert(
            "abc123".to_string(),
            vec![
                std::time::Duration::ZERO,
                std::time::Duration::from_millis(500),
                std::time::Duration::from_secs(2),
            ],
        );
        browser.songlengths = Some(Arc::new(database));

        assert_eq!(
            browser.song_duration("abc123", 1),
            Some(std::time::Duration::from_secs(1))
        );
        assert_eq!(
            browser.song_duration("abc123", 2),
            Some(std::time::Duration::from_secs(1))
        );
        assert_eq!(
            browser.song_duration("abc123", 3),
            Some(std::time::Duration::from_secs(2))
        );
    }

    #[test]
    fn mirror_urls_handle_both_built_in_styles() {
        let path = "/MUSICIANS/A/A-Man/Angel.sid";
        assert_eq!(
            mirror_resource_url(DEFAULT_HVSC_URL, path),
            "https://hvsc.brona.dk/HVSC/C64Music/MUSICIANS/A/A-Man/Angel.sid"
        );
        assert_eq!(
            mirror_listing_url(DEFAULT_HVSC_URL, "/MUSICIANS/"),
            "https://hvsc.brona.dk/HVSC/C64Music/MUSICIANS/"
        );
        assert_eq!(
            mirror_resource_url(DEFAULT_HVSC_QUERY_URL, path),
            "https://hvsc.sannic.nl/C64Music/MUSICIANS/A/A-Man/Angel.sid"
        );
        assert_eq!(
            mirror_listing_url(DEFAULT_HVSC_QUERY_URL, "/MUSICIANS/"),
            "https://hvsc.sannic.nl/?dir=C64Music/MUSICIANS/"
        );
    }

    #[test]
    fn local_mirror_locations_are_normalised_to_file_urls() {
        let (input, expected) = if cfg!(windows) {
            (r"C:\HVSC\C64Music\", "file://C:/HVSC/C64Music")
        } else {
            ("/srv/HVSC/C64Music/", "file:///srv/HVSC/C64Music")
        };
        let location = normalize_mirror_location(input);
        assert_eq!(location, expected);
        assert_eq!(mirror_kind(&location), HvscMirrorKind::Local);
        assert_eq!(
            mirror_resource_url(&location, "/MUSICIANS/A/Angel.sid"),
            format!("{expected}/MUSICIANS/A/Angel.sid")
        );
    }

    #[test]
    fn query_style_listing_parser_reads_folders_and_sids() {
        let html = r#"
            <ul id="directory-listing">
              <li data-name=".." data-href="https://hvsc.sannic.nl/?dir=C64Music%2FMUSICIANS">
                <a href="https://hvsc.sannic.nl/?dir=C64Music%2FMUSICIANS" class="file-link" data-name="..">..</a>
              </li>
              <li data-name="A-Man" data-href="?dir=C64Music/MUSICIANS/A/A-Man">
                <a href="?dir=C64Music/MUSICIANS/A/A-Man" class="file-link" data-name="A-Man">A-Man</a>
              </li>
              <li data-name="Angel.sid" data-href="C64Music/MUSICIANS/A/Angel.sid">
                <a href="C64Music/MUSICIANS/A/Angel.sid" class="file-link" data-name="Angel.sid">Angel.sid</a>
              </li>
              <li data-name="Notes.txt" data-href="C64Music/MUSICIANS/A/Notes.txt">
                <a href="C64Music/MUSICIANS/A/Notes.txt" class="file-link" data-name="Notes.txt">Notes.txt</a>
              </li>
            </ul>
        "#;
        let entries = parse_query_directory_listing(html, "/MUSICIANS/A/");
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, "A-Man");
        assert!(entries[0].is_dir);
        assert_eq!(entries[0].path, "/MUSICIANS/A/A-Man/");
        assert_eq!(entries[1].name, "Angel.sid");
        assert!(!entries[1].is_dir);
        assert_eq!(entries[1].path, "/MUSICIANS/A/Angel.sid");
    }

    #[test]
    fn switching_mirror_resets_browser_state() {
        let mut browser = HvscBrowser::new(DEFAULT_HVSC_URL);
        browser.current_path = "/MUSICIANS/A/".to_string();
        browser.release = Some(85);
        browser.set_mirror(DEFAULT_HVSC_QUERY_URL);
        assert_eq!(browser.base_url, DEFAULT_HVSC_QUERY_URL);
        assert_eq!(browser.current_path, "/");
        assert_eq!(browser.release, None);
        assert_eq!(browser.entries.len(), 3);
    }

    #[test]
    fn local_mirror_root_can_browse_and_fetch_entries() {
        let root = std::env::temp_dir().join(format!(
            "sidcraft-hvsc-local-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let album = root.join("MUSICIANS/A");
        fs::create_dir_all(&album).unwrap();
        let sid_path = album.join("Tune.sid");
        fs::write(&sid_path, b"PSID local bytes").unwrap();

        let root_string = root.to_string_lossy().replace('\\', "/");
        let entries = read_local_directory(&root_string, "/MUSICIANS/A/").unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "Tune.sid");
        assert_eq!(entries[0].path, "/MUSICIANS/A/Tune.sid");

        let location = format!("file://{root_string}");
        let url = mirror_resource_url(&location, &entries[0].path);
        assert_eq!(fetch_bytes(&url).unwrap(), b"PSID local bytes");

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn hvsc_archive_url_uses_the_detected_release() {
        assert_eq!(
            download_archive_url(85),
            "https://hvsc.brona.dk/HVSC/HVSC_85-all-of-them.7z"
        );
    }

    #[test]
    fn extracted_hvsc_root_is_the_c64music_folder() {
        let root = std::env::temp_dir().join(format!(
            "sidcraft-hvsc-download-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(root.join("c64music/MUSICIANS")).unwrap();
        assert_eq!(hvsc_root_in(&root), Some(root.join("c64music")));
        // When the chosen folder is itself named C64Music, the archive adds a
        // second C64Music inside it; that inner folder is the collection.
        let outer = root.join("C64Music");
        fs::create_dir_all(outer.join("C64Music/MUSICIANS")).unwrap();
        assert_eq!(hvsc_root_in(&outer), Some(outer.join("C64Music")));
        assert!(validate_hvsc_download_folder(&root).is_ok());
        assert!(validate_hvsc_download_folder(&root.join("missing")).is_err());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn archive_paths_cannot_escape_the_download_folder() {
        let root = Path::new("C:/HVSC");
        assert_eq!(
            safe_archive_path(root, "C64Music/MUSICIANS/Tune.sid"),
            Some(root.join("C64Music/MUSICIANS/Tune.sid"))
        );
        assert_eq!(
            safe_archive_path(root, "C64Music\\MUSICIANS\\Tune.sid"),
            Some(root.join("C64Music/MUSICIANS/Tune.sid"))
        );
        assert!(safe_archive_path(root, "../outside.sid").is_none());
        assert!(safe_archive_path(root, "..\\outside.sid").is_none());
        assert!(safe_archive_path(root, "C64Music/../../outside.sid").is_none());
        assert!(safe_archive_path(root, "").is_none());
    }

    #[test]
    fn ppmd_hvsc_archive_extracts_to_a_c64music_root() {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/hvsc_ppmd.7z");
        let root = std::env::temp_dir().join(format!(
            "sidcraft-hvsc-ppmd-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();

        let mut events = Vec::new();
        extract_archive(&fixture, &root, 85, |event| events.push(event)).unwrap();

        let c64 = hvsc_root_in(&root).expect("C64Music folder");
        assert_eq!(c64, root.join("C64Music"));
        let release_text = fs::read_to_string(c64.join("DOCUMENTS/hv_sids.txt")).unwrap();
        assert_eq!(release_text, "# stub for old updaters\nRelease 85\n");
        assert_eq!(parse_release(&release_text), Some(85));
        assert_eq!(
            fs::read(c64.join("MUSICIANS/A/A-Man/Angel.sid")).unwrap(),
            b"PSID fixture bytes"
        );
        assert!(events.iter().any(|event| matches!(
            event,
            HvscDownloadProgress::Extracting {
                entries_done: 2,
                entries_total: 2,
                ..
            }
        )));

        fs::remove_dir_all(&root).unwrap();
    }
}
