//! Shared builders and terminal helpers for crate-internal unit tests.

#![allow(dead_code)]

use std::num::NonZeroU32;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::backend::TestBackend;

use crate::app::AppState;
use crate::config::{AuthSession, ThemePalette};
use crate::domain::{
    AnimeItem, AnimeSeason, CatalogMedia, EntryId, LibraryCollection, LibraryEntry, LibraryStatus,
    MediaId, MediaType, ScoreRaw,
};

pub(crate) fn media_id(id: u32) -> MediaId {
    MediaId(NonZeroU32::new(id).expect("non-zero media id"))
}

pub(crate) fn entry_id(id: u32) -> EntryId {
    EntryId(NonZeroU32::new(id).expect("non-zero entry id"))
}

pub(crate) fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

pub(crate) fn ctrl(ch: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL)
}

pub(crate) fn sample_anime_item(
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

pub(crate) fn sample_catalog_media(
    id: u32,
    title: &str,
    media_type: MediaType,
) -> CatalogMedia {
    CatalogMedia {
        id: media_id(id),
        media_type,
        title: title.to_owned(),
        alt_title: Some(format!("{title} Alt")),
        episodes: Some(12),
        release_status: "RELEASING".to_owned(),
        format: Some(if media_type == MediaType::Anime {
            "TV".to_owned()
        } else {
            "MANGA".to_owned()
        }),
        season: (media_type == MediaType::Anime).then_some(AnimeSeason::Fall),
        season_year: Some(2026),
        next_airing: None,
        average_score: Some(85),
        popularity: Some(50_000),
        genres: vec!["Action".to_owned(), "Fantasy".to_owned()],
        studio: (media_type == MediaType::Anime).then(|| "Madhouse".to_owned()),
        description_text: format!("Synopsis for {title}."),
        cover_url: Some(format!("https://img.example.com/{id}.jpg")),
        site_url: Some(format!("https://anilist.co/anime/{id}")),
    }
}

pub(crate) fn authenticated_state(library: LibraryCollection) -> AppState {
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

pub(crate) fn buffer_to_string(backend: &TestBackend) -> String {
    let buf = backend.buffer();
    let mut out = String::with_capacity(
        buf.area.width as usize * buf.area.height as usize + buf.area.height as usize,
    );
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            if let Some(cell) = buf.cell((x, y)) {
                out.push_str(cell.symbol());
            }
        }
        out.push('\n');
    }
    out
}
