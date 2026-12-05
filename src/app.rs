//! Application state machine, optimistic mutation reconciliation, and async event loop.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::current_unix_secs;

use crossterm::event::{
    Event as CrosstermEvent, EventStream, KeyCode, KeyEvent, KeyEventKind, KeyModifiers,
    MouseButton, MouseEvent, MouseEventKind,
};
use crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};
use futures::StreamExt;
use ratatui::Terminal;
use ratatui::backend::{Backend, ClearType, CrosstermBackend, WindowSize};
use ratatui::buffer::Cell;
use ratatui::layout::{Position, Rect, Size};
use ratatui_image::picker::Picker;
use tokio::sync::mpsc;

use crate::api::{AnilistClient, AnilistError, RateLimitInfo};
use crate::cache::{
    CoverCache, CoverLoaded, CoverLoader, cover_filename, load_library_snapshot_for,
    peek_snapshot_freshness_for, prune_cover_cache, remove_library_snapshot,
    save_library_snapshot_for,
};
use crate::config::{
    ANILIST_OAUTH_PIN, AppConfig, AuthSession, ScoreFormatPreference, ThemePalette, cache_dir,
    oauth_url, save_app_config, save_auth_session,
};
use crate::domain::{
    AnimeItem, EntryId, LibraryCollection, LibraryEntry, LibraryOverview, LibraryStatus, MediaId,
    MediaType, Point3Score, ScoreFormat, ScoreRaw, ScoreUpdate, SortDirection, SortField,
};
use crate::search::FuzzySearchEngine;

const PROGRESS_DEBOUNCE: Duration = Duration::from_millis(340);
const STARTUP_SNAPSHOT_FRESHNESS_SECS: u64 = 10;
const QUIT_FLUSH_TIMEOUT: Duration = Duration::from_secs(3);
const QUIT_FLUSH_PACE_DELAY: Duration = Duration::from_millis(150);
const TOAST_SHORT: Duration = Duration::from_secs(3);
const TOAST_LONG: Duration = Duration::from_secs(5);
const PREFETCH_RADIUS: usize = 5;
const DEFAULT_COVER_AREA: Rect = Rect::new(0, 0, 28, 16);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusPane {
    Sidebar,
    Table,
    Details,
}

impl FocusPane {
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Sidebar => Self::Table,
            Self::Table => Self::Details,
            Self::Details => Self::Sidebar,
        }
    }

    #[must_use]
    pub const fn prev(self) -> Self {
        match self {
            Self::Sidebar => Self::Details,
            Self::Table => Self::Sidebar,
            Self::Details => Self::Table,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarItem {
    Status(LibraryStatus),
    LogOut,
}

impl SidebarItem {
    pub const ALL: [Self; 7] = [
        Self::Status(LibraryStatus::Watching),
        Self::Status(LibraryStatus::Planning),
        Self::Status(LibraryStatus::Completed),
        Self::Status(LibraryStatus::Dropped),
        Self::Status(LibraryStatus::Paused),
        Self::Status(LibraryStatus::Repeating),
        Self::LogOut,
    ];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Status(status) => status.label(),
            Self::LogOut => "Sign Out",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterScope {
    CurrentList,
    AllLists,
}

impl FilterScope {
    #[must_use]
    pub const fn toggle(self) -> Self {
        match self {
            Self::CurrentList => Self::AllLists,
            Self::AllLists => Self::CurrentList,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveModal {
    None,
    StatusPicker { selected: usize },
    RatingPicker { selected: usize },
    SortPicker { selected: usize },
    NotesEditor,
    Help,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthField {
    ClientId,
    OpenUrl,
    Token,
    Submit,
}

impl AuthField {
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::ClientId => Self::OpenUrl,
            Self::OpenUrl => Self::Token,
            Self::Token => Self::Submit,
            Self::Submit => Self::ClientId,
        }
    }

    #[must_use]
    pub const fn prev(self) -> Self {
        match self {
            Self::ClientId => Self::Submit,
            Self::OpenUrl => Self::ClientId,
            Self::Token => Self::OpenUrl,
            Self::Submit => Self::Token,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthScreenState {
    pub client_id: String,
    pub token: String,
    pub focused: AuthField,
    pub submitting: bool,
    pub error: Option<String>,
}

impl AuthScreenState {
    #[must_use]
    pub fn oauth_url_preview(&self) -> Option<String> {
        oauth_url(&self.client_id).ok()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Screen {
    Auth(AuthScreenState),
    Library,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastLevel {
    Success,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    pub message: String,
    pub level: ToastLevel,
    pub expires_at: Instant,
}

/// Snapshot of pre-mutation state used to roll back failed optimistic updates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingRollback {
    Progress {
        previous_progress: u32,
        seq: u64,
    },
    Status {
        previous_status: LibraryStatus,
        previous_index: usize,
        previous_entry: LibraryEntry,
        seq: u64,
    },
    Score {
        previous_score: Option<ScoreRaw>,
        previous_progress: Option<u32>,
        seq: u64,
    },
    Notes {
        previous_notes: Option<String>,
        seq: u64,
    },
    Delete {
        previous_status: LibraryStatus,
        previous_index: usize,
        item: Box<AnimeItem>,
        seq: u64,
    },
}

impl PendingRollback {
    #[must_use]
    pub const fn seq(&self) -> u64 {
        match self {
            Self::Progress { seq, .. }
            | Self::Status { seq, .. }
            | Self::Score { seq, .. }
            | Self::Notes { seq, .. }
            | Self::Delete { seq, .. } => *seq,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppCommand {
    Authenticate {
        client_id: String,
        token: String,
    },
    FetchLibrary(MediaType),
    LoadMediaSnapshot(MediaType),
    ScheduleProgress {
        media_id: MediaId,
        progress: u32,
        rollback: PendingRollback,
    },
    SaveStatus {
        media_id: MediaId,
        status: LibraryStatus,
        rollback: PendingRollback,
    },
    SaveScore {
        media_id: MediaId,
        score: ScoreUpdate,
        rollback: PendingRollback,
    },
    SaveNotes {
        media_id: MediaId,
        notes: Option<String>,
        rollback: PendingRollback,
    },
    DeleteEntry {
        media_id: MediaId,
        entry_id: EntryId,
        rollback: PendingRollback,
    },
    EnsureCovers(Vec<(MediaId, String)>),
    SaveSnapshot {
        media_type: MediaType,
        prune_covers: bool,
    },
    RemoveSnapshot(String),
    SaveAuthSession(AuthSession),
    SaveAppConfig(AppConfig),
    OpenUrl(String),
    CopyUrl(String),
    Quit,
}

pub enum AppEvent {
    AuthSucceeded {
        client_id: String,
        token: String,
        username: String,
        rate_limit: RateLimitInfo,
    },
    AuthFailed {
        error: String,
        rate_limit: RateLimitInfo,
    },
    SnapshotLoaded {
        epoch: u64,
        media_type: MediaType,
        library: LibraryCollection,
    },
    LibraryLoaded {
        epoch: u64,
        media_type: MediaType,
        library: LibraryCollection,
        rate_limit: RateLimitInfo,
    },
    LibraryLoadFailed {
        epoch: u64,
        media_type: MediaType,
        error: String,
        is_auth_error: bool,
        rate_limit: RateLimitInfo,
    },
    EntrySaved {
        epoch: u64,
        media_id: MediaId,
        entry: LibraryEntry,
        rollback: PendingRollback,
        rate_limit: RateLimitInfo,
    },
    NotesSaved {
        epoch: u64,
        media_id: MediaId,
        notes: Option<String>,
        rollback: PendingRollback,
        rate_limit: RateLimitInfo,
    },
    EntryDeleted {
        epoch: u64,
        media_id: MediaId,
        rollback: PendingRollback,
        rate_limit: RateLimitInfo,
    },
    MutationFailed {
        epoch: u64,
        media_id: MediaId,
        rollback: PendingRollback,
        error: String,
        is_auth_error: bool,
        retry_after_secs: Option<u64>,
        rate_limit: RateLimitInfo,
    },
    Notice {
        message: String,
        level: ToastLevel,
    },
    CoverLoaded(CoverLoaded),
    Tick,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LayoutRegions {
    pub media_toggle: Rect,
    pub filter_bar: Rect,
    pub details_pane: Rect,
    pub details_info_area: Rect,
    pub table_pane: Rect,
    pub table_rows_area: Rect,
    pub sidebar_pane: Rect,
    pub sidebar_lists: Rect,
    pub sidebar_logout: Rect,
    pub compact_tabs: [Option<(Rect, SidebarItem)>; 7],
    pub footer_area: Rect,
    pub modal_popup: Rect,
    pub modal_list_area: Rect,
    pub help_theme_row: Rect,
    pub help_rating_row: Rect,
    pub help_accent_row: Rect,
    pub auth_client_id: Rect,
    pub auth_open_url: Rect,
    pub auth_token: Rect,
    pub auth_submit: Rect,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct PasteOutcome {
    pub changed: bool,
    pub commands: Vec<AppCommand>,
}

#[derive(Debug, Default)]
pub struct MouseOutcome {
    pub changed: bool,
    pub commands: Vec<AppCommand>,
}

impl MouseOutcome {
    #[must_use]
    pub const fn ignored() -> Self {
        Self {
            changed: false,
            commands: Vec::new(),
        }
    }

    #[must_use]
    pub const fn redraw() -> Self {
        Self {
            changed: true,
            commands: Vec::new(),
        }
    }

    #[must_use]
    pub const fn with_commands(commands: Vec<AppCommand>) -> Self {
        Self {
            changed: true,
            commands,
        }
    }
}

pub struct AppState {
    pub screen: Screen,
    pub palette: ThemePalette,
    pub media_type: MediaType,
    pub username: Option<String>,
    pub library: LibraryCollection,
    pub active_status: LibraryStatus,
    pub focus: FocusPane,
    pub sidebar_index: usize,
    pub table_selected: usize,
    pub table_offset: usize,
    pub filter_query: String,
    pub filter_active: bool,
    pub filter_scope: FilterScope,
    pub sort_field: SortField,
    pub sort_direction: SortDirection,
    pub description_scroll: u16,
    pub modal: ActiveModal,
    pub score_format_pref: ScoreFormatPreference,
    pub api_score_format: Option<ScoreFormat>,
    pub rating_input: String,
    pub rating_input_error: Option<String>,
    pub notes_input: String,
    pub syncing: bool,
    pub sync_tick: usize,
    pub rate_limit: RateLimitInfo,
    pub toast: Option<Toast>,
    pub last_cover_area: Rect,
    pub pending_reencode: Option<(MediaId, Rect)>,
    pub cover_cache: CoverCache,
    pub layout: LayoutRegions,
    pub visible_title_highlights: Vec<Vec<u32>>,
    app_config: AppConfig,
    auth_session: AuthSession,
    inactive_library: Option<LibraryCollection>,
    media_loaded: [bool; 2],
    visible_rows: Vec<(LibraryStatus, usize)>,
    search_engine: FuzzySearchEngine,
    cached_overview: Option<([usize; 6], LibraryOverview, u64)>,
    pending_reencode_accents: HashMap<MediaId, [u8; 3]>,
    session_epoch: u64,
    next_mutation_seq: u64,
    active_mutations: HashMap<MediaId, u64>,
    progress_rollback_base: HashMap<MediaId, u32>,
    clear_rating_input_on_edit: bool,
    next_airing_refresh_at: Option<u64>,
}

impl AppState {
    #[cfg(test)]
    #[must_use]
    pub fn new(palette: ThemePalette, auth: AuthSession) -> Self {
        Self::new_with_config(palette, AppConfig::default(), auth)
    }

    #[must_use]
    pub fn from_config(app_config: AppConfig, auth: AuthSession) -> Self {
        let palette = ThemePalette::from_config(&app_config);
        Self::new_with_config(palette, app_config, auth)
    }

    #[must_use]
    pub fn new_with_config(
        palette: ThemePalette,
        app_config: AppConfig,
        auth: AuthSession,
    ) -> Self {
        let screen = if auth.is_authenticated() {
            Screen::Library
        } else {
            Screen::Auth(AuthScreenState {
                client_id: auth.resolve_client_id().unwrap_or_default(),
                token: auth.access_token.clone().unwrap_or_default(),
                focused: AuthField::ClientId,
                submitting: false,
                error: None,
            })
        };

        let username = if auth.is_authenticated() {
            auth.username.clone()
        } else {
            None
        };
        let score_format_pref = app_config.score_format;
        let sort_field = app_config.sort_by;
        let sort_direction = app_config.sort_order;

        Self {
            screen,
            palette,
            media_type: MediaType::Anime,
            username,
            library: LibraryCollection::default(),
            active_status: LibraryStatus::Watching,
            focus: FocusPane::Table,
            sidebar_index: 0,
            table_selected: 0,
            table_offset: 0,
            filter_query: String::new(),
            filter_active: false,
            filter_scope: FilterScope::CurrentList,
            sort_field,
            sort_direction,
            description_scroll: 0,
            modal: ActiveModal::None,
            score_format_pref,
            api_score_format: None,
            rating_input: String::new(),
            rating_input_error: None,
            notes_input: String::new(),
            syncing: false,
            sync_tick: 0,
            rate_limit: RateLimitInfo::default(),
            toast: None,
            last_cover_area: Rect::default(),
            pending_reencode: None,
            cover_cache: CoverCache::default(),
            layout: LayoutRegions::default(),
            visible_title_highlights: Vec::new(),
            app_config,
            auth_session: auth,
            inactive_library: None,
            media_loaded: [false, false],
            visible_rows: Vec::new(),
            search_engine: FuzzySearchEngine::new(),
            cached_overview: None,
            pending_reencode_accents: HashMap::new(),
            session_epoch: 0,
            next_mutation_seq: 0,
            active_mutations: HashMap::new(),
            progress_rollback_base: HashMap::new(),
            clear_rating_input_on_edit: false,
            next_airing_refresh_at: None,
        }
    }

    #[must_use]
    pub fn effective_score_format(&self) -> ScoreFormat {
        self.score_format_pref.resolve(self.api_score_format)
    }

    #[must_use]
    pub fn theme_name(&self) -> &str {
        &self.app_config.theme
    }

    #[must_use]
    pub const fn config(&self) -> &AppConfig {
        &self.app_config
    }

    #[must_use]
    pub fn visible_rows(&self) -> &[(LibraryStatus, usize)] {
        &self.visible_rows
    }

    pub fn invalidate_overview(&mut self) {
        self.cached_overview = None;
    }

    #[must_use]
    pub fn overview(&mut self, now_unix: u64) -> ([usize; 6], LibraryOverview) {
        if let Some((counts, overview, cached_at_unix)) = self.cached_overview {
            let airing_crossed = self
                .next_airing_refresh_at
                .is_some_and(|refresh_at| cached_at_unix < refresh_at && now_unix >= refresh_at);
            if !airing_crossed && (now_unix / 60 == cached_at_unix / 60) {
                return (counts, overview);
            }
        }

        let computed = self.library.compute_overview(now_unix);
        self.cached_overview = Some((computed.0, computed.1, now_unix));
        computed
    }

    /// Monotonic epoch used to fence stale async responses across logout/re-auth.
    #[cfg(test)]
    #[must_use]
    pub const fn session_epoch(&self) -> u64 {
        self.session_epoch
    }

    #[must_use]
    pub fn visible_items(&self) -> Vec<&AnimeItem> {
        let mut items = Vec::with_capacity(self.visible_rows.len());
        for &(status, idx) in &self.visible_rows {
            if let Some(item) = self.library.items_for(status).get(idx) {
                items.push(item);
            }
        }
        items
    }

    #[cfg(test)]
    #[must_use]
    pub fn visible_len(&self) -> usize {
        self.visible_rows.len()
    }

    #[must_use]
    pub fn selected_item(&self) -> Option<&AnimeItem> {
        let &(status, idx) = self.visible_rows.get(self.table_selected)?;
        self.library.items_for(status).get(idx)
    }

    fn selected_site_url(&mut self) -> Option<String> {
        let item = self.selected_item()?;
        if let Some(url) = item.site_url.as_ref().filter(|u| !u.trim().is_empty()) {
            return Some(url.clone());
        }
        self.set_toast(
            "AniList link is unavailable for this anime.".to_owned(),
            ToastLevel::Warning,
        );
        None
    }

    #[must_use]
    pub fn active_toast(&self) -> Option<&Toast> {
        let now = Instant::now();
        self.toast.as_ref().filter(|t| now < t.expires_at)
    }

    #[must_use]
    pub fn active_modal_options_count(&self) -> usize {
        match self.modal {
            ActiveModal::StatusPicker { .. } => LibraryStatus::ALL.len() + 1,
            ActiveModal::RatingPicker { .. } => match self.effective_score_format() {
                ScoreFormat::Point3 => Point3Score::ALL.len() + 1,
                ScoreFormat::Point5 => 6,
                _ => 0,
            },
            ActiveModal::SortPicker { .. } => SortField::ALL.len(),
            ActiveModal::NotesEditor | ActiveModal::Help | ActiveModal::None => 0,
        }
    }

    pub fn rebuild_visible_rows(&mut self) {
        self.invalidate_overview();
        self.visible_rows.clear();
        self.visible_title_highlights.clear();

        let statuses: &[LibraryStatus] = match self.filter_scope {
            FilterScope::CurrentList => std::slice::from_ref(&self.active_status),
            FilterScope::AllLists => &LibraryStatus::ALL,
        };

        let trimmed = self.filter_query.trim();
        if trimmed.is_empty() {
            for &status in statuses {
                for idx in 0..self.library.items_for(status).len() {
                    self.visible_rows.push((status, idx));
                }
            }

            match self.sort_field {
                SortField::Updated => {
                    if self.sort_direction == SortDirection::Asc {
                        self.visible_rows.reverse();
                    }
                }
                field => {
                    let direction = self.sort_direction;
                    let now_unix = if field == SortField::Unwatched {
                        current_unix_secs()
                    } else {
                        0
                    };
                    let library = &self.library;
                    self.visible_rows
                        .sort_by(|&(status_a, idx_a), &(status_b, idx_b)| {
                            match (
                                library.get_by_loc((status_a, idx_a)),
                                library.get_by_loc((status_b, idx_b)),
                            ) {
                                (Some(a), Some(b)) => {
                                    field.compare_items_at(a, b, direction, now_unix)
                                }
                                _ => status_a
                                    .index()
                                    .cmp(&status_b.index())
                                    .then_with(|| idx_a.cmp(&idx_b)),
                            }
                        });
                }
            }
        } else {
            let mut hits = self
                .search_engine
                .filter_and_rank(&self.library, statuses, trimmed);
            let sort_field = self.sort_field;
            let sort_direction = self.sort_direction;
            let now_unix = if sort_field == SortField::Unwatched {
                current_unix_secs()
            } else {
                0
            };
            let library = &self.library;
            hits.sort_by(|a, b| {
                b.score.cmp(&a.score).then_with(|| {
                    match (
                        library.get_by_loc((a.status, a.item_idx)),
                        library.get_by_loc((b.status, b.item_idx)),
                    ) {
                        (Some(item_a), Some(item_b)) => {
                            sort_field.compare_items_at(item_a, item_b, sort_direction, now_unix)
                        }
                        _ => a
                            .status
                            .index()
                            .cmp(&b.status.index())
                            .then_with(|| a.item_idx.cmp(&b.item_idx)),
                    }
                })
            });

            self.visible_rows.reserve(hits.len());
            self.visible_title_highlights.reserve(hits.len());
            for hit in hits {
                self.visible_rows.push((hit.status, hit.item_idx));
                self.visible_title_highlights.push(hit.title_indices);
            }
        }

        if self.visible_rows.is_empty() {
            self.table_selected = 0;
            self.table_offset = 0;
        } else if self.table_selected >= self.visible_rows.len() {
            self.table_selected = self.visible_rows.len() - 1;
        }
        if self.table_selected == 0 {
            self.table_offset = 0;
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> Vec<AppCommand> {
        if key.kind != KeyEventKind::Press {
            return Vec::new();
        }

        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return vec![AppCommand::Quit];
        }

        match self.screen {
            Screen::Auth(_) => self.handle_auth_key(key),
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
                    AuthField::Token => {
                        auth.token.push_str(trimmed);
                        auth.error = None;
                        PasteOutcome {
                            changed: true,
                            commands: Vec::new(),
                        }
                    }
                    AuthField::OpenUrl | AuthField::Submit => PasteOutcome::default(),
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
                if self.modal != ActiveModal::None || !self.filter_active {
                    return PasteOutcome::default();
                }
                let sanitized = text.replace("\r\n", " ").replace(['\r', '\n'], " ");
                if sanitized.is_empty() {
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
        }
    }

    pub fn apply_event(&mut self, event: AppEvent) -> Vec<AppCommand> {
        match event {
            AppEvent::AuthSucceeded {
                client_id,
                token,
                username,
                rate_limit,
            } => {
                self.session_epoch = self.session_epoch.wrapping_add(1);
                self.rate_limit = rate_limit;
                self.auth_session.client_id = Some(client_id);
                self.auth_session.access_token = Some(token);
                self.auth_session.username = Some(username.clone());
                self.username = Some(username.clone());
                self.library = LibraryCollection::default();
                self.visible_rows.clear();
                self.visible_title_highlights.clear();
                self.invalidate_overview();
                self.cover_cache.clear();
                self.pending_reencode = None;
                self.pending_reencode_accents.clear();
                self.active_mutations.clear();
                self.progress_rollback_base.clear();
                self.next_airing_refresh_at = None;
                self.screen = Screen::Library;
                self.focus = FocusPane::Table;
                self.active_status = LibraryStatus::Watching;
                self.sidebar_index = 0;
                self.table_selected = 0;
                self.table_offset = 0;
                self.filter_query.clear();
                self.filter_active = false;
                self.filter_scope = FilterScope::CurrentList;
                self.description_scroll = 0;
                self.media_type = MediaType::Anime;
                self.inactive_library = None;
                self.media_loaded = [false, false];
                self.modal = ActiveModal::None;
                self.notes_input.clear();
                self.api_score_format = None;
                self.syncing = true;
                self.set_toast(format!("Signed in as {username}"), ToastLevel::Success);

                vec![
                    AppCommand::SaveAuthSession(self.auth_session.clone()),
                    AppCommand::FetchLibrary(MediaType::Anime),
                ]
            }
            AppEvent::AuthFailed { error, rate_limit } => {
                self.rate_limit = rate_limit;
                if let Screen::Auth(auth) = &mut self.screen {
                    auth.submitting = false;
                    auth.error = Some(error);
                }
                Vec::new()
            }
            AppEvent::SnapshotLoaded {
                epoch,
                media_type,
                mut library,
            } => {
                if epoch != self.session_epoch {
                    return Vec::new();
                }
                if media_type != self.media_type {
                    if self
                        .inactive_library
                        .as_ref()
                        .is_some_and(|l| !l.is_empty())
                    {
                        return Vec::new();
                    }
                    self.media_loaded[media_type.index()] = true;
                    if library.score_format.is_some() && self.api_score_format.is_none() {
                        self.api_score_format = library.score_format;
                    }
                    library.rebuild_search_indexes();
                    self.inactive_library = Some(library);
                    return Vec::new();
                }
                if !self.library.is_empty() || !self.active_mutations.is_empty() {
                    return Vec::new();
                }
                self.media_loaded[media_type.index()] = true;
                if library.score_format.is_some() {
                    self.api_score_format = library.score_format;
                }
                library.rebuild_search_indexes();
                self.library = library;
                self.invalidate_overview();
                self.recompute_next_airing_refresh(current_unix_secs());
                self.rebuild_visible_rows();
                self.ensure_covers_commands()
            }
            AppEvent::LibraryLoaded {
                epoch,
                media_type,
                mut library,
                rate_limit,
            } => {
                if epoch != self.session_epoch {
                    return Vec::new();
                }
                self.rate_limit = rate_limit;
                self.syncing = false;
                self.media_loaded[media_type.index()] = true;
                if library.score_format.is_some() {
                    self.api_score_format = library.score_format;
                }
                library.rebuild_search_indexes();

                if media_type != self.media_type {
                    self.inactive_library = Some(library);
                    return vec![AppCommand::SaveSnapshot {
                        media_type,
                        prune_covers: false,
                    }];
                }

                let prev_selected_id = self.selected_item().map(|item| item.id);

                if !self.active_mutations.is_empty() {
                    let in_flight_ids: Vec<MediaId> =
                        self.active_mutations.keys().copied().collect();
                    for media_id in in_flight_ids {
                        if let Some(local_item) = self.library.get(media_id).cloned() {
                            if let Some((server_status, server_idx)) =
                                library.find_by_media_id(media_id)
                            {
                                if server_status == local_item.entry.status {
                                    if let Some(slot) =
                                        library.items_for_mut(server_status).get_mut(server_idx)
                                    {
                                        slot.entry = local_item.entry;
                                    }
                                } else if let Some((_, _, mut server_item)) =
                                    library.remove_item(media_id)
                                {
                                    server_item.entry = local_item.entry;
                                    library
                                        .items_for_mut(local_item.entry.status)
                                        .insert(0, server_item);
                                }
                            } else {
                                library
                                    .items_for_mut(local_item.entry.status)
                                    .insert(0, local_item);
                            }
                        } else {
                            // Optimistic delete is still in-flight; keep item removed locally.
                            library.remove_item(media_id);
                        }
                    }
                }

                for status in LibraryStatus::ALL {
                    for item in library.items_for(status) {
                        if let Some(prev) = self.library.get(item.id)
                            && prev.cover_url != item.cover_url
                        {
                            let _ = self.cover_cache.take(item.id);
                            self.pending_reencode_accents.remove(&item.id);
                        }
                    }
                }

                self.library = library;
                self.invalidate_overview();
                self.recompute_next_airing_refresh(current_unix_secs());
                self.rebuild_visible_rows();

                if let Some(prev_id) = prev_selected_id {
                    self.select_media_id_if_visible(prev_id);
                }

                let mut cmds = vec![AppCommand::SaveSnapshot {
                    media_type,
                    prune_covers: media_type == MediaType::Anime,
                }];
                cmds.extend(self.ensure_covers_commands());
                cmds
            }
            AppEvent::LibraryLoadFailed {
                epoch,
                media_type: _,
                error,
                is_auth_error,
                rate_limit,
            } => {
                if epoch != self.session_epoch {
                    return Vec::new();
                }
                self.rate_limit = rate_limit;
                self.syncing = false;
                if is_auth_error {
                    return self.redirect_to_auth(
                        "AniList rejected your token (401). Please re-authenticate.".to_owned(),
                    );
                }
                self.set_toast(error, ToastLevel::Error);
                Vec::new()
            }
            AppEvent::EntrySaved {
                epoch,
                media_id,
                entry,
                rollback,
                rate_limit,
            } => {
                if epoch != self.session_epoch {
                    return Vec::new();
                }
                self.rate_limit = rate_limit;
                let latest_seq = self.active_mutations.get(&media_id).copied();
                if latest_seq != Some(rollback.seq()) {
                    // A newer optimistic edit is pending/in-flight; keep newer local values,
                    // though we can record the newly assigned EntryId if it was missing.
                    if let Some(entry_id) = entry.id
                        && let Some(item) = self.library.get_mut(media_id)
                        && item.entry.id.is_none()
                    {
                        item.entry.id = Some(entry_id);
                    }
                    return Vec::new();
                }

                self.active_mutations.remove(&media_id);
                self.progress_rollback_base.remove(&media_id);

                let prev_selected_id = self.selected_item().map(|item| item.id);
                if let Some((current_status, idx)) = self.library.find_by_media_id(media_id) {
                    if let Some(item) = self.library.items_for_mut(current_status).get_mut(idx) {
                        item.entry = entry;
                    }
                    if current_status != entry.status {
                        self.library
                            .move_item(media_id, current_status, entry.status);
                    }
                }

                self.invalidate_overview();
                self.recompute_next_airing_refresh(current_unix_secs());
                self.rebuild_visible_rows();
                if let Some(prev_id) = prev_selected_id {
                    self.select_media_id_if_visible(prev_id);
                }

                let mut cmds = vec![AppCommand::SaveSnapshot {
                    media_type: self.media_type,
                    prune_covers: false,
                }];
                if self.selected_item().map(|item| item.id) != prev_selected_id {
                    self.description_scroll = 0;
                    cmds.extend(self.ensure_covers_commands());
                }
                cmds
            }
            AppEvent::NotesSaved {
                epoch,
                media_id,
                notes,
                rollback,
                rate_limit,
            } => {
                if epoch != self.session_epoch {
                    return Vec::new();
                }
                self.rate_limit = rate_limit;
                if self.active_mutations.get(&media_id).copied() != Some(rollback.seq()) {
                    return Vec::new();
                }
                self.active_mutations.remove(&media_id);
                if let Some(item) = self.library.get_mut(media_id) {
                    item.notes = notes;
                } else if let Some(inactive) = self.inactive_library.as_mut()
                    && let Some(item) = inactive.get_mut(media_id)
                {
                    item.notes = notes;
                }
                vec![AppCommand::SaveSnapshot {
                    media_type: self.media_type,
                    prune_covers: false,
                }]
            }
            AppEvent::EntryDeleted {
                epoch,
                media_id,
                rollback,
                rate_limit,
            } => {
                if epoch != self.session_epoch {
                    return Vec::new();
                }
                self.rate_limit = rate_limit;
                if self.active_mutations.get(&media_id).copied() == Some(rollback.seq()) {
                    self.active_mutations.remove(&media_id);
                    self.progress_rollback_base.remove(&media_id);
                    self.invalidate_overview();
                    self.recompute_next_airing_refresh(current_unix_secs());
                    self.set_toast("Removed from library.".to_owned(), ToastLevel::Success);
                    return vec![AppCommand::SaveSnapshot {
                        media_type: self.media_type,
                        prune_covers: false,
                    }];
                }
                Vec::new()
            }
            AppEvent::MutationFailed {
                epoch,
                media_id,
                rollback,
                error,
                is_auth_error,
                retry_after_secs,
                rate_limit,
            } => {
                if epoch != self.session_epoch {
                    return Vec::new();
                }
                self.rate_limit = rate_limit;
                let prev_selected_id = self.selected_item().map(|item| item.id);

                if self.active_mutations.get(&media_id).copied() == Some(rollback.seq()) {
                    self.active_mutations.remove(&media_id);
                    self.progress_rollback_base.remove(&media_id);
                    self.apply_rollback(media_id, rollback);
                    self.invalidate_overview();
                    self.rebuild_visible_rows();
                    if let Some(prev_id) = prev_selected_id {
                        self.select_media_id_if_visible(prev_id);
                    }
                }

                if is_auth_error {
                    return self.redirect_to_auth(
                        "Authentication expired or invalid (401). Please enter a new token."
                            .to_owned(),
                    );
                }

                if let Some(secs) = retry_after_secs {
                    self.set_toast(
                        format!("Rate limited by AniList; retry in {secs}s"),
                        ToastLevel::Warning,
                    );
                } else {
                    self.set_toast(error, ToastLevel::Error);
                }

                if self.selected_item().map(|item| item.id) != prev_selected_id {
                    self.description_scroll = 0;
                    return self.ensure_covers_commands();
                }
                Vec::new()
            }
            AppEvent::Notice { message, level } => {
                self.set_toast(message, level);
                Vec::new()
            }
            AppEvent::CoverLoaded(loaded) => {
                match loaded.result {
                    Ok(proto) => {
                        let accent = loaded
                            .accent
                            .or_else(|| self.pending_reencode_accents.remove(&loaded.media_id));
                        self.cover_cache
                            .insert_with_accent(loaded.media_id, proto, accent);
                    }
                    Err(_) => {
                        self.pending_reencode_accents.remove(&loaded.media_id);
                        self.cover_cache.mark_failed(loaded.media_id);
                    }
                }
                Vec::new()
            }
            AppEvent::Tick => {
                if self.syncing {
                    self.sync_tick = self.sync_tick.wrapping_add(1);
                }
                if let Some(toast) = &self.toast
                    && Instant::now() >= toast.expires_at
                {
                    self.toast = None;
                }
                if let Some(refresh_at) = self.next_airing_refresh_at {
                    let now = current_unix_secs();
                    if now >= refresh_at {
                        self.invalidate_overview();
                        self.recompute_next_airing_refresh(now);
                        if self.sort_field == SortField::Unwatched {
                            let prev_selected_id = self.selected_item().map(|item| item.id);
                            self.rebuild_visible_rows();
                            if let Some(prev_id) = prev_selected_id {
                                self.select_media_id_if_visible(prev_id);
                            }
                        }
                    }
                }
                Vec::new()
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

        match key.code {
            KeyCode::Tab | KeyCode::Down => {
                auth.focused = auth.focused.next();
                Vec::new()
            }
            KeyCode::BackTab | KeyCode::Up => {
                auth.focused = auth.focused.prev();
                Vec::new()
            }
            KeyCode::Esc => vec![AppCommand::Quit],
            KeyCode::Enter => match auth.focused {
                AuthField::ClientId => {
                    auth.focused = auth.focused.next();
                    Vec::new()
                }
                AuthField::OpenUrl => open_auth_url(auth),
                AuthField::Token => {
                    if !auth.client_id.trim().is_empty() && !auth.token.trim().is_empty() {
                        submit_auth_form(auth)
                    } else {
                        auth.focused = auth.focused.next();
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
        if rect_contains(layout.auth_client_id, col, row) {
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

        let (col, row) = (mouse.column, mouse.row);
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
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
                    ActiveModal::None | ActiveModal::NotesEditor => MouseOutcome::ignored(),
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

        if self.filter_active {
            return self.handle_filter_key(key);
        }

        let has_ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let has_alt = key.modifiers.contains(KeyModifiers::ALT);

        if has_ctrl {
            return match key.code {
                KeyCode::Char('n') => {
                    self.focus = self.focus.next();
                    Vec::new()
                }
                KeyCode::Char('p') => {
                    self.focus = self.focus.prev();
                    Vec::new()
                }
                KeyCode::Char('a') => {
                    self.filter_scope = self.filter_scope.toggle();
                    self.description_scroll = 0;
                    self.rebuild_visible_rows();
                    self.ensure_covers_commands()
                }
                _ => Vec::new(),
            };
        }

        if has_alt {
            return Vec::new();
        }

        match key.code {
            KeyCode::Char('q') => return vec![AppCommand::Quit],
            KeyCode::Char('?') | KeyCode::Char(',') => {
                self.modal = ActiveModal::Help;
                return Vec::new();
            }
            KeyCode::Char('m') => return self.toggle_media_type(),
            KeyCode::Char('R') => {
                if self.username.is_some() && !self.syncing {
                    self.syncing = true;
                    return vec![AppCommand::FetchLibrary(self.media_type)];
                }
                return Vec::new();
            }
            KeyCode::Char('/') => {
                self.filter_active = true;
                return Vec::new();
            }
            KeyCode::Char('s') => {
                self.modal = ActiveModal::SortPicker {
                    selected: self.sort_field.index(),
                };
                return Vec::new();
            }
            KeyCode::Char('S') => {
                return self.apply_sort(self.sort_field, self.sort_direction.toggle());
            }
            KeyCode::Esc => {
                if !self.filter_query.is_empty() {
                    self.filter_query.clear();
                    self.description_scroll = 0;
                    self.rebuild_visible_rows();
                    return self.ensure_covers_commands();
                }
                return Vec::new();
            }
            KeyCode::Tab => {
                self.focus = self.focus.next();
                return Vec::new();
            }
            KeyCode::BackTab => {
                self.focus = self.focus.prev();
                return Vec::new();
            }
            KeyCode::Char('h') | KeyCode::Left => {
                self.focus = self.focus.next();
                return Vec::new();
            }
            KeyCode::Char('l') | KeyCode::Right => {
                self.focus = self.focus.prev();
                return Vec::new();
            }
            KeyCode::Char(c @ '1'..='6') => {
                let idx = (c as usize) - ('1' as usize);
                if let Some(status) = LibraryStatus::from_index(idx) {
                    return self.switch_active_status(status);
                }
                return Vec::new();
            }
            KeyCode::Char('+') | KeyCode::Char('=') | KeyCode::Char('i') => {
                return self.mutate_progress(1);
            }
            KeyCode::Char('-') | KeyCode::Char('d') => {
                return self.mutate_progress(-1);
            }
            KeyCode::Char('a') => {
                if let Some(item) = self.selected_item() {
                    self.modal = ActiveModal::StatusPicker {
                        selected: item.entry.status.index(),
                    };
                }
                return Vec::new();
            }
            KeyCode::Char('r') => {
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
                        ScoreFormat::Point10Decimal
                        | ScoreFormat::Point10
                        | ScoreFormat::Point100 => {
                            self.rating_input = format.format_input_initial(item.entry.score);
                            self.rating_input_error = None;
                            self.clear_rating_input_on_edit = true;
                            self.modal = ActiveModal::RatingPicker { selected: 0 };
                        }
                    }
                }
                return Vec::new();
            }
            KeyCode::Char('n') => {
                if let Some(item) = self.selected_item() {
                    self.notes_input = item.notes.clone().unwrap_or_default();
                    self.modal = ActiveModal::NotesEditor;
                }
                return Vec::new();
            }
            KeyCode::Char('v') => {
                if let Some(url) = self.selected_site_url() {
                    return vec![AppCommand::OpenUrl(url)];
                }
                return Vec::new();
            }
            KeyCode::Char('V') => {
                if let Some(url) = self.selected_site_url() {
                    return vec![AppCommand::CopyUrl(url)];
                }
                return Vec::new();
            }
            KeyCode::Char('J') => {
                if self.selected_item().is_some() {
                    self.description_scroll = self.description_scroll.saturating_add(1);
                }
                return Vec::new();
            }
            KeyCode::Char('K') => {
                if self.selected_item().is_some() {
                    self.description_scroll = self.description_scroll.saturating_sub(1);
                }
                return Vec::new();
            }
            KeyCode::PageDown => {
                if self.selected_item().is_some() {
                    self.description_scroll = self.description_scroll.saturating_add(5);
                }
                return Vec::new();
            }
            KeyCode::PageUp => {
                if self.selected_item().is_some() {
                    self.description_scroll = self.description_scroll.saturating_sub(5);
                }
                return Vec::new();
            }
            _ => {}
        }

        self.handle_focused_pane_key(key)
    }

    fn handle_focused_pane_key(&mut self, key: KeyEvent) -> Vec<AppCommand> {
        match self.focus {
            FocusPane::Sidebar => match key.code {
                KeyCode::Char('j') | KeyCode::Down => {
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
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    if self.sidebar_index > 0 {
                        self.sidebar_index -= 1;
                        if let Some(SidebarItem::Status(status)) =
                            SidebarItem::ALL.get(self.sidebar_index).copied()
                        {
                            return self.switch_active_status(status);
                        }
                    }
                    Vec::new()
                }
                KeyCode::Char('g') | KeyCode::Home => {
                    self.sidebar_index = 0;
                    if let Some(SidebarItem::Status(status)) =
                        SidebarItem::ALL.get(self.sidebar_index).copied()
                    {
                        return self.switch_active_status(status);
                    }
                    Vec::new()
                }
                KeyCode::Char('G') | KeyCode::End => {
                    self.sidebar_index = SidebarItem::ALL.len().saturating_sub(1);
                    Vec::new()
                }
                KeyCode::Enter | KeyCode::Char(' ') => {
                    match SidebarItem::ALL.get(self.sidebar_index).copied() {
                        Some(SidebarItem::Status(status)) => {
                            self.focus = FocusPane::Table;
                            self.switch_active_status(status)
                        }
                        Some(SidebarItem::LogOut) => self.perform_logout(),
                        None => Vec::new(),
                    }
                }
                _ => Vec::new(),
            },
            FocusPane::Table => match key.code {
                KeyCode::Char('j') | KeyCode::Down => {
                    if self.table_selected + 1 < self.visible_rows.len() {
                        self.table_selected += 1;
                        self.description_scroll = 0;
                        return self.ensure_covers_commands();
                    }
                    Vec::new()
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    if self.table_selected > 0 {
                        self.table_selected -= 1;
                        self.description_scroll = 0;
                        return self.ensure_covers_commands();
                    }
                    Vec::new()
                }
                KeyCode::Char('g') | KeyCode::Home => {
                    if !self.visible_rows.is_empty() && self.table_selected != 0 {
                        self.table_selected = 0;
                        self.table_offset = 0;
                        self.description_scroll = 0;
                        return self.ensure_covers_commands();
                    }
                    Vec::new()
                }
                KeyCode::Char('G') | KeyCode::End => {
                    if let Some(last) = self.visible_rows.len().checked_sub(1)
                        && self.table_selected != last
                    {
                        self.table_selected = last;
                        self.description_scroll = 0;
                        return self.ensure_covers_commands();
                    }
                    Vec::new()
                }
                KeyCode::Enter => {
                    if self.selected_item().is_some() {
                        self.focus = FocusPane::Details;
                    }
                    Vec::new()
                }
                _ => Vec::new(),
            },
            FocusPane::Details => match key.code {
                KeyCode::Char('j') | KeyCode::Down => {
                    self.description_scroll = self.description_scroll.saturating_add(1);
                    Vec::new()
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    self.description_scroll = self.description_scroll.saturating_sub(1);
                    Vec::new()
                }
                KeyCode::Char('g') | KeyCode::Home => {
                    self.description_scroll = 0;
                    Vec::new()
                }
                _ => Vec::new(),
            },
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
            return self.handle_notes_modal_key(key);
        }

        let has_ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let has_alt = key.modifiers.contains(KeyModifiers::ALT);
        if has_ctrl || has_alt {
            return Vec::new();
        }

        let count = self.active_modal_options_count();

        match self.modal {
            ActiveModal::None | ActiveModal::NotesEditor => Vec::new(),
            ActiveModal::Help => match key.code {
                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('?') | KeyCode::Enter => {
                    self.modal = ActiveModal::None;
                    self.notes_input.clear();
                    Vec::new()
                }
                KeyCode::Char('t') => self.cycle_theme(),
                KeyCode::Char('s') => self.cycle_score_format(),
                KeyCode::Char('c') => self.toggle_adaptive_cover_accent(),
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
            KeyCode::Up | KeyCode::Char('k') | KeyCode::Char('+') | KeyCode::Char('=') => {
                self.step_rating_input(format, 1);
                Vec::new()
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Char('-') => {
                self.step_rating_input(format, -1);
                Vec::new()
            }
            KeyCode::PageUp => {
                let step = if format == ScoreFormat::Point10 {
                    2
                } else {
                    10
                };
                self.step_rating_input(format, step);
                Vec::new()
            }
            KeyCode::PageDown => {
                let step = if format == ScoreFormat::Point10 {
                    -2
                } else {
                    -10
                };
                self.step_rating_input(format, step);
                Vec::new()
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
        self.set_toast(format!("Switched to {}", next.label()), ToastLevel::Success);

        let mut cmds = Vec::new();
        if self.username.is_some() && !self.media_loaded[next.index()] {
            cmds.push(AppCommand::LoadMediaSnapshot(next));
        }
        cmds.extend(self.ensure_covers_commands());
        cmds
    }

    fn perform_logout(&mut self) -> Vec<AppCommand> {
        self.session_epoch = self.session_epoch.wrapping_add(1);
        let old_username = self.username.take();
        self.auth_session.clear_credentials();
        self.media_type = MediaType::Anime;
        self.library = LibraryCollection::default();
        self.inactive_library = None;
        self.media_loaded = [false, false];
        self.visible_rows.clear();
        self.visible_title_highlights.clear();
        self.invalidate_overview();
        self.active_status = LibraryStatus::Watching;
        self.focus = FocusPane::Table;
        self.sidebar_index = 0;
        self.table_selected = 0;
        self.table_offset = 0;
        self.filter_query.clear();
        self.filter_active = false;
        self.filter_scope = FilterScope::CurrentList;
        self.description_scroll = 0;
        self.modal = ActiveModal::None;
        self.notes_input.clear();
        self.api_score_format = None;
        self.syncing = false;
        self.toast = None;
        self.pending_reencode = None;
        self.pending_reencode_accents.clear();
        self.cover_cache.clear();
        self.active_mutations.clear();
        self.progress_rollback_base.clear();

        self.screen = Screen::Auth(AuthScreenState {
            client_id: self.auth_session.resolve_client_id().unwrap_or_default(),
            token: String::new(),
            focused: AuthField::ClientId,
            submitting: false,
            error: None,
        });

        let mut cmds = vec![AppCommand::SaveAuthSession(self.auth_session.clone())];
        if let Some(username) = old_username {
            cmds.push(AppCommand::RemoveSnapshot(username));
        }
        cmds
    }

    fn redirect_to_auth(&mut self, error_message: String) -> Vec<AppCommand> {
        self.session_epoch = self.session_epoch.wrapping_add(1);
        self.auth_session.clear_credentials();
        self.username = None;
        self.library = LibraryCollection::default();
        self.visible_rows.clear();
        self.visible_title_highlights.clear();
        self.invalidate_overview();
        self.table_selected = 0;
        self.table_offset = 0;
        self.description_scroll = 0;
        self.syncing = false;
        self.modal = ActiveModal::None;
        self.notes_input.clear();
        self.api_score_format = None;
        self.filter_query.clear();
        self.filter_active = false;
        self.pending_reencode = None;
        self.pending_reencode_accents.clear();
        self.cover_cache.clear();
        self.active_mutations.clear();
        self.progress_rollback_base.clear();

        let client_id = self.auth_session.resolve_client_id().unwrap_or_default();
        let focused = if client_id.is_empty() {
            AuthField::ClientId
        } else {
            AuthField::Token
        };

        self.screen = Screen::Auth(AuthScreenState {
            client_id,
            token: String::new(),
            focused,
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
        let Some(&(bucket_status, idx)) = self.visible_rows.get(self.table_selected) else {
            return Vec::new();
        };
        let Some(item) = self.library.items_for(bucket_status).get(idx) else {
            return Vec::new();
        };
        let media_id = item.id;
        let current_entry = item.entry;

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

        let previous_index = self
            .library
            .items_for(bucket_status)
            .iter()
            .position(|entry| entry.id == media_id)
            .unwrap_or(idx);
        let mut previous_entry = current_entry;
        if let Some(base_progress) = self.progress_rollback_base.remove(&media_id) {
            previous_entry.progress = base_progress;
        }

        self.library
            .move_item(media_id, bucket_status, target_status);
        let seq = self.next_mutation_seq();
        self.active_mutations.insert(media_id, seq);
        self.description_scroll = 0;
        self.invalidate_overview();
        self.rebuild_visible_rows();
        self.select_media_id_if_visible(media_id);

        let mut cmds = vec![AppCommand::SaveStatus {
            media_id,
            status: target_status,
            rollback: PendingRollback::Status {
                previous_status: bucket_status,
                previous_index,
                previous_entry,
                seq,
            },
        }];
        cmds.extend(self.ensure_covers_commands());
        cmds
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

    fn apply_rollback(&mut self, media_id: MediaId, rollback: PendingRollback) {
        match rollback {
            PendingRollback::Progress {
                previous_progress, ..
            } => {
                if let Some(item) = self.library.get_mut(media_id) {
                    item.entry.progress = previous_progress;
                }
            }
            PendingRollback::Status {
                previous_status,
                previous_index,
                previous_entry,
                ..
            } => {
                if let Some((_, _, mut item)) = self.library.remove_item(media_id) {
                    item.entry = previous_entry;
                    self.library
                        .restore_item(previous_status, previous_index, item);
                }
            }
            PendingRollback::Score {
                previous_score,
                previous_progress,
                ..
            } => {
                if let Some(item) = self.library.get_mut(media_id) {
                    item.entry.score = previous_score;
                    if let Some(previous_progress) = previous_progress {
                        item.entry.progress = previous_progress;
                    }
                }
            }
            PendingRollback::Notes { previous_notes, .. } => {
                if let Some(item) = self.library.get_mut(media_id) {
                    item.notes = previous_notes;
                } else if let Some(inactive) = self.inactive_library.as_mut()
                    && let Some(item) = inactive.get_mut(media_id)
                {
                    item.notes = previous_notes;
                }
            }
            PendingRollback::Delete {
                previous_status,
                previous_index,
                item,
                ..
            } => {
                self.library
                    .restore_item(previous_status, previous_index, *item);
            }
        }
    }

    fn ensure_covers_commands(&self) -> Vec<AppCommand> {
        if self.visible_rows.is_empty() {
            return Vec::new();
        }

        let center = self
            .table_selected
            .min(self.visible_rows.len().saturating_sub(1));
        let start = center.saturating_sub(PREFETCH_RADIUS);
        let end = (center + PREFETCH_RADIUS).min(self.visible_rows.len().saturating_sub(1));

        let mut targets = Vec::with_capacity(end - start + 1);
        self.push_cover_target(center, &mut targets);
        for offset in 1..=PREFETCH_RADIUS {
            let next = center + offset;
            if next <= end {
                self.push_cover_target(next, &mut targets);
            }
            if center >= offset {
                let prev = center - offset;
                if prev >= start {
                    self.push_cover_target(prev, &mut targets);
                }
            }
        }

        if targets.is_empty() {
            Vec::new()
        } else {
            vec![AppCommand::EnsureCovers(targets)]
        }
    }

    fn push_cover_target(&self, visible_idx: usize, targets: &mut Vec<(MediaId, String)>) {
        let Some(&(status, idx)) = self.visible_rows.get(visible_idx) else {
            return;
        };
        let Some(item) = self.library.items_for(status).get(idx) else {
            return;
        };
        if let Some(url) = item.cover_url.as_ref().filter(|u| !u.trim().is_empty()) {
            targets.push((item.id, url.clone()));
        }
    }

    fn select_media_id_if_visible(&mut self, media_id: MediaId) {
        if let Some(pos) = self.visible_rows.iter().position(|&(status, idx)| {
            self.library
                .items_for(status)
                .get(idx)
                .is_some_and(|item| item.id == media_id)
        }) {
            self.table_selected = pos;
        }
    }

    fn recompute_next_airing_refresh(&mut self, now_unix: u64) {
        self.next_airing_refresh_at = [
            LibraryStatus::Watching,
            LibraryStatus::Paused,
            LibraryStatus::Repeating,
        ]
        .into_iter()
        .flat_map(|status| self.library.items_for(status))
        .filter(|item| item.is_releasing())
        .filter_map(|item| item.next_airing)
        .map(|next| next.airing_at)
        .filter(|&airing_at| airing_at > now_unix)
        .min();
    }

    fn next_mutation_seq(&mut self) -> u64 {
        self.next_mutation_seq = self.next_mutation_seq.wrapping_add(1);
        self.next_mutation_seq
    }

    fn set_toast(&mut self, message: String, level: ToastLevel) {
        let duration = match level {
            ToastLevel::Success => TOAST_SHORT,
            ToastLevel::Warning | ToastLevel::Error => TOAST_LONG,
        };
        self.toast = Some(Toast {
            message,
            level,
            expires_at: Instant::now() + duration,
        });
    }
}

fn rect_contains(rect: Rect, col: u16, row: u16) -> bool {
    rect.width > 0
        && rect.height > 0
        && col >= rect.x
        && col < rect.x.saturating_add(rect.width)
        && row >= rect.y
        && row < rect.y.saturating_add(rect.height)
}

fn open_auth_url(auth: &mut AuthScreenState) -> Vec<AppCommand> {
    match oauth_url(&auth.client_id) {
        Ok(url) => {
            auth.error = None;
            vec![AppCommand::OpenUrl(url)]
        }
        Err(_) => {
            auth.error = Some("Enter your AniList Client ID first.".to_owned());
            Vec::new()
        }
    }
}

fn submit_auth_form(auth: &mut AuthScreenState) -> Vec<AppCommand> {
    let client_id = auth.client_id.trim();
    if client_id.is_empty() {
        auth.error = Some("Client ID is required.".to_owned());
        return Vec::new();
    }
    let Some(token) = extract_access_token(&auth.token) else {
        auth.error = Some(if auth.token.contains("error=") {
            format!(
                "AniList returned an OAuth error. Set the app's Redirect URL to {ANILIST_OAUTH_PIN} and try again."
            )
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
/// Accepts a bare JWT, a `Bearer ...` header value, or a full auth-pin
/// callback URL containing `access_token=...`, so users can paste the
/// callback URL instead of hunting for the token fragment.
fn extract_access_token(input: &str) -> Option<String> {
    let text = input.trim().trim_matches(|c| c == '"' || c == '\'');
    if text.is_empty() {
        return None;
    }
    if text.contains("error=") && !text.contains("access_token=") {
        return None;
    }
    let candidate = match text.split_once("access_token=") {
        Some((_, rest)) => rest.split(['&', '#']).next().unwrap_or(rest),
        None => text
            .strip_prefix("Bearer ")
            .or_else(|| text.strip_prefix("bearer "))
            .unwrap_or(text),
    };
    let candidate = candidate.trim();
    if candidate.is_empty() {
        None
    } else {
        Some(candidate.to_owned())
    }
}

enum PersistOp {
    SaveSnapshot {
        username: String,
        media_type: MediaType,
        library: LibraryCollection,
        prune_covers: bool,
    },
    RemoveSnapshot {
        username: String,
    },
    SaveAuthSession(AuthSession),
    SaveAppConfig(AppConfig),
}

fn pop_next_persist_op(queue: &mut VecDeque<PersistOp>) -> Option<PersistOp> {
    while let Some(op) = queue.pop_front() {
        if let PersistOp::SaveSnapshot {
            ref username,
            media_type,
            prune_covers,
            ..
        } = op
        {
            let mut superseded = false;
            for queued in queue.iter_mut() {
                match queued {
                    PersistOp::RemoveSnapshot { username: rem_user }
                        if rem_user.eq_ignore_ascii_case(username) =>
                    {
                        break;
                    }
                    PersistOp::SaveSnapshot {
                        username: next_user,
                        media_type: next_media_type,
                        prune_covers: next_prune,
                        ..
                    } if next_user.eq_ignore_ascii_case(username)
                        && *next_media_type == media_type =>
                    {
                        *next_prune |= prune_covers;
                        superseded = true;
                        break;
                    }
                    _ => {}
                }
            }
            if superseded {
                continue;
            }
        }
        return Some(op);
    }
    None
}

struct PendingProgress {
    epoch: u64,
    progress: u32,
    rollback: PendingRollback,
    deadline: tokio::time::Instant,
}

struct RuntimeContext {
    client: AnilistClient,
    cover_loader: CoverLoader,
    cache_dir: PathBuf,
    app_tx: mpsc::UnboundedSender<AppEvent>,
    cover_tx: mpsc::UnboundedSender<CoverLoaded>,
    persist_tx: Option<mpsc::UnboundedSender<PersistOp>>,
    pending_progress: HashMap<MediaId, PendingProgress>,
}

/// Crossterm backend wrapper that frames each render/clear cycle with DEC Mode 2026
/// synchronized update sequences (`BeginSynchronizedUpdate` / `EndSynchronizedUpdate`).
pub struct SyncCrosstermBackend<W: std::io::Write> {
    inner: CrosstermBackend<W>,
    in_sync: bool,
}

impl<W: std::io::Write> SyncCrosstermBackend<W> {
    #[must_use]
    pub fn new(writer: W) -> Self {
        Self {
            inner: CrosstermBackend::new(writer),
            in_sync: false,
        }
    }

    fn begin_sync(&mut self) -> std::io::Result<()> {
        if !self.in_sync {
            crossterm::queue!(&mut self.inner, BeginSynchronizedUpdate)?;
            self.in_sync = true;
        }
        Ok(())
    }

    fn end_sync_if_active(&mut self) -> std::io::Result<()> {
        if self.in_sync {
            self.in_sync = false;
            let q_res = crossterm::queue!(&mut self.inner, EndSynchronizedUpdate);
            let f_res = Backend::flush(&mut self.inner);
            return q_res.and(f_res);
        }
        Ok(())
    }
}

impl<W: std::io::Write> std::io::Write for SyncCrosstermBackend<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        std::io::Write::write(&mut self.inner, buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        std::io::Write::flush(&mut self.inner)
    }
}

impl<W: std::io::Write> Backend for SyncCrosstermBackend<W> {
    type Error = std::io::Error;

    fn draw<'a, I>(&mut self, content: I) -> Result<(), Self::Error>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        self.begin_sync()?;
        if let Err(err) = self.inner.draw(content) {
            let _ = self.end_sync_if_active();
            return Err(err);
        }
        Ok(())
    }

    fn hide_cursor(&mut self) -> Result<(), Self::Error> {
        let res = self.inner.hide_cursor();
        if res.is_err() {
            let _ = self.end_sync_if_active();
        }
        res
    }

    fn show_cursor(&mut self) -> Result<(), Self::Error> {
        let res = self.inner.show_cursor();
        if res.is_err() {
            let _ = self.end_sync_if_active();
        }
        res
    }

    fn get_cursor_position(&mut self) -> Result<Position, Self::Error> {
        self.inner.get_cursor_position()
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> Result<(), Self::Error> {
        let res = self.inner.set_cursor_position(position);
        if res.is_err() {
            let _ = self.end_sync_if_active();
        }
        res
    }

    fn clear(&mut self) -> Result<(), Self::Error> {
        self.begin_sync()?;
        if let Err(err) = self.inner.clear() {
            let _ = self.end_sync_if_active();
            return Err(err);
        }
        Ok(())
    }

    fn clear_region(&mut self, clear_type: ClearType) -> Result<(), Self::Error> {
        self.inner.clear_region(clear_type)
    }

    fn size(&self) -> Result<Size, Self::Error> {
        self.inner.size()
    }

    fn window_size(&mut self) -> Result<WindowSize, Self::Error> {
        self.inner.window_size()
    }

    fn flush(&mut self) -> Result<(), Self::Error> {
        if self.in_sync {
            self.in_sync = false;
            let q_res = crossterm::queue!(&mut self.inner, EndSynchronizedUpdate);
            let f_res = Backend::flush(&mut self.inner);
            return q_res.and(f_res);
        }
        Backend::flush(&mut self.inner)
    }
}

impl<W: std::io::Write> Drop for SyncCrosstermBackend<W> {
    fn drop(&mut self) {
        let _ = self.end_sync_if_active();
    }
}

pub async fn run_app<B: Backend>(
    terminal: &mut Terminal<B>,
    app_config: AppConfig,
    auth: AuthSession,
    client: AnilistClient,
    picker: Picker,
) -> anyhow::Result<()> {
    let mut state = AppState::from_config(app_config, auth.clone());

    let resolved_cache_dir = cache_dir().unwrap_or_else(|_| std::env::temp_dir().join("anits"));
    let cover_loader = CoverLoader::new(
        client.http().clone(),
        resolved_cache_dir.join("covers"),
        picker,
    );

    let (app_tx, mut app_rx) = mpsc::unbounded_channel::<AppEvent>();
    let (cover_tx, mut cover_rx) = mpsc::unbounded_channel::<CoverLoaded>();
    let (persist_tx, mut persist_rx) = mpsc::unbounded_channel::<PersistOp>();

    let persist_cache_dir = resolved_cache_dir.clone();
    let persist_app_tx = app_tx.clone();
    let persist_handle = tokio::spawn(async move {
        let mut queue = VecDeque::new();
        loop {
            if queue.is_empty() {
                let Some(op) = persist_rx.recv().await else {
                    break;
                };
                queue.push_back(op);
            }
            while let Ok(op) = persist_rx.try_recv() {
                queue.push_back(op);
            }
            let Some(op) = pop_next_persist_op(&mut queue) else {
                continue;
            };
            match op {
                PersistOp::SaveSnapshot {
                    username,
                    media_type,
                    library,
                    prune_covers,
                } => {
                    let active_covers = if prune_covers {
                        Some(
                            LibraryStatus::ALL
                                .into_iter()
                                .flat_map(|status| library.items_for(status))
                                .filter_map(|item| {
                                    item.cover_url
                                        .as_deref()
                                        .map(|url| cover_filename(item.id, url))
                                })
                                .collect::<HashSet<String>>(),
                        )
                    } else {
                        None
                    };
                    let _ = save_library_snapshot_for(
                        persist_cache_dir.clone(),
                        username,
                        media_type,
                        library,
                    )
                    .await;
                    if let Some(active_covers) = active_covers {
                        prune_cover_cache(&persist_cache_dir.join("covers"), &active_covers).await;
                    }
                }
                PersistOp::RemoveSnapshot { username } => {
                    let dir = persist_cache_dir.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        remove_library_snapshot(&dir, &username);
                    })
                    .await;
                }
                PersistOp::SaveAuthSession(session) => {
                    let res =
                        tokio::task::spawn_blocking(move || save_auth_session(&session)).await;
                    match res {
                        Ok(Ok(())) => {}
                        Ok(Err(err)) => {
                            let _ = persist_app_tx.send(AppEvent::Notice {
                                message: format!("Failed to save auth session: {err}"),
                                level: ToastLevel::Warning,
                            });
                        }
                        Err(err) => {
                            let _ = persist_app_tx.send(AppEvent::Notice {
                                message: format!("Auth persistence task failed: {err}"),
                                level: ToastLevel::Warning,
                            });
                        }
                    }
                }
                PersistOp::SaveAppConfig(cfg) => {
                    let res = tokio::task::spawn_blocking(move || save_app_config(&cfg)).await;
                    match res {
                        Ok(Ok(())) => {}
                        Ok(Err(err)) => {
                            let _ = persist_app_tx.send(AppEvent::Notice {
                                message: format!("Failed to save config: {err}"),
                                level: ToastLevel::Warning,
                            });
                        }
                        Err(err) => {
                            let _ = persist_app_tx.send(AppEvent::Notice {
                                message: format!("Config persistence task failed: {err}"),
                                level: ToastLevel::Warning,
                            });
                        }
                    }
                }
            }
        }
    });

    let mut ctx = RuntimeContext {
        client,
        cover_loader,
        cache_dir: resolved_cache_dir.clone(),
        app_tx,
        cover_tx,
        persist_tx: Some(persist_tx),
        pending_progress: HashMap::new(),
    };

    if auth.is_authenticated()
        && let Some(username) = state.username.clone()
    {
        let snap_dir = resolved_cache_dir;
        let snap_epoch = state.session_epoch;
        let mut snapshot_is_fresh = false;
        if let Ok(Some(snapshot)) = tokio::task::spawn_blocking(move || {
            load_library_snapshot_for(&snap_dir, &username, MediaType::Anime)
        })
        .await
        {
            snapshot_is_fresh =
                is_snapshot_fresh(snapshot.saved_at_unix, crate::current_unix_secs());
            let snap_cmds = state.apply_event(AppEvent::SnapshotLoaded {
                epoch: snap_epoch,
                media_type: MediaType::Anime,
                library: snapshot.library,
            });
            execute_commands(&mut state, &mut ctx, snap_cmds);
        }
        if !snapshot_is_fresh {
            state.syncing = true;
            execute_commands(
                &mut state,
                &mut ctx,
                vec![AppCommand::FetchLibrary(MediaType::Anime)],
            );
        }
    }

    let mut event_stream = EventStream::new();
    let mut tick = tokio::time::interval(Duration::from_millis(120));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    let mut needs_redraw = true;
    let mut should_quit = false;

    loop {
        if needs_redraw {
            draw_and_schedule_reencode(terminal, &mut state, &mut ctx)?;
            needs_redraw = false;
        }

        if should_quit {
            break;
        }

        tokio::select! {
            maybe_event = event_stream.next() => {
                match maybe_event {
                    Some(Ok(CrosstermEvent::Key(key))) if key.kind == KeyEventKind::Press => {
                        let cmds = state.handle_key(key);
                        if execute_commands(&mut state, &mut ctx, cmds) {
                            should_quit = true;
                        }
                        needs_redraw = true;
                    }
                    Some(Ok(CrosstermEvent::Mouse(mouse))) => {
                        let outcome = state.handle_mouse(mouse);
                        if execute_commands(&mut state, &mut ctx, outcome.commands) {
                            should_quit = true;
                        }
                        if outcome.changed {
                            needs_redraw = true;
                        }
                    }
                    Some(Ok(CrosstermEvent::Paste(text))) => {
                        let outcome = state.handle_paste(&text);
                        if execute_commands(&mut state, &mut ctx, outcome.commands) {
                            should_quit = true;
                        }
                        if outcome.changed {
                            needs_redraw = true;
                        }
                    }
                    Some(Ok(CrosstermEvent::Resize(_, _))) => {
                        needs_redraw = true;
                    }
                    Some(Ok(_)) => {}
                    Some(Err(_)) | None => {
                        should_quit = true;
                    }
                }
            }
            Some(event) = app_rx.recv() => {
                let cmds = state.apply_event(event);
                if execute_commands(&mut state, &mut ctx, cmds) {
                    should_quit = true;
                }
                needs_redraw = true;
            }
            Some(loaded) = cover_rx.recv() => {
                let media_id = loaded.media_id;
                let cmds = state.apply_event(AppEvent::CoverLoaded(loaded));
                if execute_commands(&mut state, &mut ctx, cmds) {
                    should_quit = true;
                }
                if state.selected_item().is_some_and(|item| item.id == media_id) {
                    needs_redraw = true;
                }
            }
            _ = tick.tick() => {
                let had_toast = state.toast.is_some();
                let was_syncing = state.syncing;
                let prev_airing_refresh = state.next_airing_refresh_at;
                let cmds = state.apply_event(AppEvent::Tick);
                if execute_commands(&mut state, &mut ctx, cmds) {
                    should_quit = true;
                }
                flush_expired_progress(&state, &mut ctx);
                if was_syncing
                    || (had_toast && state.toast.is_none())
                    || state.next_airing_refresh_at != prev_airing_refresh
                {
                    needs_redraw = true;
                }
            }
        }
    }

    flush_all_progress_on_quit(&state, &mut ctx).await;
    ctx.persist_tx.take();
    let _ = tokio::time::timeout(Duration::from_secs(1), persist_handle).await;
    Ok(())
}

fn draw_and_schedule_reencode<B: Backend>(
    terminal: &mut Terminal<B>,
    state: &mut AppState,
    ctx: &mut RuntimeContext,
) -> anyhow::Result<()> {
    terminal
        .draw(|frame| {
            crate::ui::render(frame, state);
        })
        .map_err(|e| anyhow::anyhow!("{e}"))?;

    if let Some((media_id, area)) = state.pending_reencode.take()
        && area.width > 0
        && area.height > 0
    {
        let prev_accent = state.cover_cache.get_accent(media_id);
        if let Some(proto) = state.cover_cache.take(media_id) {
            if state.cover_cache.try_mark_in_flight(media_id) {
                if let Some(rgb) = prev_accent {
                    state.pending_reencode_accents.insert(media_id, rgb);
                }
                CoverLoader::reencode_cover(media_id, proto, area, ctx.cover_tx.clone());
            } else {
                state
                    .cover_cache
                    .insert_with_accent(media_id, proto, prev_accent);
            }
        }
    }

    Ok(())
}

fn execute_commands(
    state: &mut AppState,
    ctx: &mut RuntimeContext,
    commands: Vec<AppCommand>,
) -> bool {
    let mut should_quit = false;
    let current_epoch = state.session_epoch;
    ctx.pending_progress.retain(|_, p| p.epoch == current_epoch);

    for cmd in commands {
        match cmd {
            AppCommand::Authenticate { client_id, token } => {
                let client = ctx.client.clone();
                let app_tx = ctx.app_tx.clone();
                tokio::spawn(async move {
                    match client.fetch_viewer_name(&token).await {
                        Ok(username) => {
                            let _ = app_tx.send(AppEvent::AuthSucceeded {
                                client_id,
                                token,
                                username,
                                rate_limit: client.rate_limit_info(),
                            });
                        }
                        Err(err) => {
                            let _ = app_tx.send(AppEvent::AuthFailed {
                                error: format_anilist_error(&err),
                                rate_limit: client.rate_limit_info(),
                            });
                        }
                    }
                });
            }
            AppCommand::FetchLibrary(media_type) => {
                let Some(username) = state.username.clone() else {
                    state.syncing = false;
                    continue;
                };
                state.cover_cache.clear_failures();
                let token = state.auth_session.access_token.clone();
                let client = ctx.client.clone();
                let app_tx = ctx.app_tx.clone();
                tokio::spawn(async move {
                    match client
                        .fetch_full_library_for(&username, token.as_deref(), media_type)
                        .await
                    {
                        Ok(library) => {
                            let _ = app_tx.send(AppEvent::LibraryLoaded {
                                epoch: current_epoch,
                                media_type,
                                library,
                                rate_limit: client.rate_limit_info(),
                            });
                        }
                        Err(err) => {
                            let _ = app_tx.send(AppEvent::LibraryLoadFailed {
                                epoch: current_epoch,
                                media_type,
                                is_auth_error: err.is_auth_error(),
                                error: format_anilist_error(&err),
                                rate_limit: client.rate_limit_info(),
                            });
                        }
                    }
                });
            }
            AppCommand::LoadMediaSnapshot(media_type) => {
                let Some(username) = state.username.clone() else {
                    continue;
                };
                let snap_dir = ctx.cache_dir.clone();
                let token = state.auth_session.access_token.clone();
                let client = ctx.client.clone();
                let app_tx = ctx.app_tx.clone();
                let is_fresh = peek_snapshot_freshness_for(
                    &snap_dir,
                    &username,
                    media_type,
                    crate::current_unix_secs(),
                    STARTUP_SNAPSHOT_FRESHNESS_SECS,
                ) == Some(true);
                if !is_fresh {
                    state.syncing = true;
                }
                tokio::spawn(async move {
                    let loaded_dir = snap_dir.clone();
                    let loaded_user = username.clone();
                    if let Ok(Some(snapshot)) = tokio::task::spawn_blocking(move || {
                        load_library_snapshot_for(&loaded_dir, &loaded_user, media_type)
                    })
                    .await
                    {
                        let _ = app_tx.send(AppEvent::SnapshotLoaded {
                            epoch: current_epoch,
                            media_type,
                            library: snapshot.library,
                        });
                    }
                    if !is_fresh {
                        match client
                            .fetch_full_library_for(&username, token.as_deref(), media_type)
                            .await
                        {
                            Ok(library) => {
                                let _ = app_tx.send(AppEvent::LibraryLoaded {
                                    epoch: current_epoch,
                                    media_type,
                                    library,
                                    rate_limit: client.rate_limit_info(),
                                });
                            }
                            Err(err) => {
                                let _ = app_tx.send(AppEvent::LibraryLoadFailed {
                                    epoch: current_epoch,
                                    media_type,
                                    is_auth_error: err.is_auth_error(),
                                    error: format_anilist_error(&err),
                                    rate_limit: client.rate_limit_info(),
                                });
                            }
                        }
                    }
                });
            }
            AppCommand::ScheduleProgress {
                media_id,
                progress,
                rollback,
            } => {
                let deadline = tokio::time::Instant::now() + PROGRESS_DEBOUNCE;
                ctx.pending_progress.insert(
                    media_id,
                    PendingProgress {
                        epoch: current_epoch,
                        progress,
                        rollback,
                        deadline,
                    },
                );
            }
            AppCommand::SaveStatus {
                media_id,
                status,
                rollback,
            } => {
                let pending_progress = ctx.pending_progress.remove(&media_id).map(|p| p.progress);
                spawn_save_entry(
                    state,
                    ctx,
                    current_epoch,
                    media_id,
                    Some(status),
                    pending_progress,
                    None,
                    rollback,
                );
            }
            AppCommand::SaveScore {
                media_id,
                score,
                rollback,
            } => {
                let pending_progress = ctx.pending_progress.remove(&media_id).map(|p| p.progress);
                spawn_save_entry(
                    state,
                    ctx,
                    current_epoch,
                    media_id,
                    None,
                    pending_progress,
                    Some(score),
                    rollback,
                );
            }
            AppCommand::SaveNotes {
                media_id,
                notes,
                rollback,
            } => {
                let Some(token) = state.auth_session.access_token.clone() else {
                    let _ = ctx.app_tx.send(AppEvent::MutationFailed {
                        epoch: current_epoch,
                        media_id,
                        rollback,
                        error: "Missing AniList access token.".to_owned(),
                        is_auth_error: true,
                        retry_after_secs: None,
                        rate_limit: ctx.client.rate_limit_info(),
                    });
                    continue;
                };
                let client = ctx.client.clone();
                let app_tx = ctx.app_tx.clone();
                tokio::spawn(async move {
                    match client.save_notes(&token, media_id, notes).await {
                        Ok(saved_notes) => {
                            let _ = app_tx.send(AppEvent::NotesSaved {
                                epoch: current_epoch,
                                media_id,
                                notes: saved_notes,
                                rollback,
                                rate_limit: client.rate_limit_info(),
                            });
                        }
                        Err(err) => {
                            let _ = app_tx.send(AppEvent::MutationFailed {
                                epoch: current_epoch,
                                media_id,
                                rollback,
                                is_auth_error: err.is_auth_error(),
                                retry_after_secs: extract_retry_after(&err),
                                error: format_anilist_error(&err),
                                rate_limit: client.rate_limit_info(),
                            });
                        }
                    }
                });
            }
            AppCommand::DeleteEntry {
                media_id,
                entry_id,
                rollback,
            } => {
                ctx.pending_progress.remove(&media_id);
                let Some(token) = state.auth_session.access_token.clone() else {
                    let _ = ctx.app_tx.send(AppEvent::MutationFailed {
                        epoch: current_epoch,
                        media_id,
                        rollback,
                        error: "Missing AniList access token.".to_owned(),
                        is_auth_error: true,
                        retry_after_secs: None,
                        rate_limit: ctx.client.rate_limit_info(),
                    });
                    continue;
                };
                let client = ctx.client.clone();
                let app_tx = ctx.app_tx.clone();
                tokio::spawn(async move {
                    match client.delete_entry(&token, entry_id).await {
                        Ok(true) => {
                            let _ = app_tx.send(AppEvent::EntryDeleted {
                                epoch: current_epoch,
                                media_id,
                                rollback,
                                rate_limit: client.rate_limit_info(),
                            });
                        }
                        Ok(false) => {
                            let _ = app_tx.send(AppEvent::MutationFailed {
                                epoch: current_epoch,
                                media_id,
                                rollback,
                                error: "AniList did not confirm entry deletion.".to_owned(),
                                is_auth_error: false,
                                retry_after_secs: None,
                                rate_limit: client.rate_limit_info(),
                            });
                        }
                        Err(err) => {
                            let _ = app_tx.send(AppEvent::MutationFailed {
                                epoch: current_epoch,
                                media_id,
                                rollback,
                                is_auth_error: err.is_auth_error(),
                                retry_after_secs: extract_retry_after(&err),
                                error: format_anilist_error(&err),
                                rate_limit: client.rate_limit_info(),
                            });
                        }
                    }
                });
            }
            AppCommand::EnsureCovers(targets) => {
                let area = if state.last_cover_area.width > 0 && state.last_cover_area.height > 0 {
                    state.last_cover_area
                } else {
                    DEFAULT_COVER_AREA
                };
                for (media_id, url) in targets {
                    // Touch cached entries so the visible window stays hot in LRU, then
                    // enqueue uncached covers only once via CoverCache deduplication.
                    if state.cover_cache.get_mut(media_id).is_none()
                        && state.cover_cache.try_mark_in_flight(media_id)
                    {
                        ctx.cover_loader
                            .request_cover(media_id, url, area, ctx.cover_tx.clone());
                    }
                }
            }
            AppCommand::SaveSnapshot {
                media_type,
                prune_covers,
            } => {
                if let (Some(username), Some(tx)) =
                    (state.username.clone(), ctx.persist_tx.as_ref())
                {
                    let library = if media_type == state.media_type {
                        state.library.clone()
                    } else if let Some(inactive) = state.inactive_library.as_ref() {
                        inactive.clone()
                    } else {
                        continue;
                    };
                    let _ = tx.send(PersistOp::SaveSnapshot {
                        username,
                        media_type,
                        library,
                        prune_covers,
                    });
                }
            }
            AppCommand::RemoveSnapshot(username) => {
                ctx.pending_progress.clear();
                if let Some(tx) = ctx.persist_tx.as_ref() {
                    let _ = tx.send(PersistOp::RemoveSnapshot { username });
                }
            }
            AppCommand::SaveAuthSession(session) => {
                if let Some(tx) = ctx.persist_tx.as_ref() {
                    let _ = tx.send(PersistOp::SaveAuthSession(session));
                }
            }
            AppCommand::SaveAppConfig(cfg) => {
                if let Some(tx) = ctx.persist_tx.as_ref() {
                    let _ = tx.send(PersistOp::SaveAppConfig(cfg));
                }
            }
            AppCommand::OpenUrl(url) => {
                let app_tx = ctx.app_tx.clone();
                tokio::task::spawn_blocking(move || {
                    if let Err(err) = open::that_detached(&url) {
                        let _ = app_tx.send(AppEvent::Notice {
                            message: format!("Could not open browser: {err}"),
                            level: ToastLevel::Warning,
                        });
                    }
                });
            }
            AppCommand::CopyUrl(url) => {
                let app_tx = ctx.app_tx.clone();
                tokio::task::spawn_blocking(move || {
                    let event = match copy_to_clipboard(&url) {
                        Ok(()) => AppEvent::Notice {
                            message: "Copied AniList link to clipboard.".to_owned(),
                            level: ToastLevel::Success,
                        },
                        Err(err) => AppEvent::Notice {
                            message: format!("Could not copy link: {err}"),
                            level: ToastLevel::Warning,
                        },
                    };
                    let _ = app_tx.send(event);
                });
            }
            AppCommand::Quit => {
                should_quit = true;
            }
        }
    }

    should_quit
}

fn copy_to_clipboard(text: &str) -> Result<(), String> {
    let sys_ok = try_system_clipboard(text);
    let osc_ok = write_osc52(text).is_ok();
    if sys_ok || osc_ok {
        Ok(())
    } else {
        Err("no clipboard tool or terminal OSC 52 available".to_owned())
    }
}

fn try_system_clipboard(text: &str) -> bool {
    #[cfg(target_os = "macos")]
    {
        return run_clipboard_cmd("pbcopy", &[], text);
    }
    #[cfg(target_os = "windows")]
    {
        return run_clipboard_cmd("clip", &[], text);
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if std::env::var_os("WAYLAND_DISPLAY").is_some() && run_clipboard_cmd("wl-copy", &[], text)
        {
            return true;
        }
        if std::env::var_os("DISPLAY").is_some()
            && (run_clipboard_cmd("xclip", &["-selection", "clipboard"], text)
                || run_clipboard_cmd("xsel", &["--clipboard", "--input"], text))
        {
            return true;
        }
        false
    }
    #[cfg(not(any(unix, target_os = "windows")))]
    {
        let _ = text;
        false
    }
}

fn run_clipboard_cmd(program: &str, args: &[&str], text: &str) -> bool {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let Ok(mut child) = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };

    if let Some(mut stdin) = child.stdin.take()
        && stdin.write_all(text.as_bytes()).is_err()
    {
        let _ = child.kill();
        let _ = child.wait();
        return false;
    }
    child.wait().is_ok_and(|status| status.success())
}

fn osc52_sequence(text: &str) -> String {
    format!("\x1b]52;c;{}\x07", encode_base64(text.as_bytes()))
}

fn write_osc52(text: &str) -> std::io::Result<()> {
    use std::io::Write;

    let seq = osc52_sequence(text);
    let mut stdout = std::io::stdout();
    stdout.write_all(seq.as_bytes())?;
    stdout.flush()
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        let triple = (u32::from(b0) << 16) | (u32::from(b1) << 8) | u32::from(b2);
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[allow(
    clippy::too_many_arguments,
    reason = "internal helper forwards mutation parameters from command dispatch"
)]
fn spawn_save_entry(
    state: &AppState,
    ctx: &RuntimeContext,
    epoch: u64,
    media_id: MediaId,
    status: Option<LibraryStatus>,
    progress: Option<u32>,
    score: Option<ScoreUpdate>,
    rollback: PendingRollback,
) {
    let Some(token) = state.auth_session.access_token.clone() else {
        let _ = ctx.app_tx.send(AppEvent::MutationFailed {
            epoch,
            media_id,
            rollback,
            error: "Missing AniList access token.".to_owned(),
            is_auth_error: true,
            retry_after_secs: None,
            rate_limit: ctx.client.rate_limit_info(),
        });
        return;
    };

    let client = ctx.client.clone();
    let app_tx = ctx.app_tx.clone();
    tokio::spawn(async move {
        match client
            .save_entry(&token, media_id, status, progress, score)
            .await
        {
            Ok(entry) => {
                let _ = app_tx.send(AppEvent::EntrySaved {
                    epoch,
                    media_id,
                    entry,
                    rollback,
                    rate_limit: client.rate_limit_info(),
                });
            }
            Err(err) => {
                let _ = app_tx.send(AppEvent::MutationFailed {
                    epoch,
                    media_id,
                    rollback,
                    is_auth_error: err.is_auth_error(),
                    retry_after_secs: extract_retry_after(&err),
                    error: format_anilist_error(&err),
                    rate_limit: client.rate_limit_info(),
                });
            }
        }
    });
}

fn flush_expired_progress(state: &AppState, ctx: &mut RuntimeContext) {
    let current_epoch = state.session_epoch;
    ctx.pending_progress.retain(|_, p| p.epoch == current_epoch);

    let now = tokio::time::Instant::now();
    let expired_ids: Vec<MediaId> = ctx
        .pending_progress
        .iter()
        .filter_map(|(&media_id, pending)| (pending.deadline <= now).then_some(media_id))
        .collect();

    for media_id in expired_ids {
        if let Some(pending) = ctx.pending_progress.remove(&media_id) {
            spawn_save_entry(
                state,
                ctx,
                pending.epoch,
                media_id,
                None,
                Some(pending.progress),
                None,
                pending.rollback,
            );
        }
    }
}

async fn flush_all_progress_on_quit(state: &AppState, ctx: &mut RuntimeContext) {
    let current_epoch = state.session_epoch;
    ctx.pending_progress.retain(|_, p| p.epoch == current_epoch);
    if ctx.pending_progress.is_empty() {
        return;
    }
    let Some(token) = state.auth_session.access_token.clone() else {
        ctx.pending_progress.clear();
        return;
    };

    let pending: Vec<(MediaId, PendingProgress)> = ctx.pending_progress.drain().collect();
    let client = ctx.client.clone();
    let flush = async move {
        for (idx, (media_id, item)) in pending.into_iter().enumerate() {
            if idx > 0 {
                tokio::time::sleep(QUIT_FLUSH_PACE_DELAY).await;
            }
            let _ = client
                .save_entry(&token, media_id, None, Some(item.progress), None)
                .await;
        }
    };

    let _ = tokio::time::timeout(QUIT_FLUSH_TIMEOUT, flush).await;
}

const fn is_snapshot_fresh(saved_at_unix: u64, now_unix: u64) -> bool {
    now_unix >= saved_at_unix && (now_unix - saved_at_unix) < STARTUP_SNAPSHOT_FRESHNESS_SECS
}

fn extract_retry_after(err: &AnilistError) -> Option<u64> {
    match err {
        AnilistError::RateLimited { retry_after_secs } => Some(*retry_after_secs),
        _ => None,
    }
}

fn format_anilist_error(err: &AnilistError) -> String {
    const MAX_LEN: usize = 140;
    let raw = err.to_string();
    match raw.char_indices().nth(MAX_LEN) {
        Some((idx, _)) => format!("{}…", &raw[..idx]),
        None => raw,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::num::NonZeroU32;

    use super::*;

    fn media_id(id: u32) -> MediaId {
        MediaId(NonZeroU32::new(id).unwrap())
    }

    fn entry_id(id: u32) -> EntryId {
        EntryId(NonZeroU32::new(id).unwrap())
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl(ch: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL)
    }

    fn sample_item(
        id: u32,
        title: &str,
        alt_title: Option<&str>,
        status: LibraryStatus,
        progress: u32,
        episodes: Option<u32>,
        score: Option<ScoreRaw>,
    ) -> AnimeItem {
        AnimeItem::new(
            media_id(id),
            title.to_owned(),
            alt_title.map(str::to_owned),
            episodes,
            "FINISHED".to_owned(),
            Some(88),
            vec!["Adventure".to_owned(), "Drama".to_owned()],
            "Synopsis text".to_owned(),
            Some(format!("https://img.example.com/{id}.jpg")),
            Some(format!("https://anilist.co/anime/{id}")),
            LibraryEntry {
                id: Some(entry_id(id + 1000)),
                status,
                progress,
                score,
            },
        )
    }

    fn authenticated_state(library: LibraryCollection) -> AppState {
        let auth = AuthSession {
            access_token: Some("tok-abc".to_owned()),
            client_id: Some("cid-999".to_owned()),
            username: Some("nkaet".to_owned()),
        };
        let mut state = AppState::new(ThemePalette::from_name("catppuccin-mocha"), auth);
        state.library = library;
        state.rebuild_visible_rows();
        state
    }

    fn sample_library() -> LibraryCollection {
        let mut lists = HashMap::new();
        lists.insert(
            LibraryStatus::Watching,
            vec![
                sample_item(
                    1,
                    "Frieren: Beyond Journey's End",
                    Some("Sousou no Frieren"),
                    LibraryStatus::Watching,
                    10,
                    Some(28),
                    ScoreRaw::new(98),
                ),
                sample_item(
                    2,
                    "Dandadan",
                    None,
                    LibraryStatus::Watching,
                    4,
                    Some(12),
                    None,
                ),
            ],
        );
        lists.insert(
            LibraryStatus::Planning,
            vec![sample_item(
                3,
                "Delicious in Dungeon",
                Some("Dungeon Meshi"),
                LibraryStatus::Planning,
                0,
                Some(24),
                None,
            )],
        );
        lists.insert(
            LibraryStatus::Completed,
            vec![sample_item(
                4,
                "Steins;Gate",
                None,
                LibraryStatus::Completed,
                24,
                Some(24),
                Some(Point3Score::Happy.as_score_raw()),
            )],
        );
        LibraryCollection::from_lists(lists)
    }

    #[test]
    fn list_switching_keys_1_to_6_and_sidebar_logout() {
        let mut state = authenticated_state(sample_library());
        assert_eq!(state.active_status, LibraryStatus::Watching);
        assert_eq!(state.visible_len(), 2);

        let cmds = state.handle_key(key(KeyCode::Char('2')));
        assert_eq!(state.active_status, LibraryStatus::Planning);
        assert_eq!(state.sidebar_index, 1);
        assert_eq!(state.visible_len(), 1);
        assert_eq!(state.selected_item().unwrap().title, "Delicious in Dungeon");
        assert!(matches!(cmds.as_slice(), [AppCommand::EnsureCovers(_)]));

        let _ = state.handle_key(key(KeyCode::Char('3')));
        assert_eq!(state.active_status, LibraryStatus::Completed);
        assert_eq!(state.sidebar_index, 2);
        assert_eq!(state.selected_item().unwrap().title, "Steins;Gate");

        // Rotate focus counterclockwise (l) through Sidebar -> Details -> Table and clockwise (h) back to Sidebar.
        state.handle_key(key(KeyCode::Char('l')));
        assert_eq!(state.focus, FocusPane::Sidebar);
        state.handle_key(key(KeyCode::Char('l')));
        assert_eq!(state.focus, FocusPane::Details);
        state.handle_key(key(KeyCode::Char('l')));
        assert_eq!(state.focus, FocusPane::Table);
        state.handle_key(key(KeyCode::Char('h')));
        assert_eq!(state.focus, FocusPane::Details);
        state.handle_key(key(KeyCode::Char('h')));
        assert_eq!(state.focus, FocusPane::Sidebar);
        for _ in 0..4 {
            state.handle_key(key(KeyCode::Char('j')));
        }
        assert_eq!(state.sidebar_index, 6);
        assert!(matches!(state.screen, Screen::Library));

        let cmds = state.handle_key(key(KeyCode::Enter));
        assert!(matches!(state.screen, Screen::Auth(_)));
        assert!(state.username.is_none());
        assert!(state.library.is_empty());
        assert_eq!(state.visible_len(), 0);
        if let Screen::Auth(auth) = &state.screen {
            assert_eq!(auth.client_id, "cid-999");
            assert!(auth.token.is_empty());
        } else {
            panic!("expected Auth screen after logout");
        }
        assert!(cmds.iter().any(|c| matches!(
            c,
            AppCommand::SaveAuthSession(s) if s.access_token.is_none() && s.client_id.as_deref() == Some("cid-999")
        )));
        assert!(
            cmds.iter()
                .any(|c| matches!(c, AppCommand::RemoveSnapshot(u) if u == "nkaet"))
        );
    }

    #[test]
    fn local_filter_searches_current_and_all_lists_including_alt_title() {
        let mut state = authenticated_state(sample_library());

        state.handle_key(key(KeyCode::Char('/')));
        assert!(state.filter_active);

        // Search "sousou" (alt_title of Frieren in Watching).
        for ch in "sousou".chars() {
            let cmds = state.handle_key(key(KeyCode::Char(ch)));
            assert!(
                cmds.iter()
                    .all(|c| !matches!(c, AppCommand::FetchLibrary(_)))
            );
        }
        assert_eq!(state.visible_len(), 1);
        assert_eq!(
            state.selected_item().unwrap().title,
            "Frieren: Beyond Journey's End"
        );

        // Clear and search "meshi" (Planning alt_title) in CurrentList -> 0 hits, then Ctrl+A -> 1 hit.
        state.handle_key(key(KeyCode::Esc));
        assert!(!state.filter_active);
        assert!(state.filter_query.is_empty());
        assert_eq!(state.visible_len(), 2);

        state.handle_key(key(KeyCode::Char('/')));
        for ch in "meshi".chars() {
            state.handle_key(key(KeyCode::Char(ch)));
        }
        assert_eq!(state.visible_len(), 0);

        state.handle_key(ctrl('a'));
        assert_eq!(state.filter_scope, FilterScope::AllLists);
        assert_eq!(state.visible_len(), 1);
        assert_eq!(state.selected_item().unwrap().title, "Delicious in Dungeon");

        state.handle_key(key(KeyCode::Enter));
        assert!(!state.filter_active);
        assert_eq!(state.focus, FocusPane::Table);

        // Esc outside typing clears non-empty filter.
        state.handle_key(key(KeyCode::Esc));
        assert!(state.filter_query.is_empty());
        assert_eq!(state.visible_len(), 4);
    }

    #[test]
    fn optimistic_progress_clamps_preserves_rollback_and_recovers_on_failure() {
        let mut state = authenticated_state(sample_library());
        // Select Dandadan (progress 4, episodes 12).
        state.handle_key(key(KeyCode::Char('j')));
        assert_eq!(state.selected_item().unwrap().id, media_id(2));

        let cmds1 = state.handle_key(key(KeyCode::Char('+')));
        assert_eq!(state.selected_item().unwrap().entry.progress, 5);
        let cmds2 = state.handle_key(key(KeyCode::Char('i')));
        assert_eq!(state.selected_item().unwrap().entry.progress, 6);

        let rollback2 = match cmds2.as_slice() {
            [
                AppCommand::ScheduleProgress {
                    media_id: id,
                    progress: 6,
                    rollback,
                },
            ] => {
                assert_eq!(*id, media_id(2));
                rollback.clone()
            }
            other => panic!("unexpected commands: {other:?}"),
        };
        // Rapid burst preserves original pre-burst progress (4) for rollback.
        assert!(matches!(
            rollback2,
            PendingRollback::Progress {
                previous_progress: 4,
                ..
            }
        ));
        assert_ne!(
            match &cmds1[0] {
                AppCommand::ScheduleProgress { rollback, .. } => rollback.seq(),
                _ => 0,
            },
            rollback2.seq()
        );

        // Simulate background LibraryLoaded arriving while optimistic edit is in-flight: must not clobber 6!
        let stale_sync = sample_library();
        let epoch = state.session_epoch();
        state.apply_event(AppEvent::LibraryLoaded {
            epoch,
            media_type: MediaType::Anime,
            library: stale_sync,
            rate_limit: RateLimitInfo::default(),
        });
        assert_eq!(state.library.get(media_id(2)).unwrap().entry.progress, 6);

        // Simulate rate-limit failure -> rolls back to 4 and shows warning toast.
        state.apply_event(AppEvent::MutationFailed {
            epoch,
            media_id: media_id(2),
            rollback: rollback2,
            error: "rate limited".to_owned(),
            is_auth_error: false,
            retry_after_secs: Some(42),
            rate_limit: RateLimitInfo {
                limit: Some(30),
                remaining: Some(0),
                reset_at_unix: Some(1_700_000_042),
            },
        });
        assert_eq!(state.library.get(media_id(2)).unwrap().entry.progress, 4);
        let toast = state.active_toast().unwrap();
        assert_eq!(toast.level, ToastLevel::Warning);
        assert!(toast.message.contains("42s"));

        // Clamp upper bound on Steins;Gate (24 / 24) and lower bound at 0 on Planning (0 / 24).
        state.handle_key(key(KeyCode::Char('3')));
        assert!(state.handle_key(key(KeyCode::Char('+'))).is_empty());
        assert_eq!(state.selected_item().unwrap().entry.progress, 24);

        state.handle_key(key(KeyCode::Char('2')));
        assert!(state.handle_key(key(KeyCode::Char('-'))).is_empty());
        assert_eq!(state.selected_item().unwrap().entry.progress, 0);
    }

    #[test]
    fn status_picker_and_server_auto_status_reconciliation() {
        let mut state = authenticated_state(sample_library());
        // Select Dandadan (Watching, index 1).
        state.handle_key(key(KeyCode::Char('j')));
        assert_eq!(state.selected_item().unwrap().id, media_id(2));

        // Open StatusPicker -> preselected at Watching (0).
        state.handle_key(key(KeyCode::Char('a')));
        assert_eq!(state.modal, ActiveModal::StatusPicker { selected: 0 });
        assert_eq!(state.active_modal_options_count(), 7);

        // Move down twice to Completed (2) and confirm.
        state.handle_key(key(KeyCode::Char('j')));
        state.handle_key(key(KeyCode::Char('j')));
        let cmds = state.handle_key(key(KeyCode::Enter));
        assert_eq!(state.modal, ActiveModal::None);
        assert_eq!(
            state.library.get(media_id(2)).unwrap().entry.status,
            LibraryStatus::Completed
        );
        assert_eq!(state.library.count_for(LibraryStatus::Watching), 1);

        // Now test server auto-status reconciliation on EntrySaved (e.g. Planning -> Watching).
        state.handle_key(key(KeyCode::Char('2')));
        assert_eq!(state.selected_item().unwrap().id, media_id(3));
        let prog_cmds = state.handle_key(key(KeyCode::Char('+')));
        let rollback = match prog_cmds.as_slice() {
            [AppCommand::ScheduleProgress { rollback, .. }] => rollback.clone(),
            other => panic!("expected ScheduleProgress, got {other:?}"),
        };

        let epoch = state.session_epoch();
        let follow_up = state.apply_event(AppEvent::EntrySaved {
            epoch,
            media_id: media_id(3),
            entry: LibraryEntry {
                id: Some(entry_id(1003)),
                status: LibraryStatus::Watching,
                progress: 1,
                score: None,
            },
            rollback,
            rate_limit: RateLimitInfo::default(),
        });
        assert_eq!(state.library.count_for(LibraryStatus::Planning), 0);
        assert_eq!(
            state.library.get(media_id(3)).unwrap().entry.status,
            LibraryStatus::Watching
        );
        assert!(follow_up.iter().any(|c| matches!(
            c,
            AppCommand::SaveSnapshot {
                media_type: MediaType::Anime,
                prune_covers: false
            }
        )));
        assert!(cmds.iter().any(|c| matches!(
            c,
            AppCommand::SaveStatus {
                status: LibraryStatus::Completed,
                ..
            }
        )));
    }

    #[test]
    fn remove_from_library_optimistic_delete_and_rollback_restoration() {
        let mut state = authenticated_state(sample_library());
        // Select Dandadan at Watching index 1.
        state.handle_key(key(KeyCode::Char('j')));
        assert_eq!(state.selected_item().unwrap().id, media_id(2));

        state.handle_key(key(KeyCode::Char('a')));
        for _ in 0..6 {
            state.handle_key(key(KeyCode::Down));
        }
        assert_eq!(state.modal, ActiveModal::StatusPicker { selected: 6 });

        let cmds = state.handle_key(key(KeyCode::Enter));
        assert!(state.library.get(media_id(2)).is_none());
        assert_eq!(state.library.count_for(LibraryStatus::Watching), 1);

        let rollback = match cmds.first() {
            Some(AppCommand::DeleteEntry {
                media_id: id,
                entry_id: eid,
                rollback,
            }) => {
                assert_eq!(*id, media_id(2));
                assert_eq!(*eid, entry_id(1002));
                rollback.clone()
            }
            other => panic!("expected DeleteEntry, got {other:?}"),
        };

        // Rollback restores Dandadan at Watching index 1.
        let epoch = state.session_epoch();
        state.apply_event(AppEvent::MutationFailed {
            epoch,
            media_id: media_id(2),
            rollback,
            error: "network error".to_owned(),
            is_auth_error: false,
            retry_after_secs: None,
            rate_limit: RateLimitInfo::default(),
        });
        assert_eq!(state.library.count_for(LibraryStatus::Watching), 2);
        assert_eq!(
            state.library.items_for(LibraryStatus::Watching)[1].id,
            media_id(2)
        );
        assert_eq!(state.active_toast().unwrap().level, ToastLevel::Error);
    }

    #[test]
    fn rating_picker_sets_and_clears_decimal_point3_and_point5_with_rollback() {
        // Default fallback without API scoreFormat is 9.8/10 decimal input.
        let mut state = authenticated_state(sample_library());
        assert_eq!(state.effective_score_format(), ScoreFormat::Point10Decimal);

        state.handle_key(key(KeyCode::Char('r')));
        assert_eq!(state.rating_input, "9.8");
        state.handle_key(key(KeyCode::Backspace));
        assert_eq!(state.rating_input, "9.");
        state.handle_key(key(KeyCode::Esc));

        state.handle_key(key(KeyCode::Char('r')));
        assert_eq!(state.rating_input, "9.8");

        // Typing replaces prefilled pristine text cleanly, and invalid input keeps modal open.
        state.handle_key(key(KeyCode::Char('1')));
        state.handle_key(key(KeyCode::Char('2')));
        state.handle_key(key(KeyCode::Enter));
        assert!(matches!(state.modal, ActiveModal::RatingPicker { .. }));
        assert!(state.rating_input_error.is_some());

        // Enter valid 8.7 decimal score.
        state.handle_key(key(KeyCode::Backspace));
        state.handle_key(key(KeyCode::Backspace));
        for ch in ['8', '.', '7'] {
            state.handle_key(key(KeyCode::Char(ch)));
        }
        let cmds = state.handle_key(key(KeyCode::Enter));
        assert_eq!(state.modal, ActiveModal::None);
        assert_eq!(
            state.selected_item().unwrap().entry.score,
            ScoreRaw::new(87)
        );
        let rollback = match cmds.as_slice() {
            [
                AppCommand::SaveScore {
                    media_id: id,
                    score: ScoreUpdate::Set(raw),
                    rollback,
                },
            ] => {
                assert_eq!(*id, media_id(1));
                assert_eq!(raw.get(), 87);
                rollback.clone()
            }
            other => panic!("expected SaveScore(87), got {other:?}"),
        };

        let epoch = state.session_epoch();
        state.apply_event(AppEvent::EntrySaved {
            epoch,
            media_id: media_id(1),
            entry: LibraryEntry {
                id: Some(entry_id(1001)),
                status: LibraryStatus::Watching,
                progress: 10,
                score: ScoreRaw::new(87),
            },
            rollback,
            rate_limit: RateLimitInfo::default(),
        });

        // Clear with 'c', then simulate failure rolling back to 87.
        state.handle_key(key(KeyCode::Char('r')));
        let clear_cmds = state.handle_key(key(KeyCode::Char('c')));
        assert_eq!(state.selected_item().unwrap().entry.score, None);
        let clear_rb = match clear_cmds.as_slice() {
            [
                AppCommand::SaveScore {
                    score: ScoreUpdate::Clear,
                    rollback,
                    ..
                },
            ] => rollback.clone(),
            other => panic!("expected SaveScore(Clear), got {other:?}"),
        };

        state.apply_event(AppEvent::MutationFailed {
            epoch,
            media_id: media_id(1),
            rollback: clear_rb,
            error: "500".to_owned(),
            is_auth_error: false,
            retry_after_secs: None,
            rate_limit: RateLimitInfo::default(),
        });
        assert_eq!(
            state.selected_item().unwrap().entry.score,
            ScoreRaw::new(87)
        );

        // API-provided Point3 switches rating modal to the 4-option smiley picker.
        let mut api_lib = sample_library();
        api_lib.score_format = Some(ScoreFormat::Point3);
        state.apply_event(AppEvent::LibraryLoaded {
            epoch,
            media_type: MediaType::Anime,
            library: api_lib,
            rate_limit: RateLimitInfo::default(),
        });
        assert_eq!(state.effective_score_format(), ScoreFormat::Point3);
        state.handle_key(key(KeyCode::Char('r')));
        assert_eq!(state.modal, ActiveModal::RatingPicker { selected: 0 });
        assert_eq!(state.active_modal_options_count(), 4);
        state.handle_key(key(KeyCode::Char('j')));
        state.handle_key(key(KeyCode::Char('j')));
        let sad_cmds = state.handle_key(key(KeyCode::Enter));
        assert!(matches!(
            sad_cmds.as_slice(),
            [AppCommand::SaveScore {
                score: ScoreUpdate::Set(raw),
                ..
            }] if *raw == Point3Score::Sad.as_score_raw()
        ));

        // Help & Settings (?) cycles rating system (s) to Point5 (5★) and theme (t) to Terminal.
        state.handle_key(key(KeyCode::Char('?')));
        assert_eq!(state.modal, ActiveModal::Help);

        // Cycle theme: anilist -> terminal (transparent).
        assert_eq!(state.theme_name(), "anilist");
        let theme_cmds = state.handle_key(key(KeyCode::Char('t')));
        assert_eq!(state.theme_name(), "terminal");
        assert!(matches!(
            theme_cmds.as_slice(),
            [AppCommand::SaveAppConfig(cfg)] if cfg.theme == "terminal"
        ));

        // Cycle rating system: Auto -> Point10Decimal -> Point100 -> Point10 -> Point5.
        let mut cfg_cmds = Vec::new();
        for _ in 0..4 {
            cfg_cmds = state.handle_key(key(KeyCode::Char('s')));
        }
        state.handle_key(key(KeyCode::Esc));
        assert_eq!(state.modal, ActiveModal::None);
        assert_eq!(
            state.score_format_pref,
            ScoreFormatPreference::Override(ScoreFormat::Point5)
        );
        assert_eq!(state.effective_score_format(), ScoreFormat::Point5);
        assert!(matches!(
            cfg_cmds.as_slice(),
            [AppCommand::SaveAppConfig(cfg)]
                if cfg.score_format == ScoreFormatPreference::Override(ScoreFormat::Point5)
        ));

        state.handle_key(key(KeyCode::Char('r')));
        assert_eq!(state.active_modal_options_count(), 6);
        let star_cmds = state.handle_key(key(KeyCode::Char('4')));
        assert!(matches!(
            star_cmds.as_slice(),
            [AppCommand::SaveScore {
                score: ScoreUpdate::Set(raw),
                ..
            }] if raw.get() == 70
        ));
    }

    #[test]
    fn auth_screen_validation_field_cycling_and_submission() {
        let mut state = AppState::new(ThemePalette::from_name("nord"), AuthSession::default());
        let Screen::Auth(auth) = &state.screen else {
            panic!("expected Auth screen");
        };
        assert_eq!(auth.focused, AuthField::ClientId);
        assert!(auth.oauth_url_preview().is_none());

        // Ctrl+O without client ID sets inline error.
        let cmds = state.handle_key(ctrl('o'));
        assert!(cmds.is_empty());
        if let Screen::Auth(auth) = &state.screen {
            assert!(auth.error.is_some());
        }

        // Cycle forward and backward.
        state.handle_key(key(KeyCode::Tab));
        assert!(matches!(
            state.screen,
            Screen::Auth(AuthScreenState {
                focused: AuthField::OpenUrl,
                ..
            })
        ));
        state.handle_key(key(KeyCode::Tab));
        assert!(matches!(
            state.screen,
            Screen::Auth(AuthScreenState {
                focused: AuthField::Token,
                ..
            })
        ));
        state.handle_key(key(KeyCode::Tab));
        assert!(matches!(
            state.screen,
            Screen::Auth(AuthScreenState {
                focused: AuthField::Submit,
                ..
            })
        ));
        state.handle_key(key(KeyCode::BackTab));
        assert!(matches!(
            state.screen,
            Screen::Auth(AuthScreenState {
                focused: AuthField::Token,
                ..
            })
        ));
        state.handle_key(key(KeyCode::Up));
        state.handle_key(key(KeyCode::Up));
        assert!(matches!(
            state.screen,
            Screen::Auth(AuthScreenState {
                focused: AuthField::ClientId,
                ..
            })
        ));

        // Type Client ID (including 'q' which must not quit while typing).
        for ch in "123q".chars() {
            let cmds = state.handle_key(key(KeyCode::Char(ch)));
            assert!(cmds.is_empty());
        }
        state.handle_key(key(KeyCode::Backspace));
        if let Screen::Auth(auth) = &state.screen {
            assert_eq!(auth.client_id, "123");
            assert_eq!(
                auth.oauth_url_preview().as_deref(),
                Some("https://anilist.co/api/v2/oauth/authorize?client_id=123&response_type=token")
            );
        }

        // Open URL via Ctrl+O.
        let open_cmds = state.handle_key(ctrl('o'));
        assert!(matches!(
            open_cmds.as_slice(),
            [AppCommand::OpenUrl(url)] if url.contains("client_id=123")
        ));

        // Advance to Token, try Submit with blank token -> error.
        state.handle_key(key(KeyCode::Enter)); // OpenUrl
        state.handle_key(key(KeyCode::Tab)); // Token
        state.handle_key(key(KeyCode::Enter)); // Submit (token blank)
        let bad_submit = state.handle_key(key(KeyCode::Enter));
        assert!(bad_submit.is_empty());
        if let Screen::Auth(auth) = &state.screen {
            assert!(!auth.submitting);
            assert!(auth.error.is_some());
        }

        // Move back to Token, enter token, submit via Enter.
        state.handle_key(key(KeyCode::BackTab));
        for ch in "secret-tok".chars() {
            state.handle_key(key(KeyCode::Char(ch)));
        }
        let submit_cmds = state.handle_key(key(KeyCode::Enter));
        assert!(matches!(
            submit_cmds.as_slice(),
            [AppCommand::Authenticate { client_id, token }]
                if client_id == "123" && token == "secret-tok"
        ));
        if let Screen::Auth(auth) = &state.screen {
            assert!(auth.submitting);
            assert!(auth.error.is_none());
        }

        // AuthFailed clears submitting and records error.
        state.apply_event(AppEvent::AuthFailed {
            error: "HTTP 401".to_owned(),
            rate_limit: RateLimitInfo::default(),
        });
        if let Screen::Auth(auth) = &state.screen {
            assert!(!auth.submitting);
            assert_eq!(auth.error.as_deref(), Some("HTTP 401"));
        }

        // AuthSucceeded transitions to Library screen.
        let ok_cmds = state.apply_event(AppEvent::AuthSucceeded {
            client_id: "123".to_owned(),
            token: "secret-tok".to_owned(),
            username: "nkaet".to_owned(),
            rate_limit: RateLimitInfo::default(),
        });
        assert_eq!(state.screen, Screen::Library);
        assert_eq!(state.username.as_deref(), Some("nkaet"));
        assert!(state.syncing);
        assert!(
            ok_cmds
                .iter()
                .any(|c| matches!(c, AppCommand::SaveAuthSession(_)))
        );
        assert!(
            ok_cmds
                .iter()
                .any(|c| matches!(c, AppCommand::FetchLibrary(MediaType::Anime)))
        );
    }

    #[test]
    fn access_token_input_accepts_raw_headers_and_callback_urls() {
        assert_eq!(
            extract_access_token("  eyJ.a.b  ").as_deref(),
            Some("eyJ.a.b")
        );
        assert_eq!(
            extract_access_token("\"eyJ.a.b\"").as_deref(),
            Some("eyJ.a.b")
        );
        assert_eq!(
            extract_access_token("Bearer eyJ.a.b").as_deref(),
            Some("eyJ.a.b")
        );
        assert_eq!(
            extract_access_token("bearer eyJ.a.b").as_deref(),
            Some("eyJ.a.b")
        );
        assert_eq!(
            extract_access_token(
                "https://anilist.co/api/v2/oauth/pin#access_token=eyJ.a.b&token_type=Bearer"
            )
            .as_deref(),
            Some("eyJ.a.b")
        );
        assert_eq!(
            extract_access_token("https://example.com/callback?access_token=eyJ.a.b").as_deref(),
            Some("eyJ.a.b")
        );
        assert_eq!(extract_access_token("   "), None);
        assert_eq!(
            extract_access_token(
                "https://anilist.co/api/v2/oauth/pin#error=unsupported_grant_type"
            ),
            None
        );
    }

    #[test]
    fn auth_submit_extracts_token_from_callback_url_and_explains_grant_errors() {
        let mut auth = AuthScreenState {
            client_id: "123".to_owned(),
            token: "https://anilist.co/api/v2/oauth/pin#access_token=secret-tok".to_owned(),
            focused: AuthField::Token,
            submitting: false,
            error: None,
        };

        let cmds = submit_auth_form(&mut auth);
        assert!(matches!(
            cmds.as_slice(),
            [AppCommand::Authenticate { client_id, token }]
                if client_id == "123" && token == "secret-tok"
        ));

        auth.submitting = false;
        auth.token = "https://anilist.co/api/v2/oauth/pin#error=unsupported_grant_type".to_owned();
        let cmds = submit_auth_form(&mut auth);
        assert!(cmds.is_empty());
        assert!(!auth.submitting);
        assert!(
            auth.error
                .as_deref()
                .is_some_and(|error| error.contains("Redirect URL"))
        );
    }

    #[test]
    fn focus_cycling_help_modal_description_scroll_refresh_and_view_url() {
        let mut lib = sample_library();
        if let Some(item) = lib.get_mut(media_id(2)) {
            item.site_url = None;
        }
        let mut state = authenticated_state(lib);

        assert_eq!(state.focus, FocusPane::Table);
        state.handle_key(key(KeyCode::Tab));
        assert_eq!(state.focus, FocusPane::Details);
        state.handle_key(ctrl('n'));
        assert_eq!(state.focus, FocusPane::Sidebar);
        state.handle_key(ctrl('p'));
        assert_eq!(state.focus, FocusPane::Details);
        state.handle_key(key(KeyCode::BackTab));
        assert_eq!(state.focus, FocusPane::Table);

        state.handle_key(key(KeyCode::Char('?')));
        assert_eq!(state.modal, ActiveModal::Help);
        assert!(state.handle_key(key(KeyCode::Char('+'))).is_empty());
        state.handle_key(key(KeyCode::Char('?')));
        assert_eq!(state.modal, ActiveModal::None);

        state.handle_key(key(KeyCode::Char('J')));
        assert_eq!(state.description_scroll, 1);
        state.handle_key(key(KeyCode::PageDown));
        assert_eq!(state.description_scroll, 6);
        state.handle_key(key(KeyCode::Char('K')));
        assert_eq!(state.description_scroll, 5);
        state.handle_key(key(KeyCode::PageUp));
        assert_eq!(state.description_scroll, 0);

        let open_cmds = state.handle_key(key(KeyCode::Char('v')));
        assert!(matches!(
            open_cmds.as_slice(),
            [AppCommand::OpenUrl(u)] if u == "https://anilist.co/anime/1"
        ));

        let copy_cmds = state.handle_key(key(KeyCode::Char('V')));
        assert!(matches!(
            copy_cmds.as_slice(),
            [AppCommand::CopyUrl(u)] if u == "https://anilist.co/anime/1"
        ));

        state.handle_key(key(KeyCode::Char('j')));
        let missing_cmds = state.handle_key(key(KeyCode::Char('v')));
        assert!(missing_cmds.is_empty());
        assert_eq!(state.active_toast().unwrap().level, ToastLevel::Warning);

        let missing_copy_cmds = state.handle_key(key(KeyCode::Char('V')));
        assert!(missing_copy_cmds.is_empty());
        assert_eq!(state.active_toast().unwrap().level, ToastLevel::Warning);

        let refresh_cmds = state.handle_key(key(KeyCode::Char('R')));
        assert!(state.syncing);
        assert_eq!(
            refresh_cmds,
            vec![AppCommand::FetchLibrary(MediaType::Anime)]
        );

        let dup_refresh_cmds = state.handle_key(key(KeyCode::Char('R')));
        assert!(state.syncing);
        assert!(dup_refresh_cmds.is_empty());

        let old_epoch = state.session_epoch();
        let auth_cmds = state.apply_event(AppEvent::LibraryLoadFailed {
            epoch: old_epoch,
            media_type: MediaType::Anime,
            error: "Unauthorized".to_owned(),
            is_auth_error: true,
            rate_limit: RateLimitInfo::default(),
        });
        assert!(!state.syncing);
        assert!(state.library.is_empty());
        assert_eq!(state.visible_len(), 0);
        assert!(matches!(
            state.screen,
            Screen::Auth(AuthScreenState {
                focused: AuthField::Token,
                error: Some(_),
                ..
            })
        ));
        assert!(
            auth_cmds
                .iter()
                .any(|c| matches!(c, AppCommand::SaveAuthSession(s) if s.access_token.is_none()))
        );
    }

    #[test]
    fn stale_session_events_are_dropped_after_logout_or_reauth() {
        let mut state = authenticated_state(sample_library());
        let old_epoch = state.session_epoch();

        let cmds = state.handle_key(key(KeyCode::Char('+')));
        let old_rollback = match cmds.as_slice() {
            [AppCommand::ScheduleProgress { rollback, .. }] => rollback.clone(),
            other => panic!("expected ScheduleProgress, got {other:?}"),
        };

        state.handle_key(key(KeyCode::Char('l')));
        for _ in 0..6 {
            state.handle_key(key(KeyCode::Char('j')));
        }
        state.handle_key(key(KeyCode::Enter));
        assert!(matches!(state.screen, Screen::Auth(_)));
        let auth_epoch = state.session_epoch();
        assert_ne!(auth_epoch, old_epoch);

        state.handle_key(key(KeyCode::Tab));
        state.handle_key(key(KeyCode::Tab));
        state.handle_key(key(KeyCode::Char('x')));

        // Stale 401 from old session must not wipe the typed token or re-redirect.
        let stale_err = state.apply_event(AppEvent::LibraryLoadFailed {
            epoch: old_epoch,
            media_type: MediaType::Anime,
            error: "401".to_owned(),
            is_auth_error: true,
            rate_limit: RateLimitInfo::default(),
        });
        assert!(stale_err.is_empty());
        assert!(matches!(
            &state.screen,
            Screen::Auth(auth) if auth.token == "x" && auth.error.is_none()
        ));

        let stale_load = state.apply_event(AppEvent::LibraryLoaded {
            epoch: old_epoch,
            media_type: MediaType::Anime,
            library: sample_library(),
            rate_limit: RateLimitInfo::default(),
        });
        assert!(stale_load.is_empty());
        assert!(state.library.is_empty());

        state.apply_event(AppEvent::AuthSucceeded {
            client_id: "cid-new".to_owned(),
            token: "tok-new".to_owned(),
            username: "other_user".to_owned(),
            rate_limit: RateLimitInfo::default(),
        });
        let new_epoch = state.session_epoch();
        assert_ne!(new_epoch, auth_epoch);
        assert!(state.library.is_empty());

        assert!(
            state
                .apply_event(AppEvent::SnapshotLoaded {
                    epoch: old_epoch,
                    media_type: MediaType::Anime,
                    library: sample_library(),
                })
                .is_empty()
        );
        assert!(state.library.is_empty());

        assert!(
            state
                .apply_event(AppEvent::EntrySaved {
                    epoch: old_epoch,
                    media_id: media_id(1),
                    entry: LibraryEntry {
                        id: Some(entry_id(1001)),
                        status: LibraryStatus::Completed,
                        progress: 28,
                        score: None,
                    },
                    rollback: old_rollback,
                    rate_limit: RateLimitInfo::default(),
                })
                .is_empty()
        );
        assert!(state.library.is_empty());

        let snap_cmds = state.apply_event(AppEvent::SnapshotLoaded {
            epoch: new_epoch,
            media_type: MediaType::Anime,
            library: sample_library(),
        });
        assert_eq!(state.visible_len(), 2);
        assert!(!snap_cmds.is_empty());
    }

    #[test]
    fn sort_picker_and_reverse_toggle_reorder_visible_rows_and_persist_config() {
        let mut state = authenticated_state(sample_library());
        assert_eq!(state.visible_items()[0].id, media_id(1));
        assert_eq!(state.visible_items()[1].id, media_id(2));
        assert_eq!(state.sort_field, SortField::Updated);
        assert_eq!(state.sort_direction, SortDirection::Desc);

        state.handle_key(key(KeyCode::Char('s')));
        assert_eq!(state.modal, ActiveModal::SortPicker { selected: 0 });
        state.handle_key(key(KeyCode::Char('j')));
        assert_eq!(state.modal, ActiveModal::SortPicker { selected: 1 });
        let cmds = state.handle_key(key(KeyCode::Enter));
        assert_eq!(state.modal, ActiveModal::None);
        assert_eq!(state.sort_field, SortField::Title);
        assert_eq!(state.sort_direction, SortDirection::Asc);
        // Dandadan (id 2) < Frieren (id 1) alphabetically; previous selection (id 1) is preserved.
        assert_eq!(state.visible_items()[0].id, media_id(2));
        assert_eq!(state.visible_items()[1].id, media_id(1));
        assert_eq!(state.selected_item().map(|i| i.id), Some(media_id(1)));
        assert!(cmds.iter().any(|cmd| matches!(
            cmd,
            AppCommand::SaveAppConfig(cfg)
                if cfg.sort_by == SortField::Title && cfg.sort_order == SortDirection::Asc
        )));

        let rev_cmds = state.handle_key(key(KeyCode::Char('S')));
        assert_eq!(state.sort_field, SortField::Title);
        assert_eq!(state.sort_direction, SortDirection::Desc);
        assert_eq!(state.visible_items()[0].id, media_id(1));
        assert_eq!(state.visible_items()[1].id, media_id(2));
        assert!(rev_cmds.iter().any(|cmd| matches!(
            cmd,
            AppCommand::SaveAppConfig(cfg)
                if cfg.sort_by == SortField::Title && cfg.sort_order == SortDirection::Desc
        )));
    }

    #[test]
    fn startup_snapshot_freshness_respects_10_second_window() {
        assert!(is_snapshot_fresh(1_700_000_000, 1_700_000_000));
        assert!(is_snapshot_fresh(1_700_000_000, 1_700_000_009));
        assert!(!is_snapshot_fresh(1_700_000_000, 1_700_000_010));
        assert!(!is_snapshot_fresh(1_700_000_000, 1_700_000_120));
        // Future clock skew is treated as stale.
        assert!(!is_snapshot_fresh(1_700_000_050, 1_700_000_000));
    }

    #[test]
    fn airing_schedule_tracks_next_refresh_and_optimistic_progress_updates_unwatched() {
        use crate::domain::NextAiringEpisode;
        use std::num::NonZeroU32;

        let now = current_unix_secs();
        let soon_airing = now + 120;
        let later_airing = now + 3_600;

        let mut ongoing_a = sample_item(
            10,
            "Show A",
            None,
            LibraryStatus::Watching,
            4,
            Some(12),
            None,
        )
        .with_next_airing(NextAiringEpisode::new(7, soon_airing));
        ongoing_a.release_status = "RELEASING".to_owned();

        let mut ongoing_b = sample_item(
            20,
            "Show B",
            None,
            LibraryStatus::Watching,
            5,
            Some(12),
            None,
        )
        .with_next_airing(NextAiringEpisode::new(7, later_airing));
        ongoing_b.release_status = "RELEASING".to_owned();

        let finished = sample_item(
            30,
            "Show C",
            None,
            LibraryStatus::Watching,
            1,
            Some(12),
            None,
        );

        let mut map = HashMap::new();
        map.insert(
            LibraryStatus::Watching,
            vec![finished, ongoing_b, ongoing_a],
        );
        let library = LibraryCollection::from_lists(map);

        let mut state = authenticated_state(LibraryCollection::default());
        let epoch = state.session_epoch();
        state.apply_event(AppEvent::LibraryLoaded {
            epoch,
            media_type: MediaType::Anime,
            library,
            rate_limit: RateLimitInfo::default(),
        });

        // Tracks earliest upcoming airing_at across active releasing shows.
        assert_eq!(state.next_airing_refresh_at, Some(soon_airing));

        // Sort by Unwatched Desc: Show A (2 behind) -> Show B (1 behind) -> Show C (finished).
        state.sort_field = SortField::Unwatched;
        state.sort_direction = SortDirection::Desc;
        state.rebuild_visible_rows();
        assert_eq!(state.visible_items()[0].id, media_id(10));
        assert_eq!(state.visible_items()[1].id, media_id(20));
        assert_eq!(state.visible_items()[2].id, media_id(30));

        // Optimistic `+` immediately reduces episodes_behind from 2 -> 1 without waiting for API.
        state.table_selected = 0;
        assert_eq!(
            state
                .selected_item()
                .unwrap()
                .episodes_behind(now)
                .map(NonZeroU32::get),
            Some(2)
        );
        let _ = state.handle_key(key(KeyCode::Char('+')));
        assert_eq!(
            state
                .selected_item()
                .unwrap()
                .episodes_behind(now)
                .map(NonZeroU32::get),
            Some(1)
        );
        // `=` increments episode progress, since + requires shift
        let _ = state.handle_key(key(KeyCode::Char('=')));
        assert_eq!(state.selected_item().unwrap().episodes_behind(now), None);

        // Simulate airing boundary passing on Tick: next_airing_refresh_at recomputes.
        state.next_airing_refresh_at = Some(now.saturating_sub(1));
        state.apply_event(AppEvent::Tick);
        assert_eq!(state.next_airing_refresh_at, Some(soon_airing));
    }

    #[test]
    fn base64_and_osc52_encode_correctly() {
        assert_eq!(encode_base64(b""), "");
        assert_eq!(encode_base64(b"f"), "Zg==");
        assert_eq!(encode_base64(b"fo"), "Zm8=");
        assert_eq!(encode_base64(b"foo"), "Zm9v");
        assert_eq!(encode_base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(
            osc52_sequence("https://anilist.co/anime/1"),
            "\x1b]52;c;aHR0cHM6Ly9hbmlsaXN0LmNvL2FuaW1lLzE=\x07"
        );
    }

    #[test]
    fn pop_next_persist_op_coalesces_snapshots_and_respects_remove_barrier() {
        let lib_a = sample_library();
        let lib_b = LibraryCollection::default();

        // Repeated SaveSnapshot for the same user coalesces to the latest one, ORing prune_covers,
        // while preserving interleaved config saves.
        let mut queue = VecDeque::from([
            PersistOp::SaveSnapshot {
                username: "Alice".to_owned(),
                media_type: MediaType::Anime,
                library: lib_a.clone(),
                prune_covers: true,
            },
            PersistOp::SaveAppConfig(AppConfig::default()),
            PersistOp::SaveSnapshot {
                username: "alice".to_owned(),
                media_type: MediaType::Anime,
                library: lib_b.clone(),
                prune_covers: false,
            },
        ]);

        assert!(matches!(
            pop_next_persist_op(&mut queue),
            Some(PersistOp::SaveAppConfig(_))
        ));
        match pop_next_persist_op(&mut queue) {
            Some(PersistOp::SaveSnapshot {
                username,
                media_type,
                library,
                prune_covers,
            }) => {
                assert_eq!(username, "alice");
                assert_eq!(media_type, MediaType::Anime);
                assert_eq!(library, lib_b);
                assert!(prune_covers);
            }
            _ => panic!("expected coalesced SaveSnapshot"),
        }
        assert!(pop_next_persist_op(&mut queue).is_none());

        // RemoveSnapshot acts as a barrier: an earlier SaveSnapshot is NOT dropped across RemoveSnapshot.
        let mut barrier_queue = VecDeque::from([
            PersistOp::SaveSnapshot {
                username: "Alice".to_owned(),
                media_type: MediaType::Anime,
                library: lib_a,
                prune_covers: false,
            },
            PersistOp::RemoveSnapshot {
                username: "alice".to_owned(),
            },
            PersistOp::SaveAuthSession(AuthSession::default()),
            PersistOp::SaveSnapshot {
                username: "Alice".to_owned(),
                media_type: MediaType::Anime,
                library: lib_b,
                prune_covers: false,
            },
        ]);

        assert!(matches!(
            pop_next_persist_op(&mut barrier_queue),
            Some(PersistOp::SaveSnapshot {
                prune_covers: false,
                ..
            })
        ));
        assert!(matches!(
            pop_next_persist_op(&mut barrier_queue),
            Some(PersistOp::RemoveSnapshot { .. })
        ));
        assert!(matches!(
            pop_next_persist_op(&mut barrier_queue),
            Some(PersistOp::SaveAuthSession(_))
        ));
        assert!(matches!(
            pop_next_persist_op(&mut barrier_queue),
            Some(PersistOp::SaveSnapshot {
                prune_covers: false,
                ..
            })
        ));
        assert!(pop_next_persist_op(&mut barrier_queue).is_none());
    }

    #[test]
    fn sync_guard_balances_begin_and_end_on_success_and_error() {
        use std::io::Write;
        use std::sync::{Arc, Mutex};

        const BEGIN_SEQ: &str = "\x1b[?2026h";
        const END_SEQ: &str = "\x1b[?2026l";

        #[derive(Clone, Default)]
        struct SharedSink {
            bytes: Arc<Mutex<Vec<u8>>>,
            fail_on_next_draw_write: Arc<Mutex<bool>>,
        }

        impl Write for SharedSink {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                let mut fail = self.fail_on_next_draw_write.lock().unwrap();
                // Fail only on cell payload writes (after BeginSynchronizedUpdate has been written).
                if *fail && !buf.starts_with(BEGIN_SEQ.as_bytes()) {
                    *fail = false;
                    return Err(std::io::Error::other("simulated write error"));
                }
                self.bytes.lock().unwrap().extend_from_slice(buf);
                Ok(buf.len())
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        fn count_seq(haystack: &[u8], seq: &[u8]) -> usize {
            haystack.windows(seq.len()).filter(|w| *w == seq).count()
        }

        // 1. Success path: Terminal::draw emits exactly 1 Begin and 1 End.
        let sink = SharedSink::default();
        let mut terminal = Terminal::new(SyncCrosstermBackend::new(sink.clone())).unwrap();
        terminal
            .draw(|f| {
                f.render_widget(ratatui::widgets::Paragraph::new("hello"), f.area());
            })
            .unwrap();
        drop(terminal);
        let recorded = sink.bytes.lock().unwrap().clone();
        assert_eq!(count_seq(&recorded, BEGIN_SEQ.as_bytes()), 1);
        assert_eq!(count_seq(&recorded, END_SEQ.as_bytes()), 1);

        // 2. Draw error path: failing mid-draw still emits balanced EndSynchronizedUpdate.
        let err_sink = SharedSink::default();
        *err_sink.fail_on_next_draw_write.lock().unwrap() = true;
        let mut err_backend = SyncCrosstermBackend::new(err_sink.clone());
        let cell = Cell::new("X");
        let draw_res = err_backend.draw(std::iter::once((0, 0, &cell)));
        assert!(draw_res.is_err());
        drop(err_backend);
        let err_recorded = err_sink.bytes.lock().unwrap().clone();
        assert_eq!(count_seq(&err_recorded, BEGIN_SEQ.as_bytes()), 1);
        assert_eq!(count_seq(&err_recorded, END_SEQ.as_bytes()), 1);

        // 3. Drop guard path: begin without flush still closes on Drop.
        let drop_sink = SharedSink::default();
        {
            let mut drop_backend = SyncCrosstermBackend::new(drop_sink.clone());
            let cell = Cell::new("Y");
            drop_backend.draw(std::iter::once((0, 0, &cell))).unwrap();
        }
        let drop_recorded = drop_sink.bytes.lock().unwrap().clone();
        assert_eq!(count_seq(&drop_recorded, BEGIN_SEQ.as_bytes()), 1);
        assert_eq!(count_seq(&drop_recorded, END_SEQ.as_bytes()), 1);
    }

    #[test]
    fn bracketed_paste_populates_auth_token_and_filter_in_single_event() {
        // 1. Auth screen paste into Token strips CR/LF, trims whitespace, clears error, sets changed.
        let mut auth_state =
            AppState::new(ThemePalette::from_name("anilist"), AuthSession::default());
        if let Screen::Auth(ref mut auth) = auth_state.screen {
            auth.focused = AuthField::Token;
            auth.error = Some("previous error".to_owned());
        }
        let pasted_url = "  https://anilist.co/api/v2/oauth/pin#access_token=\r\ntok-abc-123&token_type=Bearer  \n";
        let outcome = auth_state.handle_paste(pasted_url);
        assert!(outcome.changed);
        assert!(outcome.commands.is_empty());
        if let Screen::Auth(ref auth) = auth_state.screen {
            assert_eq!(
                auth.token,
                "https://anilist.co/api/v2/oauth/pin#access_token=tok-abc-123&token_type=Bearer"
            );
            assert!(auth.error.is_none());
        } else {
            panic!("expected auth screen");
        }

        // Auth paste into ClientId also strips newlines and trims.
        if let Screen::Auth(ref mut auth) = auth_state.screen {
            auth.focused = AuthField::ClientId;
        }
        let cid_outcome = auth_state.handle_paste(" 12345\r\n ");
        assert!(cid_outcome.changed);
        if let Screen::Auth(ref auth) = auth_state.screen {
            assert_eq!(auth.client_id, "12345");
        }

        // Auth paste when submitting is ignored.
        if let Screen::Auth(ref mut auth) = auth_state.screen {
            auth.submitting = true;
        }
        assert_eq!(auth_state.handle_paste("ignored"), PasteOutcome::default());

        // 2. Library screen paste when filter_active replaces newlines with spaces, rebuilds rows, returns commands.
        let mut map = HashMap::new();
        map.insert(
            LibraryStatus::Watching,
            vec![
                sample_item(
                    1,
                    "Frieren: Beyond Journey's End",
                    None,
                    LibraryStatus::Watching,
                    10,
                    Some(28),
                    None,
                ),
                sample_item(
                    2,
                    "Dandadan",
                    None,
                    LibraryStatus::Watching,
                    5,
                    Some(12),
                    None,
                ),
            ],
        );
        let mut lib_state = authenticated_state(LibraryCollection::from_lists(map));
        lib_state.filter_active = false;
        assert_eq!(lib_state.handle_paste("Frieren"), PasteOutcome::default());

        lib_state.filter_active = true;
        lib_state.description_scroll = 4;
        let lib_outcome = lib_state.handle_paste("Frieren:\r\nBeyond");
        assert!(lib_outcome.changed);
        assert_eq!(lib_state.filter_query, "Frieren: Beyond");
        assert_eq!(lib_state.description_scroll, 0);
        assert_eq!(lib_state.visible_len(), 1);
        assert_eq!(lib_state.selected_item().map(|i| i.id), Some(media_id(1)));
        assert!(!lib_outcome.commands.is_empty());
    }

    #[test]
    fn fuzzy_search_ranks_breaks_ties_and_clears_highlights_on_reset() {
        let mut lists = HashMap::new();
        lists.insert(
            LibraryStatus::Watching,
            vec![
                sample_item(
                    1,
                    "Frieren: Beyond Journey's End",
                    Some("Sousou no Frieren"),
                    LibraryStatus::Watching,
                    10,
                    Some(28),
                    None,
                ),
                sample_item(
                    2,
                    "Bocchi the Rock!",
                    None,
                    LibraryStatus::Watching,
                    5,
                    Some(12),
                    None,
                ),
                sample_item(
                    3,
                    "Fate/Zero",
                    None,
                    LibraryStatus::Watching,
                    2,
                    Some(25),
                    None,
                ),
            ],
        );

        let mut state = authenticated_state(LibraryCollection::from_lists(lists));
        assert!(state.visible_title_highlights.is_empty());

        // Fuzzy query matches Frieren via subsequence "frrn".
        state.filter_query = "frrn".to_owned();
        state.rebuild_visible_rows();
        assert_eq!(state.visible_rows().len(), 1);
        assert_eq!(state.visible_title_highlights.len(), 1);
        assert!(!state.visible_title_highlights[0].is_empty());
        assert_eq!(state.selected_item().map(|i| i.id), Some(media_id(1)));

        // Clearing filter query clears visible_title_highlights.
        state.filter_query.clear();
        state.rebuild_visible_rows();
        assert_eq!(state.visible_rows().len(), 3);
        assert!(state.visible_title_highlights.is_empty());

        // Populating highlights again then logging out clears visible_title_highlights.
        state.filter_query = "bocchi".to_owned();
        state.rebuild_visible_rows();
        assert_eq!(state.visible_title_highlights.len(), 1);
        let _ = state.perform_logout();
        assert!(state.visible_rows().is_empty());
        assert!(state.visible_title_highlights.is_empty());

        // AuthSucceeded after re-auth also keeps highlights empty.
        let _ = state.apply_event(AppEvent::AuthSucceeded {
            client_id: "cid".to_owned(),
            token: "tok".to_owned(),
            username: "nkaet".to_owned(),
            rate_limit: RateLimitInfo::default(),
        });
        assert!(state.visible_title_highlights.is_empty());
    }

    #[test]
    fn cached_overview_invalidates_on_mutations_and_time_boundaries() {
        use crate::domain::NextAiringEpisode;

        let base_now = 1_700_000_040u64; // base_now / 60 == 28_333_334
        let mut airing = sample_item(
            1,
            "Airing Show",
            None,
            LibraryStatus::Watching,
            4,
            Some(12),
            None,
        )
        .with_next_airing(NextAiringEpisode::new(6, base_now + 10));
        airing.release_status = "RELEASING".to_owned();

        let mut map = HashMap::new();
        map.insert(LibraryStatus::Watching, vec![airing]);
        let mut state = authenticated_state(LibraryCollection::from_lists(map));
        state.recompute_next_airing_refresh(base_now);

        // Initial compute at base_now: 5 aired, 4 watched -> 1 unwatched.
        let (counts, ov1) = state.overview(base_now);
        assert_eq!(counts[LibraryStatus::Watching.index()], 1);
        assert_eq!(ov1.episodes_watched, 4);
        assert_eq!(ov1.unwatched_episodes, 1);
        assert!(state.cached_overview.is_some());

        // Same 60s bucket and before next_airing_refresh_at -> cache hit.
        let (_, ov_hit) = state.overview(base_now + 5);
        assert_eq!(ov_hit.unwatched_episodes, 1);

        // Crossing next_airing_refresh_at (base_now + 10) misses cache -> 6 aired, 2 unwatched.
        let (_, ov_airing) = state.overview(base_now + 10);
        assert_eq!(ov_airing.unwatched_episodes, 2);

        // Crossing 60s boundary misses cache and updates cached_at_unix.
        let next_minute = ((base_now / 60) + 1) * 60;
        let _ = state.overview(next_minute);
        assert_eq!(
            state.cached_overview.map(|(_, _, ts)| ts),
            Some(next_minute)
        );

        // Optimistic progress mutation invalidates cached_overview.
        let _ = state.handle_key(key(KeyCode::Char('+')));
        assert!(state.cached_overview.is_none());
        let (_, ov_prog) = state.overview(next_minute);
        assert_eq!(ov_prog.episodes_watched, 5);

        // Optimistic score update invalidates cached_overview.
        state.handle_key(key(KeyCode::Char('r')));
        for ch in ['9', '.', '0'] {
            state.handle_key(key(KeyCode::Char(ch)));
        }
        let _ = state.handle_key(key(KeyCode::Enter));
        assert!(state.cached_overview.is_none());
        let (_, ov_rated) = state.overview(next_minute);
        assert_eq!(ov_rated.rated_count, 1);

        // Optimistic delete invalidates cached_overview.
        state.handle_key(key(KeyCode::Char('a')));
        for _ in 0..6 {
            state.handle_key(key(KeyCode::Down));
        }
        let del_cmds = state.handle_key(key(KeyCode::Enter));
        assert!(state.cached_overview.is_none());
        let (_, ov_deleted) = state.overview(next_minute);
        assert_eq!(ov_deleted.total_titles, 0);

        // Rollback via MutationFailed invalidates cached_overview.
        let rollback = match del_cmds.first() {
            Some(AppCommand::DeleteEntry { rollback, .. }) => rollback.clone(),
            other => panic!("expected DeleteEntry, got {other:?}"),
        };
        let epoch = state.session_epoch();
        state.apply_event(AppEvent::MutationFailed {
            epoch,
            media_id: media_id(1),
            rollback,
            error: "fail".to_owned(),
            is_auth_error: false,
            retry_after_secs: None,
            rate_limit: RateLimitInfo::default(),
        });
        assert!(state.cached_overview.is_none());
        let (_, ov_restored) = state.overview(next_minute);
        assert_eq!(ov_restored.total_titles, 1);

        // Logout invalidates cached_overview.
        let _ = state.perform_logout();
        assert!(state.cached_overview.is_none());
    }

    #[test]
    fn help_modal_toggles_adaptive_accent_and_saves_config() {
        let mut state = authenticated_state(sample_library());
        assert!(state.config().adaptive_cover_accent);

        state.handle_key(key(KeyCode::Char('?')));
        assert_eq!(state.modal, ActiveModal::Help);

        let accent_off = state.handle_key(key(KeyCode::Char('c')));
        assert!(!state.config().adaptive_cover_accent);
        assert!(matches!(
            accent_off.as_slice(),
            [AppCommand::SaveAppConfig(cfg)] if !cfg.adaptive_cover_accent
        ));
        assert_eq!(
            state.active_toast().map(|t| t.message.as_str()),
            Some("Adaptive Cover Accent: Off")
        );

        let accent_on = state.handle_key(key(KeyCode::Char('c')));
        assert!(state.config().adaptive_cover_accent);
        assert!(matches!(
            accent_on.as_slice(),
            [AppCommand::SaveAppConfig(cfg)] if cfg.adaptive_cover_accent
        ));
    }

    #[test]
    fn cover_loaded_stores_accent_via_insert_with_accent() {
        use image::{DynamicImage, ImageBuffer, Rgba};
        use ratatui_image::picker::Picker;

        let mut state = authenticated_state(sample_library());
        let img = DynamicImage::ImageRgba8(ImageBuffer::from_pixel(4, 4, Rgba([220, 40, 60, 255])));
        let proto = Picker::halfblocks().new_resize_protocol(img);

        let _ = state.apply_event(AppEvent::CoverLoaded(CoverLoaded {
            media_id: media_id(1),
            result: Ok(proto),
            accent: Some([220, 40, 60]),
        }));
        assert_eq!(
            state.cover_cache.get_accent(media_id(1)),
            Some([220, 40, 60])
        );
    }

    #[test]
    fn toggle_media_type_switches_between_anime_and_manga_without_clobbering() {
        let anime_lib = sample_library();
        let mut manga_lists = HashMap::new();
        manga_lists.insert(
            LibraryStatus::Watching,
            vec![AnimeItem::new(
                media_id(30002),
                "Berserk".to_owned(),
                None,
                Some(376),
                "RELEASING".to_owned(),
                Some(94),
                vec!["Action".to_owned()],
                "Guts.".to_owned(),
                None,
                None,
                LibraryEntry {
                    id: Some(entry_id(9001)),
                    status: LibraryStatus::Watching,
                    progress: 120,
                    score: None,
                },
            )],
        );
        let manga_lib = LibraryCollection::from_lists(manga_lists);

        let mut state = authenticated_state(anime_lib);
        let epoch = state.session_epoch();
        assert_eq!(state.media_type, MediaType::Anime);
        assert_eq!(state.selected_item().unwrap().id, media_id(1));

        // Pressing 'm' switches to Manga and emits LoadMediaSnapshot(Manga).
        let to_manga = state.handle_key(key(KeyCode::Char('m')));
        assert_eq!(state.media_type, MediaType::Manga);
        assert_eq!(state.visible_len(), 0);
        assert!(to_manga.contains(&AppCommand::LoadMediaSnapshot(MediaType::Manga)));

        // Background Manga LibraryLoaded populates active Manga view.
        let _ = state.apply_event(AppEvent::LibraryLoaded {
            epoch,
            media_type: MediaType::Manga,
            library: manga_lib,
            rate_limit: RateLimitInfo::default(),
        });
        assert_eq!(state.visible_len(), 1);
        assert_eq!(state.selected_item().unwrap().title, "Berserk");

        // Pressing 'm' again switches back to Anime and preserves Anime library in memory.
        let to_anime = state.handle_key(key(KeyCode::Char('m')));
        assert_eq!(state.media_type, MediaType::Anime);
        assert_eq!(state.selected_item().unwrap().id, media_id(1));
        assert!(
            to_anime
                .iter()
                .all(|c| !matches!(c, AppCommand::LoadMediaSnapshot(_)))
        );

        // Background Manga LibraryLoaded arriving while viewing Anime updates inactive_library cleanly.
        let mut updated_manga_lists = HashMap::new();
        updated_manga_lists.insert(
            LibraryStatus::Watching,
            vec![AnimeItem::new(
                media_id(30003),
                "Vagabond".to_owned(),
                None,
                Some(327),
                "HIATUS".to_owned(),
                Some(92),
                vec!["Drama".to_owned()],
                "Musashi.".to_owned(),
                None,
                None,
                LibraryEntry {
                    id: Some(entry_id(9002)),
                    status: LibraryStatus::Watching,
                    progress: 50,
                    score: None,
                },
            )],
        );
        let bg_cmds = state.apply_event(AppEvent::LibraryLoaded {
            epoch,
            media_type: MediaType::Manga,
            library: LibraryCollection::from_lists(updated_manga_lists),
            rate_limit: RateLimitInfo::default(),
        });
        assert_eq!(state.media_type, MediaType::Anime);
        assert_eq!(state.selected_item().unwrap().id, media_id(1));
        assert!(bg_cmds.contains(&AppCommand::SaveSnapshot {
            media_type: MediaType::Manga,
            prune_covers: false,
        }));

        let _ = state.handle_key(key(KeyCode::Char('m')));
        assert_eq!(state.media_type, MediaType::Manga);
        assert_eq!(state.selected_item().unwrap().title, "Vagabond");
    }

    #[test]
    fn notes_editor_saves_pastes_clears_and_rolls_back_on_failure() {
        let mut state = authenticated_state(sample_library());
        let epoch = state.session_epoch();

        // Press 'n' to open NotesEditor, type + paste text, and save with Enter.
        state.handle_key(key(KeyCode::Char('n')));
        assert_eq!(state.modal, ActiveModal::NotesEditor);
        for ch in "Watch ".chars() {
            state.handle_key(key(KeyCode::Char(ch)));
        }
        let paste = state.handle_paste("ep 10\r\nagain");
        assert!(paste.changed);
        assert_eq!(state.notes_input, "Watch ep 10\nagain");

        let save_cmds = state.handle_key(key(KeyCode::Enter));
        assert_eq!(state.modal, ActiveModal::None);
        assert_eq!(
            state.selected_item().unwrap().notes.as_deref(),
            Some("Watch ep 10\nagain")
        );

        let rollback = match save_cmds.as_slice() {
            [
                AppCommand::SaveNotes {
                    media_id: id,
                    notes,
                    rollback,
                },
            ] => {
                assert_eq!(*id, media_id(1));
                assert_eq!(notes.as_deref(), Some("Watch ep 10\nagain"));
                rollback.clone()
            }
            other => panic!("expected SaveNotes, got {other:?}"),
        };

        // Failure rolls back to previous note (None).
        state.apply_event(AppEvent::MutationFailed {
            epoch,
            media_id: media_id(1),
            rollback,
            error: "500".to_owned(),
            is_auth_error: false,
            retry_after_secs: None,
            rate_limit: RateLimitInfo::default(),
        });
        assert_eq!(state.selected_item().unwrap().notes, None);
    }
}
