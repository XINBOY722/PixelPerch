//! Staging a fetched exe and putting it in place from a separate process.
//!
//! Windows won't let a running exe be written to. The app therefore copies
//! the verified exe to a temp file and starts a second copy of itself with
//! `--apply-update`; that helper waits for the app (and its watchdog) to
//! exit, swaps the files, refreshes the package identity and starts the new
//! exe. A failed swap puts the old exe back.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::CloseHandle;
use windows::Win32::UI::Shell::{
    IsUserAnAdmin, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR, w};

use super::offer::Offer;
use crate::config::data_dir;
use crate::log;

const EXE: &str = "pixelperch.exe";
const OLD: &str = "pixelperch.old";
const NEW: &str = "pixelperch.new";
/// How long to wait for the app and its watchdog to let go of the exe.
const WAIT: Duration = Duration::from_secs(30);

fn folder() -> PathBuf {
    data_dir().join("update")
}

/// Checks the fetched bytes once more and leaves them in a temp file, then
/// starts the helper. Returns an error before anything is changed when the
/// file is not the one the signed feed described.
pub fn stage_and_spawn(offer: &Offer) -> Result<(), String> {
    let staged = folder().join(EXE);
    let bytes =
        std::fs::read(&staged).map_err(|e| format!("the update is no longer there: {e}"))?;
    if !offer.matches(&bytes) {
        return Err("the fetched exe does not match the signed update".into());
    }
    let temp = std::env::temp_dir().join(format!("pixelperch-update-{}.exe", std::process::id()));
    std::fs::write(&temp, &bytes).map_err(|e| e.to_string())?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().ok_or("no app folder")?.to_path_buf();
    // The new process reads this at startup to tidy up and report the update.
    let from = folder().join("from.txt");
    let _ = std::fs::write(&from, env!("CARGO_PKG_VERSION"));
    let child = std::process::Command::new(exe)
        .arg("--apply-update")
        .arg(&dir)
        .arg(&temp)
        .arg(&offer.version)
        .arg(&offer.sha256)
        .spawn();
    if let Err(e) = child {
        let _ = std::fs::remove_file(&from);
        let _ = std::fs::remove_file(&temp);
        return Err(format!("couldn't start the updater: {e}"));
    }
    Ok(())
}

/// Helper mode: `pixelperch.exe --apply-update <dir> <new exe> <version> <sha256>`.
pub fn apply(dir: &Path, new_exe: &Path, version: &str, sha256: &str) -> i32 {
    match apply_inner(dir, new_exe, version, sha256) {
        Ok(()) => 0,
        Err(e) => {
            log::debug(&format!("update: {e}"));
            1
        }
    }
}

fn apply_inner(dir: &Path, new_exe: &Path, version: &str, sha256: &str) -> Result<(), String> {
    let bytes = std::fs::read(new_exe).map_err(|e| format!("can't read the new exe: {e}"))?;
    let offer = Offer {
        version: version.to_string(),
        size: bytes.len() as u64,
        sha256: sha256.to_string(),
    };
    if !offer.matches(&bytes) {
        return Err("the new exe failed its hash check".into());
    }
    let exe = dir.join(EXE);
    let old = dir.join(OLD);
    if !exe.is_file() {
        return Err("there is no app to update".into());
    }
    let _ = std::fs::remove_file(&old);
    let since = Instant::now();
    loop {
        match std::fs::rename(&exe, &old) {
            Ok(()) => break,
            Err(e) if since.elapsed() < WAIT => std::thread::sleep(Duration::from_millis(200)),
            Err(e) => return Err(format!("the app is still running: {e}")),
        }
    }
    if let Err(e) = std::fs::rename(new_exe, &exe) {
        let _ = std::fs::rename(&old, &exe);
        return Err(format!("can't put the new exe in place: {e}"));
    }
    let _ = std::fs::remove_file(new_exe);
    // The sparse package names the folder, not the file; re-registering is a
    // no-op when this exe already has the current identity.
    let _ = crate::setup::register(dir, false);
    start(dir, &exe)?;
    // The backup goes when the new app has started; a crash before then can
    // still be undone by hand.
    Ok(())
}

/// Starts the new app as the user, not as an administrator.
fn start(dir: &Path, exe: &Path) -> Result<(), String> {
    unsafe {
        if IsUserAnAdmin().as_bool() {
            let file = HSTRING::from(exe.as_os_str());
            let dir_arg = HSTRING::from(dir.as_os_str());
            let mut info = SHELLEXECUTEINFOW {
                cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
                fMask: SEE_MASK_NOCLOSEPROCESS,
                lpVerb: w!("open"),
                lpFile: PCWSTR(file.as_ptr()),
                lpDirectory: PCWSTR(dir_arg.as_ptr()),
                nShow: SW_SHOWNORMAL.0 as i32,
                ..Default::default()
            };
            if !ShellExecuteExW(&mut info).is_ok() {
                return Err("couldn't start the new app".into());
            }
            if !info.hProcess.is_invalid() {
                let _ = CloseHandle(info.hProcess);
            }
        } else {
            std::process::Command::new(exe)
                .current_dir(dir)
                .spawn()
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// After a successful update: the app is new, so the old copy can go.
pub fn finish() -> Option<bool> {
    let from = folder().join("from.txt");
    let old_version = std::fs::read_to_string(&from).ok()?;
    let _ = std::fs::remove_file(&from);
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let old = dir.join(OLD);
    if old.exists() {
        crate::net::spawn("update-tidy", move || {
            for _ in 0..20 {
                if std::fs::remove_file(&old).is_ok() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        });
    }
    Some(old_version.trim() != env!("CARGO_PKG_VERSION"))
}
