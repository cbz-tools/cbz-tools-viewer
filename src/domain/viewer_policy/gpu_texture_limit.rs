//! Helpers for keeping decoded page images within the active renderer's limits.

/// Direct3D 11 devices accepted by GPUI start at feature level 10.1, whose
/// maximum 2D texture dimension is 8192. Use that guaranteed limit if querying
/// the current renderer temporarily fails.
pub(crate) const SAFE_FALLBACK_MAX_TEXTURE_SIDE: u32 = 8192;

pub(crate) fn resolve_max_texture_side(reported: Option<u32>) -> u32 {
    reported
        .filter(|side| *side > 0)
        .unwrap_or(SAFE_FALLBACK_MAX_TEXTURE_SIDE)
}

pub(crate) fn texture_dimensions_fit(max_side: u32, width: u32, height: u32) -> bool {
    width > 0 && height > 0 && width <= max_side && height <= max_side
}
