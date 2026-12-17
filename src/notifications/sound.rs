//! Apps that never pop anything up for a new message: WeChat (Weixin) is
//! the main one on Windows — with its window tucked away in the tray it
//! only plays its message sound (and flashes its tray icon). So the sound
//! is the one signal Windows gives us for it. This watches the speakers'
//! audio sessions through Core Audio and, when a watched program sounds
//! while it isn't the foreground app, asks for one of our bubbles.
//!
//! WeChat doesn't tell Windows who wrote or what was said, so that bubble
//! only says a new message arrived. The watched programs are
//! `notifications.sound_apps` in config.toml (default: `weixin.exe`).

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

use crate::controls::audio::Audio;
use crate::events::{AppEvent, EventSender};

/// How often the speakers' sessions are looked at. WeChat's message sound
/// is about a second long, so 250 ms still catches it with room to spare
/// while enumerating the sessions four times less often.
const POLL: Duration = Duration::from_millis(250);
/// This much silence ends a sound (WeChat's message sound is about a
/// second; the gap below keeps one sound from counting twice).
const QUIET: Duration = Duration::from_millis(450);
/// Least time between two bubbles from one program, so a burst of messages
/// becomes one bubble with the count badge instead of a pile.
const GAP: Duration = Duration::from_millis(1600);

/// Program file names (lower case) whose sounds become bubbles.
static APPS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Sets the watched program names from `notifications.sound_apps`.
pub fn set_apps(apps: &[String]) {
    if let Ok(mut list) = APPS.lock() {
        *list = apps.iter().map(|a| file_name(a).to_ascii_lowercase()).filter(|a| !a.is_empty()).collect();
    }
}

fn file_name(exe: &str) -> &str {
    std::path::Path::new(exe).file_name().and_then(|n| n.to_str()).unwrap_or("")
}

/// Whether `exe` is one of the watched programs.
fn is_watched(exe: &str) -> bool {
    let name = file_name(exe).to_ascii_lowercase();
    !name.is_empty() && APPS.lock().map(|list| list.iter().any(|a| *a == name)).unwrap_or(false)
}

/// Starts the watcher thread; it runs for the life of the app.
pub fn start(tx: EventSender) {
    let spawned = std::thread::Builder::new().name("sound-watch".into()).spawn(move || run(tx));
    if let Err(e) = spawned {
        crate::log::debug(&format!("sound watcher failed to start: {e}"));
    }
}

fn run(tx: EventSender) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let mut audio: Option<Audio> = None;
    let mut sounding: Option<String> = None;
    let mut quiet_since = Instant::now();
    let mut last_ping: HashMap<String, Instant> = HashMap::new();
    loop {
        std::thread::sleep(POLL);
        if audio.is_none() {
            audio = Audio::new().ok();
        }
        let Some(audio) = audio.as_ref() else { continue };
        let heard = audio.playing().into_iter().find(|(exe, _)| is_watched(exe));
        if let Some((exe, peak)) = heard {
            quiet_since = Instant::now();
            if sounding.is_none() {
                let foreground = same_app_in_foreground(&exe);
                let due = last_ping.get(&file_name(&exe).to_ascii_lowercase()).map_or(true, |t| t.elapsed() >= GAP);
                crate::notifications::debug_note(&format!(
                    "sound-watch: heard exe={exe:?} peak={peak:.3} foreground={foreground} due={due} bubbles={}",
                    crate::notifications::takes_balloons()
                ));
                if !foreground && due && crate::notifications::takes_balloons() {
                    last_ping.insert(file_name(&exe).to_ascii_lowercase(), Instant::now());
                    let _ = tx.send(AppEvent::SoundPing { exe: exe.clone() });
                }
                sounding = Some(exe);
            }
        } else if sounding.is_some() && quiet_since.elapsed() >= QUIET {
            sounding = None;
        }
    }
}

/// Whether the foreground window belongs to the same program as `exe` (the
/// person is already in it, so a bubble would only cover what they see).
fn same_app_in_foreground(exe: &str) -> bool {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return false;
    }
    let mut pid = 0u32;
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    crate::taskmgr::sys::exe_path(pid).is_some_and(|p| file_name(&p).eq_ignore_ascii_case(file_name(exe)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watched_programs_match_by_file_name() {
        set_apps(&["Weixin.exe".into(), r"C:\Apps\QQ.exe".into()]);
        assert!(is_watched(r"D:\tools\wechat\Weixin\Weixin.exe"));
        assert!(is_watched(r"C:\Program Files\Tencent\QQNT\QQ.exe"));
        assert!(!is_watched(r"C:\Apps\WeixinUpdate.exe"));
        assert!(!is_watched(r"C:\Apps\WeChatAppEx.exe"));
        assert!(!is_watched(""));
        set_apps(&[]);
        assert!(!is_watched(r"D:\tools\wechat\Weixin\Weixin.exe"));
    }
}
