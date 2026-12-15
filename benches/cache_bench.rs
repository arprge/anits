use std::collections::HashMap;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use anits::cache::{
    LibrarySnapshot, SNAPSHOT_SCHEMA_VERSION, SnapshotMode, binary_snapshot_path,
    encode_binary_snapshot, fast_resize_rgba8, load_library_snapshot, pad_cover_vertical,
    peek_snapshot_freshness,
};
use anits::domain::{
    AnimeItem, EntryId, LibraryCollection, LibraryEntry, LibraryStatus, MediaId, NextAiringEpisode,
    ScoreRaw,
};
use criterion::{BatchSize, BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use image::{DynamicImage, ImageBuffer, Rgba};

fn make_sample_library(count: usize) -> LibraryCollection {
    let mut lists: HashMap<LibraryStatus, Vec<AnimeItem>> = HashMap::new();
    for idx in 0..count {
        let status = LibraryStatus::ALL[idx % LibraryStatus::ALL.len()];
        let id_num = u32::try_from(idx + 1).expect("non-zero id");
        let item = AnimeItem::new(
            MediaId(NonZeroU32::new(id_num).expect("non-zero media id")),
            format!("Frieren: Beyond Journey's End — Episode Arc {id_num}"),
            Some(format!("Sousou no Frieren Part {id_num}")),
            Some(24),
            if idx % 3 == 0 {
                "RELEASING".to_owned()
            } else {
                "FINISHED".to_owned()
            },
            Some(u8::try_from(70 + (idx % 30)).unwrap_or(85)),
            vec![
                "Adventure".to_owned(),
                "Drama".to_owned(),
                "Fantasy".to_owned(),
            ],
            "Over their decade-long quest to defeat the Demon King, the members of the hero's party forged bonds that continue to shape their journeys long after peace returned to the realm.".to_owned(),
            Some(format!("https://s4.anilist.co/file/anilistcdn/media/anime/cover/large/bx{id_num}.jpg")),
            Some(format!("https://anilist.co/anime/{id_num}")),
            LibraryEntry {
                id: NonZeroU32::new(100_000 + id_num).map(EntryId),
                status,
                progress: u32::try_from(idx % 24).unwrap_or(0),
                score: ScoreRaw::new(u8::try_from(60 + (idx % 40)).unwrap_or(80)),
            },
        )
        .with_next_airing(NextAiringEpisode::new(14, 1_732_888_800));
        lists.entry(status).or_default().push(item);
    }
    LibraryCollection::from_lists(lists)
}

fn temp_bench_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    std::env::temp_dir().join(format!(
        "anits_cache_bench_{label}_{}_{nanos}",
        std::process::id()
    ))
}

fn bench_cache_snapshots(c: &mut Criterion) {
    let username = "benchuser";
    let saved_at_unix = 1_700_000_000u64;

    for count in [500usize, 2_000] {
        let library = make_sample_library(count);
        let snapshot = LibrarySnapshot {
            version: SNAPSHOT_SCHEMA_VERSION,
            username: username.to_owned(),
            saved_at_unix,
            library,
        };

        let json_bytes = serde_json::to_vec(&snapshot).expect("serialize json");
        let raw_bytes =
            encode_binary_snapshot(&snapshot, SnapshotMode::Raw).expect("encode raw rkyv");
        let lz4_bytes =
            encode_binary_snapshot(&snapshot, SnapshotMode::Lz4).expect("encode lz4 rkyv");

        let mut save_group = c.benchmark_group("cache_save");
        save_group.throughput(Throughput::Elements(count as u64));
        save_group.bench_with_input(BenchmarkId::new("json", count), &snapshot, |b, snap| {
            b.iter(|| serde_json::to_vec(std::hint::black_box(snap)).expect("json"));
        });
        save_group.bench_with_input(BenchmarkId::new("rkyv_raw", count), &snapshot, |b, snap| {
            b.iter(|| {
                encode_binary_snapshot(std::hint::black_box(snap), SnapshotMode::Raw).expect("raw")
            });
        });
        save_group.bench_with_input(BenchmarkId::new("rkyv_lz4", count), &snapshot, |b, snap| {
            b.iter(|| {
                encode_binary_snapshot(std::hint::black_box(snap), SnapshotMode::Lz4).expect("lz4")
            });
        });
        save_group.finish();

        let json_dir = temp_bench_dir(&format!("json_{count}"));
        let raw_dir = temp_bench_dir(&format!("raw_{count}"));
        let lz4_dir = temp_bench_dir(&format!("lz4_{count}"));
        std::fs::create_dir_all(&json_dir).expect("create json dir");
        std::fs::create_dir_all(&raw_dir).expect("create raw dir");
        std::fs::create_dir_all(&lz4_dir).expect("create lz4 dir");

        std::fs::write(json_dir.join("library.json"), &json_bytes).expect("write json");
        std::fs::write(binary_snapshot_path(&raw_dir, username), &raw_bytes).expect("write raw");
        std::fs::write(binary_snapshot_path(&lz4_dir, username), &lz4_bytes).expect("write lz4");

        let mut load_group = c.benchmark_group("cache_load");
        load_group.throughput(Throughput::Elements(count as u64));
        load_group.bench_with_input(
            BenchmarkId::new("json_plus_rebuild", count),
            &json_dir,
            |b, dir| {
                b.iter(|| {
                    let bytes = std::fs::read(dir.join("library.json")).expect("read json");
                    let mut snap: LibrarySnapshot =
                        serde_json::from_slice(&bytes).expect("parse json");
                    snap.library.rebuild_search_indexes();
                    snap
                });
            },
        );
        load_group.bench_with_input(
            BenchmarkId::new("rkyv_raw_load", count),
            &raw_dir,
            |b, dir| {
                b.iter(|| load_library_snapshot(std::hint::black_box(dir), username).expect("raw"));
            },
        );
        load_group.bench_with_input(
            BenchmarkId::new("rkyv_lz4_load", count),
            &lz4_dir,
            |b, dir| {
                b.iter(|| load_library_snapshot(std::hint::black_box(dir), username).expect("lz4"));
            },
        );
        load_group.bench_with_input(
            BenchmarkId::new("rkyv_raw_peek", count),
            &raw_dir,
            |b, dir| {
                b.iter(|| {
                    peek_snapshot_freshness(
                        std::hint::black_box(dir),
                        username,
                        saved_at_unix + 5,
                        10,
                    )
                    .expect("raw peek")
                });
            },
        );
        load_group.bench_with_input(
            BenchmarkId::new("rkyv_lz4_peek", count),
            &lz4_dir,
            |b, dir| {
                b.iter(|| {
                    peek_snapshot_freshness(
                        std::hint::black_box(dir),
                        username,
                        saved_at_unix + 5,
                        10,
                    )
                    .expect("lz4 peek")
                });
            },
        );
        load_group.finish();

        let _ = std::fs::remove_dir_all(&json_dir);
        let _ = std::fs::remove_dir_all(&raw_dir);
        let _ = std::fs::remove_dir_all(&lz4_dir);
    }
}

fn pad_cover_vertical_baseline(img: DynamicImage) -> DynamicImage {
    let (w, h) = (img.width(), img.height());
    let pad_y = h / 25;
    if w == 0 || h == 0 || pad_y == 0 {
        return img;
    }
    let rgba = img.to_rgba8();
    let mut canvas = ImageBuffer::from_pixel(w, h + pad_y * 2, Rgba([0, 0, 0, 0]));
    image::imageops::replace(&mut canvas, &rgba, 0, i64::from(pad_y));
    DynamicImage::ImageRgba8(canvas)
}

fn bench_pad_cover_vertical(c: &mut Criterion) {
    let img = DynamicImage::ImageRgba8(ImageBuffer::from_pixel(
        460,
        650,
        Rgba([120, 180, 240, 255]),
    ));

    let mut group = c.benchmark_group("pad_cover_vertical_460x650");
    group.throughput(Throughput::Bytes(460 * 650 * 4));
    group.bench_function("before_to_rgba8_replace", |b| {
        b.iter_batched(
            || img.clone(),
            pad_cover_vertical_baseline,
            BatchSize::SmallInput,
        );
    });
    group.bench_function("after_scanline_copy", |b| {
        b.iter_batched(|| img.clone(), pad_cover_vertical, BatchSize::SmallInput);
    });
    group.finish();
}

fn bench_cover_resize(c: &mut Criterion) {
    let src = ImageBuffer::from_fn(460, 690, |x, y| {
        Rgba([
            (x % 256) as u8,
            (y % 256) as u8,
            ((x + y) % 256) as u8,
            255,
        ])
    });

    let mut group = c.benchmark_group("cover_resize_460x690_to_240x360");
    group.throughput(Throughput::Bytes(460 * 690 * 4));
    group.bench_function("before_image_triangle", |b| {
        b.iter(|| {
            image::imageops::resize(
                std::hint::black_box(&src),
                240,
                360,
                image::imageops::FilterType::Triangle,
            )
        });
    });
    group.bench_function("after_fast_image_resize_catmull_rom", |b| {
        b.iter(|| fast_resize_rgba8(std::hint::black_box(&src), 240, 360));
    });
    group.finish();
}

criterion_group!(
    benches,
    bench_cache_snapshots,
    bench_pad_cover_vertical,
    bench_cover_resize
);
criterion_main!(benches);
