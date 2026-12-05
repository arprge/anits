//! Core modules for `anits`.

use std::time::{SystemTime, UNIX_EPOCH};

mod api;
mod app;
pub mod cache;
pub mod color;
pub mod config;
pub mod domain;
pub mod search;
pub mod ui;

pub use api::AnilistClient;
pub use app::{
    ActiveModal, AppCommand, AppEvent, AppState, FilterScope, FocusPane, LayoutRegions,
    PasteOutcome, Screen, SyncCrosstermBackend, run_app,
};
pub use config::{load_app_config, load_auth_session};
pub use domain::MediaType;

pub(crate) fn current_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}
