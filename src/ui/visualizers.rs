// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 Emarti

use super::*;
impl SidcraftApp {
    pub(super) fn display_chrome(&self, ui: &egui::Ui, t: &Tokens, rect: Rect, compact: bool) -> Rect {
        let painter = ui.painter();
        if compact {
            // The mini player only needs the visualiser itself: the large
            // clock, ticker and status strip of the full display would swamp
            // a small panel, so draw a plain framed drawing area instead.
            painter.rect_filled(
                rect,
                CornerRadius::same(6),
                theme::with_alpha(Color32::from_rgb(0x0F, 0x10, 0x14), t.accent.a()),
            );
            painter.rect_stroke(
                rect,
                CornerRadius::same(6),
                Stroke::new(1.0_f32, Color32::from_white_alpha(22)),
                StrokeKind::Inside,
            );
            return rect.shrink(6.0);
        }
        painter.rect_filled(
            rect,
            CornerRadius::same(10),
            theme::with_alpha(Color32::from_rgb(0x0F, 0x10, 0x14), t.accent.a()),
        );
        painter.rect_stroke(
            rect,
            CornerRadius::same(10),
            Stroke::new(1.0_f32, Color32::from_white_alpha(18)),
            StrokeKind::Inside,
        );

        painter.rect_filled(
            Rect::from_min_max(rect.min, pos2(rect.right(), rect.top() + 40.0)),
            CornerRadius {
                nw: 10,
                ne: 10,
                sw: 0,
                se: 0,
            },
            Color32::from_black_alpha(70),
        );
        painter.text(
            pos2(rect.left() + 14.0, rect.top() + 7.0),
            Align2::LEFT_TOP,
            format_duration(self.current_elapsed()),
            theme::mono(27.0),
            Color32::WHITE,
        );
        painter.text(
            pos2(rect.right() - 14.0, rect.top() + 13.0),
            Align2::RIGHT_TOP,
            format!(
                "{}  ·  {}  ·  {}",
                self.clock_label(),
                self.chip_label(),
                self.sid_count_label()
            ),
            theme::mono(10.0),
            Color32::from_white_alpha(170),
        );

        let ticker = Rect::from_min_max(
            pos2(rect.left() + 12.0, rect.bottom() - 26.0),
            pos2(rect.right() - 12.0, rect.bottom() - 8.0),
        );
        painter.rect_filled(ticker, CornerRadius::same(4), Color32::from_white_alpha(10));
        painter.text(
            pos2(ticker.left() + 8.0, ticker.center().y),
            Align2::LEFT_CENTER,
            format!("{} — {}", self.track_title(), self.sid_file.author),
            theme::mono(9.5),
            Color32::from_white_alpha(190),
        );

        Rect::from_min_max(rect.min + vec2(14.0, 46.0), rect.max - vec2(14.0, 34.0))
    }

    pub(super) fn paint_scope(&mut self, ui: &egui::Ui, t: &Tokens, rect: Rect, compact: bool) {
        let inner = self.display_chrome(ui, t, rect, compact);
        let painter = ui.painter();
        for i in 1..4 {
            let y = inner.top() + inner.height() * i as f32 / 4.0;
            painter.line_segment(
                [pos2(inner.left(), y), pos2(inner.right(), y)],
                Stroke::new(1.0_f32, Color32::from_white_alpha(8)),
            );
        }
        for i in 1..8 {
            let x = inner.left() + inner.width() * i as f32 / 8.0;
            painter.line_segment(
                [pos2(x, inner.top()), pos2(x, inner.bottom())],
                Stroke::new(1.0_f32, Color32::from_white_alpha(6)),
            );
        }

        let voices = self.voice_scopes.voice_count().max(1);
        let row_h = inner.height() / voices as f32;
        let max_points = (inner.width().max(2.0) as usize).min(256);
        for (idx, samples) in self.voice_scopes.samples.iter().enumerate() {
            let color = t.voice(idx);
            let base_y = inner.top() + row_h * (idx as f32 + 0.5);
            painter.line_segment(
                [pos2(inner.left(), base_y), pos2(inner.right(), base_y)],
                Stroke::new(1.0_f32, color.gamma_multiply(0.16)),
            );
            let n = samples.len();
            if n >= 2 {
                let count = n.min(max_points).max(2);
                self.viz_points_scratch.clear();
                self.viz_points_scratch.reserve(count);
                for i in 0..count {
                    let src = i * (n - 1) / (count - 1);
                    let x = inner.left() + (i as f32 / (count - 1) as f32) * inner.width();
                    let y = base_y - (samples[src].clamp(0.0, 1.0) - 0.5) * (row_h * 0.78);
                    self.viz_points_scratch.push(pos2(x, y));
                }
                painter.add(egui::Shape::line(
                    self.viz_points_scratch.clone(),
                    Stroke::new(1.4_f32, color),
                ));
            }
            painter.text(
                pos2(inner.left() + 2.0, base_y),
                Align2::LEFT_CENTER,
                format!("V{}", idx + 1),
                theme::mono(8.0),
                color.gamma_multiply(0.75),
            );
        }
    }

    pub(super) fn paint_display_vu(&self, ui: &egui::Ui, t: &Tokens, rect: Rect, compact: bool) {
        let inner = self.display_chrome(ui, t, rect, compact);
        let painter = ui.painter();
        let bars = Rect::from_min_max(inner.min, pos2(inner.right(), inner.bottom() - 10.0));
        let count = self.vu_meter.voice_count().max(1);
        let gap = 6.0;
        let bar_w = ((bars.width() - gap * (count.saturating_sub(1)) as f32) / count as f32).max(4.0);
        for i in 0..count {
            let level = self.vu_meter.levels.get(i).copied().unwrap_or(0.0);
            let peak = self.vu_meter.peaks.get(i).copied().unwrap_or(0.0);
            let color = t.voice(i);
            let x = bars.left() + i as f32 * (bar_w + gap);
            let track = Rect::from_min_max(pos2(x, bars.top()), pos2(x + bar_w, bars.bottom()));
            painter.rect_filled(track, CornerRadius::same(3), Color32::from_white_alpha(12));
            let h = bars.height() * level.clamp(0.0, 1.0);
            let bar = Rect::from_min_max(pos2(x, bars.bottom() - h), pos2(x + bar_w, bars.bottom()));
            painter.rect_filled(bar, CornerRadius::same(3), color);
            let peak_y = bars.bottom() - bars.height() * peak.clamp(0.0, 1.0);
            painter.line_segment(
                [pos2(x, peak_y), pos2(x + bar_w, peak_y)],
                Stroke::new(1.5_f32, Color32::from_white_alpha(210)),
            );
            painter.text(
                pos2(x + bar_w / 2.0, bars.bottom() + 4.0),
                Align2::CENTER_TOP,
                format!("V{}", i + 1),
                theme::mono(8.5),
                color.gamma_multiply(0.8),
            );
        }
    }

    pub(super) fn paint_spectrum(&self, ui: &egui::Ui, t: &Tokens, rect: Rect, compact: bool) {
        let inner = self.display_chrome(ui, t, rect, compact);
        let painter = ui.painter();

        for step in 1..4 {
            let y = inner.bottom() - inner.height() * step as f32 / 4.0;
            painter.line_segment(
                [pos2(inner.left(), y), pos2(inner.right(), y)],
                Stroke::new(1.0_f32, Color32::from_white_alpha(8)),
            );
            painter.text(
                pos2(inner.left() + 2.0, y),
                Align2::LEFT_BOTTOM,
                format!("{} dB", -16 * step),
                theme::mono(7.5),
                Color32::from_white_alpha(70),
            );
        }

        let nyquist = self.sample_rate as f32 * 0.5;
        let f_max = nyquist.min(16_000.0).max(60.0);
        let f_min = 30.0_f32.min(f_max * 0.5);
        for (freq, label) in [(100.0_f32, "100"), (1_000.0, "1k"), (10_000.0, "10k")] {
            if freq >= f_max {
                continue;
            }
            let frac = (freq / f_min).ln() / (f_max / f_min).ln();
            let x = inner.left() + inner.width() * frac;
            painter.line_segment(
                [pos2(x, inner.top()), pos2(x, inner.bottom())],
                Stroke::new(1.0_f32, Color32::from_white_alpha(7)),
            );
            painter.text(
                pos2(x + 2.0, inner.bottom() - 2.0),
                Align2::LEFT_BOTTOM,
                label,
                theme::mono(7.5),
                Color32::from_white_alpha(80),
            );
        }

        let count = self.spectrum.bands.len();
        if count == 0 {
            return;
        }
        let bar_w = inner.width() / count as f32;
        for (i, &value) in self.spectrum.bands.iter().enumerate() {
            let x = inner.left() + i as f32 * bar_w;
            let h = inner.height() * value.clamp(0.0, 1.0);
            let bar = Rect::from_min_max(
                pos2(x, inner.bottom() - h),
                pos2((x + bar_w - 1.0).max(x + 1.0), inner.bottom()),
            );
            painter.rect_filled(bar, CornerRadius::same(1), spectrum_color(t, value));
            let peak = self.spectrum.peaks[i].clamp(0.0, 1.0);
            let peak_y = inner.bottom() - inner.height() * peak;
            painter.line_segment(
                [pos2(x, peak_y), pos2((x + bar_w - 1.0).max(x + 1.0), peak_y)],
                Stroke::new(1.0_f32, Color32::from_white_alpha(170)),
            );
        }
    }

    pub(super) fn paint_spectrogram(&mut self, ui: &egui::Ui, t: &Tokens, rect: Rect, compact: bool) {
        let inner = self.display_chrome(ui, t, rect, compact);
        let painter = ui.painter();
        let columns = self.spectrogram.columns.len();
        if columns == 0 {
            painter.text(
                inner.center(),
                Align2::CENTER_CENTER,
                "Listening…",
                theme::mono(10.0),
                Color32::from_white_alpha(120),
            );
            return;
        }

        let bands = self.spectrogram.columns.front().map_or(1, Vec::len).max(1);
        let step = (bands / 48).max(1);
        let rows = bands.div_ceil(step);

        if self.spectrogram_dirty || self.spectrogram_texture.is_none() {
            let total = SPECTROGRAM_COLUMNS * rows;
            if self.spectrogram_rows != rows || self.spectrogram_pixels.len() != total {
                self.spectrogram_pixels.resize(total, Color32::TRANSPARENT);
                self.spectrogram_rows = rows;
            } else {
                self.spectrogram_pixels.fill(Color32::TRANSPARENT);
            }
            let x_offset = SPECTROGRAM_COLUMNS.saturating_sub(columns);
            for (c, column) in self.spectrogram.columns.iter().enumerate() {
                let x = x_offset + c;
                if x >= SPECTROGRAM_COLUMNS {
                    break;
                }
                for row in 0..rows {
                    let lo = row * step;
                    let hi = (lo + step).min(column.len());
                    if lo >= hi {
                        break;
                    }
                    let value = column[lo..hi].iter().copied().fold(0.0_f32, f32::max);
                    // Image row 0 is at the top (highest frequency).
                    let y = rows - 1 - row;
                    self.spectrogram_pixels[y * SPECTROGRAM_COLUMNS + x] = heat_color(value);
                }
            }
            let image = egui::ColorImage {
                size: [SPECTROGRAM_COLUMNS, rows],
                pixels: std::mem::take(&mut self.spectrogram_pixels),
            };
            let pixels_back = image.pixels.clone();
            match &mut self.spectrogram_texture {
                Some(tex) => tex.set(image, egui::TextureOptions::LINEAR),
                None => {
                    self.spectrogram_texture = Some(ui.ctx().load_texture(
                        "sidcraft_spectrogram",
                        image,
                        egui::TextureOptions::LINEAR,
                    ));
                }
            }
            self.spectrogram_pixels = pixels_back;
            self.spectrogram_dirty = false;
        }

        if let Some(tex) = &self.spectrogram_texture {
            painter.image(
                tex.id(),
                inner,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        painter.line_segment(
            [
                pos2(inner.right() - 0.5, inner.top()),
                pos2(inner.right() - 0.5, inner.bottom()),
            ],
            Stroke::new(1.0_f32, t.accent.gamma_multiply(0.5)),
        );
    }

    pub(super) fn paint_oscilloscope(&mut self, ui: &egui::Ui, t: &Tokens, rect: Rect, compact: bool) {
        let inner = self.display_chrome(ui, t, rect, compact);
        let painter = ui.painter();

        for step in 1..4 {
            let y = inner.top() + inner.height() * step as f32 / 4.0;
            painter.line_segment(
                [pos2(inner.left(), y), pos2(inner.right(), y)],
                Stroke::new(1.0_f32, Color32::from_white_alpha(8)),
            );
        }
        for step in 1..8 {
            let x = inner.left() + inner.width() * step as f32 / 8.0;
            painter.line_segment(
                [pos2(x, inner.top()), pos2(x, inner.bottom())],
                Stroke::new(1.0_f32, Color32::from_white_alpha(6)),
            );
        }
        painter.line_segment(
            [
                pos2(inner.left(), inner.center().y),
                pos2(inner.right(), inner.center().y),
            ],
            Stroke::new(1.0_f32, Color32::from_white_alpha(20)),
        );

        let samples = &self.audio_samples;
        if samples.len() < 4 {
            painter.text(
                inner.center(),
                Align2::CENTER_CENTER,
                "Waiting for audio…",
                theme::mono(10.0),
                Color32::from_white_alpha(110),
            );
            return;
        }

        // Trigger on the first rising zero crossing so the waveform stands still.
        let mut start = 0usize;
        for i in 1..samples.len() / 2 {
            if samples[i - 1] <= 0.0 && samples[i] > 0.0 {
                start = i;
                break;
            }
        }
        let window = (self.sample_rate as usize / 40)
            .min(samples.len() - start)
            .max(2);
        // Decimate to display pixel width to keep GPU line tessellation minimal.
        let count = window.min(inner.width().max(2.0) as usize).max(2);
        let color = t.accent;
        let center_y = inner.center().y;
        let scale_y = inner.height() * 0.46;
        self.viz_points_scratch.clear();
        self.viz_points_scratch.reserve(count);
        for i in 0..count {
            let src = start + i * (window - 1) / (count - 1);
            let x = inner.left() + (i as f32 / (count - 1) as f32) * inner.width();
            let y = center_y - samples[src].clamp(-1.0, 1.0) * scale_y;
            self.viz_points_scratch.push(pos2(x, y));
        }
        painter.add(egui::Shape::line(
            self.viz_points_scratch.clone(),
            Stroke::new(3.0_f32, color.gamma_multiply(0.22)),
        ));
        painter.add(egui::Shape::line(
            self.viz_points_scratch.clone(),
            Stroke::new(1.3_f32, color),
        ));
    }

    pub(super) fn paint_piano_roll(&self, ui: &egui::Ui, t: &Tokens, rect: Rect, compact: bool) {
        let inner = self.display_chrome(ui, t, rect, compact);
        let painter = ui.painter();
        let history = &self.note_history;
        if history.is_empty() {
            painter.text(
                inner.center(),
                Align2::CENTER_CENTER,
                "No notes yet",
                theme::mono(10.0),
                Color32::from_white_alpha(110),
            );
            return;
        }

        const MIN_NOTE: f32 = 24.0;
        const MAX_NOTE: f32 = 96.0;
        let chips = history.len().div_ceil(3).max(1);
        let lane_h = inner.height() / chips as f32;

        for chip in 0..chips {
            let top = inner.top() + chip as f32 * lane_h;
            let bottom = (top + lane_h).min(inner.bottom());
            if chip > 0 {
                painter.line_segment(
                    [pos2(inner.left(), top), pos2(inner.right(), top)],
                    Stroke::new(1.0_f32, Color32::from_white_alpha(14)),
                );
            }
            let mut note = 24;
            while note <= 96 {
                let y = bottom
                    - (note as f32 - MIN_NOTE) / (MAX_NOTE - MIN_NOTE) * (lane_h - 4.0)
                    - 2.0;
                painter.line_segment(
                    [pos2(inner.left(), y), pos2(inner.right(), y)],
                    Stroke::new(1.0_f32, Color32::from_white_alpha(6)),
                );
                note += 12;
            }
            painter.text(
                pos2(inner.left() + 2.0, top + 1.0),
                Align2::LEFT_TOP,
                format!("SID {}", chip + 1),
                theme::mono(7.5),
                Color32::from_white_alpha(70),
            );
        }

        for (voice, samples) in history.iter().enumerate() {
            let chip = voice / 3;
            let top = inner.top() + chip as f32 * lane_h + 2.0;
            let usable = lane_h - 4.0;
            let color = t.voice(voice);
            let n = samples.len();
            if n == 0 {
                continue;
            }
            let mut i = 0;
            while i < n {
                let sample = samples[i];
                if !sample.gate || sample.note == 0 {
                    i += 1;
                    continue;
                }
                // SID frequency registers can encode notes above the drawn
                // range; clamping keeps the bar inside the black LCD rect.
                let note = sample.note.clamp(MIN_NOTE as u8, MAX_NOTE as u8);
                let mut j = i + 1;
                while j < n && samples[j].gate && samples[j].note == note {
                    j += 1;
                }
                let x0 = inner.left() + inner.width() * i as f32 / n as f32;
                let x1 = (inner.left() + inner.width() * j as f32 / n as f32).max(x0 + 1.5);
                let h = (usable / (MAX_NOTE - MIN_NOTE) * 1.6).max(1.5);
                let y = (top + usable
                    - (note as f32 - MIN_NOTE) / (MAX_NOTE - MIN_NOTE) * usable)
                    .clamp(top + h / 2.0, top + usable - h / 2.0);
                painter.rect_filled(
                    Rect::from_min_max(pos2(x0, y - h / 2.0), pos2(x1, y + h / 2.0)),
                    CornerRadius::same(1),
                    color,
                );
                i = j;
            }
        }
    }

    pub(super) fn paint_filter(&mut self, ui: &egui::Ui, t: &Tokens, rect: Rect, compact: bool) {
        let inner = self.display_chrome(ui, t, rect, compact);
        let painter = ui.painter();
        let infos = &self.filter_infos;
        if infos.is_empty() {
            painter.text(
                inner.center(),
                Align2::CENTER_CENTER,
                "No filter state",
                theme::mono(10.0),
                Color32::from_white_alpha(110),
            );
            return;
        }

        let card_rows = self.voice_infos.len().div_ceil(3).max(1);
        let cards_h =
            (card_rows as f32 * 26.0 + (card_rows.saturating_sub(1)) as f32 * 6.0)
                .min(inner.height() * 0.42);
        let curve = Rect::from_min_max(
            inner.min,
            pos2(inner.right(), inner.bottom() - cards_h - 10.0),
        );

        for step in 0..4 {
            let y = curve.top() + curve.height() * step as f32 / 3.0;
            painter.line_segment(
                [pos2(curve.left(), y), pos2(curve.right(), y)],
                Stroke::new(1.0_f32, Color32::from_white_alpha(8)),
            );
            painter.text(
                pos2(curve.left() + 2.0, y),
                Align2::LEFT_TOP,
                format!("{} dB", 12 - step * 16),
                theme::mono(7.0),
                Color32::from_white_alpha(70),
            );
        }

        let f_min = 20.0_f32;
        let f_max = 20_000.0_f32;
        for (freq, label) in [(100.0_f32, "100"), (1_000.0, "1k"), (10_000.0, "10k")] {
            let frac = (freq / f_min).ln() / (f_max / f_min).ln();
            let x = curve.left() + curve.width() * frac;
            painter.line_segment(
                [pos2(x, curve.top()), pos2(x, curve.bottom())],
                Stroke::new(1.0_f32, Color32::from_white_alpha(7)),
            );
            painter.text(
                pos2(x + 2.0, curve.bottom() - 2.0),
                Align2::LEFT_BOTTOM,
                label,
                theme::mono(7.0),
                Color32::from_white_alpha(80),
            );
        }

        let steps = curve.width().max(2.0).min(256.0) as usize;
        if self.filter_curve_grid_width != steps {
            self.filter_curve_grid = build_filter_curve_grid(steps);
            self.filter_curve_grid_width = steps;
            self.filter_curve_cache.clear();
        }
        if self.filter_curve_cache.len() != infos.len() {
            self.filter_curve_cache.resize(
                infos.len(),
                ((u16::MAX, 0, false, false, false, 0, 0), Vec::new()),
            );
        }
        let curve_key_size = ((curve.left().round() as u32) << 16)
            ^ (curve.top().round() as u32)
            ^ (curve.width().round() as u32).rotate_left(8)
            ^ (curve.height().round() as u32).rotate_left(16);
        for (index, info) in infos.iter().enumerate() {
            let cache_key = (
                info.cutoff,
                info.resonance,
                info.lowpass,
                info.bandpass,
                info.highpass,
                curve_key_size,
                steps,
            );
            let (cached_key, cached_points) = &mut self.filter_curve_cache[index];
            let cutoff = info.cutoff_hz.clamp(f_min, f_max);
            if *cached_key != cache_key || cached_points.len() != steps {
                let q = 0.7 + f32::from(info.resonance) * 0.55;
                cached_points.clear();
                cached_points.reserve(steps);
                for &(frac, freq) in &self.filter_curve_grid {
                    let r = freq / cutoff;
                    let denom = ((1.0 - r * r).powi(2) + (r / q).powi(2))
                        .sqrt()
                        .max(1e-6);
                    let mut magnitude = 0.0;
                    if info.lowpass {
                        magnitude += 1.0 / denom;
                    }
                    if info.bandpass {
                        magnitude += (r / q) / denom;
                    }
                    if info.highpass {
                        magnitude += r * r / denom;
                    }
                    let db = 20.0 * magnitude.max(1e-6).log10();
                    let y = curve.bottom()
                        - ((db + 36.0) / 48.0).clamp(0.0, 1.0) * curve.height();
                    cached_points.push(pos2(curve.left() + frac * curve.width(), y));
                }
                *cached_key = cache_key;
            }
            painter.add(egui::Shape::line(
                cached_points.clone(),
                Stroke::new(1.8_f32, t.voice(index)),
            ));
            let marker = curve.left()
                + (cutoff / f_min).ln() / (f_max / f_min).ln() * curve.width();
            painter.line_segment(
                [pos2(marker, curve.top()), pos2(marker, curve.bottom())],
                Stroke::new(1.0_f32, t.voice(index).gamma_multiply(0.35)),
            );
        }

        let first = &infos[0];
        let mut modes = Vec::new();
        if first.lowpass {
            modes.push("LP");
        }
        if first.bandpass {
            modes.push("BP");
        }
        if first.highpass {
            modes.push("HP");
        }
        let mode_text = if modes.is_empty() {
            "OFF".to_string()
        } else {
            modes.join("+")
        };
        let routed = first
            .routed
            .iter()
            .enumerate()
            .filter_map(|(i, &on)| on.then(|| format!("V{}", i + 1)))
            .collect::<Vec<_>>()
            .join("+");
        let routed = if routed.is_empty() {
            "none".to_string()
        } else {
            routed
        };
        painter.text(
            pos2(curve.left() + 2.0, curve.bottom() - 12.0),
            Align2::LEFT_BOTTOM,
            format!("cutoff {}/2047 · routed {routed}", first.cutoff),
            theme::mono(7.5),
            Color32::from_white_alpha(110),
        );
        painter.text(
            pos2(curve.right() - 2.0, curve.top() + 1.0),
            Align2::RIGHT_TOP,
            format!(
                "{} · Q {:.1} · {:.0} Hz · vol {}",
                mode_text,
                0.7 + f32::from(first.resonance) * 0.55,
                first.cutoff_hz,
                first.volume
            ),
            theme::mono(8.0),
            Color32::from_white_alpha(150),
        );

        let gap = 6.0;
        let card_w = (inner.width() - 2.0 * gap) / 3.0;
        let cards_top = curve.bottom() + 8.0;
        let row_h = cards_h / card_rows as f32;
        for (index, voice) in self.voice_infos.iter().enumerate() {
            let row = index / 3;
            let col = index % 3;
            let x = inner.left() + col as f32 * (card_w + gap);
            let y = cards_top + row as f32 * row_h;
            let card = Rect::from_min_max(pos2(x, y), pos2(x + card_w, y + row_h - 4.0));
            painter.rect_filled(card, CornerRadius::same(4), Color32::from_white_alpha(9));
            let color = t.voice(index);
            painter.rect_filled(
                Rect::from_min_max(card.min, pos2(card.left() + 2.0, card.bottom())),
                CornerRadius::same(2),
                color,
            );
            painter.text(
                pos2(card.left() + 7.0, card.top() + 2.0),
                Align2::LEFT_TOP,
                {
                    let mut flags = String::new();
                    if voice.ring {
                        flags.push('R');
                    }
                    if voice.sync {
                        flags.push('S');
                    }
                    if flags.is_empty() {
                        format!("V{}  {}", index + 1, voice.waveform_name())
                    } else {
                        format!("V{}  {} {flags}", index + 1, voice.waveform_name())
                    }
                },
                theme::mono(8.5),
                color,
            );
            let note = voice.note.map(note_name).unwrap_or_else(|| "-".to_string());
            painter.text(
                pos2(card.left() + 7.0, card.top() + row_h * 0.55),
                Align2::LEFT_TOP,
                format!(
                    "{note} · {:.0} Hz · {:.0}%",
                    voice.freq_hz,
                    voice.pulse_width * 100.0
                ),
                theme::mono(8.0),
                Color32::from_white_alpha(150),
            );
            painter.circle_filled(
                pos2(card.right() - 8.0, card.top() + 7.0),
                2.6,
                if voice.gate {
                    color
                } else {
                    Color32::from_white_alpha(30)
                },
            );
        }
    }

    pub(super) fn paint_adsr(&mut self, ui: &egui::Ui, t: &Tokens, rect: Rect, compact: bool) {
        let inner = self.display_chrome(ui, t, rect, compact);
        let painter = ui.painter();

        if self.envelope_curves.is_empty() {
            painter.text(
                inner.center(),
                Align2::CENTER_CENTER,
                "No envelope data",
                theme::mono(10.0),
                Color32::from_white_alpha(110),
            );
            return;
        }

        let voices = self.envelope_curves.len();
        let row_h = inner.height() / voices as f32;
        let max_px = inner.width().max(2.0) as usize;
        for voice in 0..voices {
            let samples = &self.envelope_curves[voice];
            let base_y = inner.top() + row_h * (voice as f32 + 0.5);
            let color = t.voice(voice);
            painter.line_segment(
                [pos2(inner.left(), base_y), pos2(inner.right(), base_y)],
                Stroke::new(1.0_f32, color.gamma_multiply(0.14)),
            );
            painter.text(
                pos2(inner.left() + 2.0, base_y),
                Align2::LEFT_CENTER,
                format!("V{}", voice + 1),
                theme::mono(8.0),
                color.gamma_multiply(0.75),
            );

            let state_history = self.envelope_states.get(voice);
            let count = samples.len();
            let stride = (count / max_px).max(1);
            let denom = (count.saturating_sub(1)).max(1) as f32;
            let mut i = 0;
            while i < count {
                let stage = state_history
                    .and_then(|history| history.get(i))
                    .copied()
                    .unwrap_or(1);
                let mut j = i + 1;
                while j < count {
                    let next = state_history
                        .and_then(|history| history.get(j))
                        .copied()
                        .unwrap_or(1);
                    if next != stage {
                        break;
                    }
                    j += 1;
                }
                self.viz_points_scratch.clear();
                let mut k = i;
                while k < j {
                    let x = inner.left() + inner.width() * k as f32 / denom;
                    let y = base_y - (samples[k].clamp(0.0, 1.0) - 0.5) * (row_h * 0.78);
                    self.viz_points_scratch.push(pos2(x, y));
                    if k + stride >= j && k + 1 < j {
                        k = j - 1;
                    } else {
                        k += stride;
                    }
                }
                if self.viz_points_scratch.len() >= 2 {
                    painter.add(egui::Shape::line(
                        self.viz_points_scratch.clone(),
                        Stroke::new(1.3_f32, stage_color(stage)),
                    ));
                } else if let Some(point) = self.viz_points_scratch.first() {
                    painter.circle_filled(*point, 1.2, stage_color(stage));
                }
                i = j;
            }
        }

        // Legend last, so the traces cannot paint over it. Each label is
        // measured: "D/S" is wider than "A" and "R", and a fixed step would
        // leave an uneven gap before it.
        let legend_gap = 6.0;
        let mut legend_x = inner.right() - 2.0;
        for (label, color) in [
            ("R", stage_color(2)),
            ("D/S", stage_color(1)),
            ("A", stage_color(0)),
        ] {
            let galley = painter.layout_no_wrap(label.to_owned(), theme::mono(8.5), color);
            let width = galley.size().x;
            painter.galley(pos2(legend_x - width, inner.top() + 1.0), galley, color);
            legend_x -= width + legend_gap;
        }
    }

    pub(super) fn paint_raster_bars(&self, ui: &egui::Ui, t: &Tokens, rect: Rect, compact: bool) {
        let inner = self.display_chrome(ui, t, rect, compact);
        let painter = ui.painter();
        let palette = c64_palette();
        let time = ui.input(|i| i.time) as f32;
        painter.rect_filled(inner, CornerRadius::same(4), Color32::from_rgb(0x10, 0x10, 0x14));
        let bars = if compact { 5 } else { 7 };
        let slot = inner.height() / bars as f32;
        for index in 0..bars {
            let base = inner.top() + slot * (index as f32 + 0.5);
            let wobble = (time * 1.7 + index as f32 * 0.8).sin() * slot * 0.28;
            let thickness = slot * 0.52;
            let color = palette[(index * 2 + 3) % palette.len()];
            painter.rect_filled(
                Rect::from_min_max(
                    pos2(inner.left(), base + wobble - thickness / 2.0),
                    pos2(inner.right(), base + wobble + thickness / 2.0),
                ),
                CornerRadius::same(2),
                color,
            );
        }
        painter.text(
            pos2(inner.right() - 4.0, inner.bottom() - 2.0),
            Align2::RIGHT_BOTTOM,
            "C64 RASTER",
            theme::mono(7.5),
            Color32::from_white_alpha(120),
        );
    }

    pub(super) fn paint_plasma(&mut self, ui: &egui::Ui, t: &Tokens, rect: Rect, compact: bool) {
        let inner = self.display_chrome(ui, t, rect, compact);
        let painter = ui.painter();
        let palette = c64_palette();
        let time = ui.input(|i| i.time) as f32 * 1.6;
        let step = if compact { 8.0 } else { 6.0 };
        let cols = ((inner.width() / step).ceil() as usize).clamp(1, 160);
        let rows = ((inner.height() / step).ceil() as usize).clamp(1, 96);
        let total = cols * rows;
        if self.plasma_pixels.len() != total {
            self.plasma_pixels.resize(total, palette[0]);
        }

        // Precompute separable sine terms per axis instead of 3× sin() per cell.
        let mut sin_x = [0.0_f32; 160];
        let mut sin_y = [0.0_f32; 96];
        let mut phase_x = [0.0_f32; 160];
        for c in 0..cols {
            let fx = c as f32 * step * 0.045;
            sin_x[c] = (fx + time).sin();
            phase_x[c] = fx * 0.7 + time * 0.6;
        }
        for r in 0..rows {
            let fy = r as f32 * step * 0.06;
            sin_y[r] = (fy - time * 1.2).sin();
        }
        let max_idx = (palette.len() - 1) as f32;
        for r in 0..rows {
            let fy_diag = r as f32 * step * 0.06 * 0.7;
            let sy = sin_y[r];
            let row_base = r * cols;
            for c in 0..cols {
                let value = sin_x[c] + sy + (phase_x[c] + fy_diag).sin();
                let index = (((value + 3.0) / 6.0) * max_idx).clamp(0.0, max_idx) as usize;
                self.plasma_pixels[row_base + c] = palette[index];
            }
        }
        let image = egui::ColorImage {
            size: [cols, rows],
            pixels: std::mem::take(&mut self.plasma_pixels),
        };
        let pixels_back = image.pixels.clone();
        match &mut self.plasma_texture {
            Some(tex) => tex.set(image, egui::TextureOptions::NEAREST),
            None => {
                self.plasma_texture = Some(ui.ctx().load_texture(
                    "sidcraft_plasma",
                    image,
                    egui::TextureOptions::NEAREST,
                ));
            }
        }
        self.plasma_pixels = pixels_back;
        if let Some(tex) = &self.plasma_texture {
            painter.image(
                tex.id(),
                inner,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
    }

    pub(super) fn paint_starfield(&self, ui: &egui::Ui, t: &Tokens, rect: Rect, compact: bool) {
        let inner = self.display_chrome(ui, t, rect, compact);
        let painter = ui.painter();
        painter.rect_filled(inner, CornerRadius::same(4), Color32::BLACK);
        let time = ui.input(|i| i.time) as f32;
        let count = if compact { 70 } else { 130 };
        let center = inner.center();
        let half_w = inner.width() * 0.5;
        let half_h = inner.height() * 0.5;
        for index in 0..count {
            let seed = index as u32 * 3 + 1;
            let x0 = hash_unit(seed) * 2.0 - 1.0;
            let y0 = hash_unit(seed + 1) * 2.0 - 1.0;
            let base = hash_unit(seed + 2);
            let z = (base + time * 0.10).fract().max(0.04);
            let sx = center.x + x0 * half_w / z * 0.55;
            let sy = center.y + y0 * half_h / z * 0.55;
            if !inner.contains(pos2(sx, sy)) {
                continue;
            }
            let brightness = (1.0 - z).clamp(0.0, 1.0);
            let radius = 0.6 + brightness * 2.0;
            let color = Color32::from_rgb(
                200 + (brightness * 55.0) as u8,
                220 + (brightness * 35.0) as u8,
                255,
            )
            .gamma_multiply(0.35 + brightness * 0.65);
            painter.circle_filled(pos2(sx, sy), radius, color);
        }
        painter.text(
            pos2(inner.left() + 4.0, inner.top() + 2.0),
            Align2::LEFT_TOP,
            "STARFIELD",
            theme::mono(7.5),
            Color32::from_white_alpha(90),
        );
    }

    pub(super) fn paint_checkerboard(&mut self, ui: &egui::Ui, t: &Tokens, rect: Rect, compact: bool) {
        let inner = self.display_chrome(ui, t, rect, compact);
        let painter = ui.painter();
        let palette = c64_palette();
        let time = ui.input(|i| i.time) as f32;
        let cell = if compact { 18.0 } else { 24.0 };
        let period = cell * 2.0;
        let scroll = (time * 26.0) % period;
        let tex = self.checker_texture.get_or_insert_with(|| {
            let image = egui::ColorImage {
                size: [2, 2],
                pixels: vec![palette[6], palette[14], palette[14], palette[6]],
            };
            ui.ctx().load_texture(
                "sidcraft_checkerboard",
                image,
                egui::TextureOptions::NEAREST_REPEAT,
            )
        });
        let u0 = scroll / period;
        let v0 = scroll / period;
        let uv = Rect::from_min_max(
            pos2(u0, v0),
            pos2(u0 + inner.width() / period, v0 + inner.height() / period),
        );
        painter.image(tex.id(), inner, uv, Color32::WHITE);
        painter.text(
            pos2(inner.center().x, inner.bottom() - 3.0),
            Align2::CENTER_BOTTOM,
            "LOAD \"*\",8,1",
            theme::mono(10.0),
            Color32::from_black_alpha(160),
        );
    }

    pub(super) fn paint_registers(&self, ui: &egui::Ui, t: &Tokens, rect: Rect, compact: bool) {
        let inner = self.display_chrome(ui, t, rect, compact);
        let painter = ui.painter();
        if self.registers.is_empty() {
            painter.text(
                inner.center(),
                Align2::CENTER_CENTER,
                "No SID registers yet",
                theme::mono(10.0),
                Color32::from_white_alpha(110),
            );
            return;
        }

        let chips = if compact {
            1
        } else {
            self.registers.len().min(3)
        };
        let lines_per_chip = 5;
        let total_lines = (chips * lines_per_chip).max(1) as f32;
        let line_h = (inner.height() / total_lines).clamp(10.0, 22.0);
        let font = theme::mono((line_h * 0.62).clamp(7.0, 10.0));
        let mut y = inner.top();

        for chip in 0..chips {
            let registers = &self.registers[chip];
            let previous = self.registers_prev.get(chip);
            let changed = |reg: usize| {
                previous.is_some_and(|prev| prev.get(reg).copied() != Some(registers[reg]))
            };
            painter.text(
                pos2(inner.left(), y),
                Align2::LEFT_TOP,
                format!("SID {}  ${:04X}", chip + 1, 0xD400 + chip as u16 * 0x20),
                font.clone(),
                t.accent_text,
            );
            y += line_h;

            for voice in 0..3 {
                let base = voice * 7;
                let freq = u16::from(registers[base])
                    | (u16::from(registers[base + 1]) << 8);
                let pulse = u16::from(registers[base + 2])
                    | (u16::from(registers[base + 3] & 0x0F) << 8);
                let ctrl = registers[base + 4];
                let ad = registers[base + 5];
                let sr = registers[base + 6];
                let is_changed = (base..base + 7).any(changed);
                let color = if is_changed {
                    t.accent
                } else {
                    Color32::from_white_alpha(170)
                };
                painter.text(
                    pos2(inner.left() + 4.0, y),
                    Align2::LEFT_TOP,
                    format!(
                        "V{}  FREQ {freq:04X}  PW {pulse:03X}  CTL {ctrl:02X}  AD {ad:02X}  SR {sr:02X}",
                        voice + 1
                    ),
                    font.clone(),
                    color,
                );
                y += line_h;
            }

            let cutoff = u16::from(registers[21]) | (u16::from(registers[22] & 0x07) << 8);
            let resonance = registers[23] >> 4;
            let routing = registers[23] & 0x07;
            let mode = (registers[24] >> 4) & 0x0F;
            let volume = registers[24] & 0x0F;
            let filt_changed = (21..25).any(changed);
            painter.text(
                pos2(inner.left() + 4.0, y),
                Align2::LEFT_TOP,
                format!(
                    "FILTER  CUT {cutoff:03X}  RES {resonance}  ROUT {routing:03b}  MODE {mode:X}  VOL {volume}"
                ),
                font.clone(),
                if filt_changed {
                    t.accent
                } else {
                    Color32::from_white_alpha(170)
                },
            );
            y += line_h;
            if chip + 1 < chips {
                painter.line_segment(
                    [pos2(inner.left(), y), pos2(inner.right(), y)],
                    Stroke::new(1.0_f32, Color32::from_white_alpha(20)),
                );
                y += line_h * 0.2;
            }
        }
    }

    /// Per-voice pitch graph fed by SID register writes.
    pub(super) fn paint_pitch_graph(
        &mut self,
        ui: &mut egui::Ui,
        t: &Tokens,
        rect: Rect,
        compact: bool,
    ) {
        let inner = self.display_chrome(ui, t, rect, compact);
        self.pitch_view
            .paint(ui, inner, &self.viz_hub.pitch, compact);
    }

    /// 64 KB memory write heat map.
    pub(super) fn paint_heat_map(
        &mut self,
        ui: &mut egui::Ui,
        t: &Tokens,
        rect: Rect,
        compact: bool,
    ) {
        let inner = self.display_chrome(ui, t, rect, compact);
        self.heat_view.paint(
            ui,
            inner,
            &mut self.viz_hub.heat,
            self.viz_tune_range,
            compact,
        );
    }
}

fn build_filter_curve_grid(steps: usize) -> Vec<(f32, f32)> {
    const F_MIN: f32 = 20.0;
    const F_MAX: f32 = 20_000.0;

    let steps = steps.max(2);
    let denominator = (steps - 1) as f32;
    (0..steps)
        .map(|step| {
            let fraction = step as f32 / denominator;
            let frequency = F_MIN * (F_MAX / F_MIN).powf(fraction);
            (fraction, frequency)
        })
        .collect()
}

/// C64 palette (Pepto approximations), used by the demo-effect visualisers.
fn c64_palette() -> [Color32; 16] {
    [
        Color32::from_rgb(0x00, 0x00, 0x00),
        Color32::from_rgb(0xFF, 0xFF, 0xFF),
        Color32::from_rgb(0x68, 0x37, 0x2B),
        Color32::from_rgb(0x70, 0xA4, 0xB2),
        Color32::from_rgb(0x6F, 0x3D, 0x86),
        Color32::from_rgb(0x58, 0x8D, 0x43),
        Color32::from_rgb(0x35, 0x28, 0x79),
        Color32::from_rgb(0xB8, 0xC7, 0x6F),
        Color32::from_rgb(0x6F, 0x4F, 0x25),
        Color32::from_rgb(0x43, 0x39, 0x00),
        Color32::from_rgb(0x9A, 0x67, 0x59),
        Color32::from_rgb(0x44, 0x44, 0x44),
        Color32::from_rgb(0x6C, 0x6C, 0x6C),
        Color32::from_rgb(0x9A, 0xD2, 0x84),
        Color32::from_rgb(0x6C, 0x5E, 0xB5),
        Color32::from_rgb(0x95, 0x95, 0x95),
    ]
}

/// Deterministic pseudo-random value in `0..1` for the starfield.
fn hash_unit(seed: u32) -> f32 {
    let mut value = seed.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
    value ^= value >> 15;
    value = value.wrapping_mul(2_246_822_519);
    value ^= value >> 13;
    (value & 0x00FF_FFFF) as f32 / 16_777_215.0
}

#[cfg(test)]
mod tests {
    use super::build_filter_curve_grid;

    #[test]
    fn filter_curve_grid_includes_logarithmic_endpoints() {
        let grid = build_filter_curve_grid(2);

        assert_eq!(grid.len(), 2);
        assert_eq!(grid[0], (0.0, 20.0));
        assert_eq!(grid[1], (1.0, 20_000.0));
    }

    #[test]
    fn filter_curve_grid_uses_logarithmic_midpoint() {
        let grid = build_filter_curve_grid(3);
        let expected_midpoint = (20.0_f32 * 20_000.0).sqrt();

        assert_eq!(grid.len(), 3);
        assert!((grid[1].0 - 0.5).abs() < f32::EPSILON);
        assert!((grid[1].1 - expected_midpoint).abs() < 0.01);
    }

    #[test]
    fn filter_curve_grid_keeps_at_least_two_endpoints() {
        let grid = build_filter_curve_grid(1);

        assert_eq!(grid.len(), 2);
        assert_eq!(grid[0].0, 0.0);
        assert_eq!(grid[1].0, 1.0);
    }
}

