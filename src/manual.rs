// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 Emarti

use eframe::egui::{
    self, Align, CornerRadius, Layout, Margin, RichText, Stroke,
};

use crate::theme::{self, Tokens};

const MANUAL_EN: &str = include_str!("../manual/manual_en.md");

fn heading_slug(text: &str) -> String {
    text.chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_lowercase()
            } else if ch.is_whitespace() || ch == '-' {
                '-'
            } else {
                '\0'
            }
        })
        .filter(|&ch| ch != '\0')
        .collect::<String>()
        .split('-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

fn render_top_button(ui: &mut egui::Ui, t: &Tokens, scroll_to_top: &mut bool) {
    ui.add_space(12.0);
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if ui
            .button(RichText::new("Top").font(theme::medium(11.5)).color(t.accent))
            .clicked()
        {
            *scroll_to_top = true;
        }
    });
    ui.add_space(8.0);
    ui.separator();
    ui.add_space(6.0);
}

fn render_inline_links(
    ui: &mut egui::Ui,
    t: &Tokens,
    text: &str,
    scroll_target: &mut Option<String>,
) {
    let mut rest = text;
    ui.horizontal_wrapped(|ui| {
        while let Some(open) = rest.find('[') {
            let prefix = &rest[..open];
            if !prefix.is_empty() {
                ui.label(
                    RichText::new(prefix)
                        .font(theme::regular(12.5))
                        .color(t.text_muted),
                );
            }
            let after_open = &rest[open + 1..];
            let Some(close) = after_open.find("](") else {
                ui.label(
                    RichText::new(rest)
                        .font(theme::regular(12.5))
                        .color(t.text_muted),
                );
                return;
            };
            let label = &after_open[..close];
            let after_label = &after_open[close + 2..];
            let Some(end) = after_label.find(')') else {
                ui.label(
                    RichText::new(rest)
                        .font(theme::regular(12.5))
                        .color(t.text_muted),
                );
                return;
            };
            let destination = &after_label[..end];
            rest = &after_label[end + 1..];
            let response = ui.link(
                RichText::new(label)
                    .font(theme::medium(12.5))
                    .color(t.accent),
            );
            if response.clicked()
                && let Some(anchor) = destination.strip_prefix('#')
            {
                *scroll_target = Some(anchor.to_string());
            }
        }
        if !rest.is_empty() {
            ui.label(
                RichText::new(rest)
                    .font(theme::regular(12.5))
                    .color(t.text_muted),
            );
        }
    });
}

pub fn manual_view(ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    let mut scroll_target: Option<String> = None;
    let mut scroll_to_top = false;
    let mut section_started = false;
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
                    let top_rect = ui.min_rect();
                    ui.set_max_width(ui.available_width().min(900.0));
                    let mut in_code_block = false;

                    for raw_line in MANUAL_EN.lines() {
                        let line = raw_line.trim_end();

                        if line.starts_with("```") {
                            in_code_block = !in_code_block;
                            if in_code_block {
                                ui.add_space(6.0);
                            }
                            continue;
                        }

                        if in_code_block {
                            egui::Frame::NONE
                                .fill(t.card)
                                .stroke(Stroke::new(1.0_f32, t.border))
                                .corner_radius(CornerRadius::same(6))
                                .inner_margin(Margin::symmetric(12, 8))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(line)
                                            .font(theme::mono(11.5))
                                            .color(t.text),
                                    );
                                });
                            continue;
                        }

                        if line == "---" {
                            ui.add_space(8.0);
                            ui.separator();
                            ui.add_space(8.0);
                        } else if let Some(text) = line.strip_prefix("# ") {
                            ui.label(
                                RichText::new(text)
                                    .font(theme::semibold(24.0))
                                    .color(t.text),
                            );
                            ui.add_space(8.0);
                        } else if let Some(text) = line.strip_prefix("## ") {
                            if text != "Contents" {
                                if section_started {
                                    render_top_button(ui, &t, &mut scroll_to_top);
                                }
                                section_started = true;
                            }
                            ui.add_space(10.0);
                            let response = ui.label(
                                RichText::new(text)
                                    .font(theme::semibold(20.0))
                                    .color(t.text),
                            );
                            if scroll_target.as_deref()
                                == Some(heading_slug(text).as_str())
                            {
                                ui.scroll_to_rect(response.rect, Some(Align::TOP));
                                scroll_target = None;
                            }
                            ui.add_space(5.0);
                            ui.separator();
                            ui.add_space(6.0);
                        } else if let Some(text) = line.strip_prefix("### ") {
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new(text)
                                    .font(theme::semibold(15.5))
                                    .color(t.text),
                            );
                            ui.add_space(4.0);
                        } else if line.contains("](") {
                            render_inline_links(ui, &t, line, &mut scroll_target);
                        } else if line.starts_with("| ") || line.starts_with("|-") {
                            if line.contains("---") {
                                continue;
                            }
                            let cells: Vec<&str> =
                                line.trim_matches('|').split('|').map(str::trim).collect();
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                for (index, cell) in cells.into_iter().enumerate() {
                                    let text = cell.replace("**", "").replace('`', "");
                                    ui.label(
                                        RichText::new(text)
                                            .font(if index == 0 {
                                                theme::semibold(11.5)
                                            } else {
                                                theme::regular(11.5)
                                            })
                                            .color(if index == 0 {
                                                t.text
                                            } else {
                                                t.text_muted
                                            }),
                                    );
                                }
                            });
                            ui.separator();
                        } else if let Some(text) = line.strip_prefix("- ") {
                            let text = text.replace("**", "").replace('`', "");
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("•")
                                        .font(theme::regular(12.5))
                                        .color(t.accent),
                                );
                                ui.label(
                                    RichText::new(text)
                                        .font(theme::regular(12.5))
                                        .color(t.text),
                                );
                            });
                        } else if line
                            .chars()
                            .next()
                            .is_some_and(|ch| ch.is_ascii_digit())
                            && line.contains(". ")
                        {
                            let text = line
                                .split_once(". ")
                                .map(|(_, rest)| rest)
                                .unwrap_or(line)
                                .replace("**", "")
                                .replace('`', "");
                            ui.label(
                                RichText::new(text)
                                    .font(theme::regular(12.5))
                                    .color(t.text),
                            );
                        } else if !line.is_empty() {
                            let text = line.replace("**", "").replace('`', "");
                            ui.label(
                                RichText::new(text)
                                    .font(theme::regular(12.5))
                                    .color(t.text_muted),
                            );
                        }
                    }

                    if section_started {
                        render_top_button(ui, &t, &mut scroll_to_top);
                    }
                    if scroll_to_top {
                        ui.scroll_to_rect(top_rect, Some(Align::TOP));
                        scroll_to_top = false;
                    }
                });
        });
}
