//! Entrypoint for the `anits` binary.

use std::io::{self, Stdout};

use anyhow::Result;
use crossterm::cursor::{Hide, Show};
use crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
};
use crossterm::execute;
use crossterm::terminal::{
    EndSynchronizedUpdate, EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode,
    enable_raw_mode,
};
use ratatui::Terminal;
use ratatui_image::picker::Picker;

use anits::{
    AnilistClient, SyncCrosstermBackend, load_app_config_with_warnings, load_auth_session,
    run_app_with_warnings,
};

fn restore_terminal() {
    let mut stdout = io::stdout();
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

#[tokio::main]
async fn main() -> Result<()> {
    let (app_config, config_warnings) = load_app_config_with_warnings();
    let auth = load_auth_session()?;
    let client = AnilistClient::new()?;

    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic_info| {
        restore_terminal();
        default_hook(panic_info);
    }));

    enable_raw_mode()?;
    let _guard = TerminalGuard;

    let mut stdout: Stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, Hide)?;

    let backend = SyncCrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;

    // Query terminal graphics capabilities after entering alternate screen and
    // before enabling mouse capture, bracketed paste, or spawning crossterm's EventStream.
    let picker = Picker::from_query_stdio().unwrap_or_else(|_| Picker::halfblocks());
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

    drop(_guard);
    run_result
}
