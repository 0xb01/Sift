#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod explorer;
mod overlay;
mod system;
mod ui;
mod worker;

use explorer::ExplorerProbe;
use overlay::OverlayWindow;
use sift_core::config::SiftConfig;
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::Instant;
use ui::{
    ControlWindow, UiAction, UiSnapshot, MAIN_WINDOW_CLASS, WM_APP_SHOW_WINDOW, WM_APP_UI_ACTION,
};
use windows::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VIRTUAL_KEY, VK_BACK, VK_DELETE, VK_ESCAPE, VK_LBUTTON, VK_MBUTTON,
    VK_RBUTTON, VK_RETURN, VK_SPACE, VK_XBUTTON1, VK_XBUTTON2,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DispatchMessageW,
    FindWindowW, GetCursorPos, GetForegroundWindow, GetMessageW, GetSystemMetrics, KillTimer,
    LoadIconW, LoadImageW, PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW,
    SetForegroundWindow, SetTimer, TrackPopupMenu, TranslateMessage, HICON, IDI_APPLICATION,
    IMAGE_ICON, LR_DEFAULTCOLOR, MF_SEPARATOR, MF_STRING, MSG, SM_CXSMICON, SM_CYSMICON,
    TPM_BOTTOMALIGN, TPM_LEFTALIGN, WM_APP, WM_COMMAND, WM_DESTROY, WM_LBUTTONDBLCLK, WM_LBUTTONUP,
    WM_RBUTTONUP, WM_TIMER, WNDCLASSW, WS_EX_TOOLWINDOW,
};
use windows_core::{w, PCWSTR, Result};
use worker::{FrameWorker, WM_APP_FRAMES_READY};

const TRAY_CLASS: windows_core::PCWSTR = w!("SiftTrayMessageWindow");
const WM_TRAY_ICON: u32 = WM_APP + 1;
const WM_APP_TASK_DONE: u32 = WM_APP + 11;
const WM_APP_TASK_PROGRESS: u32 = WM_APP + 12;

const POLL_TIMER_ID: usize = 100;
const TRAY_RETRY_TIMER_ID: usize = 101;
const POLL_INTERVAL_MS: u32 = 85;
const HOVER_DWELL_MS: u128 = 220;
const CURSOR_JITTER_PX: i32 = 5;

const CMD_OPEN: usize = 1000;
const CMD_TOGGLE_PAUSE: usize = 1001;
const CMD_EXIT: usize = 1005;

static WM_TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
static TASK_RESULT_MSG: Mutex<Option<String>> = Mutex::new(None);

struct AppState {
    tray_hwnd: HWND,
    window: ControlWindow,
    probe: ExplorerProbe,
    overlay: OverlayWindow,
    worker: FrameWorker,
    config: SiftConfig,
    applied_frame_count: u8,
    applied_default_frame: u8,
    dll_changed: bool,
    busy_action: Option<UiAction>,
    busy_label: Option<&'static str>,
    target_progress: f32,
    last_pt: POINT,
    dwell_start: Instant,
    dwell_fg: HWND,
    probed_this_dwell: bool,
    pending_gen: u64,
    pending_path: Option<PathBuf>,
}

impl AppState {
    fn thumbs_dirty(&self) -> bool {
        self.dll_changed
            || self.config.frame_count != self.applied_frame_count
            || self.config.default_frame != self.applied_default_frame
    }

    fn snapshot(&self) -> UiSnapshot {
        UiSnapshot {
            config: self.config,
            dll_installed: system::is_extension_installed(),
            thumbs_dirty: self.thumbs_dirty(),
            busy_action: self.busy_action,
            busy_label: self.busy_label,
            target_progress: self.target_progress,
        }
    }

    fn refresh_ui(&self) {
        self.window.update(self.snapshot());
    }
}

thread_local! {
    static APP: RefCell<Option<AppState>> = const { RefCell::new(None) };
}

fn main() -> Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _mutex = CreateMutexW(None, true, w!("Local\\SiftSingleInstanceMutex"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(existing) = FindWindowW(MAIN_WINDOW_CLASS, None) {
                if !existing.0.is_null() {
                    let _ = PostMessageW(existing, WM_APP_SHOW_WINDOW, WPARAM(0), LPARAM(0));
                }
            }
            return Ok(());
        }
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
    }

    let result = run();
    unsafe {
        CoUninitialize();
    }
    result
}

fn run() -> Result<()> {
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None)?.into();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(tray_wndproc),
            hInstance: hinst,
            lpszClassName: TRAY_CLASS,
            ..Default::default()
        };
        RegisterClassW(&wc);

        WM_TASKBAR_CREATED.store(
            RegisterWindowMessageW(w!("TaskbarCreated")),
            Ordering::Relaxed,
        );

        // Hidden top-level window (not HWND_MESSAGE) so Windows delivers TaskbarCreated broadcasts.
        let tray_hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            TRAY_CLASS,
            w!("Sift"),
            Default::default(),
            0,
            0,
            0,
            0,
            None,
            None,
            hinst,
            None,
        )?;

        add_tray_icon(tray_hwnd);

        let config = SiftConfig::load();
        let start_in_tray = std::env::args().any(|a| a.eq_ignore_ascii_case("--tray"));
        system::set_startup_enabled(config.preview_enabled);

        let initial_snap = UiSnapshot {
            config,
            dll_installed: system::is_extension_installed(),
            thumbs_dirty: false,
            busy_action: None,
            busy_label: None,
            target_progress: 0.0,
        };

        let initial_status = if config.preview_enabled {
            Some("Sift active".to_string())
        } else {
            None
        };

        let window = ControlWindow::create(
            tray_hwnd,
            initial_snap,
            initial_status,
            !start_in_tray,
        )?;
        let probe = ExplorerProbe::new()?;
        let overlay = OverlayWindow::create()?;
        let worker = FrameWorker::spawn(tray_hwnd);

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let init_fg = GetForegroundWindow();

        APP.with(|cell| {
            *cell.borrow_mut() = Some(AppState {
                tray_hwnd,
                window,
                probe,
                overlay,
                worker,
                config,
                applied_frame_count: config.frame_count,
                applied_default_frame: config.default_frame,
                dll_changed: false,
                busy_action: None,
                busy_label: None,
                target_progress: 0.0,
                last_pt: pt,
                dwell_start: Instant::now(),
                dwell_fg: init_fg,
                probed_this_dwell: false,
                pending_gen: 0,
                pending_path: None,
            });
        });

        let _ = SetTimer(tray_hwnd, POLL_TIMER_ID, POLL_INTERVAL_MS, None);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        remove_tray_icon(tray_hwnd);
        APP.with(|cell| {
            *cell.borrow_mut() = None;
        });
    }
    Ok(())
}

fn handle_ui_action(action: UiAction) {
    match action {
        UiAction::HideToTray | UiAction::OpenDropdown(_) => {}
        UiAction::ToggleHover => {
            APP.with(|cell| {
                if let Some(app) = cell.borrow_mut().as_mut() {
                    app.config.preview_enabled = !app.config.preview_enabled;
                    app.config.save();
                    system::set_startup_enabled(app.config.preview_enabled);
                    if !app.config.preview_enabled {
                        app.overlay.hide();
                        app.worker.cancel_pending();
                        app.window.set_status("Preview disabled");
                    } else {
                        app.window.set_status("Preview enabled");
                    }
                    app.refresh_ui();
                }
            });
        }
        UiAction::SetSpeed(speed) => {
            APP.with(|cell| {
                if let Some(app) = cell.borrow_mut().as_mut() {
                    if app.config.speed != speed {
                        app.config.speed = speed;
                        app.config.save();
                        app.window.set_status(format!("Speed: {}", speed.label()));
                        app.refresh_ui();
                    }
                }
            });
        }
        UiAction::SetFrameCount(count) => {
            APP.with(|cell| {
                if let Some(app) = cell.borrow_mut().as_mut() {
                    if app.config.frame_count != count {
                        app.config.set_frame_count(count);
                        app.config.save();
                        app.overlay.hide();
                        app.worker.cancel_pending();
                        app.window.set_status(format!(
                            "{} frames · Default {}",
                            app.config.frame_count,
                            app.config.default_frame + 1
                        ));
                        app.refresh_ui();
                    }
                }
            });
        }
        UiAction::SetDefaultFrame(frame_idx) => {
            APP.with(|cell| {
                if let Some(app) = cell.borrow_mut().as_mut() {
                    let prev = app.config.default_frame;
                    app.config.set_default_frame(frame_idx);
                    if app.config.default_frame != prev {
                        app.config.save();
                        app.window
                            .set_status(format!("Default frame {}", app.config.default_frame + 1));
                        app.refresh_ui();
                    }
                }
            });
        }
        UiAction::ToggleProgressBar => {
            APP.with(|cell| {
                if let Some(app) = cell.borrow_mut().as_mut() {
                    app.config.show_progress_bar = !app.config.show_progress_bar;
                    app.config.save();
                    app.window.set_status(if app.config.show_progress_bar {
                        "Progress bar shown"
                    } else {
                        "Progress bar hidden"
                    });
                    app.refresh_ui();
                }
            });
        }
        UiAction::SetPreviewSize(size) => {
            APP.with(|cell| {
                if let Some(app) = cell.borrow_mut().as_mut() {
                    if app.config.preview_size != size {
                        app.config.preview_size = size;
                        app.config.save();
                        app.overlay.hide();
                        app.window
                            .set_status(format!("Preview size: {}", size.label()));
                        app.refresh_ui();
                    }
                }
            });
        }
        UiAction::OpenGithub => {
            system::open_github_url();
        }
        UiAction::ToggleInstall => {
            let target_install = !system::is_extension_installed();
            let tray_raw = APP.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let app = borrow.as_mut()?;
                if app.busy_action.is_some() {
                    return None;
                }
                app.busy_action = Some(UiAction::ToggleInstall);
                app.busy_label = Some(if target_install {
                    "Installing..."
                } else {
                    "Uninstalling..."
                });
                app.target_progress = 0.1;
                app.refresh_ui();
                Some(app.tray_hwnd.0 as usize)
            });

            if let Some(hwnd_raw) = tray_raw {
                std::thread::spawn(move || {
                    let post_prog = |pct: u32| unsafe {
                        let _ = PostMessageW(
                            HWND(hwnd_raw as *mut _),
                            WM_APP_TASK_PROGRESS,
                            WPARAM(pct as usize),
                            LPARAM(0),
                        );
                    };
                    let msg = match system::set_extension_installed(target_install, post_prog) {
                        Ok(s) | Err(s) => s,
                    };
                    if let Ok(mut slot) = TASK_RESULT_MSG.lock() {
                        *slot = Some(msg);
                    }
                    unsafe {
                        let _ = PostMessageW(
                            HWND(hwnd_raw as *mut _),
                            WM_APP_TASK_DONE,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                });
            }
        }
        UiAction::CleanThumbnails => {
            let tray_raw = APP.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let app = borrow.as_mut()?;
                if app.busy_action.is_some() {
                    return None;
                }
                app.busy_action = Some(UiAction::CleanThumbnails);
                app.busy_label = Some("Cleaning...");
                app.target_progress = 0.1;
                app.overlay.hide();
                app.worker.cancel_pending();
                app.refresh_ui();
                Some(app.tray_hwnd.0 as usize)
            });

            if let Some(hwnd_raw) = tray_raw {
                std::thread::spawn(move || {
                    let post_prog = |pct: u32| unsafe {
                        let _ = PostMessageW(
                            HWND(hwnd_raw as *mut _),
                            WM_APP_TASK_PROGRESS,
                            WPARAM(pct as usize),
                            LPARAM(0),
                        );
                    };
                    let msg = match system::clean_all_thumbnails(post_prog) {
                        Ok(s) | Err(s) => s,
                    };
                    if let Ok(mut slot) = TASK_RESULT_MSG.lock() {
                        *slot = Some(msg);
                    }
                    unsafe {
                        let _ = PostMessageW(
                            HWND(hwnd_raw as *mut _),
                            WM_APP_TASK_DONE,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                });
            }
        }
        UiAction::Quit => unsafe {
            PostQuitMessage(0);
        },
    }
}

unsafe fn load_tray_icon() -> HICON {
    unsafe {
        if let Ok(hinst) = GetModuleHandleW(None) {
            let cx = GetSystemMetrics(SM_CXSMICON).max(16);
            let cy = GetSystemMetrics(SM_CYSMICON).max(16);
            if let Ok(h) = LoadImageW(
                hinst,
                PCWSTR(1 as *const u16),
                IMAGE_ICON,
                cx,
                cy,
                LR_DEFAULTCOLOR,
            ) {
                return HICON(h.0);
            }
        }
        LoadIconW(None, IDI_APPLICATION).unwrap_or_default()
    }
}

unsafe fn add_tray_icon(hwnd: HWND) { unsafe {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY_ICON,
        hIcon: load_tray_icon(),
        ..Default::default()
    };
    let tip: Vec<u16> = "Sift".encode_utf16().collect();
    let len = tip.len().min(nid.szTip.len() - 1);
    nid.szTip[..len].copy_from_slice(&tip[..len]);
    if !Shell_NotifyIconW(NIM_ADD, &nid).as_bool() {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}}

unsafe fn remove_tray_icon(hwnd: HWND) { unsafe {
    let nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    };
    let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
}}

unsafe fn show_tray_menu(hwnd: HWND, preview_enabled: bool) { unsafe {
    let Ok(menu) = CreatePopupMenu() else {
        return;
    };
    let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN, w!("Open Sift"));
    let toggle_label = if preview_enabled {
        w!("Disable Preview")
    } else {
        w!("Enable Preview")
    };
    let _ = AppendMenuW(menu, MF_STRING, CMD_TOGGLE_PAUSE, toggle_label);
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    let _ = AppendMenuW(menu, MF_STRING, CMD_EXIT, w!("Quit Sift"));

    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let _ = SetForegroundWindow(hwnd);
    let _ = TrackPopupMenu(menu, TPM_LEFTALIGN | TPM_BOTTOMALIGN, pt.x, pt.y, 0, hwnd, None);
    let _ = DestroyMenu(menu);
}}

fn poll_dismiss_input() -> bool {
    const DISMISS_KEYS: [VIRTUAL_KEY; 10] = [
        VK_LBUTTON,
        VK_RBUTTON,
        VK_MBUTTON,
        VK_XBUTTON1,
        VK_XBUTTON2,
        VK_RETURN,
        VK_ESCAPE,
        VK_SPACE,
        VK_BACK,
        VK_DELETE,
    ];
    let mut triggered = false;
    unsafe {
        for vk in DISMISS_KEYS {
            if (GetAsyncKeyState(vk.0 as i32) as u16 & 0x8001) != 0 {
                triggered = true;
            }
        }
    }
    triggered
}

fn on_poll_tick() {
    let dismiss_input = poll_dismiss_input();
    let mut pt = POINT::default();
    let cur_fg = unsafe {
        if GetCursorPos(&mut pt).is_err() {
            return;
        }
        GetForegroundWindow()
    };

    APP.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(app) = borrow.as_mut() else {
            return;
        };

        if !app.config.preview_enabled || app.busy_action.is_some() {
            if app.overlay.is_visible() {
                app.overlay.hide();
            }
            return;
        }

        let moved = (pt.x - app.last_pt.x).abs() > CURSOR_JITTER_PX
            || (pt.y - app.last_pt.y).abs() > CURSOR_JITTER_PX;

        if dismiss_input {
            if app.overlay.is_visible() {
                app.overlay.hide();
            }
            app.worker.cancel_pending();
            app.pending_path = None;
            app.last_pt = pt;
            app.dwell_fg = cur_fg;
            app.probed_this_dwell = true;
            return;
        }

        if app.overlay.is_visible() && !app.overlay.should_stay_visible(pt, cur_fg) {
            app.overlay.hide();
            app.worker.cancel_pending();
            app.pending_path = None;
            if !moved {
                app.probed_this_dwell = true;
            }
        }

        if moved {
            app.last_pt = pt;
            app.dwell_start = Instant::now();
            app.dwell_fg = cur_fg;
            app.probed_this_dwell = false;
            return;
        }

        if app.probed_this_dwell || app.dwell_start.elapsed().as_millis() < HOVER_DWELL_MS {
            return;
        }
        app.probed_this_dwell = true;

        if !cur_fg.0.is_null() && cur_fg != app.dwell_fg {
            return;
        }

        if let Some(hover) = app.probe.probe_at_point(pt) {
            if app.overlay.active_path().as_ref() == Some(&hover.path)
                || app.pending_path.as_ref() == Some(&hover.path)
            {
                return;
            }
            let (_, _, _, max_dim) = app.config.preview_size.dimensions();
            app.pending_path = Some(hover.path.clone());
            app.pending_gen = app.worker.request(hover, app.config.frame_count, max_dim);
        }
    });
}

fn on_frames_ready(gen_id: u64) {
    if poll_dismiss_input() {
        APP.with(|cell| {
            if let Some(app) = cell.borrow_mut().as_mut() {
                if app.overlay.is_visible() {
                    app.overlay.hide();
                }
                app.worker.cancel_pending();
                app.pending_path = None;
                app.probed_this_dwell = true;
            }
        });
        return;
    }

    let mut pt = POINT::default();
    let cur_fg = unsafe {
        let _ = GetCursorPos(&mut pt);
        GetForegroundWindow()
    };

    APP.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(app) = borrow.as_mut() else {
            return;
        };
        if !app.config.preview_enabled || app.busy_action.is_some() || gen_id != app.pending_gen {
            return;
        }
        app.pending_path = None;
        let Some(payload) = app.worker.take_ready(gen_id) else {
            return;
        };

        let root = HWND(payload.hover.root_hwnd as *mut _);
        if !cur_fg.0.is_null() && cur_fg != app.dwell_fg && cur_fg != root {
            return;
        }
        if !explorer::is_cursor_on_window(pt, root, app.overlay.hwnd()) {
            return;
        }

        let r = payload.hover.item_rect;
        if pt.x >= r.left - 4 && pt.x <= r.right + 4 && pt.y >= r.top - 4 && pt.y <= r.bottom + 4 {
            app.overlay.show(&payload.hover, &payload.frames, &app.config);
        }
    });
}

unsafe extern "system" fn tray_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT { unsafe {
    let tb_created = WM_TASKBAR_CREATED.load(Ordering::Relaxed);
    if tb_created != 0 && msg == tb_created {
        add_tray_icon(hwnd);
        let _ = SetTimer(hwnd, TRAY_RETRY_TIMER_ID, 1500, None);
        return LRESULT(0);
    }

    match msg {
        WM_TIMER if wparam.0 == POLL_TIMER_ID => {
            on_poll_tick();
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TRAY_RETRY_TIMER_ID => {
            let _ = KillTimer(hwnd, TRAY_RETRY_TIMER_ID);
            add_tray_icon(hwnd);
            LRESULT(0)
        }
        WM_APP_FRAMES_READY => {
            on_frames_ready(wparam.0 as u64);
            LRESULT(0)
        }
        WM_APP_UI_ACTION => {
            if let Some(action) = UiAction::from_usize(wparam.0) {
                handle_ui_action(action);
            }
            LRESULT(0)
        }
        WM_APP_TASK_PROGRESS => {
            let pct = (wparam.0 as f32 / 100.0).clamp(0.0, 1.0);
            APP.with(|cell| {
                if let Some(app) = cell.borrow_mut().as_mut() {
                    app.target_progress = pct;
                    app.refresh_ui();
                }
            });
            LRESULT(0)
        }
        WM_APP_TASK_DONE => {
            let msg_text = TASK_RESULT_MSG
                .lock()
                .ok()
                .and_then(|mut s| s.take())
                .unwrap_or_default();
            APP.with(|cell| {
                if let Some(app) = cell.borrow_mut().as_mut() {
                    match app.busy_action {
                        Some(UiAction::CleanThumbnails) => {
                            app.applied_frame_count = app.config.frame_count;
                            app.applied_default_frame = app.config.default_frame;
                            app.dll_changed = false;
                        }
                        Some(UiAction::ToggleInstall) => {
                            if msg_text == "Sift installed" || msg_text == "Sift uninstalled" {
                                app.dll_changed = true;
                            }
                        }
                        _ => {}
                    }
                    app.busy_action = None;
                    app.busy_label = None;
                    app.target_progress = 0.0;
                    app.refresh_ui();
                    if !msg_text.is_empty() {
                        app.window.set_status(msg_text);
                    }
                }
            });
            add_tray_icon(hwnd);
            let _ = SetTimer(hwnd, TRAY_RETRY_TIMER_ID, 1500, None);
            LRESULT(0)
        }
        WM_TRAY_ICON => {
            match lparam.0 as u32 {
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                    APP.with(|cell| {
                        if let Some(app) = cell.borrow().as_ref() {
                            app.refresh_ui();
                            app.window.show_and_focus();
                        }
                    });
                }
                WM_RBUTTONUP => {
                    let enabled = APP.with(|c| {
                        c.borrow()
                            .as_ref()
                            .map(|a| a.config.preview_enabled)
                            .unwrap_or(true)
                    });
                    show_tray_menu(hwnd, enabled);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            match wparam.0 & 0xFFFF {
                CMD_OPEN => {
                    APP.with(|cell| {
                        if let Some(app) = cell.borrow().as_ref() {
                            app.refresh_ui();
                            app.window.show_and_focus();
                        }
                    });
                }
                CMD_TOGGLE_PAUSE => handle_ui_action(UiAction::ToggleHover),
                CMD_EXIT => PostQuitMessage(0),
                _ => {}
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}}
