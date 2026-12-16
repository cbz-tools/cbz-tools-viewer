/// Returns the first language from the operating system's preferred UI language list.
pub(crate) fn preferred_ui_language() -> Option<String> {
    #[cfg(windows)]
    {
        preferred_windows_ui_language()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[cfg(windows)]
fn preferred_windows_ui_language() -> Option<String> {
    use windows::Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME};
    use windows_core::PWSTR;

    let mut language_count = 0u32;
    let mut buffer_length = 0u32;
    // SAFETY: Windows accepts a null buffer on the sizing call and writes only the two lengths.
    unsafe {
        GetUserPreferredUILanguages(
            MUI_LANGUAGE_NAME,
            &mut language_count,
            None,
            &mut buffer_length,
        )
        .ok()?;
    }
    if language_count == 0 || buffer_length == 0 {
        return None;
    }

    let mut buffer = vec![0u16; buffer_length as usize];
    // SAFETY: The vector has the capacity reported by Windows and remains writable for this call.
    unsafe {
        GetUserPreferredUILanguages(
            MUI_LANGUAGE_NAME,
            &mut language_count,
            Some(PWSTR(buffer.as_mut_ptr())),
            &mut buffer_length,
        )
        .ok()?;
    }

    let first_language = buffer
        .get(..buffer_length as usize)?
        .split(|unit| *unit == 0)
        .find(|part| !part.is_empty())?;
    String::from_utf16(first_language).ok()
}
