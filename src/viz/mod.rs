// SPDX-License-Identifier: GPL-3.0-only
//
// Real-time C64/SID visualization modules.
//
// The pitch tracker and the 64 KB write heat map were originally developed as
// standalone modules in the sidcraft_viz project. They are wired into SidCraft
// through a bounded, non-blocking channel: the emulation thread only tries to
// send a small event and never waits for the UI.

pub mod heatmap;
pub mod pitch;

use std::sync::mpsc::Receiver;

#[cfg(test)]
pub const PAL_CLOCK: f64 = 985_248.0;
#[cfg(test)]
pub const PAL_CYCLES_PER_FRAME: u64 = 19_656;

/// How much memory traffic the emulation thread should report.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WatchMode {
    /// Capture disabled: no events are produced and no channel work is done.
    #[default]
    Off,
    /// Only SID register writes ($D400-$D41C), enough for the pitch graph.
    Sid,
    /// Every CPU write in the 64 KB address space, for the heat map.
    All,
}

/// Bounded channel size. `try_send` drops events when the UI falls behind,
/// which is acceptable for a real-time visualisation.
pub const CHANNEL_CAPACITY: usize = 131_072;

#[derive(Clone, Copy, Debug)]
pub struct WriteEvent {
    pub cycle: u64,
    pub addr: u16,
    pub value: u8,
}

pub trait MemoryObserver {
    fn on_write(&mut self, ev: WriteEvent);
}

/// UI-side owner of both visualisation data streams.
pub struct VizHub {
    pub pitch: pitch::PitchTracker,
    pub heat: heatmap::HeatMap,
}

impl VizHub {
    pub fn new(clock: f64, cycles_per_frame: u64) -> Self {
        Self {
            pitch: pitch::PitchTracker::new(clock, cycles_per_frame, 50 * 60),
            heat: heatmap::HeatMap::new(cycles_per_frame),
        }
    }

    /// Clears all history and starts sampling again at `cycle`.
    pub fn reset_at(&mut self, cycle: u64) {
        self.pitch.reset_at(cycle);
        self.heat.reset_at(cycle);
    }

    /// Rebuilds both trackers after a PAL/NTSC (or sample-rate) change.
    pub fn reconfigure(&mut self, clock: f64, cycles_per_frame: u64) {
        *self = Self::new(clock, cycles_per_frame);
    }

    /// True when both trackers already run with the given timing.
    pub fn matches(&self, clock: f64, cycles_per_frame: u64) -> bool {
        (self.pitch.clock() - clock).abs() < 0.5
            && self.pitch.cycles_per_frame() == cycles_per_frame.max(1)
    }

    /// Drains the emulation channel. Drops events once the per-frame budget is
    /// exhausted so a pathological tune cannot stall the UI thread; the rest
    /// are handled on the following frame.
    #[allow(dead_code)]
    pub fn drain(&mut self, rx: &Receiver<WriteEvent>) {
        const MAX_EVENTS_PER_FRAME: usize = 120_000;
        let mut processed = 0;
        while let Ok(ev) = rx.try_recv() {
            self.on_write(ev);
            processed += 1;
            if processed >= MAX_EVENTS_PER_FRAME {
                break;
            }
        }
    }

    /// Drains the emulation channel into only the currently visible visualiser.
    pub fn drain_for(&mut self, rx: &Receiver<WriteEvent>, mode: crate::VizMode) {
        const MAX_EVENTS_PER_FRAME: usize = 120_000;
        let mut processed = 0;
        match mode {
            crate::VizMode::PitchGraph => {
                while let Ok(ev) = rx.try_recv() {
                    self.pitch.on_write(ev);
                    processed += 1;
                    if processed >= MAX_EVENTS_PER_FRAME {
                        break;
                    }
                }
            }
            crate::VizMode::MemoryHeatMap => {
                while let Ok(ev) = rx.try_recv() {
                    self.heat.on_write(ev);
                    processed += 1;
                    if processed >= MAX_EVENTS_PER_FRAME {
                        break;
                    }
                }
            }
            _ => {
                while rx.try_recv().is_ok() {}
            }
        }
    }

    /// Advances time-based state (frame sampling and heat decay) even while no
    /// writes are arriving, e.g. when a voice holds a note.
    #[allow(dead_code)]
    pub fn tick(&mut self, cycle: u64) {
        self.pitch.tick(cycle);
        self.heat.tick(cycle);
    }

    /// Advances time-based state only for the currently visible visualiser.
    pub fn tick_for(&mut self, cycle: u64, mode: crate::VizMode) {
        match mode {
            crate::VizMode::PitchGraph => self.pitch.tick(cycle),
            crate::VizMode::MemoryHeatMap => self.heat.tick(cycle),
            _ => {}
        }
    }
}

impl MemoryObserver for VizHub {
    fn on_write(&mut self, ev: WriteEvent) {
        self.pitch.on_write(ev);
        self.heat.on_write(ev);
    }
}
