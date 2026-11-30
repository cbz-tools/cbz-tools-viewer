use super::*;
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

pub(super) fn render_image_owned(
    frames: Vec<FrameData>,
    max_texture_side: u32,
) -> Result<Arc<RenderImage>> {
    if frames.iter().any(|frame| {
        !texture_dimensions_fit(max_texture_side, frame.image.width, frame.image.height)
    }) {
        anyhow::bail!("Decoded frame exceeds the active GPU texture dimension limit");
    }
    let images = frames
        .into_iter()
        .map(|frame| gpui_frame(frame.image, frame.delay_ms))
        .collect::<Result<Vec<_>>>()?;
    if images.is_empty() {
        anyhow::bail!("No decoded frames");
    }
    Ok(Arc::new(RenderImage::new(images)))
}

pub(super) fn render_image_shared(
    frames: Arc<Vec<FrameData>>,
    max_texture_side: u32,
) -> Result<Arc<RenderImage>> {
    match Arc::try_unwrap(frames) {
        Ok(frames) => render_image_owned(frames, max_texture_side),
        Err(shared) => render_image_borrowed(shared.as_ref(), max_texture_side),
    }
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
