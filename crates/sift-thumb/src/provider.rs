use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use sift_core::{config, mf};
use windows::Win32::Foundation::{ERROR_ALREADY_INITIALIZED, E_FAIL, E_INVALIDARG, E_UNEXPECTED};
use windows::Win32::Graphics::Gdi::HBITMAP;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    IInitializeWithItem, IInitializeWithItem_Impl, IShellItem, IThumbnailProvider,
    IThumbnailProvider_Impl, SIGDN_FILESYSPATH, WTSAT_RGB, WTS_ALPHATYPE,
};
use windows_core::{implement, Error, HRESULT, Result};

pub static ACTIVE_OBJECTS: AtomicU32 = AtomicU32::new(0);

/// Implements `IInitializeWithItem` (not `IInitializeWithStream`) so Explorer passes the direct
/// filesystem path instead of marshaling multi-GB video streams across processes via RPC.
#[implement(IInitializeWithItem, IThumbnailProvider)]
pub struct SiftThumbnailProvider {
    path: Mutex<Option<PathBuf>>,
}

impl SiftThumbnailProvider {
    pub fn new() -> Self {
        ACTIVE_OBJECTS.fetch_add(1, Ordering::Relaxed);
        Self {
            path: Mutex::new(None),
        }
    }
}

impl Drop for SiftThumbnailProvider {
    fn drop(&mut self) {
        ACTIVE_OBJECTS.fetch_sub(1, Ordering::Relaxed);
    }
}

impl IInitializeWithItem_Impl for SiftThumbnailProvider_Impl {
    fn Initialize(&self, psi: Option<&IShellItem>, _grfmode: u32) -> Result<()> {
        let item = psi.ok_or_else(|| Error::from(E_INVALIDARG))?;
        let mut guard = self.path.lock().map_err(|_| Error::from(E_FAIL))?;
        if guard.is_some() {
            return Err(Error::from(HRESULT::from_win32(ERROR_ALREADY_INITIALIZED.0)));
        }
        let path = unsafe {
            let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH)?;
            let s = pwstr.to_string().map_err(|_| Error::from(E_FAIL));
            CoTaskMemFree(Some(pwstr.0.cast()));
            PathBuf::from(s?)
        };
        *guard = Some(path);
        Ok(())
    }
}

impl IThumbnailProvider_Impl for SiftThumbnailProvider_Impl {
    fn GetThumbnail(
        &self,
        cx: u32,
        phbmp: *mut HBITMAP,
        pdwalpha: *mut WTS_ALPHATYPE,
    ) -> Result<()> {
        if phbmp.is_null() || pdwalpha.is_null() {
            return Err(Error::from(E_INVALIDARG));
        }

        let path = {
            let guard = self.path.lock().map_err(|_| Error::from(E_FAIL))?;
            guard.clone().ok_or_else(|| Error::from(E_UNEXPECTED))?
        };

        let ratio = config::load_default_thumb_ratio();
        let frame = mf::extract_frame_from_path(&path, ratio, cx.clamp(16, 512))?;
        let hbmp = frame.to_hbitmap()?;

        unsafe {
            *phbmp = hbmp;
            *pdwalpha = WTSAT_RGB;
        }
        Ok(())
    }
}
