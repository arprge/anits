//! Modal keyboard/mouse handlers and optimistic library mutation actions for `AppState`.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Position;

use crate::config::KeymapConfig;
use crate::domain::{
    LibraryStatus, Point3Score, ScoreFormat, ScoreUpdate, SortDirection, SortField,
};

use super::handlers::{normalize_modifier_chord, normalize_shortcut_key};
use super::{
    ActiveModal, AppCommand, AppPage, AppState, MouseOutcome, PendingRollback, ToastLevel,
};

fn step_picker_key(selected: usize, count: usize, code: KeyCode) -> Option<usize> {
    match code {
        KeyCode::Char('j') | KeyCode::Down => Some(if count > 0 {
            (selected + 1).min(count - 1)
        } else {
            selected
        }),
        KeyCode::Char('k') | KeyCode::Up => Some(selected.saturating_sub(1)),
        KeyCode::Char('g') | KeyCode::Home => Some(0),
        KeyCode::Char('G') | KeyCode::End => Some(count.saturating_sub(1)),
        _ => None,
    }
}

fn step_picker_scroll(selected: usize, count: usize, down: bool) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let next = if down {
        (selected + 1).min(count - 1)
    } else {
        selected.saturating_sub(1)
    };
    (next != selected).then_some(next)
}

impl AppState {
    pub(super) fn handle_modal_mouse(&mut self, mouse: MouseEvent) -> MouseOutcome {
        let pos = Position::new(mouse.column, mouse.row);
        let count = self.active_modal_options_count();

        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if !self.layout.modal_popup.contains(pos) {
                    self.close_modal();
                    return MouseOutcome::redraw();
                }

                match self.modal {
                    ActiveModal::None
                    | ActiveModal::NotesEditor
                    | ActiveModal::NotificationSettings
                    | ActiveModal::MediaDetail { .. } => MouseOutcome::ignored(),
                    ActiveModal::Help => {
                        if self.layout.help_theme_row.contains(pos) {
                            return MouseOutcome::with_commands(self.cycle_theme());
                        }
                        if self.layout.help_rating_row.contains(pos) {
                            return MouseOutcome::with_commands(self.cycle_score_format());
                        }
                        if self.layout.help_accent_row.contains(pos) {
                            return MouseOutcome::with_commands(
                                self.toggle_adaptive_cover_accent(),
                            );
                        }
                        if self.layout.help_tint_row.contains(pos) {
                            return MouseOutcome::with_commands(self.cycle_terminal_tint());
                        }
                        if self.layout.help_transparent_row.contains(pos) {
                            return MouseOutcome::with_commands(
                                self.toggle_transparent_background(),
                            );
                        }
                        if self.layout.help_notifications_row.contains(pos) {
                            self.modal = ActiveModal::NotificationSettings;
                            return MouseOutcome::redraw();
                        }
                        if self.layout.help_reload_row.contains(pos) {
                            return MouseOutcome::with_commands(vec![AppCommand::ReloadConfig]);
                        }
                        MouseOutcome::ignored()
                    },
                    ActiveModal::StatusPicker { .. } => {
                        if let Some(idx) = self.clicked_modal_list_index(pos, count) {
                            self.close_modal();
                            return MouseOutcome::with_commands(self.confirm_status_picker(idx));
                        }
                        MouseOutcome::ignored()
                    },
                    ActiveModal::SortPicker { .. } => {
                        if let Some(idx) = self.clicked_modal_list_index(pos, count) {
                            self.close_modal();
                            return MouseOutcome::with_commands(self.confirm_sort_picker(idx));
                        }
                        MouseOutcome::ignored()
                    },
                    ActiveModal::SearchAdd => {
                        if self.layout.search_add_media_toggle.contains(pos) {
                            return MouseOutcome::with_commands(
                                self.toggle_search_add_media_type(),
                            );
                        }
                        if let Some(idx) = self
                            .layout
                            .search_add_rows
                            .iter()
                            .flatten()
                            .find_map(|&(rect, idx)| rect.contains(pos).then_some(idx))
                            && idx < self.search_add.results.len()
                        {
                            if self.search_add.selected == idx {
                                self.search_add.detail_open = true;
                                self.modal = ActiveModal::MediaDetail { scroll: 0 };
                                return MouseOutcome::redraw();
                            }
                            self.search_add.selected = idx;
                            return MouseOutcome::redraw();
                        }
                        MouseOutcome::ignored()
                    },
                    ActiveModal::RatingPicker { .. } => {
                        let format = self.effective_score_format();
                        if format.uses_choice_picker()
                            && let Some(idx) = self.clicked_modal_list_index(pos, count)
                        {
                            self.close_modal();
                            return MouseOutcome::with_commands(
                                self.confirm_rating_choice(format, idx),
                            );
                        }
                        MouseOutcome::ignored()
                    },
                }
            },
            MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
                let down = matches!(mouse.kind, MouseEventKind::ScrollDown);
                match self.modal {
                    ActiveModal::StatusPicker { selected } => {
                        if let Some(next) = step_picker_scroll(selected, count, down) {
                            self.modal = ActiveModal::StatusPicker { selected: next };
                            return MouseOutcome::redraw();
                        }
                        MouseOutcome::ignored()
                    },
                    ActiveModal::SortPicker { selected } => {
                        if let Some(next) = step_picker_scroll(selected, count, down) {
                            self.modal = ActiveModal::SortPicker { selected: next };
                            return MouseOutcome::redraw();
                        }
                        MouseOutcome::ignored()
                    },
                    ActiveModal::RatingPicker { selected } => {
                        let format = self.effective_score_format();
                        if format.uses_choice_picker() {
                            if let Some(next) = step_picker_scroll(selected, count, down) {
                                self.modal = ActiveModal::RatingPicker { selected: next };
                                return MouseOutcome::redraw();
                            }
                            MouseOutcome::ignored()
                        } else {
                            self.step_rating_input(format, if down { -1 } else { 1 });
                            MouseOutcome::redraw()
                        }
                    },
                    ActiveModal::MediaDetail { scroll } => {
                        let next = if down {
                            scroll.saturating_add(1)
                        } else {
                            scroll.saturating_sub(1)
                        };
                        if next != scroll {
                            self.modal = ActiveModal::MediaDetail { scroll: next };
                            return MouseOutcome::redraw();
                        }
                        MouseOutcome::ignored()
                    },
                    ActiveModal::SearchAdd => {
                        if let Some(next) =
                            step_picker_scroll(self.search_add.selected, count, down)
                        {
                            self.search_add.selected = next;
                            return MouseOutcome::redraw();
                        }
                        MouseOutcome::ignored()
                    },
                    _ => MouseOutcome::ignored(),
                }
            },
            _ => MouseOutcome::ignored(),
        }
    }

    fn clicked_modal_list_index(&self, pos: Position, count: usize) -> Option<usize> {
        if !self.layout.modal_list_area.contains(pos) {
            return None;
        }
        let idx = usize::from(pos.y - self.layout.modal_list_area.y);
        (idx < count).then_some(idx)
    }

    fn close_modal(&mut self) {
        self.modal = ActiveModal::None;
        self.notes_input.clear();
        self.rating_input_error = None;
    }

    pub(super) fn handle_modal_key(&mut self, key: KeyEvent) -> Vec<AppCommand> {
        if self.modal == ActiveModal::NotesEditor {
            return self.handle_notes_modal_key(normalize_modifier_chord(key));
        }
        if self.modal == ActiveModal::SearchAdd {
            return self.handle_search_add_modal_key(normalize_modifier_chord(key));
        }

        let key = normalize_shortcut_key(key);
        if key.modifiers.contains(KeyModifiers::CONTROL)
            || key.modifiers.contains(KeyModifiers::ALT)
        {
            return Vec::new();
        }

        let count = self.active_modal_options_count();

        match self.modal {
            ActiveModal::None | ActiveModal::NotesEditor | ActiveModal::SearchAdd => Vec::new(),
            ActiveModal::MediaDetail { scroll } => match key.code {
                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q' | 'i') => {
                    if self.search_add.detail_open {
                        self.search_add.detail_open = false;
                        self.modal = ActiveModal::SearchAdd;
                    } else {
                        self.modal = ActiveModal::None;
                    }
                    Vec::new()
                },
                KeyCode::Char('j') | KeyCode::Down => {
                    self.modal = ActiveModal::MediaDetail {
                        scroll: scroll.saturating_add(1),
                    };
                    Vec::new()
                },
                KeyCode::Char('k') | KeyCode::Up => {
                    self.modal = ActiveModal::MediaDetail {
                        scroll: scroll.saturating_sub(1),
                    };
                    Vec::new()
                },
                KeyCode::Char('g') | KeyCode::Home => {
                    self.modal = ActiveModal::MediaDetail { scroll: 0 };
                    Vec::new()
                },
                KeyCode::PageDown => {
                    self.modal = ActiveModal::MediaDetail {
                        scroll: scroll.saturating_add(5),
                    };
                    Vec::new()
                },
                KeyCode::PageUp => {
                    self.modal = ActiveModal::MediaDetail {
                        scroll: scroll.saturating_sub(5),
                    };
                    Vec::new()
                },
                KeyCode::Char('p') => {
                    let media = self.selected_detail_media().cloned();
                    self.search_add.detail_open = false;
                    self.modal = ActiveModal::None;
                    let Some(media) = media else {
                        return Vec::new();
                    };
                    self.add_catalog_media_to_status(&media, LibraryStatus::Planning, true)
                },
                KeyCode::Char('a') => {
                    if let Some(media) = self.selected_detail_media() {
                        let existing = self.library_status_for(media.media_type, media.id);
                        self.modal = ActiveModal::StatusPicker {
                            selected: existing
                                .map_or(LibraryStatus::Planning.index(), LibraryStatus::index),
                        };
                    } else {
                        self.search_add.detail_open = false;
                        self.modal = ActiveModal::None;
                    }
                    Vec::new()
                },
                KeyCode::Char('o') => self
                    .selected_site_url()
                    .map_or_else(Vec::new, |url| vec![AppCommand::OpenUrl(url)]),
                KeyCode::Char('y') => self
                    .selected_site_url()
                    .map_or_else(Vec::new, |url| vec![AppCommand::CopyUrl(url)]),
                _ => Vec::new(),
            },
            ActiveModal::Help => match key.code {
                KeyCode::Esc | KeyCode::Char('q' | '?') | KeyCode::Enter => {
                    self.close_modal();
                    Vec::new()
                },
                KeyCode::Char('t') => self.cycle_theme(),
                KeyCode::Char('s') => self.cycle_score_format(),
                KeyCode::Char('c') => self.toggle_adaptive_cover_accent(),
                KeyCode::Char('b') => self.cycle_terminal_tint(),
                KeyCode::Char('T') => self.toggle_transparent_background(),
                KeyCode::Char('n') => {
                    self.modal = ActiveModal::NotificationSettings;
                    Vec::new()
                },
                KeyCode::Char('r') => vec![AppCommand::ReloadConfig],
                _ => Vec::new(),
            },
            ActiveModal::NotificationSettings => {
                let on_off = |b: bool| if b { "On" } else { "Off" };
                let cfg = &mut self.app_config.notifications;
                let toast_msg = match key.code {
                    KeyCode::Esc | KeyCode::Char('q') | KeyCode::Backspace => {
                        self.modal = ActiveModal::Help;
                        return Vec::new();
                    },
                    KeyCode::Char('e' | ' ') | KeyCode::Enter => {
                        cfg.enabled = !cfg.enabled;
                        format!("Notifications: {}", on_off(cfg.enabled))
                    },
                    KeyCode::Char('p') => {
                        cfg.protocol = cfg.protocol.next();
                        format!("Delivery method: {}", cfg.protocol.display_name())
                    },
                    KeyCode::Char('a') => {
                        cfg.local_airing = !cfg.local_airing;
                        format!("New episode alerts: {}", on_off(cfg.local_airing))
                    },
                    KeyCode::Char('l') => {
                        cfg.airing_lists = cfg.airing_lists.next();
                        format!("Track airing from: {}", cfg.airing_lists.display_name())
                    },
                    KeyCode::Char('A') => {
                        cfg.anilist_account = !cfg.anilist_account;
                        format!("AniList inbox alerts: {}", on_off(cfg.anilist_account))
                    },
                    KeyCode::Char('i') => {
                        cfg.poll_interval_mins = cfg.next_poll_interval_mins();
                        format!("Check AniList every: {} min", cfg.poll_interval_mins)
                    },
                    KeyCode::Char('u') => {
                        cfg.only_when_unfocused = !cfg.only_when_unfocused;
                        format!("Only when unfocused: {}", on_off(cfg.only_when_unfocused))
                    },
                    KeyCode::Char('t') => return vec![AppCommand::SendTestNotification],
                    _ => return Vec::new(),
                };
                self.set_toast(toast_msg, ToastLevel::Success);
                vec![AppCommand::SaveAppConfig(self.app_config.clone())]
            },
            ActiveModal::StatusPicker { selected } => {
                if let Some(next) = step_picker_key(selected, count, key.code) {
                    self.modal = ActiveModal::StatusPicker { selected: next };
                    return Vec::new();
                }
                match key.code {
                    KeyCode::Esc | KeyCode::Char('q') => {
                        self.close_modal();
                        Vec::new()
                    },
                    KeyCode::Enter => {
                        self.close_modal();
                        self.confirm_status_picker(selected)
                    },
                    _ => Vec::new(),
                }
            },
            ActiveModal::RatingPicker { selected } => {
                let format = self.effective_score_format();
                self.handle_rating_modal_key(key, format, selected)
            },
            ActiveModal::SortPicker { selected } => {
                if let Some(next) = step_picker_key(selected, count, key.code) {
                    self.modal = ActiveModal::SortPicker { selected: next };
                    return Vec::new();
                }
                match key.code {
                    KeyCode::Esc | KeyCode::Char('q' | 's') => {
                        self.close_modal();
                        Vec::new()
                    },
                    KeyCode::Char('r' | ' ') => {
                        self.apply_sort(self.sort_field, self.sort_direction.toggle())
                    },
                    KeyCode::Char(ch @ '1'..='5') => {
                        let idx = usize::from((ch as u8) - b'1');
                        self.close_modal();
                        self.confirm_sort_picker(idx)
                    },
                    KeyCode::Enter => {
                        self.close_modal();
                        self.confirm_sort_picker(selected)
                    },
                    _ => Vec::new(),
                }
            },
        }
    }

    fn confirm_sort_picker(&mut self, selected: usize) -> Vec<AppCommand> {
        let Some(field) = SortField::from_index(selected) else {
            return Vec::new();
        };
        let direction = if field == self.sort_field {
            self.sort_direction.toggle()
        } else {
            field.default_direction()
        };
        self.apply_sort(field, direction)
    }

    pub(super) fn apply_sort(
        &mut self,
        field: SortField,
        direction: SortDirection,
    ) -> Vec<AppCommand> {
        let prev_selected_id = self.selected_item().map(|item| item.id);
        self.sort_field = field;
        self.sort_direction = direction;
        self.app_config.sort_by = field;
        self.app_config.sort_order = direction;
        self.rebuild_visible_rows();
        if let Some(prev_id) = prev_selected_id {
            self.select_media_id_if_visible(prev_id);
        }
        self.set_toast(
            format!("Sorted by {} {}", field.short_label(), direction.arrow()),
            ToastLevel::Success,
        );
        let mut cmds = vec![AppCommand::SaveAppConfig(self.app_config.clone())];
        cmds.extend(self.ensure_covers_commands());
        cmds
    }

    fn handle_rating_modal_key(
        &mut self,
        key: KeyEvent,
        format: ScoreFormat,
        selected: usize,
    ) -> Vec<AppCommand> {
        let count = self.active_modal_options_count();
        if format.uses_choice_picker() {
            if let Some(next) = step_picker_key(selected, count, key.code) {
                self.modal = ActiveModal::RatingPicker { selected: next };
                return Vec::new();
            }
            return match key.code {
                KeyCode::Esc | KeyCode::Char('q') => {
                    self.close_modal();
                    Vec::new()
                },
                KeyCode::Char('c' | '0') => {
                    self.close_modal();
                    self.apply_score_update(ScoreUpdate::Clear)
                },
                KeyCode::Char(ch @ '1'..='5') if format == ScoreFormat::Point5 => {
                    let stars = (ch as u8) - b'0';
                    self.close_modal();
                    match ScoreFormat::point5_to_raw(stars) {
                        Some(raw) => self.apply_score_update(ScoreUpdate::Set(raw)),
                        None => Vec::new(),
                    }
                },
                KeyCode::Char(ch @ '1'..='3') if format == ScoreFormat::Point3 => {
                    let idx = usize::from((ch as u8) - b'1');
                    self.close_modal();
                    self.confirm_rating_choice(format, idx)
                },
                KeyCode::Enter => {
                    self.close_modal();
                    self.confirm_rating_choice(format, selected)
                },
                _ => Vec::new(),
            };
        }

        let keys = &self.app_config.keys;
        if KeymapConfig::matches(&keys.rate_step_up, key) {
            self.step_rating_input(format, 1);
            return Vec::new();
        }
        if KeymapConfig::matches(&keys.rate_step_down, key) {
            self.step_rating_input(format, -1);
            return Vec::new();
        }
        if KeymapConfig::matches(&keys.rate_page_up, key) {
            let step = if format == ScoreFormat::Point10 {
                2
            } else {
                10
            };
            self.step_rating_input(format, step);
            return Vec::new();
        }
        if KeymapConfig::matches(&keys.rate_page_down, key) {
            let step = if format == ScoreFormat::Point10 {
                -2
            } else {
                -10
            };
            self.step_rating_input(format, step);
            return Vec::new();
        }

        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.close_modal();
                Vec::new()
            },
            KeyCode::Char('c') => {
                self.close_modal();
                self.rating_input.clear();
                self.apply_score_update(ScoreUpdate::Clear)
            },
            KeyCode::Backspace => {
                self.rating_input.pop();
                self.clear_rating_input_on_edit = false;
                self.rating_input_error = None;
                Vec::new()
            },
            KeyCode::Char(ch)
                if ch.is_ascii_digit()
                    || (ch == '.'
                        && format == ScoreFormat::Point10Decimal
                        && (self.clear_rating_input_on_edit
                            || !self.rating_input.contains('.'))) =>
            {
                if self.clear_rating_input_on_edit {
                    self.rating_input.clear();
                    self.clear_rating_input_on_edit = false;
                }
                if self.rating_input.len() < 6 {
                    self.rating_input.push(ch);
                }
                self.rating_input_error = None;
                Vec::new()
            },
            KeyCode::Enter => match format.parse_input(&self.rating_input) {
                Ok(update) => {
                    self.close_modal();
                    self.apply_score_update(update)
                },
                Err(msg) => {
                    self.rating_input_error = Some(msg.to_owned());
                    Vec::new()
                },
            },
            _ => Vec::new(),
        }
    }

    fn step_rating_input(&mut self, format: ScoreFormat, delta_steps: i8) {
        let current = if self.rating_input.trim().is_empty() {
            None
        } else {
            match format.parse_input(&self.rating_input) {
                Ok(ScoreUpdate::Set(raw)) => Some(raw),
                Ok(ScoreUpdate::Clear) => None,
                Err(_) => self.selected_item().and_then(|item| item.entry.score),
            }
        };

        match format.step_raw(current, delta_steps) {
            Some(next) => self.rating_input = format.format_input_initial(Some(next)),
            None => self.rating_input.clear(),
        }
        self.clear_rating_input_on_edit = false;
        self.rating_input_error = None;
    }

    pub(super) fn mutate_progress(&mut self, delta: i32) -> Vec<AppCommand> {
        let Some(&(status, idx)) = self.visible_rows.get(self.table_selected) else {
            return Vec::new();
        };
        let Some(item) = self.library.items_for_mut(status).get_mut(idx) else {
            return Vec::new();
        };

        let current = item.entry.progress;
        let next = if delta >= 0 {
            item.clamp_progress(current.saturating_add(delta as u32))
        } else {
            current.saturating_sub(delta.unsigned_abs())
        };

        if next == current {
            return Vec::new();
        }

        let media_id = item.id;
        item.entry.progress = next;

        let base_progress = *self
            .progress_rollback_base
            .entry(media_id)
            .or_insert(current);
        let seq = self.next_mutation_seq();
        self.active_mutations.insert(media_id, seq);

        vec![AppCommand::ScheduleProgress {
            media_id,
            progress: next,
            rollback: PendingRollback::Progress {
                previous_progress: base_progress,
                seq,
            },
        }]
    }

    fn confirm_status_picker(&mut self, selected: usize) -> Vec<AppCommand> {
        let catalog_media = if self.search_add.detail_open {
            self.search_add.detail_open = false;
            self.search_add.selected_media().cloned()
        } else if self.page == AppPage::Seasonals {
            self.selected_seasonal_item().cloned()
        } else {
            None
        };
        if let Some(media) = catalog_media {
            let target_mt = media.media_type;
            if selected == LibraryStatus::ALL.len() {
                let media_id = media.id;
                let Some(lib) = self.library_for_mut(target_mt) else {
                    return Vec::new();
                };
                let Some(entry_id) = lib.get(media_id).and_then(|item| item.entry.id) else {
                    self.set_toast(
                        "Cannot remove entry without list ID; try refreshing (R).".to_owned(),
                        ToastLevel::Warning,
                    );
                    return Vec::new();
                };
                let Some((previous_status, previous_index, mut removed_item)) =
                    lib.remove_item(media_id)
                else {
                    return Vec::new();
                };
                self.status_index[target_mt.index()].remove(&media_id);
                if let Some(base_progress) = self.progress_rollback_base.remove(&media_id) {
                    removed_item.entry.progress = base_progress;
                }
                let seq = self.next_mutation_seq();
                self.active_mutations.insert(media_id, seq);
                if self.media_type == target_mt {
                    self.rebuild_visible_rows();
                }
                return vec![AppCommand::DeleteEntry {
                    media_id,
                    entry_id,
                    rollback: PendingRollback::Delete {
                        media_type: target_mt,
                        previous_status,
                        previous_index,
                        item: Box::new(removed_item),
                        seq,
                    },
                }];
            }

            let Some(target_status) = LibraryStatus::from_index(selected) else {
                return Vec::new();
            };
            return self.add_catalog_media_to_status(&media, target_status, false);
        }

        let Some(&(bucket_status, idx)) = self.visible_rows.get(self.table_selected) else {
            return Vec::new();
        };
        let Some(item) = self.library.items_for(bucket_status).get(idx) else {
            return Vec::new();
        };
        let media_id = item.id;
        let current_entry = item.entry;
        let active_media_type = self.media_type;

        if selected == LibraryStatus::ALL.len() {
            let Some(entry_id) = current_entry.id else {
                self.set_toast(
                    "Cannot remove entry without list ID; try refreshing (R).".to_owned(),
                    ToastLevel::Warning,
                );
                return Vec::new();
            };

            let Some((previous_status, previous_index, mut removed_item)) =
                self.library.remove_item(media_id)
            else {
                return Vec::new();
            };
            self.status_index[active_media_type.index()].remove(&media_id);
            if let Some(base_progress) = self.progress_rollback_base.remove(&media_id) {
                removed_item.entry.progress = base_progress;
            }

            let seq = self.next_mutation_seq();
            self.active_mutations.insert(media_id, seq);
            self.description_scroll = 0;
            self.rebuild_visible_rows();

            let mut cmds = vec![AppCommand::DeleteEntry {
                media_id,
                entry_id,
                rollback: PendingRollback::Delete {
                    media_type: active_media_type,
                    previous_status,
                    previous_index,
                    item: Box::new(removed_item),
                    seq,
                },
            }];
            cmds.extend(self.ensure_covers_commands());
            return cmds;
        }

        let Some(target_status) = LibraryStatus::from_index(selected) else {
            return Vec::new();
        };
        if target_status == current_entry.status {
            return Vec::new();
        }

        self.move_existing_entry_status(active_media_type, media_id, bucket_status, target_status)
    }

    fn confirm_rating_choice(&mut self, format: ScoreFormat, selected: usize) -> Vec<AppCommand> {
        let update = match format {
            ScoreFormat::Point3 => {
                if selected == Point3Score::ALL.len() {
                    ScoreUpdate::Clear
                } else if let Some(&score) = Point3Score::ALL.get(selected) {
                    ScoreUpdate::Set(score.as_score_raw())
                } else {
                    return Vec::new();
                }
            },
            ScoreFormat::Point5 => match selected.cmp(&5) {
                std::cmp::Ordering::Equal => ScoreUpdate::Clear,
                std::cmp::Ordering::Less => {
                    let stars = 5u8.saturating_sub(selected as u8);
                    let Some(raw) = ScoreFormat::point5_to_raw(stars) else {
                        return Vec::new();
                    };
                    ScoreUpdate::Set(raw)
                },
                std::cmp::Ordering::Greater => return Vec::new(),
            },
            _ => return Vec::new(),
        };

        self.apply_score_update(update)
    }

    fn apply_score_update(&mut self, update: ScoreUpdate) -> Vec<AppCommand> {
        let Some(&(status, idx)) = self.visible_rows.get(self.table_selected) else {
            return Vec::new();
        };
        let Some(item) = self.library.items_for_mut(status).get_mut(idx) else {
            return Vec::new();
        };

        let next_score = match update {
            ScoreUpdate::Clear => None,
            ScoreUpdate::Set(score) => Some(score),
        };
        if next_score == item.entry.score {
            return Vec::new();
        }

        let media_id = item.id;
        let previous_score = item.entry.score;
        item.entry.score = next_score;

        let previous_progress = self.progress_rollback_base.remove(&media_id);
        let seq = self.next_mutation_seq();
        self.active_mutations.insert(media_id, seq);

        if self.sort_field == SortField::Score {
            self.rebuild_visible_rows();
            self.select_media_id_if_visible(media_id);
        }

        vec![AppCommand::SaveScore {
            media_id,
            score: update,
            rollback: PendingRollback::Score {
                previous_score,
                previous_progress,
                seq,
            },
        }]
    }

    fn handle_notes_modal_key(&mut self, key: KeyEvent) -> Vec<AppCommand> {
        let has_ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let has_alt = key.modifiers.contains(KeyModifiers::ALT);
        let has_shift = key.modifiers.contains(KeyModifiers::SHIFT);

        if has_ctrl {
            return match key.code {
                KeyCode::Char('s') => self.commit_notes(),
                KeyCode::Char('j') => {
                    self.notes_input.push('\n');
                    Vec::new()
                },
                KeyCode::Char('d' | 'u') => {
                    self.notes_input.clear();
                    Vec::new()
                },
                _ => Vec::new(),
            };
        }

        match key.code {
            KeyCode::Esc => {
                self.modal = ActiveModal::None;
                Vec::new()
            },
            KeyCode::Enter if has_shift || has_alt => {
                self.notes_input.push('\n');
                Vec::new()
            },
            KeyCode::Enter => self.commit_notes(),
            KeyCode::Backspace if !has_alt => {
                self.notes_input.pop();
                Vec::new()
            },
            KeyCode::Char(ch) if !has_alt => {
                self.notes_input.push(ch);
                Vec::new()
            },
            _ => Vec::new(),
        }
    }

    fn commit_notes(&mut self) -> Vec<AppCommand> {
        self.modal = ActiveModal::None;
        let next_notes = {
            let trimmed = self.notes_input.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_owned())
            }
        };

        let Some(media_id) = self.selected_item().map(|item| item.id) else {
            return Vec::new();
        };
        let Some(item) = self.library.get_mut(media_id) else {
            return Vec::new();
        };
        if item.notes == next_notes {
            return Vec::new();
        }

        let previous_notes = std::mem::replace(&mut item.notes, next_notes.clone());

        let seq = self.next_mutation_seq();
        self.active_mutations.insert(media_id, seq);

        let toast_msg = if next_notes.is_some() {
            "Saved note.".to_owned()
        } else {
            "Cleared note.".to_owned()
        };
        self.set_toast(toast_msg, ToastLevel::Success);

        vec![AppCommand::SaveNotes {
            media_id,
            notes: next_notes,
            rollback: PendingRollback::Notes {
                previous_notes,
                seq,
            },
        }]
    }
}
