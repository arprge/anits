# Configuration reference

This page is the complete reference for user configuration. It lists every setting accepted by `config.toml`, grouped by table with accepted values and defaults. For a quick start, see [Configuration](../README.md#configuration) in the README.

## Configuration file

The user configuration file is:

- `~/.config/anits/config.toml`

It is created with defaults on first run. There is a single file and no project-level override or environment variable: omitted keys use their built-in defaults, and set keys override them.

Parsing is tolerant per field. An unknown section or key, a wrong type, or an invalid value is ignored, reported as a warning, and the remaining valid settings still apply. If the file is not valid TOML at all, the built-in defaults are used and a warning is shown. Integer settings outside their range are clamped instead of rejected.

Changes take effect on the next launch, or immediately: press `r` in Help & Settings (`?`) to live-reload edits from disk. Toggles in `?` (`t` theme, `s` rating format, `c` cover accent) and the sort picker write back to the file in place, preserving comments and layout.

Keybindings can be customized under [`[keys]`](#keys) (with `Ctrl+C` always reserved for quitting). The footer and modal footers show the default keys that apply in context, and `?` opens Help & Settings.

Other files `anits` manages:

| Path | Description |
| --- | --- |
| `~/.config/anits/auth.json` | AniList auth session (`0o600` on Unix). |
| `~/.cache/anits/` | Library and browse snapshot cache. |

## Structure and compatibility

Settings are grouped into five top-level tables: [`ui`](#ui), [`layout`](#layout), [`library`](#library), [`browse`](#browse), and [`keys`](#keys). Tables can be written as explicit sections or with dotted keys, for example `layout.sidebar = "left"`.

Enum values are matched case-insensitively and ignore surrounding whitespace. A few aliases are also accepted, such as `reading` for `watching`, `on-hold` for `paused`, `avg` for `average-score`/`avg_score`, and `smiley` for `point-3`.

Legacy sort settings under `[ui]` (`sort_by`, `sort_order`) are still accepted; the corresponding `[library]` keys win when both are set.

Colors accept a `"#RRGGBB"` hex string or `"transparent"` (also `"none"`).

`columns` lists are arrays of strings. Unknown or non-string entries are dropped with a warning, duplicates are removed, `"title"` is prepended when missing, and an empty or all-invalid list falls back to the default columns.

## `config.toml` reference

`config.toml` accepts five top-level tables:

| Key | Type | Default | Description |
| --- | --- | --- | --- |
| `ui` | table | See below | Theme, rating format, and color overrides. See [`[ui]`](#ui). |
| `layout` | table | See below | Sidebar, details pane, and border placement. See [`[layout]`](#layout). |
| `library` | table | See below | Library defaults, sorting, and table columns. See [`[library]`](#library). |
| `browse` | table | See below | Browse defaults and List-view columns. See [`[browse]`](#browse). |
| `keys` | table | See below | Custom keybindings for navigation, library, and browse actions. See [`[keys]`](#keys). |

Example:

```toml
[ui]
theme = "tokyo-night"

[layout]
sidebar = "left"
border_style = "plain"

[library]
columns = ["title", "progress", "score", "notes"]

[browse]
default_view = "grid"
```

### [`[ui]`](#ui)

| Key | Type / accepted values | Default | Description |
| --- | --- | --- | --- |
| `theme` | string | `"anilist"` | Theme palette name: `"anilist"`, `"terminal"`, `"catppuccin-mocha"`, `"tokyo-night"`, `"nord"`, `"gruvbox"`, or `"dracula"`. Unknown names fall back to `"anilist"`. Cycle themes with `t` in Help & Settings. |
| `background` | color string | unset | Background override on top of the active theme: `"#RRGGBB"` or `"transparent"`. |
| `score_format` | `"auto"`, `"point-10-decimal"`, `"point-100"`, `"point-10"`, `"point-5"`, or `"point-3"` | `"auto"` | Rating display format. `"auto"` follows your AniList `scoreFormat` setting, defaulting to `9.8/10` when none is set. Cycle formats with `s` in Help & Settings. |
| `adaptive_cover_accent` | boolean | `true` | Extract the accent color from the selected cover image. Toggle with `c` in Help & Settings. |
| `colors` | table | `{}` | Per-role color overrides on top of the active theme. See [`[ui.colors]`](#uicolors). |
| `sort_by` | sort field (see [`[library]`](#library)) | `"updated"` | Legacy location for the initial sort field. `[library] sort_by` wins when both are set. |
| `sort_order` | `"asc"` or `"desc"` | Depends on `sort_by` | Legacy location for the initial sort direction. `[library] sort_order` wins when both are set. |

### [`[ui.colors]`](#uicolors)

Each role accepts a color string (`"#RRGGBB"` or `"transparent"`) and overrides that role of the active theme. All roles are unset by default.

| Key | Description |
| --- | --- |
| `background` | Base background. |
| `surface` | Raised panel and chrome. |
| `text` | Primary content. |
| `muted` | Secondary text, hints, and labels. |
| `accent` | Primary accent and selection background. |
| `secondary` | Supporting accent. |
| `success` | Success status color. |
| `warning` | Warning status color. |
| `error` | Error status color. |
| `border` | Dividers and outlines. |

```toml
[ui.colors]
accent = "#89b4fa"
background = "transparent"
```

### [`[layout]`](#layout)

| Key | Type / accepted values | Default | Description |
| --- | --- | --- | --- |
| `sidebar` | `"right"`, `"left"`, or `"hidden"` | `"right"` | Sidebar placement. `"none"` and `"off"` are also accepted for `"hidden"`. |
| `sidebar_width` | integer, 18–40 (clamped) | `27` | Sidebar width in terminal columns. |
| `details_position` | `"top"`, `"bottom"`, or `"hidden"` | `"top"` | Details pane placement. `"none"` and `"off"` are also accepted for `"hidden"`. |
| `details_ratio` | integer, 25–65 (clamped) | `44` | Details pane height as a percentage of the available space. |
| `compact_width` | integer, 40–160 (clamped) | `76` | Terminal columns below which the sidebar collapses to top tabs. |
| `border_style` | `"rounded"`, `"plain"`, `"thick"`, `"double"`, or `"none"` | `"rounded"` | Panel border glyphs. `"single"` is also accepted for `"plain"`, and `"hidden"` for `"none"`. |

### [`[library]`](#library)

| Key | Type / accepted values | Default | Description |
| --- | --- | --- | --- |
| `default_media` | `"anime"` or `"manga"` | `"anime"` | Media type selected at startup. |
| `default_status` | `"watching"`, `"planning"`, `"completed"`, `"dropped"`, `"paused"`, or `"repeating"` | `"watching"` | Collection shown at startup. |
| `sort_by` | `"updated"`, `"title"`, `"score"`, `"average-score"`, `"progress"`, or `"unwatched"` | `"updated"` | Initial sort field: recently updated, title, your rating, average score, episode progress, or unwatched episodes. |
| `sort_order` | `"asc"` or `"desc"` | `"asc"` for `title`, `"desc"` otherwise | Initial sort direction. When `sort_by` is set without `sort_order`, the field's default direction is used. |
| `columns` | array of strings | `["title", "progress", "score", "avg_score", "airing"]` | Library table columns, in order. Available: `"title"`, `"list"`, `"progress"`, `"score"`, `"avg_score"`, `"airing"`, `"notes"`. `"title"` is prepended when missing. |
| `column_widths` | table | `{}` | Per-column width overrides. See [`[library.column_widths]`](#librarycolumn_widths). |

### [`[library.column_widths]`](#librarycolumn_widths)

Keys are column names from [`[library]`](#library) `columns`; values are positive integers clamped to 3–40. Unset columns use automatic widths.

```toml
[library.column_widths]
progress = 12
notes = 20
```

### [`[browse]`](#browse)

| Key | Type / accepted values | Default | Description |
| --- | --- | --- | --- |
| `default_view` | `"carousel"`, `"grid"`, or `"list"` | `"carousel"` | Browse view opened by default. |
| `default_section` | `"trending"`, `"this_season"`, `"next_season"`, `"popular"`, or `"top_rated"` | `"trending"` | Browse section opened by default. |
| `hide_in_library` | boolean | `false` | Hide titles already in your library when browsing. |
| `columns` | array of strings | `["rank", "title", "format", "episodes", "avg_score"]` | Browse columns in List view, in order. Available: `"rank"`, `"title"`, `"format"`, `"episodes"`, `"avg_score"`, `"popularity"`, `"year"`. `"title"` is prepended when missing. |

### [`[keys]`](#keys)

Each action accepts a single key string (for example `"q"`, `"R"`, `"ctrl+d"`, `"shift+tab"`, `"enter"`, `"pagedown"`) or an array of key strings. `Ctrl+C` always quits regardless of `[keys]`.

| Key | Default | Action |
| --- | --- | --- |
| `quit` | `["q"]` | Quit `anits`. |
| `help` | `["?", ","]` | Open Help & Settings. |
| `move_down` / `move_up` | `["j", "down"]` / `["k", "up"]` | Move selection or scroll focused pane. |
| `top` / `bottom` | `["g", "home"]` / `["G", "end"]` | Jump to top or bottom. |
| `half_page_down` / `half_page_up` | `["ctrl+d"]` / `["ctrl+u"]` | Half-page scroll. |
| `focus_next` / `focus_prev` | `["tab", "h", "left", "ctrl+n"]` / `["backtab", "l", "right", "ctrl+p"]` | Cycle focused pane in Library. |
| `scroll_details_down` / `scroll_details_up` | `["J", "pagedown"]` / `["K", "pageup"]` | Scroll synopsis/details. |
| `toggle_media` | `["m"]` | Toggle between Anime and Manga. |
| `toggle_browse` | `["b"]` | Toggle Browse page. |
| `search` | `["/"]` | Start local fuzzy search. |
| `open_url` / `copy_url` | `["o"]` / `["y"]` | Open or copy AniList link. |
| `refresh` | `["R"]` | Refresh library from AniList. |
| `sort` / `sort_reverse` | `["s"]` / `["S"]` | Open sort picker / reverse sort direction. |
| `toggle_all_lists` | `["ctrl+a"]` | Toggle Current List / All Lists scope. |
| `search_add` | `["A"]` | Open Search & Add modal. |
| `progress_inc` / `progress_dec` | `["+", "=", "i"]` / `["-", "d"]` | Increment / decrement progress. |
| `status_picker` / `rate` / `notes` | `["a"]` / `["r"]` / `["n"]` | Edit status, rating, or notes. |
| `browse_view` / `browse_sort` / `browse_discover` | `["t"]` / `["s"]` / `["d"]` | Cycle Browse view, sort, or Discover filter. |
| `browse_refresh` | `["r", "R"]` | Refresh Browse catalog. |
| `browse_quick_add` / `browse_status_picker` / `browse_detail` | `["p"]` / `["a"]` / `["i", "ctrl+i"]` | Quick-add to Planning, pick status, or open detail modal. |
| `browse_season_prev` / `browse_season_next` / `browse_season_current` | `["["]` / `["]"]` / `["0"]` | Step to previous, next, or current season. |

```toml
[keys]
quit = "x"
progress_inc = ["+", "l"]
half_page_down = "ctrl+d"
```
