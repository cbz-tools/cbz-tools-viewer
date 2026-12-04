use std::path::{Path, PathBuf};

pub mod scanner;

pub(crate) fn normalize_dir_path(path: PathBuf) -> PathBuf {
    let canonical = std::fs::canonicalize(&path).unwrap_or(path);
    strip_windows_verbatim_prefix(canonical)
}

fn strip_windows_verbatim_prefix(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        use std::path::Path;

        let raw = path.to_string_lossy();
        if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
            return Path::new(&format!(r"\\{rest}")).to_path_buf();
        }
        if let Some(rest) = raw.strip_prefix(r"\\?\") {
            return Path::new(rest).to_path_buf();
        }
        path
    }
    #[cfg(not(windows))]
    {
        path
    }
}

pub(crate) fn delete_path(path: &Path) -> std::io::Result<()> {
    if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
}

pub(crate) fn valid_rename_stem(path: &Path, stem: &str) -> bool {
    if stem.is_empty()
        || (path.extension().is_none() && matches!(stem, "." | ".."))
        || stem.chars().any(|character| {
            character.is_control()
                || matches!(
                    character,
                    '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
                )
        })
    {
        return false;
    }

    #[cfg(windows)]
    {
        let extension_len = path
            .extension()
            .map_or(0, |ext| 1 + ext.to_string_lossy().encode_utf16().count());
        if stem.encode_utf16().count() + extension_len > 255 {
            return false;
        }
        let device = stem
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end()
            .to_ascii_uppercase();
        if matches!(device.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || device
                .strip_prefix("COM")
                .or_else(|| device.strip_prefix("LPT"))
                .is_some_and(|port| {
                    matches!(
                        port,
                        "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                    )
                })
        {
            return false;
        }
    }
    true
}

pub(crate) fn rename_path_with_stem(
    path: &Path,
    new_stem: &str,
) -> std::io::Result<Option<PathBuf>> {
    let Some(parent) = path.parent() else {
        return Ok(None);
    };
    let stem = new_stem.trim();
    let extension = path
        .extension()
        .map(|extension| format!(".{}", extension.to_string_lossy()))
        .unwrap_or_default();
    let new_name = format!("{stem}{extension}");
    if new_name.is_empty() || new_name == extension {
        return Ok(None);
    }
    let new_path = parent.join(new_name);
    if new_path == path {
        return Ok(None);
    }
    #[cfg(windows)]
    let result = {
        use windows::{
            Win32::{
                Foundation::{ERROR_FILENAME_EXCED_RANGE, ERROR_INVALID_NAME},
                Storage::FileSystem::{MOVE_FILE_FLAGS, MoveFileExW},
            },
            core::PCWSTR,
        };

        let mut source = utf16z(path.as_os_str());
        let mut destination = utf16z(new_path.as_os_str());
        if source.len().max(destination.len()) > 260 {
            // Canonicalizing the parent supplies a verbatim Windows path while
            // preserving the source and destination names, including case.
            let directory = std::fs::canonicalize(parent)?;
            source = utf16z(
                directory
                    .join(path.file_name().unwrap_or_default())
                    .as_os_str(),
            );
            destination = utf16z(
                directory
                    .join(new_path.file_name().unwrap_or_default())
                    .as_os_str(),
            );
        }
        // The path buffers remain valid and NUL-terminated for the call.
        unsafe {
            MoveFileExW(
                PCWSTR(source.as_ptr()),
                PCWSTR(destination.as_ptr()),
                MOVE_FILE_FLAGS(0),
            )
        }
        .map_err(|error| {
            if [ERROR_INVALID_NAME, ERROR_FILENAME_EXCED_RANGE]
                .iter()
                .any(|code| error.code() == code.to_hresult())
            {
                std::io::Error::new(std::io::ErrorKind::InvalidInput, error)
            } else {
                std::io::Error::from(error)
            }
        })
    };
    #[cfg(not(windows))]
    let result = match std::fs::symlink_metadata(&new_path) {
        Ok(_) => Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            std::fs::rename(path, &new_path)
        }
        Err(error) => Err(error),
    };
    if let Err(error) = result {
        tracing::error!("rename failed: {error}");
        return Err(error);
    }
    tracing::info!("renamed: {} → {}", path.display(), new_path.display());
    Ok(Some(new_path))
}

#[cfg(windows)]
fn utf16z(value: &std::ffi::OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    value.encode_wide().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
fn utf16z_quote_path(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    let mut wide = Vec::with_capacity(path.as_os_str().encode_wide().count() + 3);
    wide.push('"' as u16);
    wide.extend(path.as_os_str().encode_wide());
    wide.push('"' as u16);
    wide.push(0);
    wide
}

#[cfg(windows)]
fn utf16z_select_path(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    let mut wide = Vec::with_capacity(path.as_os_str().encode_wide().count() + 11);
    wide.extend("/select,\"".encode_utf16());
    wide.extend(path.as_os_str().encode_wide());
    wide.push('"' as u16);
    wide.push(0);
    wide
}

#[cfg(windows)]
pub(crate) fn open_with_shell_execute(path: &Path) -> usize {
    use windows::{
        Win32::Foundation::HWND,
        Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
        core::PCWSTR,
    };

    let file = utf16z(std::ffi::OsStr::new("explorer.exe"));
    let params = if path.is_dir() {
        utf16z_quote_path(path)
    } else {
        utf16z_select_path(path)
    };

    // SAFETY:
    // String buffers remain alive for this call and are NUL terminated.
    // ShellExecuteW does not transfer ownership of the buffers.
    let result = unsafe {
        ShellExecuteW(
            Some(HWND(std::ptr::null_mut())),
            PCWSTR::null(),
            PCWSTR(file.as_ptr()),
            PCWSTR(params.as_ptr()),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };

    let result_code = result.0 as usize;
    if result_code <= 32 {
        tracing::error!(
            path = %path.display(),
            result = result_code,
            "open-in-explorer failed"
        );
    }
    result_code
}

#[cfg(windows)]
pub(crate) fn open_with_default_app(path: &Path) -> usize {
    use windows::{
        Win32::Foundation::HWND,
        Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
        core::PCWSTR,
    };

    let file = utf16z(path.as_os_str());

    // SAFETY:
    // The string buffer remains alive for this call and is NUL terminated.
    // ShellExecuteW does not transfer ownership of the buffer.
    let result = unsafe {
        ShellExecuteW(
            Some(HWND(std::ptr::null_mut())),
            PCWSTR::null(),
            PCWSTR(file.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };

    result.0 as usize
}

#[cfg(windows)]
pub(crate) fn copy_files_to_clipboard(
    paths: &[std::path::PathBuf],
) -> std::result::Result<(), String> {
    use clipboard_win::{Clipboard, Setter, formats};

    let strings: Vec<String> = paths
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    match Clipboard::new_attempts(10) {
        Ok(_clipboard) => match formats::FileList.write_clipboard(strings.as_slice()) {
            Ok(_) => {
                tracing::info!("copied {} file(s) to clipboard", paths.len());
                Ok(())
            }
            Err(error) => {
                tracing::error!("clipboard write failed: {:?}", error);
                Err(format!("write CF_HDROP clipboard: {error:?}"))
            }
        },
        Err(error) => {
            tracing::error!("clipboard open failed: {:?}", error);
            Err(format!("open file clipboard: {error:?}"))
        }
    }
}
