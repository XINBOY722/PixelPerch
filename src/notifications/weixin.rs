//! WeChat (Weixin) never pops up a notification on Windows for a new message
//! once its window is tucked away in the tray: it only plays its message
//! sound (and flashes the tray icon). So the sound is the one signal Windows
//! gives us for it. This watches WeChat's audio output through Core Audio
//! and, when it sounds while WeChat isn't the foreground app, asks for one
//! of our bubbles. The sender and text aren't available (they never leave
//! WeChat), so the bubble just says a new message arrived.

use std::time::{Duration, Instant};

use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

use crate::controls::audio::Audio;
use crate::events::{AppEvent, EventSender};

/// How often the speakers' sessions are looked at.
const POLL: Duration = Duration::from_millis(90);
/// This much silence ends a sound (WeChat's message sound is about a
/// second; the gap below keeps one sound from counting twice).
const QUIET: Duration = Duration::from_millis(450);
/// Least time between two bubbles, so a burst of messages becomes one
/// bubble with the count badge instead of a pile.
const GAP: Duration = Duration::from_millis(1600);

/// Starts the watcher thread; it runs for the life of the app.
pub fn start(tx: EventSender) {
    let spawned = std::thread::Builder::new().name("wechat-sound".into()).spawn(move || run(tx));
    if let Err(e) = spawned {
        crate::log::debug(&format!("wechat sound watcher failed to start: {e}"));
    }
}

fn run(tx: EventSender) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let mut audio: Option<Audio> = None;
    let mut sounding = false;
    let mut quiet_since = Instant::now();
    let mut last_ping: Option<Instant> = None;
    loop {
        std::thread::sleep(POLL);
        if audio.is_none() {
            audio = Audio::new().ok();
        }
        let Some(audio) = audio.as_ref() else { continue };
        let heard = audio.playing().into_iter().find(|(exe, _)| is_weixin(exe));
        if let Some((exe, peak)) = heard {
            quiet_since = Instant::now();
            if !sounding {
                sounding = true;
                let foreground = weixin_in_foreground();
                let due = last_ping.map_or(true, |t| t.elapsed() >= GAP);
                crate::notifications::debug_note(&format!(
                    "weixin-sound: heard exe={exe:?} peak={peak:.3} foreground={foreground} due={due} bubbles={}",
                    crate::notifications::takes_balloons()
                ));
                if !foreground && due && crate::notifications::takes_balloons() {
                    last_ping = Some(Instant::now());
                    let _ = tx.send(AppEvent::WeChatPing { exe });
                }
            }
        } else if sounding && quiet_since.elapsed() >= QUIET {
            sounding = false;
        }
    }
}

/// Whether `exe` is the WeChat client (`Weixin.exe` / `WeChat.exe`).
fn is_weixin(exe: &str) -> bool {
    let name = std::path::Path::new(exe).file_name().and_then(|n| n.to_str()).unwrap_or("");
    name.eq_ignore_ascii_case("weixin.exe") || name.eq_ignore_ascii_case("wechat.exe")
}

/// Whether the foreground window belongs to WeChat (the person is in it,
/// so a bubble would only cover what they already see).
fn weixin_in_foreground() -> bool {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return false;
    }
    let mut pid = 0u32;
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    crate::taskmgr::sys::exe_path(pid).is_some_and(|p| is_weixin(&p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_weixin_and_wechat_executables_count() {
        assert!(is_weixin(r"D:\tools\wechat\Weixin\Weixin.exe"));
        assert!(is_weixin(r"C:\Apps\WeChat.exe"));
        assert!(is_weixin("weixin.exe"));
        assert!(!is_weixin(r"C:\Apps\WeixinUpdate.exe"));
        assert!(!is_weixin(r"C:\Apps\WeChatAppEx.exe"));
        assert!(!is_weixin(""));
    }
}
