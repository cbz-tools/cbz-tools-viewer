use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;

/// 正式な Page Map REV。現行バイナリレイアウトは REV 1 として固定する。
pub const PAGE_MAP_SCHEMA_VERSION: u16 = 1;

const PAGE_MAP_MAGIC: &[u8; 8] = b"CBZPMAP\0";
const PAGE_MAP_HEADER_LEN: usize = 52;
const PAGE_MAP_RECORD_LEN: usize = 16;
const PAGE_MAP_MAX_PAGE_COUNT: usize = 1_048_576;
const PAGE_MAP_HEADER_RESERVED_LEN: usize = 8;
const PAGE_MAP_RECORD_FIXED_LEN: usize = 10;
const PAGE_MAP_RECORD_RESERVE: usize = PAGE_MAP_RECORD_LEN - PAGE_MAP_RECORD_FIXED_LEN;
const PAGE_MAP_SOURCE_REVISION_OFFSET: usize =
    PAGE_MAP_HEADER_LEN - SourceRevision::ENCODED_LEN - PAGE_MAP_HEADER_RESERVED_LEN;
const PAGE_MAP_SOURCE_REVISION_END: usize =
    PAGE_MAP_SOURCE_REVISION_OFFSET + SourceRevision::ENCODED_LEN;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PageFormat {
    Jpeg,
    Png,
    WebP,
    Avif,
    Bmp,
    Tiff,
    Gif,
    Jxl,
}

pub type PageImageFormat = PageFormat;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageDescriptor {
    pub format: PageFormat,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum SourceRevision {
    #[default]
    Unknown,
    FileState {
        file_size: u64,
        modified_nanos: i64,
    },
}

impl SourceRevision {
    pub fn from_file_state(file_size: u64, modified: Option<SystemTime>) -> Self {
        Self::FileState {
            file_size,
            modified_nanos: system_time_to_i64_nanos(modified.as_ref()),
        }
    }

    pub(crate) const ENCODED_LEN: usize = 24;

    pub(crate) fn encode_into(&self, out: &mut Vec<u8>) {
        match self {
            Self::Unknown => {
                out.extend_from_slice(&0u16.to_le_bytes());
                out.extend_from_slice(&0u16.to_le_bytes());
                out.extend_from_slice(&0u64.to_le_bytes());
                out.extend_from_slice(&0i64.to_le_bytes());
                out.extend_from_slice(&0u32.to_le_bytes());
            }
            Self::FileState {
                file_size,
                modified_nanos,
            } => {
                out.extend_from_slice(&1u16.to_le_bytes());
                out.extend_from_slice(&0u16.to_le_bytes());
                out.extend_from_slice(&file_size.to_le_bytes());
                out.extend_from_slice(&modified_nanos.to_le_bytes());
                out.extend_from_slice(&0u32.to_le_bytes());
            }
        }
    }

    pub(crate) fn decode(data: &[u8]) -> Option<Self> {
        if data.len() != Self::ENCODED_LEN {
            return None;
        }

        let kind = u16::from_le_bytes(data[0..2].try_into().ok()?);
        let flags = u16::from_le_bytes(data[2..4].try_into().ok()?);
        let file_size = u64::from_le_bytes(data[4..12].try_into().ok()?);
        let modified_nanos = i64::from_le_bytes(data[12..20].try_into().ok()?);
        let reserved = &data[20..24];
        if flags != 0 || reserved.iter().any(|&b| b != 0) {
            return None;
        }

        match kind {
            0 => {
                if file_size == 0 && modified_nanos == 0 {
                    Some(Self::Unknown)
                } else {
                    None
                }
            }
            1 => Some(Self::FileState {
                file_size,
                modified_nanos,
            }),
            _ => None,
        }
    }

    pub(crate) fn is_persistable(&self) -> bool {
        match self {
            Self::Unknown => false,
            Self::FileState { .. } => true,
        }
    }

    pub(crate) fn persistable_key(&self) -> Option<(u64, i64)> {
        match self {
            Self::Unknown => None,
            Self::FileState {
                file_size,
                modified_nanos,
            } => Some((*file_size, *modified_nanos)),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BookPageMap {
    pub revision: SourceRevision,
    pub pages: Vec<PageDescriptor>,
}

impl Default for BookPageMap {
    fn default() -> Self {
        Self {
            revision: SourceRevision::Unknown,
            pages: Vec::new(),
        }
    }
}

impl BookPageMap {
    pub fn new(revision: SourceRevision, pages: Vec<PageDescriptor>) -> Self {
        Self { revision, pages }
    }

    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pages.is_empty()
    }

    pub fn get(&self, page_index: usize) -> Option<&PageDescriptor> {
        self.pages.get(page_index)
    }

    pub(crate) fn encode_cache_bytes(&self) -> Vec<u8> {
        let mut out =
            Vec::with_capacity(PAGE_MAP_HEADER_LEN + self.pages.len() * PAGE_MAP_RECORD_LEN);
        out.extend_from_slice(PAGE_MAP_MAGIC);
        out.extend_from_slice(&PAGE_MAP_SCHEMA_VERSION.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(PAGE_MAP_RECORD_LEN as u32).to_le_bytes());
        out.extend_from_slice(&(self.pages.len() as u32).to_le_bytes());
        self.revision.encode_into(&mut out);
        out.extend_from_slice(&[0u8; PAGE_MAP_HEADER_RESERVED_LEN]);

        for page in &self.pages {
            out.extend_from_slice(&page.width.to_le_bytes());
            out.extend_from_slice(&page.height.to_le_bytes());
            out.push(page_format_to_u8(page.format));
            out.push(0);
            out.extend_from_slice(&[0u8; PAGE_MAP_RECORD_RESERVE]);
        }

        out
    }

    pub(crate) fn decode_cache_bytes(
        data: &[u8],
        expected_revision: &SourceRevision,
    ) -> Result<Option<Self>> {
        let Some((source_revision, page_count)) = decode_cache_header(data, expected_revision)
        else {
            return Ok(None);
        };
        let mut pages = Vec::with_capacity(page_count);
        for record in data[PAGE_MAP_HEADER_LEN..]
            .as_chunks::<PAGE_MAP_RECORD_LEN>()
            .0
        {
            let Some(page) = decode_cache_record(record) else {
                return Ok(None);
            };
            pages.push(page);
        }
        Ok(Some(Self {
            revision: source_revision,
            pages,
        }))
    }

    pub(crate) fn decode_cache_page_count(
        data: &[u8],
        expected_revision: &SourceRevision,
    ) -> Option<usize> {
        let (_, page_count) = decode_cache_header(data, expected_revision)?;
        for record in data[PAGE_MAP_HEADER_LEN..]
            .as_chunks::<PAGE_MAP_RECORD_LEN>()
            .0
        {
            decode_cache_record(record)?;
        }
        Some(page_count)
    }
}

fn decode_cache_header(
    data: &[u8],
    expected_revision: &SourceRevision,
) -> Option<(SourceRevision, usize)> {
    if data.len() < PAGE_MAP_HEADER_LEN || &data[0..8] != PAGE_MAP_MAGIC {
        return None;
    }
    if !expected_revision.is_persistable() {
        return None;
    }

    let schema_version = u16::from_le_bytes(data[8..10].try_into().ok()?);
    let flags = u16::from_le_bytes(data[10..12].try_into().ok()?);
    let record_size = u32::from_le_bytes(data[12..16].try_into().ok()?) as usize;
    let page_count = u32::from_le_bytes(data[16..20].try_into().ok()?) as usize;
    let source_revision = SourceRevision::decode(
        &data[PAGE_MAP_SOURCE_REVISION_OFFSET..PAGE_MAP_SOURCE_REVISION_END],
    )?;
    let reserved = &data[PAGE_MAP_SOURCE_REVISION_END..PAGE_MAP_HEADER_LEN];

    if schema_version != PAGE_MAP_SCHEMA_VERSION
        || flags != 0
        || record_size != PAGE_MAP_RECORD_LEN
        || page_count > PAGE_MAP_MAX_PAGE_COUNT
        || reserved.iter().any(|&byte| byte != 0)
        || !source_revision.is_persistable()
        || &source_revision != expected_revision
    {
        return None;
    }

    let page_bytes = page_count.checked_mul(PAGE_MAP_RECORD_LEN)?;
    let total_len = PAGE_MAP_HEADER_LEN.checked_add(page_bytes)?;
    (data.len() == total_len).then_some((source_revision, page_count))
}

fn decode_cache_record(record: &[u8]) -> Option<PageDescriptor> {
    if record.len() != PAGE_MAP_RECORD_LEN {
        return None;
    }
    let width = u32::from_le_bytes(record[0..4].try_into().ok()?);
    let height = u32::from_le_bytes(record[4..8].try_into().ok()?);
    let format = page_format_from_u8(record[8])?;
    let record_flags = record[9];
    let record_reserved = &record[10..PAGE_MAP_RECORD_LEN];
    if record_flags != 0
        || record_reserved.iter().any(|&byte| byte != 0)
        || width == 0
        || height == 0
    {
        return None;
    }
    Some(PageDescriptor {
        format,
        width,
        height,
    })
}

fn page_format_to_u8(format: PageFormat) -> u8 {
    match format {
        PageFormat::Jpeg => 1,
        PageFormat::Png => 2,
        PageFormat::WebP => 3,
        PageFormat::Avif => 4,
        PageFormat::Bmp => 5,
        PageFormat::Tiff => 6,
        PageFormat::Gif => 7,
        PageFormat::Jxl => 8,
    }
}

fn page_format_from_u8(value: u8) -> Option<PageFormat> {
    match value {
        1 => Some(PageFormat::Jpeg),
        2 => Some(PageFormat::Png),
        3 => Some(PageFormat::WebP),
        4 => Some(PageFormat::Avif),
        5 => Some(PageFormat::Bmp),
        6 => Some(PageFormat::Tiff),
        7 => Some(PageFormat::Gif),
        8 => Some(PageFormat::Jxl),
        _ => None,
    }
}

fn system_time_to_i64_nanos(time: Option<&SystemTime>) -> i64 {
    time.and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}
