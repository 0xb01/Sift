use std::ptr;
use windows::Win32::Graphics::Gdi::{
    CreateDIBSection, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP,
};
use windows_core::{Error, Result};

/// Top-down 32-bit BGRA image buffer (alpha forced opaque = 0xFF).
#[derive(Clone, Debug)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

impl Frame {
    /// Downscales (or preserves) frame to fit inside `max_dim x max_dim` keeping aspect ratio.
    pub fn resize_fit(&self, max_dim: u32) -> Frame {
        if self.width == 0 || self.height == 0 || max_dim == 0 {
            return self.clone();
        }
        let max_side = self.width.max(self.height);
        if max_side <= max_dim {
            return self.clone();
        }

        let scale = max_dim as f64 / max_side as f64;
        let dst_w = ((self.width as f64 * scale).round() as u32).max(1);
        let dst_h = ((self.height as f64 * scale).round() as u32).max(1);
        self.resize_exact(dst_w, dst_h)
    }

    /// Bilinear resize to exact `dst_w x dst_h`.
    pub fn resize_exact(&self, dst_w: u32, dst_h: u32) -> Frame {
        if self.width == dst_w && self.height == dst_h {
            return self.clone();
        }
        let mut out = vec![0u8; (dst_w * dst_h * 4) as usize];
        let src_w = self.width as usize;
        let src_h = self.height as usize;
        let x_ratio = self.width as f64 / dst_w as f64;
        let y_ratio = self.height as f64 / dst_h as f64;

        for dy in 0..dst_h as usize {
            let sy_f = (dy as f64 + 0.5) * y_ratio - 0.5;
            let sy0 = sy_f.floor().clamp(0.0, (src_h - 1) as f64) as usize;
            let sy1 = (sy0 + 1).min(src_h - 1);
            let fy = (sy_f - sy0 as f64).clamp(0.0, 1.0);

            for dx in 0..dst_w as usize {
                let sx_f = (dx as f64 + 0.5) * x_ratio - 0.5;
                let sx0 = sx_f.floor().clamp(0.0, (src_w - 1) as f64) as usize;
                let sx1 = (sx0 + 1).min(src_w - 1);
                let fx = (sx_f - sx0 as f64).clamp(0.0, 1.0);

                let i00 = (sy0 * src_w + sx0) * 4;
                let i10 = (sy0 * src_w + sx1) * 4;
                let i01 = (sy1 * src_w + sx0) * 4;
                let i11 = (sy1 * src_w + sx1) * 4;

                let w00 = (1.0 - fx) * (1.0 - fy);
                let w10 = fx * (1.0 - fy);
                let w01 = (1.0 - fx) * fy;
                let w11 = fx * fy;

                let dst_i = (dy * dst_w as usize + dx) * 4;
                for c in 0..3 {
                    let v = self.bgra[i00 + c] as f64 * w00
                        + self.bgra[i10 + c] as f64 * w10
                        + self.bgra[i01 + c] as f64 * w01
                        + self.bgra[i11 + c] as f64 * w11;
                    out[dst_i + c] = v.round().clamp(0.0, 255.0) as u8;
                }
                out[dst_i + 3] = 0xFF;
            }
        }

        Frame {
            width: dst_w,
            height: dst_h,
            bgra: out,
        }
    }

    /// Returns `true` if `other` has matching dimensions and is identical or visually near-identical.
    pub fn is_visually_similar(&self, other: &Frame) -> bool {
        if self.width != other.width
            || self.height != other.height
            || self.bgra.len() != other.bgra.len()
        {
            return false;
        }
        if self.bgra == other.bgra {
            return true;
        }
        let w = self.width as usize;
        let h = self.height as usize;
        if w == 0 || h == 0 {
            return true;
        }

        let grid_x = w.min(32);
        let grid_y = h.min(32);
        let total_samples = grid_x * grid_y;
        let mut total_diff: u64 = 0;
        let mut changed_pixels: usize = 0;

        for gy in 0..grid_y {
            let y = (gy * h) / grid_y;
            for gx in 0..grid_x {
                let x = (gx * w) / grid_x;
                let idx = (y * w + x) * 4;
                let db = self.bgra[idx].abs_diff(other.bgra[idx]) as u64;
                let dg = self.bgra[idx + 1].abs_diff(other.bgra[idx + 1]) as u64;
                let dr = self.bgra[idx + 2].abs_diff(other.bgra[idx + 2]) as u64;
                total_diff += db + dg + dr;
                if db.max(dg).max(dr) > 12 {
                    changed_pixels += 1;
                }
            }
        }

        let mean_channel_diff = total_diff as f64 / (total_samples * 3) as f64;
        let changed_ratio = changed_pixels as f64 / total_samples as f64;
        mean_channel_diff < 2.5 && changed_ratio < 0.015
    }

    /// Creates a top-down 32bpp Win32 HBITMAP owned by the caller.
    pub fn to_hbitmap(&self) -> Result<HBITMAP> {
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: self.width as i32,
                biHeight: -(self.height as i32), // negative = top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: Default::default(),
        };

        let mut bits: *mut std::ffi::c_void = ptr::null_mut();
        unsafe {
            let hbmp = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)?;
            if bits.is_null() {
                return Err(Error::from_win32());
            }
            ptr::copy_nonoverlapping(self.bgra.as_ptr(), bits.cast::<u8>(), self.bgra.len());
            Ok(hbmp)
        }
    }
}
