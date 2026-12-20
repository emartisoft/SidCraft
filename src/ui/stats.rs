use eframe::egui::{
    self, Align, Color32, CornerRadius, CursorIcon, Layout, Margin, RichText, Sense, Stroke, Vec2,
};

use crate::engine::stats::{ArtistRow, MIN_PLAYS, Stats, TOP_N, TrackRow};
use crate::theme::{self, Tokens};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    TopTracks,
    MostPlayed,
    TopArtists,
}

#[derive(Default)]
pub struct StatsPanel {
    tab: Tab,
}

pub enum StatsAction {
    PlayTune(String),
}

impl StatsPanel {
    pub fn ui(&mut self, ui: &mut egui::Ui, stats: &Stats) -> Option<StatsAction> {
        let mut action = None;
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
                        let t = Tokens::get(ui.ctx());

                        ui.label(
                            RichText::new("Listening statistics")
                                .font(theme::semibold(22.0))
                                .color(t.text),
                        );
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            metric_card(ui, &t, stats.tracked_tunes.to_string(), "Tracked SID tunes");
                            metric_card(ui, &t, stats.total_plays.to_string(), "Total plays");
                            metric_card(ui, &t, stats.eligible_tunes.to_string(), "Eligible tunes");
                        });
                        ui.add_space(12.0);

                        if stats.tracked_tunes == 0 || stats.total_plays == 0 {
                            ui.label(
                                RichText::new(
                                    "No listening data yet. Play SID tunes to start building your personal statistics.",
                                )
                                .color(t.text_muted),
                            );
                        } else if stats.eligible_tunes == 0 {
                            ui.label(
                                RichText::new(format!(
                                    "No rated tunes have reached {MIN_PLAYS} plays yet. Keep listening and rate tunes to build the track rankings."
                                ))
                                .color(t.text_muted),
                            );
                        }

                        ui.add(
                            egui::Label::new(
                                RichText::new(format!(
                                    "Track rankings require at least {MIN_PLAYS} plays and a star rating. Top 20 SID tunes uses a Bayesian weighted rating that pulls low-play counts toward the eligible-tune average (currently {}). Most played sorts those same tunes by play count. Top 20 artists sums all recorded plays per artist.",
                                    stats.average_rating
                                        .map(|rating| format!("{rating:.2} stars"))
                                        .unwrap_or_else(|| "not available".to_owned())
                                ))
                                .font(theme::regular(12.0))
                                .color(t.text_muted),
                            )
                            .wrap(),
                        );
                        ui.add_space(12.0);

                        ui.horizontal(|ui| {
                            ui.selectable_value(&mut self.tab, Tab::TopTracks, "Top 20 SID tunes");
                            ui.selectable_value(&mut self.tab, Tab::MostPlayed, "Most played");
                            ui.selectable_value(&mut self.tab, Tab::TopArtists, "Top 20 artists");
                        });
                        ui.separator();

                        action = match self.tab {
                            Tab::TopTracks => track_table(ui, &t, &stats.top_tracks),
                            Tab::MostPlayed => track_table(ui, &t, &stats.most_played),
                            Tab::TopArtists => {
                                artist_table(ui, &t, &stats.top_artists);
                                None
                            }
                        };
                    });
            });
        action
    }
}

fn metric_card(ui: &mut egui::Ui, t: &Tokens, value: String, label: &str) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(190.0, 104.0), Sense::hover());
    ui.painter().rect(
        rect,
        CornerRadius::same(10),
        t.card,
        Stroke::new(1.0_f32, t.border),
        egui::StrokeKind::Inside,
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.shrink(14.0))
            .layout(Layout::top_down(Align::Center)),
    );
    child.add_space(10.0);
    child.label(
        RichText::new(value)
            .font(theme::semibold(26.0))
            .color(t.text),
    );
    child.label(
        RichText::new(label)
            .font(theme::regular(11.5))
            .color(t.text_muted),
    );
}

fn track_table(ui: &mut egui::Ui, t: &Tokens, rows: &[TrackRow]) -> Option<StatsAction> {
    if rows.is_empty() {
        ui.label(format!(
            "No rated SID tunes have reached {MIN_PLAYS} plays yet."
        ));
        return None;
    }
    if rows.len() < TOP_N {
        ui.label(
            RichText::new(format!(
                "Only {} of {TOP_N} eligible tunes are available. Keep listening and rating tunes to complete this list.",
                rows.len()
            ))
            .color(t.text_muted),
        );
        ui.add_space(6.0);
    }

    let spacing = ui.spacing().item_spacing.x;
    let mut widths = [
        column_width(ui, "#", (1..=rows.len()).map(|index| format!("{index}."))),
        column_width(ui, "Tune", rows.iter().map(|row| row.title.clone())),
        column_width(
            ui,
            "Artist",
            rows.iter().map(|row| {
                if row.artist.is_empty() {
                    "Unknown artist".to_owned()
                } else {
                    row.artist.clone()
                }
            }),
        ),
        column_width(ui, "Plays", rows.iter().map(|row| row.plays.to_string())),
        column_width(ui, "Stars", rows.iter().map(|row| star_shape(row.stars))),
        column_width(
            ui,
            "Score",
            rows.iter().map(|row| format!("{:.2}", row.score)),
        ),
    ];
    let minimums = [
        column_width(ui, "#", std::iter::empty()),
        column_width(ui, "Tune", std::iter::empty()),
        column_width(ui, "Artist", std::iter::empty()),
        column_width(ui, "Plays", std::iter::empty()),
        column_width(ui, "Stars", std::iter::empty()),
        column_width(ui, "Score", std::iter::empty()),
    ];
    fit_column_widths(
        &mut widths,
        &minimums,
        &[1, 2],
        ui.available_width(),
        spacing,
    );
    let mut action = None;

    egui::Grid::new("sidcraft_stats_tracks")
        .num_columns(6)
        .striped(true)
        .spacing(Vec2::new(spacing, ui.spacing().item_spacing.y))
        .show(ui, |ui| {
            table_header(ui, widths[0], "#");
            table_header_left(ui, widths[1], "Tune");
            table_header_left(ui, widths[2], "Artist");
            table_header(ui, widths[3], "Plays");
            table_header(ui, widths[4], "Stars");
            table_header(ui, widths[5], "Score");
            ui.end_row();

            for (index, row) in rows.iter().enumerate() {
                numeric_cell(
                    ui,
                    widths[0],
                    RichText::new(format!("{}.", index + 1))
                        .font(theme::regular(12.5))
                        .weak(),
                );
                let tune = ui
                    .allocate_ui_with_layout(
                        Vec2::new(widths[1], 26.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&row.title)
                                        .font(theme::regular(12.5))
                                        .underline()
                                        .color(if row.source.is_empty() {
                                            t.text_muted
                                        } else {
                                            t.accent_text
                                        }),
                                )
                                .sense(if row.source.is_empty() {
                                    Sense::hover()
                                } else {
                                    Sense::click()
                                })
                                .truncate(),
                            )
                        },
                    )
                    .inner;
                if !row.source.is_empty()
                    && tune
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text("Play this SID tune")
                        .clicked()
                {
                    action = Some(StatsAction::PlayTune(row.source.clone()));
                }

                let artist = if row.artist.is_empty() {
                    "Unknown artist"
                } else {
                    &row.artist
                };
                text_cell(
                    ui,
                    widths[2],
                    RichText::new(artist)
                        .font(theme::regular(12.5))
                        .color(if row.artist.is_empty() {
                            t.text_muted
                        } else {
                            t.text
                        }),
                );

                numeric_cell(
                    ui,
                    widths[3],
                    RichText::new(row.plays.to_string()).font(theme::regular(12.5)),
                );
                ui.add_sized(
                    [widths[4], 26.0],
                    egui::Label::new(
                        RichText::new(star_shape(row.stars))
                            .font(theme::regular(12.5))
                            .color(Color32::from_rgb(230, 170, 45)),
                    )
                    .truncate(),
                );
                numeric_cell(
                    ui,
                    widths[5],
                    RichText::new(format!("{:.2}", row.score)).font(theme::regular(12.5)),
                );
                ui.end_row();
            }
        });
    action
}

fn artist_table(ui: &mut egui::Ui, t: &Tokens, rows: &[ArtistRow]) {
    if rows.is_empty() {
        ui.label("No artist play statistics are available yet.");
        return;
    }
    if rows.len() < TOP_N {
        ui.label(
            RichText::new(format!(
                "Only {} of {TOP_N} artists are available. Keep listening to more artists to complete this list.",
                rows.len()
            ))
            .color(t.text_muted),
        );
        ui.add_space(6.0);
    }

    let spacing = ui.spacing().item_spacing.x;
    let mut widths = [
        column_width(ui, "#", (1..=rows.len()).map(|index| format!("{index}."))),
        column_width(ui, "Artist", rows.iter().map(|row| row.name.clone())),
        column_width(ui, "Tunes", rows.iter().map(|row| row.tracks.to_string())),
        column_width(ui, "Plays", rows.iter().map(|row| row.plays.to_string())),
    ];
    let minimums = [
        column_width(ui, "#", std::iter::empty()),
        column_width(ui, "Artist", std::iter::empty()),
        column_width(ui, "Tunes", std::iter::empty()),
        column_width(ui, "Plays", std::iter::empty()),
    ];
    fit_column_widths(&mut widths, &minimums, &[1], ui.available_width(), spacing);

    egui::Grid::new("sidcraft_stats_artists")
        .num_columns(4)
        .striped(true)
        .spacing(Vec2::new(spacing, ui.spacing().item_spacing.y))
        .show(ui, |ui| {
            table_header(ui, widths[0], "#");
            table_header_left(ui, widths[1], "Artist");
            table_header(ui, widths[2], "Tunes");
            table_header(ui, widths[3], "Plays");
            ui.end_row();

            for (index, row) in rows.iter().enumerate() {
                numeric_cell(
                    ui,
                    widths[0],
                    RichText::new(format!("{}.", index + 1))
                        .font(theme::regular(12.5))
                        .weak(),
                );
                text_cell(
                    ui,
                    widths[1],
                    RichText::new(&row.name)
                        .font(theme::regular(12.5))
                        .color(t.text),
                );
                numeric_cell(
                    ui,
                    widths[2],
                    RichText::new(row.tracks.to_string()).font(theme::regular(12.5)),
                );
                numeric_cell(
                    ui,
                    widths[3],
                    RichText::new(row.plays.to_string()).font(theme::regular(12.5)),
                );
                ui.end_row();
            }
        });
}

fn column_width(ui: &egui::Ui, header: &str, values: impl Iterator<Item = String>) -> f32 {
    let header_width = text_width(ui, header, theme::semibold(11.5));
    values
        .map(|value| text_width(ui, &value, theme::regular(12.5)))
        .fold(header_width, f32::max)
        + 10.0
}

fn text_width(ui: &egui::Ui, text: &str, font: egui::FontId) -> f32 {
    ui.fonts(|fonts| {
        fonts
            .layout_no_wrap(text.to_owned(), font, Color32::WHITE)
            .size()
            .x
    })
}

fn fit_column_widths(
    widths: &mut [f32],
    minimums: &[f32],
    flexible_columns: &[usize],
    available_width: f32,
    spacing: f32,
) {
    let available_cells =
        (available_width - spacing * widths.len().saturating_sub(1) as f32).max(0.0);
    let mut overflow = widths.iter().sum::<f32>() - available_cells;
    if overflow <= 0.0 {
        return;
    }

    let flexible_space = flexible_columns
        .iter()
        .map(|&index| (widths[index] - minimums[index]).max(0.0))
        .sum::<f32>();
    let shrink = overflow.min(flexible_space);
    if flexible_space > 0.0 {
        for &index in flexible_columns {
            let capacity = (widths[index] - minimums[index]).max(0.0);
            widths[index] -= shrink * capacity / flexible_space;
        }
        overflow -= shrink;
    }

    if overflow > 0.0 {
        let remaining_width = widths.iter().sum::<f32>();
        if remaining_width > 0.0 {
            let scale = ((remaining_width - overflow).max(0.0)) / remaining_width;
            for width in widths {
                *width *= scale;
            }
        }
    }
}

fn text_cell(ui: &mut egui::Ui, width: f32, text: RichText) {
    ui.allocate_ui_with_layout(
        Vec2::new(width, 26.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.add(egui::Label::new(text).truncate());
        },
    );
}

fn numeric_cell(ui: &mut egui::Ui, width: f32, text: RichText) {
    ui.allocate_ui_with_layout(
        Vec2::new(width, 26.0),
        Layout::right_to_left(Align::Center),
        |ui| {
            ui.add(egui::Label::new(text).truncate());
        },
    );
}

fn table_header(ui: &mut egui::Ui, width: f32, text: &str) {
    ui.add_sized(
        [width, 26.0],
        egui::Label::new(RichText::new(text).font(theme::semibold(11.5))).truncate(),
    );
}

fn table_header_left(ui: &mut egui::Ui, width: f32, text: &str) {
    text_cell(
        ui,
        width,
        RichText::new(text).font(theme::semibold(11.5)),
    );
}

fn star_shape(stars: u8) -> String {
    let stars = stars.min(5);
    format!(
        "{}{}",
        "★".repeat(usize::from(stars)),
        "☆".repeat(usize::from(5 - stars))
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_text_columns_shrink_to_fit_the_panel() {
        let mut widths = [45.0, 400.0, 300.0, 60.0, 80.0];
        let minimums = [30.0, 50.0, 45.0, 40.0, 40.0];
        fit_column_widths(&mut widths, &minimums, &[1, 2], 600.0, 8.0);

        assert!(widths.iter().sum::<f32>() + 4.0 * 8.0 <= 600.0 + f32::EPSILON);
        assert_eq!(widths[0], 45.0);
        assert_eq!(widths[3], 60.0);
        assert_eq!(widths[4], 80.0);
        assert!(widths[1] < 400.0);
        assert!(widths[2] < 300.0);
    }

    #[test]
    fn columns_keep_their_measured_width_when_they_fit() {
        let mut widths = [36.0, 120.0, 90.0];
        let minimums = [20.0, 30.0, 30.0];
        fit_column_widths(&mut widths, &minimums, &[1], 300.0, 8.0);

        assert_eq!(widths, [36.0, 120.0, 90.0]);
    }
}
