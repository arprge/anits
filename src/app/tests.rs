use std::collections::{HashMap, VecDeque};

use crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Terminal;
use ratatui::backend::Backend;
use ratatui::buffer::Cell;

use super::handlers::{extract_access_token, submit_auth_form};
use super::runtime::{
    PersistOp, encode_base64, is_snapshot_fresh, osc52_sequence, pop_next_persist_op,
};
use super::*;

use crate::test_support::{
    authenticated_state, ctrl, entry_id, key, media_id, sample_anime_item as sample_item,
    sample_catalog_media,
};

fn sample_library() -> LibraryCollection {
    let mut lists = HashMap::new();
    lists.insert(
        LibraryStatus::Watching,
        vec![
            sample_item(
                1,
                "Frieren: Beyond Journey's End",
                Some("Sousou no Frieren"),
                LibraryStatus::Watching,
                10,
                Some(28),
                ScoreRaw::new(98),
            ),
            sample_item(
                2,
                "Dandadan",
                None,
                LibraryStatus::Watching,
                4,
                Some(12),
                None,
            ),
        ],
    );
    lists.insert(
        LibraryStatus::Planning,
        vec![sample_item(
            3,
            "Delicious in Dungeon",
            Some("Dungeon Meshi"),
            LibraryStatus::Planning,
            0,
            Some(24),
            None,
        )],
    );
    lists.insert(
        LibraryStatus::Completed,
        vec![sample_item(
            4,
            "Steins;Gate",
            None,
            LibraryStatus::Completed,
            24,
            Some(24),
            Some(Point3Score::Happy.as_score_raw()),
        )],
    );
    LibraryCollection::from_lists(lists)
}

#[test]
fn list_switching_keys_1_to_6_and_sidebar_logout() {
    let mut state = authenticated_state(sample_library());
    assert_eq!(state.active_status, LibraryStatus::Watching);
    assert_eq!(state.visible_len(), 2);

    let cmds = state.handle_key(key(KeyCode::Char('2')));
    assert_eq!(state.active_status, LibraryStatus::Planning);
    assert_eq!(state.sidebar_index, 1);
    assert_eq!(state.visible_len(), 1);
    assert_eq!(state.selected_item().unwrap().title, "Delicious in Dungeon");
    assert!(matches!(cmds.as_slice(), [AppCommand::EnsureCovers(_)]));

    let _ = state.handle_key(key(KeyCode::Char('3')));
    assert_eq!(state.active_status, LibraryStatus::Completed);
    assert_eq!(state.sidebar_index, 2);
    assert_eq!(state.selected_item().unwrap().title, "Steins;Gate");

    // Rotate focus counterclockwise (l) through Sidebar -> Details -> Table and clockwise (h) back to Sidebar.
    state.handle_key(key(KeyCode::Char('l')));
    assert_eq!(state.focus, FocusPane::Sidebar);
    state.handle_key(key(KeyCode::Char('l')));
    assert_eq!(state.focus, FocusPane::Details);
    state.handle_key(key(KeyCode::Char('l')));
    assert_eq!(state.focus, FocusPane::Table);
    state.handle_key(key(KeyCode::Char('h')));
    assert_eq!(state.focus, FocusPane::Details);
    state.handle_key(key(KeyCode::Char('h')));
    assert_eq!(state.focus, FocusPane::Sidebar);
    for _ in 0..4 {
        state.handle_key(key(KeyCode::Char('j')));
    }
    assert_eq!(state.sidebar_index, 6);
    assert!(matches!(state.screen, Screen::Library));

    let cmds = state.handle_key(key(KeyCode::Enter));
    assert!(matches!(state.screen, Screen::Auth(_)));
    assert!(state.username.is_none());
    assert_eq!(state.library.total_count(), 0);
    assert_eq!(state.visible_len(), 0);
    if let Screen::Auth(auth) = &state.screen {
        assert_eq!(auth.client_id, "cid-999");
        assert_eq!(auth.token, "");
    } else {
        panic!("expected Auth screen after logout");
    }
    assert!(cmds.iter().any(|c| matches!(
        c,
        AppCommand::SaveAuthSession(s) if s.access_token.is_none() && s.client_id.as_deref() == Some("cid-999")
    )));
    assert!(
        cmds.iter()
            .any(|c| matches!(c, AppCommand::RemoveSnapshot(u) if u == "nkaet"))
    );
}

#[test]
fn local_filter_searches_current_and_all_lists_including_alt_title() {
    let mut state = authenticated_state(sample_library());

    state.handle_key(key(KeyCode::Char('/')));
    assert!(state.filter_active);

    // Search "sousou" (alt_title of Frieren in Watching).
    for ch in "sousou".chars() {
        let cmds = state.handle_key(key(KeyCode::Char(ch)));
        assert!(
            cmds.iter()
                .all(|c| !matches!(c, AppCommand::FetchLibrary(_)))
        );
    }
    assert_eq!(state.visible_len(), 1);
    assert_eq!(
        state.selected_item().unwrap().title,
        "Frieren: Beyond Journey's End"
    );

    // Clear and search "meshi" (Planning alt_title) in CurrentList -> 0 hits, then Ctrl+A -> 1 hit.
    state.handle_key(key(KeyCode::Esc));
    assert!(!state.filter_active);
    assert_eq!(state.filter_query, "");
    assert_eq!(state.visible_len(), 2);

    state.handle_key(key(KeyCode::Char('/')));
    for ch in "meshi".chars() {
        state.handle_key(key(KeyCode::Char(ch)));
    }
    assert_eq!(state.visible_len(), 0);

    state.handle_key(ctrl('a'));
    assert_eq!(state.filter_scope, FilterScope::AllLists);
    assert_eq!(state.visible_len(), 1);
    assert_eq!(state.selected_item().unwrap().title, "Delicious in Dungeon");

    state.handle_key(key(KeyCode::Enter));
    assert!(!state.filter_active);
    assert_eq!(state.focus, FocusPane::Table);

    // Esc outside typing clears non-empty filter.
    state.handle_key(key(KeyCode::Esc));
    assert_eq!(state.filter_query, "");
    assert_eq!(state.visible_len(), 4);
}

#[test]
fn optimistic_progress_clamps_preserves_rollback_and_recovers_on_failure() {
    let mut state = authenticated_state(sample_library());
    // Select Dandadan (progress 4, episodes 12).
    state.handle_key(key(KeyCode::Char('j')));
    assert_eq!(state.selected_item().unwrap().id, media_id(2));

    let cmds1 = state.handle_key(key(KeyCode::Char('+')));
    assert_eq!(state.selected_item().unwrap().entry.progress, 5);
    let cmds2 = state.handle_key(key(KeyCode::Char('i')));
    assert_eq!(state.selected_item().unwrap().entry.progress, 6);

    let rollback2 = match cmds2.as_slice() {
        [
            AppCommand::ScheduleProgress {
                media_id: id,
                progress: 6,
                rollback,
            },
        ] => {
            assert_eq!(*id, media_id(2));
            rollback.clone()
        },
        other => panic!("unexpected commands: {other:?}"),
    };
    // Rapid burst preserves original pre-burst progress (4) for rollback.
    assert!(matches!(
        rollback2,
        PendingRollback::Progress {
            previous_progress: 4,
            ..
        }
    ));
    assert_ne!(
        match &cmds1[0] {
            AppCommand::ScheduleProgress { rollback, .. } => rollback.seq(),
            _ => 0,
        },
        rollback2.seq()
    );

    // Simulate background LibraryLoaded arriving while optimistic edit is in-flight: must not clobber 6!
    let stale_sync = sample_library();
    let epoch = state.session_epoch();
    state.apply_event(AppEvent::LibraryLoaded {
        epoch,
        media_type: MediaType::Anime,
        library: stale_sync,
        rate_limit: RateLimitInfo::default(),
    });
    assert_eq!(state.library.get(media_id(2)).unwrap().entry.progress, 6);

    // Simulate rate-limit failure -> rolls back to 4 and shows warning toast.
    state.apply_event(AppEvent::MutationFailed {
        epoch,
        media_id: media_id(2),
        rollback: rollback2,
        error: "rate limited".to_owned(),
        is_auth_error: false,
        retry_after_secs: Some(42),
        rate_limit: RateLimitInfo {
            limit: Some(30),
            remaining: Some(0),
            reset_at_unix: Some(1_700_000_042),
        },
    });
    assert_eq!(state.library.get(media_id(2)).unwrap().entry.progress, 4);
    let toast = state.active_toast().unwrap();
    assert_eq!(toast.level, ToastLevel::Warning);
    assert!(toast.message.contains("42s"));

    // Clamp upper bound on Steins;Gate (24 / 24) and lower bound at 0 on Planning (0 / 24).
    state.handle_key(key(KeyCode::Char('3')));
    assert_eq!(state.handle_key(key(KeyCode::Char('+'))), []);
    assert_eq!(state.selected_item().unwrap().entry.progress, 24);

    state.handle_key(key(KeyCode::Char('2')));
    assert_eq!(state.handle_key(key(KeyCode::Char('-'))), []);
    assert_eq!(state.selected_item().unwrap().entry.progress, 0);
}

#[test]
fn status_picker_and_server_auto_status_reconciliation() {
    let mut state = authenticated_state(sample_library());
    // Select Dandadan (Watching, index 1).
    state.handle_key(key(KeyCode::Char('j')));
    assert_eq!(state.selected_item().unwrap().id, media_id(2));

    // Open StatusPicker -> preselected at Watching (0).
    state.handle_key(key(KeyCode::Char('a')));
    assert_eq!(state.modal, ActiveModal::StatusPicker { selected: 0 });
    assert_eq!(state.active_modal_options_count(), 7);

    // Move down twice to Completed (2) and confirm.
    state.handle_key(key(KeyCode::Char('j')));
    state.handle_key(key(KeyCode::Char('j')));
    let cmds = state.handle_key(key(KeyCode::Enter));
    assert_eq!(state.modal, ActiveModal::None);
    assert_eq!(
        state.library.get(media_id(2)).unwrap().entry.status,
        LibraryStatus::Completed
    );
    assert_eq!(state.library.count_for(LibraryStatus::Watching), 1);

    // Now test server auto-status reconciliation on EntrySaved (e.g. Planning -> Watching).
    state.handle_key(key(KeyCode::Char('2')));
    assert_eq!(state.selected_item().unwrap().id, media_id(3));
    let prog_cmds = state.handle_key(key(KeyCode::Char('+')));
    let rollback = match prog_cmds.as_slice() {
        [AppCommand::ScheduleProgress { rollback, .. }] => rollback.clone(),
        other => panic!("expected ScheduleProgress, got {other:?}"),
    };

    let epoch = state.session_epoch();
    let follow_up = state.apply_event(AppEvent::EntrySaved {
        epoch,
        media_id: media_id(3),
        entry: LibraryEntry {
            id: Some(entry_id(1003)),
            status: LibraryStatus::Watching,
            progress: 1,
            score: None,
        },
        rollback,
        rate_limit: RateLimitInfo::default(),
    });
    assert_eq!(state.library.count_for(LibraryStatus::Planning), 0);
    assert_eq!(
        state.library.get(media_id(3)).unwrap().entry.status,
        LibraryStatus::Watching
    );
    assert!(follow_up.iter().any(|c| matches!(
        c,
        AppCommand::SaveSnapshot {
            media_type: MediaType::Anime,
            prune_covers: false
        }
    )));
    assert!(cmds.iter().any(|c| matches!(
        c,
        AppCommand::SaveStatus {
            status: LibraryStatus::Completed,
            ..
        }
    )));
}

#[test]
fn remove_from_library_optimistic_delete_and_rollback_restoration() {
    let mut state = authenticated_state(sample_library());
    // Select Dandadan at Watching index 1.
    state.handle_key(key(KeyCode::Char('j')));
    assert_eq!(state.selected_item().unwrap().id, media_id(2));

    state.handle_key(key(KeyCode::Char('a')));
    for _ in 0..6 {
        state.handle_key(key(KeyCode::Down));
    }
    assert_eq!(state.modal, ActiveModal::StatusPicker { selected: 6 });

    let cmds = state.handle_key(key(KeyCode::Enter));
    assert!(state.library.get(media_id(2)).is_none());
    assert_eq!(state.library.count_for(LibraryStatus::Watching), 1);

    let rollback = match cmds.first() {
        Some(AppCommand::DeleteEntry {
            media_id: id,
            entry_id: eid,
            rollback,
        }) => {
            assert_eq!(*id, media_id(2));
            assert_eq!(*eid, entry_id(1002));
            rollback.clone()
        },
        other => panic!("expected DeleteEntry, got {other:?}"),
    };

    // Rollback restores Dandadan at Watching index 1.
    let epoch = state.session_epoch();
    state.apply_event(AppEvent::MutationFailed {
        epoch,
        media_id: media_id(2),
        rollback,
        error: "network error".to_owned(),
        is_auth_error: false,
        retry_after_secs: None,
        rate_limit: RateLimitInfo::default(),
    });
    assert_eq!(state.library.count_for(LibraryStatus::Watching), 2);
    assert_eq!(
        state.library.items_for(LibraryStatus::Watching)[1].id,
        media_id(2)
    );
    assert_eq!(state.active_toast().unwrap().level, ToastLevel::Error);
}

#[test]
fn rating_picker_sets_and_clears_decimal_point3_and_point5_with_rollback() {
    // Default fallback without API scoreFormat is 9.8/10 decimal input.
    let mut state = authenticated_state(sample_library());
    assert_eq!(state.effective_score_format(), ScoreFormat::Point10Decimal);

    state.handle_key(key(KeyCode::Char('r')));
    assert_eq!(state.rating_input, "9.8");
    state.handle_key(key(KeyCode::Backspace));
    assert_eq!(state.rating_input, "9.");
    state.handle_key(key(KeyCode::Esc));

    state.handle_key(key(KeyCode::Char('r')));
    assert_eq!(state.rating_input, "9.8");

    // Typing replaces prefilled pristine text cleanly, and invalid input keeps modal open.
    state.handle_key(key(KeyCode::Char('1')));
    state.handle_key(key(KeyCode::Char('2')));
    state.handle_key(key(KeyCode::Enter));
    assert!(matches!(state.modal, ActiveModal::RatingPicker { .. }));
    assert!(state.rating_input_error.is_some());

    // Enter valid 8.7 decimal score.
    state.handle_key(key(KeyCode::Backspace));
    state.handle_key(key(KeyCode::Backspace));
    for ch in ['8', '.', '7'] {
        state.handle_key(key(KeyCode::Char(ch)));
    }
    let cmds = state.handle_key(key(KeyCode::Enter));
    assert_eq!(state.modal, ActiveModal::None);
    assert_eq!(
        state.selected_item().unwrap().entry.score,
        ScoreRaw::new(87)
    );
    let rollback = match cmds.as_slice() {
        [
            AppCommand::SaveScore {
                media_id: id,
                score: ScoreUpdate::Set(raw),
                rollback,
            },
        ] => {
            assert_eq!(*id, media_id(1));
            assert_eq!(raw.get(), 87);
            rollback.clone()
        },
        other => panic!("expected SaveScore(87), got {other:?}"),
    };

    let epoch = state.session_epoch();
    state.apply_event(AppEvent::EntrySaved {
        epoch,
        media_id: media_id(1),
        entry: LibraryEntry {
            id: Some(entry_id(1001)),
            status: LibraryStatus::Watching,
            progress: 10,
            score: ScoreRaw::new(87),
        },
        rollback,
        rate_limit: RateLimitInfo::default(),
    });

    // Clear with 'c', then simulate failure rolling back to 87.
    state.handle_key(key(KeyCode::Char('r')));
    let clear_cmds = state.handle_key(key(KeyCode::Char('c')));
    assert_eq!(state.selected_item().unwrap().entry.score, None);
    let clear_rb = match clear_cmds.as_slice() {
        [
            AppCommand::SaveScore {
                score: ScoreUpdate::Clear,
                rollback,
                ..
            },
        ] => rollback.clone(),
        other => panic!("expected SaveScore(Clear), got {other:?}"),
    };

    state.apply_event(AppEvent::MutationFailed {
        epoch,
        media_id: media_id(1),
        rollback: clear_rb,
        error: "500".to_owned(),
        is_auth_error: false,
        retry_after_secs: None,
        rate_limit: RateLimitInfo::default(),
    });
    assert_eq!(
        state.selected_item().unwrap().entry.score,
        ScoreRaw::new(87)
    );

    // API-provided Point3 switches rating modal to the 4-option smiley picker.
    let mut api_lib = sample_library();
    api_lib.score_format = Some(ScoreFormat::Point3);
    state.apply_event(AppEvent::LibraryLoaded {
        epoch,
        media_type: MediaType::Anime,
        library: api_lib,
        rate_limit: RateLimitInfo::default(),
    });
    assert_eq!(state.effective_score_format(), ScoreFormat::Point3);
    state.handle_key(key(KeyCode::Char('r')));
    assert_eq!(state.modal, ActiveModal::RatingPicker { selected: 0 });
    assert_eq!(state.active_modal_options_count(), 4);
    state.handle_key(key(KeyCode::Char('j')));
    state.handle_key(key(KeyCode::Char('j')));
    let sad_cmds = state.handle_key(key(KeyCode::Enter));
    assert!(matches!(
        sad_cmds.as_slice(),
        [AppCommand::SaveScore {
            score: ScoreUpdate::Set(raw),
            ..
        }] if *raw == Point3Score::Sad.as_score_raw()
    ));

    // Help & Settings (?) cycles rating system (s) to Point5 (5★) and theme (t) to Terminal.
    state.handle_key(key(KeyCode::Char('?')));
    assert_eq!(state.modal, ActiveModal::Help);

    // Cycle theme: anilist -> terminal (transparent).
    assert_eq!(state.theme_name(), "anilist");
    let theme_cmds = state.handle_key(key(KeyCode::Char('t')));
    assert_eq!(state.theme_name(), "terminal");
    assert!(matches!(
        theme_cmds.as_slice(),
        [AppCommand::SaveAppConfig(cfg)] if cfg.theme == "terminal"
    ));

    // Cycle rating system: Auto -> Point10Decimal -> Point100 -> Point10 -> Point5.
    let mut cfg_cmds = Vec::new();
    for _ in 0..4 {
        cfg_cmds = state.handle_key(key(KeyCode::Char('s')));
    }
    state.handle_key(key(KeyCode::Esc));
    assert_eq!(state.modal, ActiveModal::None);
    assert_eq!(
        state.score_format_pref,
        ScoreFormatPreference::Override(ScoreFormat::Point5)
    );
    assert_eq!(state.effective_score_format(), ScoreFormat::Point5);
    assert!(matches!(
        cfg_cmds.as_slice(),
        [AppCommand::SaveAppConfig(cfg)]
            if cfg.score_format == ScoreFormatPreference::Override(ScoreFormat::Point5)
    ));

    state.handle_key(key(KeyCode::Char('r')));
    assert_eq!(state.active_modal_options_count(), 6);
    let star_cmds = state.handle_key(key(KeyCode::Char('4')));
    assert!(matches!(
        star_cmds.as_slice(),
        [AppCommand::SaveScore {
            score: ScoreUpdate::Set(raw),
            ..
        }] if raw.get() == 70
    ));
}

#[test]
fn auth_screen_validation_field_cycling_and_submission() {
    let mut state = AppState::new(ThemePalette::from_name("nord"), AuthSession::default());
    let Screen::Auth(auth) = &state.screen else {
        panic!("expected Auth screen");
    };
    assert_eq!(auth.focused, AuthField::OpenUrl);
    assert!(!auth.show_custom_client_id);
    assert!(auth.oauth_url_preview().is_some());

    // Default 3-field cycling: OpenUrl -> Token -> Submit -> OpenUrl.
    state.handle_key(key(KeyCode::Tab));
    assert!(matches!(
        state.screen,
        Screen::Auth(AuthScreenState {
            focused: AuthField::Token,
            ..
        })
    ));
    state.handle_key(key(KeyCode::Tab));
    assert!(matches!(
        state.screen,
        Screen::Auth(AuthScreenState {
            focused: AuthField::Submit,
            ..
        })
    ));
    state.handle_key(key(KeyCode::Tab));
    assert!(matches!(
        state.screen,
        Screen::Auth(AuthScreenState {
            focused: AuthField::OpenUrl,
            ..
        })
    ));
    state.handle_key(key(KeyCode::BackTab));
    assert!(matches!(
        state.screen,
        Screen::Auth(AuthScreenState {
            focused: AuthField::Submit,
            ..
        })
    ));

    // Ctrl+E reveals optional Client ID field and focuses it.
    state.handle_key(ctrl('e'));
    assert!(matches!(
        state.screen,
        Screen::Auth(AuthScreenState {
            show_custom_client_id: true,
            focused: AuthField::ClientId,
            ..
        })
    ));

    // Ctrl+U clears Client ID; Ctrl+O with empty Client ID shows inline error.
    state.handle_key(ctrl('u'));
    let cmds = state.handle_key(ctrl('o'));
    assert_eq!(cmds, []);
    if let Screen::Auth(auth) = &state.screen {
        assert_eq!(auth.client_id, "");
        assert!(auth.error.is_some());
    }

    // Closing Ctrl+E with empty Client ID restores DEFAULT_CLIENT_ID and focuses OpenUrl.
    state.handle_key(ctrl('e'));
    if let Screen::Auth(auth) = &state.screen {
        assert!(!auth.show_custom_client_id);
        assert_eq!(auth.focused, AuthField::OpenUrl);
        assert_eq!(auth.client_id, crate::config::DEFAULT_CLIENT_ID);
    }

    // Re-open Ctrl+E, clear and type custom Client ID (including 'q' which must not quit).
    state.handle_key(ctrl('e'));
    state.handle_key(ctrl('u'));
    for ch in "123q".chars() {
        let cmds = state.handle_key(key(KeyCode::Char(ch)));
        assert_eq!(cmds, []);
    }
    state.handle_key(key(KeyCode::Backspace));
    if let Screen::Auth(auth) = &state.screen {
        assert_eq!(auth.client_id, "123");
        assert_eq!(
            auth.oauth_url_preview().as_deref(),
            Some("https://anilist.co/api/v2/oauth/authorize?client_id=123&response_type=token")
        );
    }

    // Open URL via Ctrl+O emits OpenUrl and auto-focuses Token.
    let open_cmds = state.handle_key(ctrl('o'));
    assert!(matches!(
        open_cmds.as_slice(),
        [AppCommand::OpenUrl(url)] if url.contains("client_id=123")
    ));
    assert!(matches!(
        state.screen,
        Screen::Auth(AuthScreenState {
            focused: AuthField::Token,
            ..
        })
    ));

    // Browser-open Notice on Auth screen surfaces in auth.error.
    state.apply_event(AppEvent::Notice {
        message: "Could not open browser".to_owned(),
        level: ToastLevel::Warning,
    });
    if let Screen::Auth(auth) = &state.screen {
        assert_eq!(auth.error.as_deref(), Some("Could not open browser"));
    }

    // Try Submit with blank token -> error.
    state.handle_key(key(KeyCode::Enter)); // Submit (token blank)
    let bad_submit = state.handle_key(key(KeyCode::Enter));
    assert_eq!(bad_submit, []);
    if let Screen::Auth(auth) = &state.screen {
        assert!(!auth.submitting);
        assert!(auth.error.is_some());
    }

    // Move back to Token, enter token, submit via Enter.
    state.handle_key(key(KeyCode::BackTab));
    for ch in "secret-tok".chars() {
        state.handle_key(key(KeyCode::Char(ch)));
    }
    let submit_cmds = state.handle_key(key(KeyCode::Enter));
    assert!(matches!(
        submit_cmds.as_slice(),
        [AppCommand::Authenticate { client_id, token }]
            if client_id == "123" && token == "secret-tok"
    ));
    if let Screen::Auth(auth) = &state.screen {
        assert!(auth.submitting);
        assert!(auth.error.is_none());
    }

    // AuthFailed clears submitting, focuses Token, and records error.
    state.apply_event(AppEvent::AuthFailed {
        error: "HTTP 401".to_owned(),
        rate_limit: RateLimitInfo::default(),
    });
    if let Screen::Auth(auth) = &state.screen {
        assert!(!auth.submitting);
        assert_eq!(auth.focused, AuthField::Token);
        assert_eq!(auth.error.as_deref(), Some("HTTP 401"));
    }

    // AuthSucceeded transitions to Library screen.
    let ok_cmds = state.apply_event(AppEvent::AuthSucceeded {
        client_id: "123".to_owned(),
        token: "secret-tok".to_owned(),
        username: "nkaet".to_owned(),
        rate_limit: RateLimitInfo::default(),
    });
    assert_eq!(state.screen, Screen::Library);
    assert_eq!(state.username.as_deref(), Some("nkaet"));
    assert!(state.syncing);
    assert!(
        ok_cmds
            .iter()
            .any(|c| matches!(c, AppCommand::SaveAuthSession(_)))
    );
    assert!(
        ok_cmds
            .iter()
            .any(|c| matches!(c, AppCommand::FetchLibrary(MediaType::Anime)))
    );
}

#[test]
fn access_token_input_accepts_raw_headers_and_callback_urls() {
    assert_eq!(
        extract_access_token("  eyJ.a.b  ").as_deref(),
        Some("eyJ.a.b")
    );
    assert_eq!(
        extract_access_token("eyJ.\na.b\r\n").as_deref(),
        Some("eyJ.a.b")
    );
    assert_eq!(
        extract_access_token("\"eyJ.a.b\"").as_deref(),
        Some("eyJ.a.b")
    );
    assert_eq!(
        extract_access_token("Bearer eyJ.a.b").as_deref(),
        Some("eyJ.a.b")
    );
    assert_eq!(
        extract_access_token("bearer eyJ.a.b").as_deref(),
        Some("eyJ.a.b")
    );
    assert_eq!(
        extract_access_token(
            "https://anilist.co/api/v2/oauth/pin#access_token=eyJ.a.b&token_type=Bearer"
        )
        .as_deref(),
        Some("eyJ.a.b")
    );
    assert_eq!(
        extract_access_token("https://example.com/callback?access_token=eyJ.a.b").as_deref(),
        Some("eyJ.a.b")
    );
    assert_eq!(extract_access_token("   "), None);
    assert_eq!(
        extract_access_token("https://anilist.co/api/v2/oauth/pin"),
        None
    );
    assert_eq!(
        extract_access_token("https://anilist.co/api/v2/oauth/pin#error=unsupported_grant_type"),
        None
    );
}

#[test]
fn auth_submit_extracts_token_from_callback_url_and_explains_grant_errors() {
    let mut auth = AuthScreenState {
        client_id: "123".to_owned(),
        show_custom_client_id: false,
        token: "https://anilist.co/api/v2/oauth/pin#access_token=secret-tok".to_owned(),
        focused: AuthField::Token,
        submitting: false,
        error: None,
    };

    let cmds = submit_auth_form(&mut auth);
    assert!(matches!(
        cmds.as_slice(),
        [AppCommand::Authenticate { client_id, token }]
            if client_id == "123" && token == "secret-tok"
    ));

    auth.submitting = false;
    auth.token = "https://anilist.co/api/v2/oauth/pin".to_owned();
    let cmds = submit_auth_form(&mut auth);
    assert_eq!(cmds, []);
    assert!(
        auth.error
            .as_deref()
            .is_some_and(|error| error.contains("no access_token"))
    );

    auth.submitting = false;
    auth.token = "https://anilist.co/api/v2/oauth/pin#error=unsupported_grant_type".to_owned();
    let cmds = submit_auth_form(&mut auth);
    assert_eq!(cmds, []);
    assert!(!auth.submitting);
    assert!(
        auth.error
            .as_deref()
            .is_some_and(|error| error.contains("Redirect URL"))
    );
}

#[test]
fn focus_cycling_help_modal_description_scroll_refresh_and_view_url() {
    let mut lib = sample_library();
    if let Some(item) = lib.get_mut(media_id(2)) {
        item.site_url = None;
    }
    let mut state = authenticated_state(lib);

    assert_eq!(state.focus, FocusPane::Table);
    state.handle_key(key(KeyCode::Tab));
    assert_eq!(state.focus, FocusPane::Details);
    state.handle_key(ctrl('n'));
    assert_eq!(state.focus, FocusPane::Sidebar);
    state.handle_key(ctrl('p'));
    assert_eq!(state.focus, FocusPane::Details);
    state.handle_key(key(KeyCode::BackTab));
    assert_eq!(state.focus, FocusPane::Table);

    state.handle_key(key(KeyCode::Char('?')));
    assert_eq!(state.modal, ActiveModal::Help);
    assert_eq!(state.handle_key(key(KeyCode::Char('+'))), []);
    state.handle_key(key(KeyCode::Char('?')));
    assert_eq!(state.modal, ActiveModal::None);

    state.handle_key(key(KeyCode::Char('J')));
    assert_eq!(state.description_scroll, 1);
    state.handle_key(key(KeyCode::PageDown));
    assert_eq!(state.description_scroll, 6);
    state.handle_key(key(KeyCode::Char('K')));
    assert_eq!(state.description_scroll, 5);
    state.handle_key(key(KeyCode::PageUp));
    assert_eq!(state.description_scroll, 0);

    let open_cmds = state.handle_key(key(KeyCode::Char('o')));
    assert!(matches!(
        open_cmds.as_slice(),
        [AppCommand::OpenUrl(u)] if u == "https://anilist.co/anime/1"
    ));

    let copy_cmds = state.handle_key(key(KeyCode::Char('y')));
    assert!(matches!(
        copy_cmds.as_slice(),
        [AppCommand::CopyUrl(u)] if u == "https://anilist.co/anime/1"
    ));

    state.handle_key(key(KeyCode::Char('j')));
    let missing_cmds = state.handle_key(key(KeyCode::Char('o')));
    assert_eq!(missing_cmds, []);
    assert_eq!(state.active_toast().unwrap().level, ToastLevel::Warning);

    let missing_copy_cmds = state.handle_key(key(KeyCode::Char('y')));
    assert_eq!(missing_copy_cmds, []);
    assert_eq!(state.active_toast().unwrap().level, ToastLevel::Warning);

    let refresh_cmds = state.handle_key(key(KeyCode::Char('R')));
    assert!(state.syncing);
    assert_eq!(
        refresh_cmds,
        vec![AppCommand::FetchLibrary(MediaType::Anime)]
    );

    let dup_refresh_cmds = state.handle_key(key(KeyCode::Char('R')));
    assert!(state.syncing);
    assert_eq!(dup_refresh_cmds, []);

    let old_epoch = state.session_epoch();
    let auth_cmds = state.apply_event(AppEvent::LibraryLoadFailed {
        epoch: old_epoch,
        media_type: MediaType::Anime,
        error: "Unauthorized".to_owned(),
        is_auth_error: true,
        rate_limit: RateLimitInfo::default(),
    });
    assert!(!state.syncing);
    assert_eq!(state.library.total_count(), 0);
    assert_eq!(state.visible_len(), 0);
    assert!(matches!(
        state.screen,
        Screen::Auth(AuthScreenState {
            focused: AuthField::OpenUrl,
            error: Some(_),
            ..
        })
    ));
    assert!(
        auth_cmds
            .iter()
            .any(|c| matches!(c, AppCommand::SaveAuthSession(s) if s.access_token.is_none()))
    );
}

#[test]
fn stale_session_events_are_dropped_after_logout_or_reauth() {
    let mut state = authenticated_state(sample_library());
    let old_epoch = state.session_epoch();

    let cmds = state.handle_key(key(KeyCode::Char('+')));
    let old_rollback = match cmds.as_slice() {
        [AppCommand::ScheduleProgress { rollback, .. }] => rollback.clone(),
        other => panic!("expected ScheduleProgress, got {other:?}"),
    };

    state.handle_key(key(KeyCode::Char('l')));
    for _ in 0..6 {
        state.handle_key(key(KeyCode::Char('j')));
    }
    state.handle_key(key(KeyCode::Enter));
    assert!(matches!(state.screen, Screen::Auth(_)));
    let auth_epoch = state.session_epoch();
    assert_ne!(auth_epoch, old_epoch);

    state.handle_key(key(KeyCode::Tab));
    state.handle_key(key(KeyCode::Char('x')));

    // Stale 401 from old session must not wipe the typed token or re-redirect.
    let stale_err = state.apply_event(AppEvent::LibraryLoadFailed {
        epoch: old_epoch,
        media_type: MediaType::Anime,
        error: "401".to_owned(),
        is_auth_error: true,
        rate_limit: RateLimitInfo::default(),
    });
    assert_eq!(stale_err, []);
    assert!(matches!(
        &state.screen,
        Screen::Auth(auth) if auth.token == "x" && auth.error.is_none()
    ));

    let stale_load = state.apply_event(AppEvent::LibraryLoaded {
        epoch: old_epoch,
        media_type: MediaType::Anime,
        library: sample_library(),
        rate_limit: RateLimitInfo::default(),
    });
    assert_eq!(stale_load, []);
    assert_eq!(state.library.total_count(), 0);

    state.apply_event(AppEvent::AuthSucceeded {
        client_id: "cid-new".to_owned(),
        token: "tok-new".to_owned(),
        username: "other_user".to_owned(),
        rate_limit: RateLimitInfo::default(),
    });
    let new_epoch = state.session_epoch();
    assert_ne!(new_epoch, auth_epoch);
    assert_eq!(state.library.total_count(), 0);

    assert_eq!(
        state.apply_event(AppEvent::SnapshotLoaded {
            epoch: old_epoch,
            media_type: MediaType::Anime,
            library: sample_library(),
        }),
        []
    );
    assert_eq!(state.library.total_count(), 0);

    assert_eq!(
        state.apply_event(AppEvent::EntrySaved {
            epoch: old_epoch,
            media_id: media_id(1),
            entry: LibraryEntry {
                id: Some(entry_id(1001)),
                status: LibraryStatus::Completed,
                progress: 28,
                score: None,
            },
            rollback: old_rollback,
            rate_limit: RateLimitInfo::default(),
        }),
        []
    );
    assert_eq!(state.library.total_count(), 0);

    let snap_cmds = state.apply_event(AppEvent::SnapshotLoaded {
        epoch: new_epoch,
        media_type: MediaType::Anime,
        library: sample_library(),
    });
    assert_eq!(state.visible_len(), 2);
    assert_ne!(snap_cmds, []);
}

#[test]
fn sort_picker_and_reverse_toggle_reorder_visible_rows_and_persist_config() {
    let mut state = authenticated_state(sample_library());
    assert_eq!(state.visible_items()[0].id, media_id(1));
    assert_eq!(state.visible_items()[1].id, media_id(2));
    assert_eq!(state.sort_field, SortField::Updated);
    assert_eq!(state.sort_direction, SortDirection::Desc);

    state.handle_key(key(KeyCode::Char('s')));
    assert_eq!(state.modal, ActiveModal::SortPicker { selected: 0 });
    state.handle_key(key(KeyCode::Char('j')));
    assert_eq!(state.modal, ActiveModal::SortPicker { selected: 1 });
    let cmds = state.handle_key(key(KeyCode::Enter));
    assert_eq!(state.modal, ActiveModal::None);
    assert_eq!(state.sort_field, SortField::Title);
    assert_eq!(state.sort_direction, SortDirection::Asc);
    // Dandadan (id 2) < Frieren (id 1) alphabetically; previous selection (id 1) is preserved.
    assert_eq!(state.visible_items()[0].id, media_id(2));
    assert_eq!(state.visible_items()[1].id, media_id(1));
    assert_eq!(state.selected_item().map(|i| i.id), Some(media_id(1)));
    assert!(cmds.iter().any(|cmd| matches!(
        cmd,
        AppCommand::SaveAppConfig(cfg)
            if cfg.sort_by == SortField::Title && cfg.sort_order == SortDirection::Asc
    )));

    let rev_cmds = state.handle_key(key(KeyCode::Char('S')));
    assert_eq!(state.sort_field, SortField::Title);
    assert_eq!(state.sort_direction, SortDirection::Desc);
    assert_eq!(state.visible_items()[0].id, media_id(1));
    assert_eq!(state.visible_items()[1].id, media_id(2));
    assert!(rev_cmds.iter().any(|cmd| matches!(
        cmd,
        AppCommand::SaveAppConfig(cfg)
            if cfg.sort_by == SortField::Title && cfg.sort_order == SortDirection::Desc
    )));
}

#[test]
fn startup_snapshot_freshness_respects_10_second_window() {
    assert!(is_snapshot_fresh(1_700_000_000, 1_700_000_000));
    assert!(is_snapshot_fresh(1_700_000_000, 1_700_000_009));
    assert!(!is_snapshot_fresh(1_700_000_000, 1_700_000_010));
    assert!(!is_snapshot_fresh(1_700_000_000, 1_700_000_120));
    // Future clock skew is treated as stale.
    assert!(!is_snapshot_fresh(1_700_000_050, 1_700_000_000));
}

#[test]
fn airing_schedule_tracks_next_refresh_and_optimistic_progress_updates_unwatched() {
    use crate::domain::NextAiringEpisode;
    use std::num::NonZeroU32;

    let now = current_unix_secs();
    let soon_airing = now + 120;
    let later_airing = now + 3_600;

    let mut ongoing_a = sample_item(
        10,
        "Show A",
        None,
        LibraryStatus::Watching,
        4,
        Some(12),
        None,
    )
    .with_next_airing(NextAiringEpisode::new(7, soon_airing));
    ongoing_a.release_status = "RELEASING".to_owned();

    let mut ongoing_b = sample_item(
        20,
        "Show B",
        None,
        LibraryStatus::Watching,
        5,
        Some(12),
        None,
    )
    .with_next_airing(NextAiringEpisode::new(7, later_airing));
    ongoing_b.release_status = "RELEASING".to_owned();

    let finished = sample_item(
        30,
        "Show C",
        None,
        LibraryStatus::Watching,
        1,
        Some(12),
        None,
    );

    let mut map = HashMap::new();
    map.insert(
        LibraryStatus::Watching,
        vec![finished, ongoing_b, ongoing_a],
    );
    let library = LibraryCollection::from_lists(map);

    let mut state = authenticated_state(LibraryCollection::default());
    let epoch = state.session_epoch();
    state.apply_event(AppEvent::LibraryLoaded {
        epoch,
        media_type: MediaType::Anime,
        library,
        rate_limit: RateLimitInfo::default(),
    });

    // Tracks earliest upcoming airing_at across active releasing shows.
    assert_eq!(state.next_airing_refresh_at, Some(soon_airing));

    // Sort by Unwatched Desc: Show A (2 behind) -> Show B (1 behind) -> Show C (finished).
    state.sort_field = SortField::Unwatched;
    state.sort_direction = SortDirection::Desc;
    state.rebuild_visible_rows();
    assert_eq!(state.visible_items()[0].id, media_id(10));
    assert_eq!(state.visible_items()[1].id, media_id(20));
    assert_eq!(state.visible_items()[2].id, media_id(30));

    // Optimistic `+` immediately reduces episodes_behind from 2 -> 1 without waiting for API.
    state.table_selected = 0;
    assert_eq!(
        state
            .selected_item()
            .unwrap()
            .episodes_behind(now)
            .map(NonZeroU32::get),
        Some(2)
    );
    let _ = state.handle_key(key(KeyCode::Char('+')));
    assert_eq!(
        state
            .selected_item()
            .unwrap()
            .episodes_behind(now)
            .map(NonZeroU32::get),
        Some(1)
    );
    // `=` increments episode progress, since + requires shift
    let _ = state.handle_key(key(KeyCode::Char('=')));
    assert_eq!(state.selected_item().unwrap().episodes_behind(now), None);

    // Simulate airing boundary passing on Tick: next_airing_refresh_at recomputes.
    state.next_airing_refresh_at = Some(now.saturating_sub(1));
    state.apply_event(AppEvent::Tick);
    assert_eq!(state.next_airing_refresh_at, Some(soon_airing));
}

#[test]
fn base64_and_osc52_encode_correctly() {
    assert_eq!(encode_base64(b""), "");
    assert_eq!(encode_base64(b"f"), "Zg==");
    assert_eq!(encode_base64(b"fo"), "Zm8=");
    assert_eq!(encode_base64(b"foo"), "Zm9v");
    assert_eq!(encode_base64(b"foobar"), "Zm9vYmFy");
    assert_eq!(
        osc52_sequence("https://anilist.co/anime/1"),
        "\x1b]52;c;aHR0cHM6Ly9hbmlsaXN0LmNvL2FuaW1lLzE=\x07"
    );
}

#[test]
fn pop_next_persist_op_coalesces_snapshots_and_respects_remove_barrier() {
    let lib_a = sample_library();
    let lib_b = LibraryCollection::default();

    // Repeated SaveSnapshot for the same user coalesces to the latest one, ORing prune_covers,
    // while preserving interleaved config saves.
    let mut queue = VecDeque::from([
        PersistOp::SaveSnapshot {
            username: "Alice".to_owned(),
            media_type: MediaType::Anime,
            library: lib_a.clone(),
            prune_covers: true,
        },
        PersistOp::SaveAppConfig(AppConfig::default()),
        PersistOp::SaveSnapshot {
            username: "alice".to_owned(),
            media_type: MediaType::Anime,
            library: lib_b.clone(),
            prune_covers: false,
        },
    ]);

    assert!(matches!(
        pop_next_persist_op(&mut queue),
        Some(PersistOp::SaveAppConfig(_))
    ));
    match pop_next_persist_op(&mut queue) {
        Some(PersistOp::SaveSnapshot {
            username,
            media_type,
            library,
            prune_covers,
        }) => {
            assert_eq!(username, "alice");
            assert_eq!(media_type, MediaType::Anime);
            assert_eq!(library, lib_b);
            assert!(prune_covers);
        },
        _ => panic!("expected coalesced SaveSnapshot"),
    }
    assert!(pop_next_persist_op(&mut queue).is_none());

    // RemoveSnapshot acts as a barrier: an earlier SaveSnapshot is NOT dropped across RemoveSnapshot.
    let mut barrier_queue = VecDeque::from([
        PersistOp::SaveSnapshot {
            username: "Alice".to_owned(),
            media_type: MediaType::Anime,
            library: lib_a,
            prune_covers: false,
        },
        PersistOp::RemoveSnapshot {
            username: "alice".to_owned(),
        },
        PersistOp::SaveAuthSession(AuthSession::default()),
        PersistOp::SaveSnapshot {
            username: "Alice".to_owned(),
            media_type: MediaType::Anime,
            library: lib_b,
            prune_covers: false,
        },
    ]);

    assert!(matches!(
        pop_next_persist_op(&mut barrier_queue),
        Some(PersistOp::SaveSnapshot {
            prune_covers: false,
            ..
        })
    ));
    assert!(matches!(
        pop_next_persist_op(&mut barrier_queue),
        Some(PersistOp::RemoveSnapshot { .. })
    ));
    assert!(matches!(
        pop_next_persist_op(&mut barrier_queue),
        Some(PersistOp::SaveAuthSession(_))
    ));
    assert!(matches!(
        pop_next_persist_op(&mut barrier_queue),
        Some(PersistOp::SaveSnapshot {
            prune_covers: false,
            ..
        })
    ));
    assert!(pop_next_persist_op(&mut barrier_queue).is_none());
}

#[test]
fn sync_guard_balances_begin_and_end_on_success_and_error() {
    use std::io::Write;
    use std::sync::{Arc, Mutex};

    const BEGIN_SEQ: &str = "\x1b[?2026h";
    const END_SEQ: &str = "\x1b[?2026l";

    #[derive(Clone, Default)]
    struct SharedSink {
        bytes: Arc<Mutex<Vec<u8>>>,
        fail_on_next_draw_write: Arc<Mutex<bool>>,
    }

    impl Write for SharedSink {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            let mut fail = self.fail_on_next_draw_write.lock().unwrap();
            // Fail only on cell payload writes (after BeginSynchronizedUpdate has been written).
            if *fail && !buf.starts_with(BEGIN_SEQ.as_bytes()) {
                *fail = false;
                return Err(std::io::Error::other("simulated write error"));
            }
            self.bytes.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn count_seq(haystack: &[u8], seq: &[u8]) -> usize {
        haystack.windows(seq.len()).filter(|w| *w == seq).count()
    }

    // 1. Success path: Terminal::draw emits exactly 1 Begin and 1 End.
    let sink = SharedSink::default();
    let mut terminal = Terminal::with_options(
        SyncCrosstermBackend::new(sink.clone()),
        ratatui::TerminalOptions {
            viewport: ratatui::Viewport::Fixed(Rect::new(0, 0, 80, 24)),
        },
    )
    .unwrap();
    terminal
        .draw(|f| {
            f.render_widget(ratatui::widgets::Paragraph::new("hello"), f.area());
        })
        .unwrap();
    drop(terminal);
    let recorded = sink.bytes.lock().unwrap().clone();
    assert_eq!(count_seq(&recorded, BEGIN_SEQ.as_bytes()), 1);
    assert_eq!(count_seq(&recorded, END_SEQ.as_bytes()), 1);

    // 2. Draw error path: failing mid-draw still emits balanced EndSynchronizedUpdate.
    let err_sink = SharedSink::default();
    *err_sink.fail_on_next_draw_write.lock().unwrap() = true;
    let mut err_backend = SyncCrosstermBackend::new(err_sink.clone());
    let cell = Cell::new("X");
    let draw_res = err_backend.draw(std::iter::once((0, 0, &cell)));
    assert!(draw_res.is_err());
    drop(err_backend);
    let err_recorded = err_sink.bytes.lock().unwrap().clone();
    assert_eq!(count_seq(&err_recorded, BEGIN_SEQ.as_bytes()), 1);
    assert_eq!(count_seq(&err_recorded, END_SEQ.as_bytes()), 1);

    // 3. Drop guard path: begin without flush still closes on Drop.
    let drop_sink = SharedSink::default();
    {
        let mut drop_backend = SyncCrosstermBackend::new(drop_sink.clone());
        let cell = Cell::new("Y");
        drop_backend.draw(std::iter::once((0, 0, &cell))).unwrap();
    }
    let drop_recorded = drop_sink.bytes.lock().unwrap().clone();
    assert_eq!(count_seq(&drop_recorded, BEGIN_SEQ.as_bytes()), 1);
    assert_eq!(count_seq(&drop_recorded, END_SEQ.as_bytes()), 1);
}

#[test]
fn bracketed_paste_populates_auth_token_and_filter_in_single_event() {
    // 1. Auth screen paste into Token strips CR/LF, trims whitespace, clears error, sets changed.
    let mut auth_state = AppState::new(ThemePalette::from_name("anilist"), AuthSession::default());
    if let Screen::Auth(ref mut auth) = auth_state.screen {
        auth.focused = AuthField::Token;
        auth.error = Some("previous error".to_owned());
    }
    let pasted_url =
        "  https://anilist.co/api/v2/oauth/pin#access_token=\r\ntok-abc-123&token_type=Bearer  \n";
    let outcome = auth_state.handle_paste(pasted_url);
    assert!(outcome.changed);
    assert_eq!(outcome.commands, []);
    if let Screen::Auth(ref auth) = auth_state.screen {
        assert_eq!(
            auth.token,
            "https://anilist.co/api/v2/oauth/pin#access_token=tok-abc-123&token_type=Bearer"
        );
        assert!(auth.error.is_none());
    } else {
        panic!("expected auth screen");
    }

    // Auth paste into ClientId also strips newlines and trims.
    if let Screen::Auth(ref mut auth) = auth_state.screen {
        auth.focused = AuthField::ClientId;
        auth.client_id.clear();
    }
    let cid_outcome = auth_state.handle_paste(" 12345\r\n ");
    assert!(cid_outcome.changed);
    if let Screen::Auth(ref auth) = auth_state.screen {
        assert_eq!(auth.client_id, "12345");
    }

    // Auth paste while Submit is focused auto-focuses Token and appends.
    if let Screen::Auth(ref mut auth) = auth_state.screen {
        auth.focused = AuthField::Submit;
        auth.token.clear();
    }
    let auto_outcome = auth_state.handle_paste("auto-focused-tok\n");
    assert!(auto_outcome.changed);
    if let Screen::Auth(ref auth) = auth_state.screen {
        assert_eq!(auth.focused, AuthField::Token);
        assert_eq!(auth.token, "auto-focused-tok");
    }

    // Auth paste when submitting is ignored.
    if let Screen::Auth(ref mut auth) = auth_state.screen {
        auth.submitting = true;
    }
    assert_eq!(auth_state.handle_paste("ignored"), PasteOutcome::default());

    // 2. Library screen paste when filter_active replaces newlines with spaces, rebuilds rows, returns commands.
    let mut map = HashMap::new();
    map.insert(
        LibraryStatus::Watching,
        vec![
            sample_item(
                1,
                "Frieren: Beyond Journey's End",
                None,
                LibraryStatus::Watching,
                10,
                Some(28),
                None,
            ),
            sample_item(
                2,
                "Dandadan",
                None,
                LibraryStatus::Watching,
                5,
                Some(12),
                None,
            ),
        ],
    );
    let mut lib_state = authenticated_state(LibraryCollection::from_lists(map));
    lib_state.filter_active = false;
    assert_eq!(lib_state.handle_paste("Frieren"), PasteOutcome::default());

    lib_state.filter_active = true;
    lib_state.description_scroll = 4;
    let lib_outcome = lib_state.handle_paste("Frieren:\r\nBeyond");
    assert!(lib_outcome.changed);
    assert_eq!(lib_state.filter_query, "Frieren: Beyond");
    assert_eq!(lib_state.description_scroll, 0);
    assert_eq!(lib_state.visible_len(), 1);
    assert_eq!(lib_state.selected_item().map(|i| i.id), Some(media_id(1)));
    assert_ne!(lib_outcome.commands, []);
}

#[test]
fn fuzzy_search_ranks_breaks_ties_and_clears_highlights_on_reset() {
    let mut lists = HashMap::new();
    lists.insert(
        LibraryStatus::Watching,
        vec![
            sample_item(
                1,
                "Frieren: Beyond Journey's End",
                Some("Sousou no Frieren"),
                LibraryStatus::Watching,
                10,
                Some(28),
                None,
            ),
            sample_item(
                2,
                "Bocchi the Rock!",
                None,
                LibraryStatus::Watching,
                5,
                Some(12),
                None,
            ),
            sample_item(
                3,
                "Fate/Zero",
                None,
                LibraryStatus::Watching,
                2,
                Some(25),
                None,
            ),
        ],
    );

    let mut state = authenticated_state(LibraryCollection::from_lists(lists));
    assert_eq!(state.visible_title_highlights.len(), 0);

    // Fuzzy query matches Frieren via subsequence "frrn".
    state.filter_query = "frrn".to_owned();
    state.rebuild_visible_rows();
    assert_eq!(state.visible_rows().len(), 1);
    assert_eq!(state.visible_title_highlights.len(), 1);
    assert_ne!(state.visible_title_highlights[0], [] as [u32; 0]);
    assert_eq!(state.selected_item().map(|i| i.id), Some(media_id(1)));

    // Clearing filter query clears visible_title_highlights.
    state.filter_query.clear();
    state.rebuild_visible_rows();
    assert_eq!(state.visible_rows().len(), 3);
    assert_eq!(state.visible_title_highlights.len(), 0);

    // Populating highlights again then logging out clears visible_title_highlights.
    state.filter_query = "bocchi".to_owned();
    state.rebuild_visible_rows();
    assert_eq!(state.visible_title_highlights.len(), 1);
    let _ = state.perform_logout();
    assert_eq!(state.visible_rows(), []);
    assert_eq!(state.visible_title_highlights.len(), 0);

    // AuthSucceeded after re-auth also keeps highlights empty.
    let _ = state.apply_event(AppEvent::AuthSucceeded {
        client_id: "cid".to_owned(),
        token: "tok".to_owned(),
        username: "nkaet".to_owned(),
        rate_limit: RateLimitInfo::default(),
    });
    assert_eq!(state.visible_title_highlights.len(), 0);
}

#[test]
fn overview_reflects_mutations_and_airing_time_boundaries() {
    use crate::domain::NextAiringEpisode;

    let base_now = 1_700_000_040u64;
    let mut airing = sample_item(
        1,
        "Airing Show",
        None,
        LibraryStatus::Watching,
        4,
        Some(12),
        None,
    )
    .with_next_airing(NextAiringEpisode::new(6, base_now + 10));
    airing.release_status = "RELEASING".to_owned();

    let mut map = HashMap::new();
    map.insert(LibraryStatus::Watching, vec![airing]);
    let mut state = authenticated_state(LibraryCollection::from_lists(map));
    state.recompute_next_airing_refresh(base_now);

    // Initial compute at base_now: 5 aired, 4 watched -> 1 unwatched.
    let (counts, ov1) = state.overview(base_now);
    assert_eq!(counts[LibraryStatus::Watching.index()], 1);
    assert_eq!(ov1.episodes_watched, 4);
    assert_eq!(ov1.unwatched_episodes, 1);

    // Crossing next_airing_refresh_at (base_now + 10) -> 6 aired, 2 unwatched.
    let (_, ov_airing) = state.overview(base_now + 10);
    assert_eq!(ov_airing.unwatched_episodes, 2);

    // Optimistic progress mutation updates overview immediately.
    let _ = state.handle_key(key(KeyCode::Char('+')));
    let (_, ov_prog) = state.overview(base_now + 10);
    assert_eq!(ov_prog.episodes_watched, 5);

    // Optimistic score update updates overview immediately.
    state.handle_key(key(KeyCode::Char('r')));
    for ch in ['9', '.', '0'] {
        state.handle_key(key(KeyCode::Char(ch)));
    }
    let _ = state.handle_key(key(KeyCode::Enter));
    let (_, ov_rated) = state.overview(base_now + 10);
    assert_eq!(ov_rated.rated_count, 1);

    // Optimistic delete updates overview immediately.
    state.handle_key(key(KeyCode::Char('a')));
    for _ in 0..6 {
        state.handle_key(key(KeyCode::Down));
    }
    let del_cmds = state.handle_key(key(KeyCode::Enter));
    let (_, ov_deleted) = state.overview(base_now + 10);
    assert_eq!(ov_deleted.total_titles, 0);

    // Rollback via MutationFailed restores overview.
    let rollback = match del_cmds.first() {
        Some(AppCommand::DeleteEntry { rollback, .. }) => rollback.clone(),
        other => panic!("expected DeleteEntry, got {other:?}"),
    };
    let epoch = state.session_epoch();
    state.apply_event(AppEvent::MutationFailed {
        epoch,
        media_id: media_id(1),
        rollback,
        error: "fail".to_owned(),
        is_auth_error: false,
        retry_after_secs: None,
        rate_limit: RateLimitInfo::default(),
    });
    let (_, ov_restored) = state.overview(base_now + 10);
    assert_eq!(ov_restored.total_titles, 1);

    // Logout clears library and overview.
    let _ = state.perform_logout();
    let (_, ov_logged_out) = state.overview(base_now + 10);
    assert_eq!(ov_logged_out.total_titles, 0);
}

#[test]
fn help_modal_toggles_adaptive_accent_and_saves_config() {
    let mut state = authenticated_state(sample_library());
    assert!(state.config().adaptive_cover_accent);

    state.handle_key(key(KeyCode::Char('?')));
    assert_eq!(state.modal, ActiveModal::Help);

    let accent_off = state.handle_key(key(KeyCode::Char('c')));
    assert!(!state.config().adaptive_cover_accent);
    assert!(matches!(
        accent_off.as_slice(),
        [AppCommand::SaveAppConfig(cfg)] if !cfg.adaptive_cover_accent
    ));
    assert_eq!(
        state.active_toast().map(|t| t.message.as_str()),
        Some("Adaptive Cover Accent: Off")
    );

    let accent_on = state.handle_key(key(KeyCode::Char('c')));
    assert!(state.config().adaptive_cover_accent);
    assert!(matches!(
        accent_on.as_slice(),
        [AppCommand::SaveAppConfig(cfg)] if cfg.adaptive_cover_accent
    ));
}

#[test]
fn cover_loaded_stores_accent_via_insert_with_accent() {
    use crate::cache::CoverProtocol;
    use image::{DynamicImage, ImageBuffer, Rgba};
    use ratatui_image::picker::Picker;

    let mut state = authenticated_state(sample_library());
    let img = DynamicImage::ImageRgba8(ImageBuffer::from_pixel(4, 4, Rgba([220, 40, 60, 255])));
    let proto = CoverProtocol::new(img, Picker::halfblocks());

    let _ = state.apply_event(AppEvent::CoverLoaded(CoverLoaded {
        media_id: media_id(1),
        result: Ok(proto),
        accent: Some([220, 40, 60]),
    }));
    assert_eq!(
        state.cover_cache.get_accent(media_id(1)),
        Some([220, 40, 60])
    );
}

#[test]
fn toggle_media_type_switches_between_anime_and_manga_without_clobbering() {
    let anime_lib = sample_library();
    let mut manga_lists = HashMap::new();
    manga_lists.insert(
        LibraryStatus::Watching,
        vec![AnimeItem::new(
            media_id(30002),
            "Berserk".to_owned(),
            None,
            Some(376),
            "RELEASING".to_owned(),
            Some(94),
            vec!["Action".to_owned()],
            "Guts.".to_owned(),
            None,
            None,
            LibraryEntry {
                id: Some(entry_id(9001)),
                status: LibraryStatus::Watching,
                progress: 120,
                score: None,
            },
        )],
    );
    let manga_lib = LibraryCollection::from_lists(manga_lists);

    let mut state = authenticated_state(anime_lib);
    let epoch = state.session_epoch();
    assert_eq!(state.media_type, MediaType::Anime);
    assert_eq!(state.selected_item().unwrap().id, media_id(1));

    // Pressing 'm' switches to Manga and emits LoadMediaSnapshot(Manga).
    let to_manga = state.handle_key(key(KeyCode::Char('m')));
    assert_eq!(state.media_type, MediaType::Manga);
    assert_eq!(state.visible_len(), 0);
    assert!(to_manga.contains(&AppCommand::LoadMediaSnapshot(MediaType::Manga)));

    // Background Manga LibraryLoaded populates active Manga view.
    let _ = state.apply_event(AppEvent::LibraryLoaded {
        epoch,
        media_type: MediaType::Manga,
        library: manga_lib,
        rate_limit: RateLimitInfo::default(),
    });
    assert_eq!(state.visible_len(), 1);
    assert_eq!(state.selected_item().unwrap().title, "Berserk");

    // Pressing 'm' again switches back to Anime and preserves Anime library in memory.
    let to_anime = state.handle_key(key(KeyCode::Char('m')));
    assert_eq!(state.media_type, MediaType::Anime);
    assert_eq!(state.selected_item().unwrap().id, media_id(1));
    assert!(
        to_anime
            .iter()
            .all(|c| !matches!(c, AppCommand::LoadMediaSnapshot(_)))
    );

    // Background Manga LibraryLoaded arriving while viewing Anime updates inactive_library cleanly.
    let mut updated_manga_lists = HashMap::new();
    updated_manga_lists.insert(
        LibraryStatus::Watching,
        vec![AnimeItem::new(
            media_id(30003),
            "Vagabond".to_owned(),
            None,
            Some(327),
            "HIATUS".to_owned(),
            Some(92),
            vec!["Drama".to_owned()],
            "Musashi.".to_owned(),
            None,
            None,
            LibraryEntry {
                id: Some(entry_id(9002)),
                status: LibraryStatus::Watching,
                progress: 50,
                score: None,
            },
        )],
    );
    let bg_cmds = state.apply_event(AppEvent::LibraryLoaded {
        epoch,
        media_type: MediaType::Manga,
        library: LibraryCollection::from_lists(updated_manga_lists),
        rate_limit: RateLimitInfo::default(),
    });
    assert_eq!(state.media_type, MediaType::Anime);
    assert_eq!(state.selected_item().unwrap().id, media_id(1));
    assert!(bg_cmds.contains(&AppCommand::SaveSnapshot {
        media_type: MediaType::Manga,
        prune_covers: false,
    }));

    let _ = state.handle_key(key(KeyCode::Char('m')));
    assert_eq!(state.media_type, MediaType::Manga);
    assert_eq!(state.selected_item().unwrap().title, "Vagabond");
}

#[test]
fn notes_editor_saves_pastes_clears_and_rolls_back_on_failure() {
    let mut state = authenticated_state(sample_library());
    let epoch = state.session_epoch();

    // Press 'n' to open NotesEditor, type + paste text, and save with Enter.
    state.handle_key(key(KeyCode::Char('n')));
    assert_eq!(state.modal, ActiveModal::NotesEditor);
    for ch in "Watch ".chars() {
        state.handle_key(key(KeyCode::Char(ch)));
    }
    let paste = state.handle_paste("ep 10\r\nagain");
    assert!(paste.changed);
    assert_eq!(state.notes_input, "Watch ep 10\nagain");

    let save_cmds = state.handle_key(key(KeyCode::Enter));
    assert_eq!(state.modal, ActiveModal::None);
    assert_eq!(
        state.selected_item().unwrap().notes.as_deref(),
        Some("Watch ep 10\nagain")
    );

    let rollback = match save_cmds.as_slice() {
        [
            AppCommand::SaveNotes {
                media_id: id,
                notes,
                rollback,
            },
        ] => {
            assert_eq!(*id, media_id(1));
            assert_eq!(notes.as_deref(), Some("Watch ep 10\nagain"));
            rollback.clone()
        },
        other => panic!("expected SaveNotes, got {other:?}"),
    };

    // Failure rolls back to previous note (None).
    state.apply_event(AppEvent::MutationFailed {
        epoch,
        media_id: media_id(1),
        rollback,
        error: "500".to_owned(),
        is_auth_error: false,
        retry_after_secs: None,
        rate_limit: RateLimitInfo::default(),
    });
    assert_eq!(state.selected_item().unwrap().notes, None);
}

fn open_loaded_browse_state() -> (AppState, u64, Vec<AppCommand>) {
    let mut state = authenticated_state(sample_library());
    let epoch = state.session_epoch();

    let open_cmds = state.handle_key(key(KeyCode::Char('b')));
    assert_eq!(state.page, AppPage::Seasonals);
    assert_eq!(state.seasonals.media_type, MediaType::Anime);
    assert_eq!(state.seasonals.section, BrowseSection::Trending);
    assert!(state.seasonals.loading);
    let req_seq = match open_cmds.as_slice() {
        [
            AppCommand::FetchBrowse {
                media_type,
                season,
                year,
                request_seq,
                force,
            },
        ] => {
            assert_eq!(*media_type, MediaType::Anime);
            assert_eq!(*season, state.seasonals.season);
            assert_eq!(*year, state.seasonals.year);
            assert!(!*force);
            *request_seq
        },
        other => panic!("expected FetchBrowse, got {other:?}"),
    };

    let trending1 = sample_catalog_media(800, "Trending Star", MediaType::Anime);
    let item1 = sample_catalog_media(801, "Seasonal Alpha", MediaType::Anime);
    let item2 = sample_catalog_media(802, "Seasonal Beta", MediaType::Anime);
    let popular1 = sample_catalog_media(803, "All Time Hit", MediaType::Anime);
    let cur_season = state.seasonals.season;
    let cur_year = state.seasonals.year;

    let cover_cmds = state.apply_event(AppEvent::BrowseLoaded {
        epoch,
        request_seq: req_seq,
        media_type: MediaType::Anime,
        season: cur_season,
        year: cur_year,
        fetch: BrowseFetch {
            bundle: BrowseBundle {
                trending: vec![trending1],
                this_season: vec![item1, item2],
                next_season: vec![],
                popular: vec![popular1],
                top_rated: vec![],
            },
            page_infos: crate::domain::BrowsePageInfos::default(),
        },
        rate_limit: RateLimitInfo::default(),
    });
    (state, epoch, cover_cmds)
}

#[test]
fn browse_open_section_switching_caching_and_season_stepping() {
    let (mut state, _, cover_cmds) = open_loaded_browse_state();
    assert!(!state.seasonals.loading);
    assert_eq!(state.seasonals.visible_indices, vec![0]);
    assert_eq!(state.selected_seasonal_item().unwrap().id, media_id(800));
    assert!(matches!(
        cover_cmds.as_slice(),
        [AppCommand::EnsureCovers(_)]
    ));

    // Switching to Popular ('4') and then This Season ('2') requires zero API requests.
    let pop_cmds = state.handle_key(key(KeyCode::Char('4')));
    assert_eq!(state.seasonals.section, BrowseSection::Popular);
    assert!(pop_cmds.iter().all(|c| !matches!(
        c,
        AppCommand::FetchBrowse { .. } | AppCommand::FetchBrowsePage { .. }
    )));
    assert_eq!(state.selected_seasonal_item().unwrap().id, media_id(803));

    let season_cmds = state.handle_key(key(KeyCode::Char('2')));
    assert_eq!(state.seasonals.section, BrowseSection::ThisSeason);
    assert!(season_cmds.iter().all(|c| !matches!(
        c,
        AppCommand::FetchBrowse { .. } | AppCommand::FetchBrowsePage { .. }
    )));
    assert_eq!(state.seasonals.visible_indices, vec![0, 1]);

    // First ']' hits next_season pre-populated by BrowseLoaded with zero API calls;
    // second ']' steps beyond next_season and emits FetchBrowsePage; stepping back hits cache.
    let cached_next_cmds = state.handle_key(key(KeyCode::Char(']')));
    assert!(!state.seasonals.loading);
    assert!(
        cached_next_cmds
            .iter()
            .all(|c| !matches!(c, AppCommand::FetchBrowsePage { .. }))
    );
    let next_cmds = state.handle_key(key(KeyCode::Char(']')));
    assert!(matches!(
        next_cmds.as_slice(),
        [AppCommand::FetchBrowsePage { .. }]
    ));
    let _ = state.handle_key(key(KeyCode::Char('[')));
    let back_cmds = state.handle_key(key(KeyCode::Char('[')));
    assert!(!state.seasonals.loading);
    assert!(
        back_cmds
            .iter()
            .all(|c| !matches!(c, AppCommand::FetchBrowsePage { .. }))
    );

    // Esc with empty filter returns to Library.
    state.handle_key(key(KeyCode::Esc));
    assert_eq!(state.page, AppPage::Library);
}

#[test]
fn browse_page_switch_fetches_caches_and_resets_selection() {
    use crate::domain::{BrowsePage, BrowsePageInfo};

    let (mut state, epoch, _) = open_loaded_browse_state();
    state.seasonals.page_info = BrowsePageInfo {
        current_page: 1,
        last_page: Some(2),
        total: Some(2),
        has_next_page: true,
    };
    if let Some(cached) = state
        .seasonals
        .page_cache
        .get_mut(&state.seasonals.page_key(1))
    {
        cached.info = state.seasonals.page_info;
    }

    let cmds = state.handle_key(key(KeyCode::Char('>')));
    let req_seq = match cmds.as_slice() {
        [
            AppCommand::FetchBrowsePage {
                media_type,
                section,
                page,
                request_seq,
                ..
            },
        ] => {
            assert_eq!(*media_type, MediaType::Anime);
            assert_eq!(*section, BrowseSection::Trending);
            assert_eq!(*page, 2);
            *request_seq
        },
        other => panic!("expected FetchBrowsePage, got {other:?}"),
    };
    assert_eq!(state.seasonals.page_loading, Some(2));
    assert_eq!(state.seasonals.page, 1);

    let page2_item = sample_catalog_media(804, "Page Two Hit", MediaType::Anime);
    let loaded_page = BrowsePage {
        items: vec![page2_item],
        info: BrowsePageInfo {
            current_page: 2,
            last_page: Some(2),
            total: Some(2),
            has_next_page: false,
        },
    };
    let season = state.seasonals.season;
    let year = state.seasonals.year;

    // A stale response is cached but must not switch the visible page.
    let stale_cmds = state.apply_event(AppEvent::BrowsePageLoaded {
        epoch,
        request_seq: req_seq + 99,
        media_type: MediaType::Anime,
        section: BrowseSection::Trending,
        season,
        year,
        page: loaded_page.clone(),
        rate_limit: RateLimitInfo::default(),
    });
    assert_eq!(stale_cmds, []);
    assert_eq!(state.seasonals.page, 1);

    let _ = state.apply_event(AppEvent::BrowsePageLoaded {
        epoch,
        request_seq: req_seq,
        media_type: MediaType::Anime,
        section: BrowseSection::Trending,
        season,
        year,
        page: loaded_page,
        rate_limit: RateLimitInfo::default(),
    });
    assert_eq!(state.seasonals.page, 2);
    assert_eq!(state.seasonals.page_loading, None);
    assert_eq!(state.selected_seasonal_item().unwrap().id, media_id(804));

    // No next page at the end; prev/next now serve from the page cache.
    assert_eq!(state.handle_key(key(KeyCode::Char('>'))), []);
    let prev_cmds = state.handle_key(key(KeyCode::Char('<')));
    assert!(
        prev_cmds
            .iter()
            .all(|c| !matches!(c, AppCommand::FetchBrowsePage { .. }))
    );
    assert_eq!(state.seasonals.page, 1);
    assert_eq!(state.selected_seasonal_item().unwrap().id, media_id(800));

    let next_cmds = state.handle_key(key(KeyCode::Char('>')));
    assert!(
        next_cmds
            .iter()
            .all(|c| !matches!(c, AppCommand::FetchBrowsePage { .. }))
    );
    assert_eq!(state.seasonals.page, 2);

    // Prev at the first page is a no-op (after returning to page 1).
    let _ = state.handle_key(key(KeyCode::Char('<')));
    assert_eq!(state.seasonals.page, 1);
    assert_eq!(state.handle_key(key(KeyCode::Char('<'))), []);
}

#[test]
fn browse_page_failure_keeps_current_page() {
    use crate::domain::BrowsePageInfo;

    let (mut state, epoch, _) = open_loaded_browse_state();
    state.seasonals.page_info = BrowsePageInfo {
        current_page: 1,
        last_page: Some(2),
        total: Some(2),
        has_next_page: true,
    };
    let cmds = state.handle_key(key(KeyCode::Char('>')));
    let req_seq = match cmds.as_slice() {
        [AppCommand::FetchBrowsePage { request_seq, .. }] => *request_seq,
        other => panic!("expected FetchBrowsePage, got {other:?}"),
    };

    let _ = state.apply_event(AppEvent::SeasonalsLoadFailed {
        epoch,
        request_seq: req_seq,
        error: "boom".to_owned(),
        is_auth_error: false,
        rate_limit: RateLimitInfo::default(),
    });
    assert_eq!(state.seasonals.page, 1);
    assert_eq!(state.seasonals.page_loading, None);
    assert_eq!(state.seasonals.error.as_deref(), Some("boom"));
    assert_eq!(state.selected_seasonal_item().unwrap().id, media_id(800));
}

#[test]
fn browse_filtering_carousel_navigation_and_view_toggle() {
    let (mut state, _, _) = open_loaded_browse_state();
    state.handle_key(key(KeyCode::Char('2')));
    assert_eq!(state.seasonals.section, BrowseSection::ThisSeason);

    // Local filtering via '/' narrows results; Esc clears filter without leaving Browse.
    state.handle_key(key(KeyCode::Char('/')));
    assert!(state.seasonals.filter_active);
    for ch in ['B', 'e', 't', 'a'] {
        state.handle_key(key(KeyCode::Char(ch)));
    }
    assert_eq!(state.seasonals.visible_indices, vec![1]);
    assert_eq!(state.selected_seasonal_item().unwrap().id, media_id(802));
    state.handle_key(key(KeyCode::Enter));
    assert!(!state.seasonals.filter_active);
    state.handle_key(key(KeyCode::Esc));
    assert_eq!(state.page, AppPage::Seasonals);
    assert_eq!(state.seasonals.visible_indices, vec![0, 1]);

    // Carousel view is default: 'l'/'h' select items; Down/Up move between Carousel and Sidebar.
    assert_eq!(state.seasonals.view_mode, BrowseViewMode::Carousel);
    state.handle_key(key(KeyCode::Char('l')));
    assert_eq!(state.selected_seasonal_item().unwrap().id, media_id(802));
    state.handle_key(key(KeyCode::Char('h')));
    assert_eq!(state.selected_seasonal_item().unwrap().id, media_id(801));
    state.handle_key(key(KeyCode::Char('l')));
    assert_eq!(state.selected_seasonal_item().unwrap().id, media_id(802));
    state.handle_key(key(KeyCode::Char('l')));
    assert_eq!(state.seasonals.focus, FocusPane::Table);
    state.handle_key(key(KeyCode::Down));
    assert_eq!(state.seasonals.focus, FocusPane::Sidebar);
    // Up at index > 0 steps up through Browse sections; Up at index 0 returns to Carousel.
    state.handle_key(key(KeyCode::Up));
    assert_eq!(state.seasonals.section, BrowseSection::Trending);
    assert_eq!(state.seasonals.focus, FocusPane::Sidebar);
    state.handle_key(key(KeyCode::Up));
    assert_eq!(state.seasonals.focus, FocusPane::Table);

    // Toggle 't' cycles Carousel -> Grid -> List -> Carousel cleanly.
    state.handle_key(key(KeyCode::Char('t')));
    assert_eq!(state.seasonals.view_mode, BrowseViewMode::Grid);
    state.handle_key(key(KeyCode::Char('t')));
    assert_eq!(state.seasonals.view_mode, BrowseViewMode::List);
    state.handle_key(key(KeyCode::Char('t')));
    assert_eq!(state.seasonals.view_mode, BrowseViewMode::Carousel);
}

#[test]
fn browse_quick_add_status_picker_and_rollback() {
    let (mut state, epoch, _) = open_loaded_browse_state();
    state.handle_key(key(KeyCode::Char('2')));

    // Quick-add with 'p' adds Seasonal Alpha to Anime Planning optimistically.
    let add_cmds = state.handle_key(key(KeyCode::Char('p')));
    assert_eq!(
        state.library_status_for(MediaType::Anime, media_id(801)),
        Some(LibraryStatus::Planning)
    );
    let add_rollback = match add_cmds.as_slice() {
        [
            AppCommand::AddEntry {
                media_id: id,
                status,
                rollback,
            },
        ] => {
            assert_eq!(*id, media_id(801));
            assert_eq!(*status, LibraryStatus::Planning);
            rollback.clone()
        },
        other => panic!("expected AddEntry, got {other:?}"),
    };

    // Pressing 'p' again warns without duplicating mutation.
    let dup_cmds = state.handle_key(key(KeyCode::Char('p')));
    assert_eq!(dup_cmds, []);
    assert!(
        state
            .active_toast()
            .unwrap()
            .message
            .contains("already in Planning")
    );

    // Failed add rolls back local insertion.
    state.apply_event(AppEvent::MutationFailed {
        epoch,
        media_id: media_id(801),
        rollback: add_rollback,
        error: "500".to_owned(),
        is_auth_error: false,
        retry_after_secs: None,
        rate_limit: RateLimitInfo::default(),
    });
    assert_eq!(
        state.library_status_for(MediaType::Anime, media_id(801)),
        None
    );

    // StatusPicker ('a') on Browse adds Seasonal Beta directly to Watching (index 0).
    state.handle_key(key(KeyCode::Char('l')));
    assert_eq!(state.selected_seasonal_item().unwrap().id, media_id(802));
    state.handle_key(key(KeyCode::Char('a')));
    assert_eq!(
        state.modal,
        ActiveModal::StatusPicker {
            selected: LibraryStatus::Planning.index()
        }
    );
    state.handle_key(key(KeyCode::Char('k'))); // move to Watching (index 0)
    let pick_cmds = state.handle_key(key(KeyCode::Enter));
    assert_eq!(
        state.library_status_for(MediaType::Anime, media_id(802)),
        Some(LibraryStatus::Watching)
    );
    assert!(matches!(
        pick_cmds.as_slice(),
        [AppCommand::AddEntry {
            status: LibraryStatus::Watching,
            ..
        }]
    ));
}

#[test]
fn browse_manga_mode_sort_discover_and_refresh() {
    let (mut state, epoch, _) = open_loaded_browse_state();
    let cur_season = state.seasonals.season;
    let cur_year = state.seasonals.year;
    state.handle_key(key(KeyCode::Char('2')));

    // Pressing 'm' switches Browse to Manga, clamps section from ThisSeason -> Trending, and fetches Manga bundle.
    let manga_cmds = state.handle_key(key(KeyCode::Char('m')));
    assert_eq!(state.seasonals.media_type, MediaType::Manga);
    assert_eq!(state.seasonals.section, BrowseSection::Trending);
    let manga_seq = match manga_cmds.as_slice() {
        [
            AppCommand::FetchBrowse {
                media_type: MediaType::Manga,
                request_seq,
                ..
            },
        ] => *request_seq,
        other => panic!("expected Manga FetchBrowse, got {other:?}"),
    };
    let manga1 = sample_catalog_media(905, "Trending Manga", MediaType::Manga);
    state.apply_event(AppEvent::BrowseLoaded {
        epoch,
        request_seq: manga_seq,
        media_type: MediaType::Manga,
        season: cur_season,
        year: cur_year,
        fetch: BrowseFetch {
            bundle: BrowseBundle {
                trending: vec![manga1],
                this_season: vec![],
                next_season: vec![],
                popular: vec![],
                top_rated: vec![],
            },
            page_infos: crate::domain::BrowsePageInfos::default(),
        },
        rate_limit: RateLimitInfo::default(),
    });
    // Pressing '4' in Manga mode does nothing since Manga has only 3 sections.
    assert_eq!(state.handle_key(key(KeyCode::Char('4'))), []);
    assert_eq!(state.seasonals.section, BrowseSection::Trending);

    // Quick-add 'p' adds manga to Manga Planning (not Anime), even when Anime library was open before.
    let manga_add = state.handle_key(key(KeyCode::Char('p')));
    assert_eq!(
        state.library_status_for(MediaType::Manga, media_id(905)),
        Some(LibraryStatus::Planning)
    );
    assert_eq!(
        state.library_status_for(MediaType::Anime, media_id(905)),
        None
    );
    assert!(matches!(
        manga_add.as_slice(),
        [AppCommand::AddEntry {
            status: LibraryStatus::Planning,
            ..
        }]
    ));

    // Manual refresh 'R' emits FetchBrowse with force=true.
    let refresh_cmds = state.handle_key(key(KeyCode::Char('R')));
    assert!(matches!(
        refresh_cmds.as_slice(),
        [AppCommand::FetchBrowse {
            media_type: MediaType::Manga,
            force: true,
            ..
        }]
    ));
    state.apply_event(AppEvent::BrowseLoaded {
        epoch,
        request_seq: state.seasonals.request_seq,
        media_type: MediaType::Manga,
        season: cur_season,
        year: cur_year,
        fetch: BrowseFetch {
            bundle: BrowseBundle {
                trending: vec![
                    CatalogMedia {
                        average_score: Some(72),
                        popularity: Some(10_000),
                        ..sample_catalog_media(905, "Zulu Manga", MediaType::Manga)
                    },
                    CatalogMedia {
                        average_score: Some(95),
                        popularity: Some(50_000),
                        ..sample_catalog_media(906, "Alpha Manga", MediaType::Manga)
                    },
                ],
                this_season: vec![],
                next_season: vec![],
                popular: vec![],
                top_rated: vec![],
            },
            page_infos: crate::domain::BrowsePageInfos::default(),
        },
        rate_limit: RateLimitInfo::default(),
    });

    // Pressing 's' cycles sort (Score -> Popularity -> Title -> Rank) cleanly.
    state.handle_key(key(KeyCode::Char('s')));
    assert_eq!(state.seasonals.sort, BrowseSort::Score);
    assert_eq!(state.selected_seasonal_item().unwrap().id, media_id(906));
    state.handle_key(key(KeyCode::Char('s')));
    assert_eq!(state.seasonals.sort, BrowseSort::Popularity);
    state.handle_key(key(KeyCode::Char('s')));
    assert_eq!(state.seasonals.sort, BrowseSort::Title);
    assert_eq!(state.selected_seasonal_item().unwrap().id, media_id(906));
    state.handle_key(key(KeyCode::Char('s')));
    assert_eq!(state.seasonals.sort, BrowseSort::Default);
    assert_eq!(state.selected_seasonal_item().unwrap().id, media_id(905));

    // Pressing 'd' activates Discover mode, hiding id=905 which is already in Manga Planning.
    state.handle_key(key(KeyCode::Char('d')));
    assert!(state.seasonals.hide_in_library);
    assert_eq!(state.seasonals.visible_indices, vec![1]);
    assert_eq!(state.selected_seasonal_item().unwrap().id, media_id(906));
    state.handle_key(key(KeyCode::Char('d')));
    assert!(!state.seasonals.hide_in_library);
    assert_eq!(state.seasonals.visible_indices, vec![0, 1]);
}

#[test]
fn search_add_modal_searches_adds_to_planning_guards_duplicates_and_respects_unloaded_manga() {
    let mut state = authenticated_state(sample_library());
    let epoch = state.session_epoch();

    // Open SearchAdd modal via 'A'.
    state.handle_key(key(KeyCode::Char('A')));
    assert_eq!(state.modal, ActiveModal::SearchAdd);
    assert_eq!(state.search_add.media_type, MediaType::Anime);

    // Typing triggers debounced search on Tick; pasting works too.
    let paste = state.handle_paste("Frie");
    assert!(paste.changed);
    assert_eq!(state.search_add.query, "Frie");
    state.search_add.debounce_deadline =
        Some(Instant::now().checked_sub(Duration::from_secs(1)).unwrap());
    let tick_cmds = state.apply_event(AppEvent::Tick);
    let seq1 = match tick_cmds.as_slice() {
        [
            AppCommand::SearchMedia {
                query,
                media_type,
                request_seq,
            },
        ] => {
            assert_eq!(query, "Frie");
            assert_eq!(*media_type, MediaType::Anime);
            *request_seq
        },
        other => panic!("expected debounced SearchMedia, got {other:?}"),
    };

    // Stale response with wrong seq is ignored.
    state.apply_event(AppEvent::MediaSearchLoaded {
        epoch,
        request_seq: seq1.wrapping_add(99),
        query: "Stale".to_owned(),
        media_type: MediaType::Anime,
        results: vec![sample_catalog_media(999, "Stale Show", MediaType::Anime)],
        rate_limit: RateLimitInfo::default(),
    });
    assert_eq!(state.search_add.results, []);

    // Matching response populates results: index 0 is already in Watching (id=1), index 1 is new (id=901).
    let existing_in_lib = sample_catalog_media(1, "Frieren", MediaType::Anime);
    let new_anime = sample_catalog_media(901, "Frieren Movie", MediaType::Anime);
    state.apply_event(AppEvent::MediaSearchLoaded {
        epoch,
        request_seq: seq1,
        query: "Frie".to_owned(),
        media_type: MediaType::Anime,
        results: vec![existing_in_lib, new_anime],
        rate_limit: RateLimitInfo::default(),
    });
    assert_eq!(state.search_add.results.len(), 2);

    // Pressing Enter opens MediaDetail for the selected result; Esc returns to SearchAdd.
    let detail_cmds = state.handle_key(key(KeyCode::Enter));
    assert_eq!(detail_cmds, []);
    assert_eq!(state.modal, ActiveModal::MediaDetail { scroll: 0 });
    assert_eq!(
        state.selected_detail_media().map(|m| m.id),
        Some(media_id(1))
    );
    state.handle_key(key(KeyCode::Esc));
    assert_eq!(state.modal, ActiveModal::SearchAdd);

    // Move down to new item, press Enter -> MediaDetail, then 'a' -> StatusPicker,
    // and Enter confirms adding to Planning.
    state.handle_key(key(KeyCode::Down));
    state.handle_key(key(KeyCode::Enter));
    assert_eq!(state.modal, ActiveModal::MediaDetail { scroll: 0 });
    state.handle_key(key(KeyCode::Char('a')));
    assert!(matches!(state.modal, ActiveModal::StatusPicker { .. }));
    let add_anime_cmds = state.handle_key(key(KeyCode::Enter));
    assert_eq!(state.modal, ActiveModal::None);
    assert_eq!(
        state.library_status_for(MediaType::Anime, media_id(901)),
        Some(LibraryStatus::Planning)
    );
    assert!(matches!(
        add_anime_cmds.as_slice(),
        [
            AppCommand::AddEntry {
                media_id: id,
                status: LibraryStatus::Planning,
                ..
            }
        ] if *id == media_id(901)
    ));

    // Re-open SearchAdd, enter a query; Tab switches SearchAdd to Manga and triggers search;
    // adding a Manga when Manga is unloaded must NOT save a partial Manga snapshot on EntrySaved!
    state.handle_key(key(KeyCode::Char('A')));
    assert_eq!(state.modal, ActiveModal::SearchAdd);
    state.handle_paste("Frie");
    let tab_cmds = state.handle_key(key(KeyCode::Tab));
    assert_eq!(state.search_add.media_type, MediaType::Manga);
    let seq2 = match tab_cmds.as_slice() {
        [
            AppCommand::SearchMedia {
                media_type: MediaType::Manga,
                request_seq,
                ..
            },
        ] => *request_seq,
        other => panic!("expected Manga SearchMedia, got {other:?}"),
    };
    let new_manga = sample_catalog_media(40001, "Berserk", MediaType::Manga);
    state.apply_event(AppEvent::MediaSearchLoaded {
        epoch,
        request_seq: seq2,
        query: "Frie".to_owned(),
        media_type: MediaType::Manga,
        results: vec![new_manga],
        rate_limit: RateLimitInfo::default(),
    });
    state.handle_key(key(KeyCode::Enter));
    assert_eq!(state.modal, ActiveModal::MediaDetail { scroll: 0 });
    let add_manga_cmds = state.handle_key(key(KeyCode::Char('p')));
    let manga_rollback = match add_manga_cmds.as_slice() {
        [
            AppCommand::AddEntry {
                media_id: id,
                status: LibraryStatus::Planning,
                rollback,
            },
        ] => {
            assert_eq!(*id, media_id(40001));
            rollback.clone()
        },
        other => panic!("expected Manga AddEntry, got {other:?}"),
    };
    assert_eq!(
        state.library_status_for(MediaType::Manga, media_id(40001)),
        Some(LibraryStatus::Planning)
    );

    let saved_cmds = state.apply_event(AppEvent::EntrySaved {
        epoch,
        media_id: media_id(40001),
        entry: LibraryEntry {
            id: Some(entry_id(777)),
            status: LibraryStatus::Planning,
            progress: 0,
            score: None,
        },
        rollback: manga_rollback,
        rate_limit: RateLimitInfo::default(),
    });
    assert!(
        saved_cmds.iter().all(|c| !matches!(
            c,
            AppCommand::SaveSnapshot {
                media_type: MediaType::Manga,
                ..
            }
        )),
        "unloaded Manga must never overwrite disk snapshot with a 1-item partial library"
    );

    // Re-open SearchAdd, enter "Frie" -> hits the LRU cache for Anime with zero API calls;
    // Tab to Manga also hits the LRU cache for "Frie", then Tab back to Anime hits it too.
    state.handle_key(key(KeyCode::Char('A')));
    state.handle_paste("Frie");
    let _ = state.handle_key(key(KeyCode::Tab));
    let cached_tab_cmds = state.handle_key(key(KeyCode::Tab));
    assert!(
        !cached_tab_cmds
            .iter()
            .any(|c| matches!(c, AppCommand::SearchMedia { .. })),
        "expected LRU cache hit with zero SearchMedia API calls, got {cached_tab_cmds:?}"
    );
    assert!(!state.search_add.loading);
    assert_eq!(state.search_add.results.len(), 2);

    // Switching to Manga after adding an unloaded Manga triggers FetchLibrary(Manga), not stale snapshot.
    state.handle_key(key(KeyCode::Esc));
    assert_eq!(state.modal, ActiveModal::None);
    let switch_cmds = state.handle_key(key(KeyCode::Char('m')));
    assert!(switch_cmds.contains(&AppCommand::FetchLibrary(MediaType::Manga)));
}

#[test]
fn browse_grid_clicks_card_beyond_24_and_prefetches_up_to_32() {
    let mut state = authenticated_state(sample_library());
    let epoch = state.session_epoch();
    state.handle_key(key(KeyCode::Char('b')));
    assert_eq!(state.page, AppPage::Seasonals);

    let items: Vec<CatalogMedia> = (0..32)
        .map(|i| {
            let mut m = sample_catalog_media(
                900 + i as u32,
                &format!("Grid Show {}", i + 1),
                MediaType::Anime,
            );
            m.cover_url = Some(format!("https://example.invalid/cover_{i}.jpg"));
            m
        })
        .collect();
    let req_seq = state.seasonals.request_seq;
    let cur_season = state.seasonals.season;
    let cur_year = state.seasonals.year;

    state.apply_event(AppEvent::BrowseLoaded {
        epoch,
        request_seq: req_seq,
        media_type: MediaType::Anime,
        season: cur_season,
        year: cur_year,
        fetch: BrowseFetch {
            bundle: BrowseBundle {
                trending: items,
                this_season: vec![],
                next_season: vec![],
                popular: vec![],
                top_rated: vec![],
            },
            page_infos: crate::domain::BrowsePageInfos::default(),
        },
        rate_limit: RateLimitInfo::default(),
    });

    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(200, 50)).unwrap();
    terminal.draw(|f| crate::ui::render(f, &mut state)).unwrap();
    assert_eq!(state.seasonals.grid_cols, 4);
    assert_eq!(state.seasonals.grid_visible_rows, 1);

    let (card3_rect, card3_idx) = state.layout.grid_cards[3].expect("slot 3 populated");
    assert_eq!(card3_idx, 3);

    let outcome = state.handle_mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: card3_rect.x + 1,
        row: card3_rect.y + 1,
        modifiers: KeyModifiers::NONE,
    });
    assert!(outcome.changed);
    assert_eq!(state.seasonals.selected, 3);

    match outcome.commands.as_slice() {
        [AppCommand::EnsureCovers(targets)] => {
            // Visible 4-card shelf + 4 lookahead cards = 8 prefetched covers.
            assert_eq!(targets.len(), 8);
        },
        other => panic!("expected EnsureCovers with 8 targets, got {other:?}"),
    }
}

#[test]
fn browse_true_grid_2d_navigation_prefetch_and_media_detail_modal() {
    let mut state = authenticated_state(sample_library());
    let epoch = state.session_epoch();
    state.handle_key(key(KeyCode::Char('b')));
    let req_seq = state.seasonals.request_seq;
    let items: Vec<CatalogMedia> = (1..=25)
        .map(|i| sample_catalog_media(1000 + i, &format!("Grid Item {i}"), MediaType::Anime))
        .collect();
    let cur_season = state.seasonals.season;
    let cur_year = state.seasonals.year;

    state.apply_event(AppEvent::BrowseLoaded {
        epoch,
        request_seq: req_seq,
        media_type: MediaType::Anime,
        season: cur_season,
        year: cur_year,
        fetch: BrowseFetch {
            bundle: BrowseBundle {
                trending: items,
                this_season: vec![],
                next_season: vec![],
                popular: vec![],
                top_rated: vec![],
            },
            page_infos: crate::domain::BrowsePageInfos::default(),
        },
        rate_limit: RateLimitInfo::default(),
    });

    // Cycle 't' into True Grid view -> immediately prefetches multi-row grid covers (>= 15).
    let grid_cmds = state.handle_key(key(KeyCode::Char('t')));
    assert_eq!(state.seasonals.view_mode, BrowseViewMode::Grid);
    match grid_cmds.as_slice() {
        [AppCommand::EnsureCovers(targets)] => {
            assert!(
                targets.len() >= 15,
                "expected multi-row Grid prefetch (>=15) on 't', got {}",
                targets.len()
            );
        },
        other => panic!("expected EnsureCovers on 't', got {other:?}"),
    }

    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(140, 45)).unwrap();
    terminal.draw(|f| crate::ui::render(f, &mut state)).unwrap();
    let cols = state.seasonals.grid_cols;
    let rows = state.seasonals.grid_visible_rows;
    assert!(cols >= 4, "expected >= 4 columns at 140x45, got {cols}");
    assert!(rows >= 2, "expected >= 2 rows at 140x45, got {rows}");

    // 2D navigation: Down moves by `cols`, Up moves back by `cols`.
    let down_cmds = state.handle_key(key(KeyCode::Down));
    assert_eq!(state.seasonals.selected, cols);
    assert_ne!(down_cmds, []);
    state.handle_key(key(KeyCode::Up));
    assert_eq!(state.seasonals.selected, 0);

    // Clicking an unselected card selects it; clicking the selected card opens MediaDetail.
    let (card2_rect, card2_idx) = state.layout.grid_cards[2].expect("slot 2 populated");
    let first_click = state.handle_mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: card2_rect.x + 1,
        row: card2_rect.y + 1,
        modifiers: KeyModifiers::NONE,
    });
    assert!(first_click.changed);
    assert_eq!(state.seasonals.selected, card2_idx);
    assert_eq!(state.modal, ActiveModal::None);

    let second_click = state.handle_mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: card2_rect.x + 1,
        row: card2_rect.y + 1,
        modifiers: KeyModifiers::NONE,
    });
    assert!(second_click.changed);
    assert_eq!(state.modal, ActiveModal::MediaDetail { scroll: 0 });

    // Scroll synopsis inside MediaDetail, then quick-add to Planning via 'p'.
    state.handle_key(key(KeyCode::Down));
    assert_eq!(state.modal, ActiveModal::MediaDetail { scroll: 1 });
    let plan_cmds = state.handle_key(key(KeyCode::Char('p')));
    assert_eq!(state.modal, ActiveModal::None);
    assert!(matches!(
        plan_cmds.as_slice(),
        [AppCommand::AddEntry {
            status: LibraryStatus::Planning,
            ..
        }]
    ));

    // Enter also opens MediaDetail in True Grid mode; Esc closes it.
    state.handle_key(key(KeyCode::Enter));
    assert_eq!(state.modal, ActiveModal::MediaDetail { scroll: 0 });
    state.handle_key(key(KeyCode::Esc));
    assert_eq!(state.modal, ActiveModal::None);

    // In True Grid mode, Tab/BackTab cycle sections and number keys 1..=5 do not switch sections.
    assert_eq!(state.seasonals.section, BrowseSection::Trending);
    state.handle_key(key(KeyCode::Char('2')));
    assert_eq!(state.seasonals.section, BrowseSection::Trending);
    state.handle_key(key(KeyCode::Tab));
    assert_eq!(state.seasonals.section, BrowseSection::ThisSeason);
    state.handle_key(key(KeyCode::BackTab));
    assert_eq!(state.seasonals.section, BrowseSection::Trending);
}

#[test]
fn intuitive_shortcuts_and_nvim_half_page_scroll_work_across_library_browse_and_modals() {
    let mut lists = HashMap::new();
    let many_items: Vec<AnimeItem> = (1..=25)
        .map(|i| {
            sample_item(
                i,
                &format!("Show {i}"),
                None,
                LibraryStatus::Watching,
                1,
                Some(12),
                None,
            )
        })
        .collect();
    lists.insert(LibraryStatus::Watching, many_items);
    let mut state = authenticated_state(LibraryCollection::from_lists(lists));
    let epoch = state.session_epoch();

    // Library: o opens AniList URL, y yanks/copies AniList URL.
    let open_cmds = state.handle_key(key(KeyCode::Char('o')));
    assert!(matches!(open_cmds.as_slice(), [AppCommand::OpenUrl(_)]));
    let copy_cmds = state.handle_key(key(KeyCode::Char('y')));
    assert!(matches!(copy_cmds.as_slice(), [AppCommand::CopyUrl(_)]));

    // Library: Ctrl+D / Ctrl+U half-page scroll (10 items) + g/G still work.
    state.handle_key(ctrl('d'));
    assert_eq!(state.table_selected, 10);
    state.handle_key(ctrl('d'));
    assert_eq!(state.table_selected, 20);
    state.handle_key(ctrl('u'));
    assert_eq!(state.table_selected, 10);
    state.handle_key(key(KeyCode::Char('g')));
    assert_eq!(state.table_selected, 0);

    // StatusPicker & SortPicker: G jumps to last option, g jumps to first option.
    state.handle_key(key(KeyCode::Char('a')));
    state.handle_key(key(KeyCode::Char('G')));
    assert_eq!(
        state.modal,
        ActiveModal::StatusPicker {
            selected: LibraryStatus::ALL.len()
        }
    );
    state.handle_key(key(KeyCode::Char('g')));
    assert_eq!(state.modal, ActiveModal::StatusPicker { selected: 0 });
    state.handle_key(key(KeyCode::Esc));

    state.handle_key(key(KeyCode::Char('s')));
    state.handle_key(key(KeyCode::Char('G')));
    assert_eq!(
        state.modal,
        ActiveModal::SortPicker {
            selected: SortField::ALL.len() - 1
        }
    );
    state.handle_key(key(KeyCode::Char('g')));
    assert_eq!(state.modal, ActiveModal::SortPicker { selected: 0 });
    state.handle_key(key(KeyCode::Esc));

    // 'b' opens Browse and toggles back to Library.
    let browse_cmds = state.handle_key(key(KeyCode::Char('b')));
    assert_eq!(state.page, AppPage::Seasonals);
    let req_seq = match browse_cmds.as_slice() {
        [AppCommand::FetchBrowse { request_seq, .. }] => *request_seq,
        other => panic!("expected FetchBrowse, got {other:?}"),
    };
    let catalog: Vec<CatalogMedia> = (1..=15)
        .map(|i| sample_catalog_media(i, &format!("Browse {i}"), MediaType::Anime))
        .collect();
    state.apply_event(AppEvent::BrowseLoaded {
        epoch,
        request_seq: req_seq,
        media_type: MediaType::Anime,
        season: state.seasonals.season,
        year: state.seasonals.year,
        fetch: BrowseFetch {
            bundle: BrowseBundle {
                trending: catalog,
                this_season: vec![],
                next_season: vec![],
                popular: vec![],
                top_rated: vec![],
            },
            page_infos: crate::domain::BrowsePageInfos::default(),
        },
        rate_limit: RateLimitInfo::default(),
    });

    // Browse: Ctrl+D / Ctrl+U scroll, 'd' toggles Discover, 'r' refreshes, 'o'/'y' open/copy, 'b' returns.
    state.handle_key(ctrl('d'));
    assert_eq!(state.seasonals.selected, 10);
    state.handle_key(ctrl('u'));
    assert_eq!(state.seasonals.selected, 0);

    state.handle_key(key(KeyCode::Char('d')));
    assert!(state.seasonals.hide_in_library);
    state.handle_key(key(KeyCode::Char('d')));
    assert!(!state.seasonals.hide_in_library);

    let b_open = state.handle_key(key(KeyCode::Char('o')));
    assert!(matches!(b_open.as_slice(), [AppCommand::OpenUrl(_)]));
    let b_copy = state.handle_key(key(KeyCode::Char('y')));
    assert!(matches!(b_copy.as_slice(), [AppCommand::CopyUrl(_)]));

    let refresh_cmds = state.handle_key(key(KeyCode::Char('r')));
    assert!(matches!(
        refresh_cmds.as_slice(),
        [AppCommand::FetchBrowse { force: true, .. }]
    ));

    state.handle_key(key(KeyCode::Char('b')));
    assert_eq!(state.page, AppPage::Library);
}

#[test]
fn declarative_config_startup_defaults_focus_skipping_and_live_reload() {
    use crate::config::{AppConfig, DetailsPlacement, SidebarPlacement};

    let mut cfg = AppConfig::default();
    cfg.library.default_media = MediaType::Manga;
    cfg.library.default_status = LibraryStatus::Planning;
    cfg.browse.default_view = BrowseViewMode::List;
    cfg.browse.default_section = BrowseSection::ThisSeason;
    cfg.browse.hide_in_library = true;
    cfg.layout.sidebar = SidebarPlacement::Hidden;
    cfg.layout.details_position = DetailsPlacement::Hidden;

    let auth = AuthSession {
        access_token: Some("tok".to_owned()),
        client_id: None,
        username: Some("nkaet".to_owned()),
    };
    let mut state = AppState::from_config(cfg, auth);
    assert_eq!(state.media_type, MediaType::Manga);
    assert_eq!(state.active_status, LibraryStatus::Planning);
    assert_eq!(state.sidebar_index, LibraryStatus::Planning.index());
    assert_eq!(state.seasonals.media_type, MediaType::Manga);
    assert_eq!(state.seasonals.view_mode, BrowseViewMode::List);
    // Manga does not support seasonal sections, so ThisSeason normalizes to Trending.
    assert_eq!(state.seasonals.section, BrowseSection::Trending);
    assert!(state.seasonals.hide_in_library);

    // Both Sidebar and Details are hidden -> Tab / h / l / Enter stay on Table.
    assert_eq!(state.focus, FocusPane::Table);
    state.handle_key(key(KeyCode::Tab));
    assert_eq!(state.focus, FocusPane::Table);
    state.handle_key(key(KeyCode::Char('h')));
    assert_eq!(state.focus, FocusPane::Table);
    state.handle_key(key(KeyCode::Enter));
    assert_eq!(state.focus, FocusPane::Table);

    // Help modal 'r' triggers ConfigReloaded command and updates palette + toast.
    state.handle_key(key(KeyCode::Char('?')));
    assert_eq!(state.modal, ActiveModal::Help);
    let reload_cmds = state.handle_key(key(KeyCode::Char('r')));
    assert_eq!(reload_cmds, vec![AppCommand::ReloadConfig]);

    let reloaded_cfg = AppConfig {
        theme: "nord".to_owned(),
        ..AppConfig::default()
    };
    state.apply_event(AppEvent::ConfigReloaded {
        config: reloaded_cfg,
        warnings: Vec::new(),
    });
    assert_eq!(state.theme_name(), "nord");
    assert_eq!(state.palette, ThemePalette::from_name("nord"));
    assert_eq!(
        state.active_toast().map(|t| (t.message.as_str(), t.level)),
        Some(("Reloaded config.toml", ToastLevel::Success))
    );

    // Reloading with warnings shows a Warning toast.
    state.apply_event(AppEvent::ConfigReloaded {
        config: AppConfig::default(),
        warnings: vec!["ui.background: invalid color 'nope'".to_owned()],
    });
    let toast = state.active_toast().expect("warning toast");
    assert_eq!(toast.level, ToastLevel::Warning);
    assert!(toast.message.contains("invalid color"));
}

#[test]
fn custom_keymap_overrides_library_and_browse_bindings() {
    use crate::config::{AppConfig, KeyBinding};

    let mut cfg = AppConfig::default();
    cfg.keys.quit = vec![KeyBinding::char('x')];
    cfg.keys.toggle_browse = vec![KeyBinding::char('B')];
    cfg.keys.move_down = vec![KeyBinding::char('z')];
    cfg.keys.browse_discover = vec![KeyBinding::char('D')];

    let auth = AuthSession {
        access_token: Some("tok".to_owned()),
        client_id: None,
        username: Some("nkaet".to_owned()),
    };
    let mut state = AppState::from_config(cfg, auth);
    let epoch = state.session_epoch();
    state.apply_event(AppEvent::LibraryLoaded {
        epoch,
        media_type: MediaType::Anime,
        library: sample_library(),
        rate_limit: RateLimitInfo::default(),
    });

    // Old 'q' no longer quits; custom 'x' and global Ctrl+C safety net both quit.
    assert_eq!(state.handle_key(key(KeyCode::Char('q'))), []);
    assert_eq!(
        state.handle_key(key(KeyCode::Char('x'))),
        vec![AppCommand::Quit]
    );
    assert_eq!(state.handle_key(ctrl('c')), vec![AppCommand::Quit]);

    // Custom 'z' moves down in the library table.
    assert_eq!(state.table_selected, 0);
    state.handle_key(key(KeyCode::Char('z')));
    assert_eq!(state.table_selected, 1);

    // Custom 'B' opens Browse, custom 'D' toggles Discover (old 'd' ignored), 'B' returns.
    state.handle_key(key(KeyCode::Char('B')));
    assert_eq!(state.page, AppPage::Seasonals);
    state.handle_key(key(KeyCode::Char('d')));
    assert!(!state.seasonals.hide_in_library);
    state.handle_key(key(KeyCode::Char('D')));
    assert!(state.seasonals.hide_in_library);
    state.handle_key(key(KeyCode::Char('B')));
    assert_eq!(state.page, AppPage::Library);
}

#[test]
fn non_latin_layout_shortcuts_and_raw_text_input() {
    use crate::config::AppConfig;

    let auth = AuthSession {
        access_token: Some("tok".to_owned()),
        client_id: None,
        username: Some("nkaet".to_owned()),
    };
    let mut state = AppState::from_config(AppConfig::default(), auth);
    let epoch = state.session_epoch();
    state.apply_event(AppEvent::LibraryLoaded {
        epoch,
        media_type: MediaType::Anime,
        library: sample_library(),
        rate_limit: RateLimitInfo::default(),
    });

    // Cyrillic ЙЦУКЕН physical keys for j ('о'), k ('л'), h ('р'), l ('д').
    assert_eq!(state.focus, FocusPane::Table);
    assert_eq!(state.table_selected, 0);
    state.handle_key(key(KeyCode::Char('о'))); // j
    assert_eq!(state.table_selected, 1);
    state.handle_key(key(KeyCode::Char('л'))); // k
    assert_eq!(state.table_selected, 0);
    state.handle_key(key(KeyCode::Char('р'))); // h -> previous pane (Details)
    assert_eq!(state.focus, FocusPane::Details);
    state.handle_key(key(KeyCode::Char('д'))); // l -> next pane (Table)
    assert_eq!(state.focus, FocusPane::Table);

    // Cyrillic 'й' (q) quits, and Ctrl+'с' (Ctrl+c) quits.
    assert_eq!(
        state.handle_key(key(KeyCode::Char('й'))),
        vec![AppCommand::Quit]
    );
    assert_eq!(state.handle_key(ctrl('с')), vec![AppCommand::Quit]);

    // Typing in filter mode preserves raw Cyrillic text instead of remapping to QWERTY.
    state.handle_key(key(KeyCode::Char('/')));
    assert!(state.filter_active);
    state.handle_key(key(KeyCode::Char('п')));
    state.handle_key(key(KeyCode::Char('р')));
    assert_eq!(state.filter_query, "пр");
}

#[test]
fn osc11_and_osc111_formatting_supports_plain_and_tmux_passthrough() {
    assert_eq!(
        runtime::format_osc11_set([0x1a, 0x1b, 0x26], false),
        "\x1b]11;rgb:1a/1b/26\x1b\\"
    );
    assert_eq!(runtime::format_osc111_reset(false), "\x1b]111\x1b\\");

    assert_eq!(
        runtime::format_osc11_set([0x1a, 0x1b, 0x26], true),
        "\x1bPtmux;\x1b\x1b]11;rgb:1a/1b/26\x1b\x1b\\\x1b\\"
    );
    assert_eq!(
        runtime::format_osc111_reset(true),
        "\x1bPtmux;\x1b\x1b]111\x1b\x1b\\\x1b\\"
    );
}

#[test]
fn help_modal_b_cycles_terminal_tint_and_persists_config() {
    use crate::config::{AppConfig, TerminalTintMode};

    let auth = AuthSession {
        access_token: Some("tok".to_owned()),
        client_id: None,
        username: Some("nkaet".to_owned()),
    };
    let mut state = AppState::from_config(AppConfig::default(), auth);
    assert_eq!(state.config().terminal_tint, TerminalTintMode::Off);
    assert_eq!(state.desired_terminal_tint_rgb(), None);

    state.handle_key(key(KeyCode::Char('?')));
    assert_eq!(state.modal, ActiveModal::Help);

    // Without transparent background, 'b' does not enable terminal tint.
    let cmds = state.handle_key(key(KeyCode::Char('b')));
    assert_eq!(cmds, []);
    assert_eq!(state.config().terminal_tint, TerminalTintMode::Off);
    assert_eq!(state.desired_terminal_tint_rgb(), None);

    // Turn transparent background on, then cycle terminal tint Off -> Theme -> Cover -> Off.
    let _ = state.handle_key(key(KeyCode::Char('T')));
    assert_eq!(state.palette.background, ratatui::style::Color::Reset);

    let cmds = state.handle_key(key(KeyCode::Char('b')));
    assert_eq!(state.config().terminal_tint, TerminalTintMode::Theme);
    assert!(state.desired_terminal_tint_rgb().is_some());
    assert!(matches!(cmds.as_slice(), [AppCommand::SaveAppConfig(_)]));

    let cmds = state.handle_key(key(KeyCode::Char('b')));
    assert_eq!(state.config().terminal_tint, TerminalTintMode::Cover);
    assert!(matches!(cmds.as_slice(), [AppCommand::SaveAppConfig(_)]));

    // Turning transparent background back off resets terminal tint to Off.
    let _ = state.handle_key(key(KeyCode::Char('T')));
    assert_eq!(state.config().terminal_tint, TerminalTintMode::Off);
    assert_eq!(state.desired_terminal_tint_rgb(), None);

    let _ = state.handle_key(key(KeyCode::Char('T')));
    let _ = state.handle_key(key(KeyCode::Char('b')));
    let _ = state.handle_key(key(KeyCode::Char('b')));
    let cmds = state.handle_key(key(KeyCode::Char('b')));
    assert_eq!(state.config().terminal_tint, TerminalTintMode::Off);
    assert_eq!(state.desired_terminal_tint_rgb(), None);
    assert!(matches!(cmds.as_slice(), [AppCommand::SaveAppConfig(_)]));
}

#[test]
fn help_modal_t_toggles_transparent_background_except_on_terminal_theme() {
    use ratatui::style::Color;

    use crate::config::AppConfig;

    let auth = AuthSession {
        access_token: Some("tok".to_owned()),
        client_id: None,
        username: Some("nkaet".to_owned()),
    };
    let mut state = AppState::from_config(AppConfig::default(), auth.clone());
    let themed_bg = state.palette.background;
    assert_ne!(themed_bg, Color::Reset);
    assert_eq!(state.config().colors.background, None);

    state.handle_key(key(KeyCode::Char('?')));
    assert_eq!(state.modal, ActiveModal::Help);

    let cmds = state.handle_key(key(KeyCode::Char('T')));
    assert_eq!(state.config().colors.background, Some(Color::Reset));
    assert_eq!(state.palette.background, Color::Reset);
    assert!(matches!(
        cmds.as_slice(),
        [AppCommand::SaveAppConfig(cfg)] if cfg.colors.background == Some(Color::Reset)
    ));
    assert_eq!(
        state.active_toast().map(|t| t.message.as_str()),
        Some("Transparent background: On")
    );

    let cmds = state.handle_key(key(KeyCode::Char('T')));
    assert_eq!(state.config().colors.background, None);
    assert_eq!(state.palette.background, themed_bg);
    assert!(matches!(cmds.as_slice(), [AppCommand::SaveAppConfig(_)]));

    let cfg = AppConfig {
        theme: "terminal".to_owned(),
        ..AppConfig::default()
    };
    let mut term_state = AppState::from_config(cfg, auth);
    assert_eq!(term_state.palette.background, Color::Reset);
    term_state.handle_key(key(KeyCode::Char('?')));
    let cmds = term_state.handle_key(key(KeyCode::Char('T')));
    assert_eq!(cmds, []);
    assert_eq!(term_state.config().colors.background, None);
    assert_eq!(term_state.palette.background, Color::Reset);
}

#[test]
fn browse_manga_pagination_works_regardless_of_previous_anime_season() {
    use crate::domain::{BrowsePage, BrowsePageInfo, BrowsePageInfos};

    let mut state = authenticated_state(sample_library());
    state.handle_key(key(KeyCode::Char('b')));
    // Switch to NextSeason in Anime so seasonals.season/year differs from current season.
    state.handle_key(key(KeyCode::Char('3')));
    let prev_season = state.seasonals.season;
    let prev_year = state.seasonals.year;

    // Switch to Manga ('m') and receive Manga BrowseLoaded with has_next_page = true.
    let cmds = state.handle_key(key(KeyCode::Char('m')));
    let request_seq = cmds
        .iter()
        .find_map(|c| match c {
            AppCommand::FetchBrowse { request_seq, .. } => Some(*request_seq),
            _ => None,
        })
        .expect("FetchBrowse(Manga)");

    let manga_p1 = sample_catalog_media(501, "Manga Page 1", MediaType::Manga);
    let manga_p2 = sample_catalog_media(502, "Manga Page 2", MediaType::Manga);
    state.apply_event(AppEvent::BrowseLoaded {
        epoch: state.session_epoch(),
        request_seq,
        media_type: MediaType::Manga,
        season: AnimeSeason::Winter,
        year: 2020,
        fetch: BrowseFetch {
            bundle: BrowseBundle {
                trending: vec![manga_p1],
                this_season: vec![],
                next_season: vec![],
                popular: vec![],
                top_rated: vec![],
            },
            page_infos: BrowsePageInfos {
                trending: BrowsePageInfo {
                    current_page: 1,
                    last_page: Some(200),
                    total: Some(5000),
                    has_next_page: true,
                },
                ..BrowsePageInfos::default()
            },
        },
        rate_limit: RateLimitInfo::default(),
    });
    assert!(state.seasonals.page_info.next_page().is_some());

    // Pressing '>' fetches page 2 for Manga even though seasonals.season/year was prev_season/prev_year.
    let next_cmds = state.handle_key(key(KeyCode::Char('>')));
    let page_seq = match next_cmds.as_slice() {
        [
            AppCommand::FetchBrowsePage {
                media_type: MediaType::Manga,
                section: BrowseSection::Trending,
                page: 2,
                request_seq,
                ..
            },
        ] => *request_seq,
        other => panic!("expected FetchBrowsePage(Manga, 2), got {other:?}"),
    };

    state.apply_event(AppEvent::BrowsePageLoaded {
        epoch: state.session_epoch(),
        request_seq: page_seq,
        media_type: MediaType::Manga,
        section: BrowseSection::Trending,
        season: prev_season,
        year: prev_year,
        page: BrowsePage {
            items: vec![manga_p2],
            info: BrowsePageInfo {
                current_page: 2,
                last_page: Some(200),
                total: Some(5000),
                has_next_page: false,
            },
        },
        rate_limit: RateLimitInfo::default(),
    });
    assert_eq!(state.seasonals.page, 2);
    assert_eq!(state.seasonals.current_items()[0].title, "Manga Page 2");

    // Pressing '<' returns to cached Manga Page 1 with zero API calls.
    let prev_cmds = state.handle_key(key(KeyCode::Char('<')));
    assert!(
        !prev_cmds
            .iter()
            .any(|c| matches!(c, AppCommand::FetchBrowsePage { .. }))
    );
    assert_eq!(state.seasonals.page, 1);
    assert_eq!(state.seasonals.current_items()[0].title, "Manga Page 1");
}

#[test]
fn search_add_supports_cursor_navigation_and_inline_editing() {
    let mut state = authenticated_state(sample_library());
    state.handle_key(key(KeyCode::Char('A')));
    assert_eq!(state.modal, ActiveModal::SearchAdd);

    // Type "frren", move Left twice, insert 'i', Delete 'r', End, Backspace/Ctrl+W/Ctrl+U.
    for ch in ['f', 'r', 'r', 'e', 'n'] {
        state.handle_key(key(KeyCode::Char(ch)));
    }
    assert_eq!(state.search_add.query, "frren");
    assert_eq!(state.search_add.cursor, 5);

    state.handle_key(key(KeyCode::Left));
    state.handle_key(key(KeyCode::Left));
    assert_eq!(state.search_add.cursor, 3);
    state.handle_key(key(KeyCode::Left));
    state.handle_key(key(KeyCode::Char('i')));
    assert_eq!(state.search_add.query, "friren");
    assert_eq!(state.search_add.cursor, 3);

    state.handle_key(key(KeyCode::Home));
    assert_eq!(state.search_add.cursor, 0);
    state.handle_key(key(KeyCode::Right));
    state.handle_key(key(KeyCode::Delete));
    assert_eq!(state.search_add.query, "firen");

    state.handle_key(key(KeyCode::End));
    assert_eq!(state.search_add.cursor, 5);
    state.handle_key(key(KeyCode::Char(' ')));
    state.handle_key(key(KeyCode::Char('x')));
    state.handle_key(ctrl('w'));
    assert_eq!(state.search_add.query, "firen ");

    state.handle_key(ctrl('a'));
    assert_eq!(state.search_add.cursor, 0);
    state.handle_key(ctrl('e'));
    assert_eq!(state.search_add.cursor, 6);
    state.handle_key(key(KeyCode::Left));
    state.handle_key(ctrl('k'));
    assert_eq!(state.search_add.query, "firen");

    state.handle_key(ctrl('u'));
    assert_eq!(state.search_add.query, "");
    assert_eq!(state.search_add.cursor, 0);
}
