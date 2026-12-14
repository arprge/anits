//! Core modules for `anits`.

use std::time::{SystemTime, UNIX_EPOCH};

mod api;
mod app;
pub mod cache;
pub mod color;
pub mod config;
pub mod domain;
pub mod search;
#[cfg(test)]
pub(crate) mod test_support;
pub mod ui;

pub use api::AnilistClient;
pub use app::{
    ActiveModal, AppCommand, AppEvent, AppPage, AppState, FilterScope, FocusPane, LayoutRegions,
    PasteOutcome, Screen, SyncCrosstermBackend, run_app, run_app_with_warnings,
};
pub use config::{load_app_config, load_app_config_with_warnings, load_auth_session};
pub use domain::{
    AnimeSeason, BrowseBundle, BrowseSection, BrowseSort, BrowseViewMode, CatalogMedia, MediaType,
};

pub(crate) fn current_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}
