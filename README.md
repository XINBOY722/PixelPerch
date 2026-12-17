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

## Packaging the exe

Local build (needs Rust with the `x86_64-pc-windows-msvc` target and the
Windows SDK / MSVC build tools):

    cargo build --release

The single self-contained file is `target\release\pixelperch.exe` (~1.7 MB).
`.cargo/config.toml` sets `+crt-static`, so no Visual C++ Redistributable is
needed on the machine running it. `build.rs` embeds `res\app.rc` (manifest and
icon) into that exe. Copy the exe together with a `data\` folder next to it;
`pixelperch.exe --settings` opens the Settings window.

GitHub builds the exe automatically with `.github/workflows/build.yml`:

- Every push to `main` (and every PR) runs `cargo build --release --locked` on
  `windows-latest` and uploads `PixelPerch-Dock-windows-x64.zip` (exe + README
  + LICENSE) as a build **artifact** — download it from the run's *Artifacts*
  section at `https://github.com/XINBOY722/PixelPerch/actions`.
- Run it by hand with **Actions → Build Windows EXE → Run workflow**.
- To publish a proper **Release** with the zip attached, tag the commit:

      git tag v1.3.0-dock
      git push origin v1.3.0-dock

  A `v*` tag triggers the same build plus a generated release note and the zip
  as a downloadable asset.

Workflow permissions require `contents: write` (set in the workflow file); the
repo must allow GitHub Actions to create releases for the tag path.

## License

MIT — see LICENSE.
