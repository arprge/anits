//! Immediate-mode terminal UI rendering for `anits`.

use std::borrow::Cow;

use crate::current_unix_secs;

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Cell, Clear, Padding, Paragraph, Wrap};
use ratatui_image::Image;

use crate::api::RateLimitInfo;
use crate::app::{
    ActiveModal, AppPage, AppState, AuthField, FilterScope, FocusPane, LayoutRegions, Screen,
    ToastLevel,
};
use crate::cache::CoverProtocol;
use crate::config::{
    ANILIST_OAUTH_PIN, BorderStyleConfig, BrowseColumn, DEFAULT_CLIENT_ID, LayoutConfig,
    LibraryColumn, ThemePalette,
};
use crate::domain::{
    AnimeItem, AnimeSeason, BrowsePageInfo, BrowseSection, BrowseSort, BrowseViewMode,
    CatalogMedia, LibraryCollection, LibraryOverview, LibraryStatus, MediaId, MediaType,
    ScoreFormat, SortDirection, SortField,
};

mod browse;
mod library;
mod modals;

#[cfg(test)]
mod tests;

use browse::render_seasonals_base;
use library::render_library_base;
use modals::{ModalContext, render_modal};

const SPINNER_FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const HORIZ_RULE: &str = "────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────";

const AUTH_FOOTER_HINT: &str =
    "Tab/↑↓ Field   Ctrl+O Open OAuth   Ctrl+E Custom ID   Enter Confirm   Ctrl+C Quit";

struct AuthView<'a> {
    palette: ThemePalette,
    username: Option<&'a str>,
    client_id: &'a str,
    show_custom_client_id: bool,
    token: &'a str,
    focused: &'a AuthField,
    submitting: bool,
    error: Option<&'a str>,
    oauth_url: Option<&'a str>,
}

#[derive(Clone, Copy)]
pub enum VisibleItems<'a> {
    Slice(&'a [&'a AnimeItem]),
    Indexed {
        library: &'a LibraryCollection,
        rows: &'a [(LibraryStatus, usize)],
        highlights: &'a [Vec<u32>],
    },
}

impl<'a> VisibleItems<'a> {
    #[must_use]
    fn len(&self) -> usize {
        match self {
            Self::Slice(items) => items.len(),
            Self::Indexed { rows, .. } => rows.len(),
        }
    }

    #[must_use]
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[must_use]
    fn get(&self, idx: usize) -> Option<(&'a AnimeItem, &'a [u32])> {
        match self {
            Self::Slice(items) => items.get(idx).map(|&item| (item, &[][..])),
            Self::Indexed {
                library,
                rows,
                highlights,
            } => rows.get(idx).and_then(|&loc| {
                library.get_by_loc(loc).map(|item| {
                    let hl = highlights.get(idx).map_or(&[][..], Vec::as_slice);
                    (item, hl)
                })
            }),
        }
    }
}

struct SeasonalsView<'a> {
    palette: ThemePalette,
    canvas_bg: Color,
    spotlight_accent: Color,
    layout_cfg: LayoutConfig,
    browse_columns: &'a [BrowseColumn],
    username: Option<&'a str>,
    media_type: MediaType,
    section: BrowseSection,
    focus: FocusPane,
    section_counts: [Option<usize>; 5],
    hide_in_library: bool,
    sort: BrowseSort,
    view_mode: BrowseViewMode,
    season: AnimeSeason,
    year: i32,
    page: u32,
    page_info: BrowsePageInfo,
    page_loading: Option<u32>,
    loading: bool,
    error: Option<&'a str>,
    sync_tick: usize,
    rate_limit: RateLimitInfo,
    filter_query: &'a str,
    filter_active: bool,
    description_scroll: u16,
    selected: usize,
    items: &'a [CatalogMedia],
    visible_indices: &'a [usize],
    highlights: &'a [Vec<u32>],
    selected_media: Option<&'a CatalogMedia>,
    selected_library_status: Option<LibraryStatus>,
    library_lookup: &'a dyn Fn(MediaId) -> Option<LibraryStatus>,
    cover_size: &'a dyn Fn(MediaId, Rect) -> Option<(u16, u16)>,
    toast: Option<(&'a str, &'a ToastLevel)>,
    now_unix: u64,
}

struct MediaDetailView<'a> {
    media: &'a CatalogMedia,
    library_status: Option<LibraryStatus>,
    spotlight_accent: Color,
    cover_size: &'a dyn Fn(MediaId, Rect) -> Option<(u16, u16)>,
    now_unix: u64,
    scroll: u16,
}

struct SearchAddView<'a> {
    media_type: MediaType,
    query: &'a str,
    cursor: usize,
    results: &'a [CatalogMedia],
    selected: usize,
    offset: &'a mut usize,
    loading: bool,
    error: Option<&'a str>,
    sync_tick: usize,
    needs_search: bool,
    library_lookup: &'a dyn Fn(MediaType, MediaId) -> Option<LibraryStatus>,
}

enum TopBarMode<'a> {
    Library {
        media_type: MediaType,
        filter_scope: &'a FilterScope,
    },
    Seasonals {
        media_type: MediaType,
    },
}

struct TopBarView<'a> {
    palette: ThemePalette,
    canvas_bg: Color,
    username: Option<&'a str>,
    filter_query: &'a str,
    filter_active: bool,
    syncing: bool,
    sync_tick: usize,
    rate_limit: RateLimitInfo,
    mode: TopBarMode<'a>,
}

struct LibraryView<'a> {
    palette: ThemePalette,
    canvas_bg: Color,
    spotlight_accent: Color,
    layout_cfg: LayoutConfig,
    columns: &'a [LibraryColumn],
    media_type: MediaType,
    username: Option<&'a str>,
    counts: [usize; 6],
    overview: LibraryOverview,
    active_status: LibraryStatus,
    focus: &'a FocusPane,
    sidebar_index: usize,
    table_selected: usize,
    filter_query: &'a str,
    filter_active: bool,
    filter_scope: &'a FilterScope,
    sort_field: SortField,
    sort_direction: SortDirection,
    description_scroll: u16,
    syncing: bool,
    sync_tick: usize,
    rate_limit: RateLimitInfo,
    score_format: ScoreFormat,
    toast: Option<(&'a str, &'a ToastLevel)>,
    now_unix: u64,
    visible_items: VisibleItems<'a>,
    selected_item: Option<&'a AnimeItem>,
}

pub fn render(frame: &mut Frame<'_>, state: &mut AppState) {
    let root = frame.area();
    let canvas_bg = if state.desired_terminal_tint_rgb().is_some() {
        Color::Reset
    } else {
        state.palette.background
    };
    fill_background(frame, root, canvas_bg, state.palette.text);
    state.pending_reencodes.clear();
    state.visible_cover_ids.clear();
    let mut layout = LayoutRegions::default();

    if root.width == 0 || root.height == 0 {
        state.layout = layout;
        return;
    }

    match &state.screen {
        Screen::Auth(auth) => {
            let oauth_preview = auth.oauth_url_preview();
            let view = AuthView {
                palette: state.palette,
                username: state.username.as_deref(),
                client_id: &auth.client_id,
                show_custom_client_id: auth.show_custom_client_id,
                token: &auth.token,
                focused: &auth.focused,
                submitting: auth.submitting,
                error: auth.error.as_deref(),
                oauth_url: oauth_preview.as_deref(),
            };
            render_auth_view(frame, root, &view, &mut layout);
        },
        Screen::Library => {
            let palette = state.palette;
            let score_format = state.effective_score_format();
            let now_unix = current_unix_secs();
            let adaptive_accent = state.config().adaptive_cover_accent;

            let (mut cover_targets, selected_status, selected_score) = match state.page {
                AppPage::Library => {
                    let (counts, overview) = state.overview(now_unix);
                    let spotlight_accent = if adaptive_accent
                        && let Some(item) = state.selected_item()
                        && let Some(rgb) = state.cover_cache.get_accent(item.id)
                    {
                        crate::color::adaptive_accent(rgb, palette)
                    } else {
                        palette.accent
                    };
                    let mut table_offset = state.table_offset;
                    let res = {
                        let selected_item = state.selected_item();
                        let selected_status = selected_item.map(|item| item.entry.status);
                        let selected_score = selected_item.and_then(|item| item.entry.score);
                        let toast = state.active_toast().map(|t| (t.message.as_str(), &t.level));

                        let cfg = state.config();
                        let view = LibraryView {
                            palette,
                            canvas_bg,
                            spotlight_accent,
                            layout_cfg: cfg.layout,
                            columns: &cfg.library.columns,
                            media_type: state.media_type,
                            username: state.username.as_deref(),
                            counts,
                            overview,
                            active_status: state.active_status,
                            focus: &state.focus,
                            sidebar_index: state.sidebar_index,
                            table_selected: state.table_selected,
                            filter_query: &state.filter_query,
                            filter_active: state.filter_active,
                            filter_scope: &state.filter_scope,
                            sort_field: state.sort_field,
                            sort_direction: state.sort_direction,
                            description_scroll: state.description_scroll,
                            syncing: state.syncing,
                            sync_tick: state.sync_tick,
                            rate_limit: state.rate_limit,
                            score_format,
                            toast,
                            now_unix,
                            visible_items: VisibleItems::Indexed {
                                library: &state.library,
                                rows: state.visible_rows(),
                                highlights: &state.visible_title_highlights,
                            },
                            selected_item,
                        };
                        let targets: Vec<(MediaId, Rect)> =
                            render_library_base(frame, root, &view, &mut table_offset, &mut layout)
                                .into_iter()
                                .collect();
                        (targets, selected_status, selected_score)
                    };
                    state.table_offset = table_offset;
                    res
                },
                AppPage::Seasonals => {
                    let browse_media_type = state.seasonals.media_type;
                    let spotlight_accent = if adaptive_accent
                        && let Some(item) = state.selected_seasonal_item()
                        && let Some(rgb) = state.cover_cache.get_accent(item.id)
                    {
                        crate::color::adaptive_accent(rgb, palette)
                    } else {
                        palette.accent
                    };
                    let mut season_offset = state.seasonals.offset;
                    let selected_media = state.selected_seasonal_item();
                    let selected_status = selected_media
                        .and_then(|m| state.library_status_for(browse_media_type, m.id));
                    let toast = state.active_toast().map(|t| (t.message.as_str(), &t.level));
                    let items = state.seasonals.current_items();
                    let mut section_counts = [None; 5];
                    for (idx, &sec) in BrowseSection::sections_for(browse_media_type)
                        .iter()
                        .enumerate()
                    {
                        section_counts[idx] = state.seasonals.section_count(sec);
                    }
                    let cfg = state.config();
                    let view = SeasonalsView {
                        palette,
                        canvas_bg,
                        spotlight_accent,
                        layout_cfg: cfg.layout,
                        browse_columns: &cfg.browse.columns,
                        username: state.username.as_deref(),
                        media_type: browse_media_type,
                        section: state.seasonals.section,
                        focus: state.seasonals.focus,
                        section_counts,
                        hide_in_library: state.seasonals.hide_in_library,
                        sort: state.seasonals.sort,
                        view_mode: state.seasonals.view_mode,
                        season: state.seasonals.season,
                        year: state.seasonals.year,
                        page: state.seasonals.page,
                        page_info: state.seasonals.page_info,
                        page_loading: state.seasonals.page_loading,
                        loading: state.seasonals.loading,
                        error: state.seasonals.error.as_deref(),
                        sync_tick: state.sync_tick,
                        rate_limit: state.rate_limit,
                        filter_query: &state.seasonals.filter_query,
                        filter_active: state.seasonals.filter_active,
                        description_scroll: state.seasonals.description_scroll,
                        selected: state.seasonals.selected,
                        items,
                        visible_indices: &state.seasonals.visible_indices,
                        highlights: &state.seasonals.visible_title_highlights,
                        selected_media,
                        selected_library_status: selected_status,
                        library_lookup: &|media_id| {
                            state.library_status_for(browse_media_type, media_id)
                        },
                        cover_size: &|media_id, max_area| {
                            state.cover_cache.fitted_size(media_id, max_area)
                        },
                        toast,
                        now_unix,
                    };
                    let browse_res =
                        render_seasonals_base(frame, root, &view, &mut season_offset, &mut layout);
                    state.seasonals.offset = season_offset;
                    state.seasonals.grid_cols = browse_res.grid_cols;
                    state.seasonals.grid_visible_rows = browse_res.grid_visible_rows;
                    (browse_res.cover_targets, selected_status, None)
                },
            };

            let detail_id = matches!(state.modal, ActiveModal::MediaDetail { .. })
                .then(|| state.selected_detail_media().map(|m| m.id))
                .flatten();
            let bg_targets: Vec<(MediaId, Rect)> = std::mem::take(&mut cover_targets)
                .into_iter()
                .filter(|&(media_id, _)| {
                    detail_id != Some(media_id)
                        && (state.modal != ActiveModal::SearchAdd
                            || !state.search_add.results.iter().any(|m| m.id == media_id))
                })
                .collect();
            let mut visible_cover_ids: Vec<MediaId> =
                bg_targets.iter().map(|&(id, _)| id).collect();
            draw_cover_targets(frame, state, palette, bg_targets);

            let selected_title = (state.modal == ActiveModal::NotesEditor)
                .then(|| state.selected_item().map(|item| item.title.as_str()))
                .flatten();
            let mut search_offset = state.search_add.offset;
            let search_lookup = |mt, id| state.library_status_for(mt, id);
            let search_add_view = (state.modal == ActiveModal::SearchAdd).then(|| SearchAddView {
                media_type: state.search_add.media_type,
                query: &state.search_add.query,
                cursor: state.search_add.cursor,
                results: &state.search_add.results,
                selected: state.search_add.selected,
                offset: &mut search_offset,
                loading: state.search_add.loading,
                error: state.search_add.error.as_deref(),
                sync_tick: state.sync_tick,
                needs_search: state.search_add.needs_search(),
                library_lookup: &search_lookup,
            });
            let modal_media_type = match state.page {
                AppPage::Library => state.media_type,
                AppPage::Seasonals => state.seasonals.media_type,
            };
            let detail_cover_size =
                |media_id, max_area| state.cover_cache.fitted_size(media_id, max_area);
            let media_detail_view = match state.modal {
                ActiveModal::MediaDetail { scroll } => state.selected_detail_media().map(|media| {
                    let detail_accent = if state.config().adaptive_cover_accent
                        && let Some(rgb) = state.cover_cache.get_accent(media.id)
                    {
                        crate::color::adaptive_accent(rgb, palette)
                    } else {
                        palette.accent
                    };
                    MediaDetailView {
                        media,
                        library_status: state.library_status_for(media.media_type, media.id),
                        spotlight_accent: detail_accent,
                        cover_size: &detail_cover_size,
                        now_unix,
                        scroll,
                    }
                }),
                _ => None,
            };
            let mut modal_ctx = ModalContext {
                status: selected_status,
                score: selected_score,
                score_format,
                score_pref: state.score_format_pref,
                api_score_format: state.api_score_format,
                theme_name: state.theme_name(),
                rating_input: &state.rating_input,
                rating_input_error: state.rating_input_error.as_deref(),
                notes_input: &state.notes_input,
                selected_title,
                sort_field: state.sort_field,
                sort_direction: state.sort_direction,
                adaptive_cover_accent: adaptive_accent,
                terminal_tint: state.config().terminal_tint,
                notifications: state.config().notifications,
                media_type: modal_media_type,
                search_add: search_add_view,
                media_detail: media_detail_view,
            };
            let modal_covers = render_modal(
                frame,
                root,
                &state.modal,
                palette,
                &mut modal_ctx,
                &mut layout,
            );
            state.search_add.offset = search_offset;
            visible_cover_ids.extend(modal_covers.iter().map(|&(id, _)| id));
            state.visible_cover_ids = visible_cover_ids;

            draw_cover_targets(frame, state, palette, modal_covers);
        },
    }

    state.layout = layout;
}

fn draw_cover_targets(
    frame: &mut Frame<'_>,
    state: &mut AppState,
    palette: ThemePalette,
    targets: Vec<(MediaId, Rect)>,
) {
    for (media_id, cover_area) in targets {
        if cover_area.width == 0 || cover_area.height == 0 {
            continue;
        }
        let is_loading = state.cover_cache.is_loading(media_id);
        let is_failed = state.cover_cache.is_failed(media_id);
        let proto = state.cover_cache.get_mut(media_id);
        render_cover_slot(
            frame,
            CoverSlot {
                cover_area,
                media_id,
                palette,
                proto,
                is_loading,
                is_failed,
                last_cover_area: &mut state.last_cover_area,
                pending_reencodes: &mut state.pending_reencodes,
            },
        );
    }
}

fn fill_background(frame: &mut Frame<'_>, area: Rect, canvas_bg: Color, fg: Color) {
    let block = Block::default().style(Style::default().bg(canvas_bg).fg(fg));
    frame.render_widget(block, area);
}

fn contrast_fg_on(bg: Color, palette: ThemePalette) -> Color {
    if palette.background != Color::Reset {
        return palette.background;
    }
    if palette.surface != Color::Reset {
        return palette.surface;
    }
    match bg {
        Color::Rgb(r, g, b) => {
            let luma = u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114;
            if luma > 128_000 {
                Color::Black
            } else {
                Color::White
            }
        },
        Color::Cyan | Color::Yellow | Color::Green | Color::White | Color::Gray => Color::Black,
        _ => Color::White,
    }
}

fn unfocused_highlight_style(palette: ThemePalette) -> Style {
    // Transparent themes have no panel color to highlight with. Use the
    // accent as an opaque selection background so the row stays readable
    // over whatever the terminal is showing through.
    if palette.background == Color::Reset || palette.surface == Color::Reset {
        return Style::default()
            .bg(palette.accent)
            .fg(contrast_fg_on(palette.accent, palette))
            .add_modifier(Modifier::BOLD);
    }
    let base = Style::default()
        .fg(palette.accent)
        .add_modifier(Modifier::BOLD);
    if palette.surface == palette.background {
        base
    } else {
        base.bg(palette.surface)
    }
}

fn centered_rect(area: Rect, max_width: u16, max_height: u16) -> Rect {
    let width = max_width.min(area.width);
    let height = max_height.min(area.height);
    let x = area.x + area.width.saturating_sub(width) / 2;
    let y = area.y + area.height.saturating_sub(height) / 2;
    Rect::new(x, y, width, height)
}

pub(super) fn render_modal_frame(
    frame: &mut Frame<'_>,
    root: Rect,
    max_width: u16,
    max_height: u16,
    title: &str,
    palette: ThemePalette,
    layout: &mut LayoutRegions,
) -> Option<Rect> {
    let popup = centered_rect(root, max_width, max_height);
    layout.modal_popup = popup;
    frame.render_widget(Clear, popup);

    let modal_bg = if palette.background == Color::Reset {
        Color::Reset
    } else {
        palette.surface
    };
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .padding(Padding::horizontal(1))
        .title(Line::styled(
            title.to_owned(),
            Style::default()
                .fg(palette.accent)
                .add_modifier(Modifier::BOLD),
        ))
        .border_style(Style::default().fg(palette.accent))
        .style(Style::default().bg(modal_bg).fg(palette.text));

    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    (inner.width > 0 && inner.height > 0).then_some(inner)
}

fn push_tracked_spans<'a>(
    spans: &mut Vec<Span<'a>>,
    items: impl IntoIterator<Item = Span<'a>>,
) -> (u16, u16) {
    let start = spans_display_width(spans);
    spans.extend(items);
    let width = spans_display_width(spans).saturating_sub(start);
    (start, width)
}

fn render_auth_view(
    frame: &mut Frame<'_>,
    root: Rect,
    view: &AuthView<'_>,
    layout: &mut LayoutRegions,
) {
    let palette = view.palette;
    let [main_area, footer_area] = if root.height >= 4 {
        Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(root)
    } else {
        [root, Rect::default()]
    };

    let modal_width = if main_area.width > 80 {
        76
    } else if main_area.width > 8 {
        main_area.width.saturating_sub(2)
    } else {
        main_area.width
    };
    let show_client_id = view.show_custom_client_id;
    let base_height: u16 = if show_client_id { 18 } else { 15 };
    let modal_height: u16 = if view.error.is_some() {
        base_height + 2
    } else {
        base_height
    };
    let modal_area = centered_rect(main_area, modal_width, modal_height);

    let outer_block = Block::bordered()
        .border_type(BorderType::Rounded)
        .padding(Padding::horizontal(1))
        .title(Line::from(vec![
            Span::styled(
                " ◈ ",
                Style::default()
                    .fg(palette.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "AniList Library — Connect Account ",
                Style::default()
                    .fg(palette.text)
                    .add_modifier(Modifier::BOLD),
            ),
        ]))
        .border_style(Style::default().fg(palette.accent))
        .style(Style::default().bg(palette.surface).fg(palette.text));

    let inner = outer_block.inner(modal_area);
    frame.render_widget(outer_block, modal_area);

    if inner.width > 0 && inner.height > 0 {
        let err_height = if view.error.is_some() { 2 } else { 0 };
        let (note_area, client_id_area, url_area, token_area, submit_area, err_area) =
            if show_client_id {
                let [note, cid, url, tok, submit, err] = if inner.height >= 15 {
                    Layout::vertical([
                        Constraint::Length(2),
                        Constraint::Length(3),
                        Constraint::Length(4),
                        Constraint::Length(3),
                        Constraint::Length(3),
                        Constraint::Length(err_height),
                    ])
                    .areas(inner)
                } else {
                    Layout::vertical([
                        Constraint::Length(1),
                        Constraint::Min(1),
                        Constraint::Min(1),
                        Constraint::Min(1),
                        Constraint::Length(1),
                        Constraint::Length(u16::from(view.error.is_some())),
                    ])
                    .areas(inner)
                };
                (note, Some(cid), url, tok, submit, err)
            } else {
                let [note, url, tok, submit, err] = if inner.height >= 12 {
                    Layout::vertical([
                        Constraint::Length(2),
                        Constraint::Length(4),
                        Constraint::Length(3),
                        Constraint::Length(3),
                        Constraint::Length(err_height),
                    ])
                    .areas(inner)
                } else {
                    Layout::vertical([
                        Constraint::Length(1),
                        Constraint::Min(1),
                        Constraint::Min(1),
                        Constraint::Length(1),
                        Constraint::Length(u16::from(view.error.is_some())),
                    ])
                    .areas(inner)
                };
                (note, None, url, tok, submit, err)
            };

        layout.auth_client_id = client_id_area.unwrap_or_default();
        layout.auth_open_url = url_area;
        layout.auth_token = token_area;
        layout.auth_submit = submit_area;

        let note_line = match view.username {
            Some(user) => Line::from(vec![
                Span::styled(
                    format!("@{user}"),
                    Style::default()
                        .fg(palette.secondary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    " — re-authorize or update OAuth2 credentials",
                    Style::default().fg(palette.muted),
                ),
            ]),
            None if show_client_id => Line::styled(
                format!("Custom OAuth2 Client ID. App Redirect URL: {ANILIST_OAUTH_PIN}"),
                Style::default().fg(palette.muted),
            ),
            None => Line::styled(
                "Authorize anits in your browser and paste the access token below",
                Style::default().fg(palette.muted),
            ),
        };
        frame.render_widget(
            Paragraph::new(note_line).wrap(Wrap { trim: true }),
            note_area,
        );

        if let Some(step1_area) = client_id_area {
            let client_id_focused = matches!(view.focused, AuthField::ClientId);
            let client_id_line = if view.client_id.is_empty() {
                let mut spans = Vec::with_capacity(2);
                if client_id_focused {
                    spans.push(Span::styled("▏", Style::default().fg(palette.accent)));
                }
                spans.push(Span::styled(
                    format!("Built-in default: {DEFAULT_CLIENT_ID} (or set ANILIST_CLIENT_ID)"),
                    Style::default().fg(palette.muted),
                ));
                Line::from(spans)
            } else {
                let mut spans = Vec::with_capacity(2);
                spans.push(Span::styled(
                    view.client_id,
                    Style::default().fg(palette.text),
                ));
                if client_id_focused {
                    spans.push(Span::styled("▏", Style::default().fg(palette.accent)));
                }
                Line::from(spans)
            };
            render_auth_field_box(
                frame,
                step1_area,
                " 01 Client ID ",
                Some(" Ctrl+U clear   Ctrl+E hide "),
                client_id_line,
                client_id_focused,
                palette,
            );
        }

        let url_focused = matches!(view.focused, AuthField::OpenUrl);
        let url_line = match view.oauth_url {
            Some(url) => Line::styled(
                url,
                Style::default()
                    .fg(palette.secondary)
                    .add_modifier(Modifier::UNDERLINED),
            ),
            None => Line::styled(
                "Enter Client ID to generate authorization link",
                Style::default().fg(palette.muted),
            ),
        };
        let url_title = if show_client_id {
            " 02 Authorize App "
        } else {
            " 01 Authorize App "
        };
        render_auth_field_box(
            frame,
            url_area,
            url_title,
            Some(" Enter / Ctrl+O to open in browser "),
            url_line,
            url_focused,
            palette,
        );

        let token_focused = matches!(view.focused, AuthField::Token);
        // Reserve borders (2), horizontal padding (2), and cursor glyph (1).
        let token_max_width = usize::from(token_area.width.saturating_sub(5));
        let masked_token = mask_secret_for_width(view.token, token_max_width);
        let token_line = if masked_token.is_empty() {
            let mut spans = Vec::with_capacity(2);
            if token_focused {
                spans.push(Span::styled("▏", Style::default().fg(palette.accent)));
            }
            spans.push(Span::styled(
                "Paste token or full callback URL",
                Style::default().fg(palette.muted),
            ));
            Line::from(spans)
        } else {
            let mut spans = Vec::with_capacity(2);
            spans.push(Span::styled(
                masked_token,
                Style::default().fg(palette.text),
            ));
            if token_focused {
                spans.push(Span::styled("▏", Style::default().fg(palette.accent)));
            }
            Line::from(spans)
        };
        let token_title = if show_client_id {
            " 03 Access Token "
        } else {
            " 02 Access Token "
        };
        let token_hint = if view.token.is_empty() {
            None
        } else {
            Some(" Ctrl+U clear ")
        };
        render_auth_field_box(
            frame,
            token_area,
            token_title,
            token_hint,
            token_line,
            token_focused,
            palette,
        );

        let submit_focused = matches!(view.focused, AuthField::Submit);
        let btn_label = if view.submitting {
            "Verifying token..."
        } else {
            "Connect & Sync Library"
        };
        let btn_style = if submit_focused {
            Style::default()
                .bg(palette.accent)
                .fg(contrast_fg_on(palette.accent, palette))
                .add_modifier(Modifier::BOLD)
        } else if view.submitting {
            Style::default().bg(palette.surface).fg(palette.muted)
        } else {
            Style::default()
                .bg(palette.surface)
                .fg(palette.text)
                .add_modifier(Modifier::BOLD)
        };

        if submit_area.height >= 3 {
            let btn_block = Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(if submit_focused {
                    palette.accent
                } else {
                    palette.border
                }))
                .style(btn_style);
            frame.render_widget(
                Paragraph::new(Line::styled(btn_label, btn_style))
                    .alignment(Alignment::Center)
                    .block(btn_block),
                submit_area,
            );
        } else if submit_area.height > 0 {
            frame.render_widget(
                Paragraph::new(Line::styled(format!("[ {btn_label} ]"), btn_style))
                    .alignment(Alignment::Center),
                submit_area,
            );
        }

        if let Some(err) = view.error
            && err_area.height > 0
        {
            let err_para = Paragraph::new(Line::styled(
                err,
                Style::default()
                    .fg(palette.error)
                    .add_modifier(Modifier::BOLD),
            ))
            .wrap(Wrap { trim: true });
            frame.render_widget(err_para, err_area);
        }
    }

    if footer_area.height > 0 && footer_area.width > 0 {
        layout.footer_area = footer_area;
        let footer = Paragraph::new(Line::styled(
            AUTH_FOOTER_HINT,
            Style::default().fg(palette.muted),
        ))
        .alignment(Alignment::Center);
        frame.render_widget(footer, footer_area);
    }
}

fn render_auth_field_box(
    frame: &mut Frame<'_>,
    area: Rect,
    title: &str,
    bottom_hint: Option<&str>,
    content: Line<'_>,
    focused: bool,
    palette: ThemePalette,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }

    let title_style = if focused {
        Style::default()
            .fg(palette.accent)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(palette.muted)
    };

    if area.height >= 3 {
        let mut block = Block::bordered()
            .border_type(BorderType::Rounded)
            .padding(Padding::horizontal(1))
            .title(Line::styled(title, title_style))
            .border_style(Style::default().fg(if focused {
                palette.accent
            } else {
                palette.border
            }))
            .style(Style::default().bg(palette.surface).fg(palette.text));
        if let Some(hint) = bottom_hint {
            block = block.title_bottom(
                Line::styled(
                    hint,
                    Style::default().fg(if focused {
                        palette.accent
                    } else {
                        palette.muted
                    }),
                )
                .alignment(Alignment::Right),
            );
        }
        let para = Paragraph::new(content)
            .wrap(Wrap { trim: false })
            .block(block);
        frame.render_widget(para, area);
    } else {
        let para = Paragraph::new(content).wrap(Wrap { trim: false });
        frame.render_widget(para, area);
    }
}

fn mask_secret_for_width(input: &str, max_width: usize) -> String {
    let count = input.chars().count();
    if count == 0 || max_width == 0 {
        return String::new();
    }
    if count <= max_width {
        return "•".repeat(count);
    }
    let suffix = format!("... ({count} chars)");
    let suffix_len = suffix.chars().count();
    if max_width > suffix_len {
        let dots = max_width - suffix_len;
        format!("{}{suffix}", "•".repeat(dots))
    } else {
        "•".repeat(max_width)
    }
}

fn render_top_bar(
    frame: &mut Frame<'_>,
    area: Rect,
    view: &TopBarView<'_>,
    layout: &mut LayoutRegions,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }

    let palette = view.palette;
    let bar_style = Style::default().bg(view.canvas_bg).fg(palette.text);

    let inner = if area.height >= 2 {
        let block = Block::default()
            .borders(Borders::BOTTOM)
            .border_style(Style::default().fg(if view.filter_active {
                palette.accent
            } else {
                palette.border
            }))
            .padding(Padding::horizontal(1))
            .style(bar_style);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        inner
    } else {
        let block = Block::default()
            .padding(Padding::horizontal(1))
            .style(bar_style);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        inner
    };

    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let is_seasonals = matches!(view.mode, TopBarMode::Seasonals { .. });
    let show_segmented_pill = inner.width >= 60;

    let active_pill_style = Style::default()
        .bg(palette.accent)
        .fg(contrast_fg_on(palette.accent, palette))
        .add_modifier(Modifier::BOLD);
    let inactive_pill_style = if palette.surface == Color::Reset {
        Style::default().fg(palette.muted)
    } else {
        Style::default().bg(palette.surface).fg(palette.muted)
    };

    let mut right_spans = Vec::with_capacity(6);
    if view.syncing {
        let glyph = SPINNER_FRAMES
            .get(view.sync_tick % SPINNER_FRAMES.len())
            .copied()
            .unwrap_or("⠋");
        if inner.width >= 56 {
            let label = match view.mode {
                TopBarMode::Library { .. } => "Syncing",
                TopBarMode::Seasonals { .. } => "Loading",
            };
            right_spans.push(Span::styled(
                format!("{glyph} {label}  "),
                Style::default()
                    .fg(palette.accent)
                    .add_modifier(Modifier::BOLD),
            ));
        } else {
            right_spans.push(Span::styled(
                format!("{glyph} "),
                Style::default()
                    .fg(palette.accent)
                    .add_modifier(Modifier::BOLD),
            ));
        }
    }

    if let Some(remaining) = view.rate_limit.remaining.filter(|&r| r <= 10) {
        let warn_color = if remaining <= 2 {
            palette.error
        } else {
            palette.warning
        };
        right_spans.push(Span::styled(
            format!("! API:{remaining}  "),
            Style::default().fg(warn_color).add_modifier(Modifier::BOLD),
        ));
    }

    let toggle_hitbox = if show_segmented_pill {
        if is_seasonals {
            let lib = push_tracked_spans(
                &mut right_spans,
                [Span::styled(" Library ", inactive_pill_style)],
            );
            right_spans.push(Span::raw(" "));
            right_spans.push(Span::styled(" Browse ", active_pill_style));
            lib
        } else {
            right_spans.push(Span::styled(" Library ", active_pill_style));
            right_spans.push(Span::raw(" "));
            push_tracked_spans(
                &mut right_spans,
                [Span::styled(" Browse ", inactive_pill_style)],
            )
        }
    } else {
        let label = if is_seasonals {
            " Browse "
        } else {
            " Library "
        };
        push_tracked_spans(&mut right_spans, [Span::styled(label, active_pill_style)])
    };

    let right_line = Line::from(right_spans);
    let right_line_w = u16::try_from(right_line.width()).unwrap_or(u16::MAX);
    let right_w = right_line_w.min(inner.width / 2);
    let max_brand = inner
        .width
        .saturating_sub(right_w.saturating_add(14))
        .max(inner.width / 2);

    let essential_w = Span::raw("◈ AniList").width() + Span::raw("  Anime / Manga | ").width();
    let user_slack = usize::from(max_brand).saturating_sub(essential_w + 2);
    let username = view.username.map(str::trim).filter(|u| !u.is_empty());
    let user_span = if let Some(user) = username
        && inner.width >= 64
        && user_slack >= 4
    {
        let user_budget = user_slack.saturating_sub(2);
        let truncated_user = truncate_display_width_with_ellipsis(user, user_budget);
        Some(Span::styled(
            format!(" @{truncated_user}"),
            Style::default().fg(palette.muted),
        ))
    } else {
        None
    };

    let mut brand_spans = Vec::with_capacity(8);
    brand_spans.push(Span::styled(
        "◈ ",
        Style::default()
            .fg(palette.accent)
            .add_modifier(Modifier::BOLD),
    ));
    brand_spans.push(Span::styled(
        "AniList",
        Style::default()
            .fg(palette.text)
            .add_modifier(Modifier::BOLD),
    ));
    if let Some(span) = user_span {
        brand_spans.push(span);
    }

    let active_media_style = Style::default()
        .fg(palette.accent)
        .add_modifier(Modifier::BOLD);
    let inactive_media_style = Style::default().fg(palette.muted);

    let media_type = match view.mode {
        TopBarMode::Library { media_type, .. } | TopBarMode::Seasonals { media_type } => media_type,
    };
    let (anime_style, manga_style) = match media_type {
        MediaType::Anime => (active_media_style, inactive_media_style),
        MediaType::Manga => (inactive_media_style, active_media_style),
    };
    brand_spans.push(Span::raw("  "));
    let media_hitbox = push_tracked_spans(
        &mut brand_spans,
        [
            Span::styled("Anime", anime_style),
            Span::styled(" / ", Style::default().fg(palette.border)),
            Span::styled("Manga", manga_style),
        ],
    );

    let brand_line = Line::from(brand_spans);
    let brand_w = if inner.width >= 58 {
        (brand_line.width() as u16).saturating_add(2).min(max_brand)
    } else {
        0
    };

    let [brand_area, filter_area, right_area] = Layout::horizontal([
        Constraint::Length(brand_w),
        Constraint::Min(1),
        Constraint::Length(right_w),
    ])
    .areas(inner);

    layout.filter_bar = filter_area;

    if brand_w > 0 {
        let (offset, width) = media_hitbox;
        if width > 0 && offset + width <= brand_area.width {
            layout.media_toggle =
                Rect::new(brand_area.x.saturating_add(offset), brand_area.y, width, 1);
        }
        frame.render_widget(Paragraph::new(brand_line), brand_area);
    }

    if right_area.width > 0 && right_line_w <= right_area.width {
        let right_start_x = right_area
            .x
            .saturating_add(right_area.width.saturating_sub(right_line_w));
        let (offset, width) = toggle_hitbox;
        if width > 0 && offset + width <= right_line_w {
            layout.seasonals_toggle =
                Rect::new(right_start_x.saturating_add(offset), right_area.y, width, 1);
        }
    }

    let scope_badge = match view.mode {
        TopBarMode::Library { filter_scope, .. } => {
            let label = if filter_area.width >= 10 {
                match filter_scope {
                    FilterScope::CurrentList => " (List)",
                    FilterScope::AllLists => " (All)",
                }
            } else {
                match filter_scope {
                    FilterScope::CurrentList => " List",
                    FilterScope::AllLists => " All",
                }
            };
            let style = Style::default().fg(if matches!(filter_scope, FilterScope::AllLists) {
                palette.accent
            } else {
                palette.muted
            });
            Some((label, style, Span::raw(label).width()))
        },
        TopBarMode::Seasonals { .. } => None,
    };

    let scope_w = scope_badge.as_ref().map_or(0, |(_, _, w)| *w);
    let avail_for_field = usize::from(filter_area.width).saturating_sub(scope_w);

    let mut filter_spans = Vec::with_capacity(5);
    if avail_for_field >= 1 {
        let slash_style = Style::default()
            .fg(if view.filter_active || !view.filter_query.is_empty() {
                palette.accent
            } else {
                palette.muted
            })
            .add_modifier(Modifier::BOLD);
        filter_spans.push(Span::styled("/", slash_style));
    }
    if avail_for_field >= 2 {
        let rest_w = avail_for_field - 1;
        if view.filter_query.is_empty() {
            if view.filter_active {
                filter_spans.push(Span::raw(" "));
                let rem = rest_w.saturating_sub(1);
                if rem >= 1 {
                    filter_spans.push(Span::styled("▏", Style::default().fg(palette.accent)));
                }
                if rem >= 10 {
                    filter_spans.push(Span::styled(
                        "Search...",
                        Style::default().fg(palette.muted),
                    ));
                }
            } else if rest_w >= " to Search".len() {
                filter_spans.push(Span::styled(
                    " to Search",
                    Style::default().fg(palette.muted),
                ));
            } else if rest_w >= " Search".len() {
                filter_spans.push(Span::styled(" Search", Style::default().fg(palette.muted)));
            }
        } else {
            let cursor_w = usize::from(view.filter_active);
            let q_budget = rest_w.saturating_sub(1 + cursor_w);
            let shown = tail_slice_by_display_width(view.filter_query, q_budget);
            filter_spans.push(Span::raw(" "));
            if !shown.is_empty() {
                filter_spans.push(Span::styled(
                    shown,
                    Style::default()
                        .fg(palette.text)
                        .add_modifier(Modifier::BOLD),
                ));
            }
            if view.filter_active {
                filter_spans.push(Span::styled("▏", Style::default().fg(palette.accent)));
            }
        }
    }
    if let Some((label, style, _)) = scope_badge {
        filter_spans.push(Span::styled(label, style));
    }

    frame.render_widget(Paragraph::new(Line::from(filter_spans)), filter_area);
    frame.render_widget(
        Paragraph::new(right_line).alignment(Alignment::Right),
        right_area,
    );
}

fn spans_display_width(spans: &[Span<'_>]) -> u16 {
    u16::try_from(spans.iter().map(Span::width).sum::<usize>()).unwrap_or(u16::MAX)
}

fn truncate_display_width_with_ellipsis(text: &str, max_width: usize) -> Cow<'_, str> {
    if max_width == 0 {
        return Cow::Borrowed("");
    }
    if Span::raw(text).width() <= max_width {
        return Cow::Borrowed(text);
    }
    if max_width == 1 {
        return Cow::Borrowed("…");
    }
    let budget = max_width - 1;
    let mut end_byte = 0usize;
    for (idx, ch) in text.char_indices() {
        let next_end = idx + ch.len_utf8();
        if Span::raw(&text[..next_end]).width() > budget {
            break;
        }
        end_byte = next_end;
    }
    let mut out = String::with_capacity(end_byte + '…'.len_utf8());
    out.push_str(&text[..end_byte]);
    out.push('…');
    Cow::Owned(out)
}

fn tail_slice_by_display_width(text: &str, max_width: usize) -> &str {
    if max_width == 0 || text.is_empty() {
        return "";
    }
    if Span::raw(text).width() <= max_width {
        return text;
    }
    let mut start_byte = text.len();
    for (idx, _) in text.char_indices().rev() {
        if Span::raw(&text[idx..]).width() > max_width {
            break;
        }
        start_byte = idx;
    }
    &text[start_byte..]
}

const fn score_micro_bar(score: u8) -> &'static str {
    if score >= 85 {
        "━━━━━"
    } else if score >= 75 {
        "━━━━─"
    } else if score >= 60 {
        "━━━──"
    } else if score >= 45 {
        "━━───"
    } else {
        "━────"
    }
}

/// Builds up to `max_lines` of recessed genre chips (falling back to ` · ` text when
/// `chip_bg` is `None` on transparent/same-bg themes).
pub(super) fn build_genre_chip_lines<'a>(
    genres: &'a [String],
    max_width: usize,
    max_lines: usize,
    palette: ThemePalette,
    chip_bg: Option<Color>,
) -> Vec<Line<'a>> {
    if genres.is_empty() || max_width == 0 || max_lines == 0 {
        return vec![Line::styled(
            "No genres listed",
            Style::default().fg(palette.muted),
        )];
    }

    let Some(bg) = chip_bg else {
        let joined = join_genres_cow(genres, 5, "No genres listed");
        return super::ui::browse::wrap_text_lines(&joined, max_width, max_lines)
            .into_iter()
            .map(|chunk| Line::styled(chunk, Style::default().fg(palette.secondary)))
            .collect();
    };

    let chip_style = Style::default().bg(bg).fg(palette.secondary);
    let mut lines: Vec<Line<'a>> = Vec::with_capacity(max_lines);
    let mut current: Vec<Span<'a>> = Vec::new();
    let mut used = 0usize;

    for genre in genres.iter().take(5) {
        let chip_text = format!(" {genre} ");
        let chip_w = chip_text.chars().count();
        let gap = usize::from(!current.is_empty());
        if used + gap + chip_w <= max_width {
            if gap > 0 {
                current.push(Span::raw(" "));
            }
            current.push(Span::styled(chip_text, chip_style));
            used += gap + chip_w;
        } else if lines.len() + 1 < max_lines && !current.is_empty() {
            lines.push(Line::from(std::mem::take(&mut current)));
            used = chip_w.min(max_width);
            let fitted = if chip_w > max_width {
                truncate_chars(&chip_text, max_width).into_owned()
            } else {
                chip_text
            };
            current.push(Span::styled(fitted, chip_style));
        } else {
            break;
        }
    }
    if !current.is_empty() {
        lines.push(Line::from(current));
    }
    lines
}

const fn score_tier_color(score: u8, palette: ThemePalette) -> Color {
    if score >= 80 {
        palette.success
    } else if score >= 65 {
        palette.warning
    } else {
        palette.muted
    }
}

fn format_popularity_compact(pop: u32) -> String {
    if pop >= 1_000_000 {
        format!("{:.1}M", f64::from(pop) / 1_000_000.0)
    } else if pop >= 100_000 {
        format!("{}k", pop / 1_000)
    } else {
        format!("{:.1}k", f64::from(pop) / 1_000.0)
    }
}

fn compute_table_window(
    total: usize,
    selected: usize,
    viewport_rows: usize,
    offset: &mut usize,
) -> (usize, usize) {
    let window_start = if viewport_rows == 0 || total <= viewport_rows {
        0
    } else {
        // Keep `scrolloff` context rows visible above and below cursor
        let scrolloff = 2usize.min(viewport_rows.saturating_sub(1) / 2);
        let min_off = selected
            .saturating_add(scrolloff + 1)
            .saturating_sub(viewport_rows);
        let max_off = selected.saturating_sub(scrolloff);
        (*offset).clamp(min_off, max_off).min(total - viewport_rows)
    };
    *offset = window_start;
    let window_end = (window_start + viewport_rows).min(total);
    (window_start, window_end)
}

#[derive(Clone, Copy)]
struct TitleCellStyle {
    leading_dot: Option<Color>,
    status_suffix: Option<&'static str>,
    is_selected: bool,
    is_selected_focused: bool,
    is_selected_transparent: bool,
    palette: ThemePalette,
}

fn build_highlighted_title_cell<'a>(
    title: &'a str,
    title_indices: &[u32],
    opts: TitleCellStyle,
) -> Cell<'a> {
    let TitleCellStyle {
        leading_dot,
        status_suffix,
        is_selected,
        is_selected_focused,
        is_selected_transparent,
        palette,
    } = opts;
    let dot_span = leading_dot.map(|dot_color| {
        let style = if is_selected_focused || is_selected_transparent {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(dot_color).add_modifier(Modifier::BOLD)
        };
        Span::styled("● ", style)
    });

    if title_indices.is_empty() {
        return match (dot_span, status_suffix) {
            (None, None) => Cell::from(title),
            (None, Some(label)) => Cell::from(format!("{title} [{label}]")),
            (Some(dot), None) => Cell::from(Line::from(vec![dot, Span::raw(title)])),
            (Some(dot), Some(label)) => Cell::from(Line::from(vec![
                dot,
                Span::raw(title),
                Span::raw(format!(" [{label}]")),
            ])),
        };
    }

    let hl_style = if is_selected_focused || is_selected_transparent {
        Style::default().add_modifier(Modifier::UNDERLINED)
    } else if is_selected {
        Style::default()
            .fg(palette.accent)
            .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
    } else {
        Style::default()
            .fg(palette.accent)
            .add_modifier(Modifier::BOLD)
    };

    let mut spans: Vec<Span<'a>> = Vec::with_capacity(title_indices.len().min(8) * 2 + 3);
    if let Some(dot) = dot_span {
        spans.push(dot);
    }
    let mut hl_pos = 0usize;
    let mut run_start_byte = 0usize;
    let mut run_is_hl: Option<bool> = None;

    for (char_idx, (byte_idx, _)) in title.char_indices().enumerate() {
        while hl_pos < title_indices.len() && (title_indices[hl_pos] as usize) < char_idx {
            hl_pos += 1;
        }
        let is_hl = hl_pos < title_indices.len() && (title_indices[hl_pos] as usize) == char_idx;
        match run_is_hl {
            None => {
                run_is_hl = Some(is_hl);
                run_start_byte = byte_idx;
            },
            Some(prev_hl) if prev_hl != is_hl => {
                let slice = &title[run_start_byte..byte_idx];
                if prev_hl {
                    spans.push(Span::styled(slice, hl_style));
                } else {
                    spans.push(Span::raw(slice));
                }
                run_start_byte = byte_idx;
                run_is_hl = Some(is_hl);
            },
            Some(_) => {},
        }
    }
    if let Some(last_hl) = run_is_hl {
        let slice = &title[run_start_byte..];
        if last_hl {
            spans.push(Span::styled(slice, hl_style));
        } else {
            spans.push(Span::raw(slice));
        }
    }

    if let Some(label) = status_suffix {
        spans.push(Span::raw(format!(" [{label}]")));
    }

    Cell::from(Line::from(spans))
}

pub(super) fn styled_block(border: BorderStyleConfig) -> Block<'static> {
    match border.to_border_type() {
        Some(bt) => Block::bordered().border_type(bt),
        None => Block::new().borders(Borders::NONE),
    }
}

fn render_details_base(
    frame: &mut Frame<'_>,
    area: Rect,
    root_width: u16,
    view: &LibraryView<'_>,
    layout: &mut LayoutRegions,
) -> Option<(MediaId, Rect)> {
    if area.width == 0 || area.height == 0 {
        return None;
    }

    let palette = view.palette;
    let spotlight_accent = view.spotlight_accent;
    let is_focused = matches!(view.focus, FocusPane::Details);
    let title = " Spotlight ";

    let block = styled_block(view.layout_cfg.border_style)
        .padding(Padding::horizontal(1))
        .title(Line::styled(
            title,
            Style::default()
                .fg(if is_focused {
                    spotlight_accent
                } else {
                    palette.muted
                })
                .add_modifier(Modifier::BOLD),
        ))
        .border_style(Style::default().fg(if is_focused {
            spotlight_accent
        } else {
            palette.border
        }));

    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return None;
    }

    let Some(item) = view.selected_item else {
        let v_pad = inner.height / 2;
        let msg_area = Rect::new(inner.x, inner.y.saturating_add(v_pad), inner.width, 1);
        frame.render_widget(
            Paragraph::new(Line::styled(
                "Select an anime below to inspect details",
                Style::default().fg(palette.muted),
            ))
            .alignment(Alignment::Center),
            msg_area,
        );
        return None;
    };

    let (cover_area, info_area) = split_details_area(inner, root_width);
    layout.details_info_area = info_area;
    render_details_info(
        frame,
        info_area,
        item,
        view.media_type,
        palette,
        spotlight_accent,
        view.description_scroll,
        view.score_format,
        view.now_unix,
    );

    if cover_area.width > 0 && cover_area.height > 0 {
        Some((item.id, cover_area))
    } else {
        None
    }
}

fn split_details_area(inner: Rect, root_width: u16) -> (Rect, Rect) {
    if inner.width >= 42 && inner.height >= 5 {
        let avail_h = inner.height;
        let gap: u16 = if inner.width >= 54 { 2 } else { 1 };
        let min_info: u16 = 28;

        // Anime covers are ~2:3 portrait (~0.70 w/h) and terminal cells are ~1:2 (0.50 w/h),
        // so a poster filling `avail_h` rows spans roughly `avail_h * 3 / 2` columns.
        let ideal_w = ((u32::from(avail_h) * 3) / 2) as u16;
        let max_by_info = inner.width.saturating_sub(min_info + gap);
        // Scale cover width smoothly from total terminal width (25%) so collapsing the sidebar
        // at 76 cols or outer padding at 84 cols never causes the cover to jump bigger.
        let max_by_root = (u32::from(root_width) / 4) as u16;
        let max_cover = max_by_info.min(max_by_root).min(44);
        let cover_w = ideal_w.min(max_cover);

        if cover_w >= 8 {
            let max_h_for_width = ((u32::from(cover_w) * 3) / 4).max(5) as u16;
            let cover_h = avail_h.min(max_h_for_width);
            // Center small (width-clamped) covers vertically; sub-cell top/bottom margin
            // is baked into the decoded cover bitmap so full-height covers use all rows.
            let y_offset = inner.height.saturating_sub(cover_h) / 2;

            let [cover_col, _gap, info_area] = Layout::horizontal([
                Constraint::Length(cover_w),
                Constraint::Length(gap),
                Constraint::Min(1),
            ])
            .areas(inner);

            let cover_area = Rect::new(
                cover_col.x,
                cover_col.y.saturating_add(y_offset),
                cover_col.width,
                cover_h,
            );
            return (cover_area, info_area);
        }
    }
    (Rect::default(), inner)
}

#[allow(
    clippy::too_many_arguments,
    reason = "renders spotlight metadata using theme palette plus optional cover-adapted accent"
)]
fn render_details_info(
    frame: &mut Frame<'_>,
    area: Rect,
    item: &AnimeItem,
    media_type: MediaType,
    palette: ThemePalette,
    spotlight_accent: Color,
    description_scroll: u16,
    score_format: ScoreFormat,
    now_unix: u64,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }

    let title_line = Line::from(vec![Span::styled(
        item.title.as_str(),
        Style::default()
            .fg(spotlight_accent)
            .add_modifier(Modifier::BOLD),
    )]);

    let alt_line = item
        .alt_title
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(|alt| {
            Line::styled(
                alt,
                Style::default()
                    .fg(palette.muted)
                    .add_modifier(Modifier::ITALIC),
            )
        });

    let progress_text = match media_type {
        MediaType::Anime => item.progress_display(),
        MediaType::Manga => item.progress_display().replacen("Ep ", "Ch ", 1),
    };
    let release_status = item.release_status_display();
    let avg_score = format_avg_score(item.average_score);
    let compact_info = area.width < 46;
    let sep = " · ";
    let sep_style = Style::default().fg(palette.muted);

    let mut stats_spans = Vec::with_capacity(10);
    stats_spans.push(Span::styled(
        progress_text.as_str(),
        Style::default()
            .fg(palette.text)
            .add_modifier(Modifier::BOLD),
    ));
    stats_spans.push(Span::styled(sep, sep_style));
    stats_spans.push(Span::styled(
        release_status.as_ref(),
        Style::default().fg(palette.secondary),
    ));
    if item.is_releasing()
        && let Some(next) = item.next_airing
        && let Some(countdown) = next.countdown_display(now_unix)
    {
        stats_spans.push(Span::styled(sep, sep_style));
        stats_spans.push(Span::styled(
            format!("Ep {} in {countdown}", next.episode),
            Style::default().fg(palette.muted),
        ));
    }
    if !compact_info || area.width >= 34 {
        stats_spans.push(Span::styled(sep, sep_style));
        if !compact_info && let Some(score) = item.average_score {
            let tier = score_tier_color(score, palette);
            stats_spans.push(Span::styled(
                format!("{score}% "),
                Style::default().fg(tier).add_modifier(Modifier::BOLD),
            ));
            stats_spans.push(Span::styled(
                score_micro_bar(score),
                Style::default().fg(tier),
            ));
        } else {
            let avg_label = if compact_info {
                avg_score.into_owned()
            } else {
                format!("{avg_score} avg")
            };
            stats_spans.push(Span::styled(avg_label, Style::default().fg(palette.muted)));
        }
    }
    if item.notes.is_some() && (!compact_info || area.width >= 38) {
        stats_spans.push(Span::styled(sep, sep_style));
        stats_spans.push(Span::styled("n Note", Style::default().fg(palette.muted)));
    }
    let stats_line = Line::from(stats_spans);

    let genres_text = join_genres_cow(&item.genres, 5, "No genres listed");
    let genre_line = Line::styled(genres_text, Style::default().fg(palette.muted));

    let key_style = Style::default()
        .fg(spotlight_accent)
        .add_modifier(Modifier::BOLD);
    let label_style = Style::default().fg(palette.text);
    let muted_style = Style::default().fg(palette.muted);

    let rate_text = score_format.format_badge(item.entry.score);
    let web_key_style = if item.site_url.is_some() {
        key_style
    } else {
        muted_style
    };
    let web_lbl_style = if item.site_url.is_some() {
        label_style
    } else {
        muted_style
    };

    let unit_short = media_type.progress_unit_short();
    let status_label = item.entry.status.label_for(media_type);
    let controls_line = if area.width >= 44 {
        Line::from(vec![
            Span::styled("-/+", key_style),
            Span::styled(format!(" {unit_short}   "), label_style),
            Span::styled("a", key_style),
            Span::styled(format!(" {status_label}   "), label_style),
            Span::styled("r", key_style),
            Span::styled(format!(" {rate_text}   "), label_style),
            Span::styled("o", web_key_style),
            Span::styled(" AniList", web_lbl_style),
        ])
    } else if area.width >= 32 {
        Line::from(vec![
            Span::styled("-/+", key_style),
            Span::styled(format!(" {unit_short}  "), label_style),
            Span::styled("a", key_style),
            Span::styled(" Move  ", label_style),
            Span::styled("r", key_style),
            Span::styled(format!(" {rate_text}  "), label_style),
            Span::styled("o", web_key_style),
            Span::styled(" Web", web_lbl_style),
        ])
    } else {
        Line::from(vec![
            Span::styled("-/+", key_style),
            Span::styled(format!(" {unit_short} "), label_style),
            Span::styled("a", key_style),
            Span::styled(" List ", label_style),
            Span::styled("r", key_style),
            Span::styled(" Rate ", label_style),
            Span::styled("o", web_key_style),
            Span::styled(" Web", web_lbl_style),
        ])
    };

    render_spotlight_fields(
        frame,
        area,
        SpotlightFields {
            title_line,
            alt_line,
            stats_line,
            genre_line,
            controls_line,
            description: &item.description_text,
            notes: item.notes.as_deref(),
            palette,
            spotlight_accent,
            description_scroll,
        },
    );
}

struct SpotlightFields<'a> {
    title_line: Line<'a>,
    alt_line: Option<Line<'a>>,
    stats_line: Line<'a>,
    genre_line: Line<'a>,
    controls_line: Line<'a>,
    description: &'a str,
    notes: Option<&'a str>,
    palette: ThemePalette,
    spotlight_accent: Color,
    description_scroll: u16,
}

fn render_spotlight_fields(frame: &mut Frame<'_>, area: Rect, fields: SpotlightFields<'_>) {
    if area.height >= 8 {
        let alt_rows = u16::from(fields.alt_line.is_some());
        let [
            title_area,
            alt_area,
            stats_area,
            genres_area,
            ctrl_area,
            spacer_area,
            desc_area,
        ] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(alt_rows),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(1),
        ])
        .areas(area);

        let _ = spacer_area;
        frame.render_widget(Paragraph::new(fields.title_line), title_area);
        if let Some(alt) = fields.alt_line {
            frame.render_widget(Paragraph::new(alt), alt_area);
        }
        frame.render_widget(Paragraph::new(fields.stats_line), stats_area);
        frame.render_widget(Paragraph::new(fields.genre_line), genres_area);
        frame.render_widget(Paragraph::new(fields.controls_line), ctrl_area);
        render_description(
            frame,
            desc_area,
            fields.description,
            fields.notes,
            fields.palette,
            fields.spotlight_accent,
            fields.description_scroll,
        );
    } else if area.height >= 4 {
        let [title_area, stats_area, ctrl_area, desc_area] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(0),
        ])
        .areas(area);

        frame.render_widget(Paragraph::new(fields.title_line), title_area);
        frame.render_widget(Paragraph::new(fields.stats_line), stats_area);
        frame.render_widget(Paragraph::new(fields.controls_line), ctrl_area);
        if desc_area.height > 0 {
            render_description(
                frame,
                desc_area,
                fields.description,
                fields.notes,
                fields.palette,
                fields.spotlight_accent,
                fields.description_scroll,
            );
        }
    } else {
        let [title_area, stats_area] =
            Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);
        frame.render_widget(Paragraph::new(fields.title_line), title_area);
        if stats_area.height > 0 {
            frame.render_widget(Paragraph::new(fields.stats_line), stats_area);
        }
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "renders optional personal note above synopsis with scroll and accent"
)]
fn render_description(
    frame: &mut Frame<'_>,
    area: Rect,
    description: &str,
    notes: Option<&str>,
    palette: ThemePalette,
    accent: Color,
    scroll: u16,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let Some(note) = notes.filter(|n| !n.trim().is_empty()) else {
        let para = Paragraph::new(description)
            .style(Style::default().fg(palette.text))
            .wrap(Wrap { trim: false })
            .scroll((scroll, 0));
        frame.render_widget(para, area);
        return;
    };

    let mut lines: Vec<Line<'_>> = Vec::new();
    for (idx, line) in note.lines().enumerate() {
        if idx == 0 {
            lines.push(Line::from(vec![
                Span::styled(
                    "Note: ",
                    Style::default().fg(accent).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    line,
                    Style::default()
                        .fg(palette.text)
                        .add_modifier(Modifier::ITALIC),
                ),
            ]));
        } else {
            lines.push(Line::styled(
                format!("      {line}"),
                Style::default()
                    .fg(palette.text)
                    .add_modifier(Modifier::ITALIC),
            ));
        }
    }
    if !description.is_empty() {
        lines.push(Line::raw(""));
        for line in description.lines() {
            lines.push(Line::styled(line, Style::default().fg(palette.text)));
        }
    }
    let para = Paragraph::new(lines)
        .wrap(Wrap { trim: false })
        .scroll((scroll, 0));
    frame.render_widget(para, area);
}

struct CoverSlot<'a> {
    cover_area: Rect,
    media_id: MediaId,
    palette: ThemePalette,
    proto: Option<&'a mut CoverProtocol>,
    is_loading: bool,
    is_failed: bool,
    last_cover_area: &'a mut Rect,
    pending_reencodes: &'a mut Vec<(MediaId, Rect)>,
}

fn render_cover_slot(frame: &mut Frame<'_>, slot: CoverSlot<'_>) {
    if slot.cover_area.width == 0 || slot.cover_area.height == 0 {
        return;
    }

    *slot.last_cover_area = slot.cover_area;

    if let Some(proto) = slot.proto {
        if proto.needs_resize(slot.cover_area.into()).is_some() {
            slot.pending_reencodes
                .push((slot.media_id, slot.cover_area));
            render_cover_placeholder(frame, slot.cover_area, "Sizing...", slot.palette);
        } else if let Some(encoded) = proto.protocol() {
            frame.render_widget(Image::new(encoded), slot.cover_area);
        } else {
            render_cover_placeholder(frame, slot.cover_area, "Sizing...", slot.palette);
        }
    } else {
        let label = if slot.is_loading {
            "Loading..."
        } else if slot.is_failed {
            if slot.cover_area.width >= 15 {
                "Load Failed"
            } else {
                "Failed"
            }
        } else {
            "No Cover"
        };
        render_cover_placeholder(frame, slot.cover_area, label, slot.palette);
    }
}

fn render_cover_placeholder(frame: &mut Frame<'_>, area: Rect, label: &str, palette: ThemePalette) {
    let style = Style::default().bg(palette.surface).fg(palette.muted);
    if area.width >= 6 && area.height >= 3 {
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(palette.border))
            .style(style);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        if inner.width > 0 && inner.height > 0 {
            let y = inner.y.saturating_add(inner.height / 2);
            let text_area = Rect::new(inner.x, y, inner.width, 1);
            frame.render_widget(
                Paragraph::new(Line::styled(label, Style::default().fg(palette.muted)))
                    .alignment(Alignment::Center),
                text_area,
            );
        }
    } else {
        frame.render_widget(
            Paragraph::new(Line::styled(label, style)).alignment(Alignment::Center),
            area,
        );
    }
}

fn render_toast_or_hint(
    frame: &mut Frame<'_>,
    area: Rect,
    palette: ThemePalette,
    bar_bg: Color,
    toast: Option<(&str, &ToastLevel)>,
    hint: &str,
) {
    if let Some((message, level)) = toast {
        let (prefix, color) = match level {
            ToastLevel::Success => ("  ✓ ", palette.success),
            ToastLevel::Warning => ("  ! ", palette.warning),
            ToastLevel::Error => ("  ✗ ", palette.error),
        };
        let line = Line::from(vec![
            Span::styled(
                prefix,
                Style::default()
                    .bg(bar_bg)
                    .fg(color)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                message,
                Style::default()
                    .bg(bar_bg)
                    .fg(color)
                    .add_modifier(Modifier::BOLD),
            ),
        ]);
        frame.render_widget(
            Paragraph::new(line).style(Style::default().bg(bar_bg)),
            area,
        );
    } else {
        let pad = if area.width >= 48 { "  " } else { " " };
        frame.render_widget(
            Paragraph::new(Line::styled(
                format!("{pad}{hint}"),
                Style::default().bg(bar_bg).fg(palette.muted),
            ))
            .style(Style::default().bg(bar_bg)),
            area,
        );
    }
}

fn render_seasonals_footer(frame: &mut Frame<'_>, area: Rect, view: &SeasonalsView<'_>) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    if view.toast.is_some() || view.filter_active {
        render_toast_or_hint(
            frame,
            area,
            view.palette,
            view.canvas_bg,
            view.toast,
            "Filter: Type query   Enter/Esc Done",
        );
        return;
    }

    let palette = view.palette;
    let bar_bg = view.canvas_bg;
    let other_media = view.media_type.toggle().label();
    let other_view = match view.view_mode.toggle() {
        BrowseViewMode::Carousel => "Carousel view",
        BrowseViewMode::Grid => "Grid view",
        BrowseViewMode::List => "List view",
    };

    if let Some(loading_page) = view.page_loading {
        render_toast_or_hint(
            frame,
            area,
            palette,
            bar_bg,
            None,
            &format!("Loading page {loading_page}…"),
        );
        return;
    }
    let page_hint = if view.page > 1 || view.page_info.next_page().is_some() {
        "  < Prev  > Next"
    } else {
        ""
    };

    let (left_hint, show_legend) = if area.width >= 96 {
        (
            format!(
                "A Add  t {other_view}  m {other_media}  d Discover  s Sort  b Library  ? Help"
            ),
            true,
        )
    } else if area.width >= 88 {
        (
            format!("A Add  t {other_view}  m {other_media}  d New  s Sort  b Back  ? Help"),
            true,
        )
    } else if area.width >= 80 {
        (
            format!("A Add  t {other_view}  m {other_media}  s Sort  b Back  ? Help"),
            true,
        )
    } else if area.width >= 48 {
        (
            format!("t {other_view}  m {other_media}  d New  s Sort  b Back  ? Help"),
            false,
        )
    } else {
        (format!("m {other_media}  b Back  ? Help"), false)
    };
    let left_hint = left_hint.replace("  ? Help", &format!("{page_hint}  ? Help"));

    if !show_legend {
        render_toast_or_hint(frame, area, palette, bar_bg, None, &left_hint);
        return;
    }

    let active_verb = match view.media_type {
        MediaType::Anime => "Watch",
        MediaType::Manga => "Read",
    };
    let dot_style = |status: LibraryStatus| {
        Style::default()
            .bg(bar_bg)
            .fg(status_badge_color(status, palette))
    };
    let lbl_style = Style::default().bg(bar_bg).fg(palette.muted);
    let legend_line = Line::from(vec![
        Span::styled("● ", dot_style(LibraryStatus::Watching)),
        Span::styled(active_verb, lbl_style),
        Span::styled(" ● ", dot_style(LibraryStatus::Planning)),
        Span::styled("Plan", lbl_style),
        Span::styled(" ● ", dot_style(LibraryStatus::Completed)),
        Span::styled("Done", lbl_style),
        Span::styled(" ● ", dot_style(LibraryStatus::Paused)),
        Span::styled("Pause", lbl_style),
        Span::styled(" ● ", dot_style(LibraryStatus::Dropped)),
        Span::styled("Drop  ", lbl_style),
    ]);
    let legend_w = u16::try_from(legend_line.width())
        .unwrap_or(0)
        .min(area.width);
    let [left_area, right_area] =
        Layout::horizontal([Constraint::Min(1), Constraint::Length(legend_w)]).areas(area);

    frame.render_widget(
        Paragraph::new(Line::styled(
            format!("  {left_hint}"),
            Style::default().bg(bar_bg).fg(palette.muted),
        ))
        .style(Style::default().bg(bar_bg)),
        left_area,
    );
    frame.render_widget(
        Paragraph::new(legend_line)
            .alignment(Alignment::Right)
            .style(Style::default().bg(bar_bg)),
        right_area,
    );
}

fn render_footer(frame: &mut Frame<'_>, area: Rect, view: &LibraryView<'_>) {
    if area.width == 0 || area.height == 0 {
        return;
    }

    let hint: Cow<'static, str> = if view.filter_active {
        if area.width >= 64 {
            Cow::Borrowed("Search: Type query  Ctrl+A Scope  Enter/Esc Done")
        } else {
            Cow::Borrowed("Search: Type  Ctrl+A Scope  Enter/Esc")
        }
    } else {
        let unit = view.media_type.progress_unit_short();
        let other_media = view.media_type.toggle().label();
        match view.focus {
            FocusPane::Sidebar => {
                if area.width >= 68 {
                    Cow::Borrowed("j/k Select  Enter Open  h Workspace  1-6 List  ? Help  q Quit")
                } else if area.width >= 48 {
                    Cow::Borrowed("h/l Tab  Enter Open  1-6 List  ? Help  q Quit")
                } else {
                    Cow::Borrowed("h/l Tab  Enter  1-6  ? Help  q Quit")
                }
            },
            FocusPane::Table => {
                if area.width >= 100 {
                    Cow::Owned(format!(
                        "1-6 List  m {other_media}  b Browse  A Add  +/- {unit}  a Move  n Note  s Sort  ? Help  q Quit"
                    ))
                } else if area.width >= 60 {
                    Cow::Owned(format!(
                        "1-6 List  +/- {unit}  a Move  n Note  s Sort  ? Help  q Quit"
                    ))
                } else if area.width >= 50 {
                    Cow::Owned(format!(
                        "1-6 List  +/- {unit}  a Move  n Note  ? Help  q Quit"
                    ))
                } else {
                    Cow::Borrowed("1-6  +/-  a  n  ? Help  q Quit")
                }
            },
            FocusPane::Details => {
                if area.width >= 72 {
                    Cow::Owned(format!(
                        "j/k Scroll  +/- {unit}  a Move  n Note  Tab Pane  ? Help  q Quit"
                    ))
                } else if area.width >= 58 {
                    Cow::Owned(format!(
                        "j/k Scroll  +/- {unit}  a Move  n Note  ? Help  q Quit"
                    ))
                } else {
                    Cow::Borrowed("j/k Scroll  +/-  a  n  Tab  q Quit")
                }
            },
        }
    };
    render_toast_or_hint(frame, area, view.palette, view.canvas_bg, view.toast, &hint);
}

fn render_horiz_rule(frame: &mut Frame<'_>, area: Rect, color: Color) {
    if area.height == 0 || area.width == 0 {
        return;
    }
    let cols = usize::from(area.width).min(128);
    // Each '─' is 3 UTF-8 bytes.
    let slice = &HORIZ_RULE[..cols * 3];
    frame.render_widget(
        Paragraph::new(Line::styled(slice, Style::default().fg(color))),
        area,
    );
}

fn join_genres_cow(
    genres: &[String],
    limit: usize,
    empty_label: &'static str,
) -> Cow<'static, str> {
    if genres.is_empty() {
        return Cow::Borrowed(empty_label);
    }
    let count = genres.len().min(limit);
    let total_len: usize = genres[..count].iter().map(String::len).sum::<usize>()
        + count.saturating_sub(1) * " · ".len();
    let mut out = String::with_capacity(total_len);
    for (idx, genre) in genres.iter().take(count).enumerate() {
        if idx > 0 {
            out.push_str(" · ");
        }
        out.push_str(genre);
    }
    Cow::Owned(out)
}

const fn status_badge_color(status: LibraryStatus, palette: ThemePalette) -> Color {
    match status {
        LibraryStatus::Watching => palette.accent,
        LibraryStatus::Planning => palette.secondary,
        LibraryStatus::Completed => palette.success,
        LibraryStatus::Dropped => palette.error,
        LibraryStatus::Paused | LibraryStatus::Repeating => palette.warning,
    }
}

fn format_avg_score(avg: Option<u8>) -> Cow<'static, str> {
    match avg {
        Some(score) => Cow::Owned(format!("{score}%")),
        None => Cow::Borrowed("—"),
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> Cow<'_, str> {
    if max_chars == 0 {
        return Cow::Borrowed("");
    }
    if s.len() <= max_chars {
        return Cow::Borrowed(s);
    }
    let count = s.chars().count();
    if count <= max_chars {
        return Cow::Borrowed(s);
    }
    if max_chars == 1 {
        return Cow::Borrowed("…");
    }
    let end_byte = s
        .char_indices()
        .nth(max_chars - 1)
        .map_or(s.len(), |(idx, _)| idx);
    let mut out = String::with_capacity(end_byte + '…'.len_utf8());
    out.push_str(&s[..end_byte]);
    out.push('…');
    Cow::Owned(out)
}
