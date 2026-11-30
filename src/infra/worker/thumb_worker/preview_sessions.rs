use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct FileSnapshot {
    pub(super) size: u64,
    pub(super) modified: Option<SystemTime>,
}

impl FileSnapshot {
    pub(super) fn read(path: &Path) -> std::io::Result<Self> {
        let meta = std::fs::metadata(path)?;
        Ok(Self {
            size: meta.len(),
            modified: meta.modified().ok(),
        })
    }
}

pub(super) struct VideoPreviewSession {
    pub(super) session_id: u64,
    pub(super) book_id: BookId,
    pub(super) path: Arc<Path>,
    pub(super) target_width: u16,
    pub(super) expected_size: u64,
    pub(super) expected_modified: Option<SystemTime>,
    pub(super) duration: Duration,
    pub(super) cancel_epoch: u64,
    pub(super) decoder: VideoFrameSource,
}

#[derive(Clone)]
pub(super) struct AnimatedPreviewSnapshot {
    pub(super) pixels: Arc<Bgra8Pixels>,
    pub(super) frame_index: u64,
    pub(super) delay_ms: u32,
    pub(super) width: u16,
    pub(super) height: u16,
}

pub(super) struct AnimatedPreviewSession {
    pub(super) task: AnimatedPreviewTask,
    pub(super) raw: bytes::Bytes,
    pub(super) source: img::AnimationFrameSource,
    pub(super) scrub_source: Option<img::AnimationFrameSource>,
    pub(super) scrub_timeline_source: Option<img::AnimationFrameSource>,
    pub(super) scrub_timeline_builder: Option<AnimatedPreviewTimelineBuilder>,
    pub(super) scrub_timeline: Option<AnimatedPreviewTimeline>,
    pub(super) scrub_next_frame_index: u64,
    pub(super) scrub_snapshots:
        [Option<AnimatedPreviewSnapshot>; ANIMATED_PREVIEW_SCRUB_BUCKET_SLOTS],
    pub(super) last_successful_scrub_bucket: Option<u16>,
    pub(super) next_due: Option<Instant>,
    pub(super) next_frame_index: u64,
}

/// Time-scrub metadata retains only frame start times and total duration; it is
/// collected from the animation source without retaining frame pixels.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct AnimatedPreviewTimeline {
    pub(super) frame_starts_ms: Vec<u64>,
    pub(super) total_duration_ms: u64,
}

pub(super) struct AnimatedPreviewTimelineBuilder {
    pub(super) frame_starts_ms: Vec<u64>,
    pub(super) total_duration_ms: u64,
}

pub(super) enum ScrubTimelineProgress {
    Ready,
    Continue,
    Command(PreviewCommand),
}

impl AnimatedPreviewTimeline {
    pub(super) fn frame_index_for_bucket(&self, bucket: u16, bucket_count: u16) -> Option<u64> {
        if self.frame_starts_ms.is_empty() || bucket_count == 0 || bucket >= bucket_count {
            return None;
        }
        let target_ms = if bucket_count == 1 {
            0
        } else {
            self.total_duration_ms
                .saturating_sub(1)
                .saturating_mul(bucket as u64)
                / u64::from(bucket_count - 1)
        };
        let index = self
            .frame_starts_ms
            .partition_point(|start_ms| *start_ms <= target_ms)
            .saturating_sub(1);
        Some(index as u64)
    }
}

pub(super) struct StaticPreviewSession {
    pub(super) task: StaticPreviewTask,
    pub(super) reader: Box<dyn BookReader>,
}
