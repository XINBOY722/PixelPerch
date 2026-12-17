//! Windows notifications: badges on the dock and the pop-up bubble.

pub mod listener;
pub mod store;
pub mod toast;
pub mod windows_settings;

use std::sync::atomic::{AtomicU8, Ordering};

/// Whether Windows lets this app read notifications: 0 unknown, 1 allowed,
/// 2 refused. Set from `AppEvent::NotificationAccess`.
static ACCESS: AtomicU8 = AtomicU8::new(0);

pub fn access() -> u8 {
    ACCESS.load(Ordering::Relaxed)
}

pub fn set_access(allowed: bool) {
    ACCESS.store(if allowed { 1 } else { 2 }, Ordering::Relaxed);
}
