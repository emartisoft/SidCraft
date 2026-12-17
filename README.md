# ![SidCraft](icon/sidcraft-header.png) SidCraft

SidCraft is a Rust-based desktop player for Commodore 64 SID music files in PSID and RSID formats. Because it emulates the SID chip's audio itself, local files can be played without an internet connection. The built-in HVSC browser, however, requires a connection to an online HVSC mirror.

[![Donate](https://img.shields.io/badge/Donate-Gumroad-ff90e8?style=for-the-badge&logo=gumroad&logoColor=black)](https://c64kernal.gumroad.com/coffee)

## Features

- Open SID files, switch between subsongs, and open files from the OS (Open with, Finder, file manager, or command line). Only one instance runs: opening another file replaces the tune in the open window.
- Drag and drop SID files or M3U playlists onto the main window or mini player. Mixed SID/M3U drops are rejected.
- Emulate C64 SID audio, including tunes that use one, two, or three SID chips. Choose the SID model and the EKV or standard MOS 6581 filter, which is remembered between sessions.
- Play, pause, stop, and seek. Shuffle and repeat playback.
- Set a sleep timer by duration or date and time to stop playback or close the application.
- Create, manage, and save M3U playlists. Resume the last active playlist/track on launch (optional).
- Browse and search an HVSC mirror by title, author, or path. Download tunes from the browser and play them. Settings can also download the complete HVSC release archive into a folder you choose, extract it with progress, and register its `C64Music` folder as the active mirror.
- Generate random playlists from the HVSC index (5-100 tracks, from Demos, Games, and/or Musicians) and save them to the library. Filter by composer, year, chip count, PSID/RSID, and PAL/NTSC (header filters work with a local HVSC folder).
- Show STIL metadata (title/artist/comment) and identify the SID player/routine when available.
- Keep personal MySTIL notes for each SID and subsong, with clickable `[mm:ss]` seek markers. Search, edit, delete, import/merge JSON, and export JSON, TXT, or Markdown notes.
- Rate tunes (1-5 stars), track play counts, and keep a play history. Starred tunes are kept in a "Rated Tunes" playlist (sorted by recent activity); 0-star tunes are removed from it.
- Choose from visualisations including envelope, VU meter, spectrum, spectrogram, oscilloscope, piano roll, pitch graph, filter, ADSR, C64-style demo effects, a SID register view, and a 64 KB memory write heat map.
- Use a frameless mini player (Ctrl+M) with transport controls, a progress bar, and a compact visualisation. Resize it, adjust its opacity, or set it to start on launch.
- Export tunes to WAV, FLAC, or MP3, with control over duration, fade-out, sample rate, and gain. Mute individual voices. Exports can include metadata tags (title/artist/album/year/comment).
- Render from the command line (single SID or playlist) to WAV/FLAC/MP3 without opening the GUI.
- Streams real-time 44.1 kHz, 16-bit stereo PCM audio from SidCraft to other devices on your local network. Open the WAV stream URL in any web browser or media player (such as VLC), or use the raw PCM endpoint with ffplay.
- Control SidCraft wirelessly from any phone or browser on the same LAN using the built-in WebSocket remote control interface (port `8580`), showing live track and composer info, DJ announcement status, and playlists. The **Connect** panel displays your detected LAN URLs and QR codes for instant access to both the stream and remote control.
- OS media controls / Now Playing integration (media keys, play/pause/next/previous, track metadata).
- Override PAL/NTSC timing and set per-SID stereo panning (Auto/Mono/Preset/Custom).
- DJ announcements with Kokoro-82M: shortly after a track starts, the DJ says its title and composer over the uninterrupted music (tracks under 30 seconds are skipped). Kokoro starts rendering as soon as the track begins, and the voice plays as soon as it is ready. Tracks longer than 30 seconds fade out over their final two seconds before advancing. Choose the model folder, voice, language, speed and music ducking level in Settings; the model files can be downloaded into that folder from the Settings panel.
- Check for updates from GitHub, automatically or on demand. Updates are verified with SHA-256 before installation.
- Choose system, light, or dark theme.

![SidCraft-Player](docs/screenshots/player.png)
   
## Documentation

See [docs/DOCUMENTATION.md](docs/DOCUMENTATION.md) for the feature overview,
FFmpeg requirements and build instructions for Windows, Linux and macOS.

## License

SidCraft is licensed under the GNU General Public License v3.0 only. See [LICENSE](LICENSE) for the full text. The Kokoro-82M model files used by the DJ announcements are licensed separately under Apache-2.0 by hexgrad; see [licenses/LICENSE-APACHE-2.0-KOKORO.txt](licenses/LICENSE-APACHE-2.0-KOKORO.txt).

## Acknowledgements and third-party code

**crabsid** — Selected relevant files within the `src/engine/` directory contain code derived from [crabsid](https://github.com/mlund/crabsid) by Mikael Lund, which are licensed under the MIT License. These files retain their original copyright notices, and those that were modified are additionally marked as derived from crabsid. The original MIT license text is included in [licenses/MIT-crabsid.txt](licenses/MIT-crabsid.txt).

**PdfCraft** — `src/theme.rs` contains design tokens derived from [PdfCraft](https://github.com/storytold/pdfcraft) (crate `ui-egui`, file `src/theme.rs`), Copyright (c) 2026 ArtCraft Team and the PdfCraft contributors, licensed MIT OR Apache-2.0. The MIT option is elected so the derived code can be combined into this GPL-3.0-only work. `src/ui/*.rs` and `src/main.rs` only follow PdfCraft's shell layout grammar and contain no copied code. The licence texts are included in [licenses/LICENSE-PDFCRAFT-MIT.txt](licenses/LICENSE-PDFCRAFT-MIT.txt) and [licenses/LICENSE-PDFCRAFT-APACHE-2.0.txt](licenses/LICENSE-PDFCRAFT-APACHE-2.0.txt).

**Full list:** [licenses/ATTRIBUTION.md](licenses/ATTRIBUTION.md)
