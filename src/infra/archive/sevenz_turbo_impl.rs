//! 7z / CB7 reading and Page Map support using the pinned `sevenz-turbo` reader.

use std::{
    collections::HashSet,
    fs::File,
    io,
    path::{Path, PathBuf},
    time::Instant,
};

use anyhow::{Context, Result, bail};
use bytes::Bytes;
use sevenz_turbo::{ArchiveEntry, ArchiveLimits, ArchiveReader, Error as SevenZError, Password};

use crate::{
    domain::page_map::{BookPageMap, PageDescriptor, PageFormat, SourceRevision},
    infra::{
        archive::{
            BookReader, CbzRebuildArchiveEntry, CbzRebuildArchiveEntryKind,
            CbzRebuildArchiveSelection,
        },
        image::page_map::{
            JpegMetadataProbe, LightweightImageMetadataOutcome, MetadataProbeResult,
            probe_png_metadata, probe_webp_metadata, read_image_metadata,
            read_image_metadata_lightweight_first,
        },
    },
    util::{archive_path::is_supported_image_name, natural_sort},
};

use super::{
    SevenZPageMapFailureReason, SevenZPageMapFastOutput, SevenZPageMapFastStatus,
    SevenZPageMapRequiresCompleteReason, SevenZPageMapSlowFailure, SevenZPageMapSlowFailureReason,
    SevenZPageMapSlowOutcome,
};

const MIB: u64 = 1024 * 1024;
const SEVENZ_DECODER_MEMORY_LIMIT: u64 = 72 * MIB;
const SEVENZ_END_HEADER_LIMIT: u64 = 64 * MIB;
const SEVENZ_HEADER_UNPACK_LIMIT: u64 = 64 * MIB;
const SEVENZ_TOTAL_UNPACK_LIMIT: u64 = 16 * 1024 * MIB;
const SEVENZ_PAGE_BYTES_LIMIT: u64 = 256 * MIB;
const PAGE_MAP_HEADER_LIMIT: usize = 1024 * 1024;
const PAGE_MAP_READ_CHUNK: usize = 4 * 1024;

fn sevenz_limits() -> ArchiveLimits {
    ArchiveLimits {
        // sevenz-turbo's memory budget covers the complete block coder chain
        // (dictionaries and model state) rather than exposing RAR's separate
        // dictionary and reader-workspace limits.
        memory_limit_bytes: SEVENZ_DECODER_MEMORY_LIMIT,
        max_end_header_bytes: SEVENZ_END_HEADER_LIMIT,
        max_header_unpacked_bytes: SEVENZ_HEADER_UNPACK_LIMIT,
        // Bound the total declared output before decoding. The per-page cap
        // below keeps one image from becoming an unbounded Vec allocation.
        max_unpack_bytes: SEVENZ_TOTAL_UNPACK_LIMIT,
        ..ArchiveLimits::default()
    }
}

fn open_reader(path: &Path) -> std::result::Result<ArchiveReader<File>, SevenZError> {
    let mut reader = ArchiveReader::open_with_limits(path, Password::empty(), sevenz_limits())?;
    reader.set_threads(1);
    Ok(reader)
}

fn is_image_name(name: &str) -> bool {
    is_supported_image_name(name.rsplit('.').next().unwrap_or(""))
}

fn display_name(name: &str) -> String {
    name.rsplit(['/', '\\'])
        .find(|part| !part.is_empty())
        .unwrap_or(name)
        .to_owned()
}

pub struct SevenZReader {
    path: PathBuf,
    image_entries: Vec<SevenZImageEntry>,
}

#[derive(Clone, Debug)]
struct SevenZImageEntry {
    archive_index: usize,
    name: String,
    size: u64,
}

impl SevenZReader {
    pub fn open(path: &Path) -> Result<Self> {
        let reader = open_reader(path).map_err(map_7z_error)?;
        let archive = reader.archive();
        let mut image_entries = archive
            .files
            .iter()
            .enumerate()
            .filter(|(_, entry)| !entry.is_directory && is_image_name(&entry.name))
            .map(|(archive_index, entry)| SevenZImageEntry {
                archive_index,
                name: entry.name.clone(),
                size: entry.size,
            })
            .collect::<Vec<_>>();
        image_entries.sort_by(|left, right| {
            natural_sort::compare(&left.name, &right.name)
                .then_with(|| left.archive_index.cmp(&right.archive_index))
        });
        if image_entries.is_empty() {
            bail!("no image in 7z archive");
        }
        Ok(Self {
            path: path.to_path_buf(),
            image_entries,
        })
    }

    pub fn page_count(&self) -> u32 {
        u32::try_from(self.image_entries.len()).unwrap_or(u32::MAX)
    }

    pub(crate) fn page_display_labels(&self) -> Vec<String> {
        self.image_entries
            .iter()
            .map(|entry| display_name(&entry.name))
            .collect()
    }

    pub(crate) fn page_entry_names(&self) -> Vec<String> {
        self.image_entries
            .iter()
            .map(|entry| entry.name.clone())
            .collect()
    }

    pub fn read_page_n(&self, page_n: u32) -> Result<Bytes> {
        let selected = self.image_entries.get(page_n as usize).with_context(|| {
            format!(
                "page {page_n} out of range (total {})",
                self.image_entries.len()
            )
        })?;
        read_image_entry(&self.path, selected)
    }
}

impl BookReader for SevenZReader {
    fn read_first_image(&self) -> Result<Bytes> {
        self.read_page_n(0)
    }

    fn page_count(&self) -> u32 {
        self.page_count()
    }

    fn read_page_n(&self, n: u32) -> Result<Bytes> {
        self.read_page_n(n)
    }
}

fn read_image_entry(path: &Path, selected: &SevenZImageEntry) -> Result<Bytes> {
    if selected.size > SEVENZ_PAGE_BYTES_LIMIT {
        bail!(
            "7z image entry exceeds the 256 MiB page limit: {}",
            selected.name
        );
    }

    let mut reader = open_reader(path).map_err(map_7z_error)?;
    let archive = reader.archive();
    let entry = archive
        .files
        .get(selected.archive_index)
        .context("7z archive changed since the reader was opened")?;
    if entry.name != selected.name || entry.size != selected.size || entry.is_directory {
        bail!("7z archive changed since the reader was opened");
    }
    let Some(block_index) = archive
        .stream_map
        .file_block_index
        .get(selected.archive_index)
        .copied()
        .flatten()
    else {
        bail!("7z image entry has no data: {}", selected.name);
    };
    let target = entry as *const ArchiveEntry;
    let initial_capacity = usize::try_from(selected.size)
        .unwrap_or(usize::MAX)
        .min(8 * 1024 * 1024);
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(initial_capacity)
        .context("could not reserve 7z page buffer")?;
    let mut target_found = false;
    let outcome = reader
        .block_decoder(block_index)
        .map_err(map_7z_error)?
        .for_each_entries(&mut |current, stream| {
            if std::ptr::eq(current, target) {
                stream.read_to_end(&mut bytes).map_err(SevenZError::from)?;
                target_found = true;
                // Stop on this member. Earlier members of a solid block were
                // consumed in order; the target is fully read and CRC checked.
                Ok(false)
            } else {
                io::copy(stream, &mut io::sink()).map_err(SevenZError::from)?;
                Ok(true)
            }
        })
        .map_err(map_7z_error)?;
    if !target_found || outcome {
        bail!("7z page entry was not present in its mapped block");
    }
    Ok(Bytes::from(bytes))
}

enum PageMapProbe {
    Jpeg(JpegMetadataProbe),
    Png,
    WebP,
}

impl PageMapProbe {
    fn new(format: PageFormat) -> Self {
        match format {
            PageFormat::Jpeg => Self::Jpeg(JpegMetadataProbe::new()),
            PageFormat::Png => Self::Png,
            PageFormat::WebP => Self::WebP,
            _ => unreachable!("FAST eligibility checks supported formats"),
        }
    }

    fn feed(&mut self, bytes: &[u8]) -> Result<MetadataProbeResult> {
        match self {
            Self::Jpeg(probe) => Ok(probe.feed(bytes)?),
            Self::Png => Ok(probe_png_metadata(bytes)?),
            Self::WebP => Ok(probe_webp_metadata(bytes)),
        }
    }
}

enum FastEntryResult {
    Ready(PageDescriptor, u64),
    RequiresComplete(SevenZPageMapRequiresCompleteReason),
    Failed(SevenZPageMapFailureReason),
}

fn fast_supported_format(format: PageFormat) -> bool {
    matches!(
        format,
        PageFormat::Jpeg | PageFormat::Png | PageFormat::WebP
    )
}

fn fast_error_status(error: &SevenZError) -> SevenZPageMapFastStatus {
    match error {
        SevenZError::PasswordRequired | SevenZError::MaybeBadPassword(_) => {
            SevenZPageMapFastStatus::RequiresComplete(
                SevenZPageMapRequiresCompleteReason::PasswordRequired,
            )
        }
        SevenZError::UnsupportedVersion { .. } => {
            SevenZPageMapFastStatus::Failed(SevenZPageMapFailureReason::UnsupportedArchiveVersion)
        }
        SevenZError::MemoryLimited { .. }
        | SevenZError::MaxMemLimited { .. }
        | SevenZError::EndHeaderTooLarge { .. }
        | SevenZError::LimitExceeded { .. } => {
            SevenZPageMapFastStatus::Failed(SevenZPageMapFailureReason::ResourceLimit)
        }
        SevenZError::UnsupportedCompressionMethod(_) | SevenZError::ExternalUnsupported => {
            SevenZPageMapFastStatus::Failed(SevenZPageMapFailureReason::UnsupportedCompression)
        }
        _ => SevenZPageMapFastStatus::Failed(SevenZPageMapFailureReason::ReadEntry),
    }
}

fn probe_image_entry(
    reader: &mut ArchiveReader<File>,
    archive_index: usize,
    format: PageFormat,
) -> FastEntryResult {
    use SevenZPageMapFailureReason as Failed;
    use SevenZPageMapRequiresCompleteReason as Complete;

    let archive = reader.archive();
    let Some(entry) = archive.files.get(archive_index) else {
        return FastEntryResult::Failed(Failed::ReadEntry);
    };
    if entry.is_directory || !entry.has_stream {
        return FastEntryResult::Failed(Failed::InvalidHeader);
    }
    let Some(block_index) = archive
        .stream_map
        .file_block_index
        .get(archive_index)
        .copied()
        .flatten()
    else {
        return FastEntryResult::Failed(Failed::ReadEntry);
    };
    let target = entry as *const ArchiveEntry;
    let mut prefix = Vec::with_capacity(PAGE_MAP_READ_CHUNK);
    let mut buffer = [0u8; PAGE_MAP_READ_CHUNK];
    let mut result = None;
    let outcome = reader
        .block_decoder(block_index)
        .map_err(|error| fast_error_status(&error));
    let decoder = match outcome {
        Ok(decoder) => decoder,
        Err(status) => {
            return match status {
                SevenZPageMapFastStatus::RequiresComplete(reason) => {
                    FastEntryResult::RequiresComplete(reason)
                }
                SevenZPageMapFastStatus::Failed(reason) => FastEntryResult::Failed(reason),
                SevenZPageMapFastStatus::Ready => unreachable!(),
            };
        }
    };
    let decoded = decoder.for_each_entries(&mut |current, stream| {
        if !std::ptr::eq(current, target) {
            io::copy(stream, &mut io::sink()).map_err(SevenZError::from)?;
            return Ok(true);
        }

        let mut probe = PageMapProbe::new(format);
        loop {
            let remaining = PAGE_MAP_HEADER_LIMIT.saturating_sub(prefix.len());
            if remaining == 0 {
                result = Some(FastEntryResult::RequiresComplete(Complete::HeaderLimit));
                return Ok(false);
            }
            let read_limit = remaining.min(buffer.len());
            let count = match stream.read(&mut buffer[..read_limit]) {
                Ok(count) => count,
                Err(error) => return Err(SevenZError::from(error)),
            };
            if count == 0 {
                result = Some(FastEntryResult::Failed(Failed::InvalidHeader));
                return Ok(false);
            }
            prefix.extend_from_slice(&buffer[..count]);
            match probe.feed(&prefix) {
                Ok(MetadataProbeResult::Done {
                    format,
                    width,
                    height,
                    ..
                }) if width > 0 && height > 0 => {
                    result = Some(FastEntryResult::Ready(
                        PageDescriptor {
                            format,
                            width,
                            height,
                        },
                        prefix.len() as u64,
                    ));
                    // The callback returns false and this is the block's only
                    // streamed member, so the remaining image bytes are not read.
                    return Ok(false);
                }
                Ok(MetadataProbeResult::Done { .. } | MetadataProbeResult::Invalid) => {
                    result = Some(FastEntryResult::Failed(Failed::InvalidHeader));
                    return Ok(false);
                }
                Ok(MetadataProbeResult::NeedMore) if prefix.len() >= PAGE_MAP_HEADER_LIMIT => {
                    result = Some(FastEntryResult::RequiresComplete(Complete::HeaderLimit));
                    return Ok(false);
                }
                Ok(MetadataProbeResult::NeedMore) => {}
                Err(_) => {
                    result = Some(FastEntryResult::Failed(Failed::InvalidHeader));
                    return Ok(false);
                }
            }
        }
    });
    if let Err(error) = decoded {
        return match fast_error_status(&error) {
            SevenZPageMapFastStatus::RequiresComplete(reason) => {
                FastEntryResult::RequiresComplete(reason)
            }
            SevenZPageMapFastStatus::Failed(reason) => FastEntryResult::Failed(reason),
            SevenZPageMapFastStatus::Ready => unreachable!(),
        };
    }
    result.unwrap_or(FastEntryResult::Failed(Failed::ReadEntry))
}

pub(crate) fn build_book_page_map_fast_from_sevenz_path(path: &Path) -> SevenZPageMapFastOutput {
    let started = Instant::now();
    let output = |status, pages, entry_index, probe_bytes_received| SevenZPageMapFastOutput {
        status,
        pages,
        entry_index,
        probe_bytes_received,
        elapsed: started.elapsed(),
    };
    let mut reader = match open_reader(path) {
        Ok(reader) => reader,
        Err(error) => {
            let status = match fast_error_status(&error) {
                SevenZPageMapFastStatus::RequiresComplete(reason) => {
                    SevenZPageMapFastStatus::RequiresComplete(reason)
                }
                _ => SevenZPageMapFastStatus::Failed(SevenZPageMapFailureReason::OpenArchive),
            };
            return output(status, Vec::new(), None, 0);
        }
    };

    let mut page_entries = reader
        .archive()
        .files
        .iter()
        .enumerate()
        .filter(|(_, entry)| !entry.is_directory && is_image_name(&entry.name))
        .map(|(index, entry)| (index, entry.name.clone()))
        .collect::<Vec<_>>();
    if page_entries.is_empty() {
        return output(
            SevenZPageMapFastStatus::Failed(SevenZPageMapFailureReason::NoImageEntries),
            Vec::new(),
            None,
            0,
        );
    }
    page_entries.sort_by(|left, right| {
        natural_sort::compare(&left.1, &right.1).then_with(|| left.0.cmp(&right.0))
    });
    if reader.archive().is_solid {
        return output(
            SevenZPageMapFastStatus::RequiresComplete(
                SevenZPageMapRequiresCompleteReason::SolidArchive,
            ),
            Vec::new(),
            None,
            0,
        );
    }

    let mut pages = Vec::with_capacity(page_entries.len());
    let mut probe_bytes_received = 0u64;
    for (archive_index, name) in page_entries {
        let entry_index = u32::try_from(archive_index).unwrap_or(u32::MAX);
        let Some(format) = crate::infra::archive::page_map::page_map_format_for_name(&name) else {
            return output(
                SevenZPageMapFastStatus::RequiresComplete(
                    SevenZPageMapRequiresCompleteReason::UnsupportedImage,
                ),
                Vec::new(),
                Some(entry_index),
                probe_bytes_received,
            );
        };
        if !fast_supported_format(format) {
            return output(
                SevenZPageMapFastStatus::RequiresComplete(
                    SevenZPageMapRequiresCompleteReason::UnsupportedImage,
                ),
                Vec::new(),
                Some(entry_index),
                probe_bytes_received,
            );
        }
        match probe_image_entry(&mut reader, archive_index, format) {
            FastEntryResult::Ready(page, read_bytes) => {
                pages.push((archive_index, name, page));
                probe_bytes_received = probe_bytes_received.saturating_add(read_bytes);
            }
            FastEntryResult::RequiresComplete(reason) => {
                return output(
                    SevenZPageMapFastStatus::RequiresComplete(reason),
                    Vec::new(),
                    Some(entry_index),
                    probe_bytes_received,
                );
            }
            FastEntryResult::Failed(reason) => {
                return output(
                    SevenZPageMapFastStatus::Failed(reason),
                    Vec::new(),
                    Some(entry_index),
                    probe_bytes_received,
                );
            }
        }
    }
    let pages = pages.into_iter().map(|(_, _, page)| page).collect();
    output(
        SevenZPageMapFastStatus::Ready,
        pages,
        None,
        probe_bytes_received,
    )
}

fn slow_error_reason(error: &SevenZError) -> SevenZPageMapSlowFailureReason {
    match error {
        SevenZError::ChecksumVerificationFailed | SevenZError::NextHeaderCrcMismatch => {
            SevenZPageMapSlowFailureReason::Checksum
        }
        SevenZError::MemoryLimited { .. }
        | SevenZError::MaxMemLimited { .. }
        | SevenZError::EndHeaderTooLarge { .. }
        | SevenZError::LimitExceeded { .. } => SevenZPageMapSlowFailureReason::ResourceLimit,
        SevenZError::UnsupportedCompressionMethod(_) | SevenZError::ExternalUnsupported => {
            SevenZPageMapSlowFailureReason::UnsupportedFormat
        }
        SevenZError::UnsupportedVersion { .. } => SevenZPageMapSlowFailureReason::UnsupportedFormat,
        _ => SevenZPageMapSlowFailureReason::EntryRead,
    }
}

pub(crate) fn build_book_page_map_slow_from_sevenz_path(
    path: &Path,
    revision: SourceRevision,
) -> SevenZPageMapSlowOutcome {
    let fail = |reason| {
        SevenZPageMapSlowOutcome::Failure(SevenZPageMapSlowFailure {
            page_index: None,
            entry_index: None,
            reason,
        })
    };
    let mut reader = match open_reader(path) {
        Ok(reader) => reader,
        Err(error) => {
            let reason = match fast_error_status(&error) {
                SevenZPageMapFastStatus::Failed(SevenZPageMapFailureReason::ResourceLimit) => {
                    SevenZPageMapSlowFailureReason::ResourceLimit
                }
                SevenZPageMapFastStatus::Failed(
                    SevenZPageMapFailureReason::UnsupportedCompression,
                ) => SevenZPageMapSlowFailureReason::UnsupportedFormat,
                _ => SevenZPageMapSlowFailureReason::OpenArchive,
            };
            return fail(reason);
        }
    };
    let entry_order = reader.entry_order();
    let archive_entries = reader
        .archive()
        .files
        .iter()
        .map(|entry| entry as *const ArchiveEntry)
        .collect::<Vec<_>>();
    let mut callback_index = 0usize;
    let mut pages = Vec::<(usize, String, PageDescriptor)>::new();
    let mut page_failure = None;
    let walk = reader.for_each_entries(|entry, stream| {
        let Some(&archive_index) = entry_order.get(callback_index) else {
            return Err(SevenZError::Other(
                "7z entry traversal exceeded its parsed file list".into(),
            ));
        };
        callback_index += 1;
        if !archive_entries
            .get(archive_index)
            .is_some_and(|expected| std::ptr::eq(entry, *expected))
        {
            return Err(SevenZError::Other(
                "7z entry traversal order did not match the parsed file list".into(),
            ));
        }

        if entry.is_directory || !is_image_name(&entry.name) {
            io::copy(stream, &mut io::sink()).map_err(SevenZError::from)?;
            return Ok(true);
        }
        if entry.size > SEVENZ_PAGE_BYTES_LIMIT {
            page_failure = Some((archive_index, SevenZPageMapSlowFailureReason::ResourceLimit));
            return Err(SevenZError::Other(
                "7z image entry exceeds the 256 MiB page limit".into(),
            ));
        }

        let mut bytes = Vec::new();
        let reserve = usize::try_from(entry.size).unwrap_or(usize::MAX);
        if bytes.try_reserve_exact(reserve).is_err() {
            page_failure = Some((archive_index, SevenZPageMapSlowFailureReason::ResourceLimit));
            return Err(SevenZError::Other(
                "could not reserve 7z image metadata buffer".into(),
            ));
        }
        stream.read_to_end(&mut bytes).map_err(SevenZError::from)?;
        match read_page_map_descriptor(&bytes, &entry.name) {
            Ok(descriptor) => pages.push((archive_index, entry.name.clone(), descriptor)),
            Err(reason) => {
                page_failure = Some((archive_index, reason));
                return Err(SevenZError::Other(
                    "7z image metadata could not be read".into(),
                ));
            }
        }
        Ok(true)
    });
    if let Err(error) = walk {
        let (entry_index, reason) = page_failure
            .map(|(index, reason)| (Some(index), reason))
            .unwrap_or((None, slow_error_reason(&error)));
        return SevenZPageMapSlowOutcome::Failure(SevenZPageMapSlowFailure {
            page_index: None,
            entry_index: entry_index.map(|index| u32::try_from(index).unwrap_or(u32::MAX)),
            reason,
        });
    }
    if callback_index != entry_order.len() {
        return fail(SevenZPageMapSlowFailureReason::EntryRead);
    }
    if pages.is_empty() {
        return fail(SevenZPageMapSlowFailureReason::NoImageEntries);
    }
    pages.sort_by(|left, right| {
        natural_sort::compare(&left.1, &right.1).then_with(|| left.0.cmp(&right.0))
    });
    SevenZPageMapSlowOutcome::Success(BookPageMap::new(
        revision,
        pages.into_iter().map(|(_, _, page)| page).collect(),
    ))
}

fn read_page_map_descriptor(
    bytes: &[u8],
    name: &str,
) -> std::result::Result<PageDescriptor, SevenZPageMapSlowFailureReason> {
    let hint = crate::infra::archive::page_map::page_map_format_for_name(name);
    let lightweight = if hint == Some(PageFormat::WebP) {
        LightweightImageMetadataOutcome::Unsupported
    } else {
        read_image_metadata_lightweight_first(bytes, hint)
    };
    let (format, width, height) = match lightweight {
        LightweightImageMetadataOutcome::Ready {
            format,
            width,
            height,
        } => (format, width, height),
        LightweightImageMetadataOutcome::FallbackRequired
        | LightweightImageMetadataOutcome::Unsupported => match read_image_metadata(bytes) {
            Ok(Some(metadata)) => metadata,
            Ok(None) => return Err(SevenZPageMapSlowFailureReason::UnsupportedFormat),
            Err(_) => return Err(SevenZPageMapSlowFailureReason::Metadata),
        },
    };
    if width == 0 || height == 0 {
        return Err(SevenZPageMapSlowFailureReason::Metadata);
    }
    Ok(PageDescriptor {
        format,
        width,
        height,
    })
}

fn map_7z_error(error: SevenZError) -> anyhow::Error {
    match &error {
        SevenZError::PasswordRequired | SevenZError::MaybeBadPassword(_) => {
            anyhow::anyhow!("password-protected 7z archives are not supported")
        }
        SevenZError::UnsupportedCompressionMethod(method) => {
            anyhow::anyhow!("unsupported 7z compression method: {method}")
        }
        SevenZError::UnsupportedVersion { .. } => {
            anyhow::anyhow!("unsupported 7z archive version")
        }
        SevenZError::ExternalUnsupported => {
            anyhow::anyhow!("external 7z compression methods are not supported")
        }
        SevenZError::MemoryLimited { .. }
        | SevenZError::MaxMemLimited { .. }
        | SevenZError::EndHeaderTooLarge { .. }
        | SevenZError::LimitExceeded { .. } => {
            anyhow::anyhow!("7z archive exceeds the configured resource limits: {error}")
        }
        _ => anyhow::Error::new(error),
    }
}

fn archive_rebuild_entries(reader: &ArchiveReader<File>) -> Vec<CbzRebuildArchiveEntry> {
    reader
        .archive()
        .files
        .iter()
        .enumerate()
        .map(|(archive_index, entry)| CbzRebuildArchiveEntry {
            archive_index,
            name: entry.name.clone(),
            kind: if entry.is_directory {
                CbzRebuildArchiveEntryKind::Directory
            } else if is_image_name(&entry.name) {
                CbzRebuildArchiveEntryKind::Image
            } else {
                CbzRebuildArchiveEntryKind::NonImage
            },
        })
        .collect()
}

pub(crate) struct SevenZRebuildArchive {
    path: PathBuf,
}

pub(crate) fn list_cbz_rebuild_entries(path: &Path) -> Result<Vec<CbzRebuildArchiveEntry>> {
    let reader = open_reader(path).map_err(map_7z_error)?;
    Ok(archive_rebuild_entries(&reader))
}

pub(crate) fn open_cbz_rebuild_archive(
    path: &Path,
    selection: &CbzRebuildArchiveSelection,
) -> Result<SevenZRebuildArchive> {
    let reader = open_reader(path).map_err(map_7z_error)?;
    let entries = archive_rebuild_entries(&reader);
    let mut names = HashSet::with_capacity(entries.len());
    if entries
        .iter()
        .any(|entry| !names.insert(entry.name.as_str()))
    {
        bail!("CBZ rebuild does not support duplicate 7z entry names");
    }
    super::super::validate_cbz_rebuild_archive_selection(&entries, selection)?;
    Ok(SevenZRebuildArchive {
        path: path.to_path_buf(),
    })
}

pub(crate) fn write_cbz_rebuild_keep_entries(
    archive: &SevenZRebuildArchive,
    selection: &CbzRebuildArchiveSelection,
    writer: zip_writer::ZipWriter<File>,
) -> Result<zip_writer::ZipWriter<File>> {
    let mut reader = open_reader(&archive.path).map_err(map_7z_error)?;
    let entries = archive_rebuild_entries(&reader);
    super::super::validate_cbz_rebuild_archive_selection(&entries, selection)?;
    let entry_order = reader.entry_order();
    let archive_entries = reader
        .archive()
        .files
        .iter()
        .map(|entry| entry as *const ArchiveEntry)
        .collect::<Vec<_>>();
    let kept = selection
        .keep_entries
        .iter()
        .map(|entry| entry.archive_index)
        .collect::<std::collections::HashSet<_>>();
    let mut callback_index = 0usize;
    let mut output = Some(writer);
    reader
        .for_each_entries(|entry, stream| {
            let Some(&archive_index) = entry_order.get(callback_index) else {
                return Err(SevenZError::Other(
                    "7z rebuild traversal exceeded its parsed file list".into(),
                ));
            };
            callback_index += 1;
            if !archive_entries
                .get(archive_index)
                .is_some_and(|expected| std::ptr::eq(entry, *expected))
            {
                return Err(SevenZError::Other(
                    "7z rebuild traversal order did not match the parsed file list".into(),
                ));
            }
            let Some(writer) = output.as_mut() else {
                return Err(SevenZError::Other(
                    "CBZ rebuild writer is unavailable".into(),
                ));
            };
            if !kept.contains(&archive_index) {
                io::copy(stream, &mut io::sink()).map_err(SevenZError::from)?;
                return Ok(true);
            }
            if entry.is_directory {
                io::copy(stream, &mut io::sink()).map_err(SevenZError::from)?;
                super::super::write_cbz_rebuild_directory_entry(writer, &entry.name)
                    .map_err(|error| SevenZError::Other(error.to_string().into()))?;
            } else {
                writer
                    .start_file(&entry.name, super::super::cbz_rebuild_file_options())
                    .map_err(|error| SevenZError::Other(error.to_string().into()))?;
                io::copy(stream, writer).map_err(SevenZError::from)?;
            }
            Ok(true)
        })
        .map_err(map_7z_error)?;
    if callback_index != entry_order.len() {
        bail!("7z rebuild traversal did not cover every archive entry");
    }
    output.context("CBZ rebuild writer is unavailable")
}
