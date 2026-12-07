//! Library query and state helpers used by the GPUI adapter.
//!
//! Source mapping:
//! - src/ui/library.rs (filter, selection, navigation, thumbnail orchestration)
//! - src/ui/virtual_grid.rs (sorting/selection, virtual rows)
//! - src/infra/{fs/scanner,favorite_store,kind_group_store}.rs
//! - src/session.rs, src/domain/archive_settings.rs
//!
//! This is the model for the GPUI port, *not* a substitute file scanner:
//! we call the same scanner and persistent stores as the original UI.

use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, RwLock},
    time::{SystemTime, UNIX_EPOCH},
};

use crate::domain::library_query::LibraryQuery;
use crate::{
    domain::{
        archive::{BookId, LibraryEntry},
        archive_settings::{
            CoverSetting, ReadingState, SettingsStore, SpreadMode, book_settings_path_ref,
        },
        filename_parser::{FilenamePartRole, parse_filename},
        kind_group::KindGroupConfig,
        page_map::SourceRevision,
        sort::{SortKey, SortOrder},
    },
    infra::{
        favorite_store::{FavoriteState, FavoriteStore},
        fs::scanner::SourceSnapshot,
        kind_group_store,
    },
    session::{HistoryView, LeftPaneTab, SessionState},
    util::path_eq::normalize_path_for_override,
};
use anyhow::Result;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum LibraryScope {
    #[default]
    Any,
    Favorites,
    Unread,
    Reading,
    Read,
    Extension(String),
    Uncategorized,
    NamedGroup(String),
}

#[derive(Default)]
struct FilterCountSnapshot {
    favorite_count: usize,
    reading_unread_count: usize,
    reading_reading_count: usize,
    reading_read_count: usize,
    extension_counts: Vec<(String, usize)>,
    direct_group_counts: HashMap<String, usize>,
    group_counts: HashMap<String, usize>,
    top_groups: Vec<String>,
    uncategorized_count: usize,
}

fn aggregate_group_counts(
    direct_group_counts: &HashMap<String, usize>,
    children_by_group: &HashMap<String, Vec<String>>,
    groups: &HashSet<String>,
) -> HashMap<String, usize> {
    fn count_group(
        group: &str,
        direct_group_counts: &HashMap<String, usize>,
        children_by_group: &HashMap<String, Vec<String>>,
        memo: &mut HashMap<String, usize>,
    ) -> usize {
        if let Some(count) = memo.get(group) {
            return *count;
        }
        let mut count = *direct_group_counts.get(group).unwrap_or(&0);
        if let Some(children) = children_by_group.get(group) {
            for child in children {
                count += count_group(child, direct_group_counts, children_by_group, memo);
            }
        }
        memo.insert(group.to_owned(), count);
        count
    }

    let mut group_counts = direct_group_counts.clone();
    let mut memo = HashMap::new();
    for group in groups {
        let count = count_group(group, direct_group_counts, children_by_group, &mut memo);
        group_counts.insert(group.clone(), count);
    }
    group_counts
}

fn sort_library_entry_indices(
    entries: &[LibraryEntry],
    sort_key: &SortKey,
    sort_order: &SortOrder,
    indices: &mut [usize],
) {
    indices.sort_by(|&left, &right| {
        let a = &entries[left];
        let b = &entries[right];
        let comparison = match sort_key {
            SortKey::NameNatural => crate::util::natural_sort::compare(a.title(), b.title()),
            SortKey::Modified => a.modified().cmp(&b.modified()),
            SortKey::Extension => {
                let extension_order = compare_library_extensions(a, b);
                if extension_order == std::cmp::Ordering::Equal {
                    crate::util::natural_sort::compare(a.title(), b.title())
                } else {
                    if sort_order == &SortOrder::Desc {
                        extension_order.reverse()
                    } else {
                        extension_order
                    }
                }
            }
            SortKey::Size => a.size().cmp(&b.size()),
            SortKey::PageCount => a.page_count().cmp(&b.page_count()),
        };
        if sort_key != &SortKey::Extension && sort_order == &SortOrder::Desc {
            comparison.reverse()
        } else {
            comparison
        }
    });
}

fn compare_library_extensions(left: &LibraryEntry, right: &LibraryEntry) -> std::cmp::Ordering {
    fn extension(entry: &LibraryEntry) -> Cow<'_, str> {
        if matches!(entry, LibraryEntry::Folder(_) | LibraryEntry::FolderBook(_)) {
            Cow::Borrowed("")
        } else {
            entry
                .path()
                .extension()
                .map(|extension| extension.to_string_lossy())
                .unwrap_or(Cow::Borrowed(""))
        }
    }

    let left = extension(left);
    let right = extension(right);
    left.chars()
        .flat_map(char::to_lowercase)
        .cmp(right.chars().flat_map(char::to_lowercase))
}

/// The complete sorted entry order supplies adjacent-book navigation, including
/// entries hidden by the active keyword or Library scope.
pub struct LibraryModel {
    pub root: PathBuf,
    pub entries: Vec<LibraryEntry>,
    entries_revision: u64,
    entry_index_revision: Option<u64>,
    history_revision: u64,
    entry_index_by_id: HashMap<BookId, usize>,
    pub visible: Vec<usize>,
    visible_revision: u64,
    visible_index_by_id: HashMap<BookId, usize>,
    pub previous_navigation_books: Vec<PathBuf>,
    pub(crate) navigation_snapshot: NavigationSnapshotReader,
    navigation_resume: bool,
    navigation_policy_revision: u64,
    navigation_thumbnail_failures: HashSet<BookId>,
    thumbnail_state_ids: HashSet<BookId>,
    pub selected: HashSet<BookId>,
    /// Primary selected entry, used by Enter, keyboard navigation and session restore.
    pub primary: Option<BookId>,
    /// Range-selection anchor; it intentionally differs from `primary` after Shift selection.
    pub anchor: Option<BookId>,
    select_all_active: bool,
    selection_revision: u64,
    pub keyword: String,
    query: LibraryQuery,
    pub scope: LibraryScope,
    pub sort_key: SortKey,
    pub sort_order: SortOrder,
    pub favorites_only: bool,
    pub is_scanning: bool,
    pub scan_generation: u64,
    pub source_snapshots: HashMap<BookId, SourceSnapshot>,
    pub static_page_counts: HashMap<BookId, (SourceRevision, usize)>,
    static_page_map_memo_epoch: u64,
    pub favorites: FavoriteStore,
    pub groups: KindGroupConfig,
    pub groups_error: Option<String>,
    pub book_settings: SettingsStore,
    cover_settings_revision: u64,
    filter_counts: FilterCountSnapshot,
    filter_counts_key: Option<(u64, u64)>,
    filter_metadata_revision: u64,
    pub session: SessionState,
}

impl LibraryModel {
    pub fn restore() -> Self {
        let mut session = SessionState::load();
        let mut favorite_dirs = Vec::new();
        for favorite in std::mem::take(&mut session.favorite_dirs) {
            let path = PathBuf::from(favorite);
            if !path.is_dir() {
                continue;
            }
            let path = crate::infra::fs::normalize_dir_path(path);
            if !favorite_dirs.contains(&path) {
                favorite_dirs.push(path);
            }
        }
        session.favorite_dirs = favorite_dirs
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        let root = session
            .last_dir
            .as_ref()
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
            .map(crate::infra::fs::normalize_dir_path)
            .unwrap_or_default();
        let keyword = session.filter_text.clone();
        let query = LibraryQuery::parse(&keyword);
        let sort_key = session.parse_sort_key();
        let sort_order = session.parse_sort_order();
        let (groups, groups_error) = match kind_group_store::load() {
            Ok(groups) => (groups, None),
            Err(error) => (KindGroupConfig::default(), Some(error)),
        };
        Self {
            root,
            entries: Vec::new(),
            entries_revision: 0,
            entry_index_revision: None,
            history_revision: 0,
            entry_index_by_id: HashMap::new(),
            visible: Vec::new(),
            visible_revision: 0,
            visible_index_by_id: HashMap::new(),
            previous_navigation_books: Vec::new(),
            navigation_snapshot: Arc::default(),
            navigation_resume: false,
            navigation_policy_revision: 0,
            navigation_thumbnail_failures: HashSet::new(),
            thumbnail_state_ids: HashSet::new(),
            selected: HashSet::new(),
            primary: None,
            anchor: None,
            select_all_active: false,
            selection_revision: 0,
            keyword,
            query,
            scope: LibraryScope::Any,
            sort_key,
            sort_order,
            favorites_only: false,
            is_scanning: false,
            scan_generation: 0,
            source_snapshots: HashMap::new(),
            static_page_counts: HashMap::new(),
            static_page_map_memo_epoch: 0,
            favorites: FavoriteStore::load(),
            groups,
            groups_error,
            book_settings: SettingsStore::load(),
            cover_settings_revision: 0,
            filter_counts: FilterCountSnapshot::default(),
            filter_counts_key: None,
            filter_metadata_revision: 0,
            session,
        }
    }

    pub fn begin_directory_load(&mut self, root: PathBuf) {
        self.navigation_policy_revision = self.navigation_policy_revision.wrapping_add(1);
        self.previous_navigation_books = self.navigation_books();
        self.root = root.clone();
        self.entries.clear();
        self.entries_revision = self.entries_revision.wrapping_add(1);
        self.entry_index_by_id.clear();
        self.entry_index_revision = None;
        self.visible.clear();
        self.visible_revision = self.visible_revision.wrapping_add(1);
        self.visible_index_by_id.clear();
        self.source_snapshots.clear();
        self.invalidate_static_page_map_memo();
        self.thumbnail_state_ids.clear();
        self.filter_counts = FilterCountSnapshot::default();
        self.clear_selection();
        self.scope = LibraryScope::Any;
        self.favorites_only = false;
        self.session.last_dir = Some(root.to_string_lossy().into_owned());
        self.session.selected_path = None;
        self.scan_generation = 0;
        self.publish_navigation_snapshot();
    }

    pub(crate) fn static_page_map_memo_epoch(&self) -> u64 {
        self.static_page_map_memo_epoch
    }

    pub(crate) fn static_page_map_memo_snapshot(&self) -> HashMap<BookId, (SourceRevision, usize)> {
        self.static_page_counts
            .iter()
            .filter(|(id, (revision, _))| {
                self.source_snapshots.get(*id).is_some_and(|snapshot| {
                    *revision == SourceRevision::from_file_state(snapshot.size, snapshot.modified)
                })
            })
            .map(|(id, (revision, page_count))| (id.clone(), (revision.clone(), *page_count)))
            .collect()
    }

    pub(crate) fn apply_scanned_static_page_map_counts(
        &mut self,
        static_page_counts: HashMap<BookId, (SourceRevision, usize)>,
        scan_memo_epoch: u64,
    ) {
        if scan_memo_epoch == self.static_page_map_memo_epoch {
            self.static_page_counts = static_page_counts;
            return;
        }

        // A newer page-map result or cache mutation won the race with this scan.
        // Keep only its current-revision memos; do not reintroduce the scan's older
        // cache-only observations.
        self.static_page_counts.retain(|id, (revision, _)| {
            self.source_snapshots.get(id).is_some_and(|snapshot| {
                *revision == SourceRevision::from_file_state(snapshot.size, snapshot.modified)
            })
        });
    }

    pub(crate) fn apply_page_map_status(
        &mut self,
        book_id: BookId,
        source_revision: SourceRevision,
        failed: bool,
        page_count: Option<usize>,
    ) {
        if failed {
            self.static_page_counts.remove(&book_id);
        }
        if let Some(page_count) = page_count.filter(|page_count| *page_count > 0) {
            self.static_page_counts
                .insert(book_id, (source_revision, page_count));
        }
        self.static_page_map_memo_epoch = self.static_page_map_memo_epoch.saturating_add(1);
    }

    pub(crate) fn invalidate_static_page_map_memo(&mut self) {
        self.static_page_counts.clear();
        self.static_page_map_memo_epoch = self.static_page_map_memo_epoch.saturating_add(1);
    }

    pub(crate) fn remove_static_page_map_count(&mut self, book_id: &BookId) {
        self.static_page_counts.remove(book_id);
        self.static_page_map_memo_epoch = self.static_page_map_memo_epoch.saturating_add(1);
    }

    pub fn static_page_count(&self, entry: &LibraryEntry) -> Option<usize> {
        let id = match entry {
            LibraryEntry::Archive(book) => &book.id,
            LibraryEntry::FolderBook(folder) => &folder.id,
            _ => return None,
        };
        self.static_page_count_for_id(id)
    }

    pub(crate) fn static_page_count_for_id(&self, id: &BookId) -> Option<usize> {
        let snapshot = self.source_snapshots.get(id)?;
        let revision = SourceRevision::from_file_state(snapshot.size, snapshot.modified);
        self.static_page_counts
            .get(id)
            .filter(|(memo_revision, count)| memo_revision == &revision && *count > 0)
            .map(|(_, count)| *count)
    }

    pub fn set_filter(&mut self, keyword: String) {
        if self.keyword == keyword {
            return;
        }
        self.navigation_policy_revision = self.navigation_policy_revision.wrapping_add(1);
        self.query = LibraryQuery::parse(&keyword);
        self.keyword = keyword;
        self.session.filter_text = self.keyword.clone();
        self.rebuild_visible();
    }

    pub fn clear_filter_and_scope(&mut self) {
        if !self.keyword.is_empty() || self.scope != LibraryScope::Any {
            self.navigation_policy_revision = self.navigation_policy_revision.wrapping_add(1);
        }
        self.query = LibraryQuery::parse("");
        self.keyword.clear();
        self.session.filter_text.clear();
        self.favorites_only = false;
        self.scope = LibraryScope::Any;
        self.rebuild_visible();
    }

    pub fn set_sort(&mut self, key: SortKey, order: SortOrder) {
        if self.sort_key != key || self.sort_order != order {
            self.navigation_policy_revision = self.navigation_policy_revision.wrapping_add(1);
        }
        self.sort_key = key;
        self.sort_order = order;
        self.session.sort_key = crate::session::sort_key_to_str(&self.sort_key).to_owned();
        self.session.sort_order = crate::session::sort_order_to_str(&self.sort_order).to_owned();
        self.rebuild_visible_with_membership(false);
    }

    pub fn set_favorites_only(&mut self, enabled: bool) {
        if self.scope
            != if enabled {
                LibraryScope::Favorites
            } else {
                LibraryScope::Any
            }
        {
            self.navigation_policy_revision = self.navigation_policy_revision.wrapping_add(1);
        }
        self.favorites_only = enabled;
        self.scope = if enabled {
            LibraryScope::Favorites
        } else {
            LibraryScope::Any
        };
        self.rebuild_visible();
    }

    pub fn set_scope(&mut self, scope: LibraryScope) {
        if self.scope != scope {
            self.navigation_policy_revision = self.navigation_policy_revision.wrapping_add(1);
        }
        self.favorites_only = scope == LibraryScope::Favorites;
        self.scope = scope;
        self.rebuild_visible();
    }

    fn scope_matches(&self, entry: &LibraryEntry) -> bool {
        match &self.scope {
            LibraryScope::Any => true,
            LibraryScope::Favorites => self.is_favorite(entry),
            LibraryScope::Unread | LibraryScope::Reading | LibraryScope::Read => {
                if matches!(entry, LibraryEntry::Folder(_) | LibraryEntry::VideoFile(_)) {
                    return false;
                }
                let settings_path = book_settings_path_ref(entry.path());
                let reading = self.book_settings.get(settings_path).reading_state;
                match &self.scope {
                    LibraryScope::Unread => reading == ReadingState::Unread,
                    LibraryScope::Reading => reading == ReadingState::Reading,
                    LibraryScope::Read => reading == ReadingState::Read,
                    _ => unreachable!(),
                }
            }
            LibraryScope::Uncategorized => {
                if !matches!(entry, LibraryEntry::Archive(_)) {
                    return false;
                }
                self.group_for(entry).is_none()
            }
            LibraryScope::NamedGroup(name) => {
                self.group_for(entry).as_deref().is_some_and(|group| {
                    group == name
                        || self.groups.groups.get(name).is_some_and(|definition| {
                            definition.children.iter().any(|child| child == group)
                        })
                })
            }
            LibraryScope::Extension(extension) => {
                if !matches!(
                    entry,
                    LibraryEntry::Archive(_)
                        | LibraryEntry::ImageFile(_)
                        | LibraryEntry::VideoFile(_)
                ) {
                    return false;
                }
                entry
                    .path()
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case(extension))
            }
        }
    }

    pub fn group_for(&self, entry: &LibraryEntry) -> Option<String> {
        let LibraryEntry::Archive(meta) = entry else {
            return None;
        };
        let normalized_path = normalize_path_for_override(&meta.path);
        let parsed = parse_filename(&meta.title);
        let kind = parsed
            .parts
            .iter()
            .find(|part| part.role == FilenamePartRole::Kind)
            .map(|part| part.text.as_str());
        self.groups.resolve(&normalized_path, kind)
    }

    pub fn group_contains(&self, parent: &str, child: &str) -> bool {
        fn contains(
            groups: &KindGroupConfig,
            parent: &str,
            child: &str,
            visited: &mut HashSet<String>,
        ) -> bool {
            if parent == child {
                return true;
            }
            if !visited.insert(parent.to_owned()) {
                return false;
            }
            groups.groups.get(parent).is_some_and(|definition| {
                definition
                    .children
                    .iter()
                    .any(|next| contains(groups, next, child, visited))
            })
        }
        contains(&self.groups, parent, child, &mut HashSet::new())
    }

    pub fn group_count(&self, group: &str) -> usize {
        self.filter_counts
            .group_counts
            .get(group)
            .copied()
            .unwrap_or(0)
    }

    pub fn direct_group_count(&self, group: &str) -> usize {
        self.filter_counts
            .direct_group_counts
            .get(group)
            .copied()
            .unwrap_or(0)
    }

    pub fn direct_group_names(&self) -> impl Iterator<Item = &str> {
        self.filter_counts
            .direct_group_counts
            .keys()
            .map(String::as_str)
    }

    pub fn note_thumbnail_state(&mut self, entry: &LibraryEntry) -> bool {
        let id = match entry {
            LibraryEntry::FolderBook(folder) => &folder.id,
            LibraryEntry::ImageFile(image) => &image.id,
            _ => return false,
        };
        let inserted = self.thumbnail_state_ids.insert(id.clone());
        if inserted {
            self.filter_counts.uncategorized_count =
                self.filter_counts.uncategorized_count.saturating_add(1);
        }
        inserted
    }

    pub fn uncategorized_count(&self) -> usize {
        self.filter_counts.uncategorized_count
    }

    pub fn favorite_count(&self) -> usize {
        self.filter_counts.favorite_count
    }

    pub fn reading_count(&self, state: ReadingState) -> usize {
        match state {
            ReadingState::Unread => self.filter_counts.reading_unread_count,
            ReadingState::Reading => self.filter_counts.reading_reading_count,
            ReadingState::Read => self.filter_counts.reading_read_count,
        }
    }

    pub fn extension_counts(&self) -> &[(String, usize)] {
        &self.filter_counts.extension_counts
    }

    pub fn top_groups(&self) -> &[String] {
        &self.filter_counts.top_groups
    }

    pub fn reload_book_settings(&mut self) {
        let Some(cover_settings_changed) = self.book_settings.reload_if_changed() else {
            return;
        };
        if cover_settings_changed {
            self.cover_settings_revision = self.cover_settings_revision.wrapping_add(1);
        }
        self.mark_filter_metadata_changed();
        self.rebuild_filter_counts();
    }

    pub(crate) fn remove_book_settings_at_exact_path(&mut self, settings_path: &Path) {
        let old_cover = self.book_settings.get(settings_path).cover_setting;
        let old_reading = self.book_settings.get(settings_path).reading_state;
        self.book_settings.remove_path_from_memory(settings_path);
        if old_reading != self.book_settings.get(settings_path).reading_state {
            self.mark_filter_metadata_changed();
        }
        if old_cover != CoverSetting::default() {
            self.cover_settings_revision = self.cover_settings_revision.wrapping_add(1);
        }
    }

    pub(crate) fn rename_book_settings(&mut self, old_path: &Path, new_path: &Path) {
        let old_settings_path = book_settings_path_ref(old_path);
        let new_settings_path = book_settings_path_ref(new_path);
        let old_cover = self.book_settings.get(old_settings_path).cover_setting;
        let old_reading = self.book_settings.get(old_settings_path).reading_state;
        self.book_settings
            .rename_path_in_memory(old_settings_path, new_settings_path);
        let new_cover = self.book_settings.get(new_settings_path).cover_setting;
        if old_reading != self.book_settings.get(new_settings_path).reading_state {
            self.mark_filter_metadata_changed();
        }
        if old_cover != new_cover {
            self.cover_settings_revision = self.cover_settings_revision.wrapping_add(1);
        }
    }

    pub(crate) fn replace_book_settings_after_archive_edit(
        &mut self,
        old_path: &Path,
        new_path: &Path,
    ) -> anyhow::Result<()> {
        let old_settings_path = book_settings_path_ref(old_path).to_path_buf();
        let new_settings_path = book_settings_path_ref(new_path).to_path_buf();
        let old_cover = self.book_settings.get(&old_settings_path).cover_setting;
        let old_reading = self.book_settings.get(&old_settings_path).reading_state;
        let old_target_cover = self.book_settings.get(&new_settings_path).cover_setting;
        let old_target_reading = self.book_settings.get(&new_settings_path).reading_state;
        let result = self
            .book_settings
            .replace_path_after_archive_edit(old_path, new_path);
        let rebuilt_settings = self.book_settings.get(&new_settings_path);
        if old_cover != rebuilt_settings.cover_setting
            || old_target_cover != rebuilt_settings.cover_setting
        {
            self.cover_settings_revision = self.cover_settings_revision.wrapping_add(1);
        }
        if old_reading != rebuilt_settings.reading_state
            || old_target_reading != rebuilt_settings.reading_state
        {
            self.mark_filter_metadata_changed();
            self.rebuild_filter_counts();
        }
        result
    }

    pub(crate) fn rename_group_override(&mut self, old_path: &Path, new_path: &Path) {
        let old_key = normalize_path_for_override(old_path);
        let new_key = normalize_path_for_override(new_path);
        if let Some(group) = self.groups.overrides.remove(&old_key) {
            self.groups.overrides.insert(new_key, group);
            self.mark_filter_metadata_changed();
        }
    }

    pub(crate) fn remove_group_override(&mut self, path: &Path) {
        if self
            .groups
            .overrides
            .remove(&normalize_path_for_override(path))
            .is_some()
        {
            self.mark_filter_metadata_changed();
        }
    }

    pub(crate) fn replace_entries(&mut self, entries: Vec<LibraryEntry>) {
        let old_navigation_books = self.navigation_books();
        let previous_navigation_books = self.previous_navigation_books.clone();
        self.entries = entries;
        self.entries_revision = self.entries_revision.wrapping_add(1);
        let new_navigation_books = self.navigation_books();
        self.previous_navigation_books =
            if old_navigation_books.is_empty() || old_navigation_books == new_navigation_books {
                previous_navigation_books
            } else {
                old_navigation_books
            };
    }

    pub(crate) fn remove_entries_by_paths(&mut self, paths: &[PathBuf]) -> bool {
        self.remove_matching_entries(paths, false)
    }

    pub(crate) fn remove_entries_under_paths(&mut self, paths: &[PathBuf]) -> bool {
        self.remove_matching_entries(paths, true)
    }

    fn remove_matching_entries(&mut self, paths: &[PathBuf], include_descendants: bool) -> bool {
        if paths.is_empty() {
            return false;
        }

        let normalized_paths = paths
            .iter()
            .map(|path| crate::util::path_eq::normalize_path_for_selection(path))
            .collect::<Vec<_>>();

        let old_navigation_books = self.navigation_books();
        let previous_navigation_books = self.previous_navigation_books.clone();
        let mut removed_ids = HashSet::new();
        let old_entries_len = self.entries.len();
        self.entries.retain(|entry| {
            let entry_path = crate::util::path_eq::normalize_path_for_selection(entry.path());
            let remove = normalized_paths.iter().any(|path| {
                entry_path == *path
                    || (include_descendants
                        && crate::util::path_eq::normalized_path_is_same_or_descendant(
                            &entry_path,
                            path,
                        ))
            });
            if remove && let Some(id) = Self::selection_id(entry) {
                removed_ids.insert(id);
            }
            !remove
        });
        if self.entries.len() == old_entries_len {
            return false;
        }

        self.static_page_map_memo_epoch = self.static_page_map_memo_epoch.saturating_add(1);
        self.entries_revision = self.entries_revision.wrapping_add(1);
        self.selected.retain(|id| !removed_ids.contains(id));
        if self
            .primary
            .as_ref()
            .is_some_and(|id| removed_ids.contains(id))
        {
            self.primary = None;
        }
        if self
            .anchor
            .as_ref()
            .is_some_and(|id| removed_ids.contains(id))
        {
            self.anchor = None;
        }
        self.select_all_active = false;
        self.source_snapshots
            .retain(|id, _| !removed_ids.contains(id));
        self.static_page_counts
            .retain(|id, _| !removed_ids.contains(id));
        self.thumbnail_state_ids
            .retain(|id| !removed_ids.contains(id));
        self.navigation_thumbnail_failures
            .retain(|id| !removed_ids.contains(id));

        self.visible.clear();
        let new_navigation_books = self.rebuild_visible_inner(true);
        self.previous_navigation_books = if old_navigation_books == new_navigation_books {
            previous_navigation_books
        } else {
            old_navigation_books
        };
        self.publish_navigation_order(new_navigation_books);
        true
    }

    pub(crate) fn register_rebuilt_entry(&mut self, old_path: &Path, rebuilt_entry: LibraryEntry) {
        self.static_page_map_memo_epoch = self.static_page_map_memo_epoch.saturating_add(1);
        let old_navigation_books = self.navigation_books();
        let previous_navigation_books = self.previous_navigation_books.clone();
        let rebuilt_path = rebuilt_entry.path().to_path_buf();
        let old_id = self
            .entries
            .iter()
            .find(|entry| {
                crate::util::path_eq::paths_equivalent_for_selection(entry.path(), old_path)
            })
            .and_then(Self::selection_id);
        let rebuilt_id = Self::selection_id(&rebuilt_entry);
        let mut replacement = Some(rebuilt_entry);
        let mut entries = Vec::with_capacity(self.entries.len());
        let mut replaced = false;
        for entry in self.entries.drain(..) {
            let is_rebuilt_book =
                crate::util::path_eq::paths_equivalent_for_selection(entry.path(), old_path)
                    || crate::util::path_eq::paths_equivalent_for_selection(
                        entry.path(),
                        rebuilt_path.as_path(),
                    );
            if is_rebuilt_book {
                if !replaced {
                    if let Some(rebuilt_entry) = replacement.take() {
                        entries.push(rebuilt_entry);
                    }
                    replaced = true;
                }
            } else {
                entries.push(entry);
            }
        }
        if let Some(rebuilt_entry) = replacement {
            entries.push(rebuilt_entry);
        }
        self.entries = entries;

        if let (Some(old_id), Some(rebuilt_id)) = (old_id.as_ref(), rebuilt_id.as_ref()) {
            if self.selected.remove(old_id) {
                self.selected.insert(rebuilt_id.clone());
            }
            if self.primary.as_ref() == Some(old_id) {
                self.primary = Some(rebuilt_id.clone());
            }
            if self.anchor.as_ref() == Some(old_id) {
                self.anchor = Some(rebuilt_id.clone());
            }
        }
        self.select_all_active = false;
        for id in old_id.iter().chain(rebuilt_id.iter()) {
            self.source_snapshots.remove(id);
            self.static_page_counts.remove(id);
            self.thumbnail_state_ids.remove(id);
            self.navigation_thumbnail_failures.remove(id);
        }

        if let Some(LibraryEntry::Archive(book)) = self.entries.iter().find(|entry| {
            crate::util::path_eq::paths_equivalent_for_selection(entry.path(), &rebuilt_path)
        }) {
            self.source_snapshots.insert(
                book.id.clone(),
                SourceSnapshot {
                    path: Arc::clone(&book.path),
                    size: book.size,
                    modified: Some(book.modified),
                },
            );
            self.static_page_counts.remove(&book.id);
        }
        self.entries_revision = self.entries_revision.wrapping_add(1);
        self.visible.clear();
        let new_navigation_books = self.rebuild_visible_inner(true);
        self.previous_navigation_books = if old_navigation_books == new_navigation_books {
            previous_navigation_books
        } else {
            old_navigation_books
        };
        self.publish_navigation_order(new_navigation_books);
    }

    pub(crate) fn entries_revision(&self) -> u64 {
        self.entries_revision
    }

    pub(crate) fn cover_settings_revision(&self) -> u64 {
        self.cover_settings_revision
    }

    pub(crate) fn display_metadata_revision(&self) -> u64 {
        self.filter_metadata_revision
    }

    pub fn refresh_groups(&mut self) -> Result<(), String> {
        match kind_group_store::load() {
            Ok(groups) => {
                self.groups = groups;
                self.groups_error = None;
                self.mark_filter_metadata_changed();
                self.rebuild_visible();
                Ok(())
            }
            Err(error) => {
                self.groups_error = Some(error.clone());
                Err(error)
            }
        }
    }

    pub fn assign_group(&mut self, paths: &[PathBuf], group: Option<&str>) -> Result<()> {
        let mut entries = Vec::new();
        let mut removals = Vec::new();
        for path in paths {
            let is_archive = self
                .entries
                .iter()
                .any(|item| matches!(item, LibraryEntry::Archive(_)) && item.path() == path);
            if !is_archive {
                continue;
            }
            let normalized = normalize_path_for_override(path);
            if let Some(group) = group {
                entries.push((normalized, group.to_owned()));
            } else {
                removals.push(normalized);
            }
        }
        let update_result = if let Some(group) = group {
            let result = kind_group_store::set_overrides_bulk(&entries);
            if let Err(error) = &result {
                log::warn!("[kind-group] override set error: {error}");
            }
            log::debug!(
                "[kind-group] override set files={} group={:?}",
                entries.len(),
                group
            );
            result.map_err(anyhow::Error::msg)
        } else {
            let result = kind_group_store::remove_overrides_bulk(&removals);
            if let Err(error) = &result {
                log::warn!("[kind-group] override remove error: {error}");
            }
            log::debug!("[kind-group] override cleared files={}", removals.len());
            result.map_err(anyhow::Error::msg)
        };
        let refresh_result = self.refresh_groups().map_err(anyhow::Error::msg);
        update_result.and(refresh_result)
    }

    pub fn pin_directory(&mut self, path: &Path) {
        let path_key = crate::util::path_eq::normalize_path_for_selection(path);
        if !self.session.favorite_dirs.iter().any(|existing| {
            crate::util::path_eq::normalize_path_for_selection(Path::new(existing)) == path_key
        }) {
            self.session
                .favorite_dirs
                .push(path.to_string_lossy().into_owned());
            self.persist_session();
        }
    }

    pub fn unpin_directory(&mut self, registration: &str) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.session
                .favorite_dirs
                .iter()
                .filter(|path| *path == registration)
                .count()
                == 1,
            "Directory registration changed"
        );
        self.session.favorite_dirs = SessionState::remove_directory_registration(registration)?;
        tracing::info!(path = registration, "library.folder_registration.removed");
        Ok(())
    }

    pub fn record_book_open(&mut self, path: &Path) {
        let opened_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or(0);
        self.session.push_history(path.to_path_buf(), opened_ms);
        self.touch_history_revision();
    }

    pub(crate) fn touch_history_revision(&mut self) {
        self.history_revision = self.history_revision.wrapping_add(1);
    }

    pub(crate) fn history_revision(&self) -> u64 {
        self.history_revision
    }

    pub fn switch_left_pane(&mut self, tab: LeftPaneTab) {
        self.session.left_pane_tab = tab;
        self.session.left_pane_visible = true;
        self.persist_session();
    }

    pub fn switch_history_view(&mut self, view: HistoryView) {
        self.session.history_view = view;
        self.persist_session();
    }

    pub fn change_left_pane_visibility(&mut self) {
        self.session.left_pane_visible = !self.session.left_pane_visible;
        self.persist_session();
    }

    pub fn rebuild_visible(&mut self) {
        self.rebuild_visible_with_membership(true);
    }

    fn rebuild_visible_with_membership(&mut self, rebuild_membership: bool) {
        let books = self.rebuild_visible_inner(rebuild_membership);
        self.publish_navigation_order(books);
    }

    fn rebuild_visible_inner(&mut self, rebuild_membership: bool) -> Vec<PathBuf> {
        self.rebuild_filter_counts();
        self.visible_revision = self.visible_revision.wrapping_add(1);
        let old_navigation_books = self.navigation_books();
        if rebuild_membership {
            self.visible = (0..self.entries.len())
                .filter(|&idx| {
                    let item = &self.entries[idx];
                    self.query.matches(item.title()) && self.scope_matches(item)
                })
                .collect();
        }
        sort_library_entry_indices(
            &self.entries,
            &self.sort_key,
            &self.sort_order,
            &mut self.visible,
        );
        if self.entry_index_revision != Some(self.entries_revision) {
            self.entry_index_by_id.clear();
            self.entry_index_by_id.reserve(self.entries.len());
            for (index, entry) in self.entries.iter().enumerate() {
                if let Some(id) = Self::selection_id(entry) {
                    self.entry_index_by_id.entry(id).or_insert(index);
                }
            }
            self.entry_index_revision = Some(self.entries_revision);
        }
        self.visible_index_by_id.clear();
        self.visible_index_by_id.reserve(self.visible.len());
        for (visible_at, &entry_index) in self.visible.iter().enumerate() {
            if let Some(id) = self.entries.get(entry_index).and_then(Self::selection_id) {
                self.visible_index_by_id.entry(id).or_insert(visible_at);
            }
        }
        if self.select_all_active {
            self.clear_selection();
        } else {
            let available: HashSet<BookId> = self
                .visible
                .iter()
                .filter_map(|&index| self.entries.get(index))
                .filter_map(Self::selection_id)
                .collect();
            self.selected.retain(|id| available.contains(id));
            if self
                .primary
                .as_ref()
                .is_some_and(|id| !available.contains(id))
            {
                self.primary = None;
            }
            if let Some(primary) = self.primary.as_ref() {
                self.selected.remove(primary);
            }
            if self.primary.is_none() {
                self.anchor = None;
            } else if self
                .anchor
                .as_ref()
                .is_none_or(|id| !available.contains(id))
            {
                self.anchor = self.primary.clone();
            }
        }
        let new_navigation_books = self.navigation_books();
        if old_navigation_books != new_navigation_books {
            self.previous_navigation_books = old_navigation_books;
        }
        new_navigation_books
    }

    fn rebuild_filter_counts(&mut self) {
        let key = (self.entries_revision, self.filter_metadata_revision);
        if self.filter_counts_key == Some(key) {
            return;
        }
        let mut favorite_count = 0;
        let mut reading_unread_count = 0;
        let mut reading_reading_count = 0;
        let mut reading_read_count = 0;
        let mut extension_counts = HashMap::<String, usize>::new();
        let mut direct_group_counts = HashMap::<String, usize>::new();
        let mut uncategorized_count = 0;
        let mut all_groups: HashSet<String> = self.groups.groups.keys().cloned().collect();
        let mut child_groups = HashSet::new();
        let mut children_by_group = HashMap::<String, Vec<String>>::new();

        for (parent, definition) in &self.groups.groups {
            for child in &definition.children {
                all_groups.insert(child.clone());
                child_groups.insert(child.clone());
                children_by_group
                    .entry(parent.clone())
                    .or_default()
                    .push(child.clone());
            }
        }

        for entry in &self.entries {
            if self.is_favorite(entry) {
                favorite_count += 1;
            }

            if !matches!(entry, LibraryEntry::Folder(_) | LibraryEntry::VideoFile(_)) {
                match self
                    .book_settings
                    .get(book_settings_path_ref(entry.path()))
                    .reading_state
                {
                    ReadingState::Unread => reading_unread_count += 1,
                    ReadingState::Reading => reading_reading_count += 1,
                    ReadingState::Read => reading_read_count += 1,
                }
            }

            if matches!(
                entry,
                LibraryEntry::Archive(_) | LibraryEntry::ImageFile(_) | LibraryEntry::VideoFile(_)
            ) && let Some(extension) = entry
                .path()
                .extension()
                .and_then(|name| name.to_str())
                .map(str::to_ascii_uppercase)
            {
                *extension_counts.entry(extension).or_default() += 1;
            }

            match entry {
                LibraryEntry::Archive(_) => {
                    if let Some(group) = self.group_for(entry) {
                        all_groups.insert(group.clone());
                        *direct_group_counts.entry(group).or_default() += 1;
                    } else {
                        uncategorized_count += 1;
                    }
                }
                LibraryEntry::FolderBook(folder)
                    if self.thumbnail_state_ids.contains(&folder.id) =>
                {
                    uncategorized_count += 1;
                }
                LibraryEntry::ImageFile(image) if self.thumbnail_state_ids.contains(&image.id) => {
                    uncategorized_count += 1;
                }
                _ => {}
            }
        }

        let group_counts =
            aggregate_group_counts(&direct_group_counts, &children_by_group, &all_groups);

        let mut top_groups: Vec<String> = all_groups
            .into_iter()
            .filter(|group| !child_groups.contains(group))
            .collect();
        top_groups.sort();
        let mut extension_counts: Vec<(String, usize)> = extension_counts.into_iter().collect();
        extension_counts.sort_by(|left, right| left.0.cmp(&right.0));

        self.filter_counts = FilterCountSnapshot {
            favorite_count,
            reading_unread_count,
            reading_reading_count,
            reading_read_count,
            extension_counts,
            direct_group_counts,
            group_counts,
            top_groups,
            uncategorized_count,
        };
        self.filter_counts_key = Some(key);
    }

    fn mark_filter_metadata_changed(&mut self) {
        self.filter_metadata_revision = self.filter_metadata_revision.wrapping_add(1);
    }

    fn navigation_books(&self) -> Vec<PathBuf> {
        self.visible
            .iter()
            .copied()
            .filter_map(|index| {
                let entry = self.entries.get(index)?;
                let is_navigation_book = matches!(
                    entry,
                    LibraryEntry::Archive(_) | LibraryEntry::FolderBook(_)
                );
                let failed = entry
                    .thumb_id_ref()
                    .is_some_and(|id| self.navigation_thumbnail_failures.contains(id));
                (is_navigation_book && !failed).then(|| entry.path().to_path_buf())
            })
            .collect()
    }

    pub fn set_navigation_thumbnail_failure(&mut self, id: &BookId, failed: bool) {
        if self.navigation_thumbnail_failures.contains(id) == failed {
            return;
        }

        let old_navigation_books = self.navigation_books();
        if failed {
            self.navigation_thumbnail_failures.insert(id.clone());
        } else {
            self.navigation_thumbnail_failures.remove(id);
        }
        let new_navigation_books = self.navigation_books();
        if old_navigation_books != new_navigation_books {
            self.previous_navigation_books = old_navigation_books;
        }
        self.publish_navigation_order(new_navigation_books);
    }

    pub fn clear_navigation_thumbnail_failures(&mut self) {
        if self.navigation_thumbnail_failures.is_empty() {
            return;
        }

        let old_navigation_books = self.navigation_books();
        self.navigation_thumbnail_failures.clear();
        let new_navigation_books = self.navigation_books();
        if old_navigation_books != new_navigation_books {
            self.previous_navigation_books = old_navigation_books;
        }
        self.publish_navigation_order(new_navigation_books);
    }

    pub fn visible_entry(&self, at: usize) -> Option<&LibraryEntry> {
        self.entries.get(*self.visible.get(at)?)
    }

    pub fn entry_for_selection(&self, id: &BookId) -> Option<&LibraryEntry> {
        self.entries.get(*self.entry_index_by_id.get(id)?)
    }

    pub fn visible_index_for_selection(&self, id: &BookId) -> Option<usize> {
        self.visible_index_by_id.get(id).copied()
    }

    pub fn selection_id(entry: &LibraryEntry) -> Option<BookId> {
        match entry {
            LibraryEntry::Folder(meta) | LibraryEntry::FolderBook(meta) => Some(meta.id.clone()),
            LibraryEntry::ImageFile(meta) => Some(meta.id.clone()),
            LibraryEntry::VideoFile(meta) => Some(meta.id.clone()),
            LibraryEntry::Archive(meta) => Some(meta.id.clone()),
        }
    }

    pub fn visible_count(&self) -> usize {
        self.visible.len()
    }

    /// Public `LibraryState::effective_selection` over the existing sorted
    /// visible-entry indices; selection storage remains keyed by stable IDs.
    pub fn effective_selection(&self) -> Vec<usize> {
        if !self.selected.is_empty() {
            let mut selected = self
                .visible
                .iter()
                .enumerate()
                .filter_map(|(at, &index)| {
                    self.entries
                        .get(index)
                        .and_then(Self::selection_id)
                        .filter(|id| self.selected.contains(id))
                        .map(|_| at)
                })
                .collect::<Vec<_>>();
            if let Some(primary) = self.primary.as_ref()
                && !self.selected.contains(primary)
                && let Some(primary_at) = self.visible_index_for_selection(primary)
            {
                selected.insert(0, primary_at);
            }
            selected
        } else {
            self.primary
                .as_ref()
                .and_then(|primary| self.visible_index_for_selection(primary))
                .into_iter()
                .collect()
        }
    }

    /// Public `LibraryState::context_target_indices` over sorted visible rows.
    pub fn context_target_indices(&self, visible_at: usize) -> Vec<usize> {
        let Some(id) = self.visible_entry(visible_at).and_then(Self::selection_id) else {
            return Vec::new();
        };
        if self.selected.contains(&id) || self.primary.as_ref() == Some(&id) {
            self.effective_selection()
        } else {
            vec![visible_at]
        }
    }

    pub(crate) fn visible_revision(&self) -> u64 {
        self.visible_revision
    }

    pub(crate) fn selection_revision(&self) -> u64 {
        self.selection_revision
    }

    pub(crate) fn mark_selection_changed(&mut self) {
        self.selection_revision = self.selection_revision.wrapping_add(1);
    }

    pub fn is_favorite(&self, entry: &LibraryEntry) -> bool {
        entry.is_favorite_target()
            && self
                .favorites
                .contains(&crate::util::path_eq::normalize_path_for_selection(
                    entry.path(),
                ))
    }

    pub fn toggle_favorite(&mut self, path: &Path) -> Option<FavoriteState> {
        if !path.exists() {
            log::warn!(
                "[favorite] toggle skipped because path does not exist: {}",
                path.display()
            );
            return None;
        }
        let result = self.favorites.toggle(path);
        let saved = self.favorites.save();
        if !saved {
            log::warn!(
                "[favorite] save failed after toggle; reloading favorites store path={}",
                path.display()
            );
            self.favorites = FavoriteStore::load();
        }
        self.mark_filter_metadata_changed();
        self.rebuild_visible();
        saved.then_some(result)
    }

    pub fn toggle_favorite_entry(&mut self, entry: &LibraryEntry) -> Option<FavoriteState> {
        if !entry.is_favorite_target() {
            return None;
        }
        if !entry.path().exists() {
            log::warn!(
                "[favorite] toggle skipped because path does not exist: {}",
                entry.path().display()
            );
            return None;
        }
        let result = match entry {
            LibraryEntry::Archive(book) => self.favorites.toggle(book.path.as_ref()),
            LibraryEntry::FolderBook(book) => {
                let modified = book
                    .modified
                    .duration_since(UNIX_EPOCH)
                    .ok()
                    .map(|duration| duration.as_secs())
                    .unwrap_or(0);
                self.favorites
                    .toggle_with_metadata(book.path.as_ref(), 0, modified)
            }
            LibraryEntry::Folder(_) | LibraryEntry::ImageFile(_) | LibraryEntry::VideoFile(_) => {
                return None;
            }
        };
        let saved = self.favorites.save();
        if !saved {
            log::warn!(
                "[favorite] save failed after toggle; reloading favorites store path={}",
                entry.path().display()
            );
            self.favorites = FavoriteStore::load();
        }
        self.mark_filter_metadata_changed();
        self.rebuild_visible();
        saved.then_some(result)
    }

    pub fn select_at(&mut self, visible_at: usize, extend: bool, toggle: bool) {
        let Some(entry) = self.visible_entry(visible_at) else {
            return;
        };
        let Some(id) = Self::selection_id(entry) else {
            return;
        };
        let range_anchor = if extend && !toggle {
            self.anchor
                .as_ref()
                .filter(|anchor| self.visible_index_for_selection(anchor).is_some())
                .or_else(|| {
                    self.primary
                        .as_ref()
                        .filter(|primary| self.visible_index_for_selection(primary).is_some())
                })
                .cloned()
        } else {
            None
        };
        if let Some(anchor) = range_anchor {
            let anchor_visible_at = self
                .visible_index_for_selection(&anchor)
                .expect("range anchor was checked against the visible entries");
            let lower = anchor_visible_at.min(visible_at);
            let upper = anchor_visible_at.max(visible_at);
            let mut selected = HashSet::with_capacity(upper - lower);
            for at in lower..=upper {
                if let Some(range_id) = self.visible_entry(at).and_then(Self::selection_id)
                    && range_id != id
                {
                    selected.insert(range_id);
                }
            }
            self.selected = selected;
            self.primary = Some(id);
            self.anchor = Some(anchor);
            self.select_all_active = false;
            self.mark_selection_changed();
            return;
        }
        if toggle {
            let was_selected = self.selected.contains(&id) || self.primary.as_ref() == Some(&id);
            if was_selected {
                self.selected.remove(&id);
                if self.primary.as_ref() == Some(&id) {
                    let next_primary = self
                        .visible
                        .iter()
                        .filter_map(|&index| self.entries.get(index))
                        .filter_map(Self::selection_id)
                        .find(|candidate| self.selected.contains(candidate));
                    if let Some(next_primary) = next_primary {
                        self.selected.remove(&next_primary);
                        self.primary = Some(next_primary);
                    } else {
                        self.primary = None;
                    }
                }
            } else {
                if let Some(primary) = self.primary.as_ref() {
                    self.selected.insert(primary.clone());
                }
                self.selected.insert(id.clone());
                self.primary = Some(id.clone());
            }
        } else {
            self.selected.clear();
            self.primary = Some(id.clone());
        }
        self.anchor = Some(id);
        self.select_all_active = false;
        self.mark_selection_changed();
    }

    pub fn select_all_visible(&mut self) {
        let Some(first) = self.visible_entry(0).and_then(Self::selection_id) else {
            self.clear_selection();
            return;
        };
        let primary = self
            .primary
            .as_ref()
            .filter(|id| {
                self.visible.iter().any(|&index| {
                    self.entries
                        .get(index)
                        .and_then(Self::selection_id)
                        .as_ref()
                        == Some(*id)
                })
            })
            .cloned()
            .unwrap_or(first);
        self.selected.clear();
        self.selected.extend(
            self.visible
                .iter()
                .filter_map(|&index| self.entries.get(index).and_then(Self::selection_id))
                .filter(|id| id != &primary),
        );
        self.primary = Some(primary.clone());
        self.anchor = Some(primary);
        self.select_all_active = true;
        self.mark_selection_changed();
    }

    pub fn clear_selection(&mut self) {
        self.selected.clear();
        self.primary = None;
        self.anchor = None;
        self.select_all_active = false;
        self.mark_selection_changed();
    }

    pub fn restore_selection_by_paths(
        &mut self,
        selected_paths: &HashSet<PathBuf>,
        selected_path: Option<&Path>,
        anchor_path: Option<&Path>,
    ) {
        let selected_path_key =
            selected_path.map(crate::util::path_eq::normalize_path_for_selection);
        let anchor_path_key = anchor_path.map(crate::util::path_eq::normalize_path_for_selection);
        let selected_paths_keys: HashSet<String> = selected_paths
            .iter()
            .map(|path| crate::util::path_eq::normalize_path_for_selection(path.as_path()))
            .collect();
        let entry_path_keys: Vec<String> = self
            .visible
            .iter()
            .filter_map(|index| self.entries.get(*index))
            .map(|entry| crate::util::path_eq::normalize_path_for_selection(entry.path()))
            .collect();

        self.selected.clear();
        let primary_at = selected_path_key.as_ref().and_then(|target_key| {
            entry_path_keys
                .iter()
                .position(|entry_key| entry_key == target_key)
        });
        self.primary = primary_at
            .and_then(|at| self.visible.get(at))
            .and_then(|index| self.entries.get(*index))
            .and_then(Self::selection_id);
        for (at, entry_key) in entry_path_keys.iter().enumerate() {
            if selected_paths_keys.contains(entry_key)
                && primary_at != Some(at)
                && let Some(id) = self
                    .visible
                    .get(at)
                    .and_then(|index| self.entries.get(*index))
                    .and_then(Self::selection_id)
            {
                self.selected.insert(id);
            }
        }
        self.anchor = anchor_path_key
            .as_ref()
            .and_then(|target_key| {
                entry_path_keys
                    .iter()
                    .position(|entry_key| entry_key == target_key)
            })
            .and_then(|at| self.visible.get(at))
            .and_then(|index| self.entries.get(*index))
            .and_then(Self::selection_id)
            .or_else(|| self.primary.clone());
        if self.primary.is_none() {
            self.anchor = None;
        }
        self.mark_selection_changed();
    }

    pub fn remove_from_selection(&mut self, id: &BookId) {
        self.selected.remove(id);
        if self.primary.as_ref() == Some(id) {
            let next_primary = self
                .visible
                .iter()
                .filter_map(|&index| self.entries.get(index))
                .filter_map(Self::selection_id)
                .find(|candidate| self.selected.contains(candidate));
            if let Some(next_primary) = next_primary {
                self.selected.remove(&next_primary);
                self.primary = Some(next_primary);
            } else {
                self.primary = None;
            }
        }
        if self.anchor.as_ref() == Some(id) {
            self.anchor = self.primary.clone();
        }
        self.select_all_active = false;
        self.mark_selection_changed();
    }

    /// Resolve DeleteAndNext from the same snapshot policy as Original: use the
    /// current sorted order when it still contains the current book, otherwise
    /// rebuild the supported-book order from the current directory.
    pub fn navigation_books_for_delete(&self, current_path: &Path) -> Vec<PathBuf> {
        let books = self.navigation_books();
        if books
            .iter()
            .any(|path| crate::util::path_eq::paths_equivalent_for_selection(path, current_path))
        {
            books
        } else {
            crate::util::book_nav::list_supported_navigation_books_in_dir(current_path)
        }
    }

    pub fn adjacent_books_after_removing_from_order(
        source_books: &[PathBuf],
        current_path: &Path,
        target_path: &Path,
    ) -> (Option<PathBuf>, Option<PathBuf>) {
        let mut books = source_books.to_vec();
        books.retain(|path| {
            !crate::util::path_eq::paths_equivalent_for_selection(path, current_path)
        });
        let Some(target_index) = books.iter().position(|path| {
            crate::util::path_eq::paths_equivalent_for_selection(path, target_path)
        }) else {
            return (None, None);
        };
        (
            books
                .iter()
                .take(target_index)
                .rev()
                .find(|path| path.exists())
                .cloned(),
            books
                .iter()
                .skip(target_index + 1)
                .find(|path| path.exists())
                .cloned(),
        )
    }

    pub(crate) fn set_navigation_resume(&mut self, resume: bool) {
        self.navigation_resume = resume;
        self.publish_navigation_snapshot();
    }

    pub(crate) fn publish_navigation_snapshot(&self) {
        self.publish_navigation_order(self.navigation_books());
    }

    fn publish_navigation_order(&self, books: Vec<PathBuf>) {
        let favorites = self.favorites.normalized_paths_snapshot();
        let published = self
            .navigation_snapshot
            .read()
            .expect("navigation snapshot lock")
            .clone();
        if published.policy_revision == self.navigation_policy_revision
            && published.books == books
            && published.previous_books == self.previous_navigation_books
            && published.favorites == favorites
            && published.resume == self.navigation_resume
        {
            return;
        }
        let snapshot = Arc::new(NavigationSnapshot {
            revision: published.revision.wrapping_add(1),
            policy_revision: self.navigation_policy_revision,
            books,
            previous_books: self.previous_navigation_books.clone(),
            favorites,
            resume: self.navigation_resume,
        });
        *self
            .navigation_snapshot
            .write()
            .expect("navigation snapshot lock") = snapshot;
    }

    pub fn reading_state(&self, path: &Path) -> ReadingState {
        self.book_settings
            .get(book_settings_path_ref(path))
            .reading_state
    }

    pub fn spread_mode(&self, path: &Path) -> SpreadMode {
        self.book_settings
            .get(book_settings_path_ref(path))
            .spread_mode
    }

    pub fn flush(&mut self) {
        self.book_settings.flush();
        self.persist_session();
    }

    fn persist_session(&self) {
        self.session.save_library_fields();
    }
}

pub(crate) type NavigationSnapshotReader = Arc<RwLock<Arc<NavigationSnapshot>>>;

#[derive(Default)]
pub(crate) struct NavigationSnapshot {
    pub revision: u64,
    policy_revision: u64,
    books: Vec<PathBuf>,
    previous_books: Vec<PathBuf>,
    pub favorites: HashSet<String>,
    pub resume: bool,
}

impl NavigationSnapshot {
    pub fn adjacent_books(&self, current_path: &Path) -> (Option<PathBuf>, Option<PathBuf>) {
        let (books, anchor_index, current_present) = self.navigation_order_for(current_path);
        crate::util::book_nav::available_adjacent_paths_at(&books, current_present, anchor_index)
    }

    fn navigation_order_for(&self, current_path: &Path) -> (Cow<'_, [PathBuf]>, usize, bool) {
        let matches_current = |path: &PathBuf| {
            crate::util::path_eq::paths_equivalent_for_selection(path, current_path)
        };
        if let Some(index) = self.books.iter().position(matches_current) {
            return (Cow::Borrowed(&self.books), index, true);
        }
        if !self.books.is_empty()
            && let Some(index) = self.previous_books.iter().position(matches_current)
        {
            return (
                Cow::Borrowed(&self.books),
                index.min(self.books.len()),
                false,
            );
        }
        let books = crate::util::book_nav::list_supported_navigation_books_in_dir(current_path);
        let index = books.iter().position(matches_current);
        (Cow::Owned(books), index.unwrap_or(0), index.is_some())
    }
}
