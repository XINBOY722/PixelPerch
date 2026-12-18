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
use windows::UI::Composition::{CompositionDrawingSurface, CompositionStretch, CompositionSurfaceBrush, SpriteVisual};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetSystemMetrics, HWND_TOPMOST, KillTimer, RegisterClassExW, SM_CXSCREEN, SM_CYSCREEN,
    SPI_GETWORKAREA, SWP_NOACTIVATE, SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    SetTimer, SetWindowPos, ShowWindow, SystemParametersInfoW, WM_LBUTTONUP, WM_NCDESTROY, WM_TIMER, WNDCLASSEXW, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{HSTRING, Interface, PCWSTR, Result, w};

use crate::config::{Backdrop, BubblePos, BubbleStyle, Config, Rgba, Theme};
use crate::events::{AppEvent, EventSender};
use crate::i18n::tr;
use crate::layout::RectF;
use crate::notifications::store::{NotifItem, is_muted};
use crate::notifications::windows_settings::{self, Allowed};
use crate::render::device::RenderDevice;
use crate::ui::painter::{Align, Painter, TextCache, TextStyle, draw_on};

const CLASS: PCWSTR = w!("PixelPerchToast");
const SLIDE_MS: u64 = 220;
const SHOW_MS: u64 = 4500;
const FRAME_MS: u32 = 15;
const TIMER: usize = 1;
const GLYPH_BELL: char = '\u{EA8F}';
/// The dock's unread badge colour, for the count on the icon.
const BADGE: Rgba = Rgba(0xE5, 0x39, 0x4B, 0xFF);

thread_local! {
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
    /// Where a click on the bubble goes (to bring its app forward).
    static TX: RefCell<Option<EventSender>> = const { RefCell::new(None) };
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
    /// The compact one-line pill instead of the full card.
    compact: bool,
    /// Distance from the screen edge (DIPs).
    margin: f32,
    /// The style's box (DIPs) and its inner measures (DIPs).
    width: f32,
    height: f32,
    radius: f32,
    padding: f32,
    icon: f32,
    gap: f32,
}

fn style_of(cfg: &Config) -> Style {
    let t = cfg.active_theme();
    let glass_theme = matches!(t.backdrop, Backdrop::Glass);
    let see_through = glass_theme && crate::render::transparency_enabled();
    let n = &cfg.notifications;
    let compact = n.style == BubbleStyle::Compact;
    let (width, height, radius, padding, icon, gap) = if compact {
        (
            n.compact_width.clamp(180.0, 460.0),
            n.compact_height.clamp(32.0, 90.0),
            n.compact_radius.clamp(0.0, 40.0),
            n.compact_padding.clamp(2.0, 28.0),
            n.compact_icon.clamp(16.0, 56.0),
            n.compact_gap.clamp(0.0, 28.0),
        )
    } else {
        (
            n.card_width.clamp(240.0, 560.0),
            n.card_height.clamp(52.0, 140.0),
            n.card_radius.clamp(0.0, 40.0),
            n.card_padding.clamp(4.0, 32.0),
            n.card_icon.clamp(24.0, 72.0),
            n.card_gap.clamp(0.0, 32.0),
        )
    };
    // The icon never outgrows the box.
    let icon = icon.min((height - 8.0).max(16.0));
    Style {
        tint: t.tint,
        text: t.text,
        subtext: t.subtext,
        accent: t.accent,
        glass: see_through,
        dense: glass_theme && !see_through,
        compact,
        margin: n.margin.clamp(0.0, 32.0),
        width,
        height,
        radius: radius.min(height / 2.0),
        padding,
        icon,
        gap,
    }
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
    /// How many messages this bubble stands for (the count badge). Messages
    /// from one app arriving in a burst are merged here rather than queued as
    /// separate bubbles — otherwise each would slide out again in turn.
    count: usize,
}

/// One drawable surface and its brush; `w`/`h` are physical pixels.
struct Paint {
    surface: CompositionDrawingSurface,
    brush: CompositionSurfaceBrush,
    w: i32,
    h: i32,
}

struct Ui {
    hwnd: HWND,
    dev: RenderDevice,
    _target: DesktopWindowTarget,
    content: SpriteVisual,
    /// The two styles' surfaces, made when first needed (and again when a
    /// size changed in Settings).
    card: Option<Paint>,
    compact: Option<Paint>,
    /// The current box (DIPs): the style's width and height, and its edge
    /// margin.
    w_dip: f32,
    h_dip: f32,
    margin: f32,
    text: TextCache,
    scale: f32,
    pos: BubblePos,
    now: Option<Now>,
    /// Waiting bubbles: (message, edge, style, count). One entry per app — a
    /// burst of messages from the same app bumps `count` instead of adding a
    /// new entry, so it can't slide out several times.
    queue: VecDeque<(NotifItem, BubblePos, Style, usize)>,
}

/// Creates the (hidden) bubble window. Call once on the UI thread, with a
/// `RenderDevice` and a DispatcherQueue running.
pub fn init(dev: &RenderDevice, tx: EventSender) {
    if UI.with(|u| u.borrow().is_some()) {
        return;
    }
    TX.with(|t| *t.borrow_mut() = Some(tx));
    if let Err(e) = create(dev) {
        crate::log::debug(&format!("toast: {e}"));
    }
}

fn layer(dev: &RenderDevice, w: i32, h: i32) -> Result<Paint> {
    let surface = dev.create_surface(w as f32, h as f32)?;
    let brush = dev.compositor.CreateSurfaceBrushWithSurface(&surface)?;
    brush.SetStretch(CompositionStretch::None)?;
    brush.SetHorizontalAlignmentRatio(0.0)?;
    brush.SetVerticalAlignmentRatio(0.0)?;
    Ok(Paint { surface, brush, w, h })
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
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP,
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
        let ui = Ui {
            hwnd,
            dev: dev.clone(),
            _target: target,
            content,
            card: None,
            compact: None,
            w_dip: 0.0,
            h_dip: 0.0,
            margin: 10.0,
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
        WM_LBUTTONUP => {
            UI.with(|u| {
                let mut slot = u.borrow_mut();
                if let Some(ui) = slot.as_mut()
                    && ui.hwnd == hwnd
                {
                    ui.clicked();
                }
            });
            LRESULT(0)
        }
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
        let w = (self.w_dip * self.scale).round() as i32;
        let h = (self.h_dip * self.scale).round() as i32;
        let x = work.left + (work.right - work.left - w) / 2;
        let gap = (self.margin * self.scale).round() as i32;
        let y = match self.pos {
            BubblePos::Top => work.top + gap,
            BubblePos::Bottom => work.bottom - h - gap,
        };
        (x, y)
    }

    /// Moves the window; `slide` is 0 (just off screen) to 1 (fully shown).
    fn place(&self, slide: f32) {
        let (x, y) = self.shown_origin();
        let len = (self.h_dip * self.scale).round() as i32 + (self.margin * self.scale).round() as i32 + 12;
        let off = ((1.0 - slide).clamp(0.0, 1.0) * len as f32).round() as i32;
        let y = match self.pos {
            BubblePos::Top => y - off,
            BubblePos::Bottom => y + off,
        };
        unsafe {
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }

    /// A click on the bubble: brings its app forward and puts the bubble away.
    fn clicked(&mut self) {
        if let Some(now) = self.now.as_ref() {
            let aumid = now.item.aumid.clone();
            TX.with(|t| {
                if let Some(tx) = t.borrow().as_ref() {
                    let _ = tx.send(AppEvent::OpenApp { aumid });
                }
            });
        }
        self.finish();
    }

    fn paint(&self, item: &NotifItem, style: &Style, badge: usize) {
        let theme = Theme { tint: style.tint, text: style.text, subtext: style.subtext, accent: style.accent, ..Theme::default() };
        let layer = if style.compact { self.compact.as_ref() } else { self.card.as_ref() };
        let Some(layer) = layer else { return };
        let r = RectF { x: 0.0, y: 0.0, w: style.width, h: style.height };
        let res = draw_on(&layer.surface, &self.dev.dwrite, &self.text, &theme, self.scale, |p| {
            draw_card(p, r, item, style, badge);
        });
        if let Err(e) = res {
            crate::log::debug(&format!("toast draw failed: {e}"));
        }
    }

    /// Makes (or remakes, after a size changed in Settings) the surface for
    /// `style`'s box and points the window and its content at it.
    fn ready_layer(&mut self, style: &Style) -> bool {
        let w = (style.width * self.scale).round() as i32;
        let h = (style.height * self.scale).round() as i32;
        let slot = if style.compact { &self.compact } else { &self.card };
        if !slot.as_ref().is_some_and(|p| p.w == w && p.h == h) {
            match layer(&self.dev, w, h) {
                Ok(p) => {
                    if style.compact {
                        self.compact = Some(p);
                    } else {
                        self.card = Some(p);
                    }
                }
                Err(e) => {
                    crate::log::debug(&format!("toast surface failed: {e}"));
                    return false;
                }
            }
        }
        let brush = if style.compact { self.compact.as_ref() } else { self.card.as_ref() }.map(|p| p.brush.clone());
        let Some(brush) = brush else { return false };
        let _ = self.content.SetBrush(&brush);
        let _ = self.content.SetSize(Vector2 { x: w as f32, y: h as f32 });
        unsafe {
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, w, h, SWP_NOACTIVATE);
        }
        true
    }

    fn start(&mut self, item: NotifItem, pos: BubblePos, style: Style, count: usize) {
        self.pos = pos;
        self.w_dip = style.width;
        self.h_dip = style.height;
        self.margin = style.margin;
        if !self.ready_layer(&style) {
            // Couldn't make a surface: skip this one and try the next.
            self.now = None;
            if let Some((item, pos, style, _)) = self.queue.pop_front() {
                self.start(item, pos, style, 1);
            }
            return;
        }
        self.paint(&item, &style, count);
        self.place(0.0);
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            SetTimer(Some(self.hwnd), TIMER, FRAME_MS, None);
        }
        self.now = Some(Now { item, phase: Phase::In, at: Instant::now(), style, count });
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
        if let Some((item, pos, style, count)) = self.queue.pop_front() {
            self.start(item, pos, style, count);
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

/// The app's own picture in `tile`, or a bell tile until it is read (or if
/// the app has none).
fn app_icon(p: &mut Painter, tile: RectF, item: &NotifItem, style: &Style, corner: f32, bell: f32) {
    match crate::ui::app_icons::get(&item.aumid) {
        Some(bmp) => p.image(&bmp, tile, corner),
        None => {
            p.round_rect(tile, corner, Rgba(style.accent.0, style.accent.1, style.accent.2, 0x33));
            p.icon(GLYPH_BELL, tile, bell, style.accent);
        }
    }
}

/// The (app, line) a bubble shows: the app name and its combined title/body.
fn texts(item: &NotifItem) -> (&str, String) {
    let app = if item.app.trim().is_empty() { tr("Notification") } else { item.app.trim() };
    let first = item.body.lines().next().unwrap_or("").trim();
    let head = item.title.trim();
    let line = match (head.is_empty(), first.is_empty()) {
        (false, false) => format!("{head} — {first}"),
        (false, true) => head.to_string(),
        (true, false) => first.to_string(),
        _ => String::new(),
    };
    (app, line)
}

fn draw_card(p: &mut Painter, r: RectF, item: &NotifItem, style: &Style, badge: usize) {
    // The dock's own colours and the style's own measures.
    let radius = style.radius.min(r.h / 2.0);
    p.round_rect(r, radius, style.fill());
    p.sheen(r, radius, style.text, 0x12);
    p.round_rect_stroke(r, radius, 1.0, style.outline());
    let (app, line) = texts(item);
    let pad = style.padding.min((r.w - 24.0).max(0.0) / 2.0);
    let icon = style.icon.min((r.h - 8.0).max(16.0)).min((r.w - 2.0 * pad).max(16.0));
    let gap = style.gap;

    let tile = RectF { x: pad, y: (r.h - icon) / 2.0, w: icon, h: icon };
    if style.compact {
        // One line: icon, then "app · message".
        app_icon(p, tile, item, style, icon * 0.28, icon * 0.46);
        if badge > 1 {
            let word = if badge > 9 { "9+".to_string() } else { badge.to_string() };
            let bh = (icon * 0.58).clamp(14.0, 22.0);
            let st = TextStyle { size: bh * 0.6, weight: 700, color: Rgba(0xFF, 0xFF, 0xFF, 0xFF), align: Align::Center, ..TextStyle::default() };
            let w = (p.text_width(&word, &st).ceil() + bh * 0.55).max(bh);
            let b = RectF { x: tile.x + tile.w - w / 2.0 - icon * 0.07, y: tile.y - bh * 0.28, w, h: bh };
            p.round_rect(b, bh / 2.0, BADGE);
            p.text(&word, b, &st);
        }
        let text = if line.is_empty() { app.to_string() } else { format!("{app} · {line}") };
        let x = tile.x + tile.w + gap;
        let w = (r.w - x - pad).max(0.0);
        if w > 0.0 {
            let st = TextStyle { size: 13.0, weight: 500, color: style.text, ..TextStyle::default() };
            p.text(&text, RectF { x, y: (r.h - 18.0) / 2.0, w, h: 18.0 }, &st);
        }
        return;
    }

    app_icon(p, tile, item, style, icon * 0.28, icon * 0.46);
    // Several messages from the same app: a count badge on the icon, in the
    // dock's unread-badge red.
    if badge > 1 {
        let word = if badge > 9 { "9+".to_string() } else { badge.to_string() };
        let bh = (icon * 0.39).clamp(14.0, 24.0);
        let st = TextStyle { size: bh * 0.6, weight: 700, color: Rgba(0xFF, 0xFF, 0xFF, 0xFF), align: Align::Center, ..TextStyle::default() };
        let w = (p.text_width(&word, &st).ceil() + bh * 0.55).max(bh);
        let b = RectF { x: tile.x + tile.w - w / 2.0 - icon * 0.07, y: tile.y - bh * 0.28, w, h: bh };
        p.round_rect(b, bh / 2.0, BADGE);
        p.text(&word, b, &st);
    }

    let x = tile.x + tile.w + gap;
    let w = (r.w - x - pad).max(0.0);
    if w <= 0.0 {
        return;
    }
    let title = TextStyle { size: 13.0, weight: 600, color: style.text, ..TextStyle::default() };
    let top = pad.min((r.h - 36.0).max(0.0) * 0.5);
    p.text(app, RectF { x, y: top, w, h: 20.0 }, &title);
    if !line.is_empty() {
        let sub = TextStyle { size: 12.5, color: style.subtext, ..TextStyle::default() };
        p.text(&line, RectF { x, y: top + 22.0, w, h: 18.0 }, &sub);
    }
}

/// Shows `item` now, or queues it behind what is showing. Messages from one
/// app arriving in a burst are merged into a single bubble with a count
/// badge: the first is shown, the rest bump the count (on screen or in the
/// queue), none of them become a second bubble that slides out on its own.
fn push(item: NotifItem, pos: BubblePos, style: Style) {
    UI.with(|u| {
        let mut slot = u.borrow_mut();
        let Some(ui) = slot.as_mut() else { return };

        // Same app as the bubble on screen: just grow its count in place.
        let same_now = ui.now.as_ref().is_some_and(|n| n.item.app == item.app);
        if same_now {
            let now = ui.now.as_mut().unwrap();
            now.count += 1;
            let (it, st, badge) = (now.item.clone(), now.style, now.count);
            ui.paint(&it, &st, badge);
            return;
        }

        // Same app already waiting: grow that entry's count, don't add one.
        if let Some(q) = ui.queue.iter_mut().find(|(i, _, _, _)| i.app == item.app) {
            q.3 += 1;
            return;
        }

        if ui.now.is_none() && ui.queue.is_empty() {
            ui.start(item, pos, style, 1);
            return;
        }
        ui.queue.push_back((item, pos, style, 1));
    });
}

/// The app's picture was just read: repaint the bubble if it is showing one
/// of that app's messages.
pub fn icon_ready(aumid: &str) {
    UI.with(|u| {
        let mut slot = u.borrow_mut();
        let Some(ui) = slot.as_mut() else { return };
        let Some((it, st, badge)) = ui.now.as_ref().and_then(|n| (n.item.aumid == aumid).then(|| (n.item.clone(), n.style, n.count))) else { return };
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
                    // A notification with no identity and no text is a ghost
                    // (e.g. a stale test toast whose app no longer exists):
                    // it would only show a blank card with no icon.
                    if i.app.trim().is_empty() && i.aumid.trim().is_empty()
                        && i.title.trim().is_empty() && i.body.trim().is_empty()
                    {
                        crate::notifications::debug_note(&format!("  skip ghost: id={}", i.id));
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

/// A watched program's message sound (`notifications.sound_apps`, WeChat
/// by default), turned into a bubble: WeChat never pops anything up for a
/// new message in the background, so its sound is the only cue. It doesn't
/// tell Windows who wrote or what was said, so the bubble shows the app's
/// own icon and name with "New message".
pub fn sound_ping(exe: &str, cfg: &Config) {
    let on = cfg.notifications.enabled && cfg.notifications.bubbles;
    crate::notifications::debug_note(&format!("toast::sound_ping on={on} exe={exe:?}"));
    if !on {
        return;
    }
    let file = std::path::Path::new(exe).file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let app = if file.eq_ignore_ascii_case("weixin") || file.eq_ignore_ascii_case("wechat") {
        tr("WeChat").to_string()
    } else {
        crate::taskmgr::sys::file_description(exe)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| file.to_string())
    };
    if is_muted(&app, &cfg.notifications.muted_apps) || is_muted(file, &cfg.notifications.muted_apps) {
        return;
    }
    let item = NotifItem { id: 0, aumid: exe.to_string(), app, title: String::new(), body: tr("New message").to_string(), at_ms: 0 };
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
