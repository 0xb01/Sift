use crate::bitmap::Frame;
use crate::{cache, frame_ratios};
use std::path::Path;
use std::sync::OnceLock;
use windows::Win32::Foundation::{BOOL, E_FAIL};
use windows::Win32::Media::MediaFoundation::{
    IMF2DBuffer, IMFAttributes, IMFMediaBuffer, IMFRateControl, IMFSourceReader,
    MFCreateAttributes, MFCreateMFByteStreamOnStream, MFCreateMediaType,
    MFCreateSourceReaderFromByteStream, MFCreateSourceReaderFromURL, MFMediaType_Video, MFStartup,
    MFVideoFormat_RGB32, MFSTARTUP_NOSOCKET, MF_LOW_LATENCY, MF_MT_DEFAULT_STRIDE,
    MF_MT_FRAME_SIZE, MF_MT_GEOMETRIC_APERTURE, MF_MT_MAJOR_TYPE,
    MF_MT_MINIMUM_DISPLAY_APERTURE, MF_MT_SUBTYPE, MF_PD_DURATION, MF_RATE_CONTROL_SERVICE,
    MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED,
    MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READER_ALL_STREAMS,
    MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_VERSION,
};
use windows::Win32::System::Com::IStream;
use windows_core::{Error, Interface, Result, GUID, HSTRING, PROPVARIANT};

static MF_INIT: OnceLock<std::result::Result<(), windows_core::HRESULT>> = OnceLock::new();

/// Initializes Media Foundation once per process.
/// Avoiding per-call `MFShutdown()` prevents global MF platform lock stalls across parallel
/// `dllhost.exe` thumbnail worker threads.
fn ensure_mf_started() -> Result<()> {
    let res = MF_INIT.get_or_init(|| unsafe {
        MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET).map_err(|e| e.code())
    });
    match *res {
        Ok(()) => Ok(()),
        Err(hr) => Err(Error::from(hr)),
    }
}

/// Requests keyframe-only (thinned) delivery when supported by the demuxer so seeking to 50%
/// decodes a single keyframe instead of hundreds of intermediate delta frames.
fn enable_keyframe_thinning(reader: &IMFSourceReader) {
    unsafe {
        let mut rate_ptr: *mut std::ffi::c_void = std::ptr::null_mut();
        if reader
            .GetServiceForStream(
                MF_SOURCE_READER_MEDIASOURCE.0 as u32,
                &MF_RATE_CONTROL_SERVICE,
                &IMFRateControl::IID,
                &mut rate_ptr,
            )
            .is_ok()
            && !rate_ptr.is_null()
        {
            let rate = IMFRateControl::from_raw(rate_ptr);
            let _ = rate.SetRate(BOOL(1), 1.0);
        }
    }
}

#[derive(Clone, Copy)]
struct VideoDims {
    width: u32,
    height: u32,
    stride: i32,
    crop_x: u32,
    crop_y: u32,
    crop_w: u32,
    crop_h: u32,
}

fn create_reader_attributes() -> Result<IMFAttributes> {
    unsafe {
        let mut attrs: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attrs, 3)?;
        let attrs = attrs.ok_or_else(|| Error::from(E_FAIL))?;
        attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
        let _ = attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1);
        let _ = attrs.SetUINT32(&MF_LOW_LATENCY, 1);
        Ok(attrs)
    }
}

fn query_display_aperture(
    mt: &windows::Win32::Media::MediaFoundation::IMFMediaType,
    coded_w: u32,
    coded_h: u32,
) -> (u32, u32, u32, u32) {
    // MFVideoArea layout: OffsetX (fract: u16, value: i16), OffsetY (fract: u16, value: i16), Area (cx: i32, cy: i32)
    let mut blob = [0u8; 16];
    for key in [&MF_MT_MINIMUM_DISPLAY_APERTURE, &MF_MT_GEOMETRIC_APERTURE] {
        let mut size = 0u32;
        if unsafe { mt.GetBlob(key, &mut blob, Some(&mut size)) }.is_ok() && size >= 16 {
            let ox = i16::from_le_bytes([blob[2], blob[3]]).max(0) as u32;
            let oy = i16::from_le_bytes([blob[6], blob[7]]).max(0) as u32;
            let cx = i32::from_le_bytes([blob[8], blob[9], blob[10], blob[11]]);
            let cy = i32::from_le_bytes([blob[12], blob[13], blob[14], blob[15]]);
            if cx > 0 && cy > 0 {
                let cw = cx as u32;
                let ch = cy as u32;
                if ox + cw <= coded_w && oy + ch <= coded_h {
                    return (ox, oy, cw, ch);
                }
            }
        }
    }
    (0, 0, coded_w, coded_h)
}

fn query_video_dims(reader: &IMFSourceReader) -> Result<VideoDims> {
    unsafe {
        let mt = reader.GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32)?;
        let frame_size = mt.GetUINT64(&MF_MT_FRAME_SIZE)?;
        let width = (frame_size >> 32) as u32;
        let height = (frame_size & 0xFFFF_FFFF) as u32;
        let stride = mt
            .GetUINT32(&MF_MT_DEFAULT_STRIDE)
            .map(|s| s as i32)
            .unwrap_or((width * 4) as i32);
        let (crop_x, crop_y, crop_w, crop_h) = query_display_aperture(&mt, width, height);
        Ok(VideoDims {
            width,
            height,
            stride,
            crop_x,
            crop_y,
            crop_w,
            crop_h,
        })
    }
}

fn configure_rgb32(reader: &IMFSourceReader) -> Result<VideoDims> {
    unsafe {
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        reader.SetStreamSelection(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, true)?;

        let mt = MFCreateMediaType()?;
        mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        mt.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
        reader.SetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, None, &mt)?;

        query_video_dims(reader)
    }
}

fn get_duration_100ns(reader: &IMFSourceReader) -> Option<i64> {
    unsafe {
        let prop = reader
            .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
            .ok()?;
        if let Ok(v) = u64::try_from(&prop) {
            return i64::try_from(v).ok();
        }
        i64::try_from(&prop).ok()
    }
}

// Helper constant not always re-exported as enum in all windows versions
const MF_SOURCE_READER_MEDIASOURCE: windows::Win32::Media::MediaFoundation::MF_SOURCE_READER_CONTROL_FLAG =
    windows::Win32::Media::MediaFoundation::MF_SOURCE_READER_CONTROL_FLAG(0xFFFFFFFFu32 as i32);

fn compute_fit_size(src_w: u32, src_h: u32, max_dim: u32) -> (u32, u32) {
    if src_w == 0 || src_h == 0 || max_dim == 0 {
        return (src_w.max(1), src_h.max(1));
    }
    let max_side = src_w.max(src_h);
    if max_side <= max_dim {
        return (src_w, src_h);
    }
    let scale = max_dim as f64 / max_side as f64;
    let dst_w = ((src_w as f64 * scale).round() as u32).max(1);
    let dst_h = ((src_h as f64 * scale).round() as u32).max(1);
    (dst_w, dst_h)
}

fn copy_buffer_to_frame(buf: &IMFMediaBuffer, dims: VideoDims, max_dim: u32) -> Result<Frame> {
    let src_w = dims.crop_w as usize;
    let src_h = dims.crop_h as usize;
    let cx = dims.crop_x as usize;
    let cy = dims.crop_y as usize;
    let coded_h = dims.height as usize;
    let (dst_w_u32, dst_h_u32) = compute_fit_size(dims.crop_w, dims.crop_h, max_dim);
    let dst_w = dst_w_u32 as usize;
    let dst_h = dst_h_u32 as usize;
    let mut bgra = vec![0u8; dst_w * dst_h * 4];

    unsafe {
        if let Ok(buf2d) = buf.cast::<IMF2DBuffer>() {
            let mut scanline0: *mut u8 = std::ptr::null_mut();
            let mut pitch: i32 = 0;
            buf2d.Lock2D(&mut scanline0, &mut pitch)?;
            sample_strided(scanline0, pitch, cx, cy, src_w, src_h, dst_w, dst_h, &mut bgra);
            let _ = buf2d.Unlock2D();
        } else {
            let mut data: *mut u8 = std::ptr::null_mut();
            let mut cur_len: u32 = 0;
            buf.Lock(&mut data, None, Some(&mut cur_len))?;
            let min_needed = (dims.width as usize) * 4 * coded_h;
            if (cur_len as usize) >= min_needed {
                if dims.stride >= 0 {
                    sample_strided(data, dims.stride, cx, cy, src_w, src_h, dst_w, dst_h, &mut bgra);
                } else {
                    let abs_stride = (-dims.stride) as usize;
                    let start = data.add(abs_stride * (coded_h - 1));
                    sample_strided(start, dims.stride, cx, cy, src_w, src_h, dst_w, dst_h, &mut bgra);
                }
            }
            let _ = buf.Unlock();
        }
    }

    Ok(Frame {
        width: dst_w_u32,
        height: dst_h_u32,
        bgra,
    })
}

/// Samples & downscales directly from MF's locked strided buffer using fixed-point bilinear math.
/// Avoids multi-MB full-frame copies on 1080p/4K video.
unsafe fn sample_strided(
    scanline0: *const u8,
    pitch: i32,
    crop_x: usize,
    crop_y: usize,
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
    dst: &mut [u8],
) { unsafe {
    let x_off = crop_x * 4;
    if src_w == dst_w && src_h == dst_h {
        let row_bytes = dst_w * 4;
        for y in 0..dst_h {
            let src_row = scanline0
                .offset((crop_y + y) as isize * pitch as isize)
                .add(x_off);
            let dst_row = &mut dst[y * row_bytes..(y + 1) * row_bytes];
            std::ptr::copy_nonoverlapping(src_row, dst_row.as_mut_ptr(), row_bytes);
            for px in dst_row.chunks_exact_mut(4) {
                px[3] = 0xFF;
            }
        }
        return;
    }

    let pitch_isize = pitch as isize;
    let x_step = ((src_w as u64) << 16) / (dst_w as u64);
    let y_step = ((src_h as u64) << 16) / (dst_h as u64);
    let max_x = src_w - 1;
    let max_y = src_h - 1;

    for dy in 0..dst_h {
        let sy_fp = dy as u64 * y_step + (y_step >> 1);
        let sy0 = ((sy_fp >> 16) as usize).min(max_y);
        let sy1 = (sy0 + 1).min(max_y);
        let fy = ((sy_fp & 0xFFFF) >> 8) as u32; // 0..255
        let inv_fy = 256 - fy;

        let row0 = scanline0.offset((crop_y + sy0) as isize * pitch_isize).add(x_off);
        let row1 = scanline0.offset((crop_y + sy1) as isize * pitch_isize).add(x_off);
        let dst_row = &mut dst[dy * dst_w * 4..(dy + 1) * dst_w * 4];

        for dx in 0..dst_w {
            let sx_fp = dx as u64 * x_step + (x_step >> 1);
            let sx0 = ((sx_fp >> 16) as usize).min(max_x);
            let sx1 = (sx0 + 1).min(max_x);
            let fx = ((sx_fp & 0xFFFF) >> 8) as u32;
            let inv_fx = 256 - fx;

            let w00 = inv_fx * inv_fy;
            let w10 = fx * inv_fy;
            let w01 = inv_fx * fy;
            let w11 = fx * fy;

            let p00 = row0.add(sx0 * 4);
            let p10 = row0.add(sx1 * 4);
            let p01 = row1.add(sx0 * 4);
            let p11 = row1.add(sx1 * 4);

            let out = &mut dst_row[dx * 4..dx * 4 + 4];
            for c in 0..3 {
                let v = *p00.add(c) as u32 * w00
                    + *p10.add(c) as u32 * w10
                    + *p01.add(c) as u32 * w01
                    + *p11.add(c) as u32 * w11;
                out[c] = ((v + 32768) >> 16) as u8;
            }
            out[3] = 0xFF;
        }
    }
}}

fn read_frame_at(
    reader: &IMFSourceReader,
    pos_100ns: i64,
    dims: &mut VideoDims,
    max_dim: u32,
) -> Result<Frame> {
    unsafe {
        if pos_100ns > 0 {
            let pos = PROPVARIANT::from(pos_100ns);
            let _ = reader.SetCurrentPosition(&GUID::zeroed(), &pos);
        }

        for _ in 0..32 {
            let mut flags = 0u32;
            let mut sample = None;
            reader.ReadSample(
                MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                0,
                None,
                Some(&mut flags),
                None,
                Some(&mut sample),
            )?;

            if (flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32) != 0 {
                *dims = query_video_dims(reader)?;
            }

            if let Some(sample) = sample {
                let buf = sample.ConvertToContiguousBuffer()?;
                return copy_buffer_to_frame(&buf, *dims, max_dim);
            }

            if (flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0 {
                break;
            }
        }
    }
    Err(Error::from(E_FAIL))
}

fn extract_from_reader(reader: &IMFSourceReader, ratios: &[f64], max_dim: u32) -> Result<Vec<Frame>> {
    let mut dims = configure_rgb32(reader)?;
    enable_keyframe_thinning(reader);
    let duration = get_duration_100ns(reader).unwrap_or(0);
    let mut frames = Vec::with_capacity(ratios.len());

    for &ratio in ratios {
        let target = if duration > 0 {
            ((duration as f64) * ratio.clamp(0.0, 0.98)) as i64
        } else {
            0
        };

        let frame = match read_frame_at(reader, target, &mut dims, max_dim) {
            Ok(f) => f,
            Err(_) if target > 0 => read_frame_at(reader, 0, &mut dims, max_dim)?,
            Err(e) => return Err(e),
        };
        frames.push(frame);
    }

    Ok(frames)
}

/// Extracts single frame at `ratio` (e.g. 0.50 = 3rd of 5 frames) from a COM `IStream`.
/// Used by `sift-thumb` COM `IThumbnailProvider` inside Explorer's isolated host.
pub fn extract_frame_from_stream(stream: &IStream, ratio: f64, max_dim: u32) -> Result<Frame> {
    ensure_mf_started()?;
    let attrs = create_reader_attributes()?;
    let reader = unsafe {
        let byte_stream = MFCreateMFByteStreamOnStream(stream)?;
        MFCreateSourceReaderFromByteStream(&byte_stream, &attrs)?
    };
    let mut frames = extract_from_reader(&reader, &[ratio], max_dim)?;
    frames.pop().ok_or_else(|| Error::from(E_FAIL))
}

/// Extracts single frame at `ratio` from a local video file path.
pub fn extract_frame_from_path(path: &Path, ratio: f64, max_dim: u32) -> Result<Frame> {
    ensure_mf_started()?;
    let attrs = create_reader_attributes()?;
    let url = HSTRING::from(path.as_os_str());
    let reader = unsafe { MFCreateSourceReaderFromURL(&url, &attrs)? };
    let mut frames = extract_from_reader(&reader, &[ratio], max_dim)?;
    frames.pop().ok_or_else(|| Error::from(E_FAIL))
}

/// Extracts (or loads from disk cache) `frame_count` (`2..=10`) evenly distributed frames for hover cycling.
pub fn load_or_extract_frames(path: &Path, frame_count: u8, max_dim: u32) -> Result<Vec<Frame>> {
    let ratios = frame_ratios(frame_count);
    let count = ratios.len() as u8;
    if let Some(cached) = cache::load_frames(path, max_dim, count) {
        if cached.len() == ratios.len() {
            return Ok(cached);
        }
    }

    ensure_mf_started()?;
    let attrs = create_reader_attributes()?;
    let url = HSTRING::from(path.as_os_str());
    let reader = unsafe { MFCreateSourceReaderFromURL(&url, &attrs)? };
    let frames = extract_from_reader(&reader, &ratios, max_dim)?;

    let _ = cache::save_frames(path, max_dim, count, &frames);
    Ok(frames)
}
