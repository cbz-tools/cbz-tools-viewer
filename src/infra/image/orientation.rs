use anyhow::{Context, Result};

use crate::domain::bgra8::Bgra8Pixels;
use crate::domain::{page::ImageFormatHint, page_map::PageImageFormat};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageOrientation {
    Normal,
    FlipHorizontal,
    Rotate180,
    FlipVertical,
    Transpose,
    Rotate90,
    Transverse,
    Rotate270,
}

impl ImageOrientation {
    pub fn from_exif_value(value: u16) -> Self {
        match value {
            2 => Self::FlipHorizontal,
            3 => Self::Rotate180,
            4 => Self::FlipVertical,
            5 => Self::Transpose,
            6 => Self::Rotate90,
            7 => Self::Transverse,
            8 => Self::Rotate270,
            _ => Self::Normal,
        }
    }

    fn swaps_dimensions(self) -> bool {
        matches!(
            self,
            Self::Transpose | Self::Rotate90 | Self::Transverse | Self::Rotate270
        )
    }
}

pub fn logical_dimensions(width: u32, height: u32, orientation: ImageOrientation) -> (u32, u32) {
    if orientation.swaps_dimensions() {
        (height, width)
    } else {
        (width, height)
    }
}

pub fn normalize_bgra(
    width: u32,
    height: u32,
    mut pixels: Bgra8Pixels,
    orientation: ImageOrientation,
) -> Result<(u32, u32, Bgra8Pixels)> {
    let expected_len = usize::try_from(width)
        .ok()
        .and_then(|width| {
            usize::try_from(height)
                .ok()?
                .checked_mul(width)?
                .checked_mul(4)
        })
        .context("BGRA image dimensions overflow")?;
    if pixels.len() != expected_len {
        anyhow::bail!(
            "BGRA pixel buffer length mismatch: dimensions={width}x{height} pixels={}",
            pixels.len()
        );
    }

    if orientation == ImageOrientation::Normal {
        return Ok((width, height, pixels));
    }
    if width == 0 || height == 0 {
        return Ok((width, height, pixels));
    }

    let (dst_width, dst_height) = logical_dimensions(width, height, orientation);
    let dst_len = usize::try_from(dst_width)
        .ok()
        .and_then(|width| {
            usize::try_from(dst_height)
                .ok()?
                .checked_mul(width)?
                .checked_mul(4)
        })
        .context("oriented BGRA dimensions overflow")?;
    let width = usize::try_from(width).context("BGRA width exceeds usize")?;
    let height = usize::try_from(height).context("BGRA height exceeds usize")?;
    let dst_width = usize::try_from(dst_width).context("oriented BGRA width exceeds usize")?;
    let dst_height = usize::try_from(dst_height).context("oriented BGRA height exceeds usize")?;
    let output_width = u32::try_from(dst_width).context("oriented BGRA width exceeds u32")?;
    let output_height = u32::try_from(dst_height).context("oriented BGRA height exceeds u32")?;

    let normalized = match orientation {
        ImageOrientation::FlipHorizontal => {
            let row_bytes = width
                .checked_mul(4)
                .context("BGRA row byte length overflow")?;
            flip_horizontal(pixels.as_mut_slice(), width, row_bytes);
            pixels
        }
        ImageOrientation::Rotate180 => {
            reverse_pixels(pixels.as_mut_slice());
            pixels
        }
        ImageOrientation::FlipVertical => {
            let row_bytes = width
                .checked_mul(4)
                .context("BGRA row byte length overflow")?;
            flip_vertical(pixels.as_mut_slice(), height, row_bytes);
            pixels
        }
        ImageOrientation::Transpose
        | ImageOrientation::Rotate90
        | ImageOrientation::Transverse
        | ImageOrientation::Rotate270 => {
            let mut normalized = vec![0u8; dst_len];
            transpose_tiled(
                pixels.as_slice(),
                &mut normalized,
                width,
                height,
                dst_width,
                dst_height,
                orientation,
            );
            Bgra8Pixels::from_bgra(normalized).map_err(anyhow::Error::msg)?
        }
        ImageOrientation::Normal => unreachable!("Normal orientation returns above"),
    };

    Ok((output_width, output_height, normalized))
}

fn flip_horizontal(pixels: &mut [u8], width: usize, row_bytes: usize) {
    for row in pixels.chunks_exact_mut(row_bytes) {
        for left in 0..width / 2 {
            swap_bgra_pixels(row, left, width - 1 - left);
        }
    }
}

fn reverse_pixels(pixels: &mut [u8]) {
    let pixel_count = pixels.len() / 4;
    for left in 0..pixel_count / 2 {
        swap_bgra_pixels(pixels, left, pixel_count - 1 - left);
    }
}

fn flip_vertical(pixels: &mut [u8], height: usize, row_bytes: usize) {
    for top_row in 0..height / 2 {
        let top_start = top_row * row_bytes;
        let bottom_start = (height - 1 - top_row) * row_bytes;
        let (before_bottom, bottom_and_rest) = pixels.split_at_mut(bottom_start);
        before_bottom[top_start..top_start + row_bytes]
            .swap_with_slice(&mut bottom_and_rest[..row_bytes]);
    }
}

fn swap_bgra_pixels(pixels: &mut [u8], left_pixel: usize, right_pixel: usize) {
    let left_start = left_pixel * 4;
    let right_start = right_pixel * 4;
    let (before_right, right_and_rest) = pixels.split_at_mut(right_start);
    let left = &mut before_right[left_start..left_start + 4];
    let right = &mut right_and_rest[..4];
    let temporary = [left[0], left[1], left[2], left[3]];
    left.copy_from_slice(right);
    right.copy_from_slice(&temporary);
}

fn transpose_tiled(
    source: &[u8],
    destination: &mut [u8],
    width: usize,
    height: usize,
    dst_width: usize,
    dst_height: usize,
    orientation: ImageOrientation,
) {
    const TILE_SIZE: usize = 32;
    let flip_source_x = matches!(
        orientation,
        ImageOrientation::Transverse | ImageOrientation::Rotate270
    );
    let flip_source_y = matches!(
        orientation,
        ImageOrientation::Rotate90 | ImageOrientation::Transverse
    );

    for tile_y in (0..dst_height).step_by(TILE_SIZE) {
        let tile_y_end = tile_y.saturating_add(TILE_SIZE).min(dst_height);
        for tile_x in (0..dst_width).step_by(TILE_SIZE) {
            let tile_x_end = tile_x.saturating_add(TILE_SIZE).min(dst_width);
            for y in tile_y..tile_y_end {
                let destination_row = y * dst_width * 4;
                for x in tile_x..tile_x_end {
                    let source_x = if flip_source_x { width - 1 - y } else { y };
                    let source_y = if flip_source_y { height - 1 - x } else { x };
                    let source_offset = (source_y * width + source_x) * 4;
                    let destination_offset = destination_row + x * 4;
                    destination[destination_offset..destination_offset + 4]
                        .copy_from_slice(&source[source_offset..source_offset + 4]);
                }
            }
        }
    }
}

pub fn for_page_format(data: &[u8], format: PageImageFormat) -> ImageOrientation {
    match format {
        PageImageFormat::Jpeg => jpeg(data),
        PageImageFormat::Png => png(data),
        PageImageFormat::WebP => webp(data),
        PageImageFormat::Tiff => tiff(data),
        PageImageFormat::Avif
        | PageImageFormat::Bmp
        | PageImageFormat::Gif
        | PageImageFormat::Jxl => ImageOrientation::Normal,
    }
}

pub fn for_image_hint(data: &[u8], format: ImageFormatHint) -> ImageOrientation {
    match format {
        ImageFormatHint::Jpeg => jpeg(data),
        ImageFormatHint::Png => png(data),
        ImageFormatHint::WebP => webp(data),
        ImageFormatHint::Avif | ImageFormatHint::Gif | ImageFormatHint::Jxl => {
            ImageOrientation::Normal
        }
        ImageFormatHint::Unknown => tiff(data),
    }
}

pub fn jpeg(data: &[u8]) -> ImageOrientation {
    let mut pos = 2usize;
    if data.len() < pos || data.get(..2) != Some(&[0xFF, 0xD8]) {
        return ImageOrientation::Normal;
    }
    while pos < data.len() {
        if data[pos] != 0xFF {
            return ImageOrientation::Normal;
        }
        while pos < data.len() && data[pos] == 0xFF {
            pos += 1;
        }
        let Some(&marker) = data.get(pos) else {
            return ImageOrientation::Normal;
        };
        pos += 1;
        if marker == 0xDA || marker == 0xD9 {
            return ImageOrientation::Normal;
        }
        if marker == 0xD8 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            continue;
        }
        let Some(length_bytes) = data.get(pos..pos + 2) else {
            return ImageOrientation::Normal;
        };
        let segment_len = u16::from_be_bytes([length_bytes[0], length_bytes[1]]) as usize;
        if segment_len < 2 {
            return ImageOrientation::Normal;
        }
        let payload_start = pos + 2;
        let payload_len = segment_len - 2;
        let Some(payload) = data.get(payload_start..payload_start + payload_len) else {
            return ImageOrientation::Normal;
        };
        if marker == 0xE1
            && let Some(orientation) = exif_orientation(payload)
        {
            return orientation;
        }
        pos = payload_start + payload_len;
    }
    ImageOrientation::Normal
}

pub fn png(data: &[u8]) -> ImageOrientation {
    const SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if data.get(..8) != Some(SIGNATURE) {
        return ImageOrientation::Normal;
    }
    let mut pos = 8usize;
    while let Some(header) = data.get(pos..pos + 8) {
        let length = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
        let payload_start = pos + 8;
        let Some(payload) = data.get(payload_start..payload_start + length) else {
            return ImageOrientation::Normal;
        };
        let chunk_type = &header[4..8];
        if chunk_type == b"eXIf"
            && let Some(orientation) = tiff_orientation(payload)
        {
            return orientation;
        }
        if chunk_type == b"IDAT" || chunk_type == b"IEND" {
            break;
        }
        let Some(next) = payload_start
            .checked_add(length)
            .and_then(|end| end.checked_add(4))
        else {
            return ImageOrientation::Normal;
        };
        pos = next;
    }
    ImageOrientation::Normal
}

pub fn webp(data: &[u8]) -> ImageOrientation {
    if data.len() < 12 || &data[..4] != b"RIFF" || &data[8..12] != b"WEBP" {
        return ImageOrientation::Normal;
    }
    let mut pos = 12usize;
    while let Some(header) = data.get(pos..pos + 8) {
        let length = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
        let payload_start = pos + 8;
        let Some(payload) = data.get(payload_start..payload_start + length) else {
            return ImageOrientation::Normal;
        };
        if &header[..4] == b"EXIF"
            && let Some(orientation) = exif_orientation(payload)
        {
            return orientation;
        }
        let Some(next) = payload_start
            .checked_add(length)
            .and_then(|end| end.checked_add(length & 1))
        else {
            return ImageOrientation::Normal;
        };
        pos = next;
    }
    ImageOrientation::Normal
}

pub fn tiff(data: &[u8]) -> ImageOrientation {
    exif_orientation(data).unwrap_or(ImageOrientation::Normal)
}

fn exif_orientation(payload: &[u8]) -> Option<ImageOrientation> {
    let tiff = payload.strip_prefix(b"Exif\0\0").unwrap_or(payload);
    tiff_orientation(tiff)
}

pub fn jpeg_app1(data: &[u8]) -> ImageOrientation {
    exif_orientation(data).unwrap_or(ImageOrientation::Normal)
}

fn tiff_orientation(data: &[u8]) -> Option<ImageOrientation> {
    let little_endian = match data.get(..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let read_u16 = |offset: usize| -> Option<u16> {
        let bytes = data.get(offset..offset + 2)?;
        Some(if little_endian {
            u16::from_le_bytes([bytes[0], bytes[1]])
        } else {
            u16::from_be_bytes([bytes[0], bytes[1]])
        })
    };
    let read_u32 = |offset: usize| -> Option<u32> {
        let bytes = data.get(offset..offset + 4)?;
        Some(if little_endian {
            u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
        } else {
            u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
        })
    };

    if read_u16(2)? != 42 {
        return None;
    }
    let ifd_offset = usize::try_from(read_u32(4)?).ok()?;
    let entry_count = usize::from(read_u16(ifd_offset)?);
    let entries_end = ifd_offset
        .checked_add(2)?
        .checked_add(entry_count.checked_mul(12)?)?;
    if entries_end > data.len() {
        return None;
    }
    for index in 0..entry_count {
        let entry = ifd_offset
            .checked_add(2)?
            .checked_add(index.checked_mul(12)?)?;
        if read_u16(entry)? != 0x0112 {
            continue;
        }
        let value_type = read_u16(entry + 2)?;
        let count = read_u32(entry + 4)?;
        if value_type != 3 || count != 1 {
            return None;
        }
        return Some(ImageOrientation::from_exif_value(read_u16(entry + 8)?));
    }
    None
}
