//! Persistent AniList GraphQL client, rate-limit tracking, and response decoding.

use std::collections::HashSet;
use std::error::Error as StdError;
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use reqwest::StatusCode;
use reqwest::header::{ACCEPT, AUTHORIZATION, HeaderMap, HeaderValue, USER_AGENT};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::domain::{
    AnimeItem, AnimeSeason, BrowseBundle, BrowseFetch, BrowsePage, BrowsePageInfo, BrowsePageInfos,
    BrowseSection, CatalogMedia, EntryId, LibraryCollection, LibraryEntry, LibraryStatus, MediaId,
    MediaType, NextAiringEpisode, ScoreFormat, ScoreRaw, ScoreUpdate, clean_description,
};

pub(crate) const ANILIST_GRAPHQL_URL: &str = "https://graphql.anilist.co";

const DEFAULT_PER_CHUNK: u32 = 500;
const MAX_CHUNKS: u32 = 22;
const MAX_SEASONAL_PAGES: u32 = 2;
const SEASONAL_PER_PAGE: u32 = 50;
const BROWSE_PER_PAGE: u32 = crate::domain::BROWSE_PAGE_SIZE;
const SEARCH_PER_PAGE: u32 = 20;
const CHUNK_PACE_DELAY: Duration = Duration::from_millis(150);
const READ_RETRY_DELAY: Duration = Duration::from_millis(350);
const DEFAULT_RETRY_AFTER_SECS: u64 = 60;
const MAX_BACKOFF_SECS: u64 = 120;

const FULL_LIBRARY_QUERY: &str = r#"
query ($username: String!, $type: MediaType!, $chunk: Int!, $perChunk: Int!) {
  MediaListCollection(
    userName: $username,
    type: $type,
    chunk: $chunk,
    perChunk: $perChunk,
    forceSingleCompletedList: true,
    sort: [UPDATED_TIME_DESC]
  ) {
    hasNextChunk
    user {
      mediaListOptions {
        scoreFormat
      }
    }
    lists {
      status
      isCustomList
      entries {
        id
        status
        progress
        score(format: POINT_100)
        notes
        media {
          id
          title {
            userPreferred
            english
            romaji
          }
          siteUrl
          episodes
          chapters
          description(asHtml: false)
          status
          nextAiringEpisode {
            episode
            airingAt
          }
          averageScore
          genres
          coverImage {
            extraLarge
            large
            medium
          }
        }
      }
    }
  }
}
"#;

const VIEWER_QUERY: &str = r#"
query {
  Viewer {
    name
  }
}
"#;

const UNREAD_NOTIFICATIONS_COUNT_QUERY: &str = r#"
query {
  Viewer {
    unreadNotificationCount
  }
}
"#;

const RECENT_NOTIFICATIONS_QUERY: &str = r#"
query ($perPage: Int!) {
  Page(page: 1, perPage: $perPage) {
    notifications(resetNotificationCount: false) {
      ... on AiringNotification {
        id
        type
        animeId
        episode
        media {
          title {
            userPreferred
            english
            romaji
          }
        }
      }
      ... on FollowingNotification {
        id
        type
        user { name }
      }
      ... on ActivityMessageNotification {
        id
        type
        user { name }
      }
      ... on ActivityMentionNotification {
        id
        type
        user { name }
      }
      ... on ActivityReplyNotification {
        id
        type
        user { name }
      }
      ... on ActivityReplySubscribedNotification {
        id
        type
        user { name }
      }
      ... on ActivityLikeNotification {
        id
        type
        user { name }
      }
      ... on ActivityReplyLikeNotification {
        id
        type
        user { name }
      }
      ... on ThreadCommentMentionNotification {
        id
        type
        user { name }
      }
      ... on ThreadCommentReplyNotification {
        id
        type
        user { name }
      }
      ... on ThreadSubscribedNotification {
        id
        type
        user { name }
      }
      ... on RelatedMediaAdditionNotification {
        id
        type
        media {
          title {
            userPreferred
            english
            romaji
          }
        }
      }
      ... on MediaDataChangeNotification {
        id
        type
        reason
        media {
          title {
            userPreferred
            english
            romaji
          }
        }
      }
      ... on MediaMergeNotification {
        id
        type
        media {
          title {
            userPreferred
            english
            romaji
          }
        }
      }
      ... on MediaDeletionNotification {
        id
        type
        deletedMediaTitle
      }
    }
  }
}
"#;

const SAVE_ENTRY_MUTATION: &str = r#"
mutation ($mediaId: Int!, $status: MediaListStatus, $progress: Int, $scoreRaw: Int, $notes: String) {
  SaveMediaListEntry(mediaId: $mediaId, status: $status, progress: $progress, scoreRaw: $scoreRaw, notes: $notes) {
    id
    status
    progress
    score(format: POINT_100)
    notes
  }
}
"#;

const DELETE_ENTRY_MUTATION: &str = r#"
mutation ($id: Int!) {
  DeleteMediaListEntry(id: $id) {
    deleted
  }
}
"#;

const SEASONAL_ANIME_QUERY: &str = r#"
query ($page: Int!, $perPage: Int!, $season: MediaSeason!, $seasonYear: Int!) {
  Page(page: $page, perPage: $perPage) {
    pageInfo {
      hasNextPage
    }
    media(type: ANIME, season: $season, seasonYear: $seasonYear, sort: [POPULARITY_DESC], isAdult: false) {
      id
      type
      format
      season
      seasonYear
      title {
        userPreferred
        english
        romaji
      }
      siteUrl
      episodes
      chapters
      description(asHtml: false)
      status
      nextAiringEpisode {
        episode
        airingAt
      }
      averageScore
      popularity
      genres
      studios(isMain: true) {
        nodes {
          name
        }
      }
      coverImage {
        extraLarge
        large
        medium
      }
    }
  }
}
"#;

const SEARCH_MEDIA_QUERY: &str = r#"
query ($page: Int!, $perPage: Int!, $search: String!, $type: MediaType!) {
  Page(page: $page, perPage: $perPage) {
    pageInfo {
      hasNextPage
    }
    media(search: $search, type: $type, sort: [SEARCH_MATCH, POPULARITY_DESC], isAdult: false) {
      id
      type
      format
      season
      seasonYear
      title {
        userPreferred
        english
        romaji
      }
      siteUrl
      episodes
      chapters
      description(asHtml: false)
      status
      nextAiringEpisode {
        episode
        airingAt
      }
      averageScore
      popularity
      genres
      studios(isMain: true) {
        nodes {
          name
        }
      }
      coverImage {
        extraLarge
        large
        medium
      }
    }
  }
}
"#;

const ANIME_BROWSE_FRAGMENT: &str = r#"
fragment AnimeBrowseFields on Media {
  id
  type
  format
  season
  seasonYear
  title {
    userPreferred
    english
    romaji
  }
  siteUrl
  episodes
  description(asHtml: false)
  status
  nextAiringEpisode {
    episode
    airingAt
  }
  averageScore
  popularity
  genres
  studios(isMain: true) {
    nodes {
      name
    }
  }
  coverImage {
    extraLarge
    large
    medium
  }
}
"#;

const ANIME_BROWSE_QUERY_HEAD: &str = r#"
query ($perPage: Int!, $season: MediaSeason!, $seasonYear: Int!, $nextSeason: MediaSeason!, $nextYear: Int!) {
  trending: Page(page: 1, perPage: $perPage) {
    pageInfo {
      currentPage
      lastPage
      total
      hasNextPage
    }
    media(type: ANIME, sort: [TRENDING_DESC, POPULARITY_DESC], isAdult: false) {
      ...AnimeBrowseFields
    }
  }
  season: Page(page: 1, perPage: $perPage) {
    pageInfo {
      currentPage
      lastPage
      total
      hasNextPage
    }
    media(type: ANIME, season: $season, seasonYear: $seasonYear, sort: [POPULARITY_DESC], isAdult: false) {
      ...AnimeBrowseFields
    }
  }
  nextSeason: Page(page: 1, perPage: $perPage) {
    pageInfo {
      currentPage
      lastPage
      total
      hasNextPage
    }
    media(type: ANIME, season: $nextSeason, seasonYear: $nextYear, sort: [POPULARITY_DESC], isAdult: false) {
      ...AnimeBrowseFields
    }
  }
  popular: Page(page: 1, perPage: $perPage) {
    pageInfo {
      currentPage
      lastPage
      total
      hasNextPage
    }
    media(type: ANIME, sort: [POPULARITY_DESC], isAdult: false) {
      ...AnimeBrowseFields
    }
  }
  top: Page(page: 1, perPage: $perPage) {
    pageInfo {
      currentPage
      lastPage
      total
      hasNextPage
    }
    media(type: ANIME, sort: [SCORE_DESC], isAdult: false) {
      ...AnimeBrowseFields
    }
  }
}

"#;

fn anime_browse_query() -> String {
    format!("{ANIME_BROWSE_QUERY_HEAD}{ANIME_BROWSE_FRAGMENT}")
}

const MANGA_BROWSE_FRAGMENT: &str = r#"
fragment MangaBrowseFields on Media {
  id
  type
  format
  seasonYear
  title {
    userPreferred
    english
    romaji
  }
  siteUrl
  chapters
  description(asHtml: false)
  status
  averageScore
  popularity
  genres
  coverImage {
    extraLarge
    large
    medium
  }
}
"#;

const MANGA_BROWSE_QUERY_HEAD: &str = r#"
query ($perPage: Int!) {
  trending: Page(page: 1, perPage: $perPage) {
    pageInfo {
      currentPage
      lastPage
      total
      hasNextPage
    }
    media(type: MANGA, sort: [TRENDING_DESC, POPULARITY_DESC], isAdult: false) {
      ...MangaBrowseFields
    }
  }
  popular: Page(page: 1, perPage: $perPage) {
    pageInfo {
      currentPage
      lastPage
      total
      hasNextPage
    }
    media(type: MANGA, sort: [POPULARITY_DESC], isAdult: false) {
      ...MangaBrowseFields
    }
  }
  top: Page(page: 1, perPage: $perPage) {
    pageInfo {
      currentPage
      lastPage
      total
      hasNextPage
    }
    media(type: MANGA, sort: [SCORE_DESC], isAdult: false) {
      ...MangaBrowseFields
    }
  }
}

"#;

fn manga_browse_query() -> String {
    format!("{MANGA_BROWSE_QUERY_HEAD}{MANGA_BROWSE_FRAGMENT}")
}

fn browse_page_query(media_type: MediaType, section: BrowseSection) -> String {
    let (media_args, fragment_name, fragment) = match media_type {
        MediaType::Anime => {
            let media_args = match section {
                BrowseSection::ThisSeason | BrowseSection::NextSeason => {
                    "season: $season, seasonYear: $seasonYear, sort: [POPULARITY_DESC]"
                },
                BrowseSection::Trending => "sort: [TRENDING_DESC, POPULARITY_DESC]",
                BrowseSection::Popular => "sort: [POPULARITY_DESC]",
                BrowseSection::TopRated => "sort: [SCORE_DESC]",
            };
            (media_args, "AnimeBrowseFields", ANIME_BROWSE_FRAGMENT)
        },
        MediaType::Manga => {
            let media_args = match section {
                BrowseSection::Trending => "sort: [TRENDING_DESC, POPULARITY_DESC]",
                BrowseSection::Popular => "sort: [POPULARITY_DESC]",
                BrowseSection::TopRated => "sort: [SCORE_DESC]",
                BrowseSection::ThisSeason | BrowseSection::NextSeason => "sort: [POPULARITY_DESC]",
            };
            (media_args, "MangaBrowseFields", MANGA_BROWSE_FRAGMENT)
        },
    };
    let seasonal = media_type == MediaType::Anime && section.supports_season_step();
    let query_vars = if seasonal {
        "$page: Int!, $perPage: Int!, $season: MediaSeason!, $seasonYear: Int!"
    } else {
        "$page: Int!, $perPage: Int!"
    };
    format!(
        "query ({query_vars}) {{\n  \
         Page(page: $page, perPage: $perPage) {{\n    pageInfo {{\n      currentPage\n      \
         lastPage\n      total\n      hasNextPage\n    }}\n    media(type: {}, {}, isAdult: \
         false) {{\n      ...{fragment_name}\n    }}\n  }}\n}}\n{fragment}",
        media_type.graphql_value(),
        media_args,
    )
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RateLimitInfo {
    pub limit: Option<u32>,
    pub remaining: Option<u32>,
    pub reset_at_unix: Option<u64>,
}

#[derive(Debug, Default)]
struct RateLimitTracker {
    info: RateLimitInfo,
    blocked_until: Option<Instant>,
}

/// Minimal representation of an AniList account notification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnilistNotification {
    pub id: u64,
    pub kind: String,
    pub anime_id: Option<u64>,
    pub episode: Option<u32>,
    pub media_title: Option<String>,
    pub user_name: Option<String>,
    pub reason: Option<String>,
}

#[derive(Debug, Error)]
pub enum AnilistError {
    #[error("HTTP request failed: {}", format_reqwest_error(.0))]
    Http(#[from] reqwest::Error),
    #[error("AniList authentication rejected: token expired or invalid")]
    Unauthorized,
    #[error("AniList rate limit reached; retry in {retry_after_secs}s")]
    RateLimited { retry_after_secs: u64 },
    #[error("HTTP {status} from AniList API: {body}")]
    HttpStatus { status: u16, body: String },
    #[error("failed to decode AniList JSON response: {0}")]
    Decode(#[from] serde_json::Error),
    #[error("AniList GraphQL errors: {0}")]
    GraphQl(String),
    #[error("missing expected `data` field in AniList response")]
    MissingData,
}

impl AnilistError {
    #[must_use]
    pub const fn is_auth_error(&self) -> bool {
        matches!(self, Self::Unauthorized)
    }

    #[must_use]
    pub const fn is_rate_limited(&self) -> bool {
        matches!(self, Self::RateLimited { .. })
    }

    #[must_use]
    pub fn is_transient(&self) -> bool {
        match self {
            Self::Http(err) => {
                err.is_timeout() || err.is_connect() || err.is_request() || err.is_body()
            },
            Self::HttpStatus { status, .. } => matches!(status, 502..=504),
            _ => false,
        }
    }
}

fn format_reqwest_error(err: &reqwest::Error) -> String {
    let mut deepest: Option<String> = None;
    let mut current = err.source();
    while let Some(src) = current {
        deepest = Some(src.to_string());
        current = src.source();
    }
    match deepest {
        Some(cause) if !cause.is_empty() => format!("{cause} ({err})"),
        _ => err.to_string(),
    }
}

pub(crate) fn build_http_client() -> Result<reqwest::Client, reqwest::Error> {
    let mut headers = HeaderMap::new();
    headers.insert(
        USER_AGENT,
        HeaderValue::from_static(concat!("anits/", env!("CARGO_PKG_VERSION"))),
    );

    reqwest::Client::builder()
        .default_headers(headers)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(20))
        .pool_idle_timeout(Duration::from_secs(45))
        .tcp_keepalive(Duration::from_secs(30))
        .http2_keep_alive_interval(Duration::from_secs(30))
        .http2_keep_alive_timeout(Duration::from_secs(10))
        .http2_keep_alive_while_idle(true)
        .build()
}

#[derive(Debug, Clone)]
pub struct AnilistClient {
    http: Arc<RwLock<reqwest::Client>>,
    http_generation: Arc<AtomicU64>,
    endpoint: String,
    rate_limit: Arc<Mutex<RateLimitTracker>>,
}

impl AnilistClient {
    pub fn new() -> Result<Self, AnilistError> {
        let http = build_http_client()?;

        Ok(Self {
            http: Arc::new(RwLock::new(http)),
            http_generation: Arc::new(AtomicU64::new(0)),
            endpoint: ANILIST_GRAPHQL_URL.to_owned(),
            rate_limit: Arc::new(Mutex::new(RateLimitTracker::default())),
        })
    }

    #[cfg(test)]
    fn with_endpoint(endpoint: String) -> Result<Self, AnilistError> {
        let mut client = Self::new()?;
        client.endpoint = endpoint;
        Ok(client)
    }

    #[must_use]
    pub fn http(&self) -> reqwest::Client {
        self.http
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    #[must_use]
    pub(crate) fn shared_http(&self) -> Arc<RwLock<reqwest::Client>> {
        Arc::clone(&self.http)
    }

    /// Replaces the underlying `reqwest::Client` with a fresh connection pool.
    ///
    /// Called automatically after transport errors and on manual refresh so
    /// half-open HTTP/2 sockets left behind by Wi-Fi/VPN drops or system sleep
    /// cannot poison subsequent retries.
    pub fn reset_http_client(&self) {
        if let Ok(fresh) = build_http_client() {
            let mut guard = self
                .http
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *guard = fresh;
            self.http_generation.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[cfg(test)]
    fn http_generation(&self) -> u64 {
        self.http_generation.load(Ordering::Relaxed)
    }

    #[must_use]
    pub fn rate_limit_info(&self) -> RateLimitInfo {
        self.rate_limit
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .info
    }

    pub async fn fetch_viewer_name(&self, token: &str) -> Result<String, AnilistError> {
        #[derive(Deserialize)]
        struct ViewerData {
            #[serde(rename = "Viewer")]
            viewer: Option<ViewerNode>,
        }
        #[derive(Deserialize)]
        struct ViewerNode {
            name: String,
        }

        #[derive(Clone, Serialize)]
        struct EmptyVars {}

        let data: ViewerData = self
            .post_graphql_with_retry(VIEWER_QUERY, EmptyVars {}, Some(token))
            .await?;
        data.viewer.map(|v| v.name).ok_or(AnilistError::MissingData)
    }

    /// Lightweight ~50-byte pre-check for unread AniList notifications.
    pub async fn fetch_unread_notification_count(&self, token: &str) -> Result<u32, AnilistError> {
        #[derive(Deserialize)]
        struct ViewerData {
            #[serde(rename = "Viewer")]
            viewer: Option<ViewerNode>,
        }
        #[derive(Deserialize)]
        struct ViewerNode {
            #[serde(rename = "unreadNotificationCount")]
            unread_notification_count: Option<u32>,
        }
        #[derive(Clone, Serialize)]
        struct EmptyVars {}

        let data: ViewerData = self
            .post_graphql_with_retry(UNREAD_NOTIFICATIONS_COUNT_QUERY, EmptyVars {}, Some(token))
            .await?;
        Ok(data
            .viewer
            .and_then(|v| v.unread_notification_count)
            .unwrap_or(0))
    }

    /// Fetches up to `per_page` recent AniList notifications without resetting unread count.
    pub async fn fetch_recent_notifications(
        &self,
        token: &str,
        per_page: u32,
    ) -> Result<Vec<AnilistNotification>, AnilistError> {
        #[derive(Clone, Serialize)]
        struct Vars {
            #[serde(rename = "perPage")]
            per_page: u32,
        }
        #[derive(Deserialize)]
        struct PageData {
            #[serde(rename = "Page")]
            page: Option<PageNode>,
        }
        #[derive(Deserialize)]
        struct PageNode {
            #[serde(default)]
            notifications: Vec<Option<RawNotification>>,
        }
        #[derive(Deserialize)]
        struct RawUser {
            name: Option<String>,
        }
        #[derive(Deserialize)]
        struct RawMedia {
            title: Option<MediaTitleNode>,
        }
        #[derive(Deserialize)]
        struct RawNotification {
            id: Option<u64>,
            #[serde(rename = "type")]
            kind: Option<String>,
            #[serde(rename = "animeId")]
            anime_id: Option<u64>,
            episode: Option<u32>,
            user: Option<RawUser>,
            media: Option<RawMedia>,
            reason: Option<String>,
            #[serde(rename = "deletedMediaTitle")]
            deleted_media_title: Option<String>,
        }

        let data: PageData = self
            .post_graphql_with_retry(
                RECENT_NOTIFICATIONS_QUERY,
                Vars {
                    per_page: per_page.clamp(1, 25),
                },
                Some(token),
            )
            .await?;

        let raw_list = data.page.map_or_default(|p| p.notifications);
        let mut out = Vec::with_capacity(raw_list.len());
        for raw in raw_list.into_iter().flatten() {
            let (Some(id), Some(kind)) = (raw.id, raw.kind) else {
                continue;
            };
            let media_title = raw
                .media
                .and_then(|m| m.title)
                .map(|t| resolve_titles(t).0)
                .filter(|t| t != "Untitled")
                .or(raw.deleted_media_title);
            let user_name = raw.user.and_then(|u| u.name);
            out.push(AnilistNotification {
                id,
                kind,
                anime_id: raw.anime_id,
                episode: raw.episode,
                media_title,
                user_name,
                reason: raw.reason,
            });
        }
        Ok(out)
    }

    pub async fn fetch_full_library(
        &self,
        username: &str,
        token: Option<&str>,
    ) -> Result<LibraryCollection, AnilistError> {
        self.fetch_full_library_for(username, token, MediaType::Anime)
            .await
    }

    pub async fn fetch_full_library_for(
        &self,
        username: &str,
        token: Option<&str>,
        media_type: MediaType,
    ) -> Result<LibraryCollection, AnilistError> {
        #[derive(Clone, Serialize)]
        #[serde(rename_all = "camelCase")]
        struct FullLibraryVars<'a> {
            username: &'a str,
            #[serde(rename = "type")]
            media_type: &'a str,
            chunk: u32,
            per_chunk: u32,
        }

        let mut grouped: [Vec<AnimeItem>; 6] = Default::default();
        let mut seen_ids = HashSet::new();
        let mut score_format = None;
        let media_type_str = media_type.graphql_value();

        for chunk in 1..=MAX_CHUNKS {
            if chunk > 1 {
                tokio::time::sleep(CHUNK_PACE_DELAY).await;
            }
            let vars = FullLibraryVars {
                username,
                media_type: media_type_str,
                chunk,
                per_chunk: DEFAULT_PER_CHUNK,
            };
            let data: FullLibraryData = self
                .post_graphql_with_retry(FULL_LIBRARY_QUERY, vars, token)
                .await?;
            let has_next = merge_library_chunk(
                data,
                media_type,
                &mut grouped,
                &mut seen_ids,
                &mut score_format,
            );
            if !has_next {
                break;
            }
        }

        Ok(LibraryCollection::from_array(grouped, score_format))
    }

    pub async fn save_entry(
        &self,
        token: &str,
        media_id: MediaId,
        status: Option<LibraryStatus>,
        progress: Option<u32>,
        score: Option<ScoreUpdate>,
    ) -> Result<LibraryEntry, AnilistError> {
        #[derive(Deserialize)]
        struct SaveData {
            #[serde(rename = "SaveMediaListEntry")]
            saved: Option<SavedEntryNode>,
        }
        #[derive(Deserialize)]
        struct SavedEntryNode {
            id: Option<NonZeroU32>,
            status: LibraryStatus,
            progress: Option<u32>,
            score: Option<f64>,
        }

        let vars = build_save_entry_vars(media_id, status, progress, score);
        let data: SaveData = self
            .post_graphql(SAVE_ENTRY_MUTATION, vars, Some(token))
            .await?;
        let saved = data.saved.ok_or(AnilistError::MissingData)?;

        Ok(LibraryEntry {
            id: saved.id.map(EntryId),
            status: saved.status,
            progress: saved.progress.unwrap_or(0),
            score: saved.score.and_then(ScoreRaw::from_api_raw),
        })
    }

    pub async fn save_notes(
        &self,
        token: &str,
        media_id: MediaId,
        notes: Option<String>,
    ) -> Result<Option<String>, AnilistError> {
        #[derive(Deserialize)]
        struct SaveNotesData {
            #[serde(rename = "SaveMediaListEntry")]
            saved: Option<SavedNotesNode>,
        }
        #[derive(Deserialize)]
        struct SavedNotesNode {
            notes: Option<String>,
        }

        let vars = SaveEntryVars {
            media_id: media_id.get(),
            status: None,
            progress: None,
            score_raw: None,
            notes: Some(notes.unwrap_or_default()),
        };
        let data: SaveNotesData = self
            .post_graphql(SAVE_ENTRY_MUTATION, vars, Some(token))
            .await?;
        let saved = data.saved.ok_or(AnilistError::MissingData)?;
        Ok(non_empty_trimmed(saved.notes))
    }

    pub async fn delete_entry(&self, token: &str, entry_id: EntryId) -> Result<bool, AnilistError> {
        #[derive(Deserialize)]
        struct DeleteData {
            #[serde(rename = "DeleteMediaListEntry")]
            deleted: Option<DeletedNode>,
        }
        #[derive(Deserialize)]
        struct DeletedNode {
            deleted: bool,
        }

        #[derive(Serialize)]
        struct DeleteEntryVars {
            id: u32,
        }

        let vars = DeleteEntryVars { id: entry_id.get() };
        let data: DeleteData = self
            .post_graphql(DELETE_ENTRY_MUTATION, vars, Some(token))
            .await?;
        Ok(data.deleted.is_some_and(|d| d.deleted))
    }

    pub async fn fetch_seasonal_anime(
        &self,
        season: AnimeSeason,
        year: i32,
        token: Option<&str>,
    ) -> Result<Vec<CatalogMedia>, AnilistError> {
        #[derive(Clone, Serialize)]
        #[serde(rename_all = "camelCase")]
        struct SeasonalVars<'a> {
            page: u32,
            per_page: u32,
            season: &'a str,
            season_year: i32,
        }

        let mut items = Vec::new();
        let mut seen_ids = HashSet::new();
        let season_str = season.graphql_value();

        for page in 1..=MAX_SEASONAL_PAGES {
            if page > 1 {
                tokio::time::sleep(CHUNK_PACE_DELAY).await;
            }
            let vars = SeasonalVars {
                page,
                per_page: SEASONAL_PER_PAGE,
                season: season_str,
                season_year: year,
            };
            let data: CatalogPageData = self
                .post_graphql_with_retry(SEASONAL_ANIME_QUERY, vars, token)
                .await?;
            let has_next = append_catalog_page(data, MediaType::Anime, &mut items, &mut seen_ids);
            if !has_next {
                break;
            }
        }

        Ok(items)
    }

    pub async fn search_media(
        &self,
        query: &str,
        media_type: MediaType,
        token: Option<&str>,
    ) -> Result<Vec<CatalogMedia>, AnilistError> {
        #[derive(Clone, Serialize)]
        #[serde(rename_all = "camelCase")]
        struct SearchMediaVars<'a> {
            page: u32,
            per_page: u32,
            search: &'a str,
            #[serde(rename = "type")]
            media_type: &'a str,
        }

        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }

        let vars = SearchMediaVars {
            page: 1,
            per_page: SEARCH_PER_PAGE,
            search: trimmed,
            media_type: media_type.graphql_value(),
        };
        let data: CatalogPageData = self
            .post_graphql_with_retry(SEARCH_MEDIA_QUERY, vars, token)
            .await?;
        let mut items = Vec::new();
        let mut seen_ids = HashSet::new();
        let _ = append_catalog_page_with_cover(
            data,
            media_type,
            &mut items,
            &mut seen_ids,
            resolve_browse_cover_url,
        );
        Ok(items)
    }

    pub async fn fetch_browse_anime(
        &self,
        season: AnimeSeason,
        year: i32,
        next_season: AnimeSeason,
        next_year: i32,
        token: Option<&str>,
    ) -> Result<BrowseFetch, AnilistError> {
        #[derive(Clone, Serialize)]
        #[serde(rename_all = "camelCase")]
        struct AnimeBrowseVars<'a> {
            per_page: u32,
            season: &'a str,
            season_year: i32,
            next_season: &'a str,
            next_year: i32,
        }
        #[derive(Debug, Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct AnimeBrowseData {
            trending: Option<CatalogPageNode>,
            season: Option<CatalogPageNode>,
            next_season: Option<CatalogPageNode>,
            popular: Option<CatalogPageNode>,
            top: Option<CatalogPageNode>,
        }

        let vars = AnimeBrowseVars {
            per_page: BROWSE_PER_PAGE,
            season: season.graphql_value(),
            season_year: year,
            next_season: next_season.graphql_value(),
            next_year,
        };
        let data: AnimeBrowseData = self
            .post_graphql_with_retry(&anime_browse_query(), vars, token)
            .await?;

        let (trending, trending_info) = decode_browse_section(data.trending, MediaType::Anime, 1);
        let (this_season, this_season_info) =
            decode_browse_section(data.season, MediaType::Anime, 1);
        let (next_season, next_season_info) =
            decode_browse_section(data.next_season, MediaType::Anime, 1);
        let (popular, popular_info) = decode_browse_section(data.popular, MediaType::Anime, 1);
        let (top_rated, top_rated_info) = decode_browse_section(data.top, MediaType::Anime, 1);

        Ok(BrowseFetch {
            bundle: BrowseBundle {
                trending,
                this_season,
                next_season,
                popular,
                top_rated,
            },
            page_infos: BrowsePageInfos {
                trending: trending_info,
                this_season: this_season_info,
                next_season: next_season_info,
                popular: popular_info,
                top_rated: top_rated_info,
            },
        })
    }

    pub async fn fetch_browse_manga(
        &self,
        token: Option<&str>,
    ) -> Result<BrowseFetch, AnilistError> {
        #[derive(Clone, Serialize)]
        #[serde(rename_all = "camelCase")]
        struct MangaBrowseVars {
            per_page: u32,
        }
        #[derive(Debug, Deserialize)]
        struct MangaBrowseData {
            trending: Option<CatalogPageNode>,
            popular: Option<CatalogPageNode>,
            top: Option<CatalogPageNode>,
        }

        let vars = MangaBrowseVars {
            per_page: BROWSE_PER_PAGE,
        };
        let data: MangaBrowseData = self
            .post_graphql_with_retry(&manga_browse_query(), vars, token)
            .await?;

        let (trending, trending_info) = decode_browse_section(data.trending, MediaType::Manga, 1);
        let (popular, popular_info) = decode_browse_section(data.popular, MediaType::Manga, 1);
        let (top_rated, top_rated_info) = decode_browse_section(data.top, MediaType::Manga, 1);

        Ok(BrowseFetch {
            bundle: BrowseBundle {
                trending,
                this_season: Vec::new(),
                next_season: Vec::new(),
                popular,
                top_rated,
            },
            page_infos: BrowsePageInfos {
                trending: trending_info,
                popular: popular_info,
                top_rated: top_rated_info,
                ..BrowsePageInfos::default()
            },
        })
    }

    pub async fn fetch_browse_page(
        &self,
        media_type: MediaType,
        section: BrowseSection,
        season: AnimeSeason,
        year: i32,
        page: NonZeroU32,
        token: Option<&str>,
    ) -> Result<BrowsePage, AnilistError> {
        #[derive(Clone, Serialize)]
        #[serde(rename_all = "camelCase")]
        struct BrowsePageVars<'a> {
            page: u32,
            per_page: u32,
            #[serde(skip_serializing_if = "Option::is_none")]
            season: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            season_year: Option<i32>,
        }

        let seasonal = media_type == MediaType::Anime && section.supports_season_step();
        let vars = BrowsePageVars {
            page: page.get(),
            per_page: BROWSE_PER_PAGE,
            season: seasonal.then(|| season.graphql_value()),
            season_year: seasonal.then_some(year),
        };
        let query = browse_page_query(media_type, section);
        let data: CatalogPageData = self.post_graphql_with_retry(&query, vars, token).await?;
        Ok(decode_browse_page(data.page, media_type, page.get()))
    }

    async fn post_graphql_with_retry<V: Serialize + Clone, D: for<'de> Deserialize<'de>>(
        &self,
        query: &str,
        variables: V,
        token: Option<&str>,
    ) -> Result<D, AnilistError> {
        match self.post_graphql(query, variables.clone(), token).await {
            Ok(data) => Ok(data),
            Err(err) if err.is_transient() && self.remaining_backoff_secs().is_none() => {
                tokio::time::sleep(READ_RETRY_DELAY).await;
                self.post_graphql(query, variables, token).await
            },
            Err(err) => Err(err),
        }
    }

    async fn post_graphql<V: Serialize, D: for<'de> Deserialize<'de>>(
        &self,
        query: &str,
        variables: V,
        token: Option<&str>,
    ) -> Result<D, AnilistError> {
        #[derive(Serialize)]
        struct GraphQlRequest<'a, V> {
            query: &'a str,
            variables: V,
        }

        if let Some(retry_after_secs) = self.remaining_backoff_secs() {
            return Err(AnilistError::RateLimited { retry_after_secs });
        }

        let http = self.http();
        let mut req = http
            .post(&self.endpoint)
            .header(ACCEPT, HeaderValue::from_static("application/json"))
            .json(&GraphQlRequest { query, variables });
        if let Some(tok) = token {
            let value = HeaderValue::from_str(&format!("Bearer {tok}"))
                .map_err(|_| AnilistError::GraphQl("invalid bearer token header".into()))?;
            req = req.header(AUTHORIZATION, value);
        }

        let resp = match req.send().await {
            Ok(resp) => resp,
            Err(err) => {
                self.reset_http_client();
                return Err(AnilistError::Http(err));
            },
        };
        let status = resp.status();
        let now_unix = crate::current_unix_secs();
        let (info, retry_hint) = parse_rate_limit_headers(resp.headers(), now_unix);
        self.record_rate_limit(status, info, retry_hint);

        if status == StatusCode::UNAUTHORIZED {
            return Err(AnilistError::Unauthorized);
        }
        if status == StatusCode::TOO_MANY_REQUESTS {
            let retry_after_secs = retry_hint
                .unwrap_or(DEFAULT_RETRY_AFTER_SECS)
                .clamp(1, MAX_BACKOFF_SECS);
            return Err(AnilistError::RateLimited { retry_after_secs });
        }

        let body = match resp.text().await {
            Ok(body) => body,
            Err(err) => {
                self.reset_http_client();
                return Err(AnilistError::Http(err));
            },
        };
        if !status.is_success() {
            if !matches!(status.as_u16(), 502..=504)
                && let Ok(envelope) =
                    serde_json::from_str::<GraphQlEnvelope<serde_json::Value>>(&body)
                && !envelope.errors.is_empty()
            {
                return Err(format_graphql_errors(&envelope.errors));
            }
            return Err(AnilistError::HttpStatus {
                status: status.as_u16(),
                body,
            });
        }

        let envelope: GraphQlEnvelope<D> = serde_json::from_str(&body)?;
        if !envelope.errors.is_empty() {
            return Err(format_graphql_errors(&envelope.errors));
        }

        envelope.data.ok_or(AnilistError::MissingData)
    }

    fn remaining_backoff_secs(&self) -> Option<u64> {
        let now = Instant::now();
        let mut tracker = self
            .rate_limit
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let until = tracker.blocked_until?;
        if now < until {
            Some((until - now).as_secs().max(1))
        } else {
            tracker.blocked_until = None;
            None
        }
    }

    fn record_rate_limit(&self, status: StatusCode, info: RateLimitInfo, retry_hint: Option<u64>) {
        let now = Instant::now();
        let mut tracker = self
            .rate_limit
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if info.limit.is_some() {
            tracker.info.limit = info.limit;
        }
        if info.remaining.is_some() {
            tracker.info.remaining = info.remaining;
        }
        if info.reset_at_unix.is_some() {
            tracker.info.reset_at_unix = info.reset_at_unix;
        }

        if status == StatusCode::TOO_MANY_REQUESTS {
            let wait = retry_hint
                .unwrap_or(DEFAULT_RETRY_AFTER_SECS)
                .clamp(1, MAX_BACKOFF_SECS);
            tracker.blocked_until = Some(now + Duration::from_secs(wait));
        } else if info.remaining == Some(0)
            && let Some(wait) = retry_hint
        {
            let capped = wait.clamp(1, MAX_BACKOFF_SECS);
            tracker.blocked_until = Some(now + Duration::from_secs(capped));
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SaveEntryVars {
    media_id: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<LibraryStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    progress: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    score_raw: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    notes: Option<String>,
}

fn build_save_entry_vars(
    media_id: MediaId,
    status: Option<LibraryStatus>,
    progress: Option<u32>,
    score: Option<ScoreUpdate>,
) -> SaveEntryVars {
    SaveEntryVars {
        media_id: media_id.get(),
        status,
        progress,
        score_raw: score.map(ScoreUpdate::to_score_raw),
        notes: None,
    }
}

fn parse_header_u32(headers: &HeaderMap, name: &str) -> Option<u32> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u32>().ok())
}

fn parse_header_u64(headers: &HeaderMap, name: &str) -> Option<u64> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
}

fn parse_rate_limit_headers(headers: &HeaderMap, now_unix: u64) -> (RateLimitInfo, Option<u64>) {
    let limit = parse_header_u32(headers, "x-ratelimit-limit");
    let remaining = parse_header_u32(headers, "x-ratelimit-remaining");
    let reset_at_unix = parse_header_u64(headers, "x-ratelimit-reset");
    let retry_after = parse_header_u64(headers, "retry-after");

    let retry_hint = retry_after.or_else(|| {
        reset_at_unix
            .and_then(|reset| reset.checked_sub(now_unix))
            .filter(|&s| s > 0)
    });

    (
        RateLimitInfo {
            limit,
            remaining,
            reset_at_unix,
        },
        retry_hint,
    )
}

fn deserialize_null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    T: Default + Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Option::<T>::deserialize(deserializer).map(Option::unwrap_or_default)
}

#[derive(Debug, Deserialize)]
struct GraphQlEnvelope<T> {
    data: Option<T>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    errors: Vec<GraphQlErrorItem>,
}

#[derive(Debug, Deserialize)]
struct GraphQlErrorItem {
    message: String,
    #[serde(default)]
    status: Option<u16>,
    #[serde(default)]
    validation: Option<std::collections::BTreeMap<String, Vec<String>>>,
}

fn is_auth_graphql_error(err: &GraphQlErrorItem) -> bool {
    err.status == Some(StatusCode::UNAUTHORIZED.as_u16())
        || err.message.eq_ignore_ascii_case("invalid token")
        || err.message.eq_ignore_ascii_case("unauthorized")
}

fn format_graphql_errors(errors: &[GraphQlErrorItem]) -> AnilistError {
    if errors.iter().any(is_auth_graphql_error) {
        return AnilistError::Unauthorized;
    }

    let msg = errors
        .iter()
        .map(|err| {
            let details: Vec<&str> = err
                .validation
                .iter()
                .flat_map(|fields| fields.values())
                .flat_map(|msgs| msgs.iter().map(String::as_str))
                .collect();
            if details.is_empty() {
                err.message.clone()
            } else {
                format!("{}: {}", err.message, details.join("; "))
            }
        })
        .collect::<Vec<_>>()
        .join("; ");

    AnilistError::GraphQl(msg)
}

#[derive(Debug, Deserialize)]
struct FullLibraryData {
    #[serde(rename = "MediaListCollection")]
    collection: Option<MediaListCollectionNode>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MediaListCollectionNode {
    has_next_chunk: Option<bool>,
    user: Option<CollectionUserNode>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    lists: Vec<MediaListGroupNode>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CollectionUserNode {
    media_list_options: Option<MediaListOptionsNode>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MediaListOptionsNode {
    score_format: Option<ScoreFormat>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MediaListGroupNode {
    status: Option<LibraryStatus>,
    is_custom_list: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    entries: Vec<MediaListEntryNode>,
}

#[derive(Debug, Deserialize)]
struct MediaListEntryNode {
    id: Option<NonZeroU32>,
    status: Option<LibraryStatus>,
    progress: Option<u32>,
    score: Option<f64>,
    #[serde(default)]
    notes: Option<String>,
    media: Option<MediaNode>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MediaNode {
    id: NonZeroU32,
    title: MediaTitleNode,
    site_url: Option<String>,
    episodes: Option<u32>,
    chapters: Option<u32>,
    description: Option<String>,
    status: Option<String>,
    next_airing_episode: Option<NextAiringEpisodeNode>,
    average_score: Option<u8>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    genres: Vec<String>,
    cover_image: Option<CoverImageNode>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NextAiringEpisodeNode {
    episode: Option<NonZeroU32>,
    airing_at: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MediaTitleNode {
    user_preferred: Option<String>,
    english: Option<String>,
    romaji: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CoverImageNode {
    extra_large: Option<String>,
    large: Option<String>,
    medium: Option<String>,
}

fn non_empty_trimmed(opt: Option<String>) -> Option<String> {
    opt.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else if trimmed.len() == s.len() {
            Some(s)
        } else {
            Some(trimmed.to_owned())
        }
    })
}

fn resolve_titles(raw: MediaTitleNode) -> (String, Option<String>) {
    let preferred = non_empty_trimmed(raw.user_preferred);
    let english = non_empty_trimmed(raw.english);
    let romaji = non_empty_trimmed(raw.romaji);

    let title = preferred
        .or_else(|| english.clone())
        .or_else(|| romaji.clone())
        .unwrap_or_else(|| "Unknown Title".to_owned());

    let alt_title = [english, romaji]
        .into_iter()
        .flatten()
        .find(|candidate| candidate != &title);

    (title, alt_title)
}

#[derive(Debug, Deserialize)]
struct CatalogPageData {
    #[serde(rename = "Page")]
    page: Option<CatalogPageNode>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CatalogPageNode {
    page_info: Option<PageInfoNode>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    media: Vec<CatalogMediaNode>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfoNode {
    current_page: Option<u32>,
    last_page: Option<u32>,
    total: Option<u32>,
    has_next_page: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct StudioNameNode {
    name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct StudioConnectionNode {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    nodes: Vec<StudioNameNode>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CatalogMediaNode {
    id: NonZeroU32,
    #[serde(rename = "type")]
    media_type: Option<String>,
    format: Option<String>,
    season: Option<AnimeSeason>,
    season_year: Option<i32>,
    title: MediaTitleNode,
    site_url: Option<String>,
    episodes: Option<u32>,
    chapters: Option<u32>,
    description: Option<String>,
    status: Option<String>,
    next_airing_episode: Option<NextAiringEpisodeNode>,
    average_score: Option<u8>,
    popularity: Option<u32>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    genres: Vec<String>,
    studios: Option<StudioConnectionNode>,
    cover_image: Option<CoverImageNode>,
}

fn resolve_cover_url(cover: Option<CoverImageNode>) -> Option<String> {
    cover.and_then(|c| c.extra_large.or(c.large).or(c.medium))
}

fn resolve_browse_cover_url(cover: Option<CoverImageNode>) -> Option<String> {
    cover.and_then(|c| c.large.or(c.extra_large).or(c.medium))
}

fn resolve_main_studio(studios: Option<StudioConnectionNode>) -> Option<String> {
    studios.and_then(|conn| {
        conn.nodes
            .into_iter()
            .find_map(|n| non_empty_trimmed(n.name))
    })
}

fn resolve_next_airing(
    media_type: MediaType,
    node: Option<NextAiringEpisodeNode>,
) -> Option<NextAiringEpisode> {
    match media_type {
        MediaType::Anime => node.and_then(|n| {
            Some(NextAiringEpisode {
                episode: n.episode?,
                airing_at: n.airing_at?,
            })
        }),
        MediaType::Manga => None,
    }
}

fn decode_page_info(
    info: Option<PageInfoNode>,
    requested_page: u32,
    item_count: usize,
) -> BrowsePageInfo {
    match info {
        Some(info) => BrowsePageInfo {
            current_page: info.current_page.unwrap_or(requested_page).max(1),
            last_page: info.last_page,
            total: info.total,
            has_next_page: info.has_next_page.unwrap_or(false),
        },
        None => BrowsePageInfo {
            has_next_page: item_count >= BROWSE_PER_PAGE as usize,
            ..BrowsePageInfo::first(requested_page)
        },
    }
}

fn decode_browse_section(
    page: Option<CatalogPageNode>,
    fallback_type: MediaType,
    requested_page: u32,
) -> (Vec<CatalogMedia>, BrowsePageInfo) {
    let hint = page.as_ref().and_then(|p| p.page_info.clone());
    let items = decode_catalog_page(page, fallback_type);
    let info = decode_page_info(hint, requested_page, items.len());
    (items, info)
}

fn decode_browse_page(
    page: Option<CatalogPageNode>,
    fallback_type: MediaType,
    requested_page: u32,
) -> BrowsePage {
    let (items, info) = decode_browse_section(page, fallback_type, requested_page);
    BrowsePage { items, info }
}

fn decode_catalog_page(
    page: Option<CatalogPageNode>,
    fallback_type: MediaType,
) -> Vec<CatalogMedia> {
    let Some(page) = page else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(page.media.len());
    let mut seen_ids = HashSet::with_capacity(page.media.len());
    let _ = append_catalog_page_node(Some(page), fallback_type, &mut out, &mut seen_ids);
    out
}

fn append_catalog_page(
    data: CatalogPageData,
    fallback_type: MediaType,
    out: &mut Vec<CatalogMedia>,
    seen_ids: &mut HashSet<MediaId>,
) -> bool {
    append_catalog_page_with_cover(data, fallback_type, out, seen_ids, resolve_browse_cover_url)
}

fn append_catalog_page_with_cover(
    data: CatalogPageData,
    fallback_type: MediaType,
    out: &mut Vec<CatalogMedia>,
    seen_ids: &mut HashSet<MediaId>,
    cover_resolver: fn(Option<CoverImageNode>) -> Option<String>,
) -> bool {
    append_catalog_page_node_with_cover(data.page, fallback_type, out, seen_ids, cover_resolver)
}

fn append_catalog_page_node(
    page: Option<CatalogPageNode>,
    fallback_type: MediaType,
    out: &mut Vec<CatalogMedia>,
    seen_ids: &mut HashSet<MediaId>,
) -> bool {
    append_catalog_page_node_with_cover(
        page,
        fallback_type,
        out,
        seen_ids,
        resolve_browse_cover_url,
    )
}

fn append_catalog_page_node_with_cover(
    page: Option<CatalogPageNode>,
    fallback_type: MediaType,
    out: &mut Vec<CatalogMedia>,
    seen_ids: &mut HashSet<MediaId>,
    cover_resolver: fn(Option<CoverImageNode>) -> Option<String>,
) -> bool {
    let Some(page) = page else {
        return false;
    };
    let has_next_page = page
        .page_info
        .and_then(|p| p.has_next_page)
        .unwrap_or(false);

    for node in page.media {
        let media_id = MediaId(node.id);
        if !seen_ids.insert(media_id) {
            continue;
        }
        let media_type = match node.media_type.as_deref() {
            Some("MANGA") => MediaType::Manga,
            Some("ANIME") => MediaType::Anime,
            _ => fallback_type,
        };
        let (title, alt_title) = resolve_titles(node.title);
        let episodes = match media_type {
            MediaType::Anime => node.episodes,
            MediaType::Manga => node.chapters,
        };
        let next_airing = resolve_next_airing(media_type, node.next_airing_episode);
        out.push(CatalogMedia {
            id: media_id,
            media_type,
            title,
            alt_title,
            episodes,
            release_status: node.status.unwrap_or_else(|| "UNKNOWN".to_owned()),
            format: node.format,
            season: node.season,
            season_year: node.season_year,
            next_airing,
            average_score: node.average_score,
            popularity: node.popularity,
            genres: node.genres,
            studio: resolve_main_studio(node.studios),
            description_text: clean_description(node.description.as_deref()),
            cover_url: cover_resolver(node.cover_image),
            site_url: node.site_url,
        });
    }

    has_next_page
}

fn merge_library_chunk(
    data: FullLibraryData,
    media_type: MediaType,
    grouped: &mut [Vec<AnimeItem>; 6],
    seen_ids: &mut HashSet<MediaId>,
    score_format: &mut Option<ScoreFormat>,
) -> bool {
    let Some(collection) = data.collection else {
        return false;
    };
    let has_next_chunk = collection.has_next_chunk.unwrap_or(false);
    if score_format.is_none() {
        *score_format = collection
            .user
            .and_then(|u| u.media_list_options)
            .and_then(|opts| opts.score_format);
    }

    // Process default status lists first, then custom lists so entries hidden
    // from default status lists are still included without duplicating others.
    let (custom_lists, default_lists): (Vec<_>, Vec<_>) = collection
        .lists
        .into_iter()
        .partition(|group| group.is_custom_list == Some(true));

    for group in default_lists.into_iter().chain(custom_lists) {
        for raw_entry in group.entries {
            let Some(status) = raw_entry.status.or(group.status) else {
                continue;
            };
            let Some(media) = raw_entry.media else {
                continue;
            };
            let media_id = MediaId(media.id);
            if !seen_ids.insert(media_id) {
                continue;
            }

            let (title, alt_title) = resolve_titles(media.title);
            let cover_url = resolve_cover_url(media.cover_image);
            let total_units = match media_type {
                MediaType::Anime => media.episodes,
                MediaType::Manga => media.chapters,
            };
            let next_airing = resolve_next_airing(media_type, media.next_airing_episode);

            let item = AnimeItem::new(
                media_id,
                title,
                alt_title,
                total_units,
                media.status.unwrap_or_else(|| "UNKNOWN".to_owned()),
                media.average_score,
                media.genres,
                clean_description(media.description.as_deref()),
                cover_url,
                media.site_url,
                LibraryEntry {
                    id: raw_entry.id.map(EntryId),
                    status,
                    progress: raw_entry.progress.unwrap_or(0),
                    score: raw_entry.score.and_then(ScoreRaw::from_api_raw),
                },
            )
            .with_next_airing(next_airing)
            .with_notes(raw_entry.notes);

            grouped[status.index()].push(item);
        }
    }

    has_next_chunk
}

#[cfg(test)]
fn build_library_collection(data: FullLibraryData) -> LibraryCollection {
    let mut grouped: [Vec<AnimeItem>; 6] = Default::default();
    let mut seen_ids = HashSet::new();
    let mut score_format = None;
    merge_library_chunk(
        data,
        MediaType::Anime,
        &mut grouped,
        &mut seen_ids,
        &mut score_format,
    );
    LibraryCollection::from_array(grouped, score_format)
}

#[cfg(test)]
mod tests;
