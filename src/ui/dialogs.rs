// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 Emarti

use super::*;
use crate::{SleepTimerAction, SleepTimerMode};
use crate::engine::mystil::{MyStilEntry, timestamp_markers};
impl SidcraftApp {
    pub(super) fn my_stil_editor_window(&mut self, ctx: &egui::Context) {
        let t = Tokens::get(ctx);
        let elapsed = self.current_elapsed().as_secs();
        let mut save = false;
        let mut cancel = false;
        let mut insert_timestamp = false;
        let mut comment_edit_response = None;
        let Some(editor) = self.my_stil_editor.as_mut() else {
            return;
        };
        let is_active = self.current_source.as_deref().is_some_and(|source| {
            crate::engine::mystil::same_track(
                source,
                self.current_song,
                &editor.source,
                editor.subsong,
            )
        });
        egui::Window::new("MySTIL note")
            .collapsible(false)
            .movable(true)
            .resizable(true)
            .default_width(500.0)
            .frame(
                egui::Frame::NONE
                    .fill(t.panel)
                    .stroke(Stroke::new(1.0_f32, t.border))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(16)),
            )
            .show(ctx, |ui| {
                ui.set_width(480.0);
                ui.label(
                    RichText::new(&editor.title)
                        .font(theme::semibold(15.0))
                        .color(t.text),
                );
                ui.label(
                    RichText::new(format!("{} · subsong {}", editor.source, editor.subsong))
                        .font(theme::regular(10.5))
                        .color(t.text_faint),
                );
                ui.add_space(10.0);
                ui.label(
                    RichText::new(
                        "Use [mm:ss] markers in your note; each marker becomes a seek link.",
                    )
                    .font(theme::regular(11.0))
                    .color(t.text_muted),
                );
                ui.add_space(6.0);
                comment_edit_response = Some(
                    egui::TextEdit::multiline(&mut editor.comment)
                        .desired_rows(7)
                        .desired_width(f32::INFINITY)
                        .show(ui)
                        .response,
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(is_active, egui::Button::new("Insert current playback time"))
                        .clicked()
                    {
                        insert_timestamp = true;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Save").clicked() {
                            save = true;
                        }
                        if ui.button("Cancel").clicked() {
                            cancel = true;
                        }
                    });
                });
            });

        let mut timestamp_inserted = false;
        if insert_timestamp && let Some(editor) = self.my_stil_editor.as_mut() {
            let stamp = format!("[{:02}:{:02}]", elapsed / 60, elapsed % 60);
            if !editor.comment.is_empty() && !editor.comment.ends_with([' ', '\n', '\t']) {
                editor.comment.push(' ');
            }
            editor.comment.push_str(&stamp);
            editor.comment.push(' ');
            timestamp_inserted = true;
        }
        if timestamp_inserted
            && let (Some(editor), Some(response)) =
                (self.my_stil_editor.as_ref(), comment_edit_response)
        {
            response.request_focus();
            let mut state =
                egui::TextEdit::load_state(ctx, response.id).unwrap_or_default();
            let cursor = egui::text::CCursorRange::one(egui::text::CCursor::new(
                editor.comment.chars().count(),
            ));
            state.cursor.set_char_range(Some(cursor));
            egui::TextEdit::store_state(ctx, response.id, state);
            ctx.request_repaint();
        }
        if save {
            self.save_mystil_editor();
        } else if cancel {
            self.my_stil_editor = None;
        }
    }

    fn render_mystil_comment(ui: &mut egui::Ui, t: &Tokens, entry: &MyStilEntry) -> Option<u64> {
        let markers = timestamp_markers(&entry.comment);
        let mut clicked = None;
        let mut offset = 0;
        ui.horizontal_wrapped(|ui| {
            for marker in &markers {
                if marker.start > offset {
                    ui.add(
                        egui::Label::new(
                            RichText::new(&entry.comment[offset..marker.start])
                                .font(theme::regular(11.5))
                                .color(t.text_muted),
                        )
                        .wrap(),
                    );
                }
                if ui
                    .link(
                        RichText::new(&entry.comment[marker.start..marker.end])
                            .font(theme::medium(11.5))
                            .color(t.accent),
                    )
                    .clicked()
                {
                    clicked = Some(marker.seconds);
                }
                offset = marker.end;
            }
            if offset < entry.comment.len() {
                ui.add(
                    egui::Label::new(
                        RichText::new(&entry.comment[offset..])
                            .font(theme::regular(11.5))
                            .color(t.text_muted),
                    )
                    .wrap(),
                );
            }
        });
        clicked
    }

    pub(super) fn my_stil_view(&mut self, ui: &mut egui::Ui) {
        let t = Tokens::get(ui.ctx());
        let entries = self.my_stil.entries.clone();
        let current_entry_index = self.current_source.as_deref().and_then(|source| {
            entries.iter().position(|entry| {
                crate::engine::mystil::same_track(
                    &entry.source,
                    entry.subsong,
                    source,
                    self.current_song,
                )
            })
        });
        let mut import_json = false;
        let mut export_format: Option<&str> = None;
        let mut delete_all_notes = false;
        let mut play: Option<(String, u16, u64)> = None;
        let mut edit: Option<(String, u16)> = None;
        let mut delete: Option<(String, u16)> = None;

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
                        ui.label(
                            RichText::new("MySTIL")
                                .font(theme::semibold(20.0))
                                .color(t.text),
                        );
                        ui.label(
                            RichText::new(
                                "Personal SID notes. Click a track to play it; click [mm:ss] to seek.",
                            )
                            .font(theme::regular(11.5))
                            .color(t.text_muted),
                        );
                        ui.add_space(8.0);
                        ui.horizontal_wrapped(|ui| {
                            if ui.button("Import / merge JSON").clicked() {
                                import_json = true;
                            }
                            ui.menu_button("Export", |ui| {
                                if ui.button("Export JSON").clicked() {
                                    export_format = Some("json");
                                    ui.close_menu();
                                }
                                if ui.button("Export TXT").clicked() {
                                    export_format = Some("txt");
                                    ui.close_menu();
                                }
                                if ui.button("Export Markdown").clicked() {
                                    export_format = Some("md");
                                    ui.close_menu();
                                }
                            });
                            if ui
                                .add_enabled(
                                    !entries.is_empty(),
                                    egui::Button::new("Delete all notes"),
                                )
                                .clicked()
                            {
                                delete_all_notes = true;
                            }
                        });
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(format!(
                                "{} {}",
                                entries.len(),
                                if entries.len() == 1 { "note" } else { "notes" }
                            ))
                            .font(theme::regular(10.5))
                            .color(t.text_muted),
                        );
                        let search_width = (ui.available_width() - 4.0).max(0.0);
                        search_box(
                            ui,
                            &t,
                            &mut self.my_stil_search,
                            search_width,
                            "Search tracks and notes…",
                        );
                        let query = self.my_stil_search.trim().to_lowercase();
                        let visible_entries: Vec<_> = entries
                            .iter()
                            .enumerate()
                            .filter(|(_, entry)| {
                                query.is_empty()
                                    || entry.source.to_lowercase().contains(&query)
                                    || entry.comment.to_lowercase().contains(&query)
                                    || entry.subsong.to_string().contains(&query)
                            })
                            .collect();
                        let visible_current_index = current_entry_index.filter(|index| {
                            visible_entries
                                .iter()
                                .any(|(visible_index, _)| visible_index == index)
                        });
                        let scroll_to_current = visible_current_index.is_some_and(|index| {
                            let entry = &entries[index];
                            !self
                                .last_mystil_scroll_target
                                .as_ref()
                                .is_some_and(|(source, subsong)| {
                                    crate::engine::mystil::same_track(
                                        source,
                                        *subsong,
                                        &entry.source,
                                        entry.subsong,
                                    )
                                })
                        });
                        if visible_current_index.is_none() {
                            self.last_mystil_scroll_target = None;
                        }
                        ui.add_space(8.0);
                        ui.separator();

                        if entries.is_empty() {
                            ui.add_space(12.0);
                            ui.label(RichText::new("No MySTIL notes yet.").color(t.text_muted));
                        } else if visible_entries.is_empty() {
                            ui.add_space(12.0);
                            ui.label(
                                RichText::new("No MySTIL notes match your search.")
                                    .color(t.text_muted),
                            );
                        } else {
                            let mut current_row_rect = None;
                            for (index, entry) in visible_entries {
                                let is_current = visible_current_index == Some(index);
                                let row = egui::Frame::group(ui.style())
                                    .fill(if is_current { t.accent_soft } else { t.panel })
                                    .stroke(Stroke::new(
                                        if is_current { 2.0_f32 } else { 1.0_f32 },
                                        if is_current { t.accent } else { t.border },
                                    ))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            let title = entry
                                                .source
                                                .rsplit(['/', '\\'])
                                                .next()
                                                .unwrap_or(&entry.source);
                                            if ui
                                                .button(format!(
                                                    "{} · subsong {}",
                                                    title, entry.subsong
                                                ))
                                                .clicked()
                                            {
                                                play = Some((
                                                    entry.source.clone(),
                                                    entry.subsong,
                                                    0,
                                                ));
                                            }
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    if icon_button(
                                                        ui,
                                                        &t,
                                                        "trash",
                                                        26.0,
                                                        false,
                                                        "Delete MySTIL note",
                                                    )
                                                    .clicked()
                                                    {
                                                        delete = Some((
                                                            entry.source.clone(),
                                                            entry.subsong,
                                                        ));
                                                    }
                                                    if icon_button(
                                                        ui,
                                                        &t,
                                                        "pencil",
                                                        26.0,
                                                        false,
                                                        "Edit MySTIL note",
                                                    )
                                                    .clicked()
                                                    {
                                                        edit = Some((
                                                            entry.source.clone(),
                                                            entry.subsong,
                                                        ));
                                                    }
                                                },
                                            );
                                        });
                                        ui.label(
                                            RichText::new(&entry.source)
                                                .font(theme::regular(9.5))
                                                .color(t.text_faint),
                                        );
                                        ui.label(
                                            RichText::new(format!(
                                                "Created {}",
                                                entry.formatted_created_at()
                                            ))
                                            .font(theme::regular(10.0))
                                            .color(t.text_faint),
                                        );
                                        if let Some(seconds) =
                                            Self::render_mystil_comment(ui, &t, entry)
                                        {
                                            play = Some((
                                                entry.source.clone(),
                                                entry.subsong,
                                                seconds,
                                            ));
                                        }
                                    });
                                if is_current {
                                    current_row_rect = Some(row.response.rect);
                                }
                                ui.add_space(6.0);
                            }
                            if scroll_to_current
                                && let (Some(rect), Some(index)) =
                                    (current_row_rect, visible_current_index)
                            {
                                ui.scroll_to_rect(rect, Some(Align::Center));
                                let entry = &entries[index];
                                self.last_mystil_scroll_target =
                                    Some((entry.source.clone(), entry.subsong));
                            }
                        }
                    });
            });

        if import_json {
            self.import_mystil_json();
        }
        if let Some(format) = export_format {
            self.export_mystil(format);
        }
        if let Some((source, subsong)) = edit {
            self.open_mystil_editor(source, subsong);
        }
        if let Some((source, subsong)) = delete {
            self.pending_mystil_delete = Some((source, subsong));
            self.confirm_action = Some(ConfirmAction::DeleteMyStil);
        }
        if delete_all_notes {
            self.confirm_action = Some(ConfirmAction::DeleteAllMyStil);
        }
        if let Some((source, subsong, seconds)) = play {
            self.play_mystil_track(source, subsong, seconds);
        }
    }

    pub(super) fn sleep_timer_window(&mut self, ctx: &egui::Context) {
        let t = Tokens::get(ctx);
        let mut open = self.show_sleep_timer_dialog;
        let mut start = false;

        egui::Window::new("Sleep timer")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .frame(
                egui::Frame::NONE
                    .fill(t.panel)
                    .stroke(Stroke::new(1.0_f32, t.border))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(20)),
            )
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_width(390.0);
                ui.label(
                    RichText::new("Sleep timer")
                        .font(theme::semibold(16.0))
                        .color(t.text),
                );
                ui.label(
                    RichText::new("The timer stops when the current playlist is left.")
                        .font(theme::regular(11.5))
                        .color(t.text_muted),
                );
                ui.add_space(12.0);

                ui.horizontal(|ui| {
                    ui.radio_value(
                        &mut self.sleep_timer_mode,
                        SleepTimerMode::Duration,
                        "After duration",
                    );
                    ui.radio_value(
                        &mut self.sleep_timer_mode,
                        SleepTimerMode::DateTime,
                        "Until date and time",
                    );
                });
                ui.add_space(8.0);

                match self.sleep_timer_mode {
                    SleepTimerMode::Duration => {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Hours").color(t.text_muted));
                            ui.add(
                                egui::DragValue::new(&mut self.sleep_timer_hours)
                                    .range(0..=999)
                                    .speed(1),
                            );
                            ui.label(RichText::new("Minutes").color(t.text_muted));
                            ui.add(
                                egui::DragValue::new(&mut self.sleep_timer_minutes)
                                    .range(0..=59)
                                    .speed(1),
                            );
                            ui.label(RichText::new("Seconds").color(t.text_muted));
                            ui.add(
                                egui::DragValue::new(&mut self.sleep_timer_seconds)
                                    .range(0..=59)
                                    .speed(1),
                            );
                        });
                    }
                    SleepTimerMode::DateTime => {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Date").color(t.text_muted));
                            ui.add(
                                egui::TextEdit::singleline(&mut self.sleep_timer_date)
                                    .desired_width(130.0)
                                    .hint_text("YYYY-MM-DD"),
                            );
                            ui.label(RichText::new("Time").color(t.text_muted));
                            ui.add(
                                egui::TextEdit::singleline(&mut self.sleep_timer_time)
                                    .desired_width(85.0)
                                    .hint_text("HH:MM"),
                            );
                        });
                    }
                }

                ui.add_space(12.0);
                ui.label(RichText::new("When the timer expires").color(t.text));
                ui.horizontal(|ui| {
                    ui.radio_value(
                        &mut self.sleep_timer_action,
                        SleepTimerAction::StopPlayback,
                        "Stop playback",
                    );
                    ui.radio_value(
                        &mut self.sleep_timer_action,
                        SleepTimerAction::CloseApplication,
                        "Close application",
                    );
                });

                ui.add_space(12.0);
                if let Some(message) = &self.sleep_timer_error {
                    ui.label(
                        RichText::new(message)
                            .font(theme::regular(11.5))
                            .color(t.accent_text),
                    );
                    ui.add_space(8.0);
                }

                ui.horizontal(|ui| {
                    if primary_button(ui, &t, "Start timer").clicked() {
                        start = true;
                    }
                    if secondary_button(ui, &t, "Cancel").clicked() {
                        self.show_sleep_timer_dialog = false;
                    }
                });
            });

        if start {
            match self.start_sleep_timer() {
                Ok(()) => {
                    self.sleep_timer_error = None;
                    self.show_sleep_timer_dialog = false;
                }
                Err(message) => self.sleep_timer_error = Some(message),
            }
        }
        if !open {
            self.show_sleep_timer_dialog = false;
        }
    }

    pub(super) fn new_playlist_window(&mut self, ctx: &egui::Context) {
        let t = Tokens::get(ctx);
        let mut open = self.show_new_playlist;
        let mut submit = false;
        let from_hvsc_results = self.new_playlist_from_hvsc_results;

        egui::Window::new(if from_hvsc_results {
            "Create playlist from search results"
        } else {
            "New playlist"
        })
        .collapsible(false)
        .resizable(false)
        .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .frame(
            egui::Frame::NONE
                .fill(t.panel)
                .stroke(Stroke::new(1.0_f32, t.border))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(20)),
        )
        .open(&mut open)
        .show(ctx, |ui| {
            ui.set_width(320.0);
            ui.label(
                RichText::new(if from_hvsc_results {
                    "Save all search results as a playlist"
                } else {
                    "Create a playlist"
                })
                .font(theme::semibold(16.0))
                .color(t.text),
            );
            ui.label(
                RichText::new(if from_hvsc_results {
                    "Every result is saved in your playlist library and becomes active."
                } else {
                    "The new list is saved in your playlist library and becomes active."
                })
                .font(theme::regular(11.5))
                .color(t.text_muted),
            );
            ui.add_space(10.0);

            let resp = ui.add(
                egui::TextEdit::singleline(&mut self.new_playlist_name)
                    .hint_text("Playlist name")
                    .desired_width(f32::INFINITY)
                    .font(theme::regular(13.0)),
            );
            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                submit = true;
            }

            if let Some(err) = &self.new_playlist_error {
                ui.add_space(6.0);
                ui.label(
                    RichText::new(err)
                        .font(theme::regular(11.5))
                        .color(t.accent_text),
                );
            }

            ui.add_space(12.0);
            ui.horizontal(|ui| {
                let can_create = !self.new_playlist_name.trim().is_empty();
                if primary_button(
                    ui,
                    &t,
                    if from_hvsc_results {
                        "Create playlist"
                    } else {
                        "Create"
                    },
                )
                .clicked()
                    && can_create
                {
                    submit = true;
                }
                if secondary_button(ui, &t, "Cancel").clicked() {
                    self.show_new_playlist = false;
                    self.new_playlist_from_hvsc_results = false;
                }
            });
        });

        if submit {
            let name = self.new_playlist_name.clone();
            let created = if from_hvsc_results {
                self.create_hvsc_results_playlist(&name)
            } else {
                self.create_playlist(&name)
            };
            if created {
                self.show_new_playlist = false;
                self.new_playlist_name.clear();
                self.new_playlist_error = None;
                self.new_playlist_from_hvsc_results = false;
            }
        }
        if !open {
            self.show_new_playlist = false;
            self.new_playlist_from_hvsc_results = false;
        }
    }

    pub(super) fn add_current_playlist_window(&mut self, ctx: &egui::Context) {
        let t = Tokens::get(ctx);
        let mut open = self.show_add_current_playlist_dialog;
        let mut selected_playlist = self.add_current_playlist_selected.clone();
        let mut add_to_selected = false;
        let mut create_and_add = false;
        let mut cancel = false;

        egui::Window::new("Add current tune to playlist")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .frame(
                egui::Frame::NONE
                    .fill(t.panel)
                    .stroke(Stroke::new(1.0_f32, t.border))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(20)),
            )
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_width(380.0);
                ui.label(
                    RichText::new(format!(
                        "“{}” is already in the current playlist.",
                        self.sid_file.name
                    ))
                    .font(theme::regular(12.0))
                    .color(t.text_muted),
                );
                ui.add_space(10.0);
                ui.label(
                    RichText::new("Add it to another existing playlist")
                        .font(theme::medium(12.0))
                        .color(t.text),
                );
                egui::ComboBox::from_id_salt("add_current_playlist_target")
                    .selected_text(
                        selected_playlist
                            .as_ref()
                            .map(|path| playlist_display_name(path))
                            .unwrap_or_else(|| "Select a playlist".to_string()),
                    )
                    .width(360.0)
                    .show_ui(ui, |ui| {
                        for path in &self.playlist_files {
                            if ui
                                .selectable_label(
                                    selected_playlist.as_ref() == Some(path),
                                    playlist_display_name(path),
                                )
                                .clicked()
                            {
                                selected_playlist = Some(path.clone());
                                self.add_current_playlist_error = None;
                            }
                        }
                    });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let response = ui.add_enabled_ui(selected_playlist.is_some(), |ui| {
                        primary_button(ui, &t, "Add to selected")
                    });
                    if response.inner.clicked() {
                        add_to_selected = true;
                    }
                });

                ui.separator();
                ui.label(
                    RichText::new("Or create a new playlist")
                        .font(theme::medium(12.0))
                        .color(t.text),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut self.add_current_playlist_name)
                        .hint_text("New playlist name")
                        .desired_width(f32::INFINITY)
                        .font(theme::regular(13.0)),
                );
                if let Some(error) = &self.add_current_playlist_error {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(error)
                            .font(theme::regular(11.5))
                            .color(t.accent_text),
                    );
                }

                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    let can_create = !self.add_current_playlist_name.trim().is_empty();
                    let response = ui.add_enabled_ui(can_create, |ui| {
                        primary_button(ui, &t, "Create and add")
                    });
                    if response.inner.clicked() {
                        create_and_add = true;
                    }
                    if secondary_button(ui, &t, "Cancel").clicked() {
                        cancel = true;
                    }
                });
            });

        self.add_current_playlist_selected = selected_playlist.clone();
        if add_to_selected
            && let Some(path) = selected_playlist
            && self.add_current_to_playlist_target(&path)
        {
            self.show_add_current_playlist_dialog = false;
        }
        if create_and_add {
            let name = self.add_current_playlist_name.clone();
            if self.create_playlist_with_current(&name) {
                self.show_add_current_playlist_dialog = false;
                self.add_current_playlist_name.clear();
                self.add_current_playlist_error = None;
            }
        }
        if cancel || !open {
            self.show_add_current_playlist_dialog = false;
            self.add_current_playlist_error = None;
        }
    }

    pub(super) fn hvsc_mirror_window(&mut self, ctx: &egui::Context) {
        let t = Tokens::get(ctx);
        let mut open = self.show_hvsc_mirror_editor;
        let mut submit = false;
        let editing = self.hvsc_mirror_editor.id.is_some();
        let title = if editing {
            "Edit HVSC mirror"
        } else {
            "Add HVSC mirror"
        };
        let error = self.hvsc_mirror_editor_error.clone();

        egui::Window::new(title)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .frame(
                egui::Frame::NONE
                    .fill(t.panel)
                    .stroke(Stroke::new(1.0_f32, t.border))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(20)),
            )
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_width(420.0);
                ui.label(
                    RichText::new(title)
                        .font(theme::semibold(16.0))
                        .color(t.text),
                );
                ui.label(
                    RichText::new(
                        "Use an HVSC directory URL, a ?dir= mirror URL, or a local C64Music folder.",
                    )
                    .font(theme::regular(11.5))
                    .color(t.text_muted),
                );
                ui.add_space(10.0);

                ui.label(
                    RichText::new("Name")
                        .font(theme::medium(12.0))
                        .color(t.text),
                );
                let name_resp = ui.add(
                    egui::TextEdit::singleline(&mut self.hvsc_mirror_editor.name)
                        .hint_text("e.g. Local HVSC")
                        .desired_width(f32::INFINITY)
                        .font(theme::regular(13.0)),
                );
                ui.add_space(8.0);
                ui.label(
                    RichText::new("URL or folder")
                        .font(theme::medium(12.0))
                        .color(t.text),
                );
                let location_resp = ui.add(
                    egui::TextEdit::singleline(&mut self.hvsc_mirror_editor.location)
                        .hint_text("https://… or C:\\HVSC\\C64Music")
                        .desired_width(f32::INFINITY)
                        .font(theme::regular(13.0)),
                );
                if (name_resp.lost_focus() || location_resp.lost_focus())
                    && ui.input(|i| i.key_pressed(egui::Key::Enter))
                {
                    submit = true;
                }

                if let Some(message) = &error {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(message)
                            .font(theme::regular(11.5))
                            .color(t.accent_text),
                    );
                }

                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if primary_button(ui, &t, "Save").clicked() {
                        submit = true;
                    }
                    if secondary_button(ui, &t, "Cancel").clicked() {
                        self.show_hvsc_mirror_editor = false;
                    }
                });
            });

        if submit {
            self.save_hvsc_mirror_editor();
        }
        if !open {
            self.show_hvsc_mirror_editor = false;
            self.hvsc_mirror_editor_error = None;
        }
    }

    /// CSDb release list for the SID selected in the Now playing panel.
    pub(super) fn csdb_releases_window(&mut self, ctx: &egui::Context) {
        let t = Tokens::get(ctx);
        let Some(dialog) = self.csdb_releases.take() else {
            return;
        };
        let mut open = true;
        let mut close = false;

        egui::Window::new("Releases Using This SID")
            .collapsible(false)
            .resizable(true)
            .default_size(vec2(640.0, 520.0))
            .min_size(vec2(420.0, 320.0))
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .frame(
                egui::Frame::NONE
                    .fill(t.panel)
                    .stroke(Stroke::new(1.0_f32, t.border))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(18)),
            )
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_width(ui.available_width());
                let count = dialog.releases.len();
                let title = if dialog.loading || dialog.error.is_some() {
                    "Releases Using This SID".to_string()
                } else {
                    format!(
                        "{count} Release{} Using This SID",
                        if count == 1 { "" } else { "s" }
                    )
                };
                ui.label(
                    RichText::new(title)
                        .font(theme::semibold(16.0))
                        .color(t.text),
                );
                ui.label(
                    RichText::new(&dialog.sid_path)
                        .font(theme::regular(11.0))
                        .color(t.text_faint),
                );
                ui.add_space(8.0);

                if dialog.loading {
                    ui.label(
                        RichText::new("Fetching releases from CSDb…")
                            .font(theme::regular(12.0))
                            .color(t.text_muted),
                    );
                }
                if let Some(error) = &dialog.error {
                    ui.label(
                        RichText::new(error)
                            .font(theme::regular(12.0))
                            .color(t.accent_text),
                    );
                }
                if !dialog.loading && dialog.error.is_none() && count == 0 {
                    ui.label(
                        RichText::new("No releases were found for this SID.")
                            .font(theme::regular(12.0))
                            .color(t.text_muted),
                    );
                }

                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .max_height(360.0)
                    .show(ui, |ui| {
                        let index_width = count.to_string().len();
                        for (index, release) in dialog.releases.iter().enumerate() {
                            if index > 0 {
                                ui.separator();
                            }
                            ui.with_layout(Layout::left_to_right(Align::TOP), |ui| {
                                let number = format!("{:>width$}", index + 1, width = index_width);
                                ui.label(
                                    RichText::new(number)
                                        .font(theme::semibold(18.0))
                                        .color(t.text),
                                );
                                ui.vertical(|ui| {
                                    ui.set_width(ui.available_width());
                                    let response = ui.add(egui::Link::new(
                                        RichText::new(&release.release).font(theme::medium(15.0)),
                                    ));
                                    if response.clicked() {
                                        open_url(&crate::csdb::url_for(&release.release_path));
                                    }
                                    ui.horizontal_wrapped(|ui| {
                                        if !release.author.is_empty() {
                                            ui.label(RichText::new("by").color(t.text_muted));
                                            let response = ui.add(egui::Link::new(&release.author));
                                            if response.clicked() {
                                                open_url(&crate::csdb::url_for(
                                                    &release.author_path,
                                                ));
                                            }
                                            if !release.info.is_empty() {
                                                ui.label(RichText::new(",").color(t.text_muted));
                                            }
                                        }
                                        if !release.info.is_empty() {
                                            ui.label(
                                                RichText::new(&release.info)
                                                    .font(theme::regular(11.0))
                                                    .color(t.text_muted),
                                            );
                                        }
                                    });
                                });
                            });
                        }
                    });

                ui.add_space(8.0);
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    if secondary_button(ui, &t, "Close").clicked() {
                        close = true;
                    }
                });
            });

        if !open || close {
            return;
        }
        self.csdb_releases = Some(dialog);
    }

    pub(super) fn confirm_window(&mut self, ctx: &egui::Context) {
        let t = Tokens::get(ctx);
        let Some(action) = self.confirm_action else {
            return;
        };
        let mut open = true;
        let mut confirmed = false;
        let mut cancel = false;

        let playlist_name = playlist_display_name(&self.playlist_path);
        let track_name = self
            .playlist
            .entries
            .get(self.selected_playlist_idx)
            .map(|e| e.display_name.clone());
        let message = match action {
            ConfirmAction::DeletePlaylist => format!(
                "Delete playlist “{playlist_name}”? The .m3u file is removed from your playlist library. This cannot be undone."
            ),
            ConfirmAction::DeleteMyStil => {
                if let Some((source, subsong)) = &self.pending_mystil_delete {
                    let title = source.rsplit(['/', '\\']).next().unwrap_or(source);
                    format!(
                        "Delete the MySTIL note for “{title}” (subsong {subsong})? This cannot be undone."
                    )
                } else {
                    "Delete this MySTIL note? This cannot be undone.".to_string()
                }
            }
            ConfirmAction::DeleteAllMyStil => format!(
                "Delete all {} MySTIL notes? This cannot be undone.",
                self.my_stil.entries.len()
            ),
            ConfirmAction::RemoveTrack => match track_name {
                Some(name) => {
                    format!("Remove “{name}” from playlist “{playlist_name}”?")
                }
                None => format!("Remove the selected track from playlist “{playlist_name}”?"),
            },
            ConfirmAction::ClearTracks => format!(
                "Remove all {} tracks from playlist “{playlist_name}”? This cannot be undone.",
                self.playlist.len()
            ),
        };

        egui::Window::new(action.title())
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .frame(
                egui::Frame::NONE
                    .fill(t.panel)
                    .stroke(Stroke::new(1.0_f32, t.border))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(16)),
            )
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_width(360.0);
                // The caption already sits in the window title bar; repeating
                // it here would show "Delete playlist" twice.
                ui.label(
                    RichText::new(message)
                        .font(theme::regular(11.5))
                        .color(t.text_muted),
                );
                ui.add_space(12.0);
                // `Align::Min` on the cross axis keeps the button row hugging
                // its content; `Align::Center` would stretch the row over the
                // whole remaining height and leave a large gap.
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    if primary_button(ui, &t, "Yes").clicked() {
                        confirmed = true;
                    }
                    if secondary_button(ui, &t, "No").clicked() {
                        cancel = true;
                    }
                });
            });

        if !open || cancel {
            self.confirm_action = None;
            self.pending_mystil_delete = None;
            return;
        }
        if confirmed {
            match action {
                ConfirmAction::DeletePlaylist => self.delete_active_playlist(),
                ConfirmAction::DeleteMyStil => {
                    if let Some((source, subsong)) = self.pending_mystil_delete.take() {
                        self.delete_mystil_entry(&source, subsong);
                    }
                }
                ConfirmAction::DeleteAllMyStil => self.delete_all_mystil_entries(),
                ConfirmAction::RemoveTrack => self.remove_playlist_track(),
                ConfirmAction::ClearTracks => self.clear_playlist_tracks(),
            }
            self.confirm_action = None;
        }
    }

    /// Reports a freshly created random playlist. The Playlist view is
    /// revealed only after the user presses "Ok", so the summary is read
    /// before the app navigates away from the Random List panel.
    pub(super) fn random_list_result_window(&mut self, ctx: &egui::Context) {
        let t = Tokens::get(ctx);
        let Some(message) = self.random_list_result.clone() else {
            return;
        };
        let mut open = true;
        let mut acknowledged = false;

        egui::Window::new("Random List created")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .frame(
                egui::Frame::NONE
                    .fill(t.panel)
                    .stroke(Stroke::new(1.0_f32, t.border))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(16)),
            )
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_width(360.0);
                ui.label(
                    RichText::new("Your random playlist is ready")
                        .font(theme::semibold(16.0))
                        .color(t.text),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new(&message)
                        .font(theme::regular(11.5))
                        .color(t.text_muted),
                );
                ui.add_space(12.0);
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    if primary_button(ui, &t, "Ok").clicked() {
                        acknowledged = true;
                    }
                });
            });

        if acknowledged {
            self.random_list_result = None;
            self.view = View::Playlist;
        } else if !open {
            // Closing with the window button or Escape leaves the view alone.
            self.random_list_result = None;
        }
    }

    /// Shows the full STIL comment for the loaded tune.
    pub(super) fn stil_comment_window(&mut self, ctx: &egui::Context) {
        let t = Tokens::get(ctx);
        let Some(dialog) = self.stil_comment.clone() else {
            return;
        };
        let mut open = true;
        egui::Window::new("STIL Comment")
            .collapsible(false)
            .resizable(true)
            .default_width(460.0)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .frame(
                egui::Frame::NONE
                    .fill(t.panel)
                    .stroke(Stroke::new(1.0_f32, t.border))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(16)),
            )
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_max_width(520.0);
                ui.label(
                    RichText::new(&dialog.title)
                        .font(theme::semibold(16.0))
                        .color(t.text),
                );
                ui.add_space(8.0);
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for line in dialog.comment.lines() {
                            let line = line.trim();
                            if line.is_empty() {
                                continue;
                            }
                            ui.add(
                                egui::Label::new(
                                    RichText::new(line)
                                        .font(theme::regular(12.0))
                                        .color(t.text_muted),
                                )
                                .wrap(),
                            );
                            ui.add_space(6.0);
                        }
                    });
            });
        if !open {
            self.stil_comment = None;
        }
    }

    /// Reports the result of a multi-file drag-and-drop. The dialog is shown in
    /// both the full shell and the mini player; it only reports the outcome and
    /// never changes the current view.
    pub(super) fn drop_report_window(&mut self, ctx: &egui::Context) {
        let t = Tokens::get(ctx);
        let Some(report) = self.drop_report.as_ref() else {
            return;
        };
        let mut open = true;
        let mut acknowledged = false;

        egui::Window::new(report.title)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .frame(
                egui::Frame::NONE
                    .fill(t.panel)
                    .stroke(Stroke::new(1.0_f32, t.border))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(16)),
            )
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_width(360.0);
                ui.label(
                    RichText::new(&report.message)
                        .font(theme::regular(11.5))
                        .color(t.text_muted),
                );
                ui.add_space(12.0);
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    if primary_button(ui, &t, "Ok").clicked() {
                        acknowledged = true;
                    }
                });
            });

        if acknowledged || !open {
            self.drop_report = None;
        }
    }

    /// Progress dialog for saving every SID file of a playlist to one folder.
    pub(super) fn playlist_download_window(&mut self, ctx: &egui::Context) {
        let t = Tokens::get(ctx);
        let state = self.playlist_download.clone();
        let (title, done, total, detail, finished) = match &state {
            PlaylistDownloadProgress::Running {
                done,
                total,
                current,
                failed,
            } => {
                let failures = if *failed > 0 {
                    format!(" ({failed} failed so far)")
                } else {
                    String::new()
                };
                (
                    "Saving playlist SID files",
                    *done,
                    *total,
                    format!("Saving {current}…{failures}"),
                    false,
                )
            }
            PlaylistDownloadProgress::Finished { total, failed } => {
                let detail = if *failed == 0 {
                    format!("Saved all {total} SID files.")
                } else {
                    format!(
                        "Saved {} of {total} SID files; {failed} failed.",
                        total - failed
                    )
                };
                ("Playlist download complete", *total, *total, detail, true)
            }
            PlaylistDownloadProgress::Idle => return,
        };
        let fraction = if total == 0 {
            1.0
        } else {
            (done as f32 / total as f32).clamp(0.0, 1.0)
        };

        let mut open = true;
        let mut acknowledged = false;
        egui::Window::new(title)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .frame(
                egui::Frame::NONE
                    .fill(t.panel)
                    .stroke(Stroke::new(1.0_f32, t.border))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(16)),
            )
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_width(320.0);
                ui.label(
                    RichText::new(detail)
                        .font(theme::regular(12.0))
                        .color(t.text),
                );
                ui.add_space(10.0);
                ui.add(
                    egui::ProgressBar::new(fraction)
                        .show_percentage()
                        .desired_width(ui.available_width()),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new(format!("{done} / {total} files"))
                        .font(theme::regular(11.0))
                        .color(t.text_muted),
                );
                if finished {
                    ui.add_space(12.0);
                    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                        if primary_button(ui, &t, "Ok").clicked() {
                            acknowledged = true;
                        }
                    });
                }
            });

        // A running job cannot be dismissed: the dialog reappears until it ends.
        if acknowledged || (!open && finished) {
            self.playlist_download = PlaylistDownloadProgress::Idle;
        }
    }

    /// Progress and result dialog for single-track and playlist exports.
    pub(super) fn export_job_window(&mut self, ctx: &egui::Context) {
        let t = Tokens::get(ctx);
        let job = self.export_job.clone();
        let (title, running) = match &job {
            ExportJob::Idle => return,
            ExportJob::Running { .. } => ("Exporting audio…", true),
            ExportJob::Finished(report) => {
                if report.cancelled {
                    ("Export cancelled", false)
                } else if report.failures.is_empty() {
                    ("Export complete", false)
                } else {
                    ("Export finished with problems", false)
                }
            }
        };

        let mut open = true;
        let mut acknowledged = false;
        let mut cancel_requested = false;
        let mut open_folder = None;
        let mut open_ffmpeg_docs = false;

        egui::Window::new(title)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .frame(
                egui::Frame::NONE
                    .fill(t.panel)
                    .stroke(Stroke::new(1.0_f32, t.border))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(16)),
            )
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_max_width(420.0);
                ui.set_max_height(120.0);
                match &job {
                    ExportJob::Running {
                        total,
                        done,
                        current,
                        failed,
                        destination,
                        progress,
                        ..
                    } => {
                        // `done` already counts a finished track, so only add
                        // the current track's fraction while it is rendering.
                        let current_fraction = if progress.is_done() {
                            0.0
                        } else {
                            progress.fraction()
                        };
                        let fraction = if *total == 0 {
                            1.0
                        } else {
                            ((*done as f32 + current_fraction) / *total as f32).clamp(0.0, 1.0)
                        };
                        ui.label(
                            RichText::new(format!("Rendering “{current}”"))
                                .font(theme::medium(12.5))
                                .color(t.text),
                        );
                        ui.add_space(10.0);
                        ui.add(
                            egui::ProgressBar::new(fraction)
                                .show_percentage()
                                .desired_width(ui.available_width()),
                        );
                        ui.add_space(6.0);
                        let failures = if *failed > 0 {
                            format!(" — {failed} failed")
                        } else {
                            String::new()
                        };
                        ui.label(
                            RichText::new(format!("{} / {} tracks{failures}", done, total))
                                .font(theme::regular(11.0))
                                .color(t.text_muted),
                        );
                        ui.label(
                            RichText::new(destination.display().to_string())
                                .font(theme::mono(10.5))
                                .color(t.text_faint),
                        );
                        ui.add_space(12.0);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if secondary_button(ui, &t, "Cancel").clicked() {
                                cancel_requested = true;
                            }
                        });
                    }
                    ExportJob::Finished(report) => {
                        let summary = if report.cancelled {
                            format!(
                                "Export cancelled after {} of {} track{}.",
                                report.succeeded,
                                report.total,
                                if report.total == 1 { "" } else { "s" }
                            )
                        } else if report.failures.is_empty() {
                            format!(
                                "Exported {} track{} successfully.",
                                report.succeeded,
                                if report.succeeded == 1 { "" } else { "s" }
                            )
                        } else {
                            format!(
                                "Exported {} of {} tracks; {} failed.",
                                report.succeeded,
                                report.total,
                                report.failures.len()
                            )
                        };
                        ui.label(
                            RichText::new(summary)
                                .font(theme::semibold(13.0))
                                .color(t.text),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(report.destination.display().to_string())
                                .font(theme::mono(10.5))
                                .color(t.text_faint),
                        );

                        if !report.failures.is_empty() {
                            ui.add_space(8.0);
                            egui::ScrollArea::vertical()
                                .max_height(140.0)
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    for failure in &report.failures {
                                        ui.label(
                                            RichText::new(format!(
                                                "{}: {}",
                                                failure.name, failure.error
                                            ))
                                            .font(theme::regular(11.0))
                                            .color(t.accent_text),
                                        );
                                    }
                                });

                            let ffmpeg_failed = report.failures.iter().any(|failure| {
                                failure.error.to_ascii_lowercase().contains("ffmpeg")
                            });
                            if ffmpeg_failed {
                                ui.add_space(8.0);
                                if ghost_button(ui, &t, "View FFmpeg installation guide").clicked()
                                {
                                    open_ffmpeg_docs = true;
                                }
                            }
                        }

                        ui.add_space(10.0);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if primary_button(ui, &t, "Open folder").clicked() {
                                open_folder = Some(report.destination.clone());
                            }
                            if secondary_button(ui, &t, "Close").clicked() {
                                acknowledged = true;
                            }
                        });
                    }
                    ExportJob::Idle => {}
                }
            });

        if cancel_requested && let ExportJob::Running { cancel, .. } = &self.export_job {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        if let Some(dir) = open_folder
            && let Err(error) = crate::update::open_path(&dir)
        {
            self.set_status(format!("Could not open export folder: {error}"));
        }
        if open_ffmpeg_docs {
            open_url(FFMPEG_DOCS_URL);
        }
        // A running job cannot be dismissed: the dialog reappears until it ends.
        if acknowledged || (!open && !running) {
            self.export_job = ExportJob::Idle;
        }
    }

    /// Progress dialog for downloading the Kokoro-82M repository into the
    /// model folder selected in Settings.
    pub(super) fn dj_download_window(&mut self, ctx: &egui::Context) {
        use crate::engine::dj::{MODEL_SOURCE_URL, ModelDownloadProgress, format_download_bytes};

        let t = Tokens::get(ctx);
        let state = self.dj_download.clone();
        let (title, finished) = match &state {
            ModelDownloadProgress::Running { .. } => ("Downloading Kokoro-82M", false),
            ModelDownloadProgress::Finished { .. } => ("Kokoro-82M download complete", true),
            ModelDownloadProgress::Error(_) => ("Kokoro-82M download problem", true),
            ModelDownloadProgress::Idle => return,
        };

        let mut open = true;
        let mut acknowledged = false;
        egui::Window::new(title)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .frame(
                egui::Frame::NONE
                    .fill(t.panel)
                    .stroke(Stroke::new(1.0_f32, t.border))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(16)),
            )
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_width(430.0);
                ui.label(
                    RichText::new("Source")
                        .font(theme::medium(12.5))
                        .color(t.text),
                );
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(MODEL_SOURCE_URL)
                            .font(theme::regular(11.0))
                            .color(t.text_muted),
                    );
                    if ui.link("Open").clicked() {
                        open_url(MODEL_SOURCE_URL);
                    }
                });
                ui.add_space(10.0);

                match &state {
                    ModelDownloadProgress::Running {
                        done_files,
                        total_files,
                        current_file,
                        current_url,
                        failed,
                        bytes_done,
                        bytes_total,
                    } => {
                        ui.label(
                            RichText::new(if current_file.is_empty() {
                                "Reading the repository listing…".to_string()
                            } else {
                                format!("Downloading {current_file}")
                            })
                            .font(theme::semibold(12.0))
                            .color(t.text),
                        );
                        ui.label(
                            RichText::new(current_url)
                                .font(theme::regular(10.5))
                                .color(t.text_faint),
                        );
                        ui.add_space(6.0);
                        let file_fraction = match bytes_total {
                            Some(total) if *total > 0 => {
                                (*bytes_done as f32 / *total as f32).clamp(0.0, 1.0)
                            }
                            _ => 0.0,
                        };
                        ui.add(
                            egui::ProgressBar::new(file_fraction)
                                .show_percentage()
                                .desired_width(ui.available_width()),
                        );
                        ui.label(
                            RichText::new(match bytes_total {
                                Some(total) => format!(
                                    "{} / {}",
                                    format_download_bytes(*bytes_done),
                                    format_download_bytes(*total)
                                ),
                                None => format!("{} received", format_download_bytes(*bytes_done)),
                            })
                            .font(theme::regular(11.0))
                            .color(t.text_muted),
                        );
                        ui.add_space(10.0);
                        let overall = if *total_files == 0 {
                            0.0
                        } else {
                            (*done_files as f32 / *total_files as f32).clamp(0.0, 1.0)
                        };
                        ui.add(
                            egui::ProgressBar::new(overall)
                                .desired_width(ui.available_width()),
                        );
                        ui.label(
                            RichText::new(format!(
                                "{done_files} / {total_files} files{}{}",
                                if *failed > 0 {
                                    format!(" · {failed} failed")
                                } else {
                                    String::new()
                                },
                                if *total_files == 0 {
                                    " · listing files…"
                                } else {
                                    ""
                                }
                            ))
                            .font(theme::regular(11.0))
                            .color(t.text_muted),
                        );
                    }
                    ModelDownloadProgress::Finished { total_files, failed } => {
                        let detail = if *failed == 0 {
                            format!("All {total_files} model files are in the selected folder.")
                        } else {
                            format!(
                                "Downloaded {total_files} files; {failed} failed. Check the status bar and retry if needed."
                            )
                        };
                        ui.label(
                            RichText::new(detail)
                                .font(theme::regular(12.0))
                                .color(t.text),
                        );
                    }
                    ModelDownloadProgress::Error(message) => {
                        ui.label(
                            RichText::new(message)
                                .font(theme::regular(12.0))
                                .color(t.text),
                        );
                    }
                    ModelDownloadProgress::Idle => {}
                }

                if finished {
                    ui.add_space(12.0);
                    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                        if primary_button(ui, &t, "Ok").clicked() {
                            acknowledged = true;
                        }
                    });
                }
            });

        // A running job cannot be dismissed: the dialog reappears until it ends.
        if acknowledged || (!open && finished) {
            self.dj_download = ModelDownloadProgress::Idle;
        }
    }

    /// Progress dialog for downloading and extracting the full HVSC archive.
    pub(super) fn hvsc_download_window(&mut self, ctx: &egui::Context) {
        use crate::engine::dj::format_download_bytes;
        use crate::engine::hvsc::{HVSC_DOWNLOAD_BASE, HvscDownloadProgress};

        let t = Tokens::get(ctx);
        let state = self.hvsc_download.clone();
        let (title, finished) = match &state {
            HvscDownloadProgress::Resolving { .. } => ("Preparing HVSC download", false),
            HvscDownloadProgress::Downloading { .. } => ("Downloading HVSC", false),
            HvscDownloadProgress::Extracting { .. } => ("Extracting HVSC", false),
            HvscDownloadProgress::Finished { .. } => ("HVSC download complete", true),
            HvscDownloadProgress::Error(_) => ("HVSC download problem", true),
            HvscDownloadProgress::Idle => return,
        };

        let mut open = true;
        let mut acknowledged = false;
        egui::Window::new(title)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .frame(
                egui::Frame::NONE
                    .fill(t.panel)
                    .stroke(Stroke::new(1.0_f32, t.border))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(16)),
            )
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_width(450.0);
                ui.label(
                    RichText::new("Source")
                        .font(theme::medium(12.5))
                        .color(t.text),
                );
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(HVSC_DOWNLOAD_BASE)
                            .font(theme::regular(11.0))
                            .color(t.text_muted),
                    );
                    if ui.link("Open").clicked() {
                        open_url(HVSC_DOWNLOAD_BASE);
                    }
                });
                ui.add_space(10.0);

                match &state {
                    HvscDownloadProgress::Resolving { source } => {
                        ui.label(
                            RichText::new(format!(
                                "Reading the HVSC release number from {source}…"
                            ))
                            .font(theme::regular(12.0))
                            .color(t.text),
                        );
                    }
                    HvscDownloadProgress::Downloading {
                        release,
                        url,
                        bytes_done,
                        bytes_total,
                    } => {
                        ui.label(
                            RichText::new(format!("Downloading HVSC #{release}"))
                                .font(theme::semibold(12.0))
                                .color(t.text),
                        );
                        ui.label(
                            RichText::new(url)
                                .font(theme::regular(10.5))
                                .color(t.text_faint),
                        );
                        ui.add_space(6.0);
                        let fraction = match bytes_total {
                            Some(total) if *total > 0 => {
                                (*bytes_done as f32 / *total as f32).clamp(0.0, 1.0)
                            }
                            _ => 0.0,
                        };
                        ui.add(
                            egui::ProgressBar::new(fraction)
                                .show_percentage()
                                .desired_width(ui.available_width()),
                        );
                        ui.label(
                            RichText::new(match bytes_total {
                                Some(total) => format!(
                                    "{} / {}",
                                    format_download_bytes(*bytes_done),
                                    format_download_bytes(*total)
                                ),
                                None => format!(
                                    "{} received",
                                    format_download_bytes(*bytes_done)
                                ),
                            })
                            .font(theme::regular(11.0))
                            .color(t.text_muted),
                        );
                    }
                    HvscDownloadProgress::Extracting {
                        release,
                        entries_done,
                        entries_total,
                        current,
                    } => {
                        ui.label(
                            RichText::new(format!("Extracting HVSC #{release}"))
                                .font(theme::semibold(12.0))
                                .color(t.text),
                        );
                        ui.label(
                            RichText::new(if current.is_empty() {
                                "Reading the archive…".to_string()
                            } else {
                                format!("Unpacking {current}")
                            })
                            .font(theme::regular(10.5))
                            .color(t.text_faint),
                        );
                        ui.add_space(6.0);
                        let fraction = if *entries_total == 0 {
                            0.0
                        } else {
                            (*entries_done as f32 / *entries_total as f32).clamp(0.0, 1.0)
                        };
                        ui.add(
                            egui::ProgressBar::new(fraction)
                                .show_percentage()
                                .desired_width(ui.available_width()),
                        );
                        ui.label(
                            RichText::new(format!(
                                "{entries_done} / {entries_total} archive entries"
                            ))
                            .font(theme::regular(11.0))
                            .color(t.text_muted),
                        );
                        ui.label(
                            RichText::new(
                                "The C64Music folder will be added as the active HVSC mirror when extraction finishes.",
                            )
                            .font(theme::regular(11.0))
                            .color(t.text_faint),
                        );
                    }
                    HvscDownloadProgress::Finished { release, root } => {
                        ui.label(
                            RichText::new(format!("HVSC #{release} is ready."))
                                .font(theme::regular(12.0))
                                .color(t.text),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(format!("C64Music folder: {}", root.display()))
                                .font(theme::regular(11.0))
                                .color(t.text_muted),
                        );
                        ui.label(
                            RichText::new(
                                "It was added as the active HVSC mirror, so browsing, search and playlist entries can use it immediately.",
                            )
                            .font(theme::regular(11.0))
                            .color(t.text_faint),
                        );
                    }
                    HvscDownloadProgress::Error(message) => {
                        ui.label(
                            RichText::new(message)
                                .font(theme::regular(12.0))
                                .color(t.text),
                        );
                    }
                    HvscDownloadProgress::Idle => {}
                }

                if finished {
                    ui.add_space(12.0);
                    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                        if primary_button(ui, &t, "Ok").clicked() {
                            acknowledged = true;
                        }
                    });
                }
            });

        // A running job cannot be dismissed: the dialog reappears until it ends.
        if acknowledged || (!open && finished) {
            self.hvsc_download = HvscDownloadProgress::Idle;
        }
    }

    pub(super) fn rename_playlist_window(&mut self, ctx: &egui::Context) {
        let t = Tokens::get(ctx);
        let mut open = self.show_rename_playlist;
        let mut submit = false;
        let mut cancel = false;

        egui::Window::new("Rename playlist")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .frame(
                egui::Frame::NONE
                    .fill(t.panel)
                    .stroke(Stroke::new(1.0_f32, t.border))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(20)),
            )
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_width(320.0);
                ui.label(
                    RichText::new("Rename playlist")
                        .font(theme::semibold(16.0))
                        .color(t.text),
                );
                ui.label(
                    RichText::new(
                        "The playlist keeps its tracks and is renamed inside its folder.",
                    )
                    .font(theme::regular(11.5))
                    .color(t.text_muted),
                );
                ui.add_space(10.0);

                let resp = ui.add(
                    egui::TextEdit::singleline(&mut self.rename_playlist_name)
                        .hint_text("Playlist name")
                        .desired_width(f32::INFINITY)
                        .font(theme::regular(13.0)),
                );
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    submit = true;
                }

                if let Some(err) = &self.rename_playlist_error {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(err)
                            .font(theme::regular(11.5))
                            .color(t.accent_text),
                    );
                }

                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    let can_rename = !self.rename_playlist_name.trim().is_empty();
                    if primary_button(ui, &t, "Rename").clicked() && can_rename {
                        submit = true;
                    }
                    if secondary_button(ui, &t, "Cancel").clicked() {
                        cancel = true;
                    }
                });
            });

        if submit {
            let name = self.rename_playlist_name.clone();
            if self.rename_playlist(&name) {
                self.show_rename_playlist = false;
                self.rename_playlist_error = None;
            }
        }
        if !open || cancel {
            self.show_rename_playlist = false;
        }
    }

    pub(super) fn about_window(&mut self, ctx: &egui::Context) {
        let t = Tokens::get(ctx);
        egui::Window::new("About")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .frame(
                egui::Frame::NONE
                    .fill(t.panel)
                    .stroke(Stroke::new(1.0_f32, t.border))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(20)),
            )
            .show(ctx, |ui| {
                ui.set_width(400.0);
                // Header: artwork on the left with the name, tagline, version
                // and author beside it. They share the text column so the block
                // reads as one unit.
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), ABOUT_HEADER),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        let (icon_rect, _) =
                            ui.allocate_exact_size(Vec2::splat(ABOUT_ICON), Sense::hover());
                        match crate::app_icon::texture(ctx) {
                            Some(texture) => {
                                egui::Image::from_texture(&texture)
                                    .fit_to_exact_size(icon_rect.size())
                                    .paint_at(ui, icon_rect);
                            }
                            None => {
                                // Fall back to the vector mark if the PNG cannot
                                // be decoded or uploaded.
                                ui.painter().rect_filled(
                                    icon_rect,
                                    CornerRadius::same(20),
                                    t.accent_soft,
                                );
                                paint_icon(
                                    ui.painter(),
                                    icon_rect.shrink(18.0),
                                    "music",
                                    t.accent,
                                    1.8,
                                );
                            }
                        }
                        ui.add_space(ABOUT_GAP);
                        ui.vertical(|ui| {
                            // The header block is placed by hand, so the
                            // version and author lines sit tight under the
                            // tagline instead of on the default row spacing.
                            ui.spacing_mut().item_spacing.y = 0.0;
                            ui.label(
                                RichText::new("SidCraft")
                                    .font(theme::semibold(20.0))
                                    .color(t.text),
                            );
                            ui.add_space(2.0);
                            ui.label(
                                RichText::new("SID player and HVSC browser")
                                    .font(theme::regular(12.0))
                                    .color(t.text_muted),
                            );
                            ui.add_space(7.0);
                            ui.label(
                                RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION")))
                                    .font(theme::regular(11.5))
                                    .color(t.text_faint),
                            );
                            ui.label(
                                RichText::new("Coded by emarti, Murat Özdemir")
                                    .font(theme::regular(11.5))
                                    .color(t.text_faint),
                            );
                        });
                    },
                );
                ui.add_space(14.0);
                hairline(ui, &t);
                ui.add_space(10.0);
                let link = about_link_row(ui, &t, "Web Site", ABOUT_WEBSITE);
                if link.clicked() {
                    open_url(ABOUT_WEBSITE);
                }
                ui.add_space(10.0);
                hairline(ui, &t);
                ui.add_space(10.0);
                // The licence block: the project licence first, then the
                // third-party code the About window is expected to call out.
                egui::Frame::NONE
                    .fill(t.card)
                    .stroke(Stroke::new(1.0_f32, t.divider))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin {
                        left: 12,
                        right: 12,
                        top: 10,
                        bottom: 10,
                    })
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new("Licenses")
                                .font(theme::semibold(11.5))
                                .color(t.text),
                        );
                        ui.add_space(3.0);
                        ui.label(
                            RichText::new(
                                "SidCraft is free software under the GNU General Public License \
                                 v3.0 only. It includes code from the projects below.",
                            )
                            .font(theme::regular(11.0))
                            .color(t.text_muted),
                        );
                        ui.add_space(7.0);
                        about_license_row(ui, &t, "SidCraft", "GPL-3.0-only");
                        about_license_row(ui, &t, "crabsid (Mikael Lund)", "MIT");
                        about_license_row(ui, &t, "PdfCraft theme tokens", "MIT OR Apache-2.0");
                        about_license_row(ui, &t, "Kokoro-82M (hexgrad)", "Apache-2.0");
                        about_license_row(ui, &t, "residfp", "GPL-3.0-or-later");
                        ui.add_space(7.0);
                        ui.label(
                            RichText::new(
                                "Full license texts are in the licenses folder of the source \
                                 distribution.",
                            )
                            .font(theme::regular(10.0))
                            .color(t.text_faint),
                        );
                    });
                ui.add_space(14.0);
                hairline(ui, &t);
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let busy = self.update_busy();
                    let clicked = ui
                        .add_enabled_ui(!busy, |ui| secondary_button(ui, &t, "Check for Updates"))
                        .inner
                        .clicked();
                    if clicked {
                        self.start_update_check(true);
                    }
                    if secondary_button(ui, &t, "Donate").clicked() {
                        open_url(DONATE_URL);
                    }
                    if busy {
                        ui.spinner();
                    }
                    if let Some(line) = self.update_about_line() {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(line)
                                .font(theme::regular(11.0))
                                .color(t.text_muted),
                        );
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if primary_button(ui, &t, "Ok").clicked() {
                            self.show_about = false;
                        }
                    });
                });
            });
    }

    // ── small presentation helpers ──────────────────────────────────────────

    /// Modal update window: check result, download progress and the install
    /// step. While a download runs, Esc and clicks on the backdrop are ignored
    /// so the transfer can only be stopped with Cancel.
    pub(super) fn update_window(&mut self, ctx: &egui::Context) {
        let t = Tokens::get(ctx);
        let busy = matches!(
            self.update_phase,
            UpdatePhase::Downloading { .. } | UpdatePhase::Cancelling
        );
        let phase = self.update_phase.clone();
        let mut install_now = false;

        let modal = egui::Modal::new(egui::Id::new("sidcraft-update"))
            .frame(
                egui::Frame::NONE
                    .fill(t.panel)
                    .stroke(Stroke::new(1.0_f32, t.border))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(20)),
            )
            .show(ctx, |ui| {
                ui.set_width(420.0);
                ui.label(
                    RichText::new("Software Update")
                        .font(theme::semibold(17.0))
                        .color(t.text),
                );
                ui.add_space(10.0);

                match phase {
                    UpdatePhase::Idle => {
                        ui.label("No update information is available.");
                    }
                    UpdatePhase::Checking => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(
                                RichText::new("Checking for updates…")
                                    .font(theme::regular(12.5))
                                    .color(t.text_muted),
                            );
                        });
                    }
                    UpdatePhase::Available => {
                        let (version, notes) = self
                            .update_release
                            .as_ref()
                            .map(|release| (release.version.clone(), release.notes.clone()))
                            .unwrap_or_default();
                        ui.label(
                            RichText::new(format!("SidCraft {version} is available."))
                                .font(theme::semibold(13.5))
                                .color(t.text),
                        );
                        ui.label(
                            RichText::new(format!(
                                "You are running {}.",
                                env!("CARGO_PKG_VERSION")
                            ))
                            .font(theme::regular(11.5))
                            .color(t.text_muted),
                        );
                        if !notes.trim().is_empty() {
                            ui.add_space(10.0);
                            egui::ScrollArea::vertical()
                                .max_height(170.0)
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(notes)
                                            .font(theme::regular(11.5))
                                            .color(t.text_muted),
                                    );
                                });
                        }
                        ui.add_space(14.0);
                        let can_download = self
                            .update_release
                            .as_ref()
                            .is_some_and(|release| release.download_url.is_some());
                        if !can_download {
                            ui.label(
                                RichText::new(
                                    "This release has no download for your platform. \
                                     Open the release page to choose one.",
                                )
                                .font(theme::regular(11.5))
                                .color(t.text_faint),
                            );
                            ui.add_space(8.0);
                        }
                        ui.horizontal(|ui| {
                            if can_download && primary_button(ui, &t, "Download").clicked() {
                                self.start_update_download();
                            }
                            if !can_download {
                                if secondary_button(ui, &t, "Open release page").clicked()
                                    && let Some(release) = self.update_release.as_ref()
                                {
                                    open_url(&release.page_url);
                                }
                            }
                            if secondary_button(ui, &t, "Later").clicked() {
                                self.show_update_dialog = false;
                            }
                        });
                    }
                    UpdatePhase::Downloading { received, total } => {
                        let fraction = total.filter(|total| *total > 0).map_or(0.0, |total| {
                            (received as f32 / total as f32).clamp(0.0, 1.0)
                        });
                        ui.add(
                            egui::ProgressBar::new(fraction)
                                .show_percentage()
                                .desired_width(ui.available_width()),
                        );
                        ui.add_space(6.0);
                        let line = match total {
                            Some(total) => format!(
                                "{} of {}",
                                crate::update::format_size(received),
                                crate::update::format_size(total)
                            ),
                            None => format!("{} downloaded", crate::update::format_size(received)),
                        };
                        ui.label(
                            RichText::new(line)
                                .font(theme::regular(11.5))
                                .color(t.text_muted),
                        );
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            if secondary_button(ui, &t, "Cancel").clicked() {
                                self.cancel_update_download();
                            }
                        });
                    }
                    UpdatePhase::Cancelling => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(
                                RichText::new("Cancelling the download…")
                                    .font(theme::regular(12.5))
                                    .color(t.text_muted),
                            );
                        });
                    }
                    UpdatePhase::Ready(path) => {
                        ui.label(
                            RichText::new("The update has been downloaded.")
                                .font(theme::semibold(13.5))
                                .color(t.text),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(path.display().to_string())
                                .font(theme::regular(10.5))
                                .color(t.text_faint),
                        );
                        ui.add_space(10.0);
                        if crate::update::can_install_in_place() {
                            ui.label(
                                RichText::new(
                                    "SidCraft will close, replace itself with the new \
                                     version and start again.",
                                )
                                .font(theme::regular(11.5))
                                .color(t.text_muted),
                            );
                            ui.add_space(12.0);
                            ui.horizontal(|ui| {
                                if primary_button(ui, &t, "Restart and Install").clicked() {
                                    install_now = true;
                                    self.show_update_dialog = false;
                                }
                                if secondary_button(ui, &t, "Later").clicked() {
                                    self.show_update_dialog = false;
                                }
                            });
                        } else {
                            ui.label(
                                RichText::new(
                                    "Quit SidCraft, open the DMG and drag SidCraft into \
                                     Applications.",
                                )
                                .font(theme::regular(11.5))
                                .color(t.text_muted),
                            );
                            ui.add_space(12.0);
                            ui.horizontal(|ui| {
                                if primary_button(ui, &t, "Open DMG").clicked() {
                                    let _ = crate::update::open_path(&path);
                                }
                                if secondary_button(ui, &t, "Show in Finder").clicked() {
                                    let _ = crate::update::reveal_path(&path);
                                }
                                if secondary_button(ui, &t, "Later").clicked() {
                                    self.show_update_dialog = false;
                                }
                            });
                        }
                    }
                    UpdatePhase::UpToDate => {
                        ui.label(
                            RichText::new(format!(
                                "SidCraft {} is up to date.",
                                env!("CARGO_PKG_VERSION")
                            ))
                            .font(theme::semibold(13.5))
                            .color(t.text),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new("No newer stable release was found on GitHub.")
                                .font(theme::regular(11.5))
                                .color(t.text_muted),
                        );
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            if primary_button(ui, &t, "Ok").clicked() {
                                self.show_update_dialog = false;
                            }
                        });
                    }
                    UpdatePhase::CheckFailed(error) | UpdatePhase::DownloadFailed(error) => {
                        ui.label(
                            RichText::new("The update could not be completed.")
                                .font(theme::semibold(13.5))
                                .color(t.text),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(error)
                                .font(theme::regular(11.5))
                                .color(t.accent_text),
                        );
                        ui.add_space(12.0);
                        let can_retry = self
                            .update_release
                            .as_ref()
                            .is_some_and(|release| release.download_url.is_some());
                        ui.horizontal(|ui| {
                            if can_retry && secondary_button(ui, &t, "Try Again").clicked() {
                                self.start_update_download();
                            }
                            if primary_button(ui, &t, "Close").clicked() {
                                self.show_update_dialog = false;
                            }
                        });
                    }
                }
            });

        if install_now {
            self.install_update(ctx);
        }
        if !busy && modal.should_close() {
            self.show_update_dialog = false;
        }
    }
}
