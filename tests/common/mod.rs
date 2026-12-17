//! Shared fixtures, builders, and `TestBackend` render helpers for integration tests.

#![allow(dead_code)]

use std::num::NonZeroU32;

use anits::config::{AppConfig, AuthSession};
use anits::domain::{
    AnimeItem, AnimeSeason, BrowseBundle, BrowseViewMode, CatalogMedia, EntryId, LibraryCollection,
    LibraryEntry, LibraryStatus, MediaId, MediaType, ScoreRaw,
};
use anits::{AppCommand, AppEvent, AppState};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

pub(crate) fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

pub(crate) fn ctrl_key(ch: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL)
}

pub(crate) fn left_click(column: u16, row: u16) -> MouseEvent {
    MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    }
}

pub(crate) fn media_id(raw: u32) -> MediaId {
    MediaId(NonZeroU32::new(raw).expect("non-zero media id"))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn make_anime_item(
    id: u32,
    status: LibraryStatus,
    title: &str,
    alt_title: Option<&str>,
    genres: &[&str],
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
        genres.iter().map(|s| (*s).to_owned()).collect(),
        "Sample synopsis for integration tests.".to_owned(),
        Some(format!("https://cdn.anilist.co/cover/{id}.jpg")),
        Some(format!("https://anilist.co/anime/{id}")),
        LibraryEntry {
            id: NonZeroU32::new(id + 1000).map(EntryId),
            status,
            progress,
            score,
        },
    )
}

pub(crate) fn make_catalog_item(id: u32, media_type: MediaType, title: &str) -> CatalogMedia {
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
        average_score: Some(80 + u8::try_from(id % 18).unwrap_or(0)),
        popularity: Some(50_000_u32.saturating_sub(id * 100)),
        genres: vec!["Action".to_owned(), "Drama".to_owned()],
        studio: None,
        description_text: format!("Synopsis for {title}."),
        cover_url: Some(format!("https://cdn.anilist.co/cover/{id}.jpg")),
        site_url: Some(format!("https://anilist.co/anime/{id}")),
    }
}

pub(crate) fn authenticated_state(username: Option<&str>, library: LibraryCollection) -> AppState {
    let auth = AuthSession {
        access_token: Some("tok-test".to_owned()),
        client_id: Some("cid-test".to_owned()),
        username: username.map(ToOwned::to_owned),
    };
    let mut state = AppState::from_config(AppConfig::default(), auth);
    state.library = library;
    state.rebuild_visible_rows();
    state
}

pub(crate) fn populate_browse(state: &mut AppState, item_count: usize) {
    let cmds = state.open_seasonals();
    let request_seq = cmds
        .iter()
        .find_map(|c| match c {
            AppCommand::FetchBrowse { request_seq, .. } => Some(*request_seq),
            _ => None,
        })
        .unwrap_or(1);

    let items: Vec<CatalogMedia> = (1..=item_count)
        .map(|i| {
            let id = u32::try_from(i + 100).expect("catalog id");
            make_catalog_item(id, MediaType::Anime, &format!("Browse Title {i}"))
        })
        .collect();
    let bundle = BrowseBundle {
        trending: items.clone(),
        this_season: items.clone(),
        next_season: items.clone(),
        popular: items.clone(),
        top_rated: items,
    };
    let _ = state.apply_event(AppEvent::BrowseLoaded {
        epoch: 0,
        request_seq,
        media_type: MediaType::Anime,
        season: state.seasonals.season,
        year: state.seasonals.year,
        fetch: anits::domain::BrowseFetch {
            bundle,
            page_infos: anits::domain::BrowsePageInfos::default(),
        },
        rate_limit: anits::RateLimitInfo::default(),
    });
    assert_eq!(state.seasonals.view_mode, BrowseViewMode::Carousel);
}

pub(crate) fn render_at(state: &mut AppState, width: u16, height: u16) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("test terminal");
    terminal
        .draw(|frame| anits::ui::render(frame, state))
        .expect("render");
    terminal.backend().buffer().clone()
}

pub(crate) fn buffer_to_string(buf: &Buffer) -> String {
    let mut out = String::new();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

pub(crate) fn row_string(buf: &Buffer, y: u16) -> String {
    let area = buf.area;
    (area.x..area.right())
        .map(|x| buf[(x, y)].symbol())
        .collect()
}

pub(crate) fn rect_row_string(buf: &Buffer, rect: Rect, y: u16) -> String {
    (rect.x..rect.right())
        .map(|x| buf[(x, y)].symbol())
        .collect()
}

pub(crate) fn rect_string(buf: &Buffer, rect: Rect) -> String {
    (rect.y..rect.bottom())
        .map(|y| rect_row_string(buf, rect, y))
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn find_text_origin(buf: &Buffer, needle: &str) -> (u16, u16) {
    for y in 0..buf.area.height {
        let mut row = String::with_capacity(buf.area.width as usize);
        for x in 0..buf.area.width {
            row.push_str(buf[(x, y)].symbol());
        }
        if let Some(byte_pos) = row.find(needle) {
            let col = u16::try_from(row[..byte_pos].chars().count()).expect("column fits u16");
            return (col, y);
        }
    }
    panic!(
        "expected {needle:?} in rendered buffer:\n{}",
        buffer_to_string(buf)
    );
}
