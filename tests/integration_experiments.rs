//! Black-box acceptance and regression tests for Experiments 1–5.

use std::collections::HashMap;
use std::io::{self, Write};
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use anits::cache::{
    BINARY_SNAPSHOT_HEADER_LEN, BINARY_SNAPSHOT_MAGIC, LibrarySnapshot,
    MAX_UNCOMPRESSED_SNAPSHOT_BYTES, SNAPSHOT_FLAG_RAW, SNAPSHOT_SCHEMA_VERSION, SnapshotMode,
    binary_snapshot_path, encode_binary_snapshot, load_library_snapshot, peek_snapshot_freshness,
    remove_library_snapshot, save_library_snapshot, save_library_snapshot_with_mode, snapshot_path,
};
use anits::color::{
    adaptive_accent, adaptive_accent_with_options, contrast_ratio_rgb, extract_cover_accent,
};
use anits::config::{AppConfig, AuthSession, ThemePalette};
use anits::domain::{
    AnimeItem, EntryId, LibraryCollection, LibraryEntry, LibraryStatus, MediaId, NextAiringEpisode,
};
use anits::search::FuzzySearchEngine;
use anits::{
    ActiveModal, AppCommand, AppEvent, AppState, FilterScope, FocusPane, PasteOutcome, Screen,
    SyncCrosstermBackend,
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use image::{DynamicImage, ImageBuffer, Rgba};
use ratatui::Terminal;
use ratatui::backend::{Backend, TestBackend};
use ratatui::buffer::Buffer;
use ratatui::style::Modifier;
use ratatui::widgets::Paragraph;
use ratatui_image::picker::Picker;

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

fn unique_temp_dir(label: &str) -> PathBuf {
    let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "anits_integration_{label}_{}_{seq}",
        std::process::id()
    ))
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn media_id(raw: u32) -> MediaId {
    MediaId(NonZeroU32::new(raw).expect("non-zero media id"))
}

fn make_item(
    id: u32,
    status: LibraryStatus,
    title: &str,
    alt_title: Option<&str>,
    genres: &[&str],
    progress: u32,
    episodes: Option<u32>,
) -> AnimeItem {
    AnimeItem::new(
        media_id(id),
        title.to_owned(),
        alt_title.map(str::to_owned),
        episodes,
        "FINISHED".to_owned(),
        Some(88),
        genres.iter().map(|s| (*s).to_owned()).collect(),
        "Sample synopsis for integration tests.".to_owned(),
        Some(format!("https://cdn.anilist.co/cover/{id}.jpg")),
        Some(format!("https://anilist.co/anime/{id}")),
        LibraryEntry {
            id: NonZeroU32::new(id + 1000).map(EntryId),
            status,
            progress,
            score: None,
        },
    )
}

fn sample_library() -> LibraryCollection {
    let mut lists = HashMap::new();
    lists.insert(
        LibraryStatus::Watching,
        vec![
            make_item(
                1,
                LibraryStatus::Watching,
                "Frieren: Beyond Journey's End",
                Some("Sousou no Frieren"),
                &["Adventure", "Drama", "Fantasy"],
                14,
                Some(28),
            ),
            make_item(
                2,
                LibraryStatus::Watching,
                "Dandadan",
                None,
                &["Action", "Comedy", "Sci-Fi"],
                6,
                Some(12),
            ),
        ],
    );
    lists.insert(
        LibraryStatus::Planning,
        vec![make_item(
            3,
            LibraryStatus::Planning,
            "Café Terrace",
            None,
            &["Comedy", "Romance"],
            0,
            Some(12),
        )],
    );
    LibraryCollection::from_lists(lists)
}

fn authenticated_state(library: LibraryCollection) -> AppState {
    let auth = AuthSession {
        access_token: Some("tok-integration".to_owned()),
        client_id: Some("cid-integration".to_owned()),
        username: Some("nkaet".to_owned()),
    };
    let mut state = AppState::from_config(AppConfig::default(), auth);
    state.library = library;
    state.rebuild_visible_rows();
    state
}

fn buffer_to_string(buf: &Buffer) -> String {
    let mut out = String::new();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

fn find_text_origin(buf: &Buffer, needle: &str) -> (u16, u16) {
    for y in 0..buf.area.height {
        let mut row = String::with_capacity(buf.area.width as usize);
        for x in 0..buf.area.width {
            row.push_str(buf[(x, y)].symbol());
        }
        if let Some(byte_pos) = row.find(needle) {
            let col = u16::try_from(row[..byte_pos].chars().count()).expect("column fits u16");
            return (col, y);
        }
    }
    panic!(
        "expected {needle:?} in rendered buffer:\n{}",
        buffer_to_string(buf)
    );
}

#[derive(Clone, Default)]
struct RecordingWriter {
    bytes: Arc<Mutex<Vec<u8>>>,
}

impl RecordingWriter {
    fn snapshot(&self) -> Vec<u8> {
        self.bytes.lock().expect("lock writer").clone()
    }
}

impl Write for RecordingWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.bytes
            .lock()
            .expect("lock writer")
            .extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn find_all_positions(haystack: &[u8], needle: &[u8]) -> Vec<usize> {
    haystack
        .windows(needle.len())
        .enumerate()
        .filter_map(|(idx, window)| (window == needle).then_some(idx))
        .collect()
}

// ============================================================================
// Experiment 1: DEC Mode 2026 Synchronized Output & Bracketed Paste
// ============================================================================

#[test]
fn exp1_sync_crossterm_backend_balances_mode_2026_across_draw_and_clear() {
    const BEGIN_2026: &[u8] = b"\x1b[?2026h";
    const END_2026: &[u8] = b"\x1b[?2026l";

    let writer = RecordingWriter::default();
    let mut terminal = Terminal::new(SyncCrosstermBackend::new(writer.clone()))
        .expect("create terminal with SyncCrosstermBackend");

    // 1. Terminal::draw wraps cell updates in balanced Begin/End Mode 2026.
    terminal
        .draw(|frame| {
            frame.render_widget(Paragraph::new("Sync Frame 1"), frame.area());
        })
        .expect("draw frame 1");

    let after_draw = writer.snapshot();
    let begins_after_draw = find_all_positions(&after_draw, BEGIN_2026);
    let ends_after_draw = find_all_positions(&after_draw, END_2026);
    assert_eq!(begins_after_draw.len(), 1);
    assert_eq!(ends_after_draw.len(), 1);
    assert!(begins_after_draw[0] < ends_after_draw[0]);

    // 2. Backend::clear + Backend::flush also emits balanced Begin/End Mode 2026
    // (using Backend::clear directly avoids Terminal::clear querying stdin cursor position).
    Backend::clear(terminal.backend_mut()).expect("clear backend");
    Backend::flush(terminal.backend_mut()).expect("flush after clear");

    let after_clear = writer.snapshot();
    let begins_after_clear = find_all_positions(&after_clear, BEGIN_2026);
    let ends_after_clear = find_all_positions(&after_clear, END_2026);
    assert_eq!(begins_after_clear.len(), ends_after_clear.len());
    assert!(begins_after_clear.len() >= 2);
    for (begin_idx, end_idx) in begins_after_clear.iter().zip(ends_after_clear.iter()) {
        assert!(begin_idx < end_idx, "End2026 appeared before Begin2026");
    }

    // 3. Starting clear() without flush() still closes cleanly on Drop.
    let drop_writer = RecordingWriter::default();
    {
        let mut backend = SyncCrosstermBackend::new(drop_writer.clone());
        backend.clear().expect("begin sync via clear");
    }
    let after_drop = drop_writer.snapshot();
    let drop_begins = find_all_positions(&after_drop, BEGIN_2026);
    let drop_ends = find_all_positions(&after_drop, END_2026);
    assert_eq!(drop_begins.len(), 1);
    assert_eq!(drop_ends.len(), 1);
    assert!(drop_begins[0] < drop_ends[0]);
}

#[test]
fn exp1_bracketed_paste_populates_auth_and_library_filter() {
    // 1. Auth screen: paste into ClientId and Token (callback URL preserved, newlines stripped).
    let mut auth_state = AppState::from_config(AppConfig::default(), AuthSession::default());

    let cid_outcome = auth_state.handle_paste("  24680\r\n ");
    assert_eq!(
        cid_outcome,
        PasteOutcome {
            changed: true,
            commands: Vec::new(),
        }
    );

    // Move focus from ClientId -> OpenUrl -> Token via Tab.
    let _ = auth_state.handle_key(key(KeyCode::Tab));
    let _ = auth_state.handle_key(key(KeyCode::Tab));

    let oauth_callback = "  https://anilist.co/api/v2/oauth/pin#access_token=\r\ntoken-secret-123&token_type=Bearer  \n";
    let token_outcome = auth_state.handle_paste(oauth_callback);
    assert!(token_outcome.changed);
    assert!(token_outcome.commands.is_empty());

    if let Screen::Auth(ref auth) = auth_state.screen {
        assert_eq!(auth.client_id, "24680");
        assert_eq!(
            auth.token,
            "https://anilist.co/api/v2/oauth/pin#access_token=token-secret-123&token_type=Bearer"
        );
        assert!(auth.error.is_none());
    } else {
        panic!("expected Screen::Auth");
    }

    // 2. Library screen: ignored when filter_active == false; updates query, rows, and highlights when true.
    let mut lib_state = authenticated_state(sample_library());
    assert!(!lib_state.filter_active);
    assert_eq!(lib_state.handle_paste("frrn"), PasteOutcome::default());
    assert!(lib_state.filter_query.is_empty());

    lib_state.filter_active = true;
    lib_state.description_scroll = 5;
    let filter_outcome = lib_state.handle_paste("fr\r\nrn");
    assert!(filter_outcome.changed);
    assert!(!filter_outcome.commands.is_empty());
    assert_eq!(lib_state.filter_query, "fr rn");
    assert_eq!(lib_state.description_scroll, 0);
    assert_eq!(lib_state.visible_rows(), &[(LibraryStatus::Watching, 0)]);
    assert_eq!(lib_state.visible_title_highlights.len(), 1);
    assert!(!lib_state.visible_title_highlights[0].is_empty());
}

// ============================================================================
// Experiment 2: Binary .rkyv + lz4_flex Cache & Legacy JSON Fallback
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exp2_binary_rkyv_lz4_cache_lifecycle_freshness_and_json_fallback() {
    let dir = unique_temp_dir("exp2_cache");
    std::fs::create_dir_all(&dir).expect("create temp cache dir");
    let username = "Nkaet_Test";
    let library = sample_library();

    // Seed stale legacy .json file to verify save_library_snapshot cleans it up.
    let legacy_json_path = snapshot_path(&dir, username);
    std::fs::write(&legacy_json_path, b"{\"stale\":true}").expect("seed stale json");

    save_library_snapshot(dir.clone(), username.to_owned(), library.clone())
        .await
        .expect("save .rkyv snapshot");

    let rkyv_path = binary_snapshot_path(&dir, username);
    assert!(rkyv_path.exists(), ".rkyv snapshot should be created");
    assert!(
        !legacy_json_path.exists(),
        "legacy .json should be cleaned up on .rkyv save"
    );

    let raw_file_bytes = std::fs::read(&rkyv_path).expect("read .rkyv file");
    assert_eq!(&raw_file_bytes[0..8], BINARY_SNAPSHOT_MAGIC);

    // Load .rkyv snapshot and confirm search_haystack works immediately without rebuild_search_indexes().
    let loaded = load_library_snapshot(&dir, "nkaet_test").expect("load .rkyv snapshot");
    assert_eq!(loaded.version, SNAPSHOT_SCHEMA_VERSION);
    assert_eq!(loaded.library, library);
    let frieren = loaded
        .library
        .get(media_id(1))
        .expect("Frieren present in loaded snapshot");
    assert!(frieren.matches_filter("frieren"));
    assert!(frieren.matches_filter("sousou"));
    assert!(frieren.matches_filter("fantasy"));
    assert!(!frieren.matches_filter("mecha"));

    // Pre-flight freshness peek on LZ4 and Raw modes.
    assert_eq!(
        peek_snapshot_freshness(&dir, username, loaded.saved_at_unix + 5, 30),
        Some(true)
    );
    assert_eq!(
        peek_snapshot_freshness(&dir, username, loaded.saved_at_unix + 30, 30),
        Some(false)
    );
    assert_eq!(
        peek_snapshot_freshness(&dir, "other_user", loaded.saved_at_unix + 5, 30),
        None
    );

    save_library_snapshot_with_mode(
        dir.clone(),
        username.to_owned(),
        library.clone(),
        SnapshotMode::Raw,
    )
    .await
    .expect("save raw .rkyv snapshot");
    let raw_mode_bytes = std::fs::read(&rkyv_path).expect("read raw .rkyv");
    assert_eq!(
        u32::from_le_bytes(raw_mode_bytes[12..16].try_into().expect("flags slice")),
        SNAPSHOT_FLAG_RAW
    );
    let raw_loaded = load_library_snapshot(&dir, username).expect("load raw .rkyv");
    assert_eq!(raw_loaded.library, library);
    assert!(
        raw_loaded
            .library
            .get(media_id(1))
            .expect("item")
            .matches_filter("sousou")
    );
    assert_eq!(
        peek_snapshot_freshness(&dir, username, raw_loaded.saved_at_unix + 1, 10),
        Some(true)
    );

    // Seed valid legacy JSON fallback, then corrupt .rkyv in multiple ways.
    let fallback_snap = LibrarySnapshot {
        version: SNAPSHOT_SCHEMA_VERSION,
        username: username.to_owned(),
        saved_at_unix: raw_loaded.saved_at_unix,
        library: library.clone(),
    };
    std::fs::write(
        &legacy_json_path,
        serde_json::to_vec(&fallback_snap).expect("serialize fallback json"),
    )
    .expect("write fallback json");

    // 1. Corrupt magic
    let mut bad_magic = raw_mode_bytes.clone();
    bad_magic[0..4].copy_from_slice(b"JUNK");
    std::fs::write(&rkyv_path, &bad_magic).expect("write bad magic");
    assert!(peek_snapshot_freshness(&dir, username, raw_loaded.saved_at_unix + 1, 10).is_none());
    assert_eq!(
        load_library_snapshot(&dir, username)
            .expect("json fallback on bad magic")
            .library,
        library
    );

    // 2. Oversized LZ4 length prefix (> 64 MiB sanity cap)
    let mut huge_lz4 =
        encode_binary_snapshot(&fallback_snap, SnapshotMode::Lz4).expect("encode lz4");
    let oversized_len = (MAX_UNCOMPRESSED_SNAPSHOT_BYTES as u32) + 4096;
    huge_lz4[BINARY_SNAPSHOT_HEADER_LEN..BINARY_SNAPSHOT_HEADER_LEN + 4]
        .copy_from_slice(&oversized_len.to_le_bytes());
    std::fs::write(&rkyv_path, &huge_lz4).expect("write oversized lz4");
    assert!(peek_snapshot_freshness(&dir, username, raw_loaded.saved_at_unix + 1, 10).is_none());
    assert_eq!(
        load_library_snapshot(&dir, username)
            .expect("json fallback on oversized lz4")
            .library,
        library
    );

    // 3. Corrupt rkyv archive payload (bytecheck rejection)
    let mut corrupt_payload = raw_mode_bytes;
    for byte in &mut corrupt_payload[BINARY_SNAPSHOT_HEADER_LEN..] {
        *byte = 0xAA;
    }
    std::fs::write(&rkyv_path, &corrupt_payload).expect("write corrupt payload");
    assert!(peek_snapshot_freshness(&dir, username, raw_loaded.saved_at_unix + 1, 10).is_none());
    assert_eq!(
        load_library_snapshot(&dir, username)
            .expect("json fallback on corrupt payload")
            .library,
        library
    );

    // 4. Without JSON fallback, corrupt .rkyv returns None; remove_library_snapshot cleans both.
    std::fs::remove_file(&legacy_json_path).expect("remove fallback json");
    assert!(load_library_snapshot(&dir, username).is_none());
    std::fs::write(&legacy_json_path, b"{}").expect("re-seed json");
    remove_library_snapshot(&dir, username);
    assert!(!rkyv_path.exists());
    assert!(!legacy_json_path.exists());

    let _ = std::fs::remove_dir_all(dir);
}

// ============================================================================
// Experiment 3: nucleo-matcher Fuzzy Search Ranking & UI Title Highlighting
// ============================================================================

#[test]
fn exp3_fuzzy_search_ranking_and_ui_title_highlighting() {
    let mut lists = HashMap::new();
    lists.insert(
        LibraryStatus::Watching,
        vec![
            make_item(
                10,
                LibraryStatus::Watching,
                "Frieren: Beyond Journey",
                Some("Sousou no Frieren"),
                &["Adventure", "Drama", "Fantasy"],
                14,
                Some(28),
            ),
            make_item(
                11,
                LibraryStatus::Watching,
                "Dandadan",
                None,
                &["Action", "Comedy", "Sci-Fi"],
                5,
                Some(12),
            ),
        ],
    );
    lists.insert(
        LibraryStatus::Planning,
        vec![make_item(
            12,
            LibraryStatus::Planning,
            "Kino's Travels",
            Some("Beyond Journey"),
            &["Fantasy"],
            0,
            Some(12),
        )],
    );
    let library = LibraryCollection::from_lists(lists);

    // Direct FuzzySearchEngine ranking check for "bynd jrny", "frrn", "sousou".
    let mut engine = FuzzySearchEngine::new();
    let frrn_hits = engine.filter_and_rank(&library, &LibraryStatus::ALL, "frrn");
    assert_eq!(frrn_hits.len(), 1);
    assert_eq!(frrn_hits[0].status, LibraryStatus::Watching);
    assert_eq!(frrn_hits[0].item_idx, 0);
    assert!(frrn_hits[0].title_indices.windows(2).all(|w| w[0] < w[1]));

    let sousou_hits = engine.filter_and_rank(&library, &LibraryStatus::ALL, "sousou");
    assert_eq!(sousou_hits.len(), 1);
    assert_eq!(sousou_hits[0].status, LibraryStatus::Watching);
    assert_eq!(sousou_hits[0].item_idx, 0);
    assert!(sousou_hits[0].title_indices.is_empty());

    let bynd_hits = engine.filter_and_rank(&library, &LibraryStatus::ALL, "bynd jrny");
    assert_eq!(bynd_hits.len(), 2);
    assert_eq!(
        library
            .get_by_loc((bynd_hits[0].status, bynd_hits[0].item_idx))
            .expect("top hit")
            .id,
        media_id(10)
    );

    // End-to-end AppState filtering + ratatui::ui::render highlight verification.
    let mut state = authenticated_state(library);
    state.filter_scope = FilterScope::AllLists;

    for query in ["frrn", "sousou", "bynd jrny"] {
        state.filter_query = query.to_owned();
        state.rebuild_visible_rows();
        assert_eq!(
            state.selected_item().map(|item| item.id),
            Some(media_id(10)),
            "expected Frieren ranked first for query {query:?}"
        );
    }

    // Use "bynd jrny" (2 results across Watching + Planning) at compact 64x28 width so " [Watching]" suffix renders.
    state.filter_query = "bynd jrny".to_owned();
    state.rebuild_visible_rows();
    assert_eq!(state.visible_rows().len(), 2);
    let frieren_indices = state.visible_title_highlights[0].clone();
    assert!(!frieren_indices.is_empty());

    let mut terminal = Terminal::new(TestBackend::new(69, 28)).expect("test terminal");

    // 1. Selected & focused row 0: matched indices use UNDERLINED; unmatched chars & " [Watching]" do not.
    state.focus = FocusPane::Table;
    state.table_selected = 0;
    terminal
        .draw(|frame| anits::ui::render(frame, &mut state))
        .expect("render selected highlighted row");
    let buf_selected = terminal.backend().buffer();
    let full_text = "Frieren: Beyond Journey [Watching]";
    let (sel_x, sel_y) = find_text_origin(buf_selected, full_text);

    let title_len = "Frieren: Beyond Journey".chars().count();
    for char_idx in 0..title_len {
        let is_matched = frieren_indices.contains(&(char_idx as u32));
        let cell = &buf_selected[(sel_x + char_idx as u16, sel_y)];
        assert_eq!(
            cell.modifier.contains(Modifier::UNDERLINED),
            is_matched,
            "selected char {char_idx} underline mismatch for {:?}",
            cell.symbol()
        );
    }
    for suffix_offset in title_len..full_text.chars().count() {
        let cell = &buf_selected[(sel_x + suffix_offset as u16, sel_y)];
        assert!(
            !cell.modifier.contains(Modifier::UNDERLINED),
            "status suffix at offset {suffix_offset} must not be underlined"
        );
    }

    // 2. Unselected row 0 (select row 1): matched indices use palette.accent + BOLD; " [Watching]" does not.
    state.table_selected = 1;
    terminal
        .draw(|frame| anits::ui::render(frame, &mut state))
        .expect("render unselected highlighted row");
    let buf_unselected = terminal.backend().buffer();
    let (unsel_x, unsel_y) = find_text_origin(buf_unselected, full_text);

    for char_idx in 0..title_len {
        let is_matched = frieren_indices.contains(&(char_idx as u32));
        let cell = &buf_unselected[(unsel_x + char_idx as u16, unsel_y)];
        if is_matched {
            assert_eq!(cell.fg, state.palette.accent);
            assert!(cell.modifier.contains(Modifier::BOLD));
        } else {
            assert_ne!(cell.fg, state.palette.accent);
        }
    }
    for suffix_offset in title_len..full_text.chars().count() {
        let cell = &buf_unselected[(unsel_x + suffix_offset as u16, unsel_y)];
        assert_ne!(
            cell.fg, state.palette.accent,
            "status suffix at offset {suffix_offset} must not inherit highlight accent"
        );
        assert!(
            !cell.modifier.contains(Modifier::BOLD),
            "status suffix at offset {suffix_offset} must not inherit highlight BOLD"
        );
    }
}

// ============================================================================
// Experiment 4: OKLCH Adaptive Cover Accent & Zero-Alloc Overview Invalidation
// ============================================================================

#[test]
fn exp4_oklch_adaptive_cover_accent_and_overview_invalidation() {
    let palette = ThemePalette::from_name("anilist");
    let cover_img =
        DynamicImage::ImageRgba8(ImageBuffer::from_pixel(48, 72, Rgba([225, 45, 70, 255])));
    let extracted_rgb = extract_cover_accent(&cover_img).expect("vivid crimson cover accent");
    let expected_accent = adaptive_accent_with_options(extracted_rgb, palette, true, false);
    assert_ne!(expected_accent, palette.accent);

    // Contrast invariants on adaptive accent.
    assert!(
        contrast_ratio_rgb(expected_accent, palette.background).expect("rgb bg contrast") >= 4.5
    );
    assert!(
        contrast_ratio_rgb(expected_accent, palette.surface).expect("rgb surface contrast") >= 3.0
    );
    assert_eq!(
        adaptive_accent_with_options(extracted_rgb, palette, false, false),
        palette.accent
    );
    assert_eq!(
        adaptive_accent_with_options(extracted_rgb, palette, true, true),
        palette.accent
    );
    let _ = adaptive_accent(extracted_rgb, palette);

    // Build AppState with cached cover + accent and render Spotlight.
    let base_now = 1_700_000_040u64;
    let mut airing = make_item(
        42,
        LibraryStatus::Watching,
        "Crimson Cover Show",
        None,
        &["Action"],
        4,
        Some(12),
    )
    .with_next_airing(NextAiringEpisode::new(6, base_now + 10));
    airing.release_status = "RELEASING".to_owned();

    let mut lists = HashMap::new();
    lists.insert(LibraryStatus::Watching, vec![airing]);
    let mut state = authenticated_state(LibraryCollection::from_lists(lists));
    state.focus = FocusPane::Details;

    let proto = Picker::halfblocks().new_resize_protocol(cover_img);
    state
        .cover_cache
        .insert_with_accent(media_id(42), proto, Some(extracted_rgb));

    let mut terminal = Terminal::new(TestBackend::new(120, 36)).expect("test terminal");
    terminal
        .draw(|frame| anits::ui::render(frame, &mut state))
        .expect("render with adaptive cover accent on");

    let details = state.layout.details_pane;
    let buf_on = terminal.backend().buffer();
    assert_eq!(buf_on[(details.x, details.y)].fg, expected_accent);
    let (title_x, title_y) = find_text_origin(buf_on, "Crimson Cover Show");
    assert_eq!(buf_on[(title_x, title_y)].fg, expected_accent);
    assert_eq!(
        buf_on[(state.layout.sidebar_lists.x, state.layout.sidebar_lists.y)].fg,
        palette.accent
    );

    // Toggle adaptive cover accent off via `?` -> `c` and verify Spotlight reverts to palette.accent.
    let _ = state.handle_key(key(KeyCode::Char('?')));
    assert_eq!(state.modal, ActiveModal::Help);
    let toggle_cmds = state.handle_key(key(KeyCode::Char('c')));
    assert!(!state.config().adaptive_cover_accent);
    assert!(matches!(
        toggle_cmds.as_slice(),
        [AppCommand::SaveAppConfig(cfg)] if !cfg.adaptive_cover_accent
    ));
    let _ = state.handle_key(key(KeyCode::Esc));
    assert_eq!(state.modal, ActiveModal::None);

    terminal
        .draw(|frame| anits::ui::render(frame, &mut state))
        .expect("render with adaptive cover accent off");
    let buf_off = terminal.backend().buffer();
    assert_eq!(buf_off[(details.x, details.y)].fg, palette.accent);
    let (title_x_off, title_y_off) = find_text_origin(buf_off, "Crimson Cover Show");
    assert_eq!(buf_off[(title_x_off, title_y_off)].fg, palette.accent);

    // Verify AppState::overview invalidation across mutations & rebuild_visible_rows.
    let (counts0, ov0) = state.overview(base_now);
    assert_eq!(counts0[LibraryStatus::Watching.index()], 1);
    assert_eq!(ov0.episodes_watched, 4);
    assert_eq!(ov0.rated_count, 0);
    assert_eq!(ov0.unwatched_episodes, 1);

    // Progress mutation (`+`) invalidates overview immediately.
    let _ = state.handle_key(key(KeyCode::Char('+')));
    let (_, ov_prog) = state.overview(base_now);
    assert_eq!(ov_prog.episodes_watched, 5);
    assert_eq!(ov_prog.unwatched_episodes, 0);

    // Rating update (`r` -> `9.0` -> Enter) invalidates overview.
    let _ = state.handle_key(key(KeyCode::Char('r')));
    for ch in ['9', '.', '0'] {
        let _ = state.handle_key(key(KeyCode::Char(ch)));
    }
    let _ = state.handle_key(key(KeyCode::Enter));
    let (_, ov_rated) = state.overview(base_now);
    assert_eq!(ov_rated.rated_count, 1);

    // Delete via status picker + rollback via MutationFailed invalidates overview.
    let _ = state.handle_key(key(KeyCode::Char('a')));
    for _ in 0..6 {
        let _ = state.handle_key(key(KeyCode::Down));
    }
    let del_cmds = state.handle_key(key(KeyCode::Enter));
    let (_, ov_del) = state.overview(base_now);
    assert_eq!(ov_del.total_titles, 0);

    let rollback = match del_cmds.first() {
        Some(AppCommand::DeleteEntry { rollback, .. }) => rollback.clone(),
        other => panic!("expected DeleteEntry command, got {other:?}"),
    };
    let _ = state.apply_event(AppEvent::MutationFailed {
        epoch: 0,
        media_id: media_id(42),
        rollback,
        error: "network error".to_owned(),
        is_auth_error: false,
        retry_after_secs: None,
        rate_limit: Default::default(),
    });
    let (_, ov_restored) = state.overview(base_now);
    assert_eq!(ov_restored.total_titles, 1);

    // Direct library mutation + rebuild_visible_rows() invalidates cached overview.
    state
        .library
        .items_for_mut(LibraryStatus::Watching)
        .push(make_item(
            43,
            LibraryStatus::Watching,
            "Second Show",
            None,
            &["Drama"],
            3,
            Some(12),
        ));
    state.rebuild_visible_rows();
    let (_, ov_rebuilt) = state.overview(base_now);
    assert_eq!(ov_rebuilt.total_titles, 2);
    assert_eq!(ov_rebuilt.episodes_watched, 8);
}

// ============================================================================
// Help Modal Adaptive Accent Toggle
// ============================================================================

#[test]
fn help_modal_adaptive_accent_toggle_persists_config() {
    let mut cfg = AppConfig {
        adaptive_cover_accent: true,
        ..AppConfig::default()
    };
    let mut help_state = AppState::from_config(
        cfg.clone(),
        AuthSession {
            access_token: Some("tok".to_owned()),
            client_id: Some("cid".to_owned()),
            username: Some("nkaet".to_owned()),
        },
    );
    help_state.library = sample_library();
    help_state.rebuild_visible_rows();

    let _ = help_state.handle_key(key(KeyCode::Char('?')));
    assert_eq!(help_state.modal, ActiveModal::Help);

    let c_off = help_state.handle_key(key(KeyCode::Char('c')));
    assert!(!help_state.config().adaptive_cover_accent);
    assert!(matches!(
        c_off.as_slice(),
        [AppCommand::SaveAppConfig(saved)] if !saved.adaptive_cover_accent
    ));

    let mut term_a = Terminal::new(TestBackend::new(100, 32)).expect("term A");
    term_a
        .draw(|f| anits::ui::render(f, &mut help_state))
        .expect("render help modal with accent toggle off");
    let help_text = buffer_to_string(term_a.backend().buffer());
    assert!(help_text.contains("Adaptive Cover Accent: Off"));

    let c_on = help_state.handle_key(key(KeyCode::Char('c')));
    assert!(help_state.config().adaptive_cover_accent);
    assert!(matches!(
        c_on.as_slice(),
        [AppCommand::SaveAppConfig(saved)] if saved.adaptive_cover_accent
    ));
    cfg.adaptive_cover_accent = true;
    assert_eq!(
        help_state.config().adaptive_cover_accent,
        cfg.adaptive_cover_accent
    );
}
