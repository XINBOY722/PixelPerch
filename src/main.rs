#![windows_subsystem = "windows"]
// Dock-only build: only the taskbar subsystem and what it needs to run.

#[macro_use]
mod i18n;
mod app;
mod clipboard;
mod config;
mod controls;
mod events;
mod layout;
mod log;
mod monitors;
mod net;
mod notifications;
mod popups;
mod render;
mod settings;
mod setup;
mod store;
mod support;
mod taskbar;
mod taskmgr;
mod ui;
mod update;
mod window;

use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, LPARAM, WPARAM};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::System::WinRT::{CreateDispatcherQueueController, DQTAT_COM_STA, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions};
use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, GetMessageW, MSG, PostMessageW, TranslateMessage};
use windows::System::DispatcherQueueController;
use windows::core::{Result, w};

fn main() {
    if let Err(e) = run() {
        log::debug(&format!("fatal: {e}"));
        std::process::exit(1);
    }
}

/// What windows with glass need on their thread. Keep it while they are there.
pub fn ui_thread() -> Result<DispatcherQueueController> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        // The compositor needs a DispatcherQueue on this (UI) thread.
        CreateDispatcherQueueController(DispatcherQueueOptions {
            dwSize: size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_STA,
        })
    }
}

fn run() -> Result<()> {
    // `pixelperch.exe --watchdog <pid>` restores Windows' taskbar if that
    // process dies while it is hidden. Not a second instance of the app.
    let args: Vec<String> = std::env::args().collect();
    if let Some(pid) = taskbar::watchdog::watchdog_pid(&args) {
        taskbar::watchdog::run(pid);
        return Ok(());
    }
    // `pixelperch.exe --trust` / `--untrust`: as an administrator, for the
    // notification package's certificate. Not a second instance of the app.
    if let Some(on) = setup::job(&args[1.min(args.len())..]) {
        std::process::exit(setup::run(on));
    }
    // `pixelperch.exe --apply-update <dir> <exe> <version> <sha256>`: the
    // small helper that replaces the app after it has exited. Must come
    // before the single-instance check.
    if let Some(code) = update::job(&args) {
        std::process::exit(code);
    }
    let settings = args.iter().any(|a| a == "--settings");
    // The words' language.
    i18n::apply(&app::load_startup_config().0.general.language);
    unsafe {
        let mutex = CreateMutexW(None, true, w!("Local\\PixelPerch.Personal.SingleInstance"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            // A second start only asks the running app to open its Settings.
            if settings
                && let Ok(h) = windows::Win32::UI::WindowsAndMessaging::FindWindowW(w!("PixelPerchOverlay"), windows::core::PCWSTR::null())
            {
                let _ = PostMessageW(Some(h), events::WM_APP_SHOW, WPARAM(1), LPARAM(0));
            }
            return Ok(());
        }

        // A run that ended without restoring Windows' taskbar left a marker.
        let (cfg, cfg_err) = app::load_startup_config();
        if !taskbar::takes_over(&cfg.taskbar) {
            taskbar::explorer::recover_at_startup();
        }
        let _queue = ui_thread()?;

        let hwnd = window::overlay::create()?;
        let (tx, rx) = events::EventSender::new(hwnd);
        if let Some(e) = cfg_err {
            log::debug(&e.to_string());
        }
        let app = app::App::new(cfg, tx, rx, mutex)?;
        window::overlay::attach(hwnd, Box::new(app));
        if settings {
            let _ = PostMessageW(Some(hwnd), events::WM_APP_SHOW, WPARAM(1), LPARAM(0));
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        notifications::toast::shutdown();
        Ok(())
    }
}
