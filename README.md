# anits

TUI client for [AniList](https://anilist.co), written in Rust with `ratatui` and `ratatui-image`

## Preview

![fuzzy](assets/screenshots/search.png)
![add](assets/screenshots/add.png)
![Help and settings modal](assets/screenshots/settings.png)
![Browse](assets/screenshots/browse.png)
![Grid](assets/screenshots/noti.png)
## Features 

- Manage anilist anime and manga lists
- Fuzzy search across the current list or all lists, and sort 
- Browse trending, seasonal, popular, and top-rated AniList catalogs (`b`) in grid, carousel, or list view, or search AniList directly (`A`) to add titles
- Edit progress (`+`/`-`), list status (`a`), ratings (`r`), and personal notes (`n`) with optimistic updates and rollback if a request fails
- Follow your AniList `scoreFormat` (`9.8/10`, `100`, `10`, `5★`, `3-point smiley`) or change if you need to
- Render cover art in terminals that support image protocols (Kitty, Ghostty, WezTerm, etc.), with optional adaptive accents pulled from the cover
- Opt-in episode airing & AniList account notifications (`?` → `n`; run `anits notify --watch` in the background to keep alerts working with the terminal closed) via Kitty `OSC 99` and OS-native desktop notifications
- Themes with transparency and background tint and full mouse support

## Under the hood

Cache snapshots use `rkyv` + `lz4_flex` for instant startup while syncing in the background, and frames are wrapped in DEC Mode 2026 synchronized output with a zero-I/O, viewport-only render loop. Adaptive cover accents are computed in OKLCH with contrast checks against whatever theme you're using, while cover art is fetched, decoded, and SIMD-resized (`fast_image_resize`) off-thread into a disk + LRU cache that automatically prunes old entries and replaces updated covers by URL hash

Kitty keyboard protocol support normalizes non-Latin layouts so `hjkl` and shortcuts work with Cyrillic and other scripts, opt-in `OSC 11`/`111` dynamically tints translucent terminal backgrounds to the theme or cover accent, and `OSC 99` handles notifications. Memory allocations run on `mimalloc`, fuzzy search runs on `nucleo-matcher`, and edits use optimistic updates backed by a background queue

## Installation

#### Via Cargo 

it's on crates.io, so you can just:
```bash
cargo install anits
```

Or binary:
```bash
cargo install cargo-binstall
cargo binstall anits
```
---

> [!TIP]
> If `anits` isn't found after installing, add Cargo's `bin` directory to your `PATH`:
``` bash
export PATH="$HOME/.cargo/bin:$PATH" 
```
fish:
``` shell
fish_add_path ~/.cargo/bin
```

---

#### Standalone binary (without Cargo)

```bash
curl -fsSL https://raw.githubusercontent.com/arprge/anits/main/install.sh | sh
```

### Build from source

```bash
git clone https://github.com/arprge/anits.git
cd anits
cargo install --path . --locked
```

## Log in

1. Launch `anits` and press `Enter` (or `Ctrl+O`) on **Authorize App** to open AniList in your browser
<img width="600" alt="screenshot_2026-12-17_17-57-28" src="https://github.com/user-attachments/assets/9d548be0-ef08-47df-b158-a81816dbd720" />

2. Approve the app, copy the access token shown on AniList's pin page, and paste it into **Access Token**

<img width="600" alt="screenshot_2026-12-17_17-57-49" src="https://github.com/user-attachments/assets/341efd34-ef20-4adb-91f9-b1cbc977f13c" />

3. Press `Enter` to connect and sync your library (tokens last one year)

> [!TIP]
> Want to use your own AniList OAuth client instead? Press `Ctrl+E` on the login screen (or set `ANILIST_CLIENT_ID`), and set your app's `Redirect URL` in [AniList Developer Settings](https://anilist.co/settings/developer) to `https://anilist.co/api/v2/oauth/pin`.

## Keybindings

Navigation:  `j`/`k` or arrows to move, `h`/`l` or `Tab` between panes, `Ctrl+D`/`Ctrl+U` to scroll half a page, `g`/`G` for top/bottom. Everything else is shown where you need it: hints in the footer and modal footers, and `?` (or `,`) opens Help & Settings. Any binding can be overridden under `[keys]` in `config.toml`.

## Configuration

Full reference: [docs/configuration.md](docs/configuration.md).

Settings live in `~/.config/anits/config.toml`, created with defaults on first run. Omit any key to use its default; invalid values are ignored with a startup warning. Press `r` in the help menu (`?`) to live-reload edits — toggles there also write back in place, preserving your comments and layout.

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

Themes: `anilist`, `terminal`, `catppuccin-mocha`, `tokyo-night`, `nord`, `gruvbox`, `dracula`.

- Auth session: `~/.config/anits/auth.json` (`0o600` on Unix)
- Cache: `~/.cache/anits/`

## License

[MIT](LICENSE)
