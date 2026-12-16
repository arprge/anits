//! Lightweight desktop & terminal notification engine.
//!
//! Zero external notification crates:
//! - Terminal protocols: Kitty OSC 99 (focus-aware `o=unfocused`, title+body chunks, id dedup),
//!   with OSC 777 and OSC 9 fallbacks and automatic `tmux` DCS passthrough.
//! - OS-native protocols (0 idle RAM; invoked only when a notification fires):
//!   Linux XDG Desktop Portal (`org.freedesktop.portal.Notification.AddNotification` via `gdbus`)
//!   with `notify-send` fallback, and macOS Notification Center (`osascript`).
//! - API efficiency: local airing alerts use cached `nextAiringEpisode` timestamps (0 API calls);
//!   AniList account notifications use a 2-stage poll (`Viewer { unreadNotificationCount }` first).

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::api::{AnilistClient, AnilistError, AnilistNotification};
use crate::cache::load_library_snapshot_for;
use crate::config::{
    AiringListScope, AppConfig, AuthSession, NotificationProtocol, NotificationsConfig, cache_dir,
};
use crate::current_unix_secs;
use crate::domain::{LibraryCollection, LibraryStatus, MediaType};

const MAX_REMEMBERED_AIRINGS: usize = 256;
const MAX_INDIVIDUAL_NOTIFICATIONS: usize = 3;
const STATE_FILENAME: &str = "notifications_state.json";

/// A single notification ready for dispatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationMessage {
    pub id: String,
    pub title: String,
    pub body: String,
}

/// Persisted deduplication state so restarts never re-spam already-seen notifications.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationState {
    #[serde(default)]
    pub initialized: bool,
    #[serde(default)]
    pub last_anilist_id: u64,
    #[serde(default)]
    pub notified_airings: Vec<(u64, u32)>,
}

impl NotificationState {
    #[must_use]
    pub fn has_airing(&self, media_id: u64, episode: u32) -> bool {
        self.notified_airings
            .iter()
            .any(|&(id, ep)| id == media_id && ep == episode)
    }

    pub fn record_airing(&mut self, media_id: u64, episode: u32) {
        if self.has_airing(media_id, episode) {
            return;
        }
        self.notified_airings.push((media_id, episode));
        if self.notified_airings.len() > MAX_REMEMBERED_AIRINGS {
            let excess = self.notified_airings.len() - MAX_REMEMBERED_AIRINGS;
            self.notified_airings.drain(..excess);
        }
    }
}

#[must_use]
pub fn notification_state_path(cache_root: &Path) -> PathBuf {
    cache_root.join(STATE_FILENAME)
}

#[must_use]
pub fn load_notification_state(cache_root: &Path) -> NotificationState {
    let path = notification_state_path(cache_root);
    let Ok(contents) = fs::read_to_string(path) else {
        return NotificationState::default();
    };
    serde_json::from_str(&contents).unwrap_or_default()
}

pub fn save_notification_state(cache_root: &Path, state: &NotificationState) -> io::Result<()> {
    fs::create_dir_all(cache_root)?;
    let path = notification_state_path(cache_root);
    let tmp = cache_root.join(format!(".{STATE_FILENAME}.tmp.{}", std::process::id()));
    let bytes =
        serde_json::to_vec(state).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, &path)?;
    Ok(())
}

/// Checks cached `next_airing` timestamps with 0 API calls.
///
/// When `state.initialized` is `false`, existing aired episodes are silently recorded
/// without emitting notifications (first-run baseline).
pub fn collect_local_airing_notifications(
    library: &LibraryCollection,
    scope: AiringListScope,
    now_unix: u64,
    state: &mut NotificationState,
) -> Vec<NotificationMessage> {
    let mut out = Vec::new();
    for status in LibraryStatus::ALL {
        if !scope.includes(status) {
            continue;
        }
        for item in library.items_for(status) {
            if !item.is_releasing() {
                continue;
            }
            let Some(next) = item.next_airing else {
                continue;
            };
            if next.airing_at > now_unix {
                continue;
            }
            let media_id = u64::from(item.id.0.get());
            let episode = next.episode.get();
            if item.entry.progress >= episode {
                state.record_airing(media_id, episode);
                continue;
            }
            if state.has_airing(media_id, episode) {
                continue;
            }
            state.record_airing(media_id, episode);
            if state.initialized {
                out.push(NotificationMessage {
                    id: format!("anits-air-{media_id}-{episode}"),
                    title: format!("Episode {episode} aired"),
                    body: item.title.clone(),
                });
            }
        }
    }
    out
}

/// Converts fetched AniList account notifications into messages, advancing `state.last_anilist_id`
/// and deduplicating `AIRING` entries already covered by local airing alerts.
pub fn process_anilist_notifications(
    fetched: &[AnilistNotification],
    state: &mut NotificationState,
) -> Vec<NotificationMessage> {
    let max_id = fetched
        .iter()
        .map(|n| n.id)
        .max()
        .unwrap_or(state.last_anilist_id);

    if !state.initialized {
        if max_id > state.last_anilist_id {
            state.last_anilist_id = max_id;
        }
        for n in fetched {
            if n.kind == "AIRING"
                && let (Some(anime_id), Some(ep)) = (n.anime_id, n.episode)
            {
                state.record_airing(anime_id, ep);
            }
        }
        return Vec::new();
    }

    let prev_last = state.last_anilist_id;
    if max_id > state.last_anilist_id {
        state.last_anilist_id = max_id;
    }

    let mut out = Vec::new();
    for n in fetched {
        if n.id <= prev_last {
            continue;
        }
        if n.kind == "AIRING"
            && let (Some(anime_id), Some(ep)) = (n.anime_id, n.episode)
        {
            if state.has_airing(anime_id, ep) {
                continue;
            }
            state.record_airing(anime_id, ep);
        }
        out.push(format_anilist_notification(n));
    }
    out
}

fn format_anilist_notification(n: &AnilistNotification) -> NotificationMessage {
    let id = format!("anits-al-{}", n.id);
    let user = n.user_name.as_deref().unwrap_or("Someone");
    let media = n.media_title.as_deref().unwrap_or("an entry");

    let (title, body) = match n.kind.as_str() {
        "AIRING" => (
            format!("Episode {} aired", n.episode.unwrap_or(0)),
            media.to_owned(),
        ),
        "FOLLOWING" => (
            "New follower".to_owned(),
            format!("{user} started following you"),
        ),
        "ACTIVITY_MESSAGE" => (
            "New message".to_owned(),
            format!("{user} sent you a message"),
        ),
        "ACTIVITY_MENTION" => (
            "New mention".to_owned(),
            format!("{user} mentioned you in an activity"),
        ),
        "ACTIVITY_REPLY" | "ACTIVITY_REPLY_SUBSCRIBED" => (
            "New reply".to_owned(),
            format!("{user} replied to an activity"),
        ),
        "ACTIVITY_LIKE" | "ACTIVITY_REPLY_LIKE" => {
            ("New like".to_owned(), format!("{user} liked your activity"))
        }
        "THREAD_COMMENT_MENTION" | "THREAD_COMMENT_REPLY" | "THREAD_SUBSCRIBED" => (
            "Thread update".to_owned(),
            format!("{user} posted in a forum thread"),
        ),
        "RELATED_MEDIA_ADDITION" => (
            "Related media added".to_owned(),
            format!("{media} was added to AniList"),
        ),
        "MEDIA_DATA_CHANGE" => (
            "Media updated".to_owned(),
            match n.reason.as_deref() {
                Some(reason) if !reason.trim().is_empty() => format!("{media}: {}", reason.trim()),
                _ => format!("{media} metadata changed"),
            },
        ),
        "MEDIA_MERGE" => ("Media merged".to_owned(), media.to_owned()),
        "MEDIA_DELETION" => ("Media removed".to_owned(), media.to_owned()),
        _ => ("AniList notification".to_owned(), media.to_owned()),
    };

    NotificationMessage { id, title, body }
}

/// 2-stage AniList notification poll:
/// 1. `Viewer { unreadNotificationCount }` (~50 bytes). Stops immediately if `0`.
/// 2. `Page(perPage: unread.min(10)) { notifications(resetNotificationCount: false) }`.
pub async fn poll_anilist_notifications(
    client: &AnilistClient,
    token: &str,
    state: &mut NotificationState,
) -> Result<Vec<NotificationMessage>, AnilistError> {
    let unread = client.fetch_unread_notification_count(token).await?;
    if unread == 0 {
        return Ok(Vec::new());
    }
    let fetched = client
        .fetch_recent_notifications(token, unread.min(10))
        .await?;
    Ok(process_anilist_notifications(&fetched, state))
}

/// Sends 1..=3 notifications individually, or collapses 4+ into a single summary to prevent spam.
#[must_use]
pub fn collapse_batch(items: Vec<NotificationMessage>) -> Vec<NotificationMessage> {
    if items.len() <= MAX_INDIVIDUAL_NOTIFICATIONS {
        return items;
    }
    let total = items.len();
    let preview: Vec<String> = items
        .iter()
        .take(2)
        .map(|m| {
            if m.body.is_empty() {
                m.title.clone()
            } else {
                format!("{} — {}", m.title, m.body)
            }
        })
        .collect();
    let remaining = total.saturating_sub(preview.len());
    vec![NotificationMessage {
        id: format!("anits-batch-{}", current_unix_secs()),
        title: format!("anits: {total} new notifications"),
        body: format!("{} (+{remaining} more)", preview.join("; ")),
    }]
}

/// Resolves `NotificationProtocol::Auto` based on terminal environment variables and headless mode.
#[must_use]
pub fn resolve_protocol(
    configured: NotificationProtocol,
    in_terminal: bool,
) -> NotificationProtocol {
    if configured != NotificationProtocol::Auto {
        return configured;
    }
    if !in_terminal {
        return NotificationProtocol::Native;
    }
    detect_terminal_protocol()
}

fn detect_terminal_protocol() -> NotificationProtocol {
    let term = std::env::var("TERM")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let term_program = std::env::var("TERM_PROGRAM")
        .unwrap_or_default()
        .to_ascii_lowercase();

    // Kitty Desktop Notification Protocol (OSC 99): Kitty, Ghostty, WezTerm, Foot.
    if std::env::var_os("KITTY_WINDOW_ID").is_some()
        || term.contains("kitty")
        || term.contains("foot")
        || matches!(term_program.as_str(), "ghostty" | "wezterm" | "kitty")
    {
        return NotificationProtocol::Osc99;
    }

    // OSC 9: iTerm2, Windows Terminal.
    if term_program == "iterm.app" || std::env::var_os("WT_SESSION").is_some() {
        return NotificationProtocol::Osc9;
    }

    // OSC 777: VTE-based terminals, rxvt-unicode.
    if std::env::var_os("VTE_VERSION").is_some() || term.contains("rxvt") {
        return NotificationProtocol::Osc777;
    }

    NotificationProtocol::Native
}

fn sanitize_osc_text(raw: &str) -> String {
    raw.chars()
        .map(|c| match c {
            '\x00'..='\x1f' | '\x7f' | ';' => ' ',
            _ => c,
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

fn sanitize_osc_id(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .take(48)
        .collect();
    if cleaned.is_empty() {
        "anits".to_owned()
    } else {
        cleaned
    }
}

pub(crate) fn wrap_tmux_passthrough(seq: &str) -> String {
    let escaped = seq.replace('\x1b', "\x1b\x1b");
    format!("\x1bPtmux;{escaped}\x1b\\")
}

/// Formats an OSC escape sequence for `Osc99`, `Osc777`, or `Osc9`.
/// Returns `None` for `Native` or `Auto`.
#[must_use]
pub fn format_osc_sequence(
    protocol: NotificationProtocol,
    msg: &NotificationMessage,
    only_when_unfocused: bool,
    in_tmux: bool,
) -> Option<String> {
    let title = sanitize_osc_text(&msg.title);
    let body = sanitize_osc_text(&msg.body);

    let seq = match protocol {
        NotificationProtocol::Osc99 => {
            let id = sanitize_osc_id(&msg.id);
            let focus = if only_when_unfocused {
                ":o=unfocused"
            } else {
                ""
            };
            if body.is_empty() {
                format!("\x1b]99;i={id}:d=1:p=title{focus};{title}\x1b\\")
            } else {
                format!(
                    "\x1b]99;i={id}:d=0:p=title{focus};{title}\x1b\\\x1b]99;i={id}:d=1:p=body;{body}\x1b\\"
                )
            }
        }
        NotificationProtocol::Osc777 => {
            format!("\x1b]777;notify;{title};{body}\x1b\\")
        }
        NotificationProtocol::Osc9 => {
            let text = if body.is_empty() {
                title
            } else {
                format!("{title}: {body}")
            };
            format!("\x1b]9;{text}\x1b\\")
        }
        NotificationProtocol::Auto | NotificationProtocol::Native => return None,
    };

    Some(if in_tmux {
        wrap_tmux_passthrough(&seq)
    } else {
        seq
    })
}

/// Dispatches a single notification using the resolved protocol.
pub fn dispatch_notification(
    msg: &NotificationMessage,
    cfg: NotificationsConfig,
    in_terminal: bool,
) -> io::Result<NotificationProtocol> {
    let resolved = resolve_protocol(cfg.protocol, in_terminal);
    if let Some(seq) = format_osc_sequence(
        resolved,
        msg,
        cfg.only_when_unfocused,
        std::env::var_os("TMUX").is_some(),
    ) {
        let mut stdout = io::stdout().lock();
        stdout.write_all(seq.as_bytes())?;
        stdout.flush()?;
        return Ok(resolved);
    }

    dispatch_native_os(msg)?;
    Ok(NotificationProtocol::Native)
}

fn dispatch_native_os(msg: &NotificationMessage) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        let escape = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let script = format!(
            "display notification \"{}\" with title \"{}\"",
            escape(&msg.body),
            escape(&msg.title)
        );
        let status = Command::new("osascript").args(["-e", &script]).status()?;
        if status.success() {
            return Ok(());
        }
        return Err(io::Error::other(format!("osascript exited with {status}")));
    }

    #[cfg(not(target_os = "macos"))]
    {
        // 1. Modern XDG Desktop Portal (Wayland / Flatpak / GNOME / KDE / Hyprland).
        let escape_gvariant = |s: &str| s.replace('\\', "\\\\").replace('\'', "\\'");
        let portal_payload = format!(
            "{{'title': <'{}'>, 'body': <'{}'>}}",
            escape_gvariant(&msg.title),
            escape_gvariant(&msg.body)
        );
        let portal_id = sanitize_osc_id(&msg.id);
        if let Ok(status) = Command::new("gdbus")
            .args([
                "call",
                "--session",
                "--dest",
                "org.freedesktop.portal.Desktop",
                "--object-path",
                "/org/freedesktop/portal/desktop",
                "--method",
                "org.freedesktop.portal.Notification.AddNotification",
                &portal_id,
                &portal_payload,
            ])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            && status.success()
        {
            return Ok(());
        }

        // 2. Fallback: freedesktop org.freedesktop.Notifications via notify-send.
        let status = Command::new("notify-send")
            .args(["-a", "anits", &msg.title, &msg.body])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()?;
        if status.success() {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "notify-send exited with {status}"
            )))
        }
    }
}

/// Computes the earliest upcoming `airing_at` timestamp matching `scope`, or `None`.
#[must_use]
pub fn next_airing_deadline(
    library: &LibraryCollection,
    scope: AiringListScope,
    now_unix: u64,
) -> Option<u64> {
    LibraryStatus::ALL
        .into_iter()
        .filter(|&status| scope.includes(status))
        .flat_map(|status| library.items_for(status))
        .filter(|item| item.is_releasing())
        .filter_map(|item| item.next_airing)
        .map(|next| next.airing_at)
        .filter(|&ts| ts > now_unix)
        .min()
}

/// Headless CLI entrypoint for `anits notify` (one-shot) and `anits notify --watch`.
pub async fn run_headless_notify(
    app_config: AppConfig,
    auth: AuthSession,
    watch: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let notif_cfg = app_config.notifications;
    if !notif_cfg.enabled {
        eprintln!(
            "anits: notifications are disabled. Enable [notifications] enabled = true in config.toml (or via Help ? -> n)."
        );
        return Ok(());
    }

    let resolved_cache_dir = cache_dir().unwrap_or_else(|_| std::env::temp_dir().join("anits"));
    let mut state = load_notification_state(&resolved_cache_dir);
    let poll_secs = u64::from(notif_cfg.poll_interval_mins) * 60;
    let client = if notif_cfg.anilist_account
        && auth
            .access_token
            .as_deref()
            .is_some_and(|t| !t.trim().is_empty())
    {
        Some(AnilistClient::new()?)
    } else {
        None
    };

    loop {
        let now = current_unix_secs();
        let mut pending = Vec::new();
        let mut loaded_library = None;

        if notif_cfg.local_airing
            && let Some(username) = auth.username.as_deref()
            && let Some(snap) =
                load_library_snapshot_for(&resolved_cache_dir, username, MediaType::Anime)
        {
            pending.extend(collect_local_airing_notifications(
                &snap.library,
                notif_cfg.airing_lists,
                now,
                &mut state,
            ));
            loaded_library = Some(snap.library);
        }

        if let (Some(client), Some(token)) = (client.as_ref(), auth.access_token.as_deref()) {
            match poll_anilist_notifications(client, token, &mut state).await {
                Ok(msgs) => pending.extend(msgs),
                Err(err) => eprintln!("anits notify: AniList poll failed: {err}"),
            }
        }

        state.initialized = true;
        let _ = save_notification_state(&resolved_cache_dir, &state);

        for msg in collapse_batch(pending) {
            if let Err(err) = dispatch_notification(&msg, notif_cfg, false) {
                eprintln!("anits notify: delivery failed: {err}");
            }
        }

        if !watch {
            break;
        }

        // Sleep until whichever comes first: the next scheduled episode airing or the poll interval.
        let mut sleep_secs = poll_secs.max(60);
        if notif_cfg.local_airing
            && let Some(ref lib) = loaded_library
            && let Some(next_ts) = next_airing_deadline(lib, notif_cfg.airing_lists, now)
        {
            let until_airing = next_ts.saturating_sub(now).saturating_add(2);
            sleep_secs = sleep_secs.min(until_airing.max(5));
        }

        tokio::time::sleep(Duration::from_secs(sleep_secs)).await;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{AnimeItem, LibraryEntry, MediaId, NextAiringEpisode};

    fn releasing_item(id: u32, title: &str, progress: u32, ep: u32, airing_at: u64) -> AnimeItem {
        AnimeItem::new(
            MediaId(std::num::NonZeroU32::new(id).unwrap()),
            title.to_owned(),
            None,
            Some(12),
            "RELEASING".to_owned(),
            Some(80),
            vec![],
            String::new(),
            None,
            None,
            LibraryEntry {
                id: None,
                status: LibraryStatus::Watching,
                progress,
                score: None,
            },
        )
        .with_next_airing(NextAiringEpisode::new(ep, airing_at))
    }

    #[test]
    fn first_run_baselines_silently_then_emits_only_new_airings() {
        let now = 1_750_000_000;
        let mut groups: [Vec<AnimeItem>; 6] = Default::default();
        groups[LibraryStatus::Watching.index()] = vec![
            releasing_item(1, "Already Aired", 2, 3, now - 10),
            releasing_item(2, "Upcoming Show", 4, 5, now + 300),
            releasing_item(3, "Already Watched", 6, 6, now - 5),
        ];
        let lib = LibraryCollection::from_array(groups, None);

        let mut state = NotificationState::default();
        // First run: baseline silently.
        let first =
            collect_local_airing_notifications(&lib, AiringListScope::Watching, now, &mut state);
        assert!(first.is_empty());
        assert!(state.has_airing(1, 3));
        assert!(state.has_airing(3, 6));
        assert!(!state.has_airing(2, 5));

        state.initialized = true;

        // Before upcoming airs: nothing.
        let before = collect_local_airing_notifications(
            &lib,
            AiringListScope::Watching,
            now + 299,
            &mut state,
        );
        assert!(before.is_empty());

        // At airing time: exactly 1 notification for Upcoming Show ep 5.
        let at_air = collect_local_airing_notifications(
            &lib,
            AiringListScope::Watching,
            now + 300,
            &mut state,
        );
        assert_eq!(at_air.len(), 1);
        assert_eq!(at_air[0].title, "Episode 5 aired");
        assert_eq!(at_air[0].body, "Upcoming Show");

        // Re-running does not duplicate.
        let again = collect_local_airing_notifications(
            &lib,
            AiringListScope::Watching,
            now + 301,
            &mut state,
        );
        assert!(again.is_empty());
    }

    #[test]
    fn anilist_notifications_deduplicate_local_airings_and_advance_cursor() {
        let mut state = NotificationState {
            initialized: true,
            last_anilist_id: 100,
            notified_airings: vec![(42, 7)],
        };
        let fetched = vec![
            AnilistNotification {
                id: 103,
                kind: "AIRING".to_owned(),
                anime_id: Some(42),
                episode: Some(7),
                media_title: Some("Show A".to_owned()),
                user_name: None,
                reason: None,
            },
            AnilistNotification {
                id: 102,
                kind: "FOLLOWING".to_owned(),
                anime_id: None,
                episode: None,
                media_title: None,
                user_name: Some("Alice".to_owned()),
                reason: None,
            },
            AnilistNotification {
                id: 99,
                kind: "ACTIVITY_MESSAGE".to_owned(),
                anime_id: None,
                episode: None,
                media_title: None,
                user_name: Some("Old".to_owned()),
                reason: None,
            },
        ];

        let msgs = process_anilist_notifications(&fetched, &mut state);
        assert_eq!(state.last_anilist_id, 103);
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].title, "New follower");
        assert_eq!(msgs[0].body, "Alice started following you");
    }

    #[test]
    fn collapse_batch_keeps_small_and_summarizes_large() {
        let make = |i: usize| NotificationMessage {
            id: format!("id-{i}"),
            title: format!("Title {i}"),
            body: format!("Body {i}"),
        };
        assert_eq!(collapse_batch(vec![make(1), make(2), make(3)]).len(), 3);

        let collapsed = collapse_batch(vec![make(1), make(2), make(3), make(4)]);
        assert_eq!(collapsed.len(), 1);
        assert_eq!(collapsed[0].title, "anits: 4 new notifications");
        assert!(collapsed[0].body.contains("+2 more"));
    }

    #[test]
    fn osc99_formats_focus_aware_and_tmux_passthrough() {
        let msg = NotificationMessage {
            id: "anits-air-1-2".to_owned(),
            title: "Episode 2 aired".to_owned(),
            body: "Frieren; Beyond".to_owned(),
        };
        let plain = format_osc_sequence(NotificationProtocol::Osc99, &msg, true, false).unwrap();
        assert!(
            plain.contains("\x1b]99;i=anits-air-1-2:d=0:p=title:o=unfocused;Episode 2 aired\x1b\\")
        );
        assert!(plain.contains("\x1b]99;i=anits-air-1-2:d=1:p=body;Frieren  Beyond\x1b\\"));

        let tmux = format_osc_sequence(NotificationProtocol::Osc99, &msg, false, true).unwrap();
        assert!(tmux.starts_with("\x1bPtmux;"));
        assert!(tmux.ends_with("\x1b\\"));
        assert!(!tmux.contains("o=unfocused"));
    }
}
