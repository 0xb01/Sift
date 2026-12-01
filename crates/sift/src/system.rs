use sift_core::{cache, CLSID_SIFT_THUMB_STR, THUMB_SHELLEX_GUID_STR, VIDEO_EXTENSIONS};
use std::ffi::c_void;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetOption, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP,
    WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW, RegOpenKeyExW,
    RegQueryValueExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE,
    REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows::Win32::UI::Shell::{SHChangeNotify, ShellExecuteW, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, SW_SHOWNORMAL};
use windows_core::{w, HSTRING, PCWSTR};

pub const GITHUB_REPO_URL: &str = "https://github.com/0xb01/Sift";

pub fn open_github_url() {
    let url = HSTRING::from(GITHUB_REPO_URL);
    unsafe {
        let _ = ShellExecuteW(None, w!("open"), &url, None, None, SW_SHOWNORMAL);
    }
}

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";

// Permanent GitHub Releases URL -> always resolves to latest release's sift_thumb.dll
const GITHUB_HOST: PCWSTR = w!("github.com");
const GITHUB_DLL_PATH: PCWSTR = w!("/0xb01/Sift/releases/latest/download/sift_thumb.dll");

struct WinHttpHandle(*mut c_void);

impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

/// Returns permanent per-user install location: `%LOCALAPPDATA%\Sift\sift_thumb.dll`.
pub fn installed_dll_path() -> Result<PathBuf, String> {
    let base = std::env::var_os("LOCALAPPDATA")
        .ok_or_else(|| "LOCALAPPDATA not set".to_string())?;
    Ok(PathBuf::from(base).join("Sift").join("sift_thumb.dll"))
}

/// Adds or removes Sift from per-user Windows startup (`--tray` starts minimized to tray).
pub fn set_startup_enabled(enable: bool) {
    let subkey = HSTRING::from(RUN_SUBKEY);
    unsafe {
        if enable {
            let Ok(exe) = std::env::current_exe() else {
                return;
            };
            let cmd = format!("\"{}\" --tray", exe.display());
            let mut hkey = HKEY::default();
            if RegCreateKeyExW(
                HKEY_CURRENT_USER,
                &subkey,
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
                let wide: Vec<u16> = cmd.encode_utf16().chain(std::iter::once(0)).collect();
                let bytes =
                    std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * 2);
                let _ = RegSetValueExW(hkey, w!("Sift"), 0, REG_SZ, Some(bytes));
                let _ = RegCloseKey(hkey);
            }
        } else {
            let mut hkey = HKEY::default();
            if RegOpenKeyExW(HKEY_CURRENT_USER, &subkey, 0, KEY_SET_VALUE, &mut hkey).is_ok() {
                let _ = RegDeleteValueW(hkey, w!("Sift"));
                let _ = RegCloseKey(hkey);
            }
        }
    }
}

fn registered_dll_path() -> Option<PathBuf> {
    let subkey = HSTRING::from(format!(
        "Software\\Classes\\CLSID\\{CLSID_SIFT_THUMB_STR}\\InprocServer32"
    ));
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, &subkey, 0, KEY_READ, &mut hkey).is_err() {
            return None;
        }
        let mut buf = vec![0u16; 1024];
        let mut bytes_len = (buf.len() * 2) as u32;
        let mut kind = REG_SZ;
        let ok = RegQueryValueExW(
            hkey,
            PCWSTR::null(),
            None,
            Some(&mut kind),
            Some(buf.as_mut_ptr().cast::<u8>()),
            Some(&mut bytes_len),
        )
        .is_ok();
        let _ = RegCloseKey(hkey);
        if !ok || bytes_len < 2 {
            return None;
        }
        let u16_len = (bytes_len as usize / 2).min(buf.len());
        let s = String::from_utf16_lossy(&buf[..u16_len]);
        let trimmed = s.trim_end_matches('\0');
        if trimmed.is_empty() {
            None
        } else {
            Some(PathBuf::from(trimmed))
        }
    }
}

/// Checks whether Sift's `IThumbnailProvider` COM CLSID is registered in `HKCU`.
pub fn is_extension_installed() -> bool {
    registered_dll_path().is_some()
}

/// Downloads latest `sift_thumb.dll` from GitHub Releases into `%LOCALAPPDATA%\Sift\sift_thumb.dll`.
fn download_latest_dll(
    dest: &Path,
    on_progress: &mut impl FnMut(u32),
) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Folder error: {e}"))?;
    }

    on_progress(10);
    let data = unsafe { fetch_github_dll_bytes(on_progress)? };

    if data.len() < 16_384 || !data.starts_with(b"MZ") {
        return Err("Invalid DLL download".to_string());
    }

    on_progress(82);
    let tmp = dest.with_extension("dll.tmp");
    let old = dest.with_extension("dll.old");
    let _ = fs::remove_file(&old);
    fs::write(&tmp, &data).map_err(|e| format!("Write failed: {e}"))?;

    // If an existing DLL is mapped by dllhost.exe, renaming it aside allows atomic replacement.
    if dest.exists() {
        let _ = fs::rename(dest, &old);
    }
    if let Err(e) = fs::rename(&tmp, dest) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("Replace failed: {e}"));
    }
    let _ = fs::remove_file(&old);
    Ok(())
}

unsafe fn fetch_github_dll_bytes(on_progress: &mut impl FnMut(u32)) -> Result<Vec<u8>, String> { unsafe {
    let ua = HSTRING::from(concat!("Sift/", env!("CARGO_PKG_VERSION")));
    let session = WinHttpHandle(WinHttpOpen(
        &ua,
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
        PCWSTR::null(),
        PCWSTR::null(),
        0,
    ));
    if session.0.is_null() {
        return Err("Network init failed".to_string());
    }

    let connect = WinHttpHandle(WinHttpConnect(session.0, GITHUB_HOST, 443, 0));
    if connect.0.is_null() {
        return Err("GitHub connect failed".to_string());
    }

    let request = WinHttpHandle(WinHttpOpenRequest(
        connect.0,
        w!("GET"),
        GITHUB_DLL_PATH,
        PCWSTR::null(),
        PCWSTR::null(),
        std::ptr::null(),
        WINHTTP_FLAG_SECURE,
    ));
    if request.0.is_null() {
        return Err("Request failed".to_string());
    }

    let policy = WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP;
    let _ = WinHttpSetOption(
        Some(request.0.cast_const()),
        WINHTTP_OPTION_REDIRECT_POLICY,
        Some(&policy.to_le_bytes()),
    );

    on_progress(18);
    WinHttpSendRequest(request.0, None, None, 0, 0, 0)
        .map_err(|_| "Could not reach GitHub".to_string())?;
    WinHttpReceiveResponse(request.0, std::ptr::null_mut())
        .map_err(|_| "No response from GitHub".to_string())?;

    let mut status_code = 0u32;
    let mut status_len = std::mem::size_of::<u32>() as u32;
    WinHttpQueryHeaders(
        request.0,
        WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
        PCWSTR::null(),
        Some((&mut status_code as *mut u32).cast()),
        &mut status_len,
        std::ptr::null_mut(),
    )
    .map_err(|_| "Invalid HTTP response".to_string())?;

    if status_code == 404 {
        return Err("sift_thumb.dll not found".to_string());
    }
    if status_code != 200 {
        return Err(format!("Download failed (HTTP {status_code})"));
    }

    let mut content_len = 0u32;
    let mut cl_size = std::mem::size_of::<u32>() as u32;
    let total_bytes = if WinHttpQueryHeaders(
        request.0,
        WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER,
        PCWSTR::null(),
        Some((&mut content_len as *mut u32).cast()),
        &mut cl_size,
        std::ptr::null_mut(),
    )
    .is_ok()
        && content_len > 0
    {
        Some(content_len as usize)
    } else {
        None
    };

    let mut out = Vec::with_capacity(total_bytes.unwrap_or(200_000));
    let mut chunk = [0u8; 16_384];

    loop {
        let mut avail = 0u32;
        WinHttpQueryDataAvailable(request.0, &mut avail)
            .map_err(|_| "Download interrupted".to_string())?;
        if avail == 0 {
            break;
        }
        let to_read = (avail as usize).min(chunk.len()) as u32;
        let mut read = 0u32;
        WinHttpReadData(
            request.0,
            chunk.as_mut_ptr().cast(),
            to_read,
            &mut read,
        )
        .map_err(|_| "Download read failed".to_string())?;
        if read == 0 {
            break;
        }
        out.extend_from_slice(&chunk[..read as usize]);

        if let Some(total) = total_bytes {
            let pct = 20 + ((out.len().min(total) * 60) / total) as u32;
            on_progress(pct.min(80));
        }
    }

    Ok(out)
}}

fn unregister_hkcu_fallback() {
    let delete = |subkey: String| unsafe {
        let w = HSTRING::from(subkey);
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &w);
    };
    delete(format!("Software\\Classes\\CLSID\\{CLSID_SIFT_THUMB_STR}"));
    for ext in VIDEO_EXTENSIONS {
        delete(format!(
            "Software\\Classes\\.{ext}\\ShellEx\\{THUMB_SHELLEX_GUID_STR}"
        ));
        delete(format!(
            "Software\\Classes\\SystemFileAssociations\\.{ext}\\ShellEx\\{THUMB_SHELLEX_GUID_STR}"
        ));
    }
    unsafe {
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
    }
}

/// Downloads latest `sift_thumb.dll` from GitHub Releases & installs it, OR uninstalls it.
pub fn set_extension_installed(
    install: bool,
    mut on_progress: impl FnMut(u32),
) -> Result<String, String> {
    if install {
        let dll = installed_dll_path()?;
        download_latest_dll(&dll, &mut on_progress)?;

        on_progress(88);
        let status = Command::new("regsvr32.exe")
            .creation_flags(CREATE_NO_WINDOW)
            .args(["/s"])
            .arg(&dll)
            .status()
            .map_err(|e| format!("regsvr32 error: {e}"))?;

        if !status.success() {
            return Err(format!("Register failed ({})", status.code().unwrap_or(-1)));
        }

        on_progress(100);
        std::thread::sleep(Duration::from_millis(260));
        Ok("Sift installed".to_string())
    } else {
        on_progress(25);
        let reg_path = registered_dll_path();
        if let Some(ref dll) = reg_path {
            if dll.is_file() {
                let _ = Command::new("regsvr32.exe")
                    .creation_flags(CREATE_NO_WINDOW)
                    .args(["/u", "/s"])
                    .arg(dll)
                    .status();
            }
        }
        on_progress(65);
        // Ensure registry entries are always removed even if DLL file was already deleted.
        unregister_hkcu_fallback();

        if let Ok(local_dll) = installed_dll_path() {
            let _ = fs::remove_file(&local_dll);
            let _ = fs::remove_file(local_dll.with_extension("dll.old"));
        }

        on_progress(100);
        std::thread::sleep(Duration::from_millis(260));
        Ok("Sift uninstalled".to_string())
    }
}

fn explorer_shell_is_up() -> bool {
    unsafe {
        FindWindowW(w!("Shell_TrayWnd"), None)
            .map(|h| !h.0.is_null())
            .unwrap_or(false)
    }
}

/// Clears Sift cache and Windows Explorer `thumbcache_*.db`, keeping progress paused until
/// Explorer's shell (`Shell_TrayWnd`) has fully restarted.
pub fn clean_all_thumbnails(mut on_progress: impl FnMut(u32)) -> Result<String, String> {
    on_progress(15);
    let _ = cache::clear_cache();

    on_progress(35);
    let _ = Command::new("taskkill.exe")
        .creation_flags(CREATE_NO_WINDOW)
        .args(["/F", "/IM", "explorer.exe"])
        .status();

    // Wait briefly for Explorer shell to close so thumbcache handles release cleanly.
    for _ in 0..20 {
        if !explorer_shell_is_up() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_millis(200));

    on_progress(60);
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let explorer_dir = PathBuf::from(local)
            .join("Microsoft")
            .join("Windows")
            .join("Explorer");
        if let Ok(entries) = fs::read_dir(&explorer_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                if name.starts_with("thumbcache_") && name.ends_with(".db") {
                    let _ = fs::remove_file(&path);
                }
            }
        }
    }

    // Hold progress still at 82% while restarting Explorer and waiting for Shell_TrayWnd.
    on_progress(82);
    let _ = Command::new("explorer.exe").spawn();

    let wait_start = std::time::Instant::now();
    while wait_start.elapsed() < Duration::from_secs(15) {
        if explorer_shell_is_up() {
            break;
        }
        std::thread::sleep(Duration::from_millis(120));
    }
    // Brief settle so taskbar tray is ready to receive Sift's icon cleanly.
    std::thread::sleep(Duration::from_millis(350));

    on_progress(100);
    std::thread::sleep(Duration::from_millis(260));

    Ok("Thumbnails cleaned".to_string())
}
