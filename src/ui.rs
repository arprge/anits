//! Immediate-mode terminal UI rendering for `anits`.

use std::borrow::Cow;
use std::num::NonZeroU32;

use crate::current_unix_secs;

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Borders, Cell, Clear, List, ListItem, ListState, Padding, Paragraph, Row,
    Table, TableState, Wrap,
};
use ratatui_image::{ResizeEncodeRender, StatefulImage, protocol::StatefulProtocol};

use crate::api::RateLimitInfo;
use crate::app::{
    ActiveModal, AppState, AuthField, FilterScope, FocusPane, LayoutRegions, Screen, SidebarItem,
    ToastLevel,
};
use crate::cache::COVER_RESIZE;
use crate::config::{ANILIST_OAUTH_PIN, ScoreFormatPreference, ThemePalette};
use crate::domain::{
    AnimeItem, LibraryCollection, LibraryOverview, LibraryStatus, MediaId, MediaType, Point3Score,
    ScoreFormat, ScoreRaw, SortDirection, SortField,
};

const SPINNER_FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

const AUTH_FOOTER_HINT: &str = "Tab/↑↓ Field   Ctrl+O Open OAuth   Enter Confirm   Ctrl+C Quit";
const TABLE_FOOTER_HINT: &str = "1-6 List   s Sort   j/k Move   +/- Ep   a Move   n Note   v Web   V Copy   R Sync   ? Help   q Quit";
const SIDEBAR_FOOTER_HINT: &str =
    "j/k Select   Enter Open/Sign Out   h Workspace   1-6 List   R Sync   ? Help   q Quit";
const DETAILS_FOOTER_HINT: &str =
    "j/k Scroll   +/- Ep   a Move   n Note   v Web   V Copy   Tab Next Pane   ? Help   q Quit";
const FILTER_FOOTER_HINT: &str = "Search: Type query   Ctrl+A Toggle List/All   Enter/Esc Done";

struct AuthView<'a> {
    palette: ThemePalette,
    username: Option<&'a str>,
    client_id: &'a str,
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

struct LibraryView<'a> {
    palette: ThemePalette,
    spotlight_accent: Color,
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
    fill_background(frame, root, state.palette);
    state.pending_reencode = None;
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
                token: &auth.token,
                focused: &auth.focused,
                submitting: auth.submitting,
                error: auth.error.as_deref(),
                oauth_url: oauth_preview.as_deref(),
            };
            render_auth_view(frame, root, &view, &mut layout);
        }
        Screen::Library => {
            let palette = state.palette;
            let score_format = state.effective_score_format();
            let now_unix = current_unix_secs();
            let (counts, overview) = state.overview(now_unix);
            let spotlight_accent = if state.config().adaptive_cover_accent
                && let Some(item) = state.selected_item()
                && let Some(rgb) = state.cover_cache.get_accent(item.id)
            {
                crate::color::adaptive_accent(rgb, palette)
            } else {
                palette.accent
            };
            let mut table_offset = state.table_offset;
            let (cover_target, selected_status, selected_score) = {
                let selected_item = state.selected_item();
                let selected_status = selected_item.map(|item| item.entry.status);
                let selected_score = selected_item.and_then(|item| item.entry.score);
                let toast = state.active_toast().map(|t| (t.message.as_str(), &t.level));

                let view = LibraryView {
                    palette,
                    spotlight_accent,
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
                (
                    render_library_base(frame, root, &view, &mut table_offset, &mut layout),
                    selected_status,
                    selected_score,
                )
            };
            state.table_offset = table_offset;

            if let Some((media_id, cover_area)) = cover_target
                && cover_area.width > 0
                && cover_area.height > 0
            {
                let is_loading = state.cover_cache.is_loading(media_id);
                let proto = state.cover_cache.get_mut(media_id);
                render_cover_slot(
                    frame,
                    CoverSlot {
                        cover_area,
                        media_id,
                        palette,
                        proto,
                        is_loading,
                        last_cover_area: &mut state.last_cover_area,
                        pending_reencode: &mut state.pending_reencode,
                    },
                );
            }

            let selected_title = state.selected_item().map(|item| item.title.as_str());
            let modal_ctx = ModalContext {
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
                adaptive_cover_accent: state.config().adaptive_cover_accent,
                media_type: state.media_type,
            };
            render_modal(frame, root, &state.modal, palette, &modal_ctx, &mut layout);
        }
    }

    state.layout = layout;
}

fn fill_background(frame: &mut Frame<'_>, area: Rect, palette: ThemePalette) {
    let block = Block::default().style(Style::default().bg(palette.background).fg(palette.text));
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
        }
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
    if palette.surface != palette.background {
        base.bg(palette.surface)
    } else {
        base
    }
}

fn centered_rect(area: Rect, max_width: u16, max_height: u16) -> Rect {
    let width = max_width.min(area.width);
    let height = max_height.min(area.height);
    let x = area.x + area.width.saturating_sub(width) / 2;
    let y = area.y + area.height.saturating_sub(height) / 2;
    Rect::new(x, y, width, height)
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
    let modal_height: u16 = if view.error.is_some() { 20 } else { 18 };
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
        let [
            note_area,
            step1_area,
            step2_area,
            step3_area,
            step4_area,
            err_area,
        ] = if inner.height >= 15 {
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
                Constraint::Length(if view.error.is_some() { 1 } else { 0 }),
            ])
            .areas(inner)
        };

        layout.auth_client_id = step1_area;
        layout.auth_open_url = step2_area;
        layout.auth_token = step3_area;
        layout.auth_submit = step4_area;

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
            None => Line::styled(
                format!("OAuth2 Client ID + access token. App Redirect URL: {ANILIST_OAUTH_PIN}"),
                Style::default().fg(palette.muted),
            ),
        };
        frame.render_widget(
            Paragraph::new(note_line).wrap(Wrap { trim: true }),
            note_area,
        );

        let client_id_focused = matches!(view.focused, AuthField::ClientId);
        let client_id_line = if view.client_id.is_empty() {
            let mut spans = Vec::with_capacity(2);
            if client_id_focused {
                spans.push(Span::styled("▏", Style::default().fg(palette.accent)));
            }
            spans.push(Span::styled(
                "Enter AniList Client ID (or set ANILIST_CLIENT_ID)",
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
            None,
            client_id_line,
            client_id_focused,
            palette,
        );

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
        render_auth_field_box(
            frame,
            step2_area,
            " 02 Authorize App ",
            Some(" Enter / Ctrl+O to open in browser "),
            url_line,
            url_focused,
            palette,
        );

        let token_focused = matches!(view.focused, AuthField::Token);
        let masked_token = mask_secret(view.token);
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
        let step3_hint = if view.token.is_empty() {
            None
        } else {
            Some(" Token or full callback URL ")
        };
        render_auth_field_box(
            frame,
            step3_area,
            " 03 Access Token ",
            step3_hint,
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

        if step4_area.height >= 3 {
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
                step4_area,
            );
        } else if step4_area.height > 0 {
            frame.render_widget(
                Paragraph::new(Line::styled(format!("[ {btn_label} ]"), btn_style))
                    .alignment(Alignment::Center),
                step4_area,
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

fn mask_secret(input: &str) -> String {
    let count = input.chars().count();
    let mut masked = String::with_capacity(count * '•'.len_utf8());
    for _ in 0..count {
        masked.push('•');
    }
    masked
}

fn render_library_base(
    frame: &mut Frame<'_>,
    root: Rect,
    view: &LibraryView<'_>,
    table_offset: &mut usize,
    layout: &mut LayoutRegions,
) -> Option<(MediaId, Rect)> {
    let [top_area, body_area, footer_area] = if root.height >= 10 {
        Layout::vertical([
            Constraint::Length(2),
            Constraint::Min(6),
            Constraint::Length(1),
        ])
        .areas(root)
    } else {
        Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .areas(root)
    };

    // Tiling-first compact mode: below 76 cols the right sidebar collapses into a
    // borderless tab row that reuses the top bar's separator row instead of a 3-row box.
    let compact = root.width < 76;
    if compact && top_area.height >= 2 {
        let [bar_row, tabs_row] =
            Layout::vertical([Constraint::Length(1), Constraint::Length(1)]).areas(top_area);
        render_top_bar(frame, bar_row, view, layout);
        render_tab_strip(frame, tabs_row, view, layout);
    } else {
        render_top_bar(frame, top_area, view, layout);
    }

    let padded_body = if root.width >= 84 && body_area.height >= 4 {
        let [_, center, _] = Layout::horizontal([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .areas(body_area);
        center
    } else {
        body_area
    };

    let cover_target = if padded_body.width > 0 && padded_body.height > 0 {
        if !compact {
            let sidebar_w = if root.width >= 112 { 27 } else { 23 };
            let [content_area, _gutter, sidebar_area] = Layout::horizontal([
                Constraint::Min(24),
                Constraint::Length(1),
                Constraint::Length(sidebar_w),
            ])
            .areas(padded_body);

            let cover_target =
                render_left_workspace(frame, content_area, root.width, view, table_offset, layout);
            render_sidebar(frame, sidebar_area, view, layout);
            cover_target
        } else {
            render_left_workspace(frame, padded_body, root.width, view, table_offset, layout)
        }
    } else {
        None
    };

    layout.footer_area = footer_area;
    render_footer(frame, footer_area, view);
    cover_target
}

fn render_left_workspace(
    frame: &mut Frame<'_>,
    content_area: Rect,
    root_width: u16,
    view: &LibraryView<'_>,
    table_offset: &mut usize,
    layout: &mut LayoutRegions,
) -> Option<(MediaId, Rect)> {
    if content_area.width == 0 || content_area.height == 0 {
        return None;
    }

    let details_pct = if content_area.height >= 24 { 44 } else { 46 };
    let table_pct = 100 - details_pct;
    let [details_area, table_area] = Layout::vertical([
        Constraint::Percentage(details_pct),
        Constraint::Percentage(table_pct),
    ])
    .areas(content_area);

    layout.details_pane = details_area;
    layout.table_pane = table_area;

    let cover_target = render_details_base(frame, details_area, root_width, view, layout);
    render_anime_table(frame, table_area, view, table_offset, layout);
    cover_target
}

fn render_top_bar(
    frame: &mut Frame<'_>,
    area: Rect,
    view: &LibraryView<'_>,
    layout: &mut LayoutRegions,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }

    let palette = view.palette;
    let bar_style = Style::default().bg(palette.background).fg(palette.text);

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
    let toggle_offset = brand_spans
        .iter()
        .map(|s| s.content.chars().count() as u16)
        .sum::<u16>()
        + 2; // +2 for leading "  " before "Anime / Manga"
    let active_media_style = Style::default()
        .fg(palette.accent)
        .add_modifier(Modifier::BOLD);
    let inactive_media_style = Style::default().fg(palette.muted);
    let (anime_style, manga_style) = match view.media_type {
        MediaType::Anime => (active_media_style, inactive_media_style),
        MediaType::Manga => (inactive_media_style, active_media_style),
    };
    brand_spans.push(Span::raw("  "));
    brand_spans.push(Span::styled("Anime", anime_style));
    brand_spans.push(Span::styled(" / ", Style::default().fg(palette.border)));
    brand_spans.push(Span::styled("Manga", manga_style));
    let toggle_width = "Anime / Manga".len() as u16;
    if let Some(user) = view.username
        && inner.width >= 82
    {
        brand_spans.push(Span::styled(
            format!("  @{user}"),
            Style::default().fg(palette.muted),
        ));
    }
    let brand_line = Line::from(brand_spans);
    let brand_w = if inner.width >= 58 {
        (brand_line.width() as u16)
            .saturating_add(2)
            .min(inner.width / 2)
    } else {
        0
    };

    let mut right_spans = Vec::with_capacity(4);
    if view.syncing {
        let glyph = SPINNER_FRAMES
            .get(view.sync_tick % SPINNER_FRAMES.len())
            .copied()
            .unwrap_or("⠋");
        right_spans.push(Span::styled(
            format!("{glyph} Syncing"),
            Style::default()
                .fg(palette.accent)
                .add_modifier(Modifier::BOLD),
        ));
    } else {
        right_spans.push(Span::styled("● ", Style::default().fg(palette.success)));
        right_spans.push(Span::styled(
            format!("{} titles", view.overview.total_titles),
            Style::default().fg(palette.muted),
        ));
    }

    if let Some(remaining) = view.rate_limit.remaining.filter(|&r| r <= 10) {
        let warn_color = if remaining <= 2 {
            palette.error
        } else {
            palette.warning
        };
        right_spans.push(Span::raw("  "));
        right_spans.push(Span::styled(
            format!("! API:{remaining}"),
            Style::default().fg(warn_color).add_modifier(Modifier::BOLD),
        ));
    }

    let right_line = Line::from(right_spans);
    let right_w = (right_line.width() as u16).min(inner.width / 2);

    let [brand_area, filter_area, right_area] = Layout::horizontal([
        Constraint::Length(brand_w),
        Constraint::Min(1),
        Constraint::Length(right_w),
    ])
    .areas(inner);

    layout.filter_bar = filter_area;

    if brand_w > 0 {
        if toggle_offset + toggle_width <= brand_area.width {
            layout.media_toggle = Rect::new(
                brand_area.x.saturating_add(toggle_offset),
                brand_area.y,
                toggle_width,
                1,
            );
        }
        frame.render_widget(Paragraph::new(brand_line), brand_area);
    }

    let scope_text = match view.filter_scope {
        FilterScope::CurrentList => "List",
        FilterScope::AllLists => "All",
    };

    let mut filter_spans = Vec::with_capacity(6);
    filter_spans.push(Span::styled(
        "/",
        Style::default()
            .fg(if view.filter_active {
                palette.accent
            } else {
                palette.muted
            })
            .add_modifier(Modifier::BOLD),
    ));
    filter_spans.push(Span::raw(" "));

    if view.filter_query.is_empty() {
        if view.filter_active {
            filter_spans.push(Span::styled("▏", Style::default().fg(palette.accent)));
            filter_spans.push(Span::styled(
                format!("type to search ({scope_text})..."),
                Style::default().fg(palette.muted),
            ));
        } else {
            let hint = if filter_area.width >= 34 {
                format!("Search {scope_text}  (Ctrl+A: scope)")
            } else {
                format!("Search ({scope_text})")
            };
            filter_spans.push(Span::styled(hint, Style::default().fg(palette.muted)));
        }
    } else {
        filter_spans.push(Span::styled(
            view.filter_query,
            Style::default()
                .fg(palette.text)
                .add_modifier(Modifier::BOLD),
        ));
        if view.filter_active {
            filter_spans.push(Span::styled("▏", Style::default().fg(palette.accent)));
        }
        filter_spans.push(Span::styled(
            format!("  ({scope_text})"),
            Style::default().fg(if matches!(view.filter_scope, FilterScope::AllLists) {
                palette.accent
            } else {
                palette.muted
            }),
        ));
    }

    frame.render_widget(Paragraph::new(Line::from(filter_spans)), filter_area);
    frame.render_widget(
        Paragraph::new(right_line).alignment(Alignment::Right),
        right_area,
    );
}

fn render_sidebar(
    frame: &mut Frame<'_>,
    area: Rect,
    view: &LibraryView<'_>,
    layout: &mut LayoutRegions,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }

    layout.sidebar_pane = area;

    let palette = view.palette;
    let is_focused = matches!(view.focus, FocusPane::Sidebar);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .padding(Padding::horizontal(1))
        .title(Line::styled(
            " Collections ",
            Style::default()
                .fg(if is_focused {
                    palette.accent
                } else {
                    palette.muted
                })
                .add_modifier(Modifier::BOLD),
        ))
        .border_style(Style::default().fg(if is_focused {
            palette.accent
        } else {
            palette.border
        }));

    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let width = inner.width as usize;

    let show_overview = inner.height >= 14;
    let show_logout_divider = inner.height >= 9;
    let logout_h = if show_logout_divider { 2 } else { 1 };
    let lists_h = (LibraryStatus::ALL.len() as u16).min(inner.height.saturating_sub(logout_h));

    let [lists_area, middle_area, logout_area] = Layout::vertical([
        Constraint::Length(lists_h),
        Constraint::Min(0),
        Constraint::Length(logout_h),
    ])
    .areas(inner);

    layout.sidebar_lists = lists_area;

    const MARKER_HOTKEY_SPACE_WIDTH: usize = 3;
    let mut list_items = Vec::with_capacity(LibraryStatus::ALL.len());
    let mut visual_selected = None;

    for (idx, status) in LibraryStatus::ALL.into_iter().enumerate() {
        let is_cursor = is_focused && idx == view.sidebar_index;
        if is_cursor {
            visual_selected = Some(idx);
        }

        let is_active = status == view.active_status;
        let hotkey = status.index() + 1;
        let count_str = view.counts[status.index()].to_string();
        let marker = if is_active { "▌" } else { " " };
        let label = status.label_for(view.media_type);

        let prefix_width = MARKER_HOTKEY_SPACE_WIDTH + label.len();
        let pad = width.saturating_sub(prefix_width + count_str.len());

        let item = if is_cursor {
            let row_text = format!("{marker}{hotkey} {label}{}{count_str}", " ".repeat(pad));
            ListItem::new(Line::styled(
                row_text,
                Style::default()
                    .bg(palette.accent)
                    .fg(contrast_fg_on(palette.accent, palette))
                    .add_modifier(Modifier::BOLD),
            ))
        } else {
            let label_style = if is_active {
                Style::default()
                    .fg(palette.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(palette.text)
            };
            let count_style = if is_active {
                Style::default()
                    .fg(palette.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(palette.muted)
            };
            ListItem::new(Line::from(vec![
                Span::styled(
                    marker,
                    Style::default().fg(if is_active {
                        palette.accent
                    } else {
                        palette.border
                    }),
                ),
                Span::styled(format!("{hotkey} "), Style::default().fg(palette.muted)),
                Span::styled(label, label_style),
                Span::raw(" ".repeat(pad)),
                Span::styled(count_str, count_style),
            ]))
        };
        list_items.push(item);
    }

    let mut list_state = ListState::default().with_selected(visual_selected);
    frame.render_stateful_widget(List::new(list_items), lists_area, &mut list_state);

    if show_overview && middle_area.height >= 6 {
        render_sidebar_overview(frame, middle_area, view.overview, view.media_type, palette);
    }

    if logout_area.height > 0 {
        let logout_idx = SidebarItem::ALL.len().saturating_sub(1);
        let is_logout_cursor = is_focused && view.sidebar_index == logout_idx;
        let logout_style = if is_logout_cursor {
            Style::default()
                .bg(palette.error)
                .fg(contrast_fg_on(palette.error, palette))
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(palette.muted)
        };

        let mut footer_lines = Vec::with_capacity(2);
        let has_divider = show_logout_divider && logout_area.height >= 2;
        if has_divider {
            footer_lines.push(Line::styled(
                "─".repeat(width),
                Style::default().fg(palette.border),
            ));
        }
        layout.sidebar_logout = if has_divider {
            Rect::new(
                logout_area.x,
                logout_area.y.saturating_add(1),
                logout_area.width,
                1,
            )
        } else {
            Rect::new(logout_area.x, logout_area.y, logout_area.width, 1)
        };
        let logout_label = format!("  {}", SidebarItem::LogOut.label());
        let pad = width.saturating_sub(logout_label.len());
        footer_lines.push(Line::styled(
            format!("{logout_label}{}", " ".repeat(pad)),
            logout_style,
        ));
        frame.render_widget(Paragraph::new(footer_lines), logout_area);
    }
}

fn render_sidebar_overview(
    frame: &mut Frame<'_>,
    area: Rect,
    overview: LibraryOverview,
    media_type: MediaType,
    palette: ThemePalette,
) {
    let width = area.width as usize;
    if width < 10 || area.height < 6 {
        return;
    }

    let stat_row = |label: &'static str, value: String| -> Line<'static> {
        let pad = width.saturating_sub(2 + label.len() + value.len());
        Line::from(vec![
            Span::raw("  "),
            Span::styled(label, Style::default().fg(palette.muted)),
            Span::raw(" ".repeat(pad)),
            Span::styled(value, Style::default().fg(palette.text)),
        ])
    };

    let mean_text = overview
        .mean_avg_score
        .map_or_else(|| "—".to_owned(), |s| format!("{s}%"));

    let mut lines = vec![
        Line::raw(""),
        Line::styled(
            "  OVERVIEW",
            Style::default()
                .fg(palette.muted)
                .add_modifier(Modifier::BOLD),
        ),
        stat_row("Titles", overview.total_titles.to_string()),
        stat_row(
            media_type.progress_unit_plural(),
            overview.episodes_watched.to_string(),
        ),
        stat_row("Rated", overview.rated_count.to_string()),
        stat_row("Mean Score", mean_text),
    ];

    if overview.unwatched_episodes > 0 && area.height >= 7 {
        let label = "Unwatched";
        let value = overview.unwatched_episodes.to_string();
        let pad = width.saturating_sub(2 + label.len() + value.len());
        lines.push(Line::from(vec![
            Span::raw("  "),
            Span::styled(label, Style::default().fg(palette.muted)),
            Span::raw(" ".repeat(pad)),
            Span::styled(
                value,
                Style::default()
                    .fg(palette.accent)
                    .add_modifier(Modifier::BOLD),
            ),
        ]));
    }

    frame.render_widget(Paragraph::new(lines), area);
}

/// Borderless one-row collection tabs for compact (tiling) layouts.
///
/// Degrades through progressively denser variants so every list stays visible
/// for as long as possible instead of being clipped mid-word:
/// full labels + counts -> short labels + counts -> short labels -> active only.
fn render_tab_strip(
    frame: &mut Frame<'_>,
    area: Rect,
    view: &LibraryView<'_>,
    layout: &mut LayoutRegions,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let palette = view.palette;
    let block = Block::default()
        .padding(Padding::horizontal(1))
        .style(Style::default().bg(palette.background));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 {
        return;
    }

    let is_focused = matches!(view.focus, FocusPane::Sidebar);
    let logout_idx = SidebarItem::ALL.len() - 1;
    let show_logout = is_focused;

    let tab_text = |status: LibraryStatus, level: u8| -> String {
        let is_active = status == view.active_status;
        let count = view.counts[status.index()];
        match level {
            0 => format!("{} {count}", status.label_for(view.media_type)),
            1 if is_active => format!("{} {count}", status.label_for(view.media_type)),
            1 => format!("{} {count}", compact_status_label(status, view.media_type)),
            _ if is_active => status.label_for(view.media_type).to_owned(),
            _ => compact_status_label(status, view.media_type).to_owned(),
        }
    };

    let budget = inner.width as usize;
    let logout_w = if show_logout { 2 + "Sign Out".len() } else { 0 };
    let mut level = 0u8;
    while level < 3 {
        let total: usize = LibraryStatus::ALL
            .iter()
            .map(|&s| tab_text(s, level).chars().count())
            .sum::<usize>()
            + 2 * (LibraryStatus::ALL.len() - 1)
            + logout_w;
        if total <= budget {
            break;
        }
        level += 1;
    }

    let cursor_style = Style::default()
        .bg(palette.accent)
        .fg(contrast_fg_on(palette.accent, palette))
        .add_modifier(Modifier::BOLD);
    let active_style = Style::default()
        .fg(palette.accent)
        .add_modifier(Modifier::BOLD);
    let idle_style = Style::default().fg(palette.muted);

    let mut spans = Vec::with_capacity(16);
    let mut x = inner.x;
    let max_x = inner.x.saturating_add(inner.width);
    let mut tab_slot = 0usize;

    for (idx, status) in LibraryStatus::ALL.into_iter().enumerate() {
        let is_active = status == view.active_status;
        let is_cursor = is_focused && idx == view.sidebar_index;
        if level >= 3 && !is_active && !is_cursor {
            continue;
        }
        if !spans.is_empty() {
            spans.push(Span::raw("  "));
            x = x.saturating_add(2);
        }
        let style = if is_cursor {
            cursor_style
        } else if is_active {
            active_style
        } else {
            idle_style
        };
        let label = tab_text(status, level.min(2));
        let label_w = u16::try_from(label.chars().count()).unwrap_or(u16::MAX);
        if tab_slot < layout.compact_tabs.len() {
            let clipped_w = label_w.min(max_x.saturating_sub(x));
            if clipped_w > 0 {
                layout.compact_tabs[tab_slot] = Some((
                    Rect::new(x, inner.y, clipped_w, 1),
                    SidebarItem::Status(status),
                ));
            }
            tab_slot += 1;
        }
        x = x.saturating_add(label_w);
        spans.push(Span::styled(label, style));
    }
    if level >= 3 {
        spans.push(Span::styled("  1-6", idle_style));
        x = x.saturating_add(5);
    }
    if show_logout {
        let style = if view.sidebar_index == logout_idx {
            Style::default()
                .bg(palette.error)
                .fg(contrast_fg_on(palette.error, palette))
                .add_modifier(Modifier::BOLD)
        } else {
            idle_style
        };
        spans.push(Span::raw("  "));
        x = x.saturating_add(2);
        let logout_w = "Sign Out".len() as u16;
        if tab_slot < layout.compact_tabs.len() {
            let clipped_w = logout_w.min(max_x.saturating_sub(x));
            if clipped_w > 0 {
                layout.compact_tabs[tab_slot] =
                    Some((Rect::new(x, inner.y, clipped_w, 1), SidebarItem::LogOut));
            }
        }
        spans.push(Span::styled("Sign Out", style));
    }

    frame.render_widget(Paragraph::new(Line::from(spans)), inner);
}

const fn compact_status_label(status: LibraryStatus, media_type: MediaType) -> &'static str {
    match (status, media_type) {
        (LibraryStatus::Watching, MediaType::Anime) => "Watch",
        (LibraryStatus::Watching, MediaType::Manga) => "Read",
        (LibraryStatus::Planning, _) => "Plan",
        (LibraryStatus::Completed, _) => "Comp",
        (LibraryStatus::Dropped, _) => "Drop",
        (LibraryStatus::Paused, _) => "Paus",
        (LibraryStatus::Repeating, _) => "Rep",
    }
}

#[derive(Clone, Copy)]
enum TableLayoutMode {
    WideWithList,
    Wide,
    Medium,
    Compact,
}

fn render_anime_table(
    frame: &mut Frame<'_>,
    area: Rect,
    view: &LibraryView<'_>,
    table_offset: &mut usize,
    layout: &mut LayoutRegions,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }

    let palette = view.palette;
    let is_focused = matches!(view.focus, FocusPane::Table);
    let show_all_lists = matches!(view.filter_scope, FilterScope::AllLists);
    let count = view.visible_items.len();

    let title = if show_all_lists {
        format!(" All Lists • {count} ")
    } else {
        format!(
            " {} • {count} ",
            view.active_status.label_for(view.media_type)
        )
    };

    let mut block = Block::bordered()
        .border_type(BorderType::Rounded)
        .padding(Padding::horizontal(1))
        .title(Line::styled(
            title,
            Style::default()
                .fg(if is_focused {
                    palette.accent
                } else {
                    palette.muted
                })
                .add_modifier(Modifier::BOLD),
        ))
        .border_style(Style::default().fg(if is_focused {
            palette.accent
        } else {
            palette.border
        }));

    if area.width >= 44 {
        let sort_badge = format!(
            " Sort: {} {} ",
            view.sort_field.short_label(),
            view.sort_direction.arrow()
        );
        block = block.title_top(
            Line::styled(sort_badge, Style::default().fg(palette.muted))
                .alignment(Alignment::Right),
        );
    }

    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    if view.visible_items.is_empty() {
        let trimmed = view.filter_query.trim();
        let msg = if trimmed.is_empty() {
            Cow::Borrowed(match view.media_type {
                MediaType::Anime => "No anime in this list",
                MediaType::Manga => "No manga in this list",
            })
        } else {
            Cow::Owned(format!("No matches for '{trimmed}'"))
        };
        let v_pad = inner.height / 2;
        let msg_area = Rect::new(inner.x, inner.y.saturating_add(v_pad), inner.width, 1);
        frame.render_widget(
            Paragraph::new(Line::styled(msg, Style::default().fg(palette.muted)))
                .alignment(Alignment::Center),
            msg_area,
        );
        return;
    }

    let mode = if inner.width >= 76 && show_all_lists {
        TableLayoutMode::WideWithList
    } else if inner.width >= 68 {
        TableLayoutMode::Wide
    } else if inner.width >= 54 {
        TableLayoutMode::Medium
    } else {
        TableLayoutMode::Compact
    };

    let header_style = Style::default()
        .fg(palette.muted)
        .add_modifier(Modifier::BOLD);

    let release_col_header = match view.media_type {
        MediaType::Anime => "Airing",
        MediaType::Manga => "Status",
    };
    let (header, widths): (Row<'_>, Vec<Constraint>) = match mode {
        TableLayoutMode::WideWithList => (
            Row::new([
                "Title",
                "List",
                "Progress",
                "Rate",
                "Avg",
                release_col_header,
            ])
            .style(header_style),
            vec![
                Constraint::Min(20),
                Constraint::Length(10),
                Constraint::Length(12),
                Constraint::Length(5),
                Constraint::Length(5),
                Constraint::Length(14),
            ],
        ),
        TableLayoutMode::Wide => (
            Row::new(["Title", "Progress", "Rate", "Avg", release_col_header]).style(header_style),
            vec![
                Constraint::Min(22),
                Constraint::Length(12),
                Constraint::Length(5),
                Constraint::Length(5),
                Constraint::Length(16),
            ],
        ),
        TableLayoutMode::Medium => (
            Row::new(["Title", "Progress", "Rate", "Avg"]).style(header_style),
            vec![
                Constraint::Min(14),
                Constraint::Length(12),
                Constraint::Length(5),
                Constraint::Length(5),
            ],
        ),
        TableLayoutMode::Compact => (
            Row::new(["Title", "Progress", "Rate"]).style(header_style),
            vec![
                Constraint::Min(10),
                Constraint::Length(11),
                Constraint::Length(5),
            ],
        ),
    };

    let total = view.visible_items.len();
    let selected = view.table_selected.min(total.saturating_sub(1));
    let viewport_rows = usize::from(inner.height.saturating_sub(1));
    if viewport_rows > 0 {
        layout.table_rows_area = Rect::new(
            inner.x,
            inner.y.saturating_add(1),
            inner.width,
            inner.height.saturating_sub(1),
        );
    }
    let window_start = if viewport_rows == 0 || total <= viewport_rows {
        0
    } else {
        // Keep `scrolloff` context rows visible above and below cursor
        let scrolloff = 2usize.min(viewport_rows.saturating_sub(1) / 2);
        let min_off = selected
            .saturating_add(scrolloff + 1)
            .saturating_sub(viewport_rows);
        let max_off = selected.saturating_sub(scrolloff);
        (*table_offset)
            .clamp(min_off, max_off)
            .min(total - viewport_rows)
    };
    let window_end = (window_start + viewport_rows).min(total);

    let show_status_suffix = show_all_lists && !matches!(mode, TableLayoutMode::WideWithList);
    let transparent_theme = palette.background == Color::Reset || palette.surface == Color::Reset;
    let mut rows = Vec::with_capacity(window_end.saturating_sub(window_start));
    for abs_idx in window_start..window_end {
        let Some((item, title_indices)) = view.visible_items.get(abs_idx) else {
            continue;
        };
        let is_selected = abs_idx == selected;
        let is_selected_focused = is_focused && is_selected;
        let is_selected_transparent = is_selected && transparent_theme;
        let title_cell = build_title_cell(
            item,
            title_indices,
            show_status_suffix,
            is_selected,
            is_selected_focused,
            is_selected_transparent,
            palette,
        );
        let behind = item.episodes_behind(view.now_unix);
        let progress = Cell::from(format_table_progress(item));
        let rating_cell = rating_cell(item.entry.score, view.score_format, palette);

        let row = match mode {
            TableLayoutMode::WideWithList => {
                let airing = airing_cell(item, behind, is_selected_focused, palette);
                let avg = format_avg_score(item.average_score);
                Row::new([
                    title_cell,
                    Cell::from(item.entry.status.label())
                        .style(Style::default().fg(palette.secondary)),
                    progress,
                    rating_cell,
                    Cell::from(avg),
                    airing,
                ])
            }
            TableLayoutMode::Wide => {
                let airing = airing_cell(item, behind, is_selected_focused, palette);
                let avg = format_avg_score(item.average_score);
                Row::new([title_cell, progress, rating_cell, Cell::from(avg), airing])
            }
            TableLayoutMode::Medium => {
                let avg = format_avg_score(item.average_score);
                Row::new([title_cell, progress, rating_cell, Cell::from(avg)])
            }
            TableLayoutMode::Compact => Row::new([title_cell, progress, rating_cell]),
        };
        rows.push(row);
    }

    let mut table_state = TableState::default()
        .with_selected((viewport_rows > 0).then(|| selected - window_start))
        .with_offset(0);

    let highlight_style = if is_focused {
        Style::default()
            .bg(palette.accent)
            .fg(contrast_fg_on(palette.accent, palette))
            .add_modifier(Modifier::BOLD)
    } else {
        unfocused_highlight_style(palette)
    };

    let col_spacing = if matches!(mode, TableLayoutMode::Compact) {
        1
    } else {
        2
    };
    let table = Table::new(rows, widths)
        .header(header)
        .column_spacing(col_spacing)
        .row_highlight_style(highlight_style)
        .highlight_symbol("▌ ");

    frame.render_stateful_widget(table, inner, &mut table_state);
    *table_offset = window_start;
}

fn build_title_cell<'a>(
    item: &'a AnimeItem,
    title_indices: &[u32],
    show_status_suffix: bool,
    is_selected: bool,
    is_selected_focused: bool,
    is_selected_transparent: bool,
    palette: ThemePalette,
) -> Cell<'a> {
    if title_indices.is_empty() {
        let title_cell: Cow<'_, str> = if show_status_suffix {
            Cow::Owned(format!("{} [{}]", item.title, item.entry.status.label()))
        } else {
            Cow::Borrowed(item.title.as_str())
        };
        return Cell::from(title_cell);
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

    let mut spans: Vec<Span<'a>> = Vec::with_capacity(title_indices.len().min(8) * 2 + 2);
    let mut hl_pos = 0usize;
    let mut run_start_byte = 0usize;
    let mut run_is_hl: Option<bool> = None;

    for (char_idx, (byte_idx, _)) in item.title.char_indices().enumerate() {
        while hl_pos < title_indices.len() && (title_indices[hl_pos] as usize) < char_idx {
            hl_pos += 1;
        }
        let is_hl = hl_pos < title_indices.len() && (title_indices[hl_pos] as usize) == char_idx;
        match run_is_hl {
            None => {
                run_is_hl = Some(is_hl);
                run_start_byte = byte_idx;
            }
            Some(prev_hl) if prev_hl != is_hl => {
                let slice = &item.title[run_start_byte..byte_idx];
                if prev_hl {
                    spans.push(Span::styled(slice, hl_style));
                } else {
                    spans.push(Span::raw(slice));
                }
                run_start_byte = byte_idx;
                run_is_hl = Some(is_hl);
            }
            Some(_) => {}
        }
    }
    if let Some(last_hl) = run_is_hl {
        let slice = &item.title[run_start_byte..];
        if last_hl {
            spans.push(Span::styled(slice, hl_style));
        } else {
            spans.push(Span::raw(slice));
        }
    }

    if show_status_suffix {
        spans.push(Span::raw(format!(" [{}]", item.entry.status.label())));
    }

    Cell::from(Line::from(spans))
}

fn format_table_progress(item: &AnimeItem) -> String {
    match item.episodes {
        Some(total) => format!("{} / {total}", item.entry.progress),
        None => format!("{} / ?", item.entry.progress),
    }
}

fn airing_cell<'a>(
    item: &AnimeItem,
    behind: Option<NonZeroU32>,
    is_selected_focused: bool,
    palette: ThemePalette,
) -> Cell<'a> {
    if let Some(unwatched) = behind {
        let label = if unwatched.get() == 1 {
            Cow::Borrowed("1 ep behind")
        } else {
            Cow::Owned(format!("{unwatched} eps behind"))
        };
        let style = if is_selected_focused {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(palette.accent)
                .add_modifier(Modifier::BOLD)
        };
        return Cell::from(label).style(style);
    }

    let style = if is_selected_focused {
        Style::default()
    } else if item.is_releasing() {
        Style::default().fg(palette.secondary)
    } else {
        Style::default().fg(palette.muted)
    };
    Cell::from(item.release_status_display()).style(style)
}

fn rating_cell<'a>(
    score: Option<ScoreRaw>,
    format: ScoreFormat,
    palette: ThemePalette,
) -> Cell<'a> {
    let Some(raw) = score else {
        return Cell::from("·").style(Style::default().fg(palette.muted));
    };
    let color = match raw.get() {
        73..=100 => palette.success,
        48..=72 => palette.warning,
        _ => palette.error,
    };
    Cell::from(format.format_table(Some(raw))).style(Style::default().fg(color))
}

fn format_avg_score(avg: Option<u8>) -> Cow<'static, str> {
    match avg {
        Some(score) => Cow::Owned(format!("{score}%")),
        None => Cow::Borrowed("—"),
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
    let title = if is_focused && area.width >= 32 {
        " Spotlight (j/k: Scroll) "
    } else {
        " Spotlight "
    };

    let block = Block::bordered()
        .border_type(BorderType::Rounded)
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
        .map(|alt| Line::styled(alt, Style::default().fg(palette.muted)));

    let progress_text = match media_type {
        MediaType::Anime => item.progress_display(),
        MediaType::Manga => item.progress_display().replacen("Ep ", "Ch ", 1),
    };
    let release_status = item.release_status_display();
    let avg_score = format_avg_score(item.average_score);
    let compact_info = area.width < 46;
    let sep = if compact_info { " · " } else { "  ·  " };

    let mut stats_spans = Vec::with_capacity(9);
    stats_spans.push(Span::styled(
        progress_text.as_str(),
        Style::default()
            .fg(palette.text)
            .add_modifier(Modifier::BOLD),
    ));
    stats_spans.push(Span::styled(sep, Style::default().fg(palette.border)));
    stats_spans.push(Span::styled(
        release_status.as_ref(),
        Style::default().fg(palette.secondary),
    ));
    if item.is_releasing()
        && let Some(next) = item.next_airing
        && let Some(countdown) = next.countdown_display(now_unix)
    {
        stats_spans.push(Span::styled(sep, Style::default().fg(palette.border)));
        stats_spans.push(Span::styled(
            format!("Ep {} in {countdown}", next.episode),
            Style::default().fg(palette.muted),
        ));
    }
    if !compact_info || area.width >= 34 {
        stats_spans.push(Span::styled(sep, Style::default().fg(palette.border)));
        let avg_label = if compact_info {
            avg_score.into_owned()
        } else {
            format!("{avg_score} avg")
        };
        stats_spans.push(Span::styled(avg_label, Style::default().fg(palette.muted)));
    }
    if item.notes.is_some() && (!compact_info || area.width >= 38) {
        stats_spans.push(Span::styled(sep, Style::default().fg(palette.border)));
        stats_spans.push(Span::styled("n Note", Style::default().fg(palette.muted)));
    }
    let stats_line = Line::from(stats_spans);

    let genres_text = if item.genres.is_empty() {
        "No genres listed".to_owned()
    } else {
        item.genres
            .iter()
            .take(5)
            .cloned()
            .collect::<Vec<_>>()
            .join(" · ")
    };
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
            Span::styled("v", web_key_style),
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
            Span::styled("v", web_key_style),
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
            Span::styled("v", web_key_style),
            Span::styled(" Web", web_lbl_style),
        ])
    };

    if area.height >= 8 {
        let alt_rows = u16::from(alt_line.is_some());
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
        frame.render_widget(Paragraph::new(title_line), title_area);
        if let Some(alt) = alt_line {
            frame.render_widget(Paragraph::new(alt), alt_area);
        }
        frame.render_widget(Paragraph::new(stats_line), stats_area);
        frame.render_widget(Paragraph::new(genre_line), genres_area);
        frame.render_widget(Paragraph::new(controls_line), ctrl_area);
        render_description(
            frame,
            desc_area,
            &item.description_text,
            item.notes.as_deref(),
            palette,
            spotlight_accent,
            description_scroll,
        );
    } else if area.height >= 4 {
        let [title_area, stats_area, ctrl_area, desc_area] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(0),
        ])
        .areas(area);

        frame.render_widget(Paragraph::new(title_line), title_area);
        frame.render_widget(Paragraph::new(stats_line), stats_area);
        frame.render_widget(Paragraph::new(controls_line), ctrl_area);
        if desc_area.height > 0 {
            render_description(
                frame,
                desc_area,
                &item.description_text,
                item.notes.as_deref(),
                palette,
                spotlight_accent,
                description_scroll,
            );
        }
    } else {
        let [title_area, stats_area] =
            Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);
        frame.render_widget(Paragraph::new(title_line), title_area);
        if stats_area.height > 0 {
            frame.render_widget(Paragraph::new(stats_line), stats_area);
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
    proto: Option<&'a mut StatefulProtocol>,
    is_loading: bool,
    last_cover_area: &'a mut Rect,
    pending_reencode: &'a mut Option<(MediaId, Rect)>,
}

fn render_cover_slot(frame: &mut Frame<'_>, slot: CoverSlot<'_>) {
    if slot.cover_area.width == 0 || slot.cover_area.height == 0 {
        return;
    }

    *slot.last_cover_area = slot.cover_area;

    match slot.proto {
        Some(proto) => {
            if proto
                .needs_resize(&COVER_RESIZE, slot.cover_area.into())
                .is_some()
            {
                *slot.pending_reencode = Some((slot.media_id, slot.cover_area));
                render_cover_placeholder(frame, slot.cover_area, "Sizing...", slot.palette);
            } else {
                frame.render_stateful_widget(
                    StatefulImage::default().resize(COVER_RESIZE),
                    slot.cover_area,
                    proto,
                );
            }
        }
        None => {
            let label = if slot.is_loading {
                "Loading..."
            } else {
                "No Cover"
            };
            render_cover_placeholder(frame, slot.cover_area, label, slot.palette);
        }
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

fn render_footer(frame: &mut Frame<'_>, area: Rect, view: &LibraryView<'_>) {
    if area.width == 0 || area.height == 0 {
        return;
    }

    let palette = view.palette;
    let bar_bg = palette.background;

    if let Some((message, level)) = view.toast {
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
        let hint: Cow<'static, str> = if view.filter_active {
            if area.width >= 64 {
                Cow::Borrowed(FILTER_FOOTER_HINT)
            } else {
                Cow::Borrowed("Search: Type  Ctrl+A Scope  Enter/Esc")
            }
        } else {
            let unit = view.media_type.progress_unit_short();
            let other_media = view.media_type.toggle().label();
            match view.focus {
                FocusPane::Sidebar => {
                    if area.width >= 82 {
                        Cow::Borrowed(SIDEBAR_FOOTER_HINT)
                    } else if area.width >= 48 {
                        Cow::Borrowed("h/l Tab  Enter Open  1-6 List  ? Help  q Quit")
                    } else {
                        Cow::Borrowed("h/l Tab  Enter  1-6  ? Help  q Quit")
                    }
                }
                FocusPane::Table => {
                    if area.width >= 100 {
                        Cow::Owned(format!(
                            "1-6 List   m {other_media}   s Sort   j/k Move   +/- {unit}   a Move   n Note   v Web   V Copy   R Sync   ? Help   q Quit"
                        ))
                    } else if area.width >= 90 {
                        Cow::Borrowed(TABLE_FOOTER_HINT)
                    } else if area.width >= 60 {
                        Cow::Owned(format!(
                            "1-6 List  s Sort  +/- {unit}  a Move  n Note  ? Help  q Quit"
                        ))
                    } else if area.width >= 50 {
                        Cow::Owned(format!(
                            "1-6 List  +/- {unit}  a Move  n Note  ? Help  q Quit"
                        ))
                    } else {
                        Cow::Borrowed("1-6  +/-  a  n  s  ? Help  q Quit")
                    }
                }
                FocusPane::Details => {
                    if area.width >= 80 {
                        Cow::Borrowed(DETAILS_FOOTER_HINT)
                    } else if area.width >= 52 {
                        Cow::Owned(format!(
                            "j/k Scroll  +/- {unit}  a Move  n Note  ? Help  q Quit"
                        ))
                    } else {
                        Cow::Borrowed("j/k Scroll  +/-  a  n  Tab  q Quit")
                    }
                }
            }
        };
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

struct ModalContext<'a> {
    status: Option<LibraryStatus>,
    score: Option<ScoreRaw>,
    score_format: ScoreFormat,
    score_pref: ScoreFormatPreference,
    api_score_format: Option<ScoreFormat>,
    theme_name: &'a str,
    rating_input: &'a str,
    rating_input_error: Option<&'a str>,
    notes_input: &'a str,
    selected_title: Option<&'a str>,
    sort_field: SortField,
    sort_direction: SortDirection,
    adaptive_cover_accent: bool,
    media_type: MediaType,
}

fn render_modal(
    frame: &mut Frame<'_>,
    root: Rect,
    modal: &ActiveModal,
    palette: ThemePalette,
    ctx: &ModalContext<'_>,
    layout: &mut LayoutRegions,
) {
    if root.width == 0 || root.height == 0 {
        return;
    }

    match modal {
        ActiveModal::None => {}
        ActiveModal::StatusPicker { selected } => {
            render_status_picker_modal(
                frame,
                root,
                *selected,
                palette,
                ctx.status,
                ctx.media_type,
                layout,
            );
        }
        ActiveModal::RatingPicker { selected } => {
            render_rating_picker_modal(frame, root, *selected, palette, ctx, layout);
        }
        ActiveModal::SortPicker { selected } => {
            render_sort_picker_modal(frame, root, *selected, palette, ctx, layout);
        }
        ActiveModal::NotesEditor => {
            render_notes_editor_modal(frame, root, palette, ctx, layout);
        }
        ActiveModal::Help => {
            render_help_modal(frame, root, palette, ctx, layout);
        }
    }
}

fn render_sort_picker_modal(
    frame: &mut Frame<'_>,
    root: Rect,
    selected: usize,
    palette: ThemePalette,
    ctx: &ModalContext<'_>,
    layout: &mut LayoutRegions,
) {
    let popup = centered_rect(root, 42, 11);
    layout.modal_popup = popup;
    frame.render_widget(Clear, popup);

    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .padding(Padding::horizontal(1))
        .title(Line::styled(
            " Sort By ",
            Style::default()
                .fg(palette.accent)
                .add_modifier(Modifier::BOLD),
        ))
        .border_style(Style::default().fg(palette.accent))
        .style(Style::default().bg(palette.surface).fg(palette.text));

    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let [list_area, hint_area] = if inner.height >= 7 {
        Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(inner)
    } else {
        [inner, Rect::default()]
    };
    layout.modal_list_area = list_area;

    let selected_idx = selected.min(SortField::ALL.len().saturating_sub(1));
    let items: Vec<ListItem<'_>> = SortField::ALL
        .into_iter()
        .enumerate()
        .map(|(idx, field)| {
            let is_sel = idx == selected_idx;
            let is_cur = field == ctx.sort_field;
            let label = if is_cur {
                format!("{}  ({})", field.label(), ctx.sort_direction.arrow())
            } else {
                field.label().to_owned()
            };
            modal_option_item(&label, is_sel, is_cur, palette)
        })
        .collect();

    let mut list_state = ListState::default().with_selected(Some(selected_idx));
    frame.render_stateful_widget(List::new(items), list_area, &mut list_state);

    if hint_area.height > 0 {
        frame.render_widget(
            Paragraph::new(Line::styled(
                "j/k Move  Enter Apply  r Flip  Esc",
                Style::default().fg(palette.muted),
            ))
            .alignment(Alignment::Center),
            hint_area,
        );
    }
}

fn render_status_picker_modal(
    frame: &mut Frame<'_>,
    root: Rect,
    selected: usize,
    palette: ThemePalette,
    current_status: Option<LibraryStatus>,
    media_type: MediaType,
    layout: &mut LayoutRegions,
) {
    let popup = centered_rect(root, 40, 12);
    layout.modal_popup = popup;
    frame.render_widget(Clear, popup);

    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .padding(Padding::horizontal(1))
        .title(Line::styled(
            " Move to Collection ",
            Style::default()
                .fg(palette.accent)
                .add_modifier(Modifier::BOLD),
        ))
        .border_style(Style::default().fg(palette.accent))
        .style(Style::default().bg(palette.surface).fg(palette.text));

    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let [list_area, hint_area] = if inner.height >= 9 {
        Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(inner)
    } else {
        [inner, Rect::default()]
    };
    layout.modal_list_area = list_area;

    let selected_idx = selected.min(6);
    let mut items = Vec::with_capacity(7);
    for (idx, status) in LibraryStatus::ALL.into_iter().enumerate() {
        let is_sel = idx == selected_idx;
        let is_cur = current_status == Some(status);
        items.push(modal_option_item(
            status.label_for(media_type),
            is_sel,
            is_cur,
            palette,
        ));
    }

    let remove_sel = selected_idx == 6;
    let remove_text = if remove_sel {
        "▌ Remove from Library"
    } else {
        "  Remove from Library"
    };
    let remove_style = if remove_sel {
        Style::default()
            .bg(palette.error)
            .fg(contrast_fg_on(palette.error, palette))
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(palette.error)
    };
    items.push(ListItem::new(Line::styled(remove_text, remove_style)));

    let mut list_state = ListState::default().with_selected(Some(selected_idx));
    frame.render_stateful_widget(List::new(items), list_area, &mut list_state);

    if hint_area.height > 0 {
        frame.render_widget(
            Paragraph::new(Line::styled(
                "j/k Move   Enter Apply   Esc Cancel",
                Style::default().fg(palette.muted),
            ))
            .alignment(Alignment::Center),
            hint_area,
        );
    }
}

fn modal_option_item<'a>(
    label: &str,
    is_sel: bool,
    is_cur: bool,
    palette: ThemePalette,
) -> ListItem<'a> {
    let prefix = if is_sel { "▌ " } else { "  " };
    let suffix = if is_cur { " ✓" } else { "" };
    let text = format!("{prefix}{label}{suffix}");
    let style = if is_sel {
        Style::default()
            .bg(palette.accent)
            .fg(contrast_fg_on(palette.accent, palette))
            .add_modifier(Modifier::BOLD)
    } else if is_cur {
        Style::default()
            .fg(palette.accent)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(palette.text)
    };
    ListItem::new(Line::styled(text, style))
}

fn render_rating_picker_modal(
    frame: &mut Frame<'_>,
    root: Rect,
    selected: usize,
    palette: ThemePalette,
    ctx: &ModalContext<'_>,
    layout: &mut LayoutRegions,
) {
    if !ctx.score_format.uses_choice_picker() {
        render_numeric_rating_modal(frame, root, palette, ctx, layout);
        return;
    }

    let is_point5 = ctx.score_format == ScoreFormat::Point5;
    let popup_height = if is_point5 { 11 } else { 9 };
    let popup = centered_rect(root, 36, popup_height);
    layout.modal_popup = popup;
    frame.render_widget(Clear, popup);

    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .padding(Padding::horizontal(1))
        .title(Line::styled(
            " Rate Anime ",
            Style::default()
                .fg(palette.accent)
                .add_modifier(Modifier::BOLD),
        ))
        .border_style(Style::default().fg(palette.accent))
        .style(Style::default().bg(palette.surface).fg(palette.text));

    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let [list_area, hint_area] = if inner.height >= 6 {
        Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(inner)
    } else {
        [inner, Rect::default()]
    };
    layout.modal_list_area = list_area;

    let (clear_idx, mut items) = if is_point5 {
        let cur_stars = ctx.score.map(ScoreFormat::raw_to_point5);
        let selected_idx = selected.min(5);
        let list = (0..5u8)
            .map(|idx| {
                let stars = 5 - idx;
                let label = format!("{stars}★");
                modal_option_item(
                    &label,
                    usize::from(idx) == selected_idx,
                    cur_stars == Some(stars),
                    palette,
                )
            })
            .collect::<Vec<_>>();
        (5usize, list)
    } else {
        let cur_p3 = ctx.score.map(Point3Score::from_score_raw);
        let selected_idx = selected.min(3);
        let list = Point3Score::ALL
            .into_iter()
            .enumerate()
            .map(|(idx, score)| {
                modal_option_item(
                    score.label(),
                    idx == selected_idx,
                    cur_p3 == Some(score),
                    palette,
                )
            })
            .collect::<Vec<_>>();
        (3usize, list)
    };

    let selected_idx = selected.min(clear_idx);
    let clear_sel = selected_idx == clear_idx;
    let clear_text = if clear_sel {
        "▌ Clear Rating"
    } else {
        "  Clear Rating"
    };
    let clear_style = if clear_sel {
        Style::default()
            .bg(palette.warning)
            .fg(contrast_fg_on(palette.warning, palette))
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(palette.warning)
    };
    items.push(ListItem::new(Line::styled(clear_text, clear_style)));

    let mut list_state = ListState::default().with_selected(Some(selected_idx));
    frame.render_stateful_widget(List::new(items), list_area, &mut list_state);

    if hint_area.height > 0 {
        let hint = if is_point5 {
            "j/k Move  1-5 Pick  c Clear  Esc"
        } else {
            "j/k Move  Enter Apply  c Clear  Esc"
        };
        frame.render_widget(
            Paragraph::new(Line::styled(hint, Style::default().fg(palette.muted)))
                .alignment(Alignment::Center),
            hint_area,
        );
    }
}

fn render_numeric_rating_modal(
    frame: &mut Frame<'_>,
    root: Rect,
    palette: ThemePalette,
    ctx: &ModalContext<'_>,
    layout: &mut LayoutRegions,
) {
    let popup = centered_rect(root, 44, 9);
    layout.modal_popup = popup;
    frame.render_widget(Clear, popup);

    let title = format!(" Rate Anime ({}) ", ctx.score_format.short_label());
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .padding(Padding::horizontal(1))
        .title(Line::styled(
            title,
            Style::default()
                .fg(palette.accent)
                .add_modifier(Modifier::BOLD),
        ))
        .border_style(Style::default().fg(palette.accent))
        .style(Style::default().bg(palette.surface).fg(palette.text));

    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let range_prompt = match ctx.score_format {
        ScoreFormat::Point10Decimal => "Enter score (0.0 – 10.0), or leave empty to clear",
        ScoreFormat::Point10 => "Enter score (0 – 10), or leave empty to clear",
        ScoreFormat::Point100 => "Enter score (0 – 100), or leave empty to clear",
        ScoreFormat::Point5 | ScoreFormat::Point3 => "",
    };

    let [prompt_area, input_area, status_area, hint_area] = if inner.height >= 6 {
        Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(3),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .areas(inner)
    } else {
        [inner, Rect::default(), Rect::default(), Rect::default()]
    };

    frame.render_widget(
        Paragraph::new(Line::styled(
            range_prompt,
            Style::default().fg(palette.muted),
        )),
        prompt_area,
    );

    if input_area.height > 0 {
        let input_block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(palette.accent));
        let display = if ctx.rating_input.is_empty() {
            Line::from(Span::styled(
                "unrated ▏",
                Style::default().fg(palette.muted),
            ))
        } else {
            Line::from(Span::styled(
                format!("{}▏", ctx.rating_input),
                Style::default()
                    .fg(palette.text)
                    .add_modifier(Modifier::BOLD),
            ))
        };
        frame.render_widget(Paragraph::new(display).block(input_block), input_area);
    }

    if status_area.height > 0 {
        if let Some(err) = ctx.rating_input_error {
            frame.render_widget(
                Paragraph::new(Line::styled(err, Style::default().fg(palette.error))),
                status_area,
            );
        } else {
            let current_line = ctx
                .score
                .map(|_| format!("Current: {}", ctx.score_format.format_badge(ctx.score)))
                .unwrap_or_else(|| "Current: unrated".to_owned());
            frame.render_widget(
                Paragraph::new(Line::styled(
                    current_line,
                    Style::default().fg(palette.muted),
                )),
                status_area,
            );
        }
    }

    if hint_area.height > 0 {
        frame.render_widget(
            Paragraph::new(Line::styled(
                "Type / ↑↓ Step   Enter Save   c Clear   Esc",
                Style::default().fg(palette.muted),
            ))
            .alignment(Alignment::Center),
            hint_area,
        );
    }
}

fn render_notes_editor_modal(
    frame: &mut Frame<'_>,
    root: Rect,
    palette: ThemePalette,
    ctx: &ModalContext<'_>,
    layout: &mut LayoutRegions,
) {
    let popup = centered_rect(root, 66, 14);
    layout.modal_popup = popup;
    frame.render_widget(Clear, popup);

    let title_text = match ctx.selected_title {
        Some(title) => {
            let max_chars = usize::from(popup.width).saturating_sub(14);
            let truncated = if title.chars().count() > max_chars && max_chars > 1 {
                let mut s: String = title.chars().take(max_chars - 1).collect();
                s.push('…');
                s
            } else {
                title.to_owned()
            };
            format!(" Note · {truncated} ")
        }
        None => " Note ".to_owned(),
    };

    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .padding(Padding::horizontal(1))
        .title(Line::styled(
            title_text,
            Style::default()
                .fg(palette.accent)
                .add_modifier(Modifier::BOLD),
        ))
        .border_style(Style::default().fg(palette.accent))
        .style(Style::default().bg(palette.surface).fg(palette.text));

    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let [input_area, meta_area, hint_area] = if inner.height >= 4 {
        Layout::vertical([
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(inner)
    } else if inner.height >= 2 {
        let [top, bottom] =
            Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(inner);
        [top, Rect::default(), bottom]
    } else {
        [inner, Rect::default(), Rect::default()]
    };

    let cursor = Span::styled("▏", Style::default().fg(palette.accent));
    let lines: Vec<Line<'_>> = if ctx.notes_input.is_empty() {
        vec![Line::from(vec![
            cursor,
            Span::styled(
                "Write a personal note for AniList...",
                Style::default().fg(palette.muted),
            ),
        ])]
    } else {
        let raw_lines: Vec<&str> = ctx.notes_input.split('\n').collect();
        let last_idx = raw_lines.len().saturating_sub(1);
        raw_lines
            .into_iter()
            .enumerate()
            .map(|(idx, segment)| {
                let mut spans = vec![Span::styled(segment, Style::default().fg(palette.text))];
                if idx == last_idx {
                    spans.push(cursor.clone());
                }
                Line::from(spans)
            })
            .collect()
    };

    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), input_area);

    if meta_area.height > 0 {
        let char_count = ctx.notes_input.chars().count();
        let label = if char_count == 1 {
            "1 char".to_owned()
        } else {
            format!("{char_count} chars")
        };
        frame.render_widget(
            Paragraph::new(Line::styled(label, Style::default().fg(palette.muted))),
            meta_area,
        );
    }

    if hint_area.height > 0 {
        let hint = if hint_area.width >= 60 {
            "Enter Save   Shift+Enter Newline   Ctrl+D Clear   Esc Cancel"
        } else {
            "Enter Save  Ctrl+D Clear  Esc"
        };
        frame.render_widget(
            Paragraph::new(Line::styled(hint, Style::default().fg(palette.muted)))
                .alignment(Alignment::Center),
            hint_area,
        );
    }
}

fn render_help_modal(
    frame: &mut Frame<'_>,
    root: Rect,
    palette: ThemePalette,
    ctx: &ModalContext<'_>,
    layout: &mut LayoutRegions,
) {
    let popup = centered_rect(root, 70, 27);
    layout.modal_popup = popup;
    frame.render_widget(Clear, popup);

    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .padding(Padding::horizontal(1))
        .title(Line::styled(
            " Help & Settings ",
            Style::default()
                .fg(palette.accent)
                .add_modifier(Modifier::BOLD),
        ))
        .border_style(Style::default().fg(palette.accent))
        .style(Style::default().bg(palette.surface).fg(palette.text));

    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let section_style = Style::default()
        .fg(palette.accent)
        .add_modifier(Modifier::BOLD);
    let key_style = Style::default()
        .fg(palette.secondary)
        .add_modifier(Modifier::BOLD);
    let desc_style = Style::default().fg(palette.text);
    let val_style = Style::default()
        .fg(palette.accent)
        .add_modifier(Modifier::BOLD);

    let help_row = |keys: &'static str, desc: &'static str| -> Line<'static> {
        Line::from(vec![
            Span::styled(format!("  {keys:<18}"), key_style),
            Span::styled(desc, desc_style),
        ])
    };

    let theme_label = ThemePalette::display_name(ctx.theme_name).to_owned();
    let rating_label = match ctx.score_pref {
        ScoreFormatPreference::Auto => {
            let detail = ctx
                .api_score_format
                .map_or("default 9.8/10", ScoreFormat::short_label);
            format!("Auto (AniList: {detail})")
        }
        ScoreFormatPreference::Override(fmt) => fmt.label().to_owned(),
    };

    let accent_label = if ctx.adaptive_cover_accent {
        "On"
    } else {
        "Off"
    };

    let lines = vec![
        Line::styled("Settings (press key to cycle)", section_style),
        Line::from(vec![
            Span::styled(format!("  {:<18}", "t"), key_style),
            Span::styled("Theme: ", desc_style),
            Span::styled(theme_label, val_style),
        ]),
        Line::from(vec![
            Span::styled(format!("  {:<18}", "s"), key_style),
            Span::styled("Rating system: ", desc_style),
            Span::styled(rating_label, val_style),
        ]),
        Line::from(vec![
            Span::styled(format!("  {:<18}", "[c]"), key_style),
            Span::styled("Adaptive Cover Accent: ", desc_style),
            Span::styled(accent_label, val_style),
        ]),
        Line::raw(""),
        Line::styled("Navigation", section_style),
        help_row("Tab, h, l", "Switch focus between workspace and lists"),
        help_row("1 - 6", "Jump to a library collection"),
        help_row("m", "Switch between Anime and Manga"),
        help_row("j, k, ↑, ↓", "Move cursor or scroll spotlight"),
        help_row("J, K, PgUp, PgDn", "Scroll anime synopsis"),
        help_row("g, G, Enter", "Jump to top or bottom, confirm"),
        help_row("Mouse", "Click to focus or select, wheel to scroll"),
        Line::styled("Search & Sync", section_style),
        help_row("/, Ctrl+A", "Local search, toggle List or All scope"),
        help_row("s, S", "Sort list, reverse sort order"),
        help_row("Esc", "Clear search, unfocus, or close modal"),
        help_row("R", "Refresh library from AniList"),
        Line::styled("Library Actions", section_style),
        help_row("+ / i and - / d", "Increment or decrement episodes"),
        help_row("a", "Move to collection or remove"),
        help_row("r", "Rate anime or clear rating"),
        help_row("n", "Add or edit personal note"),
        help_row("v / V", "Open AniList in browser, copy link"),
        help_row("?, q / Ctrl+C", "Toggle help, Quit"),
    ];

    let [body_area, hint_area] = if inner.height >= 4 {
        Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(inner)
    } else {
        [inner, Rect::default()]
    };

    if body_area.height > 1 {
        layout.help_theme_row = Rect::new(
            body_area.x,
            body_area.y.saturating_add(1),
            body_area.width,
            1,
        );
    }
    if body_area.height > 2 {
        layout.help_rating_row = Rect::new(
            body_area.x,
            body_area.y.saturating_add(2),
            body_area.width,
            1,
        );
    }
    if body_area.height > 3 {
        layout.help_accent_row = Rect::new(
            body_area.x,
            body_area.y.saturating_add(3),
            body_area.width,
            1,
        );
    }

    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), body_area);

    if hint_area.height > 0 {
        frame.render_widget(
            Paragraph::new(Line::styled(
                "t Theme   s Rating   Esc / ? Close",
                Style::default().fg(palette.muted),
            ))
            .alignment(Alignment::Center),
            hint_area,
        );
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use image::DynamicImage;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui_image::picker::Picker;

    use super::*;
    use crate::domain::LibraryEntry;

    fn buffer_to_string(backend: &TestBackend) -> String {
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
        assert!(rendered.contains("12345"));
        assert!(rendered.contains("https://anilist.co/api/v2/oauth/authorize"));
        assert!(rendered.contains("Enter / Ctrl+O to open in browser"));
        assert!(rendered.contains("••••••••••"));
        assert!(!rendered.contains("secret-tok"));
        assert!(rendered.contains("Connect & Sync Library"));
        assert!(rendered.contains("Invalid access token provided"));
        assert!(rendered.contains("Tab/↑↓ Field"));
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
        assert!(rendered.contains("Enter AniList Client ID (or set ANILIST_CLIENT_ID)"));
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
        assert!(rendered.contains("18 titles"));
        assert!(rendered.contains("@nkaet"));
        assert!(rendered.contains("Collections"));
        assert!(rendered.contains("OVERVIEW"));
        assert!(rendered.contains("1112"));
        assert!(rendered.contains("86%"));
        assert!(rendered.contains("Sign Out"));
        assert!(rendered.contains("Frieren: Beyond Journey's End"));
        assert!(rendered.contains("Sousou no Frieren"));
        assert!(rendered.contains("Ep 12 / 28"));
        assert!(rendered.contains("91% avg"));
        assert!(rendered.contains("Adventure · Drama"));
        assert!(rendered.contains("-/+ Ep"));
        assert!(rendered.contains("a Watching"));
        assert!(rendered.contains("r 9.8/10"));
        assert!(rendered.contains("9.8"));
        assert!(rendered.contains("v AniList"));
        assert!(rendered.contains("V Copy"));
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

        let empty_ctx = ModalContext {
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
                    &empty_ctx,
                    &mut LayoutRegions::default(),
                );
            })
            .unwrap();
        let status_buf = buffer_to_string(terminal.backend());
        assert!(status_buf.contains("Move to Collection"));
        assert!(status_buf.contains("Watching ✓"));
        assert!(status_buf.contains("Repeating"));
        assert!(status_buf.contains("Remove from Library"));

        let p3_ctx = ModalContext {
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
                    &p3_ctx,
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
        let decimal_ctx = ModalContext {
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
                    &decimal_ctx,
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
                    &decimal_ctx,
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
        assert!(help_buf.contains("v / V"));
        assert!(help_buf.contains("t Theme   s Rating   Esc / ? Close"));

        terminal
            .draw(|f| {
                let area = f.area();
                fill_background(f, area, palette);
                render_modal(
                    f,
                    area,
                    &ActiveModal::SortPicker { selected: 2 },
                    palette,
                    &decimal_ctx,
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
        let mut pending = None;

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
                        last_cover_area: &mut last_cover,
                        pending_reencode: &mut pending,
                    },
                );
            })
            .unwrap();
        assert_eq!(last_cover, cover_area);
        assert!(pending.is_none());
        assert!(buffer_to_string(terminal.backend()).contains("Loading..."));

        // 2. Missing placeholder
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
                        last_cover_area: &mut last_cover,
                        pending_reencode: &mut pending,
                    },
                );
            })
            .unwrap();
        assert!(buffer_to_string(terminal.backend()).contains("No Cover"));

        // 3. Unresized StatefulProtocol triggers pending_reencode + Sizing placeholder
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
                        last_cover_area: &mut last_cover,
                        pending_reencode: &mut pending,
                    },
                );
            })
            .unwrap();
        assert_eq!(pending, Some((media_id, cover_area)));
        assert!(buffer_to_string(terminal.backend()).contains("Sizing..."));

        // 4. After background resize_encode, renders StatefulImage without pending_reencode
        if let Some(target) = proto.needs_resize(&COVER_RESIZE, cover_area.into()) {
            proto.resize_encode(&COVER_RESIZE, target);
        }
        pending = None;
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
                        last_cover_area: &mut last_cover,
                        pending_reencode: &mut pending,
                    },
                );
            })
            .unwrap();
        assert!(pending.is_none());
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
                token: "abc",
                focused: &AuthField::ClientId,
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
            let modal_ctx = ModalContext {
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
                        &modal_ctx,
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
            let rect =
                measure_cover(w, h).expect("compact/short terminal should display cover art");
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
            assert!(rendered.contains("v Web"));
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
        let dismiss =
            state.handle_mouse(mouse_event(MouseEventKind::Down(MouseButton::Left), 0, 0));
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
        let off_ctx = ModalContext {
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
                    &off_ctx,
                    &mut LayoutRegions::default(),
                );
            })
            .unwrap();
        let buf = buffer_to_string(terminal.backend());
        assert!(buf.contains("[c]"));
        assert!(buf.contains("Adaptive Cover Accent: Off"));
        assert!(buf.contains("PgDn  "));
        assert!(buf.contains("- / d  "));
        assert!(buf.contains("t Theme   s Rating   Esc / ? Close"));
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
        assert!(spotlight.contains("91% avg  ·  n Note"));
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
        assert!(!without_note_buf.contains("91% avg  ·  n Note"));
        assert!(!without_note_buf.contains("✎"));

        let modal_ctx = ModalContext {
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
                    &modal_ctx,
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
}
