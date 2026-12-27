// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 Emarti
//
// The shell layout follows the PdfCraft / Craft grammar (see the PdfCraft
// project, MIT OR Apache-2.0, Copyright (c) 2026 ArtCraft Team and the
// PdfCraft contributors). This file is an independent implementation written
//! for SidCraft; no code is copied from PdfCraft. The shared design tokens live
//! in `theme.rs`, which does carry derived PdfCraft code.
//! The SidCraft desktop shell.
//!
//! The layout grammar follows the PdfCraft / Craft shell: a title/tab strip, a
//! mode bar with menus and search, a left tool panel, a central workspace on a
//! pasteboard, a right inspector plus a navigation rail, and a status bar. The
//! SID-specific views (player, playlist, HVSC, settings) live inside that shell.

use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, FontId, Layout, Margin, Pos2, Rect,
    Response, RichText, Sense, Stroke, StrokeKind, Vec2, pos2, vec2,
};
use residfp::ChipModel;

use crate::engine::dj::ModelDownloadProgress;
use crate::engine::export::{ExportFormat, FFMPEG_DOCS_URL};
use crate::engine::hvsc::HvscDownloadProgress;
use crate::engine::player::{Player, try_lock_player};
use crate::engine::playlist::playlist_display_name;
use crate::engine::sid_file::SidFile;
use crate::theme::{self, AccentColor, ThemeKind, ThemePreference, Tokens};
use crate::visuals::SPECTROGRAM_COLUMNS;
use crate::format_sleep_timer_remaining;
use crate::{
    ConfirmAction, ConnectTab, ExportJob, ExportTab, PlaylistDownloadProgress, SidcraftApp,
    StilCommentDialog, UpdatePhase, View, VizMode, detect_lan_ip,
};

mod dialogs;
mod history;
mod icons;
pub mod stats;
mod visualizers;
mod widgets;

use icons::*;
use widgets::*;

/// Hugging Face page with the Kokoro-82M model files the DJ needs.
const KOKORO_MODEL_URL: &str = "https://huggingface.co/hexgrad/Kokoro-82M";
/// Upstream Kokoro project, linked from the DJ settings for more details.
const KOKORO_PROJECT_URL: &str = "https://github.com/hexgrad/kokoro";
const ARTWORK_REVEAL_COLUMNS: usize = 4;
const ARTWORK_REVEAL_ROWS: usize = 3;
const ARTWORK_REVEAL_INTERVAL: Duration = Duration::from_millis(100);

fn artwork_visible_tile_count(elapsed: Duration) -> usize {
    (elapsed.as_millis() / ARTWORK_REVEAL_INTERVAL.as_millis())
        .min((ARTWORK_REVEAL_COLUMNS * ARTWORK_REVEAL_ROWS) as u128) as usize
}

fn paint_release_artwork(
    ui: &egui::Ui,
    texture: Option<&egui::TextureHandle>,
    reveal_started_at: Option<Instant>,
    reveal_order: &[usize],
    panel_rect: Rect,
    opacity: f32,
) {
    let opacity = opacity.clamp(0.0, 1.0);
    if opacity <= 0.0 {
        return;
    }
    let Some(texture) = texture else {
        return;
    };
    let texture_size = texture.size_vec2();
    if texture_size.x <= 0.0 || texture_size.y <= 0.0 {
        return;
    }

    let scale = (panel_rect.width() * 1.5) / texture_size.x;
    let image_size = texture_size * scale;
    let image_rect = Rect::from_min_size(
        pos2(
            panel_rect.center().x - image_size.x * 0.5,
            panel_rect.top(),
        ),
        image_size,
    );
    let tile_count = reveal_started_at
        .map(|started| artwork_visible_tile_count(started.elapsed()))
        .unwrap_or(ARTWORK_REVEAL_COLUMNS * ARTWORK_REVEAL_ROWS);
    let mesh_color = Color32::WHITE.gamma_multiply(opacity);
    let mut mesh = egui::Mesh::with_texture(texture.id());
    mesh.add_rect_with_uv(
        image_rect,
        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
        mesh_color,
    );
    let center = image_rect.center();
    let rotation = -15.0_f32.to_radians();
    let (sin, cos) = rotation.sin_cos();
    for vertex in &mut mesh.vertices {
        let offset = vertex.pos - center;
        vertex.pos = pos2(
            center.x + offset.x * cos - offset.y * sin,
            center.y + offset.x * sin + offset.y * cos,
        );
    }
    let total_tiles = ARTWORK_REVEAL_COLUMNS * ARTWORK_REVEAL_ROWS;
    if tile_count >= total_tiles {
        // Reveal finished: emit a single clipped mesh instead of cloning 12 times.
        ui.painter()
            .with_clip_rect(panel_rect)
            .add(egui::Shape::mesh(mesh));
        return;
    }
    if tile_count == 0 {
        return;
    }
    let tile_bounds_size = vec2(
        image_size.x * cos.abs() + image_size.y * sin.abs(),
        image_size.x * sin.abs() + image_size.y * cos.abs(),
    );
    let tile_bounds = Rect::from_min_size(center - tile_bounds_size * 0.5, tile_bounds_size);
    for &tile in reveal_order.iter().take(tile_count) {
        let column = tile % ARTWORK_REVEAL_COLUMNS;
        let row = tile / ARTWORK_REVEAL_COLUMNS;
        let tile_rect = Rect::from_min_max(
            pos2(
                tile_bounds.left()
                    + tile_bounds.width() * column as f32 / ARTWORK_REVEAL_COLUMNS as f32,
                tile_bounds.top()
                    + tile_bounds.height() * row as f32 / ARTWORK_REVEAL_ROWS as f32,
            ),
            pos2(
                tile_bounds.left()
                    + tile_bounds.width() * (column + 1) as f32 / ARTWORK_REVEAL_COLUMNS as f32,
                tile_bounds.top()
                    + tile_bounds.height() * (row + 1) as f32 / ARTWORK_REVEAL_ROWS as f32,
            ),
        );
        ui.painter()
            .with_clip_rect(tile_rect.intersect(panel_rect))
            .add(egui::Shape::mesh(mesh.clone()));
    }
}

fn copy_adsr_histories(
    player: &Player,
    envelope_curves: &mut Vec<Vec<f32>>,
    envelope_states: &mut Vec<Vec<u8>>,
) {
    player.copy_envelope_samples_into(envelope_curves);
    player.copy_envelope_states_into(envelope_states);
}

/// Paints a C64-style scrolling marquee for the STIL comment: the whole text
/// scrolls right-to-left at a readable constant speed (new characters enter
/// from the right edge and old ones scroll off the left), bobs vertically
/// within a 16 px tall strip, and fades out characters as they reach the left
/// edge.
fn paint_stil_comment_marquee(
    painter: &egui::Painter,
    rect: Rect,
    text: &str,
    time: f32,
    text_color: Color32,
) {
    // Approximate monospaced character width for theme::mono(11.5).
    let char_w = 7.0;
    let char_count = text.chars().count();
    if char_count == 0 {
        return;
    }
    let total_width = char_count as f32 * char_w;
    // Enter from the right edge, scroll past the left edge, then pause briefly
    // before the next pass.
    let gap = 80.0;
    let loop_width = rect.width() + total_width + gap;
    // Constant readable speed (~45 px/s, ~6.4 chars/s) regardless of length.
    let speed = 45.0;
    let offset = (time * speed) % loop_width.max(1.0);
    // Vertical bob within the 16px strip.
    let bob = (2.0 * std::f32::consts::PI * time * 1.5).sin() * 2.0;
    let center_y = rect.center().y + bob;
    let clipped = painter.with_clip_rect(rect);
    let fade_w = 4.0 * char_w;
    let font = theme::mono(11.5);
    let mut utf8_buf = [0u8; 4];

    // Batch consecutive fully-opaque middle characters into a single text call
    // instead of shaping every character individually.
    let mut opaque_start: Option<(usize, f32)> = None;
    let mut opaque_end: usize = 0;

    let flush_opaque = |start: &mut Option<(usize, f32)>, end: usize| {
        if let Some((byte_start, x_start)) = start.take() {
            if byte_start < end {
                clipped.text(
                    pos2(x_start, center_y),
                    Align2::LEFT_CENTER,
                    &text[byte_start..end],
                    font.clone(),
                    text_color,
                );
            }
        }
    };

    for (i, (byte_idx, ch)) in text.char_indices().enumerate() {
        let x = rect.right() - offset + (i as f32 * char_w);
        if x + char_w <= rect.left() {
            continue;
        }
        if x >= rect.right() {
            break;
        }
        let left_alpha = ((x - rect.left()) / fade_w).clamp(0.0, 1.0);
        let right_alpha = ((rect.right() - x) / fade_w).clamp(0.0, 1.0);
        let alpha = left_alpha.min(right_alpha);
        if alpha >= 0.99 {
            if opaque_start.is_none() {
                opaque_start = Some((byte_idx, x));
            }
            opaque_end = byte_idx + ch.len_utf8();
        } else {
            flush_opaque(&mut opaque_start, opaque_end);
            let color = Color32::from_rgba_unmultiplied(
                text_color.r(),
                text_color.g(),
                text_color.b(),
                ((text_color.a() as f32) * alpha).round() as u8,
            );
            clipped.text(
                pos2(x, center_y),
                Align2::LEFT_CENTER,
                ch.encode_utf8(&mut utf8_buf),
                font.clone(),
                color,
            );
        }
    }
    flush_opaque(&mut opaque_start, opaque_end);
}

impl eframe::App for SidcraftApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.check_audio_output_device();

        // winit rewrites the extended window style when it applies viewport
        // commands, which drops WS_EX_LAYERED. Re-assert the OS-level alpha on
        // every mini frame so the opacity setting cannot be undone by that.
        #[cfg(not(target_arch = "wasm32"))]
        {
            let target = if self.mini_mode {
                (self.mini_opacity * 255.0).round() as u8
            } else {
                255
            };
            if self.mini_mode || self.last_window_alpha != Some(target) {
                self.apply_window_alpha(target, self.last_window_alpha);
                self.last_window_alpha = Some(target);
            }
        }

        self.handle_open_requests(ctx);
        self.handle_dropped_files(ctx);
        self.handle_sid_loads();
        self.handle_async_hvsc();
        self.handle_csdb_async();
        self.handle_release_artwork(ctx);
        self.handle_playlist_download_progress();
        self.handle_export_progress();
        self.handle_dj_download_progress();
        self.handle_hvsc_download_progress();
        self.handle_seek();
        self.handle_sleep_timer(ctx);
        self.poll_dj();
        self.handle_remote_commands();
        self.handle_update_async();
        self.maybe_auto_check_updates();
        self.sync_network_state();
        self.update_media_session();

        // Pull the emulated voice state once per frame for the meters and scopes.
        // `try_lock` matters while a seek is fast-forwarding in the background:
        // blocking here would freeze the whole UI.
        let minimized = ctx.input(|i| i.viewport().minimized) == Some(true);
        let viz_mode = self.viz_mode;
        let viz_visible = !minimized && (self.mini_mode || self.view == View::Player);
        let show_meters_or_scopes =
            !minimized && (self.mini_mode || self.right_open || self.view == View::Player);
        let capture_audio = viz_visible
            && matches!(
                viz_mode,
                VizMode::Spectrum | VizMode::Spectrogram | VizMode::Oscilloscope
            );
        let capture_envelopes = viz_visible && matches!(viz_mode, VizMode::Scope | VizMode::Adsr);
        let capture_notes = viz_visible && viz_mode == VizMode::PianoRoll;
        // Memory traffic is only observed while a view that needs it is on
        // screen: SID register writes for the pitch graph, all writes for the
        // heat map. Everything else keeps the emulation thread untouched.
        let watch = if !viz_visible {
            crate::viz::WatchMode::Off
        } else {
            match viz_mode {
                VizMode::PitchGraph => crate::viz::WatchMode::Sid,
                VizMode::MemoryHeatMap => crate::viz::WatchMode::All,
                _ => crate::viz::WatchMode::Off,
            }
        };
        let mut viz_cycle: Option<u64> = None;
        let mut viz_generation: Option<u64> = None;
        let mut viz_timing: Option<(f64, u64)> = None;
        let mut player_error: Option<String> = None;
        let mut player_paused = false;
        if let Some(mut p) = try_lock_player(&self.player) {
            p.set_analysis_capture(capture_audio, capture_envelopes, capture_notes);
            p.set_memory_watch(watch);
            viz_cycle = Some(p.cycle_count());
            viz_generation = Some(p.viz_generation());
            viz_timing = Some((f64::from(p.clock_hz()), u64::from(p.cycles_per_frame())));
            self.viz_tune_range = p.tune_address_range();
            player_error = p.take_error();
            player_paused = p.is_paused();
            if show_meters_or_scopes {
                p.copy_voice_levels_into(&mut self.voice_levels_buf);
                self.vu_meter.update(&self.voice_levels_buf);
                p.copy_voice_mutes_into(&mut self.voice_mutes);
                if viz_visible && viz_mode == VizMode::Scope {
                    p.copy_envelope_samples_into(&mut self.envelope_curves);
                    self.voice_scopes.update(&self.envelope_curves);
                }
            }
            if viz_visible {
                match viz_mode {
                    VizMode::Spectrum | VizMode::Spectrogram | VizMode::Oscilloscope => {
                        p.copy_audio_samples_into(&mut self.audio_samples);
                    }
                    VizMode::PianoRoll => {
                        p.copy_note_history_into(&mut self.note_history);
                    }
                    VizMode::Filter => {
                        p.copy_voice_infos_into(&mut self.voice_infos);
                        p.copy_filter_infos_into(&mut self.filter_infos);
                    }
                    VizMode::Adsr => {
                        copy_adsr_histories(
                            &p,
                            &mut self.envelope_curves,
                            &mut self.envelope_states,
                        );
                    }
                    VizMode::Registers => {
                        self.registers_prev.clear();
                        self.registers_prev.extend_from_slice(&self.registers);
                        p.copy_registers_into(&mut self.registers);
                    }
                    VizMode::Scope
                    | VizMode::Vu
                    | VizMode::RasterBars
                    | VizMode::Plasma
                    | VizMode::Starfield
                    | VizMode::Checkerboard
                    | VizMode::PitchGraph
                    | VizMode::MemoryHeatMap => {}
                }
            }
        }
        if let Some(err) = player_error {
            self.paused = true;
            self.set_status(err);
        } else if player_paused && !self.paused {
            self.paused = true;
        }

        // Keep the trackers on the player's PAL/NTSC timing. Changing the video
        // standard rebuilds them, which also drops history in the old clock.
        if let Some((clock, cycles_per_frame)) = viz_timing
            .filter(|&(clock, cycles_per_frame)| !self.viz_hub.matches(clock, cycles_per_frame))
        {
            self.viz_hub.reconfigure(clock, cycles_per_frame);
            self.viz_hub
                .pitch
                .set_sid_addresses(&self.sid_file.sid_addresses());
        }

        // Feed the pitch graph and heat map from the emulation channel. When
        // neither view is visible, drop anything queued so a later view never
        // replays stale traffic.
        if viz_visible && matches!(viz_mode, VizMode::PitchGraph | VizMode::MemoryHeatMap) {
            // A new tune/song invalidates both histories; reset first so the
            // events already queued for it repopulate the register shadow.
            if let Some(generation) =
                viz_generation.filter(|&generation| generation != self.viz_generation)
            {
                self.viz_generation = generation;
                self.viz_hub.reset_at(viz_cycle.unwrap_or(0));
                self.viz_hub
                    .pitch
                    .set_sid_addresses(&self.sid_file.sid_addresses());
            }
            self.viz_hub.drain_for(&self.viz_rx, viz_mode);
            if let Some(cycle) = viz_cycle {
                self.viz_hub.tick_for(cycle, viz_mode);
            }
        } else {
            while self.viz_rx.try_recv().is_ok() {}
        }

        // The FFT only runs while one of the spectrum views is actually visible.
        if viz_visible && matches!(viz_mode, VizMode::Spectrum | VizMode::Spectrogram) {
            self.spectrum.update(&self.audio_samples, self.sample_rate);
            if viz_mode == VizMode::Spectrogram {
                self.spectrogram.push(&self.spectrum.bands);
                self.spectrogram_dirty = true;
            }
        }

        // Auto-advance when the song length database says the tune is over.
        if let Some(until) = self.track_gap_until {
            if Instant::now() >= until {
                self.track_gap_until = None;
                self.paused = false;
                self.next_track();
            }
        } else {
            let elapsed = self.current_elapsed();
            if !self.paused
                && !self.seeking
                && !self.song_timeout.is_zero()
                && elapsed >= self.song_timeout
            {
                self.handle_track_end();
            }
        }
        // Keep the audio-thread gain in step with the playback clock after any
        // track transition above, so the fade never lingers into the next tune.
        self.update_track_fade();

        // Resolve the saved system/light/dark preference and accent hue, then
        // install the matching design tokens and egui style for this frame.
        let system_dark = ctx.system_theme().map(|t| t == egui::Theme::Dark);
        let kind = self.theme_pref.resolve(system_dark, ThemeKind::Light);
        // Publish the resolved kind and accent hue to the remote control
        // web UI.
        self.theme_signal.set(kind == ThemeKind::Dark);
        self.theme_signal.set_accent(self.accent);
        let applied = Some((kind, self.accent));
        if self.applied_theme != applied {
            theme::apply(ctx, kind, self.accent);
            self.applied_theme = applied;
        }

        // Do this once the first viewport info is available, so the full-shell
        // geometry stored for the later exit is the real one, not a fallback.
        if self.mini_start_pending {
            self.mini_start_pending = false;
            self.enter_mini_mode(ctx);
        }

        self.keyboard_shortcuts(ctx);
        self.sync_config();
        self.remember_window(ctx);

        // Keep the OS title bar in step with the loaded tune without allocating per frame.
        let title_matches = if self.sid_file.name.is_empty() {
            self.window_title == "SidCraft"
        } else if self.sid_file.author.is_empty() {
            self.window_title.len() == self.sid_file.name.len() + " - SidCraft".len()
                && self.window_title.starts_with(&self.sid_file.name)
                && self.window_title.ends_with(" - SidCraft")
        } else {
            self.window_title.len()
                == self.sid_file.author.len() + self.sid_file.name.len() + " -  - SidCraft".len()
                && self.window_title.starts_with(&self.sid_file.author)
                && self.window_title.ends_with(" - SidCraft")
                && self.window_title[self.sid_file.author.len() + 3..]
                    .starts_with(&self.sid_file.name)
        };
        if !title_matches {
            let title = if self.sid_file.name.is_empty() {
                "SidCraft".to_string()
            } else if self.sid_file.author.is_empty() {
                format!("{} - SidCraft", self.sid_file.name)
            } else {
                format!(
                    "{} - {} - SidCraft",
                    self.sid_file.author, self.sid_file.name
                )
            };
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.window_title = title;
        }

        if self.mini_mode {
            self.mini_player(ctx);
        } else {
            self.mode_bar(ctx);
            self.status_bar(ctx);
            self.right_rail(ctx);
            if self.right_open {
                self.right_panel(ctx);
            }
            if self.left_open {
                self.left_panel(ctx);
            }
            self.central(ctx);
            if self.show_about {
                self.about_window(ctx);
            }
            if self.show_new_playlist {
                self.new_playlist_window(ctx);
            }
            if self.show_add_current_playlist_dialog {
                self.add_current_playlist_window(ctx);
            }
            if self.show_sleep_timer_dialog {
                self.sleep_timer_window(ctx);
            }
            if self.show_rename_playlist {
                self.rename_playlist_window(ctx);
            }
            if self.show_hvsc_mirror_editor {
                self.hvsc_mirror_window(ctx);
            }
            if self.csdb_releases.is_some() {
                self.csdb_releases_window(ctx);
            }
            if self.confirm_action.is_some() {
                self.confirm_window(ctx);
            }
            if self.random_list_result.is_some() {
                self.random_list_result_window(ctx);
            }
            if self.stil_comment.is_some() {
                self.stil_comment_window(ctx);
            }
            if self.my_stil_editor.is_some() {
                self.my_stil_editor_window(ctx);
            }
            if self.show_update_dialog {
                self.update_window(ctx);
            }
        }

        // Drag-and-drop results are shown in both the full shell and the mini
        // player, since a drop can happen in either window.
        if self.drop_report.is_some() {
            self.drop_report_window(ctx);
        }
        if !matches!(self.playlist_download, PlaylistDownloadProgress::Idle) {
            self.playlist_download_window(ctx);
        }
        if !matches!(self.export_job, ExportJob::Idle) {
            self.export_job_window(ctx);
        }
        if !matches!(self.dj_download, ModelDownloadProgress::Idle) {
            self.dj_download_window(ctx);
        }
        if !matches!(self.hvsc_download, HvscDownloadProgress::Idle) {
            self.hvsc_download_window(ctx);
        }

        // Repaint only as fast as needed: minimized windows only wake for track
        // timing; non-visualiser views slow down to keep elapsed time accurate;
        // fully idle windows stay event-driven instead of polling at 2 Hz.
        let playing_now = !self.paused && !self.sid_file.name.is_empty();
        let active_loading = self.hvsc_loading
            || self
                .csdb_releases
                .as_ref()
                .is_some_and(|dialog| dialog.loading)
            || self.export_running()
            || self.update_busy()
            || matches!(
                self.playlist_download,
                PlaylistDownloadProgress::Running { .. }
            )
            || matches!(self.dj_download, ModelDownloadProgress::Running { .. })
            || matches!(
                self.hvsc_download,
                HvscDownloadProgress::Resolving { .. }
                    | HvscDownloadProgress::Downloading { .. }
                    | HvscDownloadProgress::Extracting { .. }
            );
        if let Some(until) = self.track_gap_until {
            let wait = until.saturating_duration_since(Instant::now());
            ctx.request_repaint_after(wait);
        } else if minimized {
            if let Some(deadline) = self.sleep_timer_deadline {
                let wait = deadline.saturating_duration_since(Instant::now()).min(Duration::from_secs(1));
                ctx.request_repaint_after(wait);
            } else if playing_now && !self.song_timeout.is_zero() {
                let remaining = self.song_timeout.saturating_sub(self.current_elapsed());
                ctx.request_repaint_after(remaining.min(Duration::from_secs(1)));
            } else if active_loading {
                ctx.request_repaint_after(Duration::from_millis(250));
            }
        } else if self.seeking {
            ctx.request_repaint_after(Duration::from_millis(25));
        } else if playing_now && (viz_visible || self.right_open) {
            // ~30 FPS (aligned with 60 Hz vsync) while meters or visualisers are visible.
            ctx.request_repaint_after(Duration::from_millis(33));
        } else if playing_now {
            // No live visualiser on screen: refresh elapsed time at ~4 FPS.
            ctx.request_repaint_after(Duration::from_millis(250));
        } else if self
            .release_artwork_reveal_started_at
            .is_some_and(|started| started.elapsed() < ARTWORK_REVEAL_INTERVAL * 12)
        {
            ctx.request_repaint_after(ARTWORK_REVEAL_INTERVAL);
        } else if self.dj_announce_anim.is_animating() {
            ctx.request_repaint_after(Duration::from_millis(33));
        } else if self.cached_stil_marquee_text.is_some()
            && self.view == View::Player
            && !self.mini_mode
        {
            // Keep visible STIL marquee readable while paused at a lower rate.
            ctx.request_repaint_after(Duration::from_millis(50));
        } else if self.sleep_timer_deadline.is_some() {
            // Refresh the timer text once per second without waking unnecessarily.
            ctx.request_repaint_after(Duration::from_secs(1));
        } else if active_loading {
            // Keep the loading state responsive without running at full rate.
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.config.save();
        self.library.save_if_dirty();
    }

    /// Renderer-level transparency. The viewport is created with an alpha
    /// channel, so the mini player's clear colour can be faded to let the
    /// desktop show through; the full shell clears fully opaque.
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        let alpha = if self.mini_mode {
            self.mini_opacity
        } else {
            1.0
        };
        egui::Color32::from_rgba_unmultiplied(12, 12, 12, (alpha * 255.0).round() as u8)
            .to_normalized_gamma_f32()
    }
}

impl SidcraftApp {
    // ── mini player ─────────────────────────────────────────────────────────

    /// Draws the compact frameless player. The OS title bar is removed by
    /// `enter_mini_mode`; the header strip drags the window and its buttons
    /// return to the full shell or close the application.
    fn mini_player(&mut self, ctx: &egui::Context) {
        // Apply the opacity to the local token copy only; the rest of the
        // shell keeps its normal palette.
        let alpha = (self.mini_opacity * 255.0).round() as u8;
        let t = Tokens::get(ctx).with_opacity(alpha);
        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(t.panel)
                    .inner_margin(Margin::same(12)),
            )
            .show(ctx, |ui| {
                paint_release_artwork(
                    ui,
                    self.release_artwork_texture
                        .as_ref()
                        .map(|(_, texture)| texture),
                    self.release_artwork_reveal_started_at,
                    &self.release_artwork_reveal_order,
                    ui.max_rect(),
                    self.artwork_opacity,
                );
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 0.0;
                let content_h = ui.available_height();

                // ── title block, also the window drag handle ────────────────
                let (header_rect, header) = ui
                    .allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click_and_drag());
                let close_rect = Rect::from_min_size(
                    pos2(header_rect.right() - 26.0, header_rect.top() + 1.0),
                    Vec2::splat(24.0),
                );
                let expand_rect = Rect::from_min_size(
                    pos2(close_rect.left() - 28.0, header_rect.top() + 1.0),
                    Vec2::splat(24.0),
                );
                let pointer = ui.ctx().pointer_latest_pos();
                let over_header_button = pointer.is_some_and(|p| {
                    expand_rect.contains(p) || close_rect.contains(p)
                });
                let text_w = (header_rect.width() - 60.0).max(1.0);

                let title = self.track_title();
                paint_text_elided(
                    ui,
                    pos2(header_rect.left(), header_rect.top() + 2.0),
                    Align2::LEFT_TOP,
                    &title,
                    theme::semibold(14.5),
                    t.text,
                    text_w,
                );
                let author = if self.sid_file.author.is_empty() {
                    "Unknown author".to_string()
                } else if self.sid_file.released.is_empty() {
                    self.sid_file.author.clone()
                } else {
                    format!("{}  ·  {}", self.sid_file.author, self.sid_file.released)
                };
                paint_text_elided(
                    ui,
                    pos2(header_rect.left(), header_rect.top() + 23.0),
                    Align2::LEFT_TOP,
                    &author,
                    theme::regular(11.5),
                    t.text_muted,
                    text_w,
                );

                let expand = {
                    let resp =
                        ui.interact(expand_rect, ui.id().with("mini-expand"), Sense::click());
                    if resp.hovered() {
                        ui.painter()
                            .rect_filled(expand_rect, CornerRadius::same(6), t.hover);
                    }
                    paint_icon(
                        ui.painter(),
                        expand_rect.shrink(5.0),
                        "maximize",
                        if resp.hovered() {
                            t.accent
                        } else {
                            t.text_muted
                        },
                        1.5,
                    );
                    theme::hand(resp)
                        .on_hover_text("Exit mini player")
                        .clicked()
                };
                let close = {
                    let resp = ui.interact(close_rect, ui.id().with("mini-close"), Sense::click());
                    if resp.hovered() {
                        ui.painter()
                            .rect_filled(close_rect, CornerRadius::same(6), t.hover);
                    }
                    paint_icon(
                        ui.painter(),
                        close_rect.shrink(5.0),
                        "x",
                        if resp.hovered() {
                            t.accent
                        } else {
                            t.text_muted
                        },
                        1.5,
                    );
                    theme::hand(resp).on_hover_text("Close SidCraft").clicked()
                };

                if header.drag_started() && !over_header_button {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                if header.double_clicked() && !over_header_button {
                    self.exit_mini_mode(ctx);
                    return;
                }
                if header.hovered() && !over_header_button {
                    ui.ctx().set_cursor_icon(CursorIcon::Grab);
                }
                if close {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    return;
                }
                if expand {
                    self.exit_mini_mode(ctx);
                    return;
                }

                // ── visualiser, between the track info and the buttons ─────
                // The full player's display has a large clock and ticker; the
                // compact variant draws only the selected visualiser in a
                // small framed area that fits the remaining space.
                const TRANSPORT_H: f32 = 40.0;
                const ROW_GAP: f32 = 4.0;
                let show_visualizer = self.config.mini_show_visualizer;
                let viz_h = (content_h - 44.0 - TRANSPORT_H - ROW_GAP * 2.0).max(60.0);
                if show_visualizer {
                    ui.add_space(ROW_GAP);
                    let (viz_rect, viz) =
                        ui.allocate_exact_size(vec2(ui.available_width(), viz_h), Sense::click());
                    match self.viz_mode {
                        VizMode::Scope => self.paint_scope(ui, &t, viz_rect, true),
                        VizMode::Vu => self.paint_display_vu(ui, &t, viz_rect, true),
                        VizMode::Spectrum => self.paint_spectrum(ui, &t, viz_rect, true),
                        VizMode::Spectrogram => self.paint_spectrogram(ui, &t, viz_rect, true),
                        VizMode::Oscilloscope => self.paint_oscilloscope(ui, &t, viz_rect, true),
                        VizMode::PianoRoll => self.paint_piano_roll(ui, &t, viz_rect, true),
                        VizMode::PitchGraph => self.paint_pitch_graph(ui, &t, viz_rect, true),
                        VizMode::MemoryHeatMap => self.paint_heat_map(ui, &t, viz_rect, true),
                        VizMode::Filter => self.paint_filter(ui, &t, viz_rect, true),
                        VizMode::Adsr => self.paint_adsr(ui, &t, viz_rect, true),
                        VizMode::RasterBars => self.paint_raster_bars(ui, &t, viz_rect, true),
                        VizMode::Plasma => self.paint_plasma(ui, &t, viz_rect, true),
                        VizMode::Starfield => self.paint_starfield(ui, &t, viz_rect, true),
                        VizMode::Checkerboard => self.paint_checkerboard(ui, &t, viz_rect, true),
                        VizMode::Registers => self.paint_registers(ui, &t, viz_rect, true),
                    }
                    // Mini-only shortcut: double-click the visualiser to cycle to
                    // the next one, without opening the full shell's selector.
                    if self.mini_mode && viz.double_clicked() {
                        let next = VizMode::ALL
                            .iter()
                            .position(|mode| *mode == self.viz_mode)
                            .map_or(0, |i| (i + 1) % VizMode::ALL.len());
                        self.viz_mode = VizMode::ALL[next];
                    }
                    let _ = viz.on_hover_text("Double-click for next visualisation");
                } else {
                    ui.add_space(viz_h + ROW_GAP * 2.0);
                }

                // ── transport and seek bar share the same row ──────────────
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), TRANSPORT_H),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        const PREV_SIZE: f32 = 30.0;
                        const PLAY_SIZE: f32 = 40.0;
                        const NEXT_SIZE: f32 = 30.0;
                        const GAP: f32 = 10.0;
                        if transport_button(ui, &t, "prev", PREV_SIZE, false, "Previous track")
                            .clicked()
                        {
                            self.prev_track();
                        }
                        ui.add_space(GAP);
                        if transport_button(
                            ui,
                            &t,
                            if self.paused { "play" } else { "pause" },
                            PLAY_SIZE,
                            true,
                            "Play / pause",
                        )
                        .clicked()
                        {
                            self.toggle_pause();
                        }
                        ui.add_space(GAP);
                        if transport_button(ui, &t, "next", NEXT_SIZE, false, "Next track")
                            .clicked()
                        {
                            self.next_track();
                        }
                        // A short gap before the bar, then leave room in the
                        // corner for the resize grip.
                        ui.add_space(12.0);
                        let elapsed = self.current_elapsed();
                        let total = self.song_timeout;
                        let fraction =
                            (elapsed.as_secs_f32() / total.as_secs_f32().max(1.0)).clamp(0.0, 1.0);
                        let bar_w = (ui.available_width() - 18.0).max(40.0);
                        ui.allocate_ui_with_layout(
                            vec2(bar_w, TRANSPORT_H),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                if let Some(f) = seek_bar(ui, &t, fraction) {
                                    self.seek_to_fraction(f);
                                }
                            },
                        );
                    },
                );

                // Frameless windows have no native sizing border, so the OS
                // cannot resize them by dragging an edge. Put the grip in the
                // actual window corner; the panel margin clips interactions,
                // so widen the clip rect while the handle is registered.
                let screen = ctx.screen_rect();
                let grip_rect = Rect::from_min_size(
                    pos2(screen.right() - 18.0, screen.bottom() - 18.0),
                    Vec2::splat(18.0),
                );
                let clip = ui.clip_rect();
                ui.set_clip_rect(clip.expand(12.0));
                let grip = ui.interact(
                    grip_rect,
                    ui.id().with("mini-resize"),
                    Sense::click_and_drag(),
                );
                if grip.drag_started() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(
                        egui::ResizeDirection::SouthEast,
                    ));
                }
                if grip.hovered() {
                    ctx.set_cursor_icon(CursorIcon::ResizeNwSe);
                }
                // Inset the strokes slightly so they stay visible at the corner.
                let anchor = pos2(grip_rect.right() - 6.0, grip_rect.bottom() - 6.0);
                let grip_color = if grip.hovered() {
                    t.accent
                } else {
                    t.text_faint
                };
                for i in 0..3 {
                    let len = 4.0 + i as f32 * 4.0;
                    ui.painter().line_segment(
                        [
                            pos2(anchor.x - len, anchor.y),
                            pos2(anchor.x, anchor.y - len),
                        ],
                        Stroke::new(1.5_f32, grip_color),
                    );
                }
                ui.set_clip_rect(clip);
            });
    }

    // ── keyboard ────────────────────────────────────────────────────────────

    fn keyboard_shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.wants_keyboard_input() {
            return;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Space)) {
            self.toggle_pause();
        }
        if ctx.input(|i| i.key_pressed(egui::Key::ArrowRight) && i.modifiers.shift) {
            self.next_track();
        }
        if ctx.input(|i| i.key_pressed(egui::Key::ArrowLeft) && i.modifiers.shift) {
            self.prev_track();
        }
        if ctx.input(|i| i.key_pressed(egui::Key::S) && !i.modifiers.any()) {
            self.stop_playback();
        }
        if ctx.input(|i| i.key_pressed(egui::Key::O) && i.modifiers.command) {
            self.open_file_dialog();
        }
        if ctx.input(|i| i.key_pressed(egui::Key::M) && i.modifiers.command) {
            if self.mini_mode {
                self.exit_mini_mode(ctx);
            } else {
                self.enter_mini_mode(ctx);
            }
        }
    }

    // ── mode bar ────────────────────────────────────────────────────────────

    fn mode_bar(&mut self, ctx: &egui::Context) {
        let t = Tokens::get(ctx);
        egui::TopBottomPanel::top("sidcraft_mode_bar")
            .exact_height(48.0)
            .frame(
                egui::Frame::NONE
                    .fill(t.titlebar)
                    .inner_margin(Margin {
                        left: 8,
                        right: 4,
                        top: 4,
                        bottom: 4,
                    })
                    .stroke(Stroke::NONE),
            )
            .show(ctx, |ui| {
                let bar_rect = ui.available_rect_before_wrap();
                ui.allocate_rect(bar_rect, Sense::hover());
                let width = bar_rect.width();
                let left_width = (width * 0.42).min(320.0);
                let right_width = 168.0_f32.min(width * 0.35);
                let search_width = (width - left_width - right_width - 12.0)
                    .min(width - left_width * 2.0 - 8.0)
                    .min(width - right_width * 2.0 - 8.0)
                    .min(240.0)
                    .max(0.0);

                let left_rect = Rect::from_min_max(
                    bar_rect.min,
                    pos2(bar_rect.left() + left_width, bar_rect.bottom()),
                );
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(left_rect)
                        .layout(Layout::left_to_right(Align::Center)),
                    |ui| {
                        egui::menu::bar(ui, |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            self.menus(ui);
                        });
                    },
                );

                if search_width >= 80.0 {
                    let search_rect = Rect::from_center_size(
                        pos2(bar_rect.center().x, bar_rect.center().y),
                        vec2(search_width, bar_rect.height()),
                    );
                    ui.scope_builder(egui::UiBuilder::new().max_rect(search_rect), |ui| {
                        let response = search_box(
                            ui,
                            &t,
                            &mut self.global_search,
                            search_width,
                            "Search HVSC tunes",
                        );
                        if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            self.hvsc_search_query = self.global_search.clone();
                            self.view = View::Hvsc;
                            self.start_hvsc_search();
                        }
                    });
                }

                let right_rect = Rect::from_min_max(
                    pos2(bar_rect.right() - right_width, bar_rect.top()),
                    bar_rect.max,
                );
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(right_rect)
                        .layout(Layout::right_to_left(Align::Center)),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        if icon_button(ui, &t, "mini", 32.0, false, "Mini player (Ctrl+M)")
                            .clicked()
                        {
                            self.enter_mini_mode(ui.ctx());
                        }
                        if icon_button(
                            ui,
                            &t,
                            "panel-right",
                            32.0,
                            self.right_open,
                            "Toggle inspector",
                        )
                        .clicked()
                        {
                            self.right_open = !self.right_open;
                        }
                        if icon_button(
                            ui,
                            &t,
                            "panel-left",
                            32.0,
                            self.left_open,
                            "Toggle tool panel",
                        )
                        .clicked()
                        {
                            self.left_open = !self.left_open;
                        }
                        let theme_tip = if t.dark() {
                            "Switch to light theme"
                        } else {
                            "Switch to dark theme"
                        };
                        let (theme_rect, theme_resp) =
                            ui.allocate_exact_size(Vec2::splat(30.0), Sense::click());
                        let theme_bg = if theme_resp.hovered() {
                            t.hover
                        } else {
                            t.titlebar
                        };
                        if theme_resp.hovered() {
                            ui.painter()
                                .rect_filled(theme_rect, CornerRadius::same(6), theme_bg);
                        }
                        paint_theme_icon(
                            ui.painter(),
                            theme_rect.shrink(6.0),
                            t.dark(),
                            if theme_resp.hovered() {
                                t.accent
                            } else {
                                t.text
                            },
                            theme_bg,
                        );
                        if theme::hand(theme_resp).on_hover_text(theme_tip).clicked() {
                            self.theme_pref = if t.dark() {
                                ThemePreference::Light
                            } else {
                                ThemePreference::Dark
                            };
                        }
                        if icon_button(ui, &t, "info", 30.0, false, "About SidCraft").clicked() {
                            self.show_about = true;
                        }
                    },
                );
            });
    }

    fn shortcut_menu_item(
        ui: &mut egui::Ui,
        label: &str,
        shortcut: &str,
        t: &Tokens,
    ) -> Response {
        let mut job = egui::text::LayoutJob::default();
        job.append(
            label,
            0.0,
            egui::text::TextFormat::simple(theme::regular(12.5), t.text),
        );
        job.append(
            shortcut,
            16.0,
            egui::text::TextFormat::simple(theme::regular(10.5), t.text_faint),
        );
        ui.add(egui::Button::new(job))
    }

    fn menus(&mut self, ui: &mut egui::Ui) {
        let t = Tokens::get(ui.ctx());
        ui.menu_button(
            RichText::new("FILE")
                .font(theme::semibold(13.5))
                .color(t.text_faint),
            |ui| {
                if ui.button("Open SID or playlist…").clicked() {
                    ui.close_menu();
                    self.open_file_dialog();
                }
                ui.separator();
                if ui.button("Quit").clicked() {
                    ui.close_menu();
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            },
        );

        ui.menu_button(
            RichText::new("PLAYBACK")
                .font(theme::semibold(13.5))
                .color(t.text_faint),
            |ui| {
                let pause_label = if self.paused {
                    "Play / Pause"
                } else {
                    "Pause"
                };
                if Self::shortcut_menu_item(ui, pause_label, "Space", &t).clicked() {
                    ui.close_menu();
                    self.toggle_pause();
                }
                if Self::shortcut_menu_item(ui, "Stop", "S", &t).clicked() {
                    ui.close_menu();
                    self.stop_playback();
                }
                ui.separator();
                if Self::shortcut_menu_item(ui, "Previous track", "Shift+Left", &t).clicked() {
                    ui.close_menu();
                    self.prev_track();
                }
                if Self::shortcut_menu_item(ui, "Next track", "Shift+Right", &t).clicked() {
                    ui.close_menu();
                    self.next_track();
                }
                ui.separator();
                let can_prev = self.current_song > 1;
                let can_next = self.current_song < self.total_songs;
                if ui
                    .add_enabled(can_prev, egui::Button::new("Previous subsong"))
                    .clicked()
                {
                    ui.close_menu();
                    self.change_subsong(self.current_song - 1);
                }
                if ui
                    .add_enabled(can_next, egui::Button::new("Next subsong"))
                    .clicked()
                {
                    ui.close_menu();
                    self.change_subsong(self.current_song + 1);
                }
                ui.separator();
                if ui.button("Cycle SID chip (6581 / 8580)").clicked() {
                    ui.close_menu();
                    self.cycle_chip_model();
                }
                let mut ekv = self.ekv_filter;
                if ui.checkbox(&mut ekv, "EKV transistor filter").changed() {
                    self.set_ekv_filter(ekv);
                }
            },
        );

        ui.menu_button(
            RichText::new("VIEW")
                .font(theme::semibold(13.5))
                .color(t.text_faint),
            |ui| {
                for view in [
                    View::Home,
                    View::Player,
                    View::Playlist,
                    View::History,
                    View::Hvsc,
                    View::RandomList,
                    View::MyStil,
                    View::Export,
                    View::Connect,
                    View::Stats,
                    View::Settings,
                    View::Manual,
                ] {
                    if ui
                        .add(egui::Button::new(view.label()).selected(self.view == view))
                        .clicked()
                    {
                        ui.close_menu();
                        self.view = view;
                        if view != View::Home {}
                    }
                }
                ui.separator();
                let mut left = self.left_open;
                if ui.checkbox(&mut left, "Tool panel").changed() {
                    self.left_open = left;
                }
                let mut right = self.right_open;
                if ui.checkbox(&mut right, "Inspector").changed() {
                    self.right_open = right;
                }
                ui.separator();
                for pref in [
                    ThemePreference::System,
                    ThemePreference::Light,
                    ThemePreference::Dark,
                ] {
                    if ui
                        .add(
                            egui::Button::new(format!("{} theme", pref.label()))
                                .selected(self.theme_pref == pref),
                        )
                        .clicked()
                    {
                        self.theme_pref = pref;
                    }
                }
            },
        );

        ui.menu_button(
            RichText::new("HELP")
                .font(theme::semibold(13.5))
                .color(t.text_faint),
            |ui| {
                if ui
                    .add(egui::Button::new("Manual").selected(self.view == View::Manual))
                    .clicked()
                {
                    ui.close_menu();
                    self.view = View::Manual;
                }
                ui.separator();
                let busy = self.update_busy();
                let has_result = matches!(
                    self.update_phase,
                    UpdatePhase::Available | UpdatePhase::Ready(_)
                );
                let label = if has_result {
                    "Show Update…"
                } else {
                    "Check for Updates…"
                };
                if ui.add_enabled(!busy, egui::Button::new(label)).clicked() {
                    ui.close_menu();
                    if has_result {
                        self.show_update_dialog = true;
                    } else {
                        self.start_update_check(true);
                    }
                }
                if ui.button("Donate").clicked() {
                    ui.close_menu();
                    open_url(DONATE_URL);
                }
                ui.separator();
                if ui.button("About SidCraft").clicked() {
                    ui.close_menu();
                    self.show_about = true;
                }
            },
        );
    }

    // ── left tool panel ─────────────────────────────────────────────────────

    fn left_panel(&mut self, ctx: &egui::Context) {
        let t = Tokens::get(ctx);
        egui::SidePanel::left("sidcraft_tools")
            .resizable(true)
            .default_width(244.0)
            .min_width(204.0)
            .max_width(340.0)
            .frame(
                egui::Frame::NONE
                    .fill(t.panel)
                    .inner_margin(Margin {
                        left: 14,
                        right: 14,
                        top: 12,
                        bottom: 10,
                    })
                    .stroke(Stroke::new(1.0_f32, t.divider)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let title_w =
                        (ui.available_width() - 26.0 - ui.spacing().item_spacing.x).max(1.0);
                    ui.add_sized(
                        [title_w, 26.0],
                        egui::Label::new(
                            RichText::new("Tools")
                                .font(theme::semibold(15.5))
                                .color(t.text),
                        ),
                    );
                    if icon_button(ui, &t, "x", 26.0, false, "Close panel").clicked() {
                        self.left_open = false;
                    }
                });
                ui.add_space(4.0);
                ui.separator();
                ui.add_space(6.0);

                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_max_width((ui.available_width() - 14.0).max(0.0));
                        ui.add_space(2.0);

                        if tool_row(
                            ui,
                            &t,
                            "home",
                            "Home",
                            "Overview and recent tunes",
                            self.view == View::Home,
                        )
                        .clicked()
                        {
                            self.view = View::Home;
                        }
                        if tool_row(
                            ui,
                            &t,
                            "music",
                            "Player",
                            "Now playing and visualiser",
                            self.view == View::Player,
                        )
                        .clicked()
                        {
                            self.view = View::Player;
                        }
                        let playlist_info = format!(
                            "{} - {} tracks",
                            playlist_display_name(&self.playlist_path),
                            self.playlist.len()
                        );
                        if tool_row(
                            ui,
                            &t,
                            "list",
                            "Playlist",
                            &playlist_info,
                            self.view == View::Playlist,
                        )
                        .clicked()
                        {
                            self.view = View::Playlist;
                        }
                        if tool_row(
                            ui,
                            &t,
                            "clock",
                            "History",
                            "Recently played tunes and ratings",
                            self.view == View::History,
                        )
                        .clicked()
                        {
                            self.view = View::History;
                        }
                        if tool_row(
                            ui,
                            &t,
                            "globe",
                            "HVSC browser",
                            "Search the High Voltage SID Collection",
                            self.view == View::Hvsc,
                        )
                        .clicked()
                        {
                            self.view = View::Hvsc;
                        }
                        if tool_row(
                            ui,
                            &t,
                            "shuffle",
                            "Random List",
                            "Random playlists from HVSC collections",
                            self.view == View::RandomList,
                        )
                        .clicked()
                        {
                            self.view = View::RandomList;
                        }
                        if tool_row(
                            ui,
                            &t,
                            "pencil",
                            "MySTIL",
                            "Personal SID tune notes",
                            self.view == View::MyStil,
                        )
                        .clicked()
                        {
                            self.view = View::MyStil;
                        }
                        if tool_row(
                            ui,
                            &t,
                            "save",
                            "Export",
                            "Render to WAV, FLAC or MP3",
                            self.view == View::Export,
                        )
                        .clicked()
                        {
                            self.view = View::Export;
                        }
                        if tool_row(
                            ui,
                            &t,
                            "wifi",
                            "Connect",
                            "LAN stream & remote control",
                            self.view == View::Connect,
                        )
                        .clicked()
                        {
                            self.view = View::Connect;
                        }
                        if tool_row(
                            ui,
                            &t,
                            "chart",
                            "Statistics",
                            "Personal SID listening rankings",
                            self.view == View::Stats,
                        )
                        .clicked()
                        {
                            self.view = View::Stats;
                        }
                        if tool_row(
                            ui,
                            &t,
                            "gear",
                            "Settings",
                            "Appearance, audio and emulation",
                            self.view == View::Settings,
                        )
                        .clicked()
                        {
                            self.view = View::Settings;
                        }
                    });
            });
    }

    // ── right rail ──────────────────────────────────────────────────────────

    fn right_rail(&mut self, ctx: &egui::Context) {
        let t = Tokens::get(ctx);
        egui::SidePanel::right("sidcraft_rail")
            .exact_width(48.0)
            .frame(
                egui::Frame::NONE
                    .fill(t.chrome)
                    .inner_margin(Margin::symmetric(1, 8))
                    .stroke(Stroke::new(1.0_f32, t.divider)),
            )
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    if icon_button(ui, &t, "home", 34.0, self.view == View::Home, "Home").clicked()
                    {
                        self.view = View::Home;
                    }
                    if icon_button(ui, &t, "music", 34.0, self.view == View::Player, "Player")
                        .clicked()
                    {
                        self.view = View::Player;
                    }
                    if icon_button(
                        ui,
                        &t,
                        "list",
                        34.0,
                        self.view == View::Playlist,
                        "Playlist",
                    )
                    .clicked()
                    {
                        self.view = View::Playlist;
                    }
                    if icon_button(ui, &t, "clock", 34.0, self.view == View::History, "History")
                        .clicked()
                    {
                        self.view = View::History;
                    }
                    if icon_button(
                        ui,
                        &t,
                        "globe",
                        34.0,
                        self.view == View::Hvsc,
                        "HVSC browser",
                    )
                    .clicked()
                    {
                        self.view = View::Hvsc;
                    }
                    if icon_button(
                        ui,
                        &t,
                        "shuffle",
                        34.0,
                        self.view == View::RandomList,
                        "Random List",
                    )
                    .clicked()
                    {
                        self.view = View::RandomList;
                    }
                    if icon_button(
                        ui,
                        &t,
                        "pencil",
                        34.0,
                        self.view == View::MyStil,
                        "MySTIL notes",
                    )
                    .clicked()
                    {
                        self.view = View::MyStil;
                    }
                    if icon_button(ui, &t, "save", 34.0, self.view == View::Export, "Export")
                        .clicked()
                    {
                        self.view = View::Export;
                    }
                    if icon_button(ui, &t, "wifi", 34.0, self.view == View::Connect, "Connect")
                        .clicked()
                    {
                        self.view = View::Connect;
                    }
                    if icon_button(
                        ui,
                        &t,
                        "chart",
                        34.0,
                        self.view == View::Stats,
                        "Statistics",
                    )
                    .clicked()
                    {
                        self.view = View::Stats;
                    }
                    if icon_button(
                        ui,
                        &t,
                        "gear",
                        34.0,
                        self.view == View::Settings,
                        "Settings",
                    )
                    .clicked()
                    {
                        self.view = View::Settings;
                    }
                    if icon_button(ui, &t, "book", 34.0, self.view == View::Manual, "Manual")
                        .clicked()
                    {
                        self.view = View::Manual;
                    }
                });

                ui.with_layout(Layout::bottom_up(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    if icon_button(ui, &t, "next", 32.0, false, "Next track").clicked() {
                        self.next_track();
                    }
                    if icon_button(
                        ui,
                        &t,
                        if self.paused { "play" } else { "pause" },
                        32.0,
                        false,
                        "Play / pause",
                    )
                    .clicked()
                    {
                        self.toggle_pause();
                    }
                    if icon_button(ui, &t, "prev", 32.0, false, "Previous track").clicked() {
                        self.prev_track();
                    }
                    if icon_button(
                        ui,
                        &t,
                        "plus",
                        32.0,
                        false,
                        "Add current track to playlist",
                    )
                    .clicked()
                    {
                        self.add_current_to_playlist();
                    }
                });
            });
    }

    // ── right inspector ─────────────────────────────────────────────────────

    fn right_panel(&mut self, ctx: &egui::Context) {
        let t = Tokens::get(ctx);
        egui::SidePanel::right("sidcraft_inspector")
            .resizable(true)
            .default_width(300.0)
            .min_width(250.0)
            .max_width(430.0)
            .frame(egui::Frame::NONE.fill(t.panel))
            .show(ctx, |ui| {
                paint_release_artwork(
                    ui,
                    self.release_artwork_texture
                        .as_ref()
                        .map(|(_, texture)| texture),
                    self.release_artwork_reveal_started_at,
                    &self.release_artwork_reveal_order,
                    ui.max_rect(),
                    self.artwork_opacity,
                );

                egui::Frame::NONE
                    .inner_margin(Margin {
                        left: 14,
                        right: 14,
                        top: 12,
                        bottom: 10,
                    })
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let title_w =
                                (ui.available_width() - 26.0 - ui.spacing().item_spacing.x)
                                    .max(1.0);
                            ui.add_sized(
                                [title_w, 26.0],
                                egui::Label::new(
                                    RichText::new("Now playing")
                                        .font(theme::semibold(15.5))
                                        .color(t.text),
                                ),
                            );
                            if icon_button(ui, &t, "x", 26.0, false, "Close panel").clicked() {
                                self.right_open = false;
                            }
                        });
                        ui.add_space(4.0);
                        ui.separator();
                        ui.add_space(6.0);
                    });

                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Frame::NONE
                            .inner_margin(Margin {
                                left: 14,
                                right: 14,
                                top: 2,
                                bottom: 16,
                            })
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());

                                let title = self.track_title();
                                ui.label(
                                    RichText::new(title)
                                        .font(theme::semibold(17.0))
                                        .color(t.text),
                                );
                                let author = if self.sid_file.author.is_empty() {
                                    "Unknown author".to_string()
                                } else {
                                    self.sid_file.author.clone()
                                };
                                ui.label(
                                    RichText::new(author)
                                        .font(theme::regular(12.5))
                                        .color(t.text_muted),
                                );
                                if !self.sid_file.released.is_empty() {
                                    ui.label(
                                        RichText::new(&self.sid_file.released)
                                            .font(theme::regular(11.5))
                                            .color(t.text_faint),
                                    );
                                }

                                ui.add_space(10.0);
                                ui.horizontal_wrapped(|ui| {
                                    badge(ui, self.clock_label(), t.accent_soft, t.accent_text);
                                    badge(ui, self.chip_label(), t.hover, t.text_muted);
                                    badge(ui, self.sid_count_label(), t.hover, t.text_muted);
                                    badge(
                                        ui,
                                        &format!("{}/{}", self.current_song, self.total_songs),
                                        t.hover,
                                        t.text_muted,
                                    );
                                });

                                // Star rating and play count for the loaded file.
                                if !self.sid_file.md5.is_empty() {
                                    let stars = self.library.stars(&self.sid_file.md5);
                                    let plays = self
                                        .library
                                        .rating(&self.sid_file.md5)
                                        .map_or(0, |rating| rating.plays);
                                    ui.add_space(8.0);
                                    ui.horizontal(|ui| {
                                        if let Some(new) = rating_stars(ui, &t, stars) {
                                            self.set_active_rating(new);
                                        }
                                        ui.label(
                                            RichText::new(if plays > 0 {
                                                format!(
                                                    "{plays} play{}",
                                                    if plays == 1 { "" } else { "s" }
                                                )
                                            } else {
                                                "Not played yet".to_string()
                                            })
                                            .font(theme::regular(10.5))
                                            .color(t.text_faint),
                                        );
                                    });
                                }

                                ui.add_space(16.0);
                                section_title(ui, &t, "Properties");
                                property_row_right(ui, &t, "Format", &self.sid_file.magic);
                                property_row_right(ui, &t, "Songs", &self.total_songs.to_string());
                                property_row_right(
                                    ui,
                                    &t,
                                    "Subsong",
                                    &format!("{} of {}", self.current_song, self.total_songs),
                                );
                                if let Some(player) = self.active_player_name.as_deref() {
                                    property_row_right(ui, &t, "Player", player);
                                }
                                let stil = self.active_stil_info().map(|entry| {
                                    (
                                        entry.title.clone(),
                                        entry.artist.clone(),
                                        entry.comment.clone(),
                                    )
                                });
                                let mut stil_comment_data: Option<(String, String)> = None;
                                if let Some((title, artist, comment)) = &stil {
                                    if let Some(title) = title {
                                        property_row_right_elided(ui, &t, "STIL title", title, 25);
                                    }
                                    if let Some(artist) = artist {
                                        property_row_right_elided(
                                            ui,
                                            &t,
                                            "STIL artist",
                                            artist,
                                            25,
                                        );
                                    }
                                    if let Some(comment) = comment {
                                        stil_comment_data = Some((
                                            title
                                                .clone()
                                                .unwrap_or_else(|| self.sid_file.name.clone()),
                                            comment.clone(),
                                        ));
                                    }
                                }
                                let load = self.sid_file.load_address;
                                let init = self.sid_file.init_address;
                                let play = self.sid_file.play_address;
                                let size = self.sid_file.data.len();
                                let end = load
                                    .wrapping_add(size as u16)
                                    .wrapping_sub(u16::from(size != 0));
                                property_row_right(
                                    ui,
                                    &t,
                                    "Memory range",
                                    &format!("${load:04X}-${end:04X}, {size} bytes"),
                                );
                                property_row_right(
                                    ui,
                                    &t,
                                    "Load-Init-Play",
                                    &format!("${load:04X}-${init:04X}-${play:04X}"),
                                );
                                property_row_right(
                                    ui,
                                    &t,
                                    "Filter",
                                    if self.ekv_filter {
                                        "EKV on"
                                    } else {
                                        "Standard"
                                    },
                                );

                                let has_releases = self.active_sid_hvsc_path().is_some();
                                if has_releases || stil_comment_data.is_some() {
                                    ui.add_space(12.0);
                                    ui.horizontal(|ui| {
                                        ui.add_space(14.0);
                                        if has_releases {
                                            let fetch = ui.add(
                                                egui::Label::new(
                                                    RichText::new("Releases using this SID")
                                                        .font(theme::regular(12.0))
                                                        .color(t.accent_text)
                                                        .underline(),
                                                )
                                                .sense(egui::Sense::click()),
                                            );
                                            let fetch = fetch
                                                .on_hover_cursor(egui::CursorIcon::PointingHand);
                                            if fetch.clicked() {
                                                self.fetch_sid_releases();
                                            }
                                            if stil_comment_data.is_some() {
                                                ui.add_space(12.0);
                                            }
                                        }
                                        if let Some((title, comment)) = stil_comment_data {
                                            let link = ui.add(
                                                egui::Label::new(
                                                    RichText::new("STIL Comment")
                                                        .font(theme::regular(12.0))
                                                        .color(t.accent_text)
                                                        .underline(),
                                                )
                                                .sense(Sense::click()),
                                            );
                                            if link
                                                .on_hover_cursor(CursorIcon::PointingHand)
                                                .clicked()
                                            {
                                                self.stil_comment =
                                                    Some(StilCommentDialog { title, comment });
                                            }
                                        }
                                    });
                                }

                                ui.horizontal(|ui| {
                                    ui.add_space(14.0);
                                    if let Some(source) = self.current_source.clone() {
                                        let label = if self
                                            .my_stil
                                            .find(&source, self.current_song)
                                            .is_some()
                                        {
                                            "Add/edit MySTIL note"
                                        } else {
                                            "Add MySTIL note"
                                        };
                                        let link = ui.add(
                                            egui::Label::new(
                                                RichText::new(label)
                                                    .font(theme::regular(12.0))
                                                    .color(t.accent_text)
                                                    .underline(),
                                            )
                                            .sense(Sense::click()),
                                        );
                                        if link.on_hover_cursor(CursorIcon::PointingHand).clicked()
                                        {
                                            self.open_mystil_editor(source, self.current_song);
                                        }
                                    }
                                });

                                ui.add_space(16.0);
                                section_title(ui, &t, "Voices");
                                ui.add_space(4.0);
                                if let Some(voice) = voice_meters(
                                    ui,
                                    &t,
                                    &self.vu_meter.levels,
                                    &self.vu_meter.peaks,
                                    &self.voice_mutes,
                                ) {
                                    let muted =
                                        self.voice_mutes.get(voice).copied().unwrap_or(false);
                                    if let Some(mut p) = try_lock_player(&self.player) {
                                        p.set_voice_muted(voice, !muted);
                                        if let Some(slot) = self.voice_mutes.get_mut(voice) {
                                            *slot = !muted;
                                        }
                                    }
                                }
                            });
                    });
            });
    }

    // ── status bar ──────────────────────────────────────────────────────────

    fn status_bar(&mut self, ctx: &egui::Context) {
        let t = Tokens::get(ctx);
        egui::TopBottomPanel::bottom("sidcraft_status")
            .exact_height(26.0)
            .frame(
                egui::Frame::NONE
                    .fill(t.chrome)
                    .inner_margin(Margin::symmetric(10, 0))
                    .stroke(Stroke::new(1.0_f32, t.divider)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    let status = if self.status_timer.elapsed().as_secs() < 4 {
                        self.status_message.clone()
                    } else {
                        "Ready".to_string()
                    };
                    ui.label(
                        RichText::new(status)
                            .font(theme::regular(11.5))
                            .color(t.text_muted),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!(
                                "{}  ·  {}  ·  {}  ·  {} Hz",
                                self.clock_label(),
                                self.chip_label(),
                                self.sid_count_label(),
                                self.sample_rate
                            ))
                            .font(theme::mono(10.5))
                            .color(t.text_faint),
                        );
                    });
                });
            });
    }

    // ── central workspace ───────────────────────────────────────────────────

    fn central(&mut self, ctx: &egui::Context) {
        let t = Tokens::get(ctx);
        let view = self.view;
        if view != View::MyStil {
            self.last_mystil_scroll_target = None;
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(t.pasteboard))
            .show(ctx, |ui| match view {
                View::Home => self.home_view(ui),
                View::Player => {
                    let opacity = self.player_bg_opacity.clamp(0.05, 0.25);
                    if self.player_bg_enabled {
                        if let Some(tex) =
                            player_bg_texture(ui.ctx(), &mut self.cached_player_bg, self.player_bg_image)
                        {
                            let panel_rect = ui.max_rect();
                            let uv = self.player_bg_anim.uv(
                                panel_rect.size(),
                                tex.size_vec2(),
                                Instant::now(),
                                !self.paused,
                            );
                            ui.painter().image(
                                tex.id(),
                                panel_rect,
                                uv,
                                Color32::WHITE.gamma_multiply(opacity),
                            );
                        }
                    } else {
                        self.cached_player_bg = None;
                    }
                    self.player_view(ui);
                }
                View::Playlist => self.playlist_view(ui),
                View::History => self.history_view(ui),
                View::Hvsc => self.hvsc_view(ui),
                View::RandomList => self.random_list_view(ui),
                View::Export => self.export_view(ui),
                View::Connect => self.connect_view(ui),
                View::Stats => self.stats_view(ui),
                View::Settings => self.settings_view(ui),
                View::MyStil => self.my_stil_view(ui),
                View::Manual => crate::manual::manual_view(ui),
            });
    }

    fn stats_view(&mut self, ui: &mut egui::Ui) {
        if self.cached_stats.is_none() {
            self.cached_stats = Some(crate::engine::stats::compute(&self.library));
        }
        if let Some(stats) = self.cached_stats.as_ref() {
            if let Some(action) = self.stats_panel.ui(ui, stats) {
                match action {
                    stats::StatsAction::PlayTune(source) => self.play_stats_tune(source),
                }
            }
        }
    }

    fn home_view(&mut self, ui: &mut egui::Ui) {
        let t = Tokens::get(ui.ctx());
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Frame::NONE
                    .inner_margin(Margin {
                        left: 36,
                        right: 36,
                        top: 28,
                        bottom: 28,
                    })
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let logo_size = 72.0;
                            if let Some(texture) = crate::app_icon::texture(ui.ctx()) {
                                ui.add(
                                    egui::Image::from_texture(&texture)
                                        .fit_to_exact_size(vec2(logo_size, logo_size)),
                                );
                            }
                            ui.add_space(12.0);
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new("Welcome to SidCraft")
                                        .font(theme::semibold(24.0))
                                        .color(t.text),
                                );
                                ui.label(
                                    RichText::new(
                                        "C64 SID player with a DJ mode, HVSC browser, and more...",
                                    )
                                    .font(theme::regular(14.0))
                                    .color(t.text_muted),
                                );
                            });
                        });
                        ui.add_space(16.0);

                        // Now-playing card.
                        egui::Frame::NONE
                            .fill(t.card)
                            .stroke(Stroke::new(1.0_f32, t.border))
                            .corner_radius(CornerRadius::same(12))
                            .inner_margin(Margin::same(16))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    let (icon_rect, _) =
                                        ui.allocate_exact_size(vec2(44.0, 44.0), Sense::hover());
                                    ui.painter().rect_filled(
                                        icon_rect,
                                        CornerRadius::same(10),
                                        t.accent_soft,
                                    );
                                    paint_icon(
                                        ui.painter(),
                                        icon_rect.shrink(9.0),
                                        "music",
                                        t.accent,
                                        1.7,
                                    );
                                    ui.add_space(4.0);
                                    ui.vertical(|ui| {
                                        ui.label(
                                            RichText::new(self.track_title())
                                                .font(theme::semibold(16.0))
                                                .color(t.text),
                                        );
                                        let subtitle = if self.sid_file.author.is_empty() {
                                            "Select a tune to start playing".to_string()
                                        } else {
                                            format!(
                                                "{}  ·  {}  ·  {}",
                                                self.sid_file.author,
                                                self.sid_file.released,
                                                self.clock_label()
                                            )
                                        };
                                        ui.label(
                                            RichText::new(subtitle)
                                                .font(theme::regular(12.0))
                                                .color(t.text_muted),
                                        );
                                    });
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if primary_button(
                                            ui,
                                            &t,
                                            if self.paused { "Play" } else { "Pause" },
                                        )
                                        .clicked()
                                        {
                                            self.toggle_pause();
                                        }
                                        if secondary_button(ui, &t, "Open file").clicked() {
                                            self.open_file_dialog();
                                        }
                                    });
                                });
                                ui.add_space(12.0);
                                let total = self.song_timeout.as_secs_f32().max(1.0);
                                let fraction =
                                    (self.current_elapsed().as_secs_f32() / total).clamp(0.0, 1.0);
                                if let Some(f) = seek_bar(ui, &t, fraction) {
                                    self.seek_to_fraction(f);
                                }
                            });

                        ui.add_space(24.0);
                        ui.label(
                            RichText::new("Quick actions")
                                .font(theme::semibold(17.0))
                                .color(t.text),
                        );
                        ui.add_space(8.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(14.0, 14.0);
                            let cards = [
                                (
                                    View::Player,
                                    "music",
                                    "Player",
                                    "Watch the voices and control playback",
                                ),
                                (
                                    View::Playlist,
                                    "list",
                                    "Playlist",
                                    "Open, reorder and play your m3u tracks",
                                ),
                                (
                                    View::History,
                                    "clock",
                                    "History",
                                    "Recently played tunes and ratings",
                                ),
                                (
                                    View::Hvsc,
                                    "globe",
                                    "HVSC browser",
                                    "Search the High Voltage SID Collection",
                                ),
                                (
                                    View::RandomList,
                                    "shuffle",
                                    "Random List",
                                    "Build a random playlist from HVSC",
                                ),
                                (
                                    View::MyStil,
                                    "pencil",
                                    "MySTIL",
                                    "Personal notes for SID tunes",
                                ),
                                (View::Export, "save", "Export", "Render to WAV, FLAC or MP3"),
                                (
                                    View::Connect,
                                    "wifi",
                                    "Connect",
                                    "LAN stream & remote control",
                                ),
                                (
                                    View::Settings,
                                    "gear",
                                    "Settings",
                                    "Theme, emulation and visualiser",
                                ),
                                (
                                    View::Manual,
                                    "book",
                                    "Manual",
                                    "Read the SidCraft end-user guide",
                                ),
                            ];
                            for (view, icon, title, blurb) in cards {
                                if tool_card(ui, &t, icon, title, blurb, t.voice(view as usize))
                                    .clicked()
                                {
                                    self.view = view;
                                }
                            }
                        });

                        ui.add_space(26.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Playlist")
                                    .font(theme::semibold(17.0))
                                    .color(t.text),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ghost_button(ui, &t, "View all").clicked() {
                                    self.view = View::Playlist;
                                }
                            });
                        });
                        ui.add_space(8.0);
                        if self.playlist.is_empty() {
                            ui.label(
                                RichText::new("Open a SID file or add one to the playlist.")
                                    .font(theme::regular(12.5))
                                    .color(t.text_muted),
                            );
                        } else {
                            let mut play = None;
                            let rows: Vec<(usize, String, String, Option<u16>)> = self
                                .playlist
                                .entries
                                .iter()
                                .enumerate()
                                .take(7)
                                .map(|(i, e)| {
                                    (i, e.display_name.clone(), e.source.clone(), e.subsong)
                                })
                                .collect();
                            for (idx, name, source, subsong) in rows {
                                let selected = idx == self.selected_playlist_idx;
                                let row = playlist_row(
                                    ui, &t, idx, &name, &source, subsong, selected, false,
                                );
                                if row.double_clicked() {
                                    play = Some(idx);
                                }
                            }
                            if let Some(idx) = play {
                                self.play_playlist_index(idx);
                                self.sync_playlist_search_cursor();
                                // Deliberately stay on the current view: the
                                // playlist is the browser, not a launch pad
                                // that navigates away as soon as a tune plays.
                            }
                        }
                    });
            });
    }

    fn player_view(&mut self, ui: &mut egui::Ui) {
        let t = Tokens::get(ui.ctx());
        // Keep the card within a comfortable range while the window is
        // resized. Below the minimum the view scrolls horizontally instead of
        // squeezing the transport controls past usability.
        const CARD_MARGIN: f32 = 20.0;
        const MIN_PAGE_WIDTH: f32 = 480.0;
        const MAX_PAGE_WIDTH: f32 = 720.0;
        const SIDE_GUTTER: f32 = 24.0;

        egui::ScrollArea::both()
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::containers::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                let available = ui.available_width();
                // Leave room for the frame margin and both gutters so the card
                // fits exactly whenever it isn't clamped to its minimum size.
                let page_width = (available - 2.0 * (SIDE_GUTTER + CARD_MARGIN))
                    .clamp(MIN_PAGE_WIDTH, MAX_PAGE_WIDTH);
                // Centre the card including its frame margin, so the gutters
                // stay equal on both sides as the window is resized.
                let card_width = page_width + 2.0 * CARD_MARGIN;
                let side_gutter = ((available - card_width) / 2.0).max(SIDE_GUTTER);

                // Mirror the horizontal gutters vertically: use the last
                // measured card height to keep the top and bottom gaps equal.
                let available_height = ui.available_height();
                let top_gutter = ((available_height - self.player_card_height) / 2.0).max(0.0);
                ui.add_space(top_gutter);
                let card_height = ui
                    .horizontal(|ui| {
                        ui.add_space(side_gutter);
                        let response = egui::Frame::NONE
                            .fill(t.card)
                            .stroke(Stroke::new(1.0_f32, t.border))
                            .shadow(egui::epaint::Shadow {
                                offset: [0, 3],
                                blur: 14,
                                spread: 0,
                                color: t.page_shadow,
                            })
                            .corner_radius(CornerRadius::same(12))
                            .inner_margin(Margin::same(CARD_MARGIN as i8))
                            .show(ui, |ui| {
                                // The frame inherits the surrounding horizontal
                                // layout; give the card its own vertical column.
                                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                    ui.set_width(page_width);

                                    let is_8580 = matches!(
                                        self.chip_models.first(),
                                        Some(ChipModel::Mos8580)
                                    );
                                    let marking_opacity = self.marking_opacity.clamp(0.0, 1.0);
                                    if marking_opacity > 0.0 {
                                        if let Some(tex) = chip_marking_texture(ui.ctx(), is_8580) {
                                            let size = tex.size_vec2() * 0.5;
                                            let card_bottom_right = egui::pos2(
                                                ui.cursor().min.x + page_width + CARD_MARGIN,
                                                ui.cursor().min.y - CARD_MARGIN
                                                    + self.player_card_height,
                                            );
                                            let margin = vec2(12.0, 12.0);
                                            let rect = Rect::from_min_size(
                                                card_bottom_right - margin - size,
                                                size,
                                            );
                                            ui.painter().image(
                                                tex.id(),
                                                rect,
                                                Rect::from_min_max(
                                                    egui::pos2(0.0, 0.0),
                                                    egui::pos2(1.0, 1.0),
                                                ),
                                                Color32::WHITE.gamma_multiply(marking_opacity),
                                            );
                                        }
                                    }

                                    ui.horizontal(|ui| {
                                        ui.vertical(|ui| {
                                            ui.label(
                                                RichText::new(self.track_title())
                                                    .font(theme::semibold(20.0))
                                                    .color(t.text),
                                            );
                                            let author = if self.sid_file.author.is_empty() {
                                                "Unknown author".to_string()
                                            } else {
                                                self.sid_file.author.clone()
                                            };
                                            ui.label(
                                                RichText::new(format!(
                                                    "{author}  ·  {}",
                                                    if self.sid_file.released.is_empty() {
                                                        "Unknown release"
                                                    } else {
                                                        &self.sid_file.released
                                                    }
                                                ))
                                                .font(theme::regular(12.0))
                                                .color(t.text_muted),
                                            );
                                        });
                                        ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                                            // The visualiser selector stays pinned
                                            // to the top-right of the header.
                                            ui.allocate_ui_with_layout(
                                                vec2(128.0, 0.0),
                                                Layout::top_down(Align::Max),
                                                |ui| {
                                                    let mut mode = self.viz_mode;
                                                    egui::ComboBox::from_id_salt("player-viz")
                                                        .width(128.0)
                                                        .selected_text(
                                                            RichText::new(mode.label())
                                                                .font(theme::medium(11.0)),
                                                        )
                                                        .show_ui(ui, |ui| {
                                                            for option in VizMode::ALL {
                                                                ui.selectable_value(
                                                                    &mut mode,
                                                                    option,
                                                                    option.label(),
                                                                );
                                                            }
                                                        });
                                                    if mode != self.viz_mode {
                                                        self.viz_mode = mode;
                                                    }
                                                },
                                            );
                                        });
                                    });

                                    ui.add_space(14.0);

                                    match self.viz_mode {
                                        VizMode::PitchGraph => {
                                            self.pitch_view.controls(ui);
                                            ui.add_space(4.0);
                                        }
                                        VizMode::MemoryHeatMap => {
                                            self.heat_view.controls(ui, &mut self.viz_hub.heat);
                                            ui.add_space(4.0);
                                        }
                                        _ => {}
                                    }

                                    let (display_rect, _) = ui.allocate_exact_size(
                                        vec2(ui.available_width(), 276.0),
                                        Sense::hover(),
                                    );
                                    match self.viz_mode {
                                        VizMode::Scope => {
                                            self.paint_scope(ui, &t, display_rect, false)
                                        }
                                        VizMode::Vu => {
                                            self.paint_display_vu(ui, &t, display_rect, false)
                                        }
                                        VizMode::Spectrum => {
                                            self.paint_spectrum(ui, &t, display_rect, false)
                                        }
                                        VizMode::Spectrogram => {
                                            self.paint_spectrogram(ui, &t, display_rect, false);
                                        }
                                        VizMode::Oscilloscope => {
                                            self.paint_oscilloscope(ui, &t, display_rect, false);
                                        }
                                        VizMode::PianoRoll => {
                                            self.paint_piano_roll(ui, &t, display_rect, false)
                                        }
                                        VizMode::PitchGraph => {
                                            self.paint_pitch_graph(ui, &t, display_rect, false);
                                        }
                                        VizMode::MemoryHeatMap => {
                                            self.paint_heat_map(ui, &t, display_rect, false);
                                        }
                                        VizMode::Filter => {
                                            self.paint_filter(ui, &t, display_rect, false)
                                        }
                                        VizMode::Adsr => {
                                            self.paint_adsr(ui, &t, display_rect, false)
                                        }
                                        VizMode::RasterBars => {
                                            self.paint_raster_bars(ui, &t, display_rect, false)
                                        }
                                        VizMode::Plasma => {
                                            self.paint_plasma(ui, &t, display_rect, false)
                                        }
                                        VizMode::Starfield => {
                                            self.paint_starfield(ui, &t, display_rect, false)
                                        }
                                        VizMode::Checkerboard => {
                                            self.paint_checkerboard(ui, &t, display_rect, false)
                                        }
                                        VizMode::Registers => {
                                            self.paint_registers(ui, &t, display_rect, false)
                                        }
                                    }

                                    ui.add_space(10.0);
                                    let total = self.song_timeout.as_secs_f32().max(1.0);
                                    let fraction = (self.current_elapsed().as_secs_f32() / total)
                                        .clamp(0.0, 1.0);
                                    if let Some(f) = seek_bar(ui, &t, fraction) {
                                        self.seek_to_fraction(f);
                                    }
                                    // Elapsed and total time sit at the edges, with the
                                    // whole play/pause/stop/next/shuffle/repeat/DJ group
                                    // centred between them.
                                    let elapsed_text = format_duration(self.current_elapsed());
                                    let total_text = format_duration(self.song_timeout);
                                    let time_font = theme::mono(11.0);
                                    let elapsed_w = text_width(ui, &elapsed_text, &time_font);
                                    let total_w = text_width(ui, &total_text, &time_font);
                                    const TRANSPORT_SIZE: f32 = 46.0;
                                    // The play/pause button is the main action, so
                                    // it is a little larger than its neighbours.
                                    const PLAY_SIZE: f32 = 54.0;
                                    const TOGGLE_SIZE: f32 = 34.0;
                                    const TRANSPORT_GAP: f32 = 8.0;
                                    let group_w = TRANSPORT_SIZE * 3.0
                                        + PLAY_SIZE
                                        + TOGGLE_SIZE * 3.0
                                        + TRANSPORT_GAP * 6.0;

                                    // A fixed-height row keeps the time labels and the
                                    // transport buttons on the same vertical centre.
                                    ui.allocate_ui_with_layout(
                                        vec2(ui.available_width(), PLAY_SIZE),
                                        Layout::left_to_right(Align::Center),
                                        |ui| {
                                            ui.spacing_mut().item_spacing.x = 0.0;
                                            ui.add_sized(
                                                [elapsed_w, 18.0],
                                                egui::Label::new(
                                                    RichText::new(elapsed_text)
                                                        .font(time_font.clone())
                                                        .color(t.text_muted),
                                                )
                                                .extend(),
                                            );

                                            let center_w =
                                                (ui.available_width() - total_w).max(0.0);
                                            ui.add_space(((center_w - group_w) / 2.0).max(0.0));
                                            // Keep the buttons as direct children of
                                            // this row so they share its vertical
                                            // centre with the time labels.
                                            if transport_button(
                                                ui,
                                                &t,
                                                "prev",
                                                TRANSPORT_SIZE,
                                                false,
                                                "Previous track",
                                            )
                                            .clicked()
                                            {
                                                self.prev_track();
                                            }
                                            ui.add_space(TRANSPORT_GAP);
                                            if transport_button(
                                                ui,
                                                &t,
                                                if self.paused { "play" } else { "pause" },
                                                PLAY_SIZE,
                                                true,
                                                "Play / pause",
                                            )
                                            .clicked()
                                            {
                                                self.toggle_pause();
                                            }
                                            ui.add_space(TRANSPORT_GAP);
                                            if transport_button(
                                                ui,
                                                &t,
                                                "stop",
                                                TRANSPORT_SIZE,
                                                false,
                                                "Stop",
                                            )
                                            .clicked()
                                            {
                                                self.stop_playback();
                                            }
                                            ui.add_space(TRANSPORT_GAP);
                                            if transport_button(
                                                ui,
                                                &t,
                                                "next",
                                                TRANSPORT_SIZE,
                                                false,
                                                "Next track",
                                            )
                                            .clicked()
                                            {
                                                self.next_track();
                                            }
                                            ui.add_space(TRANSPORT_GAP);
                                            if icon_button_glyph(
                                                ui,
                                                &t,
                                                "shuffle",
                                                TOGGLE_SIZE,
                                                20.0,
                                                1.9,
                                                self.shuffle,
                                                "Shuffle",
                                            )
                                            .clicked()
                                            {
                                                self.shuffle = !self.shuffle;
                                            }
                                            ui.add_space(TRANSPORT_GAP);
                                            if icon_button_glyph(
                                                ui,
                                                &t,
                                                "repeat",
                                                TOGGLE_SIZE,
                                                20.0,
                                                1.9,
                                                self.repeat_mode.is_active(),
                                                "Repeat",
                                            )
                                            .clicked()
                                            {
                                                self.toggle_repeat();
                                            }
                                            ui.add_space(TRANSPORT_GAP);
                                            let dj_enabled = self.dj.enabled();
                                            if icon_button_glyph(
                                                ui,
                                                &t,
                                                if dj_enabled {
                                                    "megaphone"
                                                } else {
                                                    "megaphone-off"
                                                },
                                                TOGGLE_SIZE,
                                                20.0,
                                                1.9,
                                                dj_enabled,
                                                if dj_enabled {
                                                    "DJ announcements on — click to disable"
                                                } else {
                                                    "DJ announcements off — click to enable"
                                                },
                                            )
                                            .clicked()
                                            {
                                                self.set_dj_enabled(!dj_enabled);
                                            }
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    ui.add_sized(
                                                        [total_w, 18.0],
                                                        egui::Label::new(
                                                            RichText::new(total_text)
                                                                .font(time_font)
                                                                .color(t.text_faint),
                                                        )
                                                        .extend(),
                                                    );
                                                },
                                            );
                                        },
                                    );

                                    // Subsong stepping and volume live on their own row
                                    // below the transport controls. The row wraps on
                                    // narrow windows instead of letting the right-hand
                                    // group overlap the subsong buttons.
                                    ui.add_space(8.0);
                                    ui.horizontal_wrapped(|ui| {
                                        ui.spacing_mut().item_spacing.x = 8.0;
                                        // The chip-model button sits to the left of
                                        // the subsong stepper.
                                        if secondary_button_with_font(
                                            ui,
                                            &t,
                                            self.chip_label(),
                                            theme::medium(11.0),
                                        )
                                        .clicked()
                                        {
                                            self.cycle_chip_model();
                                        }
                                        // Filter-model toggle: "EKV" when the
                                        // transistor model is on, "STD" for the
                                        // standard spline filter. The choice is a
                                        // persisted preference.
                                        let filter_label =
                                            if self.ekv_filter { "EKV" } else { "STD" };
                                        if secondary_button_with_font(
                                            ui,
                                            &t,
                                            filter_label,
                                            theme::medium(11.0),
                                        )
                                        .on_hover_text(
                                            "Filter model: EKV transistor (6581) / standard",
                                        )
                                        .clicked()
                                        {
                                            self.set_ekv_filter(!self.ekv_filter);
                                        }
                                        if icon_button(
                                            ui,
                                            &t,
                                            "chevron-left",
                                            34.0,
                                            false,
                                            "Previous subsong",
                                        )
                                        .clicked()
                                            && self.current_song > 1
                                        {
                                            self.change_subsong(self.current_song - 1);
                                        }
                                        ui.label(
                                            RichText::new(format!(
                                                "{:02}/{:02}",
                                                self.current_song, self.total_songs
                                            ))
                                            .font(theme::mono(12.0))
                                            .color(t.text_muted),
                                        );
                                        if icon_button(
                                            ui,
                                            &t,
                                            "chevron-right",
                                            34.0,
                                            false,
                                            "Next subsong",
                                        )
                                        .clicked()
                                            && self.current_song < self.total_songs
                                        {
                                            self.change_subsong(self.current_song + 1);
                                        }

                                        // Keep the volume/mute/download/add group on
                                        // this row and end it at the same right edge
                                        // as the total-time label above, whether or
                                        // not the optional download button is visible.
                                        let spacing = ui.spacing().item_spacing.x;
                                        // `available_width` reports the whole row in a
                                        // wrapped layout, so use the cursor-relative
                                        // rect for the space left on this row.
                                        let remaining = ui.available_rect_before_wrap().width();
                                        let show_download = self.can_download_current_sid();
                                        let button_count = if show_download { 3.0 } else { 2.0 };
                                        // `add_space` adds no item spacing of its own, so
                                        // count only the gaps between the volume bar and
                                        // the buttons. Counting one extra leaves the last
                                        // button short of the total-time label's edge.
                                        let fixed_width =
                                            button_count * 40.0 + button_count * spacing;
                                        let volume_width =
                                            110.0_f32.min((remaining - fixed_width).max(44.0));
                                        ui.add_space(
                                            (remaining - fixed_width - volume_width).max(0.0),
                                        );

                                        let muted =
                                            self.muted.load(std::sync::atomic::Ordering::SeqCst);
                                        let frac = if muted {
                                            0.0
                                        } else {
                                            f32::from_bits(
                                                self.volume
                                                    .load(std::sync::atomic::Ordering::Relaxed),
                                            )
                                        };
                                        if let Some(f) = volume_bar(ui, &t, frac, volume_width) {
                                            self.config.volume = f;
                                            self.volume.store(
                                                f.to_bits(),
                                                std::sync::atomic::Ordering::Relaxed,
                                            );
                                            // Adjusting the slider always leaves mute.
                                            self.muted
                                                .store(false, std::sync::atomic::Ordering::SeqCst);
                                            if !ui.input(|i| {
                                                i.pointer.button_down(egui::PointerButton::Primary)
                                            }) {
                                                self.config.save();
                                            }
                                        }
                                        if icon_button_glyph(
                                            ui,
                                            &t,
                                            if muted { "speaker-off" } else { "speaker" },
                                            40.0,
                                            21.0,
                                            1.6,
                                            false,
                                            "Mute / unmute",
                                        )
                                        .clicked()
                                        {
                                            self.muted
                                                .store(!muted, std::sync::atomic::Ordering::SeqCst);
                                        }
                                        if show_download
                                            && icon_button_glyph(
                                                ui,
                                                &t,
                                                "download",
                                                40.0,
                                                21.0,
                                                1.6,
                                                false,
                                                "Download current SID file…",
                                            )
                                            .clicked()
                                        {
                                            self.download_current_sid();
                                        }
                                        // Sized to match the prev/next transport
                                        // arrows: same glyph box and stroke.
                                        if icon_button_glyph(
                                            ui,
                                            &t,
                                            "plus",
                                            40.0,
                                            21.0,
                                            1.6,
                                            false,
                                            "Add current track to playlist",
                                        )
                                        .clicked()
                                        {
                                            self.add_current_to_playlist();
                                        }
                                    });

                                    // Last Kokoro rendered announcement, erasing the old
                                    // one backwards and typing the new one forwards.
                                    let announce_text = self.dj.last_announce().map(str::to_string);
                                    if self.dj.enabled()
                                        && self.dj.model_path().is_some()
                                        && announce_text.is_some()
                                    {
                                        self.dj_announce_anim.update(announce_text.as_deref());
                                        let shown = self.dj_announce_anim.visible();
                                        ui.add_space(8.0);
                                        ui.label(
                                            RichText::new("Last DJ Announce")
                                                .font(theme::semibold(10.5))
                                                .color(t.text_faint),
                                        );
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(shown)
                                                    .font(theme::regular(11.5))
                                                    .color(t.text_muted),
                                            )
                                            .wrap(),
                                        );
                                    } else {
                                        self.dj_announce_anim.reset();
                                    }

                                    // STIL comment for the active HVSC track, shown
                                    // under its own "STIL Comment" header as a 16 px
                                    // vertically bobbing scrolling marquee.
                                    if let Some(comment) = self.cached_stil_marquee_text.as_deref()
                                    {
                                        ui.add_space(8.0);
                                        ui.label(
                                            RichText::new("STIL Comment")
                                                .font(theme::semibold(10.5))
                                                .color(t.text_faint),
                                        );
                                        let (marquee_rect, _resp) = ui.allocate_exact_size(
                                            vec2(ui.available_width(), 16.0),
                                            Sense::hover(),
                                        );
                                        let painter = ui.painter();
                                        paint_stil_comment_marquee(
                                            &painter,
                                            marquee_rect,
                                            comment,
                                            self.stil_marquee_started_at.elapsed().as_secs_f32(),
                                            t.text_muted,
                                        );
                                    }
                                    if let Some(comment) =
                                        self.cached_mystil_marquee_text.as_deref()
                                    {
                                        ui.add_space(8.0);
                                        ui.label(
                                            RichText::new("MySTIL Note")
                                                .font(theme::semibold(10.5))
                                                .color(t.text_faint),
                                        );
                                        let (marquee_rect, _resp) = ui.allocate_exact_size(
                                            vec2(ui.available_width(), 16.0),
                                            Sense::hover(),
                                        );
                                        let painter = ui.painter();
                                        paint_stil_comment_marquee(
                                            &painter,
                                            marquee_rect,
                                            comment,
                                            self.mystil_marquee_started_at.elapsed().as_secs_f32(),
                                            t.text_muted,
                                        );
                                    }
                                });
                            })
                            .response;
                        ui.add_space(side_gutter);
                        response.rect.height()
                    })
                    .inner;
                self.player_card_height = card_height;
                ui.add_space(top_gutter);
            });
    }

    /// Shared LCD chrome: dark panel, status strip and bottom ticker.
    /// Returns the content rectangle the visualisers draw in.
    // ── playlist ────────────────────────────────────────────────────────────

    fn playlist_view(&mut self, ui: &mut egui::Ui) {
        let t = Tokens::get(ui.ctx());
        // A drag whose release happened while another view was open must not
        // come back as a phantom reorder the next time this view is shown.
        if self.playlist_drag_from.is_some()
            && !ui.input(|i| i.pointer.primary_down())
            && !ui.input(|i| i.pointer.primary_released())
        {
            self.playlist_drag_from = None;
        }
        egui::Frame::NONE
            .inner_margin(Margin {
                left: 28,
                right: 28,
                top: 24,
                bottom: 16,
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let file_count = self.playlist_files.len();
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Playlist")
                            .font(theme::semibold(22.0))
                            .color(t.text),
                    );
                    ui.label(
                        RichText::new(format!(
                            "{} {}",
                            file_count,
                            if file_count == 1 {
                                "playlist"
                            } else {
                                "playlists"
                            }
                        ))
                        .font(theme::regular(11.5))
                        .color(t.text_faint),
                    );
                    if icon_button(ui, &t, "folder-open", 34.0, false, "Open playlist folder")
                        .clicked()
                    {
                        self.open_playlist_folder();
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Library")
                            .font(theme::medium(11.5))
                            .color(t.text_muted),
                    );

                    let current = playlist_display_name(&self.playlist_path);
                    let mut chosen: Option<std::path::PathBuf> = None;
                    egui::ComboBox::from_id_salt("playlist_library")
                        .selected_text(
                            RichText::new(current).font(theme::regular(12.0)),
                        )
                        .width(230.0)
                        .show_ui(ui, |ui| {
                            if self.playlist_files.is_empty() {
                                ui.label(
                                    RichText::new("No playlists yet")
                                        .font(theme::regular(11.5))
                                        .color(t.text_muted),
                                );
                            }
                            for path in &self.playlist_files {
                                let selected = *path == self.playlist_path;
                                if ui
                                    .selectable_label(
                                        selected,
                                        playlist_display_name(path),
                                    )
                                    .clicked()
                                {
                                    chosen = Some(path.clone());
                                }
                            }
                        });
                    if let Some(path) = chosen {
                        // Picking from the library just makes the list active;
                        // it must not start playback on its own.
                        self.select_playlist(path);
                    }
                    if icon_button(ui, &t, "plus", 34.0, false, "New playlist…").clicked() {
                        self.show_new_playlist = true;
                        self.new_playlist_name.clear();
                        self.new_playlist_error = None;
                    }
                    if icon_button(ui, &t, "folder", 34.0, false, "Open playlist or SID…")
                        .clicked()
                    {
                        self.open_file_dialog();
                    }
                    let protected = crate::engine::playlist::is_protected_playlist_path(&self.playlist_path);
                    let rename_tip = if protected { "Built-in playlist cannot be renamed" } else { "Rename playlist" };
                    if icon_button(ui, &t, "pencil", 34.0, false, rename_tip).clicked() && !protected {
                        self.rename_playlist_name = playlist_display_name(&self.playlist_path);
                        self.rename_playlist_error = None;
                        self.show_rename_playlist = true;
                    } else if protected {
                        // no-op: protected
                    }
                    let delete_tip = if protected { "Built-in playlist cannot be deleted" } else { "Delete playlist" };
                    if icon_button(ui, &t, "trash", 34.0, false, delete_tip).clicked() && !protected {
                        self.confirm_action = Some(ConfirmAction::DeletePlaylist);
                    }
                    if icon_button(ui, &t, "save", 34.0, false, "Save playlist as…").clicked() {
                        self.save_playlist_as();
                    }
                    if icon_button(
                        ui,
                        &t,
                        "download",
                        34.0,
                        false,
                        "Download all playlist SID files…",
                    )
                    .clicked()
                    {
                        self.download_all_playlist_sids();
                    }
                    if icon_button(ui, &t, "play", 34.0, false, "Play all").clicked() {
                        self.play_all();
                        self.view = View::Player;
                    }
                });

                let summary = format!(
                    "{} — {} {}",
                    playlist_display_name(&self.playlist_path),
                    self.playlist.len(),
                    if self.playlist.len() == 1 {
                        "track"
                    } else {
                        "tracks"
                    }
                );
                ui.label(
                    RichText::new(summary)
                        .font(theme::regular(11.5))
                        .color(t.text_muted),
                );

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let timer_label = match self.sleep_timer_deadline {
                        Some(deadline) => format_sleep_timer_remaining(deadline, Instant::now()),
                        None => "Sleep timer: Off".to_string(),
                    };
                    if secondary_button(ui, &t, &timer_label).clicked() {
                        self.sleep_timer_error = None;
                        self.show_sleep_timer_dialog = true;
                    }
                    if self.sleep_timer_deadline.is_some()
                        && secondary_button(ui, &t, "Turn Off").clicked()
                    {
                        self.cancel_sleep_timer();
                    }
                });

                ui.add_space(8.0);
                let track_count = self.playlist.len();
                ui.horizontal_wrapped(|ui| {
                    if primary_icon_button(ui, &t, "file-plus", 34.0, "Add files").clicked() {
                        self.add_files_dialog();
                    }
                    if icon_button(ui, &t, "eraser", 34.0, false, "Clear playlist").clicked() {
                        self.confirm_action = Some(ConfirmAction::ClearTracks);
                    }
                    if icon_button(ui, &t, "minus", 34.0, false, "Remove selected track")
                        .clicked()
                    {
                        self.confirm_action = Some(ConfirmAction::RemoveTrack);
                    }
                    let can_download = self.can_download_selected_playlist_sid();
                    if can_download {
                        ui.add_space(6.0);
                        if icon_button(
                            ui,
                            &t,
                            "download",
                            34.0,
                            false,
                            "Download selected SID file…",
                        )
                        .clicked()
                        {
                            self.download_selected_playlist_sid();
                        }
                    }
                });

                // Track reordering and search share the row below the actions.
                ui.add_space(6.0);
                let mut matches = Vec::new();
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("Move Track")
                            .font(theme::semibold(11.5))
                            .color(t.text_muted),
                    );
                    ui.add_space(2.0);
                    let selected = self.selected_playlist_idx;
                    let can_move_up = selected > 0 && selected < track_count;
                    let can_move_down = selected + 1 < track_count;
                    if icon_button_enabled(
                        ui,
                        &t,
                        "up",
                        34.0,
                        false,
                        can_move_up,
                        "Move track up",
                    )
                    .clicked()
                        && can_move_up
                    {
                        self.move_selected_track_up();
                    }
                    if icon_button_enabled(
                        ui,
                        &t,
                        "down",
                        34.0,
                        false,
                        can_move_down,
                        "Move track down",
                    )
                    .clicked()
                        && can_move_down
                    {
                        self.move_selected_track_down();
                    }
                    if icon_button_enabled(
                        ui,
                        &t,
                        "to-top",
                        34.0,
                        false,
                        can_move_up,
                        "Move to top",
                    )
                    .clicked()
                        && can_move_up
                    {
                        self.move_selected_track_to_top();
                    }
                    if icon_button_enabled(
                        ui,
                        &t,
                        "to-bottom",
                        34.0,
                        false,
                        can_move_down,
                        "Move to bottom",
                    )
                    .clicked()
                        && can_move_down
                    {
                        self.move_selected_track_to_bottom();
                    }

                    // A 3-4 item-spacing gap separates move from search.
                    ui.add_space(ui.spacing().item_spacing.x * 4.0);

                    let mut query = self.playlist_search.clone();
                    search_box(ui, &t, &mut query, 170.0, "Search tracks…");
                    if query != self.playlist_search {
                        self.playlist_search = query;
                        self.playlist_drag_from = None;
                        self.goto_playlist_search_match(0);
                    }
                    matches = self.playlist_search_matches().to_vec();
                    if !self.playlist_search.trim().is_empty() {
                        let count = matches.len();
                        let cursor = self.playlist_search_match.min(count.saturating_sub(1));
                        let summary = if count == 0 {
                            "No matches".to_string()
                        } else {
                            format!("{}/{}", cursor + 1, count)
                        };
                        ui.label(
                            RichText::new(summary)
                                .font(theme::regular(11.0))
                                .color(t.text_muted),
                        );
                        let can_prev = count > 0 && cursor > 0;
                        let can_next = count > 0 && cursor + 1 < count;
                        if icon_button_enabled(
                            ui, &t, "up", 26.0, false, can_prev, "Previous match",
                        )
                        .clicked()
                            && can_prev
                        {
                            self.goto_playlist_search_match(cursor - 1);
                        }
                        if icon_button_enabled(
                            ui, &t, "down", 26.0, false, can_next, "Next match",
                        )
                        .clicked()
                            && can_next
                        {
                            self.goto_playlist_search_match(cursor + 1);
                        }
                    }
                });
                ui.add_space(12.0);
                ui.separator();
                ui.add_space(8.0);

                let mut play = None;
                let mut select = None;
                let total_rows = self.playlist.entries.len();
                let filtering = !self.playlist_search.trim().is_empty();
                let visible_count = if filtering { matches.len() } else { total_rows };
                let scroll_to_selected = self.playlist_scroll_to_selected;
                let selected_idx = self.selected_playlist_idx;
                let mut drag_started: Option<usize> = None;
                let mut drag_from: Option<usize> = None;
                let mut drop_insert: Option<usize> = None;
                let mut row_rects: Vec<(usize, Rect)> = Vec::new();
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    // Dragging a row reorders it; it must not scroll the list.
                    .drag_to_scroll(false)
                    .show_rows(ui, 48.0, visible_count, |ui, row_range| {
                        if visible_count == 0 {
                            ui.add_space(24.0);
                            ui.label(
                                RichText::new(if filtering {
                                    "No tracks match the current search."
                                } else {
                                    "This playlist is empty. Use Add files, New…, or the HVSC browser."
                                })
                                .font(theme::regular(13.0))
                                .color(t.text_muted),
                            );
                        }
                        let mut selected_rect: Option<Rect> = None;
                        for visible_row in row_range {
                            let idx = if filtering {
                                matches[visible_row]
                            } else {
                                visible_row
                            };
                            let entry = &self.playlist.entries[idx];
                            let selected = idx == selected_idx;
                            let row = playlist_row(
                                ui,
                                &t,
                                idx,
                                &entry.display_name,
                                &entry.source,
                                entry.subsong,
                                selected,
                                !filtering,
                            );
                            row_rects.push((idx, row.rect));
                            if selected {
                                selected_rect = Some(row.rect);
                            }
                            if !filtering && row.drag_started() {
                                drag_started = Some(idx);
                            }
                            if row.clicked() {
                                select = Some(idx);
                            }
                            if row.double_clicked() {
                                play = Some(idx);
                            }
                        }

                        // The drag source survives across frames; a drag that
                        // started in this very frame is used for the first time.
                        drag_from = self.playlist_drag_from.or(drag_started);
                        if let (Some(from), Some(pointer)) =
                            (drag_from, ui.ctx().pointer_latest_pos())
                        {
                            let clip = ui.clip_rect();
                            if clip.contains(pointer) && !row_rects.is_empty() {
                                // Insertion slot: the visible row whose centre is below
                                // the pointer, or after the last visible row.
                                let last_visible_idx = if filtering {
                                    matches.last().map_or(total_rows, |&i| i + 1)
                                } else {
                                    total_rows
                                };
                                let mut insert = last_visible_idx;
                                for (idx, rect) in &row_rects {
                                    if pointer.y < rect.center().y {
                                        insert = *idx;
                                        break;
                                    }
                                }
                                drop_insert = Some(insert);
                                // The source row may be scrolled out of view;
                                // keep the grab cursor for the whole drag.
                                ui.ctx().set_cursor_icon(CursorIcon::Grabbing);

                                if insert != from && insert != from + 1 {
                                    let gap = ui.spacing().item_spacing.y;
                                    let line_y = if let Some((_, rect)) =
                                        row_rects.iter().find(|(i, _)| *i == insert)
                                    {
                                        Some(rect.top() - gap * 0.5)
                                    } else {
                                        row_rects.last().map(|(_, rect)| rect.bottom() + gap * 0.5)
                                    };
                                    if let (Some(y), Some((_, first))) =
                                        (line_y, row_rects.first())
                                    {
                                        ui.painter().line_segment(
                                            [
                                                pos2(first.left() + 6.0, y),
                                                pos2(first.right() - 6.0, y),
                                            ],
                                            Stroke::new(2.0_f32, t.accent),
                                        );
                                    }
                                }

                                // Auto-scroll near the viewport edges so a row
                                // can be dropped beyond the visible tracks.
                                let edge = 24.0;
                                if pointer.y < clip.top() + edge {
                                    ui.scroll_with_delta(vec2(0.0, 18.0));
                                } else if pointer.y > clip.bottom() - edge {
                                    ui.scroll_with_delta(vec2(0.0, -18.0));
                                }
                            }
                        }

                        // Keep the selected row in view after a button move,
                        // with the smallest scroll that makes it visible.
                        if scroll_to_selected {
                            if let Some(rect) = selected_rect {
                                ui.scroll_to_rect(rect, None);
                            } else if let Some(visible_pos) = if filtering {
                                matches.iter().position(|&idx| idx == selected_idx)
                            } else {
                                (selected_idx < total_rows).then_some(selected_idx)
                            } {
                                let stride = 48.0 + ui.spacing().item_spacing.y;
                                let top = ui.min_rect().top() + visible_pos as f32 * stride;
                                let target = Rect::from_min_size(
                                    pos2(ui.min_rect().left(), top),
                                    vec2(ui.available_width(), 48.0),
                                );
                                ui.scroll_to_rect(target, None);
                            }
                        }
                    });
                if scroll_to_selected {
                    self.playlist_scroll_to_selected = false;
                }

                if ui.input(|i| i.pointer.primary_released()) {
                    if let Some(from) = drag_from {
                        self.selected_playlist_idx = from;
                        self.sync_playlist_search_cursor();
                        if let Some(insert) = drop_insert {
                            let to = if insert > from { insert - 1 } else { insert };
                            if to != from && to < self.playlist.len() {
                                self.move_selected_playlist_entry(to);
                            }
                        }
                    }
                    self.playlist_drag_from = None;
                } else if let Some(from) = drag_started {
                    self.selected_playlist_idx = from;
                    self.playlist_drag_from = Some(from);
                }
                if drag_from.is_none()
                    && let Some(idx) = select
                {
                    self.selected_playlist_idx = idx;
                    self.sync_playlist_search_cursor();
                }
                if drag_from.is_none()
                    && let Some(idx) = play
                {
                    self.play_playlist_index(idx);
                    self.sync_playlist_search_cursor();
                    // Double-click plays in place; the user stays in the
                    // playlist to keep browsing or navigating search matches.
                }
            });
    }

    fn hvsc_view(&mut self, ui: &mut egui::Ui) {
        let t = Tokens::get(ui.ctx());
        egui::Frame::NONE
            .inner_margin(Margin {
                left: 28,
                right: 28,
                top: 24,
                bottom: 16,
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let title = match self.hvsc_browser.release {
                    Some(release) => format!("High Voltage SID Collection #{release}"),
                    None => "High Voltage SID Collection".to_string(),
                };
                ui.label(
                    RichText::new(title)
                        .font(theme::semibold(22.0))
                        .color(t.text),
                );
                ui.label(
                    RichText::new("Browse the mirror or search titles, authors and paths.")
                        .font(theme::regular(12.0))
                        .color(t.text_muted),
                );
                ui.label(
                    RichText::new(format!("Mirror: {}", self.config.active_hvsc_mirror().name))
                        .font(theme::regular(11.5))
                        .color(t.text_faint),
                );
                ui.add_space(12.0);

                ui.horizontal(|ui| {
                    let mut search = self.hvsc_search_query.clone();
                    let resp = search_box(ui, &t, &mut search, 360.0, "Search titles, authors or paths");
                    if search != self.hvsc_search_query {
                        self.hvsc_search_query = search;
                    }
                    let submitted = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if primary_button(ui, &t, "Search").clicked() || submitted {
                        if self.hvsc_advanced_search {
                            self.start_hvsc_advanced_search();
                        } else {
                            self.start_hvsc_search();
                        }
                    }
                    if !self.hvsc_search_results.is_empty() && secondary_button(ui, &t, "Browse").clicked() {
                        self.hvsc_search_results.clear();
                        self.hvsc_advanced_search_completed = false;
                    }
                });

                ui.checkbox(&mut self.hvsc_advanced_search, "Advanced search");
                if self.hvsc_advanced_search {
                    egui::Frame::NONE
                        .fill(t.card)
                        .stroke(Stroke::new(1.0_f32, t.border))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new("Collections")
                                    .font(theme::medium(12.0))
                                    .color(t.text),
                            );
                            ui.horizontal(|ui| {
                                ui.checkbox(&mut self.random_collections.demos, "Demos");
                                ui.checkbox(&mut self.random_collections.games, "Games");
                                ui.checkbox(&mut self.random_collections.musicians, "Musicians");
                            });
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new("Header filters (local HVSC folder)")
                                    .font(theme::medium(11.5))
                                    .color(t.text),
                            );
                            let local = self.has_local_hvsc();
                            ui.add_enabled_ui(local, |ui| {
                                ui.horizontal(|ui| {
                                    let composer_text = if self.random_composer.is_empty() {
                                        "Any composer".to_string()
                                    } else {
                                        self.random_composer.clone()
                                    };
                                    egui::ComboBox::from_id_salt("hvsc-advanced-composer")
                                        .width(120.0)
                                        .selected_text(composer_text)
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(
                                                &mut self.random_composer,
                                                String::new(),
                                                "Any composer",
                                            );
                                            for letter in 'A'..='Z' {
                                                let value = letter.to_string();
                                                ui.selectable_value(
                                                    &mut self.random_composer,
                                                    value.clone(),
                                                    value,
                                                );
                                            }
                                        });
                                    ui.label(
                                        RichText::new("Year")
                                            .font(theme::medium(12.0))
                                            .color(t.text),
                                    );
                                    ui.add(
                                        egui::TextEdit::singleline(&mut self.random_year)
                                            .hint_text("e.g. 1985-1995")
                                            .desired_width(110.0),
                                    );
                                    let chip_text = match self.random_chip_filter {
                                        2 => "2SID",
                                        3 => "3SID",
                                        _ => "Any chips",
                                    };
                                    egui::ComboBox::from_id_salt("hvsc-advanced-chips")
                                        .width(100.0)
                                        .selected_text(chip_text)
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(
                                                &mut self.random_chip_filter,
                                                0,
                                                "Any chips",
                                            );
                                            ui.selectable_value(
                                                &mut self.random_chip_filter,
                                                2,
                                                "2SID",
                                            );
                                            ui.selectable_value(
                                                &mut self.random_chip_filter,
                                                3,
                                                "3SID",
                                            );
                                        });
                                });
                                ui.horizontal(|ui| {
                                    let mut any_format =
                                        !self.random_format_psid && !self.random_format_rsid;
                                    if ui.checkbox(&mut any_format, "Any format").changed()
                                        && any_format
                                    {
                                        self.random_format_psid = false;
                                        self.random_format_rsid = false;
                                    }
                                    ui.checkbox(&mut self.random_format_psid, "PSID");
                                    ui.checkbox(&mut self.random_format_rsid, "RSID");
                                    let video_text = match self.random_video {
                                        1 => "PAL",
                                        2 => "NTSC",
                                        _ => "Any video",
                                    };
                                    egui::ComboBox::from_id_salt("hvsc-advanced-video")
                                        .width(100.0)
                                        .selected_text(video_text)
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(
                                                &mut self.random_video,
                                                0,
                                                "Any video",
                                            );
                                            ui.selectable_value(&mut self.random_video, 1, "PAL");
                                            ui.selectable_value(&mut self.random_video, 2, "NTSC");
                                        });
                                });
                            });
                            if !local {
                                ui.label(
                                    RichText::new(
                                        "Header filters need a local HVSC folder. Add one in Settings.",
                                    )
                                    .font(theme::regular(11.0))
                                    .color(t.text_faint),
                                );
                            }
                            if let Some(error) = &self.hvsc_search_error {
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new(error)
                                        .font(theme::regular(11.5))
                                        .color(t.accent_text),
                                );
                            }
                        });
                }

                ui.add_space(8.0);
                if !self.hvsc_search_results.is_empty() {
                    ui.horizontal(|ui| {
                        let count = self.hvsc_search_results.len();
                        let summary = if self.hvsc_advanced_search {
                            format!("{count} results · double-click to play")
                        } else if count >= 100 {
                            "first 100 results · double-click to play".to_string()
                        } else {
                            format!("{count} results · double-click to play")
                        };
                        ui.label(
                            RichText::new(summary)
                                .font(theme::regular(11.5))
                                .color(t.text_muted),
                        );
                        if secondary_button(ui, &t, "Create playlist").clicked() {
                            let query = self.hvsc_search_query.trim();
                            self.new_playlist_name = if query.is_empty() {
                                "HVSC Search Results".into()
                            } else {
                                format!("HVSC - {query}")
                            };
                            self.new_playlist_error = None;
                            self.new_playlist_from_hvsc_results = true;
                            self.show_new_playlist = true;
                        }
                    });
                    ui.add_space(4.0);
                    let mut play_path = None;
                    let total_results = self.hvsc_search_results.len();
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show_rows(ui, 38.0, total_results, |ui, row_range| {
                            for i in row_range {
                                let path = &self.hvsc_search_results[i];
                                let selected = i == self.hvsc_search_selected;
                                let row = result_row(ui, &t, "music", path, "", selected);
                                if row.clicked() {
                                    self.hvsc_search_selected = i;
                                }
                                if row.double_clicked() {
                                    play_path = Some(path.clone());
                                }
                            }
                        });
                    if let Some(path) = play_path {
                        self.hvsc_fetch(&path);
                    }
                    return;
                }

                if self.hvsc_advanced_search_completed {
                    ui.label(
                        RichText::new("No tunes match the selected advanced search filters.")
                            .font(theme::regular(12.0))
                            .color(t.text_muted),
                    );
                    return;
                }

                if self.hvsc_loading {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(
                            RichText::new("Contacting the HVSC mirror…")
                                .font(theme::regular(12.0))
                                .color(t.text_muted),
                        );
                    });
                    return;
                }

                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(&self.hvsc_browser.current_path)
                            .font(theme::mono(11.5))
                            .color(t.text_muted),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if self.hvsc_browser.can_go_up() && secondary_button(ui, &t, "Up").clicked() {
                            self.hvsc_go_up();
                        }
                    });
                });
                ui.add_space(4.0);
                ui.separator();

                let mut navigate = None;
                let mut fetch = None;
                let total_entries = self.hvsc_browser.entries.len();
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show_rows(ui, 48.0, total_entries, |ui, row_range| {
                        for i in row_range {
                            let entry = &self.hvsc_browser.entries[i];
                            let icon = if entry.is_dir { "folder" } else { "music" };
                            let subtitle = if entry.is_dir { "Directory" } else { "SID tune" };
                            let row = result_row(ui, &t, icon, &entry.name, subtitle, false);
                            if row.clicked() {
                                if entry.is_dir {
                                    navigate = Some(entry.path.clone());
                                } else {
                                    fetch = Some(entry.path.clone());
                                }
                            }
                        }
                    });
                if let Some(path) = navigate {
                    self.hvsc_open_dir(&path);
                }
                if let Some(path) = fetch {
                    self.hvsc_fetch(&path);
                }
            });
    }

    fn random_list_view(&mut self, ui: &mut egui::Ui) {
        let t = Tokens::get(ui.ctx());
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Frame::NONE
                    .inner_margin(Margin {
                        left: 28,
                        right: 28,
                        top: 24,
                        bottom: 16,
                    })
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new("Random List")
                                .font(theme::semibold(22.0))
                                .color(t.text),
                        );
                        ui.label(
                            RichText::new(
                                "Create a random playlist from the HVSC tune index. Choose 5–100 tracks, \
                                 pick one or more collections and give the list a name. The .m3u is \
                                 saved to your playlist library and becomes active.",
                            )
                            .font(theme::regular(12.0))
                            .color(t.text_muted),
                        );
                        ui.add_space(16.0);

                        settings_card(ui, &t, "Playlist settings", |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("Playlist name")
                                        .font(theme::medium(12.0))
                                        .color(t.text),
                                );
                                let resp = ui.add(
                                    egui::TextEdit::singleline(&mut self.random_playlist_name)
                                        .hint_text("e.g. Random C64 Gems")
                                        .desired_width(280.0)
                                        .font(theme::regular(13.0)),
                                );
                                if resp.changed() {
                                    self.random_list_error = None;
                                }
                            });

                            ui.add_space(10.0);
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("SID tracks")
                                        .font(theme::medium(12.0))
                                        .color(t.text),
                                );
                                let previous = self.random_track_count;
                                ui.add(
                                    egui::DragValue::new(&mut self.random_track_count)
                                        .range(5..=100)
                                        .speed(1.0),
                                );
                                ui.label(
                                    RichText::new("5–100")
                                        .font(theme::regular(11.5))
                                        .color(t.text_faint),
                                );
                                if previous != self.random_track_count {
                                    self.random_list_error = None;
                                }
                            });

                            ui.add_space(10.0);
                            ui.label(
                                RichText::new("Collections")
                                    .font(theme::medium(12.0))
                                    .color(t.text),
                            );
                            ui.horizontal(|ui| {
                                let changed =
                                    ui.checkbox(&mut self.random_collections.demos, "Demos").changed();
                                if changed {
                                    self.random_list_error = None;
                                }
                                let changed =
                                    ui.checkbox(&mut self.random_collections.games, "Games").changed();
                                if changed {
                                    self.random_list_error = None;
                                }
                                let changed = ui
                                    .checkbox(&mut self.random_collections.musicians, "Musicians")
                                    .changed();
                                if changed {
                                    self.random_list_error = None;
                                }
                            });

                            ui.add_space(8.0);
                            ui.label(
                                RichText::new("Header filters (local HVSC folder)")
                                    .font(theme::medium(12.0))
                                    .color(t.text),
                            );
                            let local = self.has_local_hvsc();
                            ui.add_enabled_ui(local, |ui| {
                                ui.horizontal(|ui| {
                                    let composer_text = if self.random_composer.is_empty() {
                                        "Any composer".to_string()
                                    } else {
                                        self.random_composer.clone()
                                    };
                                    egui::ComboBox::from_id_salt("random-composer")
                                        .width(120.0)
                                        .selected_text(composer_text)
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(
                                                &mut self.random_composer,
                                                String::new(),
                                                "Any composer",
                                            );
                                            for letter in 'A'..='Z' {
                                                let value = letter.to_string();
                                                ui.selectable_value(
                                                    &mut self.random_composer,
                                                    value.clone(),
                                                    value,
                                                );
                                            }
                                        });
                                    ui.label(
                                        RichText::new("Year")
                                            .font(theme::medium(12.0))
                                            .color(t.text),
                                    );
                                    ui.add(
                                        egui::TextEdit::singleline(&mut self.random_year)
                                            .hint_text("e.g. 1985-1995")
                                            .desired_width(110.0),
                                    );
                                    let chip_text = match self.random_chip_filter {
                                        2 => "2SID",
                                        3 => "3SID",
                                        _ => "Any chips",
                                    };
                                    egui::ComboBox::from_id_salt("random-chips")
                                        .width(100.0)
                                        .selected_text(chip_text)
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(
                                                &mut self.random_chip_filter,
                                                0,
                                                "Any chips",
                                            );
                                            ui.selectable_value(
                                                &mut self.random_chip_filter,
                                                2,
                                                "2SID",
                                            );
                                            ui.selectable_value(
                                                &mut self.random_chip_filter,
                                                3,
                                                "3SID",
                                            );
                                        });
                                });
                                ui.horizontal(|ui| {
                                    let mut any_format =
                                        !self.random_format_psid && !self.random_format_rsid;
                                    if ui.checkbox(&mut any_format, "Any format").changed()
                                        && any_format
                                    {
                                        self.random_format_psid = false;
                                        self.random_format_rsid = false;
                                    }
                                    ui.checkbox(&mut self.random_format_psid, "PSID");
                                    ui.checkbox(&mut self.random_format_rsid, "RSID");
                                    let video_text = match self.random_video {
                                        1 => "PAL",
                                        2 => "NTSC",
                                        _ => "Any video",
                                    };
                                    egui::ComboBox::from_id_salt("random-video")
                                        .width(100.0)
                                        .selected_text(video_text)
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(&mut self.random_video, 0, "Any video");
                                            ui.selectable_value(&mut self.random_video, 1, "PAL");
                                            ui.selectable_value(&mut self.random_video, 2, "NTSC");
                                        });
                                });
                            });
                            if !local {
                                ui.label(
                                    RichText::new(
                                        "Header filters are disabled for remote mirrors. Add a local \
                                         HVSC folder in Settings to use them.",
                                    )
                                    .font(theme::regular(11.0))
                                    .color(t.text_faint),
                                );
                            }

                            ui.add_space(8.0);
                            let available =
                                self.hvsc_browser.collection_count(self.random_collections);
                            ui.label(
                                RichText::new(format!(
                                    "{available} matching SID files in the loaded HVSC index."
                                ))
                                .font(theme::regular(11.5))
                                .color(t.text_muted),
                            );

                            if let Some(err) = &self.random_list_error {
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new(err)
                                        .font(theme::regular(11.5))
                                        .color(t.accent_text),
                                );
                            }

                            ui.add_space(12.0);
                            if primary_button(ui, &t, "Create random playlist").clicked() {
                                self.create_random_playlist();
                            }
                        });
                    });
            });
    }

    fn export_view(&mut self, ui: &mut egui::Ui) {
        let t = Tokens::get(ui.ctx());

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Frame::NONE
                    .inner_margin(Margin {
                        left: 32,
                        right: 32,
                        top: 26,
                        bottom: 26,
                    })
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new("Export")
                                .font(theme::semibold(22.0))
                                .color(t.text),
                        );
                        ui.label(
                            RichText::new(
                                "Choose the current tune, any SID file from disk, or a whole playlist. \
                                 Every source uses the same audio settings below.",
                            )
                            .font(theme::regular(12.0))
                            .color(t.text_muted),
                        );
                        ui.add_space(12.0);

                        let tab_index = match self.export_tab {
                            ExportTab::Current => 0,
                            ExportTab::File => 1,
                            ExportTab::Playlist => 2,
                        };
                        let tab_labels = [
                            ExportTab::Current.label(),
                            ExportTab::File.label(),
                            ExportTab::Playlist.label(),
                        ];
                        if let Some(choice) = segmented(ui, &t, tab_index, &tab_labels) {
                            self.export_tab = match choice {
                                1 => ExportTab::File,
                                2 => ExportTab::Playlist,
                                _ => ExportTab::Current,
                            };
                            if self.export_tab == ExportTab::Playlist {
                                if self.export_playlist_path.is_none() {
                                    self.export_playlist_path = Some(self.playlist_path.clone());
                                }
                                self.reload_export_playlist();
                            }
                        }
                        ui.add_space(16.0);

                        if self.export_tab == ExportTab::Current {
                            // ── Active Track Details ────────────────────────
                            settings_card(ui, &t, "Active SID Track", |ui| {
                                let title = self.track_title();
                                property_row(ui, &t, "Title", &title);
                                let author = if self.sid_file.author.is_empty() {
                                    "Unknown author".to_string()
                                } else {
                                    self.sid_file.author.clone()
                                };
                                property_row(ui, &t, "Author", &author);
                                if !self.sid_file.released.is_empty() {
                                    property_row(ui, &t, "Released", &self.sid_file.released);
                                }
                                property_row(ui, &t, "Clock", self.clock_label());
                                property_row(ui, &t, "SID chip", self.chip_label());
                                property_row(ui, &t, "Chips", self.sid_count_label());
                                property_row(
                                    ui,
                                    &t,
                                    "Subsong",
                                    &format!(
                                        "{} of {}",
                                        self.export_settings.subsong, self.total_songs
                                    ),
                                );

                                if self.total_songs > 1 {
                                    ui.add_space(8.0);
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new("Select Subsong")
                                                .font(theme::medium(12.0))
                                                .color(t.text),
                                        );
                                        ui.add_space(8.0);
                                        if icon_button(
                                            ui,
                                            &t,
                                            "chevron-left",
                                            26.0,
                                            false,
                                            "Previous subsong",
                                        )
                                        .clicked()
                                            && self.export_settings.subsong > 1
                                        {
                                            self.export_settings.subsong -= 1;
                                            if let Some(dur) = self.hvsc_browser.song_duration(
                                                &self.sid_file.md5,
                                                self.export_settings.subsong,
                                            ) {
                                                self.export_settings.duration_secs =
                                                    dur.as_secs_f32();
                                            }
                                        }
                                        ui.label(
                                            RichText::new(format!(
                                                "{:02} / {:02}",
                                                self.export_settings.subsong, self.total_songs
                                            ))
                                            .font(theme::mono(12.0))
                                            .color(t.text_muted),
                                        );
                                        if icon_button(
                                            ui,
                                            &t,
                                            "chevron-right",
                                            26.0,
                                            false,
                                            "Next subsong",
                                        )
                                        .clicked()
                                            && self.export_settings.subsong < self.total_songs
                                        {
                                            self.export_settings.subsong += 1;
                                            if let Some(dur) = self.hvsc_browser.song_duration(
                                                &self.sid_file.md5,
                                                self.export_settings.subsong,
                                            ) {
                                                self.export_settings.duration_secs =
                                                    dur.as_secs_f32();
                                            }
                                        }
                                    });
                                }
                            });
                        } else if self.export_tab == ExportTab::File {
                            settings_card(ui, &t, "SID File", |ui| {
                                ui.horizontal(|ui| {
                                    let display = self
                                        .export_file_path
                                        .as_ref()
                                        .map(|path| path.display().to_string())
                                        .unwrap_or_else(|| "No file chosen".to_string());
                                    ui.label(
                                        RichText::new(display)
                                            .font(theme::mono(11.5))
                                            .color(if self.export_file_path.is_some() {
                                                t.text
                                            } else {
                                                t.text_faint
                                            }),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if secondary_button(ui, &t, "Choose SID file…").clicked()
                                            && let Some(path) = rfd::FileDialog::new()
                                                .add_filter("SID tunes", &["sid"])
                                                .pick_file()
                                        {
                                            match SidFile::load(&path) {
                                                Ok(sid) => {
                                                    self.export_file_subsong =
                                                        sid.start_song.clamp(1, sid.songs.max(1));
                                                    if let Some(duration) = self
                                                        .hvsc_browser
                                                        .song_duration(
                                                            &sid.md5,
                                                            self.export_file_subsong,
                                                        )
                                                    {
                                                        self.export_settings.duration_secs =
                                                            duration.as_secs_f32();
                                                    }
                                                    self.export_file_error = None;
                                                    self.export_file_path = Some(path);
                                                    self.export_file_sid = Some(sid);
                                                }
                                                Err(error) => {
                                                    self.export_file_path = Some(path);
                                                    self.export_file_sid = None;
                                                    self.export_file_error = Some(format!(
                                                        "Could not open SID file: {error}"
                                                    ));
                                                }
                                            }
                                        }
                                    });
                                });

                                if let Some(sid) = self.export_file_sid.clone() {
                                    ui.add_space(6.0);
                                    property_row(
                                        ui,
                                        &t,
                                        "Title",
                                        if sid.name.is_empty() { "(untitled)" } else { &sid.name },
                                    );
                                    property_row(
                                        ui,
                                        &t,
                                        "Author",
                                        if sid.author.is_empty() {
                                            "Unknown author"
                                        } else {
                                            &sid.author
                                        },
                                    );
                                    if !sid.released.is_empty() {
                                        property_row(ui, &t, "Released", &sid.released);
                                    }
                                    property_row(ui, &t, "Songs", &sid.songs.to_string());
                                    property_row(
                                        ui,
                                        &t,
                                        "Subsong",
                                        &format!("{} of {}", self.export_file_subsong, sid.songs),
                                    );

                                    if sid.songs > 1 {
                                        ui.add_space(8.0);
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new("Select Subsong")
                                                    .font(theme::medium(12.0))
                                                    .color(t.text),
                                            );
                                            ui.add_space(8.0);
                                            if icon_button(
                                                ui,
                                                &t,
                                                "chevron-left",
                                                26.0,
                                                false,
                                                "Previous subsong",
                                            )
                                            .clicked()
                                                && self.export_file_subsong > 1
                                            {
                                                self.export_file_subsong -= 1;
                                                if let Some(duration) = self
                                                    .hvsc_browser
                                                    .song_duration(
                                                        &sid.md5,
                                                        self.export_file_subsong,
                                                    )
                                                {
                                                    self.export_settings.duration_secs =
                                                        duration.as_secs_f32();
                                                }
                                            }
                                            ui.label(
                                                RichText::new(format!(
                                                    "{:02} / {:02}",
                                                    self.export_file_subsong, sid.songs
                                                ))
                                                .font(theme::mono(12.0))
                                                .color(t.text_muted),
                                            );
                                            if icon_button(
                                                ui,
                                                &t,
                                                "chevron-right",
                                                26.0,
                                                false,
                                                "Next subsong",
                                            )
                                            .clicked()
                                                && self.export_file_subsong < sid.songs
                                            {
                                                self.export_file_subsong += 1;
                                                if let Some(duration) = self
                                                    .hvsc_browser
                                                    .song_duration(
                                                        &sid.md5,
                                                        self.export_file_subsong,
                                                    )
                                                {
                                                    self.export_settings.duration_secs =
                                                        duration.as_secs_f32();
                                                }
                                            }
                                        });
                                    }
                                } else if let Some(error) = &self.export_file_error {
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new(error)
                                            .font(theme::regular(11.5))
                                            .color(t.accent_text),
                                    );
                                } else {
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new(
                                            "Pick a .sid file to export it without changing what is playing.",
                                        )
                                        .font(theme::regular(11.0))
                                        .color(t.text_faint),
                                    );
                                }
                            });
                        } else {
                            if self.export_playlist_path.is_none() {
                                self.export_playlist_path = Some(self.playlist_path.clone());
                                self.reload_export_playlist();
                            }
                            settings_card(ui, &t, "Playlist", |ui| {
                                let files = self.playlist_files.clone();
                                let selected_path = self
                                    .export_playlist_path
                                    .clone()
                                    .unwrap_or_else(|| self.playlist_path.clone());
                                let mut chosen = None;
                                ui.horizontal(|ui| {
                                    ui.add_sized(
                                        [110.0, 18.0],
                                        egui::Label::new(
                                            RichText::new("Playlist")
                                                .font(theme::regular(11.5))
                                                .color(t.text_faint),
                                        ),
                                    );
                                    egui::ComboBox::from_id_salt("export-playlist")
                                        .width(260.0)
                                        .selected_text(playlist_display_name(&selected_path))
                                        .show_ui(ui, |ui| {
                                            if files.is_empty() {
                                                ui.label("No playlists in the library");
                                            }
                                            for path in &files {
                                                if ui
                                                    .selectable_label(
                                                        *path == selected_path,
                                                        playlist_display_name(path),
                                                    )
                                                    .clicked()
                                                {
                                                    chosen = Some(path.clone());
                                                }
                                            }
                                        });
                                });
                                if let Some(path) = chosen {
                                    self.export_playlist_path = Some(path);
                                    self.reload_export_playlist();
                                }

                                ui.add_space(6.0);
                                if let Some(error) = &self.export_playlist_error {
                                    ui.label(
                                        RichText::new(error)
                                            .font(theme::regular(11.5))
                                            .color(t.accent_text),
                                    );
                                } else {
                                    let count = self.export_playlist_entries.len();
                                    ui.label(
                                        RichText::new(format!(
                                            "{count} track{} will be exported to the destination folder.",
                                            if count == 1 { "" } else { "s" }
                                        ))
                                        .font(theme::regular(11.5))
                                        .color(if count == 0 { t.text_faint } else { t.text }),
                                    );
                                    ui.label(
                                        RichText::new(
                                            "Each entry uses its own subsong override when the playlist has one.",
                                        )
                                        .font(theme::regular(11.0))
                                        .color(t.text_faint),
                                    );
                                }
                            });
                        }

                        // ── SID Fine Tuning ─────────────────────────────────
                        settings_card(ui, &t, "SID Fine Tuning", |ui| {
                            // EKV filter
                            let mut ekv = self.export_settings.ekv_filter;
                            if ui.checkbox(&mut ekv, "EKV transistor filter (6581 model)").changed() {
                                self.export_settings.ekv_filter = ekv;
                            }
                            ui.label(
                                RichText::new("Enables non-linear transistor ladder simulation for MOS 6581.")
                                    .font(theme::regular(11.0))
                                    .color(t.text_faint),
                            );

                            ui.add_space(10.0);

                            // Voice mutes
                            ui.label(
                                RichText::new("Voice Configuration")
                                    .font(theme::medium(12.5))
                                    .color(t.text),
                            );
                            ui.label(
                                RichText::new("Select voices to mute during export (unmute = active in mix):")
                                    .font(theme::regular(11.0))
                                    .color(t.text_faint),
                            );
                            ui.add_space(4.0);

                            let voice_count = match self.export_tab {
                                ExportTab::File => self
                                    .export_file_sid
                                    .as_ref()
                                    .map(|sid| sid.sid_count() * 3)
                                    .unwrap_or(0),
                                _ => self.total_voices(),
                            };
                            if self.export_settings.voice_mutes.len() < voice_count {
                                self.export_settings.voice_mutes.resize(voice_count, false);
                            }

                            ui.horizontal_wrapped(|ui| {
                                for i in 0..voice_count {
                                    let is_muted = self.export_settings.voice_mutes.get(i).copied().unwrap_or(false);
                                    let mut active = !is_muted;
                                    let label = format!("Voice {}", i + 1);
                                    if ui.checkbox(&mut active, &label).changed() {
                                        if let Some(slot) = self.export_settings.voice_mutes.get_mut(i) {
                                            *slot = !active;
                                        }
                                    }
                                }
                            });
                        });

                        // ── Format & Audio Settings ─────────────────────────
                        settings_card(ui, &t, "Format & Quality", |ui| {
                            ui.label(
                                RichText::new("Export Format")
                                    .font(theme::medium(12.5))
                                    .color(t.text),
                            );
                            let fmt_labels = ["WAV", "FLAC", "MP3"];
                            let fmt_idx = match self.export_settings.format {
                                ExportFormat::Wav => 0,
                                ExportFormat::Flac => 1,
                                ExportFormat::Mp3 => 2,
                            };
                            if let Some(choice) = segmented(ui, &t, fmt_idx, &fmt_labels) {
                                self.export_settings.format = match choice {
                                    1 => ExportFormat::Flac,
                                    2 => ExportFormat::Mp3,
                                    _ => ExportFormat::Wav,
                                };
                            }
                            ui.label(
                                RichText::new(match self.export_settings.format {
                                    ExportFormat::Wav => "Lossless 16-bit uncompressed PCM (native support, universal compatibility).",
                                    ExportFormat::Flac => "Lossless compressed audio (via ffmpeg if installed, or high-definition WAV).",
                                    ExportFormat::Mp3 => "MPEG Layer-3 compressed audio (delegates to ffmpeg libmp3lame).",
                                })
                                .font(theme::regular(11.0))
                                .color(t.text_faint),
                            );
                            if matches!(
                                self.export_settings.format,
                                ExportFormat::Flac | ExportFormat::Mp3
                            ) {
                                ui.add_space(4.0);
                                if ghost_button(ui, &t, "View FFmpeg installation guide").clicked() {
                                    open_url(FFMPEG_DOCS_URL);
                                }
                            }

                            ui.add_space(10.0);

                            // Duration
                            let (length_md5, length_subsong) = match self.export_tab {
                                ExportTab::File => (
                                    self.export_file_sid
                                        .as_ref()
                                        .map(|sid| sid.md5.clone()),
                                    self.export_file_subsong,
                                ),
                                ExportTab::Playlist => (None, 1),
                                ExportTab::Current => (
                                    Some(self.sid_file.md5.clone()),
                                    self.export_settings.subsong,
                                ),
                            };
                            let hvsc_length = length_md5
                                .as_deref()
                                .and_then(|md5| {
                                    self.hvsc_browser.song_duration(md5, length_subsong)
                                });
                            ui.horizontal(|ui| {
                                ui.add_sized(
                                    [110.0, 18.0],
                                    egui::Label::new(
                                        RichText::new("Duration")
                                            .font(theme::regular(11.5))
                                            .color(t.text_faint),
                                    ),
                                );
                                ui.add(
                                    egui::DragValue::new(&mut self.export_settings.duration_secs)
                                        .speed(1.0)
                                        .range(1.0..=1200.0)
                                        .suffix(" s"),
                                );
                                let secs = self.export_settings.duration_secs as u64;
                                ui.label(
                                    RichText::new(format!("({:02}:{:02})", secs / 60, secs % 60))
                                        .font(theme::mono(11.0))
                                        .color(t.text_muted),
                                );

                                if let Some(d) = hvsc_length {
                                    let hsecs = d.as_secs();
                                    if secondary_button(
                                        ui,
                                        &t,
                                        &format!("HVSC Length: {:02}:{:02}", hsecs / 60, hsecs % 60),
                                    )
                                    .on_hover_text("Load tune duration from HVSC database")
                                    .clicked()
                                    {
                                        self.export_settings.duration_secs = d.as_secs_f32();
                                    }
                                }
                            });

                            ui.add_space(6.0);

                            // Fade-out
                            ui.horizontal(|ui| {
                                ui.add_sized(
                                    [110.0, 18.0],
                                    egui::Label::new(
                                        RichText::new("Fade-out")
                                            .font(theme::regular(11.5))
                                            .color(t.text_faint),
                                    ),
                                );
                                ui.add(
                                    egui::DragValue::new(&mut self.export_settings.fade_out_secs)
                                        .speed(0.5)
                                        .range(0.0..=30.0)
                                        .suffix(" s"),
                                );
                            });

                            ui.add_space(6.0);

                            // Sample rate
                            ui.horizontal(|ui| {
                                ui.add_sized(
                                    [110.0, 18.0],
                                    egui::Label::new(
                                        RichText::new("Sample rate")
                                            .font(theme::regular(11.5))
                                            .color(t.text_faint),
                                    ),
                                );
                                egui::ComboBox::from_id_salt("export-rate")
                                    .width(120.0)
                                    .selected_text(format!("{} Hz", self.export_settings.sample_rate))
                                    .show_ui(ui, |ui| {
                                        for &rate in &[22050u32, 44100, 48000, 96000] {
                                            ui.selectable_value(
                                                &mut self.export_settings.sample_rate,
                                                rate,
                                                format!("{rate} Hz"),
                                            );
                                        }
                                    });
                            });

                            ui.add_space(6.0);

                            // Master gain
                            ui.horizontal(|ui| {
                                ui.add_sized(
                                    [110.0, 18.0],
                                    egui::Label::new(
                                        RichText::new("Master gain")
                                            .font(theme::regular(11.5))
                                            .color(t.text_faint),
                                    ),
                                );
                                crate::theme::slider(
                                    ui,
                                    egui::Slider::new(&mut self.export_settings.gain, 0.0..=1.5)
                                        .show_value(true),
                                );
                            });

                            // MP3 bitrate
                            if self.export_settings.format == ExportFormat::Mp3 {
                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    ui.add_sized(
                                        [110.0, 18.0],
                                        egui::Label::new(
                                            RichText::new("MP3 bitrate")
                                                .font(theme::regular(11.5))
                                                .color(t.text_faint),
                                        ),
                                    );
                                    egui::ComboBox::from_id_salt("export-mp3-kbps")
                                        .width(120.0)
                                        .selected_text(format!("{} kbps", self.export_settings.mp3_bitrate_kbps))
                                        .show_ui(ui, |ui| {
                                            for &br in &[128u32, 192, 256, 320] {
                                                ui.selectable_value(
                                                    &mut self.export_settings.mp3_bitrate_kbps,
                                                    br,
                                                    format!("{br} kbps"),
                                                );
                                            }
                                        });
                                });
                            }
                        });

                        // ── Destination Directory ───────────────────────────
                        settings_card(ui, &t, "Save Location", |ui| {
                            ui.horizontal(|ui| {
                                let dir_display = match &self.export_output_dir {
                                    Some(d) => d.to_string_lossy().to_string(),
                                    None => "Default folder (choose destination on export)".to_string(),
                                };
                                ui.label(
                                    RichText::new(dir_display)
                                        .font(theme::mono(11.5))
                                        .color(if self.export_output_dir.is_some() {
                                            t.text
                                        } else {
                                            t.text_faint
                                        }),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if secondary_button(ui, &t, "Choose folder…").clicked() {
                                        if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                                            self.export_output_dir = Some(folder);
                                        }
                                    }
                                });
                            });

                            if let Some(ref path) = self.export_last_path {
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new(format!("Last exported: {}", path.display()))
                                        .font(theme::regular(11.0))
                                        .color(t.text_muted),
                                );
                            }
                        });

                        // ── Export Render ──────────────────────────────────
                        let (can_export, mut export_label) = match self.export_tab {
                            ExportTab::Current => (
                                !self.sid_file.name.is_empty(),
                                format!("Export to {}…", self.export_settings.format.label()),
                            ),
                            ExportTab::File => (
                                self.export_file_sid.is_some(),
                                format!("Export to {}…", self.export_settings.format.label()),
                            ),
                            ExportTab::Playlist => (
                                !self.export_playlist_entries.is_empty(),
                                format!(
                                    "Export playlist ({} track{})…",
                                    self.export_playlist_entries.len(),
                                    if self.export_playlist_entries.len() == 1 { "" } else { "s" }
                                ),
                            ),
                        };
                        if self.export_running() {
                            export_label = "Export running…".to_string();
                        }

                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if can_export && !self.export_running() {
                                if primary_button(ui, &t, &export_label).clicked() {
                                    self.start_export();
                                }
                            } else {
                                let font = theme::medium(12.5);
                                let w = text_width(ui, &export_label, &font) + 26.0;
                                let (rect, _) =
                                    ui.allocate_exact_size(vec2(w, 30.0), Sense::hover());
                                ui.painter().rect_filled(rect, CornerRadius::same(7), t.hover);
                                ui.painter().text(
                                    rect.center(),
                                    Align2::CENTER_CENTER,
                                    &export_label,
                                    font,
                                    t.text_faint,
                                );
                                ui.add_space(10.0);
                                let hint = match self.export_tab {
                                    ExportTab::Current => {
                                        "Open a SID file first from File or Home."
                                    }
                                    ExportTab::File => "Choose a SID file above first.",
                                    ExportTab::Playlist => "Choose a non-empty playlist above.",
                                };
                                ui.label(
                                    RichText::new(hint)
                                        .font(theme::regular(12.0))
                                        .color(t.text_faint),
                                );
                            }
                        });
                    });
            });
    }

    fn connect_view(&mut self, ui: &mut egui::Ui) {
        let t = Tokens::get(ui.ctx());
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Frame::NONE
                    .inner_margin(Margin {
                        left: 32,
                        right: 32,
                        top: 26,
                        bottom: 26,
                    })
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());

                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new("Connect")
                                        .font(theme::semibold(22.0))
                                        .color(t.text),
                                );
                                ui.label(
                                    RichText::new("Access live LAN audio streaming and WebSocket remote control from other devices.")
                                        .font(theme::regular(13.0))
                                        .color(t.text_muted),
                                );
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.button("Refresh IP").clicked() {
                                    self.lan_ip = detect_lan_ip();
                                    self.qr_stream_tex = None;
                                    self.qr_control_tex = None;
                                }
                                ui.label(
                                    RichText::new(format!("LAN IP: {}", self.lan_ip))
                                        .font(theme::mono(12.5))
                                        .color(t.text_muted),
                                );
                            });
                        });

                        ui.add_space(16.0);

                        // Tabs: Stream | Control
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            if mode_tab(
                                ui,
                                &t,
                                "Stream",
                                self.connect_tab == ConnectTab::Stream,
                            )
                            .clicked()
                            {
                                self.connect_tab = ConnectTab::Stream;
                            }
                            if mode_tab(
                                ui,
                                &t,
                                "Control",
                                self.connect_tab == ConnectTab::Control,
                            )
                            .clicked()
                            {
                                self.connect_tab = ConnectTab::Control;
                            }
                        });

                        ui.add_space(14.0);

                        let stream_url = format!("http://{}:{}/stream", self.lan_ip, self.stream_port);
                        let pcm_url = format!("http://{}:{}/pcm", self.lan_ip, self.stream_port);
                        let control_url = format!("http://{}:{}/", self.lan_ip, self.control_port);
                        let ctx = ui.ctx().clone();

                        egui::Frame::NONE
                            .fill(t.panel)
                            .stroke(Stroke::new(1.0_f32, t.border))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::same(20))
                            .show(ui, |ui| match self.connect_tab {
                                ConnectTab::Stream => {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new("Live Audio Stream (LAN)")
                                                .font(theme::semibold(16.0))
                                                .color(t.text),
                                        );
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            let mut enabled = self.is_stream_enabled();
                                            if ui.checkbox(&mut enabled, "Enable Stream").changed() {
                                                self.set_stream_enabled(enabled);
                                            }
                                        });
                                    });
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new(
                                            "Streams real-time 44.1 kHz, 16-bit stereo PCM audio from SidCraft to other devices on your local network. \
                                             Open the WAV stream URL in any web browser or media player (such as VLC), or use the raw PCM endpoint with ffplay.",
                                        )
                                        .font(theme::regular(13.0))
                                        .color(t.text_muted),
                                    );
                                    if let Some(err) = &self.stream_error {
                                        ui.add_space(10.0);
                                        ui.label(
                                            RichText::new(err)
                                                .font(theme::regular(12.5))
                                                .color(Color32::from_rgb(0xDD, 0x4F, 0x4B)),
                                        );
                                    }
                                    ui.add_space(16.0);

                                    if !self.is_stream_enabled() {
                                        ui.label(
                                            RichText::new(format!(
                                                "Audio stream is disabled. Enable it above to start listening on port {}.",
                                                self.stream_port
                                            ))
                                            .font(theme::regular(13.0))
                                            .color(t.text_faint),
                                        );
                                    } else {
                                        ui.horizontal(|ui| {
                                            ui.vertical(|ui| {
                                                ui.set_min_width(340.0);
                                                ui.label(
                                                    RichText::new("WAV Stream URL (Browser / VLC)")
                                                        .font(theme::medium(12.5))
                                                        .color(t.text),
                                                );
                                                ui.add_space(4.0);
                                                ui.horizontal(|ui| {
                                                    let mut url_buf = stream_url.clone();
                                                    ui.add(
                                                        egui::TextEdit::singleline(&mut url_buf)
                                                            .font(theme::mono(12.5))
                                                            .desired_width(300.0),
                                                    );
                                                    if ui.button("Copy").clicked() {
                                                        ui.ctx().copy_text(stream_url.clone());
                                                        self.set_status("Stream URL copied");
                                                    }
                                                });

                                                ui.add_space(12.0);
                                                ui.label(
                                                    RichText::new("Raw PCM URL (ffplay / Custom Clients)")
                                                        .font(theme::medium(12.5))
                                                        .color(t.text),
                                                );
                                                ui.add_space(4.0);
                                                ui.horizontal(|ui| {
                                                    let mut pcm_buf = pcm_url.clone();
                                                    ui.add(
                                                        egui::TextEdit::singleline(&mut pcm_buf)
                                                            .font(theme::mono(12.5))
                                                            .desired_width(300.0),
                                                    );
                                                    if ui.button("Copy").clicked() {
                                                        ui.ctx().copy_text(pcm_url.clone());
                                                        self.set_status("PCM URL copied");
                                                    }
                                                });

                                                ui.add_space(12.0);
                                                let ffplay_cmd = format!(
                                                    "ffplay -f s16le -ar 44100 -ch_layout stereo \"{pcm_url}\""
                                                );
                                                ui.label(
                                                    RichText::new("How to play with ffplay:")
                                                        .font(theme::medium(12.0))
                                                        .color(t.text_muted),
                                                );
                                                ui.horizontal(|ui| {
                                                    let mut cmd_buf = ffplay_cmd.clone();
                                                    ui.add(
                                                        egui::TextEdit::singleline(&mut cmd_buf)
                                                            .font(theme::mono(11.5))
                                                            .desired_width(300.0),
                                                    );
                                                    if ui.button("Copy").clicked() {
                                                        ui.ctx().copy_text(ffplay_cmd);
                                                        self.set_status("ffplay command copied");
                                                    }
                                                });
                                            });

                                            ui.add_space(24.0);

                                            ui.vertical_centered(|ui| {
                                                if let Some(tex) = qr_texture_for_url(
                                                    &ctx,
                                                    &mut self.qr_stream_tex,
                                                    &stream_url,
                                                    "qr-stream",
                                                ) {
                                                    egui::Frame::NONE
                                                        .fill(Color32::WHITE)
                                                        .corner_radius(CornerRadius::same(8))
                                                        .inner_margin(Margin::same(8))
                                                        .show(ui, |ui| {
                                                            ui.image(egui::load::SizedTexture::new(
                                                                tex.id(),
                                                                vec2(170.0, 170.0),
                                                            ));
                                                        });
                                                    ui.add_space(6.0);
                                                    ui.label(
                                                        RichText::new("Scan to open /stream")
                                                            .font(theme::regular(11.5))
                                                            .color(t.text_faint),
                                                    );
                                                }
                                            });
                                        });
                                    }
                                }
                                ConnectTab::Control => {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new("WebSocket Remote Control")
                                                .font(theme::semibold(16.0))
                                                .color(t.text),
                                        );
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            let mut enabled = self.is_remote_control_enabled();
                                            if ui.checkbox(&mut enabled, "Enable Remote Control").changed() {
                                                self.set_remote_control_enabled(enabled);
                                            }
                                        });
                                    });
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new(
                                            "Control SidCraft wirelessly from your phone, tablet, or another PC on the same local network. \
                                             Scan the QR code or open the URL below in any modern browser to play/pause, switch tracks, adjust volume, seek, and change playlists in real time.",
                                        )
                                        .font(theme::regular(13.0))
                                        .color(t.text_muted),
                                    );
                                    if let Some(err) = &self.control_error {
                                        ui.add_space(10.0);
                                        ui.label(
                                            RichText::new(err)
                                                .font(theme::regular(12.5))
                                                .color(Color32::from_rgb(0xDD, 0x4F, 0x4B)),
                                        );
                                    }
                                    ui.add_space(16.0);

                                    if !self.is_remote_control_enabled() {
                                        ui.label(
                                            RichText::new(format!(
                                                "Remote control is disabled. Enable it above to start listening on port {}.",
                                                self.control_port
                                            ))
                                            .font(theme::regular(13.0))
                                            .color(t.text_faint),
                                        );
                                    } else {
                                        ui.horizontal(|ui| {
                                            ui.vertical(|ui| {
                                                ui.set_min_width(340.0);
                                                ui.label(
                                                    RichText::new("Remote Control URL")
                                                        .font(theme::medium(12.5))
                                                        .color(t.text),
                                                );
                                                ui.add_space(4.0);
                                                ui.horizontal(|ui| {
                                                    let mut ctrl_buf = control_url.clone();
                                                    ui.add(
                                                        egui::TextEdit::singleline(&mut ctrl_buf)
                                                            .font(theme::mono(12.5))
                                                            .desired_width(300.0),
                                                    );
                                                    if ui.button("Copy").clicked() {
                                                        ui.ctx().copy_text(control_url.clone());
                                                        self.set_status("Control URL copied");
                                                    }
                                                });

                                                ui.add_space(14.0);
                                                ui.label(
                                                    RichText::new("How to use:")
                                                        .font(theme::medium(12.5))
                                                        .color(t.text),
                                                );
                                                ui.add_space(4.0);
                                                for tip in [
                                                    "1. Ensure your phone or device is on the same Wi-Fi / LAN.",
                                                    "2. Scan the QR code or type the URL into your browser.",
                                                    "3. Track info, composer, DJ status, and playlists sync live.",
                                                ] {
                                                    ui.label(
                                                        RichText::new(tip)
                                                            .font(theme::regular(12.5))
                                                            .color(t.text_muted),
                                                    );
                                                }
                                            });

                                            ui.add_space(24.0);

                                            ui.vertical_centered(|ui| {
                                                if let Some(tex) = qr_texture_for_url(
                                                    &ctx,
                                                    &mut self.qr_control_tex,
                                                    &control_url,
                                                    "qr-control",
                                                ) {
                                                    egui::Frame::NONE
                                                        .fill(Color32::WHITE)
                                                        .corner_radius(CornerRadius::same(8))
                                                        .inner_margin(Margin::same(8))
                                                        .show(ui, |ui| {
                                                            ui.image(egui::load::SizedTexture::new(
                                                                tex.id(),
                                                                vec2(170.0, 170.0),
                                                            ));
                                                        });
                                                    ui.add_space(6.0);
                                                    ui.label(
                                                        RichText::new("Scan to open Remote Control")
                                                            .font(theme::regular(11.5))
                                                            .color(t.text_faint),
                                                    );
                                                }
                                            });
                                        });
                                    }
                                }
                            });
                    });
            });
    }

    fn settings_view(&mut self, ui: &mut egui::Ui) {
        let t = Tokens::get(ui.ctx());
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Frame::NONE
                    .inner_margin(Margin {
                        left: 32,
                        right: 32,
                        top: 26,
                        bottom: 26,
                    })
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new("Settings")
                                .font(theme::semibold(22.0))
                                .color(t.text),
                        );
                        ui.label(
                            RichText::new("Appearance, playback and emulation preferences.")
                                .font(theme::regular(12.0))
                                .color(t.text_muted),
                        );
                        ui.add_space(12.0);

                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                            for tab in crate::SettingsTab::ALL {
                                if mode_tab(ui, &t, tab.label(), self.settings_tab == tab).clicked() {
                                    self.settings_tab = tab;
                                }
                            }
                        });
                        ui.add_space(16.0);

                        match self.settings_tab {
                            crate::SettingsTab::Appearance => {
                        settings_card(ui, &t, "Appearance", |ui| {
                            ui.label(
                                RichText::new("Theme")
                                    .font(theme::medium(12.5))
                                    .color(t.text),
                            );
                            let labels = [
                                ThemePreference::System.label(),
                                ThemePreference::Light.label(),
                                ThemePreference::Dark.label(),
                            ];
                            let current = match self.theme_pref {
                                ThemePreference::System => 0,
                                ThemePreference::Light => 1,
                                ThemePreference::Dark => 2,
                            };
                            if let Some(choice) = segmented(ui, &t, current, &labels) {
                                self.theme_pref = match choice {
                                    1 => ThemePreference::Light,
                                    2 => ThemePreference::Dark,
                                    _ => ThemePreference::System,
                                };
                            }
                            ui.label(
                                RichText::new("System follows the operating system's light/dark setting.")
                                    .font(theme::regular(11.5))
                                    .color(t.text_faint),
                            );
                            ui.add_space(14.0);
                            ui.label(
                                RichText::new("Accent colour")
                                    .font(theme::medium(12.5))
                                    .color(t.text),
                            );
                            if let Some(accent) = accent_picker(ui, &t, self.accent) {
                                self.accent = accent;
                            }
                            ui.label(
                                RichText::new("Changes buttons, selected rows, tabs and other active controls.")
                                    .font(theme::regular(11.5))
                                    .color(t.text_faint),
                            );
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new("Visualiser")
                                    .font(theme::medium(12.5))
                                    .color(t.text),
                            );
                            let mut mode = self.viz_mode;
                            egui::ComboBox::from_id_salt("settings-viz")
                                .width(180.0)
                                .selected_text(mode.label())
                                .show_ui(ui, |ui| {
                                    for option in VizMode::ALL {
                                        ui.selectable_value(&mut mode, option, option.label());
                                    }
                                });
                            if mode != self.viz_mode {
                                self.viz_mode = mode;
                            }
                            ui.add_space(14.0);
                            ui.label(
                                RichText::new("CSDb artwork opacity")
                                    .font(theme::medium(12.5))
                                    .color(t.text),
                            );
                            let mut artwork_opacity = self.artwork_opacity;
                            crate::theme::slider(
                                ui,
                                egui::Slider::new(&mut artwork_opacity, 0.0..=1.0)
                                    .text("")
                                    .custom_formatter(|v, _| format!("{:.0}%", v * 100.0)),
                            );
                            if (artwork_opacity - self.artwork_opacity).abs() > 0.001 {
                                self.artwork_opacity = artwork_opacity;
                            }
                            ui.label(
                                RichText::new("Background opacity of CSDb release artwork in the inspector and mini player.")
                                    .font(theme::regular(11.5))
                                    .color(t.text_faint),
                            );
                            ui.add_space(14.0);
                            ui.label(
                                RichText::new("Chip marking opacity")
                                    .font(theme::medium(12.5))
                                    .color(t.text),
                            );
                            let mut marking_opacity = self.marking_opacity;
                            crate::theme::slider(
                                ui,
                                egui::Slider::new(&mut marking_opacity, 0.0..=1.0)
                                    .text("")
                                    .custom_formatter(|v, _| format!("{:.0}%", v * 100.0)),
                            );
                            if (marking_opacity - self.marking_opacity).abs() > 0.001 {
                                self.marking_opacity = marking_opacity;
                            }
                            ui.label(
                                RichText::new("Background opacity of the 6581/8580 chip marking on the player card.")
                                    .font(theme::regular(11.5))
                                    .color(t.text_faint),
                            );
                            ui.add_space(14.0);
                            ui.checkbox(
                                &mut self.player_bg_enabled,
                                "Animated player background",
                            );
                            ui.label(
                                RichText::new("Shows an animated cropped view of the background image behind the player card.")
                                    .font(theme::regular(11.5))
                                    .color(t.text_faint),
                            );
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new("Player background image")
                                    .font(theme::medium(12.5))
                                    .color(t.text),
                            );
                            let bg_labels = [
                                crate::PlayerBgImage::C64.label(),
                                crate::PlayerBgImage::Mos6581.label(),
                                crate::PlayerBgImage::Mos8580.label(),
                            ];
                            let bg_current = crate::PlayerBgImage::ALL
                                .iter()
                                .position(|&item| item == self.player_bg_image)
                                .unwrap_or(0);
                            if let Some(choice) = segmented(ui, &t, bg_current, &bg_labels) {
                                if let Some(&selected) = crate::PlayerBgImage::ALL.get(choice) {
                                    self.player_bg_image = selected;
                                }
                            }
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new("Player background opacity")
                                    .font(theme::medium(12.5))
                                    .color(t.text),
                            );
                            let mut player_bg_opacity = self.player_bg_opacity.clamp(0.05, 0.25);
                            crate::theme::slider(
                                ui,
                                egui::Slider::new(&mut player_bg_opacity, 0.05..=0.25)
                                    .text("")
                                    .custom_formatter(|v, _| format!("{:.0}%", v * 100.0)),
                            );
                            if (player_bg_opacity - self.player_bg_opacity).abs() > 0.001 {
                                self.player_bg_opacity = player_bg_opacity;
                            }
                            ui.label(
                                RichText::new("Opacity of the animated background behind the player card.")
                                    .font(theme::regular(11.5))
                                    .color(t.text_faint),
                            );
                        });

                        #[cfg(target_os = "linux")]
                        settings_card(ui, &t, "Window", |ui| {
                            if crate::x11_display_available() {
                                let mut remember_positions = !self.config.prefer_wayland;
                                if ui
                                    .checkbox(&mut remember_positions, "Remember window positions")
                                    .changed()
                                {
                                    self.config.prefer_wayland = !remember_positions;
                                    self.config.save();
                                }
                                ui.label(
                                    RichText::new(
                                        "SidCraft uses X11 (XWayland works too) so the full \
                                         window and the mini player each reopen where you left \
                                         them. Native Wayland does not let applications read or \
                                         set window positions; clear this only if you prefer \
                                         Wayland and do not need position memory. Takes effect \
                                         after restarting SidCraft.",
                                    )
                                    .font(theme::regular(11.5))
                                    .color(t.text_faint),
                                );
                            } else {
                                ui.label(
                                    RichText::new(
                                        "No X11/XWayland display was found, so the compositor \
                                         places windows and SidCraft cannot remember their \
                                         positions. Enable XWayland to restore separate \
                                         positions for the full window and the mini player.",
                                    )
                                    .font(theme::regular(11.5))
                                    .color(t.text_faint),
                                );
                            }
                        });
                            }
                            crate::SettingsTab::Playback => {
                        settings_card(ui, &t, "Playback", |ui| {
                            ui.label(
                                RichText::new("Video standard")
                                    .font(theme::medium(12.5))
                                    .color(t.text),
                            );
                            let current = match self.config.video_standard.as_str() {
                                "pal" => 1,
                                "ntsc" => 2,
                                _ => 0,
                            };
                            if let Some(choice) =
                                segmented(ui, &t, current, &["Auto", "PAL", "NTSC"])
                            {
                                self.config.video_standard = ["auto", "pal", "ntsc"][choice].to_string();
                                self.config.save();
                                self.apply_audio_preferences();
                            }
                            ui.label(
                                RichText::new(
                                    "Auto follows the SID header. The override is applied when a \
                                     tune is loaded, so a running tune keeps its current clock.",
                                )
                                .font(theme::regular(11.5))
                                .color(t.text_faint),
                            );

                            ui.add_space(14.0);
                            ui.label(
                                RichText::new("Stereo panning")
                                    .font(theme::medium(12.5))
                                    .color(t.text),
                            );
                            let pan_current = match self.config.pan_mode.as_str() {
                                "mono" => 1,
                                "preset" => 2,
                                "custom" => 3,
                                _ => 0,
                            };
                            if let Some(choice) = segmented(
                                ui,
                                &t,
                                pan_current,
                                &["Auto (PSID)", "Mono", "Preset", "Custom"],
                            ) {
                                self.config.pan_mode = match choice {
                                    1 => "mono",
                                    2 => "preset",
                                    3 => "custom",
                                    _ => "auto",
                                }
                                .to_string();
                                if choice == 3 {
                                    let count = self.chip_models.len().max(1);
                                    self.config.sid_pans.resize(count, 0.5);
                                }
                                self.config.save();
                                self.apply_audio_preferences();
                            }
                            ui.label(
                                RichText::new(
                                    "Auto uses the PSID v5 panning hint when present and mono \
                                     otherwise. The preset places SID1 left, SID2 right and \
                                     SID3 centre.",
                                )
                                .font(theme::regular(11.5))
                                .color(t.text_faint),
                            );
                            if self.config.pan_mode == "custom" {
                                let count = self.chip_models.len().max(1);
                                self.config.sid_pans.resize(count, 0.5);
                                ui.add_space(8.0);
                                for index in 0..count {
                                    let mut value = self.config.sid_pans[index];
                                    let label = if value < 0.33 {
                                        "Left"
                                    } else if value > 0.67 {
                                        "Right"
                                    } else {
                                        "Centre"
                                    };
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(format!("SID {}", index + 1))
                                                .font(theme::regular(12.0))
                                                .color(t.text_muted),
                                        );
                                        let mut changed = false;
                                        egui::ComboBox::from_id_salt(("pan", index))
                                            .width(110.0)
                                            .selected_text(label)
                                            .show_ui(ui, |ui| {
                                                for (text, pan) in [
                                                    ("Left", 0.0_f32),
                                                    ("Centre", 0.5),
                                                    ("Right", 1.0),
                                                ] {
                                                    if ui
                                                        .selectable_value(
                                                            &mut value,
                                                            pan,
                                                            text,
                                                        )
                                                        .changed()
                                                    {
                                                        changed = true;
                                                    }
                                                }
                                            });
                                        if changed {
                                            self.config.sid_pans[index] = value;
                                            self.config.save();
                                            self.apply_audio_preferences();
                                        }
                                    });
                                }
                            }
                        });

                        settings_card(ui, &t, "Emulation", |ui| {
                            property_row(ui, &t, "SID chip", self.chip_label());
                            property_row(ui, &t, "Clock", self.clock_label());
                            property_row(ui, &t, "Chips in tune", self.sid_count_label());
                            property_row(ui, &t, "Subsong", &format!("{} / {}", self.current_song, self.total_songs));
                            ui.add_space(8.0);
                            let mut ekv = self.ekv_filter;
                            if ui.checkbox(&mut ekv, "EKV transistor filter").changed() {
                                self.set_ekv_filter(ekv);
                            }
                            if secondary_button(ui, &t, "Cycle SID chip model").clicked() {
                                self.cycle_chip_model();
                            }
                        });

                        settings_card(ui, &t, "Audio", |ui| {
                            property_row(ui, &t, "Output rate", &format!("{} Hz", self.sample_rate));
                            property_row(ui, &t, "Resampling", &format!("{:?}", self.sampling_method));
                            property_row(ui, &t, "Voices", &self.vu_meter.voice_count().to_string());
                            property_row(ui, &t, "Status", if self.paused { "Paused" } else { "Playing" });
                        });
                            }
                            crate::SettingsTab::MiniPlayer => {
                        settings_card(ui, &t, "Mini player", |ui| {
                            ui.label(
                                RichText::new("Opacity")
                                    .font(theme::medium(12.5))
                                    .color(t.text),
                            );
                            let mut opacity = self.mini_opacity;
                            crate::theme::slider(
                                ui,
                                egui::Slider::new(&mut opacity, 0.25..=1.0)
                                    .text("")
                                    .custom_formatter(|v, _| format!("{:.0}%", v * 100.0)),
                            );
                            if (opacity - self.mini_opacity).abs() > 0.001 {
                                self.mini_opacity = opacity;
                            }
                            ui.label(
                                RichText::new(
                                    "Transparency is drawn by SidCraft and works on Windows, \
                                     macOS and Linux desktops.",
                                )
                                .font(theme::regular(11.5))
                                .color(t.text_faint),
                            );
                            ui.add_space(8.0);
                            let mut show_visualizer = self.config.mini_show_visualizer;
                            if ui
                                .checkbox(&mut show_visualizer, "Show visualiser in mini player")
                                .changed()
                            {
                                self.config.mini_show_visualizer = show_visualizer;
                                self.config.save();
                            }
                            ui.add_space(8.0);
                            let mut always_on_top = self.config.mini_always_on_top;
                            if ui.checkbox(&mut always_on_top, "Always on top").changed() {
                                self.config.mini_always_on_top = always_on_top;
                                self.config.save();
                            }
                            ui.add_space(8.0);
                            let mut start = self.start_in_mini;
                            if ui.checkbox(&mut start, "Start in mini player").changed() {
                                self.start_in_mini = start;
                            }
                            ui.label(
                                RichText::new(
                                    "Opens the frameless player on launch. Return to the full \
                                     shell with the expand button or Ctrl+M.",
                                )
                                .font(theme::regular(11.5))
                                .color(t.text_faint),
                            );
                        });
                            }
                            crate::SettingsTab::Playlists => {
                        settings_card(ui, &t, "Playlists", |ui| {
                            let mut show = self.config.show_favourite_top_100;
                            if ui.checkbox(&mut show, "Favourite Top 100 SIDs").changed() {
                                self.config.show_favourite_top_100 = show;
                                self.sync_favourite_playlist();
                            }
                            ui.label(
                                RichText::new(
                                    "Shows the Favourite Top 100 SIDs playlist in the playlist \
                                     library. Turning it off removes its M3U file.",
                                )
                                .font(theme::regular(11.5))
                                .color(t.text_faint),
                            );
                            ui.add_space(10.0);
                            let mut resume = self.config.resume_last_track;
                            if ui
                                .checkbox(&mut resume, "Resume the active playlist on startup")
                                .changed()
                            {
                                self.config.resume_last_track = resume;
                                if !resume {
                                    self.config.last_playlist_index = None;
                                }
                                self.config.save();
                            }
                            ui.label(
                                RichText::new(
                                    "Reopens the last-played playlist on its last track. The \
                                     playback position inside the tune is not restored.",
                                )
                                .font(theme::regular(11.5))
                                .color(t.text_faint),
                            );
                        });
                            }
                            crate::SettingsTab::HvscMirrors => {
                        settings_card(ui, &t, "HVSC mirrors", |ui| {
                            ui.label(
                                RichText::new(
                                    "The selected mirror is used for browsing, search, random playlists and HVSC playlist entries.",
                                )
                                .font(theme::regular(11.5))
                                .color(t.text_faint),
                            );
                            ui.add_space(8.0);

                            let mirrors = self.config.hvsc_mirrors.clone();
                            let active_id = self.config.active_hvsc_mirror;
                            let selected_name = mirrors
                                .iter()
                                .find(|mirror| mirror.id == active_id)
                                .map(|mirror| mirror.name.clone())
                                .unwrap_or_default();
                            let mut selected = active_id;
                            egui::ComboBox::from_id_salt("settings-hvsc-mirror")
                                .width(220.0)
                                .selected_text(&selected_name)
                                .show_ui(ui, |ui| {
                                    for mirror in &mirrors {
                                        ui.selectable_value(
                                            &mut selected,
                                            mirror.id,
                                            mirror.name.as_str(),
                                        );
                                    }
                                });
                            if selected != active_id {
                                self.select_hvsc_mirror(selected);
                            }
                            ui.add_space(10.0);

                            for mirror in &mirrors {
                                ui.horizontal(|ui| {
                                    let name = if mirror.id == active_id {
                                        format!("{}  (default)", mirror.name)
                                    } else {
                                        mirror.name.clone()
                                    };
                                    ui.label(
                                        RichText::new(name)
                                            .font(theme::medium(12.0))
                                            .color(t.text),
                                    );
                                    ui.label(
                                        RichText::new(&mirror.location)
                                            .font(theme::regular(11.0))
                                            .color(t.text_faint),
                                    );
                                });
                                ui.horizontal(|ui| {
                                    if mirror.id != active_id
                                        && secondary_button(ui, &t, "Make default").clicked()
                                    {
                                        self.select_hvsc_mirror(mirror.id);
                                    }
                                    if secondary_button(ui, &t, "Edit").clicked() {
                                        self.open_hvsc_mirror_editor(Some(mirror.id));
                                    }
                                    if secondary_button(ui, &t, "Remove").clicked() {
                                        self.remove_hvsc_mirror(mirror.id);
                                    }
                                });
                                ui.add_space(6.0);
                            }

                            ui.horizontal(|ui| {
                                if secondary_button(ui, &t, "Add mirror").clicked() {
                                    self.open_hvsc_mirror_editor(None);
                                }
                                if secondary_button(ui, &t, "Add local folder…").clicked()
                                    && let Some(path) = rfd::FileDialog::new().pick_folder()
                                {
                                    self.add_local_hvsc_folder(path);
                                }
                            });
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                let busy = !matches!(self.hvsc_download, HvscDownloadProgress::Idle);
                                if ui
                                    .add_enabled_ui(!busy, |ui| secondary_button(ui, &t, "Download HVSC"))
                                    .inner
                                    .on_hover_text(
                                        "Download the full HVSC archive and extract C64Music into a folder you choose",
                                    )
                                    .clicked()
                                {
                                    self.choose_and_download_hvsc();
                                }
                                if let Some(release) = self.hvsc_browser.release {
                                    ui.label(
                                        RichText::new(format!("HVSC #{release}"))
                                            .font(theme::regular(11.0))
                                            .color(t.text_faint),
                                    );
                                }
                            });
                            ui.label(
                                RichText::new(
                                    "Download HVSC saves and extracts the complete collection into the folder you choose, then adds its C64Music directory as the active mirror. A local folder must point at the C64Music directory of an HVSC copy.",
                                )
                                .font(theme::regular(11.0))
                                .color(t.text_faint),
                            );
                        });
                            }
                            crate::SettingsTab::DjAnnouncements => {
                        settings_card(ui, &t, "DJ announcements (Kokoro TTS)", |ui| {
                            ui.label(
                                RichText::new(
                                    "Shortly after a track starts, the DJ says its title and \
                                     composer over the music. Tracks shorter than 30 seconds \
                                     are not announced. The SID keeps playing and is only \
                                     turned down while the voice speaks.",
                                )
                                .font(theme::regular(11.5))
                                .color(t.text_faint),
                            );
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new("Download the model files from:")
                                    .font(theme::regular(11.0))
                                    .color(t.text_muted),
                            );
                            let link = ui
                                .add(
                                    egui::Label::new(
                                        RichText::new(KOKORO_MODEL_URL)
                                            .font(theme::regular(11.0))
                                            .color(t.accent_text)
                                            .underline(),
                                    )
                                    .sense(Sense::click()),
                                )
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .on_hover_text("Open in your default browser");
                            if link.clicked() {
                                open_url(KOKORO_MODEL_URL);
                            }
                            ui.label(
                                RichText::new(
                                    "You need config.json, kokoro-v1_0.pth and the voices \
                                     folder. Once you choose the Kokoro-82M model folder on your \
                                     computer where the model will be saved, a Download button \
                                     will appear so you can download the files easily. For more \
                                     information, see the project repositories:",
                                )
                                .font(theme::regular(11.0))
                                .color(t.text_faint),
                            );
                            ui.horizontal(|ui| {
                                let kokoro_link = ui
                                    .add(
                                        egui::Label::new(
                                            RichText::new("Kokoro project")
                                                .font(theme::regular(11.0))
                                                .color(t.accent_text)
                                                .underline(),
                                        )
                                        .sense(Sense::click()),
                                    )
                                    .on_hover_cursor(CursorIcon::PointingHand);
                                if kokoro_link.clicked() {
                                    open_url(KOKORO_PROJECT_URL);
                                }
                                ui.label(RichText::new("·").color(t.text_faint));
                                let sidcraft_link = ui
                                    .add(
                                        egui::Label::new(
                                            RichText::new("SidCraft repository")
                                                .font(theme::regular(11.0))
                                                .color(t.accent_text)
                                                .underline(),
                                        )
                                        .sense(Sense::click()),
                                    )
                                    .on_hover_cursor(CursorIcon::PointingHand);
                                if sidcraft_link.clicked() {
                                    open_url(ABOUT_WEBSITE);
                                }
                            });
                            ui.add_space(10.0);

                            let mut enabled = self.dj.enabled();
                            if ui
                                .checkbox(&mut enabled, "Enable DJ announcements")
                                .changed()
                            {
                                self.set_dj_enabled(enabled);
                            }
                            ui.add_space(10.0);
                            ui.label(
                                RichText::new("Kokoro-82M model folder")
                                    .font(theme::medium(12.5))
                                    .color(t.text),
                            );
                            let model_path =
                                self.dj.model_path().map(|path| path.display().to_string());
                            ui.horizontal(|ui| {
                                match &model_path {
                                    Some(path) => {
                                        ui.label(
                                            RichText::new(path)
                                                .font(theme::regular(11.0))
                                                .color(t.text_faint),
                                        );
                                    }
                                    None => {
                                        ui.label(
                                            RichText::new("Not selected")
                                                .font(theme::regular(11.0))
                                                .color(t.text_faint),
                                        );
                                    }
                                }
                                if secondary_button(ui, &t, "Choose folder…").clicked()
                                    && let Some(path) = rfd::FileDialog::new().pick_folder()
                                {
                                    self.dj.set_model_path(Some(path.clone()));
                                    self.config.dj_model_path =
                                        Some(path.to_string_lossy().into_owned());
                                    self.config.save();
                                }
                                if model_path.is_some()
                                    && secondary_button(ui, &t, "Download")
                                        .on_hover_text(
                                            "Download the Kokoro-82M model files into this folder",
                                        )
                                        .clicked()
                                {
                                    self.download_dj_model();
                                }
                                if model_path.is_some()
                                    && secondary_button(ui, &t, "Clear").clicked()
                                {
                                    self.dj.set_model_path(None);
                                    self.config.dj_model_path = None;
                                    self.config.save();
                                }
                            });
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("Voice")
                                        .font(theme::regular(11.5))
                                        .color(t.text_muted),
                                );
                                let voices = self.dj.voices().to_vec();
                                let mut voice = self.dj.voice().to_string();
                                egui::ComboBox::from_id_salt("settings-dj-voice")
                                    .width(210.0)
                                    .selected_text(&voice)
                                    .show_ui(ui, |ui| {
                                        if voices.is_empty() {
                                            ui.label("No indexed .pt voices found");
                                        }
                                        for name in &voices {
                                            ui.selectable_value(&mut voice, name.clone(), name);
                                        }
                                    });
                                if secondary_button(ui, &t, "Refresh").clicked() {
                                    self.dj.refresh_voices();
                                    voice = self.dj.voice().to_string();
                                    if voice != self.config.dj_voice {
                                        self.config.dj_voice = voice.clone();
                                        self.config.save();
                                    }
                                }
                                if voice != self.dj.voice() {
                                    self.dj.set_voice(voice.clone());
                                    self.config.dj_voice = voice;
                                    self.config.save();
                                }
                                let can_test = self.dj.model_path().is_some();
                                let clicked = ui
                                    .add_enabled_ui(can_test, |ui| secondary_button(ui, &t, "Test"))
                                    .inner
                                    .on_hover_text(if can_test {
                                        "Hear the selected voice say a short test sentence"
                                    } else {
                                        "Choose a Kokoro model folder first"
                                    })
                                    .clicked();
                                if clicked {
                                    self.dj.test_voice();
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("Language")
                                        .font(theme::regular(11.5))
                                        .color(t.text_muted),
                                );
                                let mut language = self.dj.language().to_string();
                                let current_label = crate::engine::dj::LANGUAGES
                                    .iter()
                                    .find(|(code, _)| code.eq_ignore_ascii_case(&language))
                                    .map(|(_, label)| (*label).to_string())
                                    .unwrap_or_else(|| language.clone());
                                egui::ComboBox::from_id_salt("settings-dj-language")
                                    .width(210.0)
                                    .selected_text(&current_label)
                                    .show_ui(ui, |ui| {
                                        for (code, label) in crate::engine::dj::LANGUAGES {
                                            if ui
                                                .selectable_label(
                                                    language.eq_ignore_ascii_case(code),
                                                    *label,
                                                )
                                                .clicked()
                                            {
                                                language = (*code).to_string();
                                            }
                                        }
                                    });
                                if language != self.dj.language() {
                                    self.dj.set_language(language.clone());
                                    self.config.dj_language = language;
                                    self.config.save();
                                }
                            });
                            let mut speed = self.dj.speed();
                            let speed_resp = crate::theme::slider(
                                ui,
                                egui::Slider::new(&mut speed, 0.5..=2.0).text("Speech speed"),
                            );
                            if speed_resp.changed() {
                                self.dj.set_speed(speed);
                                self.config.dj_speed = speed;
                                if !speed_resp.dragged() {
                                    self.config.save();
                                }
                            } else if speed_resp.drag_stopped() {
                                self.config.save();
                            }
                            let mut volume = self.dj.music_volume();
                            let vol_resp = crate::theme::slider(
                                ui,
                                egui::Slider::new(&mut volume, 0.0..=1.0)
                                    .text("Music volume while speaking"),
                            );
                            if vol_resp.changed() {
                                self.dj.set_music_volume(volume);
                                self.config.dj_music_volume = volume;
                                if !vol_resp.dragged() {
                                    self.config.save();
                                }
                            } else if vol_resp.drag_stopped() {
                                self.config.save();
                            }
                            ui.label(
                                RichText::new(
                                    "Voice names are read from the voices folder. Only Kokoro \
                                     voice files with the usual language prefixes are listed.",
                                )
                                .font(theme::regular(11.0))
                                .color(t.text_faint),
                            );
                            if let Some(error) = self.dj.last_error() {
                                ui.label(
                                    RichText::new(error)
                                        .font(theme::regular(11.0))
                                        .color(Color32::from_rgb(0xE0, 0x6C, 0x6C)),
                                );
                            }
                        });
                            }
                            crate::SettingsTab::Updates => {
                        settings_card(ui, &t, "Updates", |ui| {
                            let mut check = self.config.check_updates;
                            if ui
                                .checkbox(&mut check, "Check for new versions at startup")
                                .changed()
                            {
                                self.config.check_updates = check;
                                self.config.save();
                                if check {
                                    self.start_update_check(true);
                                }
                            }
                            ui.label(
                                RichText::new(
                                    "SidCraft asks GitHub for the newest stable release about 30 \
                                     seconds after it opens. Pre-releases are ignored.",
                                )
                                .font(theme::regular(11.5))
                                .color(t.text_faint),
                            );
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                let busy = self.update_busy();
                                let clicked = ui
                                    .add_enabled_ui(!busy, |ui| {
                                        secondary_button(ui, &t, "Check now")
                                    })
                                    .inner
                                    .clicked();
                                if clicked {
                                    self.start_update_check(true);
                                }
                                if let Some(line) = self.update_about_line() {
                                    ui.label(
                                        RichText::new(line)
                                            .font(theme::regular(11.5))
                                            .color(t.text_muted),
                                    );
                                }
                            });
                        });
                            }
                        }
                    });
            });
    }

    fn track_title(&self) -> &str {
        if self.sid_file.name.is_empty() {
            "No tune loaded"
        } else {
            &self.sid_file.name
        }
    }

    fn chip_label(&self) -> &'static str {
        match self.chip_models.first() {
            Some(ChipModel::Mos8580) => "MOS 8580",
            _ => "MOS 6581",
        }
    }

    fn clock_label(&self) -> &'static str {
        if self.sid_file.flags & 0x08 != 0 {
            "NTSC"
        } else {
            "PAL"
        }
    }

    fn sid_count_label(&self) -> &'static str {
        match self.chip_models.len() {
            2 => "2SID",
            3 => "3SID",
            _ => "1SID",
        }
    }
}

// ── reusable widgets ────────────────────────────────────────────────────────

/// Five clickable stars. Returns the new rating when the user clicks one
/// (clicking the current rating clears it). `0` means unrated.
pub(super) fn rating_stars(ui: &mut egui::Ui, t: &Tokens, stars: u8) -> Option<u8> {
    let stars = stars.min(5);
    let mut chosen = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 1.0;
        for value in 1..=5u8 {
            let filled = value <= stars;
            let label = if filled { "★" } else { "☆" };
            let color = if filled { t.accent_text } else { t.text_faint };
            let response = ui
                .add(
                    egui::Label::new(RichText::new(label).font(theme::regular(15.0)).color(color))
                        .sense(Sense::click()),
                )
                .on_hover_cursor(CursorIcon::PointingHand)
                .on_hover_text(if value == stars {
                    "Clear rating"
                } else {
                    "Set rating"
                });
            if response.clicked() {
                chosen = Some(if value == stars { 0 } else { value });
            }
        }
    });
    chosen
}

/// Generates or returns a cached crisp `egui::TextureHandle` for a QR code.
fn qr_texture_for_url(
    ctx: &egui::Context,
    cache: &mut Option<(String, egui::TextureHandle)>,
    url: &str,
    name: &str,
) -> Option<egui::TextureHandle> {
    if let Some((cached_url, tex)) = cache.as_ref() {
        if cached_url == url {
            return Some(tex.clone());
        }
    }
    let code = qrcode::QrCode::new(url.as_bytes()).ok()?;
    let width = code.width();
    let quiet = 2usize;
    let total = width + quiet * 2;
    let mut pixels = vec![Color32::WHITE; total * total];
    for y in 0..width {
        for x in 0..width {
            if code[(x, y)] == qrcode::Color::Dark {
                pixels[(y + quiet) * total + (x + quiet)] = Color32::BLACK;
            }
        }
    }
    let image = egui::ColorImage {
        size: [total, total],
        pixels,
    };
    let tex = ctx.load_texture(name, image, egui::TextureOptions::NEAREST);
    *cache = Some((url.to_string(), tex.clone()));
    Some(tex)
}

const MARKING_6581_PNG: &[u8] = include_bytes!("../../marking/6581.png");
const MARKING_8580_PNG: &[u8] = include_bytes!("../../marking/8580.png");
const PLAYER_BG_C64_JPG: &[u8] = include_bytes!("../../background/bg_c64.jpg");
const PLAYER_BG_6581_JPG: &[u8] = include_bytes!("../../background/bg_6581.jpg");
const PLAYER_BG_8580_JPG: &[u8] = include_bytes!("../../background/bg_8580.jpg");

fn player_bg_bytes(choice: crate::PlayerBgImage) -> (&'static str, &'static [u8]) {
    match choice {
        crate::PlayerBgImage::C64 => ("sidcraft-player-bg-c64", PLAYER_BG_C64_JPG),
        crate::PlayerBgImage::Mos6581 => ("sidcraft-player-bg-6581", PLAYER_BG_6581_JPG),
        crate::PlayerBgImage::Mos8580 => ("sidcraft-player-bg-8580", PLAYER_BG_8580_JPG),
    }
}

fn player_bg_texture(
    ctx: &egui::Context,
    cache: &mut Option<(crate::PlayerBgImage, egui::TextureHandle)>,
    choice: crate::PlayerBgImage,
) -> Option<egui::TextureHandle> {
    if let Some((cached, tex)) = cache.as_ref() {
        if *cached == choice {
            return Some(tex.clone());
        }
    }
    let (id_name, bytes) = player_bg_bytes(choice);
    let img = image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg)
        .ok()?
        .into_rgba8();
    let (w, h) = img.dimensions();
    let color_image = egui::ColorImage::from_rgba_unmultiplied(
        [w as usize, h as usize],
        img.as_raw(),
    );
    let tex = ctx.load_texture(id_name, color_image, egui::TextureOptions::LINEAR);
    *cache = Some((choice, tex.clone()));
    Some(tex)
}

fn chip_marking_texture(ctx: &egui::Context, is_8580: bool) -> Option<egui::TextureHandle> {
    let (id_name, bytes) = if is_8580 {
        ("sidcraft-marking-8580", MARKING_8580_PNG)
    } else {
        ("sidcraft-marking-6581", MARKING_6581_PNG)
    };
    let id = egui::Id::new(id_name);
    if let Some(tex) = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id)) {
        return Some(tex);
    }
    let icon = eframe::icon_data::from_png_bytes(bytes).ok()?;
    let image = egui::ColorImage::from_rgba_unmultiplied(
        [icon.width as usize, icon.height as usize],
        &icon.rgba,
    );
    let tex = ctx.load_texture(id_name, image, egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, tex.clone()));
    Some(tex)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::player::{Player, SamplingMethod};

    #[test]
    fn artwork_tiles_reveal_every_hundred_milliseconds_for_twelve_steps() {
        assert_eq!(artwork_visible_tile_count(Duration::ZERO), 0);
        assert_eq!(artwork_visible_tile_count(Duration::from_millis(99)), 0);
        assert_eq!(artwork_visible_tile_count(Duration::from_millis(100)), 1);
        assert_eq!(artwork_visible_tile_count(Duration::from_millis(1_100)), 11);
        assert_eq!(artwork_visible_tile_count(Duration::from_millis(1_200)), 12);
        assert_eq!(artwork_visible_tile_count(Duration::from_secs(2)), 12);
    }

    #[test]
    fn adsr_copy_populates_level_and_stage_histories() {
        let sid = SidFile {
            magic: "PSID".to_string(),
            version: 2,
            data_offset: 0x76,
            load_address: 0x0800,
            init_address: 0x0800,
            play_address: 0x0800,
            songs: 1,
            start_song: 1,
            speed: 0,
            name: "ADSR test".to_string(),
            author: "SidCraft test".to_string(),
            released: "2026".to_string(),
            flags: 0,
            data: vec![0x60],
            md5: String::new(),
            second_sid_address: None,
            third_sid_address: None,
        };
        let player = Player::new(&sid, 1, 44_100, None, SamplingMethod::Fast).unwrap();
        let mut envelope_curves = Vec::new();
        let mut envelope_states = Vec::new();

        copy_adsr_histories(&player, &mut envelope_curves, &mut envelope_states);

        assert!(!envelope_curves.is_empty(), "ADSR levels were not copied");
        assert_eq!(envelope_curves.len(), envelope_states.len());
        assert!(envelope_curves.iter().all(|history| !history.is_empty()));
        assert!(envelope_states.iter().all(|history| !history.is_empty()));
    }

    #[test]
    fn embedded_chip_markings_decode_as_png() {
        let img_6581 = eframe::icon_data::from_png_bytes(MARKING_6581_PNG).unwrap();
        let img_8580 = eframe::icon_data::from_png_bytes(MARKING_8580_PNG).unwrap();
        assert!(img_6581.width > 0 && img_6581.height > 0);
        assert!(img_8580.width > 0 && img_8580.height > 0);
    }

    #[test]
    fn embedded_player_bg_decodes_as_jpeg() {
        for choice in crate::PlayerBgImage::ALL {
            let (name, bytes) = player_bg_bytes(choice);
            let img = image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg)
                .unwrap_or_else(|e| panic!("{name} should decode as JPEG: {e}"));
            assert!(img.width() > 0 && img.height() > 0);
        }
    }

    #[test]
    fn player_bg_animation_stays_within_uv_bounds() {
        let mut anim = crate::PlayerBgAnimation::default();
        let panel = egui::vec2(800.0, 600.0);
        let tex = egui::vec2(3145.0, 1024.0);
        let start = Instant::now();
        for step in 0..300 {
            let uv = anim.next_uv(panel, tex, start + Duration::from_millis(step * 33));
            assert!(uv.min.x >= 0.0 && uv.min.y >= 0.0);
            assert!(uv.max.x <= 1.0 && uv.max.y <= 1.0);
            assert!(uv.width() > 0.0 && uv.height() > 0.0);
        }
    }
}
