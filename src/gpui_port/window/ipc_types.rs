use super::*;

#[derive(Clone)]
pub(super) enum PendingViewerRequest {
    ViewerState {
        path: PathBuf,
        generation: u64,
    },
    Favorite {
        path: PathBuf,
        generation: u64,
        previous: ViewerFavoriteState,
    },
    FilterState,
    ApplyFilter,
    ClearFilter,
    Adjacent {
        kind: AdjacentBooksKind,
        source: PathBuf,
        generation: u64,
    },
    Navigation {
        navigation_generation: u64,
        forward: bool,
    },
    DeleteDialogProbe {
        source: PathBuf,
        generation: u64,
        revision: crate::domain::page_map::SourceRevision,
    },
    DeleteBook {
        source: PathBuf,
        generation: u64,
        next_book: bool,
    },
    RebuildPages {
        source: PathBuf,
        generation: u64,
    },
    ReadingSession {
        generation: u64,
    },
}

#[derive(Clone)]
pub(super) struct ExternalToolFeedback {
    pub(super) tool_index: usize,
    pub(super) path: PathBuf,
    pub(super) succeeded: bool,
    pub(super) success_until: Option<Instant>,
}

#[derive(Clone)]
pub(super) struct LibraryNavigationEntry {
    pub(super) directory: PathBuf,
    pub(super) selected_path: Option<PathBuf>,
    pub(super) scroll_y: f32,
}

#[derive(Clone)]
pub(super) struct PreviewPointerContext {
    pub(super) book_id: BookId,
    pub(super) in_title_hud: bool,
    pub(super) normalized_x: f32,
    pub(super) screen_x: f32,
    pub(super) screen_y: f32,
}
