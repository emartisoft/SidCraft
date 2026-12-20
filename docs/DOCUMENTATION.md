# ![SidCraft](../icon/sidcraft-header.png) SidCraft

## Opening SID files from the OS

SidCraft can be started with a SID file as its argument. The file is loaded
and played immediately; the saved playlist stays untouched. When no file is
given, SidCraft resumes with the playlist that was active last time. If the
argument is an `.m3u` playlist, that playlist becomes the active one.

Only one SidCraft instance runs at a time. Opening a file while the app is
already running hands it to the existing window over a local socket and the
new process exits, so the current tune is replaced instead of a second window
and a second audio stream appearing. Starting SidCraft again without a file
brings the running window to the front. On macOS this is Finder's normal
behaviour; on Windows and Linux the app takes care of it.

### Windows

Right-click a `.sid` file, choose **Open with** → **Choose another app** and
pick `sidcraft.exe`. Dragging a file onto `sidcraft.exe` works as well. From a
terminal:

```powershell
.\target\release\sidcraft.exe "C:\Music\HVSC\...\Tune.sid"
```

### Linux

The desktop entry declares the `audio/prs.sid`, `audio/x-sid` and
`audio/x-psid` MIME types, so file managers list SidCraft under **Open With**.
When running from the AppImage, SidCraft installs or updates its user-level
desktop entry and hicolor icons automatically on launch (so the dock shows the
SidCraft icon and the app can be pinned, even if the AppImage was moved). For
the plain Cargo binary, run `bun run install-desktop` from the `package/`
directory. From a terminal:

```bash
./target/release/sidcraft ~/Music/HVSC/MUSICIANS/.../Tune.sid
```

### macOS

The `.app` bundle built by `package/src/platforms/macos/build.ts` declares the
SID document type, so Finder lists SidCraft under **Open With**. From a
terminal:

```bash
./target/release/sidcraft ~/Music/HVSC/MUSICIANS/.../Tune.sid
```

## Updating SidCraft

SidCraft can check GitHub for a newer stable release. The check runs once,
about 30 seconds after launch, when **Settings → Updates → Check for new
versions at startup** is enabled (the default). It can also be started by hand
from **Help → Check for Updates…**, from the **Check for Updates** button in
**About**, or from **Settings → Updates → Check now**.

The release list is read from the public GitHub API and pre-releases are
ignored, so only finished versions are offered. A manual check reports its
result in the status bar and in the About window when it is open. An automatic
check only announces a newer version. Nothing is downloaded until **Download**
is pressed in the update window.

The asset matching the operating system is saved to the Downloads folder under
its release name, with a numbered suffix if a file with that name already
exists. The SHA-256 digest published by GitHub is verified before the file is
used; a failed or cancelled download leaves no partial file behind. The update
window is modal, so the rest of the interface is unavailable until the dialog
is closed, but playback continues. During a download, Esc and clicks outside
the dialog are ignored; use **Cancel** to stop it.

How the downloaded file is applied depends on the platform:

- **Windows** — the `.zip` is unpacked and its `sidcraft.exe` replaces the
  running executable. SidCraft closes, the new version starts, and the previous
  executable (named `sidcraft.exe.old-<pid>`) is deleted on the next launch. The
  folder containing `sidcraft.exe` must be writable; a copy in `Program Files`
  needs an administrator or a portable folder instead.
- **Linux** — when SidCraft runs from an AppImage, the new AppImage is copied
  next to the old one, marked executable and swapped in, then started again. A
  build that was not started from an AppImage cannot replace itself; the
  downloaded file is kept in Downloads for a manual install.
- **macOS** — the `.dmg` is saved to Downloads and the app does not replace its
  own bundle. Use **Open DMG** (or **Show in Finder**), quit SidCraft, open the
  DMG and drag SidCraft into **Applications**. The DMG is not notarized unless
  the release was signed with a Developer ID.

The update check only contacts GitHub and sends no information about your
library or listening habits.

## FFmpeg dependency

FFmpeg is not required to build SidCraft or play SID files. WAV export is
supported natively. FLAC export uses FFmpeg; if FFmpeg is unavailable, the
application falls back to high-definition WAV output. MP3 export requires
FFmpeg with the `libmp3lame` encoder. SidCraft does not bundle FFmpeg, so it
must be installed and accessible on your computer.

After installation, verify it in a terminal with `ffmpeg -version`. SidCraft
must be able to find the `ffmpeg` executable through `PATH`. If it cannot be
found automatically, set the `FFMPEG_PATH` environment variable to the full
path to the `ffmpeg` executable, then restart SidCraft.

### Windows

1. Visit the [FFmpeg download page](https://ffmpeg.org/download.html) and
   download a Windows build.
2. Extract the archive and add its `bin` folder to the `PATH` environment
   variable. For example: `C:\ffmpeg\bin`.
3. Restart SidCraft and verify the installation with `ffmpeg -version`.

If needed, set the full path in PowerShell for the current session only:

```powershell
$env:FFMPEG_PATH = 'C:\ffmpeg\bin\ffmpeg.exe'
```

### macOS

Install with Homebrew:

```bash
brew install ffmpeg
ffmpeg -version
```

### Linux

Use your distribution's package manager. Debian/Ubuntu example:

```bash
sudo apt update
sudo apt install ffmpeg
ffmpeg -version
```

On Fedora, you can use `sudo dnf install ffmpeg`; an additional repository
such as RPM Fusion may be required to access the FFmpeg package. On Arch Linux:

```bash
sudo pacman -S ffmpeg
```

## Command-line render / export (CLI)

SidCraft can render a SID tune (or a whole M3U playlist) to audio without opening the GUI.

**Syntax**

```text
sidcraft render <INPUT> [OPTIONS]
```

- `<INPUT>`: a `.sid` file, or an `.m3u` playlist.
- Default format is WAV. Use `--mp3` or `--flac` to select another format.
- MP3/FLAC require FFmpeg (see FFmpeg section above). WAV does not.
- If `--output` is omitted, files are written next to the input (or to the current working directory, depending on the input path).

**Options**

- `-o, --output <DIR>`: output directory.
- `--subsong <N>`: subsong to render (default: tune start song).
- `--duration <SECONDS>`: render duration in seconds (default: 180). When HVSC song lengths are available, playlist renders use the known length.
- `--wav`: write WAV (default).
- `--flac`: write FLAC (requires FFmpeg).
- `--mp3`: write MP3 (requires FFmpeg).
- `--mp3-bitrate <KBPS>`: MP3 bitrate (default: 192).

**Examples**

```powershell
# Show help
sidcraft render --help

# Render one SID to WAV (default)
sidcraft render .\No_Bounds.sid

# Render one SID to MP3 (FFmpeg required)
sidcraft render .\No_Bounds.sid --mp3 --mp3-bitrate 192

# Render one SID to FLAC into a specific folder
sidcraft render .\No_Bounds.sid --flac -o .\exports

# Render a specific subsong for a fixed duration
sidcraft render .\No_Bounds.sid --wav --subsong 1 --duration 180

# Render a whole playlist
sidcraft render .\mylist.m3u --wav -o .\exports
```

**Notes**

- If `--mp3`/`--flac` fails, verify FFmpeg is installed and available (`ffmpeg -version`), or set `FFMPEG_PATH`.
- Run the command from a terminal to see progress and error messages.

## Building from source

SidCraft uses the Rust 2024 edition and requires Rust 1.85 or newer. If Rust
and Cargo are not installed, install them from [rustup.rs](https://rustup.rs/).
Run the following command from the repository root:

```bash
cargo build --release
```

When the build completes, the executable is placed under `target/release/`.
Run it with:

```bash
# Windows PowerShell
.\target\release\sidcraft.exe

# macOS or Linux
./target/release/sidcraft
```

### DJ announcements (Kokoro TTS)

DJ announcements are part of the regular `sidcraft` build; no extra feature or
second executable is needed. Shortly after a track starts, the DJ says its title
and composer over the music without interrupting it. Kokoro starts rendering as
soon as the track begins, so a long introduction is ready when playback starts;
the voice plays as soon as the clip is ready. Tracks shorter than 30 seconds are
not announced.

Choose a model folder in **Settings → DJ announcements** and press **Download**
to fetch all Kokoro-82M files from
[`hexgrad/Kokoro-82M`](https://huggingface.co/hexgrad/Kokoro-82M) into that
folder. The dialog shows the source URL, each file name and both per-file and
overall progress. A folder must already exist before downloading; otherwise
SidCraft shows a warning. You can also copy `config.json`, `kokoro-v1_0.pth` and
the `voices` folder yourself, then keep them together in one directory and leave
**Enable DJ announcements** checked.

The Settings panel also offers:

- **Voice** — a picker filled from the supported `.pt` files found in
  `<model folder>/voices` (the usual `am_`, `af_`, `bf_`, `bm_`, `em_`, `ef_`,
  `jm_`, `jf_`, `im_`, `if_` and `ff_` voice families). Use **Refresh** after
  copying new files into the folder. **Test** makes the selected voice say
  “Microphone check, one, two, three. Testing levels now.”; it works even while
  playback is paused.
- **Language** — US American English, British English, Japanese, Spanish, French
  or Italian; this is passed to Kokoro's `with_language`.
- **Speech speed** — the multiplier passed to `with_speed` (0.5×–2×).
- **Music volume while speaking** — the SID level used under the voice; the
  music is never paused, only ducked.

Tracks longer than 30 seconds fade out over their last two seconds before
SidCraft advances to the next subsong or playlist entry. Shorter tracks switch
without a fade.

The first announcement also loads the model, which takes noticeably longer in a
debug build. Use a release build for normal playback. The model files are
licensed under Apache-2.0 by hexgrad; see `licenses/LICENSE-APACHE-2.0-KOKORO.txt`.

### Windows

- Install Rust with the MSVC toolchain.
- In the Visual Studio Build Tools installer, select the **Desktop
  development with C++** workload and a Windows SDK.
- Open PowerShell or Developer PowerShell and run `cargo build --release`
  from the repository root.

Output: `target\release\sidcraft.exe`. To create the distributable ZIP, install Bun
and run `bun run createPackage.ts` from the repository root. The archive is
written to `dist\SidCraft-<version>-windows-x86_64.zip`.

### macOS

- Install the Xcode Command Line Tools with `xcode-select --install`.
- Run `cargo build --release` from the repository root.

Output: `target/release/sidcraft`. This builds a binary for the Mac's current
architecture. To optionally create a `.app` bundle and `.dmg` package, install
Bun and the Xcode Command Line Tools, then run from the repository root:

```bash
bun run createPackage.ts   # cargo build --release, then package for this OS
```

Or use the unified packaging project directly:

```bash
cd package
bun run build   # .app + .dmg
bun run app     # .app only
bun run dmg     # .app + .dmg
bun run help
bun run typecheck
```

### Linux

- In addition to Rust and Cargo, you need a C compiler, `pkg-config`, ALSA
  development libraries, development libraries for the graphical window
  system, and OpenSSL development headers. `reqwest` uses native TLS on Linux,
  so `openssl-sys` needs the `openssl.pc` file and headers from the OpenSSL
  development package; having only the OpenSSL runtime installed is not enough.
- Common Debian/Ubuntu packages:

```bash
sudo apt update
sudo apt install build-essential pkg-config libasound2-dev \
  libx11-dev libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev \
  libegl1-mesa-dev libgl1-mesa-dev libssl-dev
```

  The OpenSSL development package is `openssl-devel` on Fedora and `openssl`
  on Arch Linux.

- Then run `cargo build --release` from the repository root.

On Wayland desktops SidCraft uses X11/XWayland by default, because native
Wayland does not let applications read or set window positions. Settings →
Window → "Remember window positions" can be cleared to use native Wayland
instead; that choice takes effect after a restart.

Output: `target/release/sidcraft`. To optionally create an AppImage, install
Bun 1.4 or newer and run from the repository root:

```bash
bun run createPackage.ts   # cargo build --release, then package for this OS
```

Or use the unified packaging project directly:

```bash
cd package
bun run build              # cargo build + icons + AppDir + appimagetool
bun run install-desktop    # desktop integration (AppImage does this on launch)
bun run uninstall-desktop
```

System library package names may vary between Linux distributions. The
AppImage builder downloads `appimagetool` the first time it runs.

## License

SidCraft is licensed under GNU GPL version 3. See the repository's `LICENSE`
and `licenses/ATTRIBUTION.md` files for third-party code and license notices.
