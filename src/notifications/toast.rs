//! New-notification bubble: a small card that slides in from the top or the
//! bottom edge of the main screen and leaves after a few seconds.
//!
//! It replaces the island popups of the full build: Windows notifications are
//! read by `notifications::listener`, new ones are picked out here and shown
//! one after another. Where it slides from is `notifications.position` in
//! config.toml (`top` or `bottom`), switching it off is `notifications.bubbles`.
//!
//! Its colours follow the dock's own theme (`cfg.active_theme()`), its icon is
//! the app's own picture (`ui::app_icons`, a bell tile until it is read), and
//! several messages from one app carry a count badge on that icon.

use std::cell::{Cell, RefCell};
use std::collections::{HashSet, VecDeque};
use std::ffi::c_void;
use std::time::Instant;

use windows::Foundation::Numerics::Vector2;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{CompositionDrawingSurface, CompositionStretch, SpriteVisual};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetSystemMetrics, HWND_TOPMOST, KillTimer, RegisterClassExW, SM_CXSCREEN, SM_CYSCREEN,
    SPI_GETWORKAREA, SWP_NOACTIVATE, SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    SetTimer, SetWindowPos, ShowWindow, SystemParametersInfoW, WM_NCDESTROY, WM_TIMER, WNDCLASSEXW, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{HSTRING, Interface, PCWSTR, Result, w};

use crate::config::{Backdrop, BubblePos, Config, Rgba, Theme};
use crate::i18n::tr;
use crate::layout::RectF;
use crate::notifications::store::{NotifItem, is_muted};
use crate::notifications::windows_settings::{self, Allowed};
use crate::render::device::RenderDevice;
use crate::ui::painter::{Align, Painter, TextCache, TextStyle, draw_on};

const CLASS: PCWSTR = w!("PixelPerchToast");
const W_DIP: f32 = 380.0;
const H_DIP: f32 = 76.0;
const EDGE_DIP: f32 = 10.0;
const SLIDE_MS: u64 = 220;
const SHOW_MS: u64 = 4500;
const FRAME_MS: u32 = 15;
const TIMER: usize = 1;
const GLYPH_BELL: char = '\u{EA8F}';
/// The dock's unread badge colour, for the count on the icon.
const BADGE: Rgba = Rgba(0xE5, 0x39, 0x4B, 0xFF);

thread_local! {
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
    /// Notification ids already seen, so only new ones pop up.
    static SEEN: RefCell<HashSet<u32>> = RefCell::new(HashSet::new());
    /// False until the first list arrived (what was already there at start
    /// isn't news, as in the full build).
    static PRIMED: Cell<bool> = const { Cell::new(false) };
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    In,
    Stay,
    Out,
}

/// The dock's active theme, reduced to what the bubble paints with.
#[derive(Clone, Copy)]
struct Style {
    tint: Rgba,
    text: Rgba,
    subtext: Rgba,
    accent: Rgba,
    /// Windows' transparency is on and the theme is glass: a see-through tint.
    glass: bool,
    /// Glass theme with Windows' transparency off: a dense tint, no blur.
    dense: bool,
}

fn style_of(cfg: &Config) -> Style {
    let t = cfg.active_theme();
    let glass_theme = matches!(t.backdrop, Backdrop::Glass);
    let see_through = glass_theme && crate::render::transparency_enabled();
    Style { tint: t.tint, text: t.text, subtext: t.subtext, accent: t.accent, glass: see_through, dense: glass_theme && !see_through }
}

impl Style {
    /// The card's fill: the dock's tint, kept readable (never more see-through
    /// than about 75%).
    fn fill(&self) -> Rgba {
        if self.glass {
            Rgba(self.tint.0, self.tint.1, self.tint.2, self.tint.3.max(0xC0))
        } else if self.dense {
            let c = crate::render::glass_tint(self.tint, false);
            Rgba(c.0, c.1, c.2, c.3)
        } else {
            Rgba(self.tint.0, self.tint.1, self.tint.2, 0xFF)
        }
    }

    fn outline(&self) -> Rgba {
        Rgba(self.text.0, self.text.1, self.text.2, 0x26)
    }
}

struct Now {
    item: NotifItem,
    phase: Phase,
    at: Instant,
    style: Style,
}

struct Ui {
    hwnd: HWND,
    dev: RenderDevice,
    _target: DesktopWindowTarget,
    content: SpriteVisual,
    surface: CompositionDrawingSurface,
    text: TextCache,
    scale: f32,
    pos: BubblePos,
    now: Option<Now>,
    queue: VecDeque<(NotifItem, BubblePos, Style)>,
}

/// Creates the (hidden) bubble window. Call once on the UI thread, with a
/// `RenderDevice` and a DispatcherQueue running.
pub fn init(dev: &RenderDevice) {
    if UI.with(|u| u.borrow().is_some()) {
        return;
    }
    if let Err(e) = create(dev) {
        crate::log::debug(&format!("toast: {e}"));
    }
}

fn create(dev: &RenderDevice) -> Result<()> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_NOREDIRECTIONBITMAP,
            CLASS,
            &HSTRING::from("PixelPerch"),
            WS_POPUP,
            0,
            0,
            10,
            10,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        let scale = GetDpiForWindow(hwnd) as f32 / 96.0;
        let interop: ICompositorDesktopInterop = dev.compositor.cast()?;
        let target = interop.CreateDesktopWindowTarget(hwnd, false)?;
        let root = dev.compositor.CreateContainerVisual()?;
        root.SetRelativeSizeAdjustment(Vector2 { x: 1.0, y: 1.0 })?;
        target.SetRoot(&root)?;
        let content = dev.compositor.CreateSpriteVisual()?;
        root.Children()?.InsertAtTop(&content)?;
        let w = (W_DIP * scale).round();
        let h = (H_DIP * scale).round();
        let surface = dev.create_surface(w, h)?;
        // The window is the surface's size (in physical pixels).
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, w as i32, h as i32, SWP_NOACTIVATE);
        let brush = dev.compositor.CreateSurfaceBrushWithSurface(&surface)?;
        brush.SetStretch(CompositionStretch::None)?;
        brush.SetHorizontalAlignmentRatio(0.0)?;
        brush.SetVerticalAlignmentRatio(0.0)?;
        content.SetBrush(&brush)?;
        content.SetSize(Vector2 { x: w, y: h })?;
        let ui = Ui {
            hwnd,
            dev: dev.clone(),
            _target: target,
            content,
            surface,
            text: TextCache::default(),
            scale,
            pos: BubblePos::Top,
            now: None,
            queue: VecDeque::new(),
        };
        UI.with(|u| *u.borrow_mut() = Some(ui));
    }
    Ok(())
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => {
            UI.with(|u| {
                let mut slot = u.borrow_mut();
                if let Some(ui) = slot.as_mut()
                    && ui.hwnd == hwnd
                {
                    ui.tick();
                }
            });
            LRESULT(0)
        }
        WM_NCDESTROY => {
            UI.with(|u| *u.borrow_mut() = None);
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

impl Ui {
    /// Where the bubble sits when fully shown: centred in the main screen's
    /// work area, `EDGE_DIP` from its top or bottom edge.
    fn shown_origin(&self) -> (i32, i32) {
        let work = work_area();
        let w = (W_DIP * self.scale).round() as i32;
        let h = (H_DIP * self.scale).round() as i32;
        let x = work.left + (work.right - work.left - w) / 2;
        let gap = (EDGE_DIP * self.scale).round() as i32;
        let y = match self.pos {
            BubblePos::Top => work.top + gap,
            BubblePos::Bottom => work.bottom - h - gap,
        };
        (x, y)
    }

    /// Moves the window; `slide` is 0 (just off screen) to 1 (fully shown).
    fn place(&self, slide: f32) {
        let (x, y) = self.shown_origin();
        let len = (H_DIP * self.scale).round() as i32 + (EDGE_DIP * self.scale).round() as i32 + 12;
        let off = ((1.0 - slide).clamp(0.0, 1.0) * len as f32).round() as i32;
        let y = match self.pos {
            BubblePos::Top => y - off,
            BubblePos::Bottom => y + off,
        };
        unsafe {
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }

    /// How many messages from `item`'s app it stands for: itself plus those
    /// still queued.
    fn badge_of(&self, item: &NotifItem) -> usize {
        1 + self.queue.iter().filter(|(i, _, _)| i.app == item.app).count()
    }

    fn paint(&self, item: &NotifItem, style: &Style, badge: usize) {
        let theme = Theme { tint: style.tint, text: style.text, subtext: style.subtext, accent: style.accent, ..Theme::default() };
        let r = RectF { x: 0.0, y: 0.0, w: W_DIP, h: H_DIP };
        let res = draw_on(&self.surface, &self.dev.dwrite, &self.text, &theme, self.scale, |p| {
            draw_card(p, r, item, style, badge);
        });
        if let Err(e) = res {
            crate::log::debug(&format!("toast draw failed: {e}"));
        }
    }

    fn start(&mut self, item: NotifItem, pos: BubblePos, style: Style) {
        self.pos = pos;
        let badge = self.badge_of(&item);
        self.paint(&item, &style, badge);
        self.place(0.0);
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            SetTimer(Some(self.hwnd), TIMER, FRAME_MS, None);
        }
        self.now = Some(Now { item, phase: Phase::In, at: Instant::now(), style });
    }

    fn tick(&mut self) {
        let Some(now) = self.now.as_mut() else { return };
        let el = now.at.elapsed().as_millis() as u64;
        let slide = match now.phase {
            Phase::In => {
                if el >= SLIDE_MS {
                    now.phase = Phase::Stay;
                    now.at = Instant::now();
                    1.0
                } else {
                    ease(el as f32 / SLIDE_MS as f32)
                }
            }
            Phase::Stay => {
                if el >= SHOW_MS {
                    now.phase = Phase::Out;
                    now.at = Instant::now();
                }
                1.0
            }
            Phase::Out => {
                if el >= SLIDE_MS {
                    self.finish();
                    return;
                }
                1.0 - ease(el as f32 / SLIDE_MS as f32)
            }
        };
        self.place(slide);
    }

    fn finish(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER);
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        self.now = None;
        if let Some((item, pos, style)) = self.queue.pop_front() {
            self.start(item, pos, style);
        }
    }
}

/// Ease-out cubic: fast first, soft landing.
fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t) * (1.0 - t) * (1.0 - t)
}

/// The main screen's work area (physical pixels): the part Windows leaves to
/// apps, so a bottom bubble sits above the dock or Windows' taskbar.
fn work_area() -> RECT {
    let mut r = RECT::default();
    unsafe {
        let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut r as *mut _ as *mut c_void), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    }
    if r.right <= r.left || r.bottom <= r.top {
        unsafe {
            RECT { left: 0, top: 0, right: GetSystemMetrics(SM_CXSCREEN), bottom: GetSystemMetrics(SM_CYSCREEN) }
        }
    } else {
        r
    }
}

fn draw_card(p: &mut Painter, r: RectF, item: &NotifItem, style: &Style, badge: usize) {
    // The dock's own colours: its glass tint, its text and accent colours.
    p.round_rect(r, 16.0, style.fill());
    p.sheen(r, 16.0, style.text, 0x12);
    p.round_rect_stroke(r, 16.0, 1.0, style.outline());

    // The app's own picture, or a bell tile until it is read (or if it has none).
    let tile = RectF { x: 14.0, y: (H_DIP - 44.0) / 2.0, w: 44.0, h: 44.0 };
    match crate::ui::app_icons::get(&item.aumid) {
        Some(bmp) => p.image(&bmp, tile, 12.0),
        None => {
            p.round_rect(tile, 12.0, Rgba(style.accent.0, style.accent.1, style.accent.2, 0x33));
            p.icon(GLYPH_BELL, tile, 20.0, style.accent);
        }
    }
    // Several messages from the same app: a count badge on the icon, in the
    // dock's unread-badge red.
    if badge > 1 {
        let word = if badge > 9 { "9+".to_string() } else { badge.to_string() };
        let st = TextStyle { size: 10.0, weight: 700, color: Rgba(0xFF, 0xFF, 0xFF, 0xFF), align: Align::Center, ..TextStyle::default() };
        let w = (p.text_width(&word, &st).ceil() + 10.0).max(17.0);
        let b = RectF { x: tile.x + tile.w - w / 2.0 - 3.0, y: tile.y - 5.0, w, h: 17.0 };
        p.round_rect(b, 8.5, BADGE);
        p.text(&word, b, &st);
    }

    let x = tile.x + tile.w + 12.0;
    let w = W_DIP - x - 14.0;
    let app = if item.app.trim().is_empty() { tr("Notification") } else { item.app.trim() };
    let title = TextStyle { size: 13.0, weight: 600, color: style.text, ..TextStyle::default() };
    p.text(app, RectF { x, y: 13.0, w, h: 20.0 }, &title);
    let first = item.body.lines().next().unwrap_or("").trim();
    let head = item.title.trim();
    let line = match (head.is_empty(), first.is_empty()) {
        (false, false) => format!("{head} — {first}"),
        (false, true) => head.to_string(),
        (true, false) => first.to_string(),
        _ => String::new(),
    };
    if !line.is_empty() {
        let sub = TextStyle { size: 12.5, color: style.subtext, ..TextStyle::default() };
        p.text(&line, RectF { x, y: 35.0, w, h: 18.0 }, &sub);
    }
}

/// Shows `item` now, or queues it behind what is showing.
fn push(item: NotifItem, pos: BubblePos, style: Style) {
    UI.with(|u| {
        let mut slot = u.borrow_mut();
        let Some(ui) = slot.as_mut() else { return };
        if ui.now.is_none() && ui.queue.is_empty() {
            ui.start(item, pos, style);
            return;
        }
        let same = ui.now.as_ref().is_some_and(|n| n.item.app == item.app);
        ui.queue.push_back((item, pos, style));
        if same {
            // Another message from the same app: refresh the count badge.
            let Some((it, st)) = ui.now.as_ref().map(|n| (n.item.clone(), n.style)) else { return };
            let badge = ui.badge_of(&it);
            ui.paint(&it, &st, badge);
        }
    });
}

/// The app's picture was just read: repaint the bubble if it is showing one
/// of that app's messages.
pub fn icon_ready(aumid: &str) {
    UI.with(|u| {
        let mut slot = u.borrow_mut();
        let Some(ui) = slot.as_mut() else { return };
        let Some((it, st)) = ui.now.as_ref().and_then(|n| (n.item.aumid == aumid).then(|| (n.item.clone(), n.style))) else { return };
        let badge = ui.badge_of(&it);
        ui.paint(&it, &st, badge);
    });
}

/// New notifications out of every one Windows holds: not seen before, not
/// muted, and allowed to pop up by Windows' own settings.
pub fn on_notifications(items: &[NotifItem], cfg: &Config) {
    let primed = PRIMED.get();
    crate::notifications::debug_note(&format!(
        "on_notifications: primed={primed} enabled={} bubbles={} items={}",
        cfg.notifications.enabled, cfg.notifications.bubbles, items.len()
    ));
    for i in items {
        crate::notifications::debug_note(&format!("  item id={} at={} app={:?} aumid={:?} title={:?} body={:?}", i.id, i.at_ms, i.app, i.aumid, i.title, i.body));
    }
    let fresh: Vec<NotifItem> = SEEN.with(|seen| {
        let seen = seen.borrow();
        if !primed || !cfg.notifications.enabled || !cfg.notifications.bubbles {
            Vec::new()
        } else {
            items
                .iter()
                .filter_map(|i| {
                    if seen.contains(&i.id) {
                        return None;
                    }
                    if is_muted(&i.app, &cfg.notifications.muted_apps) {
                        crate::notifications::debug_note(&format!("  blocked muted: id={} app={:?}", i.id, i.app));
                        return None;
                    }
                    let allowed = windows_settings::for_app(&i.aumid);
                    if allowed == Allowed::Nothing {
                        crate::notifications::debug_note(&format!("  blocked windows-off: id={} app={:?} aumid={:?}", i.id, i.app, i.aumid));
                        return None;
                    }
                    if !windows_settings::pops(allowed, cfg.notifications.without_banners) {
                        crate::notifications::debug_note(&format!("  blocked banner-off: id={} app={:?} aumid={:?} allowed={allowed:?}", i.id, i.app, i.aumid));
                        return None;
                    }
                    Some(i.clone())
                })
                .collect()
        }
    });
    crate::notifications::debug_note(&format!("  fresh={}", fresh.len()));
    SEEN.with(|s| *s.borrow_mut() = items.iter().map(|i| i.id).collect());
    PRIMED.set(true);
    let pos = cfg.notifications.position;
    let style = style_of(cfg);
    for it in fresh {
        push(it, pos, style);
    }
}

/// Releases the bubble window and its compositor objects while the UI
/// thread's dispatcher queue is still alive (called before the app exits).
pub fn shutdown() {
    let taken = UI.with(|u| u.borrow_mut().take());
    if let Some(ui) = taken {
        unsafe {
            let _ = KillTimer(Some(ui.hwnd), TIMER);
            let _ = DestroyWindow(ui.hwnd);
        }
    }
}

/// A tray-icon balloon (e.g. WeChat's new-message notice) as a bubble:
/// the app's own name and icon, with the balloon's heading and text.
pub fn balloon(exe: &str, app_hint: &str, title: &str, body: &str, cfg: &Config) {
    let on = cfg.notifications.enabled && cfg.notifications.bubbles;
    crate::notifications::debug_note(&format!("toast::balloon on={on} exe={exe:?} app_hint={app_hint:?} title={title:?} body={body:?}"));
    if !on {
        return;
    }
    let file = std::path::Path::new(exe).file_stem().and_then(|s| s.to_str()).unwrap_or("");
    // The tray tooltip is the name people know (微信, not "Weixin"); some
    // apps put a status after a dash there.
    let hint = app_hint.split(" - ").next().unwrap_or("").trim();
    let app = if !hint.is_empty() {
        hint.to_string()
    } else {
        crate::taskmgr::sys::file_description(exe)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| file.to_string())
    };
    if is_muted(&app, &cfg.notifications.muted_apps) || is_muted(file, &cfg.notifications.muted_apps) {
        return;
    }
    // WeChat-style balloons repeat the app name as their heading; don't
    // print it twice.
    let head = title.trim();
    let head = if head.eq_ignore_ascii_case(&app) || head.eq_ignore_ascii_case(file) { "" } else { head };
    let body = body.trim();
    if head.is_empty() && body.is_empty() {
        return;
    }
    let item = NotifItem { id: 0, aumid: exe.to_string(), app, title: head.to_string(), body: body.to_string(), at_ms: 0 };
    push(item, cfg.notifications.position, style_of(cfg));
}

/// WeChat's message sound, turned into a bubble: WeChat never pops anything
/// up for a new message in the background, so its sound is the only cue.
/// WeChat doesn't tell Windows who wrote or what was said, so the bubble
/// shows WeChat's own icon and name with "New message".
pub fn wechat_ping(exe: &str, cfg: &Config) {
    let on = cfg.notifications.enabled && cfg.notifications.bubbles;
    crate::notifications::debug_note(&format!("toast::wechat_ping on={on} exe={exe:?}"));
    if !on {
        return;
    }
    let app = tr("WeChat");
    if is_muted(app, &cfg.notifications.muted_apps) || is_muted("Weixin", &cfg.notifications.muted_apps) {
        return;
    }
    let item = NotifItem { id: 0, aumid: exe.to_string(), app: app.to_string(), title: String::new(), body: tr("New message").to_string(), at_ms: 0 };
    push(item, cfg.notifications.position, style_of(cfg));
}

/// Three made-up notifications (`--test-notify`), to see the bubble, the
/// queue and the count badge without waiting for an app to send something.
pub fn demo(cfg: &Config) {
    let style = style_of(cfg);
    let pos = cfg.notifications.position;
    for (title, body) in [("张三", "晚上一起吃饭吗？"), ("李四", "文件收到啦"), ("项目群", "明天 10 点开会")] {
        let item = NotifItem { id: 0, aumid: String::new(), app: "微信".into(), title: title.into(), body: body.into(), at_ms: 0 };
        push(item, pos, style);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: u32, app: &str) -> NotifItem {
        NotifItem { id, aumid: String::new(), app: app.into(), title: "t".into(), body: "b".into(), at_ms: 0 }
    }

    #[test]
    fn the_first_list_primes_and_seen_tracks_the_current_ids() {
        PRIMED.set(false);
        SEEN.with(|s| s.borrow_mut().clear());
        let cfg = Config::default();
        on_notifications(&[item(1, "A")], &cfg);
        assert!(PRIMED.get());
        assert!(SEEN.with(|s| s.borrow().contains(&1)));
        on_notifications(&[item(2, "A")], &cfg);
        let seen: HashSet<u32> = SEEN.with(|s| s.borrow().clone());
        assert!(seen.contains(&2) && !seen.contains(&1));
    }
}
