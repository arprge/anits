//! Core modules for `anits`.

#![cfg_attr(
    not(test),
    warn(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::print_stdout,
        clippy::exit
    )
)]

use std::time::{SystemTime, UNIX_EPOCH};

mod api;
mod app;
pub mod cache;
pub mod color;
pub mod config;
pub mod domain;
pub mod notify;
pub mod search;
#[cfg(test)]
pub(crate) mod test_support;
pub mod ui;

pub use api::{AnilistClient, RateLimitInfo};
pub use app::{
    ActiveModal, AppCommand, AppEvent, AppPage, AppState, FilterScope, FocusPane, LayoutRegions,
    PasteOutcome, Screen, SyncCrosstermBackend, reset_terminal_background_if_active, run_app,
    run_app_with_warnings,
};
pub use config::{load_app_config, load_app_config_with_warnings, load_auth_session};
pub use domain::{
    AnimeSeason, BrowseBundle, BrowseFetch, BrowsePage, BrowsePageInfo, BrowsePageInfos,
    BrowseSection, BrowseSort, BrowseViewMode, CatalogMedia, MediaType,
};
pub use notify::run_headless_notify;

pub(crate) fn current_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}
