//! GPUI UI adapter. Core persistence, archives, workers and IPC are shared with the Original.
pub(crate) mod assets;
pub(crate) mod components;
pub mod file_actions;
pub mod ipc_bridge;
pub mod library_model;
pub mod settings_window;
pub mod viewer_model;
pub(crate) mod viewer_worker_manager;
pub mod window;

pub mod folder_tree;

// UI-independent Viewer policies shared with the legacy Viewer.
pub(crate) use crate::domain::viewer_policy::{auto_spread_plan, working_set};

pub mod i18n;
pub(crate) mod theme;

pub(crate) fn configure_source_theme(cx: &mut gpui_kit::App) {
    theme::initialize(cx);
}
pub(crate) mod book_access;
