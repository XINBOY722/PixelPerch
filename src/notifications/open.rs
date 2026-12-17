//! What a click on a notification bubble does: bring the app it came from
//! to the front.
//!
//! A listener notification carries the app's AppUserModelID (for Store apps
//! a package id, for desktop apps the program's path); a tray balloon and
//! WeChat's sound ping carry the program's path. Whichever it is, the app's
//! window (or tray icon, or start menu entry) is asked to come forward.

use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR, w};

/// Opens what `aumid` names: a program path, or an AppUserModelID.
pub fn open_app(aumid: &str) {
    let aumid = aumid.trim();
    if aumid.is_empty() {
        return;
    }
    crate::notifications::debug_note(&format!("open_app: {aumid:?}"));
    if looks_like_path(aumid) {
        if is_weixin(aumid) && open_weixin(aumid) {
            return;
        }
        crate::taskbar::activate_exe(aumid);
        return;
    }
    if crate::taskbar::pins::valid_app_id(aumid) {
        // Apps registered with the shell (Start menu entries, Store apps)
        // are opened or brought forward through their AppsFolder item.
        let target = format!("shell:AppsFolder\\{aumid}");
        let done = unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(&target), None, None, SW_SHOWNORMAL) };
        if done.0 as isize > 32 {
            return;
        }
    }
}

/// WeChat with its own pin's argument: the pinned shortcut passes
/// `--scene=taskbarpins`, which makes WeChat show its running copy's main
/// window; a plain start would open a fresh, logged-out window instead.
fn open_weixin(exe: &str) -> bool {
    let arg = HSTRING::from("--scene=taskbarpins");
    let done = unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(exe), &arg, PCWSTR::null(), SW_SHOWNORMAL) };
    done.0 as isize > 32
}

fn is_weixin(exe: &str) -> bool {
    let name = std::path::Path::new(exe).file_name().and_then(|n| n.to_str()).unwrap_or("");
    name.eq_ignore_ascii_case("weixin.exe") || name.eq_ignore_ascii_case("wechat.exe")
}

/// Whether `s` is a file path (`C:\…`) rather than an AppUserModelID.
fn looks_like_path(s: &str) -> bool {
    let b = s.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')) || s.starts_with("\\\\")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn program_paths_are_told_apart_from_app_ids() {
        assert!(looks_like_path(r"D:\tools\wechat\Weixin\Weixin.exe"));
        assert!(looks_like_path(r"\\server\share\app.exe"));
        assert!(!looks_like_path("WorkBuddy.WorkBuddy"));
        assert!(!looks_like_path("OpenAI.Codex_2p2nqsd0c76g0!App"));
        assert!(!looks_like_path(""));
        assert!(is_weixin(r"D:\tools\wechat\Weixin\Weixin.exe"));
        assert!(!is_weixin(r"D:\tools\wechat\Weixin\WeixinUpdate.exe"));
    }
}
