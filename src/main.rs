//! Entrypoint for the `anits` binary.

#![cfg_attr(
    not(test),
    warn(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::exit)
)]

use std::error::Error;
use std::io::{self, Stdout};
use std::sync::atomic::{AtomicBool, Ordering};

use crossterm::cursor::{Hide, Show};
use crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::execute;
use crossterm::terminal::{
    EndSynchronizedUpdate, EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode,
    enable_raw_mode, supports_keyboard_enhancement,
};
use ratatui::Terminal;
use ratatui_image::picker::Picker;

use anits::{
    AnilistClient, SyncCrosstermBackend, load_app_config_with_warnings, load_auth_session,
    run_app_with_warnings, run_headless_notify,
};

static KEYBOARD_ENHANCEMENT_ACTIVE: AtomicBool = AtomicBool::new(false);

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn restore_terminal() {
    anits::reset_terminal_background_if_active();
    let mut stdout = io::stdout();
    if KEYBOARD_ENHANCEMENT_ACTIVE.swap(false, Ordering::AcqRel) {
        let _ = execute!(stdout, PopKeyboardEnhancementFlags);
    }
    let _ = execute!(
        stdout,
        EndSynchronizedUpdate,
        DisableBracketedPaste,
        DisableMouseCapture,
        LeaveAlternateScreen,
        Show
    );
    let _ = disable_raw_mode();
}

struct TerminalGuard;

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        restore_terminal();
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if matches!(args.first().map(String::as_str), Some("-h" | "--help")) {
        println!(
            "Usage:\n  anits                  Launch the terminal UI\n  anits notify           Run a one-shot notification check (ideal for cron/systemd/launchd)\n  anits notify --watch   Run a low-power watcher sleeping until the next airing or poll"
        );
        return Ok(());
    }

    let (app_config, config_warnings) = load_app_config_with_warnings();
    let auth = load_auth_session()?;

    if args.first().map(String::as_str) == Some("notify") {
        let watch = args.iter().skip(1).any(|a| a == "--watch" || a == "-w");
        return run_headless_notify(app_config, auth, watch).await;
    }

    let client = AnilistClient::new()?;

    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic_info| {
        restore_terminal();
        default_hook(panic_info);
    }));

    enable_raw_mode()?;
    let terminal_guard = TerminalGuard;

    let mut stdout: Stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, Hide)?;

    let backend = SyncCrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;

    // Query terminal capabilities after entering alternate screen and
    // before enabling mouse capture, bracketed paste, or spawning crossterm's EventStream.
    let picker = Picker::from_query_stdio().unwrap_or_else(|_| Picker::halfblocks());
    if supports_keyboard_enhancement().unwrap_or(false)
        && execute!(
            terminal.backend_mut(),
            PushKeyboardEnhancementFlags(
                KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
                    | KeyboardEnhancementFlags::REPORT_ALTERNATE_KEYS
            )
        )
        .is_ok()
    {
        KEYBOARD_ENHANCEMENT_ACTIVE.store(true, Ordering::Release);
    }
    execute!(
        terminal.backend_mut(),
        EnableMouseCapture,
        EnableBracketedPaste
    )?;

    let run_result = run_app_with_warnings(
        &mut terminal,
        app_config,
        config_warnings,
        auth,
        client,
        picker,
    )
    .await;

    drop(terminal_guard);
    run_result.map_err(Into::into)
}
