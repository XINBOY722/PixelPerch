//! What is different in the copy from the Microsoft Store (`--features store`,
//! made by scripts/store.ps1). Windows installs, updates and removes that one,
//! so it has no setup and no updater; and its folder is read-only, so its files
//! are elsewhere.

use std::path::PathBuf;
use std::sync::OnceLock;

use windows::ApplicationModel::{StartupTask, StartupTaskState};
use windows::Storage::ApplicationData;
use windows::Win32::System::Recovery::{RESTART_NO_CRASH, RESTART_NO_HANG, RESTART_NO_REBOOT, RegisterApplicationRestart};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW};
use windows::core::{HSTRING, Result, w};

use crate::log;

pub const STORE: bool = cfg!(feature = "store");

/// As in package/store/AppxManifest.xml.
const TASK: &str = "PixelPerch";

/// Where this copy keeps its files: a folder Windows made for it, and takes
/// away with it. None: beside the exe, as usual.
pub fn folder() -> Option<PathBuf> {
    static FOUND: OnceLock<Option<PathBuf>> = OnceLock::new();
    if !STORE {
        return None;
    }
    let own = || Some(PathBuf::from(ApplicationData::Current().ok()?.LocalFolder().ok()?.Path().ok()?.to_os_string()));
    FOUND.get_or_init(own).clone()
}

/// Windows' own list of what starts at sign-in. What the user switched off
/// there stays off.
pub fn start_with_windows(on: bool) {
    crate::net::spawn("startup", move || {
        if let Err(e) = set_startup(on) {
            log::debug(&format!("start with windows failed: {e}"));
        }
    });
}

fn set_startup(on: bool) -> Result<()> {
    if STORE {
        // The Store copy owns a manifest startup task; its state is the source
        // of truth and the user can also turn it off in Windows Settings.
        let task = StartupTask::GetAsync(&HSTRING::from(TASK))?.join()?;
        return match (on, task.State()?) {
            (true, StartupTaskState::Disabled) => task.RequestEnableAsync()?.join().map(drop),
            (false, StartupTaskState::Enabled) => task.Disable(),
            _ => Ok(()),
        };
    }
    // The external build has no manifest startup task (its sparse package only
    // grants notification access), so it registers itself in the user's Run
    // key. This is the same place Windows' own Startup page lists.
    set_run_key(on)
}

const RUN_KEY: windows::core::PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const RUN_NAME: windows::core::PCWSTR = w!("PixelPerch");

fn set_run_key(on: bool) -> Result<()> {
    unsafe {
        if on {
            // A quoted absolute path survives folders with spaces.
            let exe = std::env::current_exe()?;
            let quoted = format!("\"{}\"", exe.to_string_lossy());
            let mut wide: Vec<u16> = quoted.encode_utf16().chain(std::iter::once(0)).collect();
            let err = RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN_KEY,
                RUN_NAME,
                REG_SZ.0,
                Some(wide.as_mut_ptr().cast()),
                (wide.len() * 2) as u32,
            );
            if err.0 != 0 {
                return Err(windows::core::Error::from_hresult(windows::core::HRESULT(err.0 as i32)));
            }
        } else {
            let err = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_NAME);
            // 2 = ERROR_FILE_NOT_FOUND: already absent, which is what we want.
            if err.0 != 0 && err.0 != 2 {
                return Err(windows::core::Error::from_hresult(windows::core::HRESULT(err.0 as i32)));
            }
        }
    }
    Ok(())
}

/// The Store closes the app to update it; this opens it again afterwards.
pub fn come_back_after_updates() {
    if !STORE {
        return;
    }
    if let Err(e) = unsafe { RegisterApplicationRestart(None, RESTART_NO_CRASH | RESTART_NO_HANG | RESTART_NO_REBOOT) } {
        log::debug(&format!("restart after updates not set: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_manifest_names_the_same_startup_task() {
        let m = include_str!("../package/store/AppxManifest.xml");
        assert!(m.contains(&format!("TaskId=\"{TASK}\"")));
    }
}
