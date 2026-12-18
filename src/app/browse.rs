//! Browse / Seasonals and Search & Add state transitions and input handlers.

use std::time::Instant;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Position;

use crate::config::KeymapConfig;
use crate::current_unix_secs;
use crate::domain::{
    AnimeSeason, BrowsePageInfo, BrowseSection, BrowseSort, BrowseViewMode, CatalogMedia,
    LibraryEntry, LibraryStatus, MediaId, MediaType,
};

use super::handlers::{focus_pane_outcome, scroll_description, scroll_selection};
use super::{
    ActiveModal, AppCommand, AppPage, AppState, FocusPane, MouseOutcome, PendingRollback,
    SEARCH_DEBOUNCE, ToastLevel,
};

impl AppState {
    pub(super) fn handle_seasonals_mouse(&mut self, mouse: MouseEvent) -> MouseOutcome {
        let pos = Position::new(mouse.column, mouse.row);
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if self.layout.seasonals_toggle.contains(pos) {
                    return MouseOutcome::with_commands(self.close_seasonals());
                }

                if self.layout.media_toggle.contains(pos) {
                    return MouseOutcome::with_commands(self.toggle_browse_media_type());
                }

                if self.layout.season_prev_btn.contains(pos) {
                    self.seasonals.filter_active = false;
                    return MouseOutcome::with_commands(self.step_season(-1));
                }

                if self.layout.season_next_btn.contains(pos) {
                    self.seasonals.filter_active = false;
                    return MouseOutcome::with_commands(self.step_season(1));
                }

                if self.layout.browse_page_prev_btn.contains(pos) {
                    self.seasonals.filter_active = false;
                    return MouseOutcome::with_commands(self.browse_page_delta(-1));
                }

                if self.layout.browse_page_next_btn.contains(pos) {
                    self.seasonals.filter_active = false;
                    return MouseOutcome::with_commands(self.browse_page_delta(1));
                }

                if self.layout.filter_bar.contains(pos) {
                    if !self.seasonals.filter_active {
                        self.seasonals.filter_active = true;
                        return MouseOutcome::redraw();
                    }
                    return MouseOutcome::ignored();
                }

                let mut changed = false;
                if self.seasonals.filter_active {
                    self.seasonals.filter_active = false;
                    changed = true;
                }

                for &(rect, section) in self.layout.browse_tabs.iter().flatten() {
                    if rect.contains(pos) {
                        self.seasonals.focus = FocusPane::Table;
                        return MouseOutcome::with_commands(self.switch_browse_section(section));
                    }
                }

                if self.layout.sidebar_lists.contains(pos) {
                    let idx = usize::from(pos.y - self.layout.sidebar_lists.y);
                    if let Some(section) =
                        BrowseSection::from_index_for(idx, self.seasonals.media_type)
                    {
                        self.seasonals.focus = FocusPane::Table;
                        return MouseOutcome::with_commands(self.switch_browse_section(section));
                    }
                }

                if self.layout.sidebar_pane.contains(pos) {
                    return focus_pane_outcome(
                        &mut self.seasonals.focus,
                        FocusPane::Sidebar,
                        changed,
                    );
                }

                for &(rect, abs_idx) in self.layout.grid_cards.iter().flatten() {
                    if rect.contains(pos) {
                        if self.seasonals.focus != FocusPane::Table {
                            self.seasonals.focus = FocusPane::Table;
                            changed = true;
                        }
                        if abs_idx < self.seasonals.visible_indices.len() {
                            if self.seasonals.selected != abs_idx {
                                self.seasonals.selected = abs_idx;
                                self.seasonals.description_scroll = 0;
                                return MouseOutcome::with_commands(
                                    self.ensure_seasonal_covers_commands(),
                                );
                            }
                            if self.seasonals.view_mode == BrowseViewMode::Grid {
                                self.modal = ActiveModal::MediaDetail { scroll: 0 };
                                return MouseOutcome::redraw();
                            }
                        }
                        return MouseOutcome {
                            changed,
                            commands: Vec::new(),
                        };
                    }
                }

                if self.layout.table_rows_area.contains(pos) {
                    if self.seasonals.focus != FocusPane::Table {
                        self.seasonals.focus = FocusPane::Table;
                        changed = true;
                    }
                    let target_idx =
                        self.seasonals.offset + usize::from(pos.y - self.layout.table_rows_area.y);
                    if target_idx < self.seasonals.visible_indices.len()
                        && self.seasonals.selected != target_idx
                    {
                        self.seasonals.selected = target_idx;
                        self.seasonals.description_scroll = 0;
                        return MouseOutcome::with_commands(self.ensure_seasonal_covers_commands());
                    }
                    return MouseOutcome {
                        changed,
                        commands: Vec::new(),
                    };
                }

                if self.layout.table_pane.contains(pos) {
                    return focus_pane_outcome(
                        &mut self.seasonals.focus,
                        FocusPane::Table,
                        changed,
                    );
                }

                if self.layout.details_pane.contains(pos)
                    || self.layout.details_info_area.contains(pos)
                {
                    return focus_pane_outcome(
                        &mut self.seasonals.focus,
                        FocusPane::Details,
                        changed,
                    );
                }

                MouseOutcome {
                    changed,
                    commands: Vec::new(),
                }
            },
            MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
                let down = matches!(mouse.kind, MouseEventKind::ScrollDown);
                if self.layout.details_pane.contains(pos)
                    || self.layout.details_info_area.contains(pos)
                {
                    let has_item = self.selected_seasonal_item().is_some();
                    return scroll_description(
                        &mut self.seasonals.description_scroll,
                        has_item,
                        down,
                    );
                }

                if self.layout.table_pane.contains(pos) {
                    let step = if self.seasonals.view_mode == BrowseViewMode::Grid {
                        self.seasonals.grid_cols.max(1)
                    } else {
                        1usize
                    };
                    if scroll_selection(
                        &mut self.seasonals.selected,
                        self.seasonals.visible_indices.len(),
                        step,
                        down,
                    ) {
                        self.seasonals.description_scroll = 0;
                        return MouseOutcome::with_commands(self.ensure_seasonal_covers_commands());
                    }
                    return MouseOutcome::ignored();
                }

                if self.layout.sidebar_pane.contains(pos) {
                    let sections = BrowseSection::sections_for(self.seasonals.media_type);
                    let cur_idx = self.seasonals.section.index_in(self.seasonals.media_type);
                    let next_idx = if down {
                        (cur_idx + 1).min(sections.len().saturating_sub(1))
                    } else {
                        cur_idx.saturating_sub(1)
                    };
                    if next_idx != cur_idx
                        && let Some(&section) = sections.get(next_idx)
                    {
                        return MouseOutcome::with_commands(self.switch_browse_section(section));
                    }
                }

                MouseOutcome::ignored()
            },
            _ => MouseOutcome::ignored(),
        }
    }

    pub fn open_seasonals(&mut self) -> Vec<AppCommand> {
        self.page = AppPage::Seasonals;
        self.filter_active = false;
        self.seasonals.filter_active = false;
        self.seasonals.focus = FocusPane::Table;
        self.seasonals.media_type = self.media_type;
        if !BrowseSection::sections_for(self.seasonals.media_type).contains(&self.seasonals.section)
        {
            self.seasonals.section = BrowseSection::Trending;
        }
        self.seasonals.description_scroll = 0;
        self.seasonals.selected = 0;
        self.seasonals.offset = 0;
        self.seasonals.reset_page();
        if self.seasonals.has_bundle(self.seasonals.media_type) {
            self.seasonals.loading = false;
            self.seasonals.error = None;
            self.rebuild_seasonal_visible_rows();
            self.ensure_seasonal_covers_commands()
        } else {
            self.fetch_browse(false)
        }
    }

    pub fn close_seasonals(&mut self) -> Vec<AppCommand> {
        self.page = AppPage::Library;
        self.seasonals.filter_active = false;
        self.ensure_covers_commands()
    }

    pub fn open_search_add(&mut self) {
        let initial_type = match self.page {
            AppPage::Library => self.media_type,
            AppPage::Seasonals => self.seasonals.media_type,
        };
        self.search_add.reset(initial_type);
        self.modal = ActiveModal::SearchAdd;
    }

    fn toggle_browse_media_type(&mut self) -> Vec<AppCommand> {
        let next = self.seasonals.media_type.toggle();
        self.seasonals.media_type = next;
        if !BrowseSection::sections_for(next).contains(&self.seasonals.section) {
            self.seasonals.section = BrowseSection::Trending;
        }
        self.seasonals.selected = 0;
        self.seasonals.offset = 0;
        self.seasonals.description_scroll = 0;
        self.seasonals.reset_page();
        self.set_brief_toast(format!("Browse: {}", next.label()));
        if self.seasonals.has_bundle(next) {
            self.seasonals.loading = false;
            self.seasonals.error = None;
            self.rebuild_seasonal_visible_rows();
            self.ensure_seasonal_covers_commands()
        } else {
            self.fetch_browse(false)
        }
    }

    fn switch_browse_section(&mut self, section: BrowseSection) -> Vec<AppCommand> {
        if !BrowseSection::sections_for(self.seasonals.media_type).contains(&section) {
            return Vec::new();
        }
        self.seasonals.section = section;
        let (cur_season, cur_year) = AnimeSeason::current_from_unix(current_unix_secs());
        match section {
            BrowseSection::ThisSeason => {
                self.seasonals.season = cur_season;
                self.seasonals.year = cur_year;
            },
            BrowseSection::NextSeason => {
                let (next_s, next_y) = cur_season.next(cur_year);
                self.seasonals.season = next_s;
                self.seasonals.year = next_y;
            },
            BrowseSection::Trending | BrowseSection::Popular | BrowseSection::TopRated => {},
        }
        self.seasonals.selected = 0;
        self.seasonals.offset = 0;
        self.seasonals.description_scroll = 0;
        self.seasonals.reset_page();
        if self.seasonals.has_bundle(self.seasonals.media_type) {
            self.seasonals.loading = false;
            self.seasonals.error = None;
            self.rebuild_seasonal_visible_rows();
            self.ensure_seasonal_covers_commands()
        } else {
            self.fetch_browse(false)
        }
    }

    fn fetch_browse(&mut self, force: bool) -> Vec<AppCommand> {
        let media_type = self.seasonals.media_type;
        if !force && self.seasonals.has_bundle(media_type) {
            self.rebuild_seasonal_visible_rows();
            return self.ensure_seasonal_covers_commands();
        }
        let (season, year) = AnimeSeason::current_from_unix(current_unix_secs());
        if media_type == MediaType::Anime {
            if self.seasonals.section == BrowseSection::NextSeason {
                let (next_s, next_y) = season.next(year);
                self.seasonals.season = next_s;
                self.seasonals.year = next_y;
            } else {
                self.seasonals.season = season;
                self.seasonals.year = year;
            }
        }
        self.seasonals.request_seq = self.seasonals.request_seq.wrapping_add(1);
        let request_seq = self.seasonals.request_seq;
        self.seasonals.loading = true;
        self.seasonals.page_loading = None;
        self.seasonals.page = 1;
        self.seasonals.page_info = BrowsePageInfo::default();
        self.seasonals.error = None;
        if force {
            self.seasonals
                .page_cache
                .retain(|key, _| key.media_type != media_type);
            match media_type {
                MediaType::Anime => {
                    self.seasonals.anime_bundle_season = None;
                    self.seasonals.anime_bundle = None;
                },
                MediaType::Manga => self.seasonals.manga_bundle = None,
            }
        }
        self.seasonals.visible_indices.clear();
        self.seasonals.visible_title_highlights.clear();
        vec![AppCommand::FetchBrowse {
            media_type,
            season,
            year,
            request_seq,
            force,
        }]
    }

    pub(super) fn toggle_search_add_media_type(&mut self) -> Vec<AppCommand> {
        self.search_add.media_type = self.search_add.media_type.toggle();
        self.search_add.selected = 0;
        self.search_add.offset = 0;
        self.search_add.results.clear();
        self.search_add.error = None;
        self.search_add.debounce_deadline = None;
        if self.search_add.query.trim().len() >= 2 {
            self.trigger_search_add()
        } else {
            Vec::new()
        }
    }

    fn step_season(&mut self, delta: i32) -> Vec<AppCommand> {
        if self.seasonals.media_type != MediaType::Anime {
            return Vec::new();
        }
        if !self.seasonals.section.supports_season_step() {
            self.seasonals.section = BrowseSection::ThisSeason;
            let (cur_s, cur_y) = AnimeSeason::current_from_unix(current_unix_secs());
            self.seasonals.season = cur_s;
            self.seasonals.year = cur_y;
        }
        let (next_season, next_year) = match delta.cmp(&0) {
            std::cmp::Ordering::Less => self.seasonals.season.prev(self.seasonals.year),
            std::cmp::Ordering::Greater => self.seasonals.season.next(self.seasonals.year),
            std::cmp::Ordering::Equal => {
                self.seasonals.section = BrowseSection::ThisSeason;
                AnimeSeason::current_from_unix(current_unix_secs())
            },
        };
        self.seasonals.season = next_season;
        self.seasonals.year = next_year;
        self.seasonals.selected = 0;
        self.seasonals.offset = 0;
        self.seasonals.description_scroll = 0;
        self.seasonals.reset_page();
        if self.seasonals.is_cached(next_season, next_year) {
            self.seasonals.request_seq = self.seasonals.request_seq.wrapping_add(1);
            self.seasonals.loading = false;
            self.seasonals.page_loading = None;
            self.seasonals.error = None;
            self.rebuild_seasonal_visible_rows();
            self.ensure_seasonal_covers_commands()
        } else {
            self.fetch_current_season(false)
        }
    }

    fn fetch_current_season(&mut self, force: bool) -> Vec<AppCommand> {
        let season = self.seasonals.season;
        let year = self.seasonals.year;
        if !force && self.seasonals.is_cached(season, year) {
            self.seasonals.reset_page();
            self.rebuild_seasonal_visible_rows();
            return self.ensure_seasonal_covers_commands();
        }
        if force {
            let key = super::BrowsePageKey::new(
                MediaType::Anime,
                BrowseSection::ThisSeason,
                season,
                year,
                1,
            );
            self.seasonals.page_cache.remove(&key);
        }
        self.seasonals.request_seq = self.seasonals.request_seq.wrapping_add(1);
        let request_seq = self.seasonals.request_seq;
        self.seasonals.loading = true;
        self.seasonals.page_loading = Some(1);
        self.seasonals.page = 1;
        self.seasonals.page_info = BrowsePageInfo::default();
        self.seasonals.error = None;
        self.seasonals.visible_indices.clear();
        self.seasonals.visible_title_highlights.clear();
        vec![AppCommand::FetchBrowsePage {
            media_type: MediaType::Anime,
            section: BrowseSection::ThisSeason,
            season,
            year,
            page: 1,
            request_seq,
        }]
    }

    fn go_to_browse_page(&mut self, target: u32) -> Vec<AppCommand> {
        if target == 0 {
            return Vec::new();
        }
        let key = self.seasonals.page_key(target);
        if let Some(cached) = self.seasonals.cached_page(&key).cloned() {
            self.seasonals.request_seq = self.seasonals.request_seq.wrapping_add(1);
            self.seasonals.page_loading = None;
            self.seasonals.loading = false;
            self.seasonals.page = target;
            self.seasonals.page_info = cached.info;
            self.seasonals.selected = 0;
            self.seasonals.offset = 0;
            self.seasonals.description_scroll = 0;
            self.rebuild_seasonal_visible_rows();
            return self.ensure_seasonal_covers_commands();
        }
        if self.seasonals.page_loading == Some(target) {
            return Vec::new();
        }
        self.seasonals.request_seq = self.seasonals.request_seq.wrapping_add(1);
        let request_seq = self.seasonals.request_seq;
        self.seasonals.page_loading = Some(target);
        vec![AppCommand::FetchBrowsePage {
            media_type: self.seasonals.media_type,
            section: self.seasonals.section,
            season: self.seasonals.season,
            year: self.seasonals.year,
            page: target,
            request_seq,
        }]
    }

    fn browse_page_delta(&mut self, delta: i32) -> Vec<AppCommand> {
        let target = match delta.cmp(&0) {
            std::cmp::Ordering::Less => self.seasonals.page_info.prev_page(),
            std::cmp::Ordering::Greater => self.seasonals.page_info.next_page(),
            std::cmp::Ordering::Equal => None,
        };
        target.map_or_else(Vec::new, |target| self.go_to_browse_page(target))
    }

    pub fn rebuild_seasonal_visible_rows(&mut self) {
        let mut visible_indices = std::mem::take(&mut self.seasonals.visible_indices);
        let mut visible_title_highlights =
            std::mem::take(&mut self.seasonals.visible_title_highlights);
        visible_indices.clear();
        visible_title_highlights.clear();

        let media_type = self.seasonals.media_type;
        let hide_in_library = self.seasonals.hide_in_library;
        let sort = self.seasonals.sort;
        let items = self.seasonals.current_items();
        let trimmed = self.seasonals.filter_query.trim();
        if trimmed.is_empty() {
            if hide_in_library {
                visible_indices.extend(
                    items
                        .iter()
                        .enumerate()
                        .filter(|(_, m)| self.library_status_for(media_type, m.id).is_none())
                        .map(|(idx, _)| idx),
                );
            } else {
                visible_indices.extend(0..items.len());
            }
        } else {
            let hits = self.search_engine.filter_catalog_items(items, trimmed);
            visible_indices.reserve(hits.len());
            visible_title_highlights.reserve(hits.len());
            for hit in hits {
                if hide_in_library
                    && self
                        .library_status_for(media_type, items[hit.item_idx].id)
                        .is_some()
                {
                    continue;
                }
                visible_indices.push(hit.item_idx);
                visible_title_highlights.push(hit.title_indices);
            }
        }

        if sort != BrowseSort::Default && visible_indices.len() > 1 {
            if visible_title_highlights.is_empty() {
                visible_indices
                    .sort_by(|&a, &b| sort.compare(&items[a], &items[b]).then_with(|| a.cmp(&b)));
            } else {
                let mut paired: Vec<(usize, Vec<u32>)> = visible_indices
                    .drain(..)
                    .zip(visible_title_highlights.drain(..))
                    .collect();
                paired.sort_by(|(a, _), (b, _)| {
                    sort.compare(&items[*a], &items[*b]).then_with(|| a.cmp(b))
                });
                for (idx, hl) in paired {
                    visible_indices.push(idx);
                    visible_title_highlights.push(hl);
                }
            }
        }

        self.seasonals.visible_indices = visible_indices;
        self.seasonals.visible_title_highlights = visible_title_highlights;

        if self.seasonals.visible_indices.is_empty() {
            self.seasonals.selected = 0;
            self.seasonals.offset = 0;
        } else if self.seasonals.selected >= self.seasonals.visible_indices.len() {
            self.seasonals.selected = self.seasonals.visible_indices.len() - 1;
        }
        if self.seasonals.selected == 0 {
            self.seasonals.offset = 0;
        }
    }

    pub(super) fn trigger_search_add(&mut self) -> Vec<AppCommand> {
        let query = self.search_add.query.trim().to_owned();
        if query.is_empty() {
            return Vec::new();
        }
        self.search_add.debounce_deadline = None;
        self.search_add.request_seq = self.search_add.request_seq.wrapping_add(1);
        let request_seq = self.search_add.request_seq;
        let media_type = self.search_add.media_type;
        let cache_key = (media_type, query.to_ascii_lowercase());
        if let Some(cached) = self.search_add.cache.get(&cache_key).cloned() {
            self.search_add.loading = false;
            self.search_add.error = None;
            self.search_add.last_searched_query = query;
            self.search_add.last_searched_type = media_type;
            self.search_add.results = cached;
            self.search_add.selected = 0;
            self.search_add.offset = 0;
            return self.ensure_search_add_covers_commands();
        }
        self.search_add.loading = true;
        self.search_add.error = None;
        vec![AppCommand::SearchMedia {
            query,
            media_type,
            request_seq,
        }]
    }

    pub(super) fn add_catalog_media_to_status(
        &mut self,
        media: &CatalogMedia,
        status: LibraryStatus,
        quick_add: bool,
    ) -> Vec<AppCommand> {
        let media_type = media.media_type;
        let media_id = media.id;

        if let Some(existing_status) = self.library_status_for(media_type, media_id) {
            if existing_status == status {
                self.set_toast(
                    format!(
                        "\"{}\" is already in {}.",
                        media.title,
                        status.label_for(media_type)
                    ),
                    ToastLevel::Warning,
                );
                return Vec::new();
            }
            if quick_add {
                self.set_toast(
                    format!(
                        "\"{}\" is already in {}.",
                        media.title,
                        existing_status.label_for(media_type)
                    ),
                    ToastLevel::Warning,
                );
                return Vec::new();
            }
            return self.move_existing_entry_status(media_type, media_id, existing_status, status);
        }

        let seq = self.next_mutation_seq();
        self.active_mutations.insert(media_id, seq);

        let can_insert_locally =
            media_type == self.media_type || self.media_loaded[media_type.index()];
        if can_insert_locally {
            let new_item = media.to_anime_item(LibraryEntry {
                id: None,
                status,
                progress: 0,
                score: None,
            });
            if let Some(lib) = self.library_for_mut(media_type) {
                lib.items_for_mut(status).insert(0, new_item);
            }
            self.status_index[media_type.index()].insert(media_id, status);
            if media_type == self.media_type {
                self.rebuild_visible_rows();
            }
        } else {
            self.recently_added_unloaded
                .insert(media_id, (media_type, status));
        }

        self.set_toast(
            format!(
                "Added \"{}\" to {}.",
                media.title,
                status.label_for(media_type)
            ),
            ToastLevel::Success,
        );

        vec![AppCommand::AddEntry {
            media_id,
            status,
            rollback: PendingRollback::Add {
                media_type,
                inserted_locally: can_insert_locally,
                seq,
            },
        }]
    }

    pub(super) fn move_existing_entry_status(
        &mut self,
        media_type: MediaType,
        media_id: MediaId,
        current_status: LibraryStatus,
        target_status: LibraryStatus,
    ) -> Vec<AppCommand> {
        let base_progress = self.progress_rollback_base.remove(&media_id);
        let Some(lib) = self.library_for_mut(media_type) else {
            return Vec::new();
        };
        let Some(previous_index) = lib
            .items_for(current_status)
            .iter()
            .position(|entry| entry.id == media_id)
        else {
            return Vec::new();
        };
        let Some(mut previous_entry) = lib
            .items_for(current_status)
            .get(previous_index)
            .map(|item| item.entry)
        else {
            return Vec::new();
        };
        if let Some(base_progress) = base_progress {
            previous_entry.progress = base_progress;
        }
        lib.move_item(media_id, current_status, target_status);
        self.status_index[media_type.index()].insert(media_id, target_status);
        let seq = self.next_mutation_seq();
        self.active_mutations.insert(media_id, seq);

        let mut cmds = vec![AppCommand::SaveStatus {
            media_id,
            status: target_status,
            rollback: PendingRollback::Status {
                media_type,
                previous_status: current_status,
                previous_index,
                previous_entry,
                seq,
            },
        }];

        if media_type == self.media_type {
            self.description_scroll = 0;
            self.rebuild_visible_rows();
            self.select_media_id_if_visible(media_id);
            cmds.extend(self.ensure_covers_commands());
        }
        cmds
    }

    pub(super) fn handle_seasonals_key(&mut self, key: KeyEvent) -> Vec<AppCommand> {
        let keys = &self.app_config.keys;

        if KeymapConfig::matches(&keys.quit, key) {
            return vec![AppCommand::Quit];
        }
        if KeymapConfig::matches(&keys.help, key) {
            self.modal = ActiveModal::Help;
            return Vec::new();
        }
        if KeymapConfig::matches(&keys.toggle_browse, key) {
            return self.close_seasonals();
        }
        if KeymapConfig::matches(&keys.half_page_down, key) {
            return self.scroll_browse_half_page(true);
        }
        if KeymapConfig::matches(&keys.half_page_up, key) {
            return self.scroll_browse_half_page(false);
        }
        if KeymapConfig::matches(&keys.browse_detail, key) {
            if self.selected_seasonal_item().is_some() {
                self.modal = ActiveModal::MediaDetail { scroll: 0 };
            }
            return Vec::new();
        }
        if KeymapConfig::matches(&keys.browse_view, key) {
            self.seasonals.view_mode = self.seasonals.view_mode.toggle();
            self.seasonals.offset = 0;
            self.seasonals.focus = FocusPane::Table;
            if self.seasonals.view_mode == BrowseViewMode::Grid {
                self.seasonals.grid_cols = self.seasonals.grid_cols.max(5);
                self.seasonals.grid_visible_rows = self.seasonals.grid_visible_rows.max(2);
            }
            self.set_brief_toast(format!("View: {}", self.seasonals.view_mode.label()));
            return self.ensure_seasonal_covers_commands();
        }
        if KeymapConfig::matches(&keys.toggle_media, key) {
            return self.toggle_browse_media_type();
        }
        if KeymapConfig::matches(&keys.browse_discover, key) {
            self.seasonals.hide_in_library = !self.seasonals.hide_in_library;
            self.seasonals.selected = 0;
            self.seasonals.offset = 0;
            self.seasonals.description_scroll = 0;
            self.rebuild_seasonal_visible_rows();
            let msg = if self.seasonals.hide_in_library {
                "Discover: hiding titles in your list"
            } else {
                "Showing all Browse titles"
            };
            self.set_brief_toast(msg.to_owned());
            return self.ensure_seasonal_covers_commands();
        }
        if KeymapConfig::matches(&keys.browse_sort, key) {
            self.seasonals.sort = self.seasonals.sort.next();
            self.seasonals.selected = 0;
            self.seasonals.offset = 0;
            self.seasonals.description_scroll = 0;
            self.rebuild_seasonal_visible_rows();
            self.set_brief_toast(format!("Sort: {}", self.seasonals.sort.label()));
            return self.ensure_seasonal_covers_commands();
        }
        if KeymapConfig::matches(&keys.search_add, key) {
            self.open_search_add();
            return Vec::new();
        }
        if KeymapConfig::matches(&keys.search, key) {
            self.seasonals.filter_active = true;
            return Vec::new();
        }
        if KeymapConfig::matches(&keys.browse_season_prev, key) {
            return self.step_season(-1);
        }
        if KeymapConfig::matches(&keys.browse_season_next, key) {
            return self.step_season(1);
        }
        if KeymapConfig::matches(&keys.browse_season_current, key) {
            return self.step_season(0);
        }
        if KeymapConfig::matches(&keys.browse_page_prev, key) {
            return self.browse_page_delta(-1);
        }
        if KeymapConfig::matches(&keys.browse_page_next, key) {
            return self.browse_page_delta(1);
        }
        if KeymapConfig::matches(&keys.browse_refresh, key) {
            if self.seasonals.page > 1 {
                let key = self.seasonals.page_key(self.seasonals.page);
                self.seasonals.page_cache.remove(&key);
                return self.go_to_browse_page(self.seasonals.page);
            }
            let (cur_s, cur_y) = AnimeSeason::current_from_unix(current_unix_secs());
            let (next_s, next_y) = cur_s.next(cur_y);
            let is_custom_season = self.seasonals.media_type == MediaType::Anime
                && self.seasonals.section.supports_season_step()
                && (self.seasonals.season, self.seasonals.year) != (cur_s, cur_y)
                && (self.seasonals.season, self.seasonals.year) != (next_s, next_y);
            return if is_custom_season {
                self.fetch_current_season(true)
            } else {
                self.fetch_browse(true)
            };
        }
        if KeymapConfig::matches(&keys.scroll_details_down, key) {
            if self.selected_seasonal_item().is_some() {
                let step = if key.code == KeyCode::PageDown { 5 } else { 1 };
                self.seasonals.description_scroll =
                    self.seasonals.description_scroll.saturating_add(step);
            }
            return Vec::new();
        }
        if KeymapConfig::matches(&keys.scroll_details_up, key) {
            if self.selected_seasonal_item().is_some() {
                let step = if key.code == KeyCode::PageUp { 5 } else { 1 };
                self.seasonals.description_scroll =
                    self.seasonals.description_scroll.saturating_sub(step);
            }
            return Vec::new();
        }
        if KeymapConfig::matches(&keys.browse_quick_add, key) {
            let Some(media) = self.selected_seasonal_item().cloned() else {
                return Vec::new();
            };
            return self.add_catalog_media_to_status(&media, LibraryStatus::Planning, true);
        }
        if KeymapConfig::matches(&keys.browse_status_picker, key) {
            if let Some(media) = self.selected_seasonal_item() {
                let existing = self.library_status_for(media.media_type, media.id);
                self.modal = ActiveModal::StatusPicker {
                    selected: existing
                        .map_or(LibraryStatus::Planning.index(), LibraryStatus::index),
                };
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

        let has_ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let has_alt = key.modifiers.contains(KeyModifiers::ALT);

        if has_ctrl {
            return match key.code {
                KeyCode::Char('n') => {
                    self.seasonals.focus = self.seasonals.focus.next();
                    Vec::new()
                },
                KeyCode::Char('p') => {
                    self.seasonals.focus = self.seasonals.focus.prev();
                    Vec::new()
                },
                _ => Vec::new(),
            };
        }

        if has_alt {
            return Vec::new();
        }

        match key.code {
            KeyCode::Esc => {
                if self.seasonals.filter_query.is_empty() {
                    self.close_seasonals()
                } else {
                    self.seasonals.filter_query.clear();
                    self.seasonals.description_scroll = 0;
                    self.rebuild_seasonal_visible_rows();
                    self.ensure_seasonal_covers_commands()
                }
            },
            KeyCode::Tab => {
                if self.seasonals.view_mode == BrowseViewMode::Grid {
                    let sections = BrowseSection::sections_for(self.seasonals.media_type);
                    let cur_idx = self.seasonals.section.index_in(self.seasonals.media_type);
                    let next_idx = (cur_idx + 1) % sections.len();
                    return self.switch_browse_section(sections[next_idx]);
                }
                self.seasonals.focus = if self.seasonals.focus == FocusPane::Sidebar {
                    FocusPane::Table
                } else {
                    FocusPane::Sidebar
                };
                Vec::new()
            },
            KeyCode::BackTab => {
                if self.seasonals.view_mode == BrowseViewMode::Grid {
                    let sections = BrowseSection::sections_for(self.seasonals.media_type);
                    let cur_idx = self.seasonals.section.index_in(self.seasonals.media_type);
                    let prev_idx = (cur_idx + sections.len() - 1) % sections.len();
                    return self.switch_browse_section(sections[prev_idx]);
                }
                self.seasonals.focus = if self.seasonals.focus == FocusPane::Sidebar {
                    FocusPane::Table
                } else {
                    FocusPane::Sidebar
                };
                Vec::new()
            },
            KeyCode::Char('h') | KeyCode::Left => {
                if matches!(
                    self.seasonals.view_mode,
                    BrowseViewMode::Carousel | BrowseViewMode::Grid
                ) {
                    if self.seasonals.focus == FocusPane::Table && self.seasonals.selected > 0 {
                        self.seasonals.selected -= 1;
                        self.seasonals.description_scroll = 0;
                        return self.ensure_seasonal_covers_commands();
                    }
                    Vec::new()
                } else if self.seasonals.focus == FocusPane::Sidebar {
                    self.seasonals.focus = FocusPane::Table;
                    Vec::new()
                } else {
                    self.seasonals.focus = FocusPane::Sidebar;
                    Vec::new()
                }
            },
            KeyCode::Char('l') | KeyCode::Right => {
                if matches!(
                    self.seasonals.view_mode,
                    BrowseViewMode::Carousel | BrowseViewMode::Grid
                ) {
                    if self.seasonals.focus == FocusPane::Table {
                        let total = self.seasonals.visible_indices.len();
                        if self.seasonals.selected + 1 < total {
                            self.seasonals.selected += 1;
                            self.seasonals.description_scroll = 0;
                            return self.ensure_seasonal_covers_commands();
                        }
                    }
                    Vec::new()
                } else {
                    self.seasonals.focus = FocusPane::Sidebar;
                    Vec::new()
                }
            },
            KeyCode::Char(c @ '1'..='5') => {
                if self.seasonals.view_mode == BrowseViewMode::Grid {
                    return Vec::new();
                }
                let idx = (c as usize) - ('1' as usize);
                if let Some(section) = BrowseSection::from_index_for(idx, self.seasonals.media_type)
                {
                    self.switch_browse_section(section)
                } else {
                    Vec::new()
                }
            },
            _ => self.handle_seasonals_focused_pane_key(key),
        }
    }

    fn scroll_browse_half_page(&mut self, down: bool) -> Vec<AppCommand> {
        if self.seasonals.focus == FocusPane::Details {
            if self.selected_seasonal_item().is_some() {
                self.seasonals.description_scroll = if down {
                    self.seasonals.description_scroll.saturating_add(5)
                } else {
                    self.seasonals.description_scroll.saturating_sub(5)
                };
            }
            return Vec::new();
        }
        let len = self.seasonals.visible_indices.len();
        if len == 0 {
            return Vec::new();
        }
        let step = if self.seasonals.view_mode == BrowseViewMode::Grid {
            self.seasonals.grid_cols.max(1) * 2
        } else {
            10
        };
        let next = if down {
            (self.seasonals.selected + step).min(len - 1)
        } else {
            self.seasonals.selected.saturating_sub(step)
        };
        if next != self.seasonals.selected {
            self.seasonals.selected = next;
            self.seasonals.description_scroll = 0;
            return self.ensure_seasonal_covers_commands();
        }
        Vec::new()
    }

    fn handle_seasonals_focused_pane_key(&mut self, key: KeyEvent) -> Vec<AppCommand> {
        let keys = &self.app_config.keys;
        let is_down = KeymapConfig::matches(&keys.move_down, key);
        let is_up = KeymapConfig::matches(&keys.move_up, key);
        let is_top = KeymapConfig::matches(&keys.top, key);
        let is_bottom = KeymapConfig::matches(&keys.bottom, key);

        match self.seasonals.focus {
            FocusPane::Sidebar => {
                let sections = BrowseSection::sections_for(self.seasonals.media_type);
                let cur_idx = self.seasonals.section.index_in(self.seasonals.media_type);
                if is_down {
                    if let Some(&section) = sections.get(cur_idx + 1) {
                        return self.switch_browse_section(section);
                    }
                    Vec::new()
                } else if is_up {
                    if cur_idx > 0
                        && let Some(&section) = sections.get(cur_idx - 1)
                    {
                        return self.switch_browse_section(section);
                    }
                    if cur_idx == 0
                        && matches!(
                            self.seasonals.view_mode,
                            BrowseViewMode::Carousel | BrowseViewMode::Grid
                        )
                    {
                        self.seasonals.focus = FocusPane::Table;
                    }
                    Vec::new()
                } else if is_top {
                    if let Some(&section) = sections.first() {
                        return self.switch_browse_section(section);
                    }
                    Vec::new()
                } else if is_bottom {
                    if let Some(&section) = sections.last() {
                        return self.switch_browse_section(section);
                    }
                    Vec::new()
                } else if matches!(key.code, KeyCode::Enter | KeyCode::Char(' ')) {
                    self.seasonals.focus = FocusPane::Table;
                    Vec::new()
                } else {
                    Vec::new()
                }
            },
            FocusPane::Table => {
                if is_down {
                    match self.seasonals.view_mode {
                        BrowseViewMode::Carousel => {
                            self.seasonals.focus = FocusPane::Sidebar;
                            Vec::new()
                        },
                        BrowseViewMode::Grid => {
                            let total = self.seasonals.visible_indices.len();
                            if total > 0 {
                                let cols = self.seasonals.grid_cols.max(1);
                                if self.seasonals.selected + cols < total {
                                    self.seasonals.selected += cols;
                                    self.seasonals.description_scroll = 0;
                                    return self.ensure_seasonal_covers_commands();
                                } else if (self.seasonals.selected / cols) < ((total - 1) / cols) {
                                    self.seasonals.selected = total - 1;
                                    self.seasonals.description_scroll = 0;
                                    return self.ensure_seasonal_covers_commands();
                                }
                            }
                            Vec::new()
                        },
                        BrowseViewMode::List => {
                            let total = self.seasonals.visible_indices.len();
                            if self.seasonals.selected + 1 < total {
                                self.seasonals.selected += 1;
                                self.seasonals.description_scroll = 0;
                                self.ensure_seasonal_covers_commands()
                            } else {
                                Vec::new()
                            }
                        },
                    }
                } else if is_up {
                    match self.seasonals.view_mode {
                        BrowseViewMode::Carousel => Vec::new(),
                        BrowseViewMode::Grid => {
                            let cols = self.seasonals.grid_cols.max(1);
                            if self.seasonals.selected >= cols {
                                self.seasonals.selected -= cols;
                                self.seasonals.description_scroll = 0;
                                self.ensure_seasonal_covers_commands()
                            } else {
                                Vec::new()
                            }
                        },
                        BrowseViewMode::List => {
                            if self.seasonals.selected >= 1 {
                                self.seasonals.selected -= 1;
                                self.seasonals.description_scroll = 0;
                                self.ensure_seasonal_covers_commands()
                            } else {
                                Vec::new()
                            }
                        },
                    }
                } else if is_top {
                    if !self.seasonals.visible_indices.is_empty() && self.seasonals.selected != 0 {
                        self.seasonals.selected = 0;
                        self.seasonals.offset = 0;
                        self.seasonals.description_scroll = 0;
                        return self.ensure_seasonal_covers_commands();
                    }
                    Vec::new()
                } else if is_bottom {
                    if let Some(last) = self.seasonals.visible_indices.len().checked_sub(1)
                        && self.seasonals.selected != last
                    {
                        self.seasonals.selected = last;
                        self.seasonals.description_scroll = 0;
                        return self.ensure_seasonal_covers_commands();
                    }
                    Vec::new()
                } else if key.code == KeyCode::Enter {
                    if self.seasonals.view_mode == BrowseViewMode::Grid {
                        if self.selected_seasonal_item().is_some() {
                            self.modal = ActiveModal::MediaDetail { scroll: 0 };
                        }
                        return Vec::new();
                    }
                    let Some(media) = self.selected_seasonal_item().cloned() else {
                        return Vec::new();
                    };
                    self.add_catalog_media_to_status(&media, LibraryStatus::Planning, true)
                } else {
                    Vec::new()
                }
            },
            FocusPane::Details => {
                if is_down {
                    self.seasonals.description_scroll =
                        self.seasonals.description_scroll.saturating_add(1);
                } else if is_up {
                    self.seasonals.description_scroll =
                        self.seasonals.description_scroll.saturating_sub(1);
                } else if is_top {
                    self.seasonals.description_scroll = 0;
                }
                Vec::new()
            },
        }
    }

    pub(super) fn handle_seasonals_filter_key(&mut self, key: KeyEvent) -> Vec<AppCommand> {
        let has_ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let has_alt = key.modifiers.contains(KeyModifiers::ALT);
        if has_ctrl || has_alt {
            return Vec::new();
        }

        match key.code {
            KeyCode::Esc => {
                self.seasonals.filter_query.clear();
                self.seasonals.filter_active = false;
                self.seasonals.description_scroll = 0;
                self.rebuild_seasonal_visible_rows();
                self.ensure_seasonal_covers_commands()
            },
            KeyCode::Enter | KeyCode::Tab => {
                self.seasonals.filter_active = false;
                Vec::new()
            },
            KeyCode::Backspace => {
                if self.seasonals.filter_query.pop().is_some() {
                    self.seasonals.description_scroll = 0;
                    self.rebuild_seasonal_visible_rows();
                    return self.ensure_seasonal_covers_commands();
                }
                Vec::new()
            },
            KeyCode::Char(ch) => {
                self.seasonals.filter_query.push(ch);
                self.seasonals.description_scroll = 0;
                self.rebuild_seasonal_visible_rows();
                self.ensure_seasonal_covers_commands()
            },
            _ => Vec::new(),
        }
    }

    pub(super) fn on_search_add_query_edited(&mut self) -> Vec<AppCommand> {
        self.search_add.error = None;
        let trimmed = self.search_add.query.trim().to_owned();
        if trimmed.is_empty() {
            self.search_add.last_searched_query.clear();
            self.search_add.results.clear();
            self.search_add.selected = 0;
            self.search_add.offset = 0;
            self.search_add.loading = false;
            self.search_add.debounce_deadline = None;
            self.search_add.request_seq = self.search_add.request_seq.wrapping_add(1);
            return Vec::new();
        }
        if !self.search_add.needs_search()
            && (!self.search_add.results.is_empty() || self.search_add.loading)
        {
            self.search_add.debounce_deadline = None;
            return Vec::new();
        }
        let media_type = self.search_add.media_type;
        let cache_key = (media_type, trimmed.to_ascii_lowercase());
        if let Some(cached) = self.search_add.cache.get(&cache_key).cloned() {
            self.search_add.loading = false;
            self.search_add.debounce_deadline = None;
            self.search_add.last_searched_query = trimmed;
            self.search_add.last_searched_type = media_type;
            self.search_add.results = cached;
            self.search_add.selected = 0;
            self.search_add.offset = 0;
            return self.ensure_search_add_covers_commands();
        }
        if trimmed.chars().count() >= 2 {
            self.search_add.loading = false;
            self.search_add.debounce_deadline = Some(Instant::now() + SEARCH_DEBOUNCE);
        } else {
            self.search_add.loading = false;
            self.search_add.debounce_deadline = None;
            self.search_add.last_searched_query.clear();
            self.search_add.results.clear();
            self.search_add.selected = 0;
            self.search_add.offset = 0;
        }
        Vec::new()
    }

    pub(super) fn handle_search_add_modal_key(&mut self, key: KeyEvent) -> Vec<AppCommand> {
        let has_ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let has_alt = key.modifiers.contains(KeyModifiers::ALT);

        if has_ctrl {
            return match key.code {
                KeyCode::Char('a') => {
                    self.search_add.move_home();
                    Vec::new()
                },
                KeyCode::Char('e') => {
                    self.search_add.move_end();
                    Vec::new()
                },
                KeyCode::Left => {
                    self.search_add.move_word_left();
                    Vec::new()
                },
                KeyCode::Right => {
                    self.search_add.move_word_right();
                    Vec::new()
                },
                KeyCode::Char('w') | KeyCode::Backspace => {
                    if self.search_add.delete_word_before() {
                        self.on_search_add_query_edited()
                    } else {
                        Vec::new()
                    }
                },
                KeyCode::Char('k') => {
                    if self.search_add.kill_to_end() {
                        self.on_search_add_query_edited()
                    } else {
                        Vec::new()
                    }
                },
                KeyCode::Char('u') => {
                    self.search_add.clear_query();
                    self.on_search_add_query_edited()
                },
                KeyCode::Char('p') => {
                    self.search_add.selected = self.search_add.selected.saturating_sub(1);
                    self.ensure_search_add_covers_commands()
                },
                KeyCode::Char('n' | 'j') => {
                    if self.search_add.selected + 1 < self.search_add.results.len() {
                        self.search_add.selected += 1;
                    }
                    self.ensure_search_add_covers_commands()
                },
                _ => Vec::new(),
            };
        }

        if has_alt {
            return match key.code {
                KeyCode::Char('b') | KeyCode::Left => {
                    self.search_add.move_word_left();
                    Vec::new()
                },
                KeyCode::Char('f') | KeyCode::Right => {
                    self.search_add.move_word_right();
                    Vec::new()
                },
                KeyCode::Backspace => {
                    if self.search_add.delete_word_before() {
                        self.on_search_add_query_edited()
                    } else {
                        Vec::new()
                    }
                },
                _ => Vec::new(),
            };
        }

        match key.code {
            KeyCode::Esc => {
                self.modal = ActiveModal::None;
                self.search_add.detail_open = false;
                self.search_add.debounce_deadline = None;
                Vec::new()
            },
            KeyCode::Tab => self.toggle_search_add_media_type(),
            KeyCode::Left => {
                self.search_add.move_left();
                Vec::new()
            },
            KeyCode::Right => {
                self.search_add.move_right();
                Vec::new()
            },
            KeyCode::Home => {
                self.search_add.move_home();
                Vec::new()
            },
            KeyCode::End => {
                self.search_add.move_end();
                Vec::new()
            },
            KeyCode::Up => {
                self.search_add.selected = self.search_add.selected.saturating_sub(1);
                self.ensure_search_add_covers_commands()
            },
            KeyCode::Down => {
                if self.search_add.selected + 1 < self.search_add.results.len() {
                    self.search_add.selected += 1;
                }
                self.ensure_search_add_covers_commands()
            },
            KeyCode::Enter => {
                if self.search_add.needs_search()
                    || ((self.search_add.results.is_empty() || self.search_add.error.is_some())
                        && !self.search_add.loading
                        && !self.search_add.query.trim().is_empty())
                {
                    self.trigger_search_add()
                } else if self.search_add.selected_media().is_some() {
                    self.search_add.detail_open = true;
                    self.modal = ActiveModal::MediaDetail { scroll: 0 };
                    Vec::new()
                } else {
                    Vec::new()
                }
            },
            KeyCode::Backspace => {
                if self.search_add.backspace() {
                    self.on_search_add_query_edited()
                } else {
                    Vec::new()
                }
            },
            KeyCode::Delete => {
                if self.search_add.delete() {
                    self.on_search_add_query_edited()
                } else {
                    Vec::new()
                }
            },
            KeyCode::Char(ch) => {
                self.search_add.insert_char(ch);
                self.on_search_add_query_edited()
            },
            _ => Vec::new(),
        }
    }
}
