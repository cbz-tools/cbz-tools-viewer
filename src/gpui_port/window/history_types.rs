use super::*;
pub(super) fn slideshow_interval_label(seconds: f32) -> String {
    if seconds.fract().abs() < f32::EPSILON {
        format!("{seconds:.0}s")
    } else {
        format!("{seconds:.1}s")
    }
}

pub(super) const GPUI_PREVIEW_SCRUB_BUCKET_COUNT: u16 = 16;
pub(super) const VIDEO_PREVIEW_SCENE_COUNT: u8 = 9;
pub(super) const VIDEO_PREVIEW_FIRST_SCENE_PERCENT: u8 = 10;
pub(super) const VIDEO_PREVIEW_STEP_PERCENT: u8 = 10;
pub(super) const PREVIEW_HOVER_DELAY: Duration = Duration::from_millis(300);
pub(super) const VIDEO_PREVIEW_INTERVAL: Duration = Duration::from_millis(1_111);
pub(super) const LIBRARY_THUMB_CACHE_MAX_BYTES: usize = 256 * 1024 * 1024;

// Video posters are stored in the shared Library image cache under VideoFile.id;
// LibraryEntry::thumb_id() intentionally excludes videos for other domain paths.
pub(super) fn library_thumbnail_cache_id(entry: &LibraryEntry) -> Option<BookId> {
    match entry {
        LibraryEntry::VideoFile(video) => Some(video.id.clone()),
        LibraryEntry::Folder(_) => None,
        _ => entry.thumb_id(),
    }
}

pub(super) fn preview_id(entry: &LibraryEntry) -> Option<BookId> {
    match entry {
        LibraryEntry::VideoFile(meta) => Some(meta.id.clone()),
        LibraryEntry::Folder(_) => None,
        _ => entry.thumb_id(),
    }
}

pub(super) fn preview_needs_hover_delay(entry: &LibraryEntry) -> bool {
    matches!(
        entry,
        LibraryEntry::Archive(_)
            | LibraryEntry::FolderBook(_)
            | LibraryEntry::ImageFile(_)
            | LibraryEntry::VideoFile(_)
    )
}

pub(super) fn history_thumbnail_key_path(key: &str) -> Option<String> {
    let (without_exists, _) = key.rsplit_once(':')?;
    let (without_modified, _) = without_exists.rsplit_once(':')?;
    let (path, _) = without_modified.rsplit_once(':')?;
    Some(path.to_owned())
}

pub(super) fn history_thumbnail_cache_key(
    history: &HistoryEntry,
    current_entry: Option<&LibraryEntry>,
    exists: bool,
) -> Option<String> {
    let disk_metadata = current_entry
        .is_none()
        .then(|| std::fs::metadata(&history.path).ok())
        .flatten();
    let file_size = current_entry
        .map(LibraryEntry::size)
        .or(history.file_size)
        .or_else(|| disk_metadata.as_ref().map(std::fs::Metadata::len))?;
    let modified = current_entry
        .map(LibraryEntry::modified)
        .or_else(|| {
            history
                .modified_unix_ns
                .and_then(crate::session::unix_ns_to_system_time)
        })
        .or_else(|| disk_metadata.and_then(|meta| meta.modified().ok()));
    let modified_ns = modified
        .and_then(|time| {
            time.duration_since(std::time::UNIX_EPOCH)
                .ok()
                .map(|d| d.as_nanos())
        })
        .or(history.modified_unix_ns);
    Some(format!(
        "{}:{}:{}:{}",
        history.normalized_path,
        file_size,
        modified_ns.unwrap_or(0),
        u8::from(exists)
    ))
}

pub(super) fn normalized_history_path(path: &Path, stored_key: &str) -> String {
    if stored_key.is_empty() {
        crate::util::path_eq::normalize_path_for_selection(path)
    } else {
        stored_key.to_owned()
    }
}

pub(super) fn modal_input_blocked(
    confirmation: bool,
    settings: bool,
    rename: bool,
    properties: bool,
    group: bool,
    about: bool,
) -> bool {
    confirmation || settings || rename || properties || group || about
}

// Current visible demand for stale-result matching. Worker generations and
// result-wait ownership live in `ThumbTaskKey`/`outstanding_display_task_keys`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DisplayThumbTaskKey {
    pub(super) book_id: BookId,
    pub(super) path: PathBuf,
    pub(super) cover_setting: CoverSetting,
    pub(super) target_width: u16,
    pub(super) expected_size: u64,
    pub(super) expected_modified: Option<SystemTime>,
    pub(super) bypass_cache: bool,
}

impl DisplayThumbTaskKey {
    pub(super) fn from_task(task: &ThumbTask) -> Self {
        Self {
            book_id: task.book_id.clone(),
            path: task.path.to_path_buf(),
            cover_setting: task.cover_setting,
            target_width: task.target_width,
            expected_size: task.expected_size,
            expected_modified: task.expected_modified,
            bypass_cache: task.bypass_cache,
        }
    }

    pub(super) fn from_request_key(request_key: &ThumbTaskKey) -> Self {
        Self {
            book_id: request_key.book_id.clone(),
            path: request_key.path.to_path_buf(),
            cover_setting: request_key.cover_setting,
            target_width: request_key.target_width,
            expected_size: request_key.expected_size,
            expected_modified: request_key.expected_modified,
            bypass_cache: request_key.bypass_cache,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct BackgroundThumbnailJobsKey {
    pub(super) entries_revision: u64,
    pub(super) scan_generation: u64,
    pub(super) thumbnail_cache_revision: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ThumbnailKeepPlanKey {
    pub(super) requested_first: usize,
    pub(super) requested_last: usize,
    pub(super) visible_first: usize,
    pub(super) visible_last: usize,
    pub(super) visible_revision: u64,
    pub(super) thumbnail_cache_revision: u64,
    pub(super) viewport_width: u32,
    pub(super) viewport_height: u32,
    pub(super) thumb_width: u32,
    pub(super) thumb_height: u32,
    pub(super) columns: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct HistoryListCacheKey {
    pub(super) view: HistoryView,
    pub(super) entries_revision: u64,
    pub(super) history_revision: u64,
    pub(super) added_history_revision: u64,
    pub(super) display_metadata_revision: u64,
    pub(super) language: UiLanguage,
    pub(super) today: NaiveDate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct HistoryDemandKey {
    pub(super) list: HistoryListCacheKey,
    pub(super) cache_revision: u64,
    pub(super) scroll_y: u32,
    pub(super) viewport_height: u32,
}

#[derive(Clone)]
pub(super) enum HistoryListItem {
    DateHeader(String),
    Entry(Box<HistoryListEntry>),
}

#[derive(Clone)]
pub(super) struct HistoryListEntry {
    pub(super) history: HistoryEntry,
    pub(super) source: LibraryEntry,
    pub(super) title: String,
    pub(super) thumbnail_key: Option<String>,
    pub(super) reading_label: Option<String>,
    pub(super) source_exists: bool,
}

pub(super) struct HistoryListCache {
    pub(super) key: HistoryListCacheKey,
    pub(super) items: Rc<Vec<HistoryListItem>>,
    pub(super) row_sizes: HistoryRowSizes,
    pub(super) row_offsets: Rc<Vec<f32>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SelectedArchivePathsCacheKey {
    pub(super) entries_revision: u64,
    pub(super) visible_revision: u64,
    pub(super) selection_revision: u64,
}
