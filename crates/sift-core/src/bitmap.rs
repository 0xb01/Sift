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
