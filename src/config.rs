//! Configuration, authentication persistence, and theme palette mapping.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static TMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::Color;
use ratatui::widgets::BorderType;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use toml_edit::{Array, DocumentMut, Item, Table, value};

use crate::domain::{
    BrowseSection, BrowseViewMode, LibraryStatus, MediaType, ScoreFormat, SortDirection, SortField,
};

pub const DEFAULT_THEME: &str = "anilist";

/// Curated basic themes cycled in the `?` Help & Settings overlay.
pub const CURATED_THEMES: &[(&str, &str)] = &[
    ("anilist", "AniList"),
    ("terminal", "Terminal (Transparent)"),
    ("catppuccin-mocha", "Catppuccin Mocha"),
    ("tokyo-night", "Tokyo Night"),
    ("nord", "Nord"),
    ("gruvbox", "Gruvbox"),
    ("dracula", "Dracula"),
];

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("could not determine user home or config directory")]
    MissingHomeDir,
    #[error("I/O error accessing {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse JSON in {path}: {source}")]
    Json {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("client ID is required to construct an OAuth URL")]
    MissingClientId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BorderStyleConfig {
    #[default]
    Rounded,
    Plain,
    Thick,
    Double,
    None,
}

impl BorderStyleConfig {
    #[must_use]
    pub const fn config_key(self) -> &'static str {
        match self {
            Self::Rounded => "rounded",
            Self::Plain => "plain",
            Self::Thick => "thick",
            Self::Double => "double",
            Self::None => "none",
        }
    }

    #[must_use]
    pub fn from_config_key(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "rounded" => Some(Self::Rounded),
            "plain" | "single" => Some(Self::Plain),
            "thick" => Some(Self::Thick),
            "double" => Some(Self::Double),
            "none" | "hidden" => Some(Self::None),
            _ => None,
        }
    }

    #[must_use]
    pub const fn to_border_type(self) -> Option<BorderType> {
        match self {
            Self::Rounded => Some(BorderType::Rounded),
            Self::Plain => Some(BorderType::Plain),
            Self::Thick => Some(BorderType::Thick),
            Self::Double => Some(BorderType::Double),
            Self::None => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ColorOverrides {
    pub background: Option<Color>,
    pub surface: Option<Color>,
    pub text: Option<Color>,
    pub muted: Option<Color>,
    pub accent: Option<Color>,
    pub secondary: Option<Color>,
    pub success: Option<Color>,
    pub warning: Option<Color>,
    pub error: Option<Color>,
    pub border: Option<Color>,
}

impl ColorOverrides {
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.background.is_none()
            && self.surface.is_none()
            && self.text.is_none()
            && self.muted.is_none()
            && self.accent.is_none()
            && self.secondary.is_none()
            && self.success.is_none()
            && self.warning.is_none()
            && self.error.is_none()
            && self.border.is_none()
    }

    pub fn apply_to(&self, palette: &mut ThemePalette) {
        if let Some(c) = self.background {
            palette.background = c;
        }
        if let Some(c) = self.surface {
            palette.surface = c;
        }
        if let Some(c) = self.text {
            palette.text = c;
        }
        if let Some(c) = self.muted {
            palette.muted = c;
        }
        if let Some(c) = self.accent {
            palette.accent = c;
        }
        if let Some(c) = self.secondary {
            palette.secondary = c;
        }
        if let Some(c) = self.success {
            palette.success = c;
        }
        if let Some(c) = self.warning {
            palette.warning = c;
        }
        if let Some(c) = self.error {
            palette.error = c;
        }
        if let Some(c) = self.border {
            palette.border = c;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SidebarPlacement {
    #[default]
    Right,
    Left,
    Hidden,
}

impl SidebarPlacement {
    #[must_use]
    pub const fn config_key(self) -> &'static str {
        match self {
            Self::Right => "right",
            Self::Left => "left",
            Self::Hidden => "hidden",
        }
    }

    #[must_use]
    pub fn from_config_key(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "right" => Some(Self::Right),
            "left" => Some(Self::Left),
            "hidden" | "none" | "off" => Some(Self::Hidden),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DetailsPlacement {
    #[default]
    Top,
    Bottom,
    Hidden,
}

impl DetailsPlacement {
    #[must_use]
    pub const fn config_key(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Bottom => "bottom",
            Self::Hidden => "hidden",
        }
    }

    #[must_use]
    pub fn from_config_key(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "top" => Some(Self::Top),
            "bottom" => Some(Self::Bottom),
            "hidden" | "none" | "off" => Some(Self::Hidden),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayoutConfig {
    pub sidebar: SidebarPlacement,
    pub sidebar_width: u16,
    pub details_position: DetailsPlacement,
    pub details_ratio: u16,
    pub compact_width: u16,
    pub border_style: BorderStyleConfig,
}

impl Default for LayoutConfig {
    fn default() -> Self {
        Self {
            sidebar: SidebarPlacement::Right,
            sidebar_width: 27,
            details_position: DetailsPlacement::Top,
            details_ratio: 44,
            compact_width: 76,
            border_style: BorderStyleConfig::Rounded,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LibraryColumn {
    Title,
    List,
    Progress,
    Score,
    AvgScore,
    Airing,
    Notes,
}

impl LibraryColumn {
    pub const COUNT: usize = 7;

    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::Title => 0,
            Self::List => 1,
            Self::Progress => 2,
            Self::Score => 3,
            Self::AvgScore => 4,
            Self::Airing => 5,
            Self::Notes => 6,
        }
    }

    #[must_use]
    pub const fn config_key(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::List => "list",
            Self::Progress => "progress",
            Self::Score => "score",
            Self::AvgScore => "avg_score",
            Self::Airing => "airing",
            Self::Notes => "notes",
        }
    }

    #[must_use]
    pub fn from_config_key(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "title" => Some(Self::Title),
            "list" => Some(Self::List),
            "progress" | "ep" | "eps" | "chapters" => Some(Self::Progress),
            "score" | "rate" | "rating" => Some(Self::Score),
            "avg_score" | "avg-score" | "avg" => Some(Self::AvgScore),
            "airing" | "status" | "release" | "release_status" | "release-status" => {
                Some(Self::Airing)
            }
            "notes" | "note" => Some(Self::Notes),
            _ => None,
        }
    }

    #[must_use]
    pub fn default_columns() -> Vec<Self> {
        vec![
            Self::Title,
            Self::Progress,
            Self::Score,
            Self::AvgScore,
            Self::Airing,
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryConfig {
    pub default_media: MediaType,
    pub default_status: LibraryStatus,
    pub columns: Vec<LibraryColumn>,
    pub column_widths: [Option<u16>; LibraryColumn::COUNT],
}

impl Default for LibraryConfig {
    fn default() -> Self {
        Self {
            default_media: MediaType::Anime,
            default_status: LibraryStatus::Watching,
            columns: LibraryColumn::default_columns(),
            column_widths: [None; LibraryColumn::COUNT],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BrowseColumn {
    Rank,
    Title,
    Format,
    Episodes,
    AvgScore,
    Popularity,
    Year,
}

impl BrowseColumn {
    #[must_use]
    pub const fn config_key(self) -> &'static str {
        match self {
            Self::Rank => "rank",
            Self::Title => "title",
            Self::Format => "format",
            Self::Episodes => "episodes",
            Self::AvgScore => "avg_score",
            Self::Popularity => "popularity",
            Self::Year => "year",
        }
    }

    #[must_use]
    pub fn from_config_key(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "rank" | "#" => Some(Self::Rank),
            "title" => Some(Self::Title),
            "format" => Some(Self::Format),
            "episodes" | "eps" | "ep" | "chapters" | "ch" => Some(Self::Episodes),
            "avg_score" | "avg-score" | "avg" => Some(Self::AvgScore),
            "popularity" | "pop" => Some(Self::Popularity),
            "year" | "season" => Some(Self::Year),
            _ => None,
        }
    }

    #[must_use]
    pub fn default_columns() -> Vec<Self> {
        vec![
            Self::Rank,
            Self::Title,
            Self::Format,
            Self::Episodes,
            Self::AvgScore,
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowseConfig {
    pub default_view: BrowseViewMode,
    pub default_section: BrowseSection,
    pub hide_in_library: bool,
    pub columns: Vec<BrowseColumn>,
}

impl Default for BrowseConfig {
    fn default() -> Self {
        Self {
            default_view: BrowseViewMode::Carousel,
            default_section: BrowseSection::Trending,
            hide_in_library: false,
            columns: BrowseColumn::default_columns(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScoreFormatPreference {
    /// Follow the user's AniList `mediaListOptions.scoreFormat` setting, defaulting to `9.8/10`.
    #[default]
    Auto,
    Override(ScoreFormat),
}

impl ScoreFormatPreference {
    #[must_use]
    pub const fn config_value(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Override(fmt) => fmt.config_key(),
        }
    }

    #[must_use]
    pub fn from_config_value(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.eq_ignore_ascii_case("auto") {
            return Some(Self::Auto);
        }
        ScoreFormat::from_config_key(trimmed).map(Self::Override)
    }

    #[must_use]
    pub fn resolve(self, api_format: Option<ScoreFormat>) -> ScoreFormat {
        match self {
            Self::Auto => api_format.unwrap_or_default(),
            Self::Override(fmt) => fmt,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyBinding {
    pub code: KeyCode,
    pub modifiers: KeyModifiers,
}

impl KeyBinding {
    #[must_use]
    pub const fn new(code: KeyCode, modifiers: KeyModifiers) -> Self {
        Self { code, modifiers }
    }

    #[must_use]
    pub const fn char(c: char) -> Self {
        Self {
            code: KeyCode::Char(c),
            modifiers: KeyModifiers::NONE,
        }
    }

    #[must_use]
    pub const fn ctrl(c: char) -> Self {
        Self {
            code: KeyCode::Char(c),
            modifiers: KeyModifiers::CONTROL,
        }
    }

    #[must_use]
    pub const fn key(code: KeyCode) -> Self {
        Self {
            code,
            modifiers: KeyModifiers::NONE,
        }
    }

    /// Parses a key string such as `"q"`, `"R"`, `"ctrl+d"`, `"shift+tab"`, `"enter"`, `"pagedown"`.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        let mut rest = raw.trim();
        if rest.is_empty() {
            return None;
        }
        if rest == "+" {
            return Some(Self::char('+'));
        }

        let mut modifiers = KeyModifiers::NONE;
        loop {
            let lower = rest.to_ascii_lowercase();
            if let Some(after) = lower
                .strip_prefix("ctrl+")
                .or_else(|| lower.strip_prefix("control+"))
                && !after.is_empty()
            {
                modifiers |= KeyModifiers::CONTROL;
                rest = &rest[rest.len() - after.len()..];
            } else if let Some(after) = lower.strip_prefix("alt+")
                && !after.is_empty()
            {
                modifiers |= KeyModifiers::ALT;
                rest = &rest[rest.len() - after.len()..];
            } else if let Some(after) = lower.strip_prefix("shift+")
                && !after.is_empty()
            {
                modifiers |= KeyModifiers::SHIFT;
                rest = &rest[rest.len() - after.len()..];
            } else {
                break;
            }
        }

        if rest.chars().count() == 1 {
            let mut ch = rest.chars().next()?;
            if modifiers.contains(KeyModifiers::SHIFT) && ch.is_ascii_alphabetic() {
                ch = ch.to_ascii_uppercase();
                modifiers.remove(KeyModifiers::SHIFT);
            } else if modifiers.contains(KeyModifiers::CONTROL) && ch.is_ascii_uppercase() {
                ch = ch.to_ascii_lowercase();
            }
            if matches!(modifiers, m if m.contains(KeyModifiers::SHIFT)) {
                modifiers.remove(KeyModifiers::SHIFT);
            }
            return Some(Self::new(KeyCode::Char(ch), modifiers));
        }

        let code = match rest.to_ascii_lowercase().as_str() {
            "enter" | "return" => KeyCode::Enter,
            "esc" | "escape" => KeyCode::Esc,
            "tab" => {
                if modifiers.contains(KeyModifiers::SHIFT) {
                    modifiers.remove(KeyModifiers::SHIFT);
                    KeyCode::BackTab
                } else {
                    KeyCode::Tab
                }
            }
            "backtab" => {
                modifiers.remove(KeyModifiers::SHIFT);
                KeyCode::BackTab
            }
            "space" => KeyCode::Char(' '),
            "backspace" => KeyCode::Backspace,
            "up" => KeyCode::Up,
            "down" => KeyCode::Down,
            "left" => KeyCode::Left,
            "right" => KeyCode::Right,
            "home" => KeyCode::Home,
            "end" => KeyCode::End,
            "pageup" | "pgup" => KeyCode::PageUp,
            "pagedown" | "pgdn" => KeyCode::PageDown,
            "delete" | "del" => KeyCode::Delete,
            _ => return None,
        };
        Some(Self::new(code, modifiers))
    }

    #[must_use]
    pub fn matches(self, event: KeyEvent) -> bool {
        let normalize = |code: KeyCode, mods: KeyModifiers| -> KeyModifiers {
            let mut out = mods & (KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SHIFT);
            if matches!(code, KeyCode::Char(_) | KeyCode::BackTab) {
                out.remove(KeyModifiers::SHIFT);
            }
            out
        };
        self.code == event.code
            && normalize(self.code, self.modifiers) == normalize(event.code, event.modifiers)
    }

    #[must_use]
    pub fn format_key(self) -> String {
        let mut prefix = String::new();
        if self.modifiers.contains(KeyModifiers::CONTROL) {
            prefix.push_str("ctrl+");
        }
        if self.modifiers.contains(KeyModifiers::ALT) {
            prefix.push_str("alt+");
        }
        if self.modifiers.contains(KeyModifiers::SHIFT)
            && !matches!(self.code, KeyCode::Char(_) | KeyCode::BackTab)
        {
            prefix.push_str("shift+");
        }
        match self.code {
            KeyCode::Char(' ') => format!("{prefix}space"),
            KeyCode::Char(c) => format!("{prefix}{c}"),
            KeyCode::Enter => format!("{prefix}enter"),
            KeyCode::Esc => format!("{prefix}esc"),
            KeyCode::Tab => format!("{prefix}tab"),
            KeyCode::BackTab => format!("{prefix}backtab"),
            KeyCode::Backspace => format!("{prefix}backspace"),
            KeyCode::Up => format!("{prefix}up"),
            KeyCode::Down => format!("{prefix}down"),
            KeyCode::Left => format!("{prefix}left"),
            KeyCode::Right => format!("{prefix}right"),
            KeyCode::Home => format!("{prefix}home"),
            KeyCode::End => format!("{prefix}end"),
            KeyCode::PageUp => format!("{prefix}pageup"),
            KeyCode::PageDown => format!("{prefix}pagedown"),
            KeyCode::Delete => format!("{prefix}delete"),
            _ => prefix,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeymapConfig {
    pub quit: Vec<KeyBinding>,
    pub help: Vec<KeyBinding>,
    pub move_down: Vec<KeyBinding>,
    pub move_up: Vec<KeyBinding>,
    pub top: Vec<KeyBinding>,
    pub bottom: Vec<KeyBinding>,
    pub half_page_down: Vec<KeyBinding>,
    pub half_page_up: Vec<KeyBinding>,
    pub focus_next: Vec<KeyBinding>,
    pub focus_prev: Vec<KeyBinding>,
    pub scroll_details_down: Vec<KeyBinding>,
    pub scroll_details_up: Vec<KeyBinding>,
    pub toggle_media: Vec<KeyBinding>,
    pub toggle_browse: Vec<KeyBinding>,
    pub search: Vec<KeyBinding>,
    pub open_url: Vec<KeyBinding>,
    pub copy_url: Vec<KeyBinding>,
    pub refresh: Vec<KeyBinding>,
    pub sort: Vec<KeyBinding>,
    pub sort_reverse: Vec<KeyBinding>,
    pub toggle_all_lists: Vec<KeyBinding>,
    pub search_add: Vec<KeyBinding>,
    pub progress_inc: Vec<KeyBinding>,
    pub progress_dec: Vec<KeyBinding>,
    pub status_picker: Vec<KeyBinding>,
    pub rate: Vec<KeyBinding>,
    pub rate_step_up: Vec<KeyBinding>,
    pub rate_step_down: Vec<KeyBinding>,
    pub rate_page_up: Vec<KeyBinding>,
    pub rate_page_down: Vec<KeyBinding>,
    pub notes: Vec<KeyBinding>,
    pub browse_view: Vec<KeyBinding>,
    pub browse_sort: Vec<KeyBinding>,
    pub browse_discover: Vec<KeyBinding>,
    pub browse_refresh: Vec<KeyBinding>,
    pub browse_quick_add: Vec<KeyBinding>,
    pub browse_status_picker: Vec<KeyBinding>,
    pub browse_detail: Vec<KeyBinding>,
    pub browse_season_prev: Vec<KeyBinding>,
    pub browse_season_next: Vec<KeyBinding>,
    pub browse_season_current: Vec<KeyBinding>,
}

impl Default for KeymapConfig {
    fn default() -> Self {
        Self {
            quit: vec![KeyBinding::char('q')],
            help: vec![KeyBinding::char('?'), KeyBinding::char(',')],
            move_down: vec![KeyBinding::char('j'), KeyBinding::key(KeyCode::Down)],
            move_up: vec![KeyBinding::char('k'), KeyBinding::key(KeyCode::Up)],
            top: vec![KeyBinding::char('g'), KeyBinding::key(KeyCode::Home)],
            bottom: vec![KeyBinding::char('G'), KeyBinding::key(KeyCode::End)],
            half_page_down: vec![KeyBinding::ctrl('d')],
            half_page_up: vec![KeyBinding::ctrl('u')],
            focus_next: vec![
                KeyBinding::key(KeyCode::Tab),
                KeyBinding::char('h'),
                KeyBinding::key(KeyCode::Left),
                KeyBinding::ctrl('n'),
            ],
            focus_prev: vec![
                KeyBinding::key(KeyCode::BackTab),
                KeyBinding::char('l'),
                KeyBinding::key(KeyCode::Right),
                KeyBinding::ctrl('p'),
            ],
            scroll_details_down: vec![KeyBinding::char('J'), KeyBinding::key(KeyCode::PageDown)],
            scroll_details_up: vec![KeyBinding::char('K'), KeyBinding::key(KeyCode::PageUp)],
            toggle_media: vec![KeyBinding::char('m')],
            toggle_browse: vec![KeyBinding::char('b')],
            search: vec![KeyBinding::char('/')],
            open_url: vec![KeyBinding::char('o')],
            copy_url: vec![KeyBinding::char('y')],
            refresh: vec![KeyBinding::char('R')],
            sort: vec![KeyBinding::char('s')],
            sort_reverse: vec![KeyBinding::char('S')],
            toggle_all_lists: vec![KeyBinding::ctrl('a')],
            search_add: vec![KeyBinding::char('A')],
            progress_inc: vec![
                KeyBinding::char('+'),
                KeyBinding::char('='),
                KeyBinding::char('i'),
            ],
            progress_dec: vec![KeyBinding::char('-'), KeyBinding::char('d')],
            status_picker: vec![KeyBinding::char('a')],
            rate: vec![KeyBinding::char('r')],
            rate_step_up: Vec::new(),
            rate_step_down: Vec::new(),
            rate_page_up: Vec::new(),
            rate_page_down: Vec::new(),
            notes: vec![KeyBinding::char('n')],
            browse_view: vec![KeyBinding::char('t')],
            browse_sort: vec![KeyBinding::char('s')],
            browse_discover: vec![KeyBinding::char('d')],
            browse_refresh: vec![KeyBinding::char('r'), KeyBinding::char('R')],
            browse_quick_add: vec![KeyBinding::char('p')],
            browse_status_picker: vec![KeyBinding::char('a')],
            browse_detail: vec![KeyBinding::char('i'), KeyBinding::ctrl('i')],
            browse_season_prev: vec![KeyBinding::char('[')],
            browse_season_next: vec![KeyBinding::char(']')],
            browse_season_current: vec![KeyBinding::char('0')],
        }
    }
}

impl KeymapConfig {
    #[must_use]
    pub fn matches(bindings: &[KeyBinding], key: KeyEvent) -> bool {
        bindings.iter().any(|b| b.matches(key))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppConfig {
    pub theme: String,
    pub background: Option<String>,
    pub score_format: ScoreFormatPreference,
    pub sort_by: SortField,
    pub sort_order: SortDirection,
    pub adaptive_cover_accent: bool,
    pub colors: ColorOverrides,
    pub layout: LayoutConfig,
    pub library: LibraryConfig,
    pub browse: BrowseConfig,
    pub keys: Box<KeymapConfig>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            theme: DEFAULT_THEME.to_owned(),
            background: None,
            score_format: ScoreFormatPreference::Auto,
            sort_by: SortField::Updated,
            sort_order: SortField::Updated.default_direction(),
            adaptive_cover_accent: true,
            colors: ColorOverrides::default(),
            layout: LayoutConfig::default(),
            library: LibraryConfig::default(),
            browse: BrowseConfig::default(),
            keys: Box::default(),
        }
    }
}

pub const DEFAULT_CONFIG_TEMPLATE: &str = r##"# anits configuration — changes take effect on startup or via Help (?) -> r (Reload)

[ui]
theme = "anilist"
# background = "transparent"
score_format = "auto"
adaptive_cover_accent = true

[ui.colors]
# Optional per-role hex ("#RRGGBB") or "transparent" overrides on top of the active theme:
# background = "#0f161e"
# surface = "#18202b"
# text = "#edf1f5"
# muted = "#8ba0b2"
# accent = "#69a6c6"
# secondary = "#92adc8"
# success = "#73ba55"
# warning = "#d2a488"
# error = "#cc7987"
# border = "#303c4c"

[layout]
sidebar = "right"               # right | left | hidden
sidebar_width = 27              # 18..=40
details_position = "top"        # top | bottom | hidden
details_ratio = 44              # % height (25..=65)
compact_width = 76              # terminal cols below which sidebar collapses to top tabs (40..=160)
border_style = "rounded"        # rounded | plain | thick | double | none

[library]
default_media = "anime"         # anime | manga
default_status = "watching"     # watching | planning | completed | dropped | paused | repeating
sort_by = "updated"             # updated | title | score | average-score | progress | unwatched
sort_order = "desc"             # asc | desc
columns = ["title", "progress", "score", "avg_score", "airing"]
# Available columns: "title", "list", "progress", "score", "avg_score", "airing", "notes"

# [library.column_widths]
# progress = 12
# airing = 16
# notes = 20

[browse]
default_view = "carousel"       # carousel | grid | list
default_section = "trending"    # trending | this_season | next_season | popular | top_rated
hide_in_library = false
columns = ["rank", "title", "format", "episodes", "avg_score"]
# Available columns (in List view): "rank", "title", "format", "episodes", "avg_score", "popularity", "year"

# [keys]
# Override any keybinding with a single key string or an array of keys (Ctrl+C always quits).
# Examples:
# quit = "q"
# help = ["?", ","]
# progress_inc = ["+", "=", "i"]
# half_page_down = "ctrl+d"
"##;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthSession {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
}

impl AuthSession {
    #[must_use]
    pub fn is_authenticated(&self) -> bool {
        self.access_token
            .as_deref()
            .is_some_and(|t| !t.trim().is_empty())
            && self
                .username
                .as_deref()
                .is_some_and(|u| !u.trim().is_empty())
    }

    /// Resolves the AniList client ID from `ANILIST_CLIENT_ID`, then saved config, then [`DEFAULT_CLIENT_ID`].
    #[must_use]
    pub fn resolve_client_id(&self) -> String {
        if let Ok(env_id) = std::env::var("ANILIST_CLIENT_ID") {
            let trimmed = env_id.trim();
            if !trimmed.is_empty() {
                return trimmed.to_owned();
            }
        }
        self.client_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map_or_else(|| DEFAULT_CLIENT_ID.to_owned(), str::to_owned)
    }

    pub fn clear_credentials(&mut self) {
        self.access_token = None;
        self.username = None;
    }
}

pub const DEFAULT_CLIENT_ID: &str = "57594";

/// AniList's copy/paste OAuth redirect.
///
/// This must be registered as the application's Redirect URL in the AniList
/// developer settings. Pointing the client at a callback/token server can
/// trigger `unsupported_grant_type`: the browser reaches that server's token
/// endpoint without a `grant_type`.
pub const ANILIST_OAUTH_PIN: &str = "https://anilist.co/api/v2/oauth/pin";

/// Builds the AniList implicit-grant OAuth authorization URL.
///
/// `redirect_uri` is intentionally omitted: AniList rejects implicit-grant
/// requests (`response_type=token`) with `unsupported_grant_type` when
/// `redirect_uri` is passed in the query string, and instead redirects to the
/// Redirect URL configured on the client (`ANILIST_OAUTH_PIN`).
pub fn oauth_url(client_id: &str) -> Result<String, ConfigError> {
    let trimmed = client_id.trim();
    if trimmed.is_empty() {
        return Err(ConfigError::MissingClientId);
    }
    Ok(format!(
        "https://anilist.co/api/v2/oauth/authorize?client_id={trimmed}&response_type=token"
    ))
}

pub fn config_dir() -> Result<PathBuf, ConfigError> {
    if let Some(home) = dirs::home_dir() {
        return Ok(home.join(".config").join("anits"));
    }
    dirs::config_dir()
        .map(|d| d.join("anits"))
        .ok_or(ConfigError::MissingHomeDir)
}

pub fn cache_dir() -> Result<PathBuf, ConfigError> {
    if let Some(home) = dirs::home_dir() {
        return Ok(home.join(".cache").join("anits"));
    }
    dirs::cache_dir()
        .map(|d| d.join("anits"))
        .ok_or(ConfigError::MissingHomeDir)
}

pub fn load_app_config() -> AppConfig {
    load_app_config_with_warnings().0
}

pub fn load_app_config_with_warnings() -> (AppConfig, Vec<String>) {
    let Ok(dir) = config_dir() else {
        return (AppConfig::default(), Vec::new());
    };
    load_app_config_with_warnings_from(&dir.join("config.toml"))
}

pub fn load_app_config_from(path: &Path) -> AppConfig {
    load_app_config_with_warnings_from(path).0
}

pub fn load_app_config_with_warnings_from(path: &Path) -> (AppConfig, Vec<String>) {
    if !path.exists() {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(path, DEFAULT_CONFIG_TEMPLATE);
        return (AppConfig::default(), Vec::new());
    }

    let Ok(contents) = fs::read_to_string(path) else {
        return (
            AppConfig::default(),
            vec![format!("Could not read config file {}", path.display())],
        );
    };

    let root = match toml::from_str::<toml::Table>(&contents) {
        Ok(tbl) => tbl,
        Err(err) => {
            return (
                AppConfig::default(),
                vec![format!("Invalid TOML in config.toml: {err}")],
            );
        }
    };

    let mut cfg = AppConfig::default();
    let mut warnings = Vec::new();

    warn_unknown_keys(
        &root,
        "",
        &["ui", "layout", "library", "browse", "keys"],
        &mut warnings,
    );

    if let Some(ui) = table_section(&root, "ui", &mut warnings) {
        warn_unknown_keys(
            ui,
            "ui",
            &[
                "theme",
                "background",
                "score_format",
                "adaptive_cover_accent",
                "colors",
            ],
            &mut warnings,
        );
        if let Some(theme) = parse_nonempty_string(ui, "ui", "theme", &mut warnings) {
            cfg.theme = theme;
        }
        if let Some(bg) = parse_nonempty_string(ui, "ui", "background", &mut warnings) {
            if parse_color(&bg).is_some() {
                cfg.background = Some(bg);
            } else {
                warnings.push(format!("ui.background: invalid color '{bg}'"));
            }
        }
        if let Some(fmt) = parse_enum_key(
            ui,
            "ui",
            "score_format",
            ScoreFormatPreference::from_config_value,
            &mut warnings,
        ) {
            cfg.score_format = fmt;
        }
        if let Some(adaptive) = parse_bool(ui, "ui", "adaptive_cover_accent", &mut warnings) {
            cfg.adaptive_cover_accent = adaptive;
        }
        if let Some(colors_tbl) = table_section(ui, "colors", &mut warnings) {
            parse_color_overrides(colors_tbl, &mut cfg.colors, &mut warnings);
        }
    }

    if let Some(layout) = table_section(&root, "layout", &mut warnings) {
        warn_unknown_keys(
            layout,
            "layout",
            &[
                "sidebar",
                "sidebar_width",
                "details_position",
                "details_ratio",
                "compact_width",
                "border_style",
            ],
            &mut warnings,
        );
        if let Some(sidebar) = parse_enum_key(
            layout,
            "layout",
            "sidebar",
            SidebarPlacement::from_config_key,
            &mut warnings,
        ) {
            cfg.layout.sidebar = sidebar;
        }
        if let Some(w) = parse_clamped_u16(layout, "layout", "sidebar_width", 18, 40, &mut warnings)
        {
            cfg.layout.sidebar_width = w;
        }
        if let Some(pos) = parse_enum_key(
            layout,
            "layout",
            "details_position",
            DetailsPlacement::from_config_key,
            &mut warnings,
        ) {
            cfg.layout.details_position = pos;
        }
        if let Some(r) = parse_clamped_u16(layout, "layout", "details_ratio", 25, 65, &mut warnings)
        {
            cfg.layout.details_ratio = r;
        }
        if let Some(c) =
            parse_clamped_u16(layout, "layout", "compact_width", 40, 160, &mut warnings)
        {
            cfg.layout.compact_width = c;
        }
        if let Some(b) = parse_enum_key(
            layout,
            "layout",
            "border_style",
            BorderStyleConfig::from_config_key,
            &mut warnings,
        ) {
            cfg.layout.border_style = b;
        }
    }

    let mut lib_sort_by = None;
    let mut lib_sort_order = None;
    if let Some(library) = table_section(&root, "library", &mut warnings) {
        warn_unknown_keys(
            library,
            "library",
            &[
                "default_media",
                "default_status",
                "sort_by",
                "sort_order",
                "columns",
                "column_widths",
            ],
            &mut warnings,
        );
        if let Some(mt) = parse_enum_key(
            library,
            "library",
            "default_media",
            MediaType::from_config_key,
            &mut warnings,
        ) {
            cfg.library.default_media = mt;
        }
        if let Some(st) = parse_enum_key(
            library,
            "library",
            "default_status",
            LibraryStatus::from_config_key,
            &mut warnings,
        ) {
            cfg.library.default_status = st;
        }
        lib_sort_by = parse_enum_key(
            library,
            "library",
            "sort_by",
            SortField::from_config_key,
            &mut warnings,
        );
        lib_sort_order = parse_enum_key(
            library,
            "library",
            "sort_order",
            SortDirection::from_config_key,
            &mut warnings,
        );
        if let Some(cols) = parse_columns(
            library,
            "library",
            LibraryColumn::Title,
            LibraryColumn::from_config_key,
            LibraryColumn::default_columns,
            &mut warnings,
        ) {
            cfg.library.columns = cols;
        }
        if let Some(widths_tbl) = table_section(library, "column_widths", &mut warnings) {
            for (k, val) in widths_tbl {
                let Some(col) = LibraryColumn::from_config_key(k) else {
                    warnings.push(format!("library.column_widths: unknown column '{k}'"));
                    continue;
                };
                match val.as_integer().and_then(|n| u16::try_from(n).ok()) {
                    Some(w) if w > 0 => {
                        cfg.library.column_widths[col.index()] = Some(w.clamp(3, 40));
                    }
                    _ => {
                        warnings.push(format!(
                            "library.column_widths.{k}: expected positive integer"
                        ));
                    }
                }
            }
        }
    }

    if let Some(field) = lib_sort_by {
        cfg.sort_by = field;
        cfg.sort_order = lib_sort_order.unwrap_or_else(|| field.default_direction());
    } else if let Some(order) = lib_sort_order {
        cfg.sort_order = order;
    }

    if let Some(browse) = table_section(&root, "browse", &mut warnings) {
        warn_unknown_keys(
            browse,
            "browse",
            &[
                "default_view",
                "default_section",
                "hide_in_library",
                "columns",
            ],
            &mut warnings,
        );
        if let Some(view) = parse_enum_key(
            browse,
            "browse",
            "default_view",
            BrowseViewMode::from_config_key,
            &mut warnings,
        ) {
            cfg.browse.default_view = view;
        }
        if let Some(section) = parse_enum_key(
            browse,
            "browse",
            "default_section",
            BrowseSection::from_config_key,
            &mut warnings,
        ) {
            cfg.browse.default_section = section;
        }
        if let Some(hide) = parse_bool(browse, "browse", "hide_in_library", &mut warnings) {
            cfg.browse.hide_in_library = hide;
        }
        if let Some(cols) = parse_columns(
            browse,
            "browse",
            BrowseColumn::Title,
            BrowseColumn::from_config_key,
            BrowseColumn::default_columns,
            &mut warnings,
        ) {
            cfg.browse.columns = cols;
        }
    }

    if let Some(keys_tbl) = table_section(&root, "keys", &mut warnings) {
        parse_keymap(keys_tbl, &mut cfg.keys, &mut warnings);
    }

    (cfg, warnings)
}

fn table_section<'a>(
    parent: &'a toml::Table,
    key: &str,
    warnings: &mut Vec<String>,
) -> Option<&'a toml::Table> {
    let val = parent.get(key)?;
    if let Some(tbl) = val.as_table() {
        Some(tbl)
    } else {
        warnings.push(format!("{key}: expected a TOML table"));
        None
    }
}

fn warn_unknown_keys(
    tbl: &toml::Table,
    section: &str,
    allowed: &[&str],
    warnings: &mut Vec<String>,
) {
    for key in tbl.keys() {
        if !allowed.contains(&key.as_str()) {
            if section.is_empty() {
                warnings.push(format!("unknown config section/key '{key}'"));
            } else {
                warnings.push(format!("{section}: unknown key '{key}'"));
            }
        }
    }
}

fn parse_nonempty_string(
    tbl: &toml::Table,
    section: &str,
    key: &str,
    warnings: &mut Vec<String>,
) -> Option<String> {
    let val = tbl.get(key)?;
    let Some(s) = val.as_str() else {
        warnings.push(format!("{section}.{key}: expected string"));
        return None;
    };
    let trimmed = s.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn parse_bool(
    tbl: &toml::Table,
    section: &str,
    key: &str,
    warnings: &mut Vec<String>,
) -> Option<bool> {
    let val = tbl.get(key)?;
    match val.as_bool() {
        Some(b) => Some(b),
        None => {
            warnings.push(format!("{section}.{key}: expected boolean"));
            None
        }
    }
}

fn parse_clamped_u16(
    tbl: &toml::Table,
    section: &str,
    key: &str,
    min: u16,
    max: u16,
    warnings: &mut Vec<String>,
) -> Option<u16> {
    let val = tbl.get(key)?;
    match val.as_integer().and_then(|n| u16::try_from(n).ok()) {
        Some(v) => Some(v.clamp(min, max)),
        None => {
            warnings.push(format!("{section}.{key}: expected positive integer"));
            None
        }
    }
}

fn parse_enum_key<T>(
    tbl: &toml::Table,
    section: &str,
    key: &str,
    parse: fn(&str) -> Option<T>,
    warnings: &mut Vec<String>,
) -> Option<T> {
    let val = tbl.get(key)?;
    let Some(s) = val.as_str() else {
        warnings.push(format!("{section}.{key}: expected string"));
        return None;
    };
    match parse(s) {
        Some(parsed) => Some(parsed),
        None => {
            warnings.push(format!("{section}.{key}: invalid value '{s}'"));
            None
        }
    }
}

fn parse_columns<T: Copy + PartialEq>(
    tbl: &toml::Table,
    section: &str,
    title_col: T,
    parse: fn(&str) -> Option<T>,
    defaults: fn() -> Vec<T>,
    warnings: &mut Vec<String>,
) -> Option<Vec<T>> {
    let val = tbl.get("columns")?;
    let Some(arr) = val.as_array() else {
        warnings.push(format!("{section}.columns: expected array of strings"));
        return None;
    };
    let mut cols = Vec::with_capacity(arr.len());
    for entry in arr {
        let Some(raw) = entry.as_str() else {
            warnings.push(format!("{section}.columns: non-string entry ignored"));
            continue;
        };
        let Some(col) = parse(raw) else {
            warnings.push(format!("{section}.columns: unknown column '{raw}'"));
            continue;
        };
        if !cols.contains(&col) {
            cols.push(col);
        }
    }
    if cols.is_empty() {
        warnings.push(format!(
            "{section}.columns: empty or invalid list, using defaults"
        ));
        return Some(defaults());
    }
    if !cols.contains(&title_col) {
        warnings.push(format!(
            "{section}.columns: must include \"title\"; prepending it"
        ));
        cols.insert(0, title_col);
    }
    Some(cols)
}

fn parse_key_list(
    tbl: &toml::Table,
    key: &str,
    warnings: &mut Vec<String>,
) -> Option<Vec<KeyBinding>> {
    let val = tbl.get(key)?;
    let mut parsed = Vec::new();
    match val {
        toml::Value::String(raw) => match KeyBinding::parse(raw) {
            Some(kb) => parsed.push(kb),
            None => warnings.push(format!("keys.{key}: invalid key '{raw}'")),
        },
        toml::Value::Array(arr) => {
            for entry in arr {
                let Some(raw) = entry.as_str() else {
                    warnings.push(format!("keys.{key}: non-string key entry ignored"));
                    continue;
                };
                match KeyBinding::parse(raw) {
                    Some(kb) => {
                        if !parsed.contains(&kb) {
                            parsed.push(kb);
                        }
                    }
                    None => warnings.push(format!("keys.{key}: invalid key '{raw}'")),
                }
            }
        }
        _ => {
            warnings.push(format!("keys.{key}: expected string or array of strings"));
            return None;
        }
    }
    if parsed.is_empty() {
        warnings.push(format!(
            "keys.{key}: no valid keys specified, using default"
        ));
        None
    } else {
        Some(parsed)
    }
}

fn parse_keymap(tbl: &toml::Table, keys: &mut KeymapConfig, warnings: &mut Vec<String>) {
    const ALLOWED: &[&str] = &[
        "quit",
        "help",
        "move_down",
        "move_up",
        "top",
        "bottom",
        "half_page_down",
        "half_page_up",
        "focus_next",
        "focus_prev",
        "scroll_details_down",
        "scroll_details_up",
        "toggle_media",
        "toggle_browse",
        "search",
        "open_url",
        "copy_url",
        "refresh",
        "sort",
        "sort_reverse",
        "toggle_all_lists",
        "search_add",
        "progress_inc",
        "progress_dec",
        "status_picker",
        "rate",
        "rate_step_up",
        "rate_step_down",
        "rate_page_up",
        "rate_page_down",
        "notes",
        "browse_view",
        "browse_sort",
        "browse_discover",
        "browse_refresh",
        "browse_quick_add",
        "browse_status_picker",
        "browse_detail",
        "browse_season_prev",
        "browse_season_next",
        "browse_season_current",
    ];
    warn_unknown_keys(tbl, "keys", ALLOWED, warnings);

    let mut apply = |name: &str, target: &mut Vec<KeyBinding>| {
        if let Some(list) = parse_key_list(tbl, name, warnings) {
            *target = list;
        }
    };
    apply("quit", &mut keys.quit);
    apply("help", &mut keys.help);
    apply("move_down", &mut keys.move_down);
    apply("move_up", &mut keys.move_up);
    apply("top", &mut keys.top);
    apply("bottom", &mut keys.bottom);
    apply("half_page_down", &mut keys.half_page_down);
    apply("half_page_up", &mut keys.half_page_up);
    apply("focus_next", &mut keys.focus_next);
    apply("focus_prev", &mut keys.focus_prev);
    apply("scroll_details_down", &mut keys.scroll_details_down);
    apply("scroll_details_up", &mut keys.scroll_details_up);
    apply("toggle_media", &mut keys.toggle_media);
    apply("toggle_browse", &mut keys.toggle_browse);
    apply("search", &mut keys.search);
    apply("open_url", &mut keys.open_url);
    apply("copy_url", &mut keys.copy_url);
    apply("refresh", &mut keys.refresh);
    apply("sort", &mut keys.sort);
    apply("sort_reverse", &mut keys.sort_reverse);
    apply("toggle_all_lists", &mut keys.toggle_all_lists);
    apply("search_add", &mut keys.search_add);
    apply("progress_inc", &mut keys.progress_inc);
    apply("progress_dec", &mut keys.progress_dec);
    apply("status_picker", &mut keys.status_picker);
    apply("rate", &mut keys.rate);
    apply("rate_step_up", &mut keys.rate_step_up);
    apply("rate_step_down", &mut keys.rate_step_down);
    apply("rate_page_up", &mut keys.rate_page_up);
    apply("rate_page_down", &mut keys.rate_page_down);
    apply("notes", &mut keys.notes);
    apply("browse_view", &mut keys.browse_view);
    apply("browse_sort", &mut keys.browse_sort);
    apply("browse_discover", &mut keys.browse_discover);
    apply("browse_refresh", &mut keys.browse_refresh);
    apply("browse_quick_add", &mut keys.browse_quick_add);
    apply("browse_status_picker", &mut keys.browse_status_picker);
    apply("browse_detail", &mut keys.browse_detail);
    apply("browse_season_prev", &mut keys.browse_season_prev);
    apply("browse_season_next", &mut keys.browse_season_next);
    apply("browse_season_current", &mut keys.browse_season_current);
}

fn parse_color_overrides(
    tbl: &toml::Table,
    overrides: &mut ColorOverrides,
    warnings: &mut Vec<String>,
) {
    for (key, val) in tbl {
        let Some(s) = val.as_str() else {
            warnings.push(format!("ui.colors.{key}: expected color string"));
            continue;
        };
        let trimmed = s.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some(color) = parse_color(trimmed) else {
            warnings.push(format!("ui.colors.{key}: invalid color '{trimmed}'"));
            continue;
        };
        match key.as_str() {
            "background" => overrides.background = Some(color),
            "surface" => overrides.surface = Some(color),
            "text" => overrides.text = Some(color),
            "muted" => overrides.muted = Some(color),
            "accent" => overrides.accent = Some(color),
            "secondary" => overrides.secondary = Some(color),
            "success" => overrides.success = Some(color),
            "warning" => overrides.warning = Some(color),
            "error" => overrides.error = Some(color),
            "border" => overrides.border = Some(color),
            _ => warnings.push(format!("ui.colors: unknown color role '{key}'")),
        }
    }
}

pub fn save_app_config(cfg: &AppConfig) -> Result<(), ConfigError> {
    let dir = config_dir()?;
    save_app_config_to(&dir.join("config.toml"), cfg)
}

fn ensure_table<'a>(parent: &'a mut Table, key: &str) -> &'a mut Table {
    if !parent.get(key).is_some_and(Item::is_table) {
        let mut tbl = Table::new();
        tbl.set_implicit(false);
        parent.insert(key, Item::Table(tbl));
    }
    let Item::Table(tbl) = &mut parent[key] else {
        unreachable!("inserted table item above");
    };
    tbl.set_implicit(false);
    tbl
}

fn format_color_value(color: Color) -> Option<String> {
    match color {
        Color::Reset => Some("transparent".to_owned()),
        Color::Rgb(r, g, b) => Some(format!("#{r:02x}{g:02x}{b:02x}")),
        _ => None,
    }
}

fn build_fresh_config_document(cfg: &AppConfig) -> DocumentMut {
    let mut doc = DocumentMut::new();
    let root = doc.as_table_mut();

    {
        let ui = ensure_table(root, "ui");
        ui["theme"] = value(cfg.theme.as_str());
        if let Some(bg) = &cfg.background {
            ui["background"] = value(bg.as_str());
        }
        ui["score_format"] = value(cfg.score_format.config_value());
        ui["adaptive_cover_accent"] = value(cfg.adaptive_cover_accent);

        if !cfg.colors.is_empty() {
            let colors = ensure_table(ui, "colors");
            let pairs = [
                ("background", cfg.colors.background),
                ("surface", cfg.colors.surface),
                ("text", cfg.colors.text),
                ("muted", cfg.colors.muted),
                ("accent", cfg.colors.accent),
                ("secondary", cfg.colors.secondary),
                ("success", cfg.colors.success),
                ("warning", cfg.colors.warning),
                ("error", cfg.colors.error),
                ("border", cfg.colors.border),
            ];
            for (name, opt_color) in pairs {
                if let Some(c) = opt_color.and_then(format_color_value) {
                    colors[name] = value(c);
                }
            }
        }
    }

    {
        let layout = ensure_table(root, "layout");
        layout["sidebar"] = value(cfg.layout.sidebar.config_key());
        layout["sidebar_width"] = value(i64::from(cfg.layout.sidebar_width));
        layout["details_position"] = value(cfg.layout.details_position.config_key());
        layout["details_ratio"] = value(i64::from(cfg.layout.details_ratio));
        layout["compact_width"] = value(i64::from(cfg.layout.compact_width));
        layout["border_style"] = value(cfg.layout.border_style.config_key());
    }

    {
        let library = ensure_table(root, "library");
        library["default_media"] = value(cfg.library.default_media.config_key());
        library["default_status"] = value(cfg.library.default_status.config_key());
        library["sort_by"] = value(cfg.sort_by.config_key());
        library["sort_order"] = value(cfg.sort_order.config_key());

        let mut cols_arr = Array::new();
        for &col in &cfg.library.columns {
            cols_arr.push(col.config_key());
        }
        library["columns"] = Item::Value(cols_arr.into());

        let has_widths = cfg.library.column_widths.iter().any(Option::is_some);
        if has_widths {
            let widths = ensure_table(library, "column_widths");
            for col in [
                LibraryColumn::Title,
                LibraryColumn::List,
                LibraryColumn::Progress,
                LibraryColumn::Score,
                LibraryColumn::AvgScore,
                LibraryColumn::Airing,
                LibraryColumn::Notes,
            ] {
                if let Some(w) = cfg.library.column_widths[col.index()] {
                    widths[col.config_key()] = value(i64::from(w));
                }
            }
        }
    }

    {
        let browse = ensure_table(root, "browse");
        browse["default_view"] = value(cfg.browse.default_view.config_key());
        browse["default_section"] = value(cfg.browse.default_section.config_key());
        browse["hide_in_library"] = value(cfg.browse.hide_in_library);

        let mut cols_arr = Array::new();
        for &col in &cfg.browse.columns {
            cols_arr.push(col.config_key());
        }
        browse["columns"] = Item::Value(cols_arr.into());
    }

    let default_keys = KeymapConfig::default();
    if *cfg.keys != default_keys {
        let keys_tbl = ensure_table(root, "keys");
        let pairs: [(&str, &[KeyBinding], &[KeyBinding]); 41] = [
            ("quit", &cfg.keys.quit, &default_keys.quit),
            ("help", &cfg.keys.help, &default_keys.help),
            ("move_down", &cfg.keys.move_down, &default_keys.move_down),
            ("move_up", &cfg.keys.move_up, &default_keys.move_up),
            ("top", &cfg.keys.top, &default_keys.top),
            ("bottom", &cfg.keys.bottom, &default_keys.bottom),
            (
                "half_page_down",
                &cfg.keys.half_page_down,
                &default_keys.half_page_down,
            ),
            (
                "half_page_up",
                &cfg.keys.half_page_up,
                &default_keys.half_page_up,
            ),
            ("focus_next", &cfg.keys.focus_next, &default_keys.focus_next),
            ("focus_prev", &cfg.keys.focus_prev, &default_keys.focus_prev),
            (
                "scroll_details_down",
                &cfg.keys.scroll_details_down,
                &default_keys.scroll_details_down,
            ),
            (
                "scroll_details_up",
                &cfg.keys.scroll_details_up,
                &default_keys.scroll_details_up,
            ),
            (
                "toggle_media",
                &cfg.keys.toggle_media,
                &default_keys.toggle_media,
            ),
            (
                "toggle_browse",
                &cfg.keys.toggle_browse,
                &default_keys.toggle_browse,
            ),
            ("search", &cfg.keys.search, &default_keys.search),
            ("open_url", &cfg.keys.open_url, &default_keys.open_url),
            ("copy_url", &cfg.keys.copy_url, &default_keys.copy_url),
            ("refresh", &cfg.keys.refresh, &default_keys.refresh),
            ("sort", &cfg.keys.sort, &default_keys.sort),
            (
                "sort_reverse",
                &cfg.keys.sort_reverse,
                &default_keys.sort_reverse,
            ),
            (
                "toggle_all_lists",
                &cfg.keys.toggle_all_lists,
                &default_keys.toggle_all_lists,
            ),
            ("search_add", &cfg.keys.search_add, &default_keys.search_add),
            (
                "progress_inc",
                &cfg.keys.progress_inc,
                &default_keys.progress_inc,
            ),
            (
                "progress_dec",
                &cfg.keys.progress_dec,
                &default_keys.progress_dec,
            ),
            (
                "status_picker",
                &cfg.keys.status_picker,
                &default_keys.status_picker,
            ),
            ("rate", &cfg.keys.rate, &default_keys.rate),
            (
                "rate_step_up",
                &cfg.keys.rate_step_up,
                &default_keys.rate_step_up,
            ),
            (
                "rate_step_down",
                &cfg.keys.rate_step_down,
                &default_keys.rate_step_down,
            ),
            (
                "rate_page_up",
                &cfg.keys.rate_page_up,
                &default_keys.rate_page_up,
            ),
            (
                "rate_page_down",
                &cfg.keys.rate_page_down,
                &default_keys.rate_page_down,
            ),
            ("notes", &cfg.keys.notes, &default_keys.notes),
            (
                "browse_view",
                &cfg.keys.browse_view,
                &default_keys.browse_view,
            ),
            (
                "browse_sort",
                &cfg.keys.browse_sort,
                &default_keys.browse_sort,
            ),
            (
                "browse_discover",
                &cfg.keys.browse_discover,
                &default_keys.browse_discover,
            ),
            (
                "browse_refresh",
                &cfg.keys.browse_refresh,
                &default_keys.browse_refresh,
            ),
            (
                "browse_quick_add",
                &cfg.keys.browse_quick_add,
                &default_keys.browse_quick_add,
            ),
            (
                "browse_status_picker",
                &cfg.keys.browse_status_picker,
                &default_keys.browse_status_picker,
            ),
            (
                "browse_detail",
                &cfg.keys.browse_detail,
                &default_keys.browse_detail,
            ),
            (
                "browse_season_prev",
                &cfg.keys.browse_season_prev,
                &default_keys.browse_season_prev,
            ),
            (
                "browse_season_next",
                &cfg.keys.browse_season_next,
                &default_keys.browse_season_next,
            ),
            (
                "browse_season_current",
                &cfg.keys.browse_season_current,
                &default_keys.browse_season_current,
            ),
        ];
        for (name, cur, def) in pairs {
            if cur != def {
                let mut arr = Array::new();
                for kb in cur {
                    arr.push(kb.format_key());
                }
                keys_tbl[name] = Item::Value(arr.into());
            }
        }
    }

    doc
}

pub fn save_app_config_to(path: &Path, cfg: &AppConfig) -> Result<(), ConfigError> {
    let doc = if let Ok(contents) = fs::read_to_string(path)
        && let Ok(mut existing) = contents.parse::<DocumentMut>()
    {
        let root = existing.as_table_mut();
        {
            let ui = ensure_table(root, "ui");
            ui["theme"] = value(cfg.theme.as_str());
            if let Some(bg) = &cfg.background {
                ui["background"] = value(bg.as_str());
            } else {
                ui.remove("background");
            }
            ui["score_format"] = value(cfg.score_format.config_value());
            ui["adaptive_cover_accent"] = value(cfg.adaptive_cover_accent);
            ui.remove("sort_by");
            ui.remove("sort_order");
        }
        {
            let library = ensure_table(root, "library");
            library["sort_by"] = value(cfg.sort_by.config_key());
            library["sort_order"] = value(cfg.sort_order.config_key());
        }
        existing
    } else {
        build_fresh_config_document(cfg)
    };

    atomic_write_file(path, doc.to_string().as_bytes(), false)
}

pub fn load_auth_session() -> Result<AuthSession, ConfigError> {
    let dir = config_dir()?;
    Ok(load_auth_session_from(&dir.join("auth.json")))
}

#[must_use]
pub fn load_auth_session_from(path: &Path) -> AuthSession {
    let Ok(contents) = fs::read_to_string(path) else {
        return AuthSession::default();
    };
    serde_json::from_str(&contents).unwrap_or_default()
}

pub fn save_auth_session(session: &AuthSession) -> Result<(), ConfigError> {
    let dir = config_dir()?;
    save_auth_session_to(&dir.join("auth.json"), session)
}

/// Writes `session` atomically with `0o600` permissions on Unix, or removes `path` if all fields are `None`.
pub fn save_auth_session_to(path: &Path, session: &AuthSession) -> Result<(), ConfigError> {
    if session.access_token.is_none() && session.client_id.is_none() && session.username.is_none() {
        if path.exists() {
            fs::remove_file(path).map_err(|source| ConfigError::Io {
                path: path.to_path_buf(),
                source,
            })?;
        }
        return Ok(());
    }

    let json = serde_json::to_string(session).map_err(|source| ConfigError::Json {
        path: path.to_path_buf(),
        source,
    })?;

    atomic_write_file(path, json.as_bytes(), true)
}

fn atomic_write_file(path: &Path, bytes: &[u8], owner_only: bool) -> Result<(), ConfigError> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|source| ConfigError::Io {
        path: parent.to_path_buf(),
        source,
    })?;

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let seq = TMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file.tmp");
    let tmp_path = parent.join(format!(
        ".{file_name}.tmp.{}.{nanos}.{seq}",
        std::process::id()
    ));

    let write_res = write_new_file(&tmp_path, bytes, owner_only);
    if let Err(source) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(ConfigError::Io {
            path: path.to_path_buf(),
            source,
        });
    }

    if let Err(source) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(ConfigError::Io {
            path: path.to_path_buf(),
            source,
        });
    }

    Ok(())
}

fn write_new_file(path: &Path, bytes: &[u8], owner_only: bool) -> std::io::Result<()> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    if owner_only {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;

    #[cfg(unix)]
    if owner_only {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }

    Ok(())
}

/// Parses `#RRGGBB`, `"transparent"`, or `"none"` into a `ratatui` [`Color`].
#[must_use]
pub fn parse_color(raw: &str) -> Option<Color> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("transparent") || trimmed.eq_ignore_ascii_case("none") {
        return Some(Color::Reset);
    }
    let hex = trimmed.strip_prefix('#')?;
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some(Color::Rgb(r, g, b))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemePalette {
    pub background: Color,
    pub surface: Color,
    pub text: Color,
    pub muted: Color,
    pub accent: Color,
    pub secondary: Color,
    pub success: Color,
    pub warning: Color,
    pub error: Color,
    pub border: Color,
}

impl ThemePalette {
    #[must_use]
    pub fn from_config(cfg: &AppConfig) -> Self {
        let mut palette = Self::from_name(&cfg.theme);
        if let Some(bg) = cfg.background.as_deref().and_then(parse_color) {
            palette.background = bg;
        }
        cfg.colors.apply_to(&mut palette);
        palette
    }

    #[must_use]
    pub fn next_theme_name(current: &str) -> &'static str {
        let lower = current.trim().to_ascii_lowercase();
        if let Some(pos) = CURATED_THEMES.iter().position(|(key, _)| *key == lower) {
            CURATED_THEMES[(pos + 1) % CURATED_THEMES.len()].0
        } else {
            CURATED_THEMES[0].0
        }
    }

    #[must_use]
    pub fn display_name(name: &str) -> &str {
        let lower = name.trim().to_ascii_lowercase();
        CURATED_THEMES
            .iter()
            .find(|(key, _)| *key == lower)
            .map_or(name, |(_, label)| *label)
    }

    /// Maps a configured theme name to its color palette, falling back to `anilist`.
    ///
    /// # Palette roles
    ///
    /// * `background` - base background
    /// * `surface` - raised panel and chrome
    /// * `text` - primary content
    /// * `muted` - secondary text, hints, and labels
    /// * `accent` - primary accent and selection background
    /// * `secondary` - supporting accent
    /// * `success` / `warning` / `error` - status colors
    /// * `border` - dividers and outlines
    ///
    /// Colors are adapted from each project's palette with softened saturation
    /// so accents, selection bars, and status indicators stay calm and readable
    /// across large TUI surfaces while preserving WCAG AA contrast.
    #[must_use]
    pub fn from_name(name: &str) -> Self {
        match name.trim().to_ascii_lowercase().as_str() {
            "catppuccin-mocha" => Self {
                background: Color::Rgb(30, 30, 46),
                surface: Color::Rgb(49, 50, 68),
                text: Color::Rgb(215, 220, 234),
                muted: Color::Rgb(167, 174, 199),
                accent: Color::Rgb(205, 185, 228),
                secondary: Color::Rgb(169, 188, 218),
                success: Color::Rgb(172, 220, 168),
                warning: Color::Rgb(231, 219, 193),
                error: Color::Rgb(220, 162, 178),
                border: Color::Rgb(88, 91, 112),
            },
            "gruvbox" => Self {
                background: Color::Rgb(40, 40, 40),
                surface: Color::Rgb(60, 56, 54),
                text: Color::Rgb(221, 213, 192),
                muted: Color::Rgb(168, 153, 132),
                accent: Color::Rgb(191, 134, 88),
                secondary: Color::Rgb(131, 165, 152),
                success: Color::Rgb(158, 160, 65),
                warning: Color::Rgb(196, 168, 101),
                error: Color::Rgb(198, 115, 105),
                border: Color::Rgb(102, 92, 84),
            },
            "nord" => Self {
                background: Color::Rgb(46, 52, 64),
                surface: Color::Rgb(59, 66, 82),
                text: Color::Rgb(236, 239, 244),
                muted: Color::Rgb(218, 223, 231),
                accent: Color::Rgb(136, 192, 208),
                secondary: Color::Rgb(129, 161, 193),
                success: Color::Rgb(163, 190, 140),
                warning: Color::Rgb(218, 197, 156),
                error: Color::Rgb(194, 104, 113),
                border: Color::Rgb(76, 86, 106),
            },
            "tokyo-night" => Self {
                background: Color::Rgb(26, 27, 38),
                surface: Color::Rgb(36, 40, 59),
                text: Color::Rgb(208, 212, 229),
                muted: Color::Rgb(178, 182, 205),
                accent: Color::Rgb(153, 173, 216),
                secondary: Color::Rgb(194, 179, 222),
                success: Color::Rgb(158, 198, 114),
                warning: Color::Rgb(205, 172, 123),
                error: Color::Rgb(215, 150, 162),
                border: Color::Rgb(66, 73, 103),
            },
            "dracula" => Self {
                background: Color::Rgb(40, 42, 54),
                surface: Color::Rgb(68, 71, 90),
                text: Color::Rgb(248, 248, 242),
                muted: Color::Rgb(160, 166, 194),
                accent: Color::Rgb(193, 172, 224),
                secondary: Color::Rgb(172, 211, 220),
                success: Color::Rgb(127, 203, 146),
                warning: Color::Rgb(218, 222, 168),
                error: Color::Rgb(208, 132, 132),
                border: Color::Rgb(104, 117, 158),
            },
            "terminal" | "transparent" | "ansi" => Self {
                // Transparent theme: keep the terminal's own background and
                // default foreground. Accents use the regular ANSI palette
                // (like OpenCode's system theme) instead of the bright
                // variants, which are unreadable on light backgrounds.
                //
                // ANSI black/bright-black are too theme-dependent for muted
                // text and borders - many popular themes make them nearly
                // invisible. Use the xterm gray ramp instead, which gives
                // OpenCode-like contrast on both light and dark terminals.
                background: Color::Reset,
                surface: Color::Reset,
                text: Color::Reset,
                muted: Color::Indexed(244),
                accent: Color::Cyan,
                secondary: Color::Blue,
                success: Color::Green,
                warning: Color::Yellow,
                error: Color::Red,
                border: Color::Indexed(242),
            },
            // Default: anilist
            _ => Self {
                background: Color::Rgb(15, 22, 30),
                surface: Color::Rgb(24, 32, 43),
                text: Color::Rgb(237, 241, 245),
                muted: Color::Rgb(139, 160, 178),
                accent: Color::Rgb(105, 166, 198),
                secondary: Color::Rgb(146, 173, 200),
                success: Color::Rgb(115, 186, 85),
                warning: Color::Rgb(210, 164, 136),
                error: Color::Rgb(204, 121, 135),
                border: Color::Rgb(48, 60, 76),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock after unix epoch")
            .as_nanos();
        std::env::temp_dir().join(format!("anits_test_{label}_{nanos}"))
    }

    #[test]
    fn creates_default_config_when_missing() {
        let dir = unique_temp_dir("default_cfg");
        let path = dir.join("config.toml");

        let cfg = load_app_config_from(&path);
        assert_eq!(cfg, AppConfig::default());
        assert!(path.exists());

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn parses_theme_and_background_from_toml() {
        let dir = unique_temp_dir("parse_cfg");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        fs::write(
            &path,
            "[ui]\ntheme = \"  nord \"\nbackground = \" #11111b \"\n",
        )
        .unwrap();

        let cfg = load_app_config_from(&path);
        assert_eq!(cfg.theme, "nord");
        assert_eq!(cfg.background.as_deref(), Some("#11111b"));

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn preserves_background_when_theme_is_omitted() {
        let dir = unique_temp_dir("bg_only_cfg");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        fs::write(&path, "[ui]\nbackground = \"transparent\"\n").unwrap();

        let cfg = load_app_config_from(&path);
        assert_eq!(cfg.theme, DEFAULT_THEME);
        assert_eq!(cfg.background.as_deref(), Some("transparent"));

        let palette = ThemePalette::from_config(&cfg);
        assert_eq!(palette.background, Color::Reset);

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn parses_hex_and_transparent_colors_for_palette_override() {
        assert_eq!(parse_color("#11111b"), Some(Color::Rgb(17, 17, 27)));
        assert_eq!(parse_color(" #FF00aa "), Some(Color::Rgb(255, 0, 170)));
        assert_eq!(parse_color("TRANSPARENT"), Some(Color::Reset));
        assert_eq!(parse_color("none"), Some(Color::Reset));
        assert_eq!(parse_color("not-a-color"), None);
        assert_eq!(parse_color("#12345"), None);

        let cfg = AppConfig {
            theme: "nord".to_owned(),
            background: Some("#101218".to_owned()),
            score_format: ScoreFormatPreference::Auto,
            ..AppConfig::default()
        };
        let palette = ThemePalette::from_config(&cfg);
        assert_eq!(palette.background, Color::Rgb(16, 18, 24));
        assert_eq!(palette.accent, ThemePalette::from_name("nord").accent);
    }

    #[test]
    fn auth_session_roundtrip_and_clear_preserves_client_id() {
        let dir = unique_temp_dir("auth_rt");
        let path = dir.join("auth.json");

        let mut session = AuthSession {
            access_token: Some("tok-123".into()),
            client_id: Some("cid-456".into()),
            username: Some("nkaet".into()),
        };
        assert!(session.is_authenticated());
        save_auth_session_to(&path, &session).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let loaded = load_auth_session_from(&path);
        assert_eq!(loaded, session);

        session.clear_credentials();
        assert!(!session.is_authenticated());
        save_auth_session_to(&path, &session).unwrap();

        let after_clear = load_auth_session_from(&path);
        assert_eq!(after_clear.client_id.as_deref(), Some("cid-456"));
        assert!(after_clear.access_token.is_none());
        assert!(after_clear.username.is_none());

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn oauth_url_validates_client_id() {
        assert!(oauth_url("   ").is_err());
        let url = oauth_url("12345").unwrap();
        assert_eq!(
            url,
            "https://anilist.co/api/v2/oauth/authorize?client_id=12345&response_type=token"
        );
        assert_eq!(ANILIST_OAUTH_PIN, "https://anilist.co/api/v2/oauth/pin");
        assert_eq!(DEFAULT_CLIENT_ID, "57594");

        if std::env::var("ANILIST_CLIENT_ID")
            .ok()
            .is_none_or(|v| v.trim().is_empty())
        {
            assert_eq!(
                AuthSession::default().resolve_client_id(),
                DEFAULT_CLIENT_ID
            );
            let custom = AuthSession {
                client_id: Some("99999".to_owned()),
                ..AuthSession::default()
            };
            assert_eq!(custom.resolve_client_id(), "99999");
        }
    }

    #[test]
    fn rapid_consecutive_auth_saves_and_relative_parent_filter_work() {
        let dir = unique_temp_dir("rapid_auth_save");
        let path = dir.join("auth.json");

        for idx in 0..10 {
            let session = AuthSession {
                access_token: Some(format!("tok-{idx}")),
                client_id: Some("cid".into()),
                username: Some("user".into()),
            };
            save_auth_session_to(&path, &session).unwrap();
            assert_eq!(
                load_auth_session_from(&path).access_token.as_deref(),
                Some(format!("tok-{idx}").as_str())
            );
        }

        let bare = Path::new("auth.json");
        let resolved_parent = bare
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        assert_eq!(resolved_parent, Path::new("."));

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn score_format_config_roundtrip_and_auto_fallback() {
        let dir = unique_temp_dir("score_format_cfg");
        let path = dir.join("config.toml");

        let cfg = AppConfig {
            theme: "nord".to_owned(),
            background: Some("#11111b".to_owned()),
            score_format: ScoreFormatPreference::Override(ScoreFormat::Point5),
            sort_by: SortField::Title,
            sort_order: SortDirection::Asc,
            adaptive_cover_accent: false,
            ..AppConfig::default()
        };
        save_app_config_to(&path, &cfg).unwrap();

        let loaded = load_app_config_from(&path);
        assert_eq!(loaded, cfg);

        // Specifying sort_by without sort_order uses the field's natural default direction.
        fs::write(&path, "[library]\nsort_by = \"title\"\n").unwrap();
        let title_default = load_app_config_from(&path);
        assert_eq!(title_default.sort_by, SortField::Title);
        assert_eq!(title_default.sort_order, SortDirection::Asc);
        assert!(title_default.adaptive_cover_accent);

        // Unrecognized or missing score_format safely defaults to Auto.
        fs::write(
            &path,
            "[ui]\ntheme = \"nord\"\nscore_format = \"unknown\"\n",
        )
        .unwrap();
        let fallback = load_app_config_from(&path);
        assert_eq!(fallback.score_format, ScoreFormatPreference::Auto);
        assert_eq!(
            fallback.score_format.resolve(None),
            ScoreFormat::Point10Decimal
        );
        assert_eq!(
            fallback.score_format.resolve(Some(ScoreFormat::Point100)),
            ScoreFormat::Point100
        );

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn default_theme_is_anilist_and_curated_themes_cycle_cleanly() {
        assert_eq!(DEFAULT_THEME, "anilist");
        let anilist = ThemePalette::from_name("anilist");
        assert_eq!(anilist.background, Color::Rgb(15, 22, 30));
        assert_eq!(anilist.accent, Color::Rgb(105, 166, 198));

        let terminal = ThemePalette::from_name("terminal");
        assert_eq!(terminal.background, Color::Reset);
        assert_eq!(terminal.surface, Color::Reset);
        assert_eq!(terminal.text, Color::Reset);
        // Muted text and borders stay readable on both light and dark
        // terminal backgrounds (ANSI 7/8 are too theme-dependent).
        assert_eq!(terminal.muted, Color::Indexed(244));
        assert_eq!(terminal.border, Color::Indexed(242));
        assert_eq!(terminal.accent, Color::Cyan);
        assert_eq!(terminal.secondary, Color::Blue);
        assert_eq!(ThemePalette::from_name("transparent"), terminal);
        assert_eq!(ThemePalette::from_name("ansi"), terminal);

        assert_eq!(ThemePalette::next_theme_name("anilist"), "terminal");
        assert_eq!(
            ThemePalette::next_theme_name("terminal"),
            "catppuccin-mocha"
        );
        assert_eq!(ThemePalette::next_theme_name("dracula"), "anilist");
        assert_eq!(
            ThemePalette::display_name("terminal"),
            "Terminal (Transparent)"
        );
    }

    fn relative_luminance(color: Color) -> Option<f64> {
        let Color::Rgb(r, g, b) = color else {
            return None;
        };
        fn channel(value: u8) -> f64 {
            let value = f64::from(value) / 255.0;
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        }
        Some(0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b))
    }

    fn contrast_ratio(a: Color, b: Color) -> Option<f64> {
        let (a, b) = (relative_luminance(a)?, relative_luminance(b)?);
        let (lighter, darker) = if a > b { (a, b) } else { (b, a) };
        Some((lighter + 0.05) / (darker + 0.05))
    }

    fn hsl_saturation(color: Color) -> Option<f64> {
        let Color::Rgb(r, g, b) = color else {
            return None;
        };
        let (r, g, b) = (
            f64::from(r) / 255.0,
            f64::from(g) / 255.0,
            f64::from(b) / 255.0,
        );
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let d = max - min;
        if d <= f64::EPSILON {
            return Some(0.0);
        }
        let l = (max + min) / 2.0;
        let s = if l > 0.5 {
            d / (2.0 - max - min)
        } else {
            d / (max + min)
        };
        Some(s)
    }

    #[test]
    fn palettes_are_readable_and_semantically_distinct() {
        const THEMES: &[&str] = &[
            "anilist",
            "catppuccin-mocha",
            "tokyo-night",
            "nord",
            "gruvbox",
            "dracula",
        ];
        let fallback = ThemePalette::from_name("__unknown__");

        for &theme in THEMES {
            let palette = ThemePalette::from_name(theme);
            if theme != DEFAULT_THEME {
                assert_ne!(
                    palette, fallback,
                    "{theme}: unknown key fell back to AniList"
                );
            }

            let contrast = |a: Color, b: Color| contrast_ratio(a, b).expect("RGB palette");
            // WCAG AA: normal text needs 4.5:1 and UI/semantic accents 3:1.
            assert!(
                contrast(palette.text, palette.background) >= 4.5,
                "{theme}: text is too dim"
            );
            assert!(
                contrast(palette.muted, palette.background) >= 4.0,
                "{theme}: muted text is too dim"
            );
            assert!(
                contrast(palette.muted, palette.surface) >= 3.0,
                "{theme}: muted text disappears on the panel surface"
            );
            // The accent doubles as the selection background, so the
            // background color must stay readable when drawn on top of it.
            assert!(
                contrast(palette.background, palette.accent) >= 3.0,
                "{theme}: selection text is too dim"
            );
            for (role, color) in [
                ("secondary", palette.secondary),
                ("success", palette.success),
                ("warning", palette.warning),
                ("error", palette.error),
            ] {
                assert!(
                    contrast(color, palette.background) >= 3.0,
                    "{theme}: {role} is too dim"
                );
            }

            // A panel that matches the background disappears, and a border
            // that merges into either surface stops separating regions.
            assert!(
                contrast(palette.surface, palette.background) >= 1.05,
                "{theme}: surface does not stand out from the background"
            );
            assert_ne!(
                palette.surface, palette.background,
                "{theme}: surface matches background"
            );
            assert_ne!(
                palette.border, palette.background,
                "{theme}: border matches background"
            );
            assert_ne!(
                palette.border, palette.surface,
                "{theme}: border matches surface"
            );
            assert!(
                contrast(palette.border, palette.background) >= 1.35,
                "{theme}: border is invisible"
            );

            // Semantic roles must be distinguishable from each other and
            // from the primary accent - otherwise status color is ambiguous.
            assert_ne!(
                palette.muted, palette.text,
                "{theme}: muted duplicates text"
            );
            assert_ne!(
                palette.accent, palette.secondary,
                "{theme}: accent duplicates secondary"
            );
            assert_ne!(
                palette.accent, palette.error,
                "{theme}: accent duplicates error"
            );
            assert_ne!(
                palette.success, palette.warning,
                "{theme}: success duplicates warning"
            );
            assert_ne!(
                palette.warning, palette.error,
                "{theme}: warning duplicates error"
            );

            // Keep TUI palettes calm and cohesive rather than neon/oversaturated.
            for (role, color) in [
                ("background", palette.background),
                ("surface", palette.surface),
                ("text", palette.text),
                ("muted", palette.muted),
                ("accent", palette.accent),
                ("secondary", palette.secondary),
                ("success", palette.success),
                ("warning", palette.warning),
                ("error", palette.error),
                ("border", palette.border),
            ] {
                let sat = hsl_saturation(color).expect("RGB palette");
                assert!(
                    sat <= 0.50,
                    "{theme}: {role} saturation is too high ({:.1}%)",
                    sat * 100.0
                );
            }
        }
    }

    #[test]
    fn default_config_template_parses_to_default_with_zero_warnings() {
        let dir = unique_temp_dir("template_defaults");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        fs::write(&path, DEFAULT_CONFIG_TEMPLATE).unwrap();

        let (cfg, warnings) = load_app_config_with_warnings_from(&path);
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
        assert_eq!(cfg, AppConfig::default());

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn comment_preserving_save_updates_mutable_keys_without_clobbering_declarative_sections() {
        let dir = unique_temp_dir("comment_preserve");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let original = r##"# My personal anits config
[ui]
theme = "anilist"
# keep this comment!
score_format = "auto"
adaptive_cover_accent = true

[ui.colors]
accent = "#89b4fa" # custom accent stays intact

[layout]
sidebar = "left"
sidebar_width = 30
details_position = "bottom"
details_ratio = 40
compact_width = 80
border_style = "thick"

[library]
default_media = "manga"
default_status = "planning"
sort_by = "title"
columns = ["title", "score", "progress", "notes"]

[library.column_widths]
notes = 22

[browse]
default_view = "list"
default_section = "popular"
hide_in_library = true
columns = ["title", "popularity", "year"]
"##;
        fs::write(&path, original).unwrap();

        let (mut cfg, warnings) = load_app_config_with_warnings_from(&path);
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
        assert_eq!(cfg.sort_by, SortField::Title);
        assert_eq!(cfg.layout.sidebar, SidebarPlacement::Left);
        assert_eq!(cfg.library.default_media, MediaType::Manga);

        cfg.theme = "tokyo-night".to_owned();
        cfg.score_format = ScoreFormatPreference::Override(ScoreFormat::Point100);
        cfg.adaptive_cover_accent = false;
        cfg.sort_by = SortField::Score;
        cfg.sort_order = SortDirection::Desc;
        save_app_config_to(&path, &cfg).unwrap();

        let saved_text = fs::read_to_string(&path).unwrap();
        assert!(saved_text.contains("# My personal anits config"));
        assert!(saved_text.contains("# keep this comment!"));
        assert!(saved_text.contains("# custom accent stays intact"));
        assert!(saved_text.contains("sidebar = \"left\""));
        assert!(saved_text.contains("columns = [\"title\", \"score\", \"progress\", \"notes\"]"));

        let (reloaded, reload_warnings) = load_app_config_with_warnings_from(&path);
        assert!(
            reload_warnings.is_empty(),
            "unexpected reload warnings: {reload_warnings:?}"
        );
        assert_eq!(reloaded, cfg);

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn tolerant_per_field_parsing_reports_warnings_and_preserves_valid_fields() {
        let dir = unique_temp_dir("tolerant_parse");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        fs::write(
            &path,
            r##"
unknown_top = true

[ui]
theme = "nord"
background = "not-a-color"
adaptive_cover_accent = "yes"

[ui.colors]
accent = "#aabbcc"
border = "badcolor"

[layout]
sidebar = "middle"
sidebar_width = 999
details_ratio = 5
compact_width = 200
border_style = "double"

[library]
columns = ["progress", "bogus_col", "notes"]

[library.column_widths]
notes = 100
badcol = 12
"##,
        )
        .unwrap();

        let (cfg, warnings) = load_app_config_with_warnings_from(&path);
        assert!(!warnings.is_empty());
        // Valid fields survive despite invalid peers.
        assert_eq!(cfg.theme, "nord");
        assert!(cfg.background.is_none());
        assert!(cfg.adaptive_cover_accent);
        assert_eq!(cfg.colors.accent, Some(Color::Rgb(0xaa, 0xbb, 0xcc)));
        assert!(cfg.colors.border.is_none());
        assert_eq!(cfg.layout.sidebar, SidebarPlacement::Right);
        assert_eq!(cfg.layout.sidebar_width, 40); // clamped
        assert_eq!(cfg.layout.details_ratio, 25); // clamped
        assert_eq!(cfg.layout.compact_width, 160); // clamped
        assert_eq!(cfg.layout.border_style, BorderStyleConfig::Double);
        // Title was auto-prepended and invalid column skipped.
        assert_eq!(
            cfg.library.columns,
            vec![
                LibraryColumn::Title,
                LibraryColumn::Progress,
                LibraryColumn::Notes
            ]
        );
        assert_eq!(
            cfg.library.column_widths[LibraryColumn::Notes.index()],
            Some(40)
        );

        let palette = ThemePalette::from_config(&cfg);
        assert_eq!(palette.accent, Color::Rgb(0xaa, 0xbb, 0xcc));

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn keybinding_parse_and_match_cases() {
        let parse_cases = [
            ("q", Some(KeyBinding::char('q'))),
            ("  + ", Some(KeyBinding::char('+'))),
            ("R", Some(KeyBinding::char('R'))),
            ("shift+r", Some(KeyBinding::char('R'))),
            ("ctrl+D", Some(KeyBinding::ctrl('d'))),
            ("control+a", Some(KeyBinding::ctrl('a'))),
            (
                "alt+x",
                Some(KeyBinding::new(KeyCode::Char('x'), KeyModifiers::ALT)),
            ),
            ("shift+tab", Some(KeyBinding::key(KeyCode::BackTab))),
            ("backtab", Some(KeyBinding::key(KeyCode::BackTab))),
            ("pgdn", Some(KeyBinding::key(KeyCode::PageDown))),
            ("pgup", Some(KeyBinding::key(KeyCode::PageUp))),
            ("space", Some(KeyBinding::char(' '))),
            ("enter", Some(KeyBinding::key(KeyCode::Enter))),
            ("esc", Some(KeyBinding::key(KeyCode::Esc))),
            ("", None),
            ("   ", None),
            ("ctrl+", None),
            ("bogus_key", None),
        ];
        for (input, expected) in parse_cases {
            assert_eq!(KeyBinding::parse(input), expected, "input: {input:?}");
        }

        // Shift modifier on Char/BackTab is normalized, while Ctrl/Alt must match exactly.
        let match_cases = [
            (
                KeyBinding::char('R'),
                KeyEvent::new(KeyCode::Char('R'), KeyModifiers::SHIFT),
                true,
            ),
            (
                KeyBinding::char('R'),
                KeyEvent::new(KeyCode::Char('R'), KeyModifiers::NONE),
                true,
            ),
            (
                KeyBinding::char('q'),
                KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL),
                false,
            ),
            (
                KeyBinding::ctrl('d'),
                KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL),
                true,
            ),
            (
                KeyBinding::ctrl('d'),
                KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE),
                false,
            ),
            (
                KeyBinding::key(KeyCode::BackTab),
                KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT),
                true,
            ),
        ];
        for (binding, event, expected) in match_cases {
            assert_eq!(
                binding.matches(event),
                expected,
                "binding={binding:?} event={event:?}"
            );
        }
    }

    #[test]
    fn keymap_toml_warnings_preservation_and_roundtrip() {
        let dir = unique_temp_dir("keymap_cfg");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        fs::write(
            &path,
            r##"# Keep this keymap comment
[ui]
theme = "anilist"

[keys]
quit = "x"
help = ["?", "ctrl+h", "?"]
progress_inc = ["p", "invalid_key"]
rate = ["not_a_key"]
unknown_action = "z"
"##,
        )
        .unwrap();

        let (mut cfg, warnings) = load_app_config_with_warnings_from(&path);
        assert_eq!(cfg.keys.quit, vec![KeyBinding::char('x')]);
        // Duplicate "?" is deduplicated while preserving order.
        assert_eq!(
            cfg.keys.help,
            vec![KeyBinding::char('?'), KeyBinding::ctrl('h')]
        );
        assert_eq!(cfg.keys.progress_inc, vec![KeyBinding::char('p')]);
        // All-invalid list falls back to default binding.
        assert_eq!(cfg.keys.rate, KeymapConfig::default().rate);
        assert!(warnings.iter().any(|w| w.contains("invalid_key")));
        assert!(warnings.iter().any(|w| w.contains("not_a_key")));
        assert!(warnings.iter().any(|w| w.contains("unknown_action")));

        // In-place save preserves [keys] and comments untouched.
        cfg.theme = "nord".to_owned();
        save_app_config_to(&path, &cfg).unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        assert!(saved.contains("# Keep this keymap comment"));
        assert!(saved.contains("quit = \"x\""));

        // Fresh-file save roundtrips custom [keys] cleanly with zero warnings.
        let fresh_path = dir.join("fresh.toml");
        save_app_config_to(&fresh_path, &cfg).unwrap();
        let (reloaded, reload_warnings) = load_app_config_with_warnings_from(&fresh_path);
        assert!(
            reload_warnings.is_empty(),
            "unexpected warnings: {reload_warnings:?}"
        );
        assert_eq!(reloaded.keys, cfg.keys);

        let _ = fs::remove_dir_all(dir);
    }
}
