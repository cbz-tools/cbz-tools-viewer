//! Coordinates actual Viewer opens and whole-book/Library deletion on Windows.
//! Lock files are stable for the lifetime of this runtime protocol. Never unlink
//! them on close: a waiter could otherwise acquire a gate on the old file.
//! Acquire book gates in key order, then the config lock. Settings replay holds
//! one document's ordered set of gates at a time and never waits for a gate.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Component, Path, PathBuf, Prefix},
    time::Duration,
};

use windows_sys::Win32::{
    Foundation::ERROR_LOCK_VIOLATION,
    Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom},
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_READ, FILE_SHARE_WRITE, GetFileInformationByHandle,
        LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY, LockFileEx, UnlockFileEx,
    },
    System::IO::OVERLAPPED,
};

use crate::util::path_eq::normalize_path_for_selection;

// Byte zero serializes registration and deletion. The two regions separate
// exact opens from descendants (needed when deleting just one image).
// The first 16 bytes store a removal generation, protected by byte zero.
const FIRST_OWNER: u64 = 16;
const DESCENDANTS: u64 = 1 << 62;
const END: u64 = 1 << 63;

#[derive(Debug)]
pub(crate) enum AccessError {
    Open(PathBuf),
    Busy(PathBuf),
    Changed(PathBuf),
    RuntimeInsideTarget(PathBuf),
    Io(io::Error),
}

impl From<io::Error> for AccessError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl AccessError {
    pub(super) fn feedback(
        &self,
        language: crate::domain::app_settings::UiLanguage,
        fallback: &Path,
    ) -> String {
        use super::i18n::{TextKey, tr};
        let (key, path) = match self {
            Self::Open(path) => (TextKey::BookOpenInViewer, path.as_path()),
            Self::Busy(path) => (TextKey::BookAccessBusy, path.as_path()),
            Self::Changed(path) => (TextKey::BookSourceChanged, path.as_path()),
            Self::RuntimeInsideTarget(path) => {
                (TextKey::BookAccessRuntimeInsideTarget, path.as_path())
            }
            Self::Io(error) => {
                tracing::warn!(%error, path = %fallback.display(), "book access failed");
                (TextKey::BookAccessFailed, fallback)
            }
        };
        format!("{}\n{}", tr(language, key), path.display())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Source {
    key: String,
    file_index: u64,
    stamp: [u32; 7],
    directory: bool,
}

impl Source {
    fn read(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new()
            .access_mode(0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // The handle stays live and the output structure is writable.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let directory = info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0;
        Ok(Self {
            key: path_key(path)?,
            file_index: (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
            stamp: [
                info.dwVolumeSerialNumber,
                info.ftCreationTime.dwHighDateTime,
                info.ftCreationTime.dwLowDateTime,
                if directory { 0 } else { info.nFileSizeHigh },
                if directory { 0 } else { info.nFileSizeLow },
                if directory {
                    0
                } else {
                    info.ftLastWriteTime.dwHighDateTime
                },
                if directory {
                    0
                } else {
                    info.ftLastWriteTime.dwLowDateTime
                },
            ],
            directory,
        })
    }

    // Bind the capability to the pipe's OS-verified peer, the actual request
    // path and this source incarnation. The wire request never supplies an offset.
    fn owner_byte(&self, path: &Path, pid: u32, token: [u8; 16]) -> u64 {
        let mut hash = blake3::Hasher::new();
        hash.update(&token);
        hash.update(&pid.to_le_bytes());
        hash.update(&self.file_index.to_le_bytes());
        for value in self.stamp {
            hash.update(&value.to_le_bytes());
        }
        hash.update(normalize_path_for_selection(path).as_bytes());
        let mut bytes = [0; 8];
        bytes.copy_from_slice(&hash.finalize().as_bytes()[..8]);
        FIRST_OWNER + u64::from_le_bytes(bytes) % (DESCENDANTS - FIRST_OWNER)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct SourceIncarnation {
    source: Source,
    generation: [u8; 32],
}

impl SourceIncarnation {
    pub(crate) fn key(&self) -> &str {
        &self.source.key
    }

    pub(crate) fn matches_path(&self, path: &Path) -> bool {
        Source::read(path).is_ok_and(|current| current == self.source)
    }

    pub(crate) fn with_write_access<T>(
        &self,
        path: &Path,
        write: impl FnOnce() -> T,
    ) -> Result<Option<T>, AccessError> {
        let path = crate::domain::archive_settings::actual_book_settings_path(path);
        let matches = || match Source::read(path) {
            Ok(current) => Ok(self.source.file_index != 0 && current == self.source),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(AccessError::Io(error)),
        };
        if !matches()? {
            return Ok(None);
        }
        let runtime = runtime_dir()?;
        let keys = open_keys(path, &self.source.key)?;
        let gates = keys
            .iter()
            .map(|key| {
                let mut file = LockFile::open(&runtime, key)?;
                if file.try_lock_range(0, 1, key == &self.source.key)? {
                    Ok(file)
                } else {
                    Err(AccessError::Busy(path.to_owned()))
                }
            })
            .collect::<Result<Vec<_>, _>>()?;
        if !matches()?
            || open_keys(path, &self.source.key)? != keys
            || generation_digest(&keys, &gates)? != self.generation
        {
            return Ok(None);
        }
        Ok(Some(write()))
    }
}

fn generation_digest(keys: &BTreeSet<String>, gates: &[LockFile]) -> io::Result<[u8; 32]> {
    let mut hash = blake3::Hasher::new();
    for (key, lock) in keys.iter().zip(gates) {
        hash.update(blake3::hash(key.as_bytes()).as_bytes());
        hash.update(&lock.generation()?);
    }
    Ok(*hash.finalize().as_bytes())
}

pub(crate) fn path_key(path: &Path) -> io::Result<String> {
    let canonical = fs::canonicalize(path)?;
    let key = match canonical.components().next() {
        // Keep the prefix for a volume GUID or device namespace. Removing it
        // would turn a rooted path into a relative one.
        Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::Verbatim(_) | Prefix::DeviceNS(_)) =>
        {
            canonical.to_string_lossy().to_ascii_lowercase()
        }
        _ => normalize_path_for_selection(&canonical),
    };
    if !Path::new(&key).has_root() {
        return Err(io::Error::other(
            "Windows did not resolve a rooted source path",
        ));
    }
    Ok(key)
}

fn runtime_dir() -> io::Result<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")
        .filter(|path| Path::new(path).is_absolute())
        .ok_or_else(|| io::Error::other("LOCALAPPDATA is unavailable"))?;
    let path = PathBuf::from(local)
        .join(crate::app_identity::app_data_dir())
        .join("book-access-v1");
    fs::create_dir_all(&path)?;
    Ok(path)
}

fn open_keys(path: &Path, key: &str) -> io::Result<BTreeSet<String>> {
    let mut keys = BTreeSet::new();
    for ancestor in Path::new(key).ancestors().filter(|path| path.has_root()) {
        keys.insert(ancestor.to_string_lossy().into_owned());
    }
    let absolute = std::path::absolute(path)?;
    if normalize_path_for_selection(&absolute) != key {
        // A recursive delete can remove an intermediate junction in the path
        // the Viewer uses, even when the resolved book lives on another drive.
        for ancestor in absolute.ancestors().filter(|path| path.has_root()) {
            let resolved = if ancestor == absolute {
                key.to_owned()
            } else {
                path_key(ancestor)?
            };
            keys.insert(removal_key(ancestor, &resolved)?);
            keys.insert(resolved);
        }
    }
    Ok(keys)
}

// Removing a junction/symlink removes its name, while its resolved target
// survives. Track that name as well for opens that reached it through the link.
fn removal_key(path: &Path, resolved: &str) -> io::Result<String> {
    let lexical = normalize_path_for_selection(&std::path::absolute(path)?);
    if lexical != resolved
        && fs::symlink_metadata(path)?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    {
        return Ok(lexical);
    }
    Ok(resolved.to_owned())
}

fn lock_position(offset: u64) -> OVERLAPPED {
    let mut position = OVERLAPPED::default();
    position.Anonymous.Anonymous.Offset = offset as u32;
    position.Anonymous.Anonymous.OffsetHigh = (offset >> 32) as u32;
    position
}

struct LockFile {
    file: File,
    ranges: Vec<(u64, u64)>,
}

impl LockFile {
    fn open(runtime: &Path, key: &str) -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(runtime.join(blake3::hash(key.as_bytes()).to_hex().as_str()))?;
        Ok(Self {
            file,
            ranges: Vec::new(),
        })
    }

    fn generation(&self) -> io::Result<[u8; 16]> {
        let mut generation = [0; 16];
        if self.file.metadata()?.len() != 0 {
            let mut file = &self.file;
            file.seek(SeekFrom::Start(0))?;
            file.read_exact(&mut generation)?;
        }
        Ok(generation)
    }

    fn record_removal(&self) -> io::Result<()> {
        let mut file = &self.file;
        file.seek(SeekFrom::Start(0))?;
        file.write_all(&random_token()?)
    }

    fn try_lock(&mut self, offset: u64, len: u64) -> io::Result<bool> {
        self.try_lock_range(offset, len, true)
    }

    fn try_lock_range(&mut self, offset: u64, len: u64, exclusive: bool) -> io::Result<bool> {
        let flags = LOCKFILE_FAIL_IMMEDIATELY
            | if exclusive {
                LOCKFILE_EXCLUSIVE_LOCK
            } else {
                0
            };
        // Synchronous handle, fail immediately on conflict. No overlapped I/O
        // remains pending after this call.
        if unsafe {
            LockFileEx(
                self.file.as_raw_handle(),
                flags,
                0,
                len as u32,
                (len >> 32) as u32,
                &mut lock_position(offset),
            )
        } != 0
        {
            self.ranges.push((offset, len));
            return Ok(true);
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_LOCK_VIOLATION as i32) {
            Ok(false)
        } else {
            Err(error)
        }
    }
}

impl Drop for LockFile {
    fn drop(&mut self) {
        // Release ownership/check ranges before releasing the gate. Closing
        // the handle also releases any remaining locks on an unlock failure.
        for &(offset, len) in self.ranges.iter().rev() {
            let unlocked = unsafe {
                UnlockFileEx(
                    self.file.as_raw_handle(),
                    0,
                    len as u32,
                    (len >> 32) as u32,
                    &mut lock_position(offset),
                )
            };
            if unlocked == 0 {
                tracing::warn!(error = %io::Error::last_os_error(), "book access unlock failed");
            }
        }
    }
}

fn gate(runtime: &Path, key: &str, target: &Path) -> Result<LockFile, AccessError> {
    let mut file = LockFile::open(runtime, key)?;
    if file.try_lock(0, 1)? {
        Ok(file)
    } else {
        Err(AccessError::Busy(target.to_owned()))
    }
}

pub(super) struct OpenBook {
    _owners: Vec<LockFile>,
    source: SourceIncarnation,
    token: [u8; 16],
}

impl OpenBook {
    pub(super) fn acquire(path: &Path) -> Result<Self, AccessError> {
        let runtime = runtime_dir()?;
        for _ in 0..10 {
            match Self::try_acquire(&runtime, path) {
                Err(AccessError::Busy(_)) => std::thread::sleep(Duration::from_millis(15)),
                result => return result,
            }
        }
        Err(AccessError::Busy(path.to_owned()))
    }

    fn try_acquire(runtime: &Path, path: &Path) -> Result<Self, AccessError> {
        let source = Source::read(path)?;
        // CLI image launches and Library image launches both pass the
        // containing folder to ViewerDocument, including SnapshotOnly.
        let keys = open_keys(path, &source.key)?;
        let gates = keys
            .iter()
            .map(|key| gate(runtime, key, path))
            .collect::<Result<Vec<_>, _>>()?;
        let checked = Source::read(path)?;
        if checked != source || open_keys(path, &checked.key)? != keys {
            return Err(AccessError::Changed(path.to_owned()));
        }
        let token = random_token()?;
        let generation = generation_digest(&keys, &gates)?;
        let byte = source.owner_byte(path, std::process::id(), token);
        let mut owners = Vec::with_capacity(keys.len());
        for key in keys {
            let mut file = LockFile::open(runtime, &key)?;
            let offset = if key == source.key {
                byte
            } else {
                DESCENDANTS + byte
            };
            if !file.try_lock(offset, 1)? {
                return Err(AccessError::Busy(path.to_owned()));
            }
            owners.push(file);
        }
        Ok(Self {
            _owners: owners,
            source: SourceIncarnation { source, generation },
            token,
        })
    }

    pub(super) fn source(&self) -> &SourceIncarnation {
        &self.source
    }

    pub(super) fn token(&self) -> [u8; 16] {
        self.token
    }
}

fn random_token() -> io::Result<[u8; 16]> {
    let mut token = [0; 16];
    // The system-preferred RNG requires a null algorithm handle.
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            token.as_mut_ptr(),
            token.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status < 0 {
        return Err(io::Error::other(format!("BCryptGenRandom: {status:#x}")));
    }
    Ok(token)
}

fn image_folder_key(path: &Path) -> io::Result<String> {
    let absolute = std::path::absolute(path)?;
    path_key(
        absolute
            .parent()
            .ok_or_else(|| io::Error::other("image has no parent"))?,
    )
}

pub(super) struct DeleteGuard {
    gates: BTreeMap<String, LockFile>,
    targets: BTreeMap<PathBuf, String>,
    viewer_source: Option<Source>,
}

impl DeleteGuard {
    pub(super) fn for_library<'a>(
        targets: impl Iterator<Item = (&'a Path, bool, bool)>,
    ) -> Result<Self, AccessError> {
        let runtime = runtime_dir()?;
        let runtime_key = path_key(&runtime)?;
        let mut keys = BTreeMap::new();
        let mut resolved = Vec::new();
        for (path, directory, image) in targets {
            let key = path_key(path)?;
            if directory && Path::new(&runtime_key).starts_with(Path::new(&key)) {
                return Err(AccessError::RuntimeInsideTarget(path.to_owned()));
            }
            let removal = removal_key(path, &key)?;
            add_target(&mut keys, key.clone(), path, directory);
            add_target(&mut keys, removal.clone(), path, directory);
            let parent = image.then(|| image_folder_key(path)).transpose()?;
            if let Some(parent) = &parent {
                add_target(&mut keys, parent.clone(), path, false);
            }
            resolved.push((path, key, parent, removal));
        }
        let mut gates = keys
            .iter()
            .map(|(key, (path, _))| gate(&runtime, key, path))
            .collect::<Result<Vec<_>, _>>()?;
        for (path, key, parent, removal) in &resolved {
            if path_key(path)? != *key
                || removal_key(path, key)? != *removal
                || (parent.is_some() && *parent != Some(image_folder_key(path)?))
            {
                return Err(AccessError::Changed(path.to_path_buf()));
            }
        }
        for ((path, recursive), file) in keys.values().zip(&mut gates) {
            let limit = if *recursive { END } else { DESCENDANTS };
            if !file.try_lock(FIRST_OWNER, limit - FIRST_OWNER)? {
                return Err(AccessError::Open(path.clone()));
            }
        }
        Ok(Self {
            gates: keys.into_keys().zip(gates).collect(),
            viewer_source: None,
            targets: resolved
                .into_iter()
                .map(|(path, _, _, removal)| (path.to_owned(), removal))
                .collect(),
        })
    }

    pub(super) fn for_viewer(
        path: &Path,
        peer_pid: u32,
        token: [u8; 16],
    ) -> Result<(Self, bool), AccessError> {
        Self::for_viewer_mutation(path, peer_pid, token, None)
            .map(|(guard, directory, _)| (guard, directory))
    }

    pub(super) fn for_rebuild(
        path: &Path,
        output: &Path,
        peer_pid: u32,
        token: [u8; 16],
    ) -> Result<(Self, String), AccessError> {
        let (guard, directory, output_key) =
            Self::for_viewer_mutation(path, peer_pid, token, Some(output))?;
        if directory {
            return Err(AccessError::Changed(path.to_owned()));
        }
        Ok((guard, output_key.expect("rebuild output key")))
    }

    fn for_viewer_mutation(
        path: &Path,
        peer_pid: u32,
        token: [u8; 16],
        output: Option<&Path>,
    ) -> Result<(Self, bool, Option<String>), AccessError> {
        let runtime = runtime_dir()?;
        let source = Source::read(path)?;
        if source.directory && Path::new(&path_key(&runtime)?).starts_with(Path::new(&source.key)) {
            return Err(AccessError::RuntimeInsideTarget(path.to_owned()));
        }
        let removal = removal_key(path, &source.key)?;
        let output_key = output.map(directory_entry_key).transpose()?;
        let mut keys = BTreeSet::from([source.key.clone(), removal.clone()]);
        keys.extend(output_key.iter().cloned());
        let mut gates = keys
            .into_iter()
            .map(|key| Ok((key.clone(), gate(&runtime, &key, path)?)))
            .collect::<Result<BTreeMap<_, _>, AccessError>>()?;
        if let Some((output, key)) = output.zip(output_key.as_ref()) {
            if directory_entry_key(output)? != *key {
                return Err(AccessError::Changed(output.to_owned()));
            }
            if output != path {
                match fs::symlink_metadata(output) {
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                    Ok(_) => {
                        return Err(io::Error::new(
                            io::ErrorKind::AlreadyExists,
                            format!("Rebuild output already exists: {}", output.display()),
                        )
                        .into());
                    }
                }
            }
            if key != &source.key
                && !gates
                    .get_mut(key)
                    .expect("output gate")
                    .try_lock(FIRST_OWNER, DESCENDANTS - FIRST_OWNER)?
            {
                return Err(AccessError::Open(output.to_owned()));
            }
        }
        let checked = Source::read(path)?;
        if checked != source
            || checked.file_index == 0
            || removal_key(path, &checked.key)? != removal
        {
            return Err(AccessError::Changed(path.to_owned()));
        }
        let byte = checked.owner_byte(path, peer_pid, token);
        let file = gates.get_mut(&checked.key).expect("checked book gate");
        if file.try_lock(byte, 1)? {
            return Err(AccessError::Changed(path.to_owned()));
        }
        let limit = if checked.directory { END } else { DESCENDANTS };
        if (byte > FIRST_OWNER && !file.try_lock(FIRST_OWNER, byte - FIRST_OWNER)?)
            || (byte + 1 < limit && !file.try_lock(byte + 1, limit - byte - 1)?)
        {
            return Err(AccessError::Open(path.to_owned()));
        }
        let directory = checked.directory;
        Ok((
            Self {
                targets: BTreeMap::from([(path.to_owned(), removal)]),
                gates,
                viewer_source: output.map(|_| checked),
            },
            directory,
            output_key,
        ))
    }

    pub(super) fn verify_rebuild_source(&self, path: &Path) -> Result<(), AccessError> {
        if self.viewer_source.as_ref() != Some(&Source::read(path)?) {
            return Err(AccessError::Changed(path.to_owned()));
        }
        Ok(())
    }

    pub(super) fn removal_key(&self, path: &Path) -> &str {
        &self.targets[path]
    }

    pub(super) fn record_removal(&self, path: &Path) -> io::Result<()> {
        self.gates[self.removal_key(path)].record_removal()
    }
}

// The output may not exist yet. Resolve its parent while retaining the
// filename that will be created, even when an in-place input is a symlink.
fn directory_entry_key(path: &Path) -> io::Result<String> {
    let path = std::path::absolute(path)?;
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("Missing output parent"))?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("Missing output filename"))?;
    let key = Path::new(&path_key(parent)?).join(name);
    Ok(key.to_string_lossy().to_ascii_lowercase())
}

fn add_target(
    keys: &mut BTreeMap<String, (PathBuf, bool)>,
    key: String,
    path: &Path,
    recursive: bool,
) {
    keys.entry(key)
        .and_modify(|(_, existing)| *existing |= recursive)
        .or_insert_with(|| (path.to_owned(), recursive));
}
