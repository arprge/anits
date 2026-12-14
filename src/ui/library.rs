//! Library workspace rendering (sidebar, compact tab strip, and anime/manga table).

use std::borrow::Cow;
use std::num::NonZeroU32;

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, Cell, List, ListItem, ListState, Padding, Paragraph, Row, Table, TableState,
};

use crate::app::{FilterScope, FocusPane, LayoutRegions, SidebarItem};
use crate::config::{DetailsPlacement, LibraryColumn, SidebarPlacement, ThemePalette};
use crate::domain::{
    AnimeItem, LibraryOverview, LibraryStatus, MediaId, MediaType, ScoreFormat, ScoreRaw,
};

use super::{
    LibraryView, TitleCellStyle, TopBarMode, TopBarView, build_highlighted_title_cell,
    compute_table_window, contrast_fg_on, format_avg_score, render_details_base, render_footer,
    render_top_bar, styled_block, truncate_chars, unfocused_highlight_style,
};

pub(super) fn render_library_base(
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

    // Tiling-first compact mode: below `compact_width` (or when sidebar is hidden)
    // the right sidebar collapses into a borderless tab row reusing the top bar's
    // separator row instead of a 3-row box.
    let compact = root.width < view.layout_cfg.compact_width;
    let show_tab_strip = compact || view.layout_cfg.sidebar == SidebarPlacement::Hidden;
    let top_view = TopBarView {
        palette: view.palette,
        username: view.username,
        filter_query: view.filter_query,
        filter_active: view.filter_active,
        syncing: view.syncing,
        sync_tick: view.sync_tick,
        rate_limit: view.rate_limit,
        mode: TopBarMode::Library {
            media_type: view.media_type,
            filter_scope: view.filter_scope,
        },
    };
    if show_tab_strip && top_area.height >= 2 {
        let [bar_row, tabs_row] =
            Layout::vertical([Constraint::Length(1), Constraint::Length(1)]).areas(top_area);
        render_top_bar(frame, bar_row, &top_view, layout);
        render_tab_strip(frame, tabs_row, view, layout);
    } else {
        render_top_bar(frame, top_area, &top_view, layout);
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
        let sidebar_w = if root.width >= 112 {
            view.layout_cfg.sidebar_width
        } else {
            view.layout_cfg.sidebar_width.min(23)
        };
        match (compact, view.layout_cfg.sidebar) {
            (true, _) | (false, SidebarPlacement::Hidden) => {
                render_left_workspace(frame, padded_body, root.width, view, table_offset, layout)
            }
            (false, SidebarPlacement::Right) => {
                let [content_area, _gutter, sidebar_area] = Layout::horizontal([
                    Constraint::Min(24),
                    Constraint::Length(1),
                    Constraint::Length(sidebar_w),
                ])
                .areas(padded_body);

                let cover_target = render_left_workspace(
                    frame,
                    content_area,
                    root.width,
                    view,
                    table_offset,
                    layout,
                );
                render_sidebar(frame, sidebar_area, view, layout);
                cover_target
            }
            (false, SidebarPlacement::Left) => {
                let [sidebar_area, _gutter, content_area] = Layout::horizontal([
                    Constraint::Length(sidebar_w),
                    Constraint::Length(1),
                    Constraint::Min(24),
                ])
                .areas(padded_body);

                render_sidebar(frame, sidebar_area, view, layout);
                render_left_workspace(frame, content_area, root.width, view, table_offset, layout)
            }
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
            render_anime_table(frame, content_area, view, table_offset, layout);
            None
        }
        DetailsPlacement::Top => {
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
        DetailsPlacement::Bottom => {
            let [table_area, details_area] = Layout::vertical([
                Constraint::Percentage(table_pct),
                Constraint::Percentage(details_pct),
            ])
            .areas(content_area);

            layout.table_pane = table_area;
            layout.details_pane = details_area;

            render_anime_table(frame, table_area, view, table_offset, layout);
            render_details_base(frame, details_area, root_width, view, layout)
        }
    }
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
    let block = styled_block(view.layout_cfg.border_style)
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

struct ResolvedLibraryColumns {
    cols: [LibraryColumn; LibraryColumn::COUNT],
    widths: [u16; LibraryColumn::COUNT],
    len: usize,
    title_min: u16,
    col_spacing: u16,
}

impl ResolvedLibraryColumns {
    fn as_slice(&self) -> &[LibraryColumn] {
        &self.cols[..self.len]
    }
}

fn default_library_col_width(col: LibraryColumn, has_list: bool, inner_width: u16) -> u16 {
    match col {
        LibraryColumn::Title => 0,
        LibraryColumn::List => 10,
        LibraryColumn::Progress => {
            if inner_width < 54 {
                11
            } else {
                12
            }
        }
        LibraryColumn::Score | LibraryColumn::AvgScore => 5,
        LibraryColumn::Airing => {
            if has_list {
                14
            } else {
                16
            }
        }
        LibraryColumn::Notes => 18,
    }
}

fn library_col_drop_priority(col: LibraryColumn, is_auto_list: bool) -> u8 {
    if is_auto_list {
        return 1;
    }
    match col {
        LibraryColumn::Notes => 2,
        LibraryColumn::Airing => 3,
        LibraryColumn::List => 4,
        LibraryColumn::AvgScore => 5,
        LibraryColumn::Score => 6,
        LibraryColumn::Progress => 7,
        LibraryColumn::Title => u8::MAX,
    }
}

fn resolve_library_columns(
    configured: &[LibraryColumn],
    custom_widths: &[Option<u16>; LibraryColumn::COUNT],
    inner_width: u16,
    show_all_lists: bool,
) -> ResolvedLibraryColumns {
    let mut entries = [(LibraryColumn::Title, false); LibraryColumn::COUNT];
    let mut len = 0usize;

    let source = if configured.is_empty() {
        &[
            LibraryColumn::Title,
            LibraryColumn::Progress,
            LibraryColumn::Score,
            LibraryColumn::AvgScore,
            LibraryColumn::Airing,
        ][..]
    } else {
        configured
    };

    for &col in source {
        if len < LibraryColumn::COUNT && !entries[..len].iter().any(|(c, _)| *c == col) {
            entries[len] = (col, false);
            len += 1;
        }
    }

    if show_all_lists
        && !entries[..len]
            .iter()
            .any(|(c, _)| *c == LibraryColumn::List)
        && len < LibraryColumn::COUNT
    {
        let insert_at = entries[..len]
            .iter()
            .position(|(c, _)| *c == LibraryColumn::Title)
            .map_or(0, |pos| pos + 1);
        for i in (insert_at..len).rev() {
            entries[i + 1] = entries[i];
        }
        entries[insert_at] = (LibraryColumn::List, true);
        len += 1;
    }

    let col_spacing = if inner_width < 54 { 1 } else { 2 };

    while len > 1 {
        let has_list = entries[..len]
            .iter()
            .any(|(c, _)| *c == LibraryColumn::List);
        let fixed_sum: u16 = entries[..len]
            .iter()
            .map(|&(c, _)| {
                if c == LibraryColumn::Title {
                    0
                } else {
                    custom_widths[c.index()]
                        .unwrap_or_else(|| default_library_col_width(c, has_list, inner_width))
                }
            })
            .sum();
        let spacing_sum = (len.saturating_sub(1) as u16) * col_spacing;
        let title_floor = if len >= 6 {
            20
        } else if len >= 5 {
            22
        } else if len == 4 {
            26
        } else {
            10
        };
        let needed = fixed_sum
            .saturating_add(spacing_sum)
            .saturating_add(title_floor);
        if needed <= inner_width {
            break;
        }

        let mut drop_idx = None;
        let mut min_prio = u8::MAX;
        for (i, &(col, is_auto_list)) in entries[..len].iter().enumerate() {
            if col == LibraryColumn::Title {
                continue;
            }
            let prio = library_col_drop_priority(col, is_auto_list);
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

    let has_list = entries[..len]
        .iter()
        .any(|(c, _)| *c == LibraryColumn::List);
    let title_min = if has_list && len >= 6 {
        20
    } else if len >= 5 {
        22
    } else if len == 4 {
        14
    } else {
        10
    };

    let mut cols = [LibraryColumn::Title; LibraryColumn::COUNT];
    let mut widths = [0u16; LibraryColumn::COUNT];
    for i in 0..len {
        let col = entries[i].0;
        cols[i] = col;
        widths[i] = if col == LibraryColumn::Title {
            title_min
        } else {
            custom_widths[col.index()]
                .unwrap_or_else(|| default_library_col_width(col, has_list, inner_width))
        };
    }

    ResolvedLibraryColumns {
        cols,
        widths,
        len,
        title_min,
        col_spacing,
    }
}

pub(super) fn render_anime_table(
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

    let mut block = styled_block(view.layout_cfg.border_style)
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

    let resolved = resolve_library_columns(
        view.columns,
        view.column_widths,
        inner.width,
        show_all_lists,
    );
    let active_cols = resolved.as_slice();

    let header_style = Style::default()
        .fg(palette.muted)
        .add_modifier(Modifier::BOLD);

    let release_col_header = match view.media_type {
        MediaType::Anime => "Airing",
        MediaType::Manga => "Status",
    };

    let mut header_cells = Vec::with_capacity(resolved.len);
    let mut widths = Vec::with_capacity(resolved.len);
    for (idx, &col) in active_cols.iter().enumerate() {
        let label = match col {
            LibraryColumn::Title => "Title",
            LibraryColumn::List => "List",
            LibraryColumn::Progress => "Progress",
            LibraryColumn::Score => "Rate",
            LibraryColumn::AvgScore => "Avg",
            LibraryColumn::Airing => release_col_header,
            LibraryColumn::Notes => "Notes",
        };
        header_cells.push(label);
        widths.push(if col == LibraryColumn::Title {
            Constraint::Min(resolved.title_min)
        } else {
            Constraint::Length(resolved.widths[idx])
        });
    }
    let header = Row::new(header_cells).style(header_style);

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
    let (window_start, window_end) =
        compute_table_window(total, selected, viewport_rows, table_offset);

    let show_status_suffix = show_all_lists && !active_cols.contains(&LibraryColumn::List);
    let transparent_theme = palette.background == Color::Reset || palette.surface == Color::Reset;
    let mut rows = Vec::with_capacity(window_end.saturating_sub(window_start));
    for abs_idx in window_start..window_end {
        let Some((item, title_indices)) = view.visible_items.get(abs_idx) else {
            continue;
        };
        let is_selected = abs_idx == selected;
        let is_selected_focused = is_focused && is_selected;
        let is_selected_transparent = is_selected && transparent_theme;
        let suffix = show_status_suffix.then(|| item.entry.status.label());
        let behind = item.episodes_behind(view.now_unix);

        let mut cells = Vec::with_capacity(resolved.len);
        for (col_idx, &col) in active_cols.iter().enumerate() {
            let cell = match col {
                LibraryColumn::Title => build_highlighted_title_cell(
                    &item.title,
                    title_indices,
                    TitleCellStyle {
                        leading_dot: None,
                        status_suffix: suffix,
                        is_selected,
                        is_selected_focused,
                        is_selected_transparent,
                        palette,
                    },
                ),
                LibraryColumn::List => {
                    let cell = Cell::from(item.entry.status.label());
                    if is_selected_focused {
                        cell
                    } else {
                        cell.style(Style::default().fg(palette.secondary))
                    }
                }
                LibraryColumn::Progress => Cell::from(format_table_progress(item)),
                LibraryColumn::Score => rating_cell(item.entry.score, view.score_format, palette),
                LibraryColumn::AvgScore => Cell::from(format_avg_score(item.average_score)),
                LibraryColumn::Airing => airing_cell(item, behind, is_selected_focused, palette),
                LibraryColumn::Notes => notes_cell(
                    item.notes.as_deref(),
                    resolved.widths[col_idx],
                    is_selected_focused,
                    palette,
                ),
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
        unfocused_highlight_style(palette)
    };

    let table = Table::new(rows, widths)
        .header(header)
        .column_spacing(resolved.col_spacing)
        .row_highlight_style(highlight_style)
        .highlight_symbol("▌ ");

    frame.render_stateful_widget(table, inner, &mut table_state);
}

fn notes_cell<'a>(
    notes: Option<&str>,
    col_width: u16,
    is_selected_focused: bool,
    palette: ThemePalette,
) -> Cell<'a> {
    let first_line = notes.and_then(|raw| raw.lines().map(str::trim).find(|l| !l.is_empty()));
    let Some(text) = first_line else {
        let cell = Cell::from("·");
        return if is_selected_focused {
            cell
        } else {
            cell.style(Style::default().fg(palette.muted))
        };
    };
    let truncated = truncate_chars(text, usize::from(col_width)).into_owned();
    let cell = Cell::from(truncated);
    if is_selected_focused {
        cell
    } else {
        cell.style(Style::default().fg(palette.muted))
    }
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
