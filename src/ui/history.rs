// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 Emarti

use eframe::egui::{
    self, Align, CornerRadius, CursorIcon, Layout, Margin, RichText, Sense, Stroke, vec2,
};

use super::rating_stars;
use super::widgets::{icon_button, secondary_button};
use crate::theme::{self, Tokens};
use crate::{SidcraftApp, View};

impl SidcraftApp {
    pub(super) fn history_view(&mut self, ui: &mut egui::Ui) {
        let t = Tokens::get(ui.ctx());
        let mut clear_history = false;
        let mut save_rated = false;
        let mut play_index = None;
        let mut remove_entry: Option<(String, u16)> = None;
        let mut rate_entry: Option<(String, u8)> = None;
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
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("History")
                                    .font(theme::semibold(22.0))
                                    .color(t.text),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if !self.library.history.is_empty()
                                    && secondary_button(ui, &t, "Clear history").clicked()
                                {
                                    clear_history = true;
                                }
                                if secondary_button(ui, &t, "Save rated playlist").clicked() {
                                    save_rated = true;
                                }
                            });
                        });
                        ui.label(
                            RichText::new(
                                "The last 100 tunes you played, newest first. Click a row to play \
                                 it again; rate tunes with the stars.",
                            )
                            .font(theme::regular(12.0))
                            .color(t.text_muted),
                        );
                        ui.add_space(14.0);

                        if self.library.history.is_empty() {
                            ui.label(
                                RichText::new("Nothing has been played yet.")
                                    .font(theme::regular(12.0))
                                    .color(t.text_faint),
                            );
                            return;
                        }

                        for (index, entry) in self.library.history.iter().enumerate() {
                            let stars = self.library.stars(&entry.md5);
                            let plays = self
                                .library
                                .rating(&entry.md5)
                                .map_or(0, |rating| rating.plays);
                            let row = egui::Frame::NONE
                                .fill(t.card)
                                .stroke(Stroke::new(1.0_f32, t.border))
                                .corner_radius(CornerRadius::same(8))
                                .inner_margin(Margin::symmetric(12, 8))
                                .show(ui, |ui| {
                                    let row_width = ui.available_width();
                                    let controls_reserve = 132.0;
                                    let text_width = (row_width - controls_reserve).max(60.0);
                                    ui.set_width(row_width);
                                    ui.horizontal(|ui| {
                                        ui.allocate_ui_with_layout(
                                            vec2(text_width, 0.0),
                                            Layout::top_down(Align::LEFT),
                                            |ui| {
                                                ui.set_max_width(text_width);
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(entry.label())
                                                            .font(theme::semibold(13.0))
                                                            .color(t.text),
                                                    )
                                                    .truncate(),
                                                );
                                                let detail = format!(
                                                    "{}  ·  subsong {}{}",
                                                    entry.path,
                                                    entry.subsong,
                                                    if plays > 1 {
                                                        format!("  ·  played {plays}×")
                                                    } else {
                                                        String::new()
                                                    }
                                                );
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(detail)
                                                            .font(theme::regular(10.5))
                                                            .color(t.text_faint),
                                                    )
                                                    .wrap(),
                                                );
                                            },
                                        );
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            if let Some(stars) = rating_stars(ui, &t, stars) {
                                                rate_entry = Some((entry.md5.clone(), stars));
                                            }
                                            if icon_button(
                                                ui,
                                                &t,
                                                "trash",
                                                26.0,
                                                false,
                                                "Remove from history",
                                            )
                                            .clicked()
                                            {
                                                remove_entry = Some((entry.md5.clone(), entry.subsong));
                                            }
                                        });
                                    });
                                })
                                .response;
                            let row = row.interact(Sense::click());
                            if row.clicked() {
                                play_index = Some(index);
                            }
                            if row.hovered() {
                                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                            }
                            ui.add_space(6.0);
                        }
                    });
            });
        if clear_history {
            self.library.clear_history();
            self.library.save_if_dirty();
        }
        if save_rated {
            self.sync_rated_playlist();
        }
        if let Some((md5, stars)) = rate_entry {
            self.library.set_rating(&md5, stars);
            self.library.save_if_dirty();
        }
        if let Some((md5, subsong)) = remove_entry {
            self.library.remove_history(&md5, subsong);
            self.library.save_if_dirty();
        }
        if let Some(index) = play_index {
            self.play_history_entry(index);
            self.view = View::Player;
        }
    }
}
