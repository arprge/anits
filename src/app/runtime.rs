//! Async event loop, command executor, synchronized crossterm backend, and clipboard helpers.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crossterm::event::{Event as CrosstermEvent, EventStream, KeyEventKind};
use crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};
use futures_core::Stream;
use ratatui::Terminal;
use ratatui::backend::{Backend, ClearType, CrosstermBackend, WindowSize};
use ratatui::buffer::Cell;
use ratatui::layout::{Position, Size};
use ratatui_image::picker::Picker;
use tokio::sync::mpsc;

use crate::api::{AnilistClient, AnilistError, AnilistNotification};
use crate::cache::{
    CoverLoaded, CoverLoader, cover_filename, load_library_snapshot_for,
    peek_snapshot_freshness_for, prune_cover_cache, remove_library_snapshot,
    save_library_snapshot_for,
};
use crate::config::{
    AppConfig, AuthSession, NotificationsConfig, cache_dir, load_app_config_with_warnings,
    save_app_config, save_auth_session,
};
use crate::current_unix_secs;
use crate::domain::{
    BrowseFetch, LibraryCollection, LibraryStatus, MediaId, MediaType, ScoreUpdate,
};
use crate::notify::{
    NotificationMessage, NotificationState, collapse_batch, collect_local_airing_notifications,
    dispatch_notification, load_notification_state, next_airing_deadline,
    process_anilist_notifications, save_notification_state,
};

use super::{
    AppCommand, AppEvent, AppState, DEFAULT_COVER_AREA, PROGRESS_DEBOUNCE, PendingRollback,
    QUIT_FLUSH_PACE_DELAY, QUIT_FLUSH_TIMEOUT, STARTUP_SNAPSHOT_FRESHNESS_SECS, ToastLevel,
};

static TERMINAL_BG_TINT_ACTIVE: AtomicBool = AtomicBool::new(false);

#[must_use]
pub(crate) fn format_osc11_set(rgb: [u8; 3], in_tmux: bool) -> String {
    let [r, g, b] = rgb;
    let seq = format!("\x1b]11;rgb:{r:02x}/{g:02x}/{b:02x}\x1b\\");
    if in_tmux {
        crate::notify::wrap_tmux_passthrough(&seq)
    } else {
        seq
    }
}

#[must_use]
pub(crate) fn format_osc111_reset(in_tmux: bool) -> String {
    let seq = "\x1b]111\x1b\\";
    if in_tmux {
        crate::notify::wrap_tmux_passthrough(seq)
    } else {
        seq.to_owned()
    }
}

/// Resets the terminal's default background color via `OSC 111` if `anits`
/// emitted `OSC 11` during this session. Idempotent and safe from panic hooks.
pub fn reset_terminal_background_if_active() {
    if TERMINAL_BG_TINT_ACTIVE.swap(false, Ordering::AcqRel) {
        let seq = format_osc111_reset(std::env::var_os("TMUX").is_some());
        let mut stdout = io::stdout().lock();
        let _ = stdout.write_all(seq.as_bytes());
        let _ = stdout.flush();
    }
}

struct TerminalTintController {
    last_rgb: Option<[u8; 3]>,
}

impl TerminalTintController {
    fn sync_before_draw(&mut self, target: Option<[u8; 3]>) {
        let Some(rgb) = target else {
            return;
        };
        if self.last_rgb == Some(rgb) || !io::stdout().is_terminal() {
            return;
        }
        let seq = format_osc11_set(rgb, std::env::var_os("TMUX").is_some());
        let mut stdout = io::stdout().lock();
        if stdout.write_all(seq.as_bytes()).is_ok() && stdout.flush().is_ok() {
            TERMINAL_BG_TINT_ACTIVE.store(true, Ordering::Release);
            self.last_rgb = Some(rgb);
        }
    }

    fn sync_after_draw(&mut self, target: Option<[u8; 3]>) {
        if target.is_none() && self.last_rgb.is_some() {
            reset_terminal_background_if_active();
            self.last_rgb = None;
        }
    }
}

pub(super) enum PersistOp {
    SaveSnapshot {
        username: String,
        media_type: MediaType,
        library: LibraryCollection,
        prune_covers: bool,
    },
    RemoveSnapshot {
        username: String,
    },
    SaveAuthSession(AuthSession),
    SaveAppConfig(AppConfig),
    SaveNotificationState(NotificationState),
}

pub(super) fn pop_next_persist_op(queue: &mut VecDeque<PersistOp>) -> Option<PersistOp> {
    while let Some(op) = queue.pop_front() {
        if let PersistOp::SaveSnapshot {
            ref username,
            media_type,
            prune_covers,
            ..
        } = op
        {
            let mut superseded = false;
            for queued in queue.iter_mut() {
                match queued {
                    PersistOp::RemoveSnapshot { username: rem_user }
                        if rem_user.eq_ignore_ascii_case(username) =>
                    {
                        break;
                    },
                    PersistOp::SaveSnapshot {
                        username: next_user,
                        media_type: next_media_type,
                        prune_covers: next_prune,
                        ..
                    } if next_user.eq_ignore_ascii_case(username)
                        && *next_media_type == media_type =>
                    {
                        *next_prune |= prune_covers;
                        superseded = true;
                        break;
                    },
                    _ => {},
                }
            }
            if superseded {
                continue;
            }
        }
        return Some(op);
    }
    None
}

struct PendingProgress {
    epoch: u64,
    progress: u32,
    rollback: PendingRollback,
    deadline: tokio::time::Instant,
}

struct RuntimeContext {
    client: AnilistClient,
    cover_loader: CoverLoader,
    cache_dir: PathBuf,
    app_tx: mpsc::UnboundedSender<AppEvent>,
    cover_tx: mpsc::UnboundedSender<CoverLoaded>,
    notif_tx: mpsc::UnboundedSender<Option<Vec<AnilistNotification>>>,
    persist_tx: Option<mpsc::UnboundedSender<PersistOp>>,
    pending_progress: HashMap<MediaId, PendingProgress>,
    in_flight_seasonals: Option<tokio::task::AbortHandle>,
    in_flight_search: Option<tokio::task::AbortHandle>,
    notif_state: NotificationState,
    next_local_notif_check_unix: u64,
    next_anilist_poll_unix: u64,
    notif_poll_in_flight: bool,
}

/// Crossterm backend wrapper that frames each render/clear cycle with DEC Mode 2026
/// synchronized update sequences (`BeginSynchronizedUpdate` / `EndSynchronizedUpdate`).
pub struct SyncCrosstermBackend<W: std::io::Write> {
    inner: CrosstermBackend<W>,
    in_sync: bool,
}

impl<W: std::io::Write> SyncCrosstermBackend<W> {
    #[must_use]
    pub fn new(writer: W) -> Self {
        Self {
            inner: CrosstermBackend::new(writer),
            in_sync: false,
        }
    }

    fn begin_sync(&mut self) -> std::io::Result<()> {
        if !self.in_sync {
            crossterm::queue!(&mut self.inner, BeginSynchronizedUpdate)?;
            self.in_sync = true;
        }
        Ok(())
    }

    fn end_sync_if_active(&mut self) -> std::io::Result<()> {
        if self.in_sync {
            self.in_sync = false;
            let q_res = crossterm::queue!(&mut self.inner, EndSynchronizedUpdate);
            let f_res = Backend::flush(&mut self.inner);
            return q_res.and(f_res);
        }
        Ok(())
    }
}

impl<W: std::io::Write> std::io::Write for SyncCrosstermBackend<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        std::io::Write::write(&mut self.inner, buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        std::io::Write::flush(&mut self.inner)
    }
}

impl<W: std::io::Write> Backend for SyncCrosstermBackend<W> {
    type Error = std::io::Error;

    fn draw<'a, I>(&mut self, content: I) -> Result<(), Self::Error>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        self.begin_sync()?;
        if let Err(err) = self.inner.draw(content) {
            let _ = self.end_sync_if_active();
            return Err(err);
        }
        Ok(())
    }

    fn hide_cursor(&mut self) -> Result<(), Self::Error> {
        let res = self.inner.hide_cursor();
        if res.is_err() {
            let _ = self.end_sync_if_active();
        }
        res
    }

    fn show_cursor(&mut self) -> Result<(), Self::Error> {
        let res = self.inner.show_cursor();
        if res.is_err() {
            let _ = self.end_sync_if_active();
        }
        res
    }

    fn get_cursor_position(&mut self) -> Result<Position, Self::Error> {
        self.inner.get_cursor_position()
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> Result<(), Self::Error> {
        let res = self.inner.set_cursor_position(position);
        if res.is_err() {
            let _ = self.end_sync_if_active();
        }
        res
    }

    fn clear(&mut self) -> Result<(), Self::Error> {
        self.begin_sync()?;
        if let Err(err) = self.inner.clear() {
            let _ = self.end_sync_if_active();
            return Err(err);
        }
        Ok(())
    }

    fn clear_region(&mut self, clear_type: ClearType) -> Result<(), Self::Error> {
        self.inner.clear_region(clear_type)
    }

    fn size(&self) -> Result<Size, Self::Error> {
        self.inner.size()
    }

    fn window_size(&mut self) -> Result<WindowSize, Self::Error> {
        self.inner.window_size()
    }

    fn flush(&mut self) -> Result<(), Self::Error> {
        if self.in_sync {
            self.in_sync = false;
            let q_res = crossterm::queue!(&mut self.inner, EndSynchronizedUpdate);
            let f_res = Backend::flush(&mut self.inner);
            return q_res.and(f_res);
        }
        Backend::flush(&mut self.inner)
    }
}

impl<W: std::io::Write> Drop for SyncCrosstermBackend<W> {
    fn drop(&mut self) {
        let _ = self.end_sync_if_active();
    }
}

pub async fn run_app<B: Backend>(
    terminal: &mut Terminal<B>,
    app_config: AppConfig,
    auth: AuthSession,
    client: AnilistClient,
    picker: Picker,
) -> io::Result<()> {
    run_app_with_warnings(terminal, app_config, Vec::new(), auth, client, picker).await
}

pub async fn run_app_with_warnings<B: Backend>(
    terminal: &mut Terminal<B>,
    app_config: AppConfig,
    startup_warnings: Vec<String>,
    auth: AuthSession,
    client: AnilistClient,
    picker: Picker,
) -> io::Result<()> {
    let mut state = AppState::from_config(app_config, auth.clone());
    state.apply_startup_config_warnings(&startup_warnings);

    let resolved_cache_dir = cache_dir().unwrap_or_else(|_| std::env::temp_dir().join("anits"));
    let cover_loader = CoverLoader::with_shared_http(
        client.shared_http(),
        resolved_cache_dir.join("covers"),
        picker,
    );

    let (app_tx, mut app_rx) = mpsc::unbounded_channel::<AppEvent>();
    let (cover_tx, mut cover_rx) = mpsc::unbounded_channel::<CoverLoaded>();
    let (notif_tx, mut notif_rx) = mpsc::unbounded_channel::<Option<Vec<AnilistNotification>>>();
    let (persist_tx, mut persist_rx) = mpsc::unbounded_channel::<PersistOp>();

    let persist_cache_dir = resolved_cache_dir.clone();
    let persist_app_tx = app_tx.clone();
    let persist_handle = tokio::spawn(async move {
        let mut queue = VecDeque::new();
        loop {
            if queue.is_empty() {
                let Some(op) = persist_rx.recv().await else {
                    break;
                };
                queue.push_back(op);
            }
            while let Ok(op) = persist_rx.try_recv() {
                queue.push_back(op);
            }
            let Some(op) = pop_next_persist_op(&mut queue) else {
                continue;
            };
            match op {
                PersistOp::SaveSnapshot {
                    username,
                    media_type,
                    library,
                    prune_covers,
                } => {
                    let active_covers = if prune_covers {
                        Some(
                            LibraryStatus::ALL
                                .into_iter()
                                .flat_map(|status| library.items_for(status))
                                .filter_map(|item| {
                                    item.cover_url
                                        .as_deref()
                                        .map(|url| cover_filename(item.id, url))
                                })
                                .collect::<HashSet<String>>(),
                        )
                    } else {
                        None
                    };
                    let _ = save_library_snapshot_for(
                        persist_cache_dir.clone(),
                        username,
                        media_type,
                        library,
                    )
                    .await;
                    if let Some(active_covers) = active_covers {
                        prune_cover_cache(&persist_cache_dir.join("covers"), &active_covers).await;
                    }
                },
                PersistOp::RemoveSnapshot { username } => {
                    let dir = persist_cache_dir.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        remove_library_snapshot(&dir, &username);
                    })
                    .await;
                },
                PersistOp::SaveAuthSession(session) => {
                    let res =
                        tokio::task::spawn_blocking(move || save_auth_session(&session)).await;
                    report_persist_result(&persist_app_tx, "auth session", "Auth", res);
                },
                PersistOp::SaveAppConfig(cfg) => {
                    let res = tokio::task::spawn_blocking(move || save_app_config(&cfg)).await;
                    report_persist_result(&persist_app_tx, "config", "Config", res);
                },
                PersistOp::SaveNotificationState(notif_state) => {
                    let dir = persist_cache_dir.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        let _ = save_notification_state(&dir, &notif_state);
                    })
                    .await;
                },
            }
        }
    });

    let notif_state = load_notification_state(&resolved_cache_dir);
    let mut ctx = RuntimeContext {
        client,
        cover_loader,
        cache_dir: resolved_cache_dir.clone(),
        app_tx,
        cover_tx,
        notif_tx,
        persist_tx: Some(persist_tx),
        pending_progress: HashMap::new(),
        in_flight_seasonals: None,
        in_flight_search: None,
        notif_state,
        next_local_notif_check_unix: 0,
        next_anilist_poll_unix: 0,
        notif_poll_in_flight: false,
    };

    if auth.is_authenticated()
        && let Some(username) = state.username.clone()
    {
        let snap_dir = resolved_cache_dir;
        let snap_epoch = state.session_epoch;
        let initial_media = state.media_type;
        let mut snapshot_is_fresh = false;
        if let Ok(Some(snapshot)) = tokio::task::spawn_blocking(move || {
            load_library_snapshot_for(&snap_dir, &username, initial_media)
        })
        .await
        {
            snapshot_is_fresh =
                is_snapshot_fresh(snapshot.saved_at_unix, crate::current_unix_secs());
            let snap_cmds = state.apply_event(AppEvent::SnapshotLoaded {
                epoch: snap_epoch,
                media_type: initial_media,
                library: snapshot.library,
            });
            execute_commands(&mut state, &mut ctx, snap_cmds);
        }
        if !snapshot_is_fresh {
            state.syncing = true;
            execute_commands(
                &mut state,
                &mut ctx,
                vec![AppCommand::FetchLibrary(initial_media)],
            );
        }
    }

    let mut event_stream = EventStream::new();
    let mut tick = tokio::time::interval(Duration::from_millis(120));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    let mut terminal_tint = TerminalTintController { last_rgb: None };
    let mut needs_redraw = true;
    let mut should_quit = false;

    loop {
        if needs_redraw {
            let target_tint = state.desired_terminal_tint_rgb();
            terminal_tint.sync_before_draw(target_tint);
            draw_and_schedule_reencode(terminal, &mut state, &mut ctx)?;
            terminal_tint.sync_after_draw(target_tint);
            needs_redraw = false;
        }

        if should_quit {
            break;
        }

        tokio::select! {
            maybe_event = std::future::poll_fn(|cx| Pin::new(&mut event_stream).poll_next(cx)) => {
                match maybe_event {
                    Some(Ok(CrosstermEvent::Key(key))) if key.kind == KeyEventKind::Press => {
                        let cmds = state.handle_key(key);
                        if execute_commands(&mut state, &mut ctx, cmds) {
                            should_quit = true;
                        }
                        needs_redraw = true;
                    }
                    Some(Ok(CrosstermEvent::Mouse(mouse))) => {
                        let outcome = state.handle_mouse(mouse);
                        if execute_commands(&mut state, &mut ctx, outcome.commands) {
                            should_quit = true;
                        }
                        if outcome.changed {
                            needs_redraw = true;
                        }
                    }
                    Some(Ok(CrosstermEvent::Paste(text))) => {
                        let outcome = state.handle_paste(&text);
                        if execute_commands(&mut state, &mut ctx, outcome.commands) {
                            should_quit = true;
                        }
                        if outcome.changed {
                            needs_redraw = true;
                        }
                    }
                    Some(Ok(CrosstermEvent::Resize(_, _))) => {
                        needs_redraw = true;
                    }
                    Some(Ok(_)) => {}
                    Some(Err(_)) | None => {
                        should_quit = true;
                    }
                }
            }
            Some(event) = app_rx.recv() => {
                if matches!(
                    event,
                    AppEvent::LibraryLoaded { media_type: MediaType::Anime, .. }
                        | AppEvent::SnapshotLoaded { media_type: MediaType::Anime, .. }
                        | AppEvent::ConfigReloaded { .. }
                ) {
                    ctx.next_local_notif_check_unix = 0;
                }
                let cmds = state.apply_event(event);
                if execute_commands(&mut state, &mut ctx, cmds) {
                    should_quit = true;
                }
                needs_redraw = true;
            }
            Some(loaded) = cover_rx.recv() => {
                let media_id = loaded.media_id;
                let cmds = state.apply_event(AppEvent::CoverLoaded(loaded));
                if execute_commands(&mut state, &mut ctx, cmds) {
                    should_quit = true;
                }
                if state.visible_cover_ids.contains(&media_id) {
                    needs_redraw = true;
                }
            }
            Some(fetched_opt) = notif_rx.recv() => {
                ctx.notif_poll_in_flight = false;
                if let Some(fetched) = fetched_opt {
                    let msgs = process_anilist_notifications(&fetched, &mut ctx.notif_state);
                    ctx.notif_state.initialized = true;
                    persist_notification_state(&ctx);
                    dispatch_notifications_in_tui(msgs, state.app_config.notifications);
                }
            }
            _ = tick.tick() => {
                let had_toast = state.toast.is_some();
                let was_busy =
                    state.syncing || state.seasonals.loading || state.search_add.loading;
                let prev_airing_refresh = state.next_airing_refresh_at;
                let cmds = state.apply_event(AppEvent::Tick);
                if execute_commands(&mut state, &mut ctx, cmds) {
                    should_quit = true;
                }
                flush_expired_progress(&state, &mut ctx);
                maybe_check_notifications(&state, &mut ctx);
                if was_busy
                    || (had_toast && state.toast.is_none())
                    || state.next_airing_refresh_at != prev_airing_refresh
                {
                    needs_redraw = true;
                }
            }
        }
    }

    flush_all_progress_on_quit(&state, &mut ctx).await;
    ctx.persist_tx.take();
    let _ = tokio::time::timeout(Duration::from_secs(1), persist_handle).await;
    reset_terminal_background_if_active();
    Ok(())
}

fn draw_and_schedule_reencode<B: Backend>(
    terminal: &mut Terminal<B>,
    state: &mut AppState,
    ctx: &mut RuntimeContext,
) -> io::Result<()> {
    let prev_grid_shape = (state.seasonals.grid_cols, state.seasonals.grid_visible_rows);
    terminal
        .draw(|frame| {
            crate::ui::render(frame, state);
        })
        .map_err(|e| io::Error::other(e.to_string()))?;

    if state.page == super::AppPage::Seasonals
        && (state.seasonals.grid_cols, state.seasonals.grid_visible_rows) != prev_grid_shape
    {
        let area = if state.last_cover_area.width > 0 && state.last_cover_area.height > 0 {
            state.last_cover_area
        } else {
            super::DEFAULT_COVER_AREA
        };
        for cmd in state.ensure_seasonal_covers_commands() {
            if let AppCommand::EnsureCovers(targets) = cmd {
                for (media_id, url) in targets {
                    if state.cover_cache.get_mut(media_id).is_none()
                        && state.cover_cache.try_mark_in_flight(media_id)
                    {
                        ctx.cover_loader
                            .request_cover(media_id, url, area, ctx.cover_tx.clone());
                    }
                }
            }
        }
    }

    for (media_id, area) in state.pending_reencodes.drain(..) {
        if area.width == 0 || area.height == 0 {
            continue;
        }
        let prev_accent = state.cover_cache.get_accent(media_id);
        if let Some(proto) = state.cover_cache.take(media_id) {
            if state.cover_cache.try_mark_in_flight(media_id) {
                if let Some(rgb) = prev_accent {
                    state.pending_reencode_accents.insert(media_id, rgb);
                }
                CoverLoader::reencode_cover(media_id, proto, area, ctx.cover_tx.clone());
            } else {
                state
                    .cover_cache
                    .insert_with_accent(media_id, proto, prev_accent);
            }
        }
    }

    Ok(())
}

fn execute_commands(
    state: &mut AppState,
    ctx: &mut RuntimeContext,
    commands: Vec<AppCommand>,
) -> bool {
    let mut should_quit = false;
    let current_epoch = state.session_epoch;
    ctx.pending_progress.retain(|_, p| p.epoch == current_epoch);

    for cmd in commands {
        match cmd {
            AppCommand::Authenticate { client_id, token } => {
                ctx.client.reset_http_client();
                let client = ctx.client.clone();
                let app_tx = ctx.app_tx.clone();
                tokio::spawn(async move {
                    match client.fetch_viewer_name(&token).await {
                        Ok(username) => {
                            let _ = app_tx.send(AppEvent::AuthSucceeded {
                                client_id,
                                token,
                                username,
                                rate_limit: client.rate_limit_info(),
                            });
                        },
                        Err(err) => {
                            let _ = app_tx.send(AppEvent::AuthFailed {
                                error: format_anilist_error(&err),
                                rate_limit: client.rate_limit_info(),
                            });
                        },
                    }
                });
            },
            AppCommand::FetchLibrary(media_type) => {
                let Some(username) = state.username.clone() else {
                    state.syncing = false;
                    continue;
                };
                state.cover_cache.clear_failures();
                ctx.client.reset_http_client();
                let token = state.auth_session.access_token.clone();
                let client = ctx.client.clone();
                let app_tx = ctx.app_tx.clone();
                tokio::spawn(async move {
                    match client
                        .fetch_full_library_for(&username, token.as_deref(), media_type)
                        .await
                    {
                        Ok(library) => {
                            let _ = app_tx.send(AppEvent::LibraryLoaded {
                                epoch: current_epoch,
                                media_type,
                                library,
                                rate_limit: client.rate_limit_info(),
                            });
                        },
                        Err(err) => {
                            let _ = app_tx.send(AppEvent::LibraryLoadFailed {
                                epoch: current_epoch,
                                media_type,
                                is_auth_error: err.is_auth_error(),
                                error: format_anilist_error(&err),
                                rate_limit: client.rate_limit_info(),
                            });
                        },
                    }
                });
            },
            AppCommand::FetchBrowse {
                media_type,
                season,
                year,
                request_seq,
                force,
            } => {
                if let Some(prev) = ctx.in_flight_seasonals.take() {
                    prev.abort();
                }
                state.cover_cache.clear_failures();
                if force {
                    ctx.client.reset_http_client();
                }
                let token = state.auth_session.access_token.clone();
                let client = ctx.client.clone();
                let app_tx = ctx.app_tx.clone();
                let cache_dir = ctx.cache_dir.clone();
                let handle = tokio::spawn(async move {
                    let mut served_cached = false;
                    if !force {
                        let dir_read = cache_dir.clone();
                        let snap = tokio::task::spawn_blocking(move || {
                            crate::cache::load_browse_snapshot(&dir_read, media_type, season, year)
                        })
                        .await
                        .ok()
                        .flatten();
                        if let Some(snap) = snap {
                            let fresh = {
                                let now = current_unix_secs();
                                now >= snap.saved_at_unix
                                    && (now - snap.saved_at_unix)
                                        < crate::cache::BROWSE_CACHE_TTL_SECS
                            };
                            let _ = app_tx.send(AppEvent::BrowseLoaded {
                                epoch: current_epoch,
                                request_seq,
                                media_type,
                                season,
                                year,
                                fetch: BrowseFetch {
                                    bundle: snap.bundle,
                                    page_infos: snap.page_infos,
                                },
                                rate_limit: client.rate_limit_info(),
                            });
                            served_cached = true;
                            if fresh {
                                return;
                            }
                        }
                    }

                    let res = match media_type {
                        MediaType::Anime => {
                            let (next_season, next_year) = season.next(year);
                            client
                                .fetch_browse_anime(
                                    season,
                                    year,
                                    next_season,
                                    next_year,
                                    token.as_deref(),
                                )
                                .await
                        },
                        MediaType::Manga => client.fetch_browse_manga(token.as_deref()).await,
                    };
                    match res {
                        Ok(fetch) => {
                            let dir_write = cache_dir;
                            let bundle_write = fetch.bundle.clone();
                            let infos_write = fetch.page_infos;
                            tokio::spawn(async move {
                                let _ = crate::cache::save_browse_snapshot(
                                    dir_write,
                                    media_type,
                                    season,
                                    year,
                                    bundle_write,
                                    infos_write,
                                )
                                .await;
                            });
                            let _ = app_tx.send(AppEvent::BrowseLoaded {
                                epoch: current_epoch,
                                request_seq,
                                media_type,
                                season,
                                year,
                                fetch,
                                rate_limit: client.rate_limit_info(),
                            });
                        },
                        Err(err) if !served_cached => {
                            let _ = app_tx.send(AppEvent::SeasonalsLoadFailed {
                                epoch: current_epoch,
                                request_seq,
                                is_auth_error: err.is_auth_error(),
                                error: format_anilist_error(&err),
                                rate_limit: client.rate_limit_info(),
                            });
                        },
                        Err(_) => {},
                    }
                });
                ctx.in_flight_seasonals = Some(handle.abort_handle());
            },
            AppCommand::FetchBrowsePage {
                media_type,
                section,
                season,
                year,
                page,
                request_seq,
            } => {
                if let Some(prev) = ctx.in_flight_seasonals.take() {
                    prev.abort();
                }
                state.cover_cache.clear_failures();
                let token = state.auth_session.access_token.clone();
                let client = ctx.client.clone();
                let app_tx = ctx.app_tx.clone();
                let handle = tokio::spawn(async move {
                    let page_number =
                        std::num::NonZeroU32::new(page).unwrap_or(std::num::NonZeroU32::MIN);
                    match client
                        .fetch_browse_page(
                            media_type,
                            section,
                            season,
                            year,
                            page_number,
                            token.as_deref(),
                        )
                        .await
                    {
                        Ok(loaded_page) => {
                            let _ = app_tx.send(AppEvent::BrowsePageLoaded {
                                epoch: current_epoch,
                                request_seq,
                                media_type,
                                section,
                                season,
                                year,
                                page: loaded_page,
                                rate_limit: client.rate_limit_info(),
                            });
                        },
                        Err(err) => {
                            let _ = app_tx.send(AppEvent::SeasonalsLoadFailed {
                                epoch: current_epoch,
                                request_seq,
                                is_auth_error: err.is_auth_error(),
                                error: format_anilist_error(&err),
                                rate_limit: client.rate_limit_info(),
                            });
                        },
                    }
                });
                ctx.in_flight_seasonals = Some(handle.abort_handle());
            },
            AppCommand::SearchMedia {
                query,
                media_type,
                request_seq,
            } => {
                if let Some(prev) = ctx.in_flight_search.take() {
                    prev.abort();
                }
                let token = state.auth_session.access_token.clone();
                let client = ctx.client.clone();
                let app_tx = ctx.app_tx.clone();
                let handle = tokio::spawn(async move {
                    match client
                        .search_media(&query, media_type, token.as_deref())
                        .await
                    {
                        Ok(results) => {
                            let _ = app_tx.send(AppEvent::MediaSearchLoaded {
                                epoch: current_epoch,
                                request_seq,
                                query,
                                media_type,
                                results,
                                rate_limit: client.rate_limit_info(),
                            });
                        },
                        Err(err) => {
                            let _ = app_tx.send(AppEvent::MediaSearchFailed {
                                epoch: current_epoch,
                                request_seq,
                                is_auth_error: err.is_auth_error(),
                                error: format_anilist_error(&err),
                                rate_limit: client.rate_limit_info(),
                            });
                        },
                    }
                });
                ctx.in_flight_search = Some(handle.abort_handle());
            },
            AppCommand::AddEntry {
                media_id,
                status,
                rollback,
            } => {
                spawn_save_entry(
                    state,
                    ctx,
                    current_epoch,
                    media_id,
                    Some(status),
                    None,
                    None,
                    rollback,
                );
            },
            AppCommand::LoadMediaSnapshot(media_type) => {
                let Some(username) = state.username.clone() else {
                    continue;
                };
                let snap_dir = ctx.cache_dir.clone();
                let token = state.auth_session.access_token.clone();
                let client = ctx.client.clone();
                let app_tx = ctx.app_tx.clone();
                let is_fresh = peek_snapshot_freshness_for(
                    &snap_dir,
                    &username,
                    media_type,
                    crate::current_unix_secs(),
                    STARTUP_SNAPSHOT_FRESHNESS_SECS,
                ) == Some(true);
                if !is_fresh {
                    state.syncing = true;
                }
                tokio::spawn(async move {
                    let loaded_dir = snap_dir.clone();
                    let loaded_user = username.clone();
                    if let Ok(Some(snapshot)) = tokio::task::spawn_blocking(move || {
                        load_library_snapshot_for(&loaded_dir, &loaded_user, media_type)
                    })
                    .await
                    {
                        let _ = app_tx.send(AppEvent::SnapshotLoaded {
                            epoch: current_epoch,
                            media_type,
                            library: snapshot.library,
                        });
                    }
                    if !is_fresh {
                        match client
                            .fetch_full_library_for(&username, token.as_deref(), media_type)
                            .await
                        {
                            Ok(library) => {
                                let _ = app_tx.send(AppEvent::LibraryLoaded {
                                    epoch: current_epoch,
                                    media_type,
                                    library,
                                    rate_limit: client.rate_limit_info(),
                                });
                            },
                            Err(err) => {
                                let _ = app_tx.send(AppEvent::LibraryLoadFailed {
                                    epoch: current_epoch,
                                    media_type,
                                    is_auth_error: err.is_auth_error(),
                                    error: format_anilist_error(&err),
                                    rate_limit: client.rate_limit_info(),
                                });
                            },
                        }
                    }
                });
            },
            AppCommand::ScheduleProgress {
                media_id,
                progress,
                rollback,
            } => {
                let deadline = tokio::time::Instant::now() + PROGRESS_DEBOUNCE;
                ctx.pending_progress.insert(
                    media_id,
                    PendingProgress {
                        epoch: current_epoch,
                        progress,
                        rollback,
                        deadline,
                    },
                );
            },
            AppCommand::SaveStatus {
                media_id,
                status,
                rollback,
            } => {
                let pending_progress = ctx.pending_progress.remove(&media_id).map(|p| p.progress);
                spawn_save_entry(
                    state,
                    ctx,
                    current_epoch,
                    media_id,
                    Some(status),
                    pending_progress,
                    None,
                    rollback,
                );
            },
            AppCommand::SaveScore {
                media_id,
                score,
                rollback,
            } => {
                let pending_progress = ctx.pending_progress.remove(&media_id).map(|p| p.progress);
                spawn_save_entry(
                    state,
                    ctx,
                    current_epoch,
                    media_id,
                    None,
                    pending_progress,
                    Some(score),
                    rollback,
                );
            },
            AppCommand::SaveNotes {
                media_id,
                notes,
                rollback,
            } => {
                let Some(token) = state.auth_session.access_token.clone() else {
                    let _ = ctx.app_tx.send(AppEvent::MutationFailed {
                        epoch: current_epoch,
                        media_id,
                        rollback,
                        error: "Missing AniList access token.".to_owned(),
                        is_auth_error: true,
                        retry_after_secs: None,
                        rate_limit: ctx.client.rate_limit_info(),
                    });
                    continue;
                };
                let client = ctx.client.clone();
                let app_tx = ctx.app_tx.clone();
                tokio::spawn(async move {
                    match client.save_notes(&token, media_id, notes).await {
                        Ok(saved_notes) => {
                            let _ = app_tx.send(AppEvent::NotesSaved {
                                epoch: current_epoch,
                                media_id,
                                notes: saved_notes,
                                rollback,
                                rate_limit: client.rate_limit_info(),
                            });
                        },
                        Err(err) => {
                            let _ = app_tx.send(AppEvent::MutationFailed {
                                epoch: current_epoch,
                                media_id,
                                rollback,
                                is_auth_error: err.is_auth_error(),
                                retry_after_secs: extract_retry_after(&err),
                                error: format_anilist_error(&err),
                                rate_limit: client.rate_limit_info(),
                            });
                        },
                    }
                });
            },
            AppCommand::DeleteEntry {
                media_id,
                entry_id,
                rollback,
            } => {
                ctx.pending_progress.remove(&media_id);
                let Some(token) = state.auth_session.access_token.clone() else {
                    let _ = ctx.app_tx.send(AppEvent::MutationFailed {
                        epoch: current_epoch,
                        media_id,
                        rollback,
                        error: "Missing AniList access token.".to_owned(),
                        is_auth_error: true,
                        retry_after_secs: None,
                        rate_limit: ctx.client.rate_limit_info(),
                    });
                    continue;
                };
                let client = ctx.client.clone();
                let app_tx = ctx.app_tx.clone();
                tokio::spawn(async move {
                    match client.delete_entry(&token, entry_id).await {
                        Ok(true) => {
                            let _ = app_tx.send(AppEvent::EntryDeleted {
                                epoch: current_epoch,
                                media_id,
                                rollback,
                                rate_limit: client.rate_limit_info(),
                            });
                        },
                        Ok(false) => {
                            let _ = app_tx.send(AppEvent::MutationFailed {
                                epoch: current_epoch,
                                media_id,
                                rollback,
                                error: "AniList did not confirm entry deletion.".to_owned(),
                                is_auth_error: false,
                                retry_after_secs: None,
                                rate_limit: client.rate_limit_info(),
                            });
                        },
                        Err(err) => {
                            let _ = app_tx.send(AppEvent::MutationFailed {
                                epoch: current_epoch,
                                media_id,
                                rollback,
                                is_auth_error: err.is_auth_error(),
                                retry_after_secs: extract_retry_after(&err),
                                error: format_anilist_error(&err),
                                rate_limit: client.rate_limit_info(),
                            });
                        },
                    }
                });
            },
            AppCommand::EnsureCovers(targets) => {
                let area = if state.modal == super::ActiveModal::SearchAdd {
                    // Match the 6x4 thumbnail slot in the Search & Add modal so thumbnails
                    // encode once at exact size instead of encoding at Spotlight size first.
                    ratatui::layout::Rect::new(0, 0, 6, 4)
                } else if state.last_cover_area.width > 0 && state.last_cover_area.height > 0 {
                    state.last_cover_area
                } else {
                    DEFAULT_COVER_AREA
                };
                for (media_id, url) in targets {
                    // Touch cached entries so the visible window stays hot in LRU, then
                    // enqueue uncached covers only once via CoverCache deduplication.
                    if state.cover_cache.get_mut(media_id).is_none()
                        && state.cover_cache.try_mark_in_flight(media_id)
                    {
                        ctx.cover_loader
                            .request_cover(media_id, url, area, ctx.cover_tx.clone());
                    }
                }
            },
            AppCommand::SaveSnapshot {
                media_type,
                prune_covers,
            } => {
                if let (Some(username), Some(tx)) =
                    (state.username.clone(), ctx.persist_tx.as_ref())
                {
                    let library = if media_type == state.media_type {
                        state.library.clone()
                    } else if let Some(inactive) = state.inactive_library.as_ref() {
                        inactive.clone()
                    } else {
                        continue;
                    };
                    let _ = tx.send(PersistOp::SaveSnapshot {
                        username,
                        media_type,
                        library,
                        prune_covers,
                    });
                }
            },
            AppCommand::RemoveSnapshot(username) => {
                ctx.pending_progress.clear();
                if let Some(prev) = ctx.in_flight_seasonals.take() {
                    prev.abort();
                }
                if let Some(prev) = ctx.in_flight_search.take() {
                    prev.abort();
                }
                if let Some(tx) = ctx.persist_tx.as_ref() {
                    let _ = tx.send(PersistOp::RemoveSnapshot { username });
                }
            },
            AppCommand::SaveAuthSession(session) => {
                if let Some(tx) = ctx.persist_tx.as_ref() {
                    let _ = tx.send(PersistOp::SaveAuthSession(session));
                }
            },
            AppCommand::SaveAppConfig(cfg) => {
                ctx.next_local_notif_check_unix = 0;
                if let Some(tx) = ctx.persist_tx.as_ref() {
                    let _ = tx.send(PersistOp::SaveAppConfig(cfg));
                }
            },
            AppCommand::ReloadConfig => {
                let app_tx = ctx.app_tx.clone();
                tokio::task::spawn_blocking(move || {
                    let (config, warnings) = load_app_config_with_warnings();
                    let _ = app_tx.send(AppEvent::ConfigReloaded { config, warnings });
                });
            },
            AppCommand::SendTestNotification => {
                let mut cfg = state.app_config.notifications;
                // Force delivery even while the terminal is focused so the user sees the test immediately.
                cfg.only_when_unfocused = false;
                let app_tx = ctx.app_tx.clone();
                tokio::task::spawn_blocking(move || {
                    let msg = NotificationMessage {
                        id: format!("anits-test-{}", current_unix_secs()),
                        title: "anits test notification".to_owned(),
                        body: "Notifications are working!".to_owned(),
                    };
                    match dispatch_notification(&msg, cfg, true) {
                        Ok(proto) => {
                            let _ = app_tx.send(AppEvent::Notice {
                                message: format!(
                                    "Test notification sent via {}",
                                    proto.display_name()
                                ),
                                level: ToastLevel::Success,
                            });
                        },
                        Err(err) => {
                            let _ = app_tx.send(AppEvent::Notice {
                                message: format!("Notification failed: {err}"),
                                level: ToastLevel::Error,
                            });
                        },
                    }
                });
            },
            AppCommand::OpenUrl(url) => {
                let app_tx = ctx.app_tx.clone();
                tokio::task::spawn_blocking(move || {
                    if let Err(err) = open::that_detached(&url) {
                        let _ = app_tx.send(AppEvent::Notice {
                            message: format!("Could not open browser: {err}"),
                            level: ToastLevel::Warning,
                        });
                    }
                });
            },
            AppCommand::CopyUrl(url) => {
                let app_tx = ctx.app_tx.clone();
                tokio::task::spawn_blocking(move || {
                    let event = match copy_to_clipboard(&url) {
                        Ok(()) => AppEvent::Notice {
                            message: "Copied AniList link to clipboard.".to_owned(),
                            level: ToastLevel::Success,
                        },
                        Err(err) => AppEvent::Notice {
                            message: format!("Could not copy link: {err}"),
                            level: ToastLevel::Warning,
                        },
                    };
                    let _ = app_tx.send(event);
                });
            },
            AppCommand::Quit => {
                should_quit = true;
            },
        }
    }

    should_quit
}

fn copy_to_clipboard(text: &str) -> Result<(), String> {
    let sys_ok = try_system_clipboard(text);
    let osc_ok = write_osc52(text).is_ok();
    if sys_ok || osc_ok {
        Ok(())
    } else {
        Err("no clipboard tool or terminal OSC 52 available".to_owned())
    }
}

fn try_system_clipboard(text: &str) -> bool {
    #[cfg(target_os = "macos")]
    {
        return run_clipboard_cmd("pbcopy", &[], text);
    }
    #[cfg(target_os = "windows")]
    {
        return run_clipboard_cmd("clip", &[], text);
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if std::env::var_os("WAYLAND_DISPLAY").is_some() && run_clipboard_cmd("wl-copy", &[], text)
        {
            return true;
        }
        if std::env::var_os("DISPLAY").is_some()
            && (run_clipboard_cmd("xclip", &["-selection", "clipboard"], text)
                || run_clipboard_cmd("xsel", &["--clipboard", "--input"], text))
        {
            return true;
        }
        false
    }
    #[cfg(not(any(unix, target_os = "windows")))]
    {
        let _ = text;
        false
    }
}

fn run_clipboard_cmd(program: &str, args: &[&str], text: &str) -> bool {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let Ok(mut child) = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };

    if let Some(mut stdin) = child.stdin.take()
        && stdin.write_all(text.as_bytes()).is_err()
    {
        let _ = child.kill();
        let _ = child.wait();
        return false;
    }
    child.wait().is_ok_and(|status| status.success())
}

pub(super) fn osc52_sequence(text: &str) -> String {
    format!("\x1b]52;c;{}\x07", encode_base64(text.as_bytes()))
}

fn write_osc52(text: &str) -> std::io::Result<()> {
    use std::io::Write;

    let seq = osc52_sequence(text);
    let mut stdout = std::io::stdout();
    stdout.write_all(seq.as_bytes())?;
    stdout.flush()
}

pub(super) fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        let triple = (u32::from(b0) << 16) | (u32::from(b1) << 8) | u32::from(b2);
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[allow(
    clippy::too_many_arguments,
    reason = "internal helper forwards mutation parameters from command dispatch"
)]
fn spawn_save_entry(
    state: &AppState,
    ctx: &RuntimeContext,
    epoch: u64,
    media_id: MediaId,
    status: Option<LibraryStatus>,
    progress: Option<u32>,
    score: Option<ScoreUpdate>,
    rollback: PendingRollback,
) {
    let Some(token) = state.auth_session.access_token.clone() else {
        let _ = ctx.app_tx.send(AppEvent::MutationFailed {
            epoch,
            media_id,
            rollback,
            error: "Missing AniList access token.".to_owned(),
            is_auth_error: true,
            retry_after_secs: None,
            rate_limit: ctx.client.rate_limit_info(),
        });
        return;
    };

    let client = ctx.client.clone();
    let app_tx = ctx.app_tx.clone();
    tokio::spawn(async move {
        match client
            .save_entry(&token, media_id, status, progress, score)
            .await
        {
            Ok(entry) => {
                let _ = app_tx.send(AppEvent::EntrySaved {
                    epoch,
                    media_id,
                    entry,
                    rollback,
                    rate_limit: client.rate_limit_info(),
                });
            },
            Err(err) => {
                let _ = app_tx.send(AppEvent::MutationFailed {
                    epoch,
                    media_id,
                    rollback,
                    is_auth_error: err.is_auth_error(),
                    retry_after_secs: extract_retry_after(&err),
                    error: format_anilist_error(&err),
                    rate_limit: client.rate_limit_info(),
                });
            },
        }
    });
}

fn flush_expired_progress(state: &AppState, ctx: &mut RuntimeContext) {
    let current_epoch = state.session_epoch;
    ctx.pending_progress.retain(|_, p| p.epoch == current_epoch);

    let now = tokio::time::Instant::now();
    let expired_ids: Vec<MediaId> = ctx
        .pending_progress
        .iter()
        .filter_map(|(&media_id, pending)| (pending.deadline <= now).then_some(media_id))
        .collect();

    for media_id in expired_ids {
        if let Some(pending) = ctx.pending_progress.remove(&media_id) {
            spawn_save_entry(
                state,
                ctx,
                pending.epoch,
                media_id,
                None,
                Some(pending.progress),
                None,
                pending.rollback,
            );
        }
    }
}

async fn flush_all_progress_on_quit(state: &AppState, ctx: &mut RuntimeContext) {
    let current_epoch = state.session_epoch;
    ctx.pending_progress.retain(|_, p| p.epoch == current_epoch);
    if ctx.pending_progress.is_empty() {
        return;
    }
    let Some(token) = state.auth_session.access_token.clone() else {
        ctx.pending_progress.clear();
        return;
    };

    let pending: Vec<(MediaId, PendingProgress)> = ctx.pending_progress.drain().collect();
    let client = ctx.client.clone();
    let flush = async move {
        for (idx, (media_id, item)) in pending.into_iter().enumerate() {
            if idx > 0 {
                tokio::time::sleep(QUIT_FLUSH_PACE_DELAY).await;
            }
            let _ = client
                .save_entry(&token, media_id, None, Some(item.progress), None)
                .await;
        }
    };

    let _ = tokio::time::timeout(QUIT_FLUSH_TIMEOUT, flush).await;
}

pub(super) const fn is_snapshot_fresh(saved_at_unix: u64, now_unix: u64) -> bool {
    now_unix >= saved_at_unix && (now_unix - saved_at_unix) < STARTUP_SNAPSHOT_FRESHNESS_SECS
}

fn extract_retry_after(err: &AnilistError) -> Option<u64> {
    match err {
        AnilistError::RateLimited { retry_after_secs } => Some(*retry_after_secs),
        _ => None,
    }
}

fn report_persist_result<E: std::fmt::Display>(
    app_tx: &mpsc::UnboundedSender<AppEvent>,
    target: &str,
    task_label: &str,
    res: Result<Result<(), E>, tokio::task::JoinError>,
) {
    match res {
        Ok(Ok(())) => {},
        Ok(Err(err)) => {
            let _ = app_tx.send(AppEvent::Notice {
                message: format!("Failed to save {target}: {err}"),
                level: ToastLevel::Warning,
            });
        },
        Err(err) => {
            let _ = app_tx.send(AppEvent::Notice {
                message: format!("{task_label} persistence task failed: {err}"),
                level: ToastLevel::Warning,
            });
        },
    }
}

fn format_anilist_error(err: &AnilistError) -> String {
    const MAX_LEN: usize = 140;
    let raw = err.to_string();
    match raw.char_indices().nth(MAX_LEN) {
        Some((idx, _)) => format!("{}…", &raw[..idx]),
        None => raw,
    }
}

fn persist_notification_state(ctx: &RuntimeContext) {
    if let Some(tx) = ctx.persist_tx.as_ref() {
        let _ = tx.send(PersistOp::SaveNotificationState(ctx.notif_state.clone()));
    }
}

fn dispatch_notifications_in_tui(items: Vec<NotificationMessage>, cfg: NotificationsConfig) {
    let batch = collapse_batch(items);
    if batch.is_empty() {
        return;
    }
    let resolved = crate::notify::resolve_protocol(cfg.protocol, true);
    let in_tmux = std::env::var_os("TMUX").is_some();
    if let Some(first) = batch.first()
        && crate::notify::format_osc_sequence(resolved, first, cfg.only_when_unfocused, in_tmux)
            .is_some()
    {
        for msg in &batch {
            let _ = dispatch_notification(msg, cfg, true);
        }
        return;
    }
    tokio::task::spawn_blocking(move || {
        for msg in batch {
            let _ = dispatch_notification(&msg, cfg, true);
        }
    });
}

fn maybe_check_notifications(state: &AppState, ctx: &mut RuntimeContext) {
    let cfg = state.app_config.notifications;
    if !cfg.enabled {
        return;
    }

    let now = current_unix_secs();
    let token_opt = state
        .auth_session
        .access_token
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty());
    let will_poll_anilist = cfg.anilist_account && token_opt.is_some();

    // 1. Local airing check (0 API calls; wakes only when next_airing_deadline is reached).
    if cfg.local_airing
        && now >= ctx.next_local_notif_check_unix
        && let Some(anime_lib) = state.library_for(MediaType::Anime)
    {
        let msgs = collect_local_airing_notifications(
            anime_lib,
            cfg.airing_lists,
            now,
            &mut ctx.notif_state,
        );
        let initialized_before = ctx.notif_state.initialized;
        if !will_poll_anilist {
            ctx.notif_state.initialized = true;
        }
        ctx.next_local_notif_check_unix =
            next_airing_deadline(anime_lib, cfg.airing_lists, now).unwrap_or(u64::MAX);
        if !msgs.is_empty() || initialized_before != ctx.notif_state.initialized {
            persist_notification_state(ctx);
            dispatch_notifications_in_tui(msgs, cfg);
        }
    }

    // 2. Lightweight 2-stage AniList account poll (Viewer.unreadNotificationCount first).
    if will_poll_anilist
        && !ctx.notif_poll_in_flight
        && now >= ctx.next_anilist_poll_unix
        && let Some(token) = token_opt.map(str::to_owned)
    {
        ctx.notif_poll_in_flight = true;
        ctx.next_anilist_poll_unix = now.saturating_add(u64::from(cfg.poll_interval_mins) * 60);
        let client = ctx.client.clone();
        let notif_tx = ctx.notif_tx.clone();
        tokio::spawn(async move {
            let result = match client.fetch_unread_notification_count(&token).await {
                Ok(0) => Some(Vec::new()),
                Ok(unread) => client
                    .fetch_recent_notifications(&token, unread.min(10))
                    .await
                    .ok(),
                Err(_) => None,
            };
            let _ = notif_tx.send(result);
        });
    }
}
