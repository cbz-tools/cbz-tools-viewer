//! GPUI windows for the Original Library and Viewer runtime.
//! These are independent processes, matching the Original's ownership model.
//! Both screens use their existing scanner, settings stores and worker engines.

use chrono::{Local, NaiveDate, TimeZone};
use std::{
    cell::Cell,
    collections::{HashMap, HashSet, VecDeque},
    path::{Component, Path, PathBuf},
    sync::{Arc, OnceLock, mpsc},
    time::{Duration, Instant, SystemTime},
};

use super::{
    file_actions,
    folder_tree::{FolderTreeState, TreeRow},
    i18n::{TextKey, format_page_count_label, tr},
    ipc_bridge::{
        LibraryIpcRequest, create_library_server, start_library_server, start_viewer_client,
    },
    library_model::{LibraryModel, LibraryScope},
    viewer_model::{
        BoundaryPreviewDirection, L2ReadyUnavailable, SpadTargetLayoutSettings, ViewerDocument,
        ViewerDocumentOpenOptions,
    },
};
use crate::domain::viewer_policy::gpu_texture_limit::{
    SAFE_FALLBACK_MAX_TEXTURE_SIDE, texture_dimensions_fit,
};
use crate::{
    domain::{
        app_settings::{
            AppSettings, LibraryCardSelectionStyle, LibraryHudMode, LibraryHudStyle,
            LibraryViewMode, ReadingDirection, THUMB_DISPLAY_MAX, THUMB_DISPLAY_MIN,
            THUMB_DISPLAY_STEP, UiLanguage, ViewerOpenMode, ViewerQuality,
        },
        archive::{BookId, LibraryEntry},
        archive_settings::{
            CoverSetting, ReadingState, SLIDESHOW_INTERVAL_CHOICES, SettingsStore, SpreadMode,
            book_settings_path_ref,
        },
        filename_parser::{FilenamePartRole, parse_filename},
        ipc_contract::{
            AdjacentBook, AdjacentBooksKind, DeleteAndNextSpadTargets, ImageOrderSnapshot,
            IpcErrorCode, LibraryToViewer, ViewerBookState, ViewerFavoriteState, ViewerToLibrary,
        },
        page_map::SourceRevision,
        performance::{PerformanceResources, mib_to_bytes, split_mib_evenly},
        viewer_policy::{
            gpu_warmup::{order_gpu_warmup_candidates, plan_gpu_warmup, resolve_future_candidate},
            working_set::{
                GpuTextureEntrySnapshot, PageRenderSignatureKey, page_render_signature_rank,
            },
        },
    },
    infra::added_history_store::{AddedHistorySaveOutcome, AddedHistoryStore},
    infra::system_resources::detect_pc_resources,
    infra::{
        archive::folder::FolderImageReader,
        cache::{
            artifact_failure::{ArtifactFailureDiskCache, ArtifactKind},
            disk::DiskCache,
        },
        favorite_store::FavoriteStore,
        fs::scanner::{SourceSnapshot, scan_dir_with_hot_path_indexes},
        image::decode::{DecodedImage, FrameData},
        library_watch::LibraryChangeWatcher,
        page_map::coordinator::PageMapStatus,
        web_search,
        worker::external_tool_worker::{
            ExternalToolRunRequest, ExternalToolRunResult, ExternalToolWorker,
        },
        worker::thumb_worker::{
            AnimatedPreviewFailed, AnimatedPreviewReady, AnimatedPreviewTask,
            AnimatedPreviewUnavailable, BackgroundArtifactJob, ReadyThumb, StaticPreviewFailed,
            StaticPreviewReady, StaticPreviewTask, ThumbTask, ThumbTaskKey, ThumbWorker,
            VideoPreviewFailed, VideoPreviewReady, VideoPreviewTask, VideoReady, VideoThumbTask,
            WorkerMsg,
        },
    },
    launch::{LaunchOptions, StartupMode},
    repaint::RepaintNotifier,
    session::{HistoryEntry, HistoryView, LeftPaneTab, SessionState},
};
use anyhow::Result;
use gpui_kit::assets::IconName as AssetIconName;
use gpui_kit::base::{
    Disableable, InteractiveElementExt as _, Selectable, Slider as BaseSlider, SliderIndicator,
    SliderTrack, VirtualListScrollHandle, v_virtual_list,
};
use gpui_kit::component::{
    FocusableExt as _, Icon, Sizable, Size, WindowExt as _,
    button::{Button, ButtonCustomVariant, ButtonVariants},
    input::{Input, InputEvent, InputState},
    menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem},
    notification::Notification,
    resizable::{ResizablePanelEvent, ResizableState, h_resizable, resizable_panel},
    scroll::{ScrollableElement, Scrollbar, ScrollbarMode},
    slider::{SliderEvent, SliderState, SliderValue},
    spinner::Spinner,
    tab::{Tab, TabBar, TabVariant},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AppContext, AsyncApp, Bounds, ClickEvent, ClipboardItem,
    Context, DismissEvent, Div, ElementId, Entity, EventEmitter, ExternalDragPayload,
    ExternalPaths, FileDragPaths, FocusHandle, Focusable, Font, Hsla, InteractiveElement,
    IntoElement, KeyBinding, KeyDownEvent, MouseButton, MouseMoveEvent, NavigationDirection,
    ObjectFit, ParentElement, Render, RenderImage, ScrollDelta, ScrollEvent, ScrollSource,
    StatefulInteractiveElement, Styled, StyledImage, Subscription, TextRun, TitlebarOptions,
    WeakEntity, Window, WindowBounds, WindowOptions, application, div, img, point, px, relative,
    rgb, rgba, size,
};
use image::{Delay, Frame, RgbaImage};
use lru::LruCache;
use parking_lot::RwLock;
use std::rc::Rc;

#[path = "window/menus.rs"]
mod menus;
#[path = "window/thumbnail_results.rs"]
mod thumbnail_results;
#[path = "window/viewer.rs"]
mod viewer;
use menus::add_library_card_context_menu;
use viewer::{ResolvedViewerPage, ViewerWindow};

const VIEWER_WINDOW_PROGRESS_HEIGHT: f32 = 36.0;
const VIEWER_FULLSCREEN_PROGRESS_HEIGHT: f32 = 34.0;
const VIEWER_FULLSCREEN_TOP_MARGIN: f32 = 15.0;
const VIEWER_FULLSCREEN_BOTTOM_REGION: f32 = 56.0;
const VIEWER_FULLSCREEN_HOVER_PADDING: f32 = 16.0;
const VIEWER_PENDING_PLACEHOLDER_DELAY: Duration = Duration::from_millis(150);
const MAX_THUMB_IMAGE_RESULTS_PER_UPDATE: usize = 48;
const MAX_WORKER_MESSAGES_PER_UPDATE: usize = 2048;
type LibraryGridRowSizesKey = (u64, usize, u32);
type LibraryGridRowSizes = Rc<Vec<gpui_kit::Size<gpui_kit::Pixels>>>;
type HistoryRowSizes = Rc<Vec<gpui_kit::Size<gpui_kit::Pixels>>>;

#[path = "window/library_types.rs"]
mod library_types;
use library_types::*;
#[path = "window/library_keybindings.rs"]
mod library_keybindings;
use library_keybindings::*;
#[path = "window/library_grid.rs"]
mod library_grid;
use library_grid::*;
#[path = "window/image_render.rs"]
mod image_render;
use image_render::*;
#[path = "window/filename_tokens.rs"]
mod filename_tokens;
use filename_tokens::*;
#[path = "window/viewer_layout.rs"]
mod viewer_layout;
use viewer_layout::*;
#[path = "window/history_types.rs"]
mod history_types;
use history_types::*;
#[path = "window/library_thumbnail_store.rs"]
mod library_thumbnail_store;
use library_thumbnail_store::LibraryThumbnailStore;
#[path = "window/viewer_launch.rs"]
mod viewer_launch;
use viewer_launch::*;
#[path = "window/library_components.rs"]
mod library_components;
pub(super) use library_components::dialog_close_icon;
use library_components::*;
#[path = "window/dialogs.rs"]
mod dialogs;
use dialogs::*;
#[path = "window/ipc_types.rs"]
mod ipc_types;
#[path = "window/library_dialogs.rs"]
mod library_dialogs;
#[path = "window/library_filter.rs"]
mod library_filter;
#[path = "window/library_grid_entity.rs"]
mod library_grid_entity;
#[path = "window/library_history_entity.rs"]
mod library_history_entity;
#[path = "window/library_toolbar.rs"]
mod library_toolbar;
#[path = "window/library_tree.rs"]
mod library_tree;
use ipc_types::*;

#[path = "window/library_window_state.rs"]
mod library_window_state;
pub(super) use library_window_state::LibraryWindow;
use library_window_state::*;

#[path = "window/library_window_helpers.rs"]
mod library_window_helpers;
use library_window_helpers::*;

#[path = "window/library_card_actions.rs"]
mod library_card_actions;
#[path = "window/library_cards.rs"]
mod library_cards;
#[path = "window/library_file_ops.rs"]
mod library_file_ops;
#[path = "window/library_history.rs"]
mod library_history;
#[path = "window/library_ipc.rs"]
mod library_ipc;
#[path = "window/library_left_pane.rs"]
mod library_left_pane;
#[path = "window/library_lifecycle.rs"]
mod library_lifecycle;
#[path = "window/library_preview.rs"]
mod library_preview;
#[path = "window/library_render_controls.rs"]
mod library_render_controls;
#[path = "window/library_scan.rs"]
mod library_scan;
#[path = "window/library_shortcuts.rs"]
mod library_shortcuts;
#[path = "window/library_thumbnails.rs"]
mod library_thumbnails;

#[path = "window/library_render.rs"]
mod library_render;

#[path = "window/entry.rs"]
mod entry;
pub use entry::run;
