use std::collections::HashMap;
use std::hint::black_box;
use std::num::NonZeroU32;

use anits::domain::{AnimeItem, EntryId, LibraryCollection, LibraryEntry, LibraryStatus, MediaId};
use anits::search::FuzzySearchEngine;
use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};

fn make_item(
    id: u32,
    status: LibraryStatus,
    title: String,
    alt_title: Option<String>,
    genres: Vec<String>,
) -> AnimeItem {
    AnimeItem::new(
        MediaId(NonZeroU32::new(id).expect("non-zero media id")),
        title,
        alt_title,
        Some(24),
        "FINISHED".to_owned(),
        Some(82),
        genres,
        "Realistic library benchmark item description.".to_owned(),
        None,
        None,
        LibraryEntry {
            id: NonZeroU32::new(id + 10_000).map(EntryId),
            status,
            progress: 12,
            score: None,
        },
    )
}

fn build_thousand_item_library() -> LibraryCollection {
    const TITLES: &[(&str, Option<&str>, &[&str])] = &[
        (
            "Frieren: Beyond Journey's End",
            Some("Sousou no Frieren"),
            &["Adventure", "Drama", "Fantasy"],
        ),
        (
            "Delicious in Dungeon",
            Some("Dungeon Meshi"),
            &["Adventure", "Comedy", "Fantasy"],
        ),
        (
            "Steins;Gate",
            Some("Steins Gate"),
            &["Drama", "Sci-Fi", "Thriller"],
        ),
        (
            "Bocchi the Rock!",
            None,
            &["Comedy", "Music", "Slice of Life"],
        ),
        (
            "Dandadan",
            None,
            &["Action", "Comedy", "Sci-Fi", "Supernatural"],
        ),
        (
            "Attack on Titan",
            Some("Shingeki no Kyojin"),
            &["Action", "Drama", "Fantasy"],
        ),
        (
            "Fullmetal Alchemist: Brotherhood",
            Some("Hagane no Renkinjutsushi"),
            &["Action", "Adventure", "Drama", "Fantasy"],
        ),
        ("Vinland Saga", None, &["Action", "Adventure", "Drama"]),
        (
            "Mob Psycho 100",
            None,
            &["Action", "Comedy", "Supernatural"],
        ),
        ("Odd Taxi", None, &["Drama", "Mystery", "Psychological"]),
    ];

    let mut lists: HashMap<LibraryStatus, Vec<AnimeItem>> = HashMap::new();
    for status in LibraryStatus::ALL {
        lists.insert(status, Vec::new());
    }

    for idx in 0..1_000u32 {
        let status = LibraryStatus::ALL[(idx as usize) % LibraryStatus::ALL.len()];
        let bucket = lists.get_mut(&status).expect("bucket exists");
        if (idx as usize) < TITLES.len() {
            let (title, alt, genres) = TITLES[idx as usize];
            bucket.push(make_item(
                idx + 1,
                status,
                title.to_owned(),
                alt.map(str::to_owned),
                genres.iter().map(|g| (*g).to_owned()).collect(),
            ));
        } else {
            let (base_title, base_alt, base_genres) = TITLES[(idx as usize) % TITLES.len()];
            let suffix = idx / (TITLES.len() as u32);
            let title = if idx % 17 == 0 {
                format!("Café {base_title} Season {suffix}")
            } else {
                format!("{base_title} Part {suffix}")
            };
            let alt = base_alt.map(|a| format!("{a} {suffix}"));
            let genres = base_genres.iter().map(|g| (*g).to_owned()).collect();
            bucket.push(make_item(idx + 1, status, title, alt, genres));
        }
    }

    LibraryCollection::from_lists(lists)
}

fn baseline_scan(library: &LibraryCollection, query: &str) -> Vec<(LibraryStatus, usize)> {
    let needle = query.trim().to_lowercase();
    let mut rows = Vec::new();
    for &status in &LibraryStatus::ALL {
        for (idx, item) in library.items_for(status).iter().enumerate() {
            if item.matches_normalized(&needle) {
                rows.push((status, idx));
            }
        }
    }
    rows
}

fn bench_search_queries(c: &mut Criterion) {
    let library = build_thousand_item_library();
    assert_eq!(library.total_count(), 1_000);

    let queries = [
        ("short_fr", "fr"),
        ("medium_frieren", "frieren"),
        ("fuzzy_bynd_jrny", "bynd jrny"),
        ("miss_zzzzz", "zzzzz"),
    ];

    let mut group = c.benchmark_group("search_1000_items");
    for (label, query) in queries {
        group.bench_with_input(
            BenchmarkId::new("baseline_substring", label),
            query,
            |b, q| {
                b.iter(|| black_box(baseline_scan(black_box(&library), black_box(q))));
            },
        );

        let mut engine = FuzzySearchEngine::new();
        group.bench_with_input(BenchmarkId::new("fuzzy_ranked", label), query, |b, q| {
            b.iter(|| {
                black_box(engine.filter_and_rank(
                    black_box(&library),
                    black_box(&LibraryStatus::ALL),
                    black_box(q),
                ))
            });
        });
    }
    group.finish();
}

criterion_group!(benches, bench_search_queries);
criterion_main!(benches);
