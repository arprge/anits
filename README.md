# anits

Terminal UI for [AniList](https://anilist.co), written in Rust with `ratatui` and `ratatui-image`

## Preview

![fuzzy](assets/screenshots/search.png)
![add](assets/screenshots/main.png)
![Help and settings modal](assets/screenshots/keybind.png)
![Browse](assets/screenshots/browse.png)

## What it does

- Manage both anime and manga lists
- Fuzzy search (`/`) across the current list or all lists, and sort 
- Browse trending, seasonal, popular, and top-rated AniList catalogs (`b`) in grid, carousel, or list view, or search AniList directly (`A`) to add titles
- Edit progress (`+`/`-`), list status (`a`), ratings (`r`), and personal notes (`n`) with optimistic updates and rollback if a request fails
- Follow your AniList `scoreFormat` (`9.8/10`, `100`, `10`, `5★`, `3-point smiley`) or override it in config
- Render cover art in terminals that support image protocols (Kitty, Ghostty, WezTerm, etc.), with optional adaptive accents pulled from the selected cover
- 7 built-in themes (AniList dark, transparent terminal, Catppuccin Mocha, Tokyo Night, Nord, Gruvbox, Dracula) and full mouse support

## Under the hood

Cache snapshots use `rkyv` + `lz4_flex` instead of JSON so startup can read your library and browse data straight off disk and render right away while syncing in the background. Frames are wrapped in DEC Mode 2026 synchronized output so image redraws and layout updates don't flicker mid-frame, and the render loop itself does zero I/O. Cover art is fetched and decoded off-thread into a disk + LRU cache, and adaptive cover accents are computed in OKLCH with contrast checks against whatever theme you're using

Filtering runs on `nucleo-matcher` across preferred, English, and romaji titles, and rapid edits like spamming `+`/`-` are debounced and coalesced on a background queue while the UI updates optimistically and rolls back if something is wrong

## Installation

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

1. Open [AniList Developer Settings](https://anilist.co/settings/developer) and click `Create New Client`

   <img src="assets/guide/open.png" alt="guide" width="650">

2. Set the `Redirect URL` to `https://anilist.co/api/v2/oauth/pin`

   <img src="assets/guide/make.png" alt="guide" width="650">

3. Launch `anits`, enter your **Client ID** (or set `ANILIST_CLIENT_ID`), press `Ctrl+O` to open the OAuth link in your browser, and paste the token

   <img src="assets/guide/paste.png" alt="guide" width="650">

> [!NOTE]
> If AniList reports `unsupported_grant_type`, the client's Redirect URL is
> pointing at a callback/token server. Change it to the pin URL above, save,
> and open the authorization link again. `anits` uses the implicit grant and
> never exchanges an authorization code.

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
| `?` / `,`                    | Open "Help & Settings" (`t` theme, `s` rating system, `c` adaptive cover accent) |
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

Settings changed in `?` are saved to `~/.config/anits/config.toml`:

```toml
[ui]
# Curated themes: "anilist", "terminal", "catppuccin-mocha", "tokyo-night", "nord", "gruvbox", "dracula"
theme = "anilist"
# Optional background override: "#0b1622" or "transparent"
# background = "transparent"
# Rating format: "auto", "point-10-decimal", "point-100", "point-10", "point-5", "point-3"
score_format = "auto"
# Sort field: "updated", "title", "score", "average-score", "progress", "unwatched"
sort_by = "updated"
# Sort order: "asc", "desc"
sort_order = "desc"
# Extract accent color from the selected cover image
adaptive_cover_accent = true
```

- Auth session: `~/.config/anits/auth.json` (`0o600` on Unix)
- Cache: `~/.cache/anits/`

## License

[MIT](LICENSE)
