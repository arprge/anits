//! Application state machine, optimistic mutation reconciliation, and async event loop.

use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::time::{Duration, Instant};

use lru::LruCache;
use ratatui::layout::Rect;

use crate::api::RateLimitInfo;
use crate::cache::{CoverCache, CoverLoaded};
use crate::config::{
    AppConfig, AuthSession, DEFAULT_CLIENT_ID, DetailsPlacement, ScoreFormatPreference,
    SidebarPlacement, TerminalTintMode, ThemePalette, oauth_url,
};
use crate::current_unix_secs;
use crate::domain::{
    AnimeItem, AnimeSeason, BrowseBundle, BrowseFetch, BrowsePage, BrowsePageInfo, BrowseSection,
    BrowseSort, BrowseViewMode, CatalogMedia, EntryId, LibraryCollection, LibraryEntry,
    LibraryOverview, LibraryStatus, MediaId, MediaType, Point3Score, ScoreFormat, ScoreRaw,
    ScoreUpdate, SortDirection, SortField,
};
use crate::search::FuzzySearchEngine;

mod browse;
mod handlers;
mod modals;
mod runtime;

#[cfg(test)]
mod tests;

pub use runtime::{
    SyncCrosstermBackend, reset_terminal_background_if_active, run_app, run_app_with_warnings,
};

const PROGRESS_DEBOUNCE: Duration = Duration::from_millis(340);
const SEARCH_DEBOUNCE: Duration = Duration::from_millis(450);
const SEARCH_CACHE_CAP: NonZeroUsize = NonZeroUsize::new(32).unwrap();
const STARTUP_SNAPSHOT_FRESHNESS_SECS: u64 = 10;
const QUIT_FLUSH_TIMEOUT: Duration = Duration::from_secs(3);
const QUIT_FLUSH_PACE_DELAY: Duration = Duration::from_millis(150);
const TOAST_BRIEF: Duration = Duration::from_millis(900);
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AppPage {
    #[default]
    Library,
    Seasonals,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct BrowsePageKey {
    media_type: MediaType,
    section: BrowseSection,
    season: AnimeSeason,
    year: i32,
    page: u32,
}

impl BrowsePageKey {
    fn new(
        media_type: MediaType,
        section: BrowseSection,
        season: AnimeSeason,
        year: i32,
        page: u32,
    ) -> Self {
        let (norm_season, norm_year) =
            if media_type == MediaType::Anime && section.supports_season_step() {
                (season, year)
            } else {
                (AnimeSeason::Winter, 0)
            };
        Self {
            media_type,
            section,
            season: norm_season,
            year: norm_year,
            page,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SeasonalsState {
    pub media_type: MediaType,
    pub section: BrowseSection,
    pub focus: FocusPane,
    pub season: AnimeSeason,
    pub year: i32,
    anime_bundle_season: Option<(AnimeSeason, i32)>,
    anime_bundle: Option<BrowseBundle>,
    manga_bundle: Option<BrowseBundle>,
    page_cache: HashMap<BrowsePageKey, BrowsePage>,
    pub page: u32,
    pub page_info: BrowsePageInfo,
    pub page_loading: Option<u32>,
    pub loading: bool,
    pub error: Option<String>,
    pub detail_open: bool,
    request_seq: u64,
    pub selected: usize,
    pub offset: usize,
    pub description_scroll: u16,
    pub filter_query: String,
    pub filter_active: bool,
    pub hide_in_library: bool,
    pub sort: BrowseSort,
    pub view_mode: BrowseViewMode,
    pub grid_cols: usize,
    pub grid_visible_rows: usize,
    pub visible_indices: Vec<usize>,
    pub visible_title_highlights: Vec<Vec<u32>>,
}

fn normalize_browse_section(media_type: MediaType, section: BrowseSection) -> BrowseSection {
    if media_type == MediaType::Manga && !BrowseSection::MANGA_SECTIONS.contains(&section) {
        BrowseSection::Trending
    } else {
        section
    }
}

impl SeasonalsState {
    #[must_use]
    pub fn new(season: AnimeSeason, year: i32) -> Self {
        Self::from_config(season, year, &AppConfig::default())
    }

    #[must_use]
    pub(crate) fn from_config(season: AnimeSeason, year: i32, cfg: &AppConfig) -> Self {
        let media_type = cfg.library.default_media;
        let section = normalize_browse_section(media_type, cfg.browse.default_section);
        Self {
            media_type,
            section,
            focus: FocusPane::Table,
            season,
            year,
            anime_bundle_season: None,
            anime_bundle: None,
            manga_bundle: None,
            page_cache: HashMap::new(),
            page: 1,
            page_info: BrowsePageInfo::default(),
            page_loading: None,
            loading: false,
            error: None,
            detail_open: false,
            request_seq: 0,
            selected: 0,
            offset: 0,
            description_scroll: 0,
            filter_query: String::new(),
            filter_active: false,
            hide_in_library: cfg.browse.hide_in_library,
            sort: BrowseSort::Default,
            view_mode: cfg.browse.default_view,
            grid_cols: 4,
            grid_visible_rows: 2,
            visible_indices: Vec::new(),
            visible_title_highlights: Vec::new(),
        }
    }

    #[must_use]
    pub fn has_bundle(&self, media_type: MediaType) -> bool {
        match media_type {
            MediaType::Anime => self.anime_bundle.is_some(),
            MediaType::Manga => self.manga_bundle.is_some(),
        }
    }

    #[must_use]
    pub fn bundle_for(&self, media_type: MediaType) -> Option<&BrowseBundle> {
        match media_type {
            MediaType::Anime => self.anime_bundle.as_ref(),
            MediaType::Manga => self.manga_bundle.as_ref(),
        }
    }

    fn anime_bundle_season_items(&self, season: AnimeSeason, year: i32) -> Option<&[CatalogMedia]> {
        let (base_season, base_year) = self.anime_bundle_season?;
        let bundle = self.anime_bundle.as_ref()?;
        if (season, year) == (base_season, base_year) {
            Some(&bundle.this_season)
        } else if (season, year) == base_season.next(base_year) {
            Some(&bundle.next_season)
        } else {
            None
        }
    }

    fn page_key(&self, page: u32) -> BrowsePageKey {
        BrowsePageKey::new(self.media_type, self.section, self.season, self.year, page)
    }

    fn cached_page(&self, key: &BrowsePageKey) -> Option<&BrowsePage> {
        self.page_cache.get(key)
    }

    fn store_bundle_pages(
        &mut self,
        media_type: MediaType,
        season: AnimeSeason,
        year: i32,
        fetch: &BrowseFetch,
    ) {
        for &section in BrowseSection::sections_for(media_type) {
            let (key_season, key_year) = match section {
                BrowseSection::NextSeason => season.next(year),
                _ => (season, year),
            };
            let key = BrowsePageKey::new(media_type, section, key_season, key_year, 1);
            self.page_cache.insert(
                key,
                BrowsePage {
                    items: fetch.bundle.items_for(section).to_vec(),
                    info: fetch.page_infos.for_section(section),
                },
            );
        }
    }

    fn reset_page(&mut self) {
        self.page = 1;
        self.page_loading = None;
        self.page_info = self
            .cached_page(&self.page_key(1))
            .map_or_else(BrowsePageInfo::default, |page| page.info);
    }

    #[must_use]
    pub fn section_count(&self, section: BrowseSection) -> Option<usize> {
        if self.media_type == MediaType::Anime
            && section == self.section
            && section.supports_season_step()
        {
            if let Some(page) = self.cached_page(&self.page_key(1)) {
                return Some(page.items.len());
            }
            if let Some(items) = self.anime_bundle_season_items(self.season, self.year) {
                return Some(items.len());
            }
        }
        if let Some(bundle) = self.bundle_for(self.media_type) {
            return Some(bundle.items_for(section).len());
        }
        None
    }

    #[must_use]
    pub fn current_items(&self) -> &[CatalogMedia] {
        if let Some(page) = self.cached_page(&self.page_key(self.page)) {
            return &page.items;
        }
        if self.media_type == MediaType::Anime
            && self.section.supports_season_step()
            && let Some(items) = self.anime_bundle_season_items(self.season, self.year)
        {
            return items;
        }
        self.bundle_for(self.media_type)
            .map_or(&[], |bundle| bundle.items_for(self.section))
    }

    #[must_use]
    pub fn is_cached(&self, season: AnimeSeason, year: i32) -> bool {
        let key = BrowsePageKey::new(MediaType::Anime, BrowseSection::ThisSeason, season, year, 1);
        self.anime_bundle_season_items(season, year).is_some() || self.cached_page(&key).is_some()
    }

    #[must_use]
    pub fn selected_media(&self) -> Option<&CatalogMedia> {
        let &idx = self.visible_indices.get(self.selected)?;
        self.current_items().get(idx)
    }

    fn reset_for_session(&mut self, season: AnimeSeason, year: i32, cfg: &AppConfig) {
        self.media_type = cfg.library.default_media;
        self.section = normalize_browse_section(self.media_type, cfg.browse.default_section);
        self.focus = FocusPane::Table;
        self.season = season;
        self.year = year;
        self.anime_bundle_season = None;
        self.anime_bundle = None;
        self.manga_bundle = None;
        self.page_cache.clear();
        self.page = 1;
        self.page_info = BrowsePageInfo::default();
        self.page_loading = None;
        self.loading = false;
        self.error = None;
        self.request_seq = self.request_seq.wrapping_add(1);
        self.selected = 0;
        self.offset = 0;
        self.description_scroll = 0;
        self.filter_query.clear();
        self.filter_active = false;
        self.hide_in_library = cfg.browse.hide_in_library;
        self.sort = BrowseSort::Default;
        self.view_mode = cfg.browse.default_view;
        self.visible_indices.clear();
        self.visible_title_highlights.clear();
    }
}

#[derive(Debug)]
pub struct SearchAddState {
    pub media_type: MediaType,
    pub query: String,
    pub cursor: usize,
    last_searched_query: String,
    last_searched_type: MediaType,
    cache: LruCache<(MediaType, String), Vec<CatalogMedia>>,
    pub results: Vec<CatalogMedia>,
    pub selected: usize,
    pub offset: usize,
    pub loading: bool,
    pub error: Option<String>,
    pub detail_open: bool,
    request_seq: u64,
    debounce_deadline: Option<Instant>,
}

impl SearchAddState {
    #[must_use]
    pub fn new(media_type: MediaType) -> Self {
        Self {
            media_type,
            query: String::new(),
            cursor: 0,
            last_searched_query: String::new(),
            last_searched_type: media_type,
            cache: LruCache::new(SEARCH_CACHE_CAP),
            results: Vec::new(),
            selected: 0,
            offset: 0,
            loading: false,
            error: None,
            detail_open: false,
            request_seq: 0,
            debounce_deadline: None,
        }
    }

    fn reset(&mut self, media_type: MediaType) {
        self.media_type = media_type;
        self.query.clear();
        self.cursor = 0;
        self.last_searched_query.clear();
        self.last_searched_type = media_type;
        self.results.clear();
        self.selected = 0;
        self.offset = 0;
        self.loading = false;
        self.error = None;
        self.request_seq = self.request_seq.wrapping_add(1);
        self.debounce_deadline = None;
    }

    fn reset_for_session(&mut self, media_type: MediaType) {
        self.reset(media_type);
        self.cache.clear();
    }

    #[must_use]
    pub fn selected_media(&self) -> Option<&CatalogMedia> {
        self.results.get(self.selected)
    }

    #[must_use]
    pub fn needs_search(&self) -> bool {
        let trimmed = self.query.trim();
        !trimmed.is_empty()
            && (trimmed != self.last_searched_query || self.media_type != self.last_searched_type)
    }

    fn clamped_cursor(&self) -> usize {
        let mut idx = self.cursor.min(self.query.len());
        while idx > 0 && !self.query.is_char_boundary(idx) {
            idx -= 1;
        }
        idx
    }

    pub(crate) fn insert_char(&mut self, ch: char) {
        let pos = self.clamped_cursor();
        self.query.insert(pos, ch);
        self.cursor = pos + ch.len_utf8();
    }

    pub(crate) fn insert_str(&mut self, text: &str) {
        let pos = self.clamped_cursor();
        self.query.insert_str(pos, text);
        self.cursor = pos + text.len();
    }

    pub(crate) fn backspace(&mut self) -> bool {
        let pos = self.clamped_cursor();
        if pos == 0 {
            return false;
        }
        let prev = self.query[..pos]
            .char_indices()
            .next_back()
            .map_or(0, |(idx, _)| idx);
        self.query.drain(prev..pos);
        self.cursor = prev;
        true
    }

    pub(crate) fn delete(&mut self) -> bool {
        let pos = self.clamped_cursor();
        if pos >= self.query.len() {
            return false;
        }
        let next = pos + self.query[pos..].chars().next().map_or(0, char::len_utf8);
        self.query.drain(pos..next);
        self.cursor = pos;
        true
    }

    pub(crate) fn move_left(&mut self) {
        let pos = self.clamped_cursor();
        if pos > 0 {
            self.cursor = self.query[..pos]
                .char_indices()
                .next_back()
                .map_or(0, |(idx, _)| idx);
        }
    }

    pub(crate) fn move_right(&mut self) {
        let pos = self.clamped_cursor();
        if pos < self.query.len() {
            self.cursor = pos + self.query[pos..].chars().next().map_or(0, char::len_utf8);
        }
    }

    pub(crate) fn move_home(&mut self) {
        self.cursor = 0;
    }

    pub(crate) fn move_end(&mut self) {
        self.cursor = self.query.len();
    }

    pub(crate) fn move_word_left(&mut self) {
        let mut pos = self.clamped_cursor();
        while pos > 0 {
            let Some((prev, ch)) = self.query[..pos].char_indices().next_back() else {
                break;
            };
            if !ch.is_whitespace() {
                break;
            }
            pos = prev;
        }
        while pos > 0 {
            let Some((prev, ch)) = self.query[..pos].char_indices().next_back() else {
                break;
            };
            if ch.is_whitespace() {
                break;
            }
            pos = prev;
        }
        self.cursor = pos;
    }

    pub(crate) fn move_word_right(&mut self) {
        let mut pos = self.clamped_cursor();
        while pos < self.query.len() {
            let Some(ch) = self.query[pos..].chars().next() else {
                break;
            };
            if !ch.is_whitespace() {
                break;
            }
            pos += ch.len_utf8();
        }
        while pos < self.query.len() {
            let Some(ch) = self.query[pos..].chars().next() else {
                break;
            };
            if ch.is_whitespace() {
                break;
            }
            pos += ch.len_utf8();
        }
        self.cursor = pos;
    }

    pub(crate) fn delete_word_before(&mut self) -> bool {
        let end = self.clamped_cursor();
        if end == 0 {
            return false;
        }
        self.move_word_left();
        let start = self.cursor;
        self.query.drain(start..end);
        true
    }

    pub(crate) fn kill_to_end(&mut self) -> bool {
        let pos = self.clamped_cursor();
        if pos >= self.query.len() {
            return false;
        }
        self.query.truncate(pos);
        true
    }

    pub(crate) fn clear_query(&mut self) {
        self.query.clear();
        self.cursor = 0;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveModal {
    None,
    StatusPicker { selected: usize },
    RatingPicker { selected: usize },
    SortPicker { selected: usize },
    NotesEditor,
    SearchAdd,
    MediaDetail { scroll: u16 },
    Help,
    NotificationSettings,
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
    pub const fn next(self, include_client_id: bool) -> Self {
        match self {
            Self::ClientId => Self::OpenUrl,
            Self::OpenUrl => Self::Token,
            Self::Token => Self::Submit,
            Self::Submit => {
                if include_client_id {
                    Self::ClientId
                } else {
                    Self::OpenUrl
                }
            },
        }
    }

    #[must_use]
    pub const fn prev(self, include_client_id: bool) -> Self {
        match self {
            Self::ClientId => Self::Submit,
            Self::OpenUrl => {
                if include_client_id {
                    Self::ClientId
                } else {
                    Self::Submit
                }
            },
            Self::Token => Self::OpenUrl,
            Self::Submit => Self::Token,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthScreenState {
    pub client_id: String,
    pub show_custom_client_id: bool,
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
        media_type: MediaType,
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
        media_type: MediaType,
        previous_status: LibraryStatus,
        previous_index: usize,
        item: Box<AnimeItem>,
        seq: u64,
    },
    Add {
        media_type: MediaType,
        inserted_locally: bool,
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
            | Self::Delete { seq, .. }
            | Self::Add { seq, .. } => *seq,
        }
    }

    #[must_use]
    pub const fn media_type(&self, fallback: MediaType) -> MediaType {
        match self {
            Self::Status { media_type, .. }
            | Self::Delete { media_type, .. }
            | Self::Add { media_type, .. } => *media_type,
            Self::Progress { .. } | Self::Score { .. } | Self::Notes { .. } => fallback,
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
    FetchBrowse {
        media_type: MediaType,
        season: AnimeSeason,
        year: i32,
        request_seq: u64,
        force: bool,
    },
    FetchBrowsePage {
        media_type: MediaType,
        section: BrowseSection,
        season: AnimeSeason,
        year: i32,
        page: u32,
        request_seq: u64,
    },
    SearchMedia {
        query: String,
        media_type: MediaType,
        request_seq: u64,
    },
    AddEntry {
        media_id: MediaId,
        status: LibraryStatus,
        rollback: PendingRollback,
    },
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
    ReloadConfig,
    SendTestNotification,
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
    BrowseLoaded {
        epoch: u64,
        request_seq: u64,
        media_type: MediaType,
        season: AnimeSeason,
        year: i32,
        fetch: BrowseFetch,
        rate_limit: RateLimitInfo,
    },
    BrowsePageLoaded {
        epoch: u64,
        request_seq: u64,
        media_type: MediaType,
        section: BrowseSection,
        season: AnimeSeason,
        year: i32,
        page: BrowsePage,
        rate_limit: RateLimitInfo,
    },
    SeasonalsLoadFailed {
        epoch: u64,
        request_seq: u64,
        error: String,
        is_auth_error: bool,
        rate_limit: RateLimitInfo,
    },
    MediaSearchLoaded {
        epoch: u64,
        request_seq: u64,
        query: String,
        media_type: MediaType,
        results: Vec<CatalogMedia>,
        rate_limit: RateLimitInfo,
    },
    MediaSearchFailed {
        epoch: u64,
        request_seq: u64,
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
    ConfigReloaded {
        config: AppConfig,
        warnings: Vec<String>,
    },
    CoverLoaded(CoverLoaded),
    Tick,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LayoutRegions {
    pub media_toggle: Rect,
    pub seasonals_toggle: Rect,
    pub season_prev_btn: Rect,
    pub season_next_btn: Rect,
    pub browse_page_prev_btn: Rect,
    pub browse_page_next_btn: Rect,
    pub search_add_media_toggle: Rect,
    pub search_add_rows: [Option<(Rect, usize)>; 12],
    pub filter_bar: Rect,
    pub details_pane: Rect,
    pub details_info_area: Rect,
    pub table_pane: Rect,
    pub table_rows_area: Rect,
    pub sidebar_pane: Rect,
    pub sidebar_lists: Rect,
    pub sidebar_logout: Rect,
    pub compact_tabs: [Option<(Rect, SidebarItem)>; 7],
    pub browse_tabs: [Option<(Rect, BrowseSection)>; 5],
    pub grid_cards: [Option<(Rect, usize)>; 32],
    pub footer_area: Rect,
    pub modal_popup: Rect,
    pub modal_list_area: Rect,
    pub help_theme_row: Rect,
    pub help_rating_row: Rect,
    pub help_accent_row: Rect,
    pub help_tint_row: Rect,
    pub help_transparent_row: Rect,
    pub help_notifications_row: Rect,
    pub help_reload_row: Rect,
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
    pub page: AppPage,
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
    pub seasonals: SeasonalsState,
    pub search_add: SearchAddState,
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
    pub pending_reencodes: Vec<(MediaId, Rect)>,
    pub visible_cover_ids: Vec<MediaId>,
    pub cover_cache: CoverCache,
    pub layout: LayoutRegions,
    pub visible_title_highlights: Vec<Vec<u32>>,
    app_config: AppConfig,
    auth_session: AuthSession,
    inactive_library: Option<LibraryCollection>,
    media_loaded: [bool; 2],
    visible_rows: Vec<(LibraryStatus, usize)>,
    search_engine: FuzzySearchEngine,
    pending_reencode_accents: HashMap<MediaId, [u8; 3]>,
    session_epoch: u64,
    next_mutation_seq: u64,
    active_mutations: HashMap<MediaId, u64>,
    progress_rollback_base: HashMap<MediaId, u32>,
    clear_rating_input_on_edit: bool,
    next_airing_refresh_at: Option<u64>,
    recently_added_unloaded: HashMap<MediaId, (MediaType, LibraryStatus)>,
    status_index: [HashMap<MediaId, LibraryStatus>; 2],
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
                client_id: auth.resolve_client_id(),
                show_custom_client_id: false,
                token: auth.access_token.clone().unwrap_or_default(),
                focused: AuthField::OpenUrl,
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
        let default_media = app_config.library.default_media;
        let default_status = app_config.library.default_status;
        let (current_season, current_year) = AnimeSeason::current_from_unix(current_unix_secs());
        let seasonals = SeasonalsState::from_config(current_season, current_year, &app_config);
        let search_add = SearchAddState::new(default_media);

        Self {
            screen,
            page: AppPage::Library,
            palette,
            media_type: default_media,
            username,
            library: LibraryCollection::default(),
            active_status: default_status,
            focus: FocusPane::Table,
            sidebar_index: default_status.index(),
            table_selected: 0,
            table_offset: 0,
            filter_query: String::new(),
            filter_active: false,
            filter_scope: FilterScope::CurrentList,
            sort_field,
            sort_direction,
            description_scroll: 0,
            modal: ActiveModal::None,
            seasonals,
            search_add,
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
            pending_reencodes: Vec::new(),
            visible_cover_ids: Vec::new(),
            cover_cache: CoverCache::default(),
            layout: LayoutRegions::default(),
            visible_title_highlights: Vec::new(),
            app_config,
            auth_session: auth,
            inactive_library: None,
            media_loaded: [false, false],
            visible_rows: Vec::new(),
            search_engine: FuzzySearchEngine::new(),
            pending_reencode_accents: HashMap::new(),
            session_epoch: 0,
            next_mutation_seq: 0,
            active_mutations: HashMap::new(),
            progress_rollback_base: HashMap::new(),
            clear_rating_input_on_edit: false,
            next_airing_refresh_at: None,
            recently_added_unloaded: HashMap::new(),
            status_index: [HashMap::new(), HashMap::new()],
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
    pub fn desired_terminal_tint_rgb(&self) -> Option<[u8; 3]> {
        if self.palette.background != ratatui::style::Color::Reset {
            return None;
        }
        let mode = self.app_config.terminal_tint;
        if mode == TerminalTintMode::Off {
            return None;
        }
        let cover_rgb = match self.screen {
            Screen::Auth(_) => None,
            Screen::Library => {
                let selected_id = match self.page {
                    AppPage::Library => self.selected_item().map(|item| item.id),
                    AppPage::Seasonals => self.selected_seasonal_item().map(|item| item.id),
                };
                selected_id.and_then(|id| self.cover_cache.get_accent(id))
            },
        };
        crate::color::terminal_tint_rgb(mode, self.theme_name(), self.palette, cover_rgb)
    }

    pub(crate) fn is_pane_visible(&self, pane: FocusPane) -> bool {
        match pane {
            FocusPane::Table => true,
            FocusPane::Sidebar => self.app_config.layout.sidebar != SidebarPlacement::Hidden,
            FocusPane::Details => {
                self.app_config.layout.details_position != DetailsPlacement::Hidden
            },
        }
    }

    pub fn apply_startup_config_warnings(&mut self, warnings: &[String]) {
        if warnings.is_empty() || matches!(self.screen, Screen::Auth(_)) {
            return;
        }
        let msg = if warnings.len() == 1 {
            format!("config.toml: {}", warnings[0])
        } else {
            format!("config.toml ({} warnings): {}", warnings.len(), warnings[0])
        };
        self.set_toast(msg, ToastLevel::Warning);
    }

    #[must_use]
    pub fn visible_rows(&self) -> &[(LibraryStatus, usize)] {
        &self.visible_rows
    }

    #[must_use]
    pub fn overview(&self, now_unix: u64) -> ([usize; 6], LibraryOverview) {
        self.library.compute_overview(now_unix)
    }

    /// Monotonic epoch used to fence stale async responses across logout/re-auth.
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

    #[must_use]
    pub fn selected_seasonal_item(&self) -> Option<&CatalogMedia> {
        self.seasonals.selected_media()
    }

    #[must_use]
    pub fn library_for(&self, media_type: MediaType) -> Option<&LibraryCollection> {
        if media_type == self.media_type {
            Some(&self.library)
        } else if self.media_loaded[media_type.index()] {
            self.inactive_library.as_ref()
        } else {
            None
        }
    }

    fn library_for_mut(&mut self, media_type: MediaType) -> Option<&mut LibraryCollection> {
        if media_type == self.media_type {
            Some(&mut self.library)
        } else if self.media_loaded[media_type.index()] {
            self.inactive_library.as_mut()
        } else {
            None
        }
    }

    #[must_use]
    pub fn library_status_for(
        &self,
        media_type: MediaType,
        media_id: MediaId,
    ) -> Option<LibraryStatus> {
        if let Some(&status) = self.status_index[media_type.index()].get(&media_id) {
            return Some(status);
        }
        self.recently_added_unloaded
            .get(&media_id)
            .filter(|&&(mt, _)| mt == media_type)
            .map(|&(_, status)| status)
    }

    fn sync_status_index(&mut self, media_type: MediaType) {
        let idx = media_type.index();
        let total = self
            .library_for(media_type)
            .map_or(0, LibraryCollection::total_count);
        let map = &mut self.status_index[idx];
        map.clear();
        if total > map.capacity() {
            map.reserve(total - map.capacity());
        }
        let lib_opt = if media_type == self.media_type {
            Some(&self.library)
        } else if self.media_loaded[idx] {
            self.inactive_library.as_ref()
        } else {
            None
        };
        if let Some(lib) = lib_opt {
            for status in LibraryStatus::ALL {
                for item in lib.items_for(status) {
                    map.insert(item.id, status);
                }
            }
        }
    }

    #[must_use]
    pub fn selected_detail_media(&self) -> Option<&CatalogMedia> {
        if self.search_add.detail_open {
            self.search_add.selected_media()
        } else {
            self.selected_seasonal_item()
        }
    }

    #[must_use]
    pub fn status_picker_current_status(&self) -> Option<LibraryStatus> {
        if self.search_add.detail_open {
            return self
                .search_add
                .selected_media()
                .and_then(|media| self.library_status_for(media.media_type, media.id));
        }
        match self.page {
            AppPage::Library => self.selected_item().map(|item| item.entry.status),
            AppPage::Seasonals => self
                .selected_seasonal_item()
                .and_then(|media| self.library_status_for(media.media_type, media.id)),
        }
    }

    fn selected_site_url(&mut self) -> Option<String> {
        let url_opt = if self.search_add.detail_open {
            self.search_add.selected_media()?.site_url.clone()
        } else {
            match self.page {
                AppPage::Library => self.selected_item()?.site_url.clone(),
                AppPage::Seasonals => self.selected_seasonal_item()?.site_url.clone(),
            }
        };
        if let Some(url) = url_opt.filter(|u| !u.trim().is_empty()) {
            return Some(url);
        }
        self.set_toast(
            "AniList link is unavailable for this entry.".to_owned(),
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
            ActiveModal::StatusPicker { .. } => {
                if self.status_picker_current_status().is_some() {
                    LibraryStatus::ALL.len() + 1
                } else {
                    LibraryStatus::ALL.len()
                }
            },
            ActiveModal::RatingPicker { .. } => match self.effective_score_format() {
                ScoreFormat::Point3 => Point3Score::ALL.len() + 1,
                ScoreFormat::Point5 => 6,
                _ => 0,
            },
            ActiveModal::SortPicker { .. } => SortField::ALL.len(),
            ActiveModal::SearchAdd => self.search_add.results.len(),
            ActiveModal::NotesEditor
            | ActiveModal::MediaDetail { .. }
            | ActiveModal::Help
            | ActiveModal::NotificationSettings
            | ActiveModal::None => 0,
        }
    }

    pub fn rebuild_visible_rows(&mut self) {
        self.sync_status_index(self.media_type);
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
                },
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
                                },
                                _ => status_a
                                    .index()
                                    .cmp(&status_b.index())
                                    .then_with(|| idx_a.cmp(&idx_b)),
                            }
                        });
                },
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
                        },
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
                self.auth_session.client_id = (client_id != DEFAULT_CLIENT_ID).then_some(client_id);
                self.auth_session.access_token = Some(token);
                self.auth_session.username = Some(username.clone());
                self.username = Some(username.clone());
                self.library = LibraryCollection::default();
                self.visible_rows.clear();
                self.visible_title_highlights.clear();
                self.cover_cache.clear();
                self.pending_reencodes.clear();
                self.pending_reencode_accents.clear();
                self.active_mutations.clear();
                self.progress_rollback_base.clear();
                self.next_airing_refresh_at = None;
                self.screen = Screen::Library;
                self.page = AppPage::Library;
                self.focus = FocusPane::Table;
                self.active_status = self.app_config.library.default_status;
                self.sidebar_index = self.active_status.index();
                self.table_selected = 0;
                self.table_offset = 0;
                self.filter_query.clear();
                self.filter_active = false;
                self.filter_scope = FilterScope::CurrentList;
                self.description_scroll = 0;
                self.media_type = self.app_config.library.default_media;
                self.inactive_library = None;
                self.media_loaded = [false, false];
                self.recently_added_unloaded.clear();
                self.status_index = [HashMap::new(), HashMap::new()];
                self.modal = ActiveModal::None;
                self.notes_input.clear();
                let (cur_season, cur_year) = AnimeSeason::current_from_unix(current_unix_secs());
                self.seasonals
                    .reset_for_session(cur_season, cur_year, &self.app_config);
                self.search_add.reset_for_session(self.media_type);
                self.api_score_format = None;
                self.syncing = true;
                self.set_toast(format!("Signed in as {username}"), ToastLevel::Success);

                vec![
                    AppCommand::SaveAuthSession(self.auth_session.clone()),
                    AppCommand::FetchLibrary(self.media_type),
                ]
            },
            AppEvent::AuthFailed { error, rate_limit } => {
                self.rate_limit = rate_limit;
                if let Screen::Auth(auth) = &mut self.screen {
                    auth.submitting = false;
                    auth.focused = AuthField::Token;
                    auth.error = Some(error);
                }
                Vec::new()
            },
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
                    self.sync_status_index(media_type);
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
                self.recompute_next_airing_refresh(current_unix_secs());
                self.rebuild_visible_rows();
                self.ensure_covers_commands()
            },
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
                self.recently_added_unloaded
                    .retain(|_, &mut (mt, _)| mt != media_type);
                if library.score_format.is_some() {
                    self.api_score_format = library.score_format;
                }
                library.rebuild_search_indexes();

                if media_type != self.media_type {
                    self.inactive_library = Some(library);
                    self.sync_status_index(media_type);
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
            },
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
            },
            AppEvent::BrowseLoaded {
                epoch,
                request_seq,
                media_type,
                season,
                year,
                fetch,
                rate_limit,
            } => {
                if epoch != self.session_epoch {
                    return Vec::new();
                }
                self.rate_limit = rate_limit;
                self.seasonals
                    .store_bundle_pages(media_type, season, year, &fetch);
                if media_type == MediaType::Anime {
                    self.seasonals.anime_bundle_season = Some((season, year));
                    self.seasonals.anime_bundle = Some(fetch.bundle);
                } else {
                    self.seasonals.manga_bundle = Some(fetch.bundle);
                }
                if request_seq != self.seasonals.request_seq
                    || self.seasonals.media_type != media_type
                {
                    return Vec::new();
                }
                self.seasonals.loading = false;
                self.seasonals.error = None;
                self.seasonals.reset_page();
                self.seasonals.selected = 0;
                self.seasonals.offset = 0;
                self.seasonals.description_scroll = 0;
                self.rebuild_seasonal_visible_rows();
                if self.page == AppPage::Seasonals {
                    self.ensure_seasonal_covers_commands()
                } else {
                    Vec::new()
                }
            },
            AppEvent::BrowsePageLoaded {
                epoch,
                request_seq,
                media_type,
                section,
                season,
                year,
                page,
                rate_limit,
            } => {
                if epoch != self.session_epoch {
                    return Vec::new();
                }
                self.rate_limit = rate_limit;
                let key =
                    BrowsePageKey::new(media_type, section, season, year, page.info.current_page);
                self.seasonals.page_cache.insert(key, page.clone());
                if request_seq != self.seasonals.request_seq {
                    return Vec::new();
                }
                let active_key = self
                    .seasonals
                    .page_key(self.seasonals.page_loading.unwrap_or(self.seasonals.page));
                if media_type != self.seasonals.media_type
                    || section != self.seasonals.section
                    || key != active_key
                {
                    return Vec::new();
                }
                self.seasonals.loading = false;
                self.seasonals.error = None;
                self.seasonals.page_loading = None;
                self.seasonals.page = page.info.current_page;
                self.seasonals.page_info = page.info;
                self.seasonals.selected = 0;
                self.seasonals.offset = 0;
                self.seasonals.description_scroll = 0;
                self.rebuild_seasonal_visible_rows();
                if self.page == AppPage::Seasonals {
                    self.ensure_seasonal_covers_commands()
                } else {
                    Vec::new()
                }
            },
            AppEvent::SeasonalsLoadFailed {
                epoch,
                request_seq,
                error,
                is_auth_error,
                rate_limit,
            } => {
                if epoch != self.session_epoch {
                    return Vec::new();
                }
                self.rate_limit = rate_limit;
                if is_auth_error {
                    return self.redirect_to_auth(
                        "AniList rejected your token (401). Please re-authenticate.".to_owned(),
                    );
                }
                if request_seq != self.seasonals.request_seq {
                    return Vec::new();
                }
                self.seasonals.loading = false;
                self.seasonals.page_loading = None;
                self.seasonals.error = Some(error.clone());
                self.set_toast(error, ToastLevel::Error);
                Vec::new()
            },
            AppEvent::MediaSearchLoaded {
                epoch,
                request_seq,
                query,
                media_type,
                results,
                rate_limit,
            } => {
                if epoch != self.session_epoch {
                    return Vec::new();
                }
                self.rate_limit = rate_limit;
                let cache_key = (media_type, query.trim().to_ascii_lowercase());
                if !cache_key.1.is_empty() {
                    self.search_add.cache.put(cache_key, results.clone());
                }
                if request_seq != self.search_add.request_seq {
                    return Vec::new();
                }
                self.search_add.loading = false;
                self.search_add.error = None;
                self.search_add.last_searched_query = query;
                self.search_add.last_searched_type = media_type;
                self.search_add.results = results;
                self.search_add.selected = 0;
                self.search_add.offset = 0;
                self.ensure_search_add_covers_commands()
            },
            AppEvent::MediaSearchFailed {
                epoch,
                request_seq,
                error,
                is_auth_error,
                rate_limit,
            } => {
                if epoch != self.session_epoch {
                    return Vec::new();
                }
                self.rate_limit = rate_limit;
                if is_auth_error {
                    return self.redirect_to_auth(
                        "AniList rejected your token (401). Please re-authenticate.".to_owned(),
                    );
                }
                if request_seq != self.search_add.request_seq {
                    return Vec::new();
                }
                self.search_add.loading = false;
                self.search_add.error = Some(error);
                Vec::new()
            },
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
                let target_media_type = rollback.media_type(self.media_type);
                let latest_seq = self.active_mutations.get(&media_id).copied();
                if latest_seq != Some(rollback.seq()) {
                    // A newer optimistic edit is pending/in-flight; keep newer local values,
                    // though we can record the newly assigned EntryId if it was missing.
                    if let Some(entry_id) = entry.id
                        && let Some(item) = self
                            .library_for_mut(target_media_type)
                            .and_then(|lib| lib.get_mut(media_id))
                        && item.entry.id.is_none()
                    {
                        item.entry.id = Some(entry_id);
                    }
                    return Vec::new();
                }

                self.active_mutations.remove(&media_id);
                self.progress_rollback_base.remove(&media_id);

                if matches!(
                    rollback,
                    PendingRollback::Add {
                        inserted_locally: false,
                        ..
                    }
                ) && !self.media_loaded[target_media_type.index()]
                    && target_media_type != self.media_type
                {
                    self.recently_added_unloaded
                        .insert(media_id, (target_media_type, entry.status));
                    return Vec::new();
                }

                let prev_selected_id = self.selected_item().map(|item| item.id);
                if let Some(lib) = self.library_for_mut(target_media_type)
                    && let Some((current_status, idx)) = lib.find_by_media_id(media_id)
                {
                    if let Some(item) = lib.items_for_mut(current_status).get_mut(idx) {
                        item.entry = entry;
                    }
                    if current_status != entry.status {
                        lib.move_item(media_id, current_status, entry.status);
                    }
                    self.status_index[target_media_type.index()].insert(media_id, entry.status);
                }

                let mut cmds = Vec::new();
                if target_media_type == self.media_type {
                    self.recompute_next_airing_refresh(current_unix_secs());
                    self.rebuild_visible_rows();
                    if let Some(prev_id) = prev_selected_id {
                        self.select_media_id_if_visible(prev_id);
                    }
                    if self.selected_item().map(|item| item.id) != prev_selected_id {
                        self.description_scroll = 0;
                        cmds.extend(self.ensure_covers_commands());
                    }
                }

                if target_media_type == self.media_type
                    || self.media_loaded[target_media_type.index()]
                {
                    cmds.insert(
                        0,
                        AppCommand::SaveSnapshot {
                            media_type: target_media_type,
                            prune_covers: false,
                        },
                    );
                }
                cmds
            },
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
            },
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
                let target_media_type = rollback.media_type(self.media_type);
                if self.active_mutations.get(&media_id).copied() == Some(rollback.seq()) {
                    self.active_mutations.remove(&media_id);
                    self.progress_rollback_base.remove(&media_id);
                    self.recently_added_unloaded.remove(&media_id);
                    if target_media_type == self.media_type {
                        self.recompute_next_airing_refresh(current_unix_secs());
                    }
                    self.set_toast("Removed from library.".to_owned(), ToastLevel::Success);
                    if target_media_type == self.media_type
                        || self.media_loaded[target_media_type.index()]
                    {
                        return vec![AppCommand::SaveSnapshot {
                            media_type: target_media_type,
                            prune_covers: false,
                        }];
                    }
                }
                Vec::new()
            },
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
            },
            AppEvent::Notice { message, level } => {
                if let Screen::Auth(auth) = &mut self.screen {
                    auth.error = Some(message);
                } else {
                    self.set_toast(message, level);
                }
                Vec::new()
            },
            AppEvent::ConfigReloaded { config, warnings } => {
                let prev_sort = (self.sort_field, self.sort_direction);
                self.app_config = config;
                self.palette = ThemePalette::from_config(&self.app_config);
                self.score_format_pref = self.app_config.score_format;
                self.sort_field = self.app_config.sort_by;
                self.sort_direction = self.app_config.sort_order;
                if !self.is_pane_visible(self.focus) {
                    self.focus = FocusPane::Table;
                }
                if self.app_config.layout.sidebar == SidebarPlacement::Hidden
                    && self.seasonals.focus == FocusPane::Sidebar
                {
                    self.seasonals.focus = FocusPane::Table;
                }

                let mut cmds = Vec::new();
                if (self.sort_field, self.sort_direction) != prev_sort {
                    let prev_selected_id = self.selected_item().map(|item| item.id);
                    self.rebuild_visible_rows();
                    if let Some(prev_id) = prev_selected_id {
                        self.select_media_id_if_visible(prev_id);
                    }
                    cmds.extend(self.ensure_covers_commands());
                }

                if warnings.is_empty() {
                    self.set_toast("Reloaded config.toml".to_owned(), ToastLevel::Success);
                } else {
                    let msg = if warnings.len() == 1 {
                        format!("Reloaded with warning: {}", warnings[0])
                    } else {
                        format!("Reloaded ({} warnings): {}", warnings.len(), warnings[0])
                    };
                    self.set_toast(msg, ToastLevel::Warning);
                }
                cmds
            },
            AppEvent::CoverLoaded(loaded) => {
                if let Ok(proto) = loaded.result {
                    let accent = loaded
                        .accent
                        .or_else(|| self.pending_reencode_accents.remove(&loaded.media_id));
                    self.cover_cache
                        .insert_with_accent(loaded.media_id, proto, accent);
                } else {
                    self.pending_reencode_accents.remove(&loaded.media_id);
                    self.cover_cache.mark_failed(loaded.media_id);
                }
                Vec::new()
            },
            AppEvent::Tick => {
                if self.syncing || self.seasonals.loading || self.search_add.loading {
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
                if self.modal == ActiveModal::SearchAdd
                    && let Some(deadline) = self.search_add.debounce_deadline
                    && Instant::now() >= deadline
                {
                    self.search_add.debounce_deadline = None;
                    if self.search_add.query.trim().len() >= 2 && self.search_add.needs_search() {
                        return self.trigger_search_add();
                    }
                }
                Vec::new()
            },
        }
    }

    fn apply_rollback(&mut self, media_id: MediaId, rollback: PendingRollback) {
        match rollback {
            PendingRollback::Progress {
                previous_progress, ..
            } => {
                if let Some(item) = self.library.get_mut(media_id) {
                    item.entry.progress = previous_progress;
                }
            },
            PendingRollback::Status {
                media_type,
                previous_status,
                previous_index,
                previous_entry,
                ..
            } => {
                if let Some(lib) = self.library_for_mut(media_type)
                    && let Some((_, _, mut item)) = lib.remove_item(media_id)
                {
                    item.entry = previous_entry;
                    lib.restore_item(previous_status, previous_index, item);
                }
                self.status_index[media_type.index()].insert(media_id, previous_status);
            },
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
            },
            PendingRollback::Notes { previous_notes, .. } => {
                if let Some(item) = self.library.get_mut(media_id) {
                    item.notes = previous_notes;
                } else if let Some(inactive) = self.inactive_library.as_mut()
                    && let Some(item) = inactive.get_mut(media_id)
                {
                    item.notes = previous_notes;
                }
            },
            PendingRollback::Delete {
                media_type,
                previous_status,
                previous_index,
                item,
                ..
            } => {
                if let Some(lib) = self.library_for_mut(media_type) {
                    lib.restore_item(previous_status, previous_index, *item);
                }
                self.status_index[media_type.index()].insert(media_id, previous_status);
            },
            PendingRollback::Add {
                media_type,
                inserted_locally,
                ..
            } => {
                self.recently_added_unloaded.remove(&media_id);
                self.status_index[media_type.index()].remove(&media_id);
                if inserted_locally && let Some(lib) = self.library_for_mut(media_type) {
                    lib.remove_item(media_id);
                }
            },
        }
    }

    fn ensure_covers_commands(&self) -> Vec<AppCommand> {
        Self::prefetch_cover_window(
            self.visible_rows.len(),
            self.table_selected,
            |visible_idx| {
                let &(status, idx) = self.visible_rows.get(visible_idx)?;
                let item = self.library.items_for(status).get(idx)?;
                let url = item.cover_url.as_ref().filter(|u| !u.trim().is_empty())?;
                Some((item.id, url.clone()))
            },
        )
    }

    pub(super) fn ensure_search_add_covers_commands(&self) -> Vec<AppCommand> {
        let total = self.search_add.results.len();
        if total == 0 {
            return Vec::new();
        }
        let start = self.search_add.offset.min(total.saturating_sub(1));
        let end = (start + 10).min(total);
        let mut targets = Vec::with_capacity(end.saturating_sub(start));
        for item in &self.search_add.results[start..end] {
            if let Some(url) = item.cover_url.as_ref().filter(|u| !u.trim().is_empty()) {
                targets.push((item.id, url.clone()));
            }
        }
        if targets.is_empty() {
            Vec::new()
        } else {
            vec![AppCommand::EnsureCovers(targets)]
        }
    }

    pub(super) fn ensure_seasonal_covers_commands(&self) -> Vec<AppCommand> {
        let items = self.seasonals.current_items();
        let total = self.seasonals.visible_indices.len();
        match self.seasonals.view_mode {
            BrowseViewMode::Carousel => {
                if total == 0 {
                    return Vec::new();
                }
                let cols = self.seasonals.grid_cols.max(1);
                let start = self.seasonals.offset.min(total.saturating_sub(1));
                let end = (start + cols * 2).min(total).min(start + 32);
                self.collect_seasonal_cover_range(items, start, end)
            },
            BrowseViewMode::Grid => {
                if total == 0 {
                    return Vec::new();
                }
                let cols = self.seasonals.grid_cols.max(1);
                let rows = self.seasonals.grid_visible_rows.max(1);
                let row_offset = self.seasonals.offset;
                let start = (row_offset * cols).min(total.saturating_sub(1));
                let end = ((row_offset + rows + 1) * cols).min(total).min(start + 32);
                self.collect_seasonal_cover_range(items, start, end)
            },
            BrowseViewMode::List => {
                Self::prefetch_cover_window(total, self.seasonals.selected, |visible_idx| {
                    let &idx = self.seasonals.visible_indices.get(visible_idx)?;
                    let item = items.get(idx)?;
                    let url = item.cover_url.as_ref().filter(|u| !u.trim().is_empty())?;
                    Some((item.id, url.clone()))
                })
            },
        }
    }

    fn collect_seasonal_cover_range(
        &self,
        items: &[CatalogMedia],
        start: usize,
        end: usize,
    ) -> Vec<AppCommand> {
        let mut targets = Vec::with_capacity(end.saturating_sub(start));
        for visible_idx in start..end {
            let Some(&idx) = self.seasonals.visible_indices.get(visible_idx) else {
                continue;
            };
            let Some(item) = items.get(idx) else {
                continue;
            };
            let Some(url) = item.cover_url.as_ref().filter(|u| !u.trim().is_empty()) else {
                continue;
            };
            targets.push((item.id, url.clone()));
        }
        if targets.is_empty() {
            Vec::new()
        } else {
            vec![AppCommand::EnsureCovers(targets)]
        }
    }

    fn prefetch_cover_window<F>(total: usize, selected: usize, lookup: F) -> Vec<AppCommand>
    where
        F: Fn(usize) -> Option<(MediaId, String)>,
    {
        if total == 0 {
            return Vec::new();
        }

        let center = selected.min(total.saturating_sub(1));
        let start = center.saturating_sub(PREFETCH_RADIUS);
        let end = (center + PREFETCH_RADIUS).min(total.saturating_sub(1));

        let mut targets = Vec::with_capacity(end - start + 1);
        if let Some(target) = lookup(center) {
            targets.push(target);
        }
        for offset in 1..=PREFETCH_RADIUS {
            let next = center + offset;
            if next <= end
                && let Some(target) = lookup(next)
            {
                targets.push(target);
            }
            if center >= offset {
                let prev = center - offset;
                if prev >= start
                    && let Some(target) = lookup(prev)
                {
                    targets.push(target);
                }
            }
        }

        if targets.is_empty() {
            Vec::new()
        } else {
            vec![AppCommand::EnsureCovers(targets)]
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

    fn set_brief_toast(&mut self, message: String) {
        self.toast = Some(Toast {
            message,
            level: ToastLevel::Success,
            expires_at: Instant::now() + TOAST_BRIEF,
        });
    }
}
