//! Windows notifications: badges on the dock and the pop-up bubble.

pub mod identity;
pub mod listener;
pub mod open;
pub mod sound;
pub mod store;
pub mod toast;
pub mod windows_settings;

use std::sync::atomic::{AtomicU8, Ordering};

/// Whether Windows lets this app read notifications: 0 unknown, 1 allowed,
/// 2 refused. Set from `AppEvent::NotificationAccess`.
static ACCESS: AtomicU8 = AtomicU8::new(0);
/// Whether tray balloons (WeChat's message popups) become our bubbles.
/// Kept in step with `notifications.enabled && notifications.bubbles`.
static BALLOONS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub fn access() -> u8 {
    ACCESS.load(Ordering::Relaxed)
}

pub fn set_access(allowed: bool) {
    ACCESS.store(if allowed { 1 } else { 2 }, Ordering::Relaxed);
}

/// Tells the tray host whether a balloon becomes our bubble (otherwise it
/// is passed on to Windows' taskbar as before).
pub fn set_takes_balloons(on: bool) {
    BALLOONS.store(on, Ordering::Relaxed);
}

pub fn takes_balloons() -> bool {
    BALLOONS.load(Ordering::Relaxed)
}

/// Debug trace of what Windows hands over, appended to
/// `<data>/notify-debug.log`. Off unless `NP_NOTIFY_DEBUG` is set in the
/// environment or `<data>/notify-debug.on` exists (used to chase
/// notifications that don't show up, e.g. when a launcher can't pass an
/// environment variable).
pub fn debug_note(msg: &str) {
    let on = std::env::var_os("NP_NOTIFY_DEBUG").is_some() || crate::config::data_dir().join("notify-debug.on").exists();
    if !on {
        return;
    }
    use std::io::Write;
    let path = crate::config::data_dir().join("notify-debug.log");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{msg}");
    }
}
