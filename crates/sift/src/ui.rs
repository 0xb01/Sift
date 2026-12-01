use sift_core::config::{CycleSpeed, PreviewSize, SiftConfig};
use sift_core::{MAX_FRAME_COUNT, MIN_FRAME_COUNT};
use std::cell::RefCell;
use std::time::Instant;
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_HWND_RENDER_TARGET_PROPERTIES,
    D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES, D2D1_ROUNDED_RECT,
    D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_MEDIUM,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_WORD_WRAPPING_NO_WRAP,
    DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DWM_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetSystemMetrics, KillTimer, LoadCursorW, LoadImageW,
    PostMessageW, RegisterClassW, SendMessageW, SetCursor, SetForegroundWindow, SetTimer,
    SetWindowPos, ShowWindow, HICON, HTCAPTION, HWND_TOP, IDC_ARROW, IDC_HAND, IMAGE_ICON,
    LR_DEFAULTCOLOR, SM_CXSCREEN, SM_CYSCREEN, SWP_NOZORDER, SW_HIDE, SW_RESTORE, SW_SHOW, WM_APP,
    WM_CLOSE, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_NCLBUTTONDOWN, WM_PAINT, WM_SETCURSOR, WM_TIMER, WNDCLASSW, WS_EX_APPWINDOW, WS_POPUP,
};
use windows_core::{w, PCWSTR, Result};

pub const MAIN_WINDOW_CLASS: windows_core::PCWSTR = w!("SiftMainControlWindow");
pub const WM_APP_SHOW_WINDOW: u32 = WM_APP + 20;
pub const WM_APP_UI_ACTION: u32 = WM_APP + 21;
const WM_MOUSELEAVE: u32 = 0x02A3;

const ANIM_TIMER_ID: usize = 200;
const ANIM_INTERVAL_MS: u32 = 16; // ~60fps smooth animations
const STATUS_HOLD_SECS: f32 = 3.5;
const STATUS_TOTAL_SECS: f32 = 5.0;

const CLIENT_W: f32 = 304.0;
const CLIENT_H: f32 = 376.0;

const HEADER_H: f32 = 32.0;
const FOOTER_H: f32 = 28.0;
const OUTER_PAD: f32 = 12.0;
const PANEL_TOP: f32 = HEADER_H + OUTER_PAD; // 44.0
const PANEL_BOTTOM: f32 = 262.0; // Scrollable settings panel height = 218 DIPs
const BTN_TOP_Y: f32 = 272.0; // Outside config panel
const BTN_H: f32 = 31.0;
const BTN_BOT_Y: f32 = BTN_TOP_Y + BTN_H + 8.0; // 311.0 (bottom 342.0, footer at 348.0)

const CONTENT_HEIGHT: f32 = 502.0;
const APP_VERSION: &str = concat!("v", env!("CARGO_PKG_VERSION"));
const GITHUB_DISPLAY: &str = "github.com/0xb01/Sift";

const fn rgba(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a,
    }
}

const fn rgb_f(r: u8, g: u8, b: u8) -> D2D1_COLOR_F {
    rgba(r, g, b, 1.0)
}

fn lerp_f(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t.clamp(0.0, 1.0)
}

fn lerp_color(a: D2D1_COLOR_F, b: D2D1_COLOR_F, t: f32) -> D2D1_COLOR_F {
    let t = t.clamp(0.0, 1.0);
    D2D1_COLOR_F {
        r: lerp_f(a.r, b.r, t),
        g: lerp_f(a.g, b.g, t),
        b: lerp_f(a.b, b.b, t),
        a: lerp_f(a.a, b.a, t),
    }
}

const fn rect_f(l: f32, t: f32, r: f32, b: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: l,
        top: t,
        right: r,
        bottom: b,
    }
}

fn pt_in(r: D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

// Solid Obsidian & Soft Lavender palette
const BG_HEADER: D2D1_COLOR_F = rgb_f(34, 34, 40);
const BG_CANVAS: D2D1_COLOR_F = rgb_f(22, 22, 27);
const BG_PANEL: D2D1_COLOR_F = rgb_f(29, 29, 36);
const BG_FOOTER: D2D1_COLOR_F = rgb_f(24, 24, 30);

const BORDER_WINDOW_COLORREF: COLORREF = COLORREF(52 | (52 << 8) | (64 << 16));
const BORDER_PANEL: D2D1_COLOR_F = rgb_f(45, 45, 56);
const HAIRLINE: D2D1_COLOR_F = rgb_f(42, 42, 52);

const TEXT_PRIMARY: D2D1_COLOR_F = rgb_f(236, 237, 243);
const TEXT_HEADER: D2D1_COLOR_F = rgb_f(202, 204, 216);
const TEXT_DESC: D2D1_COLOR_F = rgb_f(138, 140, 156);
const TEXT_MUTED: D2D1_COLOR_F = rgb_f(138, 140, 156);
const TEXT_VERSION: D2D1_COLOR_F = rgb_f(94, 96, 110);
const TEXT_DARK_ON_ACCENT: D2D1_COLOR_F = rgb_f(20, 20, 26);

const CLOSE_RED: D2D1_COLOR_F = rgb_f(240, 102, 102);
const CLOSE_RED_HOVER: D2D1_COLOR_F = rgb_f(255, 132, 132);
const CLOSE_HOVER_BG: D2D1_COLOR_F = rgb_f(54, 30, 36);

const ACCENT: D2D1_COLOR_F = rgb_f(157, 140, 245);
const ACCENT_HOVER: D2D1_COLOR_F = rgb_f(176, 162, 250);

const TOGGLE_OFF: D2D1_COLOR_F = rgb_f(52, 52, 64);
const TOGGLE_OFF_HOVER: D2D1_COLOR_F = rgb_f(66, 66, 80);
const TOGGLE_THUMB: D2D1_COLOR_F = rgb_f(252, 252, 255);

const SEG_TRACK_BG: D2D1_COLOR_F = rgb_f(21, 21, 27);
const SEG_TRACK_BORDER: D2D1_COLOR_F = rgb_f(48, 48, 60);
const SEG_HOVER_BG: D2D1_COLOR_F = rgb_f(38, 38, 50);

const DROPDOWN_BG: D2D1_COLOR_F = rgb_f(24, 24, 31);
const DROPDOWN_HOVER: D2D1_COLOR_F = rgb_f(34, 34, 44);
const DROPDOWN_BORDER: D2D1_COLOR_F = rgb_f(56, 56, 70);
const MENU_BG: D2D1_COLOR_F = rgb_f(32, 32, 41);
const MENU_BORDER: D2D1_COLOR_F = rgb_f(68, 68, 86);
const MENU_HOVER: D2D1_COLOR_F = rgb_f(46, 46, 60);

const SCROLL_THUMB: D2D1_COLOR_F = rgba(138, 140, 156, 0.38);

const BTN_SEC_BG: D2D1_COLOR_F = rgb_f(34, 34, 42);
const BTN_SEC_HOVER: D2D1_COLOR_F = rgb_f(45, 45, 56);
const BTN_SEC_BORDER: D2D1_COLOR_F = rgb_f(58, 58, 72);

const BTN_PROG_TRACK: D2D1_COLOR_F = rgb_f(32, 32, 40);
const BTN_DISABLED_BG: D2D1_COLOR_F = rgb_f(30, 30, 38);
const TEXT_DISABLED: D2D1_COLOR_F = rgb_f(94, 96, 110);
const QUIT_HOVER: D2D1_COLOR_F = rgb_f(255, 125, 125);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DropdownKind {
    Frames,
    DefaultFrame,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum UiAction {
    HideToTray,
    ToggleHover,
    SetSpeed(CycleSpeed),
    OpenDropdown(DropdownKind),
    SetFrameCount(u8),
    SetDefaultFrame(u8),
    ToggleProgressBar,
    SetPreviewSize(PreviewSize),
    OpenGithub,
    ToggleInstall,
    CleanThumbnails,
    Quit,
}

impl UiAction {
    pub fn to_usize(self) -> usize {
        match self {
            Self::HideToTray => 1,
            Self::ToggleHover => 2,
            Self::SetSpeed(CycleSpeed::Slow) => 10,
            Self::SetSpeed(CycleSpeed::Normal) => 11,
            Self::SetSpeed(CycleSpeed::Fast) => 12,
            Self::SetFrameCount(c) => 20 + (c.clamp(MIN_FRAME_COUNT, MAX_FRAME_COUNT) as usize),
            Self::SetDefaultFrame(f) => 40 + (f.min(MAX_FRAME_COUNT - 1) as usize),
            Self::ToggleProgressBar => 60,
            Self::SetPreviewSize(PreviewSize::Off) => 61,
            Self::SetPreviewSize(PreviewSize::Small) => 62,
            Self::SetPreviewSize(PreviewSize::Medium) => 63,
            Self::SetPreviewSize(PreviewSize::Large) => 64,
            Self::OpenGithub => 65,
            Self::ToggleInstall => 70,
            Self::CleanThumbnails => 71,
            Self::Quit => 80,
            Self::OpenDropdown(_) => 0,
        }
    }

    pub fn from_usize(v: usize) -> Option<Self> {
        match v {
            1 => Some(Self::HideToTray),
            2 => Some(Self::ToggleHover),
            10 => Some(Self::SetSpeed(CycleSpeed::Slow)),
            11 => Some(Self::SetSpeed(CycleSpeed::Normal)),
            12 => Some(Self::SetSpeed(CycleSpeed::Fast)),
            22..=30 => Some(Self::SetFrameCount((v - 20) as u8)),
            40..=49 => Some(Self::SetDefaultFrame((v - 40) as u8)),
            60 => Some(Self::ToggleProgressBar),
            61 => Some(Self::SetPreviewSize(PreviewSize::Off)),
            62 => Some(Self::SetPreviewSize(PreviewSize::Small)),
            63 => Some(Self::SetPreviewSize(PreviewSize::Medium)),
            64 => Some(Self::SetPreviewSize(PreviewSize::Large)),
            65 => Some(Self::OpenGithub),
            70 => Some(Self::ToggleInstall),
            71 => Some(Self::CleanThumbnails),
            80 => Some(Self::Quit),
            _ => None,
        }
    }
}

#[derive(Clone)]
pub struct UiSnapshot {
    pub config: SiftConfig,
    pub dll_installed: bool,
    pub thumbs_dirty: bool,
    pub busy_action: Option<UiAction>,
    pub busy_label: Option<&'static str>,
    pub target_progress: f32,
}

struct Fonts {
    title: IDWriteTextFormat,
    bold: IDWriteTextFormat,
    desc: IDWriteTextFormat,
    seg_norm: IDWriteTextFormat,
    seg_bold: IDWriteTextFormat,
    drop: IDWriteTextFormat,
    btn_sec: IDWriteTextFormat,
    btn_pri: IDWriteTextFormat,
    small_left: IDWriteTextFormat,
    small_right: IDWriteTextFormat,
    about_title: IDWriteTextFormat,
    about_meta: IDWriteTextFormat,
}

struct D2dResources {
    _factory: ID2D1Factory,
    _dwrite: IDWriteFactory,
    rt: ID2D1HwndRenderTarget,
    fonts: Fonts,
}

struct UiState {
    hwnd: HWND,
    notify_hwnd: HWND,
    dpi: u32,
    d2d: D2dResources,
    snapshot: UiSnapshot,
    // Smooth animation state
    display_progress: f32,
    anim_speed: f32,
    anim_size: f32,
    anim_preview: f32,
    anim_prog: f32,
    scroll_y: f32,
    target_scroll_y: f32,
    // Dropdown popover
    open_dropdown: Option<DropdownKind>,
    // Fading footer status
    status_text: String,
    status_since: Option<Instant>,
    status_alpha: f32,
    hovered: Option<UiAction>,
    tracking_mouse: bool,
    anim_running: bool,
}

impl UiState {
    fn max_scroll(&self) -> f32 {
        (CONTENT_HEIGHT - (PANEL_BOTTOM - PANEL_TOP - 2.0)).max(0.0)
    }

    fn needs_anim(&self) -> bool {
        let cfg = self.snapshot.config;
        if self.snapshot.busy_action.is_some() {
            return true;
        }
        if (self.anim_speed - cfg.speed as usize as f32).abs() > 0.005 {
            return true;
        }
        if (self.anim_size - cfg.preview_size as usize as f32).abs() > 0.005 {
            return true;
        }
        if (self.anim_preview - if cfg.preview_enabled { 1.0 } else { 0.0 }).abs() > 0.005 {
            return true;
        }
        if (self.anim_prog - if cfg.show_progress_bar { 1.0 } else { 0.0 }).abs() > 0.005 {
            return true;
        }
        if (self.scroll_y - self.target_scroll_y).abs() > 0.25 {
            return true;
        }
        self.status_since.is_some() && !self.status_text.is_empty()
    }

    fn sync_timer(&mut self) {
        let want = self.needs_anim();
        unsafe {
            if want && !self.anim_running {
                let _ = SetTimer(self.hwnd, ANIM_TIMER_ID, ANIM_INTERVAL_MS, None);
                self.anim_running = true;
            } else if !want && self.anim_running {
                let _ = KillTimer(self.hwnd, ANIM_TIMER_ID);
                self.anim_running = false;
            }
        }
    }
}

thread_local! {
    static UI: RefCell<Option<UiState>> = const { RefCell::new(None) };
}

pub struct ControlWindow {
    hwnd: HWND,
}

impl ControlWindow {
    pub fn create(
        notify_hwnd: HWND,
        initial: UiSnapshot,
        initial_status: Option<String>,
        start_visible: bool,
    ) -> Result<Self> {
        unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None)?.into();
            let app_icon = LoadImageW(
                hinst,
                PCWSTR(1 as *const u16),
                IMAGE_ICON,
                0,
                0,
                LR_DEFAULTCOLOR,
            )
            .map(|h| HICON(h.0))
            .unwrap_or_default();
            let wc = WNDCLASSW {
                lpfnWndProc: Some(control_wndproc),
                hInstance: hinst,
                hIcon: app_icon,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: MAIN_WINDOW_CLASS,
                ..Default::default()
            };
            RegisterClassW(&wc);

            let hwnd = CreateWindowExW(
                WS_EX_APPWINDOW,
                MAIN_WINDOW_CLASS,
                w!("Sift"),
                WS_POPUP,
                0,
                0,
                CLIENT_W as i32,
                CLIENT_H as i32,
                None,
                None,
                hinst,
                None,
            )?;

            let dark: i32 = 1;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&dark as *const i32).cast(),
                std::mem::size_of::<i32>() as u32,
            );
            let corner: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&corner as *const DWM_WINDOW_CORNER_PREFERENCE).cast(),
                std::mem::size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
            );
            let border = BORDER_WINDOW_COLORREF;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                (&border as *const COLORREF).cast(),
                std::mem::size_of::<COLORREF>() as u32,
            );

            let dpi = GetDpiForWindow(hwnd).max(96);
            let phys_w = ((CLIENT_W * dpi as f32) / 96.0).round() as i32;
            let phys_h = ((CLIENT_H * dpi as f32) / 96.0).round() as i32;
            let scr_w = GetSystemMetrics(SM_CXSCREEN);
            let scr_h = GetSystemMetrics(SM_CYSCREEN);

            let _ = SetWindowPos(
                hwnd,
                HWND_TOP,
                (scr_w - phys_w) / 2,
                (scr_h - phys_h) / 2,
                phys_w,
                phys_h,
                SWP_NOZORDER,
            );

            let d2d = init_d2d(hwnd, dpi, phys_w as u32, phys_h as u32)?;

            let (status_text, status_since, status_alpha) = match initial_status {
                Some(s) if !s.is_empty() => (s, Some(Instant::now()), 1.0),
                _ => (String::new(), None, 0.0),
            };

            let cfg = initial.config;
            UI.with(|cell| {
                let mut state = UiState {
                    hwnd,
                    notify_hwnd,
                    dpi,
                    d2d,
                    snapshot: initial,
                    display_progress: 0.0,
                    anim_speed: cfg.speed as usize as f32,
                    anim_size: cfg.preview_size as usize as f32,
                    anim_preview: if cfg.preview_enabled { 1.0 } else { 0.0 },
                    anim_prog: if cfg.show_progress_bar { 1.0 } else { 0.0 },
                    scroll_y: 0.0,
                    target_scroll_y: 0.0,
                    open_dropdown: None,
                    status_text,
                    status_since,
                    status_alpha,
                    hovered: None,
                    tracking_mouse: false,
                    anim_running: false,
                };
                state.sync_timer();
                *cell.borrow_mut() = Some(state);
            });

            if start_visible {
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = InvalidateRect(hwnd, None, false);
            }

            Ok(Self { hwnd })
        }
    }

    pub fn update(&self, snapshot: UiSnapshot) {
        UI.with(|cell| {
            if let Some(st) = cell.borrow_mut().as_mut() {
                let started_new =
                    st.snapshot.busy_action.is_none() && snapshot.busy_action.is_some();
                if started_new {
                    st.display_progress = 0.04;
                } else if snapshot.busy_action.is_none() {
                    st.display_progress = 0.0;
                }
                if !snapshot.config.preview_enabled {
                    st.open_dropdown = None;
                }
                st.snapshot = snapshot;
                st.sync_timer();
            }
        });
        unsafe {
            let _ = InvalidateRect(self.hwnd, None, false);
        }
    }

    pub fn set_status(&self, text: impl Into<String>) {
        let text = text.into();
        UI.with(|cell| {
            if let Some(st) = cell.borrow_mut().as_mut() {
                st.status_text = text;
                if st.status_text.is_empty() {
                    st.status_since = None;
                    st.status_alpha = 0.0;
                } else {
                    st.status_since = Some(Instant::now());
                    st.status_alpha = 1.0;
                }
                st.sync_timer();
            }
        });
        unsafe {
            let _ = InvalidateRect(self.hwnd, None, false);
        }
    }

    pub fn show_and_focus(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_RESTORE);
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.hwnd);
            let _ = InvalidateRect(self.hwnd, None, false);
        }
    }
}

unsafe fn make_text_format(
    dw: &IDWriteFactory,
    size: f32,
    weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
    align: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT,
    valign: windows::Win32::Graphics::DirectWrite::DWRITE_PARAGRAPH_ALIGNMENT,
    wrap: bool,
) -> Result<IDWriteTextFormat> { unsafe {
    let fmt = dw.CreateTextFormat(
        w!("Segoe UI"),
        None,
        weight,
        DWRITE_FONT_STYLE_NORMAL,
        DWRITE_FONT_STRETCH_NORMAL,
        size,
        w!("en-us"),
    )?;
    fmt.SetTextAlignment(align)?;
    fmt.SetParagraphAlignment(valign)?;
    fmt.SetWordWrapping(if wrap {
        DWRITE_WORD_WRAPPING_WRAP
    } else {
        DWRITE_WORD_WRAPPING_NO_WRAP
    })?;
    Ok(fmt)
}}

unsafe fn init_d2d(hwnd: HWND, dpi: u32, phys_w: u32, phys_h: u32) -> Result<D2dResources> { unsafe {
    let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
    let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;

    let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_IGNORE,
        },
        dpiX: dpi as f32,
        dpiY: dpi as f32,
        ..Default::default()
    };
    let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
        hwnd,
        pixelSize: D2D_SIZE_U {
            width: phys_w,
            height: phys_h,
        },
        presentOptions: D2D1_PRESENT_OPTIONS_NONE,
    };
    let rt = factory.CreateHwndRenderTarget(&rt_props, &hwnd_props)?;
    rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
    rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE);

    let fonts = Fonts {
        title: make_text_format(
            &dwrite,
            12.0,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            false,
        )?,
        bold: make_text_format(
            &dwrite,
            12.5,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
            false,
        )?,
        desc: make_text_format(
            &dwrite,
            10.5,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
            true,
        )?,
        seg_norm: make_text_format(
            &dwrite,
            11.0,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            false,
        )?,
        seg_bold: make_text_format(
            &dwrite,
            11.0,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            false,
        )?,
        drop: make_text_format(
            &dwrite,
            11.5,
            DWRITE_FONT_WEIGHT_MEDIUM,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            false,
        )?,
        btn_sec: make_text_format(
            &dwrite,
            12.0,
            DWRITE_FONT_WEIGHT_MEDIUM,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            false,
        )?,
        btn_pri: make_text_format(
            &dwrite,
            12.0,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            false,
        )?,
        small_left: make_text_format(
            &dwrite,
            10.5,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            false,
        )?,
        small_right: make_text_format(
            &dwrite,
            10.5,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_TRAILING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            false,
        )?,
        about_title: make_text_format(
            &dwrite,
            12.0,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            false,
        )?,
        about_meta: make_text_format(
            &dwrite,
            10.5,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            false,
        )?,
    };

    Ok(D2dResources {
        _factory: factory,
        _dwrite: dwrite,
        rt,
        fonts,
    })
}}

/// All coordinates in DIPs (`f32`). Scroll-space items live inside `[0..CONTENT_HEIGHT]`.
struct Layout {
    header: D2D_RECT_F,
    btn_close: D2D_RECT_F,
    panel: D2D_RECT_F,
    viewport: D2D_RECT_F,
    // Content-space rows (offset by PANEL_TOP - scroll_y when drawn/hit-tested)
    preview_hit: D2D_RECT_F,
    preview_toggle: D2D_RECT_F,
    speed_track: D2D_RECT_F,
    speed_segs: [D2D_RECT_F; 3],
    frames_drop: D2D_RECT_F,
    default_drop: D2D_RECT_F,
    prog_hit: D2D_RECT_F,
    prog_toggle: D2D_RECT_F,
    size_track: D2D_RECT_F,
    size_segs: [D2D_RECT_F; 4],
    about_link: D2D_RECT_F,
    // Action buttons OUTSIDE config panel
    btn_top: D2D_RECT_F,
    btn_bottom: D2D_RECT_F,
    footer: D2D_RECT_F,
    btn_quit: D2D_RECT_F,
}

fn compute_layout() -> Layout {
    let header = rect_f(0.0, 0.0, CLIENT_W, HEADER_H);
    let close_sz = 22.0;
    let btn_close = rect_f(
        CLIENT_W - 8.0 - close_sz,
        (HEADER_H - close_sz) * 0.5,
        CLIENT_W - 8.0,
        (HEADER_H + close_sz) * 0.5,
    );

    let panel = rect_f(OUTER_PAD, PANEL_TOP, CLIENT_W - OUTER_PAD, PANEL_BOTTOM);
    let viewport = rect_f(
        panel.left + 1.0,
        panel.top + 1.0,
        panel.right - 1.0,
        panel.bottom - 1.0,
    );

    let in_l = panel.left + 14.0;
    let in_r = panel.right - 18.0; // leave room for slim scrollbar thumb

    let tog_w = 36.0;
    let tog_h = 20.0;

    // 1. Preview (content y = 12..62)
    let preview_toggle = rect_f(in_r - tog_w, 14.0, in_r, 14.0 + tog_h);
    let preview_hit = rect_f(in_l, 10.0, in_r, 60.0);

    // 2. Speed (content y = 72..142) — title+desc then full-width animated segmented pill
    let speed_track = rect_f(in_l, 112.0, in_r, 138.0);
    let seg_pad = 2.0;
    let seg_w = (speed_track.right - speed_track.left - seg_pad * 2.0) / 3.0;
    let speed_segs = [
        rect_f(
            speed_track.left + seg_pad,
            speed_track.top + seg_pad,
            speed_track.left + seg_pad + seg_w,
            speed_track.bottom - seg_pad,
        ),
        rect_f(
            speed_track.left + seg_pad + seg_w,
            speed_track.top + seg_pad,
            speed_track.left + seg_pad + seg_w * 2.0,
            speed_track.bottom - seg_pad,
        ),
        rect_f(
            speed_track.left + seg_pad + seg_w * 2.0,
            speed_track.top + seg_pad,
            speed_track.right - seg_pad,
            speed_track.bottom - seg_pad,
        ),
    ];

    // 3. Frames dropdown (content y = 152..200)
    let drop_w = 58.0;
    let drop_h = 26.0;
    let frames_drop = rect_f(in_r - drop_w, 158.0, in_r, 158.0 + drop_h);

    // 4. Default Frame dropdown (content y = 212..260)
    let default_drop = rect_f(in_r - drop_w, 218.0, in_r, 218.0 + drop_h);

    // 5. Show Progress toggle (content y = 272..320)
    let prog_toggle = rect_f(in_r - tog_w, 276.0, in_r, 276.0 + tog_h);
    let prog_hit = rect_f(in_l, 270.0, in_r, 318.0);

    // 6. Bigger Preview segmented selector (Off | Small | Medium | Large)
    let size_track = rect_f(in_l, 370.0, in_r, 396.0);
    let sz_w = (size_track.right - size_track.left - seg_pad * 2.0) / 4.0;
    let size_segs = [
        rect_f(
            size_track.left + seg_pad,
            size_track.top + seg_pad,
            size_track.left + seg_pad + sz_w,
            size_track.bottom - seg_pad,
        ),
        rect_f(
            size_track.left + seg_pad + sz_w,
            size_track.top + seg_pad,
            size_track.left + seg_pad + sz_w * 2.0,
            size_track.bottom - seg_pad,
        ),
        rect_f(
            size_track.left + seg_pad + sz_w * 2.0,
            size_track.top + seg_pad,
            size_track.left + seg_pad + sz_w * 3.0,
            size_track.bottom - seg_pad,
        ),
        rect_f(
            size_track.left + seg_pad + sz_w * 3.0,
            size_track.top + seg_pad,
            size_track.right - seg_pad,
            size_track.bottom - seg_pad,
        ),
    ];

    // About GitHub link hit rect (centered at bottom of scrollable content)
    let about_link = rect_f(in_l + 32.0, 470.0, in_r - 32.0, 490.0);

    // Action buttons OUTSIDE config panel
    let btn_top = rect_f(OUTER_PAD, BTN_TOP_Y, CLIENT_W - OUTER_PAD, BTN_TOP_Y + BTN_H);
    let btn_bottom = rect_f(OUTER_PAD, BTN_BOT_Y, CLIENT_W - OUTER_PAD, BTN_BOT_Y + BTN_H);

    let footer = rect_f(0.0, CLIENT_H - FOOTER_H, CLIENT_W, CLIENT_H);
    let btn_quit = rect_f(CLIENT_W - 42.0, footer.top + 4.0, CLIENT_W - 12.0, footer.bottom - 4.0);

    Layout {
        header,
        btn_close,
        panel,
        viewport,
        preview_hit,
        preview_toggle,
        speed_track,
        speed_segs,
        frames_drop,
        default_drop,
        prog_hit,
        prog_toggle,
        size_track,
        size_segs,
        about_link,
        btn_top,
        btn_bottom,
        footer,
        btn_quit,
    }
}

struct DropdownMenuGeometry {
    box_rect: D2D_RECT_F,
    items: Vec<(D2D_RECT_F, u8)>, // (rect, 1-based displayed number)
}

fn dropdown_menu_geometry(
    kind: DropdownKind,
    cfg: SiftConfig,
    scroll_y: f32,
) -> DropdownMenuGeometry {
    let l = compute_layout();
    let anchor_content = match kind {
        DropdownKind::Frames => l.frames_drop,
        DropdownKind::DefaultFrame => l.default_drop,
    };
    let anchor_top = PANEL_TOP + anchor_content.top - scroll_y;
    let anchor_bot = PANEL_TOP + anchor_content.bottom - scroll_y;

    let values: Vec<u8> = match kind {
        DropdownKind::Frames => (MIN_FRAME_COUNT..=MAX_FRAME_COUNT).collect(),
        DropdownKind::DefaultFrame => (1..=cfg.frame_count).collect(),
    };

    let item_h = 22.0;
    let pad = 4.0;
    let menu_w = 64.0;
    let menu_h = values.len() as f32 * item_h + pad * 2.0;

    let min_top = HEADER_H + 6.0;
    let max_bot = CLIENT_H - FOOTER_H - 6.0;

    let mut top = anchor_bot + 4.0;
    if top + menu_h > max_bot {
        top = (anchor_top - 4.0 - menu_h).max(min_top);
    }
    if top + menu_h > max_bot {
        top = (max_bot - menu_h).max(min_top);
    }

    let right = anchor_content.right;
    let left = right - menu_w;
    let box_rect = rect_f(left, top, right, top + menu_h);

    let mut items = Vec::with_capacity(values.len());
    for (i, val) in values.into_iter().enumerate() {
        let it_top = top + pad + i as f32 * item_h;
        items.push((rect_f(left + pad, it_top, right - pad, it_top + item_h), val));
    }

    DropdownMenuGeometry { box_rect, items }
}

fn hit_test(
    x: f32,
    y: f32,
    cfg: SiftConfig,
    scroll_y: f32,
    open_dropdown: Option<DropdownKind>,
    busy: bool,
) -> Option<UiAction> {
    // Active dropdown popover intercepts hits first
    if let Some(kind) = open_dropdown {
        let menu = dropdown_menu_geometry(kind, cfg, scroll_y);
        for (r, val) in menu.items {
            if pt_in(r, x, y) {
                return Some(match kind {
                    DropdownKind::Frames => UiAction::SetFrameCount(val),
                    DropdownKind::DefaultFrame => UiAction::SetDefaultFrame(val - 1),
                });
            }
        }
        return None;
    }

    let l = compute_layout();
    if pt_in(
        rect_f(
            l.btn_close.left - 3.0,
            l.btn_close.top - 3.0,
            l.btn_close.right + 3.0,
            l.btn_close.bottom + 3.0,
        ),
        x,
        y,
    ) {
        return Some(UiAction::HideToTray);
    }

    // Scrollable panel hits (convert to content coordinates)
    if pt_in(l.viewport, x, y) {
        let cy = y - PANEL_TOP + scroll_y;
        if pt_in(l.preview_hit, x, cy) {
            return Some(UiAction::ToggleHover);
        }
        // All other config controls are disabled while Preview is off
        if cfg.preview_enabled {
            const SPEEDS: [CycleSpeed; 3] =
                [CycleSpeed::Slow, CycleSpeed::Normal, CycleSpeed::Fast];
            for (i, &seg) in l.speed_segs.iter().enumerate() {
                if pt_in(seg, x, cy) {
                    return Some(UiAction::SetSpeed(SPEEDS[i]));
                }
            }
            if pt_in(l.frames_drop, x, cy) {
                return Some(UiAction::OpenDropdown(DropdownKind::Frames));
            }
            if pt_in(l.default_drop, x, cy) {
                return Some(UiAction::OpenDropdown(DropdownKind::DefaultFrame));
            }
            if pt_in(l.prog_hit, x, cy) {
                return Some(UiAction::ToggleProgressBar);
            }
            const SIZES: [PreviewSize; 4] = [
                PreviewSize::Off,
                PreviewSize::Small,
                PreviewSize::Medium,
                PreviewSize::Large,
            ];
            for (i, &seg) in l.size_segs.iter().enumerate() {
                if pt_in(seg, x, cy) {
                    return Some(UiAction::SetPreviewSize(SIZES[i]));
                }
            }
        }
        // About GitHub link stays clickable even when Preview is disabled
        if pt_in(l.about_link, x, cy) {
            return Some(UiAction::OpenGithub);
        }
    }

    // Outside action buttons
    if !busy && pt_in(l.btn_top, x, y) {
        return Some(UiAction::CleanThumbnails);
    }
    if !busy && pt_in(l.btn_bottom, x, y) {
        return Some(UiAction::ToggleInstall);
    }
    if pt_in(l.btn_quit, x, y) {
        return Some(UiAction::Quit);
    }
    None
}

unsafe fn brush(rt: &ID2D1HwndRenderTarget, color: D2D1_COLOR_F) -> Result<ID2D1SolidColorBrush> { unsafe {
    rt.CreateSolidColorBrush(&color, None)
}}

unsafe fn d2d_text(
    rt: &ID2D1HwndRenderTarget,
    text: &str,
    fmt: &IDWriteTextFormat,
    rect: D2D_RECT_F,
    color: D2D1_COLOR_F,
) { unsafe {
    let Ok(b) = brush(rt, color) else { return };
    let wide: Vec<u16> = text.encode_utf16().collect();
    rt.DrawText(
        &wide,
        fmt,
        &rect,
        &b,
        D2D1_DRAW_TEXT_OPTIONS_CLIP,
        DWRITE_MEASURING_MODE_NATURAL,
    );
}}

unsafe fn d2d_round_box(
    rt: &ID2D1HwndRenderTarget,
    rect: D2D_RECT_F,
    radius: f32,
    fill: D2D1_COLOR_F,
    border: Option<D2D1_COLOR_F>,
) { unsafe {
    let rr = D2D1_ROUNDED_RECT {
        rect,
        radiusX: radius,
        radiusY: radius,
    };
    if let Ok(fb) = brush(rt, fill) {
        rt.FillRoundedRectangle(&rr, &fb);
    }
    if let Some(bc) = border {
        if let Ok(bb) = brush(rt, bc) {
            let stroke_rr = D2D1_ROUNDED_RECT {
                rect: rect_f(
                    rect.left + 0.5,
                    rect.top + 0.5,
                    rect.right - 0.5,
                    rect.bottom - 0.5,
                ),
                radiusX: radius,
                radiusY: radius,
            };
            rt.DrawRoundedRectangle(&stroke_rr, &bb, 1.0, None);
        }
    }
}}

unsafe fn d2d_toggle(
    rt: &ID2D1HwndRenderTarget,
    track: D2D_RECT_F,
    anim_t: f32,
    hovered: bool,
    enabled: bool,
) { unsafe {
    let t = anim_t.clamp(0.0, 1.0);
    let (fill, thumb_col) = if enabled {
        let off_col = if hovered { TOGGLE_OFF_HOVER } else { TOGGLE_OFF };
        let on_col = if hovered { ACCENT_HOVER } else { ACCENT };
        (lerp_color(off_col, on_col, t), TOGGLE_THUMB)
    } else {
        let off_dim = rgba(52, 52, 64, 0.45);
        let on_dim = rgba(157, 140, 245, 0.35);
        (lerp_color(off_dim, on_dim, t), rgba(252, 252, 255, 0.40))
    };

    let h = track.bottom - track.top;
    let r = h * 0.5;
    d2d_round_box(rt, track, r, fill, None);

    let pad = 2.5;
    let thumb_r = (h - pad * 2.0) * 0.5;
    let left_cx = track.left + pad + thumb_r;
    let right_cx = track.right - pad - thumb_r;
    let cx = lerp_f(left_cx, right_cx, t);
    let cy = (track.top + track.bottom) * 0.5;

    if let Ok(tb) = brush(rt, thumb_col) {
        rt.FillEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: cx, y: cy },
                radiusX: thumb_r,
                radiusY: thumb_r,
            },
            &tb,
        );
    }
}}

unsafe fn d2d_dropdown(
    rt: &ID2D1HwndRenderTarget,
    rect: D2D_RECT_F,
    label: &str,
    hovered: bool,
    open: bool,
    enabled: bool,
    fmt: &IDWriteTextFormat,
) { unsafe {
    let (fill, border, text_col, chev_col) = if enabled {
        (
            if hovered || open {
                DROPDOWN_HOVER
            } else {
                DROPDOWN_BG
            },
            if open { ACCENT } else { DROPDOWN_BORDER },
            TEXT_PRIMARY,
            if open { ACCENT } else { TEXT_DESC },
        )
    } else {
        (
            rgba(24, 24, 31, 0.5),
            rgba(56, 56, 70, 0.4),
            rgba(138, 140, 156, 0.45),
            rgba(138, 140, 156, 0.35),
        )
    };
    d2d_round_box(rt, rect, 7.0, fill, Some(border));

    d2d_text(
        rt,
        label,
        fmt,
        rect_f(rect.left + 10.0, rect.top, rect.right - 20.0, rect.bottom),
        text_col,
    );

    let cx = rect.right - 13.0;
    let cy = (rect.top + rect.bottom) * 0.5;
    if let Ok(cb) = brush(rt, chev_col) {
        let dy = if open && enabled { -2.0 } else { 2.0 };
        rt.DrawLine(
            D2D_POINT_2F { x: cx - 3.5, y: cy - dy * 0.5 },
            D2D_POINT_2F { x: cx, y: cy + dy * 1.1 },
            &cb,
            1.4,
            None,
        );
        rt.DrawLine(
            D2D_POINT_2F { x: cx, y: cy + dy * 1.1 },
            D2D_POINT_2F { x: cx + 3.5, y: cy - dy * 0.5 },
            &cb,
            1.4,
            None,
        );
    }
}}

unsafe fn d2d_progress_button(
    rt: &ID2D1HwndRenderTarget,
    rect: D2D_RECT_F,
    radius: f32,
    progress: f32,
    label: &str,
    fmt: &IDWriteTextFormat,
) { unsafe {
    let p = progress.clamp(0.0, 1.0);
    let split_x = (rect.left + (rect.right - rect.left) * p).clamp(rect.left, rect.right);

    if split_x < rect.right {
        rt.PushAxisAlignedClip(
            &rect_f(split_x, rect.top, rect.right, rect.bottom),
            D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        );
        d2d_round_box(rt, rect, radius, BTN_PROG_TRACK, None);
        d2d_text(rt, label, fmt, rect, TEXT_PRIMARY);
        rt.PopAxisAlignedClip();
    }

    if split_x > rect.left {
        rt.PushAxisAlignedClip(
            &rect_f(rect.left, rect.top, split_x, rect.bottom),
            D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        );
        d2d_round_box(rt, rect, radius, ACCENT, None);
        d2d_text(rt, label, fmt, rect, TEXT_DARK_ON_ACCENT);
        rt.PopAxisAlignedClip();
    }

    if let Ok(bb) = brush(rt, BTN_SEC_BORDER) {
        rt.DrawRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: rect_f(
                    rect.left + 0.5,
                    rect.top + 0.5,
                    rect.right - 0.5,
                    rect.bottom - 0.5,
                ),
                radiusX: radius,
                radiusY: radius,
            },
            &bb,
            1.0,
            None,
        );
    }
}}

unsafe fn render_ui() { unsafe {
    UI.with(|cell| {
        let borrow = cell.borrow();
        let Some(st) = borrow.as_ref() else { return };
        let rt = &st.d2d.rt;
        let f = &st.d2d.fonts;
        let l = compute_layout();
        let cfg = st.snapshot.config;

        rt.BeginDraw();
        rt.SetTransform(&Matrix3x2::identity());
        rt.Clear(Some(&BG_CANVAS));

        // 1. Header
        if let Ok(hb) = brush(rt, BG_HEADER) {
            rt.FillRectangle(&l.header, &hb);
        }
        if let Ok(lb) = brush(rt, HAIRLINE) {
            rt.FillRectangle(&rect_f(0.0, l.header.bottom - 1.0, CLIENT_W, l.header.bottom), &lb);
        }
        d2d_text(
            rt,
            "Sift",
            &f.title,
            rect_f(14.0, 0.0, l.btn_close.left - 8.0, l.header.bottom),
            TEXT_HEADER,
        );

        // Smooth anti-aliased red X close button
        let close_hover = st.hovered == Some(UiAction::HideToTray);
        if close_hover {
            d2d_round_box(rt, l.btn_close, 6.0, CLOSE_HOVER_BG, None);
        }
        let cx = (l.btn_close.left + l.btn_close.right) * 0.5;
        let cy = (l.btn_close.top + l.btn_close.bottom) * 0.5;
        if let Ok(xb) = brush(rt, if close_hover { CLOSE_RED_HOVER } else { CLOSE_RED }) {
            let d = 4.2;
            rt.DrawLine(
                D2D_POINT_2F { x: cx - d, y: cy - d },
                D2D_POINT_2F { x: cx + d, y: cy + d },
                &xb,
                1.6,
                None,
            );
            rt.DrawLine(
                D2D_POINT_2F { x: cx + d, y: cy - d },
                D2D_POINT_2F { x: cx - d, y: cy + d },
                &xb,
                1.6,
                None,
            );
        }

        // 2. Scrollable Config Panel
        d2d_round_box(rt, l.panel, 10.0, BG_PANEL, Some(BORDER_PANEL));

        rt.PushAxisAlignedClip(&l.viewport, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        rt.SetTransform(&Matrix3x2::translation(0.0, PANEL_TOP - st.scroll_y));

        let in_l = l.panel.left + 14.0;
        let in_r = l.panel.right - 18.0;

        // Row 1: Preview (always enabled)
        let prev_text_r = l.preview_toggle.left - 10.0;
        d2d_text(rt, "Preview", &f.bold, rect_f(in_l, 12.0, prev_text_r, 30.0), TEXT_PRIMARY);
        d2d_text(
            rt,
            "Preview frames by hovering over media files.",
            &f.desc,
            rect_f(in_l, 30.0, prev_text_r, 62.0),
            TEXT_DESC,
        );
        d2d_toggle(
            rt,
            l.preview_toggle,
            st.anim_preview,
            st.hovered == Some(UiAction::ToggleHover),
            true,
        );

        let sub_enabled = cfg.preview_enabled;
        let row_title_col = if sub_enabled {
            TEXT_PRIMARY
        } else {
            rgba(236, 237, 243, 0.36)
        };
        let row_desc_col = if sub_enabled {
            TEXT_DESC
        } else {
            rgba(138, 140, 156, 0.36)
        };

        // Row 2: Speed + animated segmented selector
        d2d_text(rt, "Speed", &f.bold, rect_f(in_l, 72.0, in_r, 90.0), row_title_col);
        d2d_text(
            rt,
            "Adjust the speed of the frame preview.",
            &f.desc,
            rect_f(in_l, 90.0, in_r, 108.0),
            row_desc_col,
        );
        let seg_track_col = if sub_enabled {
            SEG_TRACK_BG
        } else {
            rgba(21, 21, 27, 0.55)
        };
        let seg_border_col = if sub_enabled {
            SEG_TRACK_BORDER
        } else {
            rgba(48, 48, 60, 0.45)
        };
        d2d_round_box(rt, l.speed_track, 7.0, seg_track_col, Some(seg_border_col));

        let seg_pad = 2.0;
        let seg_w = (l.speed_track.right - l.speed_track.left - seg_pad * 2.0) / 3.0;
        let pill_l = l.speed_track.left + seg_pad + st.anim_speed * seg_w;
        let pill_r = rect_f(
            pill_l,
            l.speed_track.top + seg_pad,
            pill_l + seg_w,
            l.speed_track.bottom - seg_pad,
        );
        let speed_labels = ["Slow", "Normal", "Fast"];
        const SPEEDS: [CycleSpeed; 3] = [CycleSpeed::Slow, CycleSpeed::Normal, CycleSpeed::Fast];
        if sub_enabled {
            for (i, &seg) in l.speed_segs.iter().enumerate() {
                if st.hovered == Some(UiAction::SetSpeed(SPEEDS[i])) && cfg.speed != SPEEDS[i] {
                    d2d_round_box(rt, seg, 5.0, SEG_HOVER_BG, None);
                }
            }
        }
        let pill_col = if !sub_enabled {
            rgba(157, 140, 245, 0.28)
        } else if st.hovered == Some(UiAction::SetSpeed(cfg.speed)) {
            ACCENT_HOVER
        } else {
            ACCENT
        };
        d2d_round_box(rt, pill_r, 5.0, pill_col, None);
        for (i, &seg) in l.speed_segs.iter().enumerate() {
            let active_amount = (1.0 - (st.anim_speed - i as f32).abs()).clamp(0.0, 1.0);
            let is_near_active = active_amount > 0.5;
            let text_col = if sub_enabled {
                lerp_color(
                    if st.hovered == Some(UiAction::SetSpeed(SPEEDS[i])) {
                        TEXT_PRIMARY
                    } else {
                        TEXT_DESC
                    },
                    TEXT_DARK_ON_ACCENT,
                    active_amount,
                )
            } else {
                rgba(138, 140, 156, 0.42)
            };
            d2d_text(
                rt,
                speed_labels[i],
                if is_near_active { &f.seg_bold } else { &f.seg_norm },
                seg,
                text_col,
            );
        }

        // Row 3: Frames dropdown (2..=10)
        let f_text_r = l.frames_drop.left - 10.0;
        d2d_text(rt, "Frames", &f.bold, rect_f(in_l, 152.0, f_text_r, 170.0), row_title_col);
        d2d_text(
            rt,
            "How many frames to preview on hover.",
            &f.desc,
            rect_f(in_l, 170.0, f_text_r, 202.0),
            row_desc_col,
        );
        d2d_dropdown(
            rt,
            l.frames_drop,
            &cfg.frame_count.to_string(),
            sub_enabled && st.hovered == Some(UiAction::OpenDropdown(DropdownKind::Frames)),
            sub_enabled && st.open_dropdown == Some(DropdownKind::Frames),
            sub_enabled,
            &f.drop,
        );

        // Row 4: Default Frame dropdown (1..=Frames)
        let d_text_r = l.default_drop.left - 10.0;
        d2d_text(
            rt,
            "Default Frame",
            &f.bold,
            rect_f(in_l, 212.0, d_text_r, 230.0),
            row_title_col,
        );
        d2d_text(
            rt,
            "Select a default frame to show.",
            &f.desc,
            rect_f(in_l, 230.0, d_text_r, 262.0),
            row_desc_col,
        );
        d2d_dropdown(
            rt,
            l.default_drop,
            &(cfg.default_frame + 1).to_string(),
            sub_enabled && st.hovered == Some(UiAction::OpenDropdown(DropdownKind::DefaultFrame)),
            sub_enabled && st.open_dropdown == Some(DropdownKind::DefaultFrame),
            sub_enabled,
            &f.drop,
        );

        // Row 5: Show Progress toggle
        let p_text_r = l.prog_toggle.left - 10.0;
        d2d_text(
            rt,
            "Show Progress",
            &f.bold,
            rect_f(in_l, 272.0, p_text_r, 290.0),
            row_title_col,
        );
        d2d_text(
            rt,
            "Show or hide the progress bar on hover.",
            &f.desc,
            rect_f(in_l, 290.0, p_text_r, 322.0),
            row_desc_col,
        );
        d2d_toggle(
            rt,
            l.prog_toggle,
            st.anim_prog,
            sub_enabled && st.hovered == Some(UiAction::ToggleProgressBar),
            sub_enabled,
        );

        // Row 6: Bigger Preview animated segmented selector (Off | Small | Medium | Large)
        d2d_text(rt, "Bigger Preview", &f.bold, rect_f(in_l, 330.0, in_r, 348.0), row_title_col);
        d2d_text(
            rt,
            "Increase the size of the preview.",
            &f.desc,
            rect_f(in_l, 348.0, in_r, 366.0),
            row_desc_col,
        );
        d2d_round_box(rt, l.size_track, 7.0, seg_track_col, Some(seg_border_col));

        let sz_w = (l.size_track.right - l.size_track.left - seg_pad * 2.0) / 4.0;
        let sz_pill_l = l.size_track.left + seg_pad + st.anim_size * sz_w;
        let sz_pill = rect_f(
            sz_pill_l,
            l.size_track.top + seg_pad,
            sz_pill_l + sz_w,
            l.size_track.bottom - seg_pad,
        );
        let size_labels = ["Off", "Small", "Medium", "Large"];
        const SIZES: [PreviewSize; 4] = [
            PreviewSize::Off,
            PreviewSize::Small,
            PreviewSize::Medium,
            PreviewSize::Large,
        ];
        if sub_enabled {
            for (i, &seg) in l.size_segs.iter().enumerate() {
                if st.hovered == Some(UiAction::SetPreviewSize(SIZES[i]))
                    && cfg.preview_size != SIZES[i]
                {
                    d2d_round_box(rt, seg, 5.0, SEG_HOVER_BG, None);
                }
            }
        }
        let sz_pill_col = if !sub_enabled {
            rgba(157, 140, 245, 0.28)
        } else if st.hovered == Some(UiAction::SetPreviewSize(cfg.preview_size)) {
            ACCENT_HOVER
        } else {
            ACCENT
        };
        d2d_round_box(rt, sz_pill, 5.0, sz_pill_col, None);
        for (i, &seg) in l.size_segs.iter().enumerate() {
            let active_amount = (1.0 - (st.anim_size - i as f32).abs()).clamp(0.0, 1.0);
            let is_near_active = active_amount > 0.5;
            let text_col = if sub_enabled {
                lerp_color(
                    if st.hovered == Some(UiAction::SetPreviewSize(SIZES[i])) {
                        TEXT_PRIMARY
                    } else {
                        TEXT_DESC
                    },
                    TEXT_DARK_ON_ACCENT,
                    active_amount,
                )
            } else {
                rgba(138, 140, 156, 0.42)
            };
            d2d_text(
                rt,
                size_labels[i],
                if is_near_active { &f.seg_bold } else { &f.seg_norm },
                seg,
                text_col,
            );
        }

        // Centered About block at bottom inside scrollable config panel
        if let Ok(lb) = brush(rt, HAIRLINE) {
            rt.FillRectangle(&rect_f(in_l + 44.0, 414.0, in_r - 44.0, 415.0), &lb);
        }
        d2d_text(rt, "Sift", &f.about_title, rect_f(in_l, 424.0, in_r, 440.0), TEXT_PRIMARY);
        d2d_text(rt, APP_VERSION, &f.about_meta, rect_f(in_l, 440.0, in_r, 455.0), TEXT_DESC);
        d2d_text(rt, "by BNKZ", &f.about_meta, rect_f(in_l, 455.0, in_r, 470.0), TEXT_VERSION);
        let link_col = if st.hovered == Some(UiAction::OpenGithub) {
            ACCENT_HOVER
        } else {
            ACCENT
        };
        d2d_text(rt, GITHUB_DISPLAY, &f.about_meta, l.about_link, link_col);

        rt.SetTransform(&Matrix3x2::identity());

        // Subtle slim scrollbar thumb inside panel right edge
        let max_s = st.max_scroll();
        if max_s > 0.0 {
            let vp_h = l.viewport.bottom - l.viewport.top;
            let track_pad = 6.0;
            let track_h = vp_h - track_pad * 2.0;
            let thumb_h = (track_h * (vp_h / CONTENT_HEIGHT)).clamp(24.0, track_h);
            let frac = (st.scroll_y / max_s).clamp(0.0, 1.0);
            let thumb_y = l.viewport.top + track_pad + (track_h - thumb_h) * frac;
            let thumb_r = rect_f(l.panel.right - 6.5, thumb_y, l.panel.right - 3.5, thumb_y + thumb_h);
            d2d_round_box(rt, thumb_r, 1.5, SCROLL_THUMB, None);
        }

        rt.PopAxisAlignedClip();

        // 3. Action buttons OUTSIDE config panel
        let installed = st.snapshot.dll_installed;
        let busy_action = st.snapshot.busy_action;

        if busy_action == Some(UiAction::CleanThumbnails) {
            let lbl = st.snapshot.busy_label.unwrap_or("Cleaning...");
            d2d_progress_button(rt, l.btn_top, 8.0, st.display_progress, lbl, &f.btn_pri);
        } else {
            let h_top = busy_action.is_none() && st.hovered == Some(UiAction::CleanThumbnails);
            let dirty = st.snapshot.thumbs_dirty;
            let top_lbl = if dirty {
                "Apply & Clean Thumbnail Cache"
            } else {
                "Clean Thumbnail Cache"
            };
            let (bg, bd, tx, fmt) = if busy_action.is_some() {
                (BTN_DISABLED_BG, HAIRLINE, TEXT_DISABLED, &f.btn_sec)
            } else if dirty {
                (
                    if h_top { BTN_SEC_HOVER } else { BTN_SEC_BG },
                    if h_top { ACCENT_HOVER } else { ACCENT },
                    TEXT_PRIMARY,
                    &f.btn_pri,
                )
            } else {
                (
                    if h_top { BTN_SEC_HOVER } else { BTN_SEC_BG },
                    BTN_SEC_BORDER,
                    TEXT_PRIMARY,
                    &f.btn_sec,
                )
            };
            d2d_round_box(rt, l.btn_top, 8.0, bg, Some(bd));
            d2d_text(rt, top_lbl, fmt, l.btn_top, tx);
        }

        if busy_action == Some(UiAction::ToggleInstall) {
            let lbl = st.snapshot.busy_label.unwrap_or("Working...");
            d2d_progress_button(rt, l.btn_bottom, 8.0, st.display_progress, lbl, &f.btn_pri);
        } else {
            let h_bot = busy_action.is_none() && st.hovered == Some(UiAction::ToggleInstall);
            let (bg, bd, tx, fmt, lbl) = if busy_action.is_some() {
                (
                    BTN_DISABLED_BG,
                    HAIRLINE,
                    TEXT_DISABLED,
                    &f.btn_sec,
                    if installed { "Uninstall" } else { "Install" },
                )
            } else if installed {
                (
                    if h_bot { BTN_SEC_HOVER } else { BTN_SEC_BG },
                    BTN_SEC_BORDER,
                    TEXT_PRIMARY,
                    &f.btn_sec,
                    "Uninstall",
                )
            } else {
                let c = if h_bot { ACCENT_HOVER } else { ACCENT };
                (c, c, TEXT_DARK_ON_ACCENT, &f.btn_pri, "Install")
            };
            d2d_round_box(rt, l.btn_bottom, 8.0, bg, Some(bd));
            d2d_text(rt, lbl, fmt, l.btn_bottom, tx);
        }

        // 4. Footer status bar (5s slow fade)
        if let Ok(fb) = brush(rt, BG_FOOTER) {
            rt.FillRectangle(&l.footer, &fb);
        }
        if let Ok(lb) = brush(rt, HAIRLINE) {
            rt.FillRectangle(&rect_f(0.0, l.footer.top, CLIENT_W, l.footer.top + 1.0), &lb);
        }
        if !st.status_text.is_empty() && st.status_alpha > 0.01 {
            let col = lerp_color(BG_FOOTER, TEXT_MUTED, st.status_alpha);
            d2d_text(
                rt,
                &st.status_text,
                &f.small_left,
                rect_f(12.0, l.footer.top, l.btn_quit.left - 8.0, l.footer.bottom),
                col,
            );
        }
        d2d_text(
            rt,
            "Quit",
            &f.small_right,
            l.btn_quit,
            if st.hovered == Some(UiAction::Quit) {
                QUIT_HOVER
            } else {
                TEXT_MUTED
            },
        );

        // 5. Floating dropdown popover (drawn last on top of everything!)
        if let Some(kind) = st.open_dropdown {
            let menu = dropdown_menu_geometry(kind, cfg, st.scroll_y);
            d2d_round_box(rt, menu.box_rect, 8.0, MENU_BG, Some(MENU_BORDER));
            for (r, val) in menu.items {
                let (selected, item_action) = match kind {
                    DropdownKind::Frames => (cfg.frame_count == val, UiAction::SetFrameCount(val)),
                    DropdownKind::DefaultFrame => {
                        (cfg.default_frame + 1 == val, UiAction::SetDefaultFrame(val - 1))
                    }
                };
                let is_hover = st.hovered == Some(item_action);
                if selected {
                    d2d_round_box(rt, r, 5.0, ACCENT, None);
                    d2d_text(rt, &val.to_string(), &f.seg_bold, r, TEXT_DARK_ON_ACCENT);
                } else {
                    if is_hover {
                        d2d_round_box(rt, r, 5.0, MENU_HOVER, None);
                    }
                    d2d_text(
                        rt,
                        &val.to_string(),
                        &f.seg_norm,
                        r,
                        if is_hover { TEXT_PRIMARY } else { TEXT_DESC },
                    );
                }
            }
        }

        let _ = rt.EndDraw(None, None);
    });
}}

fn ease_toward(val: &mut f32, target: f32, factor: f32, eps: f32) -> bool {
    let diff = target - *val;
    if diff.abs() > eps {
        *val += diff * factor;
        true
    } else if (*val - target).abs() > 0.0001 {
        *val = target;
        true
    } else {
        false
    }
}

fn on_anim_tick(hwnd: HWND) {
    let mut repaint = false;

    UI.with(|cell| {
        if let Some(st) = cell.borrow_mut().as_mut() {
            let cfg = st.snapshot.config;

            if st.snapshot.busy_action.is_some() {
                let target = st.snapshot.target_progress.clamp(0.0, 1.0);
                repaint |= ease_toward(&mut st.display_progress, target, 0.16, 0.003);
            }

            repaint |= ease_toward(&mut st.anim_speed, cfg.speed as usize as f32, 0.24, 0.005);
            repaint |= ease_toward(&mut st.anim_size, cfg.preview_size as usize as f32, 0.24, 0.005);
            repaint |= ease_toward(
                &mut st.anim_preview,
                if cfg.preview_enabled { 1.0 } else { 0.0 },
                0.26,
                0.005,
            );
            repaint |= ease_toward(
                &mut st.anim_prog,
                if cfg.show_progress_bar { 1.0 } else { 0.0 },
                0.26,
                0.005,
            );
            repaint |= ease_toward(&mut st.scroll_y, st.target_scroll_y, 0.28, 0.25);

            if let Some(since) = st.status_since {
                let elapsed = since.elapsed().as_secs_f32();
                if elapsed >= STATUS_TOTAL_SECS {
                    st.status_text.clear();
                    st.status_since = None;
                    st.status_alpha = 0.0;
                    repaint = true;
                } else if elapsed >= STATUS_HOLD_SECS {
                    let fade_t =
                        (elapsed - STATUS_HOLD_SECS) / (STATUS_TOTAL_SECS - STATUS_HOLD_SECS);
                    let alpha = (1.0 - fade_t).clamp(0.0, 1.0);
                    st.status_alpha = alpha * alpha;
                    repaint = true;
                }
            }

            st.sync_timer();
        }
    });

    if repaint {
        unsafe {
            let _ = InvalidateRect(hwnd, None, false);
        }
    }
}

fn px_to_dip(lparam: LPARAM, dpi: u32) -> (f32, f32) {
    let px = (lparam.0 & 0xFFFF) as i16 as f32;
    let py = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
    let inv = 96.0 / dpi as f32;
    (px * inv, py * inv)
}

unsafe extern "system" fn control_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT { unsafe {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_TIMER if wparam.0 == ANIM_TIMER_ID => {
            on_anim_tick(hwnd);
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            render_ui();
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as i16) as f32;
            let mut changed = false;
            UI.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    if st.open_dropdown.is_some() {
                        st.open_dropdown = None;
                        changed = true;
                    } else {
                        let max_s = st.max_scroll();
                        let next = (st.target_scroll_y - (delta / 120.0) * 38.0).clamp(0.0, max_s);
                        if (next - st.target_scroll_y).abs() > 0.1 {
                            st.target_scroll_y = next;
                            st.sync_timer();
                            changed = true;
                        }
                    }
                }
            });
            if changed {
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let mut changed = false;
            let mut need_track = false;

            UI.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    let (x, y) = px_to_dip(lparam, st.dpi);
                    let hit = hit_test(
                        x,
                        y,
                        st.snapshot.config,
                        st.scroll_y,
                        st.open_dropdown,
                        st.snapshot.busy_action.is_some(),
                    );
                    if st.hovered != hit {
                        st.hovered = hit;
                        changed = true;
                    }
                    if !st.tracking_mouse {
                        st.tracking_mouse = true;
                        need_track = true;
                    }
                }
            });

            if need_track {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut tme);
            }
            if changed {
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            let mut changed = false;
            UI.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.tracking_mouse = false;
                    if st.hovered.is_some() {
                        st.hovered = None;
                        changed = true;
                    }
                }
            });
            if changed {
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let is_hand = UI.with(|cell| {
                cell.borrow()
                    .as_ref()
                    .map(|st| st.hovered.is_some())
                    .unwrap_or(false)
            });
            if is_hand {
                if let Ok(cur) = LoadCursorW(None, IDC_HAND) {
                    SetCursor(cur);
                    return LRESULT(1);
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_LBUTTONDOWN => {
            let allow_drag = UI.with(|cell| {
                cell.borrow().as_ref().map(|st| {
                    if st.open_dropdown.is_some() {
                        return false;
                    }
                    let (x, y) = px_to_dip(lparam, st.dpi);
                    hit_test(
                        x,
                        y,
                        st.snapshot.config,
                        st.scroll_y,
                        None,
                        st.snapshot.busy_action.is_some(),
                    )
                    .is_none()
                })
            })
            .unwrap_or(false);

            if allow_drag {
                let _ = ReleaseCapture();
                let _ = SendMessageW(hwnd, WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as usize), LPARAM(0));
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            enum ClickResult {
                None,
                RepaintOnly,
                Hide,
                Dispatch(UiAction, HWND),
            }

            let res = UI.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else {
                    return ClickResult::None;
                };
                let (x, y) = px_to_dip(lparam, st.dpi);
                let act = hit_test(
                    x,
                    y,
                    st.snapshot.config,
                    st.scroll_y,
                    st.open_dropdown,
                    st.snapshot.busy_action.is_some(),
                );

                match act {
                    Some(UiAction::OpenDropdown(kind)) => {
                        st.open_dropdown = if st.open_dropdown == Some(kind) {
                            None
                        } else {
                            Some(kind)
                        };
                        ClickResult::RepaintOnly
                    }
                    Some(UiAction::HideToTray) => {
                        st.open_dropdown = None;
                        ClickResult::Hide
                    }
                    Some(other) => {
                        st.open_dropdown = None;
                        ClickResult::Dispatch(other, st.notify_hwnd)
                    }
                    None => {
                        if st.open_dropdown.is_some() {
                            st.open_dropdown = None;
                            ClickResult::RepaintOnly
                        } else {
                            ClickResult::None
                        }
                    }
                }
            });

            match res {
                ClickResult::None => {}
                ClickResult::RepaintOnly => {
                    let _ = InvalidateRect(hwnd, None, false);
                }
                ClickResult::Hide => {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
                ClickResult::Dispatch(act, notify_hwnd) => {
                    let _ = InvalidateRect(hwnd, None, false);
                    let _ = PostMessageW(
                        notify_hwnd,
                        WM_APP_UI_ACTION,
                        WPARAM(act.to_usize()),
                        LPARAM(0),
                    );
                }
            }
            LRESULT(0)
        }
        WM_APP_SHOW_WINDOW => {
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = ShowWindow(hwnd, SW_HIDE);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}}
