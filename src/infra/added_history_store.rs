use std::{
    collections::{HashSet, VecDeque},
    io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use crate::{
    session::{HISTORY_LIMIT, HistoryEntry, app_base_dir},
    util::path_eq::normalize_path_for_selection,
};

const ADDED_HISTORY_SCHEMA_VERSION: u16 = 1;

type AddedHistoryFileStamp = Option<(u64, SystemTime)>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum AddedHistoryFileStampState {
    Known(AddedHistoryFileStamp),
    Unavailable,
}

#[derive(Clone)]
enum AddedHistoryOperation {
    AddBatch(Vec<HistoryEntry>),
    Rename {
        old_normalized_path: String,
        new_path: PathBuf,
        new_normalized_path: String,
    },
    DeleteBatch(Vec<(String, bool)>),
}

#[derive(Clone)]
struct QueuedAddedHistoryOperation {
    id: u64,
    operation: AddedHistoryOperation,
}

struct DiskAddedHistory {
    entries: VecDeque<HistoryEntry>,
    stamp: AddedHistoryFileStamp,
}

pub(crate) struct AddedHistoryStore {
    path: PathBuf,
    entries: VecDeque<HistoryEntry>,
    stamp: AddedHistoryFileStamp,
    next_operation_id: u64,
    pending_operations: VecDeque<QueuedAddedHistoryOperation>,
}

pub(crate) struct AddedHistorySaveSnapshot {
    path: PathBuf,
    operations: Vec<QueuedAddedHistoryOperation>,
}

pub(crate) enum AddedHistorySaveOutcome {
    Saved {
        operation_ids: Vec<u64>,
        entries: VecDeque<HistoryEntry>,
        stamp: AddedHistoryFileStamp,
    },
    Reloaded {
        entries: VecDeque<HistoryEntry>,
        stamp: AddedHistoryFileStamp,
    },
}

impl AddedHistorySaveSnapshot {
    pub(crate) fn revision(&self) -> u64 {
        self.operations.last().map_or(0, |operation| operation.id)
    }

    pub(crate) fn persist(self) -> io::Result<AddedHistorySaveOutcome> {
        let _lock = crate::infra::config_io::lock_for_update(&self.path)?;
        let disk = read_disk_history(&self.path)?;
        if self.operations.is_empty() {
            return Ok(AddedHistorySaveOutcome::Reloaded {
                entries: disk.entries,
                stamp: disk.stamp,
            });
        }

        let mut entries = disk.entries;
        for queued in &self.operations {
            apply_operation(&mut entries, &queued.operation);
        }
        let json = serialize_history(&entries)?;
        if file_stamp(&self.path)? != disk.stamp {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "Added History changed while it was being saved",
            ));
        }
        crate::infra::config_io::atomic_write(&self.path, &json)?;
        let stamp = file_stamp(&self.path)?;
        Ok(AddedHistorySaveOutcome::Saved {
            operation_ids: self
                .operations
                .into_iter()
                .map(|operation| operation.id)
                .collect(),
            entries,
            stamp,
        })
    }
}

impl AddedHistoryStore {
    pub(crate) fn load() -> Self {
        let path = app_base_dir().join("added_history.json");
        Self::load_from_path(path)
    }

    fn load_from_path(path: PathBuf) -> Self {
        let entries = match read_disk_history(&path) {
            Ok(disk) => return Self::from_disk(path, disk),
            Err(error) if error.kind() == io::ErrorKind::NotFound => VecDeque::new(),
            Err(error) => {
                tracing::warn!(
                    path = %path.display(),
                    %error,
                    "failed to load added history; using default"
                );
                VecDeque::new()
            }
        };
        let stamp = file_stamp(&path).ok().flatten();
        Self::from_disk(path, DiskAddedHistory { entries, stamp })
    }

    fn from_disk(path: PathBuf, disk: DiskAddedHistory) -> Self {
        Self {
            path,
            entries: disk.entries,
            stamp: disk.stamp,
            next_operation_id: 0,
            pending_operations: VecDeque::new(),
        }
    }

    pub(crate) fn entries(&self) -> &VecDeque<HistoryEntry> {
        &self.entries
    }

    pub(crate) fn has_pending_save(&self) -> bool {
        !self.pending_operations.is_empty()
    }

    pub(crate) fn discard_pending_save(&mut self) {
        self.pending_operations.clear();
    }

    pub(crate) fn has_external_change(&self) -> bool {
        match file_stamp(&self.path) {
            Ok(stamp) => stamp != self.stamp,
            Err(_) => true,
        }
    }

    pub(crate) fn current_stamp_state(&self) -> AddedHistoryFileStampState {
        match file_stamp(&self.path) {
            Ok(stamp) => AddedHistoryFileStampState::Known(stamp),
            Err(_) => AddedHistoryFileStampState::Unavailable,
        }
    }

    pub(crate) fn save_snapshot(&self) -> Option<AddedHistorySaveSnapshot> {
        if self.pending_operations.is_empty() && !self.has_external_change() {
            return None;
        }
        Some(AddedHistorySaveSnapshot {
            path: self.path.clone(),
            operations: self.pending_operations.iter().cloned().collect(),
        })
    }

    pub(crate) fn complete_save(
        &mut self,
        operation_ids: &[u64],
        entries: VecDeque<HistoryEntry>,
        stamp: AddedHistoryFileStamp,
    ) -> bool {
        if operation_ids.is_empty() || self.pending_operations.len() < operation_ids.len() {
            return false;
        }
        if !self
            .pending_operations
            .iter()
            .take(operation_ids.len())
            .map(|operation| operation.id)
            .eq(operation_ids.iter().copied())
        {
            return false;
        }
        for _ in operation_ids {
            self.pending_operations.pop_front();
        }
        self.replace_entries_and_replay_tail(entries, stamp)
    }

    pub(crate) fn complete_reload(
        &mut self,
        entries: VecDeque<HistoryEntry>,
        stamp: AddedHistoryFileStamp,
    ) -> bool {
        self.replace_entries_and_replay_tail(entries, stamp)
    }

    fn replace_entries_and_replay_tail(
        &mut self,
        mut entries: VecDeque<HistoryEntry>,
        stamp: AddedHistoryFileStamp,
    ) -> bool {
        for queued in &self.pending_operations {
            apply_operation(&mut entries, &queued.operation);
        }
        sanitize_entries(&mut entries);
        let changed = !entries_equal(&self.entries, &entries);
        self.entries = entries;
        self.stamp = stamp;
        changed
    }

    fn record_operation(&mut self, operation: AddedHistoryOperation) {
        apply_operation(&mut self.entries, &operation);
        let id = self.next_operation_id;
        self.next_operation_id = self.next_operation_id.wrapping_add(1);
        self.pending_operations
            .push_back(QueuedAddedHistoryOperation { id, operation });
    }

    pub(crate) fn record_generated_paths(
        &mut self,
        paths: impl IntoIterator<Item = (PathBuf, u64, Option<SystemTime>)>,
    ) -> bool {
        let entries = paths
            .into_iter()
            .map(|(path, file_size, modified)| {
                let normalized_path = normalize_path_for_selection(&path);
                let modified_unix_ns = modified.and_then(|modified| {
                    modified
                        .duration_since(UNIX_EPOCH)
                        .ok()
                        .map(|duration| duration.as_nanos())
                });
                HistoryEntry {
                    path,
                    normalized_path,
                    opened_at_ms: now_unix_ms(),
                    file_size: Some(file_size),
                    modified_unix_ns,
                }
            })
            .collect::<Vec<_>>();
        if entries.is_empty() {
            return false;
        }
        self.record_operation(AddedHistoryOperation::AddBatch(entries));
        true
    }

    pub(crate) fn update_path(
        &mut self,
        old_normalized_path: &str,
        new_path: Option<&Path>,
        remove_descendants: bool,
    ) -> bool {
        let operation = if let Some(new_path) = new_path {
            let new_normalized_path = normalize_path_for_selection(new_path);
            AddedHistoryOperation::Rename {
                old_normalized_path: old_normalized_path.to_owned(),
                new_path: new_path.to_path_buf(),
                new_normalized_path,
            }
        } else {
            AddedHistoryOperation::DeleteBatch(vec![(
                old_normalized_path.to_owned(),
                remove_descendants,
            )])
        };
        self.record_operation(operation);
        true
    }

    pub(crate) fn remove_paths(&mut self, paths: impl IntoIterator<Item = (String, bool)>) -> bool {
        let removals = paths.into_iter().collect::<Vec<_>>();
        if removals.is_empty() {
            return false;
        }
        self.record_operation(AddedHistoryOperation::DeleteBatch(removals));
        true
    }
}

fn read_disk_history(path: &Path) -> io::Result<DiskAddedHistory> {
    let before = file_stamp(path)?;
    let text = match std::fs::read_to_string(path) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == io::ErrorKind::NotFound && before.is_none() => None,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "Added History disappeared while it was being read",
            ));
        }
        Err(error) => return Err(error),
    };
    let after = file_stamp(path)?;
    if before != after {
        return Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "Added History changed while it was being read",
        ));
    }
    let mut entries = match text {
        Some(text) => parse_history(&text)?,
        None => VecDeque::new(),
    };
    sanitize_entries(&mut entries);
    Ok(DiskAddedHistory {
        entries,
        stamp: after,
    })
}

fn parse_history(text: &str) -> io::Result<VecDeque<HistoryEntry>> {
    #[derive(serde::Deserialize)]
    struct StoredAddedHistory {
        #[serde(default)]
        entries: VecDeque<HistoryEntry>,
    }

    let value = serde_json::from_str::<serde_json::Value>(text)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let schema_version = value
        .as_object()
        .and_then(|object| object.get("schema_version"))
        .and_then(serde_json::Value::as_u64);
    if schema_version != Some(ADDED_HISTORY_SCHEMA_VERSION as u64) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unsupported Added History schema version: {schema_version:?}"),
        ));
    }
    serde_json::from_value::<StoredAddedHistory>(value)
        .map(|stored| stored.entries)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn serialize_history(entries: &VecDeque<HistoryEntry>) -> io::Result<Vec<u8>> {
    #[derive(serde::Serialize)]
    struct StoredAddedHistory<'a> {
        schema_version: u16,
        entries: &'a VecDeque<HistoryEntry>,
    }

    serde_json::to_vec_pretty(&StoredAddedHistory {
        schema_version: ADDED_HISTORY_SCHEMA_VERSION,
        entries,
    })
    .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn file_stamp(path: &Path) -> io::Result<AddedHistoryFileStamp> {
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    Ok(Some((metadata.len(), metadata.modified()?)))
}

fn apply_operation(entries: &mut VecDeque<HistoryEntry>, operation: &AddedHistoryOperation) {
    match operation {
        AddedHistoryOperation::AddBatch(additions) => {
            for addition in additions {
                entries.retain(|entry| entry.normalized_path != addition.normalized_path);
                entries.push_front(addition.clone());
                entries.truncate(HISTORY_LIMIT);
            }
        }
        AddedHistoryOperation::Rename {
            old_normalized_path,
            new_path,
            new_normalized_path,
        } => {
            for entry in entries.iter_mut() {
                if entry.normalized_path == *old_normalized_path {
                    entry.path = new_path.clone();
                    entry.normalized_path.clone_from(new_normalized_path);
                }
            }
            sanitize_entries(entries);
        }
        AddedHistoryOperation::DeleteBatch(removals) => {
            entries.retain(|entry| {
                !removals.iter().any(|(path, remove_descendants)| {
                    if *remove_descendants {
                        crate::util::path_eq::normalized_path_is_same_or_descendant(
                            &entry.normalized_path,
                            path,
                        )
                    } else {
                        entry.normalized_path == *path
                    }
                })
            });
        }
    }
}

fn sanitize_entries(entries: &mut VecDeque<HistoryEntry>) {
    let mut seen = HashSet::new();
    for entry in entries.iter_mut() {
        if entry.normalized_path.is_empty() {
            entry.normalized_path = normalize_path_for_selection(&entry.path);
        }
    }
    entries.retain(|entry| seen.insert(entry.normalized_path.clone()));
    entries.truncate(HISTORY_LIMIT);
}

fn entries_equal(left: &VecDeque<HistoryEntry>, right: &VecDeque<HistoryEntry>) -> bool {
    left.len() == right.len()
        && left.iter().zip(right).all(|(left, right)| {
            left.path == right.path
                && left.normalized_path == right.normalized_path
                && left.opened_at_ms == right.opened_at_ms
                && left.file_size == right.file_size
                && left.modified_unix_ns == right.modified_unix_ns
        })
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}
