//! Browse / Seasonals workspace rendering (grid view, table view, sidebar, and seasonal details).

use std::borrow::Cow;

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, Borders, Cell, List, ListItem, ListState, Padding, Paragraph, Row, Scrollbar,
    ScrollbarOrientation, ScrollbarState, Table, TableState, Wrap,
};

use crate::app::{FocusPane, LayoutRegions};
use crate::config::{BrowseColumn, DetailsPlacement, SidebarPlacement, ThemePalette};
use crate::domain::{BrowseSection, BrowseSort, BrowseViewMode, CatalogMedia, MediaId, MediaType};

use super::{
    SPINNER_FRAMES, SeasonalsView, SpotlightFields, TitleCellStyle, TopBarMode, TopBarView,
    build_highlighted_title_cell, compute_table_window, contrast_fg_on, format_avg_score,
    format_popularity_compact, join_genres_cow, render_seasonals_footer, render_spotlight_fields,
    render_top_bar, score_micro_bar, score_tier_color, split_details_area, status_badge_color,
    styled_block, truncate_chars,
};

const SIDE_INFO_MIN_WIDTH: u16 = 92;

/// Computes the visible `[start, end)` window for the Browse grid carousel with zero
/// pre-scroll: `offset` only advances once `selected` moves past the last visible card
/// (or retreats before the first visible card).
fn compute_browse_window(
    total: usize,
    selected: usize,
    viewport_len: usize,
    offset: &mut usize,
) -> (usize, usize) {
    let window_start = if viewport_len == 0 || total <= viewport_len {
        0
    } else {
        let min_off = selected.saturating_add(1).saturating_sub(viewport_len);
        let max_off = selected;
        (*offset).clamp(min_off, max_off).min(total - viewport_len)
    };
    *offset = window_start;
    let window_end = (window_start + viewport_len).min(total);
    (window_start, window_end)
}

pub(super) struct BrowseRenderResult {
    pub(super) cover_targets: Vec<(MediaId, Rect)>,
    pub(super) grid_cols: usize,
    pub(super) grid_visible_rows: usize,
}

pub(super) fn render_seasonals_base(
    frame: &mut Frame<'_>,
    root: Rect,
    view: &SeasonalsView<'_>,
    table_offset: &mut usize,
    layout: &mut LayoutRegions,
) -> BrowseRenderResult {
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

    let top_view = TopBarView {
        palette: view.palette,
        canvas_bg: view.canvas_bg,
        username: view.username,
        filter_query: view.filter_query,
        filter_active: view.filter_active,
        syncing: view.loading,
        sync_tick: view.sync_tick,
        rate_limit: view.rate_limit,
        mode: TopBarMode::Seasonals {
            media_type: view.media_type,
        },
    };
    render_top_bar(frame, top_area, &top_view, layout);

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

    let res = if padded_body.width > 0 && padded_body.height > 0 {
        match view.view_mode {
            BrowseViewMode::Carousel => {
                let wide_split = root.width >= SIDE_INFO_MIN_WIDTH && padded_body.height >= 20;
                if wide_split {
                    let bottom_h = if padded_body.height >= 45 {
                        15
                    } else if padded_body.height >= 38 {
                        13
                    } else if padded_body.height >= 30 {
                        11
                    } else {
                        10
                    };
                    let top_h = padded_body.height.saturating_sub(bottom_h).max(11);
                    let bottom_h = padded_body.height.saturating_sub(top_h);

                    let right_arm_w =
                        ((u32::from(padded_body.width) * 30) / 100).clamp(30, 42) as u16;
                    let switcher_w = if root.width >= 120 { 27 } else { 24 };

                    let [top_row, bottom_row] =
                        Layout::vertical([Constraint::Length(top_h), Constraint::Length(bottom_h)])
                            .areas(padded_body);
                    let [carousel_area, _top_gutter, info_arm_area] = Layout::horizontal([
                        Constraint::Min(36),
                        Constraint::Length(1),
                        Constraint::Length(right_arm_w),
                    ])
                    .areas(top_row);
                    let [switcher_area, _bot_gutter, synopsis_foot_area] = Layout::horizontal([
                        Constraint::Length(switcher_w),
                        Constraint::Length(1),
                        Constraint::Min(30),
                    ])
                    .areas(bottom_row);

                    let res = render_browse_grid_workspace(
                        frame,
                        carousel_area,
                        view,
                        table_offset,
                        layout,
                        false,
                    );
                    render_browse_switcher_panel(frame, switcher_area, view, layout);
                    render_browse_mirrored_l_info(
                        frame,
                        info_arm_area,
                        synopsis_foot_area,
                        view,
                        layout,
                    );
                    res
                } else {
                    let workspace_area =
                        render_browse_top_tab_workspace(frame, padded_body, view, layout, true);

                    if workspace_area.width >= 40 && workspace_area.height >= 12 {
                        render_browse_grid_workspace(
                            frame,
                            workspace_area,
                            view,
                            table_offset,
                            layout,
                            true,
                        )
                    } else {
                        let cover_targets = render_seasonal_workspace(
                            frame,
                            workspace_area,
                            root.width,
                            view,
                            table_offset,
                            layout,
                        )
                        .into_iter()
                        .collect();
                        BrowseRenderResult {
                            cover_targets,
                            grid_cols: 4,
                            grid_visible_rows: 1,
                        }
                    }
                }
            },
            BrowseViewMode::Grid => {
                let workspace_area =
                    render_browse_top_tab_workspace(frame, padded_body, view, layout, false);
                if workspace_area.width >= 36 && workspace_area.height >= 12 {
                    render_browse_true_grid(frame, workspace_area, view, table_offset, layout)
                } else {
                    let cover_targets = render_seasonal_workspace(
                        frame,
                        workspace_area,
                        root.width,
                        view,
                        table_offset,
                        layout,
                    )
                    .into_iter()
                    .collect();
                    BrowseRenderResult {
                        cover_targets,
                        grid_cols: 4,
                        grid_visible_rows: 1,
                    }
                }
            },
            BrowseViewMode::List => {
                if root.width >= view.layout_cfg.compact_width
                    && view.layout_cfg.sidebar != SidebarPlacement::Hidden
                {
                    // List view mirrors Library: Spotlight (with full cover) over Table on one side,
                    // Browse section switcher sidebar on the configured side.
                    let sidebar_w = if root.width >= 112 {
                        view.layout_cfg.sidebar_width
                    } else {
                        view.layout_cfg.sidebar_width.min(23)
                    };
                    let cover_targets = match view.layout_cfg.sidebar {
                        SidebarPlacement::Right => {
                            let [content_area, _gutter, sidebar_area] = Layout::horizontal([
                                Constraint::Min(24),
                                Constraint::Length(1),
                                Constraint::Length(sidebar_w),
                            ])
                            .areas(padded_body);

                            let cover = render_seasonal_workspace(
                                frame,
                                content_area,
                                root.width,
                                view,
                                table_offset,
                                layout,
                            )
                            .into_iter()
                            .collect();
                            render_browse_switcher_panel(frame, sidebar_area, view, layout);
                            cover
                        },
                        SidebarPlacement::Left => {
                            let [sidebar_area, _gutter, content_area] = Layout::horizontal([
                                Constraint::Length(sidebar_w),
                                Constraint::Length(1),
                                Constraint::Min(24),
                            ])
                            .areas(padded_body);

                            render_browse_switcher_panel(frame, sidebar_area, view, layout);
                            render_seasonal_workspace(
                                frame,
                                content_area,
                                root.width,
                                view,
                                table_offset,
                                layout,
                            )
                            .into_iter()
                            .collect()
                        },
                        SidebarPlacement::Hidden => Vec::new(),
                    };
                    BrowseRenderResult {
                        cover_targets,
                        grid_cols: 4,
                        grid_visible_rows: 1,
                    }
                } else {
                    let workspace_area =
                        render_browse_top_tab_workspace(frame, padded_body, view, layout, true);

                    let cover_targets = render_seasonal_workspace(
                        frame,
                        workspace_area,
                        root.width,
                        view,
                        table_offset,
                        layout,
                    )
                    .into_iter()
                    .collect();
                    BrowseRenderResult {
                        cover_targets,
                        grid_cols: 4,
                        grid_visible_rows: 1,
                    }
                }
            },
        }
    } else {
        BrowseRenderResult {
            cover_targets: Vec::new(),
            grid_cols: 4,
            grid_visible_rows: 1,
        }
    };

    layout.footer_area = footer_area;
    render_seasonals_footer(frame, footer_area, view);
    res
}

fn render_browse_top_tab_workspace(
    frame: &mut Frame<'_>,
    area: Rect,
    view: &SeasonalsView<'_>,
    layout: &mut LayoutRegions,
    with_gap: bool,
) -> Rect {
    if with_gap && area.height >= 12 {
        let [switcher_area, _switcher_gap, main_area] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(1),
        ])
        .areas(area);
        layout.sidebar_pane = switcher_area;
        render_browse_tab_strip(frame, switcher_area, view, layout);
        main_area
    } else if area.height >= 3 {
        let [switcher_area, main_area] =
            Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(area);
        layout.sidebar_pane = switcher_area;
        render_browse_tab_strip(frame, switcher_area, view, layout);
        main_area
    } else {
        area
    }
}

fn render_browse_grid_workspace(
    frame: &mut Frame<'_>,
    content_area: Rect,
    view: &SeasonalsView<'_>,
    grid_offset: &mut usize,
    layout: &mut LayoutRegions,
    show_bottom_preview: bool,
) -> BrowseRenderResult {
    let (grid_area, preview_area) = if show_bottom_preview {
        let preview_h = if content_area.height >= 20 {
            5
        } else if content_area.height >= 15 {
            4
        } else {
            3
        };
        let [grid, preview] = Layout::vertical([Constraint::Min(8), Constraint::Length(preview_h)])
            .areas(content_area);
        layout.details_pane = preview;
        (grid, Some(preview))
    } else {
        (content_area, None)
    };

    layout.table_pane = grid_area;

    let palette = view.palette;
    let is_focused = !matches!(view.focus, FocusPane::Sidebar);
    let mut block = build_browse_container_block(grid_area, view, layout);
    let inner = block.inner(grid_area);

    let mut cover_targets = Vec::new();
    let mut grid_cols = 3usize;
    let grid_visible_rows = 1usize;

    if inner.width > 0 && inner.height > 0 && !view.visible_indices.is_empty() {
        // Horizontal poster shelf: derive card column count from the actual poster width at
        // `est_cover_h` (probing a decoded cover when available so real terminal font aspect
        // ratios are honored, otherwise ~1.3 cols/row for 2:3 posters in 1:2 cells).
        let est_cover_h = inner.height.saturating_sub(4);
        let probed_poster_w = view.visible_indices.iter().take(8).find_map(|&idx| {
            let media = view.items.get(idx)?;
            let (fw, _) = (view.cover_size)(media.id, Rect::new(0, 0, inner.width, est_cover_h))?;
            (fw >= 8).then_some(fw)
        });
        let est_poster_w =
            probed_poster_w.unwrap_or_else(|| ((u32::from(est_cover_h) * 13) / 10).max(12) as u16);
        let target_card_w = est_poster_w.saturating_add(3).clamp(18, 38);
        grid_cols = usize::from((inner.width + target_card_w / 2) / target_card_w).clamp(1, 6);

        let total = view.visible_indices.len();
        let selected = view.selected.min(total.saturating_sub(1));
        let (col_start, col_end) = compute_browse_window(total, selected, grid_cols, grid_offset);

        if total > grid_cols {
            let first_item = col_start + 1;
            let last_item = col_end.min(total);
            let left = if col_start > 0 { "◀ " } else { "" };
            let right = if col_end < total { " ▶" } else { "" };
            let cue = if grid_area.width >= 56 {
                format!(" {left}{first_item}–{last_item} of {total} · ←/→ scroll{right} ")
            } else if grid_area.width >= 40 {
                format!(" {left}{first_item}–{last_item} of {total}{right} ")
            } else {
                format!(" {left}{first_item}–{last_item}/{total}{right} ")
            };
            let cue_style = if is_focused {
                Style::default()
                    .fg(palette.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(palette.muted)
            };
            block = block.title_bottom(Line::styled(cue, cue_style).alignment(Alignment::Right));
        }

        frame.render_widget(block, grid_area);

        let cols_u16 = u16::try_from(grid_cols).unwrap_or(1);
        let usable_w = inner.width;
        let base_w = usable_w / cols_u16;
        let rem_w = usable_w % cols_u16;
        let card_h = inner.height;

        let mut card_slot = 0usize;
        for (c, abs_idx) in (col_start..col_end).enumerate() {
            let Some(&item_idx) = view.visible_indices.get(abs_idx) else {
                continue;
            };
            let Some(media) = view.items.get(item_idx) else {
                continue;
            };

            let c_u16 = u16::try_from(c).unwrap_or(0);
            let card_w = base_w + u16::from(c_u16 < rem_w);
            if card_w == 0 || card_h < 4 {
                continue;
            }
            let col_x = inner.x.saturating_add(c_u16 * base_w + c_u16.min(rem_w));
            let card_rect = Rect::new(col_x, inner.y, card_w, card_h);
            render_browse_poster_card(
                frame,
                card_rect,
                abs_idx,
                item_idx,
                media,
                abs_idx == selected,
                is_focused,
                true,
                view,
                layout,
                &mut card_slot,
                &mut cover_targets,
            );
        }

        render_browse_horizontal_scrollbar(
            frame,
            grid_area,
            total,
            grid_cols,
            *grid_offset,
            is_focused,
            palette,
        );
    } else {
        frame.render_widget(block, grid_area);
        if inner.width > 0 && inner.height > 0 {
            render_browse_empty_state(frame, inner, view);
        }
    }

    if let Some(preview_area) = preview_area {
        render_browse_grid_preview(frame, preview_area, view);
    }

    BrowseRenderResult {
        cover_targets,
        grid_cols,
        grid_visible_rows,
    }
}

/// AniList-style multi-row poster wall: rows of tightly framed portrait posters with clean
/// 2-line captions (colored status dot + wrapped title), vertical scrollbar, and Enter/'i'
/// opening the `MediaDetail` popup modal.
fn render_browse_true_grid(
    frame: &mut Frame<'_>,
    grid_area: Rect,
    view: &SeasonalsView<'_>,
    row_offset: &mut usize,
    layout: &mut LayoutRegions,
) -> BrowseRenderResult {
    layout.table_pane = grid_area;
    layout.details_pane = Rect::default();
    layout.details_info_area = Rect::default();

    let palette = view.palette;
    let is_focused = !matches!(view.focus, FocusPane::Sidebar);
    let mut block = build_browse_container_block(grid_area, view, layout)
        .borders(Borders::TOP)
        .padding(Padding::ZERO);
    let inner = block.inner(grid_area);

    let mut cover_targets = Vec::new();
    let mut grid_cols = 4usize;
    let mut grid_visible_rows = 2usize;

    if inner.width > 0 && inner.height > 0 && !view.visible_indices.is_empty() {
        grid_visible_rows = if inner.height >= 52 {
            3
        } else if inner.height >= 20 {
            2
        } else {
            1
        };
        let rows_u16 = u16::try_from(grid_visible_rows).unwrap_or(1);
        let row_h = (inner.height / rows_u16).max(4);
        let est_cover_h = row_h.saturating_sub(4).max(4);
        let probed_poster_w = view.visible_indices.iter().take(8).find_map(|&idx| {
            let media = view.items.get(idx)?;
            let (fw, _) = (view.cover_size)(media.id, Rect::new(0, 0, inner.width, est_cover_h))?;
            (fw >= 8).then_some(fw)
        });
        let est_poster_w =
            probed_poster_w.unwrap_or_else(|| ((u32::from(est_cover_h) * 13) / 10).max(12) as u16);
        let target_card_w = est_poster_w.saturating_add(4).clamp(19, 34);
        let max_cols = if inner.width <= 165 { 5 } else { 7 };
        grid_cols =
            usize::from((inner.width + target_card_w / 2) / target_card_w).clamp(2, max_cols);

        let total = view.visible_indices.len();
        let selected = view.selected.min(total.saturating_sub(1));
        let total_rows = total.div_ceil(grid_cols);
        let selected_row = selected / grid_cols;
        let (row_start, row_end) =
            compute_browse_window(total_rows, selected_row, grid_visible_rows, row_offset);

        let scrollbar_w = u16::from(total_rows > grid_visible_rows && inner.width > 8);
        let cards_w = inner.width.saturating_sub(scrollbar_w);

        let first_item = row_start * grid_cols + 1;
        let last_item = (row_end * grid_cols).min(total);
        if grid_area.width >= 56 {
            let mut spans = Vec::with_capacity(4);
            if view.sort != BrowseSort::Default {
                spans.push(Span::styled(
                    format!(" Sort: {} · ", view.sort.label()),
                    Style::default().fg(palette.accent),
                ));
            }
            let range = format!("{first_item}–{last_item} of {total}");
            let cue = if grid_area.width >= 76 {
                format!("{range} · Enter/i Details ")
            } else {
                format!("{range} ")
            };
            spans.push(Span::styled(
                cue,
                if is_focused {
                    Style::default()
                        .fg(palette.accent)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(palette.muted)
                },
            ));
            block = block.title_top(Line::from(spans).alignment(Alignment::Right));
        }

        frame.render_widget(block, grid_area);

        let cols_u16 = u16::try_from(grid_cols).unwrap_or(1);
        let base_w = cards_w / cols_u16;
        let rem_w = cards_w % cols_u16;
        let extra_h = inner.height % rows_u16;

        let mut card_slot = 0usize;
        for (r_vis, r) in (row_start..row_end).enumerate() {
            let r_u16 = u16::try_from(r_vis).unwrap_or(0);
            let card_h = row_h + u16::from(r_u16 < extra_h);
            let row_y = inner.y.saturating_add(r_u16 * row_h + r_u16.min(extra_h));

            for c in 0..grid_cols {
                let abs_idx = r * grid_cols + c;
                if abs_idx >= total {
                    break;
                }
                let Some(&item_idx) = view.visible_indices.get(abs_idx) else {
                    continue;
                };
                let Some(media) = view.items.get(item_idx) else {
                    continue;
                };
                let c_u16 = u16::try_from(c).unwrap_or(0);
                let card_w = base_w + u16::from(c_u16 < rem_w);
                if card_w == 0 || card_h < 4 {
                    continue;
                }
                let col_x = inner.x.saturating_add(c_u16 * base_w + c_u16.min(rem_w));
                let card_rect = Rect::new(col_x, row_y, card_w, card_h);
                render_browse_poster_card(
                    frame,
                    card_rect,
                    abs_idx,
                    item_idx,
                    media,
                    abs_idx == selected,
                    is_focused,
                    false,
                    view,
                    layout,
                    &mut card_slot,
                    &mut cover_targets,
                );
            }
        }

        render_browse_scrollbar(
            frame,
            grid_area,
            total_rows,
            grid_visible_rows,
            *row_offset,
            is_focused,
            palette,
        );
    } else {
        frame.render_widget(block, grid_area);
        if inner.width > 0 && inner.height > 0 {
            render_browse_empty_state(frame, inner, view);
        }
    }

    BrowseRenderResult {
        cover_targets,
        grid_cols,
        grid_visible_rows,
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "shared poster card renderer for Carousel and True Grid modes"
)]
fn render_browse_poster_card(
    frame: &mut Frame<'_>,
    card_rect: Rect,
    abs_idx: usize,
    item_idx: usize,
    media: &CatalogMedia,
    is_selected: bool,
    is_focused: bool,
    show_rank_meta: bool,
    view: &SeasonalsView<'_>,
    layout: &mut LayoutRegions,
    card_slot: &mut usize,
    cover_targets: &mut Vec<(MediaId, Rect)>,
) {
    let palette = view.palette;
    if *card_slot < layout.grid_cards.len() {
        layout.grid_cards[*card_slot] = Some((card_rect, abs_idx));
        *card_slot += 1;
    }

    // Keep unselected cards borderless (with matching 1-cell padding) so posters
    // float cleanly without boxy clutter and never shift size when selection moves.
    let card_block = if is_selected {
        let border_style = if is_focused {
            Style::default()
                .fg(view.spotlight_accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(palette.accent)
        };
        styled_block(view.layout_cfg.border_style).border_style(border_style)
    } else {
        Block::default().padding(Padding::uniform(1))
    };
    let card_inner = card_block.inner(card_rect);
    frame.render_widget(card_block, card_rect);

    if card_inner.width == 0 || card_inner.height == 0 {
        return;
    }

    let text_h = 2u16.min(card_inner.height);
    let max_cover_h = card_inner.height.saturating_sub(text_h);
    let text_y = card_inner.bottom().saturating_sub(text_h);
    if max_cover_h >= 3 && card_inner.width >= 4 {
        // Fit cover to exact rendered cell dimensions (from decoded protocol when
        // available, otherwise 2:3 poster aspect in ~1:2 cells) and anchor its bottom
        // flush with `text_y` so width-clamped or tall-font covers leave zero blank
        // rows between the image and its title.
        let max_box = Rect::new(0, 0, card_inner.width, max_cover_h);
        let (cover_w, cover_h) = if let Some((fw, fh)) = (view.cover_size)(media.id, max_box) {
            (fw.min(card_inner.width), fh.min(max_cover_h))
        } else {
            let ideal_w = ((u32::from(max_cover_h) * 13) / 10).max(8) as u16;
            if ideal_w <= card_inner.width {
                (ideal_w, max_cover_h)
            } else {
                let fitted_h = ((u32::from(card_inner.width) * 10) / 13)
                    .clamp(3, u32::from(max_cover_h)) as u16;
                (card_inner.width, fitted_h)
            }
        };
        let cover_x = card_inner
            .x
            .saturating_add(card_inner.width.saturating_sub(cover_w) / 2);
        let cover_y = text_y.saturating_sub(cover_h);
        cover_targets.push((media.id, Rect::new(cover_x, cover_y, cover_w, cover_h)));
    }

    let text_area = Rect::new(card_inner.x, text_y, card_inner.width, text_h);
    let inner_w = usize::from(card_inner.width);

    let dot_color = (view.library_lookup)(media.id).map(|s| status_badge_color(s, palette));
    let title_style = if is_selected {
        Style::default()
            .fg(view.spotlight_accent)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(palette.text)
    };

    if !show_rank_meta {
        // AniList Grid caption: status dot + clean 2-line wrapped title.
        let first_budget = if dot_color.is_some() {
            inner_w.saturating_sub(2)
        } else {
            inner_w
        };
        let mut wrapped = wrap_text_lines(&media.title, first_budget, usize::from(text_h));
        if wrapped.is_empty() {
            wrapped.push(String::new());
        }
        let mut card_lines = Vec::with_capacity(2);
        let mut line1_spans = Vec::with_capacity(2);
        if let Some(color) = dot_color {
            line1_spans.push(Span::styled(
                "● ",
                Style::default().fg(color).add_modifier(Modifier::BOLD),
            ));
        }
        line1_spans.push(Span::styled(wrapped[0].clone(), title_style));
        card_lines.push(Line::from(line1_spans));
        if text_h >= 2
            && let Some(line2) = wrapped.get(1)
        {
            card_lines.push(Line::styled(line2.clone(), title_style));
        }
        frame.render_widget(Paragraph::new(card_lines), text_area);
        return;
    }

    let title_budget = if dot_color.is_some() {
        inner_w.saturating_sub(2)
    } else {
        inner_w
    };
    let truncated_title = truncate_chars(&media.title, title_budget);
    let mut title_spans = Vec::with_capacity(2);
    if let Some(color) = dot_color {
        title_spans.push(Span::styled(
            "● ",
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ));
    }
    title_spans.push(Span::styled(truncated_title, title_style));

    let mut card_lines = Vec::with_capacity(2);
    card_lines.push(Line::from(title_spans));

    if text_h >= 2 {
        let rank_style = match item_idx {
            0 => Style::default()
                .fg(palette.accent)
                .add_modifier(Modifier::BOLD),
            1 => Style::default()
                .fg(palette.warning)
                .add_modifier(Modifier::BOLD),
            2 => Style::default()
                .fg(palette.secondary)
                .add_modifier(Modifier::BOLD),
            _ => Style::default().fg(palette.muted),
        };
        let mut meta_spans = Vec::with_capacity(5);
        meta_spans.push(Span::styled(format!("#{}", item_idx + 1), rank_style));
        if inner_w >= 14 {
            meta_spans.push(Span::styled(" · ", Style::default().fg(palette.border)));
            meta_spans.push(Span::styled(
                media.format_display(),
                Style::default().fg(palette.muted),
            ));
        }
        if let Some(score) = media.average_score {
            meta_spans.push(Span::styled(" · ", Style::default().fg(palette.border)));
            meta_spans.push(Span::styled(
                format!("{score}%"),
                Style::default()
                    .fg(score_tier_color(score, palette))
                    .add_modifier(Modifier::BOLD),
            ));
        }
        card_lines.push(Line::from(meta_spans));
    }

    frame.render_widget(Paragraph::new(card_lines), text_area);
}

fn render_browse_grid_preview(frame: &mut Frame<'_>, area: Rect, view: &SeasonalsView<'_>) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let palette = view.palette;
    let border_color = if view.selected_media.is_some() {
        view.spotlight_accent
    } else {
        palette.border
    };
    let block = styled_block(view.layout_cfg.border_style)
        .padding(Padding::horizontal(1))
        .border_style(Style::default().fg(border_color));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let Some(media) = view.selected_media else {
        let msg = if view.loading {
            "Loading Browse catalog..."
        } else {
            "Select a card above to inspect or add to your list"
        };
        frame.render_widget(
            Paragraph::new(Line::styled(msg, Style::default().fg(palette.muted))),
            inner,
        );
        return;
    };

    let unit = view.media_type.unit_short_lower();
    let count_text = match media.episodes {
        Some(n) => format!("{n} {unit}"),
        None => format!("? {unit}"),
    };
    let mut row1 = Vec::with_capacity(12);
    row1.push(Span::styled(
        media.title.as_str(),
        Style::default()
            .fg(view.spotlight_accent)
            .add_modifier(Modifier::BOLD),
    ));
    row1.push(Span::styled("  ·  ", Style::default().fg(palette.border)));
    row1.push(Span::styled(
        media.format_display(),
        Style::default().fg(palette.text),
    ));
    row1.push(Span::styled(" · ", Style::default().fg(palette.border)));
    row1.push(Span::styled(count_text, Style::default().fg(palette.text)));
    if let Some(score) = media.average_score {
        row1.push(Span::styled(" · ", Style::default().fg(palette.border)));
        row1.push(Span::styled(
            format!("{score}% "),
            Style::default()
                .fg(score_tier_color(score, palette))
                .add_modifier(Modifier::BOLD),
        ));
        row1.push(Span::styled(
            score_micro_bar(score),
            Style::default().fg(score_tier_color(score, palette)),
        ));
    }
    if let Some(pop) = media.popularity.filter(|&p| p >= 1_000) {
        row1.push(Span::styled(" · ", Style::default().fg(palette.border)));
        row1.push(Span::styled(
            format!("{} fans", format_popularity_compact(pop)),
            Style::default().fg(palette.muted),
        ));
    }

    let key_style = Style::default()
        .fg(view.spotlight_accent)
        .add_modifier(Modifier::BOLD);
    let action_line = if let Some(status) = view.selected_library_status {
        Line::from(vec![
            Span::styled(
                format!("✓ {}   ", status.label_for(view.media_type)),
                Style::default()
                    .fg(palette.success)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("a", key_style),
            Span::styled(" Move  ", Style::default().fg(palette.text)),
            Span::styled("o", key_style),
            Span::styled(" Web", Style::default().fg(palette.text)),
        ])
    } else {
        Line::from(vec![
            Span::styled("p", key_style),
            Span::styled(" Plan  ", Style::default().fg(palette.text)),
            Span::styled("a", key_style),
            Span::styled(" List  ", Style::default().fg(palette.text)),
            Span::styled("o", key_style),
            Span::styled(" Web", Style::default().fg(palette.text)),
        ])
    };

    let mut lines = Vec::with_capacity(3);
    lines.push(Line::from(row1));
    if inner.height >= 2 {
        let genres = join_genres_cow(&media.genres, 4, "");
        let mut row2 = Vec::with_capacity(4);
        if !genres.is_empty() {
            row2.push(Span::styled(genres, Style::default().fg(palette.secondary)));
        }
        let desc = media.description_text.trim();
        if !desc.is_empty() {
            if !row2.is_empty() {
                row2.push(Span::styled("  ·  ", Style::default().fg(palette.border)));
            }
            let one_line: String = desc
                .chars()
                .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
                .take(usize::from(inner.width))
                .collect();
            row2.push(Span::styled(one_line, Style::default().fg(palette.muted)));
        }
        lines.push(Line::from(row2));
    }
    if inner.height >= 3 {
        lines.push(action_line);
    }

    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_seasonal_workspace(
    frame: &mut Frame<'_>,
    content_area: Rect,
    root_width: u16,
    view: &SeasonalsView<'_>,
    table_offset: &mut usize,
    layout: &mut LayoutRegions,
) -> Option<(MediaId, Rect)> {
    if content_area.width == 0 || content_area.height == 0 {
        return None;
    }
    let details_pct = if view.layout_cfg.details_ratio == 44 && content_area.height < 24 {
        46
    } else {
        view.layout_cfg.details_ratio
    };
    let table_pct = 100 - details_pct;

    match view.layout_cfg.details_position {
        DetailsPlacement::Hidden => {
            layout.details_pane = Rect::default();
            layout.table_pane = content_area;
            render_seasonals_table(frame, content_area, view, table_offset, layout);
            None
        },
        DetailsPlacement::Top => {
            let [details_area, table_area] = Layout::vertical([
                Constraint::Percentage(details_pct),
                Constraint::Percentage(table_pct),
            ])
            .areas(content_area);

            layout.details_pane = details_area;
            layout.table_pane = table_area;

            let cover = render_seasonal_details(frame, details_area, root_width, view, layout);
            render_seasonals_table(frame, table_area, view, table_offset, layout);
            cover
        },
        DetailsPlacement::Bottom => {
            let [table_area, details_area] = Layout::vertical([
                Constraint::Percentage(table_pct),
                Constraint::Percentage(details_pct),
            ])
            .areas(content_area);

            layout.table_pane = table_area;
            layout.details_pane = details_area;

            render_seasonals_table(frame, table_area, view, table_offset, layout);
            render_seasonal_details(frame, details_area, root_width, view, layout)
        },
    }
}

fn render_browse_mirrored_l_info(
    frame: &mut Frame<'_>,
    right_arm: Rect,
    bottom_foot: Rect,
    view: &SeasonalsView<'_>,
    layout: &mut LayoutRegions,
) {
    if right_arm.width < 4
        || right_arm.height < 3
        || bottom_foot.width < 4
        || bottom_foot.height < 3
    {
        return;
    }

    layout.details_info_area = right_arm;
    layout.details_pane = bottom_foot;

    let palette = view.palette;
    let is_focused = matches!(view.focus, FocusPane::Details);
    let border_color = if is_focused {
        view.spotlight_accent
    } else {
        palette.border
    };
    let title_color = if is_focused {
        view.spotlight_accent
    } else {
        palette.muted
    };

    draw_mirrored_l_border(
        frame,
        right_arm,
        bottom_foot,
        border_color,
        title_color,
        palette,
        view.selected_media.is_some(),
    );

    let meta_inner = Rect::new(
        right_arm.x.saturating_add(2),
        right_arm.y.saturating_add(1),
        right_arm.width.saturating_sub(4),
        right_arm.height.saturating_sub(1),
    );
    let syn_inner = Rect::new(
        bottom_foot.x.saturating_add(2),
        bottom_foot.y.saturating_add(1),
        bottom_foot.width.saturating_sub(4),
        bottom_foot.height.saturating_sub(2),
    );

    let Some(media) = view.selected_media else {
        let msg = if view.loading {
            if view.section.supports_season_step() {
                format!("Loading {} {} anime...", view.season, view.year)
            } else {
                format!(
                    "Loading {} {}...",
                    view.section.label().to_lowercase(),
                    view.media_type.noun_plural()
                )
            }
        } else {
            "Select a title to inspect".to_owned()
        };
        if syn_inner.width > 0 && syn_inner.height > 0 {
            let v_pad = syn_inner.height / 2;
            let msg_area = Rect::new(
                syn_inner.x,
                syn_inner.y.saturating_add(v_pad),
                syn_inner.width,
                1,
            );
            frame.render_widget(
                Paragraph::new(Line::styled(msg, Style::default().fg(palette.muted)))
                    .alignment(Alignment::Center),
                msg_area,
            );
        }
        return;
    };

    // Vertical arm (top-right): structured Metadata + bottom-anchored Quick Actions
    if meta_inner.width > 0 && meta_inner.height > 0 {
        let w = usize::from(meta_inner.width);
        let rank = view
            .visible_indices
            .get(
                view.selected
                    .min(view.visible_indices.len().saturating_sub(1)),
            )
            .map(|&idx| idx + 1);
        let action_line = build_browse_info_action_line(media, view);
        if meta_inner.height >= 12 {
            let (body_area, action_rule, action_area) = if meta_inner.height >= 15 {
                let [body, sep, act] = Layout::vertical([
                    Constraint::Min(1),
                    Constraint::Length(1),
                    Constraint::Length(1),
                ])
                .areas(meta_inner);
                (body, Some(sep), act)
            } else {
                let [body, act] =
                    Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(meta_inner);
                (body, None, act)
            };
            let meta_lines =
                build_browse_info_meta_lines(media, view, w, body_area.height, rank, false);
            frame.render_widget(Paragraph::new(meta_lines), body_area);
            if let Some(sep) = action_rule {
                super::render_horiz_rule(frame, sep, palette.border);
            }
            frame.render_widget(Paragraph::new(action_line), action_area);
        } else {
            let mut meta_lines =
                build_browse_info_meta_lines(media, view, w, meta_inner.height, rank, true);
            meta_lines.push(action_line);
            frame.render_widget(Paragraph::new(meta_lines), meta_inner);
        }
    }

    // Horizontal foot (bottom-right, full width): scrollable Synopsis
    if syn_inner.width > 0 && syn_inner.height > 0 {
        let desc = media.description_text.trim();
        if desc.is_empty() {
            frame.render_widget(
                Paragraph::new(Line::styled(
                    "No synopsis available.",
                    Style::default().fg(palette.muted),
                )),
                syn_inner,
            );
        } else {
            let total_lines = estimate_wrapped_lines(desc, usize::from(syn_inner.width));
            let viewport_lines = usize::from(syn_inner.height);
            let desc_widget = Paragraph::new(desc)
                .style(Style::default().fg(palette.text))
                .wrap(Wrap { trim: true })
                .scroll((view.description_scroll, 0));
            frame.render_widget(desc_widget, syn_inner);
            if total_lines > viewport_lines {
                render_browse_scrollbar(
                    frame,
                    bottom_foot,
                    total_lines,
                    viewport_lines,
                    usize::from(view.description_scroll),
                    is_focused,
                    palette,
                );
            }
        }
    }
}

/// Draws a unified mirrored-L (`┘`) rounded border spanning `right_arm` (top-right) and
/// `bottom_foot` (bottom-right), with `" Info "` on the top edge, `" Synopsis "` on the
/// step edge, and optional `" J/K scroll "` on the bottom-right edge.
fn draw_mirrored_l_border(
    frame: &mut Frame<'_>,
    right_arm: Rect,
    bottom_foot: Rect,
    border_color: Color,
    title_color: Color,
    palette: ThemePalette,
    show_scroll_hint: bool,
) {
    let buf = frame.buffer_mut();
    let b_style = Style::default().fg(border_color);
    let t_style = Style::default()
        .fg(title_color)
        .add_modifier(Modifier::BOLD);

    let rx = right_arm.x;
    let ty = right_arm.y;
    let fx = bottom_foot.x;
    let by = bottom_foot.y;
    let r_edge = right_arm.right().saturating_sub(1);
    let b_edge = bottom_foot.bottom().saturating_sub(1);

    let set = |buf: &mut ratatui::buffer::Buffer, x: u16, y: u16, sym: &str, style: Style| {
        if let Some(cell) = buf.cell_mut((x, y)) {
            cell.set_symbol(sym).set_style(style);
        }
    };

    // Top edge of right arm: ╭─ Info ───╮
    set(buf, rx, ty, "╭", b_style);
    for x in (rx + 1)..r_edge {
        set(buf, x, ty, "─", b_style);
    }
    set(buf, r_edge, ty, "╮", b_style);
    buf.set_stringn(
        rx.saturating_add(1),
        ty,
        " Info ",
        usize::from(r_edge.saturating_sub(rx + 1)),
        t_style,
    );

    // Left edge of right arm down to concave inner corner at (rx, by)
    for y in (ty + 1)..by {
        set(buf, rx, y, "│", b_style);
    }

    // Step edge of bottom foot: ╭─ Synopsis ───╯ (concave corner meets left wall of right_arm)
    if fx < rx {
        set(buf, fx, by, "╭", b_style);
        for x in (fx + 1)..rx {
            set(buf, x, by, "─", b_style);
        }
        set(buf, rx, by, "╯", b_style);
        buf.set_stringn(
            fx.saturating_add(1),
            by,
            " Synopsis ",
            usize::from(rx.saturating_sub(fx + 1)),
            t_style,
        );
    } else {
        set(buf, rx, by, "│", b_style);
    }

    // Subtle dim horizontal separator between the Info arm above and Synopsis foot below
    let sep_style = Style::default()
        .fg(palette.border)
        .add_modifier(Modifier::DIM);
    let sep_start = rx.saturating_add(2);
    let sep_end = r_edge.saturating_sub(1);
    for x in sep_start..sep_end {
        set(buf, x, by, "─", sep_style);
    }

    // Left edge of bottom foot
    for y in (by + 1)..b_edge {
        set(buf, fx, y, "│", b_style);
    }

    // Bottom edge of bottom foot: ╰────── J/K scroll ─╯
    set(buf, fx, b_edge, "╰", b_style);
    for x in (fx + 1)..r_edge {
        set(buf, x, b_edge, "─", b_style);
    }
    set(buf, r_edge, b_edge, "╯", b_style);

    if show_scroll_hint {
        let hint = " J/K scroll ";
        let hint_len = hint.len() as u16;
        let inner_w = r_edge.saturating_sub(fx + 1);
        if inner_w > hint_len + 2 {
            let hx = r_edge.saturating_sub(hint_len);
            buf.set_stringn(
                hx,
                b_edge,
                hint,
                usize::from(hint_len),
                Style::default().fg(palette.muted),
            );
        }
    }

    // Continuous full-height right edge
    for y in (ty + 1)..b_edge {
        set(buf, r_edge, y, "│", b_style);
    }
}

fn build_browse_info_meta_lines<'a>(
    media: &'a CatalogMedia,
    view: &SeasonalsView<'_>,
    w: usize,
    avail_h: u16,
    rank: Option<usize>,
    compact_inline_actions: bool,
) -> Vec<Line<'a>> {
    let palette = view.palette;
    let mut lines: Vec<Line<'a>> = Vec::with_capacity(14);

    // 1. Identity block: Title (2-3 lines) + italic Alt title
    let title_max_lines = if avail_h >= 15 { 3 } else { 2 };
    let title_style = Style::default()
        .fg(view.spotlight_accent)
        .add_modifier(Modifier::BOLD);
    for chunk in wrap_text_lines(&media.title, w, title_max_lines) {
        lines.push(Line::styled(chunk, title_style));
    }

    if let Some(alt) = media.alt_title.as_deref().filter(|s| !s.is_empty()) {
        lines.push(Line::styled(
            truncate_chars(alt, w).into_owned(),
            Style::default()
                .fg(palette.muted)
                .add_modifier(Modifier::ITALIC),
        ));
    }

    // Subtle divider between Header and Release/Rating block when vertical space allows.
    if avail_h >= 11 && w > 0 {
        let rule = "─".repeat(w.min(64));
        lines.push(Line::styled(rule, Style::default().fg(palette.border)));
    }

    // 2. Release & Rating block: Format · Episodes · Status, Score · Fans, Next airing
    let unit = view.media_type.unit_short_lower();
    let count_text = match media.episodes {
        Some(n) => format!("{n} {unit}"),
        None => format!("? {unit}"),
    };
    let pill_style = if palette.surface != Color::Reset && palette.surface != palette.background {
        Style::default()
            .bg(palette.surface)
            .fg(palette.text)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .fg(palette.text)
            .add_modifier(Modifier::BOLD)
    };
    lines.push(Line::from(vec![
        Span::styled(format!(" {} ", media.format_display()), pill_style),
        Span::raw("  "),
        Span::styled(count_text, Style::default().fg(palette.text)),
        Span::styled(" · ", Style::default().fg(palette.muted)),
        Span::styled(
            media.release_status_display().into_owned(),
            Style::default().fg(palette.secondary),
        ),
    ]));

    let mut score_spans = Vec::with_capacity(6);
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
        score_spans.push(Span::styled(" · ", Style::default().fg(palette.muted)));
        score_spans.push(Span::styled(
            format!("{} fans", format_popularity_compact(pop)),
            Style::default().fg(palette.muted),
        ));
    }
    lines.push(Line::from(score_spans));

    if media.release_status == "RELEASING"
        && let Some(next) = media.next_airing
        && let Some(countdown) = next.countdown_display(view.now_unix)
    {
        lines.push(Line::from(vec![
            Span::styled("Next  ", Style::default().fg(palette.muted)),
            Span::styled(
                format!("Ep {} in {countdown}", next.episode),
                Style::default()
                    .fg(palette.accent)
                    .add_modifier(Modifier::BOLD),
            ),
        ]));
    }

    // 3. Catalog Details block: 1-row visual break when height allows, then Rank/Season, Studio, Genres
    if avail_h >= 13 {
        lines.push(Line::default());
    }

    if avail_h >= 10 {
        let mut rank_spans = Vec::with_capacity(4);
        if let Some(r) = rank {
            rank_spans.push(Span::styled(
                format!("#{r} "),
                Style::default()
                    .fg(palette.accent)
                    .add_modifier(Modifier::BOLD),
            ));
            rank_spans.push(Span::styled(
                view.section.label(),
                Style::default().fg(palette.muted),
            ));
        }
        if let (Some(season), Some(year)) = (media.season, media.season_year) {
            if !rank_spans.is_empty() {
                rank_spans.push(Span::styled(" · ", Style::default().fg(palette.muted)));
            }
            rank_spans.push(Span::styled(
                format!("{season} {year}"),
                Style::default().fg(palette.text),
            ));
        } else if let Some(year) = media.season_year {
            if !rank_spans.is_empty() {
                rank_spans.push(Span::styled(" · ", Style::default().fg(palette.muted)));
            }
            rank_spans.push(Span::styled(
                year.to_string(),
                Style::default().fg(palette.text),
            ));
        }
        if !rank_spans.is_empty() {
            lines.push(Line::from(rank_spans));
        }
    }

    if avail_h >= 12
        && let Some(studio) = media.studio.as_deref().filter(|s| !s.is_empty())
    {
        lines.push(Line::from(vec![
            Span::styled("Studio  ", Style::default().fg(palette.muted)),
            Span::styled(
                truncate_chars(studio, w.saturating_sub(8)).into_owned(),
                Style::default().fg(palette.text),
            ),
        ]));
    }

    let genres = join_genres_cow(&media.genres, 5, "No genres listed");
    for chunk in wrap_text_lines(&genres, w, 2) {
        lines.push(Line::styled(chunk, Style::default().fg(palette.muted)));
    }

    if compact_inline_actions && avail_h >= 9 {
        lines.push(Line::default());
    }

    lines
}

fn build_browse_info_action_line<'a>(
    media: &'a CatalogMedia,
    view: &SeasonalsView<'_>,
) -> Line<'a> {
    let palette = view.palette;
    let key_style = Style::default()
        .fg(view.spotlight_accent)
        .add_modifier(Modifier::BOLD);
    let label_style = Style::default().fg(palette.text);
    let muted_style = Style::default().fg(palette.muted);
    let (web_key_style, web_lbl_style) = if media.site_url.is_some() {
        (key_style, label_style)
    } else {
        (muted_style, muted_style)
    };

    if let Some(status) = view.selected_library_status {
        let status_label = format!("✓ {}", status.label_for(view.media_type));
        let status_color = status_badge_color(status, palette);
        Line::from(vec![
            Span::styled(
                format!("{status_label}   "),
                Style::default()
                    .fg(status_color)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("a", key_style),
            Span::styled(" Move   ", label_style),
            Span::styled("o", web_key_style),
            Span::styled(" AniList", web_lbl_style),
        ])
    } else {
        Line::from(vec![
            Span::styled("p", key_style),
            Span::styled(" Plan   ", label_style),
            Span::styled("a", key_style),
            Span::styled(" List   ", label_style),
            Span::styled("o", web_key_style),
            Span::styled(" AniList", web_lbl_style),
        ])
    }
}

fn render_browse_switcher_panel(
    frame: &mut Frame<'_>,
    area: Rect,
    view: &SeasonalsView<'_>,
    layout: &mut LayoutRegions,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }

    layout.sidebar_pane = area;

    let palette = view.palette;
    let is_focused = matches!(view.focus, FocusPane::Sidebar);
    let block = styled_block(view.layout_cfg.border_style)
        .padding(Padding::horizontal(1))
        .title(Line::styled(
            " Browse ",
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
    let sections = BrowseSection::sections_for(view.media_type);
    let lists_h = (sections.len() as u16).min(inner.height);
    let [lists_area, meta_area] =
        Layout::vertical([Constraint::Length(lists_h), Constraint::Min(0)]).areas(inner);

    layout.sidebar_lists = lists_area;

    const MARKER_HOTKEY_SPACE_WIDTH: usize = 3;
    let mut list_items = Vec::with_capacity(sections.len());
    let mut visual_selected = None;

    for (idx, &section) in sections.iter().enumerate() {
        let is_active = section == view.section;
        let is_cursor = is_focused && is_active;
        if is_cursor {
            visual_selected = Some(idx);
        }

        let hotkey = idx + 1;
        let count_str: Cow<'static, str> = match view.section_counts.get(idx).copied().flatten() {
            Some(c) => Cow::Owned(c.to_string()),
            None => Cow::Borrowed("—"),
        };
        let marker = if is_active { "▌" } else { " " };
        let label = section.label();

        let prefix_width = MARKER_HOTKEY_SPACE_WIDTH + label.chars().count();
        let pad = width.saturating_sub(prefix_width + count_str.chars().count());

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

    if width >= 14 && meta_area.height >= 2 {
        let mut lines = Vec::with_capacity(4);
        lines.push(Line::styled(
            "─".repeat(width),
            Style::default().fg(palette.border),
        ));
        let row = |label: &'static str, value: Cow<'_, str>, accent_val: bool| -> Line<'_> {
            let pad = width.saturating_sub(2 + label.len() + value.chars().count());
            Line::from(vec![
                Span::styled(format!("  {label}"), Style::default().fg(palette.muted)),
                Span::raw(" ".repeat(pad)),
                Span::styled(
                    value.into_owned(),
                    Style::default()
                        .fg(if accent_val {
                            palette.accent
                        } else {
                            palette.text
                        })
                        .add_modifier(Modifier::BOLD),
                ),
            ])
        };
        if view.media_type == MediaType::Anime {
            lines.push(row(
                "Season",
                Cow::Owned(format!("{} {}", view.season, view.year)),
                false,
            ));
        }
        if meta_area.height >= 3 {
            lines.push(row(
                "Sort",
                Cow::Borrowed(view.sort.label()),
                view.sort != BrowseSort::Default,
            ));
        }
        if meta_area.height >= 4 && view.hide_in_library {
            lines.push(row("Filter", Cow::Borrowed("Discover"), true));
        }
        frame.render_widget(Paragraph::new(lines), meta_area);
    }
}

fn estimate_wrapped_lines(text: &str, width: usize) -> usize {
    if width == 0 {
        return 0;
    }
    let mut total = 0usize;
    for raw_line in text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            total += 1;
            continue;
        }
        let mut line_len = 0usize;
        let mut line_count = 1usize;
        for word in trimmed.split_whitespace() {
            let word_len = word.chars().count();
            let sep = usize::from(line_len > 0);
            if line_len + sep + word_len <= width {
                line_len += sep + word_len;
            } else {
                line_count += 1;
                line_len = word_len.min(width);
            }
        }
        total += line_count;
    }
    total
}

pub(super) fn wrap_text_lines(text: &str, max_width: usize, max_lines: usize) -> Vec<String> {
    if max_width == 0 || max_lines == 0 {
        return Vec::new();
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if max_lines == 1 || trimmed.chars().count() <= max_width {
        return vec![truncate_chars(trimmed, max_width).into_owned()];
    }

    let mut lines = Vec::with_capacity(max_lines);
    let mut current = String::new();
    let mut current_len = 0usize;
    let mut words = trimmed.split_whitespace().peekable();

    while let Some(word) = words.next() {
        let word_len = word.chars().count();
        let sep_len = usize::from(!current.is_empty());
        if current_len + sep_len + word_len <= max_width {
            if sep_len > 0 {
                current.push(' ');
            }
            current.push_str(word);
            current_len += sep_len + word_len;
        } else if lines.len() + 1 < max_lines {
            if current.is_empty() {
                lines.push(truncate_chars(word, max_width).into_owned());
            } else {
                lines.push(std::mem::take(&mut current));
                current_len = 0;
                if word_len <= max_width {
                    current.push_str(word);
                    current_len = word_len;
                } else {
                    lines.push(truncate_chars(word, max_width).into_owned());
                }
            }
        } else {
            if sep_len > 0 {
                current.push(' ');
            }
            current.push_str(word);
            for rest in words {
                current.push(' ');
                current.push_str(rest);
            }
            lines.push(truncate_chars(&current, max_width).into_owned());
            return lines;
        }
    }

    if !current.is_empty() && lines.len() < max_lines {
        lines.push(current);
    }
    lines
}

fn render_browse_tab_strip(
    frame: &mut Frame<'_>,
    area: Rect,
    view: &SeasonalsView<'_>,
    layout: &mut LayoutRegions,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }

    let palette = view.palette;
    let block = Block::default()
        .padding(Padding::horizontal(1))
        .style(Style::default().bg(view.canvas_bg));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 {
        return;
    }

    let sections = BrowseSection::sections_for(view.media_type);
    let is_focused = matches!(view.focus, FocusPane::Sidebar);
    let budget = inner.width as usize;

    let count_strs: Vec<Option<String>> = (0..sections.len())
        .map(|idx| {
            view.section_counts
                .get(idx)
                .copied()
                .flatten()
                .map(|c| c.to_string())
        })
        .collect();

    let sep_wide = "   ";
    let sep_tight = "  ";

    let is_grid = view.view_mode == BrowseViewMode::Grid;
    // Tier 1: "▌1 Trending Now 25   2 This Season 25 ..." (or without numbers in Grid)
    let tier1_w: usize = sections
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let marker_hotkey = if is_grid {
                usize::from(*s == view.section)
            } else if *s == view.section {
                3
            } else {
                2
            };
            let count_w = count_strs[i].as_ref().map_or(0, |c| 1 + c.len());
            marker_hotkey + s.label().chars().count() + count_w
        })
        .sum::<usize>()
        + sep_wide.len() * sections.len().saturating_sub(1);

    // Tier 2: "▌1 Trending Now  2 This Season ..."
    let tier2_w: usize = sections
        .iter()
        .map(|s| {
            let marker_hotkey = if is_grid {
                usize::from(*s == view.section)
            } else if *s == view.section {
                3
            } else {
                2
            };
            marker_hotkey + s.label().chars().count()
        })
        .sum::<usize>()
        + sep_tight.len() * sections.len().saturating_sub(1);

    // Tier 3: "Trending Now  This Season ..."
    let tier3_w: usize = sections
        .iter()
        .map(|s| s.label().chars().count())
        .sum::<usize>()
        + sep_tight.len() * sections.len().saturating_sub(1);

    let (show_hotkeys, show_counts, use_full, sep) = if tier1_w <= budget {
        (!is_grid, true, true, sep_wide)
    } else if tier2_w <= budget {
        (!is_grid, false, true, sep_tight)
    } else if tier3_w <= budget {
        (false, false, true, sep_tight)
    } else {
        (false, false, false, sep_tight)
    };

    let cursor_style = Style::default()
        .bg(palette.accent)
        .fg(contrast_fg_on(palette.accent, palette))
        .add_modifier(Modifier::BOLD);
    let active_style = Style::default()
        .fg(palette.accent)
        .add_modifier(Modifier::BOLD);
    let idle_style = Style::default().fg(palette.muted);

    let mut spans = Vec::with_capacity(sections.len() * 4);
    let mut x = inner.x;
    let max_x = inner.x.saturating_add(inner.width);
    let sep_w = u16::try_from(sep.len()).unwrap_or(2);

    for (idx, &section) in sections.iter().enumerate() {
        let is_active = section == view.section;
        let is_cursor = is_focused && is_active;
        if idx > 0 {
            spans.push(Span::raw(sep));
            x = x.saturating_add(sep_w);
        }

        let tab_start_x = x;
        let label = if use_full {
            section.label()
        } else {
            section.compact_label()
        };
        let count_str = if show_counts {
            count_strs[idx].as_deref()
        } else {
            None
        };

        if is_cursor {
            let mut text = String::new();
            if show_hotkeys {
                text.push('▌');
                text.push_str(&(idx + 1).to_string());
                text.push(' ');
            }
            text.push_str(label);
            if let Some(c) = count_str {
                text.push(' ');
                text.push_str(c);
            }
            let w = u16::try_from(text.chars().count()).unwrap_or(u16::MAX);
            x = x.saturating_add(w);
            spans.push(Span::styled(text, cursor_style));
        } else {
            if show_hotkeys {
                if is_active {
                    spans.push(Span::styled("▌", active_style));
                    x = x.saturating_add(1);
                }
                let hk = format!("{} ", idx + 1);
                let hk_w = u16::try_from(hk.len()).unwrap_or(2);
                spans.push(Span::styled(
                    hk,
                    if is_active { active_style } else { idle_style },
                ));
                x = x.saturating_add(hk_w);
            } else if is_active {
                spans.push(Span::styled("▌", active_style));
                x = x.saturating_add(1);
            }
            let label_w = u16::try_from(label.chars().count()).unwrap_or(u16::MAX);
            spans.push(Span::styled(
                label,
                if is_active { active_style } else { idle_style },
            ));
            x = x.saturating_add(label_w);

            if let Some(c) = count_str {
                let c_text = format!(" {c}");
                let c_w = u16::try_from(c_text.len()).unwrap_or(0);
                spans.push(Span::styled(
                    c_text,
                    if is_active {
                        Style::default().fg(palette.accent)
                    } else {
                        Style::default().fg(palette.border)
                    },
                ));
                x = x.saturating_add(c_w);
            }
        }

        let tab_w = x.saturating_sub(tab_start_x);
        if idx < layout.browse_tabs.len() {
            let clipped_w = tab_w.min(max_x.saturating_sub(tab_start_x));
            if clipped_w > 0 {
                layout.browse_tabs[idx] =
                    Some((Rect::new(tab_start_x, inner.y, clipped_w, 1), section));
            }
        }
    }

    frame.render_widget(Paragraph::new(Line::from(spans)), inner);
    if is_grid {
        let hint = "Tab ↹";
        let hint_w = hint.chars().count() as u16;
        if x.saturating_add(hint_w + 2) <= max_x {
            frame.render_widget(
                Paragraph::new(Line::styled(hint, idle_style)).alignment(Alignment::Right),
                inner,
            );
        }
    }
}

fn render_seasonal_details(
    frame: &mut Frame<'_>,
    area: Rect,
    root_width: u16,
    view: &SeasonalsView<'_>,
    layout: &mut LayoutRegions,
) -> Option<(MediaId, Rect)> {
    if area.width == 0 || area.height == 0 {
        return None;
    }

    let palette = view.palette;
    let is_focused = matches!(view.focus, FocusPane::Details);
    let border_color = if is_focused {
        view.spotlight_accent
    } else {
        palette.border
    };
    let title_color = if is_focused {
        view.spotlight_accent
    } else {
        palette.muted
    };
    let mut block = styled_block(view.layout_cfg.border_style)
        .padding(Padding::horizontal(1))
        .title(Line::styled(
            " Spotlight ",
            Style::default()
                .fg(title_color)
                .add_modifier(Modifier::BOLD),
        ))
        .border_style(Style::default().fg(border_color));
    if view.selected_media.is_some() && area.height >= 10 {
        block = block.title_bottom(
            Line::styled(" J/K scroll ", Style::default().fg(palette.muted))
                .alignment(Alignment::Right),
        );
    }

    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return None;
    }

    let Some(media) = view.selected_media else {
        let msg = if view.loading {
            if view.section.supports_season_step() {
                format!("Loading {} {} anime...", view.season, view.year)
            } else {
                format!(
                    "Loading {} {}...",
                    view.section.label().to_lowercase(),
                    view.media_type.noun_plural()
                )
            }
        } else {
            "Select a title below to inspect details".to_owned()
        };
        let v_pad = inner.height / 2;
        let msg_area = Rect::new(inner.x, inner.y.saturating_add(v_pad), inner.width, 1);
        frame.render_widget(
            Paragraph::new(Line::styled(msg, Style::default().fg(palette.muted)))
                .alignment(Alignment::Center),
            msg_area,
        );
        return None;
    };

    let (cover_area, info_area) = split_details_area(inner, root_width);
    layout.details_info_area = info_area;
    render_seasonal_details_info(frame, info_area, media, view);

    if cover_area.width > 0 && cover_area.height > 0 {
        Some((media.id, cover_area))
    } else {
        None
    }
}

fn render_seasonal_details_info(
    frame: &mut Frame<'_>,
    area: Rect,
    media: &CatalogMedia,
    view: &SeasonalsView<'_>,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let palette = view.palette;
    let spotlight_accent = view.spotlight_accent;

    let title_line = Line::from(vec![Span::styled(
        media.title.as_str(),
        Style::default()
            .fg(spotlight_accent)
            .add_modifier(Modifier::BOLD),
    )]);
    let alt_line = media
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

    let compact_info = area.width < 46;
    let sep = " · ";
    let sep_style = Style::default().fg(palette.muted);
    let unit = view.media_type.unit_short_lower();
    let count_text = match media.episodes {
        Some(count) => format!("{count} {unit}"),
        None => format!("? {unit}"),
    };
    let release_status = media.release_status_display();
    let avg_score = format_avg_score(media.average_score);

    let mut stats_spans = Vec::with_capacity(14);
    stats_spans.push(Span::styled(
        media.format_display(),
        Style::default()
            .fg(palette.text)
            .add_modifier(Modifier::BOLD),
    ));
    stats_spans.push(Span::styled(sep, sep_style));
    stats_spans.push(Span::styled(count_text, Style::default().fg(palette.text)));
    stats_spans.push(Span::styled(sep, sep_style));
    stats_spans.push(Span::styled(
        release_status.as_ref(),
        Style::default().fg(palette.secondary),
    ));
    if media.release_status == "RELEASING"
        && let Some(next) = media.next_airing
        && let Some(countdown) = next.countdown_display(view.now_unix)
    {
        stats_spans.push(Span::styled(sep, sep_style));
        stats_spans.push(Span::styled(
            format!("Ep {} in {countdown}", next.episode),
            Style::default().fg(palette.muted),
        ));
    }
    if !compact_info || area.width >= 34 {
        stats_spans.push(Span::styled(sep, sep_style));
        if !compact_info && let Some(score) = media.average_score {
            stats_spans.push(Span::styled(
                format!("{score}% "),
                Style::default()
                    .fg(score_tier_color(score, palette))
                    .add_modifier(Modifier::BOLD),
            ));
            stats_spans.push(Span::styled(
                score_micro_bar(score),
                Style::default().fg(score_tier_color(score, palette)),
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
    if !compact_info && let Some(pop) = media.popularity.filter(|&p| p >= 1_000) {
        stats_spans.push(Span::styled(sep, sep_style));
        stats_spans.push(Span::styled(
            format!("{} fans", format_popularity_compact(pop)),
            Style::default().fg(palette.muted),
        ));
    }
    let stats_line = Line::from(stats_spans);

    let genres_text = join_genres_cow(&media.genres, 5, "No genres listed");
    let genre_line = Line::styled(genres_text, Style::default().fg(palette.muted));

    let key_style = Style::default()
        .fg(spotlight_accent)
        .add_modifier(Modifier::BOLD);
    let label_style = Style::default().fg(palette.text);
    let muted_style = Style::default().fg(palette.muted);
    let web_key_style = if media.site_url.is_some() {
        key_style
    } else {
        muted_style
    };
    let web_lbl_style = if media.site_url.is_some() {
        label_style
    } else {
        muted_style
    };

    let controls_line = if let Some(status) = view.selected_library_status {
        Line::from(vec![
            Span::styled(
                format!("✓ {}   ", status.label_for(view.media_type)),
                Style::default()
                    .fg(palette.success)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("a", key_style),
            Span::styled(" Move   ", label_style),
            Span::styled("o", web_key_style),
            Span::styled(" AniList", web_lbl_style),
        ])
    } else {
        Line::from(vec![
            Span::styled("p", key_style),
            Span::styled(" Plan   ", label_style),
            Span::styled("a", key_style),
            Span::styled(" Add to List   ", label_style),
            Span::styled("o", web_key_style),
            Span::styled(" AniList", web_lbl_style),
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
            description: &media.description_text,
            notes: None,
            palette,
            spotlight_accent,
            description_scroll: view.description_scroll,
        },
    );
}

fn build_browse_container_block(
    area: Rect,
    view: &SeasonalsView<'_>,
    layout: &mut LayoutRegions,
) -> Block<'static> {
    let palette = view.palette;
    let count = view.visible_indices.len();
    let media_noun = view.media_type.noun_plural();
    let is_focused = !matches!(view.focus, FocusPane::Sidebar);
    let is_seasonal = view.media_type == MediaType::Anime && view.section.supports_season_step();

    let count_suffix = if view.hide_in_library {
        format!(" · {count} new ")
    } else {
        format!(" · {count} {media_noun} ")
    };

    let mut title_spans = if is_seasonal {
        let season_label = format!("  {} {}  ", view.season, view.year);
        let season_label_chars = season_label.chars().count() as u16;

        if area.width >= 20 {
            let prev_x = area.x.saturating_add(1);
            layout.season_prev_btn =
                Rect::new(prev_x, area.y, 3.min(area.width.saturating_sub(2)), 1);
            let next_x = area.x.saturating_add(2).saturating_add(season_label_chars);
            if next_x < area.x.saturating_add(area.width.saturating_sub(1)) {
                layout.season_next_btn = Rect::new(
                    next_x,
                    area.y,
                    3.min(area.x.saturating_add(area.width).saturating_sub(next_x)),
                    1,
                );
            }
        }

        vec![
            Span::raw(" "),
            Span::styled(
                "◀",
                Style::default()
                    .fg(palette.secondary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                season_label,
                Style::default()
                    .fg(palette.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "▶",
                Style::default()
                    .fg(palette.secondary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(count_suffix, Style::default().fg(palette.muted)),
        ]
    } else {
        vec![
            Span::styled(
                format!(" {}", view.section.label()),
                Style::default()
                    .fg(palette.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(count_suffix, Style::default().fg(palette.muted)),
        ]
    };
    if view.hide_in_library {
        title_spans.push(Span::styled(
            "· Discover ",
            Style::default()
                .fg(palette.accent)
                .add_modifier(Modifier::BOLD),
        ));
    }

    if view.page > 1 || view.page_info.next_page().is_some() || view.page_loading.is_some() {
        let page_label = format!("Page {}", view.page_info.current_page);
        let switch_style = |active: bool| {
            if active {
                Style::default()
                    .fg(palette.secondary)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(palette.muted)
            }
        };
        let prefix_w = title_spans.iter().map(Span::width).sum::<usize>();
        let mut x = area
            .x
            .saturating_add(u16::try_from(prefix_w).unwrap_or(u16::MAX));
        let assign_button = |slot: &mut Rect, x: &mut u16| {
            *slot = Rect::new(*x, area.y, 3, 1);
            *x = x.saturating_add(3);
        };
        assign_button(&mut layout.browse_page_prev_btn, &mut x);
        title_spans.push(Span::styled(" ◀ ", switch_style(view.page > 1)));
        title_spans.push(Span::styled(
            page_label,
            Style::default()
                .fg(palette.accent)
                .add_modifier(Modifier::BOLD),
        ));
        x = x.saturating_add(u16::try_from(title_spans.last().map_or(0, Span::width)).unwrap_or(0));
        assign_button(&mut layout.browse_page_next_btn, &mut x);
        title_spans.push(Span::styled(
            " ▶ ",
            switch_style(view.page_info.next_page().is_some()),
        ));
        title_spans.push(Span::raw(" "));
    }

    let mut block = styled_block(view.layout_cfg.border_style)
        .padding(Padding::horizontal(1))
        .title(Line::from(title_spans))
        .border_style(Style::default().fg(if is_focused {
            palette.accent
        } else {
            palette.border
        }));

    if area.width >= 56 && view.view_mode != BrowseViewMode::Grid {
        let right_hint: Option<Cow<'static, str>> =
            match (is_seasonal, view.sort != BrowseSort::Default) {
                (true, true) => Some(Cow::Owned(format!(
                    " Sort: {}  ·  [ / ] Season ",
                    view.sort.label()
                ))),
                (true, false) => Some(Cow::Borrowed(" [ / ] Season  0 Current ")),
                (false, true) => Some(Cow::Owned(format!(" Sort: {} ", view.sort.label()))),
                (false, false) => None,
            };
        if let Some(text) = right_hint {
            block = block.title_top(
                Line::styled(
                    text,
                    Style::default().fg(if view.sort == BrowseSort::Default {
                        palette.muted
                    } else {
                        palette.accent
                    }),
                )
                .alignment(Alignment::Right),
            );
        }
    }

    block
}

fn render_browse_empty_state(frame: &mut Frame<'_>, inner: Rect, view: &SeasonalsView<'_>) {
    let palette = view.palette;
    let media_noun = view.media_type.noun_plural();
    let is_seasonal = view.media_type == MediaType::Anime && view.section.supports_season_step();
    let v_pad = inner.height / 2;
    let msg_area = Rect::new(inner.x, inner.y.saturating_add(v_pad), inner.width, 1);
    if view.loading {
        let glyph = SPINNER_FRAMES
            .get(view.sync_tick % SPINNER_FRAMES.len())
            .copied()
            .unwrap_or("⠋");
        let msg = if is_seasonal {
            format!("{glyph} Loading {} {} anime...", view.season, view.year)
        } else {
            format!(
                "{glyph} Loading {} {media_noun}...",
                view.section.label().to_lowercase()
            )
        };
        frame.render_widget(
            Paragraph::new(Line::styled(msg, Style::default().fg(palette.accent)))
                .alignment(Alignment::Center),
            msg_area,
        );
    } else if let Some(err) = view.error {
        frame.render_widget(
            Paragraph::new(Line::styled(
                format!("{err} (Press r to retry)"),
                Style::default().fg(palette.error),
            ))
            .alignment(Alignment::Center),
            msg_area,
        );
    } else {
        let trimmed = view.filter_query.trim();
        let msg = if trimmed.is_empty() {
            if view.hide_in_library {
                format!("All {media_noun} in this section are already in your list")
            } else if is_seasonal {
                format!("No anime found for {} {}", view.season, view.year)
            } else {
                format!("No {media_noun} found in {}", view.section.label())
            }
        } else {
            format!("No matches for '{trimmed}'")
        };
        frame.render_widget(
            Paragraph::new(Line::styled(msg, Style::default().fg(palette.muted)))
                .alignment(Alignment::Center),
            msg_area,
        );
    }
}

fn render_browse_horizontal_scrollbar(
    frame: &mut Frame<'_>,
    area: Rect,
    total: usize,
    viewport: usize,
    offset: usize,
    is_focused: bool,
    palette: ThemePalette,
) {
    if total > viewport && area.width >= 20 && area.height >= 2 {
        let viewport = viewport.max(1);
        let max_scroll = total.saturating_sub(viewport);
        let clamped_offset = offset.min(max_scroll);
        let mut scroll_state = ScrollbarState::new(max_scroll + 1)
            .viewport_content_length(viewport)
            .position(clamped_offset);
        // Leave room on the right side of the bottom border for the range cue.
        let cue_reserve = if area.width >= 56 {
            34
        } else if area.width >= 40 {
            20
        } else {
            14
        };
        let track_w = area.width.saturating_sub(cue_reserve + 3);
        if track_w < 6 {
            return;
        }
        let scrollbar_area = Rect::new(
            area.x.saturating_add(2),
            area.y.saturating_add(area.height.saturating_sub(1)),
            track_w,
            1,
        );
        frame.render_stateful_widget(
            Scrollbar::new(ScrollbarOrientation::HorizontalBottom)
                .begin_symbol(Some("◀"))
                .begin_style(Style::default().fg(if clamped_offset > 0 {
                    palette.accent
                } else {
                    palette.muted
                }))
                .end_symbol(Some("▶"))
                .end_style(Style::default().fg(if clamped_offset < max_scroll {
                    palette.accent
                } else {
                    palette.muted
                }))
                .track_symbol(Some("─"))
                .track_style(Style::default().fg(palette.border))
                .thumb_symbol("━")
                .thumb_style(Style::default().fg(if is_focused {
                    palette.accent
                } else {
                    palette.muted
                })),
            scrollbar_area,
            &mut scroll_state,
        );
    }
}

fn render_browse_scrollbar(
    frame: &mut Frame<'_>,
    area: Rect,
    total: usize,
    viewport: usize,
    offset: usize,
    is_focused: bool,
    palette: ThemePalette,
) {
    if total > viewport && area.height >= 4 {
        let viewport = viewport.max(1);
        let max_scroll = total.saturating_sub(viewport);
        let clamped_offset = offset.min(max_scroll);
        let mut scroll_state = ScrollbarState::new(max_scroll + 1)
            .viewport_content_length(viewport)
            .position(clamped_offset);
        let scrollbar_area = Rect::new(
            area.x,
            area.y.saturating_add(1),
            area.width,
            area.height.saturating_sub(2),
        );
        frame.render_stateful_widget(
            Scrollbar::new(ScrollbarOrientation::VerticalRight)
                .begin_symbol(Some("▲"))
                .begin_style(Style::default().fg(if clamped_offset > 0 {
                    palette.accent
                } else {
                    palette.muted
                }))
                .end_symbol(Some("▼"))
                .end_style(Style::default().fg(if clamped_offset < max_scroll {
                    palette.accent
                } else {
                    palette.muted
                }))
                .track_symbol(Some("┆"))
                .track_style(Style::default().fg(palette.border))
                .thumb_symbol("█")
                .thumb_style(Style::default().fg(if is_focused {
                    palette.accent
                } else {
                    palette.muted
                })),
            scrollbar_area,
            &mut scroll_state,
        );
    }
}

fn render_seasonals_table(
    frame: &mut Frame<'_>,
    area: Rect,
    view: &SeasonalsView<'_>,
    table_offset: &mut usize,
    layout: &mut LayoutRegions,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }

    let palette = view.palette;
    let is_focused = !matches!(view.focus, FocusPane::Sidebar);
    let block = build_browse_container_block(area, view, layout);

    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    if view.visible_indices.is_empty() {
        render_browse_empty_state(frame, inner, view);
        return;
    }

    let resolved = resolve_browse_columns(view.browse_columns, inner.width);
    let active_cols = resolved.as_slice();

    let unit_col = view.media_type.progress_unit_short();
    let header_style = Style::default()
        .fg(palette.muted)
        .add_modifier(Modifier::BOLD);

    let mut header_cells = Vec::with_capacity(resolved.len);
    let mut widths = Vec::with_capacity(resolved.len);
    for (idx, &col) in active_cols.iter().enumerate() {
        let label = match col {
            BrowseColumn::Rank => "#",
            BrowseColumn::Title => "Title",
            BrowseColumn::Format => "Format",
            BrowseColumn::Episodes => unit_col,
            BrowseColumn::AvgScore => "Avg",
            BrowseColumn::Popularity => "Pop",
            BrowseColumn::Year => "Year",
        };
        header_cells.push(label);
        widths.push(if col == BrowseColumn::Title {
            Constraint::Min(resolved.title_min)
        } else {
            Constraint::Length(resolved.widths[idx])
        });
    }
    let header = Row::new(header_cells).style(header_style);

    let total = view.visible_indices.len();
    let selected = view.selected.min(total.saturating_sub(1));
    let viewport_rows = usize::from(inner.height.saturating_sub(1));
    if viewport_rows > 0 {
        layout.table_rows_area = Rect::new(
            inner.x,
            inner.y.saturating_add(1),
            inner.width,
            inner.height.saturating_sub(1),
        );
    }
    let (window_start, window_end) =
        compute_table_window(total, selected, viewport_rows, table_offset);
    let transparent_theme = palette.background == Color::Reset || palette.surface == Color::Reset;
    let mut rows = Vec::with_capacity(window_end.saturating_sub(window_start));

    for abs_idx in window_start..window_end {
        let Some(&item_idx) = view.visible_indices.get(abs_idx) else {
            continue;
        };
        let Some(media) = view.items.get(item_idx) else {
            continue;
        };
        let title_indices = view.highlights.get(abs_idx).map_or(&[][..], Vec::as_slice);
        let is_selected = abs_idx == selected;
        let is_selected_focused = is_focused && is_selected;
        let is_selected_transparent = is_selected && transparent_theme;
        let dot_color = (view.library_lookup)(media.id).map(|s| status_badge_color(s, palette));

        let mut cells = Vec::with_capacity(resolved.len);
        for &col in active_cols {
            let cell = match col {
                BrowseColumn::Rank => {
                    let rank_style = if is_selected_focused {
                        Style::default().fg(contrast_fg_on(palette.accent, palette))
                    } else {
                        match item_idx {
                            0 => Style::default()
                                .fg(palette.accent)
                                .add_modifier(Modifier::BOLD),
                            1 => Style::default()
                                .fg(palette.warning)
                                .add_modifier(Modifier::BOLD),
                            2 => Style::default()
                                .fg(palette.secondary)
                                .add_modifier(Modifier::BOLD),
                            _ => Style::default().fg(palette.muted),
                        }
                    };
                    Cell::from(format!("{}", item_idx + 1)).style(rank_style)
                },
                BrowseColumn::Title => build_highlighted_title_cell(
                    &media.title,
                    title_indices,
                    TitleCellStyle {
                        leading_dot: dot_color,
                        status_suffix: None,
                        is_selected,
                        is_selected_focused,
                        is_selected_transparent,
                        palette,
                    },
                ),
                BrowseColumn::Format => Cell::from(media.format_display()),
                BrowseColumn::Episodes => {
                    let ep_str: Cow<'static, str> = match media.episodes {
                        Some(ep) => Cow::Owned(ep.to_string()),
                        None => Cow::Borrowed("?"),
                    };
                    Cell::from(ep_str)
                },
                BrowseColumn::AvgScore => {
                    seasonal_avg_cell(media.average_score, is_selected_focused, palette)
                },
                BrowseColumn::Popularity => {
                    let pop = media.popularity.map_or_else(
                        || Cow::Borrowed("—"),
                        |p| Cow::Owned(format_popularity_compact(p)),
                    );
                    let cell = Cell::from(pop);
                    if is_selected_focused {
                        cell
                    } else {
                        cell.style(Style::default().fg(palette.muted))
                    }
                },
                BrowseColumn::Year => {
                    let year = media
                        .season_year
                        .map_or_else(|| Cow::Borrowed("—"), |y| Cow::Owned(y.to_string()));
                    let cell = Cell::from(year);
                    if is_selected_focused {
                        cell
                    } else {
                        cell.style(Style::default().fg(palette.muted))
                    }
                },
            };
            cells.push(cell);
        }
        rows.push(Row::new(cells));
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
        Style::default()
            .bg(palette.surface)
            .fg(palette.text)
            .add_modifier(Modifier::BOLD)
    };
    let table = Table::new(rows, widths)
        .header(header)
        .column_spacing(resolved.col_spacing)
        .row_highlight_style(highlight_style)
        .highlight_symbol("▌ ");
    frame.render_stateful_widget(table, inner, &mut table_state);
}

const BROWSE_COL_CAP: usize = 7;

struct ResolvedBrowseColumns {
    cols: [BrowseColumn; BROWSE_COL_CAP],
    widths: [u16; BROWSE_COL_CAP],
    len: usize,
    title_min: u16,
    col_spacing: u16,
}

impl ResolvedBrowseColumns {
    fn as_slice(&self) -> &[BrowseColumn] {
        &self.cols[..self.len]
    }
}

fn default_browse_col_width(col: BrowseColumn, inner_width: u16) -> u16 {
    match col {
        BrowseColumn::Rank => 3,
        BrowseColumn::Title => 0,
        BrowseColumn::Format => {
            if inner_width < 68 {
                8
            } else {
                9
            }
        },
        BrowseColumn::Episodes | BrowseColumn::AvgScore | BrowseColumn::Year => 5,
        BrowseColumn::Popularity => 7,
    }
}

fn browse_col_drop_priority(col: BrowseColumn) -> u8 {
    match col {
        BrowseColumn::Year => 1,
        BrowseColumn::Popularity => 2,
        BrowseColumn::Rank => 3,
        BrowseColumn::Episodes => 4,
        BrowseColumn::Format => 5,
        BrowseColumn::AvgScore => 6,
        BrowseColumn::Title => u8::MAX,
    }
}

fn resolve_browse_columns(configured: &[BrowseColumn], inner_width: u16) -> ResolvedBrowseColumns {
    let mut entries = [BrowseColumn::Title; BROWSE_COL_CAP];
    let mut len = 0usize;

    let source = if configured.is_empty() {
        &[
            BrowseColumn::Rank,
            BrowseColumn::Title,
            BrowseColumn::Format,
            BrowseColumn::Episodes,
            BrowseColumn::AvgScore,
        ][..]
    } else {
        configured
    };

    for &col in source {
        if len < BROWSE_COL_CAP && !entries[..len].contains(&col) {
            entries[len] = col;
            len += 1;
        }
    }

    let col_spacing = if inner_width < 48 { 1 } else { 2 };

    while len > 1 {
        let fixed_sum: u16 = entries[..len]
            .iter()
            .map(|&c| default_browse_col_width(c, inner_width))
            .sum();
        let spacing_sum = (len.saturating_sub(1) as u16) * col_spacing;
        let title_floor = if len >= 5 {
            38
        } else if len >= 3 {
            24
        } else {
            12
        };
        let needed = fixed_sum
            .saturating_add(spacing_sum)
            .saturating_add(title_floor);
        if needed <= inner_width {
            break;
        }

        let mut drop_idx = None;
        let mut min_prio = u8::MAX;
        for (i, &col) in entries[..len].iter().enumerate() {
            if col == BrowseColumn::Title {
                continue;
            }
            let prio = browse_col_drop_priority(col);
            if prio <= min_prio {
                min_prio = prio;
                drop_idx = Some(i);
            }
        }
        let Some(idx) = drop_idx else {
            break;
        };
        for i in idx..len - 1 {
            entries[i] = entries[i + 1];
        }
        len -= 1;
    }

    let title_min = if len >= 5 {
        22
    } else if len >= 3 {
        16
    } else {
        12
    };

    let mut widths = [0u16; BROWSE_COL_CAP];
    for i in 0..len {
        widths[i] = if entries[i] == BrowseColumn::Title {
            title_min
        } else {
            default_browse_col_width(entries[i], inner_width)
        };
    }

    ResolvedBrowseColumns {
        cols: entries,
        widths,
        len,
        title_min,
        col_spacing,
    }
}

fn seasonal_avg_cell<'a>(avg: Option<u8>, is_selected: bool, palette: ThemePalette) -> Cell<'a> {
    let label = format_avg_score(avg);
    if is_selected {
        return Cell::from(label);
    }
    let color = match avg {
        Some(75..=100) => palette.success,
        Some(60..=74) => palette.warning,
        _ => palette.muted,
    };
    Cell::from(label).style(Style::default().fg(color))
}
