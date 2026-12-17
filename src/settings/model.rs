//! What the Settings window shows: pages of rows, each bound to one config
//! key. Pure data plus the small maths the window needs.

use std::ops::Range;

use crate::config::{Rgba, BarApps, BatteryOpens, BubblePos, BubbleStyle, QuickButton, StartLogo, BarEdge, BarHide, BarMonitors, BarShape, BarSpeed, BarWidth, Config, FollowMode};
use crate::i18n::Lang;
use crate::window::hotkeys::Hotkey;

/// Which of `options` is in use; none when config.toml has other keys.
fn chosen_key(options: &'static [(&'static str, &'static str)], key: Hotkey) -> &'static str {
    options.iter().find(|(v, _)| key.is(v)).map_or("", |(v, _)| v)
}

pub enum Control {
    Toggle { table: &'static str, key: &'static str, get: fn(&Config) -> bool },
    Choice { table: &'static str, key: &'static str, options: &'static [(&'static str, &'static str)], get: fn(&Config) -> &'static str },
    Slider { table: &'static str, key: &'static str, min: f32, max: f32, step: f32, unit: &'static str, get: fn(&Config) -> f32 },
    /// Theme cards with colour swatches (top-level `theme`).
    Themes,
    /// Data folder path and buttons.
    DataFolder,
    /// The languages as chips (`general.language`).
    Language,
    /// Where message bubbles slide out from, plus the Windows access state
    /// and the button that sets notification access up.
    NotificationAccess,
    /// Apps that only play a sound for a new message (`sound_apps`), picked
    /// from a few common ones with checkable chips.
    SoundApps,
}

/// The programs offered as sound-reminder chips: what the chip says, and
/// the file name `notifications.sound_apps` stores.
pub fn sound_apps_presets() -> Vec<(&'static str, &'static str)> {
    vec![
        (k!("WeChat"), "weixin.exe"),
        (k!("QQ"), "qq.exe"),
        (k!("TIM"), "tim.exe"),
        (k!("WeCom"), "wxwork.exe"),
        (k!("DingTalk"), "dingtalk.exe"),
        (k!("Feishu"), "feishu.exe"),
    ]
}

pub struct Row {
    pub label: &'static str,
    pub desc: &'static str,
    pub control: Control,
    /// Starts a new card, apart from the rows above.
    pub apart: bool,
}

impl Row {
    /// The same row, at the top of a card of its own.
    fn apart(self) -> Row {
        Row { apart: true, ..self }
    }
}

impl Control {
    /// A switch: pressing anywhere on its row flips it.
    pub fn flips(&self) -> bool {
        matches!(self, Control::Toggle { .. })
    }

    /// Shows more than one line of things, so it has a card to itself.
    pub fn is_block(&self) -> bool {
        matches!(self, Control::Themes | Control::DataFolder | Control::Language | Control::NotificationAccess | Control::SoundApps)
    }
}

pub struct Page {
    pub title: &'static str,
    pub glyph: char,
    /// One line under the page's title.
    pub subtitle: &'static str,
    /// Behind the page's icon in the sidebar.
    pub colour: Rgba,
    pub rows: Vec<Row>,
}

fn row(label: &'static str, desc: &'static str, control: Control) -> Row {
    Row { label, desc, control, apart: false }
}

/// Which rows share a card: a block control has one to itself, the tabs
/// switched on and off share one, and a row marked apart starts a new one.
pub fn cards(rows: &[Row]) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        let joins = i > 0 && {
            let prev = &rows[i - 1];
            !r.apart && !r.control.is_block() && !prev.control.is_block()
        };
        match out.last_mut() {
            Some(card) if joins => card.end = i + 1,
            _ => out.push(i..i + 1),
        }
    }
    out
}

fn toggle(table: &'static str, key: &'static str, get: fn(&Config) -> bool) -> Control {
    Control::Toggle { table, key, get }
}

#[allow(clippy::too_many_arguments)]
fn slider(table: &'static str, key: &'static str, min: f32, max: f32, step: f32, unit: &'static str, get: fn(&Config) -> f32) -> Control {
    Control::Slider { table, key, min, max, step, unit, get }
}

pub fn pages() -> Vec<Page> {
    vec![
        Page {
            title: k!("General"),
            glyph: '\u{E713}',
            subtitle: k!("Startup and general settings"),
            colour: Rgba(0x8A, 0x8F, 0x98, 0xFF),
            rows: vec![
                row(k!("Start with Windows"), k!("Open PixelPerch when you sign in"), toggle("general", "start_with_windows", |c| c.general.start_with_windows)),
                row(k!("Show tray icon"), k!("The icon whose menu has Settings and Quit"), toggle("general", "show_tray_icon", |c| c.general.show_tray_icon)),
                row(k!("Language"), k!("Of the words in the dock and Settings"), Control::Language),
            ],
        },
        Page {
            title: k!("Appearance"),
            glyph: '\u{E790}',
            subtitle: k!("Theme and colours of the dock"),
            colour: Rgba(0xC9, 0x4F, 0xE0, 0xFF),
            rows: vec![
                row(k!("Theme"), k!("Colours of the dock"), Control::Themes),
                row(k!("Windows accent colour"), k!("Themes without an accent of their own use it, and follow when it changes"), toggle("general", "windows_accent", |c| c.general.windows_accent)),
                row(k!("Opacity"), k!("Lower shows more of what is behind the dock"), slider("island", "opacity", crate::config::OPACITY_MIN, 100.0, 5.0, "%", |c| c.active_theme().opacity())),
            ],
        },
        Page {
            title: k!("Taskbar"),
            glyph: '\u{E75B}',
            subtitle: k!("PixelPerch's own dock"),
            colour: Rgba(0x2F, 0x7F, 0xEA, 0xFF),
            rows: vec![
                row(
                    k!("Use PixelPerch's taskbar"),
                    k!("Hides Windows' taskbar while on. Right-click the dock for Show Windows taskbar."),
                    toggle("taskbar", "enabled", |c| c.taskbar.enabled),
                ),
                row(
                    k!("Shape"),
                    k!("Hang from the edge like the notch, or float above it"),
                    Control::Choice {
                        table: "taskbar",
                        key: "shape",
                        options: &[("notch", k!("Notch")), ("island", k!("Island"))],
                        get: |c| match c.taskbar.shape {
                            BarShape::Notch => "notch",
                            BarShape::Island => "island",
                        },
                    },
                ).apart(),
                row(
                    k!("Length"),
                    k!("Fitted to its apps, or along the whole edge like Windows' taskbar"),
                    Control::Choice {
                        table: "taskbar",
                        key: "width",
                        options: &[("fit", k!("Fit")), ("full", k!("Full width")), ("maximized", k!("Full over maximised windows"))],
                        get: |c| match c.taskbar.width {
                            BarWidth::Fit => "fit",
                            BarWidth::Full => "full",
                            BarWidth::Maximized => "maximized",
                        },
                    },
                ),
                row(
                    k!("Side"),
                    k!("The dock sits in the middle of this edge"),
                    Control::Choice {
                        table: "taskbar",
                        key: "edge",
                        options: &[("auto", k!("Same as Windows")), ("bottom", k!("Bottom")), ("left", k!("Left")), ("right", k!("Right")), ("top", k!("Top"))],
                        get: |c| match c.taskbar.edge {
                            BarEdge::Auto => "auto",
                            BarEdge::Bottom => "bottom",
                            BarEdge::Left => "left",
                            BarEdge::Right => "right",
                            BarEdge::Top => "top",
                        },
                    },
                ),
                row(
                    k!("Auto-hide"),
                    k!("Push the pointer against the edge to bring the dock back"),
                    toggle("taskbar", "autohide", |c| c.taskbar.hiding() != BarHide::Off),
                ).apart(),
                row(
                    k!("Hide the dock"),
                    k!("With Auto-hide on"),
                    Control::Choice {
                        table: "taskbar",
                        key: "hide",
                        options: &[("maximized", k!("Over maximised windows")), ("always", k!("Always"))],
                        get: |c| match c.taskbar.hide {
                            BarHide::Always => "always",
                            BarHide::Maximized | BarHide::Off => "maximized",
                        },
                    },
                ),
                row(k!("Windows go under the dock"), k!("With Auto-hide off: maximised windows fill the screen"), toggle("taskbar", "under", |c| c.taskbar.under)),
                row(
                    k!("Screens"),
                    "",
                    Control::Choice {
                        table: "taskbar",
                        key: "monitors",
                        options: &[("all", k!("Every screen")), ("primary", k!("Main screen"))],
                        get: |c| match c.taskbar.monitors {
                            BarMonitors::All => "all",
                            BarMonitors::Primary => "primary",
                        },
                    },
                ).apart(),
                row(
                    k!("Apps on each screen"),
                    k!("With more than one screen"),
                    Control::Choice {
                        table: "taskbar",
                        key: "apps",
                        options: &[("all", k!("All apps")), ("screen", k!("Only that screen's"))],
                        get: |c| match c.taskbar.apps {
                            BarApps::All => "all",
                            BarApps::Screen => "screen",
                        },
                    },
                ),
                row(
                    k!("Tray icons"),
                    k!("With more than one screen"),
                    Control::Choice {
                        table: "taskbar",
                        key: "tray",
                        options: &[("primary", k!("Main screen")), ("all", k!("Every screen"))],
                        get: |c| match c.taskbar.tray {
                            BarMonitors::Primary => "primary",
                            BarMonitors::All => "all",
                        },
                    },
                ),
                row(k!("Unread badges"), k!("Counts an app's new notifications on its icon"), toggle("taskbar", "badges", |c| c.taskbar.badges)).apart(),
                row(
                    k!("Start button"),
                    k!("The Windows logo in your accent colour, or in Windows' blue"),
                    Control::Choice {
                        table: "taskbar",
                        key: "start_logo",
                        options: &[("accent", k!("Accent colour")), ("windows", k!("Windows blue"))],
                        get: |c| if c.taskbar.start_logo == StartLogo::Windows { "windows" } else { "accent" },
                    },
                ),
                row(k!("Start on the dock"), k!("Off: the Windows key still opens Start"), toggle("taskbar", "start", |c| c.taskbar.start)),
                row(k!("Search on the dock"), k!("Opens Windows' search"), toggle("taskbar", "search", |c| c.taskbar.search)),
                row(k!("Microphone on the dock"), k!("Shows when it's muted or in use; a click opens its settings"), toggle("taskbar", "mic", |c| c.taskbar.mic)),
                row(k!("Network on the dock"), k!("Wi-Fi or cable; a click shows how fast it is"), toggle("taskbar", "network", |c| c.taskbar.network)),
                row(k!("Network speed always shown"), k!("Down and up beside the icon, every second"), toggle("taskbar", "net_speed", |c| c.taskbar.net_speed)),
                row(k!("Sound on the dock"), k!("Its level; a click opens the volume, the wheel over it turns it"), toggle("taskbar", "sound", |c| c.taskbar.sound)),
                row(k!("Keyboard language"), k!("Shown when you have more than one; a click switches"), toggle("taskbar", "language", |c| c.taskbar.language)),
                row(
                    k!("Battery opens"),
                    k!("PixelPerch's controls on the island, or Windows' quick settings"),
                    Control::Choice {
                        table: "taskbar",
                        key: "battery",
                        options: &[("island", k!("Island")), ("windows", k!("Windows"))],
                        get: |c| if c.taskbar.battery == BatteryOpens::Windows { "windows" } else { "island" },
                    },
                ),
                row(
                    k!("Quick settings button"),
                    k!("Volume, Wi-Fi and more in one click"),
                    Control::Choice {
                        table: "taskbar",
                        key: "quick",
                        options: &[("auto", k!("Desktop PCs only")), ("always", k!("Always")), ("never", k!("Never"))],
                        get: |c| match c.taskbar.quick {
                            QuickButton::Auto => "auto",
                            QuickButton::Always => "always",
                            QuickButton::Never => "never",
                        },
                    },
                ),
                row(k!("Clock on the dock"), k!("The notch already shows the time when nothing is playing"), toggle("taskbar", "clock", |c| c.taskbar.clock)),
                row(k!("Volume with the wheel"), k!("Scroll over the dock to turn the volume"), toggle("taskbar", "wheel_volume", |c| c.taskbar.wheel_volume)),
                row(k!("Show desktop"), k!("A thin strip at the end of the dock"), toggle("taskbar", "desktop", |c| c.taskbar.desktop)),
                row(k!("Line on Show desktop"), k!("Without it, the strip lights up only under the pointer"), toggle("taskbar", "desktop_line", |c| c.taskbar.desktop_line)),
                row(k!("Icon zoom"), k!("Icons grow under the pointer"), toggle("taskbar", "zoom", |c| c.taskbar.zoom)).apart(),
                row(
                    k!("Animation speed"),
                    k!("How fast the dock moves"),
                    Control::Choice {
                        table: "taskbar",
                        key: "speed",
                        options: &[("calm", k!("Calm")), ("normal", k!("Normal")), ("quick", k!("Quick"))],
                        get: |c| match c.taskbar.speed {
                            BarSpeed::Calm => "calm",
                            BarSpeed::Normal => "normal",
                            BarSpeed::Quick => "quick",
                        },
                    },
                ),
                row(k!("Size"), k!("How thick the dock is"), slider("taskbar", "height", 32.0, 72.0, 2.0, "", |c| c.taskbar.height_dip())),
                row(k!("Icon size"), k!("How large the app icons are"), slider("taskbar", "icons", 100.0, 150.0, 10.0, "%", |c| c.taskbar.icons.clamp(100.0, 150.0))),
                row(k!("Gap from edge"), k!("Space between an island dock and the screen edge"), slider("taskbar", "gap", 0.0, 24.0, 1.0, "", |c| c.taskbar.gap.clamp(0.0, 24.0))),
            ],
        },
        Page {
            title: k!("Notifications"),
            glyph: '\u{EA8F}',
            subtitle: k!("Message bubbles at the screen edge"),
            colour: Rgba(0xF2, 0x8C, 0x28, 0xFF),
            rows: vec![
                row(
                    k!("Show message bubbles"),
                    k!("A bubble slides in when a new notification arrives"),
                    toggle("notifications", "bubbles", |c| c.notifications.bubbles),
                ).apart(),
                row(
                    k!("Bubble position"),
                    k!("Which screen edge it slides out from"),
                    Control::Choice {
                        table: "notifications",
                        key: "position",
                        options: &[("top", k!("Top of the screen")), ("bottom", k!("Bottom of the screen"))],
                        get: |c| match c.notifications.position {
                            BubblePos::Top => "top",
                            BubblePos::Bottom => "bottom",
                        },
                    },
                ).apart(),
                row(
                    k!("Bubble style"),
                    k!("A full card with the message, or a compact one-line pill"),
                    Control::Choice {
                        table: "notifications",
                        key: "style",
                        options: &[("card", k!("Full card")), ("compact", k!("Compact"))],
                        get: |c| match c.notifications.style {
                            BubbleStyle::Card => "card",
                            BubbleStyle::Compact => "compact",
                        },
                    },
                ).apart(),
                row(k!("Bubble margin"), k!("Space between the bubble and the screen edge"), slider("notifications", "margin", 0.0, 32.0, 1.0, "", |c| c.notifications.margin.clamp(0.0, 32.0))).apart(),
                row(k!("Card width"), k!("Width of the full-card bubble"), slider("notifications", "card_width", 240.0, 560.0, 4.0, "", |c| c.notifications.card_width.clamp(240.0, 560.0))),
                row(k!("Card height"), k!("Height of the full-card bubble"), slider("notifications", "card_height", 52.0, 140.0, 2.0, "", |c| c.notifications.card_height.clamp(52.0, 140.0))),
                row(k!("Card corner"), k!("Corner radius of the full card"), slider("notifications", "card_radius", 0.0, 40.0, 2.0, "", |c| c.notifications.card_radius.clamp(0.0, 40.0))),
                row(k!("Card padding"), k!("Space inside the full card, around its icon and text"), slider("notifications", "card_padding", 4.0, 32.0, 1.0, "", |c| c.notifications.card_padding.clamp(4.0, 32.0))),
                row(k!("Card icon size"), k!("Size of the app icon on the full card"), slider("notifications", "card_icon", 24.0, 72.0, 2.0, "", |c| c.notifications.card_icon.clamp(24.0, 72.0))),
                row(k!("Card icon gap"), k!("Space between the app icon and the text"), slider("notifications", "card_gap", 0.0, 32.0, 1.0, "", |c| c.notifications.card_gap.clamp(0.0, 32.0))).apart(),
                row(k!("Compact width"), k!("Width of the compact one-line bubble"), slider("notifications", "compact_width", 180.0, 460.0, 4.0, "", |c| c.notifications.compact_width.clamp(180.0, 460.0))),
                row(k!("Compact height"), k!("Height of the compact one-line bubble"), slider("notifications", "compact_height", 32.0, 90.0, 2.0, "", |c| c.notifications.compact_height.clamp(32.0, 90.0))),
                row(k!("Compact corner"), k!("Corner radius of the compact bubble (half its height is a pill)"), slider("notifications", "compact_radius", 0.0, 40.0, 1.0, "", |c| c.notifications.compact_radius.clamp(0.0, 40.0))),
                row(k!("Compact padding"), k!("Space inside the compact bubble"), slider("notifications", "compact_padding", 2.0, 28.0, 1.0, "", |c| c.notifications.compact_padding.clamp(2.0, 28.0))),
                row(k!("Compact icon size"), k!("Size of the app icon on the compact bubble"), slider("notifications", "compact_icon", 16.0, 56.0, 2.0, "", |c| c.notifications.compact_icon.clamp(16.0, 56.0))),
                row(k!("Compact icon gap"), k!("Space between the app icon and the text on the compact bubble"), slider("notifications", "compact_gap", 0.0, 28.0, 1.0, "", |c| c.notifications.compact_gap.clamp(0.0, 28.0))).apart(),
                row(k!("Sound reminders"), k!("Apps that only play a sound for a new message: their sound becomes a bubble (sender and text aren't available). Skip apps that already raise Windows notifications."), Control::SoundApps).apart(),
                row(k!("Notification access"), k!("PixelPerch reads notifications from Windows"), Control::NotificationAccess).apart(),
            ],
        },
        Page { title: k!("About"), glyph: '\u{E946}', subtitle: k!("Where settings are kept, and the version"), colour: Rgba(0xA0, 0x71, 0x4F, 0xFF), rows: vec![row(k!("Data folder"), k!("Settings are kept here"), Control::DataFolder)] },
    ]
}

/// The slider value under `frac` (0..=1 along the track), snapped to `step`.
pub fn slider_value(frac: f32, min: f32, max: f32, step: f32) -> f32 {
    let v = min + frac.clamp(0.0, 1.0) * (max - min);
    ((v - min) / step).round() * step + min
}

/// A slider value as TOML: whole numbers without a decimal point where the
/// config field is an integer.
pub fn slider_toml(v: f32, step: f32) -> String {
    if step >= 1.0 && v.fract() == 0.0 { format!("{}", v as i64) } else { format!("{v:.1}") }
}

/// The choices of `general.language`: its value and what the chip says,
/// following Windows first. Each language's name is in its own words.
pub fn languages() -> Vec<(&'static str, &'static str)> {
    std::iter::once((crate::i18n::SYSTEM, k!("Same as Windows"))).chain(Lang::ALL.into_iter().map(|l| (l.code(), l.native_name()))).collect()
}

/// Which of `languages` is chosen: an unknown value follows Windows.
pub fn chosen_language(value: &str) -> &'static str {
    Lang::from_code(value).map_or(crate::i18n::SYSTEM, Lang::code)
}

