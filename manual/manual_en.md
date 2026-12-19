# SidCraft User Manual

## Contents

1. [Introduction to SidCraft](#1-introduction-to-sidcraft)
2. [Installation and first launch](#2-installation-and-first-launch)
3. [Main screen overview](#3-main-screen-overview)
4. [Opening music files](#4-opening-music-files)
5. [Playback controls](#5-playback-controls)
6. [Player view and visualisations](#6-player-view-and-visualisations)
7. [Playlists](#7-playlists)
8. [History, ratings and play counts](#8-history-ratings-and-play-counts)
9. [Searching and downloading from HVSC](#9-searching-and-downloading-from-hvsc)
10. [Creating a random playlist](#10-creating-a-random-playlist)
11. [Exporting audio files](#11-exporting-audio-files)
12. [Mini player](#12-mini-player)
13. [LAN audio streaming and remote control](#13-lan-audio-streaming-and-remote-control)
14. [Settings](#14-settings)
15. [DJ announcements](#15-dj-announcements)
16. [Updating SidCraft](#16-updating-sidcraft)
17. [Command-line usage](#17-command-line-usage)
18. [Troubleshooting](#18-troubleshooting)
19. [Quick start](#19-quick-start)

---

## 1. Introduction to SidCraft

SidCraft is a desktop application that plays **SID** music files from Commodore 64 computers. SidCraft performs SID emulation internally, so local SID files can be played even without an internet connection.

Supported file types:

- `.sid` — SID files containing one or more subsongs
- `.m3u` — playlist files

Main features include:

- SID files, subsongs, playlists and HVSC collections
- Play, pause, stop, previous/next track and a seek bar
- 6581 and 8580 SID audio models
- PAL/NTSC timing selection
- Multiple audio visualisations
- WAV, FLAC and MP3 export
- HVSC browsing and searching
- LAN audio streaming
- Remote control from a phone or browser
- Optional DJ announcements using Kokoro-82M

---

## 2. Installation and first launch

### Windows

1. Run the packaged `sidcraft.exe`.
2. Drag a SID file onto the application window.
3. Alternatively, right-click a `.sid` file, choose **Open with**, and select SidCraft.

### Linux

Open SidCraft from the application menu after installing the package or AppImage. If the desktop entry is installed, `.sid` files can be opened with SidCraft through the file manager's **Open With** menu.

### macOS

Open SidCraft through Finder or move the `.app` package to the **Applications** folder. In Finder, right-click a SID file and choose **Open With** > **SidCraft**.

### What happens on first launch?

- SidCraft tries to resume the previously active playlist and track according to your settings.
- In `Settings > Playlists`, you can enable or disable reopening the last active playlist when SidCraft starts.
- Internet is not required to play local files. Internet access is required for HVSC searches and downloads.

### Preventing a second application window

Only one SidCraft instance runs at a time. If another `.sid` or `.m3u` file is opened while SidCraft is already running, the file is passed to the existing window. The new file replaces the currently loaded track, and a second SidCraft window is not opened.

---

## 3. Main screen overview

| View | Purpose |
|---|---|
| **Home** | Shows the overview and recent tunes |
| **Player** | Shows the current track, visualisation and main playback controls |
| **Playlist** | Manages playlists |
| **History** | Shows previously played tracks, ratings and play counts |
| **HVSC** | Browses or searches the HVSC collection online |
| **Random List** | Creates a random playlist from HVSC |
| **MySTIL** | Manages personal SID tune notes |
| **Export** | Converts one track or a playlist to an audio file |
| **Connect** | Displays LAN streaming and remote-control addresses |
| **Settings** | Configures appearance, audio, emulation, mini player, HVSC and updates |
| **Manual** | Opens this guide |

Use **File**, **Playback**, **View** and **Help** in the upper menu bar to open files, control playback, switch views, and access help. The bar also provides:

- **Search field**: searches HVSC titles, authors and paths
- **Theme icon**: switches between light and dark themes
- **Information icon**: opens the About window
- **Mini player icon**: switches to the compact player
- **Left/right panel icons**: show or hide the Tools and Inspector panels

The **Tools** section in the left panel provides quick access to SidCraft views. Playback controls and current track metadata are available in the **Player** view and **Inspector**.

The right panel contains technical information and relevant settings for the current track. When online artwork is available for the last CSDb release using the active HVSC SID, it is cached and shown at the top of the **Now Playing** panel, preserving its aspect ratio, at 5% opacity and rotated 15 degrees counterclockwise. The narrow buttons along the right edge provide fast view switching.

---

## 4. Opening music files

### Opening with the file dialog

1. Choose **File > Open SID or playlist…**.
2. Select a `.sid` file or an `.m3u` playlist.
3. Click **Open**.

### Opening by drag and drop

- Drag a `.sid` file onto the application window.
- Drag an `.m3u` playlist onto the application window.
- Mixed `.sid` and `.m3u` drops are not supported.
- Files can also be dropped onto the mini player window.

### Opening from the operating system

Right-click a SID file in the file manager and choose SidCraft as the default or **Open With** application.

From a terminal on Windows:

```powershell
.\target\release\sidcraft.exe "C:\Music\example.sid"
```

If SidCraft is already running and a `.sid` file is opened from the command line, the file is passed to the existing window.

### Subsongs

Some SID files contain multiple subsongs. Use **Previous subsong** and **Next subsong** in the top **Playback** menu to move between subsongs. The current and total subsong numbers are shown in **Settings > Playback > Emulation**.

---

## 5. Playback controls

### Basic controls

The Player view and right-side rail provide these controls:

- **Previous track**: moves to the previous playlist entry
- **Play / Pause**: starts or pauses playback
- **Stop**: stops playback completely
- **Next track**: moves to the next playlist entry
- **Shuffle**: enables or disables random track selection
- **Repeat**: enables or disables repeated playback
- **Subsong**: selects a subsong in the current SID file
- **Volume**: adjusts the output level
- **Mute**: mutes one or more of the SID's three voice channels

The master volume is remembered between sessions. Keyboard playback shortcuts (when a text field is not focused) are **Space** for play/pause, **S** for stop, **Shift+Left** for the previous track, and **Shift+Right** for the next track. The **Playback** menu also lists these shortcuts.

Use **Cycle SID chip (6581 / 8580)** in the **Playback** menu to switch the active SID model.

### Seek bar

Drag the progress bar in the track card to seek to any position in the current tune.

### Track duration

- Tracks shorter than 30 seconds switch directly to the next subsong or playlist entry.
- Tracks longer than 30 seconds can fade out during their final seconds.
- Duration handling works together with DJ announcement and track-advance settings.

---

## 6. Player view and visualisations

Open the visualisation selector in the upper-right corner of the **Player** tab and choose one of the following:

| Visualisation | Description |
|---|---|
| **Envelope** | Shows the envelope history of the SID voice channels |
| **VU meter** | Displays channel levels |
| **Spectrum** | Draws the frequency spectrum |
| **Spectrogram** | Shows frequency changes over time |
| **Oscilloscope** | Shows the audio waveform |
| **Piano roll** | Displays played notes on a horizontal roll |
| **Pitch graph** | Graphs pitch information from SID register writes |
| **Filter** | Shows SID filter and voice information |
| **ADSR** | Displays the ADSR envelope of the voice channels |
| **Raster bars** | Shows C64-style moving colour bars |
| **Plasma** | Shows a C64-style moving plasma effect |
| **Starfield** | Shows a C64-style star field |
| **Checkerboard** | Shows a C64-style checkerboard effect |
| **SID registers** | Shows the live state of SID hardware registers |
| **Memory heat map** | Shows write activity across the 64 KB memory area |

A default visualisation can also be selected in `Settings > Appearance > Visualiser`.

---

## 7. Playlists

The **Playlist** tab manages the playlist library and the entries in the active playlist.

### Create a new playlist

1. Click the **New playlist** (`+`) button in the upper toolbar.
2. Enter a name in the dialog.
3. Confirm the creation.

### Select a playlist

Choose a playlist from the **Library** drop-down list. Selecting a list changes the active playlist but does not start playback automatically.

### Add a track

Use the `+` button in the **Player** view to add the currently playing track to a playlist. Tracks from HVSC search results can also be added or downloaded.

### Reorder tracks

Drag playlist rows to change their order. Reordering updates the stored playlist sequence.

### Playlist actions

The toolbar icons provide actions for:

- Opening the playlist folder
- Creating a new playlist
- Opening a SID file or playlist
- Renaming a playlist
- Deleting a playlist
- Saving a playlist as another M3U file using **Save playlist as…**
- Downloading every HVSC SID in the list
- Starting all entries using **Play all**

**Favourite Top 100 SIDs** and **Rated Tunes** are special or optional playlists managed by SidCraft. Protected built-in playlists cannot be renamed or deleted.

### Save a playlist as M3U

M3U playlists are compatible with other applications. Use **Save playlist as…** to save the playlist in a selected location.

### MySTIL listening notes

In the Player inspector, choose **Add MySTIL note** or **Add/edit MySTIL note** to save a personal note for the current SID and subsong. Existing text opens in the editor so you can continue adding to it. Notes include their creation date and time and are stored in `MySTIL.json` in the playlist library folder.

Use `[mm:ss]` markers in a note, for example `That filter sweep! [01:20]`. The Player shows the note as a scrolling MySTIL ticker. Open the **MySTIL** tab from the top bar, Tools panel or right-side rail to play a recorded track, seek directly to a timestamp, edit a note or delete it.

The MySTIL panel can export JSON, plain text or Markdown from the **Export** menu. Only JSON can be imported; importing merges records by SID source and subsong, appending distinct comments to an existing note instead of creating duplicates. Use **Delete all notes** to remove every MySTIL entry after confirming the action.

---

## 8. History, ratings and play counts

The **History** tab provides previously played tracks, ratings and play counts.

Each track can receive a rating from 1 to 5 stars:

- A star rating changes the track rating.
- A **0-star** rating removes the track from **Rated Tunes**.
- Tracks rated 1–5 stars remain in the Rated Tunes playlist.
- Rated Tunes is sorted according to the latest listening or rating activity.

Tracks can be selected from History to play, download or add to a playlist.

---

## 9. Searching and downloading from HVSC

HVSC is a comprehensive collection of Commodore 64 SID music. SidCraft can connect to an online mirror or use a local HVSC folder on the computer.

### Simple search

1. Open the **HVSC** tab.
2. Enter a track title, author or folder path in the search box.
3. Click **Search** or press Enter.
4. Open or add a track from the results.

Entering a search in the main toolbar and pressing Enter switches directly to the HVSC search view.

### Advanced search

Enable **Advanced search** to filter by:

- Demos
- Games
- Musicians
- Composer initial
- Year range
- 2SID or 3SID
- PSID or RSID
- PAL or NTSC

Composer, year, 2SID/3SID, PSID/RSID and PAL/NTSC filters require a local HVSC folder. These filters may be unavailable when an online mirror is active.

### Browsing

Clear the search results and return to **Browse** mode to navigate the collection folder structure.

### Downloading a SID file

From HVSC results:

- Use **Download** to save the track to the chosen location.
- Use the download icon in the **Player** view to download the currently playing track.
- Use the download icon in the Playlist view to download every SID in the active playlist.

### Adding a local HVSC mirror

In **Settings > HVSC mirrors**:

1. Click **Add local folder…**.
2. Select the `C64Music` folder of a local HVSC copy.
3. The folder becomes available as an active mirror.

---

## 10. Creating a random playlist

The **Random List** tab creates a random playlist using the loaded HVSC index.

1. Select a track count from 5 to 100.
2. Enable **Demos**, **Games** and/or **Musicians**.
3. Optionally use composer, year, SID count, format and video-standard filters.
4. Click **Create Random List** or the equivalent create button.
5. Use **Add to library** to save the generated playlist.

Advanced filters require a local `C64Music` folder.

---

## 11. Exporting audio files

SidCraft can convert the current track or an entire playlist into an audio file.

1. Open the **Export** tab.
2. Select **Current**, **SID File** or **Playlist** as the source.
3. Choose the requested file, playlist or current track.
4. Select WAV, FLAC or MP3 as the format.
5. Set duration, fade-out duration, sample rate and gain.
6. Apply any required voice muting.
7. Enter metadata such as title, artist, album, year and comment.
8. Select the destination folder.
9. Click **Export to...**.

### Export formats

| Format | Requirement |
|---|---|
| WAV | Supported natively by SidCraft |
| FLAC | FFmpeg must be installed |
| MP3 | FFmpeg with libmp3lame support must be installed |

If FFmpeg is unavailable, FLAC export can fall back to high-definition WAV. MP3 export requires FFmpeg.

### Export options

- Export duration
- Fade-out duration at the end of the track
- 44.1 kHz or another sample rate supported by the application
- Output gain
- Independent muting for each SID voice
- Metadata tags
- MP3 bitrates of 128, 192, 256 or 320 kbps

Monitor progress and errors while an export is running.

---

## 12. Mini player

The mini player is a smaller, frameless view of the main window.

### Open and close the mini player

- Click the mini player icon in the upper bar.
- Press **Ctrl+M** on Windows, Linux or macOS.
- Use the expand button in the mini player or press **Ctrl+M** again to return to the full window.

### Mini player features

- Previous, play/pause and next controls
- Seek bar
- Compact visualisation
- Resizable window
- Opacity adjustment
- Start in mini player option

In **Settings > Mini player**:

- Set opacity from 25% to 100%.
- Enable **Start in mini player** to open the compact view at every launch.

Window transparency is applied by SidCraft on Windows, macOS and Linux.

---

## 13. LAN audio streaming and remote control

The **Connect** view provides live audio streaming to other devices on the local network and WebSocket remote control.

### LAN audio streaming

In **Connect > Stream**:

- **WAV Stream URL**: open in a browser or media player such as VLC
- **Raw PCM URL**: use with ffplay or a custom client
- **QR code**: scan to quickly open the stream address on a phone or tablet

Example ffplay command:

```powershell
ffplay -f s16le -ar 44100 -ch_layout stereo "http://<LAN-IP>:<PORT>/pcm"
```

The stream is real-time, 44.1 kHz, 16-bit, stereo PCM audio.

### Remote control

In **Connect > Control**:

- Copy the remote-control URL.
- Scan the QR code with a phone or tablet.
- Open the address in a modern browser from a phone, tablet or another computer.

The remote-control page provides:

- Track title and author
- Play/pause control
- Previous and next track
- Seeking through the progress bar
- Volume adjustment
- Playlist selection
- Selection of tracks in the active playlist
- DJ announcement status
- Listener count

The remote-control server operates on the local network. Use it only on a trusted or familiar LAN.

---

## 14. Settings

The **Settings** tab contains these sections:

- Appearance
- Playback
- Mini player
- Playlists
- HVSC mirrors
- DJ announcements (Kokoro TTS)
- Updates

### 14.1 Appearance

**Theme**

- System: follows the operating system
- Light: light theme
- Dark: dark theme

**Accent colour**

- Blue
- Red
- Green
- Yellow
- Orange
- Turquoise

The accent is used for buttons, selected rows, tabs and other active controls.

**Visualiser**

Select the default visualisation used in the Player view.

**Linux window position**

When X11/XWayland is available, SidCraft can remember separate positions for the main window and mini player. Native Wayland may not allow applications to read or set window positions. Restart SidCraft if required.

### 14.2 Playback

**Video standard**

- Auto: follows the timing hint in the SID header
- PAL
- NTSC

The override is applied when a track is loaded. Reopen or reload a SID to apply a changed timing setting.

**Stereo panning**

- Auto (PSID): uses the PSID v5 pan hint, or mono when none is available
- Mono: balances the audio to mono
- Preset: SID1 left, SID2 right, SID3 centre
- Custom: assigns left, centre or right to each SID channel individually

**Emulation**

Displays:

- SID chip model
- Clock
- SID count in the tune
- Subsong
- EKV transistor filter

**EKV transistor filter** enables the alternative EKV transistor filter for the 6581 model.

**Audio**

Displays the output sample rate, resampling method, voice count and playback status.

### 14.3 Mini player

Adjust mini-player opacity or configure SidCraft to start in mini-player mode.

### 14.4 Playlists

- **Favourite Top 100 SIDs**: shows the special Favourite Top 100 SIDs library playlist
- **Resume the active playlist on startup**: restores the last active playlist and selected track

This option does not restore the seek position inside the tune.

### 14.5 HVSC mirrors

Select an active mirror. Each mirror can be:

- Made default
- Edited
- Removed
- Replaced with a new online or local mirror

**Download HVSC** downloads the complete HVSC release and extracts it to a folder selected by the user. After extraction, the `C64Music` folder can be added as the active mirror.

### 14.6 Updates

**Check for new versions at startup** checks for updates approximately 30 seconds after SidCraft starts.

**Check now** compares the current version with stable releases published on GitHub. Pre-release versions are ignored.

---

## 15. DJ announcements

DJ announcements use the Kokoro-82M voice model to speak a track's title and composer while the SID music continues.

### Configure the model

1. Open **Settings > DJ announcements (Kokoro TTS)**.
2. Enable **Enable DJ announcements**.
3. Choose a Kokoro-82M model folder with **Choose folder…**.
4. If the folder is empty, use **Download** to download the model files.

Required files:

- `config.json`
- `kokoro-v1_0.pth`
- `voices` folder

The files can also be copied into the folder manually.

### Voice settings

- **Voice**: choose a supported `.pt` voice file
- **Refresh**: scan for newly added `.pt` voice files
- **Test**: hear the selected voice speak a short test sentence
- **Language**: US English, British English, Japanese, Spanish, French or Italian
- **Speech speed**: set speech speed from `0.5x` to `2.0x`
- **Music volume while speaking**: set the SID level while the voice speaks

The SID music is not paused during DJ announcements. It is temporarily reduced in volume.

Tracks shorter than 30 seconds are not announced. Tracks longer than 30 seconds may fade out during the final two seconds.

---

## 16. Updating SidCraft

SidCraft can check GitHub for a newer release.

Updates can be checked from:

- Automatic startup check
- **Help > Check for Updates…**
- **Settings > Updates > Check now**
- **Check for Updates** in the About window

When a new version is found, the update window opens. Downloads are verified using the SHA-256 digest published by GitHub.

### Windows

The downloaded ZIP is extracted and `sidcraft.exe` replaces the running executable. SidCraft closes and starts the new version.

The SidCraft folder must be writable. Updating an installation in a protected location such as Program Files may require administrator permission.

### macOS

The DMG is saved to Downloads. SidCraft does not replace its own application bundle. Close SidCraft, open the DMG and drag SidCraft into **Applications**.

### Linux

If SidCraft is running as an AppImage, the new AppImage is placed next to the old one and used as the replacement. Other binary installations must be updated manually.

---

## 17. Command-line usage

The SidCraft CLI renders SID files or M3U playlists to audio without opening the graphical interface.

### Render one SID file

```powershell
sidcraft render .\example.sid
```

The default output format is WAV.

### Export MP3

```powershell
sidcraft render .\example.sid --mp3 --mp3-bitrate 192
```

### Export FLAC

```powershell
sidcraft render .\example.sid --flac -o .\exports
```

### Render a specific subsong

```powershell
sidcraft render .\example.sid --subsong 1 --duration 180
```

### Render a playlist

```powershell
sidcraft render .\playlist.m3u --wav -o .\exports
```

### Options

| Option | Description |
|---|---|
| `-o, --output <DIR>` | Output directory |
| `--subsong <N>` | Subsong to render |
| `--duration <SECONDS>` | Fixed render duration |
| `--wav` | Create WAV output |
| `--flac` | Create FLAC output |
| `--mp3` | Create MP3 output |
| `--mp3-bitrate <KBPS>` | MP3 bitrate |

MP3 and FLAC rendering require FFmpeg.

---

## 18. Troubleshooting

### No sound is heard

1. Check the computer's output device and SidCraft's volume.
2. Make sure volume is not muted in the remote or mini-player view.
3. Check the PAL/NTSC and SID model settings in `Settings > Playback`.
4. Check whether any SID voice channels are muted.
5. Reopen the SID file and restart playback.

### The SID file will not open

- Verify that the file is a real `.sid`, `.psid` or `.rsid` file.
- The file may be damaged or use an unsupported format.
- Try dragging the file directly onto the SidCraft window.

### HVSC search or download does not work

- Check the internet connection.
- In **Settings > HVSC mirrors**, verify that the active mirror is correct.
- The online mirror may be temporarily unavailable. Try another or add a local mirror.
- Remember that advanced filters require a local `C64Music` folder.

### FLAC or MP3 cannot be created

Run:

```powershell
ffmpeg -version
```

If the command is not found, install FFmpeg and add it to `PATH`. On Windows, a temporary session setting can be used:

```powershell
$env:FFMPEG_PATH = 'C:\ffmpeg\bin\ffmpeg.exe'
```

Restart SidCraft if necessary.

### LAN streaming or remote control cannot be reached

- Make sure the computer and phone are connected to the same local network.
- Verify that the LAN IP address in the URL is correct.
- A firewall may be blocking SidCraft's LAN connections.
- Click **Refresh IP** in the **Connect** view.
- Verify that the required ports are available:
  - Streaming: the displayed stream port
  - Remote control: `8580` by default

### DJ announcements are not heard

- Verify that **Enable DJ announcements** is selected.
- Verify that the model folder is correct.
- Confirm that `config.json`, `kokoro-v1_0.pth` and the `voices` folder are present.
- Tracks shorter than 30 seconds do not receive DJ announcements.
- Use **Test** with the selected voice.

### SidCraft does not update

- Check internet and GitHub access.
- On Windows, ensure the SidCraft folder is writable.
- On macOS, open the DMG and move the application to **Applications**.
- On Linux, installations outside AppImage may need manual updating.

---

## 19. Quick start

1. Open SidCraft.
2. Drag a `.sid` file onto the window.
3. Use **Play / Pause** to start or pause playback.
4. Create a playlist in the **Playlist** tab.
5. Select a visualisation in the **Player** tab.
6. Open **Connect** to listen from or control SidCraft with another device.
7. Configure preferences in **Settings**.
