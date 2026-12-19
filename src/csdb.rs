// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 Emarti

//! CSDb lookup for the releases that use a SID file from HVSC.
//!
//! The browser page is server-rendered, so the same table the original
//! chromiumoxide-based helper read can be fetched and parsed with `ureq` and
//! `scraper` without starting a second browser inside SidCraft.

use scraper::{ElementRef, Html, Selector, node::Node};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Cursor, Read};
use std::path::PathBuf;

/// Base address used for every CSDb link shown in the dialog.
pub const CSDB_BASE: &str = "https://csdb.dk";

/// Search endpoint that resolves an HVSC path to its CSDb SID entry.
const SEARCH_URL: &str = "https://csdb.dk/search/?seinsel=sids&search=";
const RELEASE_HTML_LIMIT: u64 = 2048;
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

/// Fetches the CSDb page for `sid_path` and parses its release table.
pub fn fetch_releases(sid_path: &str) -> Result<Vec<SidRelease>, String> {
    let url = format!("{SEARCH_URL}{}", encode_search_value(sid_path));
    let response = ureq::get(&url)
        .call()
        .map_err(|e| format!("CSDb request failed: {e}"))?;
    let mut html = String::new();
    response
        .into_body()
        .into_reader()
        .read_to_string(&mut html)
        .map_err(|e| format!("Could not read CSDb response: {e}"))?;
    parse_releases(&html)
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

    let releases = fetch_releases(sid_path)?;
    let Some(release) = releases.last() else {
        return Ok(None);
    };

    let release_url = url_for(&release.release_path);
    let response = ureq::get(&release_url)
        .call()
        .map_err(|error| format!("CSDb release page request failed: {error}"))?;
    let mut html = Vec::with_capacity(RELEASE_HTML_LIMIT as usize);
    response
        .into_body()
        .into_reader()
        .take(RELEASE_HTML_LIMIT)
        .read_to_end(&mut html)
        .map_err(|error| format!("Could not read CSDb release page: {error}"))?;
    let html = String::from_utf8_lossy(&html);
    let Some(image_url) = parse_og_image(&html) else {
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
                fs::write(sid_cache_path, &bytes).map_err(|error| {
                    format!("Could not update CSDb SID artwork cache: {error}")
                })?;
            }
            if let Some(md5_cache_path) = md5_cache_path.as_ref() {
                fs::write(md5_cache_path, &bytes).map_err(|error| {
                    format!("Could not update CSDb SID artwork cache: {error}")
                })?;
            }
            return Ok(Some(image));
        }
    }

    let response = ureq::get(&image_url)
        .call()
        .map_err(|error| format!("CSDb release artwork request failed: {error}"))?;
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

fn read_cached_artwork(path: &PathBuf) -> Option<image::RgbaImage> {
    fs::read(path)
        .ok()
        .and_then(|bytes| decode_artwork(&bytes).ok())
}

fn parse_og_image(html: &str) -> Option<String> {
    let doc = Html::parse_document(html);
    let selector = Selector::parse(r#"meta[property="og:image"]"#).ok()?;
    let image_url = doc
        .select(&selector)
        .find_map(|tag| tag.value().attr("content"))?
        .trim();
    let is_csdb_url = [
        "https://csdb.dk/",
        "https://www.csdb.dk/",
        "http://csdb.dk/",
        "http://www.csdb.dk/",
    ]
    .iter()
    .any(|prefix| image_url.starts_with(prefix));
    is_csdb_url.then(|| image_url.to_string())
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

/// Finds the first table after the "Releases which use this SID" heading.
fn find_releases_table(doc: &Html) -> Option<ElementRef<'_>> {
    let mut found_heading = false;
    for node in doc.root_element().descendants() {
        match node.value() {
            Node::Text(text) if text.contains("Releases which use this SID") => {
                found_heading = true;
            }
            Node::Element(element) if found_heading && element.name() == "table" => {
                return ElementRef::wrap(node);
            }
            _ => {}
        }
    }
    None
}

/// Normalizes a CSDb href to the `/release/?id=…` style used in the result.
fn csdb_suffix(href: &str) -> Option<String> {
    let href = href.trim();
    let path = href
        .strip_prefix("https://csdb.dk")
        .or_else(|| href.strip_prefix("http://csdb.dk"))
        .unwrap_or(href);
    let path = path.split('#').next().unwrap_or(path).to_string();
    if path.starts_with("/release/?id=")
        || path.starts_with("/group/?id=")
        || path.starts_with("/scener/?id=")
    {
        Some(path)
    } else {
        None
    }
}

fn text_of(element: &ElementRef<'_>) -> String {
    element.text().collect::<String>().trim().to_string()
}

/// Parses the release table from a CSDb SID page.
fn parse_releases(html: &str) -> Result<Vec<SidRelease>, String> {
    let doc = Html::parse_document(html);
    let table = find_releases_table(&doc)
        .ok_or_else(|| "'Releases which use this SID' table was not found".to_string())?;
    let tr_selector = Selector::parse("tr").expect("valid tr selector");
    let td_selector = Selector::parse("td").expect("valid td selector");
    let a_selector = Selector::parse("a").expect("valid a selector");

    let mut rows = Vec::new();
    for tr in table.select(&tr_selector) {
        let cells: Vec<ElementRef<'_>> = tr.select(&td_selector).collect();
        let Some(first) = cells.first() else {
            continue;
        };

        let mut release = None;
        let mut author = None;
        for anchor in first.select(&a_selector) {
            let Some(href) = anchor.value().attr("href") else {
                continue;
            };
            let Some(path) = csdb_suffix(href) else {
                continue;
            };
            if release.is_none() && path.starts_with("/release/?id=") {
                release = Some((anchor, path.clone()));
            }
            if author.is_none()
                && (path.starts_with("/group/?id=") || path.starts_with("/scener/?id="))
            {
                author = Some((anchor, path));
            }
        }
        let (Some((release_link, release_path)), Some((author_link, author_path))) =
            (release, author)
        else {
            continue;
        };

        rows.push(SidRelease {
            release_path,
            release: text_of(&release_link),
            author_path,
            author: text_of(&author_link),
            info: cells.get(2).map(text_of).unwrap_or_default(),
        });
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_group_and_scener_rows_in_table_order() {
        let html = r#"
            <b>Releases which use this SID :</b><br>
            <table>
              <tr>
                <td><a href="/release/download.php?id=1">DL</a><a href="/release/?id=265267">Ascraeus Crack Intro</a> by <a href="/group/?id=210"><font color="blue">Ascraeus</font></a></td>
                <td>&nbsp;...&nbsp;</td>
                <td><font size="1">2026 Intro</font></td>
              </tr>
              <tr>
                <td><a href="/release/?id=227290">Robocop 3 Preview</a> by <a href="/scener/?id=1206">PDB</a></td>
                <td>&nbsp;...&nbsp;</td>
                <td>1992 Music</td>
              </tr>
            </table>
        "#;

        let rows = parse_releases(html).unwrap();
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
    fn missing_table_is_reported() {
        let error = parse_releases("<p>no table here</p>").unwrap_err();
        assert!(error.contains("Releases which use this SID"));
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
    fn parses_supported_csdb_open_graph_images() {
        assert_eq!(
            parse_og_image(
                r#"<meta property="og:image" content="https://csdb.dk/gfx/releases/11000/11066.png" />"#
            ),
            Some("https://csdb.dk/gfx/releases/11000/11066.png".to_string())
        );
        assert_eq!(
            parse_og_image(
                r#"<meta property="og:image" content="https://csdb.dk/gfx/releases/11000/11066.gif" />"#
            ),
            Some("https://csdb.dk/gfx/releases/11000/11066.gif".to_string())
        );
        assert_eq!(
            parse_og_image(
                r#"<meta property="og:image" content="https://example.com/image.png" />"#
            ),
            None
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
