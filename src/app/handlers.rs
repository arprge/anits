//! Keyboard, mouse, paste input handlers and library mutation actions for `AppState`.

use std::collections::HashMap;
use std::time::Instant;

use crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::Rect;

use crate::config::{
    ANILIST_OAUTH_PIN, DEFAULT_CLIENT_ID, KeymapConfig, ScoreFormatPreference, ThemePalette,
    oauth_url,
};
use crate::current_unix_secs;
use crate::domain::{
    AnimeSeason, LibraryCollection, LibraryStatus, MediaType, Point3Score, ScoreFormat,
    ScoreUpdate, SortDirection, SortField,
};

use super::{
    ActiveModal, AppCommand, AppPage, AppState, AuthField, AuthScreenState, FilterScope, FocusPane,
    MouseOutcome, PasteOutcome, PendingRollback, SEARCH_DEBOUNCE, Screen, SidebarItem, ToastLevel,
};

/// Maps non-ASCII characters from common non-Latin keyboard layouts (Cyrillic
/// ЙЦУКЕН, Greek, Hebrew) to their physical QWERTY equivalents for shortcut
/// dispatch. ASCII characters are never remapped.
pub(crate) fn non_latin_to_qwerty(ch: char) -> Option<char> {
    if ch.is_ascii() {
        return None;
    }
    match ch {
        // Cyrillic (Russian / Kazakh / Ukrainian ЙЦУКЕН) — lowercase
        'й' => Some('q'),
        'ц' => Some('w'),
        'у' => Some('e'),
        'к' => Some('r'),
        'е' => Some('t'),
        'н' => Some('y'),
        'г' => Some('u'),
        'ш' => Some('i'),
        'щ' => Some('o'),
        'з' => Some('p'),
        'х' => Some('['),
        'ъ' => Some(']'),
        'ф' => Some('a'),
        'ы' | 'і' => Some('s'),
        'в' => Some('d'),
        'а' => Some('f'),
        'п' => Some('g'),
        'р' => Some('h'),
        'о' => Some('j'),
        'л' => Some('k'),
        'д' => Some('l'),
        'ж' => Some(';'),
        'э' | 'є' => Some('\''),
        'я' => Some('z'),
        'ч' => Some('x'),
        'с' => Some('c'),
        'м' => Some('v'),
        'и' => Some('b'),
        'т' => Some('n'),
        'ь' => Some('m'),
        'б' => Some(','),
        'ю' => Some('.'),
        'ё' => Some('`'),
        // Cyrillic — uppercase
        'Й' => Some('Q'),
        'Ц' => Some('W'),
        'У' => Some('E'),
        'К' => Some('R'),
        'Е' => Some('T'),
        'Н' => Some('Y'),
        'Г' => Some('U'),
        'Ш' => Some('I'),
        'Щ' => Some('O'),
        'З' => Some('P'),
        'Х' => Some('{'),
        'Ъ' => Some('}'),
        'Ф' => Some('A'),
        'Ы' | 'І' => Some('S'),
        'В' => Some('D'),
        'А' => Some('F'),
        'П' => Some('G'),
        'Р' => Some('H'),
        'О' => Some('J'),
        'Л' => Some('K'),
        'Д' => Some('L'),
        'Ж' => Some(':'),
        'Э' | 'Є' => Some('"'),
        'Я' => Some('Z'),
        'Ч' => Some('X'),
        'С' => Some('C'),
        'М' => Some('V'),
        'И' => Some('B'),
        'Т' => Some('N'),
        'Ь' => Some('M'),
        'Б' => Some('<'),
        'Ю' => Some('>'),
        'Ё' => Some('~'),
        // Greek — lowercase
        'α' => Some('a'),
        'β' => Some('b'),
        'ψ' => Some('c'),
        'δ' => Some('d'),
        'ε' => Some('e'),
        'φ' => Some('f'),
        'γ' => Some('g'),
        'η' => Some('h'),
        'ι' => Some('i'),
        'ξ' => Some('j'),
        'κ' => Some('k'),
        'λ' => Some('l'),
        'μ' => Some('m'),
        'ν' => Some('n'),
        'ο' => Some('o'),
        'π' => Some('p'),
        'ρ' => Some('r'),
        'σ' => Some('s'),
        'τ' => Some('t'),
        'θ' => Some('u'),
        'ω' => Some('v'),
        'ς' => Some('w'),
        'χ' => Some('x'),
        'υ' => Some('y'),
        'ζ' => Some('z'),
        // Greek — uppercase
        'Α' => Some('A'),
        'Β' => Some('B'),
        'Ψ' => Some('C'),
        'Δ' => Some('D'),
        'Ε' => Some('E'),
        'Φ' => Some('F'),
        'Γ' => Some('G'),
        'Η' => Some('H'),
        'Ι' => Some('I'),
        'Ξ' => Some('J'),
        'Κ' => Some('K'),
        'Λ' => Some('L'),
        'Μ' => Some('M'),
        'Ν' => Some('N'),
        'Ο' => Some('O'),
        'Π' => Some('P'),
        'Ρ' => Some('R'),
        'Σ' => Some('S'),
        'Τ' => Some('T'),
        'Θ' => Some('U'),
        'Ω' => Some('V'),
        'Χ' => Some('X'),
        'Υ' => Some('Y'),
        'Ζ' => Some('Z'),
        // Hebrew (SI-1452)
        'ק' => Some('e'),
        'ר' => Some('r'),
        'א' => Some('t'),
        'ט' => Some('y'),
        'ו' => Some('u'),
        'ן' => Some('i'),
        'ם' => Some('o'),
        'פ' => Some('p'),
        'ש' => Some('a'),
        'ד' => Some('s'),
        'ג' => Some('d'),
        'כ' => Some('f'),
        'ע' => Some('g'),
        'י' => Some('h'),
        'ח' => Some('j'),
        'ל' => Some('k'),
        'ך' => Some('l'),
        'ז' => Some('z'),
        'ס' => Some('x'),
        'ב' => Some('c'),
        'ה' => Some('v'),
        'נ' => Some('b'),
        'מ' => Some('n'),
        'צ' => Some('m'),
        _ => None,
    }
}

fn normalize_shortcut_key(mut key: KeyEvent) -> KeyEvent {
    if let KeyCode::Char(ch) = key.code
        && let Some(mapped) = non_latin_to_qwerty(ch)
    {
        key.code = KeyCode::Char(mapped);
    }
    key
}

fn normalize_modifier_chord(key: KeyEvent) -> KeyEvent {
    if key
        .modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
    {
        normalize_shortcut_key(key)
    } else {
        key
    }
}

impl AppState {
    pub fn handle_key(&mut self, key: KeyEvent) -> Vec<AppCommand> {
        if key.kind != KeyEventKind::Press {
            return Vec::new();
        }

        let ctrl_key = normalize_modifier_chord(key);
        if ctrl_key.code == KeyCode::Char('c') && ctrl_key.modifiers.contains(KeyModifiers::CONTROL)
        {
            return vec![AppCommand::Quit];
        }

        match self.screen {
            Screen::Auth(_) => self.handle_auth_key(ctrl_key),
            Screen::Library => self.handle_library_key(key),
        }
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent) -> MouseOutcome {
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left)
            | MouseEventKind::ScrollDown
            | MouseEventKind::ScrollUp => {}
            _ => return MouseOutcome::ignored(),
        }

        match self.screen {
            Screen::Auth(_) => self.handle_auth_mouse(mouse),
            Screen::Library => self.handle_library_mouse(mouse),
        }
    }

    pub fn handle_paste(&mut self, text: &str) -> PasteOutcome {
        match self.screen {
            Screen::Auth(ref mut auth) => {
                if auth.submitting {
                    return PasteOutcome::default();
                }
                let cleaned: String = text.chars().filter(|&c| c != '\r' && c != '\n').collect();
                let trimmed = cleaned.trim();
                if trimmed.is_empty() {
                    return PasteOutcome::default();
                }
                match auth.focused {
                    AuthField::ClientId => {
                        auth.client_id.push_str(trimmed);
                        auth.error = None;
                        PasteOutcome {
                            changed: true,
                            commands: Vec::new(),
                        }
                    }
                    AuthField::Token | AuthField::OpenUrl | AuthField::Submit => {
                        auth.focused = AuthField::Token;
                        auth.token.push_str(trimmed);
                        auth.error = None;
                        PasteOutcome {
                            changed: true,
                            commands: Vec::new(),
                        }
                    }
                }
            }
            Screen::Library => {
                if self.modal == ActiveModal::NotesEditor {
                    let sanitized = text.replace("\r\n", "\n").replace('\r', "\n");
                    if sanitized.is_empty() {
                        return PasteOutcome::default();
                    }
                    self.notes_input.push_str(&sanitized);
                    return PasteOutcome {
                        changed: true,
                        commands: Vec::new(),
                    };
                }
                if self.modal == ActiveModal::SearchAdd {
                    let sanitized = text.replace("\r\n", " ").replace(['\r', '\n'], " ");
                    let trimmed = sanitized.trim();
                    if trimmed.is_empty() {
                        return PasteOutcome::default();
                    }
                    self.search_add.query.push_str(trimmed);
                    self.search_add.error = None;
                    if self.search_add.query.trim().len() >= 2 {
                        self.search_add.debounce_deadline = Some(Instant::now() + SEARCH_DEBOUNCE);
                    }
                    return PasteOutcome {
                        changed: true,
                        commands: Vec::new(),
                    };
                }
                if self.modal != ActiveModal::None {
                    return PasteOutcome::default();
                }
                let sanitized = text.replace("\r\n", " ").replace(['\r', '\n'], " ");
                if sanitized.is_empty() {
                    return PasteOutcome::default();
                }
                match self.page {
                    AppPage::Library => {
                        if !self.filter_active {
                            return PasteOutcome::default();
                        }
                        self.filter_query.push_str(&sanitized);
                        self.description_scroll = 0;
                        self.rebuild_visible_rows();
                        PasteOutcome {
                            changed: true,
                            commands: self.ensure_covers_commands(),
                        }
                    }
                    AppPage::Seasonals => {
                        if !self.seasonals.filter_active {
                            return PasteOutcome::default();
                        }
                        self.seasonals.filter_query.push_str(&sanitized);
                        self.seasonals.description_scroll = 0;
                        self.rebuild_seasonal_visible_rows();
                        PasteOutcome {
                            changed: true,
                            commands: self.ensure_seasonal_covers_commands(),
                        }
                    }
                }
            }
        }
    }

    fn handle_auth_key(&mut self, key: KeyEvent) -> Vec<AppCommand> {
        let Screen::Auth(ref mut auth) = self.screen else {
            return Vec::new();
        };

        if auth.submitting {
            return Vec::new();
        }

        let has_ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let has_alt = key.modifiers.contains(KeyModifiers::ALT);

        if has_ctrl && key.code == KeyCode::Char('o') {
            return open_auth_url(auth);
        }
        if has_ctrl && key.code == KeyCode::Char('e') {
            auth.show_custom_client_id = !auth.show_custom_client_id;
            auth.error = None;
            if auth.show_custom_client_id {
                auth.focused = AuthField::ClientId;
            } else {
                if auth.client_id.trim().is_empty() {
                    auth.client_id = DEFAULT_CLIENT_ID.to_owned();
                }
                if auth.focused == AuthField::ClientId {
                    auth.focused = AuthField::OpenUrl;
                }
            }
            return Vec::new();
        }
        if has_ctrl && key.code == KeyCode::Char('u') {
            match auth.focused {
                AuthField::ClientId => {
                    auth.client_id.clear();
                    auth.error = None;
                }
                AuthField::Token => {
                    auth.token.clear();
                    auth.error = None;
                }
                AuthField::OpenUrl | AuthField::Submit => {}
            }
            return Vec::new();
        }

        match key.code {
            KeyCode::Tab | KeyCode::Down => {
                auth.focused = auth.focused.next(auth.show_custom_client_id);
                Vec::new()
            }
            KeyCode::BackTab | KeyCode::Up => {
                auth.focused = auth.focused.prev(auth.show_custom_client_id);
                Vec::new()
            }
            KeyCode::Esc => vec![AppCommand::Quit],
            KeyCode::Enter => match auth.focused {
                AuthField::ClientId => {
                    auth.focused = auth.focused.next(auth.show_custom_client_id);
                    Vec::new()
                }
                AuthField::OpenUrl => open_auth_url(auth),
                AuthField::Token => {
                    if !auth.client_id.trim().is_empty() && !auth.token.trim().is_empty() {
                        submit_auth_form(auth)
                    } else {
                        auth.focused = auth.focused.next(auth.show_custom_client_id);
                        Vec::new()
                    }
                }
                AuthField::Submit => submit_auth_form(auth),
            },
            KeyCode::Backspace => {
                match auth.focused {
                    AuthField::ClientId => {
                        auth.client_id.pop();
                        auth.error = None;
                    }
                    AuthField::Token => {
                        auth.token.pop();
                        auth.error = None;
                    }
                    AuthField::OpenUrl | AuthField::Submit => {}
                }
                Vec::new()
            }
            KeyCode::Char(ch) if !has_ctrl && !has_alt => match auth.focused {
                AuthField::ClientId => {
                    auth.client_id.push(ch);
                    auth.error = None;
                    Vec::new()
                }
                AuthField::Token => {
                    auth.token.push(ch);
                    auth.error = None;
                    Vec::new()
                }
                AuthField::OpenUrl | AuthField::Submit => {
                    if ch == 'q' {
                        vec![AppCommand::Quit]
                    } else {
                        Vec::new()
                    }
                }
            },
            _ => Vec::new(),
        }
    }

    fn handle_auth_mouse(&mut self, mouse: MouseEvent) -> MouseOutcome {
        if !matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
            return MouseOutcome::ignored();
        }
        let layout = self.layout;
        let Screen::Auth(ref mut auth) = self.screen else {
            return MouseOutcome::ignored();
        };
        if auth.submitting {
            return MouseOutcome::ignored();
        }

        let (col, row) = (mouse.column, mouse.row);
        if auth.show_custom_client_id && rect_contains(layout.auth_client_id, col, row) {
            if auth.focused != AuthField::ClientId {
                auth.focused = AuthField::ClientId;
                return MouseOutcome::redraw();
            }
            return MouseOutcome::ignored();
        }
        if rect_contains(layout.auth_token, col, row) {
            if auth.focused != AuthField::Token {
                auth.focused = AuthField::Token;
                return MouseOutcome::redraw();
            }
            return MouseOutcome::ignored();
        }
        if rect_contains(layout.auth_open_url, col, row) {
            auth.focused = AuthField::OpenUrl;
            return MouseOutcome::with_commands(open_auth_url(auth));
        }
        if rect_contains(layout.auth_submit, col, row) {
            auth.focused = AuthField::Submit;
            return MouseOutcome::with_commands(submit_auth_form(auth));
        }
        MouseOutcome::ignored()
    }

    fn handle_library_mouse(&mut self, mouse: MouseEvent) -> MouseOutcome {
        if self.modal != ActiveModal::None {
            return self.handle_modal_mouse(mouse);
        }

        if self.page == AppPage::Seasonals {
            return self.handle_seasonals_mouse(mouse);
        }

        let (col, row) = (mouse.column, mouse.row);
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if rect_contains(self.layout.seasonals_toggle, col, row) {
                    return MouseOutcome::with_commands(self.open_seasonals());
                }

                if rect_contains(self.layout.media_toggle, col, row) {
                    return MouseOutcome::with_commands(self.toggle_media_type());
                }

                if rect_contains(self.layout.filter_bar, col, row) {
                    if !self.filter_active {
                        self.filter_active = true;
                        return MouseOutcome::redraw();
                    }
                    return MouseOutcome::ignored();
                }

                let mut changed = false;
                if self.filter_active {
                    self.filter_active = false;
                    changed = true;
                }

                for &(rect, item) in self.layout.compact_tabs.iter().flatten() {
                    if rect_contains(rect, col, row) {
                        return match item {
                            SidebarItem::Status(status) => {
                                self.focus = FocusPane::Table;
                                MouseOutcome::with_commands(self.switch_active_status(status))
                            }
                            SidebarItem::LogOut => {
                                MouseOutcome::with_commands(self.perform_logout())
                            }
                        };
                    }
                }

                if rect_contains(self.layout.sidebar_lists, col, row) {
                    let idx = usize::from(row - self.layout.sidebar_lists.y);
                    if let Some(status) = LibraryStatus::from_index(idx) {
                        self.focus = FocusPane::Table;
                        return MouseOutcome::with_commands(self.switch_active_status(status));
                    }
                }

                if rect_contains(self.layout.sidebar_logout, col, row) {
                    let logout_idx = SidebarItem::ALL.len().saturating_sub(1);
                    if self.focus == FocusPane::Sidebar && self.sidebar_index == logout_idx {
                        return MouseOutcome::with_commands(self.perform_logout());
                    }
                    self.focus = FocusPane::Sidebar;
                    self.sidebar_index = logout_idx;
                    return MouseOutcome::redraw();
                }

                if rect_contains(self.layout.sidebar_pane, col, row) {
                    if self.focus != FocusPane::Sidebar {
                        self.focus = FocusPane::Sidebar;
                        changed = true;
                    }
                    return MouseOutcome {
                        changed,
                        commands: Vec::new(),
                    };
                }

                for &(rect, abs_idx) in self.layout.grid_cards.iter().flatten() {
                    if rect_contains(rect, col, row) {
                        if self.seasonals.focus != FocusPane::Table {
                            self.seasonals.focus = FocusPane::Table;
                            changed = true;
                        }
                        if abs_idx < self.seasonals.visible_indices.len()
                            && self.seasonals.selected != abs_idx
                        {
                            self.seasonals.selected = abs_idx;
                            self.seasonals.description_scroll = 0;
                            return MouseOutcome::with_commands(
                                self.ensure_seasonal_covers_commands(),
                            );
                        }
                        return MouseOutcome {
                            changed,
                            commands: Vec::new(),
                        };
                    }
                }

                if rect_contains(self.layout.table_rows_area, col, row) {
                    if self.focus != FocusPane::Table {
                        self.focus = FocusPane::Table;
                        changed = true;
                    }
                    let target_idx =
                        self.table_offset + usize::from(row - self.layout.table_rows_area.y);
                    if target_idx < self.visible_rows.len() && self.table_selected != target_idx {
                        self.table_selected = target_idx;
                        self.description_scroll = 0;
                        return MouseOutcome::with_commands(self.ensure_covers_commands());
                    }
                    return MouseOutcome {
                        changed,
                        commands: Vec::new(),
                    };
                }

                if rect_contains(self.layout.table_pane, col, row) {
                    if self.focus != FocusPane::Table {
                        self.focus = FocusPane::Table;
                        changed = true;
                    }
                    return MouseOutcome {
                        changed,
                        commands: Vec::new(),
                    };
                }

                if rect_contains(self.layout.details_pane, col, row) {
                    if self.focus != FocusPane::Details {
                        self.focus = FocusPane::Details;
                        changed = true;
                    }
                    return MouseOutcome {
                        changed,
                        commands: Vec::new(),
                    };
                }

                MouseOutcome {
                    changed,
                    commands: Vec::new(),
                }
            }
            MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
                let down = matches!(mouse.kind, MouseEventKind::ScrollDown);
                if rect_contains(self.layout.details_pane, col, row) {
                    if self.selected_item().is_none() {
                        return MouseOutcome::ignored();
                    }
                    let next = if down {
                        self.description_scroll.saturating_add(1)
                    } else {
                        self.description_scroll.saturating_sub(1)
                    };
                    if next != self.description_scroll {
                        self.description_scroll = next;
                        return MouseOutcome::redraw();
                    }
                    return MouseOutcome::ignored();
                }

                if rect_contains(self.layout.table_pane, col, row) {
                    if self.visible_rows.is_empty() {
                        return MouseOutcome::ignored();
                    }
                    let next = if down {
                        (self.table_selected + 1).min(self.visible_rows.len() - 1)
                    } else {
                        self.table_selected.saturating_sub(1)
                    };
                    if next != self.table_selected {
                        self.table_selected = next;
                        self.description_scroll = 0;
                        return MouseOutcome::with_commands(self.ensure_covers_commands());
                    }
                    return MouseOutcome::ignored();
                }

                if rect_contains(self.layout.sidebar_pane, col, row) {
                    let cur_idx = self.active_status.index();
                    let next_idx = if down {
                        (cur_idx + 1).min(LibraryStatus::ALL.len() - 1)
                    } else {
                        cur_idx.saturating_sub(1)
                    };
                    if next_idx != cur_idx
                        && let Some(status) = LibraryStatus::from_index(next_idx)
                    {
                        return MouseOutcome::with_commands(self.switch_active_status(status));
                    }
                }

                MouseOutcome::ignored()
            }
            _ => MouseOutcome::ignored(),
        }
    }

    fn handle_modal_mouse(&mut self, mouse: MouseEvent) -> MouseOutcome {
        let (col, row) = (mouse.column, mouse.row);
        let count = self.active_modal_options_count();

        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if !rect_contains(self.layout.modal_popup, col, row) {
                    self.modal = ActiveModal::None;
                    self.notes_input.clear();
                    self.rating_input_error = None;
                    return MouseOutcome::redraw();
                }

                match self.modal {
                    ActiveModal::None
                    | ActiveModal::NotesEditor
                    | ActiveModal::MediaDetail { .. } => MouseOutcome::ignored(),
                    ActiveModal::Help => {
                        if rect_contains(self.layout.help_theme_row, col, row) {
                            return MouseOutcome::with_commands(self.cycle_theme());
                        }
                        if rect_contains(self.layout.help_rating_row, col, row) {
                            return MouseOutcome::with_commands(self.cycle_score_format());
                        }
                        if rect_contains(self.layout.help_accent_row, col, row) {
                            return MouseOutcome::with_commands(
                                self.toggle_adaptive_cover_accent(),
                            );
                        }
                        if rect_contains(self.layout.help_reload_row, col, row) {
                            return MouseOutcome::with_commands(vec![AppCommand::ReloadConfig]);
                        }
                        MouseOutcome::ignored()
                    }
                    ActiveModal::StatusPicker { .. } => {
                        if rect_contains(self.layout.modal_list_area, col, row) {
                            let idx = usize::from(row - self.layout.modal_list_area.y);
                            if idx < count {
                                self.modal = ActiveModal::None;
                                self.notes_input.clear();
                                return MouseOutcome::with_commands(
                                    self.confirm_status_picker(idx),
                                );
                            }
                        }
                        MouseOutcome::ignored()
                    }
                    ActiveModal::SortPicker { .. } => {
                        if rect_contains(self.layout.modal_list_area, col, row) {
                            let idx = usize::from(row - self.layout.modal_list_area.y);
                            if idx < count {
                                self.modal = ActiveModal::None;
                                self.notes_input.clear();
                                return MouseOutcome::with_commands(self.confirm_sort_picker(idx));
                            }
                        }
                        MouseOutcome::ignored()
                    }
                    ActiveModal::SearchAdd => {
                        if rect_contains(self.layout.search_add_media_toggle, col, row) {
                            return MouseOutcome::with_commands(
                                self.toggle_search_add_media_type(),
                            );
                        }
                        if let Some(idx) = self
                            .layout
                            .search_add_rows
                            .iter()
                            .flatten()
                            .find_map(|&(rect, idx)| rect_contains(rect, col, row).then_some(idx))
                            && idx < self.search_add.results.len()
                        {
                            if self.search_add.selected == idx {
                                if let Some(media) = self.search_add.results.get(idx).cloned() {
                                    return MouseOutcome::with_commands(
                                        self.add_catalog_media_to_status(
                                            media,
                                            LibraryStatus::Planning,
                                            true,
                                        ),
                                    );
                                }
                            } else {
                                self.search_add.selected = idx;
                                return MouseOutcome::redraw();
                            }
                        }
                        MouseOutcome::ignored()
                    }
                    ActiveModal::RatingPicker { .. } => {
                        let format = self.effective_score_format();
                        if format.uses_choice_picker()
                            && rect_contains(self.layout.modal_list_area, col, row)
                        {
                            let idx = usize::from(row - self.layout.modal_list_area.y);
                            if idx < count {
                                self.modal = ActiveModal::None;
                                self.notes_input.clear();
                                return MouseOutcome::with_commands(
                                    self.confirm_rating_choice(format, idx),
                                );
                            }
                        }
                        MouseOutcome::ignored()
                    }
                }
            }
            MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
                let down = matches!(mouse.kind, MouseEventKind::ScrollDown);
                match self.modal {
                    ActiveModal::StatusPicker { selected } if count > 0 => {
                        let next = if down {
                            (selected + 1).min(count - 1)
                        } else {
                            selected.saturating_sub(1)
                        };
                        if next != selected {
                            self.modal = ActiveModal::StatusPicker { selected: next };
                            return MouseOutcome::redraw();
                        }
                        MouseOutcome::ignored()
                    }
                    ActiveModal::SortPicker { selected } if count > 0 => {
                        let next = if down {
                            (selected + 1).min(count - 1)
                        } else {
                            selected.saturating_sub(1)
                        };
                        if next != selected {
                            self.modal = ActiveModal::SortPicker { selected: next };
                            return MouseOutcome::redraw();
                        }
                        MouseOutcome::ignored()
                    }
                    ActiveModal::RatingPicker { selected } => {
                        let format = self.effective_score_format();
                        if format.uses_choice_picker() {
                            if count > 0 {
                                let next = if down {
                                    (selected + 1).min(count - 1)
                                } else {
                                    selected.saturating_sub(1)
                                };
                                if next != selected {
                                    self.modal = ActiveModal::RatingPicker { selected: next };
                                    return MouseOutcome::redraw();
                                }
                            }
                            MouseOutcome::ignored()
                        } else {
                            self.step_rating_input(format, if down { -1 } else { 1 });
                            MouseOutcome::redraw()
                        }
                    }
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
                    }
                    ActiveModal::SearchAdd if count > 0 => {
                        let next = if down {
                            (self.search_add.selected + 1).min(count - 1)
                        } else {
                            self.search_add.selected.saturating_sub(1)
                        };
                        if next != self.search_add.selected {
                            self.search_add.selected = next;
                            return MouseOutcome::redraw();
                        }
                        MouseOutcome::ignored()
                    }
                    _ => MouseOutcome::ignored(),
                }
            }
            _ => MouseOutcome::ignored(),
        }
    }

    fn handle_library_key(&mut self, key: KeyEvent) -> Vec<AppCommand> {
        if self.modal != ActiveModal::None {
            return self.handle_modal_key(key);
        }

        if self.page == AppPage::Seasonals {
            if self.seasonals.filter_active {
                return self.handle_seasonals_filter_key(normalize_modifier_chord(key));
            }
            return self.handle_seasonals_key(normalize_shortcut_key(key));
        }

        if self.filter_active {
            return self.handle_filter_key(normalize_modifier_chord(key));
        }

        let key = normalize_shortcut_key(key);
        let keys = &self.app_config.keys;

        if KeymapConfig::matches(&keys.quit, key) {
            return vec![AppCommand::Quit];
        }
        if KeymapConfig::matches(&keys.help, key) {
            self.modal = ActiveModal::Help;
            return Vec::new();
        }
        if KeymapConfig::matches(&keys.focus_next, key) {
            self.focus = self.next_visible_focus(true);
            return Vec::new();
        }
        if KeymapConfig::matches(&keys.focus_prev, key) {
            self.focus = self.next_visible_focus(false);
            return Vec::new();
        }
        if KeymapConfig::matches(&keys.toggle_all_lists, key) {
            self.filter_scope = self.filter_scope.toggle();
            self.description_scroll = 0;
            self.rebuild_visible_rows();
            return self.ensure_covers_commands();
        }
        if KeymapConfig::matches(&keys.half_page_down, key) {
            return self.scroll_library_half_page(true);
        }
        if KeymapConfig::matches(&keys.half_page_up, key) {
            return self.scroll_library_half_page(false);
        }
        if KeymapConfig::matches(&keys.toggle_media, key) {
            return self.toggle_media_type();
        }
        if KeymapConfig::matches(&keys.toggle_browse, key) {
            return self.open_seasonals();
        }
        if KeymapConfig::matches(&keys.search_add, key) {
            self.open_search_add();
            return Vec::new();
        }
        if KeymapConfig::matches(&keys.refresh, key) {
            if self.username.is_some() && !self.syncing {
                self.syncing = true;
                return vec![AppCommand::FetchLibrary(self.media_type)];
            }
            return Vec::new();
        }
        if KeymapConfig::matches(&keys.search, key) {
            self.filter_active = true;
            return Vec::new();
        }
        if KeymapConfig::matches(&keys.sort, key) {
            self.modal = ActiveModal::SortPicker {
                selected: self.sort_field.index(),
            };
            return Vec::new();
        }
        if KeymapConfig::matches(&keys.sort_reverse, key) {
            return self.apply_sort(self.sort_field, self.sort_direction.toggle());
        }
        if KeymapConfig::matches(&keys.progress_inc, key) {
            return self.mutate_progress(1);
        }
        if KeymapConfig::matches(&keys.progress_dec, key) {
            return self.mutate_progress(-1);
        }
        if KeymapConfig::matches(&keys.status_picker, key) {
            if let Some(item) = self.selected_item() {
                self.modal = ActiveModal::StatusPicker {
                    selected: item.entry.status.index(),
                };
            }
            return Vec::new();
        }
        if KeymapConfig::matches(&keys.rate, key) {
            if let Some(item) = self.selected_item() {
                let format = self.effective_score_format();
                match format {
                    ScoreFormat::Point3 => {
                        let selected = item
                            .entry
                            .score
                            .map(Point3Score::from_score_raw)
                            .and_then(|score| Point3Score::ALL.iter().position(|&s| s == score))
                            .unwrap_or(0);
                        self.modal = ActiveModal::RatingPicker { selected };
                    }
                    ScoreFormat::Point5 => {
                        let selected = item.entry.score.map_or(0, |raw| {
                            usize::from(5u8.saturating_sub(ScoreFormat::raw_to_point5(raw)))
                        });
                        self.modal = ActiveModal::RatingPicker { selected };
                    }
                    ScoreFormat::Point10Decimal | ScoreFormat::Point10 | ScoreFormat::Point100 => {
                        self.rating_input = format.format_input_initial(item.entry.score);
                        self.rating_input_error = None;
                        self.clear_rating_input_on_edit = true;
                        self.modal = ActiveModal::RatingPicker { selected: 0 };
                    }
                }
            }
            return Vec::new();
        }
        if KeymapConfig::matches(&keys.notes, key) {
            if let Some(item) = self.selected_item() {
                self.notes_input = item.notes.clone().unwrap_or_default();
                self.modal = ActiveModal::NotesEditor;
            }
            return Vec::new();
        }
        if KeymapConfig::matches(&keys.open_url, key) {
            if let Some(url) = self.selected_site_url() {
                return vec![AppCommand::OpenUrl(url)];
            }
            return Vec::new();
        }
        if KeymapConfig::matches(&keys.copy_url, key) {
            if let Some(url) = self.selected_site_url() {
                return vec![AppCommand::CopyUrl(url)];
            }
            return Vec::new();
        }
        if KeymapConfig::matches(&keys.scroll_details_down, key) {
            if self.selected_item().is_some() {
                let step = if key.code == KeyCode::PageDown { 5 } else { 1 };
                self.description_scroll = self.description_scroll.saturating_add(step);
            }
            return Vec::new();
        }
        if KeymapConfig::matches(&keys.scroll_details_up, key) {
            if self.selected_item().is_some() {
                let step = if key.code == KeyCode::PageUp { 5 } else { 1 };
                self.description_scroll = self.description_scroll.saturating_sub(step);
            }
            return Vec::new();
        }

        let has_ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let has_alt = key.modifiers.contains(KeyModifiers::ALT);
        if !has_ctrl && !has_alt {
            match key.code {
                KeyCode::Esc => {
                    if !self.filter_query.is_empty() {
                        self.filter_query.clear();
                        self.description_scroll = 0;
                        self.rebuild_visible_rows();
                        return self.ensure_covers_commands();
                    }
                    return Vec::new();
                }
                KeyCode::Char(c @ '1'..='6') => {
                    let idx = (c as usize) - ('1' as usize);
                    if let Some(status) = LibraryStatus::from_index(idx) {
                        return self.switch_active_status(status);
                    }
                    return Vec::new();
                }
                _ => {}
            }
        }

        self.handle_focused_pane_key(key)
    }

    fn scroll_library_half_page(&mut self, down: bool) -> Vec<AppCommand> {
        const STEP: usize = 10;
        match self.focus {
            FocusPane::Details => {
                if self.selected_item().is_some() {
                    self.description_scroll = if down {
                        self.description_scroll.saturating_add(5)
                    } else {
                        self.description_scroll.saturating_sub(5)
                    };
                }
                Vec::new()
            }
            FocusPane::Table | FocusPane::Sidebar => {
                let len = self.visible_rows.len();
                if len == 0 {
                    return Vec::new();
                }
                let next = if down {
                    (self.table_selected + STEP).min(len - 1)
                } else {
                    self.table_selected.saturating_sub(STEP)
                };
                if next != self.table_selected {
                    self.table_selected = next;
                    self.description_scroll = 0;
                    return self.ensure_covers_commands();
                }
                Vec::new()
            }
        }
    }

    fn handle_focused_pane_key(&mut self, key: KeyEvent) -> Vec<AppCommand> {
        let keys = &self.app_config.keys;
        let is_down = KeymapConfig::matches(&keys.move_down, key);
        let is_up = KeymapConfig::matches(&keys.move_up, key);
        let is_top = KeymapConfig::matches(&keys.top, key);
        let is_bottom = KeymapConfig::matches(&keys.bottom, key);

        match self.focus {
            FocusPane::Sidebar => {
                if is_down {
                    let max_idx = SidebarItem::ALL.len().saturating_sub(1);
                    if self.sidebar_index < max_idx {
                        self.sidebar_index += 1;
                        if let Some(SidebarItem::Status(status)) =
                            SidebarItem::ALL.get(self.sidebar_index).copied()
                        {
                            return self.switch_active_status(status);
                        }
                    }
                    Vec::new()
                } else if is_up {
                    if self.sidebar_index > 0 {
                        self.sidebar_index -= 1;
                        if let Some(SidebarItem::Status(status)) =
                            SidebarItem::ALL.get(self.sidebar_index).copied()
                        {
                            return self.switch_active_status(status);
                        }
                    }
                    Vec::new()
                } else if is_top {
                    self.sidebar_index = 0;
                    if let Some(SidebarItem::Status(status)) =
                        SidebarItem::ALL.get(self.sidebar_index).copied()
                    {
                        return self.switch_active_status(status);
                    }
                    Vec::new()
                } else if is_bottom {
                    self.sidebar_index = SidebarItem::ALL.len().saturating_sub(1);
                    Vec::new()
                } else if matches!(key.code, KeyCode::Enter | KeyCode::Char(' ')) {
                    match SidebarItem::ALL.get(self.sidebar_index).copied() {
                        Some(SidebarItem::Status(status)) => {
                            self.focus = FocusPane::Table;
                            self.switch_active_status(status)
                        }
                        Some(SidebarItem::LogOut) => self.perform_logout(),
                        None => Vec::new(),
                    }
                } else {
                    Vec::new()
                }
            }
            FocusPane::Table => {
                if is_down {
                    if self.table_selected + 1 < self.visible_rows.len() {
                        self.table_selected += 1;
                        self.description_scroll = 0;
                        return self.ensure_covers_commands();
                    }
                    Vec::new()
                } else if is_up {
                    if self.table_selected > 0 {
                        self.table_selected -= 1;
                        self.description_scroll = 0;
                        return self.ensure_covers_commands();
                    }
                    Vec::new()
                } else if is_top {
                    if !self.visible_rows.is_empty() && self.table_selected != 0 {
                        self.table_selected = 0;
                        self.table_offset = 0;
                        self.description_scroll = 0;
                        return self.ensure_covers_commands();
                    }
                    Vec::new()
                } else if is_bottom {
                    if let Some(last) = self.visible_rows.len().checked_sub(1)
                        && self.table_selected != last
                    {
                        self.table_selected = last;
                        self.description_scroll = 0;
                        return self.ensure_covers_commands();
                    }
                    Vec::new()
                } else if key.code == KeyCode::Enter {
                    if self.selected_item().is_some() && self.is_pane_visible(FocusPane::Details) {
                        self.focus = FocusPane::Details;
                    }
                    Vec::new()
                } else {
                    Vec::new()
                }
            }
            FocusPane::Details => {
                if is_down {
                    self.description_scroll = self.description_scroll.saturating_add(1);
                } else if is_up {
                    self.description_scroll = self.description_scroll.saturating_sub(1);
                } else if is_top {
                    self.description_scroll = 0;
                }
                Vec::new()
            }
        }
    }

    fn handle_filter_key(&mut self, key: KeyEvent) -> Vec<AppCommand> {
        let has_ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let has_alt = key.modifiers.contains(KeyModifiers::ALT);

        if has_ctrl {
            return match key.code {
                KeyCode::Char('a') => {
                    self.filter_scope = self.filter_scope.toggle();
                    self.description_scroll = 0;
                    self.rebuild_visible_rows();
                    self.ensure_covers_commands()
                }
                KeyCode::Char('n') => {
                    self.filter_active = false;
                    self.focus = self.focus.next();
                    Vec::new()
                }
                KeyCode::Char('p') => {
                    self.filter_active = false;
                    self.focus = self.focus.prev();
                    Vec::new()
                }
                _ => Vec::new(),
            };
        }

        if has_alt {
            return Vec::new();
        }

        match key.code {
            KeyCode::Esc => {
                self.filter_query.clear();
                self.filter_active = false;
                self.description_scroll = 0;
                self.rebuild_visible_rows();
                self.ensure_covers_commands()
            }
            KeyCode::Enter => {
                self.filter_active = false;
                self.focus = FocusPane::Table;
                Vec::new()
            }
            KeyCode::Tab => {
                self.filter_active = false;
                self.focus = FocusPane::Table;
                Vec::new()
            }
            KeyCode::Backspace => {
                if self.filter_query.pop().is_some() {
                    self.description_scroll = 0;
                    self.rebuild_visible_rows();
                    return self.ensure_covers_commands();
                }
                Vec::new()
            }
            KeyCode::Char(ch) => {
                self.filter_query.push(ch);
                self.description_scroll = 0;
                self.rebuild_visible_rows();
                self.ensure_covers_commands()
            }
            _ => Vec::new(),
        }
    }

    fn handle_modal_key(&mut self, key: KeyEvent) -> Vec<AppCommand> {
        if self.modal == ActiveModal::NotesEditor {
            return self.handle_notes_modal_key(normalize_modifier_chord(key));
        }
        if self.modal == ActiveModal::SearchAdd {
            return self.handle_search_add_modal_key(normalize_modifier_chord(key));
        }

        let key = normalize_shortcut_key(key);
        let has_ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let has_alt = key.modifiers.contains(KeyModifiers::ALT);
        if has_ctrl || has_alt {
            return Vec::new();
        }

        let count = self.active_modal_options_count();

        match self.modal {
            ActiveModal::None | ActiveModal::NotesEditor | ActiveModal::SearchAdd => Vec::new(),
            ActiveModal::MediaDetail { scroll } => match key.code {
                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') | KeyCode::Char('i') => {
                    self.modal = ActiveModal::None;
                    Vec::new()
                }
                KeyCode::Char('j') | KeyCode::Down => {
                    self.modal = ActiveModal::MediaDetail {
                        scroll: scroll.saturating_add(1),
                    };
                    Vec::new()
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    self.modal = ActiveModal::MediaDetail {
                        scroll: scroll.saturating_sub(1),
                    };
                    Vec::new()
                }
                KeyCode::Char('g') | KeyCode::Home => {
                    self.modal = ActiveModal::MediaDetail { scroll: 0 };
                    Vec::new()
                }
                KeyCode::PageDown => {
                    self.modal = ActiveModal::MediaDetail {
                        scroll: scroll.saturating_add(5),
                    };
                    Vec::new()
                }
                KeyCode::PageUp => {
                    self.modal = ActiveModal::MediaDetail {
                        scroll: scroll.saturating_sub(5),
                    };
                    Vec::new()
                }
                KeyCode::Char('p') => {
                    self.modal = ActiveModal::None;
                    let Some(media) = self.selected_seasonal_item().cloned() else {
                        return Vec::new();
                    };
                    self.add_catalog_media_to_status(media, LibraryStatus::Planning, true)
                }
                KeyCode::Char('a') => {
                    if let Some(media) = self.selected_seasonal_item() {
                        let existing = self.library_status_for(media.media_type, media.id);
                        self.modal = ActiveModal::StatusPicker {
                            selected: existing
                                .map_or(LibraryStatus::Planning.index(), LibraryStatus::index),
                        };
                    } else {
                        self.modal = ActiveModal::None;
                    }
                    Vec::new()
                }
                KeyCode::Char('o') => {
                    if let Some(url) = self.selected_site_url() {
                        vec![AppCommand::OpenUrl(url)]
                    } else {
                        Vec::new()
                    }
                }
                KeyCode::Char('y') => {
                    if let Some(url) = self.selected_site_url() {
                        vec![AppCommand::CopyUrl(url)]
                    } else {
                        Vec::new()
                    }
                }
                _ => Vec::new(),
            },
            ActiveModal::Help => match key.code {
                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('?') | KeyCode::Enter => {
                    self.modal = ActiveModal::None;
                    self.notes_input.clear();
                    Vec::new()
                }
                KeyCode::Char('t') => self.cycle_theme(),
                KeyCode::Char('s') => self.cycle_score_format(),
                KeyCode::Char('c') => self.toggle_adaptive_cover_accent(),
                KeyCode::Char('r') => vec![AppCommand::ReloadConfig],
                _ => Vec::new(),
            },
            ActiveModal::StatusPicker { selected } => match key.code {
                KeyCode::Esc | KeyCode::Char('q') => {
                    self.modal = ActiveModal::None;
                    self.notes_input.clear();
                    Vec::new()
                }
                KeyCode::Char('j') | KeyCode::Down => {
                    if count > 0 {
                        self.modal = ActiveModal::StatusPicker {
                            selected: (selected + 1).min(count - 1),
                        };
                    }
                    Vec::new()
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    self.modal = ActiveModal::StatusPicker {
                        selected: selected.saturating_sub(1),
                    };
                    Vec::new()
                }
                KeyCode::Char('g') | KeyCode::Home => {
                    self.modal = ActiveModal::StatusPicker { selected: 0 };
                    Vec::new()
                }
                KeyCode::Char('G') | KeyCode::End => {
                    self.modal = ActiveModal::StatusPicker {
                        selected: count.saturating_sub(1),
                    };
                    Vec::new()
                }
                KeyCode::Enter => {
                    self.modal = ActiveModal::None;
                    self.notes_input.clear();
                    self.confirm_status_picker(selected)
                }
                _ => Vec::new(),
            },
            ActiveModal::RatingPicker { selected } => {
                let format = self.effective_score_format();
                self.handle_rating_modal_key(key, format, selected)
            }
            ActiveModal::SortPicker { selected } => match key.code {
                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('s') => {
                    self.modal = ActiveModal::None;
                    self.notes_input.clear();
                    Vec::new()
                }
                KeyCode::Char('j') | KeyCode::Down => {
                    if count > 0 {
                        self.modal = ActiveModal::SortPicker {
                            selected: (selected + 1).min(count - 1),
                        };
                    }
                    Vec::new()
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    self.modal = ActiveModal::SortPicker {
                        selected: selected.saturating_sub(1),
                    };
                    Vec::new()
                }
                KeyCode::Char('g') | KeyCode::Home => {
                    self.modal = ActiveModal::SortPicker { selected: 0 };
                    Vec::new()
                }
                KeyCode::Char('G') | KeyCode::End => {
                    self.modal = ActiveModal::SortPicker {
                        selected: count.saturating_sub(1),
                    };
                    Vec::new()
                }
                KeyCode::Char('r') | KeyCode::Char(' ') => {
                    self.apply_sort(self.sort_field, self.sort_direction.toggle())
                }
                KeyCode::Char(ch @ '1'..='5') => {
                    let idx = usize::from((ch as u8) - b'1');
                    self.modal = ActiveModal::None;
                    self.notes_input.clear();
                    self.confirm_sort_picker(idx)
                }
                KeyCode::Enter => {
                    self.modal = ActiveModal::None;
                    self.notes_input.clear();
                    self.confirm_sort_picker(selected)
                }
                _ => Vec::new(),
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

    fn apply_sort(&mut self, field: SortField, direction: SortDirection) -> Vec<AppCommand> {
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

    fn cycle_theme(&mut self) -> Vec<AppCommand> {
        let next = ThemePalette::next_theme_name(&self.app_config.theme);
        self.app_config.theme = next.to_owned();
        self.palette = ThemePalette::from_config(&self.app_config);
        self.set_toast(
            format!("Theme: {}", ThemePalette::display_name(next)),
            ToastLevel::Success,
        );
        vec![AppCommand::SaveAppConfig(self.app_config.clone())]
    }

    fn cycle_score_format(&mut self) -> Vec<AppCommand> {
        let next = match self.score_format_pref {
            ScoreFormatPreference::Auto => ScoreFormatPreference::Override(ScoreFormat::ALL[0]),
            ScoreFormatPreference::Override(fmt) => ScoreFormat::ALL
                .iter()
                .position(|&candidate| candidate == fmt)
                .and_then(|idx| ScoreFormat::ALL.get(idx + 1).copied())
                .map_or(ScoreFormatPreference::Auto, ScoreFormatPreference::Override),
        };
        self.score_format_pref = next;
        self.app_config.score_format = next;
        let msg = match next {
            ScoreFormatPreference::Auto => format!(
                "Rating system: Auto ({})",
                self.effective_score_format().short_label()
            ),
            ScoreFormatPreference::Override(fmt) => format!("Rating system: {}", fmt.label()),
        };
        self.set_toast(msg, ToastLevel::Success);
        vec![AppCommand::SaveAppConfig(self.app_config.clone())]
    }

    fn next_visible_focus(&self, forward: bool) -> FocusPane {
        let mut candidate = self.focus;
        for _ in 0..3 {
            candidate = if forward {
                candidate.next()
            } else {
                candidate.prev()
            };
            if self.is_pane_visible(candidate) {
                return candidate;
            }
        }
        FocusPane::Table
    }

    fn toggle_adaptive_cover_accent(&mut self) -> Vec<AppCommand> {
        self.app_config.adaptive_cover_accent = !self.app_config.adaptive_cover_accent;
        let state_label = if self.app_config.adaptive_cover_accent {
            "On"
        } else {
            "Off"
        };
        self.set_toast(
            format!("Adaptive Cover Accent: {state_label}"),
            ToastLevel::Success,
        );
        vec![AppCommand::SaveAppConfig(self.app_config.clone())]
    }

    fn handle_rating_modal_key(
        &mut self,
        key: KeyEvent,
        format: ScoreFormat,
        selected: usize,
    ) -> Vec<AppCommand> {
        let count = self.active_modal_options_count();
        if format.uses_choice_picker() {
            return match key.code {
                KeyCode::Esc | KeyCode::Char('q') => {
                    self.modal = ActiveModal::None;
                    self.notes_input.clear();
                    Vec::new()
                }
                KeyCode::Char('j') | KeyCode::Down => {
                    if count > 0 {
                        self.modal = ActiveModal::RatingPicker {
                            selected: (selected + 1).min(count - 1),
                        };
                    }
                    Vec::new()
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    self.modal = ActiveModal::RatingPicker {
                        selected: selected.saturating_sub(1),
                    };
                    Vec::new()
                }
                KeyCode::Char('c') | KeyCode::Char('0') => {
                    self.modal = ActiveModal::None;
                    self.notes_input.clear();
                    self.apply_score_update(ScoreUpdate::Clear)
                }
                KeyCode::Char(ch @ '1'..='5') if format == ScoreFormat::Point5 => {
                    let stars = (ch as u8) - b'0';
                    self.modal = ActiveModal::None;
                    self.notes_input.clear();
                    match ScoreFormat::point5_to_raw(stars) {
                        Some(raw) => self.apply_score_update(ScoreUpdate::Set(raw)),
                        None => Vec::new(),
                    }
                }
                KeyCode::Char(ch @ '1'..='3') if format == ScoreFormat::Point3 => {
                    let idx = usize::from((ch as u8) - b'1');
                    self.modal = ActiveModal::None;
                    self.notes_input.clear();
                    self.confirm_rating_choice(format, idx)
                }
                KeyCode::Enter => {
                    self.modal = ActiveModal::None;
                    self.notes_input.clear();
                    self.confirm_rating_choice(format, selected)
                }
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
            let step = if format == ScoreFormat::Point10 { 2 } else { 10 };
            self.step_rating_input(format, step);
            return Vec::new();
        }
        if KeymapConfig::matches(&keys.rate_page_down, key) {
            let step = if format == ScoreFormat::Point10 { -2 } else { -10 };
            self.step_rating_input(format, step);
            return Vec::new();
        }

        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.modal = ActiveModal::None;
                self.notes_input.clear();
                self.rating_input_error = None;
                Vec::new()
            }
            KeyCode::Char('c') => {
                self.modal = ActiveModal::None;
                self.notes_input.clear();
                self.rating_input.clear();
                self.rating_input_error = None;
                self.apply_score_update(ScoreUpdate::Clear)
            }
            KeyCode::Backspace => {
                self.rating_input.pop();
                self.clear_rating_input_on_edit = false;
                self.rating_input_error = None;
                Vec::new()
            }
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
            }
            KeyCode::Enter => match format.parse_input(&self.rating_input) {
                Ok(update) => {
                    self.modal = ActiveModal::None;
                    self.notes_input.clear();
                    self.rating_input_error = None;
                    self.apply_score_update(update)
                }
                Err(msg) => {
                    self.rating_input_error = Some(msg.to_owned());
                    Vec::new()
                }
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

    fn switch_active_status(&mut self, status: LibraryStatus) -> Vec<AppCommand> {
        self.active_status = status;
        self.sidebar_index = status.index();
        self.filter_scope = FilterScope::CurrentList;
        self.description_scroll = 0;
        self.rebuild_visible_rows();
        self.ensure_covers_commands()
    }

    pub fn toggle_media_type(&mut self) -> Vec<AppCommand> {
        if !self.library.is_empty() {
            self.media_loaded[self.media_type.index()] = true;
        }
        let next = self.media_type.toggle();
        let prev_library = std::mem::replace(
            &mut self.library,
            self.inactive_library.take().unwrap_or_default(),
        );
        self.inactive_library = Some(prev_library);
        self.media_type = next;
        self.table_selected = 0;
        self.table_offset = 0;
        self.description_scroll = 0;
        self.invalidate_overview();
        self.recompute_next_airing_refresh(current_unix_secs());
        self.rebuild_visible_rows();
        self.set_brief_toast(format!("Switched to {}", next.label()));

        let mut cmds = Vec::new();
        if self.username.is_some() && !self.media_loaded[next.index()] {
            if self
                .recently_added_unloaded
                .values()
                .any(|&(mt, _)| mt == next)
            {
                self.syncing = true;
                cmds.push(AppCommand::FetchLibrary(next));
            } else {
                cmds.push(AppCommand::LoadMediaSnapshot(next));
            }
        }
        cmds.extend(self.ensure_covers_commands());
        cmds
    }

    pub(super) fn perform_logout(&mut self) -> Vec<AppCommand> {
        self.session_epoch = self.session_epoch.wrapping_add(1);
        let old_username = self.username.take();
        self.auth_session.clear_credentials();
        self.page = AppPage::Library;
        self.media_type = MediaType::Anime;
        self.library = LibraryCollection::default();
        self.inactive_library = None;
        self.media_loaded = [false, false];
        self.recently_added_unloaded.clear();
        self.status_index = [HashMap::new(), HashMap::new()];
        self.visible_rows.clear();
        self.visible_title_highlights.clear();
        self.invalidate_overview();
        self.active_status = self.app_config.library.default_status;
        self.focus = FocusPane::Table;
        self.sidebar_index = self.active_status.index();
        self.table_selected = 0;
        self.table_offset = 0;
        self.filter_query.clear();
        self.filter_active = false;
        self.filter_scope = FilterScope::CurrentList;
        self.description_scroll = 0;
        self.modal = ActiveModal::None;
        self.notes_input.clear();
        let (cur_season, cur_year) = AnimeSeason::current_from_unix(current_unix_secs());
        self.seasonals
            .reset_for_session(cur_season, cur_year, &self.app_config);
        self.search_add.reset_for_session(self.media_type);
        self.api_score_format = None;
        self.syncing = false;
        self.toast = None;
        self.pending_reencodes.clear();
        self.pending_reencode_accents.clear();
        self.cover_cache.clear();
        self.active_mutations.clear();
        self.progress_rollback_base.clear();

        self.screen = Screen::Auth(AuthScreenState {
            client_id: self.auth_session.resolve_client_id(),
            show_custom_client_id: false,
            token: String::new(),
            focused: AuthField::OpenUrl,
            submitting: false,
            error: None,
        });

        let mut cmds = vec![AppCommand::SaveAuthSession(self.auth_session.clone())];
        if let Some(username) = old_username {
            cmds.push(AppCommand::RemoveSnapshot(username));
        }
        cmds
    }

    pub(super) fn redirect_to_auth(&mut self, error_message: String) -> Vec<AppCommand> {
        self.session_epoch = self.session_epoch.wrapping_add(1);
        self.auth_session.clear_credentials();
        self.username = None;
        self.page = AppPage::Library;
        self.library = LibraryCollection::default();
        self.inactive_library = None;
        self.media_loaded = [false, false];
        self.recently_added_unloaded.clear();
        self.status_index = [HashMap::new(), HashMap::new()];
        self.visible_rows.clear();
        self.visible_title_highlights.clear();
        self.invalidate_overview();
        self.table_selected = 0;
        self.table_offset = 0;
        self.description_scroll = 0;
        self.syncing = false;
        self.modal = ActiveModal::None;
        self.notes_input.clear();
        let (cur_season, cur_year) = AnimeSeason::current_from_unix(current_unix_secs());
        self.seasonals
            .reset_for_session(cur_season, cur_year, &self.app_config);
        self.search_add.reset_for_session(self.media_type);
        self.api_score_format = None;
        self.filter_query.clear();
        self.filter_active = false;
        self.pending_reencodes.clear();
        self.pending_reencode_accents.clear();
        self.cover_cache.clear();
        self.active_mutations.clear();
        self.progress_rollback_base.clear();

        self.screen = Screen::Auth(AuthScreenState {
            client_id: self.auth_session.resolve_client_id(),
            show_custom_client_id: false,
            token: String::new(),
            focused: AuthField::OpenUrl,
            submitting: false,
            error: Some(error_message),
        });

        vec![AppCommand::SaveAuthSession(self.auth_session.clone())]
    }

    fn mutate_progress(&mut self, delta: i32) -> Vec<AppCommand> {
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
        self.invalidate_overview();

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
        if self.page == AppPage::Seasonals {
            let Some(media) = self.selected_seasonal_item().cloned() else {
                return Vec::new();
            };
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
                    self.invalidate_overview();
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
            return self.add_catalog_media_to_status(media, target_status, false);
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
            self.invalidate_overview();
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
            }
            ScoreFormat::Point5 => {
                if selected == 5 {
                    ScoreUpdate::Clear
                } else if selected < 5 {
                    let stars = 5u8.saturating_sub(selected as u8);
                    let Some(raw) = ScoreFormat::point5_to_raw(stars) else {
                        return Vec::new();
                    };
                    ScoreUpdate::Set(raw)
                } else {
                    return Vec::new();
                }
            }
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
        self.invalidate_overview();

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
                }
                KeyCode::Char('d') | KeyCode::Char('u') => {
                    self.notes_input.clear();
                    Vec::new()
                }
                _ => Vec::new(),
            };
        }

        match key.code {
            KeyCode::Esc => {
                self.modal = ActiveModal::None;
                Vec::new()
            }
            KeyCode::Enter if has_shift || has_alt => {
                self.notes_input.push('\n');
                Vec::new()
            }
            KeyCode::Enter => self.commit_notes(),
            KeyCode::Backspace if !has_alt => {
                self.notes_input.pop();
                Vec::new()
            }
            KeyCode::Char(ch) if !has_alt => {
                self.notes_input.push(ch);
                Vec::new()
            }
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

        let previous_notes = item.notes.clone();
        item.notes = next_notes.clone();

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

pub(super) fn rect_contains(rect: Rect, col: u16, row: u16) -> bool {
    rect.width > 0
        && rect.height > 0
        && col >= rect.x
        && col < rect.x.saturating_add(rect.width)
        && row >= rect.y
        && row < rect.y.saturating_add(rect.height)
}

pub(super) fn open_auth_url(auth: &mut AuthScreenState) -> Vec<AppCommand> {
    match oauth_url(&auth.client_id) {
        Ok(url) => {
            auth.error = None;
            auth.focused = AuthField::Token;
            vec![AppCommand::OpenUrl(url)]
        }
        Err(_) => {
            auth.show_custom_client_id = true;
            auth.focused = AuthField::ClientId;
            auth.error = Some("Enter your AniList Client ID first.".to_owned());
            Vec::new()
        }
    }
}

pub(super) fn submit_auth_form(auth: &mut AuthScreenState) -> Vec<AppCommand> {
    let client_id = auth.client_id.trim();
    if client_id.is_empty() {
        auth.show_custom_client_id = true;
        auth.focused = AuthField::ClientId;
        auth.error = Some("Client ID is required.".to_owned());
        return Vec::new();
    }
    let Some(token) = extract_access_token(&auth.token) else {
        let trimmed = auth.token.trim();
        auth.error = Some(if trimmed.contains("error=") {
            format!(
                "AniList returned an OAuth error. Set the app's Redirect URL to {ANILIST_OAUTH_PIN} and try again."
            )
        } else if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
            "That URL has no access_token. Paste the token shown on AniList's pin page.".to_owned()
        } else {
            "Access token is required.".to_owned()
        });
        return Vec::new();
    };

    auth.error = None;
    auth.submitting = true;
    vec![AppCommand::Authenticate {
        client_id: client_id.to_owned(),
        token,
    }]
}

/// Extracts an AniList access token from whatever the browser shows.
///
/// Accepts a bare JWT (including line-wrapped copies), a `Bearer ...` header value,
/// or a full auth-pin callback URL containing `access_token=...`, so users can paste
/// the callback URL instead of hunting for the token fragment.
pub(super) fn extract_access_token(input: &str) -> Option<String> {
    let text = input.trim().trim_matches(|c| c == '"' || c == '\'');
    if text.is_empty() {
        return None;
    }
    if text.contains("error=") && !text.contains("access_token=") {
        return None;
    }
    let candidate = match text.split_once("access_token=") {
        Some((_, rest)) => rest.split(['&', '#']).next().unwrap_or(rest),
        None => {
            if text.starts_with("http://") || text.starts_with("https://") {
                return None;
            }
            text.strip_prefix("Bearer ")
                .or_else(|| text.strip_prefix("bearer "))
                .unwrap_or(text)
        }
    };
    let candidate: String = candidate
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    if candidate.is_empty() {
        None
    } else {
        Some(candidate)
    }
}
