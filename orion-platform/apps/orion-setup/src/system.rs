//! Orion's entries in Windows for the current user: the Start-menu and
//! desktop shortcuts and the line in "Installed apps".

use std::path::{Path, PathBuf};

use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IPersistFile};
use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegSetValueExW};
use windows::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_Programs, IShellLinkW, KF_FLAG_DEFAULT, SHGetKnownFolderPath, ShellLink};
use windows::core::{GUID, HSTRING, Interface, PCWSTR};

use super::{APP_EXE, UNINSTALLER};

const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\OrionPlatform";
const SHORTCUT: &str = "Orion.lnk";

fn known(folder: &GUID) -> Option<PathBuf> {
    // SAFETY: the returned string is copied; the few bytes it occupies are
    // left to the process's end.
    unsafe { SHGetKnownFolderPath(folder, KF_FLAG_DEFAULT, None).ok().and_then(|p| p.to_string().ok()).map(PathBuf::from) }
}

fn shortcut(at: &Path, target: &Path, dir: &Path) -> Result<(), String> {
    let fail = |e: windows::core::Error| format!("acceso directo: {e}");
    // SAFETY: plain COM calls on objects this function owns.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(fail)?;
        link.SetPath(&HSTRING::from(target.as_os_str())).map_err(fail)?;
        link.SetWorkingDirectory(&HSTRING::from(dir.as_os_str())).map_err(fail)?;
        link.SetDescription(&HSTRING::from("Orion")).map_err(fail)?;
        link.cast::<IPersistFile>().map_err(fail)?.Save(&HSTRING::from(at.as_os_str()), true).map_err(fail)
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

pub fn register(dir: &Path, version: &str, desktop: bool) -> Result<(), String> {
    let app = dir.join(APP_EXE);
    if let Some(programs) = known(&FOLDERID_Programs) {
        shortcut(&programs.join(SHORTCUT), &app, dir)?;
    }
    if desktop && let Some(desktop) = known(&FOLDERID_Desktop) {
        shortcut(&desktop.join(SHORTCUT), &app, dir)?;
    }
    let uninstall = format!("\"{}\" --uninstall", dir.join(UNINSTALLER).display());
    let mut key = HKEY::default();
    // SAFETY: a key under the current user's own hive, closed below.
    unsafe {
        RegCreateKeyExW(HKEY_CURRENT_USER, &HSTRING::from(UNINSTALL_KEY), None, PCWSTR::null(), REG_OPTION_NON_VOLATILE, KEY_WRITE, None, &mut key, None).ok().map_err(|e| format!("registro: {e}"))?;
        for (name, value) in [("DisplayName", "Orion"), ("DisplayVersion", version), ("Publisher", "Orion"), ("InstallLocation", &dir.to_string_lossy()), ("DisplayIcon", &app.to_string_lossy()), ("UninstallString", &uninstall)] {
            let data = wide(value);
            let bytes = std::slice::from_raw_parts(data.as_ptr().cast::<u8>(), data.len() * 2);
            let _ = RegSetValueExW(key, &HSTRING::from(name), None, REG_SZ, Some(bytes));
        }
        for name in ["NoModify", "NoRepair"] {
            let _ = RegSetValueExW(key, &HSTRING::from(name), None, REG_DWORD, Some(&1u32.to_le_bytes()));
        }
        let _ = RegCloseKey(key);
    }
    Ok(())
}

pub fn unregister() {
    for folder in [&FOLDERID_Programs, &FOLDERID_Desktop] {
        if let Some(path) = known(folder) {
            let _ = std::fs::remove_file(path.join(SHORTCUT));
        }
    }
    // SAFETY: removes only Orion's own key.
    unsafe {
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(UNINSTALL_KEY));
    }
}
