# Configuration

All settings live in `~/.config/anits/config.toml` (created on first run). Everything is optional — anything you leave out uses its default.

If a field has a typo or bad value, `anits` skips it, shows a warning, and loads the rest. Out-of-range numbers get clamped.

To reload edits without restarting, press <kbd>?</kbd> then <kbd>r</kbd>. Changing theme (<kbd>t</kbd>), rating format (<kbd>s</kbd>), cover accent (<kbd>c</kbd>), background tint (<kbd>b</kbd>), transparent background (<kbd>T</kbd>), notification settings (<kbd>n</kbd>), or sort order in the UI writes straight back to `config.toml` and keeps your comments.

`anits` also stores:

- `~/.config/anits/auth.json` — AniList login token (`0o600` on Unix)
- `~/.cache/anits/` — library, browse, and cover cache

## Basics

`config.toml` uses [TOML](https://toml.io), which is just `key = value` pairs grouped under `[section]` headers:

- **Strings** need quotes (`theme = "nord"`), **numbers** don't (`sidebar_width = 27`), and **booleans** are `true` or `false`.
- **Lists** use square brackets: `columns = ["title", "progress", "score"]`.
- **Comments** start with `#` and are ignored.
- **Sections or dotted keys** both work — putting `sidebar = "left"` under `[layout]` is the same as writing `layout.sidebar = "left"`.
- **Enums** (*option names* like `"watching"`, `"left"`, or `"rounded"`) aren't picky about uppercase/lowercase or extra spaces. A few alternate names also work (for example, `"reading"` instead of `"watching"`, `"on-hold"` instead of `"paused"`, `"avg"` instead of `"avg_score"`, and `"smiley"` instead of `"point-3"`).
- **Colors** take `"#RRGGBB"` or `"transparent"` (`"none"` also works).
- **`columns` lists** always keep `"title"` (even if you leave it out). Any unknown or repeated column names are ignored, and if nothing valid is left, `anits` uses the default columns.

## `config.toml`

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

| Section | What it sets |
| --- | --- |
| [`[ui]`](#ui) | Theme, rating format, cover accent, and colors. |
| [`[layout]`](#layout) | Sidebar, details pane, and borders. |
| [`[library]`](#library) | Startup list, sorting, and table columns. |
| [`[browse]`](#browse) | Browse defaults and list-view columns. |
| [`[notifications]`](#notifications) | Episode airing and AniList account alerts. |
| [`[keys]`](#keys) | Custom keybindings (`Ctrl+C` always quits). |

### [`[ui]`](#ui)

```toml
[ui]
theme = "tokyo-night"
score_format = "point-10-decimal"
```

| Key | Type / accepted values | Default | Description |
| --- | --- | --- | --- |
| `theme` | string | `"anilist"` | Theme palette name: `"anilist"`, `"terminal"`, `"catppuccin-mocha"`, `"tokyo-night"`, `"nord"`, `"gruvbox"`, or `"dracula"`. Unknown names warn and fall back to `"anilist"`. Cycle themes with `t` in Help & Settings. |
| `score_format` | `"auto"`, `"point-10-decimal"`, `"point-100"`, `"point-10"`, `"point-5"`, or `"point-3"` | `"auto"` | Rating display format. `"auto"` follows your AniList `scoreFormat` setting, defaulting to `9.8/10` when none is set. Cycle formats with `s` in Help & Settings. |
| `adaptive_cover_accent` | boolean | `true` | Extract the accent color from the selected cover image. Toggle with `c` in Help & Settings. |
| `terminal_tint` | `"off"`, `"theme"`, or `"cover"` | `"off"` | Opt-in `OSC 11`/`OSC 111` dynamic terminal background tinting (restores on exit; supports tmux passthrough). `"theme"` tints the terminal's background to the active theme (ideal for frosted-glass blur); `"cover"` subtly shifts the tint toward the selected cover's OKLCH hue. Cycle with `b` in Help & Settings. |
| `colors` | table | `{}` | Per-role color overrides on top of the active theme. See [`[ui.colors]`](#uicolors). |

### [`[ui.colors]`](#uicolors)

Each role accepts a color string (`"#RRGGBB"`, `"transparent"`, or `"none"`) and overrides that role of the active theme. All roles are unset by default.

```toml
[ui.colors]
accent = "#89b4fa"
background = "transparent"
```

| Key | Description |
| --- | --- |
| `background` | Base background. Set it to `"transparent"` to keep your terminal's own background. Toggling `T` (Transparent bg) in Help & Settings writes/removes this override; the toggle is hidden on the `"terminal"` theme, which is always transparent. |
| `surface` | Raised panel and chrome. |
| `text` | Primary content. |
| `muted` | Secondary text, hints, and labels. |
| `accent` | Primary accent and selection background. |
| `secondary` | Supporting accent. |
| `success` | Success status color. |
| `warning` | Warning status color. |
| `error` | Error status color. |
| `border` | Dividers and outlines. |

### [`[layout]`](#layout)

```toml
[layout]
sidebar = "left"
border_style = "plain"
```

| Key | Type / accepted values | Default | Description |
| --- | --- | --- | --- |
| `sidebar` | `"right"`, `"left"`, or `"hidden"` | `"right"` | Sidebar placement. `"none"` and `"off"` are also accepted for `"hidden"`. |
| `sidebar_width` | integer, 18–40 (clamped) | `27` | Sidebar width in terminal columns. |
| `details_position` | `"top"`, `"bottom"`, or `"hidden"` | `"top"` | Details pane placement. `"none"` and `"off"` are also accepted for `"hidden"`. |
| `details_ratio` | integer, 25–65 (clamped) | `44` | Details pane height as a percentage of the available space. |
| `compact_width` | integer, 40–160 (clamped) | `76` | Terminal columns below which the sidebar collapses to top tabs. |
| `border_style` | `"rounded"`, `"plain"`, `"thick"`, `"double"`, or `"none"` | `"rounded"` | Panel border glyphs. `"single"` is also accepted for `"plain"`, and `"hidden"` for `"none"`. |

### [`[library]`](#library)

```toml
[library]
default_status = "watching"
columns = ["title", "progress", "score", "notes"]
```

| Key | Type / accepted values | Default | Description |
| --- | --- | --- | --- |
| `default_media` | `"anime"` or `"manga"` | `"anime"` | Media type selected at startup. |
| `default_status` | `"watching"`, `"planning"`, `"completed"`, `"dropped"`, `"paused"`, or `"repeating"` | `"watching"` | Collection shown at startup. |
| `sort_by` | `"updated"`, `"title"`, `"score"`, `"average-score"`, `"progress"`, or `"unwatched"` | `"updated"` | Initial sort field: recently updated, title, your rating, average score, episode progress, or unwatched episodes. |
| `sort_order` | `"asc"` or `"desc"` | `"asc"` for `title`, `"desc"` otherwise | Initial sort direction. When `sort_by` is set without `sort_order`, the field's default direction is used. |
| `columns` | array of strings | `["title", "progress", "score", "avg_score", "airing"]` | Library table columns, in order. Available: `"title"`, `"list"`, `"progress"`, `"score"`, `"avg_score"`, `"airing"`, `"notes"`. `"title"` is prepended when missing. |

### [`[browse]`](#browse)

```toml
[browse]
default_view = "grid"
hide_in_library = true
```

| Key | Type / accepted values | Default | Description |
| --- | --- | --- | --- |
| `default_view` | `"carousel"`, `"grid"`, or `"list"` | `"carousel"` | Browse view opened by default. |
| `default_section` | `"trending"`, `"this_season"`, `"next_season"`, `"popular"`, or `"top_rated"` | `"trending"` | Browse section opened by default. |
| `hide_in_library` | boolean | `false` | Hide titles already in your library when browsing. |
| `columns` | array of strings | `["rank", "title", "format", "episodes", "avg_score"]` | Browse columns in List view, in order. Available: `"rank"`, `"title"`, `"format"`, `"episodes"`, `"avg_score"`, `"popularity"`, `"year"`. `"title"` is prepended when missing. |

### [`[keys]`](#keys)

Each action accepts a single key string (for example `"q"`, `"R"`, `"ctrl+d"`, `"shift+tab"`, `"enter"`, `"pagedown"`) or an array of key strings. `Ctrl+C` always quits regardless of `[keys]`.

```toml
[keys]
quit = "x"
progress_inc = ["+", "l"]
half_page_down = "ctrl+d"
```

| Key | Default | Action |
| --- | --- | --- |
| `quit` | <kbd>q</kbd> | Quit `anits`. |
| `help` | <kbd>?</kbd>, <kbd>,</kbd> | Open Help & Settings. |
| `move_down` / `move_up` | <kbd>j</kbd>, <kbd>↓</kbd> / <kbd>k</kbd>, <kbd>↑</kbd> | Move selection or scroll focused pane. |
| `top` / `bottom` | <kbd>g</kbd>, <kbd>Home</kbd> / <kbd>G</kbd>, <kbd>End</kbd> | Jump to top or bottom. |
| `half_page_down` / `half_page_up` | <kbd>Ctrl</kbd>+<kbd>d</kbd> / <kbd>Ctrl</kbd>+<kbd>u</kbd> | Half-page scroll. |
| `focus_next` / `focus_prev` | <kbd>Tab</kbd>, <kbd>h</kbd>, <kbd>←</kbd>, <kbd>Ctrl</kbd>+<kbd>n</kbd> / <kbd>Shift</kbd>+<kbd>Tab</kbd>, <kbd>l</kbd>, <kbd>→</kbd>, <kbd>Ctrl</kbd>+<kbd>p</kbd> | Cycle focused pane in Library. |
| `scroll_details_down` / `scroll_details_up` | <kbd>J</kbd>, <kbd>PageDown</kbd> / <kbd>K</kbd>, <kbd>PageUp</kbd> | Scroll synopsis/details. |
| `toggle_media` | <kbd>m</kbd> | Toggle between Anime and Manga. |
| `toggle_browse` | <kbd>b</kbd> | Toggle Browse page. |
| `search` | <kbd>/</kbd> | Start local fuzzy search. |
| `open_url` / `copy_url` | <kbd>o</kbd> / <kbd>y</kbd> | Open or copy AniList link. |
| `refresh` | <kbd>R</kbd> | Refresh library from AniList. |
| `sort` / `sort_reverse` | <kbd>s</kbd> / <kbd>S</kbd> | Open sort picker / reverse sort direction. |
| `toggle_all_lists` | <kbd>Ctrl</kbd>+<kbd>a</kbd> | Toggle Current List / All Lists scope. |
| `search_add` | <kbd>A</kbd> | Open Search & Add modal. |
| `progress_inc` / `progress_dec` | <kbd>+</kbd>, <kbd>=</kbd>, <kbd>i</kbd> / <kbd>-</kbd>, <kbd>d</kbd> | Increment / decrement progress. |
| `status_picker` / `rate` / `notes` | <kbd>a</kbd> / <kbd>r</kbd> / <kbd>n</kbd> | Edit status, rating, or notes. |
| `rate_step_up` / `rate_step_down` | unset | Step numeric rating up / down in the Rate modal. |
| `rate_page_up` / `rate_page_down` | unset | Coarse-step numeric rating up / down in the Rate modal. |
| `browse_view` / `browse_sort` / `browse_discover` | <kbd>t</kbd> / <kbd>s</kbd> / <kbd>d</kbd> | Cycle Browse view, sort, or Discover filter. |
| `browse_refresh` | <kbd>r</kbd>, <kbd>R</kbd> | Refresh Browse catalog. |
| `browse_quick_add` / `browse_status_picker` / `browse_detail` | <kbd>p</kbd> / <kbd>a</kbd> / <kbd>i</kbd>, <kbd>Ctrl</kbd>+<kbd>i</kbd> | Quick-add to Planning, pick status, or open detail modal. |
| `browse_season_prev` / `browse_season_next` / `browse_season_current` | <kbd>[</kbd> / <kbd>]</kbd> / <kbd>0</kbd> | Step to previous, next, or current season. |
| `browse_page_prev` / `browse_page_next` | <kbd>&lt;</kbd> / <kbd>&gt;</kbd> | Previous / next Browse page (25 items per page). |

### [`[notifications]`](#notifications)

Opt-in alerts, configured in Help & Settings (`?` → `n`); changes there save straight back here. In-app alerts only fire while `anits` is open — to keep them working with the terminal closed, run `anits notify --watch` in the background (or `anits notify` on a cron/systemd timer). Headless runs use native OS notifications when `protocol` is `"auto"`.

```toml
[notifications]
enabled = true
protocol = "auto"
poll_interval_mins = 15
```

| Key | Type / accepted values | Default | Description |
| --- | --- | --- | --- |
| `enabled` | boolean | `false` | Master switch for all alerts. Toggle with `e` in Notification Settings. |
| `protocol` | `"auto"`, `"osc99"`, `"osc777"`, `"osc9"`, or `"native"` | `"auto"` | Delivery method. `"auto"` picks a terminal protocol in the TUI and native OS notifications headless. Cycle with `p`. |
| `local_airing` | boolean | `true` | New-episode alerts from cached airing times (no API calls for this check). Toggle with `a`. |
| `airing_lists` | `"watching"`, `"active"`, or `"all"` | `"watching"` | Lists tracked for airing alerts: `"watching"` = Watching & Repeating, `"active"` adds Paused, `"all"` adds Planning. Cycle with `l`. |
| `anilist_account` | boolean | `true` | AniList inbox alerts (new followers, messages, likes, and similar). Toggle with `A`. |
| `poll_interval_mins` | integer, 5–120 (clamped) | `15` | How often AniList inbox alerts are checked. `i` cycles the presets 5, 10, 15, 30, 60. |
| `only_when_unfocused` | boolean | `true` | Only notify when the terminal is unfocused, on terminals that support focus-aware delivery (OSC 99). Toggle with `u`. |
