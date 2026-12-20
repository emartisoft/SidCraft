// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 Emarti

//! Linux AppImage desktop integration.
//!
//! An AppImage is a single file, so GNOME/KDE cannot see the `.desktop` entry
//! and the hicolor icons stored inside the mounted image. Without a matching
//! user-level desktop entry the dock shows a generic icon and may refuse to
//! pin the window as a separate application.
//!
//! On every launch from an AppImage this module installs (or refreshes)
//! `~/.local/share/applications/sidcraft.desktop` with an `Exec=` pointing at
//! the AppImage, copies the bundled hicolor icons into
//! `~/.local/share/icons/hicolor`, and refreshes the desktop/icon caches when
//! something changed. Because the entry is rewritten when the AppImage moves,
//! an old stale `Exec=`/`TryExec=` path heals itself on the next launch.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Installs or updates the desktop entry and icons for the running AppImage.
///
/// Does nothing when SidCraft was not started from an AppImage. Failures are
/// non-fatal: the player still opens, just without desktop integration.
pub fn integrate_appimage() {
    if let Err(error) = try_integrate_appimage() {
        eprintln!("sidcraft: could not integrate AppImage with the desktop: {error}");
    }
}

fn try_integrate_appimage() -> io::Result<()> {
    let Some(appimage) = env::var_os("APPIMAGE").filter(|value| !value.is_empty()) else {
        return Ok(());
    };

    let appimage = PathBuf::from(appimage);
    let appimage = if appimage.is_absolute() {
        appimage
    } else {
        env::current_dir()?.join(appimage)
    };
    let appimage = fs::canonicalize(&appimage).unwrap_or(appimage);
    if !appimage.is_file() {
        return Ok(());
    }

    let data_home = dirs::data_dir()
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "could not determine the XDG data directory",
            )
        })?;

    let applications_dir = data_home.join("applications");
    let hicolor_dir = data_home.join("icons/hicolor");
    fs::create_dir_all(&applications_dir)?;
    fs::create_dir_all(&hicolor_dir)?;

    let desktop_path = applications_dir.join("sidcraft.desktop");
    let desktop = desktop_entry(&appimage);
    let desktop_changed = write_if_changed(&desktop_path, desktop.as_bytes(), 0o644)?;
    let icons_changed = install_icons(&hicolor_dir)?;

    if desktop_changed || icons_changed {
        refresh_caches(&applications_dir, &hicolor_dir);
    }

    Ok(())
}

/// Builds the desktop entry from the shared packaging template.
fn desktop_entry(appimage: &Path) -> String {
    let path = appimage.to_string_lossy();
    let exec = format!("Exec={} %F", quote_exec_argument(&path));
    let try_exec = format!("TryExec={}", escape_string_value(&path));

    let template = include_str!("../package/assets/sidcraft.desktop");
    let mut lines: Vec<String> = template
        .lines()
        .map(|line| {
            if line.starts_with("Exec=") {
                exec.clone()
            } else if line.starts_with("TryExec=") {
                try_exec.clone()
            } else {
                line.to_string()
            }
        })
        .collect();

    if !template.lines().any(|line| line.starts_with("TryExec=")) {
        let insert_at = lines
            .iter()
            .position(|line| line.starts_with("Exec="))
            .map_or(lines.len(), |index| index + 1);
        lines.insert(insert_at, try_exec);
    }

    let mut text = lines.join("\n");
    text.push('\n');
    text
}

/// Quotes a path for the `Exec=` key according to the Desktop Entry spec.
fn quote_exec_argument(argument: &str) -> String {
    let mut quoted = String::from("\"");
    for character in argument.chars() {
        match character {
            '%' => quoted.push_str("%%"),
            '\\' => quoted.push_str("\\\\"),
            '"' => quoted.push_str("\\\""),
            '`' => quoted.push_str("\\`"),
            '$' => quoted.push_str("\\$"),
            _ => quoted.push(character),
        }
    }
    quoted.push('"');
    quoted
}

/// Escapes a plain Desktop Entry string value (for example `TryExec=`).
fn escape_string_value(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            _ => escaped.push(character),
        }
    }
    escaped
}

/// Copies the hicolor icons bundled in the AppDir to the user's icon theme.
///
/// Falls back to the embedded PNG if the AppDir layout is unavailable (for
/// example when a launcher only sets `APPIMAGE`).
fn install_icons(hicolor_dir: &Path) -> io::Result<bool> {
    let mut changed = false;
    let mut copied_bundled = false;

    if let Some(appdir) = env::var_os("APPDIR") {
        let source_dir = PathBuf::from(appdir).join("usr/share/icons/hicolor");
        if let Ok(entries) = fs::read_dir(&source_dir) {
            for entry in entries.flatten() {
                if !entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
                    continue;
                }
                let source = entry.path().join("apps/sidcraft.png");
                let Ok(bytes) = fs::read(&source) else {
                    continue;
                };
                let destination = hicolor_dir
                    .join(entry.file_name())
                    .join("apps/sidcraft.png");
                if write_if_changed(&destination, &bytes, 0o644)? {
                    changed = true;
                }
                copied_bundled = true;
            }
        }
    }

    if !copied_bundled {
        let destination = hicolor_dir.join("256x256/apps/sidcraft.png");
        if write_if_changed(&destination, crate::app_icon::ICON_PNG, 0o644)? {
            changed = true;
        }
    }

    Ok(changed)
}

/// Writes `data` atomically, but only when the file's content differs.
fn write_if_changed(path: &Path, data: &[u8], mode: u32) -> io::Result<bool> {
    use std::os::unix::fs::PermissionsExt;

    if fs::read(path)
        .map(|existing| existing == data)
        .unwrap_or(false)
    {
        return Ok(false);
    }

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "sidcraft".to_string());
    let temporary = path.with_file_name(format!(".{name}.tmp-{}", std::process::id()));

    fs::write(&temporary, data)?;
    fs::set_permissions(&temporary, fs::Permissions::from_mode(mode))?;
    if let Err(error) = fs::rename(&temporary, path) {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }

    Ok(true)
}

/// Refreshes the freedesktop caches so the desktop notices new entries/icons.
///
/// Both helpers are optional; desktop environments also watch the directories,
/// so missing tools are not an error.
fn refresh_caches(applications_dir: &Path, hicolor_dir: &Path) {
    let _ = Command::new("update-desktop-database")
        .arg(applications_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    let _ = Command::new("gtk-update-icon-cache")
        .arg("-f")
        .arg("-t")
        .arg(hicolor_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(test)]
mod tests {
    use super::{desktop_entry, quote_exec_argument};
    use std::path::Path;

    #[test]
    fn exec_argument_is_quoted_and_escaped() {
        assert_eq!(
            quote_exec_argument("/home/user/My $Apps/SidCraft %1.AppImage"),
            "\"/home/user/My \\$Apps/SidCraft %%1.AppImage\""
        );
    }

    #[test]
    fn desktop_entry_points_at_the_appimage() {
        let entry = desktop_entry(Path::new("/opt/Sid Craft/SidCraft.AppImage"));
        assert!(entry.contains("Exec=\"/opt/Sid Craft/SidCraft.AppImage\" %F\n"));
        assert!(entry.contains("TryExec=/opt/Sid Craft/SidCraft.AppImage\n"));
        assert!(entry.contains("Icon=sidcraft\n"));
        assert!(entry.contains("StartupWMClass=sidcraft\n"));
    }
}
