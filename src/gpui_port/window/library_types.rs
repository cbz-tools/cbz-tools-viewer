use super::*;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct VisibleArtifactDemandKey {
    pub(super) scroll_y: u32,
    pub(super) viewport_width: u32,
    pub(super) viewport_height: u32,
    pub(super) visible_revision: u64,
    pub(super) cache_revision: u64,
    pub(super) view_mode: LibraryViewMode,
    pub(super) thumb_width: u32,
    pub(super) thumb_height: u32,
    pub(super) columns: usize,
}

impl VisibleArtifactDemandKey {
    // Cache insertions can advance cache_revision without changing the demand range.
    // The reconcile key still compares every field; result pruning uses this narrower check.
    pub(super) fn same_demand(self, other: Self) -> bool {
        self.scroll_y == other.scroll_y
            && self.viewport_width == other.viewport_width
            && self.viewport_height == other.viewport_height
            && self.visible_revision == other.visible_revision
            && self.view_mode == other.view_mode
            && self.thumb_width == other.thumb_width
            && self.thumb_height == other.thumb_height
            && self.columns == other.columns
    }
}
pub(super) const LIBRARY_TOOLBAR_HEIGHT: f32 = crate::gpui_port::components::TOOLBAR_HEIGHT;
pub(super) const LIBRARY_TOPBAR_HEIGHT: f32 = LIBRARY_TOOLBAR_HEIGHT;
pub(super) const HISTORY_DATE_HEADER_HEIGHT: f32 = 24.;
pub(super) const HISTORY_ROW_HEIGHT: f32 = 72.;
pub(super) const LIBRARY_LEFT_PANE_DEFAULT_WIDTH: f32 = 300.0;
pub(super) const LIBRARY_LEFT_PANE_MIN_WIDTH: f32 = 240.0;
pub(super) const LIBRARY_GRID_MIN_WIDTH: f32 = 320.0;
pub(super) const LIBRARY_TOOLBAR_SEARCH_WIDTH: f32 = 200.0;
pub(super) const LIBRARY_TOOLBAR_SEARCH_MIN_WIDTH: f32 = 128.0;
pub(super) const LIBRARY_TOOLBAR_SORT_CRITERION_WIDTH: f32 = 104.0;
pub(super) const LIBRARY_TOOLBAR_MODE_GROUP_WIDTH: f32 =
    crate::gpui_port::components::TOOLBAR_BUTTON_SIZE;
pub(super) const LIBRARY_TOOLBAR_SORT_GROUP_WIDTH: f32 = LIBRARY_TOOLBAR_SORT_CRITERION_WIDTH
    + crate::gpui_port::components::TOOLBAR_ITEM_GAP
    + crate::gpui_port::components::TOOLBAR_BUTTON_SIZE;
pub(super) const LIBRARY_LEFT_PANE_RESET_RADIUS: f32 = 6.0;
pub(super) const LIBRARY_LEFT_PANE_DRAG_THRESHOLD: f32 = 6.0;
pub(super) const LIBRARY_GRID_GAP: f32 = 10.0;
pub(super) const LIBRARY_GRID_ROW_SPACING: f32 = 3.0;
pub(super) const LIBRARY_GRID_SCROLLBAR_WIDTH: f32 = 14.0;
pub(super) const HISTORY_THUMBNAIL_MAX_ATTEMPTS: u8 = 3;
pub(super) const THUMBNAIL_DROP_RETRY_DELAYS: [Duration; 4] = [
    Duration::from_millis(16),
    Duration::from_millis(64),
    Duration::from_millis(256),
    Duration::from_secs(1),
];
pub(super) const VIEWER_WHEEL_LINE_SCROLL_SPEED: f32 = 40.0;
pub(super) const LIBRARY_KEY_CONTEXT: &str = "Library";
pub(super) const LIBRARY_GRID_KEY_CONTEXT: &str = "LibraryGrid";
pub(super) const LIBRARY_INLINE_RENAME_KEY_CONTEXT: &str = "LibraryInlineRename";
pub(super) const LIBRARY_GRID_INLINE_RENAME_KEY_CONTEXT: &str = "LibraryGridInlineRename";

pub(super) struct RenameTarget {
    pub(super) path: PathBuf,
    pub(super) book_id: BookId,
    pub(super) revision: SourceRevision,
    pub(super) physical_identity: LibraryPathIdentity,
    /// Inline rename is valid only while the Details visible order is unchanged.
    pub(super) visible_revision: Option<u64>,
}

pub(super) struct InlineRename {
    pub(super) target: RenameTarget,
    pub(super) input: Entity<InputState>,
    pub(super) _subscription: Subscription,
    pub(super) generation: u64,
    pub(super) invalid: bool,
}

pub(super) enum RenameCommitOutcome {
    InvalidName,
    TargetChanged,
    Completed,
    Failed,
}

pub(super) struct LibraryNotification;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GridSelectionDirection {
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    RowStart,
    RowEnd,
    ColumnStart,
    ColumnEnd,
    ListStart,
    ListEnd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LibraryShortcutKind {
    BeginPathEdit,
    FocusSearch,
    SelectAll,
    Rename,
    Delete,
    NavigateBack,
    NavigateForward,
    NavigateParent,
    OpenProperties,
    Reload,
    OpenSelected,
    MoveGrid {
        direction: GridSelectionDirection,
        extend: bool,
    },
}

#[derive(Clone, Debug, PartialEq, gpui_kit::Action)]
#[action(no_json)]
pub(super) struct LibraryShortcut {
    pub(super) kind: LibraryShortcutKind,
}
