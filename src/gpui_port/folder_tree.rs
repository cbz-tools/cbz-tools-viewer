//! 遅延読み込みするディレクトリ専用のナビゲーションツリー。

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender, TryRecvError},
    },
};

use crate::{util::natural_sort, util::path_eq::normalize_path_for_selection};

#[derive(Default, Clone)]
pub struct FolderNode {
    pub children: Vec<PathBuf>,
    pub loaded: bool,
    pub loading: bool,
    pub error: Option<String>,
}

struct PendingScan {
    generation: u64,
    cancelled: Arc<AtomicBool>,
}

struct ScanResult {
    generation: u64,
    path: PathBuf,
    result: Result<Vec<PathBuf>, String>,
}

/// Runtime-only tree cache. `LibraryState::current_dir` remains the sole current directory.
pub struct FolderTreeState {
    initialized: bool,
    generation: u64,
    view_revision: u64,
    /// Drive roots obtained only at Tree initialization or explicit Reload.
    roots: Vec<PathBuf>,
    nodes: HashMap<PathBuf, FolderNode>,
    expanded: HashSet<PathBuf>,
    user_expanded: HashSet<PathBuf>,
    user_collapsed: HashSet<PathBuf>,
    /// Cache invalidation metadata only; `LibraryState::current_dir` remains authoritative.
    last_observed_current_key: Option<String>,
    /// One-shot request kept until the active row has actually been rendered.
    scroll_to_active: bool,
    last_observed_current_root: Option<PathBuf>,
    pending: HashMap<PathBuf, PendingScan>,
    /// A clicked row waits for its background directory scan to succeed before
    /// the app is allowed to change LibraryState.current_dir.
    pending_navigation: Option<PathBuf>,
    navigation_ready: Option<PathBuf>,
    result_tx: Sender<ScanResult>,
    result_rx: Receiver<ScanResult>,
    wake_tx: Option<Sender<()>>,
}

#[derive(Clone)]
pub struct TreeRow {
    pub path: PathBuf,
    pub depth: usize,
    pub expanded: bool,
    pub loading: bool,
    pub loaded: bool,
    pub has_children: bool,
    pub error: Option<String>,
}

pub enum FolderTreeAction {
    Navigate(PathBuf),
    RequestUnregister(PathBuf),
}

impl Default for FolderTreeState {
    fn default() -> Self {
        let (result_tx, result_rx) = mpsc::channel();
        Self {
            initialized: false,
            generation: 0,
            view_revision: 0,
            roots: Vec::new(),
            nodes: HashMap::new(),
            expanded: HashSet::new(),
            user_expanded: HashSet::new(),
            user_collapsed: HashSet::new(),
            last_observed_current_key: None,
            scroll_to_active: false,
            last_observed_current_root: None,
            pending: HashMap::new(),
            pending_navigation: None,
            navigation_ready: None,
            result_tx,
            result_rx,
            wake_tx: None,
        }
    }
}

impl Drop for FolderTreeState {
    fn drop(&mut self) {
        self.cancel_pending();
    }
}

impl FolderTreeState {
    pub fn set_wake_sender(&mut self, sender: Sender<()>) {
        self.wake_tx = Some(sender);
    }

    pub fn prepare(&mut self, current_dir: Option<&Path>) -> Option<PathBuf> {
        self.initialize_if_needed();
        self.drain_results();
        self.sync_current_dir(current_dir);
        self.navigation_ready.take()
    }

    pub fn roots(&self) -> Vec<PathBuf> {
        let mut roots = self.roots.clone();
        roots.sort_by(|left, right| compare_paths(left, right));
        roots
    }

    pub fn rows(&self) -> Vec<TreeRow> {
        fn append(state: &FolderTreeState, path: &Path, depth: usize, rows: &mut Vec<TreeRow>) {
            if depth > 64 {
                return;
            }
            let Some(node) = state.nodes.get(path) else {
                return;
            };
            let expanded = state.expanded.contains(path);
            rows.push(TreeRow {
                path: path.to_path_buf(),
                depth,
                expanded,
                loading: node.loading,
                loaded: node.loaded,
                has_children: !node.loaded || !node.children.is_empty(),
                error: node.error.clone(),
            });
            if expanded && node.loaded {
                for child in &node.children {
                    append(state, child, depth + 1, rows);
                }
            }
        }

        let mut rows = Vec::new();
        for root in self.roots() {
            append(self, &root, 0, &mut rows);
        }
        rows
    }

    pub fn view_revision(&self) -> u64 {
        self.view_revision
    }

    /// Returns the active row index once the expanded tree has exposed it.
    /// Keep the request pending while asynchronous ancestor scans are still
    /// hiding the row from `rows()`.
    pub fn take_scroll_to_active_row(&mut self, rows: &[TreeRow], active: &Path) -> Option<usize> {
        if !self.scroll_to_active {
            return None;
        }
        let index = rows.iter().position(|row| paths_match(&row.path, active))?;
        self.scroll_to_active = false;
        Some(index)
    }

    pub fn toggle(&mut self, path: &Path) {
        let path = path.to_path_buf();
        let was_expanded = self.expanded.contains(&path);
        let toggle_is_navigation_target_or_collapsing_ancestor = |target: &Path| {
            paths_match(target, &path) || (was_expanded && path_is_within_root(target, &path))
        };
        if self
            .pending_navigation
            .as_deref()
            .is_some_and(toggle_is_navigation_target_or_collapsing_ancestor)
        {
            self.pending_navigation = None;
        }
        if self
            .navigation_ready
            .as_deref()
            .is_some_and(toggle_is_navigation_target_or_collapsing_ancestor)
        {
            self.navigation_ready = None;
        }
        if self.expanded.remove(&path) {
            self.user_expanded.remove(&path);
            self.user_collapsed.insert(path);
        } else {
            self.expanded.insert(path.clone());
            self.user_expanded.insert(path.clone());
            self.user_collapsed.remove(&path);
            self.ensure_scan(path);
        }
        self.view_revision = self.view_revision.wrapping_add(1);
    }

    pub fn request_navigation(&mut self, path: PathBuf) {
        self.navigation_ready = None;
        self.pending_navigation = Some(path.clone());
        self.refresh_node(path);
    }

    pub fn cancel_pending_navigation(&mut self) {
        self.pending_navigation = None;
        self.navigation_ready = None;
    }

    /// Refreshes registered roots and expanded branches without resetting the
    /// user's expansion or scroll state.
    pub fn reload_current(&mut self, current_dir: Option<&Path>) {
        self.cancel_pending();
        self.generation = self.generation.wrapping_add(1);
        self.initialize_if_needed();
        self.roots = drive_roots();
        for root in &self.roots {
            self.nodes.entry(root.clone()).or_default();
        }
        let roots = self.roots.clone();
        let is_registered = |path: &Path| roots.iter().any(|root| path_is_within_root(path, root));
        self.expanded.retain(|path| is_registered(path));
        self.user_expanded.retain(|path| is_registered(path));
        self.user_collapsed.retain(|path| is_registered(path));

        let mut paths = self.expanded.clone();
        if let Some(current_dir) = current_dir {
            paths.insert(current_dir.to_path_buf());
        }
        for path in paths {
            self.refresh_node(path);
        }
        self.view_revision = self.view_revision.wrapping_add(1);
    }

    pub fn refresh_current(&mut self, current_dir: Option<&Path>) {
        self.refresh_active_node(current_dir);
    }

    pub fn has_pending_scans(&self) -> bool {
        !self.pending.is_empty()
    }

    fn initialize_if_needed(&mut self) {
        if self.initialized {
            return;
        }
        self.initialized = true;
        self.roots = drive_roots();
        for root in &self.roots {
            self.nodes.entry(root.clone()).or_default();
        }
        self.view_revision = self.view_revision.wrapping_add(1);
    }

    fn cancel_pending(&mut self) {
        for scan in self.pending.values() {
            scan.cancelled.store(true, Ordering::Relaxed);
        }
        self.pending.clear();
        self.pending_navigation = None;
        for node in self.nodes.values_mut() {
            node.loading = false;
        }
    }

    fn drain_results(&mut self) {
        loop {
            match self.result_rx.try_recv() {
                Ok(result) => {
                    self.apply_result(result);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    let mut changed = false;
                    for (path, _) in self.pending.drain() {
                        if let Some(node) = self.nodes.get_mut(&path) {
                            node.loading = false;
                            node.error = Some("Directory scan worker disconnected".to_owned());
                            changed = true;
                        }
                    }
                    if changed {
                        self.view_revision = self.view_revision.wrapping_add(1);
                    }
                    break;
                }
            }
        }
    }

    /// Returns false for stale, cancelled, or superseded scan results.
    fn apply_result(&mut self, result: ScanResult) -> bool {
        let accepted = result.generation == self.generation
            && self.pending.get(&result.path).is_some_and(|scan| {
                scan.generation == result.generation && !scan.cancelled.load(Ordering::Relaxed)
            });
        if !accepted {
            return false;
        }

        self.pending.remove(&result.path);
        let navigation_requested = self
            .pending_navigation
            .as_deref()
            .is_some_and(|path| paths_match(path, &result.path));
        if navigation_requested {
            self.pending_navigation = None;
        }
        let parent_for_retry = result.path.parent().map(PathBuf::from);
        let succeeded = result.result.is_ok();
        match result.result {
            Ok(children) => {
                for child in &children {
                    self.nodes.entry(child.clone()).or_default();
                }
                let node = self.nodes.entry(result.path.clone()).or_default();
                node.loading = false;
                node.children = children;
                node.loaded = true;
                node.error = None;
            }
            Err(error) => {
                let node = self.nodes.entry(result.path.clone()).or_default();
                let had_cached_children = node.loaded;
                node.loading = false;
                if !had_cached_children {
                    node.children.clear();
                    node.loaded = false;
                }
                node.error = Some(error);
            }
        }
        if navigation_requested {
            if succeeded {
                self.navigation_ready = Some(result.path);
            } else if let Some(parent) = parent_for_retry {
                self.refresh_node(parent);
            }
        }
        self.view_revision = self.view_revision.wrapping_add(1);
        true
    }

    fn sync_current_dir(&mut self, current_dir: Option<&Path>) {
        let Some(current_dir) = current_dir else {
            // Leaving the Library path also supersedes any pending Tree click.
            self.pending_navigation = None;
            self.navigation_ready = None;
            self.last_observed_current_key = None;
            self.scroll_to_active = false;
            self.user_collapsed.clear();
            return;
        };
        let current_key = normalize_path_for_selection(current_dir);
        if self.last_observed_current_key.as_deref() != Some(current_key.as_str()) {
            // A non-Tree navigation supersedes any background validation started
            // by an older Tree click. Its scan result may still update that node's
            // cache, but it must not later change LibraryState.current_dir.
            self.pending_navigation = None;
            self.navigation_ready = None;
            self.user_collapsed.clear();
            self.last_observed_current_key = Some(current_key);
            self.scroll_to_active = true;
            self.view_revision = self.view_revision.wrapping_add(1);
        }
        let Some(current_root) = self
            .roots
            .iter()
            .find(|root| path_is_within_root(current_dir, root))
            .cloned()
        else {
            return;
        };
        if self
            .last_observed_current_root
            .as_deref()
            .is_some_and(|previous_root| !paths_match(previous_root, &current_root))
        {
            self.collapse_non_current_root_state(&current_root);
        }
        self.last_observed_current_root = Some(current_root.clone());
        let chain = ancestor_chain(current_dir);
        let Some(root_index) = chain
            .iter()
            .position(|path| paths_match(path, &current_root))
        else {
            return;
        };
        let chain = &chain[root_index..];
        for path in chain {
            self.nodes.entry(path.clone()).or_default();
        }
        let Some((current, ancestors)) = chain.split_last() else {
            return;
        };
        for ancestor in ancestors {
            if self.user_collapsed.contains(ancestor) {
                break;
            }
            self.expanded.insert(ancestor.clone());
            self.ensure_scan(ancestor.clone());
        }
        let active_path_revealed = ancestors
            .iter()
            .all(|ancestor| !self.user_collapsed.contains(ancestor));
        if active_path_revealed && self.user_expanded.contains(current) {
            self.expanded.insert(current.clone());
            self.ensure_scan(current.clone());
        } else {
            self.expanded.remove(current);
        }
    }

    fn collapse_non_current_root_state(&mut self, current_root: &Path) {
        let roots = self.roots.clone();
        let non_current_root = |path: &Path| {
            roots
                .iter()
                .any(|root| !paths_match(root, current_root) && path_is_within_root(path, root))
        };
        self.expanded.retain(|path| !non_current_root(path));
        self.user_expanded.retain(|path| !non_current_root(path));
    }

    fn ensure_scan(&mut self, path: PathBuf) {
        self.start_scan(path, false);
    }

    fn refresh_node(&mut self, path: PathBuf) {
        self.nodes.entry(path.clone()).or_default();
        self.start_scan(path, true);
    }

    fn start_scan(&mut self, path: PathBuf, force: bool) {
        let should_scan = self
            .nodes
            .get(&path)
            .is_some_and(|node| force || (!node.loaded && !node.loading && node.error.is_none()));
        if !should_scan || self.pending.contains_key(&path) {
            return;
        }

        let generation = self.generation;
        let cancelled = Arc::new(AtomicBool::new(false));
        self.nodes.entry(path.clone()).or_default().loading = true;
        self.nodes.entry(path.clone()).or_default().error = None;
        self.view_revision = self.view_revision.wrapping_add(1);
        self.pending.insert(
            path.clone(),
            PendingScan {
                generation,
                cancelled: Arc::clone(&cancelled),
            },
        );
        let result_tx = self.result_tx.clone();
        let wake_tx = self.wake_tx.clone();
        std::thread::spawn(move || {
            let result = if cancelled.load(Ordering::Relaxed) {
                return;
            } else {
                read_immediate_child_dirs(&path)
            };
            if !cancelled.load(Ordering::Relaxed) {
                let _ = result_tx.send(ScanResult {
                    generation,
                    path,
                    result,
                });
                if let Some(wake_tx) = wake_tx {
                    let _ = wake_tx.send(());
                }
            }
        });
    }

    /// Refreshes only the active Library directory's direct children. Existing
    /// cache, expansion state, and scroll state are deliberately preserved.
    pub fn refresh_active_node(&mut self, current_dir: Option<&Path>) {
        if let Some(path) = current_dir {
            self.refresh_node(path.to_path_buf());
        }
    }
}

fn read_immediate_child_dirs(path: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = std::fs::read_dir(path).map_err(|error| error.to_string())?;
    let mut children = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let metadata = entry.metadata().ok()?;
            (metadata.is_dir() && !metadata_has_hidden_attribute(&metadata)).then(|| entry.path())
        })
        .collect::<Vec<_>>();
    children.sort_by(|left, right| compare_paths(left, right));
    Ok(children)
}

fn compare_paths(left: &Path, right: &Path) -> std::cmp::Ordering {
    let left_name = left
        .file_name()
        .unwrap_or(left.as_os_str())
        .to_string_lossy();
    let right_name = right
        .file_name()
        .unwrap_or(right.as_os_str())
        .to_string_lossy();
    natural_sort::compare(&left_name, &right_name)
}

#[cfg(windows)]
fn metadata_has_hidden_attribute(metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;

    file_attributes_are_hidden(metadata.file_attributes())
}

#[cfg(windows)]
fn file_attributes_are_hidden(attributes: u32) -> bool {
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_HIDDEN;

    attributes & FILE_ATTRIBUTE_HIDDEN != 0
}

#[cfg(not(windows))]
fn metadata_has_hidden_attribute(_metadata: &std::fs::Metadata) -> bool {
    false
}

fn paths_match(left: &Path, right: &Path) -> bool {
    normalize_path_for_selection(left) == normalize_path_for_selection(right)
}

fn path_is_within_root(path: &Path, root: &Path) -> bool {
    let path_key = normalize_path_for_selection(path);
    let root_key = normalize_path_for_selection(root);
    path_key == root_key
        || path_key.strip_prefix(&root_key).is_some_and(|remaining| {
            root_key.ends_with('\\')
                || root_key.ends_with('/')
                || remaining.starts_with('\\')
                || remaining.starts_with('/')
        })
}

fn ancestor_chain(path: &Path) -> Vec<PathBuf> {
    let mut chain = path
        .ancestors()
        .filter(|ancestor| !ancestor.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .collect::<Vec<_>>();
    chain.reverse();
    chain.dedup();
    chain
}

fn path_label(path: &Path) -> String {
    path.file_name()
        .filter(|name| !name.is_empty())
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

#[cfg(windows)]
fn drive_roots() -> Vec<PathBuf> {
    use windows_sys::Win32::Storage::FileSystem::GetLogicalDrives;

    // SAFETY: `GetLogicalDrives` has no arguments and only returns a drive-bit mask.
    let mask = unsafe { GetLogicalDrives() };
    (0..26)
        .filter(|bit| mask & (1 << bit) != 0)
        .map(|bit| PathBuf::from(format!("{}:\\", (b'A' + bit as u8) as char)))
        .collect()
}

#[cfg(not(windows))]
fn drive_roots() -> Vec<PathBuf> {
    vec![PathBuf::from(std::path::MAIN_SEPARATOR_STR)]
}
