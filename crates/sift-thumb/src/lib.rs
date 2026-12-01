mod provider;

use provider::{SiftThumbnailProvider, ACTIVE_OBJECTS};
use sift_core::VIDEO_EXTENSIONS;
use std::ffi::c_void;
use std::sync::atomic::{AtomicPtr, AtomicU32, Ordering};
use windows::Win32::Foundation::{
    BOOL, CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_FAIL, E_INVALIDARG, HINSTANCE,
    HMODULE, S_FALSE, S_OK,
};
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl};
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::System::Registry::{
    RegCreateKeyExW, RegDeleteTreeW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_WRITE,
    REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows::Win32::UI::Shell::{SHChangeNotify, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};
use windows_core::{implement, Error, HRESULT, IUnknown, Interface, Result, GUID, HSTRING, PCWSTR};

/// CLSID for Sift Explorer Thumbnail Provider: {7E4C9A12-5B38-4F61-9D24-8A1E3C5F7B09}
pub const CLSID_SIFT_THUMB: GUID = GUID::from_u128(0x7e4c9a12_5b38_4f61_9d24_8a1e3c5f7b09);
const CLSID_STR: &str = "{7E4C9A12-5B38-4F61-9D24-8A1E3C5F7B09}";
const THUMB_SHELLEX_GUID: &str = "{E357FCCD-A995-4576-B01F-234630154E96}";

static DLL_MODULE: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static SERVER_LOCKS: AtomicU32 = AtomicU32::new(0);

#[implement(IClassFactory)]
struct SiftClassFactory;

impl IClassFactory_Impl for SiftClassFactory_Impl {
    fn CreateInstance(
        &self,
        punkouter: Option<&IUnknown>,
        riid: *const GUID,
        ppvobject: *mut *mut c_void,
    ) -> Result<()> {
        if ppvobject.is_null() || riid.is_null() {
            return Err(Error::from(E_INVALIDARG));
        }
        unsafe {
            *ppvobject = std::ptr::null_mut();
        }
        if punkouter.is_some() {
            return Err(Error::from(CLASS_E_NOAGGREGATION));
        }

        let unknown: IUnknown = SiftThumbnailProvider::new().into();
        unsafe { unknown.query(riid, ppvobject).ok() }
    }

    fn LockServer(&self, flock: BOOL) -> Result<()> {
        if flock.as_bool() {
            SERVER_LOCKS.fetch_add(1, Ordering::Relaxed);
        } else {
            SERVER_LOCKS.fetch_sub(1, Ordering::Relaxed);
        }
        Ok(())
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllMain(
    hinst: HINSTANCE,
    reason: u32,
    _reserved: *mut c_void,
) -> BOOL {
    const DLL_PROCESS_ATTACH: u32 = 1;
    if reason == DLL_PROCESS_ATTACH {
        DLL_MODULE.store(hinst.0, Ordering::Relaxed);
    }
    BOOL(1)
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllGetClassObject(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT { unsafe {
    if rclsid.is_null() || riid.is_null() || ppv.is_null() {
        return E_INVALIDARG;
    }
    *ppv = std::ptr::null_mut();
    if *rclsid != CLSID_SIFT_THUMB {
        return CLASS_E_CLASSNOTAVAILABLE;
    }

    let factory: IClassFactory = SiftClassFactory.into();
    factory.query(riid, ppv)
}}

#[unsafe(no_mangle)]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    if ACTIVE_OBJECTS.load(Ordering::Relaxed) == 0 && SERVER_LOCKS.load(Ordering::Relaxed) == 0 {
        S_OK
    } else {
        S_FALSE
    }
}

fn current_dll_path() -> Result<String> {
    let hmod = HMODULE(DLL_MODULE.load(Ordering::Relaxed));
    let mut buf = vec![0u16; 1024];
    let len = unsafe { GetModuleFileNameW(hmod, &mut buf) } as usize;
    if len == 0 {
        return Err(Error::from_win32());
    }
    Ok(String::from_utf16_lossy(&buf[..len]))
}

fn reg_set_sz(subkey: &str, value_name: Option<&str>, data: &str) -> Result<()> {
    let subkey_w = HSTRING::from(subkey);
    let mut hkey = HKEY::default();
    unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            &subkey_w,
            0,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        )
        .ok()?;

        let mut wide: Vec<u16> = data.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = std::slice::from_raw_parts(wide.as_mut_ptr().cast::<u8>(), wide.len() * 2);
        let name_h = value_name.map(HSTRING::from);
        let name_pcw = name_h
            .as_ref()
            .map(|h| PCWSTR(h.as_ptr()))
            .unwrap_or(PCWSTR::null());
        let res = RegSetValueExW(hkey, name_pcw, 0, REG_SZ, Some(bytes)).ok();
        let _ = windows::Win32::System::Registry::RegCloseKey(hkey);
        res
    }
}

fn reg_delete_tree(subkey: &str) {
    let subkey_w = HSTRING::from(subkey);
    unsafe {
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &subkey_w);
    }
}

fn reg_set_dword(subkey: &str, value_name: &str, val: u32) -> Result<()> {
    let subkey_w = HSTRING::from(subkey);
    let name_w = HSTRING::from(value_name);
    let mut hkey = HKEY::default();
    unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            &subkey_w,
            0,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        )
        .ok()?;
        let bytes = val.to_le_bytes();
        let res = RegSetValueExW(hkey, &name_w, 0, REG_DWORD, Some(&bytes)).ok();
        let _ = windows::Win32::System::Registry::RegCloseKey(hkey);
        res
    }
}

fn register_hkcu() -> Result<()> {
    let dll_path = current_dll_path()?;
    let clsid_key = format!("Software\\Classes\\CLSID\\{CLSID_STR}");
    let inproc_key = format!("{clsid_key}\\InprocServer32");

    reg_set_sz(&clsid_key, None, "Sift Video Thumbnail Provider")?;
    // Allow direct NTFS path access via IInitializeWithItem instead of cross-process IStream RPC
    // (eliminates multi-GB video read stalls in Explorer).
    reg_set_dword(&clsid_key, "DisableProcessIsolation", 1)?;
    reg_set_sz(&inproc_key, None, &dll_path)?;
    reg_set_sz(&inproc_key, Some("ThreadingModel"), "Both")?;

    for ext in VIDEO_EXTENSIONS {
        let ext_key = format!("Software\\Classes\\.{ext}\\ShellEx\\{THUMB_SHELLEX_GUID}");
        let sfa_key = format!(
            "Software\\Classes\\SystemFileAssociations\\.{ext}\\ShellEx\\{THUMB_SHELLEX_GUID}"
        );
        reg_set_sz(&ext_key, None, CLSID_STR)?;
        reg_set_sz(&sfa_key, None, CLSID_STR)?;
    }

    unsafe {
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
    }
    Ok(())
}

fn unregister_hkcu() {
    reg_delete_tree(&format!("Software\\Classes\\CLSID\\{CLSID_STR}"));
    for ext in VIDEO_EXTENSIONS {
        reg_delete_tree(&format!(
            "Software\\Classes\\.{ext}\\ShellEx\\{THUMB_SHELLEX_GUID}"
        ));
        reg_delete_tree(&format!(
            "Software\\Classes\\SystemFileAssociations\\.{ext}\\ShellEx\\{THUMB_SHELLEX_GUID}"
        ));
    }
    unsafe {
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn DllRegisterServer() -> HRESULT {
    match register_hkcu() {
        Ok(()) => S_OK,
        Err(e) => {
            if e.code().is_err() {
                e.code()
            } else {
                E_FAIL
            }
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn DllUnregisterServer() -> HRESULT {
    unregister_hkcu();
    S_OK
}
