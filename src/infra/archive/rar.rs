//! Optional RAR support facade.

#[cfg(feature = "rar")]
#[path = "rar_rars.rs"]
mod rars_impl;

#[cfg(feature = "rar")]
pub use rars_impl::RarReader;
#[cfg(feature = "rar")]
pub(crate) use rars_impl::{
    build_book_page_map_fast_from_rar_path, build_book_page_map_slow_from_rar_path,
    ensure_unique_cbz_rebuild_entry_names, list_cbz_rebuild_entries,
};

#[cfg(feature = "rar")]
pub(crate) fn prepare_cbz_rebuild_tmp_archive(
    path: &std::path::Path,
    tmp_path: &std::path::Path,
    delete_entries: &[String],
) -> anyhow::Result<super::CbzRebuildArchiveSelection> {
    rars_impl::prepare_cbz_rebuild_tmp_archive(path, tmp_path, delete_entries)
}

#[cfg(feature = "rar")]
pub(crate) struct RarRebuildArchive(rars_impl::RarArchiveSet);

#[cfg(feature = "rar")]
pub(crate) fn open_cbz_rebuild_archive(
    path: &std::path::Path,
    selection: &super::CbzRebuildArchiveSelection,
) -> anyhow::Result<RarRebuildArchive> {
    Ok(RarRebuildArchive(rars_impl::open_cbz_rebuild_archive(
        path, selection,
    )?))
}

#[cfg(feature = "rar")]
pub(crate) fn write_cbz_rebuild_keep_entries(
    archive: &RarRebuildArchive,
    selection: &super::CbzRebuildArchiveSelection,
    writer: zip_writer::ZipWriter<std::fs::File>,
) -> anyhow::Result<zip_writer::ZipWriter<std::fs::File>> {
    rars_impl::write_cbz_rebuild_keep_entries(&archive.0, selection, writer)
}

#[cfg(not(feature = "rar"))]
use super::{BookReader, CbzRebuildArchiveEntry};
#[cfg(not(feature = "rar"))]
use anyhow::{Result, bail};
#[cfg(not(feature = "rar"))]
use bytes::Bytes;
#[cfg(not(feature = "rar"))]
use std::path::Path;

#[cfg(not(feature = "rar"))]
pub struct RarReader;

#[cfg(not(feature = "rar"))]
impl RarReader {
    pub fn open(_path: &Path) -> Result<Self> {
        unsupported()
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

    pub fn read_page_n(&self, _page_n: u32) -> Result<Bytes> {
        unsupported()
    }
}

#[cfg(not(feature = "rar"))]
impl BookReader for RarReader {
    fn read_first_image(&self) -> Result<Bytes> {
        unsupported()
    }

    fn page_count(&self) -> u32 {
        self.page_count()
    }

    fn read_page_n(&self, n: u32) -> Result<Bytes> {
        self.read_page_n(n)
    }
}

#[cfg(not(feature = "rar"))]
pub(crate) fn list_cbz_rebuild_entries(_path: &Path) -> Result<Vec<CbzRebuildArchiveEntry>> {
    unsupported()
}

#[cfg(not(feature = "rar"))]
fn unsupported<T>() -> Result<T> {
    bail!("RAR support is disabled; rebuild with --features rar")
}
