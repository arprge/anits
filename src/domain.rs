//! Type-driven domain models for AniList library entries and local filtering.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::fmt;
use std::num::{NonZeroU8, NonZeroU32};

use rkyv::{Archive, Deserialize as RkyvDeserialize, Serialize as RkyvSerialize};
use serde::{Deserialize, Serialize};

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    Archive,
    RkyvSerialize,
    RkyvDeserialize,
)]
#[serde(transparent)]
pub struct MediaId(pub NonZeroU32);

impl MediaId {
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0.get()
    }
}

impl fmt::Display for MediaId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    Archive,
    RkyvSerialize,
    RkyvDeserialize,
)]
#[serde(transparent)]
pub struct EntryId(pub NonZeroU32);

impl EntryId {
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0.get()
    }
}

impl fmt::Display for EntryId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    Default,
    Serialize,
    Deserialize,
    Archive,
    RkyvSerialize,
    RkyvDeserialize,
)]
pub enum MediaType {
    #[default]
    Anime,
    Manga,
}

impl MediaType {
    #[must_use]
    pub const fn graphql_value(self) -> &'static str {
        match self {
            Self::Anime => "ANIME",
            Self::Manga => "MANGA",
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Anime => "Anime",
            Self::Manga => "Manga",
        }
    }

    #[must_use]
    pub const fn toggle(self) -> Self {
        match self {
            Self::Anime => Self::Manga,
            Self::Manga => Self::Anime,
        }
    }

    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::Anime => 0,
            Self::Manga => 1,
        }
    }

    #[must_use]
    pub const fn progress_unit_short(self) -> &'static str {
        match self {
            Self::Anime => "Ep",
            Self::Manga => "Ch",
        }
    }

    #[must_use]
    pub const fn progress_unit_plural(self) -> &'static str {
        match self {
            Self::Anime => "Episodes",
            Self::Manga => "Chapters",
        }
    }

    #[must_use]
    pub const fn noun_plural(self) -> &'static str {
        match self {
            Self::Anime => "anime",
            Self::Manga => "manga",
        }
    }

    #[must_use]
    pub const fn unit_short_lower(self) -> &'static str {
        match self {
            Self::Anime => "ep",
            Self::Manga => "ch",
        }
    }

    #[must_use]
    pub const fn config_key(self) -> &'static str {
        match self {
            Self::Anime => "anime",
            Self::Manga => "manga",
        }
    }

    #[must_use]
    pub fn from_config_key(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "anime" => Some(Self::Anime),
            "manga" => Some(Self::Manga),
            _ => None,
        }
    }
}

impl fmt::Display for MediaType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    Archive,
    RkyvSerialize,
    RkyvDeserialize,
)]
pub enum LibraryStatus {
    #[serde(rename = "CURRENT")]
    Watching,
    #[serde(rename = "PLANNING")]
    Planning,
    #[serde(rename = "COMPLETED")]
    Completed,
    #[serde(rename = "DROPPED")]
    Dropped,
    #[serde(rename = "PAUSED")]
    Paused,
    #[serde(rename = "REPEATING")]
    Repeating,
}

impl LibraryStatus {
    pub const ALL: [Self; 6] = [
        Self::Watching,
        Self::Planning,
        Self::Completed,
        Self::Dropped,
        Self::Paused,
        Self::Repeating,
    ];

    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::Watching => 0,
            Self::Planning => 1,
            Self::Completed => 2,
            Self::Dropped => 3,
            Self::Paused => 4,
            Self::Repeating => 5,
        }
    }

    #[must_use]
    pub const fn from_index(idx: usize) -> Option<Self> {
        match idx {
            0 => Some(Self::Watching),
            1 => Some(Self::Planning),
            2 => Some(Self::Completed),
            3 => Some(Self::Dropped),
            4 => Some(Self::Paused),
            5 => Some(Self::Repeating),
            _ => None,
        }
    }

    #[must_use]
    pub const fn label_for(self, media_type: MediaType) -> &'static str {
        match (self, media_type) {
            (Self::Watching, MediaType::Anime) => "Watching",
            (Self::Watching, MediaType::Manga) => "Reading",
            (Self::Planning, _) => "Planning",
            (Self::Completed, _) => "Completed",
            (Self::Dropped, _) => "Dropped",
            (Self::Paused, _) => "Paused",
            (Self::Repeating, _) => "Repeating",
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        self.label_for(MediaType::Anime)
    }

    #[must_use]
    pub const fn config_key(self) -> &'static str {
        match self {
            Self::Watching => "watching",
            Self::Planning => "planning",
            Self::Completed => "completed",
            Self::Dropped => "dropped",
            Self::Paused => "paused",
            Self::Repeating => "repeating",
        }
    }

    #[must_use]
    pub fn from_config_key(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "watching" | "current" | "reading" => Some(Self::Watching),
            "planning" | "plan" => Some(Self::Planning),
            "completed" | "complete" => Some(Self::Completed),
            "dropped" => Some(Self::Dropped),
            "paused" | "hold" | "on-hold" | "on_hold" => Some(Self::Paused),
            "repeating" | "rewatching" | "rereading" => Some(Self::Repeating),
            _ => None,
        }
    }
}

impl fmt::Display for LibraryStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// Normalized AniList score on the `1..=100` internal scale (`None` represents unrated / `0`).
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
    Archive,
    RkyvSerialize,
    RkyvDeserialize,
)]
#[serde(transparent)]
pub struct ScoreRaw(NonZeroU8);

impl ScoreRaw {
    #[must_use]
    pub const fn new(raw: u8) -> Option<Self> {
        if raw >= 1 && raw <= 100 {
            match NonZeroU8::new(raw) {
                Some(nz) => Some(Self(nz)),
                None => None,
            }
        } else {
            None
        }
    }

    /// Converts a `score(format: POINT_100)` value from AniList (`0` or out-of-range maps to `None`).
    #[must_use]
    pub fn from_api_raw(raw: f64) -> Option<Self> {
        if !raw.is_finite() {
            return None;
        }
        let rounded = raw.round();
        if !(1.0..=100.0).contains(&rounded) {
            return None;
        }
        Self::new(rounded as u8)
    }

    #[must_use]
    pub const fn get(self) -> u8 {
        self.0.get()
    }
}

impl fmt::Display for ScoreRaw {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    Default,
    Serialize,
    Deserialize,
    Archive,
    RkyvSerialize,
    RkyvDeserialize,
)]
pub enum ScoreFormat {
    #[default]
    #[serde(rename = "POINT_10_DECIMAL")]
    Point10Decimal,
    #[serde(rename = "POINT_100")]
    Point100,
    #[serde(rename = "POINT_10")]
    Point10,
    #[serde(rename = "POINT_5")]
    Point5,
    #[serde(rename = "POINT_3")]
    Point3,
}

impl ScoreFormat {
    pub const ALL: [Self; 5] = [
        Self::Point10Decimal,
        Self::Point100,
        Self::Point10,
        Self::Point5,
        Self::Point3,
    ];

    #[must_use]
    pub const fn config_key(self) -> &'static str {
        match self {
            Self::Point10Decimal => "point-10-decimal",
            Self::Point100 => "point-100",
            Self::Point10 => "point-10",
            Self::Point5 => "point-5",
            Self::Point3 => "point-3",
        }
    }

    #[must_use]
    pub fn from_config_key(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "point-10-decimal" | "point_10_decimal" | "decimal" | "10.0" => {
                Some(Self::Point10Decimal)
            },
            "point-100" | "point_100" | "100" => Some(Self::Point100),
            "point-10" | "point_10" | "10" => Some(Self::Point10),
            "point-5" | "point_5" | "5" | "stars" => Some(Self::Point5),
            "point-3" | "point_3" | "3" | "smiley" => Some(Self::Point3),
            _ => None,
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Point10Decimal => "10.0 Decimal (9.8/10)",
            Self::Point100 => "100 Point (98/100)",
            Self::Point10 => "10 Point (9/10)",
            Self::Point5 => "5 Star (4★)",
            Self::Point3 => "3 Point (:))",
        }
    }

    #[must_use]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Point10Decimal => "9.8/10",
            Self::Point100 => "100pt",
            Self::Point10 => "10pt",
            Self::Point5 => "5★",
            Self::Point3 => "3pt",
        }
    }

    #[must_use]
    pub const fn uses_choice_picker(self) -> bool {
        matches!(self, Self::Point3 | Self::Point5)
    }

    #[must_use]
    pub const fn raw_to_point10(raw: ScoreRaw) -> u8 {
        let rounded = (raw.get() as u16 + 5) / 10;
        if rounded < 1 {
            1
        } else if rounded > 10 {
            10
        } else {
            rounded as u8
        }
    }

    /// Converts a `1..=100` score into a `1..=5` star rating using AniList's buckets.
    #[must_use]
    pub const fn raw_to_point5(raw: ScoreRaw) -> u8 {
        match raw.get() {
            1..=19 => 1,
            20..=39 => 2,
            40..=59 => 3,
            60..=79 => 4,
            _ => 5,
        }
    }

    /// Converts a `1..=5` star rating into AniList's canonical `scoreRaw` target.
    #[must_use]
    pub const fn point5_to_raw(stars: u8) -> Option<ScoreRaw> {
        match stars {
            1 => ScoreRaw::new(10),
            2 => ScoreRaw::new(30),
            3 => ScoreRaw::new(50),
            4 => ScoreRaw::new(70),
            5 => ScoreRaw::new(90),
            _ => None,
        }
    }

    #[must_use]
    pub fn format_table(self, score: Option<ScoreRaw>) -> Cow<'static, str> {
        let Some(raw) = score else {
            return Cow::Borrowed("·");
        };
        match self {
            Self::Point10Decimal => Cow::Owned(format!("{:.1}", f64::from(raw.get()) / 10.0)),
            Self::Point100 => Cow::Owned(raw.get().to_string()),
            Self::Point10 => Cow::Owned(Self::raw_to_point10(raw).to_string()),
            Self::Point5 => Cow::Owned(format!("{}★", Self::raw_to_point5(raw))),
            Self::Point3 => Cow::Borrowed(Point3Score::from_score_raw(raw).face()),
        }
    }

    #[must_use]
    pub fn format_badge(self, score: Option<ScoreRaw>) -> Cow<'static, str> {
        let Some(raw) = score else {
            return Cow::Borrowed("Rate");
        };
        match self {
            Self::Point10Decimal => Cow::Owned(format!("{:.1}/10", f64::from(raw.get()) / 10.0)),
            Self::Point100 => Cow::Owned(format!("{}/100", raw.get())),
            Self::Point10 => Cow::Owned(format!("{}/10", Self::raw_to_point10(raw))),
            Self::Point5 => Cow::Owned(format!("{}/5 ★", Self::raw_to_point5(raw))),
            Self::Point3 => Cow::Borrowed(Point3Score::from_score_raw(raw).face()),
        }
    }

    #[must_use]
    pub fn format_input_initial(self, score: Option<ScoreRaw>) -> String {
        let Some(raw) = score else {
            return String::new();
        };
        match self {
            Self::Point10Decimal => format!("{:.1}", f64::from(raw.get()) / 10.0),
            Self::Point100 => raw.get().to_string(),
            Self::Point10 => Self::raw_to_point10(raw).to_string(),
            Self::Point5 => Self::raw_to_point5(raw).to_string(),
            Self::Point3 => Point3Score::from_score_raw(raw).as_u8().to_string(),
        }
    }

    #[must_use]
    pub fn step_raw(self, current: Option<ScoreRaw>, delta_steps: i8) -> Option<ScoreRaw> {
        let step = i16::from(delta_steps);
        match self {
            Self::Point10Decimal | Self::Point100 => {
                let cur = current.map_or(0i16, |r| i16::from(r.get()));
                let next = (cur + step).clamp(0, 100) as u8;
                ScoreRaw::new(next)
            },
            Self::Point10 => {
                let cur = current.map_or(0i16, |r| i16::from(Self::raw_to_point10(r)));
                let next = (cur + step).clamp(0, 10) as u8;
                ScoreRaw::new(next.saturating_mul(10))
            },
            Self::Point5 => {
                let cur = current.map_or(0i16, |r| i16::from(Self::raw_to_point5(r)));
                let next = (cur + step).clamp(0, 5) as u8;
                Self::point5_to_raw(next)
            },
            Self::Point3 => {
                let cur =
                    current.map_or(0i16, |r| i16::from(Point3Score::from_score_raw(r).as_u8()));
                let next = (cur + step).clamp(0, 3) as u8;
                match next {
                    1 => Some(Point3Score::Sad.as_score_raw()),
                    2 => Some(Point3Score::Neutral.as_score_raw()),
                    3 => Some(Point3Score::Happy.as_score_raw()),
                    _ => None,
                }
            },
        }
    }

    pub fn parse_input(self, raw_input: &str) -> Result<ScoreUpdate, &'static str> {
        let s = raw_input.trim();
        if s.is_empty() {
            return Ok(ScoreUpdate::Clear);
        }

        match self {
            Self::Point10Decimal => {
                let val: f64 = s
                    .parse()
                    .map_err(|_| "Enter a score between 0.0 and 10.0")?;
                if !val.is_finite() || !(0.0..=10.0).contains(&val) {
                    return Err("Score must be between 0.0 and 10.0");
                }
                let scaled = (val * 10.0).round() as u8;
                match ScoreRaw::new(scaled) {
                    Some(raw) => Ok(ScoreUpdate::Set(raw)),
                    None => Ok(ScoreUpdate::Clear),
                }
            },
            Self::Point100 => {
                let val: u16 = s
                    .parse()
                    .map_err(|_| "Enter a whole number between 0 and 100")?;
                if val > 100 {
                    return Err("Score must be between 0 and 100");
                }
                match ScoreRaw::new(val as u8) {
                    Some(raw) => Ok(ScoreUpdate::Set(raw)),
                    None => Ok(ScoreUpdate::Clear),
                }
            },
            Self::Point10 => {
                let val: u16 = s
                    .parse()
                    .map_err(|_| "Enter a whole number between 0 and 10")?;
                if val > 10 {
                    return Err("Score must be between 0 and 10");
                }
                match ScoreRaw::new((val as u8).saturating_mul(10)) {
                    Some(raw) => Ok(ScoreUpdate::Set(raw)),
                    None => Ok(ScoreUpdate::Clear),
                }
            },
            Self::Point5 => {
                let val: u8 = s
                    .parse()
                    .map_err(|_| "Enter a star rating between 0 and 5")?;
                if val > 5 {
                    return Err("Score must be between 0 and 5");
                }
                match Self::point5_to_raw(val) {
                    Some(raw) => Ok(ScoreUpdate::Set(raw)),
                    None => Ok(ScoreUpdate::Clear),
                }
            },
            Self::Point3 => {
                let val: u8 = s.parse().map_err(|_| "Enter 0, 1, 2, or 3")?;
                match val {
                    0 => Ok(ScoreUpdate::Clear),
                    1 => Ok(ScoreUpdate::Set(Point3Score::Sad.as_score_raw())),
                    2 => Ok(ScoreUpdate::Set(Point3Score::Neutral.as_score_raw())),
                    3 => Ok(ScoreUpdate::Set(Point3Score::Happy.as_score_raw())),
                    _ => Err("Enter 0, 1, 2, or 3"),
                }
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Point3Score {
    Sad = 1,
    Neutral = 2,
    Happy = 3,
}

impl Point3Score {
    pub const ALL: [Self; 3] = [Self::Happy, Self::Neutral, Self::Sad];

    #[must_use]
    pub const fn from_score_raw(raw: ScoreRaw) -> Self {
        match raw.get() {
            1..=47 => Self::Sad,
            48..=72 => Self::Neutral,
            _ => Self::Happy,
        }
    }

    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Normalized `1..=100` [`ScoreRaw`] expected by `SaveMediaListEntry(scoreRaw: ...)`.
    #[must_use]
    pub const fn as_score_raw(self) -> ScoreRaw {
        let raw = match self {
            Self::Sad => 35,
            Self::Neutral => 60,
            Self::Happy => 85,
        };
        match ScoreRaw::new(raw) {
            Some(s) => s,
            None => unreachable!(),
        }
    }

    #[must_use]
    pub const fn face(self) -> &'static str {
        match self {
            Self::Sad => ":(",
            Self::Neutral => ":|",
            Self::Happy => ":)",
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Sad => ":(  Disliked",
            Self::Neutral => ":|  Neutral",
            Self::Happy => ":)  Liked",
        }
    }
}

impl fmt::Display for Point3Score {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.face())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScoreUpdate {
    Clear,
    Set(ScoreRaw),
}

impl ScoreUpdate {
    #[must_use]
    pub const fn to_score_raw(self) -> u8 {
        match self {
            Self::Clear => 0,
            Self::Set(score) => score.get(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum SortDirection {
    Asc,
    #[default]
    Desc,
}

impl SortDirection {
    #[must_use]
    pub const fn toggle(self) -> Self {
        match self {
            Self::Asc => Self::Desc,
            Self::Desc => Self::Asc,
        }
    }

    #[must_use]
    pub const fn arrow(self) -> &'static str {
        match self {
            Self::Asc => "↑",
            Self::Desc => "↓",
        }
    }

    #[must_use]
    pub const fn config_key(self) -> &'static str {
        match self {
            Self::Asc => "asc",
            Self::Desc => "desc",
        }
    }

    #[must_use]
    pub fn from_config_key(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "asc" | "ascending" => Some(Self::Asc),
            "desc" | "descending" => Some(Self::Desc),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum SortField {
    #[default]
    Updated,
    Title,
    Score,
    AverageScore,
    Progress,
    /// Unwatched aired episodes for currently airing (`RELEASING`) anime.
    Unwatched,
}

impl SortField {
    pub const ALL: [Self; 6] = [
        Self::Updated,
        Self::Title,
        Self::Score,
        Self::AverageScore,
        Self::Progress,
        Self::Unwatched,
    ];

    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::Updated => 0,
            Self::Title => 1,
            Self::Score => 2,
            Self::AverageScore => 3,
            Self::Progress => 4,
            Self::Unwatched => 5,
        }
    }

    #[must_use]
    pub const fn from_index(idx: usize) -> Option<Self> {
        match idx {
            0 => Some(Self::Updated),
            1 => Some(Self::Title),
            2 => Some(Self::Score),
            3 => Some(Self::AverageScore),
            4 => Some(Self::Progress),
            5 => Some(Self::Unwatched),
            _ => None,
        }
    }

    #[must_use]
    pub const fn default_direction(self) -> SortDirection {
        match self {
            Self::Title => SortDirection::Asc,
            Self::Updated | Self::Score | Self::AverageScore | Self::Progress | Self::Unwatched => {
                SortDirection::Desc
            },
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Updated => "Recently Updated",
            Self::Title => "Title",
            Self::Score => "My Rating",
            Self::AverageScore => "Average Score",
            Self::Progress => "Episode Progress",
            Self::Unwatched => "Unwatched Episodes",
        }
    }

    #[must_use]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Updated => "Updated",
            Self::Title => "Title",
            Self::Score => "Rating",
            Self::AverageScore => "Avg",
            Self::Progress => "Progress",
            Self::Unwatched => "Unwatched",
        }
    }

    #[must_use]
    pub const fn config_key(self) -> &'static str {
        match self {
            Self::Updated => "updated",
            Self::Title => "title",
            Self::Score => "score",
            Self::AverageScore => "average-score",
            Self::Progress => "progress",
            Self::Unwatched => "unwatched",
        }
    }

    #[must_use]
    pub fn from_config_key(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "updated" | "default" | "recent" => Some(Self::Updated),
            "title" | "name" | "alphabetical" => Some(Self::Title),
            "score" | "rating" => Some(Self::Score),
            "average-score" | "average_score" | "avg" | "average" => Some(Self::AverageScore),
            "progress" | "episodes" => Some(Self::Progress),
            "unwatched" | "behind" => Some(Self::Unwatched),
            _ => None,
        }
    }

    /// Unrated / missing scores (`None`) and caught-up / finished titles under
    /// [`SortField::Unwatched`] are always placed after present values.
    #[must_use]
    pub fn compare_items(self, a: &AnimeItem, b: &AnimeItem, direction: SortDirection) -> Ordering {
        self.compare_items_at(a, b, direction, 0)
    }

    /// Compares two [`AnimeItem`] entries at Unix timestamp `now_unix`.
    #[must_use]
    pub fn compare_items_at(
        self,
        a: &AnimeItem,
        b: &AnimeItem,
        direction: SortDirection,
        now_unix: u64,
    ) -> Ordering {
        let title_tiebreak = || {
            cmp_case_insensitive(&a.title, &b.title)
                .then_with(|| a.title.cmp(&b.title))
                .then_with(|| a.id.get().cmp(&b.id.get()))
        };

        match self {
            Self::Updated => title_tiebreak(),
            Self::Title => {
                let ord =
                    cmp_case_insensitive(&a.title, &b.title).then_with(|| a.title.cmp(&b.title));
                let directed = match direction {
                    SortDirection::Asc => ord,
                    SortDirection::Desc => ord.reverse(),
                };
                directed.then_with(|| a.id.get().cmp(&b.id.get()))
            },
            Self::Score => compare_optional_none_last(a.entry.score, b.entry.score, direction)
                .then_with(title_tiebreak),
            Self::AverageScore => {
                compare_optional_none_last(a.average_score, b.average_score, direction)
                    .then_with(title_tiebreak)
            },
            Self::Progress => {
                let ord = a.entry.progress.cmp(&b.entry.progress);
                let directed = match direction {
                    SortDirection::Asc => ord,
                    SortDirection::Desc => ord.reverse(),
                };
                directed.then_with(title_tiebreak)
            },
            Self::Unwatched => compare_optional_none_last(
                a.episodes_behind(now_unix),
                b.episodes_behind(now_unix),
                direction,
            )
            .then_with(title_tiebreak),
        }
    }
}

fn compare_optional_none_last<T: Ord>(
    a: Option<T>,
    b: Option<T>,
    direction: SortDirection,
) -> Ordering {
    match (a, b) {
        (Some(va), Some(vb)) => match direction {
            SortDirection::Asc => va.cmp(&vb),
            SortDirection::Desc => vb.cmp(&va),
        },
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

fn cmp_case_insensitive(a: &str, b: &str) -> Ordering {
    if a.is_ascii() && b.is_ascii() {
        for (ba, bb) in a.bytes().zip(b.bytes()) {
            let ord = ba.to_ascii_lowercase().cmp(&bb.to_ascii_lowercase());
            if ord != Ordering::Equal {
                return ord;
            }
        }
        return a.len().cmp(&b.len());
    }

    let mut ca = a.chars().flat_map(char::to_lowercase);
    let mut cb = b.chars().flat_map(char::to_lowercase);
    loop {
        match (ca.next(), cb.next()) {
            (Some(la), Some(lb)) => {
                let ord = la.cmp(&lb);
                if ord != Ordering::Equal {
                    return ord;
                }
            },
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
        }
    }
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    Archive,
    RkyvSerialize,
    RkyvDeserialize,
)]
pub struct LibraryEntry {
    pub id: Option<EntryId>,
    pub status: LibraryStatus,
    pub progress: u32,
    pub score: Option<ScoreRaw>,
}

/// Next scheduled episode airing information from AniList (`Media.nextAiringEpisode`).
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    Archive,
    RkyvSerialize,
    RkyvDeserialize,
)]
pub struct NextAiringEpisode {
    /// 1-indexed episode number of the next episode scheduled to air.
    pub episode: NonZeroU32,
    /// Unix timestamp (seconds since epoch) when `episode` airs.
    pub airing_at: u64,
}

impl NextAiringEpisode {
    /// Constructs a [`NextAiringEpisode`] when `episode` is non-zero.
    #[must_use]
    pub const fn new(episode: u32, airing_at: u64) -> Option<Self> {
        match NonZeroU32::new(episode) {
            Some(ep) => Some(Self {
                episode: ep,
                airing_at,
            }),
            None => None,
        }
    }

    /// Formats the remaining time until `airing_at` as a compact label (e.g. `2d 5h`, `3h 15m`, `12m`),
    /// or `None` if `airing_at` has already passed.
    #[must_use]
    pub fn countdown_display(self, now_unix: u64) -> Option<String> {
        let remaining = self.airing_at.checked_sub(now_unix)?;
        if remaining == 0 {
            return None;
        }
        let days = remaining / 86_400;
        let hours = (remaining % 86_400) / 3_600;
        let mins = (remaining % 3_600) / 60;
        if days > 0 {
            if hours > 0 {
                Some(format!("{days}d {hours}h"))
            } else {
                Some(format!("{days}d"))
            }
        } else if hours > 0 {
            if mins > 0 {
                Some(format!("{hours}h {mins}m"))
            } else {
                Some(format!("{hours}h"))
            }
        } else {
            Some(format!("{}m", mins.max(1)))
        }
    }
}
#[derive(
    Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Archive, RkyvSerialize, RkyvDeserialize,
)]
pub struct AnimeItem {
    pub id: MediaId,
    pub title: String,
    #[serde(default)]
    pub alt_title: Option<String>,
    pub episodes: Option<u32>,
    pub release_status: String,
    #[serde(default)]
    pub next_airing: Option<NextAiringEpisode>,
    pub average_score: Option<u8>,
    pub genres: Vec<String>,
    pub description_text: String,
    pub cover_url: Option<String>,
    pub site_url: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    pub entry: LibraryEntry,
    #[serde(skip)]
    search_haystack: String,
}

impl AnimeItem {
    #[allow(
        clippy::too_many_arguments,
        reason = "constructor initializes all normalized fields and precomputes the search index"
    )]
    #[must_use]
    pub fn new(
        id: MediaId,
        title: String,
        alt_title: Option<String>,
        episodes: Option<u32>,
        release_status: String,
        average_score: Option<u8>,
        genres: Vec<String>,
        description_text: String,
        cover_url: Option<String>,
        site_url: Option<String>,
        entry: LibraryEntry,
    ) -> Self {
        let mut item = Self {
            id,
            title,
            alt_title,
            episodes,
            release_status,
            next_airing: None,
            average_score,
            genres,
            description_text,
            cover_url,
            site_url,
            notes: None,
            entry,
            search_haystack: String::new(),
        };
        item.rebuild_search_index();
        item
    }

    /// Attaches next-airing schedule metadata to this [`AnimeItem`].
    #[must_use]
    pub const fn with_next_airing(mut self, next_airing: Option<NextAiringEpisode>) -> Self {
        self.next_airing = next_airing;
        self
    }

    /// Attaches personal AniList entry notes to this [`AnimeItem`].
    #[must_use]
    pub fn with_notes(mut self, notes: Option<String>) -> Self {
        self.notes = notes.map(|n| n.trim().to_owned()).filter(|n| !n.is_empty());
        self
    }

    /// Returns `true` when this anime is currently airing (`RELEASING`).
    #[must_use]
    pub fn is_releasing(&self) -> bool {
        self.release_status == "RELEASING"
    }

    /// Returns the known number of aired episodes for a currently airing (`RELEASING`)
    /// anime at `now_unix`, or `None` when not releasing or no schedule is available.
    ///
    /// Uses the cached `airing_at` timestamp to advance by the scheduled episode in real time
    /// without making additional AniList API requests.
    #[must_use]
    pub fn aired_episodes(&self, now_unix: u64) -> Option<u32> {
        if !self.is_releasing() {
            return None;
        }
        let next = self.next_airing?;
        let aired = if now_unix >= next.airing_at {
            let ep = next.episode.get();
            match self.episodes {
                Some(total) => ep.min(total),
                None => ep,
            }
        } else {
            next.episode.get().saturating_sub(1)
        };
        Some(aired)
    }

    /// Returns the number of already-aired unwatched episodes for a currently airing
    /// (`RELEASING`) anime at `now_unix`, or `None` if not releasing, schedule is missing,
    /// or the user is caught up.
    #[must_use]
    pub fn unwatched_episodes(&self, now_unix: u64) -> Option<NonZeroU32> {
        let aired = self.aired_episodes(now_unix)?;
        NonZeroU32::new(aired.saturating_sub(self.entry.progress))
    }

    /// Returns the number of episodes behind to surface in the UI: only for currently
    /// airing (`RELEASING`) anime in active lists (`Watching`, `Paused`, `Repeating`)
    /// where at least one aired episode is unwatched.
    #[must_use]
    pub fn episodes_behind(&self, now_unix: u64) -> Option<NonZeroU32> {
        if !matches!(
            self.entry.status,
            LibraryStatus::Watching | LibraryStatus::Paused | LibraryStatus::Repeating
        ) {
            return None;
        }
        self.unwatched_episodes(now_unix)
    }
    pub fn rebuild_search_index(&mut self) {
        let genres_len: usize = self.genres.iter().map(|g| g.len() + 1).sum();
        let cap =
            self.title.len() + 1 + self.alt_title.as_ref().map_or(0, |a| a.len() + 1) + genres_len;
        self.search_haystack.clear();
        self.search_haystack.reserve(cap);

        push_lowercased(&self.title, &mut self.search_haystack);
        if let Some(alt) = &self.alt_title {
            self.search_haystack.push('\n');
            push_lowercased(alt, &mut self.search_haystack);
        }
        for genre in &self.genres {
            self.search_haystack.push('\n');
            push_lowercased(genre, &mut self.search_haystack);
        }
    }

    #[must_use]
    pub fn clamp_progress(&self, next: u32) -> u32 {
        match self.episodes {
            Some(total) => next.min(total),
            None => next,
        }
    }

    #[must_use]
    pub fn progress_display(&self) -> String {
        match self.episodes {
            Some(total) => format!("Ep {} / {total}", self.entry.progress),
            None => format!("Ep {} / ?", self.entry.progress),
        }
    }

    #[must_use]
    pub fn release_status_display(&self) -> Cow<'static, str> {
        format_release_status(&self.release_status)
    }

    #[must_use]
    pub fn matches_normalized(&self, lowercase_query: &str) -> bool {
        if lowercase_query.is_empty() {
            return true;
        }
        self.search_haystack.contains(lowercase_query)
    }

    #[must_use]
    pub fn matches_filter(&self, query: &str) -> bool {
        let needle = query.trim();
        if needle.is_empty() {
            return true;
        }
        let lowercase_query = needle.to_lowercase();
        self.matches_normalized(&lowercase_query)
    }
}

fn format_release_status(raw: &str) -> Cow<'static, str> {
    match raw {
        "FINISHED" => Cow::Borrowed("Finished"),
        "RELEASING" => Cow::Borrowed("Releasing"),
        "NOT_YET_RELEASED" => Cow::Borrowed("Not Yet Released"),
        "CANCELLED" => Cow::Borrowed("Cancelled"),
        "HIATUS" => Cow::Borrowed("Hiatus"),
        "UNKNOWN" | "" => Cow::Borrowed("Unknown"),
        _ => title_case_enum(raw, "Unknown"),
    }
}

fn title_case_enum(raw: &str, fallback: &'static str) -> Cow<'static, str> {
    let mut out = String::with_capacity(raw.len());
    for (idx, word) in raw.split('_').filter(|w| !w.is_empty()).enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        let mut chars = word.chars();
        if let Some(first) = chars.next() {
            for up in first.to_uppercase() {
                out.push(up);
            }
            for rest in chars {
                for low in rest.to_lowercase() {
                    out.push(low);
                }
            }
        }
    }
    if out.is_empty() {
        Cow::Borrowed(fallback)
    } else {
        Cow::Owned(out)
    }
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    Archive,
    RkyvSerialize,
    RkyvDeserialize,
)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AnimeSeason {
    Winter,
    Spring,
    Summer,
    Fall,
}

impl AnimeSeason {
    pub const ALL: [Self; 4] = [Self::Winter, Self::Spring, Self::Summer, Self::Fall];

    #[must_use]
    pub const fn graphql_value(self) -> &'static str {
        match self {
            Self::Winter => "WINTER",
            Self::Spring => "SPRING",
            Self::Summer => "SUMMER",
            Self::Fall => "FALL",
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Winter => "Winter",
            Self::Spring => "Spring",
            Self::Summer => "Summer",
            Self::Fall => "Fall",
        }
    }

    #[must_use]
    pub const fn next(self, year: i32) -> (Self, i32) {
        match self {
            Self::Winter => (Self::Spring, year),
            Self::Spring => (Self::Summer, year),
            Self::Summer => (Self::Fall, year),
            Self::Fall => (Self::Winter, year.saturating_add(1)),
        }
    }

    #[must_use]
    pub const fn prev(self, year: i32) -> (Self, i32) {
        match self {
            Self::Winter => (Self::Fall, year.saturating_sub(1)),
            Self::Spring => (Self::Winter, year),
            Self::Summer => (Self::Spring, year),
            Self::Fall => (Self::Summer, year),
        }
    }

    /// Computes the current AniList `(AnimeSeason, year)` from a UTC Unix timestamp.
    #[must_use]
    pub const fn current_from_unix(now_unix: u64) -> (Self, i32) {
        let days = (now_unix / 86_400) as i64;
        let z = days + 719_468;
        let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
        let doe = (z - era * 146_097) as u64;
        let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
        let y = (yoe as i64) + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = (y + if month <= 2 { 1 } else { 0 }) as i32;
        let season = match month {
            1..=3 => Self::Winter,
            4..=6 => Self::Spring,
            7..=9 => Self::Summer,
            _ => Self::Fall,
        };
        (season, year)
    }
}

impl fmt::Display for AnimeSeason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// Non-library media metadata returned by AniList seasonal and search queries.
#[derive(
    Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Archive, RkyvSerialize, RkyvDeserialize,
)]
pub struct CatalogMedia {
    pub id: MediaId,
    pub media_type: MediaType,
    pub title: String,
    pub alt_title: Option<String>,
    pub episodes: Option<u32>,
    pub release_status: String,
    pub format: Option<String>,
    pub season: Option<AnimeSeason>,
    pub season_year: Option<i32>,
    pub next_airing: Option<NextAiringEpisode>,
    pub average_score: Option<u8>,
    pub popularity: Option<u32>,
    pub genres: Vec<String>,
    #[serde(default)]
    pub studio: Option<String>,
    pub description_text: String,
    pub cover_url: Option<String>,
    pub site_url: Option<String>,
}

impl CatalogMedia {
    #[must_use]
    pub fn format_display(&self) -> Cow<'static, str> {
        let Some(raw) = self.format.as_deref() else {
            return Cow::Borrowed("—");
        };
        match raw {
            "TV" => Cow::Borrowed("TV"),
            "TV_SHORT" => Cow::Borrowed("TV Short"),
            "MOVIE" => Cow::Borrowed("Movie"),
            "OVA" => Cow::Borrowed("OVA"),
            "ONA" => Cow::Borrowed("ONA"),
            "SPECIAL" => Cow::Borrowed("Special"),
            "MUSIC" => Cow::Borrowed("Music"),
            "MANGA" => Cow::Borrowed("Manga"),
            "NOVEL" => Cow::Borrowed("Novel"),
            "ONE_SHOT" => Cow::Borrowed("One-shot"),
            _ => title_case_enum(raw, "—"),
        }
    }

    #[must_use]
    pub fn release_status_display(&self) -> Cow<'static, str> {
        format_release_status(&self.release_status)
    }

    #[must_use]
    pub fn to_anime_item(&self, entry: LibraryEntry) -> AnimeItem {
        AnimeItem::new(
            self.id,
            self.title.clone(),
            self.alt_title.clone(),
            self.episodes,
            self.release_status.clone(),
            self.average_score,
            self.genres.clone(),
            self.description_text.clone(),
            self.cover_url.clone(),
            self.site_url.clone(),
            entry,
        )
        .with_next_airing(self.next_airing)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum BrowseSection {
    #[default]
    Trending,
    ThisSeason,
    NextSeason,
    Popular,
    TopRated,
}

impl BrowseSection {
    pub const ANIME_SECTIONS: [Self; 5] = [
        Self::Trending,
        Self::ThisSeason,
        Self::NextSeason,
        Self::Popular,
        Self::TopRated,
    ];
    pub const MANGA_SECTIONS: [Self; 3] = [Self::Trending, Self::Popular, Self::TopRated];

    #[must_use]
    pub const fn sections_for(media_type: MediaType) -> &'static [Self] {
        match media_type {
            MediaType::Anime => &Self::ANIME_SECTIONS,
            MediaType::Manga => &Self::MANGA_SECTIONS,
        }
    }

    #[must_use]
    pub fn index_in(self, media_type: MediaType) -> usize {
        Self::sections_for(media_type)
            .iter()
            .position(|&s| s == self)
            .unwrap_or(0)
    }

    #[must_use]
    pub fn from_index_for(idx: usize, media_type: MediaType) -> Option<Self> {
        Self::sections_for(media_type).get(idx).copied()
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Trending => "Trending Now",
            Self::ThisSeason => "This Season",
            Self::NextSeason => "Next Season",
            Self::Popular => "All Time Popular",
            Self::TopRated => "Top Rated",
        }
    }

    #[must_use]
    pub const fn compact_label(self) -> &'static str {
        match self {
            Self::Trending => "Trend",
            Self::ThisSeason => "Season",
            Self::NextSeason => "Next",
            Self::Popular => "Popular",
            Self::TopRated => "Top",
        }
    }

    #[must_use]
    pub const fn supports_season_step(self) -> bool {
        matches!(self, Self::ThisSeason | Self::NextSeason)
    }

    #[must_use]
    pub const fn config_key(self) -> &'static str {
        match self {
            Self::Trending => "trending",
            Self::ThisSeason => "this_season",
            Self::NextSeason => "next_season",
            Self::Popular => "popular",
            Self::TopRated => "top_rated",
        }
    }

    #[must_use]
    pub fn from_config_key(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "trending" => Some(Self::Trending),
            "this_season" | "this-season" | "season" => Some(Self::ThisSeason),
            "next_season" | "next-season" => Some(Self::NextSeason),
            "popular" => Some(Self::Popular),
            "top_rated" | "top-rated" | "top" => Some(Self::TopRated),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Archive, RkyvSerialize, RkyvDeserialize)]
pub struct BrowseBundle {
    pub trending: Vec<CatalogMedia>,
    pub this_season: Vec<CatalogMedia>,
    pub next_season: Vec<CatalogMedia>,
    pub popular: Vec<CatalogMedia>,
    pub top_rated: Vec<CatalogMedia>,
}

impl BrowseBundle {
    #[must_use]
    pub fn items_for(&self, section: BrowseSection) -> &[CatalogMedia] {
        match section {
            BrowseSection::Trending => &self.trending,
            BrowseSection::ThisSeason => &self.this_season,
            BrowseSection::NextSeason => &self.next_season,
            BrowseSection::Popular => &self.popular,
            BrowseSection::TopRated => &self.top_rated,
        }
    }
}

/// Items per Browse page (AniList's maximum `perPage` is 50; 25 keeps the
/// initial five-section bundle fetch light).
pub const BROWSE_PAGE_SIZE: u32 = 25;

/// AniList rejects `Page(page, perPage)` requests deeper than 5,000 total entries.
pub const MAX_ANILIST_PAGE_DEPTH: u32 = 5_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Archive, RkyvSerialize, RkyvDeserialize)]
pub struct BrowsePageInfo {
    pub current_page: u32,
    pub last_page: Option<u32>,
    pub total: Option<u32>,
    pub has_next_page: bool,
}

impl Default for BrowsePageInfo {
    fn default() -> Self {
        Self::first(1)
    }
}

impl BrowsePageInfo {
    #[must_use]
    pub const fn first(requested_page: u32) -> Self {
        Self {
            current_page: if requested_page == 0 {
                1
            } else {
                requested_page
            },
            last_page: None,
            total: None,
            has_next_page: false,
        }
    }

    #[must_use]
    pub const fn prev_page(self) -> Option<u32> {
        if self.current_page > 1 {
            Some(self.current_page - 1)
        } else {
            None
        }
    }

    #[must_use]
    pub const fn next_page(self) -> Option<u32> {
        let next = self.current_page.saturating_add(1);
        if self.has_next_page && next.saturating_mul(BROWSE_PAGE_SIZE) <= MAX_ANILIST_PAGE_DEPTH {
            Some(next)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BrowsePage {
    pub items: Vec<CatalogMedia>,
    pub info: BrowsePageInfo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Archive, RkyvSerialize, RkyvDeserialize)]
pub struct BrowsePageInfos {
    pub trending: BrowsePageInfo,
    pub this_season: BrowsePageInfo,
    pub next_season: BrowsePageInfo,
    pub popular: BrowsePageInfo,
    pub top_rated: BrowsePageInfo,
}

impl Default for BrowsePageInfos {
    fn default() -> Self {
        Self {
            trending: BrowsePageInfo::first(1),
            this_season: BrowsePageInfo::first(1),
            next_season: BrowsePageInfo::first(1),
            popular: BrowsePageInfo::first(1),
            top_rated: BrowsePageInfo::first(1),
        }
    }
}

impl BrowsePageInfos {
    #[must_use]
    pub const fn for_section(self, section: BrowseSection) -> BrowsePageInfo {
        match section {
            BrowseSection::Trending => self.trending,
            BrowseSection::ThisSeason => self.this_season,
            BrowseSection::NextSeason => self.next_season,
            BrowseSection::Popular => self.popular,
            BrowseSection::TopRated => self.top_rated,
        }
    }
}

/// One fetched Browse bundle together with the paging metadata of its
/// sections (page 1 of every section).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BrowseFetch {
    pub bundle: BrowseBundle,
    pub page_infos: BrowsePageInfos,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BrowseViewMode {
    #[default]
    Carousel,
    Grid,
    List,
}

impl BrowseViewMode {
    #[must_use]
    pub const fn toggle(self) -> Self {
        match self {
            Self::Carousel => Self::Grid,
            Self::Grid => Self::List,
            Self::List => Self::Carousel,
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Carousel => "Carousel",
            Self::Grid => "Grid",
            Self::List => "List",
        }
    }

    #[must_use]
    pub const fn config_key(self) -> &'static str {
        match self {
            Self::Carousel => "carousel",
            Self::Grid => "grid",
            Self::List => "list",
        }
    }

    #[must_use]
    pub fn from_config_key(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "carousel" => Some(Self::Carousel),
            "grid" => Some(Self::Grid),
            "list" => Some(Self::List),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BrowseSort {
    #[default]
    Default,
    Score,
    Popularity,
    Title,
}

impl BrowseSort {
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Default => Self::Score,
            Self::Score => Self::Popularity,
            Self::Popularity => Self::Title,
            Self::Title => Self::Default,
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Default => "Rank",
            Self::Score => "Score ↓",
            Self::Popularity => "Popular ↓",
            Self::Title => "Title A-Z",
        }
    }

    #[must_use]
    pub fn compare(self, a: &CatalogMedia, b: &CatalogMedia) -> Ordering {
        match self {
            Self::Default => Ordering::Equal,
            Self::Score => b
                .average_score
                .cmp(&a.average_score)
                .then_with(|| b.popularity.cmp(&a.popularity)),
            Self::Popularity => b
                .popularity
                .cmp(&a.popularity)
                .then_with(|| b.average_score.cmp(&a.average_score)),
            Self::Title => a
                .title
                .bytes()
                .map(|ch| ch.to_ascii_lowercase())
                .cmp(b.title.bytes().map(|ch| ch.to_ascii_lowercase()))
                .then_with(|| a.id.get().cmp(&b.id.get())),
        }
    }
}

fn push_lowercased(input: &str, dst: &mut String) {
    if input.is_ascii() {
        for b in input.bytes() {
            dst.push(b.to_ascii_lowercase() as char);
        }
    } else {
        for ch in input.chars() {
            for low in ch.to_lowercase() {
                dst.push(low);
            }
        }
    }
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Default,
    Serialize,
    Deserialize,
    Archive,
    RkyvSerialize,
    RkyvDeserialize,
)]
pub struct LibraryOverview {
    pub total_titles: usize,
    pub episodes_watched: u64,
    pub rated_count: usize,
    pub mean_avg_score: Option<u8>,
    pub unwatched_episodes: u32,
}

#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    Archive,
    RkyvSerialize,
    RkyvDeserialize,
)]
pub struct LibraryCollection {
    lists: [Vec<AnimeItem>; 6],
    #[serde(default)]
    pub score_format: Option<ScoreFormat>,
}

impl LibraryCollection {
    #[must_use]
    pub fn from_lists(lists: HashMap<LibraryStatus, Vec<AnimeItem>>) -> Self {
        let mut arr: [Vec<AnimeItem>; 6] = Default::default();
        for (status, mut items) in lists {
            for item in &mut items {
                item.rebuild_search_index();
            }
            arr[status.index()] = items;
        }
        Self {
            lists: arr,
            score_format: None,
        }
    }

    #[must_use]
    pub fn from_array(mut lists: [Vec<AnimeItem>; 6], score_format: Option<ScoreFormat>) -> Self {
        for bucket in &mut lists {
            for item in bucket {
                item.rebuild_search_index();
            }
        }
        Self {
            lists,
            score_format,
        }
    }

    pub fn rebuild_search_indexes(&mut self) {
        for bucket in &mut self.lists {
            for item in bucket {
                item.rebuild_search_index();
            }
        }
    }

    #[must_use]
    pub fn items_for(&self, status: LibraryStatus) -> &[AnimeItem] {
        &self.lists[status.index()]
    }

    pub fn items_for_mut(&mut self, status: LibraryStatus) -> &mut Vec<AnimeItem> {
        &mut self.lists[status.index()]
    }

    #[must_use]
    pub fn count_for(&self, status: LibraryStatus) -> usize {
        self.lists[status.index()].len()
    }

    #[must_use]
    pub fn total_count(&self) -> usize {
        self.lists.iter().map(Vec::len).sum()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.lists.iter().all(Vec::is_empty)
    }

    #[must_use]
    pub fn find_by_media_id(&self, media_id: MediaId) -> Option<(LibraryStatus, usize)> {
        for status in LibraryStatus::ALL {
            if let Some(pos) = self.lists[status.index()]
                .iter()
                .position(|item| item.id == media_id)
            {
                return Some((status, pos));
            }
        }
        None
    }

    #[must_use]
    pub fn get(&self, media_id: MediaId) -> Option<&AnimeItem> {
        let (status, idx) = self.find_by_media_id(media_id)?;
        self.lists[status.index()].get(idx)
    }

    pub fn get_mut(&mut self, media_id: MediaId) -> Option<&mut AnimeItem> {
        let (status, idx) = self.find_by_media_id(media_id)?;
        self.lists[status.index()].get_mut(idx)
    }

    pub fn move_item(&mut self, media_id: MediaId, from: LibraryStatus, to: LibraryStatus) -> bool {
        if from == to {
            return false;
        }
        let src = &mut self.lists[from.index()];
        let Some(pos) = src.iter().position(|item| item.id == media_id) else {
            return false;
        };
        let mut item = src.remove(pos);
        item.entry.status = to;
        self.lists[to.index()].insert(0, item);
        true
    }

    pub fn remove_item(&mut self, media_id: MediaId) -> Option<(LibraryStatus, usize, AnimeItem)> {
        let (status, idx) = self.find_by_media_id(media_id)?;
        let item = self.lists[status.index()].remove(idx);
        Some((status, idx, item))
    }

    #[must_use]
    pub fn get_by_loc(&self, loc: (LibraryStatus, usize)) -> Option<&AnimeItem> {
        self.lists[loc.0.index()].get(loc.1)
    }

    #[must_use]
    pub fn compute_overview(&self, now_unix: u64) -> ([usize; 6], LibraryOverview) {
        let mut counts = [0usize; 6];
        let mut total_titles = 0usize;
        let mut episodes_watched = 0u64;
        let mut rated_count = 0usize;
        let mut avg_score_sum = 0u64;
        let mut avg_score_count = 0u64;
        let mut unwatched_episodes = 0u32;

        for status in LibraryStatus::ALL {
            let items = &self.lists[status.index()];
            counts[status.index()] = items.len();
            total_titles += items.len();
            for item in items {
                episodes_watched += u64::from(item.entry.progress);
                if item.entry.score.is_some() {
                    rated_count += 1;
                }
                if let Some(avg) = item.average_score {
                    avg_score_sum += u64::from(avg);
                    avg_score_count += 1;
                }
                if let Some(behind) = item.episodes_behind(now_unix) {
                    unwatched_episodes = unwatched_episodes.saturating_add(behind.get());
                }
            }
        }

        let overview = LibraryOverview {
            total_titles,
            episodes_watched,
            rated_count,
            mean_avg_score: (avg_score_count > 0).then(|| (avg_score_sum / avg_score_count) as u8),
            unwatched_episodes,
        };
        (counts, overview)
    }

    pub fn restore_item(&mut self, status: LibraryStatus, index: usize, mut item: AnimeItem) {
        item.entry.status = status;
        let bucket = &mut self.lists[status.index()];
        let insert_at = index.min(bucket.len());
        bucket.insert(insert_at, item);
    }
}

/// Strips HTML tags and decodes common HTML entities in a single pass.
#[must_use]
pub fn clean_description(raw: Option<&str>) -> String {
    let Some(input) = raw else {
        return "No description available.".to_owned();
    };

    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    let mut newline_run = 0u8;

    while i < bytes.len() {
        if bytes[i] == b'<'
            && let Some(tag_len) = find_html_tag_len(&bytes[i..])
        {
            let tag_body = &input[i + 1..i + tag_len - 1];
            if is_br_tag(tag_body) {
                push_newline(&mut out, &mut newline_run);
            }
            i += tag_len;
            continue;
        }

        if bytes[i] == b'&'
            && let Some((decoded, consumed)) = decode_html_entity(&input[i..])
        {
            if decoded == '\n' {
                push_newline(&mut out, &mut newline_run);
            } else {
                newline_run = 0;
                out.push(decoded);
            }
            i += consumed;
            continue;
        }

        let ch = input[i..].chars().next().unwrap_or('\u{FFFD}');
        match ch {
            '\r' => {},
            '\n' => push_newline(&mut out, &mut newline_run),
            _ => {
                newline_run = 0;
                out.push(ch);
            },
        }
        i += ch.len_utf8();
    }

    let trimmed = out.trim();
    if trimmed.is_empty() {
        "No description available.".to_owned()
    } else if trimmed.len() == out.len() {
        out
    } else {
        trimmed.to_owned()
    }
}

fn push_newline(out: &mut String, newline_run: &mut u8) {
    if *newline_run < 2 && !out.is_empty() {
        out.push('\n');
        *newline_run += 1;
    }
}

fn find_html_tag_len(slice: &[u8]) -> Option<usize> {
    if slice.len() < 3 {
        return None;
    }
    let second = slice[1];
    if !(second.is_ascii_alphabetic() || second == b'/' || second == b'!') {
        return None;
    }
    let limit = slice.len().min(256);
    for (idx, &b) in slice.iter().enumerate().take(limit).skip(1) {
        if b == b'<' {
            return None;
        }
        if b == b'>' {
            return Some(idx + 1);
        }
    }
    None
}

fn is_br_tag(tag_body: &str) -> bool {
    let trimmed = tag_body.trim();
    if trimmed.eq_ignore_ascii_case("br") || trimmed.eq_ignore_ascii_case("br/") {
        return true;
    }
    let bytes = trimmed.as_bytes();
    bytes.len() > 2
        && bytes[..2].eq_ignore_ascii_case(b"br")
        && (bytes[2].is_ascii_whitespace() || bytes[2] == b'/')
}

fn decode_html_entity(slice: &str) -> Option<(char, usize)> {
    const ENTITIES: &[(&str, char)] = &[
        ("&amp;", '&'),
        ("&lt;", '<'),
        ("&gt;", '>'),
        ("&quot;", '"'),
        ("&#39;", '\''),
        ("&#039;", '\''),
        ("&apos;", '\''),
        ("&nbsp;", ' '),
        ("&mdash;", '—'),
        ("&ndash;", '–'),
        ("&hellip;", '…'),
    ];
    for &(pat, ch) in ENTITIES {
        if slice.starts_with(pat) {
            return Some((ch, pat.len()));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_item(
        id: u32,
        title: &str,
        alt_title: Option<&str>,
        genres: &[&str],
        episodes: Option<u32>,
    ) -> AnimeItem {
        AnimeItem::new(
            MediaId(NonZeroU32::new(id).unwrap()),
            title.to_owned(),
            alt_title.map(str::to_owned),
            episodes,
            "FINISHED".to_owned(),
            Some(85),
            genres.iter().map(|s| (*s).to_owned()).collect(),
            "Sample".to_owned(),
            None,
            None,
            LibraryEntry {
                id: NonZeroU32::new(id + 1000).map(EntryId),
                status: LibraryStatus::Watching,
                progress: 3,
                score: Some(Point3Score::Happy.as_score_raw()),
            },
        )
    }

    #[test]
    fn score_raw_and_all_score_formats_convert_and_format_accurately() {
        assert_eq!(ScoreRaw::new(0), None);
        assert_eq!(ScoreRaw::new(101), None);
        assert_eq!(ScoreRaw::from_api_raw(0.0), None);
        assert_eq!(ScoreRaw::from_api_raw(98.0).map(ScoreRaw::get), Some(98));

        let s98 = ScoreRaw::new(98).unwrap();
        assert_eq!(ScoreFormat::default(), ScoreFormat::Point10Decimal);
        assert_eq!(ScoreFormat::Point10Decimal.format_table(Some(s98)), "9.8");
        assert_eq!(
            ScoreFormat::Point10Decimal.format_badge(Some(s98)),
            "9.8/10"
        );
        assert_eq!(ScoreFormat::Point100.format_table(Some(s98)), "98");
        assert_eq!(ScoreFormat::Point100.format_badge(Some(s98)), "98/100");
        assert_eq!(ScoreFormat::Point10.format_table(Some(s98)), "10");
        assert_eq!(ScoreFormat::Point5.format_table(Some(s98)), "5★");
        assert_eq!(ScoreFormat::Point3.format_table(Some(s98)), ":)");

        assert_eq!(
            ScoreFormat::Point10Decimal.parse_input("9.8"),
            Ok(ScoreUpdate::Set(s98))
        );
        assert_eq!(
            ScoreFormat::Point10Decimal.parse_input("0"),
            Ok(ScoreUpdate::Clear)
        );
        assert!(ScoreFormat::Point10Decimal.parse_input("10.5").is_err());
        assert_eq!(
            ScoreFormat::Point5.parse_input("4"),
            Ok(ScoreUpdate::Set(ScoreRaw::new(70).unwrap()))
        );
        assert_eq!(
            ScoreFormat::Point10.parse_input("9"),
            Ok(ScoreUpdate::Set(ScoreRaw::new(90).unwrap()))
        );

        assert_eq!(Point3Score::Sad.as_score_raw().get(), 35);
        assert_eq!(Point3Score::Neutral.as_score_raw().get(), 60);
        assert_eq!(Point3Score::Happy.as_score_raw().get(), 85);

        assert_eq!(ScoreUpdate::Clear.to_score_raw(), 0);
        assert_eq!(
            ScoreUpdate::Set(Point3Score::Sad.as_score_raw()).to_score_raw(),
            35
        );
        assert_eq!(
            ScoreUpdate::Set(Point3Score::Neutral.as_score_raw()).to_score_raw(),
            60
        );
        assert_eq!(
            ScoreUpdate::Set(Point3Score::Happy.as_score_raw()).to_score_raw(),
            85
        );
    }

    #[test]
    fn status_index_roundtrips_all_six_statuses() {
        for (idx, status) in LibraryStatus::ALL.into_iter().enumerate() {
            assert_eq!(status.index(), idx);
            assert_eq!(LibraryStatus::from_index(idx), Some(status));
        }
        assert_eq!(LibraryStatus::from_index(6), None);
    }

    #[test]
    fn clamps_episode_progress_when_total_is_known() {
        let bounded = sample_item(1, "Frieren", None, &["Fantasy"], Some(28));
        assert_eq!(bounded.clamp_progress(35), 28);
        assert_eq!(bounded.clamp_progress(12), 12);

        let unbounded = sample_item(2, "One Piece", None, &["Action"], None);
        assert_eq!(unbounded.clamp_progress(1100), 1100);
    }

    #[test]
    fn local_filter_matches_title_alt_title_and_genres() {
        let frieren = sample_item(
            1,
            "Frieren: Beyond Journey's End",
            Some("Sousou no Frieren"),
            &["Adventure", "Drama"],
            Some(28),
        );
        let bocchi = sample_item(2, "Bocchi the Rock!", None, &["Comedy", "Music"], Some(12));
        let steins = sample_item(3, "Steins;Gate", None, &["Sci-Fi", "Thriller"], Some(24));

        assert!(frieren.matches_filter(""));
        assert!(frieren.matches_filter("sousou"));
        assert!(!frieren.matches_filter("music"));
        assert!(bocchi.matches_filter("MUSIC"));
        assert!(steins.matches_filter("sci-fi"));
    }

    #[test]
    fn library_move_remove_and_restore_preserve_invariants() {
        let item1 = sample_item(10, "Show A", None, &["Action"], Some(12));
        let item2 = sample_item(20, "Show B", None, &["Drama"], Some(24));
        let mut lists = HashMap::new();
        lists.insert(LibraryStatus::Watching, vec![item1, item2]);

        let mut lib = LibraryCollection::from_lists(lists);
        let id1 = MediaId(NonZeroU32::new(10).unwrap());
        let id2 = MediaId(NonZeroU32::new(20).unwrap());

        assert!(lib.move_item(id1, LibraryStatus::Watching, LibraryStatus::Completed));
        assert_eq!(lib.count_for(LibraryStatus::Watching), 1);
        assert_eq!(lib.count_for(LibraryStatus::Completed), 1);
        assert_eq!(lib.get(id1).unwrap().entry.status, LibraryStatus::Completed);

        let (prev_status, prev_idx, removed) = lib.remove_item(id2).unwrap();
        assert_eq!(prev_status, LibraryStatus::Watching);
        assert_eq!(prev_idx, 0);
        assert_eq!(lib.count_for(LibraryStatus::Watching), 0);

        lib.restore_item(prev_status, prev_idx, removed);
        assert_eq!(lib.count_for(LibraryStatus::Watching), 1);
        assert_eq!(lib.items_for(LibraryStatus::Watching)[0].id, id2);
    }

    #[test]
    fn clean_description_single_pass_handles_tags_entities_and_edge_cases() {
        let raw = Some("Line 1<br><i>Italic &amp; Bold</i> &quot;Quote&quot;");
        assert_eq!(clean_description(raw), "Line 1\nItalic & Bold \"Quote\"");
        assert_eq!(clean_description(None), "No description available.");
        assert_eq!(
            clean_description(Some("   <br>  ")),
            "No description available."
        );
        assert_eq!(
            clean_description(Some(
                "<br/>A<br /><BR><br><br>B &mdash; C &ndash; D&hellip; <3 &#039;ok&#39;"
            )),
            "A\n\nB — C – D… <3 'ok'"
        );
    }

    #[test]
    fn release_status_display_formats_underscored_enums() {
        let mut item = sample_item(5, "Test", None, &[], None);
        item.release_status = "NOT_YET_RELEASED".to_owned();
        assert_eq!(item.release_status_display(), "Not Yet Released");
        item.release_status = "RELEASING".to_owned();
        assert_eq!(item.release_status_display(), "Releasing");
    }

    #[test]
    fn sort_field_compares_title_score_avg_and_progress_deterministically() {
        let mut a = sample_item(1, "beta", None, &[], Some(12));
        a.entry.score = ScoreRaw::new(80);
        a.average_score = Some(75);
        a.entry.progress = 10;

        let mut b = sample_item(2, "Alpha", None, &[], Some(24));
        b.entry.score = None;
        b.average_score = Some(92);
        b.entry.progress = 3;

        let mut c = sample_item(3, "Gamma", None, &[], Some(12));
        c.entry.score = ScoreRaw::new(95);
        c.average_score = None;
        c.entry.progress = 12;

        // Title Asc (case-insensitive): Alpha < beta < Gamma
        assert_eq!(
            SortField::Title.compare_items(&b, &a, SortDirection::Asc),
            Ordering::Less
        );
        assert_eq!(
            SortField::Title.compare_items(&a, &c, SortDirection::Asc),
            Ordering::Less
        );
        // Title Desc: Gamma < beta < Alpha
        assert_eq!(
            SortField::Title.compare_items(&c, &a, SortDirection::Desc),
            Ordering::Less
        );

        // Score Desc: 95 (c) < 80 (a) < None (b)
        assert_eq!(
            SortField::Score.compare_items(&c, &a, SortDirection::Desc),
            Ordering::Less
        );
        assert_eq!(
            SortField::Score.compare_items(&a, &b, SortDirection::Desc),
            Ordering::Less
        );
        // Score Asc: 80 (a) < 95 (c) < None (b) — unrated stays last
        assert_eq!(
            SortField::Score.compare_items(&a, &c, SortDirection::Asc),
            Ordering::Less
        );
        assert_eq!(
            SortField::Score.compare_items(&c, &b, SortDirection::Asc),
            Ordering::Less
        );

        // AverageScore Desc: 92 (b) < 75 (a) < None (c)
        assert_eq!(
            SortField::AverageScore.compare_items(&b, &a, SortDirection::Desc),
            Ordering::Less
        );
        assert_eq!(
            SortField::AverageScore.compare_items(&a, &c, SortDirection::Desc),
            Ordering::Less
        );

        // Progress Desc: 12 (c) < 10 (a) < 3 (b)
        assert_eq!(
            SortField::Progress.compare_items(&c, &a, SortDirection::Desc),
            Ordering::Less
        );
        assert_eq!(
            SortField::Progress.compare_items(&a, &b, SortDirection::Desc),
            Ordering::Less
        );
    }

    #[test]
    fn unwatched_episodes_respects_releasing_status_airing_time_and_active_lists() {
        let now = 1_700_000_000u64;
        let next = NextAiringEpisode::new(23, now + 3_600).unwrap();

        let mut ongoing = sample_item(10, "Heavy Knight", None, &["Fantasy"], Some(26))
            .with_next_airing(Some(next));
        ongoing.release_status = "RELEASING".to_owned();
        ongoing.entry.status = LibraryStatus::Watching;
        ongoing.entry.progress = 21;

        // Before airing_at: 22 aired, 21 watched -> 1 episode behind.
        assert_eq!(ongoing.aired_episodes(now), Some(22));
        assert_eq!(
            ongoing.unwatched_episodes(now).map(NonZeroU32::get),
            Some(1)
        );
        assert_eq!(ongoing.episodes_behind(now).map(NonZeroU32::get), Some(1));

        // At airing_at: ep 23 airs client-side with zero API calls -> 2 episodes behind.
        assert_eq!(ongoing.aired_episodes(now + 3_600), Some(23));
        assert_eq!(
            ongoing.episodes_behind(now + 3_600).map(NonZeroU32::get),
            Some(2)
        );

        // Caught up or ahead -> None (no clutter).
        ongoing.entry.progress = 22;
        assert_eq!(ongoing.episodes_behind(now), None);
        ongoing.entry.progress = 25;
        assert_eq!(ongoing.episodes_behind(now), None);

        // Active lists (Paused, Repeating) show behind; Planning/Completed/Dropped do not.
        ongoing.entry.progress = 20;
        for active in [
            LibraryStatus::Watching,
            LibraryStatus::Paused,
            LibraryStatus::Repeating,
        ] {
            ongoing.entry.status = active;
            assert_eq!(ongoing.episodes_behind(now).map(NonZeroU32::get), Some(2));
        }
        for inactive in [
            LibraryStatus::Planning,
            LibraryStatus::Completed,
            LibraryStatus::Dropped,
        ] {
            ongoing.entry.status = inactive;
            assert_eq!(ongoing.episodes_behind(now), None);
        }

        // Released / non-RELEASING anime never show unwatched badges.
        ongoing.entry.status = LibraryStatus::Watching;
        for non_releasing in ["FINISHED", "NOT_YET_RELEASED", "HIATUS", "CANCELLED"] {
            ongoing.release_status = non_releasing.to_owned();
            assert_eq!(ongoing.aired_episodes(now), None);
            assert_eq!(ongoing.episodes_behind(now), None);
        }

        // Releasing anime without a schedule returns None rather than guessing.
        ongoing.release_status = "RELEASING".to_owned();
        ongoing.next_airing = None;
        assert_eq!(ongoing.aired_episodes(now), None);
        assert_eq!(ongoing.episodes_behind(now), None);

        // Clamps aired count to total episodes if schedule exceeds known total.
        ongoing.episodes = Some(22);
        ongoing.next_airing = Some(next);
        assert_eq!(ongoing.aired_episodes(now + 3_600), Some(22));
    }

    #[test]
    fn next_airing_countdown_and_unwatched_sort_order_work_deterministically() {
        let now = 1_700_000_000u64;
        assert_eq!(
            NextAiringEpisode::new(1, now + 2 * 86_400 + 5 * 3_600)
                .unwrap()
                .countdown_display(now)
                .as_deref(),
            Some("2d 5h")
        );
        assert_eq!(
            NextAiringEpisode::new(1, now + 3 * 86_400)
                .unwrap()
                .countdown_display(now)
                .as_deref(),
            Some("3d")
        );
        assert_eq!(
            NextAiringEpisode::new(1, now + 4 * 3_600 + 20 * 60)
                .unwrap()
                .countdown_display(now)
                .as_deref(),
            Some("4h 20m")
        );
        assert_eq!(
            NextAiringEpisode::new(1, now + 45)
                .unwrap()
                .countdown_display(now)
                .as_deref(),
            Some("1m")
        );
        assert_eq!(
            NextAiringEpisode::new(1, now)
                .unwrap()
                .countdown_display(now),
            None
        );

        assert_eq!(
            SortField::from_config_key("unwatched"),
            Some(SortField::Unwatched)
        );
        assert_eq!(
            SortField::from_config_key("behind"),
            Some(SortField::Unwatched)
        );

        let mut behind_5 = sample_item(1, "Beta", None, &[], Some(24))
            .with_next_airing(NextAiringEpisode::new(11, now + 100));
        behind_5.release_status = "RELEASING".to_owned();
        behind_5.entry.progress = 5; // 5 behind

        let mut behind_1 = sample_item(2, "Alpha", None, &[], Some(24))
            .with_next_airing(NextAiringEpisode::new(11, now + 100));
        behind_1.release_status = "RELEASING".to_owned();
        behind_1.entry.progress = 9; // 1 behind

        let finished = sample_item(3, "Aardvark", None, &[], Some(12)); // finished -> None

        // Desc: 5 behind < 1 behind < finished
        assert_eq!(
            SortField::Unwatched.compare_items_at(&behind_5, &behind_1, SortDirection::Desc, now),
            Ordering::Less
        );
        assert_eq!(
            SortField::Unwatched.compare_items_at(&behind_1, &finished, SortDirection::Desc, now),
            Ordering::Less
        );
        // Asc: 1 behind < 5 behind < finished (finished stays last)
        assert_eq!(
            SortField::Unwatched.compare_items_at(&behind_1, &behind_5, SortDirection::Asc, now),
            Ordering::Less
        );
        assert_eq!(
            SortField::Unwatched.compare_items_at(&behind_5, &finished, SortDirection::Asc, now),
            Ordering::Less
        );
    }

    #[test]
    fn get_by_loc_and_compute_overview_aggregate_all_six_buckets() {
        let now = 1_700_000_000u64;
        let empty = LibraryCollection::default();
        assert_eq!(
            empty.compute_overview(now),
            ([0; 6], LibraryOverview::default())
        );
        assert!(empty.get_by_loc((LibraryStatus::Watching, 0)).is_none());

        let mut watching_releasing = sample_item(1, "Watching Show", None, &["Action"], Some(24))
            .with_next_airing(NextAiringEpisode::new(10, now + 3_600));
        watching_releasing.release_status = "RELEASING".to_owned();
        watching_releasing.entry.progress = 7; // 9 aired - 7 = 2 behind
        watching_releasing.average_score = Some(80);

        let mut completed = sample_item(2, "Completed Show", None, &["Drama"], Some(12));
        completed.entry.status = LibraryStatus::Completed;
        completed.entry.progress = 12;
        completed.entry.score = None;
        completed.average_score = Some(90);

        let mut paused = sample_item(3, "Paused Show", None, &["Comedy"], Some(12))
            .with_next_airing(NextAiringEpisode::new(5, now));
        paused.release_status = "RELEASING".to_owned();
        paused.entry.status = LibraryStatus::Paused;
        paused.entry.progress = 4; // ep 5 aired at `now` -> 1 behind
        paused.average_score = None;

        let mut lists = HashMap::new();
        lists.insert(LibraryStatus::Watching, vec![watching_releasing]);
        lists.insert(LibraryStatus::Completed, vec![completed]);
        lists.insert(LibraryStatus::Paused, vec![paused]);
        let lib = LibraryCollection::from_lists(lists);

        assert_eq!(
            lib.get_by_loc((LibraryStatus::Watching, 0))
                .map(|i| i.id.get()),
            Some(1)
        );
        assert_eq!(
            lib.get_by_loc((LibraryStatus::Completed, 0))
                .map(|i| i.id.get()),
            Some(2)
        );
        assert!(lib.get_by_loc((LibraryStatus::Completed, 1)).is_none());

        let (counts, overview) = lib.compute_overview(now);
        assert_eq!(counts, [1, 0, 1, 0, 1, 0]);
        assert_eq!(
            overview,
            LibraryOverview {
                total_titles: 3,
                episodes_watched: 23,
                rated_count: 2,
                mean_avg_score: Some(85),
                unwatched_episodes: 3,
            }
        );
    }

    #[test]
    fn media_type_and_status_labels_cover_anime_and_manga() {
        assert_eq!(MediaType::default(), MediaType::Anime);
        assert_eq!(MediaType::Anime.graphql_value(), "ANIME");
        assert_eq!(MediaType::Manga.graphql_value(), "MANGA");
        assert_eq!(MediaType::Anime.label(), "Anime");
        assert_eq!(MediaType::Manga.label(), "Manga");
        assert_eq!(MediaType::Anime.toggle(), MediaType::Manga);
        assert_eq!(MediaType::Manga.toggle(), MediaType::Anime);
        assert_eq!(MediaType::Anime.index(), 0);
        assert_eq!(MediaType::Manga.index(), 1);
        assert_eq!(MediaType::Anime.progress_unit_short(), "Ep");
        assert_eq!(MediaType::Manga.progress_unit_short(), "Ch");
        assert_eq!(MediaType::Anime.progress_unit_plural(), "Episodes");
        assert_eq!(MediaType::Manga.progress_unit_plural(), "Chapters");

        assert_eq!(
            LibraryStatus::Watching.label_for(MediaType::Anime),
            "Watching"
        );
        assert_eq!(
            LibraryStatus::Watching.label_for(MediaType::Manga),
            "Reading"
        );
        assert_eq!(
            LibraryStatus::Planning.label_for(MediaType::Manga),
            "Planning"
        );
    }

    #[test]
    fn anime_season_navigation_and_unix_date_mapping_work() {
        assert_eq!(AnimeSeason::Winter.next(2026), (AnimeSeason::Spring, 2026));
        assert_eq!(AnimeSeason::Spring.next(2026), (AnimeSeason::Summer, 2026));
        assert_eq!(AnimeSeason::Summer.next(2026), (AnimeSeason::Fall, 2026));
        assert_eq!(AnimeSeason::Fall.next(2026), (AnimeSeason::Winter, 2027));

        assert_eq!(AnimeSeason::Winter.prev(2026), (AnimeSeason::Fall, 2025));
        assert_eq!(AnimeSeason::Spring.prev(2026), (AnimeSeason::Winter, 2026));
        assert_eq!(AnimeSeason::Summer.prev(2026), (AnimeSeason::Spring, 2026));
        assert_eq!(AnimeSeason::Fall.prev(2026), (AnimeSeason::Summer, 2026));

        // 1970-01-01 -> Winter 1970
        assert_eq!(
            AnimeSeason::current_from_unix(0),
            (AnimeSeason::Winter, 1970)
        );
        // 2024-04-15 -> Spring 2024 (1713139200)
        assert_eq!(
            AnimeSeason::current_from_unix(1_713_139_200),
            (AnimeSeason::Spring, 2024)
        );
        // 2024-08-01 -> Summer 2024 (1722470400)
        assert_eq!(
            AnimeSeason::current_from_unix(1_722_470_400),
            (AnimeSeason::Summer, 2024)
        );
        // 2026-12-05 -> Fall 2026 (1796428800)
        assert_eq!(
            AnimeSeason::current_from_unix(1_796_428_800),
            (AnimeSeason::Fall, 2026)
        );
    }

    #[test]
    fn catalog_media_formats_types_and_converts_to_anime_item() {
        let media = CatalogMedia {
            id: MediaId(NonZeroU32::new(501).unwrap()),
            media_type: MediaType::Anime,
            title: "Dandadan".to_owned(),
            alt_title: Some("DAN DA DAN".to_owned()),
            episodes: Some(12),
            release_status: "RELEASING".to_owned(),
            format: Some("TV_SHORT".to_owned()),
            season: Some(AnimeSeason::Fall),
            season_year: Some(2024),
            next_airing: NextAiringEpisode::new(5, 1_730_000_000),
            average_score: Some(86),
            popularity: Some(120_000),
            genres: vec!["Action".to_owned(), "Sci-Fi".to_owned()],
            studio: None,
            description_text: "Aliens and ghosts.".to_owned(),
            cover_url: Some("https://example.com/cover.jpg".to_owned()),
            site_url: Some("https://anilist.co/anime/501".to_owned()),
        };

        assert_eq!(media.format_display(), "TV Short");
        assert_eq!(media.release_status_display(), "Releasing");

        let converted = media.to_anime_item(LibraryEntry {
            id: None,
            status: LibraryStatus::Planning,
            progress: 0,
            score: None,
        });
        assert_eq!(converted.id, media.id);
        assert_eq!(converted.title, "Dandadan");
        assert_eq!(converted.next_airing, media.next_airing);
        assert!(converted.matches_filter("sci-fi"));
    }

    #[test]
    fn browse_section_and_bundle_helpers_cover_anime_and_manga() {
        assert_eq!(BrowseSection::sections_for(MediaType::Anime).len(), 5);
        assert_eq!(BrowseSection::sections_for(MediaType::Manga).len(), 3);
        assert_eq!(
            BrowseSection::from_index_for(1, MediaType::Anime),
            Some(BrowseSection::ThisSeason)
        );
        assert_eq!(
            BrowseSection::from_index_for(1, MediaType::Manga),
            Some(BrowseSection::Popular)
        );
        assert_eq!(BrowseSection::from_index_for(3, MediaType::Manga), None);
        assert_eq!(BrowseSection::TopRated.index_in(MediaType::Manga), 2);
        assert!(BrowseSection::ThisSeason.supports_season_step());
        assert!(BrowseSection::NextSeason.supports_season_step());
        assert!(!BrowseSection::Trending.supports_season_step());

        let t = CatalogMedia {
            id: MediaId(NonZeroU32::new(1).unwrap()),
            media_type: MediaType::Anime,
            title: "T".to_owned(),
            alt_title: None,
            episodes: None,
            release_status: "RELEASING".to_owned(),
            format: None,
            season: None,
            season_year: None,
            next_airing: None,
            average_score: None,
            popularity: None,
            genres: vec![],
            studio: None,
            description_text: String::new(),
            cover_url: None,
            site_url: None,
        };
        let mut p = t.clone();
        p.title = "P".to_owned();
        let bundle = BrowseBundle {
            trending: vec![t],
            this_season: vec![],
            next_season: vec![],
            popular: vec![p],
            top_rated: vec![],
        };
        assert_eq!(bundle.items_for(BrowseSection::Trending)[0].title, "T");
        assert_eq!(bundle.items_for(BrowseSection::Popular)[0].title, "P");
        assert_eq!(bundle.items_for(BrowseSection::TopRated), []);
    }

    #[test]
    fn browse_page_info_navigation_is_bounded() {
        let cases = [
            (
                BrowsePageInfo {
                    current_page: 1,
                    last_page: Some(3),
                    total: Some(75),
                    has_next_page: true,
                },
                None,
                Some(2),
            ),
            (
                BrowsePageInfo {
                    current_page: 2,
                    last_page: Some(3),
                    total: Some(75),
                    has_next_page: true,
                },
                Some(1),
                Some(3),
            ),
            (
                BrowsePageInfo {
                    current_page: 3,
                    last_page: Some(3),
                    total: Some(75),
                    has_next_page: false,
                },
                Some(2),
                None,
            ),
            (BrowsePageInfo::default(), None, None),
            (BrowsePageInfo::first(0), None, None),
            (
                BrowsePageInfo {
                    current_page: MAX_ANILIST_PAGE_DEPTH / BROWSE_PAGE_SIZE,
                    last_page: Some(MAX_ANILIST_PAGE_DEPTH / BROWSE_PAGE_SIZE),
                    total: Some(MAX_ANILIST_PAGE_DEPTH),
                    has_next_page: true,
                },
                Some(MAX_ANILIST_PAGE_DEPTH / BROWSE_PAGE_SIZE - 1),
                None,
            ),
        ];
        for (info, prev, next) in cases {
            assert_eq!(
                info.prev_page(),
                prev,
                "prev for page {}",
                info.current_page
            );
            assert_eq!(
                info.next_page(),
                next,
                "next for page {}",
                info.current_page
            );
        }
        assert_eq!(BrowsePageInfo::default().current_page, 1);
    }

    #[test]
    fn media_type_and_browse_sort_helpers_behave_consistently() {
        assert_eq!(MediaType::Anime.noun_plural(), "anime");
        assert_eq!(MediaType::Manga.noun_plural(), "manga");
        assert_eq!(MediaType::Anime.unit_short_lower(), "ep");
        assert_eq!(MediaType::Manga.unit_short_lower(), "ch");

        let s = BrowseSort::Default;
        assert_eq!(s.label(), "Rank");
        assert_eq!(s.next(), BrowseSort::Score);
        assert_eq!(s.next().label(), "Score ↓");
        assert_eq!(s.next().next(), BrowseSort::Popularity);
        assert_eq!(s.next().next().next(), BrowseSort::Title);
        assert_eq!(s.next().next().next().next(), BrowseSort::Default);

        let a = CatalogMedia {
            id: MediaId(NonZeroU32::new(1).unwrap()),
            media_type: MediaType::Anime,
            title: "beta".to_owned(),
            alt_title: None,
            episodes: None,
            release_status: "FINISHED".to_owned(),
            format: None,
            season: None,
            season_year: None,
            next_airing: None,
            average_score: Some(90),
            popularity: Some(10_000),
            genres: vec![],
            studio: None,
            description_text: String::new(),
            cover_url: None,
            site_url: None,
        };
        let mut b = a.clone();
        b.id = MediaId(NonZeroU32::new(2).unwrap());
        b.title = "Alpha".to_owned();
        b.average_score = Some(80);
        b.popularity = Some(50_000);

        assert_eq!(BrowseSort::Score.compare(&a, &b), Ordering::Less);
        assert_eq!(BrowseSort::Popularity.compare(&b, &a), Ordering::Less);
        assert_eq!(BrowseSort::Title.compare(&b, &a), Ordering::Less);
    }
}
