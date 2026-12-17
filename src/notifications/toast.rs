//! New-notification bubble: a small card that slides in from the top or the
//! bottom edge of the main screen and leaves after a few seconds.
//!
//! It replaces the island popups of the full build: Windows notifications are
//! read by `notifications::listener`, new ones are picked out here and shown
//! one after another. Where it slides from is `notifications.position` in
//! config.toml (`top` or `bottom`), switching it off is `notifications.bubbles`.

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

use crate::config::{BubblePos, Config, Rgba, Theme};
use crate::i18n::tr;
use crate::layout::RectF;
use crate::notifications::store::{NotifItem, is_muted};
use crate::notifications::windows_settings::{self, Allowed};
use crate::render::device::RenderDevice;
use crate::ui::painter::{Painter, TextCache, TextStyle, draw_on};

const CLASS: PCWSTR = w!("PixelPerchToast");
const W_DIP: f32 = 380.0;
const H_DIP: f32 = 76.0;
const EDGE_DIP: f32 = 10.0;
const SLIDE_MS: u64 = 220;
const SHOW_MS: u64 = 4500;
const FRAME_MS: u32 = 15;
const TIMER: usize = 1;
const GLYPH_BELL: char = '\u{EA8F}';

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

struct Now {
    item: NotifItem,
    phase: Phase,
    at: Instant,
}

struct Ui {
    hwnd: HWND,
    dev: RenderDevice,
    _target: DesktopWindowTarget,
    content: SpriteVisual,
    surface: CompositionDrawingSurface,
    text: TextCache,
    scale: f32,
    accent: Rgba,
    pos: BubblePos,
    now: Option<Now>,
    queue: VecDeque<(NotifItem, BubblePos, Rgba)>,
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
            accent: Rgba(0x2B, 0xE4, 0xEA, 0xFF),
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

    fn paint(&self, item: &NotifItem) {
        let theme = Theme { text: Rgba(0xFF, 0xFF, 0xFF, 0xFF), subtext: Rgba(0xB4, 0xB4, 0xBC, 0xFF), accent: self.accent, ..Theme::default() };
        let r = RectF { x: 0.0, y: 0.0, w: W_DIP, h: H_DIP };
        let bg = Rgba(0x1B, 0x1B, 0x21, 0xF6);
        let res = draw_on(&self.surface, &self.dev.dwrite, &self.text, &theme, self.scale, |p| {
            draw_card(p, r, item, theme.accent);
        });
        if let Err(e) = res {
            crate::log::debug(&format!("toast draw failed: {e}"));
        }
    }

    fn start(&mut self, item: NotifItem, pos: BubblePos, accent: Rgba) {
        self.pos = pos;
        self.accent = accent;
        self.paint(&item);
        self.place(0.0);
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            SetTimer(Some(self.hwnd), TIMER, FRAME_MS, None);
        }
        self.now = Some(Now { item, phase: Phase::In, at: Instant::now() });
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
        if let Some((item, pos, accent)) = self.queue.pop_front() {
            self.start(item, pos, accent);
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

fn draw_card(p: &mut Painter, r: RectF, item: &NotifItem, accent: Rgba) {
    p.round_rect(r, 16.0, Rgba(0x1B, 0x1B, 0x21, 0xF6));
    p.sheen(r, 16.0, Rgba(0xFF, 0xFF, 0xFF, 0xFF), 0x10);
    p.round_rect_stroke(r, 16.0, 1.0, Rgba(0xFF, 0xFF, 0xFF, 0x24));
    // The app's tile: its accent glow with a bell; no icon files are pulled.
    let tile = RectF { x: 14.0, y: (H_DIP - 44.0) / 2.0, w: 44.0, h: 44.0 };
    p.round_rect(tile, 12.0, Rgba(accent.0, accent.1, accent.2, 0x33));
    p.icon(GLYPH_BELL, tile, 20.0, accent);
    let x = tile.x + tile.w + 12.0;
    let w = W_DIP - x - 14.0;
    let app = if item.app.trim().is_empty() { tr("Notification") } else { item.app.trim() };
    let title = TextStyle { size: 13.0, weight: 600, color: Rgba(0xFF, 0xFF, 0xFF, 0xFF), ..TextStyle::default() };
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
        let sub = TextStyle { size: 12.5, color: Rgba(0xB4, 0xB4, 0xBC, 0xFF), ..TextStyle::default() };
        p.text(&line, RectF { x, y: 35.0, w, h: 18.0 }, &sub);
    }
}

/// Shows `item` now, or queues it behind what is showing.
pub fn push(item: NotifItem, pos: BubblePos, accent: Rgba) {
    UI.with(|u| {
        let mut slot = u.borrow_mut();
        let Some(ui) = slot.as_mut() else { return };
        if ui.now.is_none() && ui.queue.is_empty() {
            ui.start(item, pos, accent);
        } else {
            ui.queue.push_back((item, pos, accent));
        }
    });
}

/// New notifications out of every one Windows holds: not seen before, not
/// muted, and allowed to pop up by Windows' own settings.
pub fn on_notifications(items: &[NotifItem], cfg: &Config) {
    let primed = PRIMED.get();
    let fresh: Vec<NotifItem> = SEEN.with(|seen| {
        let seen = seen.borrow();
        if !primed || !cfg.notifications.enabled || !cfg.notifications.bubbles {
            Vec::new()
        } else {
            items
                .iter()
                .filter(|i| !seen.contains(&i.id))
                .filter(|i| {
                    if is_muted(&i.app, &cfg.notifications.muted_apps) {
                        return false;
                    }
                    let allowed = windows_settings::for_app(&i.aumid);
                    allowed != Allowed::Nothing && windows_settings::pops(allowed, cfg.notifications.without_banners)
                })
                .cloned()
                .collect()
        }
    });
    SEEN.with(|s| *s.borrow_mut() = items.iter().map(|i| i.id).collect());
    PRIMED.set(true);
    let pos = cfg.notifications.position;
    let accent = cfg.active_theme().accent;
    for it in fresh {
        push(it, pos, accent);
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

/// One made-up notification (`--test-notify`), to see the bubble without
/// waiting for an app to send one.
pub fn demo(cfg: &Config) {
    let item = NotifItem { id: 0, aumid: String::new(), app: "微信".into(), title: "张三".into(), body: "晚上一起吃饭吗？".into(), at_ms: 0 };
    push(item, cfg.notifications.position, cfg.active_theme().accent);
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
