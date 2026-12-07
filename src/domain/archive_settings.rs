//! 本ごとの設定ストア。
//!
//! 見開き、表紙ブランク、読書状態などを `%LOCALAPPDATA%\cbz-viewer\book_state.json` へ保存する。

use std::collections::{HashMap, HashSet};
use std::{
    path::{Path, PathBuf},
    time::SystemTime,
};

use crate::domain::app_settings::{ReadingDirection, ViewerQuality};
use crate::gpui_port::book_access::{AccessError, SourceIncarnation};
use crate::util::{archive_path::is_supported_image_path, path_eq::normalize_path_for_selection};

const BOOK_STATE_SCHEMA_VERSION: u16 = 1;

// ── 設定値 ────────────────────────────────────────────────────────────────────

/// 読書状態。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadingState {
    #[default]
    Unread,
    Reading,
    Read,
}

/// 見開きモード設定
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum SpreadMode {
    /// 自動判定（表示候補の 2 ページが両方とも h/w ≥ 1.1 なら見開き）
    #[default]
    Auto,
    /// 常に単ページ
    Single,
    /// 常に見開き
    Spread,
}

/// 本単位の Library 表紙画像の生成元。ページ番号は Viewer の論理 index。
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum CoverSetting {
    #[default]
    Default,
    Page(u32),
    /// Viewer で見た画面左・画面右の順で保存する。
    Spread {
        left: u32,
        right: u32,
    },
}

mod spread_mode_serde {
    use super::SpreadMode;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum Value {
        Auto,
        Single,
        Spread,
    }

    impl From<SpreadMode> for Value {
        fn from(value: SpreadMode) -> Self {
            match value {
                SpreadMode::Auto => Self::Auto,
                SpreadMode::Single => Self::Single,
                SpreadMode::Spread => Self::Spread,
            }
        }
    }

    impl From<Value> for SpreadMode {
        fn from(value: Value) -> Self {
            match value {
                Value::Auto => Self::Auto,
                Value::Single => Self::Single,
                Value::Spread => Self::Spread,
            }
        }
    }

    pub fn serialize<S>(value: &SpreadMode, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        Value::from(value.clone()).serialize(serializer)
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<SpreadMode, D::Error>
    where
        D: Deserializer<'de>,
    {
        Value::deserialize(deserializer).map(Into::into)
    }
}

mod option_viewer_quality_serde {
    use super::ViewerQuality;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum Value {
        Speed,
        Balanced,
        Quality,
        Original,
    }

    impl From<ViewerQuality> for Value {
        fn from(value: ViewerQuality) -> Self {
            match value {
                ViewerQuality::Speed => Self::Speed,
                ViewerQuality::Balanced => Self::Balanced,
                ViewerQuality::Quality => Self::Quality,
                ViewerQuality::Original => Self::Original,
            }
        }
    }

    impl From<Value> for ViewerQuality {
        fn from(value: Value) -> Self {
            match value {
                Value::Speed => Self::Speed,
                Value::Balanced => Self::Balanced,
                Value::Quality => Self::Quality,
                Value::Original => Self::Original,
            }
        }
    }

    pub fn serialize<S>(value: &Option<ViewerQuality>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mapped = value.map(Value::from);
        mapped.serialize(serializer)
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Option<ViewerQuality>, D::Error>
    where
        D: Deserializer<'de>,
    {
        Option::<Value>::deserialize(deserializer).map(|value| value.map(Into::into))
    }
}

mod option_reading_direction_serde {
    use super::ReadingDirection;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum Value {
        RightToLeft,
        LeftToRight,
    }

    impl From<ReadingDirection> for Value {
        fn from(value: ReadingDirection) -> Self {
            match value {
                ReadingDirection::RightToLeft => Self::RightToLeft,
                ReadingDirection::LeftToRight => Self::LeftToRight,
            }
        }
    }

    impl From<Value> for ReadingDirection {
        fn from(value: Value) -> Self {
            match value {
                Value::RightToLeft => Self::RightToLeft,
                Value::LeftToRight => Self::LeftToRight,
            }
        }
    }

    pub fn serialize<S>(value: &Option<ReadingDirection>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mapped = value.map(Value::from);
        mapped.serialize(serializer)
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Option<ReadingDirection>, D::Error>
    where
        D: Deserializer<'de>,
    {
        Option::<Value>::deserialize(deserializer).map(|value| value.map(Into::into))
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FileSettings {
    /// Library thumbnail の表紙元。Viewer のページ構成には影響しない。
    #[serde(default)]
    pub cover_setting: CoverSetting,
    /// 見開きモードで表紙の前に仮想ブランクページを挿入する
    pub cover_blank: bool,
    /// 見開きモード設定
    #[serde(with = "spread_mode_serde")]
    pub spread_mode: SpreadMode,
    /// スライドショー間隔（秒）
    pub slideshow_interval_secs: f32,
    /// 読書状態
    #[serde(default)]
    pub reading_state: ReadingState,
    /// 最後に読んだページからの再開位置
    #[serde(default)]
    pub resume_page: Option<usize>,
    /// 読書中に到達した総ページ数
    #[serde(default)]
    pub reading_page_count: Option<usize>,
    /// 本ごとの画質 override（None はグローバル設定に従う）
    #[serde(default, with = "option_viewer_quality_serde")]
    pub quality_override: Option<ViewerQuality>,
    /// 本ごとのページ開き override（None はグローバル設定に従う）
    #[serde(default, with = "option_reading_direction_serde")]
    pub reading_direction_override: Option<ReadingDirection>,
}

pub const SLIDESHOW_INTERVAL_CHOICES: [f32; 12] = [
    0.5, 1.0, 2.0, 3.0, 5.0, 7.0, 10.0, 15.0, 20.0, 30.0, 45.0, 60.0,
];
pub const DEFAULT_SLIDESHOW_INTERVAL_SECS: f32 = 0.5;

pub fn clamp_slideshow_interval_secs(secs: f32) -> f32 {
    if SLIDESHOW_INTERVAL_CHOICES.contains(&secs) {
        secs
    } else {
        DEFAULT_SLIDESHOW_INTERVAL_SECS
    }
}

impl Default for FileSettings {
    fn default() -> Self {
        Self {
            cover_setting: CoverSetting::Default,
            cover_blank: false,
            spread_mode: SpreadMode::Auto,
            slideshow_interval_secs: DEFAULT_SLIDESHOW_INTERVAL_SECS,
            reading_state: ReadingState::Unread,
            resume_page: None,
            reading_page_count: None,
            quality_override: None,
            reading_direction_override: None,
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct BookStateEnvelope<T> {
    schema_version: u16,
    books: HashMap<PathBuf, T>,
}

// ── SettingsStore ─────────────────────────────────────────────────────────────

enum PendingField {
    CoverBlank(bool),
    CoverSetting(CoverSetting),
    SpreadMode(SpreadMode),
    Slideshow(f32),
    Quality(Option<ViewerQuality>),
    Direction(Option<ReadingDirection>),
}
impl PendingField {
    fn apply(&self, settings: &mut FileSettings) {
        match self {
            Self::CoverBlank(value) => settings.cover_blank = *value,
            Self::CoverSetting(value) => settings.cover_setting = *value,
            Self::SpreadMode(value) => settings.spread_mode = value.clone(),
            Self::Slideshow(value) => settings.slideshow_interval_secs = *value,
            Self::Quality(value) => settings.quality_override = *value,
            Self::Direction(value) => settings.reading_direction_override = *value,
        }
    }
}

pub struct SettingsStore {
    data: HashMap<PathBuf, FileSettings>,
    file_path: PathBuf,
    file_revision: Option<(SystemTime, u64)>,
    pending: Vec<(PathBuf, SourceIncarnation, PendingField)>,
}

impl SettingsStore {
    pub fn load() -> Self {
        let file_path = settings_json_path();
        let file_revision = settings_file_revision(&file_path);
        let data = load_book_state_books(&file_path);
        Self {
            data,
            file_revision,
            file_path,
            pending: Vec::new(),
        }
    }

    pub fn reload_if_changed(&mut self) -> Option<bool> {
        if !self.pending.is_empty() {
            return None;
        }
        let revision = settings_file_revision(&self.file_path);
        if revision == self.file_revision {
            return None;
        }
        let data = load_book_state_books(&self.file_path);
        let cover_settings_changed = !self.has_same_cover_settings(&data);
        self.data = data;
        self.file_revision = revision;
        Some(cover_settings_changed)
    }

    pub(crate) fn paths(&self) -> impl Iterator<Item = &Path> {
        self.data.keys().map(PathBuf::as_path)
    }

    pub fn get(&self, path: &Path) -> FileSettings {
        self.data.get(path).cloned().unwrap_or_default()
    }

    pub(crate) fn remove_path_from_memory(&mut self, path: &Path) -> bool {
        self.data.remove(path).is_some()
    }

    pub(crate) fn rename_path_in_memory(&mut self, old_path: &Path, new_path: &Path) -> bool {
        let Some(settings) = self.data.remove(old_path) else {
            return false;
        };
        self.data.insert(new_path.to_path_buf(), settings);
        true
    }

    fn has_same_cover_settings(&self, other: &HashMap<PathBuf, FileSettings>) -> bool {
        self.data.iter().all(|(path, settings)| {
            other
                .get(path)
                .map(|other| other.cover_setting)
                .unwrap_or_default()
                == settings.cover_setting
        }) && other.iter().all(|(path, settings)| {
            self.data
                .get(path)
                .map(|current| current.cover_setting)
                .unwrap_or_default()
                == settings.cover_setting
        })
    }

    fn update_field(&mut self, path: PathBuf, source: &SourceIncarnation, update: PendingField) {
        self.pending.push((path, source.clone(), update));
        self.flush();
    }

    pub fn set_cover_blank(&mut self, path: PathBuf, source: &SourceIncarnation, value: bool) {
        self.update_field(path, source, PendingField::CoverBlank(value));
    }

    pub fn set_cover_setting(
        &mut self,
        path: PathBuf,
        source: &SourceIncarnation,
        value: CoverSetting,
    ) {
        self.update_field(path, source, PendingField::CoverSetting(value));
    }

    pub fn set_spread_mode(
        &mut self,
        path: PathBuf,
        source: &SourceIncarnation,
        value: SpreadMode,
    ) {
        self.update_field(path, source, PendingField::SpreadMode(value));
    }

    pub fn set_slideshow_interval_secs(
        &mut self,
        path: PathBuf,
        source: &SourceIncarnation,
        value: f32,
    ) {
        self.update_field(
            path,
            source,
            PendingField::Slideshow(clamp_slideshow_interval_secs(value)),
        );
    }

    pub fn set_quality_override(
        &mut self,
        path: PathBuf,
        source: &SourceIncarnation,
        value: Option<ViewerQuality>,
    ) {
        self.update_field(path, source, PendingField::Quality(value));
    }

    pub fn set_reading_direction_override(
        &mut self,
        path: PathBuf,
        source: &SourceIncarnation,
        value: Option<ReadingDirection>,
    ) {
        self.update_field(path, source, PendingField::Direction(value));
    }

    pub(crate) fn invalidate_document(&mut self, path: &Path, source: &SourceIncarnation) {
        let mut removed = HashSet::from([path.to_owned()]);
        self.pending.retain(|(path, origin, _)| {
            if origin == source {
                removed.insert(path.clone());
                false
            } else {
                true
            }
        });
        self.data.retain(|path, _| {
            !removed.contains(path) && normalize_path_for_selection(path) != source.key()
        });
    }

    pub(crate) fn remove_confirmed_paths_from_disk<'a>(
        paths: impl Iterator<Item = &'a Path>,
    ) -> anyhow::Result<()> {
        let file_path = settings_json_path();
        let _lock = crate::infra::config_io::lock_for_update(&file_path)?;
        Self::remove_paths_locked(&file_path, paths)
    }

    pub(crate) fn purge_removed_paths_from_disk<'a>(
        paths: impl Iterator<Item = &'a Path>,
    ) -> anyhow::Result<()> {
        let file_path = settings_json_path();
        let mut attempts = 0;
        let _lock = loop {
            match crate::infra::config_io::try_lock_for_update(&file_path) {
                Ok(lock) => break lock,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock && attempts < 3 => {
                    attempts += 1;
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(error) => return Err(error.into()),
            }
        };
        Self::remove_paths_locked(&file_path, paths)
    }

    fn remove_paths_locked<'a>(
        file_path: &Path,
        paths: impl Iterator<Item = &'a Path>,
    ) -> anyhow::Result<()> {
        let mut data = read_book_state_envelope::<FileSettings>(file_path)?;
        let old_len = data.len();
        for path in paths {
            data.remove(path);
        }
        anyhow::ensure!(
            data.len() == old_len || write_book_state(file_path, data),
            "Could not write the book settings file"
        );
        Ok(())
    }

    pub fn rename_path_on_disk(old_path: &Path, new_path: &Path) {
        let file_path = settings_json_path();
        let Ok(_lock) = crate::infra::config_io::lock_for_update(&file_path) else {
            tracing::warn!(path = %file_path.display(), "failed to lock book settings");
            return;
        };
        let mut data = load_book_state_books(&file_path);
        let Some(settings) = data.remove(old_path) else {
            return;
        };
        data.insert(new_path.to_path_buf(), settings);
        write_book_state(&file_path, data);
    }

    pub(crate) fn replace_path_after_archive_edit(
        &mut self,
        old_path: &Path,
        new_path: &Path,
    ) -> anyhow::Result<()> {
        let old_key = actual_book_settings_path(old_path).to_owned();
        let new_key = actual_book_settings_path(new_path).to_owned();
        let _lock = crate::infra::config_io::lock_for_update(&self.file_path)?;
        let mut data = read_book_state_for_update(&self.file_path)?;
        let mut settings = data
            .remove(&old_key)
            .or_else(|| self.data.get(&old_key).cloned())
            .unwrap_or_default();
        for (path, _, field) in &self.pending {
            if path == &old_key {
                field.apply(&mut settings);
            }
        }
        settings.cover_setting = CoverSetting::default();
        settings.reading_state = ReadingState::Unread;
        settings.resume_page = None;
        settings.reading_page_count = None;
        data.remove(&new_key);
        data.insert(new_key.clone(), settings);

        let written = write_book_state(&self.file_path, data.clone());
        self.data = sanitize_book_settings(data);
        self.pending
            .retain(|(path, _, _)| path != &old_key && path != &new_key);
        self.file_revision = settings_file_revision(&self.file_path);
        anyhow::ensure!(written, "Could not write the book settings file");
        Ok(())
    }

    pub fn update_reading_session_on_disk(
        path: &Path,
        source: &SourceIncarnation,
        displayed_any_page: bool,
        reached_end: bool,
        resume_page: Option<usize>,
        page_count: usize,
    ) {
        // This runs on the Library IPC worker, before the corresponding ACK.
        for attempt in 0..40 {
            match source.with_write_access(path, || {
                Self::write_reading_session(
                    path,
                    displayed_any_page,
                    reached_end,
                    resume_page,
                    page_count,
                );
            }) {
                Err(AccessError::Busy(_)) if attempt < 39 => {
                    std::thread::sleep(std::time::Duration::from_millis(15));
                }
                Err(error) => {
                    tracing::warn!(?error, "reading session write skipped");
                    return;
                }
                Ok(_) => return,
            }
        }
    }

    fn write_reading_session(
        path: &Path,
        displayed_any_page: bool,
        reached_end: bool,
        resume_page: Option<usize>,
        page_count: usize,
    ) {
        let file_path = settings_json_path();
        let Ok(_lock) = crate::infra::config_io::lock_for_update(&file_path) else {
            tracing::warn!(path = %file_path.display(), "failed to lock book settings");
            return;
        };
        let Ok(mut data) = read_book_state_for_update(&file_path) else {
            tracing::warn!(path = %file_path.display(), "failed to read book settings for reading update");
            return;
        };
        let book_path = actual_book_settings_path(path).to_owned();
        let mut settings = data.get(&book_path).cloned().unwrap_or_default();
        if !apply_reading_session_update(
            &mut settings,
            displayed_any_page,
            reached_end,
            resume_page,
            page_count,
        ) {
            return;
        }
        data.insert(book_path, settings);
        write_book_state(&file_path, data);
    }

    pub fn flush(&mut self) {
        let mut blocked = HashSet::new();
        for (path, source, field) in std::mem::take(&mut self.pending) {
            if blocked.contains(source.key()) {
                self.pending.push((path, source, field));
                continue;
            }
            let result = source.with_write_access(&path, || -> anyhow::Result<()> {
                let _lock = crate::infra::config_io::try_lock_for_update(&self.file_path)?;
                let mut data = read_book_state_for_update(&self.file_path)?;
                field.apply(data.entry(path.clone()).or_default());
                anyhow::ensure!(
                    write_book_state(&self.file_path, data.clone()),
                    "Could not write the book settings file"
                );
                self.data = data;
                self.file_revision = settings_file_revision(&self.file_path);
                Ok(())
            });
            match result {
                Ok(Some(Ok(()))) => {}
                Ok(None) => {
                    // Remove the optimistic value, retaining any fresh disk value.
                    if let Some(settings) = load_book_state_books(&self.file_path).remove(&path) {
                        self.data.insert(path, settings);
                    } else {
                        self.data.remove(&path);
                    }
                }
                result => {
                    tracing::debug!(?result, path = %path.display(), "book field write deferred");
                    blocked.insert(source.key().to_owned());
                    self.pending.push((path, source, field));
                }
            }
        }
        for (path, _, field) in &self.pending {
            field.apply(self.data.entry(path.clone()).or_default());
        }
    }
}

/// Index saved paths lexically once per operation. The guard supplies the
/// removal name, using the resolved key for ordinary paths. An old alias
/// outside those path trees requires resolving unrelated saved paths and is
/// left alone.
pub(crate) struct SavedBookPaths {
    paths: std::collections::BTreeMap<String, Vec<PathBuf>>,
    pub(crate) read_error: Option<anyhow::Error>,
}

fn lexical_settings_key(path: &Path) -> String {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    normalize_path_for_selection(&absolute)
}

impl SavedBookPaths {
    pub(crate) fn load<'a>(memory_paths: impl Iterator<Item = &'a Path>) -> Self {
        let (disk, read_error) =
            match read_book_state_envelope::<serde::de::IgnoredAny>(&settings_json_path()) {
                Ok(data) => (data, None),
                Err(error) => (HashMap::new(), Some(error)),
            };
        let mut paths = std::collections::BTreeMap::<String, Vec<PathBuf>>::new();
        for path in memory_paths.map(Path::to_owned).chain(disk.into_keys()) {
            if !path.as_os_str().is_empty() && !path.as_os_str().as_encoded_bytes().contains(&0) {
                paths
                    .entry(lexical_settings_key(&path))
                    .or_default()
                    .push(path);
            }
        }
        Self { paths, read_error }
    }

    pub(crate) fn capture(
        &self,
        path: &Path,
        directory: bool,
        removal: &str,
    ) -> DeletedBookSettings {
        let lexical = lexical_settings_key(path);
        let mut candidates = HashSet::new();
        // A final-component junction or symlink removes only its directory
        // entry. Its resolved target tree survives and needs no probes.
        for root in [lexical.as_str(), removal] {
            candidates.extend(self.paths.get(root).into_iter().flatten().cloned());
            if directory {
                let prefix = format!(
                    "{}{}",
                    root.trim_end_matches(std::path::MAIN_SEPARATOR),
                    std::path::MAIN_SEPARATOR
                );
                for (_, paths) in self
                    .paths
                    .range(prefix.clone()..)
                    .take_while(|(key, _)| key.starts_with(&prefix))
                {
                    candidates.extend(paths.iter().cloned());
                }
            }
        }
        let mut error = None;
        let candidates = candidates
            .into_iter()
            .map(|path| {
                // Only partial recursive removal needs proof of prior existence.
                let existed = directory
                    && match path.try_exists() {
                        Ok(existed) => existed,
                        Err(io_error) => {
                            error = Some(io_error.into());
                            false
                        }
                    };
                (path, existed)
            })
            .collect();
        DeletedBookSettings { candidates, error }
    }
}

pub(crate) struct DeletedBookSettings {
    candidates: Vec<(PathBuf, bool)>,
    error: Option<anyhow::Error>,
}

impl DeletedBookSettings {
    pub(crate) fn removed_paths(
        self,
        partial: bool,
        replacement: Option<&Path>,
    ) -> (Vec<PathBuf>, anyhow::Result<()>) {
        let mut removed = Vec::new();
        let mut error = self.error;
        for (path, existed) in self.candidates {
            if !partial || existed {
                match path.try_exists() {
                    Ok(false) => removed.push(path),
                    Ok(true) => {
                        if let Some(replacement) = replacement {
                            match std::fs::canonicalize(&path) {
                                Ok(resolved) if resolved == replacement => removed.push(path),
                                Ok(_) => {}
                                Err(io_error) => error = Some(io_error.into()),
                            }
                        }
                    }
                    Err(io_error) => error = Some(io_error.into()),
                }
            }
        }
        (removed, error.map_or(Ok(()), Err))
    }
}

fn read_book_state_envelope<T: serde::de::DeserializeOwned>(
    path: &Path,
) -> anyhow::Result<HashMap<PathBuf, T>> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(HashMap::new()),
        Err(error) => return Err(error.into()),
    };
    let BookStateEnvelope {
        schema_version,
        books,
    } = serde_json::from_str(&text)?;
    anyhow::ensure!(
        schema_version == BOOK_STATE_SCHEMA_VERSION,
        "Invalid book state schema"
    );
    Ok(books)
}

fn read_book_state_for_update(path: &Path) -> anyhow::Result<HashMap<PathBuf, FileSettings>> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(HashMap::new()),
        Err(error) => return Err(error.into()),
    };
    let data = load_book_state_from_value(serde_json::from_str(&text)?)
        .ok_or_else(|| anyhow::anyhow!("Invalid book state schema"))?;
    Ok(sanitize_book_settings(data))
}

// ── 内部 ─────────────────────────────────────────────────────────────────────

fn settings_json_path() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir());
    base.join(crate::app_identity::app_data_dir())
        .join("book_state.json")
}

fn settings_file_revision(path: &Path) -> Option<(SystemTime, u64)> {
    let metadata = std::fs::metadata(path).ok()?;
    Some((metadata.modified().ok()?, metadata.len()))
}

fn load_book_state_books(path: &Path) -> HashMap<PathBuf, FileSettings> {
    match std::fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str::<serde_json::Value>(&text) {
            Ok(value) => match load_book_state_from_value(value) {
                Some(books) => sanitize_book_settings(books),
                None => {
                    tracing::warn!(
                        path = %path.display(),
                        setting = "book_state",
                        "invalid book state schema or root shape; using default"
                    );
                    HashMap::new()
                }
            },
            Err(err) => {
                tracing::warn!(
                    ?err,
                    path = %path.display(),
                    setting = "book_state",
                    "failed to parse json settings; using default"
                );
                HashMap::new()
            }
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => HashMap::new(),
        Err(err) => {
            tracing::warn!(
                ?err,
                path = %path.display(),
                setting = "book_state",
                "failed to read json settings; using default"
            );
            HashMap::new()
        }
    }
}

fn load_book_state_from_value(value: serde_json::Value) -> Option<HashMap<PathBuf, FileSettings>> {
    let obj = value.as_object()?;
    let schema_version = obj.get("schema_version")?.as_u64()?;
    if schema_version != BOOK_STATE_SCHEMA_VERSION as u64 {
        return None;
    }

    let books_value = obj.get("books")?;
    let books_obj = match books_value.as_object() {
        Some(value) => value,
        None => return Some(HashMap::new()),
    };

    let mut books = HashMap::with_capacity(books_obj.len());
    for (key, value) in books_obj {
        if key.is_empty() || key.contains('\0') {
            continue;
        }
        let Ok(path) = serde_json::from_value::<PathBuf>(serde_json::Value::String(key.clone()))
        else {
            continue;
        };
        let Ok(settings) = serde_json::from_value::<FileSettings>(value.clone()) else {
            continue;
        };
        books.insert(path, settings);
    }
    Some(books)
}

pub(crate) fn actual_book_settings_path(path: &Path) -> &Path {
    if is_supported_image_path(path) && path.is_dir() {
        return path;
    }
    book_settings_path_ref(path)
}

pub(crate) fn book_settings_path(path: &Path) -> PathBuf {
    book_settings_path_ref(path).to_path_buf()
}

pub(crate) fn book_settings_path_ref(path: &Path) -> &Path {
    if is_supported_image_path(path) {
        path.parent().unwrap_or(path)
    } else {
        path
    }
}

fn apply_reading_session_update(
    settings: &mut FileSettings,
    displayed_any_page: bool,
    reached_end: bool,
    resume_page: Option<usize>,
    page_count: usize,
) -> bool {
    let before = settings.clone();
    if displayed_any_page {
        settings.reading_state = if reached_end {
            ReadingState::Read
        } else {
            ReadingState::Reading
        };
        if page_count > 0 {
            settings.reading_page_count = Some(page_count);
        }
    }
    if let Some(resume_page) = resume_page {
        settings.resume_page = Some(resume_page);
    }
    *settings != before
}

fn sanitize_book_settings(
    mut data: HashMap<PathBuf, FileSettings>,
) -> HashMap<PathBuf, FileSettings> {
    for settings in data.values_mut() {
        settings.slideshow_interval_secs =
            clamp_slideshow_interval_secs(settings.slideshow_interval_secs);
    }
    data
}

fn write_book_state(path: &Path, data: HashMap<PathBuf, FileSettings>) -> bool {
    let envelope = BookStateEnvelope {
        schema_version: BOOK_STATE_SCHEMA_VERSION,
        books: data,
    };
    match serde_json::to_string_pretty(&envelope) {
        Ok(content) => match crate::infra::config_io::atomic_write(path, content.as_bytes()) {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "failed to save book settings json");
                false
            }
        },
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "failed to serialize book settings json");
            false
        }
    }
}
