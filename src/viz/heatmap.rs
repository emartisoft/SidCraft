// SPDX-License-Identifier: GPL-3.0-only
//
// Memory write heat map, focused on the parts of the C64 map that a SID tune
// actually uses: its own code/data, the SID registers, the zero page and the
// stack. Each region is stretched to the full width of the visualiser as a
// strip, so activity is readable instead of being lost in a 256x256 blur.
//
// The strips are built on the CPU from the per-address intensities and all of
// them share one small texture that is uploaded at most once per frame.

use std::collections::VecDeque;

use eframe::egui::{
    self, Align2, Color32, FontId, Rect, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions,
    pos2,
};

use super::{MemoryObserver, WriteEvent};

/// Number of write events kept for the selected address.
const HISTORY_CAP: usize = 4096;
/// Rolling log of recent writes, used to pre-fill the history of a freshly
/// selected address.
const RECENT_CAP: usize = 8192;
/// Decay applied once per video frame when the user has not changed it.
const DEFAULT_DECAY: u8 = 16;
/// Width of the shared strip texture. One texel aggregates a slice of bytes.
const TEX_WIDTH: usize = 1024;
/// Every region strip lives in its own texture row.
const MAX_ROWS: usize = 4;
/// Vertical gap between region strips.
const ROW_GAP: f32 = 5.0;

/// Decay sweeps larger than this are treated as a seek/stall and collapsed into
/// a single sweep, so a long jump never costs thousands of full 64 KB passes.
const MAX_CATCHUP_FRAMES: u64 = 600;

/// Heat ramp: empty, cold blue, cyan, amber, white-hot.
const RAMP: [[u8; 3]; 5] = [
    [10, 12, 22],
    [36, 78, 190],
    [42, 196, 210],
    [242, 176, 44],
    [255, 255, 232],
];

fn build_lut() -> Vec<Color32> {
    (0..256usize)
        .map(|i| {
            let t = i as f32 / 255.0;
            let scaled = t * (RAMP.len() - 1) as f32;
            let index = (scaled.floor() as usize).min(RAMP.len() - 2);
            let local = scaled - index as f32;
            let a = RAMP[index];
            let b = RAMP[index + 1];
            Color32::from_rgb(
                (a[0] as f32 + (b[0] as f32 - a[0] as f32) * local) as u8,
                (a[1] as f32 + (b[1] as f32 - a[1] as f32) * local) as u8,
                (a[2] as f32 + (b[2] as f32 - a[2] as f32) * local) as u8,
            )
        })
        .collect()
}

/// Per-address write statistics and decaying intensity.
pub struct HeatMap {
    /// 0 = cold, 255 = written this frame.
    pub intensity: Vec<u8>,
    pub last_value: Vec<u8>,
    pub counts: Vec<u32>,
    /// Sparse list of addresses whose `intensity` is currently non-zero.
    /// Makes per-frame decay O(active) instead of scanning all 65,536 bytes.
    active: Vec<u16>,
    /// Membership flags matching `active` to keep insertions O(1) and duplicate-free.
    in_active: Vec<bool>,
    /// Monotonic counter bumped on every write or reset, used to cache region totals.
    write_epoch: u64,
    /// Address picked in the UI, or `None`.
    pub selected: Option<u16>,
    /// Most recent writes to [`Self::selected`].
    pub history: VecDeque<(u64, u8)>,
    /// Rolling window of the newest writes, so selecting an address can show
    /// some history immediately instead of starting from the next write.
    recent: VecDeque<WriteEvent>,
    /// Intensity lost per video frame; higher values fade faster.
    pub decay: u8,
    cycles_per_frame: u64,
    next_tick: u64,
}

impl HeatMap {
    pub fn new(cycles_per_frame: u64) -> Self {
        Self {
            intensity: vec![0; 65536],
            last_value: vec![0; 65536],
            counts: vec![0; 65536],
            active: Vec::with_capacity(512),
            in_active: vec![false; 65536],
            write_epoch: 0,
            selected: None,
            history: VecDeque::new(),
            recent: VecDeque::new(),
            decay: DEFAULT_DECAY,
            cycles_per_frame: cycles_per_frame.max(1),
            next_tick: cycles_per_frame.max(1),
        }
    }

    /// Clears everything and restarts the decay clock at `cycle`.
    pub fn reset_at(&mut self, cycle: u64) {
        for addr in self.active.drain(..) {
            let idx = addr as usize;
            self.intensity[idx] = 0;
            self.in_active[idx] = false;
        }
        self.last_value.fill(0);
        self.counts.fill(0);
        self.write_epoch = self.write_epoch.wrapping_add(1);
        self.history.clear();
        self.recent.clear();
        self.next_tick = cycle.saturating_add(self.cycles_per_frame);
    }

    /// Picks `addr` and starts collecting its write history.
    pub fn select(&mut self, addr: Option<u16>) {
        if self.selected != addr {
            self.selected = addr;
            self.history.clear();
            if let Some(addr) = addr {
                for ev in self.recent.iter().filter(|ev| ev.addr == addr) {
                    self.history.push_back((ev.cycle, ev.value));
                }
                while self.history.len() > HISTORY_CAP {
                    self.history.pop_front();
                }
            }
        }
    }

    fn decay_by(&mut self, amount: u8) {
        if amount == 0 || self.active.is_empty() {
            return;
        }
        let mut i = 0;
        while i < self.active.len() {
            let idx = self.active[i] as usize;
            let next = self.intensity[idx].saturating_sub(amount);
            self.intensity[idx] = next;
            if next == 0 {
                self.in_active[idx] = false;
                self.active.swap_remove(i);
            } else {
                i += 1;
            }
        }
    }

    fn advance_to(&mut self, cycle: u64) {
        if cycle < self.next_tick {
            return;
        }
        let frames = (cycle - self.next_tick) / self.cycles_per_frame + 1;
        if frames > MAX_CATCHUP_FRAMES {
            self.decay_by(self.decay);
            self.next_tick = cycle.saturating_add(self.cycles_per_frame);
            return;
        }
        let total_decay = u16::from(self.decay)
            .saturating_mul(frames.min(255) as u16)
            .min(255) as u8;
        self.decay_by(total_decay);
        self.next_tick = self
            .next_tick
            .saturating_add(frames.saturating_mul(self.cycles_per_frame));
    }

    /// Applies pending decay without a write, e.g. while the tune is silent.
    pub fn tick(&mut self, cycle: u64) {
        self.advance_to(cycle);
    }
}

impl MemoryObserver for HeatMap {
    fn on_write(&mut self, ev: WriteEvent) {
        self.advance_to(ev.cycle);
        let i = ev.addr as usize;
        self.intensity[i] = 255;
        if !self.in_active[i] {
            self.in_active[i] = true;
            self.active.push(ev.addr);
        }
        self.last_value[i] = ev.value;
        self.counts[i] = self.counts[i].saturating_add(1);
        self.write_epoch = self.write_epoch.wrapping_add(1);
        if self.recent.len() == RECENT_CAP {
            self.recent.pop_front();
        }
        self.recent.push_back(ev);
        if self.selected == Some(ev.addr) {
            if self.history.len() == HISTORY_CAP {
                self.history.pop_front();
            }
            self.history.push_back((ev.cycle, ev.value));
        }
    }
}

/// One highlighted slice of the address space.
struct Region {
    start: u16,
    end: u16,
    name: &'static str,
    rgb: [u8; 3],
}

impl Region {
    fn len(&self) -> usize {
        usize::from(self.end - self.start) + 1
    }

    fn color(&self) -> Color32 {
        Color32::from_rgb(self.rgb[0], self.rgb[1], self.rgb[2])
    }
}

/// The four regions the view shows, most important first. The tune region is
/// omitted until a file is loaded.
fn regions(tune: Option<(u16, u16)>) -> Vec<Region> {
    let mut list = Vec::with_capacity(MAX_ROWS);
    if let Some((start, end)) = tune.filter(|(start, end)| end >= start) {
        list.push(Region {
            start,
            end,
            name: "Tune",
            rgb: [180, 220, 255],
        });
    }
    list.push(Region {
        start: 0xD400,
        end: 0xD41C,
        name: "SID",
        rgb: [255, 120, 120],
    });
    list.push(Region {
        start: 0x0000,
        end: 0x00FF,
        name: "Zero page",
        rgb: [110, 190, 255],
    });
    list.push(Region {
        start: 0x0100,
        end: 0x01FF,
        name: "Stack",
        rgb: [130, 255, 150],
    });
    list
}

/// Hottest address in one texel column of `region`.
fn hottest(heat: &HeatMap, region: &Region, column: usize) -> u16 {
    let n = region.len();
    let start = usize::from(region.start);
    let a0 = column * n / TEX_WIDTH;
    let a1 = (((column + 1) * n + TEX_WIDTH - 1) / TEX_WIDTH).max(a0 + 1);
    let mut best = 0usize;
    let mut best_value = 0u8;
    for rel in a0..a1.min(n) {
        let value = heat.intensity[start + rel];
        if value > best_value {
            best_value = value;
            best = rel;
        }
    }
    (start + best) as u16
}

/// Total writes recorded for every byte of `region`.
fn count_writes(heat: &HeatMap, region: &Region) -> u64 {
    (region.start..=region.end)
        .map(|addr| u64::from(heat.counts[addr as usize]))
        .sum()
}

/// Selected address summary and its most recent writes.
fn paint_footer(ui: &egui::Ui, rect: Rect, body: Rect, heat: &HeatMap) {
    let Some(addr) = heat.selected else {
        return;
    };
    let painter = ui.painter();
    let top = body.bottom() + 4.0;
    painter.text(
        pos2(rect.left(), top),
        Align2::LEFT_TOP,
        format!(
            "${addr:04X}   {} writes   last ${:02X}",
            heat.counts[addr as usize], heat.last_value[addr as usize]
        ),
        FontId::monospace(10.0),
        Color32::WHITE,
    );
    let mut log = String::new();
    for (cycle, value) in heat.history.iter().rev().take(3) {
        log.push_str(&format!("cyc {cycle} = ${value:02X}    "));
    }
    if log.is_empty() {
        log.push_str("No writes captured for this address yet.");
    }
    painter.text(
        pos2(rect.left(), top + 13.0),
        Align2::LEFT_TOP,
        log.trim_end(),
        FontId::monospace(9.0),
        Color32::from_white_alpha(165),
    );
}

/// UI state for the heat map: shared strip texture and pixel cache.
pub struct HeatMapView {
    tex: Option<TextureHandle>,
    lut: Vec<Color32>,
    /// CPU-side texture source, recoloured only for texels that changed.
    pixels: Vec<Color32>,
    /// Intensity the corresponding texel was built from, to skip unchanged ones.
    seen: Vec<u8>,
    /// Cached per-region write totals tied to `HeatMap::write_epoch` and tune range.
    cached_writes_epoch: u64,
    cached_tune: Option<(u16, u16)>,
    cached_writes: [u64; MAX_ROWS],
    /// Forces a full recolour after a reset.
    force_repaint: bool,
}

impl Default for HeatMapView {
    fn default() -> Self {
        let lut = build_lut();
        Self {
            tex: None,
            pixels: vec![lut[0]; TEX_WIDTH * MAX_ROWS],
            seen: vec![0; TEX_WIDTH * MAX_ROWS],
            cached_writes_epoch: u64::MAX,
            cached_tune: None,
            cached_writes: [0; MAX_ROWS],
            lut,
            force_repaint: true,
        }
    }
}

impl HeatMapView {
    /// Control row shown above the map in the full player view.
    pub fn controls(&mut self, ui: &mut egui::Ui, heat: &mut HeatMap) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            crate::theme::slider(
                ui,
                egui::Slider::new(&mut heat.decay, 1..=64)
                    .text("Decay / frame")
                    .max_decimals(0),
            );
        });
    }

    /// Rebuilds the strip texture (one aggregated texel per column) and uploads
    /// it at most once, then draws the four regions, hover tooltip and the
    /// selected address's write history.
    pub fn paint(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        heat: &mut HeatMap,
        tune: Option<(u16, u16)>,
        compact: bool,
    ) {
        let regions = regions(tune);
        let full_rebuild = self.force_repaint || self.tex.is_none();
        let mut row_dirty: [Option<(usize, usize)>; MAX_ROWS] = [None; MAX_ROWS];
        for (row, region) in regions.iter().enumerate() {
            let n = region.len();
            let start = usize::from(region.start);
            let mut min_x = TEX_WIDTH;
            let mut max_x = 0usize;
            for x in 0..TEX_WIDTH {
                let a0 = x * n / TEX_WIDTH;
                let a1 = (((x + 1) * n + TEX_WIDTH - 1) / TEX_WIDTH).max(a0 + 1);
                let value = heat.intensity[start + a0..start + a1.min(n)]
                    .iter()
                    .copied()
                    .max()
                    .unwrap_or(0);
                let idx = row * TEX_WIDTH + x;
                if self.force_repaint || self.seen[idx] != value {
                    self.seen[idx] = value;
                    self.pixels[idx] = self.lut[value as usize];
                    if x < min_x {
                        min_x = x;
                    }
                    if x > max_x {
                        max_x = x;
                    }
                }
            }
            if min_x <= max_x {
                row_dirty[row] = Some((min_x, max_x));
            }
        }
        self.force_repaint = false;
        let options = TextureOptions::NEAREST;
        if full_rebuild {
            let image = egui::ColorImage {
                size: [TEX_WIDTH, MAX_ROWS],
                pixels: self.pixels.clone(),
            };
            match &mut self.tex {
                Some(tex) => tex.set(image, options),
                None => {
                    self.tex = Some(ui.ctx().load_texture("sidcraft-heatmap", image, options));
                }
            }
        } else if let Some(tex) = &mut self.tex {
            // Upload only the modified horizontal span of each changed row.
            for (row, span) in row_dirty.iter().enumerate() {
                if let Some((min_x, max_x)) = *span {
                    let width = max_x - min_x + 1;
                    let base = row * TEX_WIDTH + min_x;
                    let patch = egui::ColorImage {
                        size: [width, 1],
                        pixels: self.pixels[base..base + width].to_vec(),
                    };
                    tex.set_partial([min_x, row], patch, options);
                }
            }
        }

        if self.cached_writes_epoch != heat.write_epoch || self.cached_tune != tune {
            self.cached_writes_epoch = heat.write_epoch;
            self.cached_tune = tune;
            for (row, region) in regions.iter().enumerate() {
                self.cached_writes[row] = count_writes(heat, region);
            }
        }

        let footer = if !compact && heat.selected.is_some() {
            34.0_f32
        } else {
            0.0
        };
        let body = Rect::from_min_max(
            rect.min,
            pos2(
                rect.right(),
                (rect.bottom() - footer).max(rect.top() + 20.0),
            ),
        );

        let label_w = if compact {
            0.0
        } else {
            (body.width() * 0.28).clamp(120.0, 210.0)
        };
        let rows = regions.len().max(1) as f32;
        let row_h = ((body.height() - ROW_GAP * (rows - 1.0)) / rows).max(10.0);
        let strip_left = body.left() + label_w;

        let painter = ui.painter();
        for (row, region) in regions.iter().enumerate() {
            let top = body.top() + row as f32 * (row_h + ROW_GAP);
            let strip = Rect::from_min_max(
                pos2(strip_left, top),
                pos2(body.right(), (top + row_h).min(body.bottom())),
            );
            if strip.width() <= 1.0 {
                continue;
            }
            let uv = Rect::from_min_max(
                pos2(0.0, row as f32 / MAX_ROWS as f32),
                pos2(1.0, (row + 1) as f32 / MAX_ROWS as f32),
            );
            if let Some(tex) = &self.tex {
                painter.image(tex.id(), strip, uv, Color32::WHITE);
            }
            painter.rect_stroke(
                strip,
                1.0,
                Stroke::new(1.0_f32, region.color().gamma_multiply(0.35)),
                StrokeKind::Inside,
            );

            if !compact {
                let text_color = Color32::from_white_alpha(215);
                painter.text(
                    pos2(body.left(), top + 1.0),
                    Align2::LEFT_TOP,
                    region.name,
                    FontId::monospace(10.0),
                    region.color(),
                );
                painter.text(
                    pos2(body.left(), top + 14.0),
                    Align2::LEFT_TOP,
                    format!("${:04X}–${:04X}", region.start, region.end),
                    FontId::monospace(8.5),
                    text_color,
                );
                let writes = self.cached_writes[row];
                painter.text(
                    pos2(body.left(), top + 25.0),
                    Align2::LEFT_TOP,
                    format!("{writes} writes"),
                    FontId::monospace(8.0),
                    Color32::from_white_alpha(140),
                );
            }

            if let Some(selected) = heat.selected
                && selected >= region.start
                && selected <= region.end
            {
                let rel = f32::from(selected - region.start);
                let x = strip.left() + (rel + 0.5) / region.len() as f32 * strip.width();
                painter.line_segment(
                    [pos2(x, strip.top()), pos2(x, strip.bottom())],
                    Stroke::new(2.0_f32, Color32::WHITE),
                );
            }
        }

        // Hover selects the hottest byte under the pointer; clicking pins it.
        let resp = ui.interact(body, ui.id().with("sidcraft-heatmap"), Sense::click());
        if let Some(pointer) = resp.hover_pos().filter(|p| body.contains(*p)) {
            let row = ((pointer.y - body.top()) / (row_h + ROW_GAP)).floor() as usize;
            if let Some(region) = regions.get(row) {
                let top = body.top() + row as f32 * (row_h + ROW_GAP);
                let strip_width = body.right() - strip_left;
                if strip_width > 1.0
                    && pointer.x >= strip_left
                    && pointer.y <= top + row_h + ROW_GAP * 0.5
                {
                    let fraction = ((pointer.x - strip_left) / strip_width).clamp(0.0, 1.0 - 1e-4);
                    let column = (fraction * TEX_WIDTH as f32) as usize;
                    let addr = hottest(heat, region, column.min(TEX_WIDTH - 1));
                    resp.clone().on_hover_text(format!(
                        "{}\n${addr:04X}  last ${:02X}  total writes {}",
                        region.name, heat.last_value[addr as usize], heat.counts[addr as usize]
                    ));
                    if resp.clicked() {
                        heat.select(Some(addr));
                    }
                }
            }
        }

        if !compact && heat.selected.is_some() {
            paint_footer(ui, rect, body, heat);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_sets_and_decays() {
        let mut h = HeatMap::new(1000);
        h.on_write(WriteEvent {
            cycle: 0,
            addr: 0xD400,
            value: 7,
        });
        assert_eq!(h.intensity[0xD400], 255);
        // Two frame boundaries pass: 255 - 2 * 32.
        h.on_write(WriteEvent {
            cycle: 2_500,
            addr: 0x0400,
            value: 1,
        });
        assert_eq!(h.intensity[0xD400], 255 - 2 * DEFAULT_DECAY);
        assert_eq!(h.counts[0xD400], 1);
        assert_eq!(h.last_value[0xD400], 7);
    }

    #[test]
    fn decay_is_configurable() {
        let mut h = HeatMap::new(1000);
        h.decay = 10;
        h.on_write(WriteEvent {
            cycle: 0,
            addr: 0x0400,
            value: 1,
        });
        h.tick(1_100);
        assert_eq!(h.intensity[0x0400], 245);
    }

    #[test]
    fn selected_address_keeps_history() {
        let mut h = HeatMap::new(1000);
        h.select(Some(0x0400));
        h.on_write(WriteEvent {
            cycle: 0,
            addr: 0x0400,
            value: 1,
        });
        h.on_write(WriteEvent {
            cycle: 0,
            addr: 0xD400,
            value: 9,
        });
        h.on_write(WriteEvent {
            cycle: 0,
            addr: 0x0400,
            value: 2,
        });
        assert_eq!(h.history.len(), 2);
        assert_eq!(h.history[1], (0, 2));
    }

    #[test]
    fn selecting_prefills_from_recent_log() {
        let mut h = HeatMap::new(1000);
        h.on_write(WriteEvent {
            cycle: 1,
            addr: 0x0400,
            value: 1,
        });
        h.on_write(WriteEvent {
            cycle: 2,
            addr: 0xD400,
            value: 9,
        });
        h.on_write(WriteEvent {
            cycle: 3,
            addr: 0x0400,
            value: 2,
        });
        h.select(Some(0x0400));
        assert_eq!(h.history.len(), 2);
        assert_eq!(h.history[0], (1, 1));
        assert_eq!(h.history[1], (3, 2));
    }

    #[test]
    fn huge_jump_collapses_decay() {
        let mut h = HeatMap::new(1000);
        h.on_write(WriteEvent {
            cycle: 0,
            addr: 0x1000,
            value: 1,
        });
        h.tick(1_000_000);
        assert_eq!(h.intensity[0x1000], 255 - DEFAULT_DECAY);
    }

    #[test]
    fn regions_cover_the_tune_and_the_reserved_areas() {
        let list = regions(Some((0x1000, 0x2FFF)));
        assert_eq!(list.len(), 4);
        assert_eq!((list[0].start, list[0].end), (0x1000, 0x2FFF));
        assert_eq!((list[1].start, list[1].end), (0xD400, 0xD41C));
        assert_eq!((list[2].start, list[2].end), (0x0000, 0x00FF));
        assert_eq!((list[3].start, list[3].end), (0x0100, 0x01FF));
        assert_eq!(regions(None).len(), 3, "no tune row before a file loads");
    }

    #[test]
    fn hottest_finds_the_active_byte_in_a_column() {
        let mut h = HeatMap::new(1000);
        h.on_write(WriteEvent {
            cycle: 0,
            addr: 0x1234,
            value: 1,
        });
        let region = Region {
            start: 0x1000,
            end: 0x1FFF,
            name: "Tune",
            rgb: [255, 255, 255],
        };
        // The write sits in the column that aggregates bytes 0x10C0..0x10C3.
        let column = ((0x1234 - 0x1000) as usize) * TEX_WIDTH / region.len();
        assert_eq!(hottest(&h, &region, column), 0x1234);
    }
}
