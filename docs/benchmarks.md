# Why all that

Criterion benches (averaged across a 4-vCPU Xeon CI box and an i5-8350U laptop)
Yes I care about milliseconds

## Quick summary

| Choice | Instead of | Why |
|---|---|---|
| `fast_image_resize` (`only_u8x4`) | `image::imageops::resize` | **6.5× faster** than Triangle (0.96 ms vs 6.27 ms; **~133–178 ms saved** on 25-cover grid) |
| `rkyv` + `lz4_flex` + 32-byte header peek | `serde_json` | 6.8–7.3× smaller on disk, 2.4–2.5× faster load, ~155× faster freshness check |
| `mimalloc` | System glibc | -32.2% on rkyv loads and -13.2% on renders for +144 KB binary size |
| `tokio` `current_thread` | `tokio` `multi_thread` | 1 thread / 77.2 µs startup vs 5 threads / 395.9 µs; heavy work uses `spawn_blocking` |
| Outward L-search in `adaptive_accent` | Naive grid scan | Cuts cold misses 84–98% (nord 1.11 ms → 186.7 µs) with identical RGB output |
| `lto = "thin"` + `codegen-units = 1` (no PGO) | 2-pass CI PGO | `-- --test` left 2,076 functions unprofiled and made `cache_load` +6.5% slower |

## Why `fast_image_resize` instead of `image`?

`image::imageops::resize` was taking 72–77% of the whole cover pipeline. Switching to `fast_image_resize` (`only_u8x4` SIMD) and copying scanlines directly in `pad_cover_vertical` fixed it (`460×650` JPEG → `240×360`, `†` = Xeon-only reference):

| Stage | Xeon | i5-8350U | Avg | Notes |
|---|---|---|---|---|
| `image::load_from_memory` (JPEG decode) † | 1.07 ms | — | 1.07 ms | |
| `extract_cover_accent` (OKLCH 24×36 grid) | 255.2 µs | 269.0 µs | 262.1 µs | Once per decode |
| `pad_cover_vertical` (old `to_rgba8` + `replace`) | 1.07 ms | 1.11 ms | 1.09 ms | |
| `pad_cover_vertical` (scanline copy) | 0.36 ms | 0.37 ms | 0.37 ms | ~3.0× faster |
| `image::imageops::resize` (Triangle) | 6.38 ms | 6.15 ms | 6.27 ms | Old baseline |
| `image::imageops::resize` (CatmullRom) † | 8.07 ms | — | 8.07 ms | |
| `fast_resize_rgba8` (CatmullRom SIMD) | 0.94 ms | 0.98 ms | **0.96 ms** | **6.5× faster** than Triangle; **8.6× faster** than image CatmullRom |
| `Picker::new_protocol` (halfblocks) † | 0.42 ms | — | 0.42 ms | |

For a 25-cover Browse Grid, that saves **~133–178 ms** of CPU time while upgrading from Triangle to CatmullRom.

## Why `rkyv` + `lz4_flex` instead of JSON?

`anits` caches your library locally so it opens immediately before AniList syncs. `rkyv` + `lz4_flex` is 6.8–7.3× smaller on disk and 2.4–2.5× faster to load than `serde_json`. On startup, `peek_snapshot_freshness_for` only reads the 32-byte `ANITSRK2` header instead of decompressing the whole file:

| Library Size | JSON | rkyv (raw) | rkyv + lz4 | vs. JSON |
|---|---|---|---|---|
| 100 items | 66.8 KB | 63.5 KB | 9.2 KB | 7.25× smaller |
| 500 items | 335.9 KB | 319.6 KB | 47.3 KB | 7.10× smaller |
| 2,000 items | 1,349.7 KB | 1,286.2 KB | 197.3 KB | 6.84× smaller |

| Operation (2-Machine Avg) | 500 items (Xeon / i5 / Avg) | 2,000 items (Xeon / i5 / Avg) | Notes |
|---|---|---|---|
| `cache_save/json` | 487.9 / 434.5 / 461.2 µs | 1.96 / 1.79 / 1.87 ms | |
| `cache_save/rkyv_raw` | 110.1 / 117.5 / 113.8 µs | 475.9 / 488.2 / 482.1 µs | 3.9–4.1× faster than JSON |
| `cache_save/rkyv_lz4` | 524.9 / 556.4 / 540.7 µs | 2.25 / 2.51 / 2.38 ms | Runs off-thread via `spawn_blocking` |
| `cache_load/json_plus_rebuild` | 1.67 / 1.67 / 1.67 ms | 6.45 / 6.70 / 6.58 ms | |
| `cache_load/rkyv_raw` | 575.3 / 600.5 / 587.9 µs | 2.29 / 2.51 / 2.40 ms | 2.7–2.8× faster than JSON |
| `cache_load/rkyv_lz4` | 660.8 / 701.1 / 681.0 µs | 2.64 / 2.82 / 2.73 ms | 1.58 ms with mimalloc (Xeon) |
| `peek_snapshot_freshness` (before) † | 159.1 µs (raw) / 250.3 µs (lz4) | 678.0 µs (raw) / 1.08 ms (lz4) | Read & decompressed everything |
| `peek_snapshot_freshness` (after) | 6.92 µs (raw) / 7.07 µs (lz4) | 7.15 µs (raw) / 6.95 µs (lz4) | 23×–155× faster (32-byte header) |

## Why `mimalloc` instead of system `glibc`?

Tested on identical release binaries on the Xeon host (3,816,280 B vs. 3,960,984 B, +144 KB / +3.8%):

| Workload | glibc | mimalloc | Delta |
|---|---|---|---|
| `cache_load_rkyv_lz4_2000` | 2,324.8 µs | 1,575.9 µs | -32.2% (-0.75 ms) |
| `cache_load_json_2000` | 6,226.6 µs | 5,356.8 µs | -14.0% (-0.87 ms) |
| `render_500_steady` | 1,592.0 µs | 1,382.0 µs | -13.2% (-0.21 ms) |
| `fuzzy_search_1000_fr` (worst-case) | 2,001.9 µs | 1,885.7 µs | -5.8% (-0.12 ms) |
| `fuzzy_search_1000_bynd_jrny` | 3,441.8 µs | 3,407.1 µs | -1.0% (noise) |
| `cover_resize_fast_catmull_240x360` | 935.5 µs | 957.2 µs | +2.3% (noise) |

## dropped

- 2-pass CI PGO (`release.yml`): Training with `cargo bench ... -- --test` (1 iteration per bench) left 2,076 functions with zero profile data. Binary size shrank 3,960,984 B → 3,536,792 B (-10.7%, mostly from `codegen-units=1`), but `cache_load_rkyv_lz4_2000` got +6.5% slower (1,575.9 µs → 1,678.4 µs) and `fuzzy_search_1000_fr` got +2.0% slower (1,885.7 µs → 1,924.2 µs). Removed PGO and kept `lto = "thin"`, `strip = true`, and `CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1`.
- `cached_overview`: Caching `LibraryOverview` across frames gave 1.61 ms vs 1.55 ms uncached on Xeon (1.63 ms vs 1.61 ms on i5-8350U) — pure noise, since computing the overview takes ~1–5 µs. Deleted it.

## Other benchmarked subsystems

### Adaptive cover colors (OKLCH)

Hoisting loop-invariant trig/luminance math and searching `L` outward from `orig_l` (with an early exit) keeps the RGB output identical while cutting cold misses by 84–98% (steady-state frames hit the 1-slot `thread_local!` cache in ~2 ns):

| Benchmark | Before (2-Machine Avg) | After (i5-8350U) | Speedup |
|---|---|---|---|
| `extract_cover_accent` (460×650) | 262.1 µs | 270.3 µs | Same (noise) |
| `adaptive_accent/anilist` | 91.3 µs | 1.51 µs | -98.4% (60×) |
| `adaptive_accent/catppuccin-mocha` | 197.4 µs | 22.93 µs | -88.4% (8.6×) |
| `adaptive_accent/tokyo-night` | 196.6 µs | 22.71 µs | -88.9% (8.7×) |
| `adaptive_accent/gruvbox` | 449.6 µs | 69.18 µs | -84.7% (6.5×) |
| `adaptive_accent/dracula` | 752.0 µs | 121.02 µs | -84.0% (6.3×) |
| `adaptive_accent/nord` | 1,113.4 µs (1.11 ms) | 186.65 µs | -83.9% (6.0×) |

### Fuzzy search (`nucleo-matcher`, 1,000 items)

| Query | `str::contains` (Xeon / i5 / Avg) | `FuzzySearchEngine` (Xeon / i5 / Avg) |
|---|---|---|
| `short_fr` ("fr") | 14.43 / 20.14 / 17.29 µs | 394.65 / 435.61 / 415.13 µs |
| `medium_frieren` ("frieren") | 15.88 / 20.97 / 18.43 µs | 311.03 / 342.26 / 326.65 µs |
| `fuzzy_bynd_jrny` ("bynd jrny") | 13.83 / 18.51 / 16.17 µs | 388.65 / 411.48 / 400.07 µs |
| `miss_zzzzz` ("zzzzz") | 88.38 / 95.33 / 91.86 µs | 211.35 / 233.42 / 222.39 µs |

Worst-case 100% match rate across 1,000 items finishes in 2.0–3.4 ms.

### UI rendering (`140×44` `TestBackend`)

| Benchmark (2-Machine Avg) | Xeon | i5-8350U | Avg | Notes |
|---|---|---|---|---|
| `render_500_with_visible_items_alloc` | 1.55 ms | 1.61 ms | 1.58 ms | |
| `render_500_steady_state` | 1.61 ms | 1.63 ms | 1.62 ms | 1.38 ms with mimalloc (Xeon) |
| `render_browse_grid_steady_state` (25 items) | 648.0 µs | 666.7 µs | 657.3 µs | |
| `render_browse_list_steady_state` (25 items) | 1.51 ms | 1.55 ms | 1.53 ms | |

## Machines & running it yourself

- Xeon (CI / Cloud): 4 vCPU Intel Xeon @ 2.30 GHz (AVX2), 15 GiB RAM, Ubuntu 24.04 (`rustc` edition 2024)
- i5-8350U (Laptop): Intel Core i5-8350U @ 1.70 GHz (4c/8t, up to 3.60 GHz, AVX2), 15 GiB RAM, Fedora (`rustc 1.100.0`, edition 2024)

```bash
cargo bench --bench cache_bench --bench search_bench --bench color_bench --bench render_bench
```
