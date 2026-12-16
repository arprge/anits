use std::collections::HashMap;
use std::hint::black_box;
use std::num::NonZeroU32;

use anits::config::{AppConfig, AuthSession};
use anits::domain::{
    AnimeItem, AnimeSeason, BrowseBundle, BrowseViewMode, CatalogMedia, EntryId, LibraryCollection,
    LibraryEntry, LibraryStatus, MediaId, MediaType, NextAiringEpisode, ScoreRaw,
};
use anits::{AppCommand, AppEvent, AppState};
use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use ratatui::Terminal;
use ratatui::backend::TestBackend;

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
            Some(format!(
                "https://s4.anilist.co/file/anilistcdn/media/anime/cover/large/bx{id_num}.jpg"
            )),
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

fn make_bench_state(count: usize) -> AppState {
    let auth = AuthSession {
        access_token: Some("tok-bench".to_owned()),
        client_id: Some("cid-bench".to_owned()),
        username: Some("benchuser".to_owned()),
    };
    let mut state = AppState::from_config(AppConfig::default(), auth);
    state.library = make_sample_library(count);
    state.rebuild_visible_rows();
    state
}

fn bench_render_500(c: &mut Criterion) {
    let mut state = make_bench_state(500);
    assert_eq!(state.library.total_count(), 500);

    let mut terminal = Terminal::new(TestBackend::new(140, 44)).expect("test terminal");

    let mut group = c.benchmark_group("render_500_items");
    group.throughput(Throughput::Elements(1));

    group.bench_function("render_500_before_alloc_overview", |b| {
        b.iter(|| {
            state.invalidate_overview();
            let _visible = black_box(state.visible_items());
            terminal
                .draw(|frame| anits::ui::render(frame, black_box(&mut state)))
                .expect("render");
        });
    });

    // Prime cached overview so steady-state iterations exercise zero-alloc cached rendering.
    terminal
        .draw(|frame| anits::ui::render(frame, &mut state))
        .expect("prime render");

    group.bench_function("render_500_after_zero_alloc_cached", |b| {
        b.iter(|| {
            terminal
                .draw(|frame| anits::ui::render(frame, black_box(&mut state)))
                .expect("render");
        });
    });

    group.finish();
}

fn bench_render_browse(c: &mut Criterion) {
    let mut state = make_bench_state(100);
    let request_seq = match state.open_seasonals().as_slice() {
        [AppCommand::FetchBrowse { request_seq, .. }] => *request_seq,
        _ => 1,
    };
    let catalog_items: Vec<CatalogMedia> = (1..=25)
        .map(|i| CatalogMedia {
            id: MediaId(NonZeroU32::new(i).expect("non-zero id")),
            media_type: MediaType::Anime,
            title: format!("Trending Anime #{i}"),
            alt_title: Some(format!("Alt Title #{i}")),
            episodes: Some(12),
            release_status: "RELEASING".to_owned(),
            format: Some("TV".to_owned()),
            season: Some(AnimeSeason::Fall),
            season_year: Some(2026),
            next_airing: NextAiringEpisode::new(5, 1_796_500_000),
            average_score: Some(80 + u8::try_from(i % 15).unwrap_or(0)),
            popularity: Some(120_000 - i * 2_000),
            genres: vec!["Action".to_owned(), "Drama".to_owned()],
            studio: Some("Madhouse".to_owned()),
            description_text: "Fast TUI Browse entry with Spotlight gauge and podium indicator."
                .to_owned(),
            cover_url: None,
            site_url: Some(format!("https://anilist.co/anime/{i}")),
        })
        .collect();
    state.apply_event(AppEvent::BrowseLoaded {
        epoch: state.session_epoch(),
        request_seq,
        media_type: MediaType::Anime,
        season: state.seasonals.season,
        year: state.seasonals.year,
        bundle: BrowseBundle {
            trending: catalog_items.clone(),
            this_season: catalog_items.clone(),
            next_season: vec![],
            popular: catalog_items.clone(),
            top_rated: catalog_items,
        },
        rate_limit: anits::RateLimitInfo::default(),
    });

    let mut terminal = Terminal::new(TestBackend::new(140, 44)).expect("test terminal");
    let mut group = c.benchmark_group("render_browse_25");
    group.throughput(Throughput::Elements(1));
    state.seasonals.view_mode = BrowseViewMode::Grid;
    group.bench_function("render_browse_grid_steady_state", |b| {
        b.iter(|| {
            terminal
                .draw(|frame| anits::ui::render(frame, black_box(&mut state)))
                .expect("render browse grid");
        });
    });
    state.seasonals.view_mode = BrowseViewMode::List;
    group.bench_function("render_browse_list_steady_state", |b| {
        b.iter(|| {
            terminal
                .draw(|frame| anits::ui::render(frame, black_box(&mut state)))
                .expect("render browse list");
        });
    });
    group.finish();
}

criterion_group!(benches, bench_render_500, bench_render_browse);
criterion_main!(benches);
