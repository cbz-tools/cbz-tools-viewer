//! セッション永続化。
//!
//! 終了時に JSON へ保存し、次回起動時に復元する。
//! 保存先: `%LOCALAPPDATA%\cbz-viewer\session.json`

use std::{
    collections::{HashSet, VecDeque},
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use crate::domain::app_settings::{
    VIEWER_BACKGROUND_WORKER_COUNT_DEFAULT, VIEWER_QUALITY_DEFAULT,
    VIEWER_RGBA_CACHE_MAX_MB_DEFAULT, ViewerQuality,
};
use crate::domain::sort::{SortKey, SortOrder};
use crate::util::path_eq::normalize_path_for_selection;

// ── SessionState ─────────────────────────────────────────────────────────────

#[derive(serde::Serialize, serde::Deserialize, Default)]
pub struct SessionState {
    /// ウィンドウ左上 X（スクリーン座標、論理ピクセル）
    pub window_x: Option<f32>,
    pub window_y: Option<f32>,
    /// ウィンドウサイズ（最大化状態を除く）
    pub window_w: f32,
    pub window_h: f32,
    /// Viewer 用ウィンドウ左上 X（スクリーン座標、論理ピクセル）
    #[serde(default)]
    pub viewer_window_x: Option<f32>,
    #[serde(default)]
    pub viewer_window_y: Option<f32>,
    /// Viewer 用ウィンドウサイズ（最大化状態を除く）
    #[serde(default)]
    pub viewer_window_w: Option<f32>,
    #[serde(default)]
    pub viewer_window_h: Option<f32>,
    /// Viewer 用ウィンドウ最大化状態
    #[serde(default)]
    pub viewer_window_maximized: Option<bool>,

    /// 最後に開いていたディレクトリ
    pub last_dir: Option<String>,
    /// ソートキー（文字列形式）
    pub sort_key: String,
    /// ソート順（文字列形式: asc / desc）
    #[serde(default)]
    pub sort_order: String,
    /// グリッドの垂直スクロール量（論理ピクセル）
    pub grid_scroll_y: f32,
    /// 選択中ファイルの絶対パス（起動時に存在確認して復元）
    pub selected_path: Option<String>,
    /// サイドバーのライブラリ一覧
    #[serde(default)]
    pub favorite_dirs: Vec<String>,
    /// ライブラリ画面のフィルタ文字列
    #[serde(default)]
    pub filter_text: String,
    /// ビューア画質設定
    #[serde(default = "default_viewer_quality")]
    pub viewer_quality: ViewerQuality,
    /// ビューアRGBAキャッシュ上限（MB）
    #[serde(default = "default_viewer_rgba_cache_max_mb")]
    pub viewer_rgba_cache_max_mb: u16,
    /// ビューア先読みバックグラウンド処理数
    #[serde(default = "default_viewer_background_worker_count")]
    pub viewer_background_worker_count: u16,
    #[serde(default)]
    pub left_pane_tab: LeftPaneTab,
    /// History 内で選択している一覧。旧セッションでは Read を使う。
    #[serde(default)]
    pub history_view: HistoryView,
    #[serde(default)]
    pub left_pane_visible: bool,
    /// Left pane width in logical pixels. Missing or invalid legacy values use the default.
    #[serde(default)]
    pub left_pane_width: Option<f32>,
    #[serde(default)]
    pub history: VecDeque<HistoryEntry>,
}

#[derive(Default, serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeftPaneTab {
    #[default]
    Library,
    #[serde(alias = "Tree")]
    Filter,
    History,
}

#[derive(Default, serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryView {
    #[default]
    Read,
    Added,
}

#[derive(Default, serde::Serialize, serde::Deserialize, Clone)]
pub struct HistoryEntry {
    pub path: PathBuf,
    #[serde(default)]
    pub normalized_path: String,
    pub opened_at_ms: u64,
    pub file_size: Option<u64>,
    pub modified_unix_ns: Option<u128>,
}

fn default_viewer_quality() -> ViewerQuality {
    VIEWER_QUALITY_DEFAULT
}
fn default_viewer_rgba_cache_max_mb() -> u16 {
    VIEWER_RGBA_CACHE_MAX_MB_DEFAULT
}
fn default_viewer_background_worker_count() -> u16 {
    VIEWER_BACKGROUND_WORKER_COUNT_DEFAULT
}

impl SessionState {
    const SCHEMA_VERSION: u16 = 1;
    const DEFAULT_W: f32 = 1200.0;
    const DEFAULT_H: f32 = 800.0;
    const MAX_HISTORY_ENTRIES: usize = 200;

    /// ファイルから読み込む（失敗時はデフォルト）
    pub fn load() -> Self {
        let path = Self::file_path();
        let mut state = match std::fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<serde_json::Value>(&text) {
                Ok(value) => {
                    let schema_version = value
                        .as_object()
                        .and_then(|object| object.get("schema_version"));
                    if let Some(version) = schema_version {
                        if version.as_u64() != Some(Self::SCHEMA_VERSION as u64) {
                            tracing::warn!(
                                path = %path.display(),
                                ?version,
                                "unsupported session schema version; using default"
                            );
                            SessionState::default()
                        } else {
                            serde_json::from_value(value).unwrap_or_else(|err| {
                                tracing::warn!(
                                    ?err,
                                    path = %path.display(),
                                    setting = "session_state",
                                    "failed to parse json settings; using default"
                                );
                                SessionState::default()
                            })
                        }
                    } else {
                        // v0.4 files did not have a schema_version field.
                        serde_json::from_value(value).unwrap_or_else(|err| {
                            tracing::warn!(
                                ?err,
                                path = %path.display(),
                                setting = "session_state",
                                "failed to parse json settings; using default"
                            );
                            SessionState::default()
                        })
                    }
                }
                Err(err) => {
                    tracing::warn!(
                        ?err,
                        path = %path.display(),
                        setting = "session_state",
                        "failed to parse json settings; using default"
                    );
                    SessionState::default()
                }
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => SessionState::default(),
            Err(err) => {
                tracing::warn!(
                    ?err,
                    path = %path.display(),
                    setting = "session_state",
                    "failed to read json settings; using default"
                );
                SessionState::default()
            }
        };
        state.sanitize_history_entries();
        state
    }

    /// ファイルへ保存する
    pub fn save(&self) {
        if let Err(error) = self.try_save() {
            tracing::warn!(path = %Self::file_path().display(), %error, "failed to save session state");
        }
    }

    fn try_save(&self) -> anyhow::Result<()> {
        #[derive(serde::Serialize)]
        struct SessionFile<'a> {
            schema_version: u16,
            #[serde(flatten)]
            state: &'a SessionState,
        }

        let json = serde_json::to_string_pretty(&SessionFile {
            schema_version: Self::SCHEMA_VERSION,
            state: self,
        })?;
        crate::infra::config_io::atomic_write(&Self::file_path(), json.as_bytes())?;
        Ok(())
    }

    pub(crate) fn remove_directory_registration(registration: &str) -> anyhow::Result<Vec<String>> {
        let _lock = crate::infra::config_io::lock_for_update(&Self::file_path())?;
        let mut latest = Self::load();
        let mut matches = latest
            .favorite_dirs
            .iter()
            .enumerate()
            .filter(|(_, path)| *path == registration);
        let index = matches.next().map(|(index, _)| index).ok_or_else(|| {
            anyhow::anyhow!("Directory registration is missing from the saved session")
        })?;
        anyhow::ensure!(
            matches.next().is_none(),
            "Directory registration is ambiguous"
        );
        latest.favorite_dirs.remove(index);
        latest.try_save()?;
        Ok(latest.favorite_dirs)
    }

    /// Save Library-owned session fields without overwriting state written by
    /// a Viewer process while the Library window remained open.
    pub fn save_library_fields(&self) {
        let Ok(_lock) = crate::infra::config_io::lock_for_update(&Self::file_path()) else {
            tracing::warn!("failed to lock session state");
            return;
        };
        let mut latest = Self::load();
        latest.window_x = self.window_x;
        latest.window_y = self.window_y;
        latest.window_w = self.window_w;
        latest.window_h = self.window_h;
        latest.last_dir = self.last_dir.clone();
        latest.sort_key = self.sort_key.clone();
        latest.sort_order = self.sort_order.clone();
        latest.grid_scroll_y = self.grid_scroll_y;
        latest.selected_path = self.selected_path.clone();
        latest.favorite_dirs = self.favorite_dirs.clone();
        latest.filter_text = self.filter_text.clone();
        latest.left_pane_tab = self.left_pane_tab;
        latest.history_view = self.history_view;
        latest.left_pane_visible = self.left_pane_visible;
        latest.left_pane_width = self.left_pane_width;
        latest.history = self.history.clone();
        latest.save();
    }

    pub fn save_viewer_geometry(rect: Option<(f32, f32, f32, f32)>, maximized: Option<bool>) {
        let Ok(_lock) = crate::infra::config_io::lock_for_update(&Self::file_path()) else {
            tracing::warn!("failed to lock session state");
            return;
        };
        let mut latest = Self::load();
        if let Some((x, y, w, h)) = rect {
            latest.viewer_window_x = Some(x);
            latest.viewer_window_y = Some(y);
            latest.viewer_window_w = Some(w);
            latest.viewer_window_h = Some(h);
        }
        if let Some(value) = maximized {
            latest.viewer_window_maximized = Some(value);
        }
        latest.save();
    }

    fn file_path() -> PathBuf {
        app_base_dir().join("session.json")
    }

    // ── ウィンドウジオメトリ ──────────────────────────────────────────────────

    /// バリデーション済みの初期ウィンドウ位置とサイズを返す。
    /// 保存された位置がモニタ上にない場合はプライマリモニタ中央にフォールバック。
    pub fn valid_window_geometry(&self) -> [f32; 4] {
        let w = if self.window_w >= 400.0 {
            self.window_w
        } else {
            Self::DEFAULT_W
        };
        let h = if self.window_h >= 300.0 {
            self.window_h
        } else {
            Self::DEFAULT_H
        };

        if let (Some(x), Some(y)) = (self.window_x, self.window_y)
            && is_pos_on_screen(x, y, w, h)
        {
            return [x, y, w, h];
        }

        // プライマリモニタ中央へフォールバック
        let (mw, mh) = primary_monitor_size();
        let cx = ((mw - w) * 0.5).max(0.0);
        let cy = ((mh - h) * 0.5).max(0.0);
        [cx, cy, w, h]
    }

    /// Viewer 用に保存した初期ウィンドウ位置とサイズを返す。
    /// 保存値が不足している場合やサイズが不正な場合は `None`。
    pub fn valid_viewer_window_geometry(&self) -> Option<[f32; 4]> {
        let (Some(x), Some(y), Some(w), Some(h)) = (
            self.viewer_window_x,
            self.viewer_window_y,
            self.viewer_window_w,
            self.viewer_window_h,
        ) else {
            return None;
        };
        if !x.is_finite() || !y.is_finite() || !w.is_finite() || !h.is_finite() {
            return None;
        }
        if w <= 0.0 || h <= 0.0 {
            return None;
        }
        Some([x, y, w, h])
    }

    #[cfg(windows)]
    pub fn viewer_monitor_rect_from_saved_geometry(&self) -> Option<[f32; 4]> {
        let (Some(x), Some(y), Some(w), Some(h)) = (
            self.viewer_window_x,
            self.viewer_window_y,
            self.viewer_window_w,
            self.viewer_window_h,
        ) else {
            return None;
        };
        if !x.is_finite() || !y.is_finite() || !w.is_finite() || !h.is_finite() {
            return None;
        }
        if w <= 0.0 || h <= 0.0 {
            return None;
        }

        crate::platform::windows_monitor::monitor_rect_from_point(x + w * 0.5, y + h * 0.5)
    }

    #[cfg(not(windows))]
    pub fn viewer_monitor_rect_from_saved_geometry(&self) -> Option<[f32; 4]> {
        None
    }

    // ── ソートキー変換 ────────────────────────────────────────────────────────

    pub fn parse_sort_key(&self) -> SortKey {
        match self.sort_key.as_str() {
            "modified" => SortKey::Modified,
            "extension" => SortKey::Extension,
            "size" => SortKey::Size,
            "page_count" => SortKey::PageCount,
            _ => SortKey::NameNatural,
        }
    }

    pub fn parse_sort_order(&self) -> SortOrder {
        match self.sort_order.as_str() {
            "asc" => SortOrder::Asc,
            "desc" => SortOrder::Desc,
            _ => default_sort_order_for_key(&self.parse_sort_key()),
        }
    }

    pub fn push_history(&mut self, path: PathBuf, opened_at_ms: u64) {
        let normalized = normalize_path_for_selection(&path);
        self.history.retain(|e| e.normalized_path != normalized);
        let (file_size, modified_unix_ns) = std::fs::metadata(&path)
            .map(|m| {
                (
                    Some(m.len()),
                    m.modified()
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok().map(|d| d.as_nanos())),
                )
            })
            .unwrap_or((None, None));
        self.history.push_front(HistoryEntry {
            normalized_path: normalized,
            path,
            opened_at_ms,
            file_size,
            modified_unix_ns,
        });
        self.history.truncate(Self::MAX_HISTORY_ENTRIES);
    }

    fn sanitize_history_entries(&mut self) {
        for entry in &mut self.history {
            if entry.normalized_path.is_empty() {
                entry.normalized_path = normalize_path_for_selection(&entry.path);
            }
        }
        let mut seen = HashSet::new();
        self.history
            .retain(|entry| seen.insert(entry.normalized_path.clone()));
        self.history.truncate(Self::MAX_HISTORY_ENTRIES);
    }
}

pub(crate) const HISTORY_LIMIT: usize = SessionState::MAX_HISTORY_ENTRIES;

pub fn unix_ns_to_system_time(ns: u128) -> Option<SystemTime> {
    let ns_u64 = u64::try_from(ns).ok()?;
    let duration = Duration::from_nanos(ns_u64);
    UNIX_EPOCH.checked_add(duration)
}

pub(crate) fn app_base_dir() -> PathBuf {
    // 現在は Windows 前提で LOCALAPPDATA を使用する。
    // 将来的に macOS/Linux 対応を行う際は dirs クレートの config_dir への移行を検討する。
    let base = std::env::var("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir());
    base.join(crate::app_identity::app_data_dir())
}

pub fn sort_key_to_str(key: &SortKey) -> &'static str {
    match key {
        SortKey::NameNatural => "name",
        SortKey::Modified => "modified",
        SortKey::Extension => "extension",
        SortKey::Size => "size",
        SortKey::PageCount => "page_count",
    }
}

pub fn sort_order_to_str(order: &SortOrder) -> &'static str {
    match order {
        SortOrder::Asc => "asc",
        SortOrder::Desc => "desc",
    }
}

fn default_sort_order_for_key(key: &SortKey) -> SortOrder {
    match key {
        SortKey::NameNatural | SortKey::Extension => SortOrder::Asc,
        SortKey::Modified | SortKey::Size | SortKey::PageCount => SortOrder::Desc,
    }
}

// ── モニタ判定 ────────────────────────────────────────────────────────────────

/// ウィンドウの中心点が仮想スクリーン内にあるか（全モニタの合算領域）
fn is_pos_on_screen(x: f32, y: f32, w: f32, h: f32) -> bool {
    #[cfg(windows)]
    {
        let (vx, vy, vw, vh) = virtual_screen_rect();
        let cx = x + w * 0.5;
        let cy = y + h * 0.5;
        cx >= vx && cx < vx + vw && cy >= vy && cy < vy + vh
    }
    #[cfg(not(windows))]
    {
        let _ = (x, y, w, h);
        true
    }
}

fn primary_monitor_size() -> (f32, f32) {
    #[cfg(windows)]
    // SM_CXSCREEN = 0, SM_CYSCREEN = 1
    // SAFETY: `GetSystemMetrics` は読み取り専用 API で、引数は固定の system metric ID。
    unsafe {
        (GetSystemMetrics(0) as f32, GetSystemMetrics(1) as f32)
    }
    #[cfg(not(windows))]
    {
        (1920.0, 1080.0)
    }
}

#[cfg(windows)]
fn virtual_screen_rect() -> (f32, f32, f32, f32) {
    // SM_XVIRTUALSCREEN=76, SM_YVIRTUALSCREEN=77
    // SM_CXVIRTUALSCREEN=78, SM_CYVIRTUALSCREEN=79
    // SAFETY: `GetSystemMetrics` は読み取り専用 API で、引数は仮想スクリーンの fixed ID。
    unsafe {
        (
            GetSystemMetrics(76) as f32,
            GetSystemMetrics(77) as f32,
            GetSystemMetrics(78) as f32,
            GetSystemMetrics(79) as f32,
        )
    }
}

#[cfg(windows)]
#[link(name = "User32")]
unsafe extern "system" {
    fn GetSystemMetrics(nIndex: i32) -> i32;
}
