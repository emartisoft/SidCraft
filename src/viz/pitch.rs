// SPDX-License-Identifier: GPL-3.0-only
//
// Per-voice pitch / note graph.
//
// Frequency registers:
//   voice 1  $D400/$D401, control $D404
//   voice 2  $D407/$D408, control $D40B
//   voice 3  $D40E/$D40F, control $D412
//
// The tracker samples the register shadow once per video frame (PAL 50 Hz) and
// keeps the result in a bounded ring buffer. The view converts each sample to a
// MIDI note and a cent deviation and draws one lane per voice.

use std::collections::VecDeque;

use eframe::egui::{self, Align2, Color32, FontId, Rect, Sense, Stroke, pos2};

use super::{MemoryObserver, WriteEvent};

const NOTE_NAMES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];

/// SID frequency register value to Hz: `f = fn * clock / 2^24`.
pub fn freq_reg_to_hz(freq: u16, clock: f64) -> f64 {
    f64::from(freq) * clock / 16_777_216.0
}

pub fn hz_to_midi(hz: f64) -> f64 {
    69.0 + 12.0 * (hz / 440.0).log2()
}

/// MIDI note number to `(name, cent deviation)`. e.g. 60.0 -> ("C4", 0.0).
pub fn midi_to_name(midi: f64) -> (String, f64) {
    let rounded = midi.round();
    let cents = (midi - rounded) * 100.0;
    let n = rounded as i32;
    let name = NOTE_NAMES[n.rem_euclid(12) as usize];
    let octave = n.div_euclid(12) - 1;
    (format!("{name}{octave}"), cents)
}

#[derive(Clone, Copy, Default, Debug)]
pub struct VoiceSample {
    pub freq: u16,
    pub ctrl: u8,
}

impl VoiceSample {
    pub fn gate(&self) -> bool {
        self.ctrl & 0x01 != 0
    }

    /// Noise waveform bit (bit 7) of the control register.
    pub fn noise(&self) -> bool {
        self.ctrl & 0x80 != 0
    }

    /// Frequency is meaningful only when a non-zero oscillator value exists and
    /// the noise waveform is not selected.
    pub fn has_pitch(&self) -> bool {
        self.freq != 0 && !self.noise()
    }
}

pub const MAX_VOICES: usize = 9;

/// SID register writes downsampled to video-frame resolution and kept in a ring
/// buffer for up to three SID chips (9 voices).
pub struct PitchTracker {
    clock: f64,
    cycles_per_frame: u64,
    next_frame_cycle: u64,
    sid_bases: [Option<u16>; 3],
    sid_count: usize,
    regs: [[u8; 32]; 3],
    capacity: usize,
    pub frames: VecDeque<[VoiceSample; MAX_VOICES]>,
}

impl PitchTracker {
    pub fn new(clock: f64, cycles_per_frame: u64, capacity: usize) -> Self {
        Self {
            clock,
            cycles_per_frame: cycles_per_frame.max(1),
            next_frame_cycle: 0,
            sid_bases: [Some(0xD400), None, None],
            sid_count: 1,
            regs: [[0; 32]; 3],
            capacity: capacity.max(2),
            frames: VecDeque::with_capacity(capacity.max(2)),
        }
    }

    /// Configures the base register addresses for 1SID, 2SID, or 3SID playback.
    pub fn set_sid_addresses(&mut self, addrs: &[u16]) {
        self.sid_bases = [
            addrs.first().copied().or(Some(0xD400)),
            addrs.get(1).copied(),
            addrs.get(2).copied(),
        ];
        self.sid_count = addrs.len().clamp(1, 3);
    }

    pub const fn voice_count(&self) -> usize {
        self.sid_count * 3
    }

    pub fn clock(&self) -> f64 {
        self.clock
    }

    pub const fn cycles_per_frame(&self) -> u64 {
        self.cycles_per_frame
    }

    pub fn fps(&self) -> f64 {
        self.clock / self.cycles_per_frame as f64
    }

    /// Clears history and starts frame sampling one video frame after `cycle`.
    pub fn reset_at(&mut self, cycle: u64) {
        self.regs = [[0; 32]; 3];
        self.frames.clear();
        self.next_frame_cycle = cycle.saturating_add(self.cycles_per_frame);
    }

    /// Advances the frame sampler without a register write.
    pub fn tick(&mut self, cycle: u64) {
        self.advance_to(cycle);
    }

    fn snapshot(&self) -> [VoiceSample; MAX_VOICES] {
        std::array::from_fn(|v| {
            let chip = v / 3;
            if chip >= self.sid_count {
                return VoiceSample::default();
            }
            let b = (v % 3) * 7;
            VoiceSample {
                freq: u16::from_le_bytes([self.regs[chip][b], self.regs[chip][b + 1]]),
                ctrl: self.regs[chip][b + 4],
            }
        })
    }

    fn push_frame(&mut self) {
        if self.frames.len() == self.capacity {
            self.frames.pop_front();
        }
        self.frames.push_back(self.snapshot());
    }

    fn advance_to(&mut self, cycle: u64) {
        if cycle < self.next_frame_cycle {
            return;
        }
        let frames = (cycle - self.next_frame_cycle) / self.cycles_per_frame + 1;
        // A seek or a long UI stall would fabricate minutes of flat history.
        // Keep the window bounded and restart from the new position instead.
        const MAX_CATCHUP_FRAMES: u64 = 600;
        if frames > MAX_CATCHUP_FRAMES {
            self.frames.clear();
            self.next_frame_cycle = cycle.saturating_add(self.cycles_per_frame);
            return;
        }
        for _ in 0..frames {
            self.push_frame();
            self.next_frame_cycle = self.next_frame_cycle.saturating_add(self.cycles_per_frame);
        }
    }

    pub fn midi_of(&self, s: &VoiceSample) -> f64 {
        hz_to_midi(freq_reg_to_hz(s.freq, self.clock))
    }
}

impl MemoryObserver for PitchTracker {
    fn on_write(&mut self, ev: WriteEvent) {
        // Record every finished frame before applying the write that ends it.
        self.advance_to(ev.cycle);
        for chip in 0..self.sid_count {
            if let Some(base) = self.sid_bases[chip]
                && ev.addr >= base
                && ev.addr <= base.saturating_add(0x1C)
            {
                self.regs[chip][(ev.addr - base) as usize] = ev.value;
            }
        }
    }
}

pub const VOICE_COLORS: [Color32; MAX_VOICES] = [
    Color32::from_rgb(255, 110, 110), // SID 1 V1
    Color32::from_rgb(110, 200, 255), // SID 1 V2
    Color32::from_rgb(140, 255, 140), // SID 1 V3
    Color32::from_rgb(255, 185, 90),  // SID 2 V4
    Color32::from_rgb(200, 140, 255), // SID 2 V5
    Color32::from_rgb(95, 240, 220),  // SID 2 V6
    Color32::from_rgb(255, 235, 100), // SID 3 V7
    Color32::from_rgb(255, 130, 200), // SID 3 V8
    Color32::from_rgb(180, 255, 110), // SID 3 V9
];

pub struct PitchView {
    pub window_secs: f32,
    pub show: [bool; MAX_VOICES],
}

impl Default for PitchView {
    fn default() -> Self {
        Self {
            window_secs: 1.0,
            show: [true; MAX_VOICES],
        }
    }
}

/// MIDI range covering the shown frames' pitched samples, padded by two
/// semitones and forced to at least a 12-semitone span.
fn visible_range(tracker: &PitchTracker, show: &[bool; MAX_VOICES], start: usize) -> (f64, f64) {
    let voices = tracker.voice_count();
    let mut min_freq = u16::MAX;
    let mut max_freq = 0u16;
    for frame in tracker.frames.iter().skip(start) {
        for (v, sample) in frame[..voices].iter().enumerate() {
            if show[v] && sample.has_pitch() {
                if sample.freq < min_freq {
                    min_freq = sample.freq;
                }
                if sample.freq > max_freq {
                    max_freq = sample.freq;
                }
            }
        }
    }
    if min_freq > max_freq {
        return (60.0, 72.0);
    }
    let mn = hz_to_midi(freq_reg_to_hz(min_freq, tracker.clock()));
    let mx = hz_to_midi(freq_reg_to_hz(max_freq, tracker.clock()));
    let mut lo = (mn.floor() - 2.0).clamp(0.0, 127.0);
    let mut hi = (mx.ceil() + 2.0).clamp(0.0, 127.0);
    if hi - lo < 12.0 {
        let mid = (hi + lo) / 2.0;
        lo = (mid - 6.0).clamp(0.0, 115.0);
        hi = (lo + 12.0).min(127.0);
    }
    (lo, hi)
}

impl PitchView {
    /// Control row shown above the graph in the full player view.
    pub fn controls(&mut self, ui: &mut egui::Ui) {
        self.show = [true; MAX_VOICES];
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            crate::theme::slider(
                ui,
                egui::Slider::new(&mut self.window_secs, 1.0..=10.0)
                    .text("second")
                    .max_decimals(1),
            );
        });
    }

    /// Draws the graph into `rect`. The caller has already painted the display
    /// frame; this only fills the provided inner area.
    pub fn paint(&mut self, ui: &egui::Ui, rect: Rect, tracker: &PitchTracker, compact: bool) {
        let painter = ui.painter();
        painter.rect_filled(rect, 2.0, Color32::from_rgb(14, 14, 22));

        let total = tracker.frames.len();
        if total < 2 {
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                "Waiting for SID register writes…",
                FontId::monospace(10.0),
                Color32::from_white_alpha(120),
            );
            return;
        }

        let wanted = (f64::from(self.window_secs) * tracker.fps()) as usize;
        let n = wanted.clamp(2, total);
        let start = total - n;

        // Visible MIDI range: always follows the pitch data.
        let (lo, mut hi) = visible_range(tracker, &self.show, start);
        if hi <= lo {
            hi = lo + 12.0;
        }
        let span = hi - lo;
        let y_of = |m: f64| rect.bottom() - ((m - lo) / span) as f32 * rect.height();
        let x_of = |i: usize| rect.left() + i as f32 / n as f32 * rect.width();

        // Note labels along the semitone axis. The grid lines are not drawn.
        let label_all = span <= 24.0 && !compact;
        for m in (lo.ceil() as i32)..=(hi.floor() as i32) {
            if label_all || m.rem_euclid(12) == 0 {
                let (name, _) = midi_to_name(f64::from(m));
                let y = y_of(f64::from(m));
                painter.text(
                    pos2(rect.left() + 3.0, y - 1.0),
                    Align2::LEFT_BOTTOM,
                    name,
                    FontId::monospace(if compact { 8.0 } else { 10.0 }),
                    Color32::from_white_alpha(120),
                );
            }
        }

        // Voice lines. Consecutive gated frames with identical frequency are
        // merged into a single horizontal segment to cut GPU draw calls.
        let voices = tracker.voice_count();
        let line_width = if compact { 1.4_f32 } else { 1.8_f32 };
        for v in 0..voices {
            if !self.show[v] {
                continue;
            }
            let base = VOICE_COLORS[v];
            let dim = base.gamma_multiply(0.3);
            let stroke_on = Stroke::new(line_width, base);
            let stroke_off = Stroke::new(1.0_f32, dim);
            let mut prev: Option<(u16, f64)> = None;
            let mut run_start: Option<(u16, f32, f32, f32)> = None; // (freq, x0, x1, y)
            for i in 0..n {
                let sample = tracker.frames[start + i][v];
                let x0 = x_of(i);
                let x1 = x_of(i + 1);

                if !sample.has_pitch() {
                    if let Some((_, rx0, rx1, ry)) = run_start.take() {
                        painter.line_segment([pos2(rx0, ry), pos2(rx1, ry)], stroke_on);
                    }
                    prev = None;
                    continue;
                }

                let m = match prev {
                    Some((pf, pm)) if pf == sample.freq => pm,
                    _ => tracker.midi_of(&sample),
                };
                let y = y_of(m);
                let gate = sample.gate();

                if gate {
                    match &mut run_start {
                        Some((rf, _, rx1, _)) if *rf == sample.freq => {
                            *rx1 = x1;
                        }
                        _ => {
                            if let Some((_, rx0, rx1, ry)) = run_start.take() {
                                painter.line_segment([pos2(rx0, ry), pos2(rx1, ry)], stroke_on);
                            }
                            run_start = Some((sample.freq, x0, x1, y));
                        }
                    }
                } else if let Some((_, rx0, rx1, ry)) = run_start.take() {
                    painter.line_segment([pos2(rx0, ry), pos2(rx1, ry)], stroke_on);
                }

                if let Some((pf, pm)) = prev
                    && pf != sample.freq
                    && (m - pm).abs() < 1.5
                {
                    let connector = if gate { stroke_on } else { stroke_off };
                    painter.line_segment([pos2(x0, y_of(pm)), pos2(x0, y)], connector);
                }
                prev = Some((sample.freq, m));
            }
            if let Some((_, rx0, rx1, ry)) = run_start.take() {
                painter.line_segment([pos2(rx0, ry), pos2(rx1, ry)], stroke_on);
            }
        }

        // Cursor + tooltip.
        let resp = ui.interact(rect, ui.id().with("sidcraft-pitch-graph"), Sense::hover());
        if let Some(p) = resp.hover_pos().filter(|p| rect.contains(*p)) {
            let idx = (((p.x - rect.left()) / rect.width()) * n as f32) as usize;
            let idx = start + idx.min(n - 1);
            painter.line_segment(
                [pos2(p.x, rect.top()), pos2(p.x, rect.bottom())],
                Stroke::new(1.0_f32, Color32::from_white_alpha(45)),
            );

            let mut text = String::new();
            for v in 0..voices {
                let sample = tracker.frames[idx][v];
                if !self.show[v] {
                    continue;
                }
                if sample.noise() {
                    text.push_str(&format!("V{}: noise\n", v + 1));
                } else if sample.has_pitch() {
                    let hz = freq_reg_to_hz(sample.freq, tracker.clock());
                    let (name, cents) = midi_to_name(hz_to_midi(hz));
                    text.push_str(&format!(
                        "V{}: {name} {cents:+.0}¢  {hz:.1} Hz{}\n",
                        v + 1,
                        if sample.gate() { "" } else { "  (gate off)" }
                    ));
                }
            }
            if text.is_empty() {
                text.push_str("No active pitch");
            }
            resp.clone().on_hover_text(text.trim_end().to_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::viz::{PAL_CLOCK, PAL_CYCLES_PER_FRAME};

    #[test]
    fn a4_on_pal() {
        // PAL: 440 Hz needs 0x1D45 (7493).
        let hz = freq_reg_to_hz(0x1D45, PAL_CLOCK);
        assert!((hz - 440.0).abs() < 0.1, "hz = {hz}");
    }

    #[test]
    fn note_names() {
        assert_eq!(midi_to_name(60.0).0, "C4");
        assert_eq!(midi_to_name(69.0).0, "A4");
        assert_eq!(midi_to_name(61.0).0, "C#4");
        let (_, cents) = midi_to_name(69.3);
        assert!((cents - 30.0).abs() < 1e-6);
    }

    #[test]
    fn frames_are_sampled_before_write() {
        let mut t = PitchTracker::new(PAL_CLOCK, PAL_CYCLES_PER_FRAME, 100);
        t.on_write(WriteEvent {
            cycle: 0,
            addr: 0xD400,
            value: 0x45,
        });
        t.on_write(WriteEvent {
            cycle: 0,
            addr: 0xD401,
            value: 0x1D,
        });
        t.on_write(WriteEvent {
            cycle: PAL_CYCLES_PER_FRAME * 3 + 1,
            addr: 0x0400,
            value: 0,
        });
        // Cycle 0 closes the frame that was open when the tracker started; the
        // three later boundaries close the frames after the frequency write.
        assert_eq!(t.frames.len(), 4);
        assert_eq!(t.frames[0][0].freq, 0);
        assert_eq!(t.frames[1][0].freq, 0x1D45);
    }

    #[test]
    fn noise_hides_pitch() {
        let s = VoiceSample {
            freq: 0x2000,
            ctrl: 0x81,
        };
        assert!(!s.has_pitch());
        assert!(s.noise());
    }

    #[test]
    fn ticks_advance_frames_without_writes() {
        let mut t = PitchTracker::new(PAL_CLOCK, PAL_CYCLES_PER_FRAME, 100);
        t.reset_at(0);
        t.tick(PAL_CYCLES_PER_FRAME * 4);
        assert_eq!(t.frames.len(), 4);
    }

    #[test]
    fn huge_jump_restarts_history() {
        let mut t = PitchTracker::new(PAL_CLOCK, PAL_CYCLES_PER_FRAME, 100);
        t.reset_at(0);
        t.tick(PAL_CYCLES_PER_FRAME * 100_000);
        assert!(t.frames.is_empty());
    }

    #[test]
    fn tracks_2sid_and_3sid_voices() {
        let mut t = PitchTracker::new(PAL_CLOCK, PAL_CYCLES_PER_FRAME, 100);
        t.set_sid_addresses(&[0xD400, 0xD420, 0xDE00]);
        assert_eq!(t.voice_count(), 9);
        t.reset_at(0);
        // SID 2 voice 1 ($D420/$D421, ctrl $D424) -> global voice index 3
        t.on_write(WriteEvent {
            cycle: 10,
            addr: 0xD420,
            value: 0x45,
        });
        t.on_write(WriteEvent {
            cycle: 11,
            addr: 0xD421,
            value: 0x1D,
        });
        t.on_write(WriteEvent {
            cycle: 12,
            addr: 0xD424,
            value: 0x11,
        });
        // SID 3 voice 2 ($DE07/$DE08, ctrl $DE0B) -> global voice index 7
        t.on_write(WriteEvent {
            cycle: 13,
            addr: 0xDE07,
            value: 0x80,
        });
        t.on_write(WriteEvent {
            cycle: 14,
            addr: 0xDE08,
            value: 0x20,
        });
        t.on_write(WriteEvent {
            cycle: 15,
            addr: 0xDE0B,
            value: 0x21,
        });
        t.tick(PAL_CYCLES_PER_FRAME * 2);
        let last = t.frames.back().expect("frame recorded");
        assert_eq!(last[3].freq, 0x1D45);
        assert!(last[3].gate());
        assert_eq!(last[7].freq, 0x2080);
        assert!(last[7].has_pitch());
    }
}
