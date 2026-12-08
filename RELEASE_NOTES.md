# v0.1.4

## Browse & Modals
- **Browse views (`t` to cycle)**:
  - **Carousel**: Horizontal card strip with a mirrored-L Info + Synopsis panel.
  - **Grid**: Multi-row cover grid with 2D navigation, `Tab` / `Shift+Tab` section switching, and off-screen cover prefetching.
  - **List**: Spotlight + ranked Browse table with a right-hand section switcher.
- **Details popup (`Enter` / `i`)**: Full-width title header with status/score badges, cover art, studio, score bar, airing countdown, genre chips, and scrollable synopsis (`j` / `k`).
- **Quick Search & Add (`A`)**: 2-row result cards with `4×2` cover thumbnails.
- **Personal Notes (`n`)**: Added personal note editing/syncing and Spotlight display; fixed `Backspace` clearing the entire input in the numeric rating modal.

## UI & Cover Art
- Compacted Help modal layout, softened adaptive cover-accent saturation, standardized the `score_micro_bar` across views, and shortened status/view switch toasts to `900ms`.
- Center-cropped covers to `2:3` for uniform card framing, used `large` / `medium` URLs for Browse and Search thumbnails, raised cover cache capacity to `48`, and added `Load Failed` / `Failed` placeholders when offline.

## Rate-Limit & Network Reliability
- **Burst protection & sync deduplication** (`ef27787`):
  - Added 150ms inter-chunk pacing for multi-chunk `MediaListCollection` fetches to avoid AniList's burst limiter.
  - Deduplicated manual `R` refreshes while a library sync is already in flight.
  - Added a 10-second startup snapshot freshness window to skip redundant fetches after an accidental close/reopen.
  - Bumped progress debounce from `250ms` to `340ms` and paced pending progress flushes on quit (`150ms` between mutations, `3s` timeout).
- **Cold-start & flaky network recovery** (`ef27787`, `94ea5b6`):
  - Added an automatic 1-shot retry (`350ms` delay) for read-only GraphQL queries (`Viewer`, `MediaListCollection`) on transient transport errors (timeout, connect failure, abrupt connection drop/EOF) and `502`/`503`/`504` responses, while never retrying `401`, `429`, or mutations.
  - Added loopback HTTP tests covering cold-start connection drops, `503` recovery, `429` non-retry + local backoff, and multi-chunk pacing.

## UI & Navigation
- **Pane-aware mouse support** (`2140de8`):
  - Enabled terminal mouse capture with clean restore on exit/panic (`DisableMouseCapture`).
  - Added `LayoutRegions` hitbox tracking for clicking table rows, switching collections/compact tabs, focusing panes, activating/unfocusing search, dismissing/selecting modals, cycling Help settings, and two-click Sign Out safety.
  - Added pane-aware mouse wheel scrolling for Spotlight synopsis, anime table, collections sidebar, and modals while ignoring hover/move events.
- **Lookahead table scrolling** (`6f70f42`):
  - Added Neovim/Helix-style `scrolloff = 2` lookahead scrolling so the anime table scrolls before reaching the top/bottom viewport edge when more entries are available.
- **Dynamic cover scaling & `extraLarge` artwork** (`bf5db56`):
  - Preferred AniList `extraLarge` cover URLs (falling back to `large` / `medium`) and switched to `Resize::Scale(Triangle)` so covers resize smoothly across terminal sizes.
  - Scaled cover width monotonically from total terminal width (`root_width / 4`, capped at `44` cols) with vertical centering for narrow covers and ~4% transparent sub-cell vertical padding (`pad_cover_vertical`).
- **Airing schedule & clipboard** (`e346594`, `af3e098`):
  - Tracked unwatched aired episodes for currently airing (`RELEASING`) anime with client-side airing-boundary refreshes and `Unwatched` sorting (`e346594`).
  - Added `V` keybinding to copy the selected anime's AniList URL via system clipboard or OSC 52 (`af3e098`).

## Performance & Memory Efficiency
- **Cover cache, viewport rendering & snapshot coalescing** (`eff9712`):
  - Lowered in-memory `CoverCache` LRU capacity from `64` to `34` entries and gated concurrent image decodes with a `4`-permit semaphore.
  - Rendered only the visible table viewport rows around `table_offset` instead of allocating all rows on every keypress.
  - Coalesced queued `SaveSnapshot` persistence operations per user and restricted `prune_cover_cache` to full library syncs.

## Caching & Cover Art
- **Aspect normalization, Browse snapshots & failure placeholders** (`5335355`):
  - Added `normalize_cover_aspect` (`2:3` center-crop) and trimmed `pad_cover_vertical` margins (`h / 50`) for uniform card/spotlight framing across terminal font aspect ratios.
  - Preferred `large` covers for Browse and `medium` covers for Quick Search thumbnails; raised `DEFAULT_COVER_CACHE_CAPACITY` to `48`, `MAX_CONCURRENT_COVER_DOWNLOADS` to `6`, and `BROWSE_SNAPSHOT_SCHEMA_VERSION` to `2`.
  - Added `CoverCache::is_failed` so offline/failed cover downloads show `Load Failed` / `Failed` instead of `No Cover`.
- **URL-keyed cover art cache** (`src/cache.rs`, `src/app.rs`):
  - Keyed cover cache files by both `media_id` and a deterministic URL hash (`<media_id>_<url_hash>.img`) so covers update automatically whenever AniList replaces an artwork URL, with zero extra HTTP requests.
  - Invalidated in-memory `CoverCache` entries on sync when an anime's `cover_url` changes.
- **Automatic disk cache pruning** (`src/cache.rs`, `src/app.rs`):
  - Background pruning after full library syncs removes legacy `<id>.img` files, stale-URL covers, and orphaned covers from removed entries, while capping retained disk covers at `500` most-recently-modified files.

## Internal / Docs
- **Reduced stack footprint** (`47f88ee`): boxed `AnimeItem` inside `PendingRollback::Delete` to shrink `PendingRollback` / `AppCommand` / `AppEvent` enum size.
- **Docs** (`0c2fc72`): updated README theme description.

## Rust 2024, Terminal Protocols & TUI Stack
- **Rust 2024 edition & modernized TUI stack** (`Cargo.toml`, `src/main.rs`, `src/app.rs`, `src/ui.rs`):
  - Upgraded to `edition = "2024"` (`rust-version = "1.88"`), `ratatui 0.30.2`, `crossterm 0.29.0` (`event-stream`), and `ratatui-image 11.1.0` (`crossterm` backend only, no `chafa` C dependency).
- **DEC Mode 2026 synchronized output** (`src/app.rs`, `src/main.rs`):
  - Added `SyncCrosstermBackend` wrapping `BeginSynchronizedUpdate` / `EndSynchronizedUpdate` around each frame with `Drop` and `restore_terminal()` safety so terminal redraws are atomic and flicker-free.
- **Bracketed paste support** (`src/main.rs`, `src/app.rs`):
  - Enabled `EnableBracketedPaste` / `DisableBracketedPaste` and added `AppState::handle_paste` (`PasteOutcome`) for single-event pasting into the OAuth token field and instant search bar.

## Search, Caching & Render Performance
- **Zero-copy `rkyv` + `lz4_flex` binary snapshot cache** (`src/domain.rs`, `src/cache.rs`, `benches/cache_bench.rs`):
  - Added `rkyv 0.8` serialization with 32-byte-aligned `ANITSRK2` framing, pure-Rust `lz4_flex` compression, `bytecheck` validation, O(1) header `peek_snapshot_freshness`, and automatic `.json` fallback.
  - Replaced `pad_cover_vertical` pixel-by-pixel copying with a single-allocation scanline copy.
- **Ranked multi-field fuzzy search & highlighting** (`src/search.rs`, `src/app.rs`, `src/ui.rs`, `benches/search_bench.rs`):
  - Added `FuzzySearchEngine` (`nucleo-matcher 0.3`) scoring across title (`3x`), alt-title (`2x`), and genres (`1x`) with deterministic tie-breaking and UTF-8 char-offset match highlighting in the anime table.
- **Zero-alloc table render path & cached overview** (`src/app.rs`, `src/ui.rs`, `benches/render_bench.rs`):
  - Switched table rendering to `VisibleItems::Indexed` (eliminating per-frame row reference `Vec` allocations) and cached `LibraryOverview` stats with mutation/airing-boundary invalidation.

## Adaptive Cover-Art Accents
- **Perceptual OKLCH cover-accent extraction & adaptation** (`src/color.rs`, `src/cache.rs`, `src/ui.rs`, `benches/color_bench.rs`):
  - Extracts dominant vivid cover hues off-thread during image decode using 18-sector OKLab/OKLCH binning with quadratic chroma (`C²`) weighting and circular smoothing.
  - Adapts accents to satisfy WCAG contrast (`>= 4.5:1` / `>= 3.0:1`) and calm saturation (`<= 0.50`) on RGB themes, and preserves exact OKLCH hues as balanced truecolor RGB on the `terminal` theme (respecting `NO_COLOR` and `COLORFGBG`).
  - Added `?` Help modal toggle (`[c]`) and `adaptive_cover_accent` config persistence.

## Benchmarks, Tests & Code Structure
- **Rust 2024 module split & CI fixes** (`5335355`, `14d708c`, `bd5bb82`, `06640f6`):
  - Split `src/api.rs`, `src/app.rs`, and `src/ui.rs` into cohesive Rust 2024 submodules (`tests.rs`, `handlers.rs`, `browse.rs`, `runtime.rs`, `library.rs`, `modals.rs`) with shared builders in `src/test_support.rs`.
  - Added Criterion benchmark suites in `benches/` (`cache_bench`, `search_bench`, `color_bench`, `render_bench`), integration tests in `tests/integration.rs`, and `TestBackend` UI acceptance tests in `tests/ui_refinements.rs`.
  - Configured `SyncCrosstermBackend` tests with a fixed `80×24` viewport for headless CI runners.
