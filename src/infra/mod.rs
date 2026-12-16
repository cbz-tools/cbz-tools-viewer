pub(crate) mod added_history_store;
mod app_settings_store;
pub(crate) mod display_language;
pub(crate) use app_settings_store::app_settings_resolution::resolve_performance_settings;
pub mod archive;
pub mod cache;
pub mod config_io;
pub mod favorite_store;
pub mod fs;
pub mod image;
pub mod ipc;
pub(crate) mod library_watch;
pub mod page_map;
pub mod system_resources;
pub(crate) mod video_frame;
pub mod web_search;
pub mod worker;

pub mod kind_group_store;
