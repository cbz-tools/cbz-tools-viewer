use std::path::Path;

const SUPPORTED_ARCHIVE_EXTENSIONS: &[&str] = &["cbz", "zip", "rar", "cbr", "7z", "cb7", "epub"];
const SUPPORTED_IMAGE_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "png", "webp", "gif", "avif", "avifs", "bmp", "tif", "tiff", "jxl",
];

pub fn is_supported_archive_path(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|x| x.to_str()) else {
        return false;
    };
    let ext = ext.to_ascii_lowercase();
    SUPPORTED_ARCHIVE_EXTENSIONS.contains(&ext.as_str())
}

/// True for a conventional split 7z volume name such as `book.7z.001`.
/// Split volumes stay outside the supported archive list, but direct launch
/// can report the specific unsupported format instead of calling it corrupt.
pub fn is_split_7z_volume_path(path: &Path) -> bool {
    let Some(extension) = path.extension().and_then(|extension| extension.to_str()) else {
        return false;
    };
    if extension.is_empty() || !extension.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .and_then(|stem| Path::new(stem).extension())
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("7z"))
}

pub fn is_supported_image_name(name: &str) -> bool {
    let ext = name.to_ascii_lowercase();
    SUPPORTED_IMAGE_EXTENSIONS.contains(&ext.as_str())
}

pub fn is_supported_image_path(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|x| x.to_str()) else {
        return false;
    };
    is_supported_image_name(ext)
}
