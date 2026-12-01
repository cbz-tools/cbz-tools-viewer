use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

const RENDER_IMAGE_CANCEL_CHECK_BYTES: usize = 8 * 1024 * 1024;

pub(super) enum RenderImageBuildError {
    Cancelled,
    Failed(anyhow::Error),
}

pub(super) fn gpui_frame(decoded: DecodedImage, delay_ms: u32) -> Result<Frame> {
    // GPUI RenderImage consumes straight-alpha BGRA bytes. RgbaImage is only
    // its four-channel storage container; the byte contract is already BGRA.
    let buffer = RgbaImage::from_raw(decoded.width, decoded.height, decoded.pixels.into_vec())
        .ok_or_else(|| anyhow::anyhow!("Invalid decoded image dimensions"))?;
    Ok(Frame::from_parts(
        buffer,
        0,
        0,
        Delay::from_numer_denom_ms(delay_ms, 1),
    ))
}

pub(super) fn render_image(frames: &[FrameData]) -> Result<Arc<RenderImage>> {
    render_image_borrowed(frames, SAFE_FALLBACK_MAX_TEXTURE_SIDE)
}

pub(super) fn render_image_borrowed(
    frames: &[FrameData],
    max_texture_side: u32,
) -> Result<Arc<RenderImage>> {
    if frames.iter().any(|frame| {
        !texture_dimensions_fit(max_texture_side, frame.image.width, frame.image.height)
    }) {
        anyhow::bail!("Decoded frame exceeds the active GPU texture dimension limit");
    }
    let images = frames
        .iter()
        .map(|frame| {
            let buffer = RgbaImage::from_raw(
                frame.image.width,
                frame.image.height,
                frame.image.pixels.as_slice().to_vec(),
            )
            .ok_or_else(|| anyhow::anyhow!("Invalid decoded image dimensions"))?;
            Ok(Frame::from_parts(
                buffer,
                0,
                0,
                Delay::from_numer_denom_ms(frame.delay_ms, 1),
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    if images.is_empty() {
        anyhow::bail!("No decoded frames");
    }
    Ok(Arc::new(RenderImage::new(images)))
}

pub(super) fn render_image_shared_cancellable(
    frames: Arc<Vec<FrameData>>,
    max_texture_side: u32,
    cancel: &AtomicBool,
) -> std::result::Result<Arc<RenderImage>, RenderImageBuildError> {
    if cancel.load(Ordering::Acquire) {
        return Err(RenderImageBuildError::Cancelled);
    }
    match Arc::try_unwrap(frames) {
        Ok(frames) => render_image_owned_cancellable(frames, max_texture_side, cancel),
        Err(shared) => render_image_borrowed_cancellable(shared.as_ref(), max_texture_side, cancel),
    }
}

fn render_image_owned_cancellable(
    frames: Vec<FrameData>,
    max_texture_side: u32,
    cancel: &AtomicBool,
) -> std::result::Result<Arc<RenderImage>, RenderImageBuildError> {
    if frames.iter().any(|frame| {
        !texture_dimensions_fit(max_texture_side, frame.image.width, frame.image.height)
    }) {
        return Err(RenderImageBuildError::Failed(anyhow::anyhow!(
            "Decoded frame exceeds the active GPU texture dimension limit"
        )));
    }
    if frames.iter().any(|frame| !frame.image.pixels.is_unique()) {
        return render_image_borrowed_cancellable(&frames, max_texture_side, cancel);
    }
    let mut images = Vec::new();
    images
        .try_reserve_exact(frames.len())
        .map_err(|error| RenderImageBuildError::Failed(anyhow::anyhow!(error)))?;
    for frame in frames {
        if cancel.load(Ordering::Acquire) {
            return Err(RenderImageBuildError::Cancelled);
        }
        images
            .push(gpui_frame(frame.image, frame.delay_ms).map_err(RenderImageBuildError::Failed)?);
    }
    if images.is_empty() {
        return Err(RenderImageBuildError::Failed(anyhow::anyhow!(
            "No decoded frames"
        )));
    }
    if cancel.load(Ordering::Acquire) {
        return Err(RenderImageBuildError::Cancelled);
    }
    Ok(Arc::new(RenderImage::new(images)))
}

fn render_image_borrowed_cancellable(
    frames: &[FrameData],
    max_texture_side: u32,
    cancel: &AtomicBool,
) -> std::result::Result<Arc<RenderImage>, RenderImageBuildError> {
    if frames.iter().any(|frame| {
        !texture_dimensions_fit(max_texture_side, frame.image.width, frame.image.height)
    }) {
        return Err(RenderImageBuildError::Failed(anyhow::anyhow!(
            "Decoded frame exceeds the active GPU texture dimension limit"
        )));
    }
    let mut images = Vec::new();
    images
        .try_reserve_exact(frames.len())
        .map_err(|error| RenderImageBuildError::Failed(anyhow::anyhow!(error)))?;
    for frame in frames {
        let source = frame.image.pixels.as_slice();
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(source.len())
            .map_err(|error| RenderImageBuildError::Failed(anyhow::anyhow!(error)))?;
        for chunk in source.chunks(RENDER_IMAGE_CANCEL_CHECK_BYTES) {
            if cancel.load(Ordering::Acquire) {
                return Err(RenderImageBuildError::Cancelled);
            }
            pixels.extend_from_slice(chunk);
        }
        let buffer = RgbaImage::from_raw(frame.image.width, frame.image.height, pixels)
            .ok_or_else(|| {
                RenderImageBuildError::Failed(anyhow::anyhow!("Invalid decoded image dimensions"))
            })?;
        images.push(Frame::from_parts(
            buffer,
            0,
            0,
            Delay::from_numer_denom_ms(frame.delay_ms, 1),
        ));
    }
    if images.is_empty() {
        return Err(RenderImageBuildError::Failed(anyhow::anyhow!(
            "No decoded frames"
        )));
    }
    if cancel.load(Ordering::Acquire) {
        return Err(RenderImageBuildError::Cancelled);
    }
    Ok(Arc::new(RenderImage::new(images)))
}

pub(super) fn render_image_byte_cost(image: &RenderImage) -> usize {
    let mut total = 0usize;
    let mut frame_index = 0usize;
    while let Some(bytes) = image.as_bytes(frame_index) {
        total = total.saturating_add(bytes.len());
        frame_index = frame_index.saturating_add(1);
    }
    total
}
