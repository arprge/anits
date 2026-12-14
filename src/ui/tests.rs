use std::num::NonZeroU32;

use image::DynamicImage;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui_image::picker::Picker;

use super::library::render_anime_table;
use super::*;
use crate::app::SidebarItem;
use crate::config::{BrowseColumn, LayoutConfig, LibraryColumn, ScoreFormatPreference};
use crate::domain::{LibraryEntry, Point3Score, ScoreRaw};

use crate::test_support::buffer_to_string;

const DEFAULT_LIB_COLS: &[LibraryColumn] = &[
    LibraryColumn::Title,
    LibraryColumn::Progress,
    LibraryColumn::Score,
    LibraryColumn::AvgScore,
    LibraryColumn::Airing,
];
const DEFAULT_NO_WIDTHS: &[Option<u16>; LibraryColumn::COUNT] = &[None; LibraryColumn::COUNT];
const DEFAULT_BROWSE_COLS: &[BrowseColumn] = &[
    BrowseColumn::Rank,
    BrowseColumn::Title,
    BrowseColumn::Format,
    BrowseColumn::Episodes,
    BrowseColumn::AvgScore,
];

fn make_item(
    id: u32,
    title: &str,
    alt_title: Option<&str>,
    status: LibraryStatus,
    progress: u32,
    episodes: Option<u32>,
    score: Option<ScoreRaw>,
) -> AnimeItem {
    AnimeItem::new(
        MediaId(NonZeroU32::new(id).unwrap()),
        title.to_owned(),
        alt_title.map(str::to_owned),
        episodes,
        "FINISHED".to_owned(),
        Some(91),
        vec!["Adventure".to_owned(), "Drama".to_owned()],
        "After the party of heroes defeated the Demon King, a new journey begins.".to_owned(),
        Some("https://example.com/cover.jpg".to_owned()),
        Some(format!("https://anilist.co/anime/{id}")),
        LibraryEntry {
            id: NonZeroU32::new(id + 100).map(crate::domain::EntryId),
            status,
            progress,
            score,
        },
    )
}

#[test]
fn auth_screen_renders_focused_fields_masked_token_and_error() {
    let backend = TestBackend::new(90, 26);
    let mut terminal = Terminal::new(backend).unwrap();
    let palette = ThemePalette::from_name("catppuccin-mocha");

    let view = AuthView {
        palette,
        username: Some("nkaet"),
        client_id: "12345",
        show_custom_client_id: false,
        token: "secret-tok",
        focused: &AuthField::Token,
        submitting: false,
        error: Some("Invalid access token provided"),
        oauth_url: Some(
            "https://anilist.co/api/v2/oauth/authorize?client_id=12345&response_type=token",
        ),
    };

    terminal
        .draw(|f| {
            let area = f.area();
            fill_background(f, area, palette);
            render_auth_view(f, area, &view, &mut LayoutRegions::default());
        })
        .unwrap();

    let rendered = buffer_to_string(terminal.backend());
    assert!(rendered.contains("AniList Library — Connect Account"));
    assert!(rendered.contains("@nkaet"));
    assert!(!rendered.contains("01 Client ID"));
    assert!(rendered.contains("01 Authorize App"));
    assert!(rendered.contains("02 Access Token"));
    assert!(rendered.contains("https://anilist.co/api/v2/oauth/authorize"));
    assert!(rendered.contains("Enter / Ctrl+O to open in browser"));
    assert!(rendered.contains("••••••••••"));
    assert!(!rendered.contains("secret-tok"));
    assert!(rendered.contains("Connect & Sync Library"));
    assert!(rendered.contains("Invalid access token provided"));
    assert!(rendered.contains("Ctrl+E Custom ID"));
    assert!(rendered.contains("Tab/↑↓ Field"));

    // Long JWTs stay within the 1-line box with a char count and visible cursor.
    let long_token = "a".repeat(900);
    let long_view = AuthView {
        token: &long_token,
        ..view
    };
    terminal
        .draw(|f| {
            let area = f.area();
            fill_background(f, area, palette);
            render_auth_view(f, area, &long_view, &mut LayoutRegions::default());
        })
        .unwrap();
    let long_rendered = buffer_to_string(terminal.backend());
    assert!(long_rendered.contains("(900 chars)▏"));
}

#[test]
fn auth_screen_handles_transparent_background_and_submitting_state() {
    let backend = TestBackend::new(80, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    let palette = ThemePalette::from_name("terminal");
    assert_eq!(palette.background, Color::Reset);

    let view = AuthView {
        palette,
        username: None,
        client_id: "",
        show_custom_client_id: true,
        token: "",
        focused: &AuthField::Submit,
        submitting: true,
        error: None,
        oauth_url: None,
    };

    terminal
        .draw(|f| {
            let area = f.area();
            fill_background(f, area, palette);
            render_auth_view(f, area, &view, &mut LayoutRegions::default());
        })
        .unwrap();

    let rendered = buffer_to_string(terminal.backend());
    assert!(rendered.contains("01 Client ID"));
    assert!(rendered.contains("Built-in default: 57594"));
    assert!(rendered.contains("Enter Client ID to generate authorization link"));
    assert!(rendered.contains("Paste token or full callback URL"));
    assert!(rendered.contains("Verifying token..."));

    let corner_cell = terminal.backend().buffer().cell((0, 0)).unwrap();
    assert_eq!(corner_cell.bg, Color::Reset);
}

#[test]
fn library_screen_renders_spotlight_above_table_and_collections_on_right_wide_140x45() {
    let backend = TestBackend::new(140, 45);
    let mut terminal = Terminal::new(backend).unwrap();
    let palette = ThemePalette::from_name("catppuccin-mocha");

    let item1 = make_item(
        154587,
        "Frieren: Beyond Journey's End",
        Some("Sousou no Frieren"),
        LibraryStatus::Watching,
        12,
        Some(28),
        ScoreRaw::new(98),
    );
    let item2 = make_item(
        21,
        "One Piece",
        None,
        LibraryStatus::Watching,
        1100,
        None,
        None,
    );
    let items = [&item1, &item2];

    let view = LibraryView {
        palette,
        spotlight_accent: palette.accent,
        layout_cfg: LayoutConfig::default(),
        columns: DEFAULT_LIB_COLS,
        column_widths: DEFAULT_NO_WIDTHS,
        media_type: MediaType::Anime,
        username: Some("nkaet"),
        counts: [2, 5, 10, 1, 0, 0],
        overview: LibraryOverview {
            total_titles: 18,
            episodes_watched: 1112,
            rated_count: 9,
            mean_avg_score: Some(86),
            unwatched_episodes: 0,
        },
        active_status: LibraryStatus::Watching,
        focus: &FocusPane::Table,
        sidebar_index: 0,
        table_selected: 0,
        filter_query: "",
        filter_active: false,
        filter_scope: &FilterScope::CurrentList,
        sort_field: SortField::Updated,
        sort_direction: SortDirection::Desc,
        description_scroll: 0,
        syncing: false,
        sync_tick: 0,
        rate_limit: RateLimitInfo {
            limit: Some(90),
            remaining: Some(85),
            reset_at_unix: None,
        },
        score_format: ScoreFormat::Point10Decimal,
        toast: None,
        now_unix: 1_700_000_000,
        visible_items: VisibleItems::Slice(&items),
        selected_item: Some(&item1),
    };

    let mut cover_rect = None;
    let mut table_offset = 0;
    terminal
        .draw(|f| {
            let area = f.area();
            fill_background(f, area, palette);
            cover_rect = render_library_base(
                f,
                area,
                &view,
                &mut table_offset,
                &mut LayoutRegions::default(),
            );
        })
        .unwrap();

    let rendered = buffer_to_string(terminal.backend());
    assert!(rendered.contains(" Library "));
    assert!(rendered.contains(" Browse "));
    assert!(rendered.contains("@nkaet"));
    assert!(rendered.contains("Collections"));
    assert!(rendered.contains("OVERVIEW"));
    assert!(rendered.contains("1112"));
    assert!(rendered.contains("86%"));
    assert!(rendered.contains("Sign Out"));
    assert!(rendered.contains("Frieren: Beyond Journey's End"));
    assert!(rendered.contains("Sousou no Frieren"));
    assert!(rendered.contains("Ep 12 / 28"));
    assert!(rendered.contains("91% ━━━━━"));
    assert!(rendered.contains("Adventure"));
    assert!(rendered.contains("Drama"));
    assert!(rendered.contains("-/+ Ep"));
    assert!(rendered.contains("a Watching"));
    assert!(rendered.contains("r 9.8/10"));
    assert!(rendered.contains("9.8"));
    assert!(rendered.contains("o AniList"));
    assert!(rendered.contains("n Note"));
    assert!(rendered.contains("? Help"));
    assert!(rendered.contains("After the party of heroes"));
    assert!(cover_rect.is_some());

    let spotlight_pos = rendered.find("Spotlight").expect("Spotlight title present");
    let collections_pos = rendered
        .find("Collections")
        .expect("Collections title present");
    let table_pos = rendered
        .find("Watching • 2")
        .expect("Watching table title present");
    assert!(
        spotlight_pos < collections_pos,
        "Collections sidebar must appear to the right of Spotlight on the same header row"
    );
    assert!(
        spotlight_pos < table_pos,
        "Spotlight details pane must appear above Watching list table"
    );
}

#[test]
fn library_screen_renders_populated_narrow_60x20() {
    let backend = TestBackend::new(60, 20);
    let mut terminal = Terminal::new(backend).unwrap();
    let palette = ThemePalette::from_name("nord");

    let item1 = make_item(
        154587,
        "Frieren",
        None,
        LibraryStatus::Watching,
        12,
        Some(28),
        Some(Point3Score::Happy.as_score_raw()),
    );
    let items = [&item1];

    let view = LibraryView {
        palette,
        spotlight_accent: palette.accent,
        layout_cfg: LayoutConfig::default(),
        columns: DEFAULT_LIB_COLS,
        column_widths: DEFAULT_NO_WIDTHS,
        media_type: MediaType::Anime,
        username: Some("nkaet"),
        counts: [1, 3, 7, 0, 0, 0],
        overview: LibraryOverview {
            total_titles: 11,
            episodes_watched: 120,
            rated_count: 5,
            mean_avg_score: Some(82),
            unwatched_episodes: 0,
        },
        active_status: LibraryStatus::Watching,
        focus: &FocusPane::Details,
        sidebar_index: 0,
        table_selected: 0,
        filter_query: "",
        filter_active: false,
        filter_scope: &FilterScope::AllLists,
        sort_field: SortField::Updated,
        sort_direction: SortDirection::Desc,
        description_scroll: 0,
        syncing: true,
        sync_tick: 3,
        rate_limit: RateLimitInfo {
            limit: Some(90),
            remaining: Some(8),
            reset_at_unix: None,
        },
        score_format: ScoreFormat::Point3,
        toast: None,
        now_unix: 1_700_000_000,
        visible_items: VisibleItems::Slice(&items),
        selected_item: Some(&item1),
    };

    let mut cover_rect = Some((item1.id, Rect::default()));
    let mut table_offset = 0;
    terminal
        .draw(|f| {
            let area = f.area();
            fill_background(f, area, palette);
            cover_rect = render_library_base(
                f,
                area,
                &view,
                &mut table_offset,
                &mut LayoutRegions::default(),
            );
        })
        .unwrap();

    let rendered = buffer_to_string(terminal.backend());
    assert!(rendered.contains("Syncing"));
    assert!(rendered.contains("All"));
    assert!(rendered.contains("API:8"));
    assert!(rendered.contains("Watching 1"));
    assert!(rendered.contains("Frieren"));
    assert!(rendered.contains("Ep 12 / 28"));
    // Reclaiming the 3-row boxed strip gives 60x20 enough Spotlight height for a cover.
    assert!(cover_rect.is_some());
}

#[test]
fn library_screen_renders_empty_states_with_and_without_filter() {
    let backend = TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend).unwrap();
    let palette = ThemePalette::from_name("tokyo-night");

    let empty_view = LibraryView {
        palette,
        spotlight_accent: palette.accent,
        layout_cfg: LayoutConfig::default(),
        columns: DEFAULT_LIB_COLS,
        column_widths: DEFAULT_NO_WIDTHS,
        media_type: MediaType::Anime,
        username: None,
        counts: [0; 6],
        overview: LibraryOverview {
            total_titles: 0,
            episodes_watched: 0,
            rated_count: 0,
            mean_avg_score: None,
            unwatched_episodes: 0,
        },
        active_status: LibraryStatus::Planning,
        focus: &FocusPane::Table,
        sidebar_index: 1,
        table_selected: 0,
        filter_query: "",
        filter_active: false,
        filter_scope: &FilterScope::CurrentList,
        sort_field: SortField::Updated,
        sort_direction: SortDirection::Desc,
        description_scroll: 0,
        syncing: false,
        sync_tick: 0,
        rate_limit: RateLimitInfo::default(),
        score_format: ScoreFormat::Point10Decimal,
        toast: None,
        now_unix: 1_700_000_000,
        visible_items: VisibleItems::Slice(&[]),
        selected_item: None,
    };

    let mut table_offset = 0;
    terminal
        .draw(|f| {
            let area = f.area();
            fill_background(f, area, palette);
            render_library_base(
                f,
                area,
                &empty_view,
                &mut table_offset,
                &mut LayoutRegions::default(),
            );
        })
        .unwrap();

    let rendered = buffer_to_string(terminal.backend());
    assert!(rendered.contains("No anime in this list"));
    assert!(rendered.contains("Select an anime below to inspect details"));

    let filtered_empty_view = LibraryView {
        filter_query: "evangelion",
        filter_active: true,
        ..empty_view
    };

    terminal
        .draw(|f| {
            let area = f.area();
            fill_background(f, area, palette);
            render_library_base(
                f,
                area,
                &filtered_empty_view,
                &mut table_offset,
                &mut LayoutRegions::default(),
            );
        })
        .unwrap();

    let rendered_filtered = buffer_to_string(terminal.backend());
    assert!(rendered_filtered.contains("No matches for 'evangelion'"));
}

#[test]
fn modals_status_rating_and_help_render_cleanly() {
    let backend = TestBackend::new(100, 32);
    let mut terminal = Terminal::new(backend).unwrap();
    let palette = ThemePalette::from_name("catppuccin-mocha");

    let mut empty_ctx = ModalContext {
        status: Some(LibraryStatus::Watching),
        score: None,
        score_format: ScoreFormat::Point3,
        score_pref: ScoreFormatPreference::Auto,
        api_score_format: None,
        theme_name: "anilist",
        rating_input: "",
        rating_input_error: None,
        notes_input: "",
        selected_title: None,
        sort_field: SortField::Updated,
        sort_direction: SortDirection::Desc,
        adaptive_cover_accent: true,
        media_type: MediaType::Anime,
        search_add: None,
        media_detail: None,
    };

    terminal
        .draw(|f| {
            let area = f.area();
            fill_background(f, area, palette);
            render_modal(
                f,
                area,
                &ActiveModal::StatusPicker { selected: 6 },
                palette,
                &mut empty_ctx,
                &mut LayoutRegions::default(),
            );
        })
        .unwrap();
    let status_buf = buffer_to_string(terminal.backend());
    assert!(status_buf.contains("Move to Collection"));
    assert!(status_buf.contains("Watching ✓"));
    assert!(status_buf.contains("Repeating"));
    assert!(status_buf.contains("Remove from Library"));

    let mut p3_ctx = ModalContext {
        status: None,
        score: Some(Point3Score::Happy.as_score_raw()),
        score_format: ScoreFormat::Point3,
        score_pref: ScoreFormatPreference::Override(ScoreFormat::Point3),
        api_score_format: Some(ScoreFormat::Point3),
        theme_name: "anilist",
        rating_input: "",
        rating_input_error: None,
        notes_input: "",
        selected_title: None,
        sort_field: SortField::Updated,
        sort_direction: SortDirection::Desc,
        adaptive_cover_accent: true,
        media_type: MediaType::Anime,
        search_add: None,
        media_detail: None,
    };

    terminal
        .draw(|f| {
            let area = f.area();
            fill_background(f, area, palette);
            render_modal(
                f,
                area,
                &ActiveModal::RatingPicker { selected: 0 },
                palette,
                &mut p3_ctx,
                &mut LayoutRegions::default(),
            );
        })
        .unwrap();
    let rating_buf = buffer_to_string(terminal.backend());
    assert!(rating_buf.contains("Rate Anime"));
    assert!(rating_buf.contains(":)  Liked ✓"));
    assert!(rating_buf.contains(":|  Neutral"));
    assert!(rating_buf.contains(":(  Disliked"));
    assert!(rating_buf.contains("Clear Rating"));

    // Numeric 9.8/10 rating modal & unified Help & Settings modal.
    let mut decimal_ctx = ModalContext {
        status: None,
        score: ScoreRaw::new(98),
        score_format: ScoreFormat::Point10Decimal,
        score_pref: ScoreFormatPreference::Auto,
        api_score_format: None,
        theme_name: "anilist",
        rating_input: "9.8",
        rating_input_error: None,
        notes_input: "",
        selected_title: None,
        sort_field: SortField::Score,
        sort_direction: SortDirection::Desc,
        adaptive_cover_accent: true,
        media_type: MediaType::Anime,
        search_add: None,
        media_detail: None,
    };
    terminal
        .draw(|f| {
            let area = f.area();
            fill_background(f, area, palette);
            render_modal(
                f,
                area,
                &ActiveModal::RatingPicker { selected: 0 },
                palette,
                &mut decimal_ctx,
                &mut LayoutRegions::default(),
            );
        })
        .unwrap();
    let decimal_buf = buffer_to_string(terminal.backend());
    assert!(decimal_buf.contains("Rate Anime (9.8/10)"));
    assert!(decimal_buf.contains("0.0 – 10.0"));
    assert!(decimal_buf.contains("9.8▏"));

    terminal
        .draw(|f| {
            let area = f.area();
            fill_background(f, area, palette);
            render_modal(
                f,
                area,
                &ActiveModal::Help,
                palette,
                &mut decimal_ctx,
                &mut LayoutRegions::default(),
            );
        })
        .unwrap();
    let help_buf = buffer_to_string(terminal.backend());
    assert!(help_buf.contains("Help & Settings"));
    assert!(help_buf.contains("Theme: AniList"));
    assert!(help_buf.contains("Auto (AniList: default 9.8/10)"));
    assert!(help_buf.contains("Navigation"));
    assert!(help_buf.contains("Search & Sync"));
    assert!(help_buf.contains("Library Actions"));
    assert!(help_buf.contains("o / y"));
    assert!(help_buf.contains("Close"));

    terminal
        .draw(|f| {
            let area = f.area();
            fill_background(f, area, palette);
            render_modal(
                f,
                area,
                &ActiveModal::SortPicker { selected: 2 },
                palette,
                &mut decimal_ctx,
                &mut LayoutRegions::default(),
            );
        })
        .unwrap();
    let sort_buf = buffer_to_string(terminal.backend());
    assert!(sort_buf.contains("Sort By"));
    assert!(sort_buf.contains("Recently Updated"));
    assert!(sort_buf.contains("My Rating  (↓) ✓"));
    assert!(sort_buf.contains("Average Score"));
    assert!(sort_buf.contains("Episode Progress"));
    assert!(sort_buf.contains("Unwatched Episodes"));
}

#[test]
fn footer_toast_renders_all_levels() {
    let backend = TestBackend::new(80, 10);
    let mut terminal = Terminal::new(backend).unwrap();
    let palette = ThemePalette::from_name("gruvbox");

    for (level, msg) in [
        (ToastLevel::Success, "Progress updated"),
        (ToastLevel::Warning, "Rate limit nearly reached"),
        (ToastLevel::Error, "Network timeout"),
    ] {
        let view = LibraryView {
            palette,
            spotlight_accent: palette.accent,
            layout_cfg: LayoutConfig::default(),
            columns: DEFAULT_LIB_COLS,
            column_widths: DEFAULT_NO_WIDTHS,
            media_type: MediaType::Anime,
            username: None,
            counts: [0; 6],
            overview: LibraryOverview {
                total_titles: 0,
                episodes_watched: 0,
                rated_count: 0,
                mean_avg_score: None,
                unwatched_episodes: 0,
            },
            active_status: LibraryStatus::Watching,
            focus: &FocusPane::Table,
            sidebar_index: 0,
            table_selected: 0,
            filter_query: "",
            filter_active: false,
            filter_scope: &FilterScope::CurrentList,
            sort_field: SortField::Updated,
            sort_direction: SortDirection::Desc,
            description_scroll: 0,
            syncing: false,
            sync_tick: 0,
            rate_limit: RateLimitInfo::default(),
            score_format: ScoreFormat::Point10Decimal,
            toast: Some((msg, &level)),
            now_unix: 1_700_000_000,
            visible_items: VisibleItems::Slice(&[]),
            selected_item: None,
        };

        terminal
            .draw(|f| {
                let area = f.area();
                render_footer(f, Rect::new(0, 0, area.width, 1), &view);
            })
            .unwrap();

        let buf = buffer_to_string(terminal.backend());
        assert!(buf.contains(msg));
    }
}

#[test]
fn cover_slot_tracks_loading_missing_sizing_and_ready_states() {
    let backend = TestBackend::new(40, 20);
    let mut terminal = Terminal::new(backend).unwrap();
    let palette = ThemePalette::from_name("catppuccin-mocha");
    let media_id = MediaId(NonZeroU32::new(42).unwrap());
    let cover_area = Rect::new(2, 2, 20, 12);

    let mut last_cover = Rect::default();
    let mut pending = Vec::new();

    // 1. Loading placeholder
    terminal
        .draw(|f| {
            render_cover_slot(
                f,
                CoverSlot {
                    cover_area,
                    media_id,
                    palette,
                    proto: None,
                    is_loading: true,
                    is_failed: false,
                    last_cover_area: &mut last_cover,
                    pending_reencodes: &mut pending,
                },
            );
        })
        .unwrap();
    assert_eq!(last_cover, cover_area);
    assert!(pending.is_empty());
    assert!(buffer_to_string(terminal.backend()).contains("Loading..."));

    // 2. Failed download placeholder (e.g. offline / network error)
    terminal
        .draw(|f| {
            render_cover_slot(
                f,
                CoverSlot {
                    cover_area,
                    media_id,
                    palette,
                    proto: None,
                    is_loading: false,
                    is_failed: true,
                    last_cover_area: &mut last_cover,
                    pending_reencodes: &mut pending,
                },
            );
        })
        .unwrap();
    assert!(buffer_to_string(terminal.backend()).contains("Load Failed"));

    // 3. Missing placeholder
    terminal
        .draw(|f| {
            render_cover_slot(
                f,
                CoverSlot {
                    cover_area,
                    media_id,
                    palette,
                    proto: None,
                    is_loading: false,
                    is_failed: false,
                    last_cover_area: &mut last_cover,
                    pending_reencodes: &mut pending,
                },
            );
        })
        .unwrap();
    assert!(buffer_to_string(terminal.backend()).contains("No Cover"));

    // 4. Unresized StatefulProtocol triggers pending_reencodes + Sizing placeholder
    let picker = Picker::halfblocks();
    let mut proto = picker.new_resize_protocol(DynamicImage::new_rgba8(64, 96));
    terminal
        .draw(|f| {
            render_cover_slot(
                f,
                CoverSlot {
                    cover_area,
                    media_id,
                    palette,
                    proto: Some(&mut proto),
                    is_loading: false,
                    is_failed: false,
                    last_cover_area: &mut last_cover,
                    pending_reencodes: &mut pending,
                },
            );
        })
        .unwrap();
    assert_eq!(pending, vec![(media_id, cover_area)]);
    assert!(buffer_to_string(terminal.backend()).contains("Sizing..."));

    // 5. After background resize_encode, renders StatefulImage without pending_reencodes
    if let Some(target) = proto.needs_resize(&COVER_RESIZE, cover_area.into()) {
        proto.resize_encode(&COVER_RESIZE, target);
    }
    pending.clear();
    terminal
        .draw(|f| {
            render_cover_slot(
                f,
                CoverSlot {
                    cover_area,
                    media_id,
                    palette,
                    proto: Some(&mut proto),
                    is_loading: false,
                    is_failed: false,
                    last_cover_area: &mut last_cover,
                    pending_reencodes: &mut pending,
                },
            );
        })
        .unwrap();
    assert!(pending.is_empty());
}

#[test]
fn extreme_small_terminals_render_without_panic() {
    let palette = ThemePalette::from_name("catppuccin-mocha");
    let item = make_item(1, "Short", None, LibraryStatus::Watching, 1, Some(12), None);
    let items = [&item];

    for (w, h) in [(0, 0), (1, 1), (8, 3), (20, 8)] {
        let backend = TestBackend::new(w, h);
        let mut terminal = Terminal::new(backend).unwrap();

        let auth_view = AuthView {
            palette,
            username: None,
            client_id: "123",
            show_custom_client_id: false,
            token: "abc",
            focused: &AuthField::OpenUrl,
            submitting: false,
            error: Some("err"),
            oauth_url: Some("https://example.com"),
        };
        terminal
            .draw(|f| {
                let area = f.area();
                fill_background(f, area, palette);
                render_auth_view(f, area, &auth_view, &mut LayoutRegions::default());
            })
            .unwrap();

        let lib_view = LibraryView {
            palette,
            spotlight_accent: palette.accent,
            layout_cfg: LayoutConfig::default(),
            columns: DEFAULT_LIB_COLS,
            column_widths: DEFAULT_NO_WIDTHS,
            media_type: MediaType::Anime,
            username: None,
            counts: [1, 0, 0, 0, 0, 0],
            overview: LibraryOverview {
                total_titles: 1,
                episodes_watched: 1,
                rated_count: 0,
                mean_avg_score: None,
                unwatched_episodes: 0,
            },
            active_status: LibraryStatus::Watching,
            focus: &FocusPane::Sidebar,
            sidebar_index: 0,
            table_selected: 0,
            filter_query: "",
            filter_active: false,
            filter_scope: &FilterScope::CurrentList,
            sort_field: SortField::Updated,
            sort_direction: SortDirection::Desc,
            description_scroll: 0,
            syncing: true,
            sync_tick: 1,
            rate_limit: RateLimitInfo::default(),
            score_format: ScoreFormat::Point10Decimal,
            toast: None,
            now_unix: 1_700_000_000,
            visible_items: VisibleItems::Slice(&items),
            selected_item: Some(&item),
        };
        let mut modal_ctx = ModalContext {
            status: None,
            score: None,
            score_format: ScoreFormat::Point10Decimal,
            score_pref: ScoreFormatPreference::Auto,
            api_score_format: None,
            theme_name: "anilist",
            rating_input: "",
            rating_input_error: None,
            notes_input: "",
            selected_title: None,
            sort_field: SortField::Updated,
            sort_direction: SortDirection::Desc,
            adaptive_cover_accent: true,
            media_type: MediaType::Anime,
            search_add: None,
            media_detail: None,
        };
        let mut table_offset = 0;
        terminal
            .draw(|f| {
                let area = f.area();
                fill_background(f, area, palette);
                render_library_base(
                    f,
                    area,
                    &lib_view,
                    &mut table_offset,
                    &mut LayoutRegions::default(),
                );
                render_modal(
                    f,
                    area,
                    &ActiveModal::Help,
                    palette,
                    &mut modal_ctx,
                    &mut LayoutRegions::default(),
                );
            })
            .unwrap();
    }
}

#[test]
fn render_entrypoint_renders_auth_and_library_app_state() {
    use crate::config::AuthSession;
    use crate::domain::LibraryCollection;
    use std::collections::HashMap;

    let palette = ThemePalette::from_name("catppuccin-mocha");

    // Auth screen via public render entrypoint
    let mut auth_state = AppState::new(palette, AuthSession::default());
    if let Screen::Auth(ref mut auth) = auth_state.screen {
        auth.client_id = "999".to_owned();
        auth.token = "tok".to_owned();
        auth.focused = AuthField::Token;
        auth.error = Some("Token expired".to_owned());
    }
    let mut auth_term = Terminal::new(TestBackend::new(90, 26)).unwrap();
    auth_term
        .draw(|f| super::render(f, &mut auth_state))
        .unwrap();
    let auth_buf = buffer_to_string(auth_term.backend());
    assert!(auth_buf.contains("AniList Library — Connect Account"));
    assert!(auth_buf.contains("•••"));
    assert!(auth_buf.contains("Token expired"));

    // Populated Library screen via public render entrypoint
    let session = AuthSession {
        access_token: Some("tok".to_owned()),
        client_id: Some("999".to_owned()),
        username: Some("nkaet".to_owned()),
    };
    let mut lib_state = AppState::new(palette, session);
    let mut lists = HashMap::new();
    lists.insert(
        LibraryStatus::Watching,
        vec![make_item(
            154587,
            "Frieren: Beyond Journey's End",
            Some("Sousou no Frieren"),
            LibraryStatus::Watching,
            12,
            Some(28),
            ScoreRaw::new(98),
        )],
    );
    lib_state.library = LibraryCollection::from_lists(lists);
    lib_state.rebuild_visible_rows();

    let mut lib_term = Terminal::new(TestBackend::new(140, 45)).unwrap();
    lib_term.draw(|f| super::render(f, &mut lib_state)).unwrap();
    let lib_buf = buffer_to_string(lib_term.backend());
    assert!(lib_buf.contains("Frieren: Beyond Journey's End"));
    assert!(lib_buf.contains("Watching • 1"));
    assert!(lib_buf.contains("Loading...") || lib_buf.contains("No Cover"));
    assert!(lib_state.last_cover_area.width > 0);
    assert!(lib_state.last_cover_area.height > 0);
}

#[test]
fn transparent_theme_selection_stays_opaque_when_unfocused() {
    let palette = ThemePalette::from_name("terminal");
    let style = unfocused_highlight_style(palette);
    assert_eq!(style.bg, Some(palette.accent));
    assert_eq!(style.fg, Some(contrast_fg_on(palette.accent, palette)));
}

#[test]
fn table_scroll_offset_persists_when_moving_up_from_bottom() {
    let backend = TestBackend::new(100, 22);
    let mut terminal = Terminal::new(backend).unwrap();
    let palette = ThemePalette::from_name("terminal");

    let mut items = Vec::new();
    for idx in 0..20 {
        items.push(make_item(
            1000 + idx,
            &format!("Anime Title {idx:02}"),
            None,
            LibraryStatus::Watching,
            1,
            Some(12),
            None,
        ));
    }
    let mut lists = std::collections::HashMap::new();
    lists.insert(LibraryStatus::Watching, items);
    let library = crate::domain::LibraryCollection::from_lists(lists);

    let auth = crate::config::AuthSession {
        client_id: Some("123".to_owned()),
        access_token: Some("tok".to_owned()),
        username: Some("nkaet".to_owned()),
    };
    let mut state = AppState::new(palette, auth);
    state.library = library;
    state.rebuild_visible_rows();

    // Scroll down to the bottom of the list.
    state.table_selected = 19;
    terminal.draw(|f| super::render(f, &mut state)).unwrap();
    let offset_at_bottom = state.table_offset;
    assert!(offset_at_bottom > 0, "table should have scrolled down");

    // Pressing Up once from the bottom should move the highlight up inside the viewport,
    // keeping the scroll offset steady rather than pinning the cursor to the bottom.
    state.table_selected = 18;
    terminal.draw(|f| super::render(f, &mut state)).unwrap();
    assert_eq!(state.table_offset, offset_at_bottom);
}

#[test]
fn unwatched_episodes_render_for_ongoing_only_and_never_clutter_finished_anime() {
    use crate::domain::NextAiringEpisode;

    let now = 1_700_000_000u64;
    let palette = ThemePalette::from_name("anilist");

    // Ongoing, 1 ep behind (22 aired, 21 watched)
    let mut ongoing_behind_1 = make_item(
        1,
        "The Exiled Heavy Knight",
        None,
        LibraryStatus::Watching,
        21,
        Some(26),
        None,
    )
    .with_next_airing(NextAiringEpisode::new(23, now + 86_400));
    ongoing_behind_1.release_status = "RELEASING".to_owned();

    // Ongoing, 3 eps behind (10 aired, 7 watched)
    let mut ongoing_behind_3 = make_item(
        2,
        "Seasonal Action",
        None,
        LibraryStatus::Watching,
        7,
        Some(12),
        None,
    )
    .with_next_airing(NextAiringEpisode::new(11, now + 86_400));
    ongoing_behind_3.release_status = "RELEASING".to_owned();

    // Ongoing, caught up (5 aired, 5 watched, ep 6 in 2d 5h)
    let mut ongoing_caught_up = make_item(
        3,
        "Caught Up Show",
        None,
        LibraryStatus::Watching,
        5,
        Some(12),
        None,
    )
    .with_next_airing(NextAiringEpisode::new(6, now + 2 * 86_400 + 5 * 3_600));
    ongoing_caught_up.release_status = "RELEASING".to_owned();

    // Finished anime with incomplete progress (must NOT show behind badge!)
    let finished_anime = make_item(
        4,
        "Frieren",
        None,
        LibraryStatus::Watching,
        12,
        Some(28),
        ScoreRaw::new(95),
    );

    let items = [
        &ongoing_behind_1,
        &ongoing_behind_3,
        &ongoing_caught_up,
        &finished_anime,
    ];

    // Wide layout (140x45) with ongoing_behind_1 selected
    let view = LibraryView {
        palette,
        spotlight_accent: palette.accent,
        layout_cfg: LayoutConfig::default(),
        columns: DEFAULT_LIB_COLS,
        column_widths: DEFAULT_NO_WIDTHS,
        media_type: MediaType::Anime,
        username: Some("nkaet"),
        counts: [4, 0, 0, 0, 0, 0],
        overview: LibraryOverview {
            total_titles: 4,
            episodes_watched: 45,
            rated_count: 1,
            mean_avg_score: Some(91),
            unwatched_episodes: 4,
        },
        active_status: LibraryStatus::Watching,
        focus: &FocusPane::Table,
        sidebar_index: 0,
        table_selected: 0,
        filter_query: "",
        filter_active: false,
        filter_scope: &FilterScope::CurrentList,
        sort_field: SortField::Updated,
        sort_direction: SortDirection::Desc,
        description_scroll: 0,
        syncing: false,
        sync_tick: 0,
        rate_limit: RateLimitInfo::default(),
        score_format: ScoreFormat::Point10Decimal,
        toast: None,
        now_unix: now,
        visible_items: VisibleItems::Slice(&items),
        selected_item: Some(&ongoing_behind_1),
    };

    let mut terminal = Terminal::new(TestBackend::new(140, 45)).unwrap();
    let mut table_offset = 0;
    terminal
        .draw(|f| {
            let area = f.area();
            fill_background(f, area, palette);
            render_library_base(
                f,
                area,
                &view,
                &mut table_offset,
                &mut LayoutRegions::default(),
            );
        })
        .unwrap();
    let wide_buf = buffer_to_string(terminal.backend());
    assert!(!wide_buf.contains("1 episode behind"));
    assert!(wide_buf.contains("Ep 23 in 1d"));
    assert!(wide_buf.contains("1 ep behind"));
    assert!(wide_buf.contains("3 eps behind"));
    assert!(wide_buf.contains("21 / 26"));
    assert!(!wide_buf.contains("21 / 26 +1"));
    assert!(wide_buf.contains("7 / 12"));
    assert!(!wide_buf.contains("7 / 12 +3"));
    assert!(wide_buf.contains("Releasing"));
    assert!(wide_buf.contains("Unwatched"));
    // Finished row has no "+N" or "behind" badge.
    assert!(wide_buf.contains("12 / 28"));
    assert!(!wide_buf.contains("12 / 28 +"));

    // Selecting caught-up ongoing anime shows next episode countdown in Spotlight, no "behind".
    let caught_up_view = LibraryView {
        table_selected: 2,
        selected_item: Some(&ongoing_caught_up),
        ..view
    };
    terminal
        .draw(|f| {
            let area = f.area();
            fill_background(f, area, palette);
            render_library_base(
                f,
                area,
                &caught_up_view,
                &mut table_offset,
                &mut LayoutRegions::default(),
            );
        })
        .unwrap();
    let caught_up_buf = buffer_to_string(terminal.backend());
    assert!(caught_up_buf.contains("Ep 6 in 2d 5h"));
    assert!(!caught_up_buf.contains("episode behind"));
    assert!(!caught_up_buf.contains("episodes behind"));

    // Selecting finished anime shows no "behind" or countdown in Spotlight.
    let finished_view = LibraryView {
        table_selected: 3,
        selected_item: Some(&finished_anime),
        ..view
    };
    terminal
        .draw(|f| {
            let area = f.area();
            fill_background(f, area, palette);
            render_library_base(
                f,
                area,
                &finished_view,
                &mut table_offset,
                &mut LayoutRegions::default(),
            );
        })
        .unwrap();
    let finished_buf = buffer_to_string(terminal.backend());
    assert!(finished_buf.contains("Ep 12 / 28"));
    assert!(!finished_buf.contains("episode behind"));
    assert!(!finished_buf.contains("episodes behind"));

    // Narrow layout (60x20) still shows compact "+1" in Progress and "1 episode behind" in Spotlight.
    let mut narrow_term = Terminal::new(TestBackend::new(60, 20)).unwrap();
    let mut narrow_offset = 0;
    narrow_term
        .draw(|f| {
            let area = f.area();
            fill_background(f, area, palette);
            render_library_base(
                f,
                area,
                &view,
                &mut narrow_offset,
                &mut LayoutRegions::default(),
            );
        })
        .unwrap();
    let narrow_buf = buffer_to_string(narrow_term.backend());
    assert!(narrow_buf.contains("21 / 26"));
    assert!(!narrow_buf.contains("21 / 26 +1"));
    assert!(narrow_buf.contains("Ep 23 in 1d"));

    // Releasing anime without an upcoming countdown falls back to "3 eps behind" in Airing.
    let mut ongoing_no_next = make_item(
        5,
        "No Countdown Show",
        None,
        LibraryStatus::Watching,
        5,
        Some(12),
        None,
    )
    .with_next_airing(NextAiringEpisode::new(8, now - 60));
    ongoing_no_next.release_status = "RELEASING".to_owned();
    let fallback_items = [&ongoing_no_next];
    let fallback_view = LibraryView {
        visible_items: VisibleItems::Slice(&fallback_items),
        selected_item: Some(&ongoing_no_next),
        ..view
    };
    terminal
        .draw(|f| {
            let area = f.area();
            fill_background(f, area, palette);
            render_library_base(
                f,
                area,
                &fallback_view,
                &mut table_offset,
                &mut LayoutRegions::default(),
            );
        })
        .unwrap();
    let fallback_buf = buffer_to_string(terminal.backend());
    assert!(fallback_buf.contains("3 eps behind"));
}

#[test]
fn cover_area_displays_at_55_cols_grows_at_78_cols_and_has_top_margin() {
    let palette = ThemePalette::from_name("anilist");
    let item = make_item(
        154587,
        "Frieren",
        None,
        LibraryStatus::Watching,
        12,
        Some(28),
        None,
    );
    let items = [&item];

    let measure_cover = |w: u16, h: u16| -> Option<Rect> {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        let view = LibraryView {
            palette,
            spotlight_accent: palette.accent,
            layout_cfg: LayoutConfig::default(),
            columns: DEFAULT_LIB_COLS,
            column_widths: DEFAULT_NO_WIDTHS,
            media_type: MediaType::Anime,
            username: Some("nkaet"),
            counts: [1, 0, 0, 0, 0, 0],
            overview: LibraryOverview {
                total_titles: 1,
                episodes_watched: 12,
                rated_count: 0,
                mean_avg_score: Some(91),
                unwatched_episodes: 0,
            },
            active_status: LibraryStatus::Watching,
            focus: &FocusPane::Table,
            sidebar_index: 0,
            table_selected: 0,
            filter_query: "",
            filter_active: false,
            filter_scope: &FilterScope::CurrentList,
            sort_field: SortField::Updated,
            sort_direction: SortDirection::Desc,
            description_scroll: 0,
            syncing: false,
            sync_tick: 0,
            rate_limit: RateLimitInfo::default(),
            score_format: ScoreFormat::Point10Decimal,
            toast: None,
            now_unix: 1_700_000_000,
            visible_items: VisibleItems::Slice(&items),
            selected_item: Some(&item),
        };
        let mut cover = None;
        let mut offset = 0;
        terminal
            .draw(|f| {
                cover = render_library_base(
                    f,
                    f.area(),
                    &view,
                    &mut offset,
                    &mut LayoutRegions::default(),
                );
            })
            .unwrap();
        cover.map(|(_, rect)| rect)
    };

    // 55 cols can display cover art when height allows.
    let rect_55 = measure_cover(55, 36).expect("55x36 should display cover art");
    let rect_78 = measure_cover(78, 36).expect("78x36 should display cover art");
    let rect_140 = measure_cover(140, 45).expect("140x45 should display cover art");

    // Cover scales monotonically across all widths (including the 76-col sidebar
    // and 84-col padding transitions) inside Spotlight interior (y >= 3).
    let mut prev_w = 0u16;
    let mut prev_h = 0u16;
    for w in 48..=140u16 {
        let rect = measure_cover(w, 36).expect("48..=140 x 36 should display cover art");
        assert!(
            rect.width >= prev_w && rect.height >= prev_h,
            "cover shrank when widening to {w} cols: {rect:?} < ({prev_w}, {prev_h})"
        );
        assert!(
            rect.y >= 3,
            "cover escaped Spotlight interior at {w} cols: {rect:?}"
        );
        prev_w = rect.width;
        prev_h = rect.height;
    }
    // Small width-clamped covers are vertically centered inside Spotlight.
    let rect_48 = measure_cover(48, 36).expect("48x36 should display cover art");
    assert!(
        rect_48.y > 3,
        "small cover at 48x36 should be vertically centered: {rect_48:?}"
    );
    for (w, h) in [(48u16, 24u16), (55, 24), (60, 26), (78, 24)] {
        let rect = measure_cover(w, h).expect("compact/short terminal should display cover art");
        assert!(
            rect.y >= 3,
            "cover escaped Spotlight interior at {w}x{h}: {rect:?}"
        );
    }
    assert!(rect_140.width > rect_78.width && rect_78.width > rect_55.width);
}

#[test]
fn narrow_tiling_widths_under_57_avoid_clipping_tabs_controls_and_footer() {
    let palette = ThemePalette::from_name("anilist");
    let item = make_item(
        1,
        "The Exiled Heavy Knight",
        None,
        LibraryStatus::Watching,
        21,
        Some(26),
        ScoreRaw::new(82),
    );
    let items = [&item];

    for (w, h, expect_cover) in [(40u16, 30u16, false), (48, 34, true), (56, 38, true)] {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        let view = LibraryView {
            palette,
            spotlight_accent: palette.accent,
            layout_cfg: LayoutConfig::default(),
            columns: DEFAULT_LIB_COLS,
            column_widths: DEFAULT_NO_WIDTHS,
            media_type: MediaType::Anime,
            username: Some("nkaet"),
            counts: [1, 0, 0, 0, 0, 0],
            overview: LibraryOverview {
                total_titles: 1,
                episodes_watched: 21,
                rated_count: 1,
                mean_avg_score: Some(91),
                unwatched_episodes: 0,
            },
            active_status: LibraryStatus::Watching,
            focus: &FocusPane::Table,
            sidebar_index: 0,
            table_selected: 0,
            filter_query: "",
            filter_active: false,
            filter_scope: &FilterScope::CurrentList,
            sort_field: SortField::Updated,
            sort_direction: SortDirection::Desc,
            description_scroll: 0,
            syncing: false,
            sync_tick: 0,
            rate_limit: RateLimitInfo::default(),
            score_format: ScoreFormat::Point10Decimal,
            toast: None,
            now_unix: 1_700_000_000,
            visible_items: VisibleItems::Slice(&items),
            selected_item: Some(&item),
        };
        let mut cover = None;
        let mut offset = 0;
        terminal
            .draw(|f| {
                cover = render_library_base(
                    f,
                    f.area(),
                    &view,
                    &mut offset,
                    &mut LayoutRegions::default(),
                );
            })
            .unwrap();

        assert_eq!(
            cover.is_some(),
            expect_cover,
            "unexpected cover visibility at {w}x{h}"
        );
        let rendered = buffer_to_string(terminal.backend());
        // All 6 collection tabs stay visible and unclipped without a 3-row box.
        assert!(rendered.contains("Watching"));
        assert!(rendered.contains("Rep"));
        // All 4 Spotlight actions stay visible.
        assert!(rendered.contains("o Web"));
        // Footer ends cleanly with `q Quit` (never clipped mid-word).
        assert!(
            rendered.contains("q Quit"),
            "footer clipped at {w}x{h}:\n{rendered}"
        );
    }
}

#[test]
fn anime_table_viewport_window_handles_scrolling_shrinking_and_tiny_heights() {
    let palette = ThemePalette::from_name("anilist");
    let items: Vec<_> = (0..25u32)
        .map(|idx| {
            make_item(
                100 + idx,
                &format!("Viewport Show {idx:02}"),
                None,
                LibraryStatus::Watching,
                idx,
                Some(24),
                None,
            )
        })
        .collect();
    let item_refs: Vec<_> = items.iter().collect();

    fn make_view<'a>(
        palette: ThemePalette,
        selected: usize,
        visible: &'a [&'a AnimeItem],
    ) -> LibraryView<'a> {
        LibraryView {
            palette,
            spotlight_accent: palette.accent,
            layout_cfg: LayoutConfig::default(),
            columns: DEFAULT_LIB_COLS,
            column_widths: DEFAULT_NO_WIDTHS,
            media_type: MediaType::Anime,
            username: Some("nkaet"),
            counts: [visible.len(), 0, 0, 0, 0, 0],
            overview: LibraryOverview {
                total_titles: visible.len(),
                episodes_watched: 0,
                rated_count: 0,
                mean_avg_score: None,
                unwatched_episodes: 0,
            },
            active_status: LibraryStatus::Watching,
            focus: &FocusPane::Table,
            sidebar_index: 0,
            table_selected: selected,
            filter_query: "",
            filter_active: false,
            filter_scope: &FilterScope::CurrentList,
            sort_field: SortField::Updated,
            sort_direction: SortDirection::Desc,
            description_scroll: 0,
            syncing: false,
            sync_tick: 0,
            rate_limit: RateLimitInfo::default(),
            score_format: ScoreFormat::Point10Decimal,
            toast: None,
            now_unix: 1_700_000_000,
            visible_items: VisibleItems::Slice(visible),
            selected_item: visible.get(selected).copied(),
        }
    }

    // Area 80x8 => inner height = 6 => 1 header + 5 viewport rows (scrolloff = 2).
    let mut terminal = Terminal::new(TestBackend::new(80, 8)).unwrap();
    let mut offset = 0usize;

    // Moving down to row 3 (within 2 rows of bottom of [0..5]) scrolls early by 1 row -> [1..6].
    let view = make_view(palette, 3, &item_refs);
    terminal
        .draw(|f| {
            render_anime_table(
                f,
                f.area(),
                &view,
                &mut offset,
                &mut LayoutRegions::default(),
            )
        })
        .unwrap();
    assert_eq!(offset, 1);

    // Scroll down to row 14 => window [12..17] (2 rows above & 2 rows below), offset = 12.
    let view = make_view(palette, 14, &item_refs);
    terminal
        .draw(|f| {
            render_anime_table(
                f,
                f.area(),
                &view,
                &mut offset,
                &mut LayoutRegions::default(),
            )
        })
        .unwrap();
    assert_eq!(offset, 12);
    let buf = buffer_to_string(terminal.backend());
    assert!(buf.contains("Viewport Show 12"));
    assert!(buf.contains("Viewport Show 14"));
    assert!(buf.contains("Viewport Show 16"));
    assert!(!buf.contains("Viewport Show 11"));
    assert!(!buf.contains("Viewport Show 17"));

    // At the very bottom (row 24), offset clamps at 20 ([20..25]); moving up to 23 keeps offset = 20.
    let view = make_view(palette, 24, &item_refs);
    terminal
        .draw(|f| {
            render_anime_table(
                f,
                f.area(),
                &view,
                &mut offset,
                &mut LayoutRegions::default(),
            )
        })
        .unwrap();
    assert_eq!(offset, 20);
    let view = make_view(palette, 23, &item_refs);
    terminal
        .draw(|f| {
            render_anime_table(
                f,
                f.area(),
                &view,
                &mut offset,
                &mut LayoutRegions::default(),
            )
        })
        .unwrap();
    assert_eq!(offset, 20);

    // Scroll up to row 7 => keeps 2 context rows above (offset = 5, window [5..10]).
    let view = make_view(palette, 7, &item_refs);
    terminal
        .draw(|f| {
            render_anime_table(
                f,
                f.area(),
                &view,
                &mut offset,
                &mut LayoutRegions::default(),
            )
        })
        .unwrap();
    assert_eq!(offset, 5);
    let buf = buffer_to_string(terminal.backend());
    assert!(buf.contains("Viewport Show 05"));
    assert!(buf.contains("Viewport Show 09"));
    assert!(!buf.contains("Viewport Show 10"));

    // Filtering down to fewer rows than viewport resets offset to 0.
    let view = make_view(palette, 1, &item_refs[..3]);
    terminal
        .draw(|f| {
            render_anime_table(
                f,
                f.area(),
                &view,
                &mut offset,
                &mut LayoutRegions::default(),
            )
        })
        .unwrap();
    assert_eq!(offset, 0);

    // Tiny height where inner.height == 1 (only header, 0 viewport rows) must not panic.
    let mut tiny = Terminal::new(TestBackend::new(80, 3)).unwrap();
    offset = 5;
    let view = make_view(palette, 10, &item_refs);
    tiny.draw(|f| {
        render_anime_table(
            f,
            f.area(),
            &view,
            &mut offset,
            &mut LayoutRegions::default(),
        )
    })
    .unwrap();
    assert_eq!(offset, 0);
}

#[test]
fn mouse_interactions_support_click_scroll_modals_compact_tabs_and_ignore_hover() {
    use std::collections::HashMap;

    use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

    let mouse_event = |kind: MouseEventKind, column: u16, row: u16| MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    };

    let palette = ThemePalette::from_name("anilist");
    let watching: Vec<_> = (0..18u32)
        .map(|idx| {
            make_item(
                100 + idx,
                &format!("Watching Show {idx:02}"),
                None,
                LibraryStatus::Watching,
                idx,
                Some(24),
                None,
            )
        })
        .collect();
    let planning = vec![make_item(
        500,
        "Planned Show",
        None,
        LibraryStatus::Planning,
        0,
        Some(12),
        None,
    )];

    let mut lists = HashMap::new();
    lists.insert(LibraryStatus::Watching, watching);
    lists.insert(LibraryStatus::Planning, planning);

    let auth = crate::config::AuthSession {
        client_id: Some("123".to_owned()),
        access_token: Some("tok".to_owned()),
        username: Some("nkaet".to_owned()),
    };
    let mut state = AppState::new(palette, auth);
    state.library = crate::domain::LibraryCollection::from_lists(lists);
    state.rebuild_visible_rows();

    let mut terminal = Terminal::new(TestBackend::new(120, 32)).unwrap();
    terminal.draw(|f| super::render(f, &mut state)).unwrap();

    // Hover/movement is ignored so it never triggers redraws.
    let moved = state.handle_mouse(mouse_event(
        MouseEventKind::Moved,
        state.layout.table_pane.x + 1,
        state.layout.table_pane.y + 1,
    ));
    assert!(!moved.changed);
    assert!(moved.commands.is_empty());

    // Click a visible table row (row index 2 -> item 2).
    let rows = state.layout.table_rows_area;
    let click_row = state.handle_mouse(mouse_event(
        MouseEventKind::Down(MouseButton::Left),
        rows.x + 1,
        rows.y + 2,
    ));
    assert!(click_row.changed);
    assert_eq!(state.table_selected, 2);

    // Scroll down past the bottom of the viewport, then click row 1 inside the scrolled window.
    state.table_selected = 15;
    terminal.draw(|f| super::render(f, &mut state)).unwrap();
    let scrolled_offset = state.table_offset;
    assert!(scrolled_offset > 0);
    let rows = state.layout.table_rows_area;
    let click_scrolled = state.handle_mouse(mouse_event(
        MouseEventKind::Down(MouseButton::Left),
        rows.x + 1,
        rows.y + 1,
    ));
    assert!(click_scrolled.changed);
    assert_eq!(state.table_selected, scrolled_offset + 1);

    // Focus Details via click and scroll Spotlight without moving table selection.
    let details = state.layout.details_pane;
    let focus_details = state.handle_mouse(mouse_event(
        MouseEventKind::Down(MouseButton::Left),
        details.x + 1,
        details.y + 1,
    ));
    assert!(focus_details.changed);
    assert_eq!(state.focus, FocusPane::Details);

    let before_selected = state.table_selected;
    let scroll_details = state.handle_mouse(mouse_event(
        MouseEventKind::ScrollDown,
        details.x + 1,
        details.y + 1,
    ));
    assert!(scroll_details.changed);
    assert_eq!(state.description_scroll, 1);
    assert_eq!(state.table_selected, before_selected);

    // Scroll over Table while Details is focused still moves table selection.
    let table = state.layout.table_pane;
    let scroll_table = state.handle_mouse(mouse_event(
        MouseEventKind::ScrollUp,
        table.x + 1,
        table.y + 1,
    ));
    assert!(scroll_table.changed);
    assert_eq!(state.table_selected, before_selected - 1);
    assert_eq!(state.description_scroll, 0);

    // Open SortPicker: clicking outside dismisses it; clicking row 1 selects Title sort.
    state.modal = ActiveModal::SortPicker { selected: 0 };
    terminal.draw(|f| super::render(f, &mut state)).unwrap();
    let dismiss = state.handle_mouse(mouse_event(MouseEventKind::Down(MouseButton::Left), 0, 0));
    assert!(dismiss.changed);
    assert_eq!(state.modal, ActiveModal::None);

    state.modal = ActiveModal::SortPicker { selected: 0 };
    terminal.draw(|f| super::render(f, &mut state)).unwrap();
    let list_area = state.layout.modal_list_area;
    let pick_title = state.handle_mouse(mouse_event(
        MouseEventKind::Down(MouseButton::Left),
        list_area.x + 1,
        list_area.y + 1,
    ));
    assert!(pick_title.changed);
    assert_eq!(state.modal, ActiveModal::None);
    assert_eq!(state.sort_field, SortField::Title);

    // Help modal: clicking Theme row cycles theme.
    let prev_theme = state.theme_name().to_owned();
    state.modal = ActiveModal::Help;
    terminal.draw(|f| super::render(f, &mut state)).unwrap();
    let theme_row = state.layout.help_theme_row;
    let cycle_theme = state.handle_mouse(mouse_event(
        MouseEventKind::Down(MouseButton::Left),
        theme_row.x + 1,
        theme_row.y,
    ));
    assert!(cycle_theme.changed);
    assert_ne!(state.theme_name(), prev_theme);
    state.modal = ActiveModal::None;
    terminal.draw(|f| super::render(f, &mut state)).unwrap();

    // Click Planning in sidebar switches active status.
    let sidebar_lists = state.layout.sidebar_lists;
    let pick_planning = state.handle_mouse(mouse_event(
        MouseEventKind::Down(MouseButton::Left),
        sidebar_lists.x + 1,
        sidebar_lists.y + 1,
    ));
    assert!(pick_planning.changed);
    assert_eq!(state.active_status, LibraryStatus::Planning);

    // Compact mode (<76 cols): clicking Watching tab switches back to Watching.
    let mut narrow = Terminal::new(TestBackend::new(60, 28)).unwrap();
    narrow.draw(|f| super::render(f, &mut state)).unwrap();
    let watching_tab = state
        .layout
        .compact_tabs
        .iter()
        .flatten()
        .find(|(_, item)| *item == SidebarItem::Status(LibraryStatus::Watching))
        .map(|(rect, _)| *rect)
        .expect("watching compact tab should be recorded");
    let click_tab = state.handle_mouse(mouse_event(
        MouseEventKind::Down(MouseButton::Left),
        watching_tab.x,
        watching_tab.y,
    ));
    assert!(click_tab.changed);
    assert_eq!(state.active_status, LibraryStatus::Watching);

    // Wide mode again: two-click Sign Out safety (first click selects, second click logs out).
    terminal.draw(|f| super::render(f, &mut state)).unwrap();
    let logout_rect = state.layout.sidebar_logout;
    let first_logout = state.handle_mouse(mouse_event(
        MouseEventKind::Down(MouseButton::Left),
        logout_rect.x + 1,
        logout_rect.y,
    ));
    assert!(first_logout.changed);
    assert!(matches!(state.screen, Screen::Library));
    assert_eq!(state.focus, FocusPane::Sidebar);
    assert_eq!(state.sidebar_index, SidebarItem::ALL.len() - 1);

    let second_logout = state.handle_mouse(mouse_event(
        MouseEventKind::Down(MouseButton::Left),
        logout_rect.x + 1,
        logout_rect.y,
    ));
    assert!(second_logout.changed);
    assert!(matches!(state.screen, Screen::Auth(_)));

    // Auth screen: clicking Token field focuses AuthField::Token.
    terminal.draw(|f| super::render(f, &mut state)).unwrap();
    let token_box = state.layout.auth_token;
    let click_token = state.handle_mouse(mouse_event(
        MouseEventKind::Down(MouseButton::Left),
        token_box.x + 1,
        token_box.y + 1,
    ));
    assert!(click_token.changed);
    assert!(matches!(
        state.screen,
        Screen::Auth(ref auth) if auth.focused == AuthField::Token
    ));
}

#[test]
fn fuzzy_title_match_highlights_spans_without_spilling_into_status_suffix() {
    use crate::config::AuthSession;
    use crate::domain::LibraryCollection;
    use std::collections::HashMap;

    let palette = ThemePalette::from_name("catppuccin-mocha");
    let auth = AuthSession {
        access_token: Some("tok".to_owned()),
        client_id: Some("cid".to_owned()),
        username: Some("nkaet".to_owned()),
    };
    let mut state = AppState::new(palette, auth);
    let mut lists = HashMap::new();
    lists.insert(
        LibraryStatus::Planning,
        vec![make_item(
            10,
            "Café Terrace",
            None,
            LibraryStatus::Planning,
            0,
            Some(12),
            None,
        )],
    );
    lists.insert(
        LibraryStatus::Watching,
        vec![make_item(
            20,
            "Frieren Terrace",
            None,
            LibraryStatus::Watching,
            1,
            Some(28),
            None,
        )],
    );
    state.library = LibraryCollection::from_lists(lists);
    state.filter_scope = FilterScope::AllLists;
    state.filter_query = "terrace".to_owned();
    state.rebuild_visible_rows();
    assert_eq!(state.visible_rows().len(), 2);
    // Tie-broken alphabetically: Row 0 is "Café Terrace" (selected), Row 1 is "Frieren Terrace" (unselected).
    assert_eq!(
        state.visible_title_highlights[0],
        vec![5, 6, 7, 8, 9, 10, 11]
    );
    assert_eq!(
        state.visible_title_highlights[1],
        vec![8, 9, 10, 11, 12, 13, 14]
    );

    // Compact width (64 cols) appends " [Status]" suffix instead of a separate List column.
    let mut terminal = Terminal::new(TestBackend::new(64, 28)).unwrap();

    let find_title_row = |buf: &ratatui::buffer::Buffer, needle: &str| -> (u16, u16) {
        for y in 0..buf.area.height {
            let mut row_str = String::with_capacity(buf.area.width as usize);
            for x in 0..buf.area.width {
                row_str.push_str(buf[(x, y)].symbol());
            }
            if let Some(byte_pos) = row_str.find(needle) {
                let col = u16::try_from(row_str[..byte_pos].chars().count()).unwrap();
                return (col, y);
            }
        }
        panic!("expected '{needle}' in rendered buffer");
    };

    state.focus = FocusPane::Table;
    state.table_selected = 0;
    terminal.draw(|f| super::render(f, &mut state)).unwrap();
    let buf = terminal.backend().buffer();

    // 1. Selected + focused row 0 ("Café Terrace [Planning]"): matched "Terrace" (5..12) uses UNDERLINED;
    // unmatched prefix (0..4) and status suffix (13..23) do not.
    let (sel_x, sel_y) = find_title_row(buf, "Café Terrace [Planning]");
    for offset in 0..4u16 {
        assert!(
            !buf[(sel_x + offset, sel_y)]
                .modifier
                .contains(Modifier::UNDERLINED),
            "unmatched prefix char at offset {offset} should not be underlined"
        );
    }
    for offset in 5..12u16 {
        assert!(
            buf[(sel_x + offset, sel_y)]
                .modifier
                .contains(Modifier::UNDERLINED),
            "matched char at offset {offset} should be underlined when selected & focused"
        );
    }
    for offset in 13..23u16 {
        assert!(
            !buf[(sel_x + offset, sel_y)]
                .modifier
                .contains(Modifier::UNDERLINED),
            "status suffix at offset {offset} must never be underlined"
        );
    }

    // 2. Unselected row 1 ("Frieren Terrace [Watching]"): matched "Terrace" (8..15) uses palette.accent + BOLD,
    // while unmatched prefix (0..7) and " [Watching]" suffix (16..26) do not.
    let (unsel_x, unsel_y) = find_title_row(buf, "Frieren Terrace [Watching]");
    for offset in 0..7u16 {
        assert_ne!(buf[(unsel_x + offset, unsel_y)].fg, palette.accent);
    }
    for offset in 8..15u16 {
        let cell = &buf[(unsel_x + offset, unsel_y)];
        assert_eq!(cell.fg, palette.accent);
        assert!(cell.modifier.contains(Modifier::BOLD));
    }
    for offset in 16..26u16 {
        assert_ne!(buf[(unsel_x + offset, unsel_y)].fg, palette.accent);
    }
}

#[test]
fn adaptive_cover_accent_tints_spotlight_only_when_enabled() {
    use crate::config::{AppConfig, AuthSession};
    use crate::domain::LibraryCollection;
    use image::{ImageBuffer, Rgba};
    use std::collections::HashMap;

    let palette = ThemePalette::from_name("anilist");
    let auth = AuthSession {
        access_token: Some("tok".to_owned()),
        client_id: Some("cid".to_owned()),
        username: Some("nkaet".to_owned()),
    };
    let mut state = AppState::new_with_config(palette, AppConfig::default(), auth);
    let item = make_item(
        42,
        "Crimson Title",
        None,
        LibraryStatus::Watching,
        5,
        Some(12),
        None,
    );
    let mut lists = HashMap::new();
    lists.insert(LibraryStatus::Watching, vec![item]);
    state.library = LibraryCollection::from_lists(lists);
    state.rebuild_visible_rows();
    state.focus = FocusPane::Details;

    let picker = Picker::halfblocks();
    let img = DynamicImage::ImageRgba8(ImageBuffer::from_pixel(4, 4, Rgba([220, 40, 60, 255])));
    let proto = picker.new_resize_protocol(img);
    let cover_rgb = [220, 40, 60];
    let expected_spotlight = crate::color::adaptive_accent(cover_rgb, palette);
    assert_ne!(expected_spotlight, palette.accent);
    state.cover_cache.insert_with_accent(
        MediaId(NonZeroU32::new(42).unwrap()),
        proto,
        Some(cover_rgb),
    );

    let mut terminal = Terminal::new(TestBackend::new(120, 36)).unwrap();
    terminal.draw(|f| super::render(f, &mut state)).unwrap();
    let buf = terminal.backend().buffer();

    // Spotlight border uses adaptive accent when focused.
    let details = state.layout.details_pane;
    assert_eq!(buf[(details.x, details.y)].fg, expected_spotlight);

    // Anime title inside Spotlight uses adaptive accent.
    let mut found_title_fg = None;
    for y in details.y..details.bottom() {
        let mut row_str = String::new();
        for x in details.x..details.right() {
            row_str.push_str(buf[(x, y)].symbol());
        }
        if let Some(pos) = row_str.find("Crimson Title") {
            let col = details.x + u16::try_from(row_str[..pos].chars().count()).unwrap();
            found_title_fg = Some(buf[(col, y)].fg);
            break;
        }
    }
    assert_eq!(found_title_fg, Some(expected_spotlight));

    // Sidebar active list still uses static palette.accent.
    let sidebar_lists = state.layout.sidebar_lists;
    assert_eq!(buf[(sidebar_lists.x, sidebar_lists.y)].fg, palette.accent);
}

#[test]
fn help_modal_displays_adaptive_accent_toggle_without_text_collapse() {
    let backend = TestBackend::new(100, 32);
    let mut terminal = Terminal::new(backend).unwrap();
    let palette = ThemePalette::from_name("anilist");
    let mut off_ctx = ModalContext {
        status: None,
        score: None,
        score_format: ScoreFormat::Point10Decimal,
        score_pref: ScoreFormatPreference::Auto,
        api_score_format: None,
        theme_name: "anilist",
        rating_input: "",
        rating_input_error: None,
        notes_input: "",
        selected_title: None,
        sort_field: SortField::Updated,
        sort_direction: SortDirection::Desc,
        adaptive_cover_accent: false,
        media_type: MediaType::Anime,
        search_add: None,
        media_detail: None,
    };
    terminal
        .draw(|f| {
            let area = f.area();
            fill_background(f, area, palette);
            render_modal(
                f,
                area,
                &ActiveModal::Help,
                palette,
                &mut off_ctx,
                &mut LayoutRegions::default(),
            );
        })
        .unwrap();
    let buf = buffer_to_string(terminal.backend());
    assert!(buf.contains("[c]"));
    assert!(buf.contains("Adaptive Cover Accent: Off"));
    assert!(buf.contains("Close"));
}

#[test]
fn manga_mode_renders_manga_pill_reading_chapters_and_status_column() {
    let palette = ThemePalette::from_name("anilist");
    let item = make_item(
        30002,
        "Berserk",
        None,
        LibraryStatus::Watching,
        120,
        Some(376),
        None,
    );
    let items = [&item];
    let view = LibraryView {
        palette,
        spotlight_accent: palette.accent,
        layout_cfg: LayoutConfig::default(),
        columns: DEFAULT_LIB_COLS,
        column_widths: DEFAULT_NO_WIDTHS,
        media_type: MediaType::Manga,
        username: Some("alice"),
        counts: [1, 0, 0, 0, 0, 0],
        overview: LibraryOverview {
            total_titles: 1,
            episodes_watched: 120,
            rated_count: 1,
            mean_avg_score: Some(94),
            unwatched_episodes: 0,
        },
        active_status: LibraryStatus::Watching,
        focus: &FocusPane::Table,
        sidebar_index: 0,
        table_selected: 0,
        filter_query: "",
        filter_active: false,
        filter_scope: &FilterScope::CurrentList,
        sort_field: SortField::Updated,
        sort_direction: SortDirection::Desc,
        description_scroll: 0,
        syncing: false,
        sync_tick: 0,
        rate_limit: RateLimitInfo::default(),
        score_format: ScoreFormat::Point10Decimal,
        toast: None,
        now_unix: 1_700_000_000,
        visible_items: VisibleItems::Slice(&items),
        selected_item: Some(&item),
    };

    let mut terminal = Terminal::new(TestBackend::new(140, 40)).unwrap();
    let mut table_offset = 0;
    let mut layout = LayoutRegions::default();
    terminal
        .draw(|f| {
            let area = f.area();
            fill_background(f, area, palette);
            render_library_base(f, area, &view, &mut table_offset, &mut layout);
        })
        .unwrap();

    let rendered = buffer_to_string(terminal.backend());
    assert!(rendered.contains("Anime / Manga"));
    assert!(rendered.contains("Reading"));
    assert!(rendered.contains("Ch 120 / 376"));
    assert!(rendered.contains("Chapters"));
    assert!(rendered.contains("Status"));
    assert_ne!(layout.media_toggle, Rect::default());
}

#[test]
fn notes_render_in_spotlight_and_notes_editor_modal() {
    let palette = ThemePalette::from_name("anilist");
    let item = make_item(
        1,
        "Frieren: Beyond Journey's End",
        None,
        LibraryStatus::Watching,
        14,
        Some(28),
        None,
    )
    .with_notes(Some("Rewatch ep 10 before S2".to_owned()));
    let items = [&item];
    let view = LibraryView {
        palette,
        spotlight_accent: palette.accent,
        layout_cfg: LayoutConfig::default(),
        columns: DEFAULT_LIB_COLS,
        column_widths: DEFAULT_NO_WIDTHS,
        media_type: MediaType::Anime,
        username: Some("alice"),
        counts: [1, 0, 0, 0, 0, 0],
        overview: LibraryOverview {
            total_titles: 1,
            episodes_watched: 14,
            rated_count: 1,
            mean_avg_score: Some(91),
            unwatched_episodes: 0,
        },
        active_status: LibraryStatus::Watching,
        focus: &FocusPane::Table,
        sidebar_index: 0,
        table_selected: 0,
        filter_query: "",
        filter_active: false,
        filter_scope: &FilterScope::CurrentList,
        sort_field: SortField::Updated,
        sort_direction: SortDirection::Desc,
        description_scroll: 0,
        syncing: false,
        sync_tick: 0,
        rate_limit: RateLimitInfo::default(),
        score_format: ScoreFormat::Point10Decimal,
        toast: None,
        now_unix: 1_700_000_000,
        visible_items: VisibleItems::Slice(&items),
        selected_item: Some(&item),
    };

    let mut terminal = Terminal::new(TestBackend::new(120, 36)).unwrap();
    let mut table_offset = 0;
    let mut layout = LayoutRegions::default();
    terminal
        .draw(|f| {
            let area = f.area();
            fill_background(f, area, palette);
            render_library_base(f, area, &view, &mut table_offset, &mut layout);
        })
        .unwrap();
    let spotlight = buffer_to_string(terminal.backend());
    assert!(spotlight.contains("Note: Rewatch ep 10 before S2"));
    assert!(spotlight.contains("91% ━━━━━ · n Note"));
    assert!(!spotlight.contains("✎"));
    let footer_row = spotlight.lines().last().expect("footer row");
    assert!(footer_row.contains("n Note"));
    assert!(!footer_row.contains("r Rate"));

    let item_without_note = item.clone().with_notes(None);
    let items_without_note = [&item_without_note];
    let view_without_note = LibraryView {
        visible_items: VisibleItems::Slice(&items_without_note),
        selected_item: Some(&item_without_note),
        ..view
    };
    terminal
        .draw(|f| {
            let area = f.area();
            fill_background(f, area, palette);
            render_library_base(f, area, &view_without_note, &mut table_offset, &mut layout);
        })
        .unwrap();
    let without_note_buf = buffer_to_string(terminal.backend());
    assert!(!without_note_buf.contains("91% ━━━━━ · n Note"));
    assert!(!without_note_buf.contains("✎"));

    let mut modal_ctx = ModalContext {
        status: Some(LibraryStatus::Watching),
        score: None,
        score_format: ScoreFormat::Point10Decimal,
        score_pref: ScoreFormatPreference::Auto,
        api_score_format: None,
        theme_name: "anilist",
        rating_input: "",
        rating_input_error: None,
        notes_input: "Line 1\nLine 2 日本語",
        selected_title: Some("Frieren: Beyond Journey's End"),
        sort_field: SortField::Updated,
        sort_direction: SortDirection::Desc,
        adaptive_cover_accent: true,
        media_type: MediaType::Anime,
        search_add: None,
        media_detail: None,
    };
    terminal
        .draw(|f| {
            let area = f.area();
            fill_background(f, area, palette);
            render_modal(
                f,
                area,
                &ActiveModal::NotesEditor,
                palette,
                &mut modal_ctx,
                &mut layout,
            );
        })
        .unwrap();
    let modal_buf = buffer_to_string(terminal.backend());
    assert!(modal_buf.contains("Note · Frieren"));
    assert!(modal_buf.contains("Line 1"));
    assert!(modal_buf.contains("Line 2 "));
    assert!(modal_buf.contains('日') && modal_buf.contains('本') && modal_buf.contains('語'));
    assert!(modal_buf.contains("Enter Save"));
}

#[test]
fn seasonals_page_and_search_add_modal_render_across_viewports() {
    let palette = ThemePalette::from_name("anilist");
    let item1 = CatalogMedia {
        id: MediaId(NonZeroU32::new(701).unwrap()),
        media_type: MediaType::Anime,
        title: "Seasonal Hit One".to_owned(),
        alt_title: Some("Hit Alt".to_owned()),
        episodes: Some(12),
        release_status: "RELEASING".to_owned(),
        format: Some("TV".to_owned()),
        season: Some(AnimeSeason::Fall),
        season_year: Some(2026),
        next_airing: None,
        average_score: Some(88),
        popularity: Some(90_000),
        genres: vec!["Action".to_owned(), "Adventure".to_owned()],
        studio: Some("Madhouse".to_owned()),
        description_text: "Exciting seasonal premiere.".to_owned(),
        cover_url: None,
        site_url: Some("https://anilist.co/anime/701".to_owned()),
    };
    let item2 = CatalogMedia {
        id: MediaId(NonZeroU32::new(702).unwrap()),
        media_type: MediaType::Anime,
        title: "Seasonal Movie Two".to_owned(),
        alt_title: None,
        episodes: Some(1),
        release_status: "FINISHED".to_owned(),
        format: Some("MOVIE".to_owned()),
        season: Some(AnimeSeason::Fall),
        season_year: Some(2026),
        next_airing: None,
        average_score: Some(81),
        popularity: Some(40_000),
        genres: vec!["Drama".to_owned()],
        studio: None,
        description_text: "Feature film.".to_owned(),
        cover_url: None,
        site_url: None,
    };
    let items = [item1.clone(), item2];

    let lookup_none = |_: MediaId| None;
    let lookup_first = |id: MediaId| {
        if id.get() == 701 {
            Some(LibraryStatus::Planning)
        } else {
            None
        }
    };

    for (w, h) in [(140u16, 45u16), (60, 20), (20, 8)] {
        for view_mode in [
            BrowseViewMode::Carousel,
            BrowseViewMode::Grid,
            BrowseViewMode::List,
        ] {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            let mut offset = 0usize;
            let mut layout = LayoutRegions::default();
            let view = SeasonalsView {
                palette,
                spotlight_accent: palette.accent,
                layout_cfg: LayoutConfig::default(),
                browse_columns: DEFAULT_BROWSE_COLS,
                username: Some("alice"),
                media_type: MediaType::Anime,
                section: BrowseSection::ThisSeason,
                focus: FocusPane::Table,
                section_counts: [Some(25), Some(2), Some(25), Some(25), Some(25)],
                hide_in_library: true,
                sort: BrowseSort::Score,
                view_mode,
                season: AnimeSeason::Fall,
                year: 2026,
                loading: false,
                error: None,
                sync_tick: 0,
                rate_limit: RateLimitInfo::default(),
                filter_query: "",
                filter_active: false,
                description_scroll: 0,
                selected: 0,
                items: &items,
                visible_indices: &[0, 1],
                highlights: &[],
                selected_media: Some(&items[0]),
                selected_library_status: Some(LibraryStatus::Planning),
                library_lookup: &lookup_first,
                cover_size: &|_, _| None,
                toast: None,
                now_unix: 1_796_428_800,
            };
            terminal
                .draw(|f| {
                    let area = f.area();
                    fill_background(f, area, palette);
                    render_seasonals_base(f, area, &view, &mut offset, &mut layout);
                })
                .unwrap();

            if w >= 60 {
                let buf = buffer_to_string(terminal.backend());
                assert!(buf.contains("Browse"));
                assert!(buf.contains("Fall 2026"));
                assert!(buf.contains("● Seasonal"));
                if w >= 100 {
                    assert!(buf.contains("● Seasonal Hit"));
                    assert!(buf.contains("Seasonal Hit One"));
                    assert!(buf.contains("Trending Now"));
                    assert!(buf.contains("This Season"));
                    assert!(buf.contains("Discover"));
                    assert!(buf.contains("Sort: Score"));
                    assert!(!buf.contains("Tracked"));
                    if view_mode == BrowseViewMode::Carousel {
                        assert!(buf.contains("#1"));
                        assert!(buf.contains("88%"));
                        assert!(buf.contains("90.0k fans"));
                        assert!(layout.grid_cards[0].is_some());
                        assert!(layout.grid_cards[1].is_some());
                    } else if view_mode == BrowseViewMode::Grid {
                        assert!(buf.contains("Enter/i Details"));
                        assert!(layout.grid_cards[0].is_some());
                        assert!(layout.grid_cards[1].is_some());
                    } else {
                        assert!(buf.contains("88%"));
                        assert!(buf.contains("90.0k fans"));
                        assert!(buf.contains("✓ Planning"));
                    }
                } else {
                    assert!(buf.contains("Trend"));
                    assert!(buf.contains("Season"));
                }
            }
        }
    }

    // Manga Browse view check (Ch header, Reading badge, Trending Now header)
    {
        let manga_item = CatalogMedia {
            id: MediaId(NonZeroU32::new(703).unwrap()),
            media_type: MediaType::Manga,
            title: "Manga Legend".to_owned(),
            alt_title: None,
            episodes: Some(376),
            release_status: "RELEASING".to_owned(),
            format: Some("MANGA".to_owned()),
            season: None,
            season_year: Some(1989),
            next_airing: None,
            average_score: Some(94),
            popularity: Some(200_000),
            genres: vec!["Action".to_owned()],
            studio: None,
            description_text: "Classic dark fantasy.".to_owned(),
            cover_url: None,
            site_url: None,
        };
        let manga_items = [manga_item.clone()];
        let manga_lookup = |id: MediaId| {
            if id.get() == 703 {
                Some(LibraryStatus::Watching)
            } else {
                None
            }
        };
        let mut terminal = Terminal::new(TestBackend::new(120, 36)).unwrap();
        let mut offset = 0usize;
        let mut layout = LayoutRegions::default();
        let manga_view = SeasonalsView {
            palette,
            spotlight_accent: palette.accent,
            layout_cfg: LayoutConfig::default(),
            browse_columns: DEFAULT_BROWSE_COLS,
            username: Some("alice"),
            media_type: MediaType::Manga,
            section: BrowseSection::Trending,
            focus: FocusPane::Table,
            section_counts: [Some(1), Some(25), Some(25), None, None],
            hide_in_library: false,
            sort: BrowseSort::Default,
            view_mode: BrowseViewMode::List,
            season: AnimeSeason::Fall,
            year: 2026,
            loading: false,
            error: None,
            sync_tick: 0,
            rate_limit: RateLimitInfo::default(),
            filter_query: "",
            filter_active: false,
            description_scroll: 0,
            selected: 0,
            items: &manga_items,
            visible_indices: &[0],
            highlights: &[],
            selected_media: Some(&manga_items[0]),
            selected_library_status: Some(LibraryStatus::Watching),
            library_lookup: &manga_lookup,
            cover_size: &|_, _| None,
            toast: None,
            now_unix: 1_796_428_800,
        };
        terminal
            .draw(|f| {
                let area = f.area();
                fill_background(f, area, palette);
                render_seasonals_base(f, area, &manga_view, &mut offset, &mut layout);
            })
            .unwrap();
        let mbuf = buffer_to_string(terminal.backend());
        assert!(mbuf.contains("Trending Now · 1 manga"));
        assert!(mbuf.contains("● Manga Legend"));
        assert!(mbuf.contains("✓ Reading"));
        assert!(mbuf.contains("376 ch"));
    }

    // Empty loading state
    let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
    let mut offset = 0usize;
    let mut layout = LayoutRegions::default();
    let loading_view = SeasonalsView {
        palette,
        spotlight_accent: palette.accent,
        layout_cfg: LayoutConfig::default(),
        browse_columns: DEFAULT_BROWSE_COLS,
        username: Some("alice"),
        media_type: MediaType::Anime,
        section: BrowseSection::ThisSeason,
        focus: FocusPane::Table,
        section_counts: [None; 5],
        hide_in_library: false,
        sort: BrowseSort::Default,
        view_mode: BrowseViewMode::Carousel,
        season: AnimeSeason::Winter,
        year: 2027,
        loading: true,
        error: None,
        sync_tick: 1,
        rate_limit: RateLimitInfo::default(),
        filter_query: "",
        filter_active: false,
        description_scroll: 0,
        selected: 0,
        items: &[],
        visible_indices: &[],
        highlights: &[],
        selected_media: None,
        selected_library_status: None,
        library_lookup: &lookup_none,
        cover_size: &|_, _| None,
        toast: None,
        now_unix: 1_796_428_800,
    };
    terminal
        .draw(|f| {
            let area = f.area();
            fill_background(f, area, palette);
            render_seasonals_base(f, area, &loading_view, &mut offset, &mut layout);
        })
        .unwrap();
    let loading_buf = buffer_to_string(terminal.backend());
    assert!(loading_buf.contains("Loading Winter 2027 anime..."));

    // SearchAdd modal across wide, narrow, and tiny viewports
    let search_lookup = |mt: MediaType, id: MediaId| {
        if mt == MediaType::Anime && id.get() == 701 {
            Some(LibraryStatus::Planning)
        } else {
            None
        }
    };
    for (w, h) in [(120u16, 36u16), (60, 20), (20, 8)] {
        let mut search_term = Terminal::new(TestBackend::new(w, h)).unwrap();
        let mut search_offset = 0usize;
        let mut search_layout = LayoutRegions::default();
        let mut modal_ctx = ModalContext {
            status: None,
            score: None,
            score_format: ScoreFormat::Point10Decimal,
            score_pref: ScoreFormatPreference::Auto,
            api_score_format: None,
            theme_name: "anilist",
            rating_input: "",
            rating_input_error: None,
            notes_input: "",
            selected_title: None,
            sort_field: SortField::Updated,
            sort_direction: SortDirection::Desc,
            adaptive_cover_accent: true,
            media_type: MediaType::Anime,
            search_add: Some(SearchAddView {
                media_type: MediaType::Anime,
                query: "Seasonal",
                results: &items,
                selected: 0,
                offset: &mut search_offset,
                loading: false,
                error: None,
                sync_tick: 0,
                needs_search: false,
                library_lookup: &search_lookup,
            }),
            media_detail: None,
        };
        let mut modal_covers = Vec::new();
        search_term
            .draw(|f| {
                let area = f.area();
                fill_background(f, area, palette);
                modal_covers = render_modal(
                    f,
                    area,
                    &ActiveModal::SearchAdd,
                    palette,
                    &mut modal_ctx,
                    &mut search_layout,
                );
            })
            .unwrap();

        if w >= 60 {
            let sbuf = buffer_to_string(search_term.backend());
            assert!(sbuf.contains("Add to Planning · 2 results"));
            assert!(sbuf.contains("Seasonal Hit One"));
            assert!(sbuf.contains("✓ Planning"));
            assert!(sbuf.contains("2026 TV"));
            assert_eq!(
                modal_covers.len(),
                2,
                "{w}x{h}: expected 2 cover thumbnails"
            );
            for &(_, thumb) in &modal_covers {
                assert_eq!((thumb.width, thumb.height), (4, 2));
            }
            assert!(search_layout.search_add_rows[0].is_some());
            assert!(search_layout.search_add_rows[1].is_some());
        }
    }
}

#[test]
fn top_bar_unicode_username_aligns_hitboxes_and_filter_field() {
    let palette = ThemePalette::from_name("anilist");
    let item = make_item(
        154587,
        "Frieren",
        None,
        LibraryStatus::Watching,
        12,
        Some(28),
        None,
    );
    let items = [&item];
    let view = LibraryView {
        palette,
        spotlight_accent: palette.accent,
        layout_cfg: LayoutConfig::default(),
        columns: DEFAULT_LIB_COLS,
        column_widths: DEFAULT_NO_WIDTHS,
        media_type: MediaType::Anime,
        username: Some("日本太郎"),
        counts: [1, 0, 0, 0, 0, 0],
        overview: LibraryOverview {
            total_titles: 1,
            episodes_watched: 12,
            rated_count: 0,
            mean_avg_score: None,
            unwatched_episodes: 0,
        },
        active_status: LibraryStatus::Watching,
        focus: &FocusPane::Table,
        sidebar_index: 0,
        table_selected: 0,
        filter_query: "フリーレン",
        filter_active: true,
        filter_scope: &FilterScope::CurrentList,
        sort_field: SortField::Updated,
        sort_direction: SortDirection::Desc,
        description_scroll: 0,
        syncing: false,
        sync_tick: 0,
        rate_limit: RateLimitInfo::default(),
        score_format: ScoreFormat::Point10Decimal,
        toast: None,
        now_unix: 1_700_000_000,
        visible_items: VisibleItems::Slice(&items),
        selected_item: Some(&item),
    };

    let mut terminal = Terminal::new(TestBackend::new(110, 30)).unwrap();
    let mut offset = 0usize;
    let mut layout = LayoutRegions::default();
    terminal
        .draw(|f| {
            let area = f.area();
            fill_background(f, area, palette);
            render_library_base(f, area, &view, &mut offset, &mut layout);
        })
        .unwrap();

    let buf = terminal.backend().buffer();
    let slice_text = |rect: Rect| -> String {
        (rect.x..rect.right())
            .map(|x| buf[(x, rect.y)].symbol())
            .collect::<Vec<_>>()
            .join("")
    };

    assert_eq!(slice_text(layout.media_toggle), "Anime / Manga");
    assert_eq!(slice_text(layout.seasonals_toggle), " Browse ");
    let top = buffer_to_string(terminal.backend())
        .lines()
        .next()
        .unwrap()
        .to_owned();
    assert!(top.contains("AniList @日 本 太 郎"), "top={top:?}");
    assert!(top.contains("/ フ リ ー レ ン ▏"), "top={top:?}");
    assert!(top.contains("(List)"), "top={top:?}");
}

fn make_browse_test_items(
    count: u32,
    base_id: u32,
    prefix: &str,
    studio: &str,
    synopsis: &str,
) -> Vec<CatalogMedia> {
    (1..=count)
        .map(|i| CatalogMedia {
            average_score: Some(85),
            popularity: Some(70_000),
            studio: Some(studio.to_owned()),
            description_text: synopsis.to_owned(),
            ..crate::test_support::sample_catalog_media(
                base_id + i,
                &format!("{prefix} {i}"),
                MediaType::Anime,
            )
        })
        .collect()
}

#[test]
fn browse_carousel_covers_are_centered_large_and_tightly_framed() {
    let palette = ThemePalette::from_name("anilist");
    let items = make_browse_test_items(
        12,
        900,
        "Carousel Show",
        "Trigger",
        "A sample synopsis for carousel geometry verification.",
    );
    let visible_indices: Vec<usize> = (0..items.len()).collect();
    let lookup_none = |_: MediaId| None;

    for (w, h, min_cover_h, min_syn_h) in [
        (100u16, 30u16, 10u16, 10u16),
        (120, 36, 14, 11),
        (132, 36, 14, 11),
        (140, 45, 20, 13),
        (160, 50, 24, 15),
        (200, 50, 24, 15),
    ] {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        let mut offset = 0usize;
        let mut layout = LayoutRegions::default();
        let view = SeasonalsView {
            palette,
            spotlight_accent: palette.accent,
            layout_cfg: LayoutConfig::default(),
            browse_columns: DEFAULT_BROWSE_COLS,
            username: Some("nk2t"),
            media_type: MediaType::Anime,
            section: BrowseSection::Trending,
            focus: FocusPane::Table,
            section_counts: [Some(12), Some(12), Some(12), Some(12), Some(12)],
            hide_in_library: false,
            sort: BrowseSort::Default,
            view_mode: BrowseViewMode::Carousel,
            season: AnimeSeason::Fall,
            year: 2026,
            loading: false,
            error: None,
            sync_tick: 0,
            rate_limit: RateLimitInfo::default(),
            filter_query: "",
            filter_active: false,
            description_scroll: 0,
            selected: 1,
            items: &items,
            visible_indices: &visible_indices,
            highlights: &[],
            selected_media: Some(&items[1]),
            selected_library_status: None,
            library_lookup: &lookup_none,
            cover_size: &|_, _| None,
            toast: None,
            now_unix: 1_796_428_800,
        };
        let mut res = browse::BrowseRenderResult {
            cover_targets: Vec::new(),
            grid_cols: 0,
            grid_visible_rows: 0,
        };
        terminal
            .draw(|f| {
                let area = f.area();
                fill_background(f, area, palette);
                res = render_seasonals_base(f, area, &view, &mut offset, &mut layout);
            })
            .unwrap();

        assert!(
            layout.details_pane.height >= min_syn_h,
            "{w}x{h}: Synopsis foot too short (h={} < {min_syn_h})",
            layout.details_pane.height
        );
        assert!(
            layout.details_info_area.height >= 15,
            "{w}x{h}: Info arm too short (h={} < 15)",
            layout.details_info_area.height
        );

        let cards: Vec<Rect> = layout
            .grid_cards
            .iter()
            .flatten()
            .map(|&(r, _)| r)
            .collect();
        assert_eq!(
            res.cover_targets.len(),
            cards.len(),
            "{w}x{h}: every visible card must emit a cover target"
        );
        for (idx, (&(_, cover), &card)) in res.cover_targets.iter().zip(cards.iter()).enumerate() {
            let card_inner = Rect::new(
                card.x + 1,
                card.y + 1,
                card.width.saturating_sub(2),
                card.height.saturating_sub(2),
            );
            let text_y = card_inner.bottom().saturating_sub(2);
            assert!(
                cover.height >= min_cover_h,
                "{w}x{h} card {idx}: cover too small (h={} < {min_cover_h})",
                cover.height
            );
            assert_eq!(
                cover.bottom(),
                text_y,
                "{w}x{h} card {idx}: cover must sit flush above the title row (0 blank rows)"
            );
            let left_pad = cover.x.saturating_sub(card_inner.x);
            let right_pad = card_inner.right().saturating_sub(cover.right());
            assert!(
                left_pad.abs_diff(right_pad) <= 1,
                "{w}x{h} card {idx}: cover not centered (left_pad={left_pad}, right_pad={right_pad}, card_inner={card_inner:?}, cover={cover:?})"
            );
            assert!(
                left_pad <= 4 && right_pad <= 4,
                "{w}x{h} card {idx}: excessive side margin around cover (left_pad={left_pad}, right_pad={right_pad})"
            );
        }
    }

    // When a decoded cover is shorter than max_cover_h (e.g. tall terminal font or wide poster),
    // anchoring its bottom to `text_y` keeps zero blank rows between cover and title.
    {
        let mut terminal = Terminal::new(TestBackend::new(120, 36)).unwrap();
        let mut offset = 0usize;
        let mut layout = LayoutRegions::default();
        let short_cover = |_: MediaId, max_box: Rect| {
            Some((
                max_box.width.saturating_sub(2),
                max_box.height.saturating_sub(3),
            ))
        };
        let view = SeasonalsView {
            palette,
            spotlight_accent: palette.accent,
            layout_cfg: LayoutConfig::default(),
            browse_columns: DEFAULT_BROWSE_COLS,
            username: Some("nk2t"),
            media_type: MediaType::Anime,
            section: BrowseSection::Trending,
            focus: FocusPane::Table,
            section_counts: [Some(12), Some(12), Some(12), Some(12), Some(12)],
            hide_in_library: false,
            sort: BrowseSort::Default,
            view_mode: BrowseViewMode::Carousel,
            season: AnimeSeason::Fall,
            year: 2026,
            loading: false,
            error: None,
            sync_tick: 0,
            rate_limit: RateLimitInfo::default(),
            filter_query: "",
            filter_active: false,
            description_scroll: 0,
            selected: 0,
            items: &items,
            visible_indices: &visible_indices,
            highlights: &[],
            selected_media: Some(&items[0]),
            selected_library_status: None,
            library_lookup: &lookup_none,
            cover_size: &short_cover,
            toast: None,
            now_unix: 1_796_428_800,
        };
        let mut res = browse::BrowseRenderResult {
            cover_targets: Vec::new(),
            grid_cols: 0,
            grid_visible_rows: 0,
        };
        terminal
            .draw(|f| {
                let area = f.area();
                fill_background(f, area, palette);
                res = render_seasonals_base(f, area, &view, &mut offset, &mut layout);
            })
            .unwrap();
        let cards: Vec<Rect> = layout
            .grid_cards
            .iter()
            .flatten()
            .map(|&(r, _)| r)
            .collect();
        for (&(_, cover), &card) in res.cover_targets.iter().zip(cards.iter()) {
            let text_y = card.bottom().saturating_sub(3);
            assert_eq!(
                cover.bottom(),
                text_y,
                "shorter fitted cover must still sit flush above title (0 blank rows)"
            );
        }
    }
}

#[test]
fn browse_list_view_renders_spotlight_cover_target_across_viewports() {
    let palette = ThemePalette::from_name("anilist");
    let items = make_browse_test_items(
        12,
        900,
        "Carousel Show",
        "Trigger",
        "A sample synopsis for carousel geometry verification.",
    );
    let visible_indices: Vec<usize> = (0..items.len()).collect();
    let lookup_none = |_: MediaId| None;

    // List view renders Library-style Spotlight with a real cover target across standard viewports.
    for (w, h) in [(80u16, 24u16), (100, 30), (120, 36), (140, 45)] {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        let mut offset = 0usize;
        let mut layout = LayoutRegions::default();
        let view = SeasonalsView {
            palette,
            spotlight_accent: palette.accent,
            layout_cfg: LayoutConfig::default(),
            browse_columns: DEFAULT_BROWSE_COLS,
            username: Some("nk2t"),
            media_type: MediaType::Anime,
            section: BrowseSection::Trending,
            focus: FocusPane::Table,
            section_counts: [Some(12), Some(12), Some(12), Some(12), Some(12)],
            hide_in_library: false,
            sort: BrowseSort::Default,
            view_mode: BrowseViewMode::List,
            season: AnimeSeason::Fall,
            year: 2026,
            loading: false,
            error: None,
            sync_tick: 0,
            rate_limit: RateLimitInfo::default(),
            filter_query: "",
            filter_active: false,
            description_scroll: 0,
            selected: 0,
            items: &items,
            visible_indices: &visible_indices,
            highlights: &[],
            selected_media: Some(&items[0]),
            selected_library_status: None,
            library_lookup: &lookup_none,
            cover_size: &|_, _| None,
            toast: None,
            now_unix: 1_796_428_800,
        };
        let mut res = browse::BrowseRenderResult {
            cover_targets: Vec::new(),
            grid_cols: 0,
            grid_visible_rows: 0,
        };
        terminal
            .draw(|f| {
                let area = f.area();
                fill_background(f, area, palette);
                res = render_seasonals_base(f, area, &view, &mut offset, &mut layout);
            })
            .unwrap();
        assert_eq!(
            res.cover_targets.len(),
            1,
            "{w}x{h}: Browse List view must display the selected item's Spotlight cover"
        );
        let (_, cover) = res.cover_targets[0];
        assert!(
            cover.width >= 10 && cover.height >= 7,
            "{w}x{h}: Browse List view Spotlight cover too small: {cover:?}"
        );
        assert!(
            layout.details_pane.bottom() <= layout.table_pane.y,
            "{w}x{h}: expected Spotlight above Table in List view: details={:?}, table={:?}",
            layout.details_pane,
            layout.table_pane
        );
        assert!(
            layout.sidebar_pane.x > layout.table_pane.right(),
            "{w}x{h}: expected Browse sidebar on the right in List view"
        );
    }
}

#[test]
fn browse_true_grid_renders_centered_covers_and_two_line_titles() {
    let palette = ThemePalette::from_name("anilist");
    let lookup_none = |_: MediaId| None;

    // True Grid mode renders >= 2 rows of tightly centered covers with 2-line titles across viewports.
    let grid_items = make_browse_test_items(
        25,
        1100,
        "True Grid Show",
        "CloverWorks",
        "Detailed grid synopsis.",
    );
    let grid_visible: Vec<usize> = (0..grid_items.len()).collect();

    for (w, h, min_rows, min_cols, min_cover_h) in [
        (100u16, 30u16, 2usize, 4usize, 8u16),
        (120, 36, 2, 4, 11),
        (140, 45, 2, 5, 16),
        (160, 50, 2, 5, 18),
        (200, 50, 2, 6, 18),
    ] {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        let mut offset = 0usize;
        let mut layout = LayoutRegions::default();
        let view = SeasonalsView {
            palette,
            spotlight_accent: palette.accent,
            layout_cfg: LayoutConfig::default(),
            browse_columns: DEFAULT_BROWSE_COLS,
            username: Some("nk2t"),
            media_type: MediaType::Anime,
            section: BrowseSection::Trending,
            focus: FocusPane::Table,
            section_counts: [Some(25), Some(25), Some(25), Some(25), Some(25)],
            hide_in_library: false,
            sort: BrowseSort::Default,
            view_mode: BrowseViewMode::Grid,
            season: AnimeSeason::Fall,
            year: 2026,
            loading: false,
            error: None,
            sync_tick: 0,
            rate_limit: RateLimitInfo::default(),
            filter_query: "",
            filter_active: false,
            description_scroll: 0,
            selected: 0,
            items: &grid_items,
            visible_indices: &grid_visible,
            highlights: &[],
            selected_media: Some(&grid_items[0]),
            selected_library_status: None,
            library_lookup: &lookup_none,
            cover_size: &|_, _| None,
            toast: None,
            now_unix: 1_796_428_800,
        };
        let mut res = browse::BrowseRenderResult {
            cover_targets: Vec::new(),
            grid_cols: 0,
            grid_visible_rows: 0,
        };
        terminal
            .draw(|f| {
                let area = f.area();
                fill_background(f, area, palette);
                res = render_seasonals_base(f, area, &view, &mut offset, &mut layout);
            })
            .unwrap();

        assert!(
            res.grid_visible_rows >= min_rows,
            "{w}x{h}: expected >= {min_rows} grid rows, got {}",
            res.grid_visible_rows
        );
        assert!(
            res.grid_cols >= min_cols,
            "{w}x{h}: expected >= {min_cols} grid cols, got {}",
            res.grid_cols
        );
        let cards: Vec<Rect> = layout
            .grid_cards
            .iter()
            .flatten()
            .map(|&(r, _)| r)
            .collect();
        assert_eq!(res.cover_targets.len(), cards.len());
        for (idx, (&(_, cover), &card)) in res.cover_targets.iter().zip(cards.iter()).enumerate() {
            let card_inner = Rect::new(
                card.x + 1,
                card.y + 1,
                card.width.saturating_sub(2),
                card.height.saturating_sub(2),
            );
            let text_y = card_inner.bottom().saturating_sub(2);
            assert!(
                cover.height >= min_cover_h,
                "{w}x{h} grid card {idx}: cover too small (h={} < {min_cover_h})",
                cover.height
            );
            assert_eq!(
                cover.bottom(),
                text_y,
                "{w}x{h} grid card {idx}: cover must sit flush above title"
            );
            let left_pad = cover.x.saturating_sub(card_inner.x);
            let right_pad = card_inner.right().saturating_sub(cover.right());
            assert!(
                left_pad.abs_diff(right_pad) <= 1,
                "{w}x{h} grid card {idx}: cover not centered"
            );
            assert!(
                left_pad <= 4 && right_pad <= 4,
                "{w}x{h} grid card {idx}: excessive side margin ({left_pad}, {right_pad})"
            );
        }
    }
}

#[test]
fn browse_media_detail_modal_renders_cover_metadata_and_avoids_reencode_ping_pong() {
    let palette = ThemePalette::from_name("anilist");
    let grid_items = make_browse_test_items(
        25,
        1100,
        "True Grid Show",
        "CloverWorks",
        "Detailed grid synopsis.",
    );

    // MediaDetail popup modal renders cover target, studio, score, genres, and synopsis.
    {
        let mut terminal = Terminal::new(TestBackend::new(120, 36)).unwrap();
        let mut layout = LayoutRegions::default();
        let mut modal_ctx = ModalContext {
            status: None,
            score: None,
            score_format: ScoreFormat::Point10Decimal,
            score_pref: ScoreFormatPreference::Auto,
            api_score_format: None,
            theme_name: "anilist",
            rating_input: "",
            rating_input_error: None,
            notes_input: "",
            selected_title: None,
            sort_field: SortField::Updated,
            sort_direction: SortDirection::Desc,
            adaptive_cover_accent: true,
            media_type: MediaType::Anime,
            search_add: None,
            media_detail: Some(MediaDetailView {
                media: &grid_items[0],
                library_status: Some(LibraryStatus::Watching),
                spotlight_accent: palette.accent,
                cover_size: &|_, _| None,
                now_unix: 1_796_428_800,
                scroll: 0,
            }),
        };
        let mut modal_covers = Vec::new();
        terminal
            .draw(|f| {
                let area = f.area();
                fill_background(f, area, palette);
                modal_covers = render_modal(
                    f,
                    area,
                    &ActiveModal::MediaDetail { scroll: 0 },
                    palette,
                    &mut modal_ctx,
                    &mut layout,
                );
            })
            .unwrap();
        let buf = buffer_to_string(terminal.backend());
        assert!(buf.contains("Details"));
        assert!(buf.contains("True Grid Show 1"));
        assert!(buf.contains("Studio  CloverWorks"));
        assert!(buf.contains("85%"));
        assert!(buf.contains("Detailed grid synopsis."));
        assert!(buf.contains("✓ Watching"));
        assert_eq!(modal_covers.len(), 1);
        assert!(modal_covers[0].1.width >= 12 && modal_covers[0].1.height >= 10);
    }

    // Opening MediaDetail for a visible Grid item must NOT ping-pong pending_reencodes
    // between the background Grid card rect and the foreground modal cover rect.
    {
        let auth = crate::config::AuthSession {
            access_token: Some("tok".to_owned()),
            client_id: Some("cid".to_owned()),
            username: Some("nk2t".to_owned()),
        };
        let mut state = AppState::from_config(crate::config::AppConfig::default(), auth);
        let cmds = state.open_seasonals();
        let req_seq = cmds
            .iter()
            .find_map(|c| match c {
                crate::AppCommand::FetchBrowse { request_seq, .. } => Some(*request_seq),
                _ => None,
            })
            .unwrap_or(1);
        state.apply_event(crate::AppEvent::BrowseLoaded {
            epoch: 0,
            request_seq: req_seq,
            media_type: MediaType::Anime,
            season: state.seasonals.season,
            year: state.seasonals.year,
            bundle: crate::domain::BrowseBundle {
                trending: grid_items.clone(),
                this_season: vec![],
                next_season: vec![],
                popular: vec![],
                top_rated: vec![],
            },
            rate_limit: RateLimitInfo::default(),
        });
        state.handle_key(crossterm::event::KeyEvent::from(
            crossterm::event::KeyCode::Char('t'),
        ));
        state.handle_key(crossterm::event::KeyEvent::from(
            crossterm::event::KeyCode::Enter,
        ));
        assert_eq!(state.modal, ActiveModal::MediaDetail { scroll: 0 });

        let mut terminal = Terminal::new(TestBackend::new(120, 36)).unwrap();
        // First draw discovers the modal cover area into state.last_cover_area.
        terminal.draw(|f| render(f, &mut state)).unwrap();
        let modal_cover_area = state.last_cover_area;
        assert!(modal_cover_area.width >= 12 && modal_cover_area.height >= 10);

        // Encode the selected item's protocol at modal_cover_area and insert into cache.
        let picker = Picker::halfblocks();
        let img = image::DynamicImage::ImageRgba8(image::ImageBuffer::from_pixel(
            200,
            300,
            image::Rgba([40, 120, 220, 255]),
        ));
        let mut proto = picker.new_resize_protocol(img);
        if let Some(target) = proto.needs_resize(&COVER_RESIZE, modal_cover_area.into()) {
            proto.resize_encode(&COVER_RESIZE, target);
        }
        state.cover_cache.insert(grid_items[0].id, proto);
        state.pending_reencodes.clear();

        // Subsequent draws must NOT queue any re-encode for the selected item!
        terminal.draw(|f| render(f, &mut state)).unwrap();
        assert!(
            state.pending_reencodes.is_empty(),
            "expected zero pending_reencodes when modal cover is ready, got {:?}",
            state.pending_reencodes
        );
    }
}

#[test]
fn browse_layouts_adapt_across_font_aspect_ratios_and_viewports() {
    let palette = ThemePalette::from_name("anilist");
    let grid_items = make_browse_test_items(
        25,
        1100,
        "True Grid Show",
        "CloverWorks",
        "Detailed grid synopsis.",
    );
    let grid_visible: Vec<usize> = (0..grid_items.len()).collect();
    let lookup_none = |_: MediaId| None;

    // Verify Carousel, True Grid, and MediaDetail geometry stay consistent across
    // different terminal font aspect ratios (compact 10x18, standard 8x16, tall 9x20, extra-tall 8x20)
    // and terminal sizes (large-font 80x24 / 100x30 up to small-font 160x50 / 200x55).
    for (font_label, font_w, font_h) in [
        ("10x18", 10u32, 18u32),
        ("8x16", 8, 16),
        ("9x20", 9, 20),
        ("8x20", 8, 20),
    ] {
        // Simulate exact 2:3 poster cell fit for this terminal font aspect ratio.
        let sim_cover_size = move |_: MediaId, max_box: Rect| -> Option<(u16, u16)> {
            let max_px_w = u32::from(max_box.width) * font_w;
            let max_px_h = u32::from(max_box.height) * font_h;
            // Normalized 2:3 poster with 2% vertical pad -> aspect ~0.641
            let (fit_px_w, fit_px_h) = if max_px_w * 312 <= max_px_h * 200 {
                (max_px_w, (max_px_w * 312) / 200)
            } else {
                ((max_px_h * 200) / 312, max_px_h)
            };
            let cols = (fit_px_w / font_w).clamp(1, u32::from(max_box.width)) as u16;
            let rows = (fit_px_h / font_h).clamp(1, u32::from(max_box.height)) as u16;
            Some((cols, rows))
        };

        for (w, h) in [(80u16, 24u16), (100, 30), (120, 36), (140, 45), (160, 50)] {
            for view_mode in [BrowseViewMode::Carousel, BrowseViewMode::Grid] {
                let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
                let mut offset = 0usize;
                let mut layout = LayoutRegions::default();
                let view = SeasonalsView {
                    palette,
                    spotlight_accent: palette.accent,
                    layout_cfg: LayoutConfig::default(),
                    browse_columns: DEFAULT_BROWSE_COLS,
                    username: Some("nk2t"),
                    media_type: MediaType::Anime,
                    section: BrowseSection::Trending,
                    focus: FocusPane::Table,
                    section_counts: [Some(25), Some(25), Some(25), Some(25), Some(25)],
                    hide_in_library: false,
                    sort: BrowseSort::Default,
                    view_mode,
                    season: AnimeSeason::Fall,
                    year: 2026,
                    loading: false,
                    error: None,
                    sync_tick: 0,
                    rate_limit: RateLimitInfo::default(),
                    filter_query: "",
                    filter_active: false,
                    description_scroll: 0,
                    selected: 0,
                    items: &grid_items,
                    visible_indices: &grid_visible,
                    highlights: &[],
                    selected_media: Some(&grid_items[0]),
                    selected_library_status: None,
                    library_lookup: &lookup_none,
                    cover_size: &sim_cover_size,
                    toast: None,
                    now_unix: 1_796_428_800,
                };
                let mut res = browse::BrowseRenderResult {
                    cover_targets: Vec::new(),
                    grid_cols: 0,
                    grid_visible_rows: 0,
                };
                terminal
                    .draw(|f| {
                        let area = f.area();
                        fill_background(f, area, palette);
                        res = render_seasonals_base(f, area, &view, &mut offset, &mut layout);
                    })
                    .unwrap();

                let cards: Vec<Rect> = layout
                    .grid_cards
                    .iter()
                    .flatten()
                    .map(|&(r, _)| r)
                    .collect();
                assert_eq!(
                    res.cover_targets.len(),
                    cards.len(),
                    "font={font_label} {w}x{h} {view_mode:?}: every visible card must emit a cover"
                );
                for (idx, (&(_, cover), &card)) in
                    res.cover_targets.iter().zip(cards.iter()).enumerate()
                {
                    let card_inner = Rect::new(
                        card.x + 1,
                        card.y + 1,
                        card.width.saturating_sub(2),
                        card.height.saturating_sub(2),
                    );
                    let text_y = card_inner.bottom().saturating_sub(2);
                    assert_eq!(
                        cover.bottom(),
                        text_y,
                        "font={font_label} {w}x{h} {view_mode:?} card {idx}: cover must sit flush above title"
                    );
                    let left_pad = cover.x.saturating_sub(card_inner.x);
                    let right_pad = card_inner.right().saturating_sub(cover.right());
                    assert!(
                        left_pad.abs_diff(right_pad) <= 1,
                        "font={font_label} {w}x{h} {view_mode:?} card {idx}: cover not centered ({left_pad}, {right_pad})"
                    );
                }
            }

            // MediaDetail modal adapts cleanly to every font aspect ratio & viewport size.
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            let mut layout = LayoutRegions::default();
            let mut modal_ctx = ModalContext {
                status: None,
                score: None,
                score_format: ScoreFormat::Point10Decimal,
                score_pref: ScoreFormatPreference::Auto,
                api_score_format: None,
                theme_name: "anilist",
                rating_input: "",
                rating_input_error: None,
                notes_input: "",
                selected_title: None,
                sort_field: SortField::Updated,
                sort_direction: SortDirection::Desc,
                adaptive_cover_accent: true,
                media_type: MediaType::Anime,
                search_add: None,
                media_detail: Some(MediaDetailView {
                    media: &grid_items[0],
                    library_status: None,
                    spotlight_accent: palette.accent,
                    cover_size: &sim_cover_size,
                    now_unix: 1_796_428_800,
                    scroll: 0,
                }),
            };
            let mut modal_covers = Vec::new();
            terminal
                .draw(|f| {
                    let area = f.area();
                    fill_background(f, area, palette);
                    modal_covers = render_modal(
                        f,
                        area,
                        &ActiveModal::MediaDetail { scroll: 0 },
                        palette,
                        &mut modal_ctx,
                        &mut layout,
                    );
                })
                .unwrap();
            assert_eq!(
                modal_covers.len(),
                1,
                "font={font_label} {w}x{h}: expected modal cover"
            );
            let (_, cov) = modal_covers[0];
            assert!(
                cov.x >= layout.modal_popup.x
                    && cov.right() <= layout.modal_popup.right()
                    && cov.y >= layout.modal_popup.y
                    && cov.bottom() <= layout.modal_popup.bottom(),
                "font={font_label} {w}x{h}: modal cover {cov:?} outside popup {:?}",
                layout.modal_popup
            );
        }
    }
}

#[test]
fn media_detail_modal_long_title_renders_full_width_header_badges_and_aligned_cover() {
    let palette = ThemePalette::from_name("anilist");
    let mut media = crate::test_support::sample_catalog_media(
        777,
        "Magic Repo Man: Dumped by My Party, I'll Cash In With a Cute Support Fairy to Become the Strongest!",
        MediaType::Anime,
    );
    media.alt_title = Some("Kashita Maryoku wa [Revo Barai] de Kyousei Choushuu".to_owned());
    media.studio = Some("SynergySP".to_owned());
    media.average_score = Some(62);
    media.popularity = Some(31_000);
    media.episodes = Some(12);
    media.genres = vec![
        "Action".to_owned(),
        "Adventure".to_owned(),
        "Fantasy".to_owned(),
    ];

    let mut terminal = Terminal::new(TestBackend::new(110, 34)).unwrap();
    let mut layout = LayoutRegions::default();
    let mut modal_ctx = ModalContext {
        status: None,
        score: None,
        score_format: ScoreFormat::Point10Decimal,
        score_pref: ScoreFormatPreference::Auto,
        api_score_format: None,
        theme_name: "anilist",
        rating_input: "",
        rating_input_error: None,
        notes_input: "",
        selected_title: None,
        sort_field: SortField::Updated,
        sort_direction: SortDirection::Desc,
        adaptive_cover_accent: true,
        media_type: MediaType::Anime,
        search_add: None,
        media_detail: Some(MediaDetailView {
            media: &media,
            library_status: Some(LibraryStatus::Planning),
            spotlight_accent: palette.accent,
            cover_size: &|_, _| None,
            now_unix: 1_796_428_800,
            scroll: 0,
        }),
    };
    let mut modal_covers = Vec::new();
    terminal
        .draw(|f| {
            let area = f.area();
            fill_background(f, area, palette);
            modal_covers = render_modal(
                f,
                area,
                &ActiveModal::MediaDetail { scroll: 0 },
                palette,
                &mut modal_ctx,
                &mut layout,
            );
        })
        .unwrap();

    let rendered = buffer_to_string(terminal.backend());
    assert!(rendered.contains("▎ Magic Repo Man: Dumped by My Party"));
    assert!(rendered.contains("Strongest!"));
    assert!(rendered.contains("★ 62%"));
    assert!(rendered.contains("✓ Planning"));
    assert!(rendered.contains("Studio  SynergySP"));
    assert!(rendered.contains("Score   62% ━━━──"));
    assert!(rendered.contains("Action"));
    assert!(rendered.contains("Adventure"));
    assert!(rendered.contains("Fantasy"));

    // Cover sits below the full-width header (2 title rows + 1 alt row + 1 divider = 4 rows below inner top).
    assert_eq!(modal_covers.len(), 1);
    let (_, cov) = modal_covers[0];
    let inner_top = layout.modal_popup.y + 1;
    assert_eq!(
        cov.y,
        inner_top + 4,
        "cover should sit flush below the 3-row header + 1-row divider"
    );
}

#[test]
fn declarative_layout_and_custom_columns_render_and_adapt() {
    use crate::config::{AppConfig, AuthSession, DetailsPlacement, SidebarPlacement};
    use crate::{AppCommand, AppEvent};

    let mut cfg = AppConfig::default();
    cfg.layout.sidebar = SidebarPlacement::Left;
    cfg.layout.details_position = DetailsPlacement::Bottom;
    cfg.library.columns = vec![
        LibraryColumn::Title,
        LibraryColumn::Score,
        LibraryColumn::Progress,
        LibraryColumn::Notes,
    ];

    let mut item = make_item(
        1,
        "Frieren",
        None,
        LibraryStatus::Watching,
        12,
        Some(28),
        ScoreRaw::new(95),
    );
    item.notes = Some("Peak fantasy roadtrip".to_owned());

    let lib =
        LibraryCollection::from_array([vec![item], vec![], vec![], vec![], vec![], vec![]], None);
    let auth = AuthSession {
        access_token: Some("tok".to_owned()),
        client_id: None,
        username: Some("nkaet".to_owned()),
    };
    let mut state = AppState::from_config(cfg, auth.clone());
    let epoch = state.session_epoch();
    state.apply_event(AppEvent::LibraryLoaded {
        epoch,
        media_type: MediaType::Anime,
        library: lib,
        rate_limit: RateLimitInfo::default(),
    });

    let mut terminal = Terminal::new(TestBackend::new(120, 36)).unwrap();
    terminal.draw(|f| super::render(f, &mut state)).unwrap();
    let rendered = buffer_to_string(terminal.backend());

    // Left sidebar sits to the left of table; bottom details sits below table.
    assert!(state.layout.sidebar_pane.x < state.layout.table_pane.x);
    assert!(state.layout.details_pane.y >= state.layout.table_pane.bottom());

    // Custom column order puts Rate before Progress and includes Notes content.
    let rate_pos = rendered.find("Rate").expect("Rate column header");
    let prog_pos = rendered.find("Progress").expect("Progress column header");
    let notes_pos = rendered.find("Notes").expect("Notes column header");
    assert!(rate_pos < prog_pos);
    assert!(prog_pos < notes_pos);
    assert!(rendered.contains("Peak fantasy roadtrip"));

    // Narrow width drops Notes column header while keeping Title/Rate/Progress.
    let mut narrow_terminal = Terminal::new(TestBackend::new(68, 28)).unwrap();
    narrow_terminal
        .draw(|f| super::render(f, &mut state))
        .unwrap();
    let narrow_buf = buffer_to_string(narrow_terminal.backend());
    assert!(narrow_buf.contains("Frieren"));
    assert!(narrow_buf.contains("Rate"));
    assert!(!narrow_buf.contains("Notes"));

    // Hidden sidebar + hidden details collapses sidebar to top tabs and omits details pane.
    let mut hidden_cfg = AppConfig::default();
    hidden_cfg.layout.sidebar = SidebarPlacement::Hidden;
    hidden_cfg.layout.details_position = DetailsPlacement::Hidden;
    let mut hidden_state = AppState::from_config(hidden_cfg, auth);
    terminal
        .draw(|f| super::render(f, &mut hidden_state))
        .unwrap();
    assert_eq!(hidden_state.layout.sidebar_pane, Rect::default());
    assert_eq!(hidden_state.layout.details_pane, Rect::default());
    assert!(hidden_state.layout.compact_tabs[0].is_some());

    // Help modal records clickable reload row.
    hidden_state.modal = ActiveModal::Help;
    terminal
        .draw(|f| super::render(f, &mut hidden_state))
        .unwrap();
    let reload_row = hidden_state.layout.help_reload_row;
    let reload_click = hidden_state.handle_mouse(crossterm::event::MouseEvent {
        kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
        column: reload_row.x + 1,
        row: reload_row.y,
        modifiers: crossterm::event::KeyModifiers::NONE,
    });
    assert_eq!(reload_click.commands, vec![AppCommand::ReloadConfig]);
}

#[test]
fn browse_list_table_renders_custom_popularity_and_year_columns() {
    let palette = ThemePalette::from_name("anilist");
    let mut media =
        crate::test_support::sample_catalog_media(55, "Dungeon Meshi", MediaType::Anime);
    media.popularity = Some(142_300);
    media.season_year = Some(2024);
    media.average_score = Some(86);

    let items = [media];
    let visible = [0usize];
    let cols = [
        BrowseColumn::Title,
        BrowseColumn::Popularity,
        BrowseColumn::Year,
        BrowseColumn::AvgScore,
    ];
    let view = SeasonalsView {
        palette,
        spotlight_accent: palette.accent,
        layout_cfg: LayoutConfig::default(),
        browse_columns: &cols,
        username: Some("nkaet"),
        media_type: MediaType::Anime,
        section: BrowseSection::Trending,
        focus: FocusPane::Table,
        section_counts: [Some(1), None, None, None, None],
        hide_in_library: false,
        sort: BrowseSort::Default,
        view_mode: BrowseViewMode::List,
        season: AnimeSeason::Winter,
        year: 2024,
        loading: false,
        error: None,
        sync_tick: 0,
        rate_limit: RateLimitInfo::default(),
        filter_query: "",
        filter_active: false,
        description_scroll: 0,
        selected: 0,
        items: &items,
        visible_indices: &visible,
        highlights: &[],
        selected_media: items.first(),
        selected_library_status: None,
        library_lookup: &|_| None,
        cover_size: &|_, _| None,
        toast: None,
        now_unix: 1_796_428_800,
    };

    let mut terminal = Terminal::new(TestBackend::new(110, 32)).unwrap();
    let mut offset = 0usize;
    let mut layout = LayoutRegions::default();
    terminal
        .draw(|f| {
            let area = f.area();
            fill_background(f, area, palette);
            render_seasonals_base(f, area, &view, &mut offset, &mut layout);
        })
        .unwrap();

    let rendered = buffer_to_string(terminal.backend());
    assert!(rendered.contains("Pop"));
    assert!(rendered.contains("Year"));
    assert!(rendered.contains("142k"));
    assert!(rendered.contains("2024"));
}
