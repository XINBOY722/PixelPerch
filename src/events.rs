//! Cross-thread events delivered to the UI thread.
//!
//! Background threads and WinRT callbacks call `EventSender::send`. The event
//! goes into a channel and the overlay window gets `WM_APP_EVENT`, so the UI
//! thread drains the channel inside its normal message loop (no polling).
//! Dock-only: only the events the dock and its sources need are kept.

use std::sync::mpsc::{Receiver, Sender, channel};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

/// Posted to the overlay window when events are waiting in the channel.
pub const WM_APP_EVENT: u32 = WM_APP + 1;
/// Opens the Settings window.
pub const WM_APP_SHOW: u32 = WM_APP + 2;
/// Tray icon callback message.
pub const WM_APP_TRAY: u32 = WM_APP + 3;
/// Posted when a compositor shrink animation finishes.
pub const WM_APP_ANIM_DONE: u32 = WM_APP + 4;
/// Posted by the WinEvent hook when the foreground window changes or moves.
pub const WM_APP_FOREGROUND: u32 = WM_APP + 5;
/// A window was cloaked or uncloaked (its handle in wParam), for the taskbar.
pub const WM_APP_TASKS: u32 = WM_APP + 7;

/// Win and a digit (app number from 0 in wParam; 1 in lParam: a new window).
pub const WM_APP_NUMBER: u32 = WM_APP + 8;

/// End the app (once nothing of it is running any more).
pub const WM_APP_QUIT: u32 = WM_APP + 11;
/// Windows' news for a dock registered as an app bar.
pub const WM_APP_APPBAR: u32 = WM_APP + 12;
/// Windows' own taskbar pins changed (#30).
pub const WM_APP_PINS: u32 = WM_APP + 13;
/// The network connection changed, for the dock's network button.
pub const WM_APP_NET: u32 = WM_APP + 14;
/// Restart the app (after the notification identity was set up).
pub const WM_APP_RESTART: u32 = WM_APP + 15;

#[derive(Debug)]
pub enum AppEvent {
    ConfigChanged,
    /// A bar along a screen edge took, moved or gave back its space.
    WorkArea,
    /// config.toml failed to parse; the last good config stays active.
    ConfigError(crate::config::ConfigError),
    /// Master volume changed (0..=1).
    Volume { level: f32, muted: bool },
    MicMuted(bool),
    /// The default audio device changed; re-bind volume watchers.
    AudioDeviceChanged,
    /// Every notification Windows currently holds.
    Notifications(Vec<crate::notifications::store::NotifItem>),
    /// Whether Windows allowed reading notifications.
    NotificationAccess(bool),
    /// An app's picture, read for its notifications.
    AppIcon { aumid: String, size: (u32, u32), pixels: Vec<u8> },
    /// A tray-icon balloon (`Shell_NotifyIcon` `NIF_INFO`), e.g. WeChat's
    /// new-message notice. `exe` is the program that owns the tray icon,
    /// `app` its tray tooltip (its usual display name, if any).
    Balloon { exe: String, app: String, title: String, body: String },
    /// A watched program's message sound was heard while it was in the
    /// background (WeChat never pops anything up itself). `exe` is its
    /// program, named by `notifications.sound_apps`.
    SoundPing { exe: String },
    /// A notification bubble was clicked: bring its app forward.
    OpenApp { aumid: String },
    /// A command picked from the dock's own menu (as from the tray icon's).
    Run(crate::window::tray::TrayCommand),
    /// An app added, changed or removed a tray icon.
    TrayChanged,
}

/// Cloneable, thread-safe handle for sending events to the UI thread.
#[derive(Clone)]
pub struct EventSender {
    tx: Sender<AppEvent>,
    /// Raw HWND value; HWND itself isn't `Send`.
    hwnd: isize,
}

impl EventSender {
    pub fn new(hwnd: HWND) -> (EventSender, Receiver<AppEvent>) {
        let (tx, rx) = channel();
        (EventSender { tx, hwnd: hwnd.0 as isize }, rx)
    }

    pub fn hwnd(&self) -> HWND {
        HWND(self.hwnd as *mut _)
    }

    pub fn send(&self, e: AppEvent) {
        if self.tx.send(e).is_ok() {
            // If posting fails the window is gone and the app is shutting down.
            unsafe {
                let _ = PostMessageW(Some(self.hwnd()), WM_APP_EVENT, WPARAM(0), LPARAM(0));
            }
        }
    }
}
