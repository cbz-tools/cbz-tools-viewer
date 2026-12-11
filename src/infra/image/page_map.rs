use std::io::Cursor;

use anyhow::{Context, Result};
use image::{ImageFormat, ImageReader};
use webp_anim::{InspectLimits, WebpKind, inspect};

use crate::domain::page_map::PageImageFormat;
use crate::infra::image::decode::GifAnimFrameSource;
use crate::infra::image::orientation::{
    ImageOrientation, for_page_format, jpeg as jpeg_orientation, jpeg_app1, logical_dimensions,
    tiff as tiff_orientation, webp as webp_orientation,
};

/// Incremental JPEG XL header reader used by Page Map FAST. It stops at
/// `BasicInfo`, before requesting frame output or allocating image pixels.
pub struct JxlMetadataProbe {
    decoder: jxl::api::JxlDecoder,
    pending: Vec<u8>,
    received: usize,
    signature_checked: bool,
    complete: bool,
}

impl JxlMetadataProbe {
    pub fn new() -> Self {
        Self {
            decoder: jxl::api::JxlDecoder::new(jxl::api::JxlDecoderOptions::default()),
            pending: Vec::new(),
            received: 0,
            signature_checked: false,
            complete: false,
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Result<MetadataProbeResult> {
        if self.complete {
            anyhow::bail!("JPEG XL metadata probe is already complete");
        }
        self.received = self
            .received
            .checked_add(bytes.len())
            .context("JPEG XL metadata input length overflow")?;
        self.pending.extend_from_slice(bytes);

        if !self.signature_checked {
            match jxl::api::check_signature(&self.pending) {
                jxl::api::JxlSignature::NeedMoreInput { .. } => {
                    return Ok(MetadataProbeResult::NeedMore);
                }
                jxl::api::JxlSignature::None => return Ok(MetadataProbeResult::Invalid),
                jxl::api::JxlSignature::Codestream | jxl::api::JxlSignature::Container => {
                    self.signature_checked = true;
                }
            }
        }

        let process = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut input = self.pending.as_slice();
            let event = self.decoder.process(&mut input, None, None);
            (event, input.len())
        }));
        let (event, remaining) = match process {
            Ok(process) => process,
            Err(_) => return Ok(MetadataProbeResult::Invalid),
        };
        let event = match event {
            Ok(event) => event,
            Err(_) => return Ok(MetadataProbeResult::Invalid),
        };
        let consumed = self.pending.len().saturating_sub(remaining);
        self.pending.drain(..consumed);

        match event {
            jxl::api::Event::NeedMoreInput { .. } => Ok(MetadataProbeResult::NeedMore),
            jxl::api::Event::BasicInfo => {
                self.complete = true;
                let info = self
                    .decoder
                    .basic_info()
                    .context("JPEG XL basic info missing")?;
                if info.animation.is_some() {
                    return Ok(MetadataProbeResult::Invalid);
                }
                let (Ok(width), Ok(height)) =
                    (u32::try_from(info.size.0), u32::try_from(info.size.1))
                else {
                    return Ok(MetadataProbeResult::Invalid);
                };
                if width == 0 || height == 0 {
                    return Ok(MetadataProbeResult::Invalid);
                }
                Ok(MetadataProbeResult::Done {
                    format: PageImageFormat::Jxl,
                    width,
                    height,
                    bytes_touched: self.received.saturating_sub(self.pending.len()),
                })
            }
            _ => Ok(MetadataProbeResult::Invalid),
        }
    }
}

pub fn probe_jxl_metadata(data: &[u8]) -> MetadataProbeResult {
    if !matches!(
        jxl::api::check_signature(data),
        jxl::api::JxlSignature::Codestream | jxl::api::JxlSignature::Container
    ) {
        return MetadataProbeResult::Invalid;
    }
    let parsed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut decoder = jxl::api::JxlDecoder::new(jxl::api::JxlDecoderOptions::default());
        let mut input = data;
        let event = decoder.process(&mut input, None, None);
        (decoder, event, input.len())
    }));
    let (decoder, remaining) = match parsed {
        Ok((decoder, Ok(jxl::api::Event::BasicInfo), remaining)) => (decoder, remaining),
        Ok((_, Ok(jxl::api::Event::NeedMoreInput { .. }), _)) => {
            return MetadataProbeResult::NeedMore;
        }
        _ => return MetadataProbeResult::Invalid,
    };
    let Some(info) = decoder.basic_info() else {
        return MetadataProbeResult::Invalid;
    };
    if info.animation.is_some() {
        return MetadataProbeResult::Invalid;
    }
    let (Ok(width), Ok(height)) = (u32::try_from(info.size.0), u32::try_from(info.size.1)) else {
        return MetadataProbeResult::Invalid;
    };
    if width == 0 || height == 0 {
        return MetadataProbeResult::Invalid;
    }
    MetadataProbeResult::Done {
        format: PageImageFormat::Jxl,
        width,
        height,
        bytes_touched: data.len().saturating_sub(remaining),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MetadataProbeResult {
    NeedMore,
    Invalid,
    Done {
        format: PageImageFormat,
        width: u32,
        height: u32,
        bytes_touched: usize,
    },
}

pub struct JpegMetadataProbe {
    state: JpegProbeState,
    pos: usize,
    physical_width: Option<u32>,
    physical_height: Option<u32>,
    orientation: ImageOrientation,
    app1_payload: Vec<u8>,
}

impl JpegMetadataProbe {
    pub fn new() -> Self {
        Self {
            state: JpegProbeState::Start,
            pos: 0,
            physical_width: None,
            physical_height: None,
            orientation: ImageOrientation::Normal,
            app1_payload: Vec::new(),
        }
    }

    pub fn feed(&mut self, data: &[u8]) -> Result<MetadataProbeResult> {
        loop {
            match self.state {
                JpegProbeState::Start => {
                    if data.len() < 2 {
                        return Ok(MetadataProbeResult::NeedMore);
                    }
                    if data[0] != 0xFF || data[1] != 0xD8 {
                        return Ok(MetadataProbeResult::Invalid);
                    }
                    self.pos = 2;
                    self.state = JpegProbeState::Scan;
                }
                JpegProbeState::Scan => {
                    if self.pos >= data.len() {
                        return Ok(MetadataProbeResult::NeedMore);
                    }
                    if data[self.pos] != 0xFF {
                        return Ok(MetadataProbeResult::Invalid);
                    }
                    while self.pos < data.len() && data[self.pos] == 0xFF {
                        self.pos += 1;
                    }
                    if self.pos >= data.len() {
                        self.state = JpegProbeState::MarkerCode;
                        return Ok(MetadataProbeResult::NeedMore);
                    }
                    self.state = JpegProbeState::MarkerCode;
                }
                JpegProbeState::MarkerCode => {
                    if self.pos >= data.len() {
                        return Ok(MetadataProbeResult::NeedMore);
                    }
                    while self.pos < data.len() && data[self.pos] == 0xFF {
                        self.pos += 1;
                    }
                    if self.pos >= data.len() {
                        self.state = JpegProbeState::MarkerCode;
                        return Ok(MetadataProbeResult::NeedMore);
                    }
                    let marker = data[self.pos];
                    self.pos += 1;
                    if marker == 0xD8 {
                        self.state = JpegProbeState::Scan;
                        continue;
                    }
                    if marker == 0xDA {
                        let (Some(width), Some(height)) =
                            (self.physical_width, self.physical_height)
                        else {
                            return Ok(MetadataProbeResult::Invalid);
                        };
                        let (width, height) = logical_dimensions(width, height, self.orientation);
                        return Ok(MetadataProbeResult::Done {
                            format: PageImageFormat::Jpeg,
                            width,
                            height,
                            bytes_touched: self.pos,
                        });
                    }
                    if marker == 0xD9 {
                        return Ok(MetadataProbeResult::Invalid);
                    }
                    if is_jpeg_standalone_marker(marker) {
                        self.state = JpegProbeState::Scan;
                        continue;
                    }
                    self.state = JpegProbeState::NeedSegmentLength {
                        marker,
                        len_bytes: [0; 2],
                        len_read: 0,
                    };
                }
                JpegProbeState::NeedSegmentLength {
                    marker,
                    mut len_bytes,
                    mut len_read,
                } => {
                    while len_read < 2 && self.pos < data.len() {
                        len_bytes[len_read] = data[self.pos];
                        self.pos += 1;
                        len_read += 1;
                    }
                    if len_read < 2 {
                        self.state = JpegProbeState::NeedSegmentLength {
                            marker,
                            len_bytes,
                            len_read,
                        };
                        return Ok(MetadataProbeResult::NeedMore);
                    }
                    let seg_len = u16::from_be_bytes(len_bytes) as usize;
                    if seg_len < 2 {
                        return Ok(MetadataProbeResult::Invalid);
                    }
                    let payload = seg_len - 2;
                    if is_jpeg_sof_marker(marker) {
                        if payload < 6 {
                            return Ok(MetadataProbeResult::Invalid);
                        }
                        self.state = JpegProbeState::SofData { remaining: payload };
                    } else if marker == 0xE1 {
                        self.state = JpegProbeState::App1Data { remaining: payload };
                    } else {
                        self.state = JpegProbeState::SkipSegment { remaining: payload };
                    }
                }
                JpegProbeState::SkipSegment { mut remaining } => {
                    if remaining == 0 {
                        self.state = JpegProbeState::Scan;
                        continue;
                    }
                    let available = data.len().saturating_sub(self.pos);
                    if available == 0 {
                        self.state = JpegProbeState::SkipSegment { remaining };
                        return Ok(MetadataProbeResult::NeedMore);
                    }
                    let take = remaining.min(available);
                    self.pos += take;
                    remaining -= take;
                    if remaining == 0 {
                        self.state = JpegProbeState::Scan;
                    } else {
                        self.state = JpegProbeState::SkipSegment { remaining };
                        return Ok(MetadataProbeResult::NeedMore);
                    }
                }
                JpegProbeState::SofData { remaining } => {
                    if remaining < 6 {
                        return Ok(MetadataProbeResult::Invalid);
                    }
                    if data.len().saturating_sub(self.pos) < 6 {
                        self.state = JpegProbeState::SofData { remaining };
                        return Ok(MetadataProbeResult::NeedMore);
                    }
                    let _precision = data[self.pos];
                    let height =
                        u16::from_be_bytes([data[self.pos + 1], data[self.pos + 2]]) as u32;
                    let width = u16::from_be_bytes([data[self.pos + 3], data[self.pos + 4]]) as u32;
                    if width == 0 || height == 0 {
                        return Ok(MetadataProbeResult::Invalid);
                    }
                    self.pos += 6;
                    self.physical_width = Some(width);
                    self.physical_height = Some(height);
                    self.state = JpegProbeState::SkipSegment {
                        remaining: remaining - 6,
                    };
                }
                JpegProbeState::App1Data { mut remaining } => {
                    let available = data.len().saturating_sub(self.pos);
                    if available == 0 {
                        self.state = JpegProbeState::App1Data { remaining };
                        return Ok(MetadataProbeResult::NeedMore);
                    }
                    let take = remaining.min(available);
                    self.app1_payload
                        .extend_from_slice(&data[self.pos..self.pos + take]);
                    self.pos += take;
                    remaining -= take;
                    if remaining != 0 {
                        self.state = JpegProbeState::App1Data { remaining };
                        return Ok(MetadataProbeResult::NeedMore);
                    }
                    if self.orientation == ImageOrientation::Normal {
                        self.orientation = jpeg_app1(&self.app1_payload);
                    }
                    self.app1_payload.clear();
                    self.state = JpegProbeState::Scan;
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum JpegProbeState {
    Start,
    Scan,
    MarkerCode,
    NeedSegmentLength {
        marker: u8,
        len_bytes: [u8; 2],
        len_read: usize,
    },
    SkipSegment {
        remaining: usize,
    },
    SofData {
        remaining: usize,
    },
    App1Data {
        remaining: usize,
    },
}

pub fn probe_png_metadata(data: &[u8]) -> Result<MetadataProbeResult> {
    const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if data.len() < 8 {
        return Ok(MetadataProbeResult::NeedMore);
    }
    if &data[0..8] != PNG_SIGNATURE {
        return Ok(MetadataProbeResult::Invalid);
    }
    let mut pos = 8usize;
    let mut dimensions = None;
    let mut orientation = ImageOrientation::Normal;
    loop {
        let Some(header) = data.get(pos..pos + 8) else {
            return Ok(MetadataProbeResult::NeedMore);
        };
        let length = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
        let payload_start = pos + 8;
        let chunk_type = &header[4..8];
        if chunk_type == b"IDAT" {
            let Some((width, height)) = dimensions else {
                return Ok(MetadataProbeResult::Invalid);
            };
            let (width, height) = logical_dimensions(width, height, orientation);
            return Ok(MetadataProbeResult::Done {
                format: PageImageFormat::Png,
                width,
                height,
                bytes_touched: pos,
            });
        }
        let Some(payload) = data.get(payload_start..payload_start + length) else {
            return Ok(MetadataProbeResult::NeedMore);
        };
        if chunk_type == b"IHDR" {
            if length != 13 || dimensions.is_some() {
                return Ok(MetadataProbeResult::Invalid);
            }
            let width = u32::from_be_bytes(payload[0..4].try_into().expect("IHDR width"));
            let height = u32::from_be_bytes(payload[4..8].try_into().expect("IHDR height"));
            if width == 0 || height == 0 {
                return Ok(MetadataProbeResult::Invalid);
            }
            dimensions = Some((width, height));
        } else if chunk_type == b"eXIf" {
            let parsed = tiff_orientation(payload);
            if parsed != ImageOrientation::Normal {
                orientation = parsed;
            }
        } else if chunk_type == b"IEND" {
            return Ok(MetadataProbeResult::Invalid);
        }
        let Some(next) = payload_start
            .checked_add(length)
            .and_then(|end| end.checked_add(4))
        else {
            return Ok(MetadataProbeResult::Invalid);
        };
        pos = next;
    }
}

pub fn probe_webp_metadata(data: &[u8]) -> MetadataProbeResult {
    if data.len() < 12 {
        return MetadataProbeResult::NeedMore;
    }
    if &data[..4] != b"RIFF" || &data[8..12] != b"WEBP" {
        return MetadataProbeResult::Invalid;
    }
    let riff_size = u32::from_le_bytes([data[4], data[5], data[6], data[7]]) as usize;
    let Some(riff_end) = riff_size.checked_add(8).filter(|end| *end >= 12) else {
        return MetadataProbeResult::Invalid;
    };
    let Some(header) = data.get(12..20) else {
        return MetadataProbeResult::NeedMore;
    };
    let chunk_length = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
    let payload_start = 20usize;
    let Some(payload_end) = payload_start.checked_add(chunk_length) else {
        return MetadataProbeResult::Invalid;
    };
    let Some(chunk_end) = payload_end.checked_add(chunk_length & 1) else {
        return MetadataProbeResult::Invalid;
    };
    if chunk_end > riff_end {
        return MetadataProbeResult::Invalid;
    }

    match &header[..4] {
        b"VP8 " => {
            if chunk_length < 10 {
                return MetadataProbeResult::Invalid;
            }
            let Some(payload) = data.get(payload_start..payload_start + 10) else {
                return MetadataProbeResult::NeedMore;
            };
            if payload[0] & 1 != 0 || payload[3..6] != [0x9d, 0x01, 0x2a] {
                return MetadataProbeResult::Invalid;
            }
            let width = u16::from_le_bytes([payload[6], payload[7]]) as u32 & 0x3fff;
            let height = u16::from_le_bytes([payload[8], payload[9]]) as u32 & 0x3fff;
            if width == 0 || height == 0 {
                return MetadataProbeResult::Invalid;
            }
            MetadataProbeResult::Done {
                format: PageImageFormat::WebP,
                width,
                height,
                bytes_touched: payload_start + 10,
            }
        }
        b"VP8L" => {
            if chunk_length < 5 {
                return MetadataProbeResult::Invalid;
            }
            let Some(payload) = data.get(payload_start..payload_start + 5) else {
                return MetadataProbeResult::NeedMore;
            };
            if payload[0] != 0x2f {
                return MetadataProbeResult::Invalid;
            }
            let bits = u32::from_le_bytes([payload[1], payload[2], payload[3], payload[4]]);
            if bits >> 29 != 0 {
                return MetadataProbeResult::Invalid;
            }
            MetadataProbeResult::Done {
                format: PageImageFormat::WebP,
                width: (bits & 0x3fff) + 1,
                height: ((bits >> 14) & 0x3fff) + 1,
                bytes_touched: payload_start + 5,
            }
        }
        b"VP8X" => {
            if chunk_length != 10 {
                return MetadataProbeResult::Invalid;
            }
            let Some(payload) = data.get(payload_start..payload_end) else {
                return MetadataProbeResult::NeedMore;
            };
            let flags = payload[0];
            if flags & 0xc1 != 0 {
                return MetadataProbeResult::Invalid;
            }
            let width = 1
                + u32::from(payload[4])
                + (u32::from(payload[5]) << 8)
                + (u32::from(payload[6]) << 16);
            let height = 1
                + u32::from(payload[7])
                + (u32::from(payload[8]) << 8)
                + (u32::from(payload[9]) << 16);
            if flags & 0x08 == 0 {
                return MetadataProbeResult::Done {
                    format: PageImageFormat::WebP,
                    width,
                    height,
                    bytes_touched: payload_end,
                };
            }
            probe_webp_exif(data, chunk_end, riff_end, width, height)
        }
        _ => MetadataProbeResult::Invalid,
    }
}

fn probe_webp_exif(
    data: &[u8],
    mut pos: usize,
    riff_end: usize,
    width: u32,
    height: u32,
) -> MetadataProbeResult {
    loop {
        if pos == riff_end {
            let (width, height) = logical_dimensions(width, height, ImageOrientation::Normal);
            return MetadataProbeResult::Done {
                format: PageImageFormat::WebP,
                width,
                height,
                bytes_touched: pos,
            };
        }
        let Some(header_end) = pos.checked_add(8).filter(|end| *end <= riff_end) else {
            return MetadataProbeResult::Invalid;
        };
        let Some(header) = data.get(pos..header_end) else {
            return MetadataProbeResult::NeedMore;
        };
        let chunk_length =
            u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
        let payload_start = header_end;
        let Some(payload_end) = payload_start.checked_add(chunk_length) else {
            return MetadataProbeResult::Invalid;
        };
        let Some(chunk_end) = payload_end.checked_add(chunk_length & 1) else {
            return MetadataProbeResult::Invalid;
        };
        if chunk_end > riff_end {
            return MetadataProbeResult::Invalid;
        }
        if &header[..4] == b"EXIF" {
            if data.get(payload_start..payload_end).is_none() {
                return MetadataProbeResult::NeedMore;
            }
            let orientation = webp_orientation(&data[..payload_end]);
            let (width, height) = logical_dimensions(width, height, orientation);
            return MetadataProbeResult::Done {
                format: PageImageFormat::WebP,
                width,
                height,
                bytes_touched: payload_end,
            };
        }
        if data.get(pos..chunk_end).is_none() {
            return MetadataProbeResult::NeedMore;
        }
        pos = chunk_end;
    }
}

pub fn read_jpeg_metadata(data: &[u8]) -> Result<(PageImageFormat, u32, u32)> {
    let header =
        turbojpeg::read_header(data).map_err(|e| anyhow::anyhow!("TurboJPEG header: {e}"))?;
    let width = u32::try_from(header.width).context("JPEG width exceeds u32")?;
    let height = u32::try_from(header.height).context("JPEG height exceeds u32")?;
    if width == 0 || height == 0 {
        anyhow::bail!("invalid JPEG dimensions");
    }
    let (width, height) = logical_dimensions(width, height, jpeg_orientation(data));
    Ok((PageImageFormat::Jpeg, width, height))
}

pub fn read_image_metadata(data: &[u8]) -> Result<Option<(PageImageFormat, u32, u32)>> {
    if is_webp_signature(data) {
        let kind = inspect(data, InspectLimits::for_trusted_input()).context("WebP metadata")?;
        let canvas = match kind {
            WebpKind::Static(info) => info.canvas,
            WebpKind::Animated(info) => info.canvas,
        };
        let (width, height) =
            logical_dimensions(canvas.width, canvas.height, webp_orientation(data));
        return Ok(Some((PageImageFormat::WebP, width, height)));
    }

    if is_gif_signature(data) {
        let source = GifAnimFrameSource::new(data).context("GIF metadata")?;
        let (width, height) = source.canvas();
        return Ok(Some((PageImageFormat::Gif, width, height)));
    }

    if matches!(
        jxl::api::check_signature(data),
        jxl::api::JxlSignature::Codestream | jxl::api::JxlSignature::Container
    ) {
        return match probe_jxl_metadata(data) {
            MetadataProbeResult::Done {
                format,
                width,
                height,
                ..
            } => Ok(Some((format, width, height))),
            MetadataProbeResult::NeedMore | MetadataProbeResult::Invalid => {
                anyhow::bail!("JPEG XL basic image information is incomplete or invalid")
            }
        };
    }

    let reader = ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .context("image guess format")?;
    let Some(format) = reader.format() else {
        return Ok(None);
    };
    let format = match image_format_to_page_image_format(format) {
        Some(format) => format,
        None => return Ok(None),
    };
    if format == PageImageFormat::Jpeg {
        return Ok(Some(read_jpeg_metadata(data)?));
    }
    let (width, height) = reader.into_dimensions().context("image dimensions")?;
    let (width, height) = logical_dimensions(width, height, for_page_format(data, format));
    Ok(Some((format, width, height)))
}

fn is_webp_signature(data: &[u8]) -> bool {
    data.len() >= 12 && &data[..4] == b"RIFF" && &data[8..12] == b"WEBP"
}

fn is_gif_signature(data: &[u8]) -> bool {
    data.len() >= 6 && (&data[..6] == b"GIF87a" || &data[..6] == b"GIF89a")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LightweightImageMetadataOutcome {
    Ready {
        format: PageImageFormat,
        width: u32,
        height: u32,
    },
    FallbackRequired,
    Unsupported,
}

pub fn read_image_metadata_lightweight_first(
    data: &[u8],
    hint: Option<PageImageFormat>,
) -> LightweightImageMetadataOutcome {
    match hint {
        Some(PageImageFormat::Jpeg) => match read_jpeg_metadata(data) {
            Ok((format, width, height)) => LightweightImageMetadataOutcome::Ready {
                format,
                width,
                height,
            },
            Err(_) => LightweightImageMetadataOutcome::FallbackRequired,
        },
        Some(PageImageFormat::Png) => match probe_png_metadata(data) {
            Ok(MetadataProbeResult::Done {
                format,
                width,
                height,
                ..
            }) => LightweightImageMetadataOutcome::Ready {
                format,
                width,
                height,
            },
            Ok(MetadataProbeResult::NeedMore) | Ok(MetadataProbeResult::Invalid) => {
                LightweightImageMetadataOutcome::FallbackRequired
            }
            Err(_) => LightweightImageMetadataOutcome::FallbackRequired,
        },
        Some(PageImageFormat::WebP) => match probe_webp_metadata(data) {
            MetadataProbeResult::Done {
                format,
                width,
                height,
                ..
            } => LightweightImageMetadataOutcome::Ready {
                format,
                width,
                height,
            },
            MetadataProbeResult::NeedMore | MetadataProbeResult::Invalid => {
                LightweightImageMetadataOutcome::FallbackRequired
            }
        },
        Some(PageImageFormat::Jxl) => match probe_jxl_metadata(data) {
            MetadataProbeResult::Done {
                format,
                width,
                height,
                ..
            } => LightweightImageMetadataOutcome::Ready {
                format,
                width,
                height,
            },
            MetadataProbeResult::NeedMore | MetadataProbeResult::Invalid => {
                LightweightImageMetadataOutcome::FallbackRequired
            }
        },
        Some(_) | None => LightweightImageMetadataOutcome::Unsupported,
    }
}

fn image_format_to_page_image_format(format: ImageFormat) -> Option<PageImageFormat> {
    match format {
        ImageFormat::Jpeg => Some(PageImageFormat::Jpeg),
        ImageFormat::Png => Some(PageImageFormat::Png),
        ImageFormat::Avif => Some(PageImageFormat::Avif),
        ImageFormat::Bmp => Some(PageImageFormat::Bmp),
        ImageFormat::Tiff => Some(PageImageFormat::Tiff),
        ImageFormat::Gif => Some(PageImageFormat::Gif),
        _ => None,
    }
}

fn is_jpeg_standalone_marker(marker: u8) -> bool {
    marker == 0x01 || (0xD0..=0xD7).contains(&marker)
}

fn is_jpeg_sof_marker(marker: u8) -> bool {
    matches!(
        marker,
        0xC0 | 0xC1 | 0xC2 | 0xC3 | 0xC5 | 0xC6 | 0xC7 | 0xC9 | 0xCA | 0xCB | 0xCD | 0xCE | 0xCF
    )
}
