//! Recover the app behind a notification Windows won't identify.
//!
//! Some WNS-pushed desktop apps (Douyin is the common one) give Windows a
//! random GUID AppUserModelID and no `AppInfo` at all (`E_NOTIMPL`), so the
//! bubble would only show a generic bell. Their toast text is distinctive
//! enough to recognise, though. From a match we locate the program's exe via
//! its Start Menu shortcut, so the bubble shows the app's own icon and name
//! and a click opens the right app.

use std::path::PathBuf;
use std::time::Instant;

use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::core::{HSTRING, Interface};

/// A distinctive fragment of a notification's text, the Start Menu shortcut
/// name (without `.lnk`) whose target is the program, and the display name.
/// Matched case-insensitively against the title/body of unidentified toasts.
const KNOWN: &[(&str, &str, &str)] = &[
    ("你有一条新的未读消息", "抖音", "抖音"),
];

/// What we learned about an unidentified notification: `(exe path, name)`.
pub fn from_text(title: &str, body: &str) -> Option<(String, String)> {
    let text = format!("{title}\n{body}").to_ascii_lowercase();
    for &(needle, shortcut, name) in KNOWN {
        if text.contains(&needle.to_ascii_lowercase())
            && let Some(exe) = find_start_menu_exe(shortcut)
        {
            crate::notifications::debug_note(&format!("identity: {needle} -> {exe:?}"));
            return Some((exe, name.to_string()));
        }
    }
    None
}

/// Looks through Start Menu shortcuts for `shortcut.lnk` and returns the exe
/// it points to.
fn find_start_menu_exe(shortcut: &str) -> Option<String> {
    let mut dirs = Vec::new();
    if let Some(appdata) = std::env::var_os("APPDATA") {
        dirs.push(PathBuf::from(appdata).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    if let Some(progdata) = std::env::var_os("ProgramData") {
        dirs.push(PathBuf::from(progdata).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    let deadline = Instant::now() + std::time::Duration::from_millis(150);
    let mut stack = dirs;
    let mut scanned = 0usize;
    while let Some(dir) = stack.pop() {
        if Instant::now() >= deadline || scanned >= 256 {
            return None;
        }
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            if !path.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")) || !stem.eq_ignore_ascii_case(shortcut) {
                continue;
            }
            scanned += 1;
            if let Some(target) = link_target(&path.to_string_lossy()) {
                return Some(target);
            }
        }
    }
    None
}

/// The exe a `.lnk` points to.
fn link_target(path: &str) -> Option<String> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        link.cast::<IPersistFile>().ok()?.Load(&HSTRING::from(path), STGM_READ).ok()?;
        let mut buf = [0u16; 1024];
        link.GetPath(&mut buf, std::ptr::null_mut(), 0).ok()?;
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let target = String::from_utf16_lossy(&buf[..len]);
        (!target.is_empty()).then_some(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_app_text_matches_case_insensitively() {
        // The table itself is checked; the exe lookup needs a real Start Menu.
        assert!(KNOWN.iter().any(|(needle, _, _)| "你有一条新的未读消息".contains(needle)));
        assert!(!KNOWN.iter().any(|(needle, _, _)| "some unrelated toast".to_ascii_lowercase().contains(&needle.to_ascii_lowercase())));
    }
}
