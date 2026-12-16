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
- Opt-in episode airing & AniList account notifications (`?` → `n`, or headless `anits notify` / `anits notify --watch`) via Kitty `OSC 99` (`OSC 777`/`9` fallback) and OS-native desktop notifications
- Themes and full mouse support

## Under the hood

Cache snapshots use `rkyv` + `lz4_flex` instead of JSON so startup can read your library and browse data straight off disk and render right away while syncing in the background. `anits` uses `mimalloc` as its global allocator and runs on a single-threaded `current_thread` Tokio event loop—keeping memory overhead tiny while offloading disk I/O and SIMD-accelerated `fast_image_resize` cover scaling to blocking worker threads. Frames are wrapped in DEC Mode 2026 synchronized output so image redraws and layout updates don't flicker mid-frame, and the render loop itself does zero I/O. Cover art is fetched and decoded off-thread into a disk + LRU cache, and adaptive cover accents are computed in OKLCH with contrast checks against whatever theme you're using.

Searching runs on `nucleo-matcher` across preferred, English, and romaji titles, and rapid edits like spamming `+`/`-` are debounced and coalesced on a background queue while the UI updates optimistically and rolls back if something is wrong. Notifications are zero-dependency (no D-Bus or desktop crates): local airing alerts run on cached `nextAiringEpisode` timestamps with 0 API calls, and AniList account alerts use a 2-stage `unreadNotificationCount` pre-check.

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

## Log in

1. Launch `anits` and press `Enter` (or `Ctrl+O`) on **Authorize App** to open AniList in your browser
2. Approve the app, copy the access token shown on AniList's pin page, and paste it into **Access Token**
3. Press `Enter` to connect and sync your library (tokens last one year)

> [!TIP]
> you also can use your own AniList OAuth client instead? Press `Ctrl+E` on the login screen (or set `ANILIST_CLIENT_ID`), and set your app's `Redirect URL` in [AniList Developer Settings](https://anilist.co/settings/developer) to `https://anilist.co/api/v2/oauth/pin`.

## Keybindings

Navigation:  `j`/`k` or arrows to move, `h`/`l` or `Tab` between panes, `Ctrl+D`/`Ctrl+U` to scroll half a page, `g`/`G` for top/bottom. Everything else is shown where you need it: hints in the footer and modal footers, and `?` (or `,`) opens Help & Settings. Any binding can be overridden under `[keys]` in `config.toml`.

## Configuration

Settings live in `~/.config/anits/config.toml`, created with defaults on first run. Omit any key to use its default; invalid values are ignored with a startup warning. Press `r` in Help & Settings (`?`) to live-reload edits — toggles there also write back in place, preserving your comments and layout.

Only set what you change:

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

Themes: `anilist`, `terminal`, `catppuccin-mocha`, `tokyo-night`, `nord`, `gruvbox`, `dracula`. Full reference: [docs/configuration.md](docs/configuration.md).

- Auth session: `~/.config/anits/auth.json` (`0o600` on Unix)
- Cache: `~/.cache/anits/`

## License

[MIT](LICENSE)
