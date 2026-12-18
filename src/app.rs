//! Dock-only host: owns the config, render device, tray icon and event pumps,
//! drives the taskbar subsystem and reacts to window messages on the UI thread.
//! There is no island, no panels and no popups in this build.

use std::sync::mpsc::Receiver;

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    PostMessageW, RegisterWindowMessageW, SPI_SETWORKAREA, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_RBUTTONUP, WM_SETTINGCHANGE,
};
use windows::core::{Result, w};

use crate::config::{self, Config, ConfigHolder};
use crate::events::{AppEvent, EventSender, WM_APP_EVENT, WM_APP_FOREGROUND, WM_APP_QUIT, WM_APP_RESTART, WM_APP_SHOW, WM_APP_TRAY};
use crate::log;
use crate::notifications::listener::Listener;
use crate::popups::sources::AudioWatch;
use crate::render::device::RenderDevice;
use crate::taskbar;
use crate::update;
use crate::window::tray::{Tray, TrayCommand};
use crate::window::{foreground, overlay};

pub struct App {
    cfg: ConfigHolder,
    config_text: String,
    tx: EventSender,
    rx: Receiver<AppEvent>,
    dev: RenderDevice,
    tray: Tray,
    /// Keeps the notification listener alive; feeds the dock's badges.
    notifications: Option<Listener>,
    /// Keeps the volume/mic watcher alive; feeds the dock's sound buttons.
    audio: Option<AudioWatch>,
    taskbar_created: u32,
    /// Single-instance mutex; released early on Restart.
    mutex: HANDLE,
}

/// Reads config.toml from disk, falling back to defaults on a parse error.
pub fn load_startup_config() -> (Config, Option<config::ConfigError>) {
    let text = read_config_text();
    let (mut cfg, err) = match config::parse(&text) {
        Ok(c) => (c, None),
        Err(e) => (Config::default(), Some(e)),
    };
    // This build is the dock: with nothing said about `taskbar.enabled` in
    // config.toml it shows the dock by default. Once the user has made a
    // choice (Settings' "Use PixelPerch's taskbar" switch, or the tray's
    // "Show Windows taskbar"), that explicit `enabled` is respected.
    if !cfg.taskbar.preview && !names_taskbar_enabled(&text) {
        cfg.taskbar.enabled = true;
    }
    (cfg, err)
}

/// Whether `config.toml` sets `taskbar.enabled` itself (true or false).
fn names_taskbar_enabled(text: &str) -> bool {
    text.parse::<toml::Value>().ok().and_then(|v| v.get("taskbar")?.get("enabled").map(|_| ())).is_some()
}

fn read_config_text() -> String {
    std::fs::read_to_string(config::config_path()).unwrap_or_default()
}

fn tray_visible(cfg: &Config) -> bool {
    cfg.general.show_tray_icon || !taskbar::enabled()
}

impl App {
    pub fn new(cfg: Config, tx: EventSender, rx: Receiver<AppEvent>, mutex: HANDLE) -> Result<Self> {
        let hwnd = tx.hwnd();
        let dev = RenderDevice::new()?;
        // Old exe swapped out by the notification setup goes now.
        if let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())) {
            crate::setup::tidy(&dir);
        }
        crate::notifications::toast::init(&dev, tx.clone());
        crate::ui::app_icons::start(tx.clone());
        // Programs that only sound for a new message (WeChat): hear them.
        crate::notifications::sound::set_apps(&cfg.notifications.sound_apps);
        crate::notifications::sound::start(tx.clone());
        let tray = Tray::add(hwnd, tray_visible(&cfg));
        let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };

        // Watch config.toml for edits; the dock re-syncs on reload.
        config::watch::spawn(config::data_dir(), tx.clone());
        // A backup from a finished update can go; then look for releases.
        update::finish();
        update::sync(cfg.general.updates, &tx);
        // Feed the dock's notification badges when Windows allows it.
        let notifications: Option<Listener> = Listener::start(tx.clone()).into();
        // Feed the dock's volume and mic buttons.
        let audio = AudioWatch::new(tx.clone())
            .inspect_err(|e| log::debug(&format!("audio watch failed: {e}")))
            .ok();
        // Feed the dock's active-window highlight.
        foreground::start(hwnd);

        // Apply the sign-in switch once at startup: the Store copy enables
        // its manifest task, the external copy writes the HKCU Run key.
        crate::store::start_with_windows(cfg.general.start_with_windows);
        let mut app = App {
            cfg: ConfigHolder { current: cfg },
            config_text: read_config_text(),
            tx,
            rx,
            dev,
            tray,
            notifications,
            audio,
            taskbar_created,
            mutex,
        };
        taskbar::sync(&app.cfg.current, &app.dev, &app.tx);
        crate::notifications::set_takes_balloons(app.cfg.current.notifications.enabled && app.cfg.current.notifications.bubbles);
        if let Some(l) = &app.notifications {
            l.set_active(app.cfg.current.notifications.enabled);
        }
        // `pixelperch.exe --test-notify`: show one made-up bubble, to see it
        // without waiting for an app to send something.
        if std::env::args().any(|a| a == "--test-notify") {
            crate::notifications::toast::demo(&app.cfg.current);
        }
        // `pixelperch.exe --test-ping <exe>`: show the sound-based "New
        // message" bubble for a program (e.g. WeChat), to check its icon,
        // click and look without waiting for a real message.
        if let Some(i) = std::env::args().position(|a| a == "--test-ping")
            && let Some(exe) = std::env::args().nth(i + 1)
        {
            crate::notifications::toast::sound_ping(&exe, &app.cfg.current);
        }
        Ok(app)
    }

    fn hwnd(&self) -> HWND {
        self.tx.hwnd()
    }

    pub fn on_event(&mut self, e: AppEvent) {
        taskbar::on_event(&e);
        match e {
            AppEvent::ConfigChanged => self.reload_config(),
            AppEvent::Update(status) => {
                update::note(status);
                crate::settings::window::reread();
            }
            AppEvent::Run(cmd) => self.run_tray(cmd),
            AppEvent::Notifications(items) => crate::notifications::toast::on_notifications(&items, &self.cfg.current),
            AppEvent::NotificationAccess(ok) => crate::notifications::set_access(ok),
            AppEvent::AppIcon { aumid, size, pixels } => {
                crate::ui::app_icons::add(&self.dev, aumid.clone(), size, &pixels);
                crate::notifications::toast::icon_ready(&aumid);
            }
            AppEvent::Balloon { exe, app, title, body } => crate::notifications::toast::balloon(&exe, &app, &title, &body, &self.cfg.current),
            AppEvent::SoundPing { exe } => crate::notifications::toast::sound_ping(&exe, &self.cfg.current),
            AppEvent::OpenApp { aumid } => crate::notifications::open::open_app(&aumid),
            AppEvent::AudioDeviceChanged => {
                if let Some(a) = &mut self.audio {
                    a.rebind();
                }
            }
            AppEvent::ConfigError(err) => log::debug(&format!("config.toml: {err}")),
            _ => {}
        }
    }

    /// Re-reads config.toml; on a parse error the last good config stays.
    fn reload_config(&mut self) {
        let text = read_config_text();
        if text == self.config_text {
            return;
        }
        let was_startup = self.cfg.current.general.start_with_windows;
        let was_updates = self.cfg.current.general.updates;
        self.config_text = text;
        if let Err(e) = self.cfg.reload(&self.config_text) {
            self.on_event(AppEvent::ConfigError(e));
            return;
        }
        if self.cfg.current.general.start_with_windows != was_startup {
            crate::store::start_with_windows(self.cfg.current.general.start_with_windows);
        }
        if self.cfg.current.general.updates != was_updates {
            update::sync(self.cfg.current.general.updates, &self.tx);
        }
        // No forcing here: the Settings window and the tray are allowed to
        // turn `taskbar.enabled` off at runtime, and the reload must keep
        // their choice (otherwise the switch never turns the dock off).
        taskbar::sync(&self.cfg.current, &self.dev, &self.tx);
        crate::notifications::set_takes_balloons(self.cfg.current.notifications.enabled && self.cfg.current.notifications.bubbles);
        crate::notifications::sound::set_apps(&self.cfg.current.notifications.sound_apps);
        if let Some(l) = &self.notifications {
            l.set_active(self.cfg.current.notifications.enabled);
        }
        self.tray.set_visible(tray_visible(&self.cfg.current));
        crate::settings::window::reread();
    }

    /// Not at once: destroying the window frees what is running here.
    fn quit(&self) {
        unsafe {
            let _ = PostMessageW(Some(self.hwnd()), WM_APP_QUIT, WPARAM(0), LPARAM(0));
        }
    }

    fn run_tray(&mut self, cmd: TrayCommand) {
        match cmd {
            TrayCommand::Quit => self.quit(),
            TrayCommand::Restart => unsafe {
                // Release the single-instance mutex so the new copy can start.
                let _ = CloseHandle(self.mutex);
                self.mutex = HANDLE::default();
                if let Ok(exe) = std::env::current_exe() {
                    let _ = std::process::Command::new(exe).spawn();
                }
                self.quit();
            },
            TrayCommand::ShowWindowsTaskbar => match crate::settings::edit::save_key("taskbar", "enabled", "false") {
                Ok(_) => self.reload_config(),
                Err(e) => log::debug(&format!("taskbar off failed: {e}")),
            },
            TrayCommand::OpenSettings => self.open_settings(),
            TrayCommand::TogglePause => {}
            TrayCommand::Update => match update::install() {
                // The helper waits for us to exit and then swaps the exe.
                Ok(()) => self.quit(),
                Err(e) => log::debug(&format!("update: {e}")),
            },
        }
    }

    fn open_settings(&self) {
        crate::settings::window::open(&self.dev);
    }

    /// The tray icon's menu, at the cursor.
    fn show_app_menu(&mut self) {
        let dark = crate::window::tray::wants_dark_menu(self.cfg.current.active_theme());
        if let Some(cmd) = self.tray.show_menu(false, taskbar::enabled(), update::ready(), dark) {
            self.run_tray(cmd);
        }
    }

    pub fn handle_message(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_APP_EVENT => {
                while let Ok(e) = self.rx.try_recv() {
                    self.on_event(e);
                }
                Some(LRESULT(0))
            }
            WM_APP_SHOW => {
                if wparam.0 == 1 {
                    self.open_settings();
                }
                Some(LRESULT(0))
            }
            WM_APP_RESTART => {
                self.run_tray(TrayCommand::Restart);
                Some(LRESULT(0))
            }
            WM_APP_FOREGROUND => {
                taskbar::on_foreground();
                Some(LRESULT(0))
            }
            WM_DISPLAYCHANGE | WM_DPICHANGED => {
                taskbar::on_displays_changed();
                Some(LRESULT(0))
            }
            WM_SETTINGCHANGE if wparam.0 == SPI_SETWORKAREA.0 as usize => {
                taskbar::on_event(&AppEvent::WorkArea);
                None
            }
            // The tray icon's menu, also when that icon is hidden (#22).
            WM_RBUTTONUP => {
                self.show_app_menu();
                Some(LRESULT(0))
            }
            WM_APP_TRAY => {
                let mouse = (lparam.0 as u32) & 0xFFFF;
                if mouse == WM_RBUTTONUP || mouse == 0x0202 {
                    self.show_app_menu();
                }
                Some(LRESULT(0))
            }
            m if m == self.taskbar_created && m != 0 => {
                self.tray.readd();
                None
            }
            _ => None,
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        taskbar::shutdown();
        foreground::stop();
        if !self.mutex.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.mutex);
            }
        }
    }
}
