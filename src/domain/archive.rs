use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use blake3::Hash;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct BookId(pub Hash);

impl BookId {
    pub fn from_path(path: &Path) -> Self {
        let bytes = path.to_string_lossy();
        Self(blake3::hash(bytes.as_bytes()))
    }
}

pub(crate) fn is_requested_book_current(current_path: &Path, book_id: &BookId) -> bool {
    BookId::from_path(current_path) == *book_id
}

impl Serialize for BookId {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(self.0.to_hex().as_str())
    }
}

impl<'de> Deserialize<'de> for BookId {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let s = String::deserialize(deserializer)?;
        let hash = Hash::from_hex(s).map_err(serde::de::Error::custom)?;
        Ok(Self(hash))
    }
}

#[derive(Clone, Debug)]
pub struct BookMeta {
    pub id: BookId,
    pub path: Arc<Path>,
    pub title: Arc<str>,
    pub size: u64,
    pub modified: SystemTime,
    pub page_count: Option<u32>, // 未スキャン時は None
}

#[derive(Clone, Debug)]
pub struct FolderMeta {
    pub id: BookId,
    pub path: Arc<Path>,
    pub title: Arc<str>,
    pub modified: SystemTime,
    /// Exact `metadata.modified().ok()` value captured during the scan. `modified`
    /// remains the display/sort value and therefore retains its UNIX_EPOCH fallback.
    pub revision_modified: Option<SystemTime>,
}

#[derive(Clone, Debug)]
pub struct ImageFileMeta {
    pub id: BookId,
    pub path: Arc<Path>,
    pub title: Arc<str>,
    pub size: u64,
    pub modified: SystemTime,
}

#[derive(Clone, Debug)]
pub struct VideoFileMeta {
    pub id: BookId,
    pub path: Arc<Path>,
    pub title: Arc<str>,
    pub size: u64,
    pub modified: SystemTime,
}

#[derive(Clone, Debug)]
/// Library の1件分の実体。
///
/// `Archive` は書庫、`FolderBook` は直下に画像を持つフォルダ、`ImageFile` は
/// 画像本への入口、`VideoFile` は OS 関連付けで開く動画ファイル、`Folder` は
/// ナビゲーション対象外の通常フォルダ。
pub enum LibraryEntry {
    Folder(FolderMeta),
    FolderBook(FolderMeta),
    ImageFile(ImageFileMeta),
    VideoFile(VideoFileMeta),
    Archive(BookMeta),
}

impl LibraryEntry {
    /// お気に入りやグループ設定のような「本単位」の操作に乗るのは、
    /// 現状は Archive と FolderBook だけ。
    pub fn is_favorite_target(&self) -> bool {
        matches!(self, LibraryEntry::Archive(_) | LibraryEntry::FolderBook(_))
    }

    /// お気に入り対象の既存 BookId。path から新たに生成せず、スキャン済み
    /// エントリが保持する ID だけを返す。
    pub(crate) fn favorite_id_ref(&self) -> Option<&BookId> {
        match self {
            LibraryEntry::Archive(entry) => Some(&entry.id),
            LibraryEntry::FolderBook(entry) => Some(&entry.id),
            LibraryEntry::Folder(_) | LibraryEntry::ImageFile(_) | LibraryEntry::VideoFile(_) => {
                None
            }
        }
    }

    /// サムネイル / navigation で本を同一視するための安定キー。
    /// Folder と VideoFile は本やサムネイル対象ではないので None、ImageFile は
    /// 親フォルダの画像本と分けるため自身の path をキーにする。
    pub fn thumb_id(&self) -> Option<BookId> {
        self.thumb_id_ref().cloned()
    }

    pub(crate) fn thumb_id_ref(&self) -> Option<&BookId> {
        match self {
            LibraryEntry::Archive(entry) => Some(&entry.id),
            LibraryEntry::FolderBook(entry) => Some(&entry.id),
            LibraryEntry::ImageFile(entry) => Some(&entry.id),
            LibraryEntry::Folder(_) | LibraryEntry::VideoFile(_) => None,
        }
    }

    pub fn path(&self) -> &Path {
        match self {
            LibraryEntry::Folder(entry) => entry.path.as_ref(),
            LibraryEntry::FolderBook(entry) => entry.path.as_ref(),
            LibraryEntry::ImageFile(entry) => entry.path.as_ref(),
            LibraryEntry::VideoFile(entry) => entry.path.as_ref(),
            LibraryEntry::Archive(entry) => entry.path.as_ref(),
        }
    }

    pub fn title(&self) -> &str {
        match self {
            LibraryEntry::Folder(entry) => entry.title.as_ref(),
            LibraryEntry::FolderBook(entry) => entry.title.as_ref(),
            LibraryEntry::ImageFile(entry) => entry.title.as_ref(),
            LibraryEntry::VideoFile(entry) => entry.title.as_ref(),
            LibraryEntry::Archive(entry) => entry.title.as_ref(),
        }
    }

    pub fn modified(&self) -> SystemTime {
        match self {
            LibraryEntry::Folder(entry) => entry.modified,
            LibraryEntry::FolderBook(entry) => entry.modified,
            LibraryEntry::ImageFile(entry) => entry.modified,
            LibraryEntry::VideoFile(entry) => entry.modified,
            LibraryEntry::Archive(entry) => entry.modified,
        }
    }

    pub fn size(&self) -> u64 {
        match self {
            LibraryEntry::ImageFile(entry) => entry.size,
            LibraryEntry::VideoFile(entry) => entry.size,
            LibraryEntry::Archive(entry) => entry.size,
            LibraryEntry::Folder(_) | LibraryEntry::FolderBook(_) => 0,
        }
    }

    pub fn page_count(&self) -> Option<u32> {
        match self {
            LibraryEntry::Archive(entry) => entry.page_count,
            LibraryEntry::Folder(_)
            | LibraryEntry::FolderBook(_)
            | LibraryEntry::ImageFile(_)
            | LibraryEntry::VideoFile(_) => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CbzRebuildPlanOptions {
    pub delete_entries: Vec<String>,
    /// 将来の実アーカイブ走査結果を受けるためのフック。
    /// `Some(0)` が渡されたら「画像 entry が 0 件になる」エラーにする。
    pub remaining_image_entries_after_delete: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CbzRebuildPlan {
    pub input_path: PathBuf,
    pub output_path: PathBuf,
    pub tmp_path: PathBuf,
    pub backup_path: PathBuf,
    pub delete_entries: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CbzRebuildPlanError {
    UnsupportedLibraryEntryKind,
    EpubNotSupported,
    EmptyDeleteEntries,
    NoImageEntriesAfterDelete,
    OutputPathAlreadyExists(PathBuf),
    TmpPathAlreadyExists(PathBuf),
    BackupPathAlreadyExists(PathBuf),
}

impl std::fmt::Display for CbzRebuildPlanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedLibraryEntryKind => {
                write!(
                    f,
                    "cbz rebuild only supports zip/cbz/rar/cbr/7z/cb7 library archives"
                )
            }
            Self::EpubNotSupported => write!(f, "cbz rebuild does not support epub"),
            Self::EmptyDeleteEntries => write!(f, "delete_entries must not be empty"),
            Self::NoImageEntriesAfterDelete => {
                write!(f, "cbz rebuild would leave no image entries")
            }
            Self::OutputPathAlreadyExists(path) => {
                write!(
                    f,
                    "cbz rebuild output path already exists: {}",
                    path.display()
                )
            }
            Self::TmpPathAlreadyExists(path) => {
                write!(f, "cbz rebuild tmp path already exists: {}", path.display())
            }
            Self::BackupPathAlreadyExists(path) => {
                write!(
                    f,
                    "cbz rebuild backup path already exists: {}",
                    path.display()
                )
            }
        }
    }
}

impl std::error::Error for CbzRebuildPlanError {}

pub fn plan_cbz_rebuild_for_library_entry(
    entry: &LibraryEntry,
    options: CbzRebuildPlanOptions,
) -> Result<CbzRebuildPlan, CbzRebuildPlanError> {
    if options.delete_entries.is_empty() {
        return Err(CbzRebuildPlanError::EmptyDeleteEntries);
    }
    if options.remaining_image_entries_after_delete == Some(0) {
        return Err(CbzRebuildPlanError::NoImageEntriesAfterDelete);
    }

    let input_path = match entry {
        LibraryEntry::Archive(entry) => entry.path.as_ref().to_path_buf(),
        LibraryEntry::Folder(_)
        | LibraryEntry::FolderBook(_)
        | LibraryEntry::ImageFile(_)
        | LibraryEntry::VideoFile(_) => {
            return Err(CbzRebuildPlanError::UnsupportedLibraryEntryKind);
        }
    };

    // ZIP/CBZ inputs are rebuilt in place. RAR/CBR and 7z/CB7 inputs become CBZ.
    let output_path = match input_path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .as_deref()
    {
        Some("zip") | Some("cbz") => input_path.clone(),
        Some("rar") | Some("cbr") => {
            let mut path = input_path.clone();
            path.set_extension("cbz");
            path
        }
        Some("7z") | Some("cb7") => {
            let mut path = input_path.clone();
            path.set_extension("cbz");
            path
        }
        Some("epub") => return Err(CbzRebuildPlanError::EpubNotSupported),
        _ => return Err(CbzRebuildPlanError::UnsupportedLibraryEntryKind),
    };

    let mut tmp_path = OsString::from(output_path.as_os_str());
    tmp_path.push(".rebuild.tmp");
    let tmp_path = PathBuf::from(tmp_path);

    let mut backup_path = OsString::from(input_path.as_os_str());
    backup_path.push(".rebuild_backup");
    let backup_path = PathBuf::from(backup_path);

    Ok(CbzRebuildPlan {
        input_path,
        output_path,
        tmp_path,
        backup_path,
        delete_entries: options.delete_entries,
    })
}
