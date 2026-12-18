//! Modal popup rendering (search & add, sort, status, rating, notes, and help/settings).

use std::borrow::Cow;
use std::fmt::Write as _;

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, List, ListItem, ListState, Paragraph, Wrap};

use crate::app::{ActiveModal, LayoutRegions};
use crate::config::{
    NotificationProtocol, NotificationsConfig, ScoreFormatPreference, TerminalTintMode,
    ThemePalette,
};
use crate::domain::{
    LibraryStatus, MediaId, MediaType, Point3Score, ScoreFormat, ScoreRaw, SortDirection, SortField,
};
use crate::notify::resolve_protocol;

use super::{
    MediaDetailView, SPINNER_FRAMES, SearchAddView, centered_rect, compute_table_window,
    contrast_fg_on, format_popularity_compact, render_horiz_rule, render_modal_frame,
    score_micro_bar, score_tier_color, status_badge_color, truncate_chars,
};

pub(super) struct ModalContext<'a> {
    pub(super) status: Option<LibraryStatus>,
    pub(super) score: Option<ScoreRaw>,
    pub(super) score_format: ScoreFormat,
    pub(super) score_pref: ScoreFormatPreference,
    pub(super) api_score_format: Option<ScoreFormat>,
    pub(super) theme_name: &'a str,
    pub(super) rating_input: &'a str,
    pub(super) rating_input_error: Option<&'a str>,
    pub(super) notes_input: &'a str,
    pub(super) selected_title: Option<&'a str>,
    pub(super) sort_field: SortField,
    pub(super) sort_direction: SortDirection,
    pub(super) adaptive_cover_accent: bool,
    pub(super) terminal_tint: TerminalTintMode,
    pub(super) notifications: NotificationsConfig,
    pub(super) media_type: MediaType,
    pub(super) search_add: Option<SearchAddView<'a>>,
    pub(super) media_detail: Option<MediaDetailView<'a>>,
}

pub(super) fn render_modal(
    frame: &mut Frame<'_>,
    root: Rect,
    modal: &ActiveModal,
    palette: ThemePalette,
    ctx: &mut ModalContext<'_>,
    layout: &mut LayoutRegions,
) -> Vec<(MediaId, Rect)> {
    if root.width == 0 || root.height == 0 {
        return Vec::new();
    }

    match modal {
        ActiveModal::None => Vec::new(),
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
            Vec::new()
        },
        ActiveModal::RatingPicker { selected } => {
            render_rating_picker_modal(frame, root, *selected, palette, ctx, layout);
            Vec::new()
        },
        ActiveModal::SortPicker { selected } => {
            render_sort_picker_modal(frame, root, *selected, palette, ctx, layout);
            Vec::new()
        },
        ActiveModal::NotesEditor => {
            render_notes_editor_modal(frame, root, palette, ctx, layout);
            Vec::new()
        },
        ActiveModal::SearchAdd => {
            if let Some(search_view) = ctx.search_add.as_mut() {
                render_search_add_modal(frame, root, palette, search_view, layout)
            } else {
                Vec::new()
            }
        },
        ActiveModal::MediaDetail { .. } => {
            if let Some(detail_view) = ctx.media_detail.as_ref() {
                render_media_detail_modal(frame, root, palette, detail_view, layout)
            } else {
                Vec::new()
            }
        },
        ActiveModal::Help => {
            render_help_modal(frame, root, palette, ctx, layout);
            Vec::new()
        },
        ActiveModal::NotificationSettings => {
            render_notification_settings_modal(frame, root, palette, ctx.notifications, layout);
            Vec::new()
        },
    }
}

fn wrap_two_lines_asym(text: &str, first_w: usize, second_w: usize) -> Vec<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() || first_w == 0 {
        return Vec::new();
    }
    if trimmed.chars().count() <= first_w {
        return vec![trimmed.to_owned()];
    }
    if second_w == 0 {
        return vec![truncate_chars(trimmed, first_w).into_owned()];
    }

    let mut line1 = String::new();
    let mut len1 = 0usize;
    let mut line2 = String::new();
    let mut in_second = false;

    for word in trimmed.split_whitespace() {
        let word_len = word.chars().count();
        if !in_second {
            let sep = usize::from(!line1.is_empty());
            if len1 + sep + word_len <= first_w {
                if sep > 0 {
                    line1.push(' ');
                }
                line1.push_str(word);
                len1 += sep + word_len;
                continue;
            }
            if line1.is_empty() {
                line1 = truncate_chars(word, first_w).into_owned();
                in_second = true;
                continue;
            }
            in_second = true;
        }
        if !line2.is_empty() {
            line2.push(' ');
        }
        line2.push_str(word);
    }

    let mut out = vec![line1];
    if !line2.is_empty() {
        out.push(truncate_chars(&line2, second_w).into_owned());
    }
    out
}

fn render_media_detail_modal(
    frame: &mut Frame<'_>,
    root: Rect,
    palette: ThemePalette,
    view: &MediaDetailView<'_>,
    layout: &mut LayoutRegions,
) -> Vec<(MediaId, Rect)> {
    let media = view.media;
    let Some(inner) = render_modal_frame(frame, root, 90, 29, " Details ", palette, layout) else {
        return Vec::new();
    };
    if inner.width == 0 || inner.height == 0 {
        return Vec::new();
    }

    let (main_area, footer_rule, hint_area) = if inner.height >= 6 {
        let [c, sep, h] = Layout::vertical([
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(inner);
        (c, Some(sep), Some(h))
    } else if inner.height >= 4 {
        let [c, h] = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(inner);
        (c, None, Some(h))
    } else {
        (inner, None, None)
    };

    // Contrasting recessed chip background (modal surface is `palette.surface`).
    let pill_bg = (palette.background != Color::Reset && palette.background != palette.surface)
        .then_some(palette.background);

    let full_w = usize::from(main_area.width);
    let sep_style = Style::default().fg(palette.muted);

    // Build full-width modern header band when vertical/horizontal space allows.
    let use_full_header = main_area.height >= 10 && main_area.width >= 48;
    let content_area = if use_full_header {
        let mut badge_spans: Vec<Span<'_>> = Vec::with_capacity(3);
        let mut badge_w = 0usize;

        if let Some(status) = view.library_status {
            let label = format!(" ✓ {} ", status.label_for(media.media_type));
            let lw = label.chars().count();
            let mut st = Style::default()
                .fg(status_badge_color(status, palette))
                .add_modifier(Modifier::BOLD);
            if let Some(bg) = pill_bg {
                st = st.bg(bg);
            }
            badge_spans.push(Span::styled(label, st));
            badge_w += lw;
        }
        if let Some(score) = media.average_score {
            let score_label = format!(" ★ {score}% ");
            let sw = score_label.chars().count();
            let gap = usize::from(!badge_spans.is_empty());
            if full_w.saturating_sub(2 + badge_w + gap + sw + 2) >= 34 {
                if gap > 0 {
                    badge_spans.push(Span::raw(" "));
                    badge_w += 1;
                }
                let tier = score_tier_color(score, palette);
                let score_style = Style::default()
                    .bg(tier)
                    .fg(contrast_fg_on(tier, palette))
                    .add_modifier(Modifier::BOLD);
                badge_spans.push(Span::styled(score_label, score_style));
                badge_w += sw;
            }
        }

        let bar_prefix_w = 2usize; // "▎ "
        let row1_title_w = if badge_w > 0 && full_w > bar_prefix_w + badge_w + 30 {
            full_w - bar_prefix_w - badge_w - 2
        } else {
            badge_spans.clear();
            badge_w = 0;
            full_w.saturating_sub(bar_prefix_w)
        };
        let row2_title_w = full_w.saturating_sub(bar_prefix_w);

        let title_chunks = wrap_two_lines_asym(&media.title, row1_title_w, row2_title_w);
        let title_style = Style::default()
            .fg(palette.text)
            .add_modifier(Modifier::BOLD);
        let accent_bar = Span::styled(
            "▎ ",
            Style::default()
                .fg(view.spotlight_accent)
                .add_modifier(Modifier::BOLD),
        );
        let dim_bar = Span::styled(
            "▎ ",
            Style::default()
                .fg(view.spotlight_accent)
                .add_modifier(Modifier::DIM),
        );

        let mut banner_lines: Vec<Line<'_>> = Vec::with_capacity(3);
        for (idx, chunk) in title_chunks.into_iter().enumerate() {
            let mut spans = Vec::with_capacity(6);
            spans.push(accent_bar.clone());
            let chunk_w = chunk.chars().count();
            spans.push(Span::styled(chunk, title_style));
            if idx == 0 && !badge_spans.is_empty() {
                let pad = full_w.saturating_sub(bar_prefix_w + chunk_w + badge_w);
                if pad > 0 {
                    spans.push(Span::raw(" ".repeat(pad)));
                }
                spans.append(&mut badge_spans);
            }
            banner_lines.push(Line::from(spans));
        }
        if let Some(alt) = media.alt_title.as_deref().filter(|s| !s.is_empty()) {
            banner_lines.push(Line::from(vec![
                dim_bar,
                Span::styled(
                    truncate_chars(alt, row2_title_w).into_owned(),
                    Style::default()
                        .fg(palette.muted)
                        .add_modifier(Modifier::ITALIC),
                ),
            ]));
        }

        let banner_h = u16::try_from(banner_lines.len()).unwrap_or(1);
        let [banner_area, header_rule, body_area] = Layout::vertical([
            Constraint::Length(banner_h),
            Constraint::Length(1),
            Constraint::Min(1),
        ])
        .areas(main_area);

        frame.render_widget(Paragraph::new(banner_lines), banner_area);
        render_horiz_rule(frame, header_rule, palette.border);
        body_area
    } else {
        main_area
    };

    let mut cover_targets = Vec::new();
    let info_area = if content_area.width >= 56 && content_area.height >= 8 {
        let max_cover_w = content_area.width.saturating_sub(36).min(24);
        let max_cover_h = content_area.height;
        let (cover_w, cover_h) = if let Some((fw, fh)) =
            (view.cover_size)(media.id, Rect::new(0, 0, max_cover_w, max_cover_h))
        {
            (fw.min(max_cover_w), fh.min(max_cover_h))
        } else {
            let ideal_w =
                ((u32::from(max_cover_h) * 13) / 10).clamp(12, u32::from(max_cover_w)) as u16;
            let fitted_h = ((u32::from(ideal_w) * 10) / 13).clamp(6, u32::from(max_cover_h)) as u16;
            (ideal_w, fitted_h)
        };
        if cover_w >= 10 {
            let [cover_col, _gap, right] = Layout::horizontal([
                Constraint::Length(cover_w),
                Constraint::Length(2),
                Constraint::Min(28),
            ])
            .areas(content_area);
            // Flush-align cover top with the metadata block when the full header is active.
            let cover_y = if use_full_header {
                cover_col.y
            } else {
                cover_col
                    .y
                    .saturating_add(content_area.height.saturating_sub(cover_h) / 2)
            };
            cover_targets.push((media.id, Rect::new(cover_col.x, cover_y, cover_w, cover_h)));
            right
        } else {
            content_area
        }
    } else {
        content_area
    };

    let w = usize::from(info_area.width);
    let mut meta_lines: Vec<Line<'_>> = Vec::with_capacity(9);

    if !use_full_header {
        let title_style = Style::default()
            .fg(view.spotlight_accent)
            .add_modifier(Modifier::BOLD);
        for chunk in super::browse::wrap_text_lines(&media.title, w, 2) {
            meta_lines.push(Line::styled(chunk, title_style));
        }
        if let Some(alt) = media.alt_title.as_deref().filter(|s| !s.is_empty()) {
            meta_lines.push(Line::styled(
                truncate_chars(alt, w).into_owned(),
                Style::default()
                    .fg(palette.muted)
                    .add_modifier(Modifier::ITALIC),
            ));
        }
    }

    let unit = media.media_type.unit_short_lower();
    let count_text = match media.episodes {
        Some(n) => format!("{n} {unit}"),
        None => format!("? {unit}"),
    };
    let mut format_spans = Vec::with_capacity(9);
    if let Some(bg) = pill_bg {
        format_spans.push(Span::styled(
            format!(" {} ", media.format_display()),
            Style::default()
                .bg(bg)
                .fg(palette.text)
                .add_modifier(Modifier::BOLD),
        ));
        format_spans.push(Span::raw("  "));
    } else {
        format_spans.push(Span::styled(
            media.format_display().into_owned(),
            Style::default()
                .fg(palette.text)
                .add_modifier(Modifier::BOLD),
        ));
        format_spans.push(Span::styled(" · ", sep_style));
    }
    format_spans.push(Span::styled(count_text, Style::default().fg(palette.text)));
    format_spans.push(Span::styled(" · ", sep_style));
    format_spans.push(Span::styled(
        media.release_status_display().into_owned(),
        Style::default().fg(palette.secondary),
    ));
    if let (Some(season), Some(year)) = (media.season, media.season_year) {
        format_spans.push(Span::styled(" · ", sep_style));
        format_spans.push(Span::styled(
            format!("{season} {year}"),
            Style::default().fg(palette.muted),
        ));
    } else if let Some(year) = media.season_year {
        format_spans.push(Span::styled(" · ", sep_style));
        format_spans.push(Span::styled(
            year.to_string(),
            Style::default().fg(palette.muted),
        ));
    }
    meta_lines.push(Line::from(format_spans));

    if let Some(studio) = media.studio.as_deref().filter(|s| !s.is_empty()) {
        meta_lines.push(Line::from(vec![
            Span::styled("Studio  ", Style::default().fg(palette.muted)),
            Span::styled(
                truncate_chars(studio, w.saturating_sub(8)).into_owned(),
                Style::default()
                    .fg(palette.text)
                    .add_modifier(Modifier::BOLD),
            ),
        ]));
    }

    let mut score_spans = Vec::with_capacity(7);
    score_spans.push(Span::styled("Score   ", Style::default().fg(palette.muted)));
    if let Some(score) = media.average_score {
        let tier = score_tier_color(score, palette);
        score_spans.push(Span::styled(
            format!("{score}% "),
            Style::default().fg(tier).add_modifier(Modifier::BOLD),
        ));
        score_spans.push(Span::styled(
            score_micro_bar(score),
            Style::default().fg(tier),
        ));
    } else {
        score_spans.push(Span::styled("No score", Style::default().fg(palette.muted)));
    }
    if let Some(pop) = media.popularity.filter(|&p| p >= 1_000) {
        score_spans.push(Span::styled(" · ", sep_style));
        score_spans.push(Span::styled(
            format!("{} fans", format_popularity_compact(pop)),
            Style::default().fg(palette.muted),
        ));
    }
    meta_lines.push(Line::from(score_spans));

    if media.release_status == "RELEASING"
        && let Some(next) = media.next_airing
        && let Some(countdown) = next.countdown_display(view.now_unix)
    {
        meta_lines.push(Line::from(vec![
            Span::styled("Next    ", Style::default().fg(palette.muted)),
            Span::styled(
                format!("Ep {} in {countdown}", next.episode),
                Style::default()
                    .fg(palette.accent)
                    .add_modifier(Modifier::BOLD),
            ),
        ]));
    }

    meta_lines.extend(super::build_genre_chip_lines(
        &media.genres,
        w,
        2,
        palette,
        pill_bg,
    ));

    let meta_h = u16::try_from(meta_lines.len())
        .unwrap_or(u16::MAX)
        .min(info_area.height);
    let remaining_h = info_area.height.saturating_sub(meta_h);
    if remaining_h >= 3 {
        let [head_area, rule_area, desc_area] = Layout::vertical([
            Constraint::Length(meta_h),
            Constraint::Length(1),
            Constraint::Min(1),
        ])
        .areas(info_area);
        frame.render_widget(Paragraph::new(meta_lines), head_area);
        render_horiz_rule(frame, rule_area, palette.border);

        let desc = media.description_text.trim();
        let desc_widget = if desc.is_empty() {
            Paragraph::new(Line::styled(
                "No synopsis available.",
                Style::default().fg(palette.muted),
            ))
        } else {
            Paragraph::new(desc)
                .style(Style::default().fg(palette.text))
                .wrap(Wrap { trim: true })
                .scroll((view.scroll, 0))
        };
        frame.render_widget(desc_widget, desc_area);
    } else {
        frame.render_widget(Paragraph::new(meta_lines), info_area);
    }

    if let Some(sep) = footer_rule {
        render_horiz_rule(frame, sep, palette.border);
    }

    if let Some(hint_area) = hint_area {
        let key_style = Style::default()
            .fg(view.spotlight_accent)
            .add_modifier(Modifier::BOLD);
        let lbl_style = Style::default().fg(palette.text);
        let muted_style = Style::default().fg(palette.muted);
        let (web_k, web_l) = if media.site_url.is_some() {
            (key_style, lbl_style)
        } else {
            (muted_style, muted_style)
        };
        let mut spans = Vec::with_capacity(12);
        if let Some(status) = view.library_status {
            if !use_full_header {
                spans.push(Span::styled(
                    format!("✓ {}   ", status.label_for(media.media_type)),
                    Style::default()
                        .fg(status_badge_color(status, palette))
                        .add_modifier(Modifier::BOLD),
                ));
            }
            spans.push(Span::styled("a", key_style));
            spans.push(Span::styled(" Move   ", lbl_style));
        } else {
            spans.push(Span::styled("p", key_style));
            spans.push(Span::styled(" Plan   ", lbl_style));
            spans.push(Span::styled("a", key_style));
            spans.push(Span::styled(" Add to List   ", lbl_style));
        }
        spans.push(Span::styled("o", web_k));
        spans.push(Span::styled(" AniList   ", web_l));
        spans.push(Span::styled("j/k", key_style));
        spans.push(Span::styled(" Scroll   ", lbl_style));
        spans.push(Span::styled("Esc", key_style));
        spans.push(Span::styled(" Close", lbl_style));
        frame.render_widget(
            Paragraph::new(Line::from(spans)).alignment(Alignment::Center),
            hint_area,
        );
    }

    cover_targets
}

fn render_search_add_modal(
    frame: &mut Frame<'_>,
    root: Rect,
    palette: ThemePalette,
    view: &mut SearchAddView<'_>,
    layout: &mut LayoutRegions,
) -> Vec<(MediaId, Rect)> {
    let modal_title: Cow<'static, str> = if view.loading {
        let glyph = SPINNER_FRAMES
            .get(view.sync_tick % SPINNER_FRAMES.len())
            .copied()
            .unwrap_or("⠋");
        Cow::Owned(format!(" Search & Add · {glyph} Searching... "))
    } else if !view.results.is_empty() {
        Cow::Owned(format!(" Search & Add · {} results ", view.results.len()))
    } else {
        Cow::Borrowed(" Search & Add ")
    };

    let Some(inner) = render_modal_frame(frame, root, 80, 26, &modal_title, palette, layout) else {
        return Vec::new();
    };

    let (input_row, divider_row, list_area, hint_area) = if inner.height >= 6 {
        let [i, d, l, h] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .areas(inner);
        (i, d, l, h)
    } else if inner.height >= 3 {
        let [i, l] = Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(inner);
        (i, Rect::default(), l, Rect::default())
    } else {
        (inner, Rect::default(), Rect::default(), Rect::default())
    };

    // Input row: AniList-style search bar on left, clickable Anime / Manga toggle on right.
    let active_type_style = Style::default()
        .fg(palette.accent)
        .add_modifier(Modifier::BOLD);
    let inactive_type_style = Style::default().fg(palette.muted);
    let (anime_style, manga_style) = match view.media_type {
        MediaType::Anime => (active_type_style, inactive_type_style),
        MediaType::Manga => (inactive_type_style, active_type_style),
    };
    let toggle_w: u16 = if input_row.width >= 42 { 20 } else { 0 };
    let [query_area, toggle_area] = if toggle_w > 0 {
        Layout::horizontal([Constraint::Min(1), Constraint::Length(toggle_w)]).areas(input_row)
    } else {
        [input_row, Rect::default()]
    };

    let mut q_spans = Vec::with_capacity(4);
    q_spans.push(Span::styled(
        "⌕ ",
        Style::default()
            .fg(palette.accent)
            .add_modifier(Modifier::BOLD),
    ));
    if view.query.is_empty() {
        q_spans.push(Span::styled(" ", Style::default().bg(palette.accent)));
        let placeholder = match view.media_type {
            MediaType::Anime => "Search AniList anime...",
            MediaType::Manga => "Search AniList manga...",
        };
        q_spans.push(Span::styled(
            placeholder,
            Style::default().fg(palette.muted),
        ));
    } else {
        let mut cursor = view.cursor.min(view.query.len());
        while cursor > 0 && !view.query.is_char_boundary(cursor) {
            cursor -= 1;
        }
        let max_q_chars = usize::from(query_area.width.saturating_sub(3));
        let chars: Vec<(usize, char)> = view.query.char_indices().collect();
        let cursor_char_idx = chars
            .binary_search_by_key(&cursor, |&(byte_idx, _)| byte_idx)
            .unwrap_or(chars.len());
        let win_start = if max_q_chars > 0 && cursor_char_idx >= max_q_chars {
            cursor_char_idx + 1 - max_q_chars
        } else {
            0
        };
        let win_end = (win_start + max_q_chars.max(1)).min(chars.len());
        let start_byte = chars.get(win_start).map_or(0, |&(b, _)| b);
        let end_byte = chars.get(win_end).map_or(view.query.len(), |&(b, _)| b);
        let before = &view.query[start_byte..cursor.max(start_byte)];
        let cursor_end = chars
            .get(cursor_char_idx + 1)
            .map_or(view.query.len(), |&(b, _)| b)
            .min(end_byte);
        let cur_slice = &view.query[cursor.min(end_byte)..cursor_end];
        let after = &view.query[cursor_end..end_byte];
        let query_style = Style::default()
            .fg(palette.text)
            .add_modifier(Modifier::BOLD);
        let block_cursor_style = Style::default()
            .bg(palette.accent)
            .fg(contrast_fg_on(palette.accent, palette))
            .add_modifier(Modifier::BOLD);
        if !before.is_empty() {
            q_spans.push(Span::styled(before, query_style));
        }
        if cur_slice.is_empty() {
            q_spans.push(Span::styled(" ", block_cursor_style));
        } else {
            q_spans.push(Span::styled(cur_slice, block_cursor_style));
        }
        if !after.is_empty() {
            q_spans.push(Span::styled(after, query_style));
        }
    }
    frame.render_widget(Paragraph::new(Line::from(q_spans)), query_area);

    if toggle_area.width > 0 {
        let toggle_line = Line::from(vec![
            Span::styled("[Tab] ", Style::default().fg(palette.muted)),
            Span::styled("Anime", anime_style),
            Span::styled(" / ", Style::default().fg(palette.border)),
            Span::styled("Manga", manga_style),
        ]);
        let pill_offset = 6u16;
        let pill_width = "Anime / Manga".len() as u16;
        if pill_offset + pill_width <= toggle_area.width {
            layout.search_add_media_toggle = Rect::new(
                toggle_area.x.saturating_add(pill_offset),
                toggle_area.y,
                pill_width,
                1,
            );
        }
        frame.render_widget(
            Paragraph::new(toggle_line).alignment(Alignment::Right),
            toggle_area,
        );
    }

    render_horiz_rule(frame, divider_row, palette.border);

    let mut cover_targets = Vec::new();

    if list_area.height > 0 && list_area.width > 0 {
        layout.modal_list_area = list_area;
        if view.loading && view.results.is_empty() {
            let glyph = SPINNER_FRAMES
                .get(view.sync_tick % SPINNER_FRAMES.len())
                .copied()
                .unwrap_or("⠋");
            let v_pad = list_area.height / 2;
            let msg_area = Rect::new(
                list_area.x,
                list_area.y.saturating_add(v_pad),
                list_area.width,
                1,
            );
            frame.render_widget(
                Paragraph::new(Line::styled(
                    format!("{glyph} Searching AniList..."),
                    Style::default().fg(palette.accent),
                ))
                .alignment(Alignment::Center),
                msg_area,
            );
        } else if let Some(err) = view.error {
            let v_pad = list_area.height / 2;
            let msg_area = Rect::new(
                list_area.x,
                list_area.y.saturating_add(v_pad),
                list_area.width,
                1,
            );
            frame.render_widget(
                Paragraph::new(Line::styled(err, Style::default().fg(palette.error)))
                    .alignment(Alignment::Center),
                msg_area,
            );
        } else if view.results.is_empty() {
            let trimmed = view.query.trim();
            let msg = if trimmed.is_empty() {
                Cow::Borrowed("Type to search AniList (auto-searches or press Enter)")
            } else if view.needs_search {
                Cow::Borrowed("Press Enter to search now...")
            } else {
                Cow::Owned(format!(
                    "No {} results found for '{trimmed}'",
                    view.media_type.label()
                ))
            };
            let v_pad = list_area.height / 2;
            let msg_area = Rect::new(
                list_area.x,
                list_area.y.saturating_add(v_pad),
                list_area.width,
                1,
            );
            frame.render_widget(
                Paragraph::new(Line::styled(msg, Style::default().fg(palette.muted)))
                    .alignment(Alignment::Center),
                msg_area,
            );
        } else if list_area.height >= 6 && list_area.width >= 36 {
            // Vertical stack of 4-row cards with a 6x4 cover thumbnail on the left,
            // bold title + status badge on line 1, and "YYYY FORMAT" (+ episodes/score)
            // on line 2, separated by 1 blank row.
            const CARD_H: u16 = 4;
            const STRIDE: u16 = 5;
            const THUMB_W: u16 = 6;

            let total = view.results.len();
            let selected = view.selected.min(total.saturating_sub(1));
            let visible_slots = usize::from((list_area.height.saturating_add(1)) / STRIDE)
                .clamp(1, layout.search_add_rows.len());
            let (window_start, window_end) =
                compute_table_window(total, selected, visible_slots, view.offset);

            let mut sub_buf = String::with_capacity(40);
            for (slot, abs_idx) in (window_start..window_end).enumerate() {
                let Some(media) = view.results.get(abs_idx) else {
                    continue;
                };
                let row_y = list_area.y.saturating_add((slot as u16) * STRIDE);
                if row_y + CARD_H > list_area.bottom() {
                    break;
                }
                let card_rect = Rect::new(list_area.x, row_y, list_area.width, CARD_H);
                if slot < layout.search_add_rows.len() {
                    layout.search_add_rows[slot] = Some((card_rect, abs_idx));
                }

                let is_sel = abs_idx == selected;
                let existing = (view.library_lookup)(media.media_type, media.id);

                // Left & right selection indicator bars (1 col each)
                if is_sel {
                    let bar_style = Style::default()
                        .fg(palette.accent)
                        .add_modifier(Modifier::BOLD);
                    let left_bar = Rect::new(card_rect.x, card_rect.y, 1, CARD_H);
                    let left_lines = vec![Line::styled("▌", bar_style); usize::from(CARD_H)];
                    frame.render_widget(Paragraph::new(left_lines), left_bar);
                    if card_rect.width >= 4 {
                        let right_bar =
                            Rect::new(card_rect.right().saturating_sub(1), card_rect.y, 1, CARD_H);
                        let right_lines = vec![Line::styled("▐", bar_style); usize::from(CARD_H)];
                        frame.render_widget(Paragraph::new(right_lines), right_bar);
                    }
                }

                // Cover thumbnail slot (6x4 cells)
                let thumb_x = card_rect.x.saturating_add(2);
                let thumb_rect = Rect::new(thumb_x, card_rect.y, THUMB_W, CARD_H);
                cover_targets.push((media.id, thumb_rect));

                // Right text area (Title + Year/Format subtitle), leaving 1 col before right bar.
                let text_x = thumb_x.saturating_add(THUMB_W + 2);
                let text_w = card_rect.right().saturating_sub(text_x + 2);
                if text_w == 0 {
                    continue;
                }
                let text_rect = Rect::new(text_x, card_rect.y, text_w, CARD_H);
                let text_w_usize = usize::from(text_w);

                let badge_text =
                    existing.map(|st| format!(" ✓ {}", st.label_for(media.media_type)));
                let badge_chars = badge_text.as_deref().map_or(0, |b| b.chars().count());
                let title_budget = text_w_usize.saturating_sub(badge_chars + 1);
                let title_display = truncate_chars(&media.title, title_budget);

                let title_style = if is_sel {
                    Style::default()
                        .fg(palette.accent)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                        .fg(palette.text)
                        .add_modifier(Modifier::BOLD)
                };

                let mut line1_spans = Vec::with_capacity(3);
                line1_spans.push(Span::styled(title_display, title_style));
                if let (Some(badge), Some(status)) = (badge_text, existing) {
                    let pad = text_w_usize.saturating_sub(
                        line1_spans[0].content.chars().count() + badge.chars().count(),
                    );
                    if pad > 0 {
                        line1_spans.push(Span::raw(" ".repeat(pad)));
                    }
                    let badge_style = Style::default()
                        .fg(status_badge_color(status, palette))
                        .add_modifier(Modifier::BOLD);
                    line1_spans.push(Span::styled(badge, badge_style));
                }

                // Line 2: AniList-style "2023 TV" + optional compact count & score
                sub_buf.clear();
                if let Some(y) = media.season_year {
                    let _ = write!(sub_buf, "{y} {}", media.format_display());
                } else {
                    sub_buf.push_str(&media.format_display());
                }
                if text_w_usize >= 32 {
                    let unit = media.media_type.unit_short_lower();
                    if let Some(n) = media.episodes {
                        let _ = write!(sub_buf, "  ·  {n} {unit}");
                    }
                    if let Some(s) = media.average_score {
                        let _ = write!(sub_buf, "  ·  {s}%");
                    }
                }
                let line2 = Line::styled(
                    truncate_chars(&sub_buf, text_w_usize).into_owned(),
                    Style::default().fg(palette.muted),
                );

                let para = Paragraph::new(vec![Line::from(line1_spans), line2]);
                frame.render_widget(para, text_rect);
            }
        } else {
            // Compact 1-row fallback for very small viewports.
            let total = view.results.len();
            let selected = view.selected.min(total.saturating_sub(1));
            let viewport_rows = usize::from(list_area.height);
            let (window_start, window_end) =
                compute_table_window(total, selected, viewport_rows, view.offset);
            let mut items = Vec::with_capacity(window_end.saturating_sub(window_start));
            let max_w = usize::from(list_area.width);

            for (slot, abs_idx) in (window_start..window_end).enumerate() {
                let Some(media) = view.results.get(abs_idx) else {
                    continue;
                };
                if slot < layout.search_add_rows.len() {
                    let row_rect = Rect::new(
                        list_area.x,
                        list_area.y.saturating_add(slot as u16),
                        list_area.width,
                        1,
                    );
                    layout.search_add_rows[slot] = Some((row_rect, abs_idx));
                }
                let is_sel = abs_idx == selected;
                let prefix = if is_sel { "▌ " } else { "  " };
                let title_display =
                    truncate_chars(&media.title, max_w.saturating_sub(prefix.chars().count()));
                let row_style = if is_sel {
                    Style::default()
                        .bg(palette.accent)
                        .fg(contrast_fg_on(palette.accent, palette))
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(palette.text)
                };
                items.push(ListItem::new(Line::from(vec![
                    Span::styled(prefix, row_style),
                    Span::styled(title_display, row_style),
                ])));
            }

            let mut list_state = ListState::default()
                .with_selected((viewport_rows > 0).then(|| selected - window_start));
            frame.render_stateful_widget(List::new(items), list_area, &mut list_state);
        }
    }

    if hint_area.height > 0 {
        let hint = if hint_area.width >= 68 {
            "Enter Search/Details   ↑/↓ Select   Tab Anime/Manga   Esc Close"
        } else {
            "Enter Search/Details  ↑/↓  Tab Type  Esc Close"
        };
        frame.render_widget(
            Paragraph::new(Line::styled(hint, Style::default().fg(palette.muted)))
                .alignment(Alignment::Center),
            hint_area,
        );
    }

    cover_targets
}

fn render_sort_picker_modal(
    frame: &mut Frame<'_>,
    root: Rect,
    selected: usize,
    palette: ThemePalette,
    ctx: &ModalContext<'_>,
    layout: &mut LayoutRegions,
) {
    let Some(inner) = render_modal_frame(frame, root, 42, 11, " Sort By ", palette, layout) else {
        return;
    };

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
    let can_remove = current_status.is_some();
    let popup_h = if can_remove { 12 } else { 11 };
    let title = if can_remove {
        " Move to Collection "
    } else {
        " Add to Collection "
    };
    let Some(inner) = render_modal_frame(frame, root, 40, popup_h, title, palette, layout) else {
        return;
    };

    let [list_area, hint_area] = if inner.height >= 8 {
        Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(inner)
    } else {
        [inner, Rect::default()]
    };
    layout.modal_list_area = list_area;

    let max_idx = if can_remove { 6 } else { 5 };
    let selected_idx = selected.min(max_idx);
    let mut items = Vec::with_capacity(if can_remove { 7 } else { 6 });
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

    if can_remove {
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
    }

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
    let Some(inner) = render_modal_frame(
        frame,
        root,
        36,
        popup_height,
        " Rate Anime ",
        palette,
        layout,
    ) else {
        return;
    };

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
    let title = format!(" Rate Anime ({}) ", ctx.score_format.short_label());
    let Some(inner) = render_modal_frame(frame, root, 44, 9, &title, palette, layout) else {
        return;
    };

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
            let current_line = ctx.score.map_or_else(
                || "Current: unrated".to_owned(),
                |_| format!("Current: {}", ctx.score_format.format_badge(ctx.score)),
            );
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
                "Type   Enter Save   c Clear   Esc",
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
    let popup_width = centered_rect(root, 66, 14).width;
    let title_text = match ctx.selected_title {
        Some(title) => {
            let max_chars = usize::from(popup_width).saturating_sub(14);
            let truncated = if max_chars > 1 {
                truncate_chars(title, max_chars)
            } else {
                Cow::Borrowed(title)
            };
            format!(" Note · {truncated} ")
        },
        None => " Note ".to_owned(),
    };

    let Some(inner) = render_modal_frame(frame, root, 66, 14, &title_text, palette, layout) else {
        return;
    };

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
    let modal_width = if root.width >= 96 {
        90
    } else {
        root.width.saturating_sub(2)
    };
    let show_transparent_bg = !ThemePalette::is_terminal_theme(ctx.theme_name);
    let tint_enabled = palette.background == Color::Reset;
    let predicted_inner_w = modal_width.min(root.width).saturating_sub(4);
    let modal_height = if predicted_inner_w >= 84 {
        22
    } else if modal_width >= 76 {
        25
    } else if show_transparent_bg {
        35
    } else {
        34
    };
    let Some(inner) = render_modal_frame(
        frame,
        root,
        modal_width,
        modal_height,
        " Help & Settings ",
        palette,
        layout,
    ) else {
        return;
    };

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

    let two_col_settings = inner.width >= 84;
    let key_w = if two_col_settings { 5 } else { 18 };

    let theme_label = ThemePalette::display_name(ctx.theme_name).to_owned();
    let rating_label = match ctx.score_pref {
        ScoreFormatPreference::Auto => {
            let detail = ctx.api_score_format.map(ScoreFormat::short_label);
            if two_col_settings {
                format!("Auto ({})", detail.unwrap_or("9.8/10"))
            } else {
                format!("Auto (AniList: {})", detail.unwrap_or("default 9.8/10"))
            }
        },
        ScoreFormatPreference::Override(fmt) => fmt.label().to_owned(),
    };

    let accent_label = if ctx.adaptive_cover_accent {
        "On"
    } else {
        "Off"
    };
    let notif_label = if ctx.notifications.enabled {
        format!("On ({})", ctx.notifications.protocol.display_name())
    } else if two_col_settings {
        "Off".to_owned()
    } else {
        "Off (press n to configure)".to_owned()
    };
    let transparent_label = if palette.background == Color::Reset {
        "On"
    } else {
        "Off"
    };

    let setting_item = |key: &str, label: &'static str, value: String| -> Line<'static> {
        Line::from(vec![
            Span::styled(format!("  {key:<key_w$}"), key_style),
            Span::styled(label, desc_style),
            Span::styled(value, val_style),
        ])
    };
    let settings_header = Line::styled("Settings (press key to cycle)", section_style);
    let mut setting_items = Vec::with_capacity(7);
    let theme_idx = Some(setting_items.len());
    setting_items.push(setting_item("[t]", "Theme: ", theme_label));
    let rating_idx = Some(setting_items.len());
    setting_items.push(setting_item("[s]", "Score format: ", rating_label));
    let accent_idx = Some(setting_items.len());
    setting_items.push(setting_item(
        "[c]",
        "Cover accent: ",
        accent_label.to_owned(),
    ));
    let muted_style = Style::default().fg(palette.muted);
    let tint_idx = {
        let idx = setting_items.len();
        if tint_enabled {
            setting_items.push(setting_item(
                "[b]",
                "Background tint: ",
                ctx.terminal_tint.display_name().to_owned(),
            ));
            Some(idx)
        } else {
            setting_items.push(Line::from(vec![
                Span::styled(format!("  {:<key_w$}", "[b]"), muted_style),
                Span::styled("Background tint: ", muted_style),
                Span::styled("Off", muted_style),
            ]));
            None
        }
    };
    let transparent_idx = show_transparent_bg.then(|| {
        let idx = setting_items.len();
        setting_items.push(setting_item(
            "[T]",
            "Transparent bg: ",
            transparent_label.to_owned(),
        ));
        idx
    });
    let notifications_idx = Some(setting_items.len());
    setting_items.push(setting_item("(n)", "Notifications: ", notif_label));
    let reload_idx = Some(setting_items.len());
    setting_items.push(setting_item(
        "[r]",
        "Reload config from ",
        "config.toml".to_owned(),
    ));

    let mut settings_lines = Vec::with_capacity(setting_items.len() + 1);
    settings_lines.push(settings_header.clone());
    settings_lines.extend(setting_items.iter().cloned());
    let settings_len = if two_col_settings {
        u16::try_from(setting_items.len().min(4) + 1).unwrap_or(5)
    } else {
        u16::try_from(settings_lines.len()).unwrap_or(7)
    };

    let nav_lines = vec![
        Line::styled("Navigation", section_style),
        help_row("Tab, h, l", "Switch focus / panes"),
        help_row("1 - 6", "Jump to collection"),
        help_row("m", "Anime / Manga"),
        help_row("b", "Open Browse"),
        help_row("j, k, ↑, ↓", "Move cursor / scroll"),
        help_row("Ctrl+D / Ctrl+U", "Half-page scroll"),
        help_row("<, >", "Prev / next Browse page"),
        help_row("J, K, PgUp, PgDn", "Scroll synopsis"),
        help_row("g, G, Enter", "Top / bottom / confirm"),
    ];

    let search_lines = vec![
        Line::styled("Search & Sync", section_style),
        help_row("/, Ctrl+A", "Search, List / All"),
        help_row("s, S", "Sort / reverse order"),
        help_row("Esc", "Clear / back / close"),
        help_row("R", "Refresh library"),
    ];

    let action_lines = vec![
        Line::styled("Library Actions", section_style),
        help_row("+ / i and - / d", "Inc / dec progress"),
        help_row("a", "Move or remove"),
        help_row("A", "Search & add"),
        help_row("r", "Rate or clear score"),
        help_row("n", "Edit personal note"),
        help_row("o / y", "Open web / copy link"),
        help_row("?, q / Ctrl+C", "Toggle help / Quit"),
    ];

    let body_area = inner;

    let assign_row = |slot: &mut Rect, area: Rect, offset: u16| {
        *slot = Rect::new(area.x, area.y.saturating_add(offset), area.width, 1);
    };
    let setting_slots = [
        (theme_idx, &mut layout.help_theme_row),
        (rating_idx, &mut layout.help_rating_row),
        (accent_idx, &mut layout.help_accent_row),
        (tint_idx, &mut layout.help_tint_row),
        (transparent_idx, &mut layout.help_transparent_row),
        (notifications_idx, &mut layout.help_notifications_row),
        (reload_idx, &mut layout.help_reload_row),
    ];
    if two_col_settings {
        let [left_col, _gutter, right_col] = Layout::horizontal([
            Constraint::Min(35),
            Constraint::Length(2),
            Constraint::Min(35),
        ])
        .areas(body_area);
        for (opt_idx, slot) in setting_slots {
            let Some(idx) = opt_idx else { continue };
            let (area, offset) = if idx < 4 {
                (left_col, 1 + idx as u16)
            } else {
                (right_col, 1 + (idx - 4) as u16)
            };
            if body_area.height > offset {
                assign_row(slot, area, offset);
            }
        }
    } else {
        for (opt_idx, slot) in setting_slots {
            let Some(idx) = opt_idx else { continue };
            let offset = 1 + idx as u16;
            if body_area.height > offset {
                assign_row(slot, body_area, offset);
            }
        }
    }

    let two_col = inner.width >= 72;
    if two_col {
        let [settings_area, rule_area, keys_area] = if body_area.height >= settings_len + 2 {
            let [s, r, k] = Layout::vertical([
                Constraint::Length(settings_len),
                Constraint::Length(1),
                Constraint::Min(1),
            ])
            .areas(body_area);
            [s, r, k]
        } else {
            [body_area, Rect::default(), Rect::default()]
        };

        if two_col_settings && settings_area.height > 1 {
            let [header_area, cols_area] =
                Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(settings_area);
            frame.render_widget(Paragraph::new(settings_header.clone()), header_area);
            let [left_area, _gutter, right_area] = Layout::horizontal([
                Constraint::Min(35),
                Constraint::Length(2),
                Constraint::Min(35),
            ])
            .areas(cols_area);
            let split = setting_items.len().min(4);
            frame.render_widget(Paragraph::new(setting_items[..split].to_vec()), left_area);
            frame.render_widget(Paragraph::new(setting_items[split..].to_vec()), right_area);
        } else {
            frame.render_widget(Paragraph::new(settings_lines.clone()), settings_area);
        }
        if rule_area.height > 0 {
            render_horiz_rule(frame, rule_area, palette.border);
        }
        if keys_area.height > 0 {
            let [left_col, _gutter, right_col] = Layout::horizontal([
                Constraint::Min(35),
                Constraint::Length(2),
                Constraint::Min(35),
            ])
            .areas(keys_area);

            frame.render_widget(Paragraph::new(nav_lines), left_col);

            let mut right_lines = Vec::with_capacity(search_lines.len() + 1 + action_lines.len());
            right_lines.extend(search_lines);
            if keys_area.height >= 14 {
                right_lines.push(Line::raw(""));
            }
            right_lines.extend(action_lines);
            frame.render_widget(Paragraph::new(right_lines), right_col);
        }
    } else if body_area.height >= 31 {
        let [settings_area, rule_area, keys_area] = Layout::vertical([
            Constraint::Length(settings_len),
            Constraint::Length(1),
            Constraint::Min(1),
        ])
        .areas(body_area);
        frame.render_widget(Paragraph::new(settings_lines), settings_area);
        render_horiz_rule(frame, rule_area, palette.border);

        let mut single_lines =
            Vec::with_capacity(nav_lines.len() + 1 + search_lines.len() + 1 + action_lines.len());
        single_lines.extend(nav_lines);
        single_lines.push(Line::raw(""));
        single_lines.extend(search_lines);
        single_lines.push(Line::raw(""));
        single_lines.extend(action_lines);
        frame.render_widget(
            Paragraph::new(single_lines).wrap(Wrap { trim: false }),
            keys_area,
        );
    } else {
        let mut single_lines = Vec::with_capacity(
            settings_lines.len() + 1 + nav_lines.len() + search_lines.len() + action_lines.len(),
        );
        single_lines.extend(settings_lines);
        single_lines.push(Line::raw(""));
        single_lines.extend(nav_lines);
        single_lines.extend(search_lines);
        single_lines.extend(action_lines);
        frame.render_widget(
            Paragraph::new(single_lines).wrap(Wrap { trim: false }),
            body_area,
        );
    }
}

fn render_notification_settings_modal(
    frame: &mut Frame<'_>,
    root: Rect,
    palette: ThemePalette,
    cfg: NotificationsConfig,
    layout: &mut LayoutRegions,
) {
    let modal_width = root.width.saturating_sub(4).clamp(40, 74);
    let modal_height = 16;
    let Some(inner) = render_modal_frame(
        frame,
        root,
        modal_width,
        modal_height,
        " Notification Settings ",
        palette,
        layout,
    ) else {
        return;
    };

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
    let muted_style = Style::default().fg(palette.muted);

    let on_off = |b: bool| if b { "On" } else { "Off" };
    let proto_label = if cfg.protocol == NotificationProtocol::Auto {
        let resolved = resolve_protocol(cfg.protocol, true);
        format!("Auto → {}", resolved.display_name())
    } else {
        cfg.protocol.display_name().to_owned()
    };

    let row = |k: &'static str, label: &'static str, val: String| -> Line<'static> {
        Line::from(vec![
            Span::styled(format!("  {k:<8}"), key_style),
            Span::styled(format!("{label:<26}"), desc_style),
            Span::styled(val, val_style),
        ])
    };

    let lines = vec![
        Line::from(vec![
            Span::styled("Delivery", section_style),
            Span::styled("  · changes save automatically", muted_style),
        ]),
        row("[e]", "Notifications:", on_off(cfg.enabled).to_owned()),
        row("[p]", "Delivery method:", proto_label),
        row(
            "[u]",
            "Only when unfocused:",
            on_off(cfg.only_when_unfocused).to_owned(),
        ),
        Line::raw(""),
        Line::styled("Alert sources", section_style),
        row(
            "[a]",
            "New episode alerts:",
            on_off(cfg.local_airing).to_owned(),
        ),
        row(
            "[l]",
            "Track airing from:",
            cfg.airing_lists.display_name().to_owned(),
        ),
        row(
            "[A]",
            "AniList inbox alerts:",
            on_off(cfg.anilist_account).to_owned(),
        ),
        row(
            "[i]",
            "Check AniList every:",
            format!("{} min", cfg.poll_interval_mins),
        ),
        Line::raw(""),
        Line::from(vec![
            Span::styled(format!("  {:<8}", "[t]"), key_style),
            Span::styled("Send test notification", desc_style),
        ]),
    ];

    let [body_area, hint_area] = if inner.height >= 4 {
        Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(inner)
    } else {
        [inner, Rect::default()]
    };

    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), body_area);

    if hint_area.height > 0 {
        let command_style = Style::default()
            .fg(palette.accent)
            .add_modifier(Modifier::BOLD);
        let mut spans = vec![
            Span::styled("Run ", muted_style),
            Span::styled("`anits notify --watch`", command_style),
        ];
        if hint_area.width >= 58 {
            spans.push(Span::styled(" to work with terminal closed", muted_style));
        }
        frame.render_widget(
            Paragraph::new(Line::from(spans)).alignment(Alignment::Center),
            hint_area,
        );
    }
}
