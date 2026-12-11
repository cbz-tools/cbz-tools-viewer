//! RAR reading and conversion backed by the pure Rust `rars` decoder.

use std::time::Instant;
use std::{
    collections::{HashMap, HashSet},
    fs::{File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    sync::{Arc, Mutex},
};

use anyhow::{Context, Result, bail};
use bytes::Bytes;
use rars::{Archive, ArchiveReadOptions, ArchiveReader};

use crate::{
    domain::page_map::PageImageFormat,
    util::{archive_path::is_supported_image_name, natural_sort},
};

use super::super::{
    BookReader, CbzRebuildArchiveEntry, CbzRebuildArchiveEntryKind, CbzRebuildArchiveSelection,
    page_map::{
        RarPageMapFastFailureReason, RarPageMapFastOutput, RarPageMapFastSlowReason,
        RarPageMapFastStatus, RarPageMapSlowFailure, RarPageMapSlowFailureReason,
        RarPageMapSlowOutcome, page_map_format_for_name,
    },
    select_cbz_rebuild_archive_entries, write_cbz_rebuild_directory_entry,
    write_cbz_rebuild_file_entry,
};

#[derive(Clone, Debug)]
pub(crate) struct RarArchiveEntry {
    pub archive_index: usize,
    pub raw_name: Vec<u8>,
    pub name: String,
    pub family: rars::ArchiveFamily,
    pub is_solid: bool,
    pub is_encrypted: bool,
    pub is_stored: bool,
    pub is_split_before: bool,
    pub is_split_after: bool,
    pub is_directory: bool,
    pub is_redirection: bool,
    pub redirection_type: Option<u64>,
    pub redirection_target: Option<Vec<u8>>,
}

pub(crate) struct RarArchiveSet {
    pub archives: Vec<Archive>,
    pub entries: Vec<RarArchiveEntry>,
}

impl RarArchiveSet {
    pub fn read_entry_at(&self, index: usize) -> Result<Vec<u8>> {
        let mut current_index = index;
        let mut visited = HashSet::new();
        loop {
            if !visited.insert(current_index) {
                bail!("RAR redirection cycle detected");
            }
            let entry = self
                .entries
                .get(current_index)
                .context("RAR archive entry index is out of range")?;
            if let (Some(redirection_type), Some(target)) =
                (entry.redirection_type, entry.redirection_target.as_deref())
            {
                if (1..=3).contains(&redirection_type) {
                    return Ok(target.to_vec());
                }
                if matches!(redirection_type, 4 | 5) {
                    let mut target_entries = self
                        .entries
                        .iter()
                        .filter(|candidate| candidate.raw_name == target)
                        .map(|candidate| candidate.archive_index);
                    current_index = target_entries
                        .next()
                        .context("RAR hard-link target entry was not found")?;
                    if target_entries.next().is_some() {
                        bail!("RAR hard-link target is ambiguous");
                    }
                    continue;
                }
                bail!("unsupported RAR redirection type {redirection_type}");
            }
            return rars::read_volume_member_at_with_options(
                &self.archives,
                current_index,
                ArchiveReadOptions::new().with_threads(1),
            )?
            .context("RAR entry has no file payload");
        }
    }

    pub fn extract_with_links<F, L>(&self, open: F, link: L) -> rars::Result<()>
    where
        F: FnMut(&rars::ExtractedEntryMeta) -> rars::Result<Box<dyn Write>>,
        L: FnMut(&rars::ExtractedEntryMeta, rars::ExtractedLink<'_>) -> rars::Result<()>,
    {
        rars::extract_volumes_with_links(
            &self.archives,
            ArchiveReadOptions::new()
                .with_threads(1)
                .with_rar50_decode_workers(1),
            open,
            link,
        )
    }
}

pub(crate) fn open_rar_archive_set(path: &Path) -> Result<RarArchiveSet> {
    let initial = ArchiveReader::read_path(path)
        .with_context(|| format!("failed to open RAR archive {}", path.display()))?;
    open_rar_archive_set_from_initial(path, initial)
}

fn open_rar_archive_set_from_file(path: &Path) -> Result<RarArchiveSet> {
    let file = File::open(path)
        .with_context(|| format!("failed to open RAR archive {}", path.display()))?;
    let initial = ArchiveReader::read_reader(file)
        .with_context(|| format!("failed to read RAR archive {}", path.display()))?;
    open_rar_archive_set_from_initial(path, initial)
}

fn open_rar_archive_set_from_initial(path: &Path, initial: Archive) -> Result<RarArchiveSet> {
    let archives = if !initial.is_volume() {
        vec![initial]
    } else {
        open_volume_archives(path, initial)?
    };

    let legacy_name_encoding = rars::detect_volume_legacy_name_encoding(&archives);
    let members =
        rars::volume_members(&archives).context("invalid or incomplete RAR volume set")?;
    if members.iter().any(|member| member.meta.is_split_after) {
        bail!("RAR volume set is missing a continuation volume");
    }

    let entries = members
        .iter()
        .enumerate()
        .map(|(archive_index, member)| {
            let decoded = member.decoded_name(legacy_name_encoding)?;
            let (redirection_type, redirection_target) = match &member.detail {
                rars::ArchiveMemberDetail::Rar50Plus {
                    redirection: Some(redirection),
                    ..
                } => (
                    Some(redirection.redirection_type),
                    Some(redirection.target_name.clone()),
                ),
                _ => (None, None),
            };
            Ok(RarArchiveEntry {
                archive_index,
                raw_name: member.meta.name.clone(),
                name: String::from_utf8_lossy(decoded.as_ref()).into_owned(),
                family: member.meta.family,
                is_solid: member.is_solid(),
                is_encrypted: member.meta.is_encrypted,
                is_stored: member.meta.is_stored,
                is_split_before: member.meta.is_split_before,
                is_split_after: member.meta.is_split_after,
                is_directory: member.meta.is_directory,
                is_redirection: member.meta.is_redirection,
                redirection_type,
                redirection_target,
            })
        })
        .collect::<Result<Vec<_>>>()?;

    Ok(RarArchiveSet { archives, entries })
}

fn open_volume_archives(path: &Path, initial: Archive) -> Result<Vec<Archive>> {
    let first_path = first_volume_path(path, &initial)?;
    let first = if first_path == path {
        initial
    } else {
        ArchiveReader::read_path(&first_path)
            .with_context(|| format!("failed to open first RAR volume {}", first_path.display()))?
    };
    if !first.is_volume() || first.volume_index().is_some_and(|index| index != 0) {
        bail!("RAR volume set does not start with its first volume");
    }

    let mut archives = vec![first];
    const MAX_VOLUMES: usize = 10_000;
    loop {
        if archives.len() >= MAX_VOLUMES {
            bail!("RAR volume set exceeds the supported volume count");
        }
        let first_volume = archives.first().expect("first volume is present");
        let previous = archives.last().expect("first volume is present");
        let next_index = archives.len();
        let Some(next_path) = first_volume.volume_path(&first_path, next_index) else {
            bail!("RAR volume name cannot be constructed");
        };
        let has_next_header = archive_has_next_volume(previous);
        let split_continues = previous.members().any(|member| member.meta.is_split_after);
        let next_exists = next_path.is_file();
        let must_read_next = has_next_header == Some(true) || split_continues;
        if !next_exists {
            if must_read_next {
                bail!("RAR volume set is missing {}", next_path.display());
            }
            break;
        }
        if has_next_header == Some(false) && !split_continues {
            break;
        }

        let next = ArchiveReader::read_path(&next_path)
            .with_context(|| format!("failed to open RAR volume {}", next_path.display()))?;
        if !next.is_volume()
            || next
                .volume_index()
                .is_some_and(|index| index != next_index as u64)
        {
            bail!(
                "unexpected archive at RAR volume path {}",
                next_path.display()
            );
        }
        archives.push(next);
    }

    Ok(archives)
}

fn archive_has_next_volume(archive: &Archive) -> Option<bool> {
    match archive {
        Archive::Rar13(_) => None,
        Archive::Rar15To40(archive) => archive.blocks.iter().find_map(|block| match block {
            rars::rar15_40::Block::End(end) => Some(end.has_next_volume()),
            _ => None,
        }),
        Archive::Rar50Plus(archive) => archive.blocks.iter().find_map(|block| match block {
            rars::rar50::Block::End(end) => Some(end.has_next_volume()),
            _ => None,
        }),
        _ => None,
    }
}

fn first_volume_path(path: &Path, archive: &Archive) -> Result<PathBuf> {
    let Some(parsed_name) = rars::volume_name::parse(path) else {
        if archive.volume_index().is_some_and(|index| index != 0) {
            bail!("cannot determine first RAR volume from {}", path.display());
        }
        return Ok(path.to_path_buf());
    };
    if parsed_name.index.unwrap_or(0) == 0 {
        return Ok(path.to_path_buf());
    }
    match archive.volume_naming() {
        rars::volume_name::VolumeNaming::Part => {
            rars::volume_name::part_style(path, 0, parsed_name.width.max(1))
                .context("cannot construct the first part-named RAR volume")
        }
        rars::volume_name::VolumeNaming::Old => {
            let rar = path.with_extension("rar");
            let cbr = path.with_extension("cbr");
            if rar.is_file() {
                Ok(rar)
            } else if cbr.is_file() {
                Ok(cbr)
            } else {
                Ok(rar)
            }
        }
    }
}

pub struct RarReader {
    archive: RarArchiveSet,
    image_entries: Vec<usize>,
}

impl RarReader {
    pub fn open(path: &Path) -> Result<Self> {
        let archive = open_rar_archive_set(path)?;
        let mut image_entries = archive
            .entries
            .iter()
            .filter(|entry| !entry.is_directory && is_image_name(&entry.name))
            .map(|entry| entry.archive_index)
            .collect::<Vec<_>>();
        image_entries.sort_by(|a, b| {
            natural_sort::compare(&archive.entries[*a].name, &archive.entries[*b].name)
                .then_with(|| a.cmp(b))
        });
        Ok(Self {
            archive,
            image_entries,
        })
    }

    pub fn page_count(&self) -> u32 {
        self.image_entries.len() as u32
    }

    pub(crate) fn page_display_labels(&self) -> Vec<String> {
        self.page_entry_names()
            .into_iter()
            .map(|name| {
                name.rsplit(['/', '\\'])
                    .find(|part| !part.is_empty())
                    .unwrap_or(&name)
                    .to_owned()
            })
            .collect()
    }

    pub(crate) fn page_entry_names(&self) -> Vec<String> {
        self.image_entries
            .iter()
            .map(|&index| self.archive.entries[index].name.clone())
            .collect()
    }

    pub fn read_page_n(&self, page_n: u32) -> Result<Bytes> {
        let archive_index = *self.image_entries.get(page_n as usize).with_context(|| {
            format!(
                "page {page_n} out of range (total {})",
                self.image_entries.len()
            )
        })?;
        Ok(Bytes::from(self.archive.read_entry_at(archive_index)?))
    }
}

impl BookReader for RarReader {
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

fn is_image_name(name: &str) -> bool {
    is_supported_image_name(name.rsplit('.').next().unwrap_or(""))
}

pub(crate) fn list_cbz_rebuild_entries(path: &Path) -> Result<Vec<CbzRebuildArchiveEntry>> {
    let archive = open_rar_archive_set(path)?;
    Ok(cbz_rebuild_entries_for_archive(&archive))
}

pub(crate) fn open_cbz_rebuild_archive(
    path: &Path,
    selection: &CbzRebuildArchiveSelection,
) -> Result<RarArchiveSet> {
    let archive = open_rar_archive_set_from_file(path)?;
    ensure_single_volume_cbz_rebuild(&archive)?;
    let entries = cbz_rebuild_entries_for_archive(&archive);
    super::super::validate_cbz_rebuild_archive_selection(&entries, selection)?;
    Ok(archive)
}

fn ensure_single_volume_cbz_rebuild(archive: &RarArchiveSet) -> Result<()> {
    if archive.archives.len() > 1 {
        bail!(
            "page-range CBZ rebuild does not support multipart RAR/CBR archives because the rebuild transaction handles only one source path"
        );
    }
    Ok(())
}

fn cbz_rebuild_entries_for_archive(archive: &RarArchiveSet) -> Vec<CbzRebuildArchiveEntry> {
    archive
        .entries
        .iter()
        .map(|entry| CbzRebuildArchiveEntry {
            archive_index: entry.archive_index,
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

pub(crate) fn ensure_unique_cbz_rebuild_entry_names(
    entries: &[CbzRebuildArchiveEntry],
) -> Result<()> {
    // The locked ZIP writer rejects duplicate names, so stop before creating a rebuild temp file.
    let mut output_names = HashSet::with_capacity(entries.len());
    for entry in entries {
        if !output_names.insert(entry.name.as_str()) {
            bail!(
                "RAR rebuild cannot preserve duplicate archive entry names in CBZ output: {}",
                entry.name
            );
        }
    }
    Ok(())
}

pub(crate) fn prepare_cbz_rebuild_tmp_archive(
    path: &Path,
    tmp_path: &Path,
    delete_entries: &[String],
) -> Result<CbzRebuildArchiveSelection> {
    let mut created_tmp = false;
    let result = (|| -> Result<CbzRebuildArchiveSelection> {
        let archive = open_rar_archive_set_from_file(path)?;
        ensure_single_volume_cbz_rebuild(&archive)?;
        let entries = cbz_rebuild_entries_for_archive(&archive);
        let selection = select_cbz_rebuild_archive_entries(entries, delete_entries)?;
        ensure_unique_cbz_rebuild_entry_names(&selection.keep_entries)?;

        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(tmp_path)?;
        created_tmp = true;
        let writer =
            write_cbz_rebuild_keep_entries(&archive, &selection, zip_writer::ZipWriter::new(file))?;
        let output = writer.finish()?;
        drop(output);
        drop(archive);
        Ok(selection)
    })();

    if result.is_err() && created_tmp {
        let _ = std::fs::remove_file(tmp_path);
    }
    result
}

struct ArchiveEntryWriter {
    zip: Option<Arc<Mutex<zip_writer::ZipWriter<File>>>>,
    spool: Option<Arc<Mutex<Option<File>>>>,
}

impl Write for ArchiveEntryWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if let Some(zip) = &self.zip {
            zip.lock()
                .map_err(|_| io::Error::other("CBZ writer lock poisoned"))?
                .write_all(buf)?;
        }
        if let Some(spool) = &self.spool {
            spool
                .lock()
                .map_err(|_| io::Error::other("RAR spool lock poisoned"))?
                .as_mut()
                .ok_or_else(|| io::Error::other("RAR spool is closed"))?
                .write_all(buf)?;
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Some(zip) = &self.zip {
            zip.lock()
                .map_err(|_| io::Error::other("CBZ writer lock poisoned"))?
                .flush()?;
        }
        if let Some(spool) = &self.spool {
            spool
                .lock()
                .map_err(|_| io::Error::other("RAR spool lock poisoned"))?
                .as_mut()
                .ok_or_else(|| io::Error::other("RAR spool is closed"))?
                .flush()?;
        }
        Ok(())
    }
}

struct TempSpool {
    path: PathBuf,
    file: Arc<Mutex<Option<File>>>,
}

impl TempSpool {
    fn create() -> io::Result<Self> {
        static NEXT_SPOOL_ID: AtomicU64 = AtomicU64::new(0);
        for _ in 0..128 {
            let id = NEXT_SPOOL_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("cbz-rar-rebuild-{}-{id}.tmp", std::process::id()));
            match OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(file) => {
                    return Ok(Self {
                        path,
                        file: Arc::new(Mutex::new(Some(file))),
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not allocate a unique RAR rebuild spool file",
        ))
    }
}

impl Drop for TempSpool {
    fn drop(&mut self) {
        if let Some(file) = Arc::get_mut(&mut self.file)
            && let Ok(file) = file.get_mut()
        {
            drop(file.take());
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

pub(crate) fn write_cbz_rebuild_keep_entries(
    archive: &RarArchiveSet,
    selection: &CbzRebuildArchiveSelection,
    writer: zip_writer::ZipWriter<File>,
) -> Result<zip_writer::ZipWriter<File>> {
    let keep_indices = selection
        .keep_entries
        .iter()
        .map(|entry| entry.archive_index)
        .collect::<HashSet<_>>();
    let hard_link_sources = resolve_hard_link_sources(archive, &keep_indices)?;
    let spool_indices = hard_link_sources.values().copied().collect::<HashSet<_>>();
    let shared = Arc::new(Mutex::new(writer));
    let spools = Arc::new(Mutex::new(HashMap::<usize, TempSpool>::new()));
    let open_spools = Arc::clone(&spools);
    let link_spools = Arc::clone(&spools);
    let callback_index = Arc::new(Mutex::new(0usize));
    let open_index = Arc::clone(&callback_index);
    let link_index = Arc::clone(&callback_index);

    let extract_result = archive.extract_with_links(
        |meta| {
            let index = next_archive_callback_index_shared(archive, &open_index, &meta.name)?;
            let entry = &archive.entries[index];
            if meta.is_directory != entry.is_directory {
                return Err(rars::Error::InvalidHeader(
                    "RAR rebuild directory metadata changed",
                ));
            }
            if !keep_indices.contains(&index) && !spool_indices.contains(&index) {
                return Ok(Box::new(io::sink()) as Box<dyn Write>);
            }
            if meta.is_directory {
                if !keep_indices.contains(&index) {
                    return Ok(Box::new(io::sink()) as Box<dyn Write>);
                }
                let mut writer = shared
                    .lock()
                    .map_err(|_| rars_io_error("CBZ writer lock poisoned"))?;
                write_cbz_rebuild_directory_entry(&mut writer, &entry.name)
                    .map_err(|error| rars_io_error(format!("{error:#}")))?;
                return Ok(Box::new(io::sink()) as Box<dyn Write>);
            }
            let zip = if keep_indices.contains(&index) {
                let mut writer = shared
                    .lock()
                    .map_err(|_| rars_io_error("CBZ writer lock poisoned"))?;
                writer
                    .start_file(&entry.name, super::super::cbz_rebuild_file_options())
                    .map_err(|error| rars_io_error(format!("{error}")))?;
                Some(Arc::clone(&shared))
            } else {
                None
            };
            let spool = if spool_indices.contains(&index) {
                let spool = TempSpool::create().map_err(rars::Error::from)?;
                let file = Arc::clone(&spool.file);
                open_spools
                    .lock()
                    .map_err(|_| rars_io_error("RAR spool map lock poisoned"))?
                    .insert(index, spool);
                Some(file)
            } else {
                None
            };
            Ok(Box::new(ArchiveEntryWriter { zip, spool }) as Box<dyn Write>)
        },
        |meta, link| {
            let index = next_archive_callback_index_shared(archive, &link_index, &meta.name)?;
            let entry = &archive.entries[index];
            if !keep_indices.contains(&index) {
                return Ok(());
            }
            if matches!(
                link,
                rars::ExtractedLink::HardLink { .. } | rars::ExtractedLink::FileCopy { .. }
            ) {
                let source_index =
                    *hard_link_sources
                        .get(&index)
                        .ok_or(rars::Error::InvalidHeader(
                            "RAR hard-link source identity is unavailable",
                        ))?;
                let spool_file = link_spools
                    .lock()
                    .map_err(|_| rars_io_error("RAR spool map lock poisoned"))?
                    .get(&source_index)
                    .map(|spool| Arc::clone(&spool.file))
                    .ok_or(rars::Error::InvalidHeader(
                        "RAR hard-link source was not spooled",
                    ))?;
                let mut input = spool_file
                    .lock()
                    .map_err(|_| rars_io_error("RAR spool lock poisoned"))?;
                let input = input
                    .as_mut()
                    .ok_or(rars::Error::InvalidHeader("RAR spool is closed"))?;
                input.flush().map_err(rars::Error::from)?;
                input.seek(SeekFrom::Start(0)).map_err(rars::Error::from)?;
                let mut zip = shared
                    .lock()
                    .map_err(|_| rars_io_error("CBZ writer lock poisoned"))?;
                zip.start_file(&entry.name, super::super::cbz_rebuild_file_options())
                    .map_err(|error| rars_io_error(format!("{error}")))?;
                drop(zip);
                let mut output = ArchiveEntryWriter {
                    zip: Some(Arc::clone(&shared)),
                    spool: None,
                };
                io::copy(input, &mut output).map_err(rars::Error::from)?;
                return Ok(());
            }
            let mut writer = shared
                .lock()
                .map_err(|_| rars_io_error("CBZ writer lock poisoned"))?;
            write_cbz_rebuild_file_entry(&mut writer, &entry.name, link.target())
                .map_err(|error| rars_io_error(format!("{error:#}")))
        },
    );
    extract_result.context("failed to decode RAR entries for CBZ rebuild")?;
    let next_index = *callback_index
        .lock()
        .map_err(|_| anyhow::anyhow!("RAR callback index lock poisoned"))?;
    if next_index != archive.entries.len() {
        bail!(
            "RAR rebuild extraction ended after {next_index} of {} entries",
            archive.entries.len()
        );
    }

    drop(open_spools);
    drop(link_spools);
    let spools = Arc::try_unwrap(spools)
        .map_err(|_| anyhow::anyhow!("RAR rebuild spool is still borrowed"))?
        .into_inner()
        .map_err(|_| anyhow::anyhow!("RAR spool map lock poisoned"))?;
    drop(spools);
    Arc::try_unwrap(shared)
        .map_err(|_| anyhow::anyhow!("RAR rebuild writer is still borrowed"))?
        .into_inner()
        .map_err(|_| anyhow::anyhow!("CBZ writer lock poisoned"))
}

fn resolve_hard_link_sources(
    archive: &RarArchiveSet,
    keep_indices: &HashSet<usize>,
) -> Result<HashMap<usize, usize>> {
    let mut sources = HashMap::new();
    for &index in keep_indices {
        let Some(entry) = archive.entries.get(index) else {
            bail!("RAR rebuild selection has an invalid archive index");
        };
        if !matches!(entry.redirection_type, Some(4 | 5)) {
            continue;
        }
        let source_index = resolve_hard_link_source(archive, index, &mut HashSet::new())?;
        if source_index >= index {
            bail!("RAR hard-link target follows its link entry in archive order");
        }
        sources.insert(index, source_index);
    }
    Ok(sources)
}

fn resolve_hard_link_source(
    archive: &RarArchiveSet,
    index: usize,
    visited: &mut HashSet<usize>,
) -> Result<usize> {
    if !visited.insert(index) {
        bail!("RAR hard-link cycle detected");
    }
    let entry = archive
        .entries
        .get(index)
        .context("RAR hard-link target index is out of range")?;
    match entry.redirection_type {
        Some(4 | 5) => {
            let target = entry
                .redirection_target
                .as_deref()
                .context("RAR hard-link target name is missing")?;
            let mut target_entries = archive
                .entries
                .iter()
                .filter(|candidate| candidate.raw_name == target)
                .map(|candidate| candidate.archive_index);
            let target_index = target_entries
                .next()
                .context("RAR hard-link target entry was not found")?;
            if target_entries.next().is_some() {
                bail!("RAR hard-link target is ambiguous");
            }
            resolve_hard_link_source(archive, target_index, visited)
        }
        None if !entry.is_redirection => Ok(index),
        _ => bail!("RAR hard link targets a symbolic link or unsupported redirection"),
    }
}

fn next_archive_callback_index(
    archive: &RarArchiveSet,
    next_index: &mut usize,
    raw_name: &[u8],
) -> rars::Result<usize> {
    let index = *next_index;
    *next_index += 1;
    let Some(entry) = archive.entries.get(index) else {
        return Err(rars::Error::InvalidHeader(
            "RAR extraction returned an unexpected extra entry",
        ));
    };
    if entry.raw_name != raw_name {
        return Err(rars::Error::InvalidHeader(
            "RAR extraction entry identity changed",
        ));
    }
    Ok(index)
}

fn next_archive_callback_index_shared(
    archive: &RarArchiveSet,
    next_index: &Mutex<usize>,
    raw_name: &[u8],
) -> rars::Result<usize> {
    let mut next_index = next_index
        .lock()
        .map_err(|_| rars_io_error("RAR callback index lock poisoned"))?;
    next_archive_callback_index(archive, &mut next_index, raw_name)
}

fn rars_io_error(message: impl Into<String>) -> rars::Error {
    io::Error::other(message.into()).into()
}

fn is_supported_page_map_image(name: &str) -> bool {
    page_map_format_for_name(name).is_some()
}

const RAR_PAGE_MAP_HEADER_LIMIT: usize = 1024 * 1024;
const RAR_PAGE_MAP_READ_CHUNK: usize = 4 * 1024;
const RAR_PAGE_MAP_DICTIONARY_LIMIT: u64 = 64 * 1024 * 1024;
const RAR_PAGE_MAP_WORKSPACE_LIMIT: u64 = 72 * 1024 * 1024;

enum RarPageMapFastEntryResult {
    Ready(crate::domain::page_map::PageDescriptor, u64),
    RequiresComplete(RarPageMapFastSlowReason),
    Failed(RarPageMapFastFailureReason),
}

enum RarPageMapMetadataProbe {
    Jpeg(crate::infra::image::page_map::JpegMetadataProbe),
    Png,
    WebP,
}

impl RarPageMapMetadataProbe {
    fn new(format: crate::domain::page_map::PageFormat) -> Self {
        match format {
            crate::domain::page_map::PageFormat::Jpeg => {
                Self::Jpeg(crate::infra::image::page_map::JpegMetadataProbe::new())
            }
            crate::domain::page_map::PageFormat::Png => Self::Png,
            crate::domain::page_map::PageFormat::WebP => Self::WebP,
            _ => unreachable!("FAST eligibility checks supported formats"),
        }
    }

    fn feed(
        &mut self,
        bytes: &[u8],
    ) -> anyhow::Result<crate::infra::image::page_map::MetadataProbeResult> {
        use crate::infra::image::page_map::{probe_png_metadata, probe_webp_metadata};

        match self {
            Self::Jpeg(probe) => Ok(probe.feed(bytes)?),
            Self::Png => probe_png_metadata(bytes),
            Self::WebP => Ok(probe_webp_metadata(bytes)),
        }
    }
}

fn rar_archive_main_is_solid(archive: &Archive) -> bool {
    match archive {
        Archive::Rar13(archive) => archive.main.is_solid(),
        Archive::Rar15To40(archive) => archive.main.is_solid(),
        Archive::Rar50Plus(archive) => archive.main.is_solid(),
        _ => true,
    }
}

fn rar_error_in_chain<'a>(error: &'a (dyn std::error::Error + 'static)) -> Option<&'a rars::Error> {
    let mut current = Some(error);
    while let Some(cause) = current {
        if let Some(error) = cause.downcast_ref::<rars::Error>() {
            return Some(error);
        }
        current = cause.source();
    }
    None
}

fn rar_fast_status_for_error(error: &(dyn std::error::Error + 'static)) -> RarPageMapFastStatus {
    match rar_error_in_chain(error) {
        Some(error) => match error.kind() {
            rars::ErrorKind::PasswordRequired | rars::ErrorKind::UnsupportedFeature => {
                RarPageMapFastStatus::RequiresComplete(RarPageMapFastSlowReason::UnsupportedArchive)
            }
            rars::ErrorKind::UnsupportedFormat => match error.root_cause() {
                rars::Error::UnsupportedVersion(_) => RarPageMapFastStatus::RequiresComplete(
                    RarPageMapFastSlowReason::UnsupportedArchive,
                ),
                rars::Error::UnsupportedSignature => {
                    RarPageMapFastStatus::Failed(RarPageMapFastFailureReason::OpenArchive)
                }
                _ => RarPageMapFastStatus::Failed(RarPageMapFastFailureReason::ReadEntry),
            },
            rars::ErrorKind::ResourceLimit => {
                RarPageMapFastStatus::RequiresComplete(RarPageMapFastSlowReason::ReaderLimit)
            }
            _ => RarPageMapFastStatus::Failed(RarPageMapFastFailureReason::ReadEntry),
        },
        None => RarPageMapFastStatus::Failed(RarPageMapFastFailureReason::ReadEntry),
    }
}

fn page_map_fast_status_for_page_format(
    format: crate::domain::page_map::PageFormat,
) -> Option<RarPageMapFastStatus> {
    use crate::domain::page_map::PageFormat;

    match format {
        PageFormat::Jpeg | PageFormat::Png | PageFormat::WebP => None,
        PageFormat::Avif
        | PageFormat::Bmp
        | PageFormat::Tiff
        | PageFormat::Gif
        | PageFormat::Jxl => Some(RarPageMapFastStatus::RequiresComplete(
            RarPageMapFastSlowReason::UnsupportedPage,
        )),
    }
}

fn probe_rar_page_map_member(
    archive: &Archive,
    entry: &RarArchiveEntry,
    format_hint: crate::domain::page_map::PageFormat,
) -> RarPageMapFastEntryResult {
    use crate::domain::page_map::{PageDescriptor, PageFormat};
    use crate::infra::image::page_map::MetadataProbeResult;

    // rars 0.13.2 exposes RAR5 and RAR7 together as Rar50Plus, without an
    // exact-version accessor. FAST uses that family for compressed members.
    let is_rar5_family = entry.family == rars::ArchiveFamily::Rar50Plus;
    if !entry.is_stored && !is_rar5_family {
        return RarPageMapFastEntryResult::RequiresComplete(
            RarPageMapFastSlowReason::UnsupportedPage,
        );
    }

    let options = ArchiveReadOptions::new()
        .with_threads(1)
        .with_rar50_decode_workers(0)
        .with_rar50_buffered_decode_limit(0)
        .with_rar50_dictionary_size_limit(RAR_PAGE_MAP_DICTIONARY_LIMIT)
        .with_max_reader_workspace_bytes(RAR_PAGE_MAP_WORKSPACE_LIMIT);
    let mut reader = match archive.open_member(entry.archive_index, options) {
        Ok(reader) => reader,
        Err(error) => return RarPageMapFastEntryResult::status_for_error(&error),
    };

    // rars 0.13.2 uses a seekable range reader for stored entries and a
    // cancellable producer stream for compressed entries on native targets.
    // Do not let an unexpected buffered path masquerade as an early-stop probe.
    if reader.is_seekable() != entry.is_stored {
        return RarPageMapFastEntryResult::RequiresComplete(RarPageMapFastSlowReason::ReaderLimit);
    }

    let mut probe = RarPageMapMetadataProbe::new(format_hint);
    let mut prefix = Vec::with_capacity(RAR_PAGE_MAP_READ_CHUNK);
    let mut buffer = [0u8; RAR_PAGE_MAP_READ_CHUNK];
    loop {
        let remaining = RAR_PAGE_MAP_HEADER_LIMIT.saturating_sub(prefix.len());
        if remaining == 0 {
            return RarPageMapFastEntryResult::RequiresComplete(
                RarPageMapFastSlowReason::HeaderLimit,
            );
        }
        let read_limit = remaining.min(buffer.len());
        let read = match reader.read(&mut buffer[..read_limit]) {
            Ok(read) => read,
            Err(error) => return RarPageMapFastEntryResult::status_for_error(&error),
        };
        if read == 0 {
            return RarPageMapFastEntryResult::Failed(RarPageMapFastFailureReason::InvalidHeader);
        }
        prefix.extend_from_slice(&buffer[..read]);
        let result = match probe.feed(&prefix) {
            Ok(result) => result,
            Err(_) => {
                return RarPageMapFastEntryResult::Failed(
                    RarPageMapFastFailureReason::InvalidHeader,
                );
            }
        };
        match result {
            MetadataProbeResult::Done {
                format,
                width,
                height,
                ..
            } if width > 0 && height > 0 => {
                return RarPageMapFastEntryResult::Ready(
                    PageDescriptor {
                        format,
                        width,
                        height,
                    },
                    prefix.len() as u64,
                );
            }
            MetadataProbeResult::Done { .. } => {
                return RarPageMapFastEntryResult::Failed(
                    RarPageMapFastFailureReason::InvalidHeader,
                );
            }
            MetadataProbeResult::Invalid if format_hint == PageFormat::WebP => {
                return RarPageMapFastEntryResult::RequiresComplete(
                    RarPageMapFastSlowReason::UnsupportedPage,
                );
            }
            MetadataProbeResult::Invalid => {
                return RarPageMapFastEntryResult::Failed(
                    RarPageMapFastFailureReason::InvalidHeader,
                );
            }
            MetadataProbeResult::NeedMore if prefix.len() >= RAR_PAGE_MAP_HEADER_LIMIT => {
                return RarPageMapFastEntryResult::RequiresComplete(
                    RarPageMapFastSlowReason::HeaderLimit,
                );
            }
            MetadataProbeResult::NeedMore => {}
        }
    }
}

impl RarPageMapFastEntryResult {
    fn status_for_error(error: &(dyn std::error::Error + 'static)) -> Self {
        match rar_fast_status_for_error(error) {
            RarPageMapFastStatus::RequiresComplete(reason) => Self::RequiresComplete(reason),
            RarPageMapFastStatus::Ready => unreachable!("errors cannot return Ready"),
            RarPageMapFastStatus::Failed(reason) => Self::Failed(reason),
        }
    }
}

pub(crate) fn build_book_page_map_fast_from_rar_path(path: &Path) -> RarPageMapFastOutput {
    let started = Instant::now();
    let mut probe_bytes_received = 0u64;
    let output = |status, pages, entry_index, probe_bytes_received| RarPageMapFastOutput {
        status,
        pages,
        entry_index,
        probe_bytes_received,
        elapsed: started.elapsed(),
    };

    let initial = match ArchiveReader::read_path(path) {
        Ok(archive) => archive,
        Err(error) => {
            let status = match rar_fast_status_for_error(&error) {
                RarPageMapFastStatus::RequiresComplete(reason) => {
                    RarPageMapFastStatus::RequiresComplete(reason)
                }
                _ => RarPageMapFastStatus::Failed(RarPageMapFastFailureReason::OpenArchive),
            };
            return output(status, Vec::new(), None, probe_bytes_received);
        }
    };

    if initial.is_volume()
        && initial
            .volume_index()
            .is_none_or(|volume_index| volume_index != 0)
        || archive_has_next_volume(&initial) == Some(true)
        || initial
            .members()
            .any(|member| member.meta.is_split_before || member.meta.is_split_after)
    {
        return output(
            RarPageMapFastStatus::RequiresComplete(RarPageMapFastSlowReason::UnsupportedArchive),
            Vec::new(),
            None,
            probe_bytes_received,
        );
    }

    if rar_archive_main_is_solid(&initial)
        || initial
            .members()
            .any(|member| member.is_solid() || member.meta.is_encrypted)
    {
        return output(
            RarPageMapFastStatus::RequiresComplete(RarPageMapFastSlowReason::UnsupportedArchive),
            Vec::new(),
            None,
            probe_bytes_received,
        );
    }

    if initial.family() == rars::ArchiveFamily::Rar13 {
        return output(
            RarPageMapFastStatus::RequiresComplete(RarPageMapFastSlowReason::UnsupportedArchive),
            Vec::new(),
            None,
            probe_bytes_received,
        );
    }

    let archive = match open_rar_archive_set_from_initial(path, initial) {
        Ok(archive) => archive,
        Err(error) => {
            let status = match rar_fast_status_for_error(error.as_ref()) {
                RarPageMapFastStatus::RequiresComplete(reason) => {
                    RarPageMapFastStatus::RequiresComplete(reason)
                }
                _ => RarPageMapFastStatus::Failed(RarPageMapFastFailureReason::OpenArchive),
            };
            return output(status, Vec::new(), None, probe_bytes_received);
        }
    };
    if archive.archives.len() != 1
        || archive.entries.iter().any(|entry| {
            entry.is_solid || entry.is_encrypted || entry.is_split_before || entry.is_split_after
        })
    {
        return output(
            RarPageMapFastStatus::RequiresComplete(RarPageMapFastSlowReason::UnsupportedArchive),
            Vec::new(),
            None,
            probe_bytes_received,
        );
    }

    let mut page_entries: Vec<_> = archive
        .entries
        .iter()
        .filter(|entry| !entry.is_directory && is_supported_page_map_image(&entry.name))
        .collect();
    if page_entries.is_empty() {
        return output(
            RarPageMapFastStatus::Failed(RarPageMapFastFailureReason::NoImageEntries),
            Vec::new(),
            None,
            probe_bytes_received,
        );
    }

    page_entries.sort_by(|left, right| {
        natural_sort::compare(&left.name, &right.name)
            .then_with(|| left.archive_index.cmp(&right.archive_index))
    });
    for entry in &page_entries {
        let Some(format) = page_map_format_for_name(&entry.name) else {
            return output(
                RarPageMapFastStatus::RequiresComplete(RarPageMapFastSlowReason::UnsupportedPage),
                Vec::new(),
                Some(entry.archive_index.try_into().unwrap_or(u32::MAX)),
                probe_bytes_received,
            );
        };
        if let Some(status) = page_map_fast_status_for_page_format(format) {
            return output(
                status,
                Vec::new(),
                Some(entry.archive_index.try_into().unwrap_or(u32::MAX)),
                probe_bytes_received,
            );
        }
        if entry.is_redirection
            || (!entry.is_stored && entry.family != rars::ArchiveFamily::Rar50Plus)
        {
            return output(
                RarPageMapFastStatus::RequiresComplete(RarPageMapFastSlowReason::UnsupportedPage),
                Vec::new(),
                Some(entry.archive_index.try_into().unwrap_or(u32::MAX)),
                probe_bytes_received,
            );
        }
    }

    let mut pages = Vec::with_capacity(page_entries.len());
    for entry in page_entries {
        let format_hint = page_map_format_for_name(&entry.name)
            .expect("page map image entries have format hints");
        match probe_rar_page_map_member(&archive.archives[0], entry, format_hint) {
            RarPageMapFastEntryResult::Ready(page, bytes_received) => {
                pages.push((entry.archive_index, entry.name.clone(), page));
                probe_bytes_received = probe_bytes_received.saturating_add(bytes_received);
            }
            RarPageMapFastEntryResult::RequiresComplete(reason) => {
                return output(
                    RarPageMapFastStatus::RequiresComplete(reason),
                    Vec::new(),
                    Some(entry.archive_index.try_into().unwrap_or(u32::MAX)),
                    probe_bytes_received,
                );
            }
            RarPageMapFastEntryResult::Failed(reason) => {
                return output(
                    RarPageMapFastStatus::Failed(reason),
                    Vec::new(),
                    Some(entry.archive_index.try_into().unwrap_or(u32::MAX)),
                    probe_bytes_received,
                );
            }
        }
    }

    let pages = pages.into_iter().map(|(_, _, page)| page).collect();
    output(
        RarPageMapFastStatus::Ready,
        pages,
        None,
        probe_bytes_received,
    )
}

pub(crate) fn build_book_page_map_slow_from_rar_path(
    path: &Path,
    revision: crate::domain::page_map::SourceRevision,
) -> RarPageMapSlowOutcome {
    use crate::domain::page_map::{BookPageMap, PageDescriptor};

    let failure = |reason| {
        RarPageMapSlowOutcome::Failure(RarPageMapSlowFailure {
            page_index: None,
            entry_index: None,
            reason,
        })
    };
    let archive = match open_rar_archive_set(path) {
        Ok(archive) => archive,
        Err(_) => return failure(RarPageMapSlowFailureReason::OpenArchive),
    };
    if !archive
        .entries
        .iter()
        .any(|entry| !entry.is_directory && is_supported_page_map_image(&entry.name))
    {
        return failure(RarPageMapSlowFailureReason::NoImageEntries);
    }

    #[derive(Clone, Default)]
    struct PageMapState {
        pages: Vec<(usize, String, PageDescriptor)>,
        entry_descriptors: HashMap<usize, PageDescriptor>,
        linked_pages: Vec<(usize, String, usize, bool)>,
        failure: Option<(usize, RarPageMapSlowFailureReason)>,
    }

    struct ImageSink {
        archive_index: usize,
        name: String,
        bytes: Vec<u8>,
        state: Arc<Mutex<PageMapState>>,
        include_page: bool,
        completed: bool,
    }
    impl Write for ImageSink {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.bytes.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            if self.completed {
                return Ok(());
            }
            self.completed = true;
            let metadata = read_page_map_descriptor(&self.bytes, &self.name);
            let mut state = self
                .state
                .lock()
                .map_err(|_| io::Error::other("RAR Page Map state lock poisoned"))?;
            match metadata {
                Ok(descriptor) => {
                    state
                        .entry_descriptors
                        .insert(self.archive_index, descriptor.clone());
                    if self.include_page {
                        state
                            .pages
                            .push((self.archive_index, self.name.clone(), descriptor));
                    }
                }
                Err(reason) => {
                    state.failure = Some((self.archive_index, reason));
                    self.bytes.clear();
                    return Err(io::Error::other("RAR image metadata could not be read"));
                }
            }
            self.bytes.clear();
            Ok(())
        }
    }

    let state = Arc::new(Mutex::new(PageMapState::default()));
    let mut link_targets = HashMap::new();
    let mut target_entries = HashSet::new();
    for entry in &archive.entries {
        if !matches!(entry.redirection_type, Some(4 | 5)) {
            continue;
        }
        let Some(target_name) = entry.redirection_target.as_deref() else {
            return RarPageMapSlowOutcome::Failure(RarPageMapSlowFailure {
                page_index: None,
                entry_index: Some(entry.archive_index.try_into().unwrap_or(u32::MAX)),
                reason: RarPageMapSlowFailureReason::ReadHeader,
            });
        };
        let mut targets = archive
            .entries
            .iter()
            .filter(|candidate| candidate.raw_name == target_name)
            .map(|candidate| candidate.archive_index);
        let Some(target_index) = targets.next() else {
            return RarPageMapSlowOutcome::Failure(RarPageMapSlowFailure {
                page_index: None,
                entry_index: Some(entry.archive_index.try_into().unwrap_or(u32::MAX)),
                reason: RarPageMapSlowFailureReason::ReadHeader,
            });
        };
        if targets.next().is_some() {
            return RarPageMapSlowOutcome::Failure(RarPageMapSlowFailure {
                page_index: None,
                entry_index: Some(entry.archive_index.try_into().unwrap_or(u32::MAX)),
                reason: RarPageMapSlowFailureReason::ReadHeader,
            });
        }
        link_targets.insert(entry.archive_index, target_index);
        target_entries.insert(target_index);
    }
    let callback_index = Arc::new(Mutex::new(0usize));
    let open_index = Arc::clone(&callback_index);
    let link_index = Arc::clone(&callback_index);
    let open_state = Arc::clone(&state);
    let link_state = Arc::clone(&state);
    let extract = archive.extract_with_links(
        |meta| {
            let index = next_archive_callback_index_shared(&archive, &open_index, &meta.name)?;
            let entry = &archive.entries[index];
            let include_page = is_supported_page_map_image(&entry.name);
            if entry.is_directory
                || entry.is_redirection
                || (!include_page && !target_entries.contains(&index))
            {
                return Ok(Box::new(io::sink()) as Box<dyn Write>);
            }
            Ok(Box::new(ImageSink {
                archive_index: index,
                name: entry.name.clone(),
                bytes: Vec::new(),
                state: Arc::clone(&open_state),
                include_page,
                completed: false,
            }) as Box<dyn Write>)
        },
        |meta, link| {
            let index = next_archive_callback_index_shared(&archive, &link_index, &meta.name)?;
            let entry = &archive.entries[index];
            let include_page = is_supported_page_map_image(&entry.name);
            if matches!(entry.redirection_type, Some(4 | 5)) {
                let Some(&target_index) = link_targets.get(&index) else {
                    return Err(rars_io_error(
                        "RAR hard-link target identity is unavailable",
                    ));
                };
                let mut state = link_state
                    .lock()
                    .map_err(|_| rars_io_error("RAR Page Map state lock poisoned"))?;
                state
                    .linked_pages
                    .push((index, entry.name.clone(), target_index, include_page));
                return Ok(());
            }
            if !include_page {
                return Ok(());
            }
            let descriptor = read_page_map_descriptor(link.target(), &entry.name);
            let mut state = link_state
                .lock()
                .map_err(|_| rars_io_error("RAR Page Map state lock poisoned"))?;
            match descriptor {
                Ok(descriptor) => {
                    state.entry_descriptors.insert(index, descriptor.clone());
                    state.pages.push((index, entry.name.clone(), descriptor));
                }
                Err(reason) => {
                    state.failure = Some((index, reason));
                    return Err(rars_io_error("RAR linked image metadata could not be read"));
                }
            }
            Ok(())
        },
    );
    let next_index = callback_index.lock().map(|index| *index).unwrap_or(0);
    if extract.is_err() || next_index != archive.entries.len() {
        let state = state.lock().ok();
        if let Some((index, reason)) = state.and_then(|state| state.failure) {
            return RarPageMapSlowOutcome::Failure(RarPageMapSlowFailure {
                page_index: None,
                entry_index: Some(index.try_into().unwrap_or(u32::MAX)),
                reason,
            });
        }
        return RarPageMapSlowOutcome::Failure(RarPageMapSlowFailure {
            page_index: None,
            entry_index: Some(next_index.try_into().unwrap_or(u32::MAX)),
            reason: RarPageMapSlowFailureReason::ProcessFile,
        });
    }
    let mut state = state.lock().map(|state| state.clone()).unwrap_or_default();
    if let Some((index, reason)) = state.failure {
        return RarPageMapSlowOutcome::Failure(RarPageMapSlowFailure {
            page_index: None,
            entry_index: Some(index.try_into().unwrap_or(u32::MAX)),
            reason,
        });
    }
    while !state.linked_pages.is_empty() {
        let mut unresolved = Vec::new();
        let mut resolved_any = false;
        let pending = std::mem::take(&mut state.linked_pages);
        for (index, name, target_index, include_page) in pending {
            if let Some(descriptor) = state.entry_descriptors.get(&target_index).cloned() {
                state.entry_descriptors.insert(index, descriptor.clone());
                if include_page {
                    state.pages.push((index, name, descriptor));
                }
                resolved_any = true;
            } else {
                unresolved.push((index, name, target_index, include_page));
            }
        }
        if !resolved_any {
            let entry_index = unresolved
                .first()
                .map(|(index, _, _, _)| (*index).try_into().unwrap_or(u32::MAX));
            return RarPageMapSlowOutcome::Failure(RarPageMapSlowFailure {
                page_index: None,
                entry_index,
                reason: RarPageMapSlowFailureReason::Metadata,
            });
        }
        state.linked_pages = unresolved;
    }
    if state.pages.is_empty() {
        return failure(RarPageMapSlowFailureReason::NoImageEntries);
    }
    state
        .pages
        .sort_by(|a, b| natural_sort::compare(&a.1, &b.1).then_with(|| a.0.cmp(&b.0)));
    let pages = state.pages.into_iter().map(|(_, _, page)| page).collect();
    RarPageMapSlowOutcome::Success(BookPageMap::new(revision, pages))
}

fn read_page_map_descriptor(
    bytes: &[u8],
    name: &str,
) -> std::result::Result<crate::domain::page_map::PageDescriptor, RarPageMapSlowFailureReason> {
    use crate::infra::image::page_map::{
        LightweightImageMetadataOutcome, read_image_metadata, read_image_metadata_lightweight_first,
    };
    let hint = page_map_format_for_name(name);
    let lightweight = if hint == Some(PageImageFormat::WebP) {
        LightweightImageMetadataOutcome::Unsupported
    } else {
        read_image_metadata_lightweight_first(bytes, hint)
    };
    let metadata = match lightweight {
        LightweightImageMetadataOutcome::Ready {
            format,
            width,
            height,
        } => (format, width, height),
        LightweightImageMetadataOutcome::FallbackRequired
        | LightweightImageMetadataOutcome::Unsupported => match read_image_metadata(bytes) {
            Ok(Some(metadata)) => metadata,
            Ok(None) => return Err(RarPageMapSlowFailureReason::UnsupportedFormat),
            Err(_) => return Err(RarPageMapSlowFailureReason::Metadata),
        },
    };
    Ok(crate::domain::page_map::PageDescriptor {
        format: metadata.0,
        width: metadata.1,
        height: metadata.2,
    })
}
