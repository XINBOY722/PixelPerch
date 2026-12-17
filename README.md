# PixelPerch — Dock-only build

A minimal Windows 11 taskbar ("the dock") in Rust. This is a slimmed-down
version of PixelPerch: on screen it shows **only the dock**. The Dynamic-Island
notch, all of its tabs (music, calendar, search, notes, to-do, widgets,
wallpapers, tools, shelf, screen time, clipboard, task manager, notifications,
Quick Controls), the popups, the file preview, the installer and the updater
have all been removed. A small **Settings window** is kept so the dock and the
general options can still be configured — see below.

## Run

Build with cargo and run the resulting exe:

    cargo build --release
    target\release\pixelperch.exe

The dock is always enabled in this build. It replaces the Windows taskbar,
hiding it and reserving its space. Quitting the app (or the "Show Windows
taskbar" item in the tray menu) restores the Windows taskbar. A watchdog
process restores it if the app exits unexpectedly.

To look at the dock without hiding Windows' taskbar, put this in
`data/config.toml` next to the exe:

    [taskbar]
    preview = true

## Settings

Open the Settings window with `pixelperch.exe --settings`, or choose
**Settings** from the tray icon / dock right-click menu. It has four pages:
**General** (start with Windows, tray icon, language), **Appearance** (theme,
accent colour, opacity), **Taskbar** (all dock options), and **About**. Changes
are written to `data\config.toml` and take effect immediately.

## Tray menu

Right-click the tray icon (or the dock) for **Settings**, **Show Windows
taskbar**, **Restart** and **Quit**.

## Configuration

`data\config.toml` next to the exe. All keys are optional; an empty file uses
the defaults. Only `taskbar.*`, `theme`, `themes` and `general.*` affect this
build. Edits are picked up while it runs.

## Source layout

- `src/taskbar/` — the dock (windows, bars, tray icons, jump lists, pins,
  previews, app bars, watchdog). This is the whole application.
- `src/app.rs` — the minimal host: config, render device, event pumps, tray,
  and the message forwarding the dock needs.
- `src/settings/` — the small Settings window (general, appearance, taskbar,
  about).
- `src/{config,controls,events,layout,log,monitors,net,notifications,render,support,taskmgr,ui,window}/` —
  the small shared pieces the dock depends on.
- `res/` — the app icon and manifest.

## License

MIT — see LICENSE.
