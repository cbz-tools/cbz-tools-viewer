//! 画像デコード、リサイズ、WebP エンコード。
//!
//! - magic number で形式を確定する
//! - format ごとに decode 経路を分ける
//! - viewer 向け経路では `display_w` と `max_tex_side` を反映する

use std::time::Instant;
use std::{
    io::Cursor,
    panic::AssertUnwindSafe,
    sync::{Mutex, MutexGuard},
};

use anyhow::{Context, Result};
pub use webp_anim::is_animated_webp_fast;
use webp_anim::{DecodeLimits, InspectLimits, WebpKind, inspect};

use crate::domain::app_settings::ViewerQuality;
use crate::domain::bgra8::Bgra8Pixels;
use crate::domain::page::ImageFormatHint;
use crate::infra::image::orientation::{
    ImageOrientation, for_image_hint, jpeg as jpeg_orientation, logical_dimensions, normalize_bgra,
    webp as webp_orientation,
};

// ── 公開型 ────────────────────────────────────────────────────────────────────
/// アニメーションフレームの最小遅延（ms）。16ms ≒ 62.5fps 上限。
pub const MIN_FRAME_DELAY_MS: u32 = 16;
/// `egui` / `wgpu` から texture 上限を取得できない場合の保守的な fallback。
pub(crate) const DEFAULT_MAX_TEXTURE_SIDE: u32 = 8192;
const STATIC_FRAME_DELAY_MS: u32 = 0;
const FALLBACK_FRAME_DELAY_MS: u32 = 100;
const MIN_ANIMATION_DELAY_MS: u32 = 20;
/// The full-resolution BGRA decode buffer is bounded independently of the
/// Viewer Original output cap. 256 MiB admits common oversized pages while
/// keeping malformed dimensions from triggering unbounded allocations.
const MAX_JXL_DECODE_BYTES: usize = 256 * 1024 * 1024;
/// Serialize only decodes whose validated BGRA output exceeds 128 MiB. Ordinary
/// JXL pages stay independent and retain the existing Worker scheduling.
const LARGE_JXL_DECODE_BYTES: usize = 128 * 1024 * 1024;
static LARGE_JXL_DECODE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug)]
pub struct DecodedImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Bgra8Pixels,
}

/// アニメーションの 1 フレーム
#[derive(Clone, Debug)]
pub struct FrameData {
    pub image: DecodedImage,
    /// フレーム表示時間（ミリ秒）。静止画は 0。
    pub delay_ms: u32,
}

/// `decode_for_viewer_frames` の戻り値。
/// デコード済みフレーム列 + リサイズ前の元サイズ（見開き AUTO 判定に使用）。
pub struct ViewerFrames {
    pub frames: Vec<FrameData>,
    /// リサイズ前の元の幅（px）。見開き AUTO 判定（表示候補の縦長判定）に使う。
    pub orig_w: u32,
    /// リサイズ前の元の高さ（px）。
    pub orig_h: u32,
}

/// Animation source の逐次フレーム供給結果。
pub struct AnimationFrameChunk {
    pub frames: Vec<FrameData>,
    pub exhausted: bool,
}

/// GIF の composited BGRA フレームを逐次供給する source。
///
/// Decoder は入力バイトを所有する Cursor と static な停止条件だけを借用するため、
/// self-reference や unsafe を使わずに restart できる。
pub struct GifAnimFrameSource {
    raw: bytes::Bytes,
    decoder: zengif::Decoder<'static, Cursor<bytes::Bytes>>,
    canvas: (u32, u32),
    finished: bool,
}

static GIF_UNSTOPPABLE: zengif::Unstoppable = zengif::Unstoppable;

impl GifAnimFrameSource {
    pub fn new(data: &[u8]) -> Result<Self> {
        Self::new_bytes(bytes::Bytes::copy_from_slice(data))
    }

    pub fn new_bytes(raw: bytes::Bytes) -> Result<Self> {
        let decoder = Self::new_decoder(raw.clone())?;
        let canvas = (u32::from(decoder.width()), u32::from(decoder.height()));
        Ok(Self {
            raw,
            decoder,
            canvas,
            finished: false,
        })
    }

    fn new_decoder(raw: bytes::Bytes) -> Result<zengif::Decoder<'static, Cursor<bytes::Bytes>>> {
        zengif::Decoder::new(
            Cursor::new(raw),
            zengif::Limits::default(),
            &GIF_UNSTOPPABLE,
        )
        .context("GIF decoder")
    }

    pub fn has_more_frames(&self) -> bool {
        !self.finished
    }

    pub fn canvas(&self) -> (u32, u32) {
        self.canvas
    }

    pub fn restart(&mut self) -> Result<()> {
        self.decoder = Self::new_decoder(self.raw.clone())?;
        self.finished = false;
        Ok(())
    }

    fn decode_next_frame(&mut self) -> Result<Option<FrameData>> {
        let Some(frame) = self.decoder.next_frame().context("GIF frame decode")? else {
            self.finished = true;
            return Ok(None);
        };
        let bgra = frame
            .pixels
            .into_iter()
            .flat_map(|pixel| [pixel.b, pixel.g, pixel.r, pixel.a])
            .collect();
        Ok(Some(FrameData {
            image: DecodedImage {
                width: u32::from(frame.width),
                height: u32::from(frame.height),
                pixels: Bgra8Pixels::from_bgra(bgra).map_err(anyhow::Error::msg)?,
            },
            delay_ms: u32::from(frame.delay)
                .saturating_mul(10)
                .max(MIN_FRAME_DELAY_MS),
        }))
    }

    pub fn next_frame(&mut self) -> Result<Option<FrameData>> {
        self.decode_next_frame()
    }

    pub fn decode_chunk(&mut self, frame_limit: usize) -> Result<AnimationFrameChunk> {
        let limit = frame_limit.max(1);
        let mut frames = Vec::with_capacity(limit);
        while frames.len() < limit {
            let Some(frame) = self.next_frame()? else {
                break;
            };
            frames.push(frame);
        }
        Ok(AnimationFrameChunk {
            frames,
            exhausted: !self.has_more_frames(),
        })
    }
}

/// WebP/GIF animated source の共通最小 API。
pub enum AnimationFrameSource {
    WebP(WebpAnimFrameSource),
    Gif(Box<GifAnimFrameSource>),
}

impl AnimationFrameSource {
    #[allow(dead_code)]
    pub fn new(data: &[u8], fmt: ImageFormatHint) -> Result<Self> {
        match fmt {
            ImageFormatHint::WebP => Ok(Self::WebP(WebpAnimFrameSource::new(data)?)),
            ImageFormatHint::Gif => Ok(Self::Gif(Box::new(GifAnimFrameSource::new(data)?))),
            _ => anyhow::bail!("unsupported animated image format: {fmt:?}"),
        }
    }

    pub fn new_bytes(data: bytes::Bytes, fmt: ImageFormatHint) -> Result<Self> {
        match fmt {
            ImageFormatHint::WebP => Ok(Self::WebP(WebpAnimFrameSource::new_bytes(data)?)),
            ImageFormatHint::Gif => Ok(Self::Gif(Box::new(GifAnimFrameSource::new_bytes(data)?))),
            _ => anyhow::bail!("unsupported animated image format: {fmt:?}"),
        }
    }

    pub fn has_more_frames(&self) -> bool {
        match self {
            Self::WebP(source) => source.has_more_frames(),
            Self::Gif(source) => source.has_more_frames(),
        }
    }

    pub fn next_frame(&mut self) -> Result<Option<FrameData>> {
        match self {
            Self::WebP(source) => source.next_frame(),
            Self::Gif(source) => source.next_frame(),
        }
    }

    pub fn decode_chunk(&mut self, frame_limit: usize) -> Result<AnimationFrameChunk> {
        match self {
            Self::WebP(source) => source.decode_chunk(frame_limit),
            Self::Gif(source) => source.decode_chunk(frame_limit),
        }
    }

    pub fn restart(&mut self) -> Result<()> {
        match self {
            Self::WebP(source) => source.restart(),
            Self::Gif(source) => source.restart(),
        }
    }

    pub fn canvas(&self) -> (u32, u32) {
        match self {
            Self::WebP(source) => {
                let canvas = source.canvas();
                (canvas.width, canvas.height)
            }
            Self::Gif(source) => source.canvas(),
        }
    }

    pub fn frame_durations(&self) -> Result<Vec<u32>> {
        match self {
            Self::WebP(source) => source.frame_durations(),
            Self::Gif(_) => anyhow::bail!("GIF frame durations require incremental decoding"),
        }
    }
}

/// 共用 crate の decoder を viewer の再生フレーム型へ適合する。
pub struct WebpAnimFrameSource {
    decoder: webp_anim::BgraAnimationDecoder,
    orientation: ImageOrientation,
}

impl WebpAnimFrameSource {
    pub fn new(data: &[u8]) -> Result<Self> {
        Ok(Self {
            decoder: webp_anim::BgraAnimationDecoder::new(data, DecodeLimits::for_trusted_input())?,
            orientation: webp_orientation(data),
        })
    }

    pub fn new_bytes(data: bytes::Bytes) -> Result<Self> {
        Self::new(data.as_ref())
    }

    pub fn frame_count(&self) -> u32 {
        self.decoder.info().frame_count
    }

    pub fn canvas(&self) -> webp_anim::CanvasSize {
        let canvas = self.decoder.info().canvas;
        let (width, height) = logical_dimensions(canvas.width, canvas.height, self.orientation);
        webp_anim::CanvasSize { width, height }
    }

    pub fn frame_durations(&self) -> Result<Vec<u32>> {
        Ok(self
            .decoder
            .frame_durations()?
            .into_iter()
            .map(|duration| {
                u32::try_from(duration.as_millis())
                    .unwrap_or(u32::MAX)
                    .max(MIN_FRAME_DELAY_MS)
            })
            .collect())
    }

    pub fn has_more_frames(&self) -> bool {
        self.decoder.has_more_frames()
    }

    pub fn reset(&mut self) {
        self.decoder.reset();
    }

    pub fn restart(&mut self) -> Result<()> {
        self.reset();
        Ok(())
    }

    pub fn next_frame(&mut self) -> Result<Option<FrameData>> {
        if !self.has_more_frames() {
            return Ok(None);
        }

        let Some(frame) = self.decoder.next_frame()? else {
            return Ok(None);
        };
        let raw_delay = u32::try_from(frame.duration.as_millis()).unwrap_or(u32::MAX);
        let pixels = Bgra8Pixels::from_bgra(frame.bgra).map_err(anyhow::Error::msg)?;
        let (width, height, pixels) = normalize_bgra(
            frame.canvas.width,
            frame.canvas.height,
            pixels,
            self.orientation,
        )?;

        Ok(Some(FrameData {
            image: DecodedImage {
                width,
                height,
                pixels,
            },
            delay_ms: raw_delay.max(MIN_FRAME_DELAY_MS),
        }))
    }

    pub fn decode_chunk(&mut self, frame_limit: usize) -> Result<AnimationFrameChunk> {
        let limit = frame_limit.max(1);
        let mut frames = Vec::with_capacity(limit.min(self.frame_count() as usize));
        while frames.len() < limit {
            let Some(frame) = self.next_frame()? else {
                break;
            };
            frames.push(frame);
        }

        Ok(AnimationFrameChunk {
            exhausted: !self.has_more_frames(),
            frames,
        })
    }
}

// ── 単フレームデコード ────────────────────────────────────────────────────────

/// 生バイト列を BGRA8 にデコード（最初のフレームのみ）。
/// magic number で実際のフォーマットを確定し、hint は補助的に使う。
pub fn decode(data: &[u8], hint: ImageFormatHint) -> Result<DecodedImage> {
    let fmt = resolve_fmt(data, hint);
    match fmt {
        ImageFormatHint::Jpeg => decode_jpeg(data),
        ImageFormatHint::Png => decode_png_static(data),
        ImageFormatHint::Gif => decode_gif_first_frame(data),
        ImageFormatHint::WebP => decode_webp(data),
        ImageFormatHint::Avif => decode_avif_static(data),
        ImageFormatHint::Jxl => decode_jxl_static(data),
        _ => decode_generic(data),
    }
}

/// サムネイル専用デコード。`target_width` を渡すことで縮小デコードを活用する。
///
/// - JPEG: TurboJPEG DCT 縮小デコード（1/8・1/4・1/2 から最適スケール選択）
/// - それ以外: `decode()` と同じ挙動
///
/// 出力はまだ `target_width` と一致するとは限らない（`resize_to_width` で仕上げる）。
pub fn decode_for_thumb(
    data: &[u8],
    hint: ImageFormatHint,
    target_width: u32,
) -> Result<DecodedImage> {
    let fmt = resolve_fmt(data, hint);

    if matches!(fmt, ImageFormatHint::Jpeg) {
        return decode_jpeg_for_target(data, target_width, &ViewerQuality::Balanced);
    }
    if matches!(fmt, ImageFormatHint::Jxl) {
        return with_decoded_jxl(data, |decoded| resize_to_width(decoded, target_width));
    }

    // 非 JPEG → 通常デコード（target_width は resize_to_width に委ねる）
    let _ = target_width;
    match fmt {
        ImageFormatHint::Jpeg => decode_jpeg(data),
        ImageFormatHint::Png => decode_png_static(data),
        ImageFormatHint::Jxl => decode_jxl_static(data),
        ImageFormatHint::Avif => decode_avif_static(data),
        ImageFormatHint::Gif => decode_gif_first_frame(data),
        ImageFormatHint::WebP => decode_webp_first_frame(data),
        _ => decode_generic(data),
    }
}

// ── 全フレームデコード（アニメーション対応）──────────────────────────────────

/// 全フレームをデコードして返す既存の非 GIF 経路。
/// GIF は常時 `AnimationFrameSource` の streaming path を使用する。
pub fn decode_frames(data: &[u8], hint: ImageFormatHint) -> Result<Vec<FrameData>> {
    let fmt = resolve_fmt(data, hint);
    match fmt {
        ImageFormatHint::Gif => {
            anyhow::bail!("GIF frame collection is unsupported; use AnimationFrameSource")
        }
        ImageFormatHint::WebP => decode_webp_frames(data),
        ImageFormatHint::Png => decode_png_frames(data),
        _ => {
            // JPEG / AVIF / Unknown: 静止画として 1 フレーム返す
            let image = decode(data, fmt)?;
            Ok(vec![FrameData {
                image,
                delay_ms: STATIC_FRAME_DELAY_MS,
            }])
        }
    }
}

// ── フォーマット解決 ──────────────────────────────────────────────────────────

fn resolve_fmt(data: &[u8], hint: ImageFormatHint) -> ImageFormatHint {
    if data.len() >= 12 {
        let m = ImageFormatHint::from_magic(data);
        if m != ImageFormatHint::Unknown {
            m
        } else {
            hint
        }
    } else {
        hint
    }
}

// ── JPEG ──────────────────────────────────────────────────────────────────────

/// JPEG → BGRA8（TurboJPEG が最終 BGRA バッファへ直接出力）
fn decode_jpeg(data: &[u8]) -> Result<DecodedImage> {
    let (decompressor, header) = read_turbojpeg_header(data)?;
    decode_jpeg_with_scale(
        data,
        decompressor,
        header,
        turbojpeg::ScalingFactor::ONE,
        jpeg_orientation(data),
    )
}

// ── WebP（静止画）────────────────────────────────────────────────────────────

/// WebP static → BGRA8（libwebp の BGRAInto API から直接出力）
pub fn decode_webp(data: &[u8]) -> Result<DecodedImage> {
    use std::ffi::c_int;

    let mut features = libwebp_sys::WebPBitstreamFeatures {
        width: 0,
        height: 0,
        has_alpha: 0,
        has_animation: 0,
        format: 0,
        pad: [0; 5],
    };
    let feature_status =
        unsafe { libwebp_sys::WebPGetFeatures(data.as_ptr(), data.len(), &mut features) };
    anyhow::ensure!(
        feature_status == libwebp_sys::VP8StatusCode::VP8_STATUS_OK,
        "WebP static bitstream features are invalid"
    );
    anyhow::ensure!(
        features.has_animation == 0,
        "animated WebP needs animation decoder"
    );
    let w = u32::try_from(features.width).context("WebP image width is invalid")?;
    let h = u32::try_from(features.height).context("WebP image height is invalid")?;
    anyhow::ensure!(w > 0 && h > 0, "WebP image has zero dimensions");
    let stride = w.checked_mul(4).context("WebP BGRA stride overflow")?;
    let byte_len = usize::try_from(stride)
        .ok()
        .and_then(|stride| usize::try_from(h).ok()?.checked_mul(stride))
        .context("WebP BGRA output size overflow")?;
    let mut pixels = vec![0u8; byte_len];
    let stride = c_int::try_from(stride).context("WebP BGRA stride exceeds libwebp limit")?;
    let decoded = unsafe {
        libwebp_sys::WebPDecodeBGRAInto(
            data.as_ptr(),
            data.len(),
            pixels.as_mut_ptr(),
            pixels.len(),
            stride,
        )
    };
    anyhow::ensure!(!decoded.is_null(), "WebP static BGRA decode failed");

    normalize_decoded_image(
        data,
        ImageFormatHint::WebP,
        DecodedImage {
            width: w,
            height: h,
            pixels: Bgra8Pixels::from_bgra(pixels).map_err(anyhow::Error::msg)?,
        },
    )
}

fn decode_webp_first_frame(data: &[u8]) -> Result<DecodedImage> {
    if !is_animated_webp_fast(data) {
        return decode_webp(data);
    }

    let mut source = WebpAnimFrameSource::new(data)?;
    let frame = source
        .next_frame()?
        .context("WebP has no decodable first frame")?;
    Ok(frame.image)
}

// ── PNG / GIF / AVIF / その他 ─────────────────────────────────────────────────

/// image crate を使って汎用デコード（PNG / AVIF など）。GIF は専用経路を使う。
fn decode_generic(data: &[u8]) -> Result<DecodedImage> {
    let image = decode_generic_raw(data)?;
    normalize_decoded_image(data, ImageFormatHint::Unknown, image)
}

fn decode_generic_raw(data: &[u8]) -> Result<DecodedImage> {
    let img = image::load_from_memory(data).context("image decode")?;
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    Ok(DecodedImage {
        width: w,
        height: h,
        pixels: Bgra8Pixels::from_rgba(rgba.into_raw()).map_err(anyhow::Error::msg)?,
    })
}

fn normalize_decoded_image(
    data: &[u8],
    format: ImageFormatHint,
    image: DecodedImage,
) -> Result<DecodedImage> {
    normalize_decoded_image_with_orientation(image, for_image_hint(data, format))
}

fn normalize_decoded_image_with_orientation(
    image: DecodedImage,
    orientation: ImageOrientation,
) -> Result<DecodedImage> {
    let (width, height, pixels) =
        normalize_bgra(image.width, image.height, image.pixels, orientation)?;
    Ok(DecodedImage {
        width,
        height,
        pixels,
    })
}

fn decode_gif_first_frame(data: &[u8]) -> Result<DecodedImage> {
    let mut source = GifAnimFrameSource::new(data)?;
    let frame = source
        .next_frame()?
        .context("GIF has no decodable first frame")?;
    Ok(frame.image)
}

fn decode_png_static(data: &[u8]) -> Result<DecodedImage> {
    let image = decode_generic_raw(data)?;
    normalize_decoded_image(data, ImageFormatHint::Png, image)
}

fn decode_avif_static(data: &[u8]) -> Result<DecodedImage> {
    decode_generic_raw(data).with_context(|| {
        "AVIF decode failed: AVIF decoder is not available or image data is unsupported by image crate"
    })
}

// ── フレームデコード実装 ──────────────────────────────────────────────────────

fn decode_webp_frames(data: &[u8]) -> Result<Vec<FrameData>> {
    decode_webp_frames_with_libwebp(data, None)
}

fn decode_webp_frames_with_libwebp(
    data: &[u8],
    frame_limit: Option<usize>,
) -> Result<Vec<FrameData>> {
    if !is_animated_webp_fast(data) {
        let image = decode_webp(data)?;
        return Ok(vec![FrameData {
            image,
            delay_ms: STATIC_FRAME_DELAY_MS,
        }]);
    }

    let mut source = WebpAnimFrameSource::new(data)?;
    let frame_limit = frame_limit.unwrap_or(source.frame_count() as usize);
    let chunk = source.decode_chunk(frame_limit)?;

    if chunk.frames.is_empty() {
        let image = decode_webp(data)?;
        return Ok(vec![FrameData {
            image,
            delay_ms: STATIC_FRAME_DELAY_MS,
        }]);
    }

    Ok(chunk.frames)
}

pub fn is_animated_webp(data: &[u8]) -> Result<bool> {
    Ok(matches!(
        inspect(data, InspectLimits::for_trusted_input())?,
        WebpKind::Animated(_)
    ))
}

/// GIF/WebP の animated 判定。GIF は先頭と次の frame だけを probe し、
/// 全フレームの RGBA キャッシュを作らない。
pub fn is_animated_gif(data: &[u8]) -> Result<bool> {
    is_animated_gif_bytes(bytes::Bytes::copy_from_slice(data))
}

pub fn is_animated_gif_bytes(data: bytes::Bytes) -> Result<bool> {
    let mut source = GifAnimFrameSource::new_bytes(data)?;
    let Some(_) = source.next_frame()? else {
        return Ok(false);
    };
    Ok(source.next_frame()?.is_some())
}

#[allow(dead_code)]
pub fn is_animated_image(data: &[u8], hint: ImageFormatHint) -> Result<bool> {
    is_animated_image_bytes(bytes::Bytes::copy_from_slice(data), hint)
}

pub fn is_animated_image_bytes(data: bytes::Bytes, hint: ImageFormatHint) -> Result<bool> {
    match resolve_fmt(&data, hint) {
        ImageFormatHint::Gif => is_animated_gif_bytes(data),
        ImageFormatHint::WebP => is_animated_webp(data.as_ref()),
        _ => Ok(false),
    }
}

fn decode_png_frames(data: &[u8]) -> Result<Vec<FrameData>> {
    use image::AnimationDecoder as _;
    use image::codecs::png::PngDecoder;

    let decoder = PngDecoder::new(std::io::Cursor::new(data)).context("PNG decoder")?;

    // is_apng() は ImageResult<bool> を返す
    if decoder.is_apng().unwrap_or(false) {
        // APNG は現行どおり全フレームをフルサイズで収集してから縮小する。
        // メモリ上限を導入する場合は、正常なアニメーションを途中で切らないよう、
        // GIF と共通の逐次デコード・再生キャッシュへ移行すること。
        let apng = decoder.apng().context("APNG")?;
        let frames: Vec<_> = apng
            .into_frames()
            .collect::<image::ImageResult<Vec<_>>>()
            .map_err(|e| anyhow::anyhow!("APNG frames: {e}"))?;
        if frames.len() > 1 {
            let orientation = for_image_hint(data, ImageFormatHint::Png);
            return frames
                .into_iter()
                .map(|frame| image_frame_to_frame_data(frame, orientation))
                .collect::<Result<Vec<_>>>();
        }
    }

    // 静止画にフォールバック
    let image = decode_png_static(data)?;
    Ok(vec![FrameData {
        image,
        delay_ms: STATIC_FRAME_DELAY_MS,
    }])
}

fn is_apng(data: &[u8]) -> Result<bool> {
    use image::codecs::png::PngDecoder;

    let decoder = PngDecoder::new(std::io::Cursor::new(data)).context("PNG decoder")?;
    Ok(decoder.is_apng().unwrap_or(false))
}

pub fn is_animated_png_bytes(data: &[u8]) -> Result<bool> {
    is_apng(data)
}

/// image::Frame → FrameData 変換（共通）
fn image_frame_to_frame_data(f: image::Frame, orientation: ImageOrientation) -> Result<FrameData> {
    let (numer, denom) = f.delay().numer_denom_ms();
    let delay_ms = numer
        .checked_div(denom)
        .map(|delay| delay.max(MIN_ANIMATION_DELAY_MS))
        .unwrap_or(FALLBACK_FRAME_DELAY_MS);
    let rgba = f.into_buffer();
    let (w, h) = rgba.dimensions();
    let (w, h, pixels) = normalize_bgra(
        w,
        h,
        Bgra8Pixels::from_rgba(rgba.into_raw()).map_err(anyhow::Error::msg)?,
        orientation,
    )?;
    Ok(FrameData {
        image: DecodedImage {
            width: w,
            height: h,
            pixels,
        },
        delay_ms,
    })
}

// ── TurboJPEG 縮小デコード ───────────────────────────────────────────────────

/// JPEG → BGRA8（TurboJPEG DCT 縮小デコード）
///
/// `target_width` から最適な TurboJPEG スケールを選択してデコードする。
/// 出力サイズはスケール後の近似値であり、`target_width` と一致しない場合がある。
/// 呼び出し側で `resize_to_width` により最終サイズに揃える。
///
/// スケール選択（分母 8 固定）:
/// - orig ≥ 8×target → 1/8（最大縮小、最速）
/// - orig ≥ 4×target → 1/4
/// - orig ≥ 2×target → 1/2
/// - それ以外        → 1/1（フルサイズ）
fn decode_jpeg_for_target(
    data: &[u8],
    target_width: u32,
    quality: &ViewerQuality,
) -> Result<DecodedImage> {
    let (decompressor, header) = read_turbojpeg_header(data)?;
    let orig_w = u32::try_from(header.width).context("JPEG width exceeds u32")?;
    let orig_h = u32::try_from(header.height).context("JPEG height exceeds u32")?;
    let orientation = jpeg_orientation(data);
    let (logical_orig_w, _) = logical_dimensions(orig_w, orig_h, orientation);
    let scale = jpeg_scale_factor(logical_orig_w, target_width, quality);
    decode_jpeg_with_scale(data, decompressor, header, scale, orientation)
}

/// target_width に対して最適な TurboJPEG スケールを返す。
/// Speed / Balanced は DCT 縮小を使い、Quality / Original はフルデコードする。
/// 設計意図: libjpeg-turbo では 3/8・5/8・3/4・7/8 などの中間 DCT scale も
/// 利用できるが、総処理時間の短縮を保証しない。一方、1/4・1/2 など主要な縮小 IDCT は
/// SIMD 最適化の恩恵を受けるため、速度重視では 1/8・1/4・1/2・1/1 に限定する。
/// DCT 後の最終表示サイズ調整は fast_image_resize に任せ、「target 以上になる最小の対応
/// DCT scale」へ安易に変更しない。中間 scale の採否は JPEG decode 単体ではなく、decode +
/// RGBA 出力 + 最終 resize 全体時間で実測して判断する。
fn jpeg_scale_factor(
    orig_w: u32,
    target_w: u32,
    quality: &ViewerQuality,
) -> turbojpeg::ScalingFactor {
    if matches!(quality, ViewerQuality::Quality | ViewerQuality::Original) {
        return turbojpeg::ScalingFactor::ONE;
    }
    if target_w == 0 || orig_w <= target_w {
        return turbojpeg::ScalingFactor::ONE;
    }
    let guard_percent = match quality {
        ViewerQuality::Speed => 0,
        ViewerQuality::Balanced => 20,
        _ => 0,
    };
    let guarded_target_w = target_w
        .saturating_add(
            ((target_w.saturating_mul(guard_percent)) / 100).max((guard_percent > 0) as u32),
        )
        .min(orig_w);
    let ratio = orig_w / guarded_target_w;
    if ratio >= 8 {
        turbojpeg::ScalingFactor::ONE_EIGHTH
    } else if ratio >= 4 {
        turbojpeg::ScalingFactor::ONE_QUARTER
    } else if ratio >= 2 {
        turbojpeg::ScalingFactor::ONE_HALF
    } else {
        turbojpeg::ScalingFactor::ONE
    }
}

fn read_turbojpeg_header(
    data: &[u8],
) -> Result<(turbojpeg::Decompressor, turbojpeg::DecompressHeader)> {
    let mut decompressor = turbojpeg::Decompressor::new().context("TurboJPEG decompressor")?;
    let header = decompressor
        .read_header(data)
        .map_err(|e| anyhow::anyhow!("TurboJPEG header: {e}"))?;
    Ok((decompressor, header))
}

fn jpeg_uses_wic_fallback(colorspace: turbojpeg::Colorspace) -> bool {
    matches!(
        colorspace,
        turbojpeg::Colorspace::CMYK | turbojpeg::Colorspace::YCCK
    )
}

fn scaled_jpeg_dimension(dimension: usize, scale: turbojpeg::ScalingFactor) -> Result<usize> {
    let denom = scale.denom();
    if denom == 0 {
        anyhow::bail!("TurboJPEG scaling factor has zero denominator");
    }
    let numerator = dimension
        .checked_mul(scale.num())
        .context("JPEG scaled dimension overflow")?;
    let rounded = numerator
        .checked_add(denom - 1)
        .context("JPEG scaled dimension overflow")?;
    Ok(rounded / denom)
}

fn decode_jpeg_with_scale(
    data: &[u8],
    mut decompressor: turbojpeg::Decompressor,
    header: turbojpeg::DecompressHeader,
    requested_scale: turbojpeg::ScalingFactor,
    orientation: ImageOrientation,
) -> Result<DecodedImage> {
    use turbojpeg::{Image, PixelFormat};

    if jpeg_uses_wic_fallback(header.colorspace) {
        // TurboJPEG direct BGRA is not used for CMYK/YCCK; only those JPEG
        // colorspaces fall back to the Windows WIC color conversion path.
        let decoded = super::wic::decode_cmyk_ycck_jpeg(data)
            .context("CMYK/YCCK JPEG WIC fallback failed")?;
        return normalize_decoded_image_with_orientation(decoded, orientation);
    }
    let scale = if header.is_lossless {
        turbojpeg::ScalingFactor::ONE
    } else {
        requested_scale
    };
    decompressor
        .set_scaling_factor(scale)
        .map_err(|e| anyhow::anyhow!("TurboJPEG scaling: {e}"))?;

    let width = scaled_jpeg_dimension(header.width, scale)?;
    let height = scaled_jpeg_dimension(header.height, scale)?;
    let width_u32 = u32::try_from(width).context("JPEG width exceeds u32")?;
    let height_u32 = u32::try_from(height).context("JPEG height exceeds u32")?;
    let pitch = width.checked_mul(4).context("JPEG BGRA pitch overflow")?;
    let pixel_len = pitch
        .checked_mul(height)
        .context("JPEG BGRA buffer size overflow")?;
    let mut image = Image {
        pixels: vec![0u8; pixel_len],
        width,
        pitch,
        height,
        format: PixelFormat::BGRA,
    };
    decompressor
        .decompress(data, image.as_deref_mut())
        .map_err(|e| anyhow::anyhow!("TurboJPEG BGRA decode: {e}"))?;

    normalize_decoded_image_with_orientation(
        DecodedImage {
            width: width_u32,
            height: height_u32,
            pixels: Bgra8Pixels::from_bgra(image.pixels).map_err(anyhow::Error::msg)?,
        },
        orientation,
    )
}

// ── リサイズ ──────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug)]
enum ResizeFilter {
    Bilinear,
    Lanczos3,
}

/// BGRA8 ピクセルを target_width に縮小（アスペクト比維持）。
pub fn resize_to_width(decoded: DecodedImage, target_width: u32) -> Result<DecodedImage> {
    resize_to_width_with_filter(decoded, target_width, ResizeFilter::Bilinear)
}

fn resize_to_width_with_filter(
    decoded: DecodedImage,
    target_width: u32,
    filter: ResizeFilter,
) -> Result<DecodedImage> {
    if decoded.width == 0 || decoded.height == 0 || target_width == 0 {
        return Ok(decoded);
    }
    if decoded.width <= target_width {
        return Ok(decoded);
    }

    let target_h =
        ((decoded.height as u64 * target_width as u64) / decoded.width as u64).max(1) as u32;

    resize_to_dimensions_with_filter(decoded, target_width, target_h, filter)
}

fn resize_to_dimensions_with_filter(
    decoded: DecodedImage,
    target_width: u32,
    target_h: u32,
    filter: ResizeFilter,
) -> Result<DecodedImage> {
    use fast_image_resize::images::Image as FirImage;
    use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};

    if decoded.width == target_width && decoded.height == target_h {
        return Ok(decoded);
    }
    let src = FirImage::from_vec_u8(
        decoded.width,
        decoded.height,
        decoded.pixels.into_vec(),
        PixelType::U8x4,
    )
    .map_err(|e| anyhow::anyhow!("fir src: {e}"))?;
    let mut dst = FirImage::new(target_width, target_h, PixelType::U8x4);

    let filter_type = match filter {
        ResizeFilter::Bilinear => FilterType::Bilinear,
        ResizeFilter::Lanczos3 => FilterType::Lanczos3,
    };
    let opts = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(filter_type));
    Resizer::new()
        .resize(&src, &mut dst, &opts)
        .map_err(|e| anyhow::anyhow!("fir resize: {e}"))?;

    Ok(DecodedImage {
        width: target_width,
        height: target_h,
        pixels: Bgra8Pixels::from_bgra(dst.into_vec()).map_err(anyhow::Error::msg)?,
    })
}

// ── ビューア専用デコード ──────────────────────────────────────────────────────

/// ビューア表示用に画像をデコードし、全フレームと元サイズを返す。
///
/// - **JPEG**: 画質ごとの target / TurboJPEG DCT 縮小方針に従う
///   → フルデコードより高速化できるモードを優先
/// - **PNG / WebP / APNG など**: `decode_frames()` でデコード後に `max_tex_side` でキャップ
/// - すべてのフォーマットで `max_tex_side` を超えるフレームはリサイズ（GPU panic 防止）
/// - `ViewerFrames.orig_w/orig_h` にリサイズ前の元サイズを格納
///
/// `display_w = 0` の場合はスケーリングをスキップしてフルデコード。
pub fn decode_for_viewer_frames(
    data: &[u8],
    hint: ImageFormatHint,
    display_w: u32,
    _display_h: u32,
    quality: ViewerQuality,
    max_tex_side: u32,
    full_equivalent_w: u32,
) -> Result<ViewerFrames> {
    let fmt = resolve_fmt(data, hint);
    let cap = if max_tex_side > 0 {
        max_tex_side
    } else {
        DEFAULT_MAX_TEXTURE_SIDE
    };
    let target = effective_viewer_target_side(display_w, cap);

    match fmt {
        ImageFormatHint::Jpeg => {
            decode_jpeg_for_viewer(data, display_w, quality, cap, full_equivalent_w)
        }
        ImageFormatHint::WebP => {
            if is_animated_webp(data).unwrap_or(false) {
                decode_animated_for_viewer_frames(data, fmt, target)
            } else {
                decode_webp_for_viewer(data, target, cap, quality)
            }
        }
        ImageFormatHint::Avif => decode_avif_for_viewer(data, target, cap, quality),
        ImageFormatHint::Jxl => {
            decode_jxl_for_viewer(data, target, cap, quality, full_equivalent_w)
        }
        ImageFormatHint::Png => {
            if is_apng(data).unwrap_or(false) {
                decode_animated_for_viewer_frames(data, fmt, target)
            } else {
                decode_png_for_viewer(data, target, cap, full_equivalent_w, quality)
            }
        }
        ImageFormatHint::Gif => {
            if is_animated_gif(data).unwrap_or(false) {
                anyhow::bail!("animated GIF requires the AnimationFrameSource streaming path")
            } else {
                let image = decode_gif_first_frame(data)?;
                decode_static_image_for_viewer(image, target, cap, &quality)
            }
        }
        _ => decode_generic_for_viewer(data, fmt, target, cap, quality),
    }
}

fn lock_large_jxl_decode() -> MutexGuard<'static, ()> {
    LARGE_JXL_DECODE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn decode_jxl_static(data: &[u8]) -> Result<DecodedImage> {
    with_decoded_jxl(data, Ok)
}

/// Decode JXL on the existing Worker with no internal parallel runner. The
/// panic boundary keeps corrupt inputs on the normal image-error path. Only
/// large validated outputs hold the scoped memory permit through resize.
fn with_decoded_jxl<T>(data: &[u8], finish: impl FnOnce(DecodedImage) -> Result<T>) -> Result<T> {
    std::panic::catch_unwind(AssertUnwindSafe(|| {
        let prepared = prepare_jxl_decoder(data)?;
        let _large_decode_guard =
            (prepared.byte_len > LARGE_JXL_DECODE_BYTES).then(lock_large_jxl_decode);
        let decoded = decode_prepared_jxl(prepared)?;
        finish(decoded)
    }))
    .map_err(|_| anyhow::anyhow!("JPEG XL decoder panicked on malformed input"))?
}

struct PreparedJxlDecoder<'a> {
    decoder: jxl::api::JxlDecoder,
    input: &'a [u8],
    width: u32,
    height: u32,
    row_bytes: usize,
    byte_len: usize,
    extra_channel_count: usize,
}

fn prepare_jxl_decoder(data: &[u8]) -> Result<PreparedJxlDecoder<'_>> {
    use jxl::api::{AlphaMode, Event, JxlDecoder, JxlDecoderOptions};

    let mut options = JxlDecoderOptions::default();
    options.high_precision = false;
    options.alpha_mode = AlphaMode::Unpremultiplied;
    options.sample_limit = Some(MAX_JXL_DECODE_BYTES);
    let mut decoder = JxlDecoder::new(options);
    let mut input = data;

    match decoder
        .process(&mut input, None, None)
        .context("JPEG XL header decode")?
    {
        Event::BasicInfo => {}
        Event::NeedMoreInput { .. } => anyhow::bail!("JPEG XL header is truncated"),
        Event::Complete => anyhow::bail!("JPEG XL image has no static frame"),
        Event::FrameHeader | Event::FrameComplete { .. } => {
            anyhow::bail!("JPEG XL frame started before basic info")
        }
    }

    let info = decoder
        .basic_info()
        .context("JPEG XL basic image information is missing")?;
    anyhow::ensure!(
        info.animation.is_none(),
        "animated JPEG XL is not supported"
    );
    let (width, height) = info.size;
    let width_u32 = u32::try_from(width).context("JPEG XL width exceeds u32")?;
    let height_u32 = u32::try_from(height).context("JPEG XL height exceeds u32")?;
    anyhow::ensure!(
        width_u32 > 0 && height_u32 > 0,
        "JPEG XL has zero dimensions"
    );
    let row_bytes = width.checked_mul(4).context("JPEG XL row size overflow")?;
    let byte_len = row_bytes
        .checked_mul(height)
        .context("JPEG XL BGRA output size overflow")?;
    anyhow::ensure!(
        byte_len <= MAX_JXL_DECODE_BYTES,
        "JPEG XL full-resolution BGRA output exceeds the 256 MiB decode budget"
    );
    let extra_channel_count = info.extra_channels.len();
    Ok(PreparedJxlDecoder {
        decoder,
        input,
        width: width_u32,
        height: height_u32,
        row_bytes,
        byte_len,
        extra_channel_count,
    })
}

fn decode_prepared_jxl(mut prepared: PreparedJxlDecoder<'_>) -> Result<DecodedImage> {
    use jxl::api::{Event, JxlColorType, JxlDataFormat, JxlOutputBuffer, JxlPixelFormat};

    let mut pixels = Vec::new();
    pixels
        .try_reserve_exact(prepared.byte_len)
        .context("reserve JPEG XL BGRA output")?;
    pixels.resize(prepared.byte_len, 0);
    let pixel_format = JxlPixelFormat {
        color_type: JxlColorType::Bgra,
        color_data_format: Some(JxlDataFormat::U8 { bit_depth: 8 }),
        extra_channel_format: vec![None; prepared.extra_channel_count],
    };
    prepared
        .decoder
        .set_pixel_format(pixel_format)
        .context("configure JPEG XL BGRA8 output")?;

    let mut frame_header_seen = false;
    loop {
        let event = if frame_header_seen {
            let output =
                JxlOutputBuffer::new(&mut pixels, prepared.height as usize, prepared.row_bytes);
            let mut buffers = [output];
            prepared
                .decoder
                .process(&mut prepared.input, Some(&mut buffers), None)
        } else {
            prepared.decoder.process(&mut prepared.input, None, None)
        }
        .context("JPEG XL frame decode")?;

        match event {
            Event::FrameHeader => {
                anyhow::ensure!(!frame_header_seen, "JPEG XL has multiple visible frames");
                frame_header_seen = true;
            }
            Event::FrameComplete { has_more_frames } => {
                anyhow::ensure!(
                    frame_header_seen,
                    "JPEG XL frame completed without a header"
                );
                anyhow::ensure!(!has_more_frames, "animated JPEG XL is not supported");
                break;
            }
            Event::NeedMoreInput { .. } => anyhow::bail!("JPEG XL frame data is truncated"),
            Event::Complete => anyhow::bail!("JPEG XL image ended before its frame completed"),
            Event::BasicInfo => anyhow::bail!("JPEG XL emitted basic info more than once"),
        }
    }

    Ok(DecodedImage {
        width: prepared.width,
        height: prepared.height,
        pixels: Bgra8Pixels::from_bgra(pixels).map_err(anyhow::Error::msg)?,
    })
}

fn decode_jxl_for_viewer(
    data: &[u8],
    target: u32,
    cap: u32,
    quality: ViewerQuality,
    full_equivalent_w: u32,
) -> Result<ViewerFrames> {
    with_decoded_jxl(data, |decoded| {
        let orig_w = decoded.width;
        let orig_h = decoded.height;
        let target = if quality == ViewerQuality::Speed {
            speed_target_side(target, full_equivalent_w, orig_w.max(orig_h))
        } else {
            target
        };
        let image = apply_static_raster_quality_for_viewer(decoded, target, cap, &quality)?.image;
        Ok(ViewerFrames {
            orig_w,
            orig_h,
            frames: vec![FrameData {
                image,
                delay_ms: STATIC_FRAME_DELAY_MS,
            }],
        })
    })
}

fn speed_target_side(target: u32, full_equivalent_w: u32, source_long_side: u32) -> u32 {
    if full_equivalent_w > 0 && source_long_side >= full_equivalent_w {
        target.min(full_equivalent_w.div_ceil(2))
    } else {
        target
    }
}

/// JPEG ビューア専用デコード（JPEG のみ呼ぶ）。
fn decode_jpeg_for_viewer(
    data: &[u8],
    display_w: u32,
    quality: ViewerQuality,
    cap: u32,
    full_equivalent_w: u32,
) -> Result<ViewerFrames> {
    // 元サイズをTurboJPEGヘッダーのみ読んで取得（デコードなし）
    let (decompressor, header) = read_turbojpeg_header(data)?;
    let orig_w = u32::try_from(header.width).context("JPEG width exceeds u32")?;
    let orig_h = u32::try_from(header.height).context("JPEG height exceeds u32")?;
    let orientation = jpeg_orientation(data);
    let (logical_orig_w, logical_orig_h) = logical_dimensions(orig_w, orig_h, orientation);
    let target = match quality {
        ViewerQuality::Original if orig_w > 0 && orig_h > 0 => {
            safe_original_target_side(orig_w, orig_h, cap)
        }
        _ => effective_viewer_target_side(display_w, cap),
    };
    let target = if quality == ViewerQuality::Speed
        && !jpeg_uses_wic_fallback(header.colorspace)
        && !header.is_lossless
    {
        speed_target_side(
            target,
            full_equivalent_w,
            logical_orig_w.max(logical_orig_h),
        )
    } else {
        target
    };
    let resize_filter = jpeg_final_resize_filter(&quality);
    let correct_scaled_dimensions =
        matches!(quality, ViewerQuality::Speed | ViewerQuality::Balanced)
            && !jpeg_uses_wic_fallback(header.colorspace)
            && !header.is_lossless;

    let img = decode_jpeg_with_scale(
        data,
        decompressor,
        header,
        jpeg_scale_factor(
            orig_w.max(orig_h),
            target,
            if matches!(quality, ViewerQuality::Balanced) {
                &ViewerQuality::Speed
            } else {
                &quality
            },
        ),
        orientation,
    )?;

    let img = if correct_scaled_dimensions {
        let (width, height) = resized_dims_for_max_side(logical_orig_w, logical_orig_h, target);
        resize_to_dimensions_with_filter(img, width, height, resize_filter)?
    } else {
        resize_to_max_side_with_filter(img, target, resize_filter)?
    };
    Ok(ViewerFrames {
        orig_w: logical_orig_w,
        orig_h: logical_orig_h,
        frames: vec![FrameData {
            image: img,
            delay_ms: STATIC_FRAME_DELAY_MS,
        }],
    })
}

fn decode_webp_for_viewer(
    data: &[u8],
    target: u32,
    cap: u32,
    quality: ViewerQuality,
) -> Result<ViewerFrames> {
    let img = decode_webp(data)?;
    decode_static_image_for_viewer(img, target, cap, &quality)
}

fn decode_avif_for_viewer(
    data: &[u8],
    target: u32,
    cap: u32,
    quality: ViewerQuality,
) -> Result<ViewerFrames> {
    let img = decode_avif_static(data).with_context(|| "AVIF decode failed in viewer path")?;
    decode_static_image_for_viewer(img, target, cap, &quality)
}

fn decode_png_for_viewer(
    data: &[u8],
    target: u32,
    cap: u32,
    full_equivalent_w: u32,
    quality: ViewerQuality,
) -> Result<ViewerFrames> {
    if matches!(quality, ViewerQuality::Speed | ViewerQuality::Balanced)
        && let Some(result) = decode_png_half_rows(data, target, full_equivalent_w, quality)?
    {
        return Ok(result);
    }
    let dyn_img = image::load_from_memory(data).context("PNG image decode")?;
    let rgba = dyn_img.into_rgba8();
    let (physical_w, physical_h) = rgba.dimensions();

    let mut img = normalize_decoded_image(
        data,
        ImageFormatHint::Png,
        DecodedImage {
            width: physical_w,
            height: physical_h,
            pixels: Bgra8Pixels::from_rgba(rgba.into_raw()).map_err(anyhow::Error::msg)?,
        },
    )?;
    let orig_w = img.width;
    let orig_h = img.height;

    let target = if quality == ViewerQuality::Speed {
        speed_target_side(target, full_equivalent_w, orig_w.max(orig_h))
    } else {
        target
    };

    // Static raster 向け viewer quality pipeline。
    // Speed / Balanced は安全な場合のみ 2x2 平均の事前 1/2 縮小を使い、
    // Quality / Original は事前縮小なしでそのまま最終リサイズへ進む。
    let prescale_started = Instant::now();
    let before_w = img.width;
    let before_h = img.height;
    let quality_result = apply_static_raster_quality_for_viewer(img, target, cap, &quality)?;
    img = quality_result.image;
    if quality_result.prescale_applied {
        tracing::trace!(
            before_w,
            before_h,
            after_w = img.width,
            after_h = img.height,
            target,
            quality = ?quality,
            prescale_mode = quality_result.prescale_mode,
            prescale_ms = prescale_started.elapsed().as_millis(),
            "viewer_loader: png prescale applied"
        );
    }

    Ok(ViewerFrames {
        orig_w,
        orig_h,
        frames: vec![FrameData {
            image: img,
            delay_ms: STATIC_FRAME_DELAY_MS,
        }],
    })
}

/// Decode eligible PNG layouts directly into the existing half-size BGRA prescale image.
fn decode_png_half_rows(
    data: &[u8],
    target: u32,
    full_equivalent_w: u32,
    quality: ViewerQuality,
) -> Result<Option<ViewerFrames>> {
    // IHDR provides a cheap eligibility check before constructing a second decoder.
    if data.len() < 29 || &data[..8] != b"\x89PNG\r\n\x1a\n" || &data[12..16] != b"IHDR" {
        return Ok(None);
    }
    let width = u32::from_be_bytes(data[16..20].try_into().expect("IHDR width"));
    let height = u32::from_be_bytes(data[20..24].try_into().expect("IHDR height"));
    let target = if quality == ViewerQuality::Speed {
        speed_target_side(target, full_equivalent_w, width.max(height))
    } else {
        target
    };
    if data[24] != 8
        || !matches!(data[25], 0 | 2 | 3 | 4 | 6)
        || data[28] != 0
        || width % 2 != 0
        || height % 2 != 0
        || static_raster_prescale_half_mode_for_viewer(width, height, target, &quality).is_none()
        || for_image_hint(data, ImageFormatHint::Png) != ImageOrientation::Normal
    {
        return Ok(None);
    }
    let prescale_started = Instant::now();
    // Match `image::ImageReader::decode`'s default allocation limit. The PNG
    // crate limit covers allocations made by its decoder, while this path also
    // owns row and output buffers that the PNG limit cannot account for.
    let max_alloc = image::Limits::default()
        .max_alloc
        .context("PNG decode allocation limit is unavailable")?;
    let max_alloc = usize::try_from(max_alloc).context("PNG decode allocation limit overflow")?;
    let mut decoder =
        png::Decoder::new_with_limits(Cursor::new(data), png::Limits { bytes: max_alloc });
    decoder.set_transformations(png::Transformations::EXPAND);
    let mut reader = match decoder.read_info() {
        Ok(reader) => reader,
        Err(_) => return Ok(None),
    };
    let info = reader.info();
    let (width, height) = (info.width, info.height);
    if info.interlaced
        || info.animation_control.is_some()
        || info.bit_depth != png::BitDepth::Eight
        || width % 2 != 0
        || height % 2 != 0
    {
        return Ok(None);
    }
    let target = if quality == ViewerQuality::Speed {
        speed_target_side(target, full_equivalent_w, width.max(height))
    } else {
        target
    };
    if static_raster_prescale_half_mode_for_viewer(width, height, target, &quality).is_none() {
        return Ok(None);
    }
    let (channels, layout) = match reader.output_color_type() {
        (png::ColorType::Grayscale, png::BitDepth::Eight) => (1, PngRowLayout::Grayscale),
        (png::ColorType::GrayscaleAlpha, png::BitDepth::Eight) => (2, PngRowLayout::GrayscaleAlpha),
        (png::ColorType::Rgb, png::BitDepth::Eight) => (3, PngRowLayout::Rgb),
        (png::ColorType::Rgba, png::BitDepth::Eight) => (4, PngRowLayout::Rgba),
        _ => return Ok(None),
    };
    let Some(decoded_len) = reader.output_buffer_size() else {
        return Ok(None);
    };
    if decoded_len > max_alloc {
        // Let the established ImageReader path return its normal limit error.
        return Ok(None);
    }
    let row_len = (width as usize)
        .checked_mul(channels)
        .context("PNG row overflow")?;
    let out_len = (width as usize / 2)
        .checked_mul(height as usize / 2)
        .and_then(|v| v.checked_mul(4))
        .context("PNG output overflow")?;
    let caller_buffer_len = row_len
        .checked_add(out_len)
        .context("PNG row and output buffer overflow")?;
    if row_len > max_alloc || out_len > max_alloc || caller_buffer_len > max_alloc {
        // This fast-path scratch-buffer budget does not change the normal
        // decoder's acceptance or error behavior.
        return Ok(None);
    }
    let mut first_row = Vec::new();
    first_row
        .try_reserve_exact(row_len)
        .context("PNG row buffer allocation failed")?;
    first_row.resize(row_len, 0);
    let mut output = Vec::new();
    output
        .try_reserve_exact(out_len)
        .context("PNG half-size output allocation failed")?;
    for _ in 0..height / 2 {
        {
            let first = reader
                .next_row()
                .context("PNG row decode")?
                .context("missing PNG row")?;
            anyhow::ensure!(first.data().len() == row_len, "unexpected PNG row length");
            first_row.copy_from_slice(first.data());
        }
        let second = reader
            .next_row()
            .context("PNG row decode")?
            .context("missing PNG row")?;
        let second = second.data();
        anyhow::ensure!(second.len() == row_len, "unexpected PNG row length");
        match layout {
            PngRowLayout::Rgb => {
                for x in 0..width as usize / 2 {
                    let offset = x * 6;
                    for channel in [2, 1, 0] {
                        let sum = first_row[offset + channel] as u16
                            + first_row[offset + 3 + channel] as u16
                            + second[offset + channel] as u16
                            + second[offset + 3 + channel] as u16;
                        output.push(((sum + 2) / 4) as u8);
                    }
                    output.push(255);
                }
            }
            PngRowLayout::Rgba => {
                for x in 0..width as usize / 2 {
                    let offset = x * 8;
                    for channel in [2, 1, 0] {
                        let sum = first_row[offset + channel] as u16
                            + first_row[offset + 4 + channel] as u16
                            + second[offset + channel] as u16
                            + second[offset + 4 + channel] as u16;
                        output.push(((sum + 2) / 4) as u8);
                    }
                    let sum = first_row[offset + 3] as u16
                        + first_row[offset + 7] as u16
                        + second[offset + 3] as u16
                        + second[offset + 7] as u16;
                    output.push(((sum + 2) / 4) as u8);
                }
            }
            PngRowLayout::Grayscale => {
                for x in 0..width as usize / 2 {
                    let offset = x * 2;
                    let gray = average_png_2x2(&first_row, second, offset, channels, 0);
                    output.extend_from_slice(&[gray, gray, gray, 255]);
                }
            }
            PngRowLayout::GrayscaleAlpha => {
                for x in 0..width as usize / 2 {
                    let offset = x * 2 * channels;
                    let gray = average_png_2x2(&first_row, second, offset, channels, 0);
                    let alpha = average_png_2x2(&first_row, second, offset, channels, 1);
                    output.extend_from_slice(&[gray, gray, gray, alpha]);
                }
            }
        }
    }
    reader.finish().context("PNG finish")?;
    let image = DecodedImage {
        width: width / 2,
        height: height / 2,
        pixels: Bgra8Pixels::from_bgra(output).map_err(anyhow::Error::msg)?,
    };
    let image = resize_to_max_side_with_filter(
        image,
        target,
        static_raster_resize_filter_for_viewer(&quality),
    )?;
    tracing::trace!(
        before_w = width,
        before_h = height,
        after_w = image.width,
        after_h = image.height,
        target,
        quality = ?quality,
        prescale_mode = "average2x2",
        prescale_ms = prescale_started.elapsed().as_millis(),
        "viewer_loader: png prescale applied"
    );
    Ok(Some(ViewerFrames {
        orig_w: width,
        orig_h: height,
        frames: vec![FrameData {
            image,
            delay_ms: STATIC_FRAME_DELAY_MS,
        }],
    }))
}

#[derive(Clone, Copy, Debug)]
enum PngRowLayout {
    Grayscale,
    GrayscaleAlpha,
    Rgb,
    Rgba,
}

#[inline]
fn average_png_2x2(
    first: &[u8],
    second: &[u8],
    offset: usize,
    channels: usize,
    channel: usize,
) -> u8 {
    ((first[offset + channel] as u16
        + first[offset + channels + channel] as u16
        + second[offset + channel] as u16
        + second[offset + channels + channel] as u16
        + 2)
        / 4) as u8
}

#[derive(Clone, Copy, Debug)]
enum StaticRasterPrescaleHalfMode {
    Average2x2,
}

impl StaticRasterPrescaleHalfMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Average2x2 => "average2x2",
        }
    }
}

struct StaticRasterViewerQualityResult {
    image: DecodedImage,
    prescale_applied: bool,
    prescale_mode: &'static str,
}

fn static_raster_resize_filter_for_viewer(quality: &ViewerQuality) -> ResizeFilter {
    match quality {
        ViewerQuality::Speed => ResizeFilter::Bilinear,
        ViewerQuality::Balanced | ViewerQuality::Quality | ViewerQuality::Original => {
            ResizeFilter::Lanczos3
        }
    }
}

/// PNG / 静止ラスターの事前 1/2 縮小の方式を返す。
///
/// Speed / Balanced のみ対象。半分にしても最終 target を下回らない場合だけ許可する。
/// Quality / Original は事前縮小しない。
fn static_raster_prescale_half_mode_for_viewer(
    width: u32,
    height: u32,
    max_side: u32,
    quality: &ViewerQuality,
) -> Option<StaticRasterPrescaleHalfMode> {
    if width < 2 || height < 2 || max_side == 0 {
        return None;
    }
    if width <= max_side && height <= max_side {
        return None;
    }

    let target_w = if width >= height {
        max_side
    } else {
        ((width as u64 * max_side as u64) / height as u64).max(1) as u32
    };
    let target_h = if height >= width {
        max_side
    } else {
        ((height as u64 * max_side as u64) / width as u64).max(1) as u32
    };

    match quality {
        ViewerQuality::Original | ViewerQuality::Quality => None,
        ViewerQuality::Speed | ViewerQuality::Balanced => {
            if (width / 2) >= target_w && (height / 2) >= target_h {
                Some(StaticRasterPrescaleHalfMode::Average2x2)
            } else {
                None
            }
        }
    }
}

fn apply_static_raster_quality_for_viewer(
    mut decoded: DecodedImage,
    display_target_side: u32,
    max_tex_side: u32,
    quality: &ViewerQuality,
) -> Result<StaticRasterViewerQualityResult> {
    let target_max_side = static_raster_target_max_side_for_viewer(
        display_target_side,
        decoded.width,
        decoded.height,
        max_tex_side,
        quality,
    );
    let prescale_mode = static_raster_prescale_half_mode_for_viewer(
        decoded.width,
        decoded.height,
        target_max_side,
        quality,
    );
    if let Some(StaticRasterPrescaleHalfMode::Average2x2) = prescale_mode {
        decoded = prescale_bgra_half_average(decoded)?;
    }

    let resize_filter = static_raster_resize_filter_for_viewer(quality);
    let image = resize_to_max_side_with_filter(decoded, target_max_side, resize_filter)?;
    Ok(StaticRasterViewerQualityResult {
        image,
        prescale_applied: prescale_mode.is_some(),
        prescale_mode: prescale_mode
            .map(StaticRasterPrescaleHalfMode::as_str)
            .unwrap_or("none"),
    })
}

fn static_raster_target_max_side_for_viewer(
    display_target_side: u32,
    src_w: u32,
    src_h: u32,
    max_tex_side: u32,
    quality: &ViewerQuality,
) -> u32 {
    match quality {
        ViewerQuality::Original => safe_original_target_side(src_w, src_h, max_tex_side),
        _ => display_target_side.max(1),
    }
}

/// BGRA8 を 2x2 平均で 1/2 縮小する。
///
/// PNG decode 後の巨大 BGRA に対する後段 resize 負荷を下げるための軽量な事前縮小。
/// odd サイズの場合は最後の 1px 行/列を切り捨てるが、呼び出し側で最終サイズを
/// 下回らない条件を確認してから使う。
fn prescale_bgra_half_average(decoded: DecodedImage) -> Result<DecodedImage> {
    if decoded.width < 2 || decoded.height < 2 {
        return Ok(decoded);
    }

    let src_w = decoded.width as usize;
    let src_h = decoded.height as usize;
    let dst_w = src_w / 2;
    let dst_h = src_h / 2;
    let mut pixels = vec![0u8; dst_w * dst_h * 4];

    for y in 0..dst_h {
        let sy = y * 2;
        for x in 0..dst_w {
            let sx = x * 2;
            let dst = (y * dst_w + x) * 4;
            for c in 0..4 {
                let p00 = decoded.pixels[((sy * src_w + sx) * 4) + c] as u16;
                let p01 = decoded.pixels[((sy * src_w + sx + 1) * 4) + c] as u16;
                let p10 = decoded.pixels[(((sy + 1) * src_w + sx) * 4) + c] as u16;
                let p11 = decoded.pixels[(((sy + 1) * src_w + sx + 1) * 4) + c] as u16;
                pixels[dst + c] = ((p00 + p01 + p10 + p11 + 2) / 4) as u8;
            }
        }
    }

    Ok(DecodedImage {
        width: dst_w as u32,
        height: dst_h as u32,
        pixels: Bgra8Pixels::from_bgra(pixels).map_err(anyhow::Error::msg)?,
    })
}

fn decode_generic_for_viewer(
    data: &[u8],
    fmt: ImageFormatHint,
    target: u32,
    cap: u32,
    quality: ViewerQuality,
) -> Result<ViewerFrames> {
    let img = decode(data, fmt)?;
    decode_static_image_for_viewer(img, target, cap, &quality)
}

fn decode_animated_for_viewer_frames(
    data: &[u8],
    fmt: ImageFormatHint,
    target: u32,
) -> Result<ViewerFrames> {
    let frames = decode_frames(data, fmt)?;
    let (orig_w, orig_h) = frames
        .first()
        .map(|f| (f.image.width, f.image.height))
        .unwrap_or((0, 0));
    let frames = frames
        .into_iter()
        .map(|f| -> Result<FrameData> {
            let image = resize_to_max_side(f.image, target)?;
            Ok(FrameData {
                image,
                delay_ms: f.delay_ms,
            })
        })
        .collect::<Result<Vec<_>>>()?;

    Ok(ViewerFrames {
        frames,
        orig_w,
        orig_h,
    })
}

fn decode_static_image_for_viewer(
    img: DecodedImage,
    target: u32,
    cap: u32,
    quality: &ViewerQuality,
) -> Result<ViewerFrames> {
    let orig_w = img.width;
    let orig_h = img.height;
    let quality_result = apply_static_raster_quality_for_viewer(img, target, cap, quality)?;
    let img = quality_result.image;
    Ok(ViewerFrames {
        orig_w,
        orig_h,
        frames: vec![FrameData {
            image: img,
            delay_ms: STATIC_FRAME_DELAY_MS,
        }],
    })
}

/// `display_w` と GPU 上限 `cap` の両方を考慮した有効ターゲット幅を返す。
/// display_w = 0 のときはキャップのみ適用。
fn effective_target(display_w: u32, cap: u32) -> u32 {
    if display_w > 0 {
        display_w.min(cap)
    } else {
        cap
    }
}

/// 表示幅と GPU 上限から、ビューア向けの target 辺を返す。
fn effective_viewer_target_side(display_w: u32, cap: u32) -> u32 {
    effective_target(display_w, cap).max(1)
}

fn jpeg_final_resize_filter(quality: &ViewerQuality) -> ResizeFilter {
    match quality {
        ViewerQuality::Speed => ResizeFilter::Bilinear,
        ViewerQuality::Balanced | ViewerQuality::Quality | ViewerQuality::Original => {
            ResizeFilter::Lanczos3
        }
    }
}

const ORIGINAL_BGRA_MAX_BYTES: u64 = 128 * 1024 * 1024;
const ORIGINAL_BGRA_MAX_PIXELS: u64 = ORIGINAL_BGRA_MAX_BYTES / 4;

fn safe_original_target_side(orig_w: u32, orig_h: u32, cap: u32) -> u32 {
    if orig_w == 0 || orig_h == 0 {
        return cap.max(1);
    }

    let upper = cap.max(1).min(orig_w.max(orig_h).max(1));
    let mut lo = 1u32;
    let mut hi = upper;
    let mut best = 1u32;
    while lo <= hi {
        let mid = lo + (hi - lo) / 2;
        if safe_original_target_fits(orig_w, orig_h, mid, cap) {
            best = mid;
            lo = mid.saturating_add(1);
        } else {
            hi = mid.saturating_sub(1);
        }
    }
    best.max(1)
}

fn safe_original_target_fits(orig_w: u32, orig_h: u32, target_side: u32, cap: u32) -> bool {
    let (w, h) = resized_dims_for_max_side(orig_w, orig_h, target_side);
    let cap = cap.max(1);
    let pixels = (w as u128).saturating_mul(h as u128);
    let bgra_bytes = pixels.saturating_mul(4);
    w <= cap
        && h <= cap
        && pixels <= ORIGINAL_BGRA_MAX_PIXELS as u128
        && bgra_bytes <= ORIGINAL_BGRA_MAX_BYTES as u128
}

fn resized_dims_for_max_side(orig_w: u32, orig_h: u32, target_side: u32) -> (u32, u32) {
    if orig_w == 0 || orig_h == 0 || target_side == 0 {
        return (0, 0);
    }
    if orig_w >= orig_h {
        let w = target_side.min(orig_w);
        let h = ((orig_h as u64 * w as u64) / orig_w as u64).max(1) as u32;
        (w, h)
    } else {
        let h = target_side.min(orig_h);
        let w = ((orig_w as u64 * h as u64) / orig_h as u64).max(1) as u32;
        (w, h)
    }
}

/// 最大辺が `max_side` を超える場合にアスペクト比を維持しながら縮小する。
///
/// GPU テクスチャサイズ上限（`wgpu::Limits::max_texture_dimension_2d`、通常 8192）を
/// 超えると `ctx.load_texture()` が panic するため、アップロード前に呼ぶ。
/// 上限以下の画像はそのまま返す（コピーなし）。
pub fn resize_to_max_side(decoded: DecodedImage, max_side: u32) -> Result<DecodedImage> {
    resize_to_max_side_with_filter(decoded, max_side, ResizeFilter::Bilinear)
}

fn resize_to_max_side_with_filter(
    decoded: DecodedImage,
    max_side: u32,
    filter: ResizeFilter,
) -> Result<DecodedImage> {
    if decoded.width == 0 || decoded.height == 0 || max_side == 0 {
        return Ok(decoded);
    }
    if decoded.width <= max_side && decoded.height <= max_side {
        return Ok(decoded);
    }
    // 長辺を max_side にするための target_width を計算
    let target_w = if decoded.width >= decoded.height {
        max_side
    } else {
        // 高さが長辺: 高さ → max_side になるときの幅を求める
        ((decoded.width as u64 * max_side as u64) / decoded.height as u64).max(1) as u32
    };
    resize_to_width_with_filter(decoded, target_w, filter)
}

// ── WebP エンコード ───────────────────────────────────────────────────────────

/// BGRA8 → WebP lossy (quality=80)。サムネイルキャッシュ用。
pub fn encode_webp(decoded: &DecodedImage) -> Result<Vec<u8>> {
    encode_webp_bgra(&decoded.pixels, decoded.width, decoded.height)
}

struct WebPEncodedBuffer(*mut u8);

impl Drop for WebPEncodedBuffer {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { libwebp_sys::WebPFree(self.0.cast()) };
        }
    }
}

fn encode_webp_bgra(pixels: &Bgra8Pixels, width: u32, height: u32) -> Result<Vec<u8>> {
    use std::ffi::c_int;
    use std::ptr;

    anyhow::ensure!(
        width > 0 && height > 0,
        "WebP output dimensions must be nonzero"
    );
    let stride = width.checked_mul(4).context("WebP BGRA stride overflow")?;
    let expected_len = usize::try_from(stride)
        .ok()
        .and_then(|stride| usize::try_from(height).ok()?.checked_mul(stride))
        .context("WebP BGRA input size overflow")?;
    anyhow::ensure!(
        pixels.len() == expected_len,
        "WebP BGRA input size mismatch"
    );
    let width = c_int::try_from(width).context("WebP width exceeds libwebp limit")?;
    let height = c_int::try_from(height).context("WebP height exceeds libwebp limit")?;
    let stride = c_int::try_from(stride).context("WebP stride exceeds libwebp limit")?;
    let mut output = ptr::null_mut();
    let output_len = unsafe {
        libwebp_sys::WebPEncodeBGRA(pixels.as_ptr(), width, height, stride, 80.0, &mut output)
    };
    let output = WebPEncodedBuffer(output);
    if output.0.is_null() || output_len == 0 {
        anyhow::bail!("WebP BGRA encode failed");
    }
    let output_len = isize::try_from(output_len).context("WebP output exceeds slice size limit")?;
    let encoded = unsafe { std::slice::from_raw_parts(output.0, output_len as usize).to_vec() };
    Ok(encoded)
}
