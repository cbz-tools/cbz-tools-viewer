//! Viewer ページローダー。
//!
//! 最新勝ちの request queue、reader cache、frame cache、animation stream をまとめて持つ。
//! interactive worker 2 本と background worker 群を起動し、viewer 用 decode を返す。

use std::{
    collections::HashMap,
    num::NonZeroUsize,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::Instant,
};

use anyhow::Context;
use bytes::Bytes;
use lru::LruCache;

use crate::{
    domain::app_settings::ViewerQuality,
    domain::{page::ImageFormatHint, page_map::SourceRevision},
    infra::{
        archive::folder::FolderImageReader,
        archive::open_book_reader,
        cache::viewer_bgra::{BgraContentIdentity, frames_content_identity},
        image::decode as img,
    },
    repaint::RepaintNotifier,
};

/// frame_cache は worker 数に連動させず 2 件固定。
pub const FRAME_CACHE_CAP: usize = 2;

pub fn frame_cache_cap_from_worker_count(_worker_count: usize) -> usize {
    FRAME_CACHE_CAP
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ViewerFrameStage {
    Full,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AnimationStartMode {
    Replace,
    LoopAppend,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ViewerRequestKind {
    Display,
    AnimationStreamStart(AnimationStartMode),
    AnimationStreamFill,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewerResultKind {
    Display,
    AnimationFramesChunk,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AnimationStreamFailure {
    Retryable,
    RestartRequired,
    InvalidInput,
    Decode,
}

impl AnimationStreamFailure {
    fn from_source_error(error: &anyhow::Error) -> Self {
        use std::io::ErrorKind;

        let retryable = error.downcast_ref::<std::io::Error>().is_some_and(|io| {
            matches!(io.kind(), ErrorKind::Interrupted | ErrorKind::WouldBlock | ErrorKind::TimedOut)
                // ERROR_SHARING_VIOLATION and ERROR_LOCK_VIOLATION on Windows.
                || (cfg!(windows) && matches!(io.raw_os_error(), Some(32 | 33)))
        });
        if retryable {
            Self::Retryable
        } else {
            Self::InvalidInput
        }
    }
}

// ── 公開型 ────────────────────────────────────────────────────────────────────

/// ページロードリクエスト。
#[derive(Clone)]
pub struct ViewerRequest {
    /// リクエスト識別子。古い結果を捨てるために使う。
    pub id: u64,
    /// アーカイブのパス
    pub path: Arc<Path>,
    /// 左ページ（単ページ時 or 見開き左）。None = ブランク
    pub page_left: Option<u32>,
    /// 右ページ（見開き右）。None = なし
    pub page_right: Option<u32>,
    /// 表示幅（px）。TurboJPEG DCT スケール選択に使用。0 = スケーリングなし
    pub display_w: u32,
    /// 表示高さ（px）。縦長ページの target 推定に使用。0 = 高さ制約なし
    pub display_h: u32,
    pub full_equivalent_w: u32,
    /// ビューア画質プロファイル
    pub quality: ViewerQuality,
    /// GPU テクスチャ上限（wgpu max_texture_dimension_2d）。0 = 8192 として扱う
    pub max_tex_side: u32,
    /// ワーカーフレームキャッシュ上限（件数）
    pub frame_cache_cap: usize,
    /// リクエスト種別
    pub kind: ViewerRequestKind,
    /// UI 側 view index（ログ相関用）
    pub view_idx: u32,
    /// enqueue 時刻（queue wait 計測用）
    pub enqueued_at: Instant,
    /// 同一ナビゲーション相関ID
    pub nav_id: u64,
    /// true=表示要求, false=background
    pub interactive: bool,
}

/// ページロード結果。
#[derive(Clone, Debug)]
pub struct ViewerResult {
    pub request_kind: ViewerRequestKind,
    /// 対応するリクエスト ID（古い結果は UI 側で破棄）
    pub request_id: u64,
    /// 左ページのデコード済みフレーム列（None = ブランク or エラー）
    /// Arc 共有: キャッシュヒット時のコピーコストなし
    pub left: Option<Arc<Vec<img::FrameData>>>,
    pub(crate) left_content_identity: Option<BgraContentIdentity>,
    /// 右ページのデコード済みフレーム列
    pub right: Option<Arc<Vec<img::FrameData>>>,
    pub(crate) right_content_identity: Option<BgraContentIdentity>,
    /// アーカイブのページ数（初回ロード時に確定）
    pub page_count: u32,
    /// 左ページの元の幅（リサイズ前）
    pub left_orig_w: u32,
    /// 左ページの元の高さ（リサイズ前）
    pub left_orig_h: u32,
    /// 右ページの元の幅（リサイズ前）
    pub right_orig_w: u32,
    /// 右ページの元の高さ（リサイズ前）
    pub right_orig_h: u32,
    /// エラーメッセージ（Some の場合は表示に失敗）
    pub error: Option<String>,
    pub(crate) animation_stream_failure: Option<AnimationStreamFailure>,
    /// The request was deliberately discarded before work began.
    pub cancelled: bool,
    /// 結果種別
    pub kind: ViewerResultKind,
    /// 左ページのフレームが animation stream 由来か
    pub left_is_animation_stream: bool,
    /// 右ページのフレームが animation stream 由来か
    pub right_is_animation_stream: bool,
    /// 左ページが全フレーム保持型のアニメーションか
    pub left_is_animation_ready: bool,
    /// 右ページが全フレーム保持型のアニメーションか
    pub right_is_animation_ready: bool,
    /// animation stream chunk の exhausted 状態（左）
    pub left_stream_exhausted: bool,
    /// animation stream chunk の exhausted 状態（右）
    pub right_stream_exhausted: bool,
    /// worker queue wait
    pub queue_wait_ms: u128,
    /// worker decode 時間（合算）
    pub decode_ms: u128,
    /// UI 側 view index（ログ相関用）
    pub view_idx: u32,
    /// 同一ナビゲーション相関ID
    pub nav_id: u64,
    /// 要求時ページ（stale時のcache判断用）
    pub page_left: Option<u32>,
    pub page_right: Option<u32>,
    /// ワーカー要求時の表示条件（BGRA8 cache key整合性用）
    pub request_display_w: u32,
    pub request_display_h: u32,
    pub request_full_equivalent_w: u32,
    pub request_quality: ViewerQuality,
    pub request_max_tex_side: u32,
    /// 実行worker名
    pub worker: String,
}

impl ViewerResult {
    fn cancelled(req: &ViewerRequest, worker: &str) -> Self {
        Self {
            request_id: req.id,
            request_kind: req.kind,
            left: None,
            left_content_identity: None,
            right: None,
            right_content_identity: None,
            page_count: 0,
            left_orig_w: 0,
            left_orig_h: 0,
            right_orig_w: 0,
            right_orig_h: 0,
            error: None,
            animation_stream_failure: None,
            cancelled: true,
            kind: match req.kind {
                ViewerRequestKind::AnimationStreamStart(_)
                | ViewerRequestKind::AnimationStreamFill => ViewerResultKind::AnimationFramesChunk,
                ViewerRequestKind::Display => ViewerResultKind::Display,
            },
            left_is_animation_stream: false,
            right_is_animation_stream: false,
            left_is_animation_ready: false,
            right_is_animation_ready: false,
            left_stream_exhausted: false,
            right_stream_exhausted: false,
            queue_wait_ms: 0,
            decode_ms: 0,
            view_idx: req.view_idx,
            nav_id: req.nav_id,
            page_left: req.page_left,
            page_right: req.page_right,
            request_display_w: req.display_w,
            request_display_h: req.display_h,
            request_full_equivalent_w: req.full_equivalent_w,
            request_quality: req.quality,
            request_max_tex_side: req.max_tex_side,
            worker: worker.to_owned(),
        }
    }
}

#[derive(Clone)]
pub struct ViewerLoadRequest {
    pub path: Arc<Path>,
    pub view_idx: u32,
    pub page_left: Option<u32>,
    pub page_right: Option<u32>,
    pub display_w: u32,
    pub display_h: u32,
    pub full_equivalent_w: u32,
    pub quality: ViewerQuality,
    pub max_tex_side: u32,
    pub frame_cache_cap: usize,
    pub nav_id: u64,
    pub interactive: bool,
}

// ── ViewerLoader ──────────────────────────────────────────────────────────────

/// バックグラウンドスレッドへのハンドル。
pub struct ViewerLoader {
    interactive_even_shared: Arc<SharedQueue>,
    interactive_odd_shared: Arc<SharedQueue>,
    background_shards: Vec<Arc<SharedQueue>>,
    spad_next_shared: Arc<SharedQueue>,
    spad_prev_shared: Arc<SharedQueue>,
    pub(crate) background_worker_count: usize,
    interactive_result_tx: mpsc::Sender<ViewerResult>,
    interactive_result_rx: Mutex<mpsc::Receiver<ViewerResult>>,
    background_result_rx: Mutex<mpsc::Receiver<ViewerResult>>,
    background_result_tx: mpsc::Sender<ViewerResult>,
    background_wake: RepaintNotifier,
    background_wake_rx: Mutex<mpsc::Receiver<()>>,
    spad_next_result_tx: mpsc::Sender<ViewerResult>,
    spad_next_result_rx: Mutex<mpsc::Receiver<ViewerResult>>,
    spad_prev_result_tx: mpsc::Sender<ViewerResult>,
    spad_prev_result_rx: Mutex<mpsc::Receiver<ViewerResult>>,
    repaint: RepaintNotifier,
    next_id: AtomicU64,
}

#[derive(Debug)]
pub enum ViewerLoaderInitError {
    ThreadSpawn {
        worker: String,
        source: std::io::Error,
    },
}

impl std::fmt::Display for ViewerLoaderInitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ThreadSpawn { worker, source } => {
                write!(f, "viewer loader thread spawn failed ({worker}): {source}")
            }
        }
    }
}

impl std::error::Error for ViewerLoaderInitError {}

impl Drop for ViewerLoader {
    fn drop(&mut self) {
        self.interactive_even_shared.shutdown();
        self.interactive_odd_shared.shutdown();
        for shared in &self.background_shards {
            shared.shutdown();
        }
        self.spad_next_shared.shutdown();
        self.spad_prev_shared.shutdown();
    }
}

impl ViewerLoader {
    /// ローダースレッドを起動して `ViewerLoader` を返す。
    pub fn spawn(
        repaint: RepaintNotifier,
        background_worker_count: usize,
    ) -> Result<Self, ViewerLoaderInitError> {
        let background_worker_count = background_worker_count.max(1);
        let interactive_even_shared = Arc::new(SharedQueue {
            pending: Mutex::new(None),
            animation_stream_prune_generation: AtomicU64::new(0),
            condvar: Condvar::new(),
            shutdown: AtomicBool::new(false),
        });
        let interactive_odd_shared = Arc::new(SharedQueue {
            pending: Mutex::new(None),
            animation_stream_prune_generation: AtomicU64::new(0),
            condvar: Condvar::new(),
            shutdown: AtomicBool::new(false),
        });
        let background_shards: Vec<Arc<SharedQueue>> = (0..background_worker_count)
            .map(|_| {
                Arc::new(SharedQueue {
                    pending: Mutex::new(None),
                    animation_stream_prune_generation: AtomicU64::new(0),
                    condvar: Condvar::new(),
                    shutdown: AtomicBool::new(false),
                })
            })
            .collect();
        let spad_next_shared = Arc::new(SharedQueue {
            pending: Mutex::new(None),
            animation_stream_prune_generation: AtomicU64::new(0),
            condvar: Condvar::new(),
            shutdown: AtomicBool::new(false),
        });
        let spad_prev_shared = Arc::new(SharedQueue {
            pending: Mutex::new(None),
            animation_stream_prune_generation: AtomicU64::new(0),
            condvar: Condvar::new(),
            shutdown: AtomicBool::new(false),
        });
        let (interactive_result_tx, interactive_result_rx) = mpsc::channel();
        let (background_result_tx, background_result_rx) = mpsc::channel();
        let (background_wake_tx, background_wake_rx) = mpsc::sync_channel(1);
        let background_wake = RepaintNotifier::new(move || {
            let _ = background_wake_tx.try_send(());
        });
        let (spad_next_result_tx, spad_next_result_rx) = mpsc::channel();
        let (spad_prev_result_tx, spad_prev_result_rx) = mpsc::channel();
        let mut started_queues: Vec<Arc<SharedQueue>> = Vec::new();

        let interactive_even_shared2 = Arc::clone(&interactive_even_shared);
        let result_tx_interactive_even = interactive_result_tx.clone();
        let repaint_interactive_even = repaint.clone();
        if let Err(e) = thread::Builder::new()
            .name("viewer-loader-interactive-even".into())
            .spawn(move || {
                worker_loop(
                    interactive_even_shared2,
                    result_tx_interactive_even,
                    repaint_interactive_even,
                    "interactive-even".to_string(),
                    true,
                )
            })
        {
            shutdown_started_queues(&started_queues);
            return Err(ViewerLoaderInitError::ThreadSpawn {
                worker: "interactive-even".to_owned(),
                source: e,
            });
        }
        started_queues.push(Arc::clone(&interactive_even_shared));

        let interactive_odd_shared2 = Arc::clone(&interactive_odd_shared);
        let result_tx_interactive_odd = interactive_result_tx.clone();
        let repaint_interactive_odd = repaint.clone();
        if let Err(e) = thread::Builder::new()
            .name("viewer-loader-interactive-odd".into())
            .spawn(move || {
                worker_loop(
                    interactive_odd_shared2,
                    result_tx_interactive_odd,
                    repaint_interactive_odd,
                    "interactive-odd".to_string(),
                    true,
                )
            })
        {
            shutdown_started_queues(&started_queues);
            return Err(ViewerLoaderInitError::ThreadSpawn {
                worker: "interactive-odd".to_owned(),
                source: e,
            });
        }
        started_queues.push(Arc::clone(&interactive_odd_shared));

        for (shard_idx, background_shared) in background_shards.iter().enumerate() {
            let background_shared = Arc::clone(background_shared);
            let background_shared_for_thread = Arc::clone(&background_shared);
            let result_tx_bg = background_result_tx.clone();
            let repaint_bg = background_wake.clone();
            let worker_name = format!("background-{}", shard_idx);
            let thread_name = format!("viewer-loader-{worker_name}");
            if let Err(e) = thread::Builder::new().name(thread_name).spawn(move || {
                worker_loop(
                    background_shared_for_thread,
                    result_tx_bg,
                    repaint_bg,
                    worker_name,
                    false,
                )
            }) {
                shutdown_started_queues(&started_queues);
                return Err(ViewerLoaderInitError::ThreadSpawn {
                    worker: format!("background-{shard_idx}"),
                    source: e,
                });
            }
            started_queues.push(Arc::clone(&background_shared));
        }

        let spad_next_shared2 = Arc::clone(&spad_next_shared);
        let repaint_spad_next = repaint.clone();
        let spad_next_worker_tx = spad_next_result_tx.clone();
        if let Err(e) = thread::Builder::new()
            .name("viewer-loader-spad-next".into())
            .spawn(move || {
                worker_loop(
                    spad_next_shared2,
                    spad_next_worker_tx,
                    repaint_spad_next,
                    "spad-next".to_string(),
                    false,
                )
            })
        {
            shutdown_started_queues(&started_queues);
            return Err(ViewerLoaderInitError::ThreadSpawn {
                worker: "spad-next".to_owned(),
                source: e,
            });
        }
        started_queues.push(Arc::clone(&spad_next_shared));

        let spad_prev_shared2 = Arc::clone(&spad_prev_shared);
        let repaint_spad_prev = repaint.clone();
        let spad_prev_worker_tx = spad_prev_result_tx.clone();
        if let Err(e) = thread::Builder::new()
            .name("viewer-loader-spad-prev".into())
            .spawn(move || {
                worker_loop(
                    spad_prev_shared2,
                    spad_prev_worker_tx,
                    repaint_spad_prev,
                    "spad-prev".to_string(),
                    false,
                )
            })
        {
            shutdown_started_queues(&started_queues);
            return Err(ViewerLoaderInitError::ThreadSpawn {
                worker: "spad-prev".to_owned(),
                source: e,
            });
        }
        started_queues.push(Arc::clone(&spad_prev_shared));

        Ok(Self {
            interactive_even_shared,
            interactive_odd_shared,
            background_shards,
            spad_next_shared,
            spad_prev_shared,
            background_worker_count,
            interactive_result_tx,
            interactive_result_rx: Mutex::new(interactive_result_rx),
            background_result_rx: Mutex::new(background_result_rx),
            background_result_tx,
            background_wake,
            background_wake_rx: Mutex::new(background_wake_rx),
            spad_next_result_tx,
            spad_next_result_rx: Mutex::new(spad_next_result_rx),
            spad_prev_result_tx,
            spad_prev_result_rx: Mutex::new(spad_prev_result_rx),
            repaint,
            next_id: AtomicU64::new(1),
        })
    }

    /// フルデコードリクエストを送信し、割り当てられた ID を返す。
    /// 未処理の古いリクエストは上書きされる（最新勝ち）。
    pub fn send_request(&self, request: ViewerLoadRequest) -> u64 {
        let req = Self::build_request(
            request,
            ViewerRequestKind::Display,
            self.next_id.fetch_add(1, Ordering::Relaxed),
        );
        self.enqueue(req)
    }

    pub fn send_animation_stream_start(
        &self,
        request: ViewerLoadRequest,
        mode: AnimationStartMode,
    ) -> u64 {
        let req = Self::build_request(
            request,
            ViewerRequestKind::AnimationStreamStart(mode),
            self.next_id.fetch_add(1, Ordering::Relaxed),
        );
        self.enqueue(req)
    }

    pub fn send_animation_stream_fill(&self, request: ViewerLoadRequest) -> u64 {
        let req = Self::build_request(
            request,
            ViewerRequestKind::AnimationStreamFill,
            self.next_id.fetch_add(1, Ordering::Relaxed),
        );
        self.enqueue(req)
    }

    /// Interactive worker-local animation streams are invalid across navigation.
    /// Pruning is a control generation, never a request-slot replacement.
    pub fn send_animation_stream_prune(&self, nav_id: u64, view_idx: u32) {
        self.interactive_even_shared.prune_animation_streams(nav_id);
        self.interactive_odd_shared.prune_animation_streams(nav_id);
        tracing::trace!(
            "[viewer-animation-stream-prune] nav_id={} view={} workers=interactive-even,interactive-odd",
            nav_id,
            view_idx
        );
    }

    pub fn send_spad_next_request(&self, request: ViewerLoadRequest) -> u64 {
        let req = Self::build_request(
            request,
            ViewerRequestKind::Display,
            self.next_id.fetch_add(1, Ordering::Relaxed),
        );
        self.enqueue_to_shared(
            req,
            &self.spad_next_shared,
            &self.spad_next_result_tx,
            &self.repaint,
        )
    }

    pub fn send_spad_prev_request(&self, request: ViewerLoadRequest) -> u64 {
        let req = Self::build_request(
            request,
            ViewerRequestKind::Display,
            self.next_id.fetch_add(1, Ordering::Relaxed),
        );
        self.enqueue_to_shared(
            req,
            &self.spad_prev_shared,
            &self.spad_prev_result_tx,
            &self.repaint,
        )
    }

    fn build_request(
        request: ViewerLoadRequest,
        kind: ViewerRequestKind,
        id: u64,
    ) -> ViewerRequest {
        ViewerRequest {
            id,
            path: request.path,
            page_left: request.page_left,
            page_right: request.page_right,
            display_w: request.display_w,
            display_h: request.display_h,
            full_equivalent_w: request.full_equivalent_w,
            quality: request.quality,
            max_tex_side: request.max_tex_side,
            frame_cache_cap: request.frame_cache_cap,
            kind,
            view_idx: request.view_idx,
            enqueued_at: Instant::now(),
            nav_id: request.nav_id,
            interactive: request.interactive,
        }
    }

    fn enqueue(&self, req: ViewerRequest) -> u64 {
        let page = req.page_left.or(req.page_right).unwrap_or(0);
        let shared = if req.interactive {
            if page.is_multiple_of(2) {
                &self.interactive_even_shared
            } else {
                &self.interactive_odd_shared
            }
        } else {
            &self.background_shards[page as usize % self.background_worker_count]
        };
        let (result_tx, wake) = if req.interactive {
            (&self.interactive_result_tx, &self.repaint)
        } else {
            (&self.background_result_tx, &self.background_wake)
        };
        self.enqueue_to_shared(req, shared, result_tx, wake)
    }

    fn enqueue_to_shared(
        &self,
        req: ViewerRequest,
        shared: &Arc<SharedQueue>,
        result_tx: &mpsc::Sender<ViewerResult>,
        wake: &RepaintNotifier,
    ) -> u64 {
        let id = req.id;
        let replaced = {
            let mut guard = match shared.pending.lock() {
                Ok(g) => g,
                Err(_) => {
                    tracing::error!("viewer_loader pending mutex poisoned");
                    if result_tx
                        .send(ViewerResult::cancelled(&req, "queue-poisoned"))
                        .is_ok()
                    {
                        wake.request_repaint();
                    }
                    return id;
                }
            };
            (*guard).replace(req)
        };
        if let Some(replaced) = replaced
            && result_tx
                .send(ViewerResult::cancelled(&replaced, "queue-overwrite"))
                .is_ok()
        {
            wake.request_repaint();
        }
        shared.condvar.notify_one();
        id
    }

    /// 完了した結果を 1 件取り出す（ノンブロッキング）。
    pub fn try_recv_interactive(&self) -> Option<ViewerResult> {
        match self.interactive_result_rx.lock() {
            Ok(rx) => rx.try_recv().ok(),
            Err(_) => {
                tracing::error!("viewer_loader interactive_result_rx mutex poisoned");
                None
            }
        }
    }

    pub fn try_recv_background(&self) -> Option<ViewerResult> {
        match self.background_result_rx.lock() {
            Ok(rx) => rx.try_recv().ok(),
            Err(_) => {
                tracing::error!("viewer_loader background_result_rx mutex poisoned");
                None
            }
        }
    }

    pub(crate) fn wake_background_manager(&self) {
        self.background_wake.request_repaint();
    }

    pub(crate) fn wait_background_event(&self) -> bool {
        self.background_wake_rx
            .lock()
            .is_ok_and(|rx| rx.recv().is_ok())
    }

    pub fn try_recv_spad_next(&self) -> Option<ViewerResult> {
        match self.spad_next_result_rx.lock() {
            Ok(rx) => rx.try_recv().ok(),
            Err(_) => {
                tracing::error!("viewer_loader spad_next_result_rx mutex poisoned");
                None
            }
        }
    }

    pub fn try_recv_spad_prev(&self) -> Option<ViewerResult> {
        match self.spad_prev_result_rx.lock() {
            Ok(rx) => rx.try_recv().ok(),
            Err(_) => {
                tracing::error!("viewer_loader spad_prev_result_rx mutex poisoned");
                None
            }
        }
    }

    /// チャネル内の未受信結果を全て破棄する。
    /// ViewerState を drop する前に呼ぶことで Arc<Vec<FrameData>> を確実に解放する。
    pub fn flush(&self) {
        while self.try_recv_interactive().is_some() {}
        while self.try_recv_background().is_some() {}
        while self.try_recv_spad_next().is_some() {}
        while self.try_recv_spad_prev().is_some() {}
    }

    pub fn peek_next_request_id(&self) -> u64 {
        self.next_id.load(Ordering::Relaxed)
    }
}

// ── 内部型・ワーカー ──────────────────────────────────────────────────────────

struct SharedQueue {
    pending: Mutex<Option<ViewerRequest>>,
    animation_stream_prune_generation: AtomicU64,
    condvar: Condvar,
    shutdown: AtomicBool,
}

impl SharedQueue {
    fn prune_animation_streams(&self, nav_id: u64) {
        self.animation_stream_prune_generation
            .fetch_max(nav_id, Ordering::AcqRel);
        // Pair the wake with the mutex used by the worker's condvar wait so
        // a prune cannot be lost between checking the generation and sleeping.
        let _pending = self.pending.lock().ok();
        self.condvar.notify_one();
    }

    fn shutdown(&self) {
        self.shutdown.store(true, Ordering::Release);
        self.condvar.notify_all();
    }

    fn is_shutdown(&self) -> bool {
        self.shutdown.load(Ordering::Acquire)
    }
}

/// キャッシュキー: (page_n, display_w, display_h, quality)
type PageKey = (u32, u32, u32, ViewerQuality, u32, u32, ViewerFrameStage);

/// BookReader を再利用するためのキャッシュエントリ。
struct CachedReader {
    path: PathBuf,
    source_revision: Option<SourceRevision>,
    reader: Box<dyn crate::infra::archive::BookReader>,

    /// プローブで解凍済みのバイト列キャッシュ: (page_n, bytes)。
    /// フルデコード時に消費して Deflate 二重展開を防ぐ。
    raw_cache: Option<(u32, Bytes)>,

    /// デコード済みフレーム LRU キャッシュ: (page_n, display_w) → frames + logical original size。
    /// キャッシュヒット時はフル ZIP 解凍 + JPEG デコードをスキップ（ページ戻り等に有効）。
    frame_cache: LruCache<PageKey, Arc<CachedFrame>>,
    /// animated image の逐次フレーム供給状態。
    animation_streams: HashMap<AnimationStreamKey, CachedAnimationStream>,
    /// Animation stream request の navigation 世代。古い Start/Fill は復活させない。
    animation_stream_generation: u64,
}

type AnimationStreamKey = (u32, u32);

struct CachedAnimationStream {
    source: img::AnimationFrameSource,
    canvas_w: u32,
    canvas_h: u32,
    gpu_safety_side: u32,
}

struct CachedFrame {
    frames: Arc<Vec<img::FrameData>>,
    content_identity: Option<BgraContentIdentity>,
    logical_orig_w: u32,
    logical_orig_h: u32,
    animation_ready: bool,
}

const FAILED_PAGE_TEXT: &str = "PAGE LOAD FAILED";
const FAILED_PAGE_BG_BGRA: [u8; 4] = [224, 224, 224, 255];
const FAILED_PAGE_FG_BGRA: [u8; 4] = [80, 80, 80, 255];
const FAILED_PAGE_FONT_W: u32 = 5;
const FAILED_PAGE_FONT_H: u32 = 7;
// 文字サイズはページ高さの約 1/2 まで下げる目安。
const FAILED_PAGE_TEXT_HEIGHT_SCALE_DIVISOR: u32 = 6;
// 幅側も同じく縮めて、幅基準で scale が支配されても小さくする。
const FAILED_PAGE_TEXT_WIDTH_SCALE_DIVISOR: u32 = 2;
const FAILED_PAGE_TEXT_MIN_SCALE: u32 = 2;

#[derive(Clone)]
struct FailedPageSpec {
    frames: Arc<Vec<img::FrameData>>,
    width: u32,
    height: u32,
}

struct PageLoadOutcome {
    page: DisplayPage,
}

fn worker_loop(
    shared: Arc<SharedQueue>,
    result_tx: mpsc::Sender<ViewerResult>,
    repaint: RepaintNotifier,
    worker_name: String,
    check_superseded: bool,
) {
    let mut cache: Option<CachedReader> = None;

    loop {
        // リクエストが届くまで待機（Condvar）
        let req: Option<ViewerRequest> = {
            let mut guard = match shared.pending.lock() {
                Ok(g) => g,
                Err(_) => {
                    tracing::error!("viewer_loader pending mutex poisoned");
                    break;
                }
            };
            loop {
                if let Some(r) = guard.take() {
                    break Some(r);
                }
                if shared.is_shutdown() {
                    return;
                }
                if cache.as_ref().is_some_and(|cached| {
                    shared
                        .animation_stream_prune_generation
                        .load(Ordering::Acquire)
                        > cached.animation_stream_generation
                }) {
                    break None;
                }
                guard = match shared.condvar.wait(guard) {
                    Ok(g) => g,
                    Err(_) => {
                        tracing::error!("viewer_loader condvar wait poisoned");
                        return;
                    }
                };
            }
        };
        let Some(req) = req else {
            apply_animation_stream_prune(&mut cache, &shared);
            continue;
        };
        apply_animation_stream_prune(&mut cache, &shared);
        if req.interactive
            && matches!(
                req.kind,
                ViewerRequestKind::AnimationStreamStart(_) | ViewerRequestKind::AnimationStreamFill
            )
            && cache
                .as_ref()
                .is_some_and(|cached| req.nav_id < cached.animation_stream_generation)
        {
            tracing::trace!(
                "[viewer-animation-stream-skip] nav_id={} req={} view={} reason=stale_generation worker={}",
                req.nav_id,
                req.id,
                req.view_idx,
                worker_name
            );
            let cancelled = ViewerResult::cancelled(&req, &worker_name);
            if result_tx.send(cancelled).is_ok() {
                repaint.request_repaint();
            }
            continue;
        }
        if check_superseded {
            let superseded = {
                let pending_lock = shared.pending.lock();
                match pending_lock {
                    Ok(guard) => guard
                        .as_ref()
                        .map(|pending| (pending.id, pending.nav_id, pending.view_idx)),
                    Err(_) => None,
                }
            };
            if let Some((latest_req, latest_nav_id, latest_view)) = superseded
                && latest_req != req.id
            {
                let queue_wait_ms = Instant::now()
                    .saturating_duration_since(req.enqueued_at)
                    .as_millis();
                tracing::trace!(
                    "[viewer-request-skip] nav_id={} req={} view={} reason=superseded_before_decode latest_nav_id={} latest_view={} latest_req={} req_kind={:?} interactive={} queue_wait_ms={} worker={}",
                    req.nav_id,
                    req.id,
                    req.view_idx,
                    latest_nav_id,
                    latest_view,
                    latest_req,
                    req.kind,
                    if req.interactive {
                        "interactive"
                    } else {
                        "background"
                    },
                    queue_wait_ms,
                    worker_name
                );
                if req.interactive {
                    let cancelled = ViewerResult::cancelled(&req, &worker_name);
                    if result_tx.send(cancelled).is_ok() {
                        repaint.request_repaint();
                    }
                }
                continue;
            }
        }
        tracing::trace!(
            "[viewer-request-start] nav_id={} req={} view={} kind={} worker={}",
            req.nav_id,
            req.id,
            req.view_idx,
            if req.interactive {
                "interactive"
            } else {
                "background"
            },
            worker_name
        );

        let result = process_request(&req, &mut cache, &worker_name);
        tracing::trace!(
            request_id = result.request_id,
            page_count  = result.page_count,
            left  = result.left.is_some(),
            right = result.right.is_some(),
            error = ?result.error,
            "viewer_loader: request done"
        );

        // 結果送信（受信側が既にドロップしていればスレッドを終了）
        if result_tx.send(result).is_err() {
            break;
        }
        tracing::trace!("viewer_loader: request_repaint sent");
        repaint.request_repaint();
    }
}

fn apply_animation_stream_prune(cache: &mut Option<CachedReader>, shared: &SharedQueue) {
    if let Some(cached) = cache.as_mut() {
        let prune_generation = shared
            .animation_stream_prune_generation
            .load(Ordering::Acquire);
        if prune_generation > cached.animation_stream_generation {
            cached.animation_stream_generation = prune_generation;
            cached.animation_streams.clear();
        }
    }
}

fn process_request(
    req: &ViewerRequest,
    cache: &mut Option<CachedReader>,
    worker_name: &str,
) -> ViewerResult {
    let req_started = Instant::now();
    let queue_wait_ms = req_started
        .saturating_duration_since(req.enqueued_at)
        .as_millis();
    tracing::trace!(
        "[viewer-worker-start] nav_id={} req={} view={} queue_wait_ms={} kind={} worker={}",
        req.nav_id,
        req.id,
        req.view_idx,
        queue_wait_ms,
        if req.interactive {
            "interactive"
        } else {
            "background"
        },
        worker_name
    );
    if !req.interactive
        && let Some(page) = req.page_left.or(req.page_right)
    {
        tracing::trace!(
            "[prefetch-page-start] req={} page={} shard={} view={}",
            req.id,
            page,
            worker_name,
            req.view_idx
        );
    }
    // ── ZipReader キャッシュ確認 ─────────────────────────────────────────────
    let source_revision = || {
        let metadata = std::fs::metadata(&req.path).ok()?;
        Some(SourceRevision::from_file_state(
            metadata.len(),
            metadata.modified().ok(),
        ))
    };
    let reader_ok = cache.as_ref().is_some_and(|cached| {
        cached.path.as_path() == req.path.as_ref()
            && (!matches!(req.kind, ViewerRequestKind::AnimationStreamStart(_))
                || cached.source_revision == source_revision())
    });

    if !reader_ok {
        let open_started = Instant::now();
        match open_book_reader_for_viewer_worker(req.path.as_ref()) {
            Ok(r) => {
                tracing::debug!(
                    path = %req.path.display(),
                    elapsed_ms = open_started.elapsed().as_millis(),
                    "viewer_loader: open_book_reader complete"
                );
                *cache = Some(CachedReader {
                    path: req.path.as_ref().to_owned(),
                    source_revision: source_revision(),
                    reader: r,
                    raw_cache: None,
                    frame_cache: LruCache::new(
                        NonZeroUsize::new(req.frame_cache_cap.max(1)).unwrap_or(NonZeroUsize::MIN),
                    ),
                    animation_streams: HashMap::new(),
                    animation_stream_generation: 0,
                });
            }
            Err(e) => {
                tracing::error!("viewer_loader: open_book_reader: {e:#}");
                return ViewerResult {
                    request_kind: req.kind,
                    request_id: req.id,
                    left: None,
                    left_content_identity: None,
                    right: None,
                    right_content_identity: None,
                    page_count: 0,
                    left_orig_w: 0,
                    left_orig_h: 0,
                    right_orig_w: 0,
                    right_orig_h: 0,
                    error: Some(format!("{e:#}")),
                    animation_stream_failure: (req.kind != ViewerRequestKind::Display)
                        .then(|| AnimationStreamFailure::from_source_error(&e)),
                    cancelled: false,
                    kind: ViewerResultKind::Display,
                    left_is_animation_stream: false,
                    right_is_animation_stream: false,
                    left_is_animation_ready: false,
                    right_is_animation_ready: false,
                    left_stream_exhausted: false,
                    right_stream_exhausted: false,
                    queue_wait_ms,
                    decode_ms: 0,
                    view_idx: req.view_idx,
                    nav_id: req.nav_id,
                    page_left: req.page_left,
                    page_right: req.page_right,
                    request_display_w: req.display_w,
                    request_display_h: req.display_h,
                    request_full_equivalent_w: req.full_equivalent_w,
                    request_quality: req.quality,
                    request_max_tex_side: req.max_tex_side,
                    worker: worker_name.to_owned(),
                };
            }
        }
    }

    let Some(cache_ref) = cache.as_ref() else {
        return ViewerResult {
            request_kind: req.kind,
            request_id: req.id,
            left: None,
            left_content_identity: None,
            right: None,
            right_content_identity: None,
            page_count: 0,
            left_orig_w: 0,
            left_orig_h: 0,
            right_orig_w: 0,
            right_orig_h: 0,
            error: Some("viewer cache unavailable".to_owned()),
            animation_stream_failure: None,
            cancelled: false,
            kind: ViewerResultKind::Display,
            left_is_animation_stream: false,
            right_is_animation_stream: false,
            left_is_animation_ready: false,
            right_is_animation_ready: false,
            left_stream_exhausted: false,
            right_stream_exhausted: false,
            queue_wait_ms,
            decode_ms: 0,
            view_idx: req.view_idx,
            nav_id: req.nav_id,
            page_left: req.page_left,
            page_right: req.page_right,
            request_display_w: req.display_w,
            request_display_h: req.display_h,
            request_full_equivalent_w: req.full_equivalent_w,
            request_quality: req.quality,
            request_max_tex_side: req.max_tex_side,
            worker: worker_name.to_owned(),
        };
    };
    let page_count = cache_ref.reader.page_count();
    if page_count == 0 {
        tracing::warn!(
            path = %req.path.display(),
            kind = ?req.kind,
            "viewer_loader: page_count is zero"
        );
    }

    if let Some(cached) = cache.as_mut() {
        let cap = NonZeroUsize::new(req.frame_cache_cap.max(1)).unwrap_or(NonZeroUsize::MIN);
        if cached.frame_cache.cap() != cap {
            cached.frame_cache.resize(cap);
        }
        if req.interactive
            && req.kind == ViewerRequestKind::Display
            && req.nav_id > cached.animation_stream_generation
        {
            cached.animation_stream_generation = req.nav_id;
            cached.animation_streams.clear();
        }
        if req.interactive
            && matches!(
                req.kind,
                ViewerRequestKind::AnimationStreamStart(_) | ViewerRequestKind::AnimationStreamFill
            )
        {
            if req.nav_id > cached.animation_stream_generation {
                cached.animation_streams.clear();
            }
            cached.animation_stream_generation = cached.animation_stream_generation.max(req.nav_id);
        }
    }

    let mut result = ViewerResult {
        request_kind: req.kind,
        request_id: req.id,
        left: None,
        left_content_identity: None,
        right: None,
        right_content_identity: None,
        page_count,
        left_orig_w: 0,
        left_orig_h: 0,
        right_orig_w: 0,
        right_orig_h: 0,
        error: None,
        animation_stream_failure: None,
        cancelled: false,
        kind: ViewerResultKind::Display,
        left_is_animation_stream: false,
        right_is_animation_stream: false,
        left_is_animation_ready: false,
        right_is_animation_ready: false,
        left_stream_exhausted: false,
        right_stream_exhausted: false,
        queue_wait_ms,
        decode_ms: 0,
        view_idx: req.view_idx,
        nav_id: req.nav_id,
        page_left: req.page_left,
        page_right: req.page_right,
        request_display_w: req.display_w,
        request_display_h: req.display_h,
        request_full_equivalent_w: req.full_equivalent_w,
        request_quality: req.quality,
        request_max_tex_side: req.max_tex_side,
        worker: worker_name.to_owned(),
    };

    if matches!(
        req.kind,
        ViewerRequestKind::AnimationStreamStart(_) | ViewerRequestKind::AnimationStreamFill
    ) {
        match cache.as_mut() {
            Some(cached) => process_animation_stream_request(req, cached, result),
            None => {
                result.error = Some("viewer cache unavailable".to_owned());
                result
            }
        }
    } else {
        process_display_request(req, cache, worker_name, req_started, result)
    }
}

fn process_display_request(
    req: &ViewerRequest,
    cache: &mut Option<CachedReader>,
    worker_name: &str,
    req_started: Instant,
    mut result: ViewerResult,
) -> ViewerResult {
    let page_count = result.page_count;
    // ── 表示デコード（animated image は初回から stream 開始） ───────────

    if let Some(pn) = req.page_left.filter(|pn| *pn < page_count) {
        let Some(cached) = cache.as_mut() else {
            result.error = Some("viewer cache unavailable".to_owned());
            return result;
        };
        match get_display_page_or_failed(
            cached,
            pn,
            req.display_w,
            req.display_h,
            req.quality,
            req.max_tex_side,
            req.full_equivalent_w,
            req.interactive,
        ) {
            Ok(PageLoadOutcome {
                page: DisplayPage::Static(page),
            }) => {
                result.left_orig_w = page.orig_w;
                result.left_orig_h = page.orig_h;
                result.left_content_identity = page.content_identity;
                result.left = Some(page.frames);
                result.decode_ms = result.decode_ms.saturating_add(page.decode_ms);
            }
            Ok(PageLoadOutcome {
                page: DisplayPage::AnimatedReady(page),
            }) => {
                result.left_orig_w = page.orig_w;
                result.left_orig_h = page.orig_h;
                result.left_content_identity = page.content_identity;
                result.left = Some(page.frames);
                result.left_is_animation_ready = true;
                result.decode_ms = result.decode_ms.saturating_add(page.decode_ms);
            }
            Ok(PageLoadOutcome {
                page: DisplayPage::AnimationStream(page),
            }) => {
                result.left_orig_w = page.orig_w;
                result.left_orig_h = page.orig_h;
                result.left = Some(page.frames);
                result.left_is_animation_stream = true;
                result.left_stream_exhausted = page.exhausted;
            }
            Err(e) => {
                tracing::error!("viewer_loader: decode page {pn}: {e:#}");
                result.error = Some(format!("{e:#}"));
            }
        }
    }

    if let Some(pn) = req.page_right.filter(|pn| *pn < page_count) {
        let Some(cached) = cache.as_mut() else {
            result.error = Some("viewer cache unavailable".to_owned());
            return result;
        };
        match get_display_page_or_failed(
            cached,
            pn,
            req.display_w,
            req.display_h,
            req.quality,
            req.max_tex_side,
            req.full_equivalent_w,
            req.interactive,
        ) {
            Ok(PageLoadOutcome {
                page: DisplayPage::Static(page),
            }) => {
                result.right_orig_w = page.orig_w;
                result.right_orig_h = page.orig_h;
                result.right_content_identity = page.content_identity;
                result.right = Some(page.frames);
                result.decode_ms = result.decode_ms.saturating_add(page.decode_ms);
            }
            Ok(PageLoadOutcome {
                page: DisplayPage::AnimatedReady(page),
            }) => {
                result.right_orig_w = page.orig_w;
                result.right_orig_h = page.orig_h;
                result.right_content_identity = page.content_identity;
                result.right = Some(page.frames);
                result.right_is_animation_ready = true;
                result.decode_ms = result.decode_ms.saturating_add(page.decode_ms);
            }
            Ok(PageLoadOutcome {
                page: DisplayPage::AnimationStream(page),
            }) => {
                result.right_orig_w = page.orig_w;
                result.right_orig_h = page.orig_h;
                result.right = Some(page.frames);
                result.right_is_animation_stream = true;
                result.right_stream_exhausted = page.exhausted;
            }
            Err(e) => {
                tracing::error!("viewer_loader: decode page {pn}: {e:#}");
                if result.error.is_none() {
                    result.error = Some(format!("{e:#}"));
                }
            }
        }
    }

    tracing::trace!(
        request_id = req.id,
        spread = req.page_right.is_some(),
        elapsed_ms = req_started.elapsed().as_millis(),
        "viewer_loader: request timing"
    );
    let result_pages = u8::from(result.left.is_some()) + u8::from(result.right.is_some());
    tracing::trace!(
        "[viewer-worker-done] nav_id={} req={} view={} decode_ms={} result_pages={} kind={} worker={}",
        req.nav_id,
        req.id,
        req.view_idx,
        result.decode_ms,
        result_pages,
        if req.interactive {
            "interactive"
        } else {
            "background"
        },
        worker_name
    );
    result.kind = ViewerResultKind::Display;
    result
}

fn shutdown_started_queues(queues: &[Arc<SharedQueue>]) {
    for shared in queues {
        shared.shutdown();
    }
}

fn open_book_reader_for_viewer_worker(
    path: &Path,
) -> anyhow::Result<Box<dyn crate::infra::archive::BookReader>> {
    if path.is_dir() {
        return Ok(Box::new(FolderImageReader::open_for_viewer(path)?));
    }
    open_book_reader(path)
}

const ANIMATION_STREAM_CHUNK_FRAMES: usize = 8;

fn process_animation_stream_request(
    req: &ViewerRequest,
    cached: &mut CachedReader,
    mut result: ViewerResult,
) -> ViewerResult {
    if let Some(pn) = req.page_left.filter(|pn| *pn < result.page_count) {
        match get_animation_stream_chunk_or_failed(
            cached,
            pn,
            req.display_w,
            req.display_h,
            req.quality,
            req.kind,
            req.max_tex_side,
            req.full_equivalent_w,
        ) {
            Ok(PageLoadOutcome {
                page: DisplayPage::AnimationStream(chunk),
            }) => {
                result.left_stream_exhausted = chunk.exhausted;
                result.left_orig_w = chunk.orig_w;
                result.left_orig_h = chunk.orig_h;
                result.left = Some(chunk.frames);
                result.left_is_animation_stream = true;
            }
            Ok(PageLoadOutcome {
                page: DisplayPage::Static(page),
            }) => {
                result.left_orig_w = page.orig_w;
                result.left_orig_h = page.orig_h;
                result.left_content_identity = page.content_identity;
                result.left = Some(page.frames);
            }
            Ok(PageLoadOutcome {
                page: DisplayPage::AnimatedReady(page),
            }) => {
                result.left_orig_w = page.orig_w;
                result.left_orig_h = page.orig_h;
                result.left_content_identity = page.content_identity;
                result.left = Some(page.frames);
                result.left_is_animation_ready = true;
            }
            Err((failure, e)) => {
                if failure != AnimationStreamFailure::RestartRequired {
                    tracing::error!("viewer_loader: animation stream left page {pn}: {e:#}");
                }
                result.error = Some(format!("{e:#}"));
                result.animation_stream_failure = Some(failure);
            }
        }
    }

    if let Some(pn) = req.page_right.filter(|pn| *pn < result.page_count) {
        match get_animation_stream_chunk_or_failed(
            cached,
            pn,
            req.display_w,
            req.display_h,
            req.quality,
            req.kind,
            req.max_tex_side,
            req.full_equivalent_w,
        ) {
            Ok(PageLoadOutcome {
                page: DisplayPage::AnimationStream(chunk),
            }) => {
                result.right_stream_exhausted = chunk.exhausted;
                result.right_orig_w = chunk.orig_w;
                result.right_orig_h = chunk.orig_h;
                result.right = Some(chunk.frames);
                result.right_is_animation_stream = true;
            }
            Ok(PageLoadOutcome {
                page: DisplayPage::Static(page),
            }) => {
                result.right_orig_w = page.orig_w;
                result.right_orig_h = page.orig_h;
                result.right_content_identity = page.content_identity;
                result.right = Some(page.frames);
            }
            Ok(PageLoadOutcome {
                page: DisplayPage::AnimatedReady(page),
            }) => {
                result.right_orig_w = page.orig_w;
                result.right_orig_h = page.orig_h;
                result.right_content_identity = page.content_identity;
                result.right = Some(page.frames);
                result.right_is_animation_ready = true;
            }
            Err((failure, e)) => {
                if failure != AnimationStreamFailure::RestartRequired {
                    tracing::error!("viewer_loader: animation stream right page {pn}: {e:#}");
                }
                if result.error.is_none() {
                    result.error = Some(format!("{e:#}"));
                    result.animation_stream_failure = Some(failure);
                }
            }
        }
    }

    result.kind = ViewerResultKind::AnimationFramesChunk;
    result
}

struct AnimationStreamChunkPage {
    frames: Arc<Vec<img::FrameData>>,
    exhausted: bool,
    orig_w: u32,
    orig_h: u32,
}

#[allow(clippy::too_many_arguments)]
fn get_display_page(
    cached: &mut CachedReader,
    pn: u32,
    display_w: u32,
    display_h: u32,
    quality: ViewerQuality,
    max_tex_side: u32,
    full_equivalent_w: u32,
    interactive: bool,
) -> anyhow::Result<DisplayPage> {
    let full_key = (
        pn,
        display_w,
        display_h,
        quality,
        max_tex_side,
        if quality == ViewerQuality::Speed {
            full_equivalent_w
        } else {
            0
        },
        ViewerFrameStage::Full,
    );
    if let Some(cached_frame) = cached.frame_cache.get(&full_key) {
        tracing::trace!(
            "[viewer-worker-frame-cache] page={} hit=true display_w={} display_h={} quality={:?} stage=full",
            pn,
            display_w,
            display_h,
            quality
        );
        let page = DecodedPage {
            frames: Arc::clone(&cached_frame.frames),
            content_identity: cached_frame.content_identity,
            orig_w: cached_frame.logical_orig_w,
            orig_h: cached_frame.logical_orig_h,
            decode_ms: 0,
        };
        return Ok(if cached_frame.animation_ready {
            DisplayPage::AnimatedReady(page)
        } else {
            DisplayPage::Static(page)
        });
    }

    let raw_data = get_page_raw(cached, pn)?;
    let fmt = ImageFormatHint::from_magic(&raw_data.raw);
    if matches!(fmt, ImageFormatHint::Png)
        && img::is_animated_png_bytes(&raw_data.raw).unwrap_or(false)
    {
        return decode_apng_for_viewer(
            cached,
            pn,
            raw_data.raw,
            display_w,
            display_h,
            quality,
            max_tex_side,
            full_equivalent_w,
        );
    }
    let is_animated =
        img::is_animated_image_bytes(raw_data.raw.clone(), fmt.clone()).unwrap_or(false);
    if is_animated {
        let chunk = if interactive {
            start_animation_stream(cached, pn, raw_data.raw, fmt, max_tex_side)?
        } else {
            decode_animation_probe(raw_data.raw, fmt, max_tex_side)?
        };
        return Ok(DisplayPage::AnimationStream(chunk));
    }

    cached.raw_cache = Some((pn, raw_data.raw));
    let page = get_and_decode(
        cached,
        pn,
        display_w,
        display_h,
        quality,
        max_tex_side,
        full_equivalent_w,
        ViewerRequestKind::Display,
    )?;
    Ok(DisplayPage::Static(page))
}

#[allow(clippy::too_many_arguments)]
fn decode_apng_for_viewer(
    cached: &mut CachedReader,
    pn: u32,
    raw: Bytes,
    display_w: u32,
    display_h: u32,
    quality: ViewerQuality,
    max_tex_side: u32,
    full_equivalent_w: u32,
) -> anyhow::Result<DisplayPage> {
    let started = Instant::now();
    let decoded = img::decode_for_viewer_frames(
        &raw,
        ImageFormatHint::Png,
        display_w,
        display_h,
        quality,
        max_tex_side,
        full_equivalent_w,
    )?;
    let decode_ms = started.elapsed().as_millis();
    let frames = Arc::new(decoded.frames);
    let animation_ready = frames.len() > 1;
    let content_identity = (!animation_ready).then(|| frames_content_identity(frames.as_ref()));
    cached.frame_cache.put(
        (
            pn,
            display_w,
            display_h,
            quality,
            max_tex_side,
            if quality == ViewerQuality::Speed {
                full_equivalent_w
            } else {
                0
            },
            ViewerFrameStage::Full,
        ),
        Arc::new(CachedFrame {
            frames: Arc::clone(&frames),
            content_identity,
            logical_orig_w: decoded.orig_w,
            logical_orig_h: decoded.orig_h,
            animation_ready,
        }),
    );
    let page = DecodedPage {
        frames,
        content_identity,
        orig_w: decoded.orig_w,
        orig_h: decoded.orig_h,
        decode_ms,
    };
    Ok(if animation_ready {
        DisplayPage::AnimatedReady(page)
    } else {
        DisplayPage::Static(page)
    })
}

#[allow(clippy::too_many_arguments)]
fn get_display_page_or_failed(
    cached: &mut CachedReader,
    pn: u32,
    display_w: u32,
    display_h: u32,
    quality: ViewerQuality,
    max_tex_side: u32,
    full_equivalent_w: u32,
    interactive: bool,
) -> anyhow::Result<PageLoadOutcome> {
    match get_display_page(
        cached,
        pn,
        display_w,
        display_h,
        quality,
        max_tex_side,
        full_equivalent_w,
        interactive,
    ) {
        Ok(page) => Ok(PageLoadOutcome { page }),
        Err(e) => {
            tracing::warn!("viewer_loader: decode page {pn} failed, using synthetic page: {e:#}");
            Ok(PageLoadOutcome {
                page: DisplayPage::Static(build_failed_decoded_page(
                    cached,
                    pn,
                    display_w,
                    display_h,
                    quality,
                    max_tex_side,
                    full_equivalent_w,
                )),
            })
        }
    }
}

fn effective_max_tex_side(max_tex_side: u32) -> u32 {
    let cap = if max_tex_side > 0 {
        max_tex_side
    } else {
        img::DEFAULT_MAX_TEXTURE_SIDE
    };
    cap.max(1)
}

pub(crate) fn animation_gpu_safety_side(canvas_w: u32, canvas_h: u32, max_tex_side: u32) -> u32 {
    canvas_w
        .max(canvas_h)
        .min(effective_max_tex_side(max_tex_side))
        .max(1)
}

fn resize_animation_frames_for_gpu(
    frames: Vec<img::FrameData>,
    canvas_w: u32,
    canvas_h: u32,
    gpu_safety_side: u32,
) -> anyhow::Result<Vec<img::FrameData>> {
    if canvas_w.max(canvas_h) <= gpu_safety_side {
        return Ok(frames);
    }
    frames
        .into_iter()
        .map(|frame| {
            let image = img::resize_to_max_side(frame.image, gpu_safety_side)?;
            Ok(img::FrameData {
                image,
                delay_ms: frame.delay_ms,
            })
        })
        .collect()
}

fn decode_animation_probe(
    raw: Bytes,
    fmt: ImageFormatHint,
    max_tex_side: u32,
) -> anyhow::Result<AnimationStreamChunkPage> {
    let mut source = img::AnimationFrameSource::new_bytes(raw, fmt)?;
    let chunk = source.decode_chunk(1)?;
    let (canvas_w, canvas_h) = source.canvas();
    let gpu_safety_side = animation_gpu_safety_side(canvas_w, canvas_h, max_tex_side);
    let frames =
        resize_animation_frames_for_gpu(chunk.frames, canvas_w, canvas_h, gpu_safety_side)?;
    if frames.is_empty() {
        anyhow::bail!("animated image yielded no frames");
    }
    Ok(AnimationStreamChunkPage {
        frames: Arc::new(frames),
        exhausted: chunk.exhausted,
        orig_w: canvas_w,
        orig_h: canvas_h,
    })
}

#[allow(clippy::too_many_arguments)]
fn start_animation_stream(
    cached: &mut CachedReader,
    pn: u32,
    raw: Bytes,
    fmt: ImageFormatHint,
    max_tex_side: u32,
) -> anyhow::Result<AnimationStreamChunkPage> {
    let source = img::AnimationFrameSource::new_bytes(raw, fmt)?;
    let (canvas_w, canvas_h) = source.canvas();
    let gpu_safety_side = animation_gpu_safety_side(canvas_w, canvas_h, max_tex_side);
    let key = (pn, gpu_safety_side);
    cached.animation_streams.retain(|(page, _), _| *page != pn);
    cached.animation_streams.insert(
        key,
        CachedAnimationStream {
            source,
            canvas_w,
            canvas_h,
            gpu_safety_side,
        },
    );
    read_animation_stream_chunk(cached, &key)
}

fn read_animation_stream_chunk(
    cached: &mut CachedReader,
    key: &AnimationStreamKey,
) -> anyhow::Result<AnimationStreamChunkPage> {
    let (chunk, original_canvas) = {
        let stream = cached
            .animation_streams
            .get_mut(key)
            .context("animation stream missing")?;
        let chunk = stream.source.decode_chunk(ANIMATION_STREAM_CHUNK_FRAMES)?;
        let canvas = stream.source.canvas();
        let frames = resize_animation_frames_for_gpu(
            chunk.frames,
            stream.canvas_w,
            stream.canvas_h,
            stream.gpu_safety_side,
        )?;
        (
            img::AnimationFrameChunk {
                frames,
                exhausted: chunk.exhausted,
            },
            canvas,
        )
    };

    if chunk.exhausted {
        cached.animation_streams.remove(key);
    }

    Ok(AnimationStreamChunkPage {
        frames: Arc::new(chunk.frames),
        exhausted: chunk.exhausted,
        orig_w: original_canvas.0,
        orig_h: original_canvas.1,
    })
}

fn find_animation_stream_key(
    cached: &CachedReader,
    pn: u32,
    max_tex_side: u32,
) -> Option<AnimationStreamKey> {
    cached.animation_streams.iter().find_map(|(key, stream)| {
        let current_side =
            animation_gpu_safety_side(stream.canvas_w, stream.canvas_h, max_tex_side);
        (key.0 == pn && key.1 == current_side).then_some(*key)
    })
}

fn get_animation_stream_chunk(
    cached: &mut CachedReader,
    pn: u32,
    kind: ViewerRequestKind,
    max_tex_side: u32,
) -> Result<Option<AnimationStreamChunkPage>, (AnimationStreamFailure, anyhow::Error)> {
    if kind == ViewerRequestKind::AnimationStreamFill {
        // A Fill must never return frames from the beginning of a new stream.
        let key = find_animation_stream_key(cached, pn, max_tex_side).ok_or_else(|| {
            (
                AnimationStreamFailure::RestartRequired,
                anyhow::anyhow!("animation stream missing"),
            )
        })?;
        return read_animation_stream_chunk(cached, &key)
            .map(Some)
            .map_err(|error| (AnimationStreamFailure::Decode, error));
    }
    let raw = get_page_raw(cached, pn)
        .map_err(|error| (AnimationStreamFailure::from_source_error(&error), error))?
        .raw;
    let fmt = ImageFormatHint::from_magic(&raw);
    if !img::is_animated_image_bytes(raw.clone(), fmt.clone())
        .map_err(|error| (AnimationStreamFailure::Decode, error))?
    {
        return Ok(None);
    }
    let chunk = start_animation_stream(cached, pn, raw, fmt, max_tex_side)
        .map_err(|error| (AnimationStreamFailure::Decode, error))?;
    if chunk.frames.is_empty() {
        return Err((
            AnimationStreamFailure::Decode,
            anyhow::anyhow!("animated image yielded no frames"),
        ));
    }
    Ok(Some(chunk))
}

#[allow(clippy::too_many_arguments)]
fn get_animation_stream_chunk_or_failed(
    cached: &mut CachedReader,
    pn: u32,
    display_w: u32,
    display_h: u32,
    quality: ViewerQuality,
    kind: ViewerRequestKind,
    max_tex_side: u32,
    full_equivalent_w: u32,
) -> Result<PageLoadOutcome, (AnimationStreamFailure, anyhow::Error)> {
    match get_animation_stream_chunk(cached, pn, kind, max_tex_side) {
        Ok(Some(chunk)) => Ok(PageLoadOutcome {
            page: DisplayPage::AnimationStream(chunk),
        }),
        Ok(None) => {
            tracing::warn!(
                "viewer_loader: requested animation stream for static page {pn}, using synthetic page"
            );
            Ok(PageLoadOutcome {
                page: DisplayPage::Static(build_failed_decoded_page(
                    cached,
                    pn,
                    display_w,
                    display_h,
                    quality,
                    max_tex_side,
                    full_equivalent_w,
                )),
            })
        }
        Err(error) => {
            cached.animation_streams.retain(|(page, _), _| *page != pn);
            if error.0 != AnimationStreamFailure::RestartRequired {
                tracing::warn!("viewer_loader: animation page {pn} failed: {:#}", error.1);
            }
            Err(error)
        }
    }
}

struct DecodedPage {
    frames: Arc<Vec<img::FrameData>>,
    content_identity: Option<BgraContentIdentity>,
    orig_w: u32,
    orig_h: u32,
    decode_ms: u128,
}

enum DisplayPage {
    Static(DecodedPage),
    AnimatedReady(DecodedPage),
    AnimationStream(AnimationStreamChunkPage),
}

struct RawPageData {
    raw: Bytes,
    raw_source: &'static str,
    raw_cache_hit: bool,
    raw_read_ms: u128,
    raw_total_ms: u128,
}

fn build_failed_decoded_page(
    cached: &mut CachedReader,
    pn: u32,
    display_w: u32,
    display_h: u32,
    quality: ViewerQuality,
    max_tex_side: u32,
    full_equivalent_w: u32,
) -> DecodedPage {
    let spec = build_failed_page_spec(display_w, display_h);
    let content_identity = Some(frames_content_identity(spec.frames.as_ref()));
    cached.frame_cache.put(
        (
            pn,
            display_w,
            display_h,
            quality,
            max_tex_side,
            if quality == ViewerQuality::Speed {
                full_equivalent_w
            } else {
                0
            },
            ViewerFrameStage::Full,
        ),
        Arc::new(CachedFrame {
            frames: Arc::clone(&spec.frames),
            content_identity,
            logical_orig_w: spec.width,
            logical_orig_h: spec.height,
            animation_ready: false,
        }),
    );
    cached.raw_cache = None;
    DecodedPage {
        frames: spec.frames,
        content_identity,
        orig_w: spec.width,
        orig_h: spec.height,
        decode_ms: 0,
    }
}

fn build_failed_page_spec(display_w: u32, display_h: u32) -> FailedPageSpec {
    let width = display_w.max(1);
    let height = display_h.max(1);
    let mut pixels = vec![0; width as usize * height as usize * 4];
    for px in pixels.as_chunks_mut::<4>().0 {
        px.copy_from_slice(&FAILED_PAGE_BG_BGRA);
    }
    draw_failed_page_label(&mut pixels, width, height);
    FailedPageSpec {
        frames: Arc::new(vec![img::FrameData {
            image: img::DecodedImage {
                width,
                height,
                pixels: crate::domain::bgra8::Bgra8Pixels::from_bgra(pixels)
                    .expect("failed page image allocates complete BGRA pixels"),
            },
            delay_ms: 0,
        }]),
        width,
        height,
    }
}

fn draw_failed_page_label(pixels: &mut [u8], width: u32, height: u32) {
    let glyph_count = FAILED_PAGE_TEXT.len() as u32;
    let base_text_w = glyph_count
        .saturating_mul(FAILED_PAGE_FONT_W + 1)
        .saturating_sub(1);
    let scale_from_height = (height
        / (FAILED_PAGE_FONT_H.saturating_mul(FAILED_PAGE_TEXT_HEIGHT_SCALE_DIVISOR)).max(1))
    .max(FAILED_PAGE_TEXT_MIN_SCALE);
    let width_divisor = FAILED_PAGE_TEXT_WIDTH_SCALE_DIVISOR.max(1);
    let scale_from_width = (width / base_text_w.saturating_mul(width_divisor).max(1)).max(1);
    let scale = scale_from_height.min(scale_from_width).max(1);
    let text_w = base_text_w.saturating_mul(scale);
    let text_h = FAILED_PAGE_FONT_H.saturating_mul(scale);
    let start_x = width.saturating_sub(text_w) / 2;
    let start_y = height.saturating_sub(text_h) / 2;

    for (idx, ch) in FAILED_PAGE_TEXT.bytes().enumerate() {
        let x =
            start_x + (idx as u32).saturating_mul((FAILED_PAGE_FONT_W + 1).saturating_mul(scale));
        draw_failed_page_glyph(pixels, width, height, x, start_y, scale, ch);
    }
}

fn draw_failed_page_glyph(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    x: u32,
    y: u32,
    scale: u32,
    ch: u8,
) {
    let glyph = failed_page_glyph(ch);
    for (row, bits) in glyph.iter().enumerate() {
        for col in 0..FAILED_PAGE_FONT_W as usize {
            if (bits >> (FAILED_PAGE_FONT_W as usize - 1 - col)) & 1 == 0 {
                continue;
            }
            let px = x + col as u32 * scale;
            let py = y + row as u32 * scale;
            fill_rect_bgra(
                pixels,
                (width, height),
                (px, py),
                (scale, scale),
                FAILED_PAGE_FG_BGRA,
            );
        }
    }
}

fn fill_rect_bgra(
    pixels: &mut [u8],
    bounds: (u32, u32),
    origin: (u32, u32),
    size: (u32, u32),
    bgra: [u8; 4],
) {
    let (width, height) = bounds;
    let (x, y) = origin;
    let (rect_w, rect_h) = size;
    let x_end = x.saturating_add(rect_w).min(width);
    let y_end = y.saturating_add(rect_h).min(height);
    for py in y..y_end {
        for px in x..x_end {
            let offset = ((py as usize * width as usize) + px as usize) * 4;
            if let Some(dst) = pixels.get_mut(offset..offset + 4) {
                dst.copy_from_slice(&bgra);
            }
        }
    }
}

fn failed_page_glyph(ch: u8) -> [u8; FAILED_PAGE_FONT_H as usize] {
    match ch {
        b'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        b'D' => [0x1E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1E],
        b'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        b'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        b'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        b'I' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x1F],
        b'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        b'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        b'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        b' ' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
        _ => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x00, 0x08],
    }
}

/// ページをデコードして `(Arc<frames>, orig_w, orig_h)` を返す。
///
/// 1. LRU フレームキャッシュをチェック → ヒットなら即返却（ZIP 解凍・デコードなし）
/// 2. キャッシュミス: プローブキャッシュ(raw_cache)を優先使用し Deflate 二重展開を防ぐ
/// 3. デコード結果を LRU に保存して次回ヒットに備える
#[allow(clippy::too_many_arguments)]
fn get_and_decode(
    cached: &mut CachedReader,
    pn: u32,
    display_w: u32,
    display_h: u32,
    quality: ViewerQuality,
    max_tex_side: u32,
    full_equivalent_w: u32,
    kind: ViewerRequestKind,
) -> anyhow::Result<DecodedPage> {
    let full_key = (
        pn,
        display_w,
        display_h,
        quality,
        max_tex_side,
        if quality == ViewerQuality::Speed {
            full_equivalent_w
        } else {
            0
        },
        ViewerFrameStage::Full,
    );

    // ── LRU キャッシュヒット ───────────────────────────────────────────────
    if let Some(cached_frame) = cached.frame_cache.get(&full_key) {
        tracing::trace!(
            "[viewer-worker-frame-cache] page={} hit=true display_w={} display_h={} quality={:?} stage=full",
            pn,
            display_w,
            display_h,
            quality
        );
        return Ok(DecodedPage {
            frames: Arc::clone(&cached_frame.frames),
            content_identity: cached_frame.content_identity,
            orig_w: cached_frame.logical_orig_w,
            orig_h: cached_frame.logical_orig_h,
            decode_ms: 0,
        });
    }
    tracing::trace!(
        "[viewer-worker-frame-cache] page={} hit=false display_w={} display_h={} quality={:?} stage=full",
        pn,
        display_w,
        display_h,
        quality
    );

    // ── キャッシュミス: 解凍 + デコード ────────────────────────────────────
    let started = Instant::now();
    let raw_data = get_page_raw(cached, pn)?;
    let decode_started = Instant::now();
    debug_assert_eq!(kind, ViewerRequestKind::Display);
    let vf = img::decode_for_viewer_frames(
        &raw_data.raw,
        ImageFormatHint::Unknown,
        display_w,
        display_h,
        quality,
        max_tex_side,
        full_equivalent_w,
    )?;
    let decode_ms = decode_started.elapsed().as_millis();
    let total_ms = started.elapsed().as_millis();
    tracing::trace!(
        "[viewer-worker-page-decode] page={} display_w={} display_h={} quality={:?} max_tex_side={} raw_source={} raw_cache_hit={} raw_read_ms={} raw_total_ms={} decode_ms={} total_ms={} raw_bytes={} orig_w={} orig_h={} frame_count={}",
        pn,
        display_w,
        display_h,
        quality,
        max_tex_side,
        raw_data.raw_source,
        raw_data.raw_cache_hit,
        raw_data.raw_read_ms,
        raw_data.raw_total_ms,
        decode_ms,
        total_ms,
        raw_data.raw.len(),
        vf.orig_w,
        vf.orig_h,
        vf.frames.len()
    );

    let frames = Arc::new(vf.frames);
    let content_identity = Some(frames_content_identity(frames.as_ref()));
    // LRU に保存（Arc::clone で所有権を共有: コピーコストなし）
    cached.frame_cache.put(
        (
            pn,
            display_w,
            display_h,
            quality,
            max_tex_side,
            if quality == ViewerQuality::Speed {
                full_equivalent_w
            } else {
                0
            },
            ViewerFrameStage::Full,
        ),
        Arc::new(CachedFrame {
            frames: Arc::clone(&frames),
            content_identity,
            logical_orig_w: vf.orig_w,
            logical_orig_h: vf.orig_h,
            animation_ready: false,
        }),
    );

    Ok(DecodedPage {
        frames,
        content_identity,
        orig_w: vf.orig_w,
        orig_h: vf.orig_h,
        decode_ms,
    })
}

/// ページの生バイトを返す。
/// プローブキャッシュ(raw_cache)がある場合はそれを消費して返し、Deflate 二重展開を防ぐ。
fn get_page_raw(cached: &mut CachedReader, pn: u32) -> anyhow::Result<RawPageData> {
    let started = Instant::now();
    if cached
        .raw_cache
        .as_ref()
        .map(|(n, _)| *n == pn)
        .unwrap_or(false)
    {
        // キャッシュヒット: 消費して返す（以後 raw_cache はなし）
        let Some((_, raw)) = cached.raw_cache.take() else {
            anyhow::bail!("raw_cache missing for cached page");
        };
        let raw_total_ms = started.elapsed().as_millis();
        Ok(RawPageData {
            raw,
            raw_source: "raw_cache",
            raw_cache_hit: true,
            raw_read_ms: 0,
            raw_total_ms,
        })
    } else {
        // キャッシュミス: 新規解凍
        let read_started = Instant::now();
        let raw = cached.reader.read_page_n(pn)?;
        let raw_read_ms = read_started.elapsed().as_millis();
        let raw_total_ms = started.elapsed().as_millis();
        Ok(RawPageData {
            raw,
            raw_source: "read_page",
            raw_cache_hit: false,
            raw_read_ms,
            raw_total_ms,
        })
    }
}
