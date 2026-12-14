# anits

TUI client for [AniList](https://anilist.co), written in Rust with `ratatui` and `ratatui-image`

## Preview

![fuzzy](assets/screenshots/search.png)
![add](assets/screenshots/main.png)
![Help and settings modal](assets/screenshots/keybind.png)
![Browse](assets/screenshots/browse.png)

## Features 

- Manage anilist anime and manga lists
- Fuzzy search across the current list or all lists, and sort 
- Browse trending, seasonal, popular, and top-rated AniList catalogs (`b`) in grid, carousel, or list view, or search AniList directly (`A`) to add titles
- Edit progress (`+`/`-`), list status (`a`), ratings (`r`), and personal notes (`n`) with optimistic updates and rollback if a request fails
- Follow your AniList `scoreFormat` (`9.8/10`, `100`, `10`, `5★`, `3-point smiley`) or change if you need to
- Render cover art in terminals that support image protocols (Kitty, Ghostty, WezTerm, etc.), with optional adaptive accents pulled from the cover
- Themes and full mouse support

## Under the hood

Cache snapshots use `rkyv` + `lz4_flex` instead of JSON so startup can read your library and browse data straight off disk and render right away while syncing in the background. Frames are wrapped in DEC Mode 2026 synchronized output so image redraws and layout updates don't flicker mid-frame, and the render loop itself does zero I/O. Cover art is fetched and decoded off-thread into a disk + LRU cache, and adaptive cover accents are computed in OKLCH with contrast checks against whatever theme you're using

Searching runs on `nucleo-matcher` across preferred, English, and romaji titles, and rapid edits like spamming `+`/`-` are debounced and coalesced on a background queue while the UI updates optimistically and rolls back if something is wrong

## Installation

it's on crates.io, so you can just 
```bash
cargo install anits
```

> [!TIP]
> If `anits` isn't found after installing, add Cargo's `bin` directory to your `PATH`:
> `export PATH="$HOME/.cargo/bin:$PATH"` (or `fish_add_path ~/.cargo/bin` in Fish).

### Build from source

```bash
git clone https://github.com/arprge/anits.git
cd anits
cargo install --path . --locked
```

## AniList Setup

`anits` ships with a built-in AniList OAuth client, so you don't need to register your own app:

1. Launch `anits` and press `Enter` (or `Ctrl+O`) on **Authorize App** to open AniList in your browser
2. Approve the app, copy the access token shown on AniList's pin page, and paste it into **Access Token**
3. Press `Enter` to connect and sync your library (tokens last one year)

> [!TIP]
> Want to use your own AniList OAuth client instead? Press `Ctrl+E` on the login screen (or set `ANILIST_CLIENT_ID`), and set your app's `Redirect URL` in [AniList Developer Settings](https://anilist.co/settings/developer) to `https://anilist.co/api/v2/oauth/pin`.

## Keybindings

### Library

| Key                          | Action                                                                           |
| ---------------------------- | -------------------------------------------------------------------------------- |
| `1` – `6`                    | Switch collection (`Watching`..`Repeating` / `Reading`..`Rereading`)             |
| `m`                          | Toggle between Anime and Manga                                                   |
| `b`                          | Open Browse / Seasonals                                                          |
| `A`                          | Search AniList and add to library                                                |
| `Tab` / `h` / `l`            | Switch focus between panes                                                       |
| `j` / `k` or `↑` / `↓`       | Move selection or scroll                                                         |
| `Ctrl+D` / `Ctrl+U`          | Scroll half-page down / up                                                       |
| `J` / `K` or `PgDn` / `PgUp` | Scroll synopsis                                                                  |
| `g` / `G`                    | Jump to top / bottom                                                             |
| `/`                          | Filter library (`Ctrl+A` toggles `Current List` / `All Lists`)                   |
| `s` / `S`                    | Open "Sort By" picker / reverse sort order                                       |
| `+` / `=` / `i`, `-` / `d`   | Increment / decrement progress (debounced)                                       |
| `a`                          | Move entry to another collection or remove from library                          |
| `r`                          | Rate entry or clear rating                                                       |
| `n`                          | Edit personal note                                                               |
| `o` / `y`                    | Open AniList page in browser / copy link to clipboard                            |
| `R`                          | Refresh library from AniList                                                     |
| `?` / `,`                    | Open "Help & Settings" (`t` theme, `s` rating, `c` cover accent, `r` reload)   |
| `q` / `Ctrl+C`               | Quit                                                                             |

### Browse (`b`)

| Key               | Action                                             |
| ----------------- | -------------------------------------------------- |
| `t`               | Toggle view mode (Grid / Carousel / List)          |
| `1` – `5` / `Tab` | Switch section (Trending, Season, Popular, Top, …) |
| `[` / `]` / `0`   | Previous / next / current anime season             |
| `m`               | Toggle between Anime and Manga                     |
| `d`               | Toggle hiding titles already in your library       |
| `s`               | Cycle browse sort order                            |
| `p` / `a`         | Add to Planning / open collection picker           |
| `i` / `Enter`     | Open details modal (in Grid) or add to Planning    |
| `b` / `Esc`       | Return to library                                  |

## Configuration

`anits` uses a declarative `~/.config/anits/config.toml` (created with defaults on first run). In-app toggles in `?` / `s` update their settings in-place while preserving your comments and custom layout; press `r` inside `?` to live-reload edits from disk:

```toml
[ui]
# Curated themes: "anilist", "terminal", "catppuccin-mocha", "tokyo-night", "nord", "gruvbox", "dracula"
theme = "anilist"
# Optional background override: "#0b1622" or "transparent"
# background = "transparent"
# Rating format: "auto", "point-10-decimal", "point-100", "point-10", "point-5", "point-3"
score_format = "auto"
# Extract accent color from the selected cover image
adaptive_cover_accent = true

[ui.colors]
# Optional per-role hex ("#RRGGBB") or "transparent" overrides on top of the active theme
# accent = "#89b4fa"

[layout]
sidebar = "right"               # right | left | hidden
sidebar_width = 27              # 18..=40
details_position = "top"        # top | bottom | hidden
details_ratio = 44              # 25..=65 (%)
compact_width = 76              # 40..=160
border_style = "rounded"        # rounded | plain | thick | double | none

[library]
default_media = "anime"         # anime | manga
default_status = "watching"     # watching | planning | completed | dropped | paused | repeating
sort_by = "updated"             # updated | title | score | average-score | progress | unwatched
sort_order = "desc"             # asc | desc
columns = ["title", "progress", "score", "avg_score", "airing"]
# Available: "title", "list", "progress", "score", "avg_score", "airing", "notes"

# [library.column_widths]
# notes = 20

[browse]
default_view = "carousel"       # carousel | grid | list
default_section = "trending"    # trending | this_season | next_season | popular | top_rated
hide_in_library = false
columns = ["rank", "title", "format", "episodes", "avg_score"]
# Available (List view): "rank", "title", "format", "episodes", "avg_score", "popularity", "year"
```

- Auth session: `~/.config/anits/auth.json` (`0o600` on Unix)
- Cache: `~/.cache/anits/`

## License

[MIT](LICENSE)
