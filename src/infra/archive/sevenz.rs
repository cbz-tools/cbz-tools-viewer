//! Optional 7z / CB7 support facade.

#[cfg(feature = "sevenz")]
#[path = "sevenz_turbo_impl.rs"]
mod turbo_impl;

use crate::domain::page_map::{BookPageMap, PageDescriptor};
use std::time::Duration;

#[cfg(not(feature = "sevenz"))]
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SevenZPageMapRequiresCompleteReason {
    SolidArchive,
    PasswordRequired,
    UnsupportedImage,
    HeaderLimit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SevenZPageMapFailureReason {
    OpenArchive,
    ReadEntry,
    InvalidHeader,
    UnsupportedArchiveVersion,
    UnsupportedCompression,
    ResourceLimit,
    NoImageEntries,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SevenZPageMapFastStatus {
    Ready,
    RequiresComplete(SevenZPageMapRequiresCompleteReason),
    Failed(SevenZPageMapFailureReason),
}

#[derive(Clone, Debug)]
pub(crate) struct SevenZPageMapFastOutput {
    pub status: SevenZPageMapFastStatus,
    pub pages: Vec<PageDescriptor>,
    pub entry_index: Option<u32>,
    pub probe_bytes_received: u64,
    pub elapsed: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SevenZPageMapSlowFailureReason {
    OpenArchive,
    EntryRead,
    Checksum,
    Metadata,
    UnsupportedFormat,
    NoImageEntries,
    ResourceLimit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SevenZPageMapSlowFailure {
    pub page_index: Option<u32>,
    pub entry_index: Option<u32>,
    pub reason: SevenZPageMapSlowFailureReason,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SevenZPageMapSlowOutcome {
    Success(BookPageMap),
    Failure(SevenZPageMapSlowFailure),
}

#[cfg(feature = "sevenz")]
pub(crate) use turbo_impl::{
    SevenZReader, build_book_page_map_fast_from_sevenz_path,
    build_book_page_map_slow_from_sevenz_path, list_cbz_rebuild_entries, open_cbz_rebuild_archive,
    write_cbz_rebuild_keep_entries,
};

#[cfg(not(feature = "sevenz"))]
pub(crate) struct SevenZReader;

#[cfg(not(feature = "sevenz"))]
impl SevenZReader {
    pub fn open(_path: &Path) -> anyhow::Result<Self> {
        anyhow::bail!("7z support is disabled; rebuild with --features sevenz")
    }

    pub fn page_count(&self) -> u32 {
        0
    }

    pub(crate) fn page_display_labels(&self) -> Vec<String> {
        Vec::new()
    }

    pub(crate) fn page_entry_names(&self) -> Vec<String> {
        Vec::new()
    }

    pub fn read_page_n(&self, _page_n: u32) -> anyhow::Result<bytes::Bytes> {
        anyhow::bail!("7z support is disabled; rebuild with --features sevenz")
    }
}

#[cfg(not(feature = "sevenz"))]
impl super::BookReader for SevenZReader {
    fn read_first_image(&self) -> anyhow::Result<bytes::Bytes> {
        anyhow::bail!("7z support is disabled; rebuild with --features sevenz")
    }

    fn page_count(&self) -> u32 {
        self.page_count()
    }

    fn read_page_n(&self, n: u32) -> anyhow::Result<bytes::Bytes> {
        self.read_page_n(n)
    }
}

#[cfg(not(feature = "sevenz"))]
pub(crate) struct SevenZRebuildArchive;

#[cfg(not(feature = "sevenz"))]
pub(crate) fn list_cbz_rebuild_entries(
    _path: &Path,
) -> anyhow::Result<Vec<super::CbzRebuildArchiveEntry>> {
    anyhow::bail!("7z support is disabled; rebuild with --features sevenz")
}

#[cfg(not(feature = "sevenz"))]
pub(crate) fn open_cbz_rebuild_archive(
    _path: &Path,
    _selection: &super::CbzRebuildArchiveSelection,
) -> anyhow::Result<SevenZRebuildArchive> {
    anyhow::bail!("7z support is disabled; rebuild with --features sevenz")
}

#[cfg(not(feature = "sevenz"))]
pub(crate) fn write_cbz_rebuild_keep_entries(
    _archive: &SevenZRebuildArchive,
    _selection: &super::CbzRebuildArchiveSelection,
    _writer: zip_writer::ZipWriter<std::fs::File>,
) -> anyhow::Result<zip_writer::ZipWriter<std::fs::File>> {
    anyhow::bail!("7z support is disabled; rebuild with --features sevenz")
}

#[cfg(not(feature = "sevenz"))]
pub(crate) fn build_book_page_map_fast_from_sevenz_path(_path: &Path) -> SevenZPageMapFastOutput {
    SevenZPageMapFastOutput {
        status: SevenZPageMapFastStatus::Failed(SevenZPageMapFailureReason::OpenArchive),
        pages: Vec::new(),
        entry_index: None,
        probe_bytes_received: 0,
        elapsed: Duration::default(),
    }
}

#[cfg(not(feature = "sevenz"))]
pub(crate) fn build_book_page_map_slow_from_sevenz_path(
    _path: &Path,
    _revision: crate::domain::page_map::SourceRevision,
) -> SevenZPageMapSlowOutcome {
    SevenZPageMapSlowOutcome::Failure(SevenZPageMapSlowFailure {
        page_index: None,
        entry_index: None,
        reason: SevenZPageMapSlowFailureReason::OpenArchive,
    })
}
