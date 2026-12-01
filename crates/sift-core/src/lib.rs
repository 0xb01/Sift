pub mod bitmap;
pub mod cache;
pub mod config;
pub mod mf;

use std::path::Path;

pub const CLSID_SIFT_THUMB_STR: &str = "{7E4C9A12-5B38-4F61-9D24-8A1E3C5F7B09}";
pub const THUMB_SHELLEX_GUID_STR: &str = "{E357FCCD-A995-4576-B01F-234630154E96}";

pub const MIN_FRAME_COUNT: u8 = 2;
pub const MAX_FRAME_COUNT: u8 = 10;
pub const DEFAULT_FRAME_COUNT: u8 = 5;

/// Default 5 evenly distributed interior positions (skips intros and end credits).
pub const FRAME_RATIOS: [f64; 5] = [0.15, 0.325, 0.50, 0.675, 0.85];
pub const DEFAULT_THUMB_INDEX: usize = 2;
pub const DEFAULT_THUMB_RATIO: f64 = FRAME_RATIOS[DEFAULT_THUMB_INDEX];

/// Generates `count` (clamped `2..=10`) evenly distributed interior ratios in `0.15..=0.85`.
pub fn frame_ratios(count: u8) -> Vec<f64> {
    let n = count.clamp(MIN_FRAME_COUNT, MAX_FRAME_COUNT) as usize;
    let start = 0.15;
    let span = 0.70;
    (0..n)
        .map(|i| start + span * (i as f64) / ((n - 1) as f64))
        .collect()
}

/// Zero-based centered default frame index for a given frame count (e.g. 5 -> 2 [Frame 3], 10 -> 4 [Frame 5]).
pub fn centered_frame_index(count: u8) -> u8 {
    let n = count.clamp(MIN_FRAME_COUNT, MAX_FRAME_COUNT);
    (n - 1) / 2
}

pub const VIDEO_EXTENSIONS: &[&str] = &[
    "mp4", "m4v", "mov", "wmv", "avi", "mkv", "webm", "asf", "mpg", "mpeg", "ts", "mts", "m2ts",
];

pub fn is_video_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|ext| {
            let lower = ext.to_ascii_lowercase();
            VIDEO_EXTENSIONS.iter().any(|&v| v == lower)
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bitmap::Frame;
    use windows::Win32::Graphics::Gdi::DeleteObject;

    #[test]
    fn video_extensions_match_case_insensitively() {
        assert!(is_video_path(Path::new("clip.MP4")));
        assert!(is_video_path(Path::new("C:\\Videos\\demo.mkv")));
        assert!(!is_video_path(Path::new("photo.png")));
        assert!(!is_video_path(Path::new("no_ext")));
    }

    #[test]
    fn frame_resize_and_hbitmap_roundtrip() {
        let mut bgra = vec![0u8; 64 * 32 * 4];
        for px in bgra.chunks_exact_mut(4) {
            px.copy_from_slice(&[10, 20, 30, 255]);
        }
        let src = Frame {
            width: 64,
            height: 32,
            bgra,
        };
        let resized = src.resize_fit(32);
        assert_eq!((resized.width, resized.height), (32, 16));
        assert_eq!(resized.bgra.len(), 32 * 16 * 4);
        assert_eq!(&resized.bgra[0..4], &[10, 20, 30, 255]);

        let hbmp = resized.to_hbitmap().expect("HBITMAP creation");
        assert!(!hbmp.is_invalid());
        unsafe {
            let _ = DeleteObject(hbmp);
        }
    }

    #[test]
    fn default_thumb_is_third_frame() {
        assert_eq!(FRAME_RATIOS.len(), 5);
        assert_eq!(DEFAULT_THUMB_INDEX, 2);
        assert!((DEFAULT_THUMB_RATIO - 0.50).abs() < f64::EPSILON);
    }

    #[test]
    fn dynamic_frame_count_and_centering() {
        assert_eq!(frame_ratios(2).len(), 2);
        assert_eq!(frame_ratios(10).len(), 10);
        assert_eq!(frame_ratios(1).len(), 2); // clamped to min 2
        assert_eq!(frame_ratios(20).len(), 10); // clamped to max 10
        assert_eq!(centered_frame_index(5), 2); // Frame 3
        assert_eq!(centered_frame_index(10), 4); // Frame 5

        let mut cfg = config::SiftConfig::default();
        cfg.set_frame_count(10);
        assert_eq!(cfg.frame_count, 10);
        assert_eq!(cfg.default_frame, 4); // centered Frame 5
        cfg.set_default_frame(9); // Frame 10
        assert_eq!(cfg.default_frame, 9);
        cfg.set_frame_count(5); // re-centers to Frame 3 (<= 5)
        assert_eq!(cfg.default_frame, 2);
    }
}
