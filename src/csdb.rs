// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 Emarti

//! CSDb lookup for the releases that use a SID file from HVSC.
//!
//! CSDb protects its HTML pages with a browser challenge, so SidCraft uses the
//! public CSDb webservice for the SID entry and release list. The webservice is
//! requested with SidCraft's own user agent and the result is cached by the
//! caller where appropriate (artwork is cached on disk).

use quick_xml::Reader;
use quick_xml::events::Event;
use scraper::{Html, Selector};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::io::{Cursor, Read};
use std::path::PathBuf;
use std::time::Duration;

/// Base address used for every CSDb link shown in the dialog.
pub const CSDB_BASE: &str = "https://csdb.dk";

/// Search endpoint that resolves an HVSC path to its CSDb SID id.
const SEARCH_URL: &str = "https://csdb.dk/search/?seinsel=sids&search=";

/// XML endpoint that returns a CSDb SID entry and the releases using it.
const WEBSERVICE_URL: &str = "https://csdb.dk/webservice/?type=sid&id=";

/// CSDb's webservice asks clients to identify themselves with a program name
/// and a way to reach the author.
const USER_AGENT: &str = concat!(
    "SidCraft/",
    env!("CARGO_PKG_VERSION"),
    " (https://github.com/emartisoft/SidCraft; dtemarti@gmail.com)"
);

const MAX_SEARCH_BYTES: u64 = 4 * 1024 * 1024;
const MAX_XML_BYTES: u64 = 32 * 1024 * 1024;
const MAX_ARTWORK_BYTES: u64 = 10 * 1024 * 1024;
const MAX_ARTWORK_DIMENSION: u32 = 4096;

/// One row of CSDb's "Releases which use this SID" table.
///
/// The fields match the five CSV columns of the original helper: release link,
/// release name, group/scener link, group/scener name and the trailing info.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SidRelease {
    pub release_path: String,
    pub release: String,
    pub author_path: String,
    pub author: String,
    pub info: String,
}

/// Full CSDb URL for a relative link returned by [`fetch_releases`].
pub fn url_for(path: &str) -> String {
    let path = path.trim();
    if path.starts_with("http://") || path.starts_with("https://") {
        path.to_string()
    } else if path.starts_with('/') {
        format!("{CSDB_BASE}{path}")
    } else {
        format!("{CSDB_BASE}/{path}")
    }
}

/// Fetches the CSDb release list for `sid_path`.
pub fn fetch_releases(sid_path: &str) -> Result<Vec<SidRelease>, String> {
    let sid_id = resolve_sid_id(sid_path)?;
    // Depth 3 is needed for the group/scener names on each release.
    let xml = fetch_sid_xml(&sid_id, 3)?;
    let parsed = parse_sid_xml(&xml)?;
    Ok(parsed
        .releases
        .into_iter()
        .filter_map(XmlRelease::into_sid_release)
        .collect())
}

/// Looks up artwork by the SID file's stable content hash before using CSDb.
/// The hash cache lets the same tune use its artwork across local and remote
/// HVSC sources, including when no HVSC path is currently available offline.
pub fn fetch_artwork(
    sid_path: Option<&str>,
    sid_md5: &str,
) -> Result<Option<image::RgbaImage>, String> {
    let md5_cache_path = if sid_md5.is_empty() {
        None
    } else {
        Some(md5_artwork_cache_path(sid_md5)?)
    };
    if let Some(path) = md5_cache_path.as_ref()
        && let Some(image) = read_cached_artwork(path)
    {
        return Ok(Some(image));
    }

    let sid_cache_path = sid_path.map(sid_artwork_cache_path).transpose()?;
    if let Some(path) = sid_cache_path.as_ref()
        && let Some(image) = read_cached_artwork(path)
    {
        if let Some(md5_path) = md5_cache_path.as_ref() {
            fs::copy(path, md5_path)
                .map_err(|error| format!("Could not update CSDb SID artwork cache: {error}"))?;
        }
        return Ok(Some(image));
    }

    let Some(sid_path) = sid_path else {
        return Ok(None);
    };

    let sid_id = resolve_sid_id(sid_path)?;
    // Depth 2 is enough for each release's ScreenShot URL.
    let xml = fetch_sid_xml(&sid_id, 2)?;
    let parsed = parse_sid_xml(&xml)?;
    let Some(image_url) = parsed
        .releases
        .iter()
        .rev()
        .map(|release| release.screenshot.trim())
        .find(|url| !url.is_empty())
        .map(str::to_string)
    else {
        return Ok(None);
    };
    let Some(extension) = artwork_extension(&image_url) else {
        return Ok(None);
    };

    let cache_path = artwork_cache_path(&image_url, extension)?;
    let mut cache_paths = vec![cache_path.clone()];
    if extension != "png" {
        cache_paths.push(artwork_cache_path(&image_url, "png")?);
    }
    for path in cache_paths {
        if let Ok(bytes) = fs::read(path)
            && let Ok(image) = decode_artwork(&bytes)
        {
            if let Some(sid_cache_path) = sid_cache_path.as_ref() {
                fs::write(sid_cache_path, &bytes)
                    .map_err(|error| format!("Could not update CSDb SID artwork cache: {error}"))?;
            }
            if let Some(md5_cache_path) = md5_cache_path.as_ref() {
                fs::write(md5_cache_path, &bytes)
                    .map_err(|error| format!("Could not update CSDb SID artwork cache: {error}"))?;
            }
            return Ok(Some(image));
        }
    }

    let response = http_agent(5)
        .get(&image_url)
        .header("User-Agent", USER_AGENT)
        .call()
        .map_err(|error| csdb_http_error("CSDb release artwork request", error))?;
    let mut bytes = Vec::new();
    response
        .into_body()
        .into_reader()
        .take(MAX_ARTWORK_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("Could not read CSDb release artwork: {error}"))?;
    if bytes.len() as u64 > MAX_ARTWORK_BYTES {
        return Err("CSDb release artwork exceeds the 10 MiB limit".to_string());
    }
    let image = decode_artwork(&bytes)?;
    fs::write(&cache_path, &bytes)
        .map_err(|error| format!("Could not cache CSDb release artwork: {error}"))?;
    if let Some(sid_cache_path) = sid_cache_path.as_ref() {
        fs::write(sid_cache_path, &bytes)
            .map_err(|error| format!("Could not cache CSDb SID artwork: {error}"))?;
    }
    if let Some(md5_cache_path) = md5_cache_path.as_ref() {
        fs::write(md5_cache_path, &bytes)
            .map_err(|error| format!("Could not cache CSDb SID artwork: {error}"))?;
    }
    Ok(Some(image))
}

fn http_agent(max_redirects: u32) -> ureq::Agent {
    ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .timeout_per_read(Some(Duration::from_secs(20)))
            .max_redirects(max_redirects)
            .build(),
    )
}

fn csdb_http_error(context: &str, error: ureq::Error) -> String {
    match &error {
        ureq::Error::StatusCode(429) => {
            format!("{context}: CSDb is rate limiting requests, try again later")
        }
        ureq::Error::StatusCode(code) => format!("{context} failed (HTTP {code})"),
        _ => format!("{context} failed: {error}"),
    }
}

/// Resolves an HVSC path such as `/MUSICIANS/T/Tel_Jeroen/RoboCop_3.sid`
/// to its CSDb SID id using CSDb's search redirect.
fn resolve_sid_id(sid_path: &str) -> Result<String, String> {
    let url = format!("{SEARCH_URL}{}", encode_search_value(sid_path));
    let response = http_agent(0)
        .get(&url)
        .header("User-Agent", USER_AGENT)
        .call()
        .map_err(|error| csdb_http_error("CSDb search", error))?;
    let status = response.status().as_u16();
    if (300..400).contains(&status)
        && let Some(location) = response
            .headers()
            .get("location")
            .and_then(|value| value.to_str().ok())
        && let Some(id) = sid_id_from_path(location)
    {
        return Ok(id);
    }

    let mut html = String::new();
    response
        .into_body()
        .into_reader()
        .take(MAX_SEARCH_BYTES)
        .read_to_string(&mut html)
        .map_err(|error| format!("Could not read CSDb search response: {error}"))?;
    if html.contains("Making sure you're not a bot") {
        return Err("CSDb blocked the request with a browser verification page".to_string());
    }
    parse_search_result_id(&html, sid_path)
        .ok_or_else(|| format!("No CSDb SID entry was found for {sid_path}"))
}

/// Fetches the CSDb webservice XML for a SID entry.
fn fetch_sid_xml(sid_id: &str, depth: u8) -> Result<String, String> {
    let url = format!("{WEBSERVICE_URL}{sid_id}&depth={depth}");
    let response = http_agent(5)
        .get(&url)
        .header("User-Agent", USER_AGENT)
        .call()
        .map_err(|error| csdb_http_error("CSDb webservice request", error))?;
    let mut xml = String::new();
    response
        .into_body()
        .into_reader()
        .take(MAX_XML_BYTES + 1)
        .read_to_string(&mut xml)
        .map_err(|error| format!("Could not read CSDb webservice response: {error}"))?;
    if xml.len() as u64 > MAX_XML_BYTES {
        return Err("CSDb webservice response exceeds the 32 MiB limit".to_string());
    }
    if xml.contains("Making sure you're not a bot") {
        return Err("CSDb blocked the webservice request".to_string());
    }
    Ok(xml)
}

fn sid_id_from_path(path: &str) -> Option<String> {
    let (_, rest) = path.split_once("/sid/?id=")?;
    let id: String = rest
        .chars()
        .take_while(|character| character.is_ascii_digit())
        .collect();
    (!id.is_empty()).then_some(id)
}

fn sid_id_from_href(href: &str) -> Option<String> {
    let href = href.trim();
    let path = href
        .strip_prefix("https://csdb.dk")
        .or_else(|| href.strip_prefix("http://csdb.dk"))
        .unwrap_or(href);
    sid_id_from_path(path)
}

fn hvsc_path_from_href(href: &str) -> Option<&str> {
    let href = href.trim();
    let path = href.split_once("://").map(|(_, rest)| rest).unwrap_or(href);
    let path = match path.find('/') {
        Some(index) => &path[index..],
        None => path,
    };
    let path = path.split(['?', '#']).next().unwrap_or(path);
    path.to_ascii_lowercase().ends_with(".sid").then_some(path)
}

fn normalize_hvsc_path(path: &str) -> String {
    path.trim().trim_start_matches('/').to_ascii_lowercase()
}

/// Reads the SID id from a search result list when CSDb did not redirect.
fn parse_search_result_id(html: &str, sid_path: &str) -> Option<String> {
    let doc = Html::parse_document(html);
    let item_selector = Selector::parse("li").ok()?;
    let link_selector = Selector::parse("a").ok()?;
    let wanted = normalize_hvsc_path(sid_path);

    for item in doc.select(&item_selector) {
        let mut sid_id = None;
        let mut matches_path = false;
        for link in item.select(&link_selector) {
            let Some(href) = link.value().attr("href") else {
                continue;
            };
            if let Some(id) = sid_id_from_href(href) {
                sid_id.get_or_insert(id);
            }
            if let Some(path) = hvsc_path_from_href(href)
                && normalize_hvsc_path(path) == wanted
            {
                matches_path = true;
            }
        }
        if matches_path {
            return sid_id;
        }
    }
    None
}

#[derive(Clone, Debug, Default)]
struct XmlAuthor {
    path: String,
    name: String,
}

#[derive(Clone, Debug, Default)]
struct XmlRelease {
    id: String,
    name: String,
    kind: String,
    year: String,
    screenshot: String,
    author: Option<XmlAuthor>,
}

impl XmlRelease {
    fn into_sid_release(self) -> Option<SidRelease> {
        let id = self.id.trim();
        if id.is_empty() {
            return None;
        }
        let author = self.author.unwrap_or_default();
        Some(SidRelease {
            release_path: format!("/release/?id={id}"),
            release: self.name.trim().to_string(),
            author_path: author.path,
            author: author.name,
            info: release_info(&self.year, &self.kind),
        })
    }
}

fn release_info(year: &str, kind: &str) -> String {
    let kind = kind.trim();
    let kind = kind.strip_prefix("C64 ").unwrap_or(kind);
    let year = year.trim();
    match (year.is_empty(), kind.is_empty()) {
        (true, true) => String::new(),
        (false, true) => year.to_string(),
        (true, false) => kind.to_string(),
        (false, false) => format!("{year} {kind}"),
    }
}

#[derive(Debug, Default)]
struct ParsedSid {
    releases: Vec<XmlRelease>,
}

fn path_ends_with(path: &[Vec<u8>], suffix: &[&str]) -> bool {
    path.len() >= suffix.len()
        && path[path.len() - suffix.len()..]
            .iter()
            .zip(suffix)
            .all(|(part, expected)| part.as_slice() == expected.as_bytes())
}

/// Parses the SID webservice XML into its release list.
fn parse_sid_xml(xml: &str) -> Result<ParsedSid, String> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut path: Vec<Vec<u8>> = Vec::new();
    let mut releases = Vec::new();
    let mut current: Option<XmlRelease> = None;
    let mut author_depth: Option<usize> = None;
    let mut author_is_handle = false;

    loop {
        match reader.read_event() {
            Ok(Event::Start(element)) => {
                path.push(element.name().as_ref().to_vec());
                if path_ends_with(&path, &["UsedIn", "Release"]) {
                    current = Some(XmlRelease::default());
                    author_depth = None;
                    author_is_handle = false;
                } else if path_ends_with(&path, &["UsedIn", "Release", "ReleasedBy", "Group"])
                    || path_ends_with(&path, &["UsedIn", "Release", "ReleasedBy", "Handle"])
                {
                    if let Some(release) = current.as_mut()
                        && release.author.is_none()
                    {
                        release.author = Some(XmlAuthor::default());
                        author_depth = Some(path.len());
                        author_is_handle =
                            path.last().is_some_and(|name| name.as_slice() == b"Handle");
                    }
                }
            }
            Ok(Event::End(_)) => {
                if path_ends_with(&path, &["UsedIn", "Release"]) {
                    if let Some(release) = current.take() {
                        releases.push(release);
                    }
                    author_depth = None;
                } else if author_depth == Some(path.len())
                    && (path_ends_with(&path, &["ReleasedBy", "Group"])
                        || path_ends_with(&path, &["ReleasedBy", "Handle"]))
                {
                    author_depth = None;
                    author_is_handle = false;
                }
                path.pop();
            }
            Ok(Event::Text(text)) => {
                let decoded = text
                    .decode()
                    .map_err(|error| format!("Could not decode CSDb XML: {error}"))?;
                let unescaped = match quick_xml::escape::unescape(&decoded) {
                    Ok(value) => value,
                    Err(_) => decoded,
                };
                let value = unescaped.trim();
                if value.is_empty() {
                    continue;
                }
                let Some(release) = current.as_mut() else {
                    continue;
                };
                if path_ends_with(&path, &["UsedIn", "Release", "ID"]) {
                    release.id = value.to_string();
                } else if path_ends_with(&path, &["UsedIn", "Release", "Name"]) {
                    release.name = value.to_string();
                } else if path_ends_with(&path, &["UsedIn", "Release", "Type"]) {
                    release.kind = value.to_string();
                } else if path_ends_with(&path, &["UsedIn", "Release", "ReleaseYear"]) {
                    release.year = value.to_string();
                } else if path_ends_with(&path, &["UsedIn", "Release", "ScreenShot"]) {
                    release.screenshot = value.to_string();
                } else if let Some(author) = release.author.as_mut()
                    && author_depth.is_some_and(|depth| path.len() == depth + 1)
                {
                    let tag = path.last().map(Vec::as_slice).unwrap_or_default();
                    if author_is_handle {
                        if tag == b"ID" {
                            author.path = format!("/scener/?id={value}");
                        } else if tag == b"Handle" {
                            author.name = value.to_string();
                        }
                    } else if tag == b"ID" {
                        author.path = format!("/group/?id={value}");
                    } else if tag == b"Name" {
                        author.name = value.to_string();
                    }
                }
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(error) => {
                return Err(format!("Could not parse CSDb webservice XML: {error}"));
            }
        }
    }

    fill_author_names(&mut releases);
    Ok(ParsedSid { releases })
}

/// CSDb's webservice expands an author once and uses a short `<Group><ID>…`
/// or `<Handle><ID>…` reference for later releases by the same author.
fn fill_author_names(releases: &mut [XmlRelease]) {
    let mut group_names = HashMap::new();
    let mut scener_names = HashMap::new();
    for release in releases.iter() {
        let Some(author) = release.author.as_ref() else {
            continue;
        };
        if author.name.is_empty() {
            continue;
        }
        if let Some(id) = author.path.strip_prefix("/group/?id=") {
            group_names.insert(id.to_string(), author.name.clone());
        } else if let Some(id) = author.path.strip_prefix("/scener/?id=") {
            scener_names.insert(id.to_string(), author.name.clone());
        }
    }
    for release in releases.iter_mut() {
        let Some(author) = release.author.as_mut() else {
            continue;
        };
        if !author.name.is_empty() {
            continue;
        }
        if let Some(id) = author.path.strip_prefix("/group/?id=") {
            if let Some(name) = group_names.get(id) {
                author.name = name.clone();
            }
        } else if let Some(id) = author.path.strip_prefix("/scener/?id=")
            && let Some(name) = scener_names.get(id)
        {
            author.name = name.clone();
        }
    }
}

fn read_cached_artwork(path: &PathBuf) -> Option<image::RgbaImage> {
    fs::read(path)
        .ok()
        .and_then(|bytes| decode_artwork(&bytes).ok())
}

fn artwork_extension(image_url: &str) -> Option<&'static str> {
    let path = image_url.split(['?', '#']).next()?;
    let file_name = path.rsplit('/').next()?;
    match file_name.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
        "png" => Some("png"),
        "gif" => Some("gif"),
        _ => None,
    }
}

fn artwork_cache_path(image_url: &str, extension: &str) -> Result<PathBuf, String> {
    let cache_dir = artwork_cache_dir()?;
    let key = format!("{:x}", Sha256::digest(image_url.as_bytes()));
    Ok(cache_dir.join(format!("{key}.{extension}")))
}

fn sid_artwork_cache_path(sid_path: &str) -> Result<PathBuf, String> {
    artwork_cache_path_for_key("sid", sid_path)
}

fn md5_artwork_cache_path(sid_md5: &str) -> Result<PathBuf, String> {
    artwork_cache_path_for_key("md5", &sid_md5.to_ascii_lowercase())
}

fn artwork_cache_path_for_key(kind: &str, value: &str) -> Result<PathBuf, String> {
    let cache_dir = artwork_cache_dir()?;
    let key = format!("{:x}", Sha256::digest(value.as_bytes()));
    Ok(cache_dir.join(format!("{kind}-{key}.img")))
}

fn artwork_cache_dir() -> Result<PathBuf, String> {
    let cache_dir = dirs::cache_dir()
        .ok_or_else(|| "Could not locate the system cache directory".to_string())?
        .join("sidcraft")
        .join("csdb-artwork");
    fs::create_dir_all(&cache_dir)
        .map_err(|error| format!("Could not create artwork cache: {error}"))?;
    Ok(cache_dir)
}

fn decode_artwork(bytes: &[u8]) -> Result<image::RgbaImage, String> {
    let reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| format!("Could not identify CSDb release artwork: {error}"))?;
    let (width, height) = reader
        .into_dimensions()
        .map_err(|error| format!("Could not read CSDb artwork dimensions: {error}"))?;
    if width == 0 || height == 0 || width > MAX_ARTWORK_DIMENSION || height > MAX_ARTWORK_DIMENSION
    {
        return Err("CSDb release artwork has unsupported dimensions".to_string());
    }
    image::load_from_memory(bytes)
        .map(|image| image.to_rgba8())
        .map_err(|error| format!("Could not decode CSDb release artwork: {error}"))
}

/// Keeps path separators readable in the query while escaping other characters.
fn encode_search_value(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'_' | b'-' | b'.' | b'~' => {
                encoded.push(byte as char)
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_group_and_scener_rows_from_webservice_xml() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
            <CSDbData><SID><ID>28199</ID><HVSCPath>/MUSICIANS/T/Tel_Jeroen/RoboCop_3.sid</HVSCPath>
            <UsedIn>
              <Release>
                <ID>265267</ID>
                <Name>Ascraeus Crack Intro</Name>
                <Type>C64 Intro</Type>
                <ReleaseYear>2026</ReleaseYear>
                <ReleasedAt><Event><ID>367</ID><Name>Some Party</Name></Event></ReleasedAt>
                <ScreenShot>https://csdb.dk/gfx/releases/265000/265267.png</ScreenShot>
                <ReleasedBy><Group><ID>210</ID><Name>Ascraeus</Name></Group></ReleasedBy>
              </Release>
              <Release>
                <ID>227290</ID>
                <Name>Robocop 3 Preview</Name>
                <Type>C64 Music</Type>
                <ReleaseYear>1992</ReleaseYear>
                <ScreenShot>https://csdb.dk/gfx/releases/227000/227290.png</ScreenShot>
                <ReleasedBy><Handle><ID>1206</ID><Handle>PDB</Handle><Scener><ID>1194</ID></Scener></Handle></ReleasedBy>
              </Release>
            </UsedIn></SID></CSDbData>"#;

        let rows: Vec<SidRelease> = parse_sid_xml(xml)
            .unwrap()
            .releases
            .into_iter()
            .filter_map(XmlRelease::into_sid_release)
            .collect();
        assert_eq!(
            rows,
            vec![
                SidRelease {
                    release_path: "/release/?id=265267".to_string(),
                    release: "Ascraeus Crack Intro".to_string(),
                    author_path: "/group/?id=210".to_string(),
                    author: "Ascraeus".to_string(),
                    info: "2026 Intro".to_string(),
                },
                SidRelease {
                    release_path: "/release/?id=227290".to_string(),
                    release: "Robocop 3 Preview".to_string(),
                    author_path: "/scener/?id=1206".to_string(),
                    author: "PDB".to_string(),
                    info: "1992 Music".to_string(),
                },
            ]
        );
    }

    #[test]
    fn short_author_references_reuse_the_full_name() {
        let xml = r#"<CSDbData><SID><UsedIn>
            <Release><ID>1</ID><Name>First</Name>
                <ReleasedBy><Group><ID>210</ID><Name>Ascraeus</Name></Group></ReleasedBy>
            </Release>
            <Release><ID>2</ID><Name>Second</Name>
                <ReleasedBy><Group><ID>210</ID></Group></ReleasedBy>
            </Release>
            <Release><ID>3</ID><Name>Third</Name>
                <ReleasedBy><Handle><ID>1206</ID><Handle>PDB</Handle></Handle></ReleasedBy>
            </Release>
            <Release><ID>4</ID><Name>Fourth</Name>
                <ReleasedBy><Handle><ID>1206</ID></Handle></ReleasedBy>
            </Release>
        </UsedIn></SID></CSDbData>"#;
        let rows: Vec<SidRelease> = parse_sid_xml(xml)
            .unwrap()
            .releases
            .into_iter()
            .filter_map(XmlRelease::into_sid_release)
            .collect();
        assert_eq!(rows[1].author, "Ascraeus");
        assert_eq!(rows[1].author_path, "/group/?id=210");
        assert_eq!(rows[3].author, "PDB");
        assert_eq!(rows[3].author_path, "/scener/?id=1206");
    }

    #[test]
    fn reads_screenshots_without_release_details() {
        let xml = r#"<CSDbData><SID><UsedIn>
            <Release><ID>1</ID><Name>One</Name><ScreenShot>https://csdb.dk/gfx/releases/1/1.png</ScreenShot></Release>
            <Release><ID>2</ID><Name>Two</Name><ScreenShot>https://csdb.dk/gfx/releases/2/2.gif</ScreenShot></Release>
        </UsedIn></SID></CSDbData>"#;
        let parsed = parse_sid_xml(xml).unwrap();
        assert_eq!(parsed.releases.len(), 2);
        assert_eq!(
            parsed.releases[1].screenshot,
            "https://csdb.dk/gfx/releases/2/2.gif"
        );
    }

    #[test]
    fn extracts_sid_id_from_search_redirect() {
        assert_eq!(
            sid_id_from_path("https://csdb.dk/sid/?id=28199"),
            Some("28199".to_string())
        );
        assert_eq!(sid_id_from_path("/login.php"), None);
    }

    #[test]
    fn reads_sid_id_from_search_results_by_hvsc_path() {
        let html = r#"
            <ol>
              <li> <a href="https://hvsc.perff.dk/MUSICIANS/T/Tel_Jeroen/RoboCop_3.sid">Play</a><a href="/sid/?id=28199">RoboCop 3</a></li>
              <li> <a href="https://hvsc.perff.dk/MUSICIANS/P/Patfield_Kent/Robocop_3.sid">Play</a><a href="/sid/?id=58601">Robocop 3</a></li>
            </ol>
        "#;
        assert_eq!(
            parse_search_result_id(html, "/MUSICIANS/P/Patfield_Kent/Robocop_3.sid"),
            Some("58601".to_string())
        );
        assert_eq!(
            parse_search_result_id(html, "/MUSICIANS/Unknown/Nope.sid"),
            None
        );
    }

    #[test]
    fn urls_are_built_from_csdb_relative_links() {
        assert_eq!(
            url_for("/release/?id=265267"),
            "https://csdb.dk/release/?id=265267"
        );
        assert_eq!(
            url_for("/scener/?id=1206"),
            "https://csdb.dk/scener/?id=1206"
        );
    }

    #[test]
    fn artwork_cache_only_accepts_png_and_gif_urls() {
        assert_eq!(
            artwork_extension("https://csdb.dk/gfx/releases/11000/11066.png?size=large"),
            Some("png")
        );
        assert_eq!(
            artwork_extension("https://csdb.dk/gfx/releases/11000/11066.gif"),
            Some("gif")
        );
        assert_eq!(
            artwork_extension("https://csdb.dk/gfx/releases/11000/11066.jpg"),
            None
        );
    }

    #[test]
    fn md5_cache_is_used_without_an_hvsc_path_or_network() {
        let sid_md5 = format!("offline-cache-test-{}", std::process::id());
        let cache_path = md5_artwork_cache_path(&sid_md5).unwrap();
        let image = image::RgbaImage::from_pixel(1, 1, image::Rgba([1, 2, 3, 255]));
        let mut bytes = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        fs::write(&cache_path, bytes.into_inner()).unwrap();

        let cached = fetch_artwork(None, &sid_md5).unwrap().unwrap();
        let _ = fs::remove_file(cache_path);

        assert_eq!(cached.dimensions(), (1, 1));
    }
}
