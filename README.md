# PixelPerch — Dock-only build

A minimal Windows 11 taskbar ("the dock") in Rust. This is a slimmed-down
version of PixelPerch: on screen it shows **only the dock**, plus one small
**notification bubble** that slides in from the top or bottom edge when a new
Windows notification arrives. The Dynamic-Island notch and all of its tabs
(music, calendar, search, notes, to-do, widgets, wallpapers, tools, shelf,
screen time, clipboard, task manager, Quick Controls), the settings panels and the file preview have all been removed; the installer
was removed too and a small restart-based updater is back. A small
**Settings window** is kept so the dock, the notification bubble and the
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
**Settings** from the tray icon / dock right-click menu. It has five pages:
**General** (start with Windows, tray icon, language), **Appearance** (theme,
accent colour, opacity), **Taskbar** (all dock options), **Notifications**
(message bubble on/off, top or bottom edge, Windows access), and **About**.
Changes are written to `data\config.toml` and take effect immediately.

## Notifications

New Windows notifications (Edge, Outlook, WorkBuddy, any app that raises a
toast) pop up as a small card that slides in from the top or the bottom edge
of the main screen, stays about 4.5 seconds and leaves. A click does
nothing: the bubble is transparent to the mouse and never takes focus.

The card wears the dock's own theme: its glass tint, text and accent colours
follow **Settings → Appearance**. The icon is the app's own picture (read from
the shell by the notification's AppUserModelID; a bell tile shows until it is
ready, or when the app has none). Several messages from the same app carry a
red count badge on that icon (`3`, `2`, `1`), the same red as the dock's unread
badges.

**WeChat (Weixin) never raises a Windows notification.** On Windows it only
plays its message sound (and flashes its tray icon) when a message arrives in
the background; it gives Windows neither a toast nor a balloon, so there is
nothing for Windows' notification API to hand over. `src/notifications/sound.rs`
therefore watches the default speakers' audio sessions through Core Audio: when
a watched program (`notifications.sound_apps`, `weixin.exe` by default) is
actually sounding while it is not the foreground app, the dock shows a bubble
with WeChat's own icon and name and **New message** (a burst of sounds inside
1.6 s becomes one bubble with the count badge). WeChat does not tell Windows
who wrote or what was said, so the card cannot show a sender or text. Tray-icon
balloons (`Shell_NotifyIcon` `NIF_INFO`, used by Qt apps) are caught in
`src/taskbar/tray/host.rs` and turned into the same bubble with the app's name,
icon, title and text.

A **click on a bubble** brings its app forward: a window it already shows,
then a left click on its tray icon (which opens apps like WeChat that live in
the tray), then its program, or for AppUserModelIDs its `shell:AppsFolder`
entry (`src/notifications/open.rs`; `pixelperch.exe --test-ping <exe>` shows
a sound-bubble for a program to check the look and the click).

**Bubble style** (`notifications.style`): `card` is the full card described
above; `compact` is a single-line pill (app icon, `app · message`) that takes
less room at the screen edge. Both follow the dock's theme. **Settings →
Notifications** exposes the style's measures like the dock's own style page:
outer margin, and for both the full card and the compact pill its width,
height, corner radius, padding, icon size and icon–text gap (`margin`,
`card_width`, `card_height`, `card_radius`, `card_padding`, `card_icon`,
`card_gap`, `compact_width`, `compact_height`, `compact_radius`,
`compact_padding`, `compact_icon`, `compact_gap`). Changes apply to the next
bubble.

**Sound reminders** in **Settings → Notifications** are checkable chips for
apps that only play a sound for a new message — WeChat, QQ, TIM, WeCom,
DingTalk and Feishu. A chip adds or removes that program's file name
(`weixin.exe`, `qq.exe`, …) from `notifications.sound_apps`; chips for apps
that already raise Windows notifications can stay off so they don't bubble
twice. Programs not on the chip list can still be added by hand to
`sound_apps` in `data\config.toml`.

A few apps' notifications (Douyin, e.g.) leave `UserNotification::AppInfo`
unimplemented (`E_NOTIMPL`): the listener reads such a notification field by
field — whatever is missing falls back — so it still bubbles, with the generic
name (**Notification**) and the bell tile, instead of being dropped. Set
`NP_NOTIFY_DEBUG=1` in the environment or create `data\notify-debug.on` to log
what Windows hands over, each balloon and each detected message sound to
`data\notify-debug.log`.

Turning it on takes one step. Windows only lets an app read notifications when
it has a *package identity*; this build carries a small signed sparse package
(`package\pixelperch.msix`) for that. Open **Settings → Notifications** and
click **Enable message bubbles**:

1. the exe patches its own manifest to the package's name and swaps itself
   in place;
2. Windows asks once for administrator permission (the package's certificate
   goes into the machine's trusted people store);
3. the sparse package is registered for the exe's folder, and the app
   restarts itself.

Windows may then ask, or need, *Settings → System → Notifications → Allow
notifications to access your notifications* for PixelPerch; the same page has
an **Open Windows notification settings** button. `pixelperch.exe --test-notify`
shows one made-up bubble, to check the look and the position quickly.

Options live in `data\config.toml`:

    [notifications]
    enabled = true        # read notifications at all
    bubbles = true        # show the sliding bubble (off: dock badges only)
    position = "top"      # "top" or "bottom" edge of the main screen
    style = "card"        # "card" (full) or "compact" (one-line pill)
    sound_apps = ["weixin.exe"]  # apps that only sound for a new message
    muted_apps = []       # app names that never bubble
    without_banners = false
    margin = 10           # from the screen edge
    # full card, then compact pill (DIPs): width, height, corner, padding,
    # icon size, icon–text gap
    card_width = 380
    card_height = 76
    card_radius = 16
    card_padding = 14
    card_icon = 44
    card_gap = 12
    compact_width = 292
    compact_height = 46
    compact_radius = 23
    compact_padding = 10
    compact_icon = 26
    compact_gap = 9

The bubble sits inside the screen's work area, so a `bottom` bubble is drawn
above the dock (or above Windows' taskbar). Muted apps, notifications turned
off in Windows, and banners turned off in Windows (unless `without_banners`)
are filtered out the same way the full build's popups were.

## Tray menu

Right-click the tray icon (or the dock) for **Settings**, **Show Windows
taskbar**, **Restart** and **Quit**.

## Configuration

`data\config.toml` next to the exe. All keys are optional; an empty file uses
the defaults. Only `taskbar.*`, `theme`, `themes`, `general.*` and
`notifications.*` affect this build. Edits are picked up while it runs.

## Source layout

- `src/taskbar/` — the dock (windows, bars, tray icons, jump lists, pins,
  previews, app bars, watchdog). This is the whole application.
- `src/app.rs` — the minimal host: config, render device, event pumps, tray,
  and the message forwarding the dock needs.
- `src/settings/` — the small Settings window (general, appearance, taskbar,
  notifications, about).
- `src/notifications/` — the Windows notification listener (`listener.rs`),
  the WeChat sound watcher (`weixin.rs`), the badge store and the sliding
  bubble window (`toast.rs`).
- `src/setup.rs` — the one-time notification setup: patch the exe's manifest,
  trust the package certificate, register the sparse package.
- `src/update/` — release checks, signature verification and the helper that
  swaps the exe (the update shows up in the dock/tray menu and Settings).
- `src/{config,controls,events,layout,log,monitors,net,render,support,taskmgr,ui,window}/` —
  the small shared pieces the dock depends on.
- `package/` — the signed sparse package (msix, certificate, manifest, logos)
  embedded in the exe for notification access.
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

- `dev` is the development branch: pushes and PRs build and test, and upload
  `PixelPerch-Dock-windows-x64.zip` (exe + README + LICENSE) as a build
  **artifact** — download it from the run's *Artifacts* section at
  `https://github.com/XINBOY722/PixelPerch/actions`.
- Merge `dev` into `release` to publish. That build also signs `update.json`
  with the private key in the repository's `PIXELPERCH_UPDATE_KEY` secret and
  attaches the zip, the plain exe and `update.json` to a new Release, tagged
  `v<version>` (from `Cargo.toml`). A pushed `v*` tag publishes the same way.
- Running copies check that feed every ten minutes (when `general.updates` is
  on, the default). A signed, newer version appears as **Install update** in
  the dock/tray menu and as a state card in **Settings → General**. Installing
  downloads the exe, checks its signature and hash, and a separate helper
  waits for the app to exit before replacing it and starting the new copy.

Workflow permissions require `contents: write` (set in the workflow file); the
repo must allow GitHub Actions to create releases.

## License

MIT — see LICENSE.
