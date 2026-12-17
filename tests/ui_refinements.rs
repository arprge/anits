//! Black-box Ratatui `TestBackend` UI integration tests.
//!
//! These tests assert behavioral and layout invariants (no panics, clamping, hitbox click
//! transitions, scroll updates, key data visibility) rather than exact copy or spacing so
//! legitimate UI tweaks don't trigger false failures.

mod common;

use std::collections::HashMap;

use anits::config::{ScoreFormatPreference, TerminalTintMode};
use anits::domain::{
    AnimeItem, BrowseSection, LibraryCollection, LibraryStatus, MediaType, ScoreRaw,
};
use anits::{ActiveModal, AppPage, FilterScope, FocusPane};
use common::{
    authenticated_state, ctrl_key, key, left_click, make_anime_item, populate_browse,
    rect_row_string, rect_string, render_at, row_string,
};
use crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::Color;

fn make_item(
    id: u32,
    status: LibraryStatus,
    title: &str,
    progress: u32,
    episodes: Option<u32>,
) -> AnimeItem {
    make_anime_item(
        id,
        status,
        title,
        None,
        &["Action", "Fantasy"],
        progress,
        episodes,
        ScoreRaw::new(85),
    )
}

fn sample_library() -> LibraryCollection {
    let mut lists = HashMap::new();
    lists.insert(
        LibraryStatus::Watching,
        vec![
            make_item(
                1,
                LibraryStatus::Watching,
                "Frieren: Beyond Journey's End",
                14,
                Some(28),
            ),
            make_item(2, LibraryStatus::Watching, "Dandadan", 6, Some(12)),
        ],
    );
    lists.insert(
        LibraryStatus::Planning,
        vec![make_item(
            3,
            LibraryStatus::Planning,
            "Dungeon Meshi",
            0,
            Some(24),
        )],
    );
    LibraryCollection::from_lists(lists)
}

#[test]
fn browse_grid_scroll_and_card_click_selection() {
    for (w, h) in [(80u16, 24u16), (100, 30), (120, 40), (140, 45)] {
        let mut state = authenticated_state(Some("nkaet"), sample_library());
        populate_browse(&mut state, 25);

        let buf_top = render_at(&mut state, w, h);
        let grid_area = state.layout.table_pane;
        assert!(
            grid_area.width > 0 && grid_area.height >= 4,
            "viewport {w}x{h}: invalid grid_area {grid_area:?}"
        );

        let bottom_y = grid_area.bottom() - 1;
        let thumb_cols_start: Vec<u16> = (grid_area.x..grid_area.right())
            .filter(|&x| buf_top[(x, bottom_y)].symbol() == "━")
            .collect();
        assert!(
            !thumb_cols_start.is_empty(),
            "viewport {w}x{h}: expected horizontal scrollbar thumb ━ on overflowing shelf"
        );

        let bottom_top = rect_row_string(&buf_top, grid_area, bottom_y);
        assert!(
            bottom_top.contains(" of 25"),
            "viewport {w}x{h}: expected overflow count in bottom border, got {bottom_top:?}"
        );

        // Sideways 'l' steps right without pre-scrolling until moving past the last visible card.
        let visible_cols = state.seasonals.grid_cols.max(1);
        for step in 1..visible_cols {
            let _ = state.handle_key(key(KeyCode::Char('l')));
            let _ = render_at(&mut state, w, h);
            assert_eq!(state.seasonals.selected, step);
            assert_eq!(
                state.seasonals.offset, 0,
                "viewport {w}x{h}: should not pre-scroll while selecting visible card {step}/{visible_cols}"
            );
        }
        // Moving one step past the last visible card scrolls by 1.
        let _ = state.handle_key(key(KeyCode::Char('l')));
        let _ = render_at(&mut state, w, h);
        assert_eq!(state.seasonals.selected, visible_cols);
        assert_eq!(
            state.seasonals.offset, 1,
            "viewport {w}x{h}: should scroll once selection moves past the last visible card"
        );

        // Jumping to the end moves the horizontal scrollbar thumb right and updates the range cue.
        let _ = state.handle_key(key(KeyCode::Char('G')));
        let buf_end = render_at(&mut state, w, h);
        let bottom_end = rect_row_string(&buf_end, grid_area, bottom_y);
        assert!(
            bottom_end.contains("25 of 25"),
            "viewport {w}x{h}: expected end range cue after 'G', got {bottom_end:?}"
        );
        let thumb_cols_end: Vec<u16> = (grid_area.x..grid_area.right())
            .filter(|&x| buf_end[(x, bottom_y)].symbol() == "━")
            .collect();
        assert!(
            thumb_cols_end.last() > thumb_cols_start.first(),
            "viewport {w}x{h}: horizontal scrollbar thumb should move right on scroll"
        );

        // Recorded cards must lie inside the grid pane and fill full inner height.
        let cards: Vec<(Rect, usize)> = state.layout.grid_cards.iter().flatten().copied().collect();
        assert!(!cards.is_empty(), "viewport {w}x{h}: expected grid cards");
        for &(rect, _) in &cards {
            assert!(
                rect.width > 0
                    && rect.height == grid_area.height.saturating_sub(2)
                    && rect.x >= grid_area.x
                    && rect.right() <= grid_area.right()
                    && rect.y >= grid_area.y
                    && rect.bottom() <= grid_area.bottom(),
                "viewport {w}x{h}: card {rect:?} outside grid {grid_area:?}"
            );
        }
    }

    // Non-overflowing shelf omits horizontal scrollbar and overflow range cue.
    {
        let mut state = authenticated_state(Some("nkaet"), sample_library());
        populate_browse(&mut state, 2);
        let buf = render_at(&mut state, 100, 30);
        let grid_area = state.layout.table_pane;
        let bottom_y = grid_area.bottom() - 1;
        for x in grid_area.x..grid_area.right() {
            assert_ne!(buf[(x, bottom_y)].symbol(), "━");
        }
        assert!(
            !rect_row_string(&buf, grid_area, bottom_y).contains(" of "),
            "non-overflowing shelf should omit range cue"
        );
    }

    // Clicking a recorded card selects that exact media item.
    let mut state = authenticated_state(Some("nkaet"), sample_library());
    populate_browse(&mut state, 25);
    let _ = render_at(&mut state, 140, 45);
    let &(target_rect, target_idx) = state
        .layout
        .grid_cards
        .iter()
        .flatten()
        .last()
        .expect("at least one grid card");
    let outcome = state.handle_mouse(left_click(
        target_rect.x + target_rect.width / 2,
        target_rect.y + target_rect.height / 2,
    ));
    assert!(outcome.changed);
    assert_eq!(state.seasonals.selected, target_idx);
}

#[test]
fn browse_layout_adapts_to_viewport_and_section_tabs_switch_on_click() {
    let mut state = authenticated_state(Some("nkaet"), sample_library());
    populate_browse(&mut state, 20);

    // Wide: carousel on top-left, Browse switcher on bottom-left, and a unified mirrored-L (┘)
    // Info (top-right) + Synopsis (bottom-right) card with tight margins and no dead gaps.
    for (w, h) in [(100u16, 30u16), (120, 36), (140, 45)] {
        let mut s = authenticated_state(Some("nkaet"), sample_library());
        populate_browse(&mut s, 20);
        let buf = render_at(&mut s, w, h);
        let grid = s.layout.table_pane;
        let info_arm = s.layout.details_info_area;
        let syn_foot = s.layout.details_pane;
        let switcher = s.layout.sidebar_pane;
        let footer = s.layout.footer_area;

        assert_eq!(
            grid.x, 1,
            "{w}x{h}: expected tight 1-col left outer margin, got {grid:?}"
        );
        assert_eq!(
            info_arm.x,
            grid.right() + 1,
            "{w}x{h}: expected 1-col gutter between carousel and right Info arm"
        );
        assert_eq!(
            info_arm.right(),
            w - 1,
            "{w}x{h}: expected Info arm flush with right margin"
        );
        assert_eq!(
            info_arm.y, grid.y,
            "{w}x{h}: expected Info arm aligned with top of carousel"
        );
        assert_eq!(
            info_arm.bottom(),
            syn_foot.y,
            "{w}x{h}: expected Info arm seamlessly connected to bottom Synopsis foot"
        );
        assert_eq!(
            switcher.x, 1,
            "{w}x{h}: expected Browse switcher on bottom-left"
        );
        assert_eq!(
            switcher.y,
            grid.bottom(),
            "{w}x{h}: expected no dead blank row between carousel and bottom row"
        );
        assert_eq!(
            syn_foot.y, switcher.y,
            "{w}x{h}: expected Switcher and Synopsis foot aligned on bottom row"
        );
        assert_eq!(
            syn_foot.x,
            switcher.right() + 1,
            "{w}x{h}: expected tight 1-col gutter between Switcher and Synopsis foot"
        );
        assert_eq!(
            syn_foot.right(),
            w - 1,
            "{w}x{h}: expected Synopsis foot flush with right edge"
        );
        assert_eq!(
            syn_foot.bottom(),
            footer.y,
            "{w}x{h}: expected no dead blank gap between bottom panels and footer"
        );
        assert_eq!(
            buf[(info_arm.x, syn_foot.y)].symbol(),
            "╯",
            "{w}x{h}: expected concave mirrored-L corner ╯ joining Info arm and Synopsis foot"
        );
        assert!(
            grid.height >= 14,
            "{w}x{h}: expected balanced carousel height (>=14 rows), got {}",
            grid.height
        );
        assert!(
            syn_foot.height >= 10,
            "{w}x{h}: expected spacious Synopsis foot (>=10 rows), got {}",
            syn_foot.height
        );
        let syn_text = rect_string(&buf, syn_foot);
        assert!(
            syn_text.contains("Synopsis"),
            "{w}x{h}: expected labeled Synopsis section in bottom foot:\n{syn_text}"
        );
        let cards: Vec<Rect> = s
            .layout
            .grid_cards
            .iter()
            .flatten()
            .map(|&(r, _)| r)
            .collect();
        assert!(cards.len() >= 2 && cards[1].x == cards[0].right());
    }

    // Clicking row 1 ("This Season") in the bottom-left Switcher switches BrowseSection.
    let _ = render_at(&mut state, 140, 45);
    let lists = state.layout.sidebar_lists;
    assert!(lists.height >= 2, "expected sidebar_lists hit area");
    let click = state.handle_mouse(left_click(lists.x + 2, lists.y + 1));
    assert!(click.changed);
    assert_eq!(state.seasonals.section, BrowseSection::ThisSeason);

    // Narrow: compact tab strip on top, carousel, and Info preview stacked below.
    let _ = render_at(&mut state, 80, 24);
    assert!(
        state.layout.details_pane.y >= state.layout.table_pane.bottom(),
        "expected stacked preview below grid at 80x24"
    );
    let tab_rect = state
        .layout
        .browse_tabs
        .iter()
        .flatten()
        .find(|&&(_, sec)| sec == BrowseSection::Popular)
        .map(|&(rect, _)| rect)
        .expect("Popular tab hitbox recorded on narrow viewport");
    let tab_click = state.handle_mouse(left_click(tab_rect.x + 1, tab_rect.y));
    assert!(tab_click.changed);
    assert_eq!(state.seasonals.section, BrowseSection::Popular);
}

#[test]
fn top_bar_username_hitboxes_and_filter_interaction() {
    // Username renders when present, and empty/whitespace usernames omit dangling '@'.
    for (raw_user, expect_at) in [
        (Some("nkaet"), true),
        (Some(""), false),
        (Some("   "), false),
        (None, false),
    ] {
        let mut state = authenticated_state(raw_user, sample_library());
        let buf = render_at(&mut state, 100, 30);
        let top = row_string(&buf, 0);
        assert_eq!(
            top.contains('@'),
            expect_at,
            "username={raw_user:?}: top={top:?}"
        );
        if let Some(u) = raw_user.filter(|s| !s.trim().is_empty()) {
            assert!(top.contains(u), "expected {u:?} in top bar: {top:?}");
        }
    }

    // Even with a very long username on compact widths, toggle hitboxes stay aligned and functional.
    let long_user = "averylonganilistusername_12345";
    for (w, h) in [(80u16, 24u16), (70, 24)] {
        let mut state = authenticated_state(Some(long_user), sample_library());
        let buf = render_at(&mut state, w, h);
        let media_rect = state.layout.media_toggle;
        let browse_rect = state.layout.seasonals_toggle;
        assert!(media_rect.width > 0 && browse_rect.width > 0, "{w}x{h}");
        assert_eq!(
            rect_row_string(&buf, media_rect, media_rect.y),
            "Anime / Manga",
            "media_toggle hitbox drift at {w}x{h}"
        );
        assert_eq!(
            rect_row_string(&buf, browse_rect, browse_rect.y),
            " Browse ",
            "seasonals_toggle hitbox drift at {w}x{h}"
        );

        let media_click = state.handle_mouse(left_click(media_rect.x + 1, media_rect.y));
        assert!(media_click.changed);
        assert_eq!(state.media_type, MediaType::Manga);

        let browse_click = state.handle_mouse(left_click(browse_rect.x + 1, browse_rect.y));
        assert!(browse_click.changed);
        assert_eq!(state.page, AppPage::Seasonals);

        // On Browse, the right-side Library pill returns to Library.
        let browse_buf = render_at(&mut state, w, h);
        let lib_rect = state.layout.seasonals_toggle;
        assert_eq!(
            rect_row_string(&browse_buf, lib_rect, lib_rect.y),
            " Library ",
            "library pill hitbox drift on Browse at {w}x{h}"
        );
        let back_click = state.handle_mouse(left_click(lib_rect.x + 1, lib_rect.y));
        assert!(back_click.changed);
        assert_eq!(state.page, AppPage::Library);
    }

    // Clicking the filter bar activates search, typed text appears, and Ctrl+A toggles scope.
    let mut state = authenticated_state(Some("nkaet"), sample_library());
    let _ = render_at(&mut state, 120, 36);
    let fb = state.layout.filter_bar;
    assert!(fb.width > 0);
    let click = state.handle_mouse(left_click(fb.x + 1, fb.y));
    assert!(click.changed && state.filter_active);

    for ch in "frieren".chars() {
        let _ = state.handle_key(key(KeyCode::Char(ch)));
    }
    let _ = state.handle_key(ctrl_key('a'));
    assert_eq!(state.filter_scope, FilterScope::AllLists);

    let buf = render_at(&mut state, 120, 36);
    let fb_text = rect_row_string(&buf, state.layout.filter_bar, state.layout.filter_bar.y);
    assert!(
        fb_text.contains("frieren"),
        "expected active query in filter bar, got {fb_text:?}"
    );
    assert!(
        fb_text.contains("All"),
        "expected All scope indicator in filter bar, got {fb_text:?}"
    );
}

#[test]
fn footers_render_and_reflect_media_type_across_viewports() {
    for (w, h) in [(60u16, 20u16), (80, 24), (100, 30), (140, 45)] {
        let mut state = authenticated_state(Some("nkaet"), sample_library());
        state.focus = FocusPane::Table;

        let anime_buf = render_at(&mut state, w, h);
        let anime_footer = row_string(&anime_buf, h - 1);
        assert!(
            !anime_footer.trim().is_empty(),
            "empty Library footer at {w}x{h}"
        );
        if w >= 80 {
            assert!(
                anime_footer.contains("Ep"),
                "expected episode unit in Anime footer at {w}x{h}, got {anime_footer:?}"
            );
        }

        let _ = state.handle_key(key(KeyCode::Char('m')));
        state.toast = None;
        let manga_buf = render_at(&mut state, w, h);
        let manga_footer = row_string(&manga_buf, h - 1);
        if w >= 80 {
            assert!(
                manga_footer.contains("Ch"),
                "expected chapter unit in Manga footer at {w}x{h}, got {manga_footer:?}"
            );
        }

        // Browse footer renders cleanly at all widths and displays "t Grid view" / "t List view" / "t Carousel view".
        populate_browse(&mut state, 10);
        let browse_buf = render_at(&mut state, w, h);
        let browse_footer = row_string(&browse_buf, h - 1);
        assert!(
            !browse_footer.trim().is_empty(),
            "empty Browse footer at {w}x{h}"
        );
        if w >= 60 {
            assert!(
                browse_footer.contains("t Grid view"),
                "expected 't Grid view' hint in Browse Carousel footer at {w}x{h}, got {browse_footer:?}"
            );
        }
        let _ = state.handle_key(key(KeyCode::Char('t')));
        state.toast = None;
        let browse_grid_buf = render_at(&mut state, w, h);
        let browse_grid_footer = row_string(&browse_grid_buf, h - 1);
        if w >= 60 {
            assert!(
                browse_grid_footer.contains("t List view"),
                "expected 't List view' hint in Browse Grid footer at {w}x{h}, got {browse_grid_footer:?}"
            );
        }
        let _ = state.handle_key(key(KeyCode::Char('t')));
        state.toast = None;
        let browse_list_buf = render_at(&mut state, w, h);
        let browse_list_footer = row_string(&browse_list_buf, h - 1);
        if w >= 60 {
            assert!(
                browse_list_footer.contains("t Carousel view"),
                "expected 't Carousel view' hint in Browse List footer at {w}x{h}, got {browse_list_footer:?}"
            );
        }
    }
}

#[test]
fn help_modal_clamps_displays_sections_and_handles_settings_clicks() {
    // Clamps safely from tiny to wide terminals without panic.
    for (w, h) in [
        (20u16, 8u16),
        (60, 20),
        (80, 24),
        (93, 30),
        (100, 32),
        (140, 45),
    ] {
        let mut state = authenticated_state(Some("nkaet"), sample_library());
        let _ = state.handle_key(key(KeyCode::Char('?')));
        assert_eq!(state.modal, ActiveModal::Help);

        let buf = render_at(&mut state, w, h);
        let popup = state.layout.modal_popup;
        assert!(
            popup.width <= w && popup.height <= h,
            "viewport {w}x{h}: popup {popup:?} exceeds terminal"
        );
        if w >= 80 && h >= 24 {
            let text = rect_string(&buf, popup);
            for section in ["Navigation", "Search & Sync", "Library Actions"] {
                assert!(
                    text.contains(section),
                    "viewport {w}x{h}: missing {section:?} in Help modal"
                );
            }
        }
    }

    // Clicking settings rows mutates theme, score format preference, and adaptive accent.
    let mut state = authenticated_state(Some("nkaet"), sample_library());
    let _ = state.handle_key(key(KeyCode::Char('?')));
    let _ = render_at(&mut state, 110, 34);

    let initial_theme = state.theme_name().to_owned();
    let initial_score_pref = state.score_format_pref;
    let initial_accent = state.config().adaptive_cover_accent;

    let theme_row = state.layout.help_theme_row;
    assert!(theme_row.width > 0 && theme_row.height == 1);
    let _ = state.handle_mouse(left_click(theme_row.x + 2, theme_row.y));
    assert_ne!(state.theme_name(), initial_theme);

    let rating_row = state.layout.help_rating_row;
    assert!(rating_row.width > 0 && rating_row.height == 1);
    let _ = state.handle_mouse(left_click(rating_row.x + 2, rating_row.y));
    assert_ne!(state.score_format_pref, initial_score_pref);
    assert_ne!(state.score_format_pref, ScoreFormatPreference::Auto);

    let accent_row = state.layout.help_accent_row;
    assert!(accent_row.width > 0 && accent_row.height == 1);
    let _ = state.handle_mouse(left_click(accent_row.x + 2, accent_row.y));
    assert_ne!(state.config().adaptive_cover_accent, initial_accent);

    // When transparent background is off, Terminal Tint row is hidden.
    assert_eq!(state.layout.help_tint_row, Rect::default());

    // Turn Transparent bg On, then clicking Terminal Tint row cycles Off -> Theme -> Cover -> Off.
    let transparent_row = state.layout.help_transparent_row;
    assert!(transparent_row.width > 0 && transparent_row.height == 1);
    let _ = state.handle_mouse(left_click(transparent_row.x + 2, transparent_row.y));
    let _ = render_at(&mut state, 110, 34);

    let tint_row = state.layout.help_tint_row;
    assert!(tint_row.width > 0 && tint_row.height == 1);
    assert_eq!(state.config().terminal_tint, TerminalTintMode::Off);
    let off_buf = render_at(&mut state, 110, 34);
    assert_eq!(off_buf[(0, 0)].bg, Color::Reset);

    let _ = state.handle_mouse(left_click(tint_row.x + 2, tint_row.y));
    assert_eq!(state.config().terminal_tint, TerminalTintMode::Theme);
    let theme_tint_buf = render_at(&mut state, 110, 34);
    assert_eq!(theme_tint_buf[(0, 0)].bg, Color::Reset);

    let _ = state.handle_mouse(left_click(tint_row.x + 2, tint_row.y));
    assert_eq!(state.config().terminal_tint, TerminalTintMode::Cover);

    let _ = state.handle_mouse(left_click(tint_row.x + 2, tint_row.y));
    assert_eq!(state.config().terminal_tint, TerminalTintMode::Off);

    // Turning Transparent bg back Off hides Terminal Tint row and restores opaque bg.
    let transparent_row = state.layout.help_transparent_row;
    let _ = state.handle_mouse(left_click(transparent_row.x + 2, transparent_row.y));
    let opaque_buf = render_at(&mut state, 110, 34);
    assert_eq!(opaque_buf[(0, 0)].bg, state.palette.background);
    assert_eq!(state.layout.help_tint_row, Rect::default());
}
