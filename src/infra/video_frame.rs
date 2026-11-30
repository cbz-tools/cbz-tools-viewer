use std::path::Path;
use std::time::{Duration, Instant};

use crate::domain::bgra8::Bgra8Pixels;
use crate::infra::image::decode::DecodedImage;

const MAX_OUTPUT_BYTES: usize = 256 * 1024 * 1024;
// 10,000 decoded frames cover more than five minutes at 30 fps, far beyond the
// 5–10 second GOPs expected for ordinary files. Packet and elapsed-time caps also
// bound streams that yield few/no frames and very slow decoders.
const MAX_DECODED_FRAMES: usize = 10_000;
const MAX_READ_PACKETS: usize = 20_000;
const MAX_DECODE_TIME: Duration = Duration::from_secs(15);
const MAX_PACKET_RESENDS: usize = 2;
const KEYFRAME_TOLERANCE: Duration = Duration::from_secs(1);

#[derive(Debug)]
pub(crate) enum VideoFrameError {
    Cancelled,
    Io(String),
    Permanent(String),
    Limit {
        frames: usize,
        packets: usize,
        elapsed: Duration,
    },
}

impl std::fmt::Display for VideoFrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => f.write_str("video decode cancelled"),
            Self::Io(message) | Self::Permanent(message) => f.write_str(message),
            Self::Limit {
                frames,
                packets,
                elapsed,
            } => write!(
                f,
                "video decode budget exceeded (frames={frames}, packets={packets}, elapsed_ms={})",
                elapsed.as_millis()
            ),
        }
    }
}

pub(crate) struct VideoFrameSource {
    input: ff_sys::InputFormatContext,
    codec: ff_sys::CodecContext,
    stream_index: i32,
    stream_time_base: ff_sys::AVRational,
    output_width: u32,
    output_height: u32,
    duration: Option<Duration>,
    packet: ff_sys::Packet,
    frame: ff_sys::Frame,
    _hardware_device: Option<ff_sys::HwDeviceContext>,
    scaler: Option<ff_sys::ScaleContext>,
    scaler_key: Option<(u32, u32, ff_sys::AVPixelFormat, u32, u32)>,
    demux_eof: bool,
    decoder_eof_sent: bool,
    frames_decoded: usize,
    packets_read: usize,
    budget_started: Instant,
}

impl VideoFrameSource {
    pub(crate) fn open(
        path: &Path,
        target_width: u16,
        cancelled: impl Fn() -> bool,
    ) -> Result<Self, VideoFrameError> {
        let opening_started = Instant::now();
        if target_width == 0 {
            return Err(permanent("invalid zero video target width"));
        }
        ff_sys::ensure_initialized();
        let mut input = ff_sys::InputFormatContext::open(path).map_err(av_error)?;
        check_open_budget(opening_started, &cancelled)?;
        input.find_stream_info().map_err(av_error)?;
        check_open_budget(opening_started, &cancelled)?;

        let stream_data = input.streams().find_map(|stream| {
            let parameters = stream.codecpar();
            (parameters.codec_type() == ff_sys::AVMediaType_AVMEDIA_TYPE_VIDEO).then(|| {
                (
                    stream.index(),
                    stream.time_base(),
                    stream.duration(),
                    parameters.codec_id(),
                    parameters.width(),
                    parameters.height(),
                )
            })
        });
        let Some((stream_index, stream_time_base, stream_duration, codec_id, width, height)) =
            stream_data
        else {
            return Err(permanent("video stream not found"));
        };
        if stream_index < 0 || width <= 0 || height <= 0 {
            return Err(permanent("invalid video stream dimensions or index"));
        }
        let source_width = width as u32;
        let source_height = height as u32;
        let (output_width, output_height) =
            output_dimensions(source_width, source_height, target_width)?;

        let Some(codec_type) = ff_sys::Codec::find_decoder(codec_id) else {
            return Err(permanent("video decoder is unavailable"));
        };
        let mut codec = ff_sys::CodecContext::new(Some(codec_type)).map_err(av_error)?;
        let parameters = input
            .stream(stream_index as usize)
            .ok_or_else(|| permanent("video stream disappeared"))?
            .codecpar();
        codec.apply_parameters(&parameters).map_err(av_error)?;
        check_open_budget(opening_started, &cancelled)?;

        let hardware_device = attach_auto_hardware_device(&mut codec);
        check_open_budget(opening_started, &cancelled)?;
        codec.open_codec(codec_type).map_err(av_error)?;
        check_open_budget(opening_started, &cancelled)?;

        let stream_duration = duration_from_ticks(stream_duration, stream_time_base);
        let container_duration =
            (input.duration() > 0).then(|| Duration::from_micros(input.duration() as u64));
        let duration = stream_duration.or(container_duration);
        let packet = ff_sys::Packet::new().map_err(av_error)?;
        let frame = ff_sys::Frame::new().map_err(av_error)?;
        check_open_budget(opening_started, &cancelled)?;

        Ok(Self {
            input,
            codec,
            stream_index,
            stream_time_base,
            output_width,
            output_height,
            duration,
            packet,
            frame,
            _hardware_device: hardware_device,
            scaler: None,
            scaler_key: None,
            demux_eof: false,
            decoder_eof_sent: false,
            frames_decoded: 0,
            packets_read: 0,
            budget_started: opening_started,
        })
    }

    pub(crate) fn duration(&self) -> Option<Duration> {
        self.duration
    }

    pub(crate) fn seek(
        &mut self,
        target: Duration,
        cancelled: impl Fn() -> bool,
    ) -> Result<(), VideoFrameError> {
        if cancelled() {
            return Err(VideoFrameError::Cancelled);
        }
        self.reset_budget();
        let timestamp = duration_to_ticks(target, self.stream_time_base)
            .ok_or_else(|| permanent("video seek timestamp is out of range"))?;
        self.packet.unref();
        self.frame.unref();
        self.input
            .seek_frame(
                self.stream_index,
                timestamp,
                ff_sys::avformat::seek_flags::BACKWARD,
            )
            .map_err(av_error)?;
        if cancelled() {
            return Err(VideoFrameError::Cancelled);
        }
        // The decoder was opened above; seeking invalidates its reference frames.
        unsafe { self.codec.flush_buffers() };
        if cancelled() {
            return Err(VideoFrameError::Cancelled);
        }
        self.demux_eof = false;
        self.decoder_eof_sent = false;
        Ok(())
    }

    pub(crate) fn decode_at(
        &mut self,
        target: Duration,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<DecodedImage>, VideoFrameError> {
        let tolerance_target = target.saturating_sub(KEYFRAME_TOLERANCE);
        loop {
            match self.receive_until_input(tolerance_target, &cancelled)? {
                ReceiveProgress::Selected(image) => return Ok(Some(image)),
                ReceiveProgress::NeedInput => {}
                ReceiveProgress::Drained => return Ok(None),
            }

            if self.demux_eof {
                if self.decoder_eof_sent {
                    return Ok(None);
                }
                let mut selected = None;
                let mut resend_count = 0;
                loop {
                    self.ensure_budget(&cancelled)?;
                    match unsafe { self.codec.send_eof() } {
                        Ok(()) => {
                            self.decoder_eof_sent = true;
                            if let Some(image) = selected {
                                return Ok(Some(image));
                            }
                            break;
                        }
                        Err(error) if error.code() == ff_sys::error_codes::EAGAIN => {
                            resend_count += 1;
                            if resend_count > MAX_PACKET_RESENDS {
                                return Err(permanent(
                                    "video decoder repeatedly rejected the end-of-stream signal",
                                ));
                            }
                            match self.receive_until_input(tolerance_target, &cancelled)? {
                                ReceiveProgress::Selected(image) => {
                                    selected.get_or_insert(image);
                                    match self.drain_until_input(&cancelled)? {
                                        DrainProgress::NeedInput => continue,
                                        DrainProgress::Drained => {
                                            return Ok(selected);
                                        }
                                    }
                                }
                                ReceiveProgress::NeedInput => continue,
                                ReceiveProgress::Drained => return Ok(selected),
                            }
                        }
                        Err(error) if error.is_eof() => {
                            self.decoder_eof_sent = true;
                            if let Some(image) = selected {
                                return Ok(Some(image));
                            }
                            break;
                        }
                        Err(error) => return Err(av_error(error)),
                    }
                }
                continue;
            }

            if !self.read_video_packet(&cancelled)? {
                self.demux_eof = true;
                continue;
            }
            let mut resend_count = 0;
            let mut selected = None;
            loop {
                self.ensure_budget(&cancelled)?;
                match self.codec.send_packet(&self.packet) {
                    Ok(()) => {
                        self.packet.unref();
                        if let Some(image) = selected {
                            return Ok(Some(image));
                        }
                        break;
                    }
                    Err(error) if error.code() == ff_sys::error_codes::EAGAIN => {
                        resend_count += 1;
                        if resend_count > MAX_PACKET_RESENDS {
                            return Err(permanent(
                                "video decoder repeatedly rejected an unconsumed packet",
                            ));
                        }
                        match self.receive_until_input(tolerance_target, &cancelled)? {
                            ReceiveProgress::Selected(image) => {
                                selected.get_or_insert(image);
                                match self.drain_until_input(&cancelled)? {
                                    DrainProgress::NeedInput => continue,
                                    DrainProgress::Drained => {
                                        self.packet.unref();
                                        return Ok(selected);
                                    }
                                }
                            }
                            ReceiveProgress::NeedInput => continue,
                            ReceiveProgress::Drained => {
                                self.packet.unref();
                                return Ok(selected);
                            }
                        }
                    }
                    Err(error) => {
                        self.packet.unref();
                        return Err(av_error(error));
                    }
                }
            }
        }
    }

    fn read_video_packet(
        &mut self,
        cancelled: &impl Fn() -> bool,
    ) -> Result<bool, VideoFrameError> {
        loop {
            self.ensure_budget(cancelled)?;
            if self.packets_read >= MAX_READ_PACKETS {
                return Err(self.limit_error());
            }
            self.packet.unref();
            match self.input.read_frame(&mut self.packet) {
                Ok(()) => {
                    self.packets_read += 1;
                    if cancelled() {
                        self.packet.unref();
                        return Err(VideoFrameError::Cancelled);
                    }
                    if self.packet.stream_index() == self.stream_index {
                        return Ok(true);
                    }
                }
                Err(error) if error.is_eof() => return Ok(false),
                Err(error) if error.code() == ff_sys::error_codes::EAGAIN => {
                    self.packets_read += 1;
                }
                Err(error) => return Err(av_error(error)),
            }
        }
    }

    fn receive_until_input(
        &mut self,
        target: Duration,
        cancelled: &impl Fn() -> bool,
    ) -> Result<ReceiveProgress, VideoFrameError> {
        loop {
            self.ensure_budget(cancelled)?;
            if self.frames_decoded >= MAX_DECODED_FRAMES {
                return Err(self.limit_error());
            }
            match self
                .codec
                .receive_frame(&mut self.frame)
                .map_err(av_error)?
            {
                ff_sys::ReceiveOutcome::Frame => {
                    self.frames_decoded += 1;
                    if cancelled() {
                        self.frame.unref();
                        return Err(VideoFrameError::Cancelled);
                    }
                    match self.frame_position() {
                        Some(position) => {
                            if position >= target {
                                let image = self.convert_selected_frame();
                                self.frame.unref();
                                let image = image?;
                                self.ensure_budget(cancelled)?;
                                return Ok(ReceiveProgress::Selected(image));
                            }
                            self.frame.unref();
                        }
                        None => {
                            // av_seek_frame has already selected a keyframe. When
                            // the stream carries no usable PTS/DTS, the first frame
                            // after that seek is the only safe representative and
                            // avoids guessing by decoding an unbounded duration.
                            let image = self.convert_selected_frame();
                            self.frame.unref();
                            let image = image?;
                            self.ensure_budget(cancelled)?;
                            return Ok(ReceiveProgress::Selected(image));
                        }
                    }
                }
                ff_sys::ReceiveOutcome::NeedInput => return Ok(ReceiveProgress::NeedInput),
                ff_sys::ReceiveOutcome::Drained => return Ok(ReceiveProgress::Drained),
            }
        }
    }

    fn drain_until_input(
        &mut self,
        cancelled: &impl Fn() -> bool,
    ) -> Result<DrainProgress, VideoFrameError> {
        loop {
            self.ensure_budget(cancelled)?;
            if self.frames_decoded >= MAX_DECODED_FRAMES {
                return Err(self.limit_error());
            }
            match self
                .codec
                .receive_frame(&mut self.frame)
                .map_err(av_error)?
            {
                ff_sys::ReceiveOutcome::Frame => {
                    self.frames_decoded += 1;
                    self.frame.unref();
                }
                ff_sys::ReceiveOutcome::NeedInput => return Ok(DrainProgress::NeedInput),
                ff_sys::ReceiveOutcome::Drained => return Ok(DrainProgress::Drained),
            }
        }
    }

    fn frame_pts(&self) -> Option<i64> {
        let pts = self.frame.pts();
        if pts != ff_sys::AV_NOPTS_VALUE {
            Some(pts)
        } else {
            let dts = self.frame.pkt_dts();
            (dts != ff_sys::AV_NOPTS_VALUE).then_some(dts)
        }
    }

    fn frame_position(&self) -> Option<Duration> {
        let pts = self.frame_pts()?;
        if pts < 0 {
            return Some(Duration::ZERO);
        }
        let frame_time_base = self.frame.time_base();
        let time_base = if frame_time_base.num > 0 && frame_time_base.den > 0 {
            frame_time_base
        } else {
            self.stream_time_base
        };
        duration_from_ticks(pts, time_base)
    }

    fn convert_selected_frame(&mut self) -> Result<DecodedImage, VideoFrameError> {
        let mut transferred = None;
        if is_hardware_pixel_format(self.frame.format()) {
            let mut software = ff_sys::Frame::new().map_err(av_error)?;
            software
                .hwframe_transfer_data(&self.frame, 0)
                .map_err(av_error)?;
            transferred = Some(software);
        }
        let source = transferred.as_ref().unwrap_or(&self.frame);
        let source_width = u32::try_from(source.width())
            .ok()
            .filter(|value| *value > 0)
            .ok_or_else(|| permanent("invalid decoded video width"))?;
        let source_height = u32::try_from(source.height())
            .ok()
            .filter(|value| *value > 0)
            .ok_or_else(|| permanent("invalid decoded video height"))?;
        let source_format = source.format() as ff_sys::AVPixelFormat;
        let key = (
            source_width,
            source_height,
            source_format,
            self.output_width,
            self.output_height,
        );
        if self.scaler_key != Some(key) {
            self.scaler = Some(
                ff_sys::ScaleContext::new(
                    source_width as i32,
                    source_height as i32,
                    source_format,
                    self.output_width as i32,
                    self.output_height as i32,
                    ff_sys::AVPixelFormat_AV_PIX_FMT_BGRA,
                    ff_sys::swscale::scale_flags::BILINEAR,
                )
                .map_err(av_error)?,
            );
            self.scaler_key = Some(key);
        }

        let mut output = ff_sys::Frame::new().map_err(av_error)?;
        output.set_width(self.output_width as i32);
        output.set_height(self.output_height as i32);
        output.set_format(ff_sys::AVPixelFormat_AV_PIX_FMT_BGRA);
        output.get_buffer(0).map_err(av_error)?;
        // SAFETY: source geometry/format match the scaler key; output was
        // allocated at the scaler's BGRA dimensions by get_buffer above.
        let scaled_height = unsafe {
            self.scaler
                .as_mut()
                .expect("scaler initialized")
                .scale_frames(source, &mut output)
        }
        .map_err(av_error)?;
        if scaled_height < self.output_height as i32 {
            return Err(permanent(
                "FFmpeg returned an incomplete scaled video frame",
            ));
        }

        let row_bytes = usize::try_from(self.output_width)
            .ok()
            .and_then(|width| width.checked_mul(4))
            .ok_or_else(|| permanent("scaled video row length overflow"))?;
        let stride = usize::try_from(output.linesize(0))
            .ok()
            .filter(|stride| *stride >= row_bytes)
            .ok_or_else(|| permanent("invalid scaled video stride"))?;
        let plane = output
            .video_plane(0)
            .ok_or_else(|| permanent("scaled video frame has no BGRA plane"))?;
        let height = usize::try_from(self.output_height)
            .map_err(|_| permanent("scaled video height overflow"))?;
        let raw_bytes = row_bytes
            .checked_mul(height)
            .filter(|bytes| *bytes <= MAX_OUTPUT_BYTES)
            .ok_or_else(|| permanent("scaled video output exceeds the byte limit"))?;
        let mut pixels = Vec::with_capacity(raw_bytes);
        for row in 0..height {
            let start = row
                .checked_mul(stride)
                .ok_or_else(|| permanent("scaled video plane offset overflow"))?;
            let end = start
                .checked_add(row_bytes)
                .ok_or_else(|| permanent("scaled video plane range overflow"))?;
            pixels.extend_from_slice(
                plane
                    .get(start..end)
                    .ok_or_else(|| permanent("scaled video plane is truncated"))?,
            );
        }
        let pixels = Bgra8Pixels::from_bgra(pixels)
            .map_err(|error| permanent(format!("invalid BGRA video output: {error}")))?;
        Ok(DecodedImage {
            width: self.output_width,
            height: self.output_height,
            pixels,
        })
    }

    fn reset_budget(&mut self) {
        self.frames_decoded = 0;
        self.packets_read = 0;
        self.budget_started = Instant::now();
    }

    fn ensure_budget(&self, cancelled: &impl Fn() -> bool) -> Result<(), VideoFrameError> {
        if cancelled() {
            return Err(VideoFrameError::Cancelled);
        }
        if self.budget_started.elapsed() >= MAX_DECODE_TIME {
            return Err(self.limit_error());
        }
        Ok(())
    }

    fn limit_error(&self) -> VideoFrameError {
        VideoFrameError::Limit {
            frames: self.frames_decoded,
            packets: self.packets_read,
            elapsed: self.budget_started.elapsed(),
        }
    }
}

enum ReceiveProgress {
    Selected(DecodedImage),
    NeedInput,
    Drained,
}

enum DrainProgress {
    NeedInput,
    Drained,
}

fn attach_auto_hardware_device(
    codec: &mut ff_sys::CodecContext,
) -> Option<ff_sys::HwDeviceContext> {
    // Keep the existing Auto backend preference and software
    // fallback: NVDEC, QSV, VideoToolbox, VA-API, then D3D11VA (AMF path).
    let backends = [
        ff_sys::AVHWDeviceType_AV_HWDEVICE_TYPE_CUDA,
        ff_sys::AVHWDeviceType_AV_HWDEVICE_TYPE_QSV,
        ff_sys::AVHWDeviceType_AV_HWDEVICE_TYPE_VIDEOTOOLBOX,
        ff_sys::AVHWDeviceType_AV_HWDEVICE_TYPE_VAAPI,
        ff_sys::AVHWDeviceType_AV_HWDEVICE_TYPE_D3D11VA,
    ];
    backends.into_iter().find_map(|backend| {
        let device = ff_sys::HwDeviceContext::new(backend).ok()?;
        codec.set_hw_device_ctx(&device).ok()?;
        Some(device)
    })
}

fn output_dimensions(
    source_width: u32,
    source_height: u32,
    target_width: u16,
) -> Result<(u32, u32), VideoFrameError> {
    if source_width == 0 || source_height == 0 || target_width == 0 {
        return Err(permanent("invalid video dimensions"));
    }
    let requested_width = u32::from(target_width);
    if source_width <= requested_width {
        validate_output_dimensions(source_width, source_height)?;
        return Ok((source_width, source_height));
    }
    // Preserve the previous even output width and height without upscaling.
    let rounded_width = requested_width
        .checked_add(requested_width & 1)
        .ok_or_else(|| permanent("video output width overflow"))?;
    let output_width = rounded_width.min(u32::from(u16::MAX) & !1);
    if output_width >= source_width {
        validate_output_dimensions(source_width, source_height)?;
        return Ok((source_width, source_height));
    }
    let height = u64::from(output_width)
        .checked_mul(u64::from(source_height))
        .and_then(|area| area.checked_div(u64::from(source_width)))
        .ok_or_else(|| permanent("video output height overflow"))?
        .max(2);
    let output_height = u32::try_from(
        height
            .checked_add(height & 1)
            .ok_or_else(|| permanent("video output height overflow"))?,
    )
    .map_err(|_| permanent("video output height overflow"))?;
    validate_output_dimensions(output_width, output_height)?;
    Ok((output_width, output_height))
}

fn validate_output_dimensions(width: u32, height: u32) -> Result<(), VideoFrameError> {
    let byte_len = usize::try_from(width)
        .ok()
        .and_then(|width| width.checked_mul(4))
        .and_then(|row_bytes| {
            usize::try_from(height)
                .ok()
                .and_then(|height| row_bytes.checked_mul(height))
        });
    if width == 0
        || height == 0
        || width > u32::from(u16::MAX)
        || height > u32::from(u16::MAX)
        || byte_len.is_none_or(|byte_len| byte_len > MAX_OUTPUT_BYTES)
    {
        return Err(permanent("video output dimensions exceed supported limits"));
    }
    Ok(())
}

fn duration_to_ticks(duration: Duration, time_base: ff_sys::AVRational) -> Option<i64> {
    if time_base.num <= 0 || time_base.den <= 0 {
        return None;
    }
    let ticks = duration.as_secs_f64() * f64::from(time_base.den) / f64::from(time_base.num);
    (ticks.is_finite() && ticks <= i64::MAX as f64).then_some(ticks as i64)
}

fn duration_from_ticks(ticks: i64, time_base: ff_sys::AVRational) -> Option<Duration> {
    if time_base.num <= 0 || time_base.den <= 0 || ticks < 0 {
        return None;
    }
    let seconds = ticks as f64 * f64::from(time_base.num) / f64::from(time_base.den);
    Duration::try_from_secs_f64(seconds).ok()
}

fn check_open_budget(
    started: Instant,
    cancelled: &impl Fn() -> bool,
) -> Result<(), VideoFrameError> {
    if cancelled() {
        return Err(VideoFrameError::Cancelled);
    }
    let elapsed = started.elapsed();
    if elapsed >= MAX_DECODE_TIME {
        return Err(VideoFrameError::Limit {
            frames: 0,
            packets: 0,
            elapsed,
        });
    }
    Ok(())
}

fn is_hardware_pixel_format(format: i32) -> bool {
    matches!(
        format as ff_sys::AVPixelFormat,
        ff_sys::AVPixelFormat_AV_PIX_FMT_D3D11
            | ff_sys::AVPixelFormat_AV_PIX_FMT_CUDA
            | ff_sys::AVPixelFormat_AV_PIX_FMT_VAAPI
            | ff_sys::AVPixelFormat_AV_PIX_FMT_VIDEOTOOLBOX
            | ff_sys::AVPixelFormat_AV_PIX_FMT_QSV
            | ff_sys::AVPixelFormat_AV_PIX_FMT_VDPAU
            | ff_sys::AVPixelFormat_AV_PIX_FMT_DXVA2_VLD
            | ff_sys::AVPixelFormat_AV_PIX_FMT_OPENCL
            | ff_sys::AVPixelFormat_AV_PIX_FMT_MEDIACODEC
            | ff_sys::AVPixelFormat_AV_PIX_FMT_VULKAN
    )
}

fn av_error(error: ff_sys::AvError) -> VideoFrameError {
    let code = error.code();
    let message = ff_sys::av_error_string(code);
    if matches!(
        code,
        ff_sys::error_codes::EIO
            | ff_sys::error_codes::EAGAIN
            | ff_sys::error_codes::ETIMEDOUT
            | ff_sys::error_codes::ECONNREFUSED
            | ff_sys::error_codes::EHOSTUNREACH
            | ff_sys::error_codes::ENETUNREACH
    ) {
        VideoFrameError::Io(message)
    } else {
        VideoFrameError::Permanent(message)
    }
}

fn permanent(message: impl Into<String>) -> VideoFrameError {
    VideoFrameError::Permanent(message.into())
}
