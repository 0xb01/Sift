use crate::explorer::HoveredVideo;
use sift_core::bitmap::Frame;
use sift_core::config::{PreviewSize, SiftConfig};
use std::cell::RefCell;
use std::path::PathBuf;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleDC, CreateSolidBrush, DeleteDC, DeleteObject, EndPaint,
    FillRect, FrameRect, GetMonitorInfoW, InvalidateRect, MonitorFromPoint, SelectObject, HBITMAP,
    MONITORINFO, MONITOR_DEFAULTTONEAREST, PAINTSTRUCT, SRCCOPY,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetForegroundWindow, KillTimer, RegisterClassW, SetTimer,
    SetWindowPos, ShowWindow, HWND_TOPMOST, SWP_NOACTIVATE, SW_HIDE, SW_SHOWNOACTIVATE,
    WM_ERASEBKGND, WM_PAINT, WM_TIMER, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows_core::{w, Result};

const OVERLAY_CLASS: windows_core::PCWSTR = w!("SiftHoverOverlayWindow");
const CYCLE_TIMER_ID: usize = 1;
const INDICATOR_BAR_HEIGHT: i32 = 10;
const FRAME_BORDER_PX: i32 = 2;

struct OverlayState {
    frames: Vec<HBITMAP>,
    width: i32,
    height: i32,
    index: usize,
    visible: bool,
    show_progress_bar: bool,
    active_path: Option<PathBuf>,
    active_item_rect: RECT,
    active_root: HWND,
    active_fg: HWND,
}

impl OverlayState {
    fn new() -> Self {
        Self {
            frames: Vec::new(),
            width: 0,
            height: 0,
            index: 0,
            visible: false,
            show_progress_bar: true,
            active_path: None,
            active_item_rect: RECT::default(),
            active_root: HWND::default(),
            active_fg: HWND::default(),
        }
    }

    fn clear_bitmaps(&mut self) {
        for bmp in self.frames.drain(..) {
            unsafe {
                let _ = DeleteObject(bmp);
            }
        }
    }
}

impl Drop for OverlayState {
    fn drop(&mut self) {
        self.clear_bitmaps();
    }
}

thread_local! {
    static STATE: RefCell<OverlayState> = RefCell::new(OverlayState::new());
}

pub struct OverlayWindow {
    hwnd: HWND,
}

impl OverlayWindow {
    pub fn create() -> Result<Self> {
        unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None)?.into();
            let wc = WNDCLASSW {
                lpfnWndProc: Some(overlay_wndproc),
                hInstance: hinst,
                lpszClassName: OVERLAY_CLASS,
                ..Default::default()
            };
            RegisterClassW(&wc);

            let ex_style =
                WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW;
            let hwnd = CreateWindowExW(
                ex_style,
                OVERLAY_CLASS,
                w!("Sift Preview"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                hinst,
                None,
            )?;
            Ok(Self { hwnd })
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn is_visible(&self) -> bool {
        STATE.with(|s| s.borrow().visible)
    }

    pub fn active_path(&self) -> Option<PathBuf> {
        STATE.with(|s| s.borrow().active_path.clone())
    }

    pub fn should_stay_visible(&self, pt: POINT, cur_fg: HWND) -> bool {
        let (visible, r, active_root, active_fg) = STATE.with(|s| {
            let st = s.borrow();
            (st.visible, st.active_item_rect, st.active_root, st.active_fg)
        });
        if !visible {
            return false;
        }
        const PAD: i32 = 4;
        if pt.x < r.left - PAD || pt.x > r.right + PAD || pt.y < r.top - PAD || pt.y > r.bottom + PAD
        {
            return false;
        }
        if !cur_fg.0.is_null() && cur_fg != active_fg && cur_fg != active_root {
            return false;
        }
        crate::explorer::is_cursor_on_window(pt, active_root, self.hwnd)
    }

    pub fn show(&self, hover: &HoveredVideo, raw_frames: &[Frame], cfg: &SiftConfig) {
        let Some(first) = raw_frames.first() else {
            return;
        };
        if first.width == 0 || first.height == 0 {
            return;
        }

        let (x, y, win_w, win_h) = compute_overlay_rect(
            hover,
            first.width,
            first.height,
            cfg.preview_size,
        );
        let mut bitmaps = Vec::with_capacity(raw_frames.len());
        for f in raw_frames {
            let scaled = f.resize_exact(win_w as u32, win_h as u32);
            if let Ok(hbmp) = scaled.to_hbitmap() {
                bitmaps.push(hbmp);
            }
        }
        if bitmaps.is_empty() {
            return;
        }

        let frame_count = bitmaps.len();
        let active_root = HWND(hover.root_hwnd as *mut _);
        let active_fg = unsafe { GetForegroundWindow() };

        STATE.with(|s| {
            let mut st = s.borrow_mut();
            st.clear_bitmaps();
            st.frames = bitmaps;
            st.width = win_w;
            st.height = win_h;
            st.index = 0; // Hover starts cycling from Frame 1 -> 2 -> ...
            st.visible = true;
            st.show_progress_bar = cfg.show_progress_bar;
            st.active_path = Some(hover.path.clone());
            st.active_item_rect = hover.item_rect;
            st.active_root = active_root;
            st.active_fg = active_fg;
        });

        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                x,
                y,
                win_w,
                win_h,
                SWP_NOACTIVATE,
            );
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            let _ = InvalidateRect(self.hwnd, None, false);
            if frame_count > 1 {
                let _ = SetTimer(self.hwnd, CYCLE_TIMER_ID, cfg.speed.interval_ms(), None);
            } else {
                let _ = KillTimer(self.hwnd, CYCLE_TIMER_ID);
            }
        }
    }

    pub fn hide(&self) {
        unsafe {
            let _ = KillTimer(self.hwnd, CYCLE_TIMER_ID);
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        STATE.with(|s| {
            let mut st = s.borrow_mut();
            st.visible = false;
            st.active_path = None;
            st.active_root = HWND::default();
            st.active_fg = HWND::default();
            st.clear_bitmaps();
        });
    }
}

fn compute_overlay_rect(
    hover: &HoveredVideo,
    src_w: u32,
    src_h: u32,
    size: PreviewSize,
) -> (i32, i32, i32, i32) {
    let aspect = src_w as f64 / src_h as f64;
    let (target_w, min_h, max_h, _) = size.dimensions();
    let (w, h) = if aspect >= 1.0 {
        let h = ((target_w as f64 / aspect).round() as i32).clamp(min_h, max_h);
        (target_w, h)
    } else {
        let h = max_h;
        let w = ((h as f64 * aspect).round() as i32).clamp(110, target_w);
        (w, h)
    };

    let anchor = POINT {
        x: hover.item_rect.left,
        y: hover.item_rect.bottom,
    };
    let work = monitor_work_area(anchor);

    let mut x = hover.item_rect.left + (hover.item_rect.right - hover.item_rect.left - w) / 2;
    let mut y = hover.item_rect.bottom + 6;
    if y + h > work.bottom {
        y = hover.item_rect.top - h - 6;
    }
    x = x.clamp(work.left + 6, (work.right - w - 6).max(work.left + 6));
    y = y.clamp(work.top + 6, (work.bottom - h - 6).max(work.top + 6));
    (x, y, w, h)
}

fn monitor_work_area(pt: POINT) -> RECT {
    unsafe {
        let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut info).as_bool() {
            info.rcWork
        } else {
            RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            }
        }
    }
}

unsafe extern "system" fn overlay_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT { unsafe {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_TIMER if wparam.0 == CYCLE_TIMER_ID => {
            STATE.with(|s| {
                let mut st = s.borrow_mut();
                if !st.frames.is_empty() {
                    st.index = (st.index + 1) % st.frames.len();
                }
            });
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            STATE.with(|s| {
                let st = s.borrow();
                if let Some(&bmp) = st.frames.get(st.index) {
                    let mem_dc = CreateCompatibleDC(hdc);
                    let old = SelectObject(mem_dc, bmp);
                    let _ = BitBlt(hdc, 0, 0, st.width, st.height, mem_dc, 0, 0, SRCCOPY);
                    SelectObject(mem_dc, old);
                    let _ = DeleteDC(mem_dc);

                    if st.show_progress_bar && st.frames.len() > 1 {
                        draw_progress_pills(hdc, st.width, st.height, st.frames.len(), st.index);
                    }
                    draw_frame_border(hdc, st.width, st.height);
                }
            });
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}}

unsafe fn draw_progress_pills(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    w: i32,
    h: i32,
    count: usize,
    active: usize,
) { unsafe {
    if count == 0 || h < 24 || w < 40 {
        return;
    }
    let bg_brush = CreateSolidBrush(COLORREF(0x00181818));
    let bar_rect = RECT {
        left: FRAME_BORDER_PX,
        top: h - INDICATOR_BAR_HEIGHT - FRAME_BORDER_PX,
        right: w - FRAME_BORDER_PX,
        bottom: h - FRAME_BORDER_PX,
    };
    FillRect(hdc, &bar_rect, bg_brush);
    let _ = DeleteObject(bg_brush);

    let gap = 4;
    let margin = 6 + FRAME_BORDER_PX;
    let usable_w = (w - margin * 2 - gap * (count as i32 - 1)).max(count as i32);
    let seg_w = usable_w / count as i32;

    let active_brush = CreateSolidBrush(COLORREF(0x00F58C9D)); // Soft lavender #9D8CF5
    let inactive_brush = CreateSolidBrush(COLORREF(0x00525264));
    for i in 0..count {
        let left = margin + i as i32 * (seg_w + gap);
        let seg_rect = RECT {
            left,
            top: h - INDICATOR_BAR_HEIGHT - FRAME_BORDER_PX + 3,
            right: (left + seg_w).min(w - margin),
            bottom: h - FRAME_BORDER_PX - 3,
        };
        FillRect(
            hdc,
            &seg_rect,
            if i == active {
                active_brush
            } else {
                inactive_brush
            },
        );
    }
    let _ = DeleteObject(active_brush);
    let _ = DeleteObject(inactive_brush);
}}

/// Draws a crisp 2px border (soft lavender outer 1px + dark obsidian inner 1px) around preview frame.
unsafe fn draw_frame_border(hdc: windows::Win32::Graphics::Gdi::HDC, w: i32, h: i32) { unsafe {
    if w < 8 || h < 8 {
        return;
    }
    let outer_brush = CreateSolidBrush(COLORREF(0x00F58C9D)); // #9D8CF5
    let inner_brush = CreateSolidBrush(COLORREF(0x001B1616)); // #16161B
    let outer = RECT {
        left: 0,
        top: 0,
        right: w,
        bottom: h,
    };
    let inner = RECT {
        left: 1,
        top: 1,
        right: w - 1,
        bottom: h - 1,
    };
    FrameRect(hdc, &outer, outer_brush);
    FrameRect(hdc, &inner, inner_brush);
    let _ = DeleteObject(outer_brush);
    let _ = DeleteObject(inner_brush);
}}
