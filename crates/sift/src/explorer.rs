use sift_core::{is_video_path, VIDEO_EXTENSIONS};
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{HWND, MAX_PATH, POINT, RECT};
use windows::Win32::System::Com::{
    CoCreateInstance, CoTaskMemFree, IServiceProvider, CLSCTX_ALL, CLSCTX_INPROC_SERVER,
};
use windows_core::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, UIA_DataItemControlTypeId,
    UIA_ListItemControlTypeId,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_PublicDesktop, IFolderView, IPersistFolder2, IShellBrowser,
    IShellWindows, IWebBrowserApp, SHGetKnownFolderPath, SHGetPathFromIDListW, SID_STopLevelBrowser,
    ShellWindows, KF_FLAG_DEFAULT,
};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetAncestor, GetClassNameW, GetParent, GetWindow, GetWindowRect, IsIconic,
    IsWindowVisible, WindowFromPoint, GA_ROOT, GW_HWNDNEXT,
};
use windows_core::{w, Interface, Result};

#[derive(Clone, Debug)]
pub struct HoveredVideo {
    pub path: PathBuf,
    /// Full Explorer list-item bounds (cursor leaving this hides overlay).
    pub item_rect: RECT,
    /// Top-level Explorer/Desktop HWND under cursor when hover started.
    pub root_hwnd: isize,
}

pub struct ExplorerProbe {
    uia: IUIAutomation,
}

impl ExplorerProbe {
    pub fn new() -> Result<Self> {
        let uia: IUIAutomation =
            unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)? };
        Ok(Self { uia })
    }

    pub fn probe_at_point(&self, pt: POINT) -> Option<HoveredVideo> {
        unsafe {
            let hwnd = WindowFromPoint(pt);
            if hwnd.0.is_null() {
                return None;
            }
            let root = GetAncestor(hwnd, GA_ROOT);
            let root_class = window_class_name(root);
            let is_explorer = root_class == "CabinetWClass" || root_class == "ExploreWClass";
            let is_desktop = root_class == "Progman" || root_class == "WorkerW";
            if !is_explorer && !is_desktop {
                return None;
            }

            let hit = self.uia.ElementFromPoint(pt).ok()?;
            let item = self.find_list_item(&hit)?;
            let name = item.CurrentName().ok()?.to_string();
            let name = name.trim();
            if name.is_empty() {
                return None;
            }

            let video_path = if is_desktop {
                resolve_desktop_video(name)?
            } else {
                let tab_hwnd = find_tab_window(hwnd, root);
                let folder = resolve_explorer_folder(root, tab_hwnd)?;
                resolve_video_in_folder(&folder, name)?
            };

            let item_rect = item.CurrentBoundingRectangle().ok()?;
            if item_rect.right <= item_rect.left || item_rect.bottom <= item_rect.top {
                return None;
            }

            Some(HoveredVideo {
                path: video_path,
                item_rect,
                root_hwnd: root.0 as isize,
            })
        }
    }

    unsafe fn find_list_item(&self, start: &IUIAutomationElement) -> Option<IUIAutomationElement> { unsafe {
        let walker = self.uia.RawViewWalker().ok()?;
        let mut current = start.clone();
        for _ in 0..5 {
            if let Ok(ct) = current.CurrentControlType() {
                if ct == UIA_ListItemControlTypeId || ct == UIA_DataItemControlTypeId {
                    return Some(current);
                }
            }
            match walker.GetParentElement(&current) {
                Ok(parent) => current = parent,
                Err(_) => break,
            }
        }
        None
    }}
}

unsafe fn window_class_name(hwnd: HWND) -> String { unsafe {
    let mut buf = [0u16; 128];
    let len = GetClassNameW(hwnd, &mut buf) as usize;
    String::from_utf16_lossy(&buf[..len])
}}

/// Finds the Win11 `ShellTabWindowClass` ancestor under the cursor (or first active tab).
unsafe fn find_tab_window(mut hwnd: HWND, root: HWND) -> Option<HWND> { unsafe {
    while !hwnd.0.is_null() && hwnd != root {
        if window_class_name(hwnd) == "ShellTabWindowClass" {
            return Some(hwnd);
        }
        match GetParent(hwnd) {
            Ok(p) if !p.0.is_null() => hwnd = p,
            _ => break,
        }
    }
    FindWindowExW(root, None, w!("ShellTabWindowClass"), None).ok()
}}

unsafe fn resolve_explorer_folder(root: HWND, tab_hwnd: Option<HWND>) -> Option<PathBuf> { unsafe {
    let shell_windows: IShellWindows =
        CoCreateInstance(&ShellWindows, None, CLSCTX_ALL).ok()?;
    let count = shell_windows.Count().ok()?;
    let mut fallback: Option<PathBuf> = None;

    for i in 0..count {
        let idx = VARIANT::from(i);
        let Ok(disp) = shell_windows.Item(&idx) else {
            continue;
        };
        let Ok(app) = disp.cast::<IWebBrowserApp>() else {
            continue;
        };
        let Ok(app_hwnd) = app.HWND() else {
            continue;
        };
        if app_hwnd.0 != root.0 as isize {
            continue;
        }

        let Ok(sp) = app.cast::<IServiceProvider>() else {
            continue;
        };
        let Ok(browser) = sp.QueryService::<IShellBrowser>(&SID_STopLevelBrowser) else {
            continue;
        };

        let exact_tab = match (tab_hwnd, browser.GetWindow()) {
            (Some(t), Ok(b)) => t == b,
            (None, _) => true,
            _ => false,
        };

        if let Some(path) = folder_path_from_browser(&browser) {
            if exact_tab {
                return Some(path);
            }
            if fallback.is_none() {
                fallback = Some(path);
            }
        }
    }
    fallback
}}

unsafe fn folder_path_from_browser(browser: &IShellBrowser) -> Option<PathBuf> { unsafe {
    let view = browser.QueryActiveShellView().ok()?;
    let folder_view: IFolderView = view.cast().ok()?;
    let persist: IPersistFolder2 = folder_view.GetFolder().ok()?;
    let pidl = persist.GetCurFolder().ok()?;
    let mut path_buf = [0u16; MAX_PATH as usize];
    let ok = SHGetPathFromIDListW(pidl, &mut path_buf).as_bool();
    CoTaskMemFree(Some(pidl.cast()));
    if !ok {
        return None;
    }
    let len = path_buf.iter().position(|&c| c == 0).unwrap_or(path_buf.len());
    Some(PathBuf::from(String::from_utf16_lossy(&path_buf[..len])))
}}

unsafe fn known_folder_path(id: &windows_core::GUID) -> Option<PathBuf> { unsafe {
    let pwstr = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
    let s = pwstr.to_string().ok();
    CoTaskMemFree(Some(pwstr.0.cast()));
    s.map(PathBuf::from)
}}

unsafe fn resolve_desktop_video(item_name: &str) -> Option<PathBuf> { unsafe {
    for id in [&FOLDERID_Desktop, &FOLDERID_PublicDesktop] {
        if let Some(folder) = known_folder_path(id) {
            if let Some(p) = resolve_video_in_folder(&folder, item_name) {
                return Some(p);
            }
        }
    }
    None
}}

/// Resolves hovered display name to video file, supporting both shown and hidden Explorer extensions.
fn resolve_video_in_folder(folder: &Path, item_name: &str) -> Option<PathBuf> {
    let exact = folder.join(item_name);
    if exact.is_file() && is_video_path(&exact) {
        return Some(exact);
    }

    for ext in VIDEO_EXTENSIONS {
        let candidate = folder.join(format!("{item_name}.{ext}"));
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Returns `true` if `pt` is still directly over `expected_root` (not occluded by a video player,
/// popup menu, or other window), ignoring `ignore_hwnd` (the overlay itself) if it overlaps `pt`.
pub fn is_cursor_on_window(pt: POINT, expected_root: HWND, ignore_hwnd: HWND) -> bool {
    if expected_root.0.is_null() {
        return false;
    }
    unsafe {
        let hwnd = WindowFromPoint(pt);
        if hwnd.0.is_null() {
            return false;
        }
        let root = GetAncestor(hwnd, GA_ROOT);
        if root == expected_root {
            return true;
        }
        if root == ignore_hwnd {
            return top_visible_window_below(ignore_hwnd, pt) == Some(expected_root);
        }
        false
    }
}

unsafe fn top_visible_window_below(start_hwnd: HWND, pt: POINT) -> Option<HWND> { unsafe {
    let mut cur = start_hwnd;
    while let Ok(next) = GetWindow(cur, GW_HWNDNEXT) {
        if next.0.is_null() {
            break;
        }
        cur = next;
        if !IsWindowVisible(cur).as_bool() || IsIconic(cur).as_bool() {
            continue;
        }
        let mut cloaked: u32 = 0;
        if DwmGetWindowAttribute(
            cur,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast(),
            std::mem::size_of::<u32>() as u32,
        )
        .is_ok()
            && cloaked != 0
        {
            continue;
        }
        let mut rect = RECT::default();
        if GetWindowRect(cur, &mut rect).is_ok()
            && pt.x >= rect.left
            && pt.x < rect.right
            && pt.y >= rect.top
            && pt.y < rect.bottom
        {
            return Some(cur);
        }
    }
    None
}}
