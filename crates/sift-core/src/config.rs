use crate::{
    centered_frame_index, frame_ratios, DEFAULT_FRAME_COUNT, DEFAULT_THUMB_RATIO, MAX_FRAME_COUNT,
    MIN_FRAME_COUNT,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_DWORD, REG_OPTION_NON_VOLATILE,
};
use windows_core::{w, PCWSTR};

const CONFIG_SUBKEY: PCWSTR = w!("Software\\Sift");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum CycleSpeed {
    Slow = 0,
    Normal = 1,
    Fast = 2,
}

impl CycleSpeed {
    pub fn from_u32(v: u32) -> Self {
        match v {
            0 => Self::Slow,
            2 => Self::Fast,
            _ => Self::Normal,
        }
    }

    pub fn interval_ms(self) -> u32 {
        match self {
            Self::Slow => 850,
            Self::Normal => 550,
            Self::Fast => 300,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Slow => "Slow",
            Self::Normal => "Normal",
            Self::Fast => "Fast",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum PreviewSize {
    Off = 0,
    Small = 1,
    Medium = 2,
    Large = 3,
}

impl PreviewSize {
    pub fn from_u32(v: u32) -> Self {
        match v {
            1 => Self::Small,
            2 => Self::Medium,
            3 => Self::Large,
            _ => Self::Off,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Small => "Small",
            Self::Medium => "Medium",
            Self::Large => "Large",
        }
    }

    /// Returns `(target_width, min_height, max_height, cache_max_dim)` for floating preview.
    pub fn dimensions(self) -> (i32, i32, i32, u32) {
        match self {
            Self::Off => (220, 96, 180, 280),
            Self::Small => (300, 120, 240, 340),
            Self::Medium => (440, 160, 330, 480),
            Self::Large => (600, 200, 440, 640),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SiftConfig {
    pub preview_enabled: bool,
    pub speed: CycleSpeed,
    /// Number of hover frames (`2..=10`, default `5`).
    pub frame_count: u8,
    /// Zero-based index `0..frame_count` corresponding to displayed Frame `1..=frame_count`.
    pub default_frame: u8,
    pub show_progress_bar: bool,
    pub preview_size: PreviewSize,
}

impl Default for SiftConfig {
    fn default() -> Self {
        Self {
            preview_enabled: true,
            speed: CycleSpeed::Normal,
            frame_count: DEFAULT_FRAME_COUNT,
            default_frame: centered_frame_index(DEFAULT_FRAME_COUNT),
            show_progress_bar: true,
            preview_size: PreviewSize::Off,
        }
    }
}

impl SiftConfig {
    pub fn load() -> Self {
        let mut cfg = Self::default();
        unsafe {
            let mut hkey = HKEY::default();
            if RegOpenKeyExW(HKEY_CURRENT_USER, CONFIG_SUBKEY, 0, KEY_READ, &mut hkey).is_err() {
                return cfg;
            }
            if let Some(v) = read_dword(hkey, w!("PreviewEnabled")) {
                cfg.preview_enabled = v != 0;
            }
            if let Some(v) = read_dword(hkey, w!("CycleSpeed")) {
                cfg.speed = CycleSpeed::from_u32(v);
            }
            if let Some(v) = read_dword(hkey, w!("FrameCount")) {
                cfg.frame_count = (v as u8).clamp(MIN_FRAME_COUNT, MAX_FRAME_COUNT);
            }
            if let Some(v) = read_dword(hkey, w!("DefaultFrame")) {
                cfg.default_frame = (v as u8).min(cfg.frame_count - 1);
            } else {
                cfg.default_frame = centered_frame_index(cfg.frame_count);
            }
            if let Some(v) = read_dword(hkey, w!("ShowProgressBar")) {
                cfg.show_progress_bar = v != 0;
            }
            if let Some(v) = read_dword(hkey, w!("PreviewSize")) {
                cfg.preview_size = PreviewSize::from_u32(v);
            } else if let Some(v) = read_dword(hkey, w!("PopoutPreview")) {
                cfg.preview_size = if v != 0 {
                    PreviewSize::Medium
                } else {
                    PreviewSize::Off
                };
            }
            let _ = RegCloseKey(hkey);
        }
        cfg
    }

    pub fn save(&self) {
        let count = self.frame_count.clamp(MIN_FRAME_COUNT, MAX_FRAME_COUNT);
        let default_frame = self.default_frame.min(count - 1);
        unsafe {
            let mut hkey = HKEY::default();
            if RegCreateKeyExW(
                HKEY_CURRENT_USER,
                CONFIG_SUBKEY,
                0,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut hkey,
                None,
            )
            .is_ok()
            {
                write_dword(hkey, w!("PreviewEnabled"), u32::from(self.preview_enabled));
                write_dword(hkey, w!("CycleSpeed"), self.speed as u32);
                write_dword(hkey, w!("FrameCount"), count as u32);
                write_dword(hkey, w!("DefaultFrame"), default_frame as u32);
                write_dword(hkey, w!("ShowProgressBar"), u32::from(self.show_progress_bar));
                write_dword(hkey, w!("PreviewSize"), self.preview_size as u32);
                let _ = RegCloseKey(hkey);
            }
        }
    }

    /// Updates `frame_count` (`2..=10`) and automatically centers `default_frame` (always `<= max`).
    pub fn set_frame_count(&mut self, new_count: u8) {
        self.frame_count = new_count.clamp(MIN_FRAME_COUNT, MAX_FRAME_COUNT);
        self.default_frame = centered_frame_index(self.frame_count);
    }

    pub fn set_default_frame(&mut self, idx: u8) {
        self.default_frame = idx.min(self.frame_count - 1);
    }

    pub fn default_thumb_ratio(&self) -> f64 {
        let ratios = frame_ratios(self.frame_count);
        ratios[(self.default_frame as usize).min(ratios.len() - 1)]
    }
}

/// Fast registry lookup used directly by `sift_thumb.dll` inside Explorer's `dllhost.exe`.
pub fn load_default_thumb_ratio() -> f64 {
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, CONFIG_SUBKEY, 0, KEY_READ, &mut hkey).is_ok() {
            let count = read_dword(hkey, w!("FrameCount"))
                .map(|v| (v as u8).clamp(MIN_FRAME_COUNT, MAX_FRAME_COUNT))
                .unwrap_or(DEFAULT_FRAME_COUNT);
            let idx = read_dword(hkey, w!("DefaultFrame"))
                .map(|v| (v as usize).min(count as usize - 1))
                .unwrap_or(centered_frame_index(count) as usize);
            let _ = RegCloseKey(hkey);
            let ratios = frame_ratios(count);
            return ratios[idx];
        }
    }
    DEFAULT_THUMB_RATIO
}

unsafe fn read_dword(hkey: HKEY, name: PCWSTR) -> Option<u32> { unsafe {
    let mut val = 0u32;
    let mut len = std::mem::size_of::<u32>() as u32;
    let mut kind = REG_DWORD;
    if RegQueryValueExW(
        hkey,
        name,
        None,
        Some(&mut kind),
        Some((&mut val as *mut u32).cast::<u8>()),
        Some(&mut len),
    )
    .is_ok()
        && kind == REG_DWORD
        && len == 4
    {
        Some(val)
    } else {
        None
    }
}}

unsafe fn write_dword(hkey: HKEY, name: PCWSTR, val: u32) { unsafe {
    let bytes = val.to_le_bytes();
    let _ = RegSetValueExW(hkey, name, 0, REG_DWORD, Some(&bytes));
}}
