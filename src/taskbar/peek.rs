//! Previews of an app's windows beside its button: live pictures Windows
//! itself draws (DWM thumbnails) on our glass, each with its title and a
//! close button. The popup never takes focus; the host opens it when the
//! pointer rests on a button and closes it once the pointer has left both.

use std::sync::{Once, OnceLock};
use std::time::Instant;

use windows::Foundation::Numerics::Vector2;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION, DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE,
    DWMWA_EXCLUDED_FROM_PEEK, DWMWA_USE_HOSTBACKDROPBRUSH, DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmSetWindowAttribute,
    DwmUnregisterThumbnail, DwmUpdateThumbnailProperties,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_TOPMOST, IDC_ARROW, KillTimer, LoadCursorW, MA_NOACTIVATE, RegisterClassExW,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetTimer, SetWindowPos, WM_MOUSEACTIVATE, WNDCLASSEXW, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{BOOL, PCSTR, PCWSTR, Result, w};

use super::geometry::{self, Side};
use crate::config::{Rgba, Theme};
use crate::layout::{RectF, RectI};
use crate::log;
use crate::monitors::MonitorInfo;
use crate::render::device::RenderDevice;
use crate::render::island::IslandVisual;
use crate::ui::painter::{Align, TextCache, TextStyle, draw_on};
use crate::i18n::tr;

pub const CLASS: PCWSTR = w!("PixelPerchPeek");

/// Sizes (DIP): the popup's padding, a card's padding, its title row, its
/// picture's box, the gap between cards, and the gap from the dock.
const PAD: f32 = 6.0;
const CARD_PAD: f32 = 8.0;
const TITLE_H: f32 = 28.0;
const PIC_W: f32 = 200.0;
const PIC_H: f32 = 112.0;
const GAP: f32 = 2.0;
const DOCK_GAP: f32 = 8.0;
const RADIUS: f32 = 12.0;
const CARD_RADIUS: f32 = 8.0;
const CLOSE: f32 = 24.0;
const CLOSE_GLYPH: char = '\u{E8BB}';
const APP_GLYPH: char = '\u{ECAA}';
const TITLE: f32 = 12.0;
const HOVER_ALPHA: u8 = 0x24;

const CARD_W: f32 = PIC_W + 2.0 * CARD_PAD;
const CARD_H: f32 = TITLE_H + PIC_H + CARD_PAD;
/// How long the previews take to spring out to their place, and how far
/// (px) they start out toward their button.
const SHOW_MS: f32 = 200.0;
const SHOW_SLIDE: f32 = 14.0;
const SHOW_FRAME_MS: u32 = 15;
const TIMER_SHOW: usize = 1;

/// The previews springing out: where they started (px from their place), and
/// when.
struct ShowAnim {
    from: (i32, i32),
    start: Instant,
}

/// One window's card (DIP, from the popup's corner).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Card {
    pub rect: RectF,
    pub title: RectF,
    pub close: RectF,
    /// The box its picture is fitted into.
    pub picture: RectF,
}

/// `n` cards along the dock, and the popup's size.
pub fn cards(n: usize, vertical: bool) -> (Vec<Card>, (f32, f32)) {
    let card = |i: usize| {
        let at = i as f32;
        let (x, y) = if vertical { (PAD, PAD + at * (CARD_H + GAP)) } else { (PAD + at * (CARD_W + GAP), PAD) };
        let close = RectF { x: x + CARD_W - CLOSE - 4.0, y: y + (TITLE_H - CLOSE) / 2.0, w: CLOSE, h: CLOSE };
        Card {
            rect: RectF { x, y, w: CARD_W, h: CARD_H },
            title: RectF { x: x + CARD_PAD, y, w: close.x - x - CARD_PAD - 4.0, h: TITLE_H },
            close,
            picture: RectF { x: x + CARD_PAD, y: y + TITLE_H, w: PIC_W, h: PIC_H },
        }
    };
    let long = |size: f32| 2.0 * PAD + n as f32 * size + n.saturating_sub(1) as f32 * GAP;
    let size = if vertical { (2.0 * PAD + CARD_W, long(CARD_H)) } else { (long(CARD_W), 2.0 * PAD + CARD_H) };
    ((0..n).map(card).collect(), size)
}

/// Whether `n` previews fit on a screen `room` DIP long (along the dock).
pub fn fits(n: usize, vertical: bool, room: f32) -> bool {
    let (_, (w, h)) = cards(n, vertical);
    n > 0 && (if vertical { h } else { w }) + 2.0 * DOCK_GAP <= room
}

/// A picture `src` large, whole, in the middle of `area`; never enlarged.
pub fn fitted(src: (f32, f32), area: RectF) -> RectF {
    let k = (area.w / src.0.max(1.0)).min(area.h / src.1.max(1.0)).min(1.0);
    let (w, h) = (src.0 * k, src.1 * k);
    RectF { x: area.x + (area.w - w) / 2.0, y: area.y + (area.h - h) / 2.0, w, h }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeekHit {
    Open(usize),
    Close(usize),
}

pub fn hit(cards: &[Card], x: f32, y: f32) -> Option<PeekHit> {
    let i = cards.iter().position(|c| c.rect.contains(x, y))?;
    Some(if cards[i].close.contains(x, y) { PeekHit::Close(i) } else { PeekHit::Open(i) })
}

/// A window's live picture; unregistered when dropped.
struct Thumb(isize);

impl Thumb {
    /// Registers `source`'s picture on `dest`. `None` when Windows has none.
    fn new(dest: HWND, source: HWND) -> Option<Thumb> {
        unsafe { DwmRegisterThumbnail(dest, source) }.ok().map(Thumb)
    }

    fn source_size(&self) -> Option<(f32, f32)> {
        let s = unsafe { DwmQueryThumbnailSourceSize(self.0) }.ok()?;
        (s.cx > 0 && s.cy > 0).then_some((s.cx as f32, s.cy as f32))
    }

    /// Shows it at `r` (physical px in the popup).
    fn place(&self, r: RECT) -> Result<()> {
        let p = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY | DWM_TNP_SOURCECLIENTAREAONLY,
            rcDestination: r,
            opacity: 255,
            fVisible: BOOL(1),
            fSourceClientAreaOnly: BOOL(0),
            ..Default::default()
        };
        unsafe { DwmUpdateThumbnailProperties(self.0, &p) }
    }
}

impl Drop for Thumb {
    fn drop(&mut self) {
        unsafe {
            let _ = DwmUnregisterThumbnail(self.0);
        }
    }
}

fn register_class() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let Ok(instance) = GetModuleHandleW(None) else { return };
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
    });
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_MOUSEACTIVATE {
        return LRESULT(MA_NOACTIVATE as isize);
    }
    if let Some(r) = super::route(hwnd, msg, wp, lp) {
        return r;
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

/// The previews on screen.
pub struct Peek {
    pub hwnd: HWND,
    /// Whose windows these are (a group key), and from which bar.
    pub key: String,
    pub bar: usize,
    /// The button it hangs from (screen px).
    pub anchor: RectI,
    /// Where it is (screen px).
    pub rect: RectI,
    pub windows: Vec<isize>,
    pub hover: Option<PeekHit>,
    pub tracking: bool,
    /// Looks in a row that found the pointer elsewhere.
    pub away: u32,
    /// The window shown through Aero Peek while hovering its thumbnail
    /// (Windows' own effect; the window's state is never changed).
    peeking: Option<HWND>,
    /// While the previews are springing out to their place.
    anim: Option<ShowAnim>,
    cards: Vec<Card>,
    visual: IslandVisual,
    scale: f32,
    /// Dropped before the window they are on.
    thumbs: Vec<Option<Thumb>>,
}

/// What to show and where.
pub struct PeekOf<'a> {
    pub key: &'a str,
    pub bar: usize,
    pub anchor: RectI,
    pub monitor: &'a MonitorInfo,
    pub side: Side,
    pub windows: Vec<isize>,
}

impl Peek {
    pub fn open(dev: &RenderDevice, theme: &Theme, of: PeekOf) -> Result<Peek> {
        register_class();
        let s = of.monitor.scale;
        let (cards, size) = cards(of.windows.len(), of.side.is_vertical());
        let (w, h) = ((size.0 * s).round() as i32, (size.1 * s).round() as i32);
        let rect = geometry::beside(of.anchor, w, h, of.monitor.rect, (DOCK_GAP * s).round() as i32, of.side);
        let ex = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP;
        let hwnd = unsafe {
            CreateWindowExW(ex, CLASS, w!("PixelPerch previews"), WS_POPUP, rect.left, rect.top, w, h, None, None, Some(GetModuleHandleW(None)?.into()), None)?
        };
        let built = (|| {
            let on = BOOL(1);
            unsafe {
                let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH, (&on as *const BOOL).cast(), size_of::<BOOL>() as u32);
                // The previews stay visible through Aero Peek like the dock
                // they hang from — they are what you're choosing from.
                let _ = DwmSetWindowAttribute(hwnd, DWMWA_EXCLUDED_FROM_PEEK, (&on as *const BOOL).cast(), size_of::<BOOL>() as u32);
            }
            let mut visual = IslandVisual::beneath(dev, hwnd)?;
            visual.set_pace(super::pace());
            visual.set_theme(theme)?;
            visual.resize_content(dev, w as f32, h as f32)?;
            visual.set_shape(Vector2 { x: w as f32, y: h as f32 }, Vector2 { x: 0.0, y: 0.0 }, RADIUS * s, None, 0.0, false)?;
            Ok(visual)
        })();
        let visual = match built {
            Ok(v) => v,
            Err(e) => {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return Err(e);
            }
        };
        let mut peek = Peek {
            hwnd,
            key: of.key.to_string(),
            bar: of.bar,
            anchor: of.anchor,
            rect,
            windows: of.windows,
            hover: None,
            tracking: false,
            away: 0,
            peeking: None,
            anim: None,
            cards,
            visual,
            scale: s,
            thumbs: Vec::new(),
        };
        peek.add_pictures();
        Ok(peek)
    }

    fn add_pictures(&mut self) {
        let px = |v: f32| (v * self.scale).round() as i32;
        let one = |(h, c): (&isize, &Card)| {
            let t = Thumb::new(self.hwnd, HWND(*h as *mut _))?;
            let src = t.source_size()?;
            let r = fitted((src.0 / self.scale, src.1 / self.scale), c.picture);
            let r = RECT { left: px(r.x), top: px(r.y), right: px(r.x + r.w), bottom: px(r.y + r.h) };
            t.place(r).map_err(|e| log::debug(&format!("taskbar preview failed: {e}"))).ok()?;
            Some(t)
        };
        self.thumbs = self.windows.iter().zip(&self.cards).map(one).collect();
    }

    /// Draws the titles (one per window) and close buttons.
    pub fn draw(&self, dev: &RenderDevice, text: &TextCache, theme: &Theme, titles: &[(String, bool)]) {
        let res = draw_on(self.visual.content_surface(), &dev.dwrite, text, theme, self.scale, |p| {
            for ((c, (title, front)), thumb) in self.cards.iter().zip(titles).zip(&self.thumbs) {
                let st = TextStyle { size: TITLE, weight: if *front { 600 } else { 400 }, color: theme.text, align: Align::Left, ellipsis: true, ..TextStyle::default() };
                p.text(if title.is_empty() { tr("Untitled window") } else { title }, c.title, &st);
                p.icon(CLOSE_GLYPH, c.close, 10.0, theme.subtext);
                if thumb.is_none() {
                    p.icon(APP_GLYPH, c.picture, 32.0, theme.subtext);
                }
            }
        });
        if let Err(e) = res {
            log::debug(&format!("taskbar preview draw failed: {e}"));
        }
    }

    /// Shows the previews, springing out from a little toward their button to
    /// their place — the same feel the tip's pop gives. Only the window moves,
    /// so the live thumbnails travel with it.
    pub fn show(&mut self) {
        let (dx, dy) = slide_from(self.rect, self.anchor);
        self.anim = Some(ShowAnim { from: (dx, dy), start: Instant::now() });
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                self.rect.left + dx,
                self.rect.top + dy,
                0,
                0,
                SWP_NOSIZE | SWP_SHOWWINDOW | SWP_NOACTIVATE,
            );
            SetTimer(Some(self.hwnd), TIMER_SHOW, SHOW_FRAME_MS, None);
        }
    }

    /// One frame of the spring-out; stops the timer once it has settled.
    pub fn anim_step(&mut self) {
        let Some(a) = &self.anim else { return };
        let t = (a.start.elapsed().as_secs_f32() * 1000.0 / SHOW_MS).min(1.0);
        let e = ease_out_back(t);
        let off = |v: f32| (v * (1.0 - e)).round() as i32;
        let (x, y) = (self.rect.left + off(a.from.0 as f32), self.rect.top + off(a.from.1 as f32));
        let done = t >= 1.0;
        unsafe {
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
            if done {
                let _ = KillTimer(Some(self.hwnd), TIMER_SHOW);
            }
        }
        if done {
            self.anim = None;
        }
    }

    /// What is under a client point (physical px).
    pub fn hit(&self, x: i32, y: i32) -> Option<PeekHit> {
        hit(&self.cards, x as f32 / self.scale, y as f32 / self.scale)
    }

    /// Lights up the card under the pointer and shows that window through
    /// Windows' own Aero Peek — the same effect the real taskbar gives as you
    /// rest on a thumbnail: the other windows turn to glass and this one shows
    /// its live content. The window is never restored, raised or activated;
    /// a minimised window stays minimised (Aero Peek shows it all the same),
    /// and moving off puts everything back as it was.
    pub fn show_hover(&mut self, theme: &Theme) {
        let target = match self.hover {
            Some(PeekHit::Open(i)) => self.windows.get(i).copied().map(|h| HWND(h as *mut _)),
            // Hovering the close button should not peek the window.
            _ => None,
        };
        self.set_peek(target);

        let r = match self.hover {
            Some(PeekHit::Open(i)) => self.cards.get(i).map(|c| c.rect),
            Some(PeekHit::Close(i)) => self.cards.get(i).map(|c| c.close),
            None => None,
        };
        let s = self.scale;
        let px = r.map(|r| RectF { x: r.x * s, y: r.y * s, w: r.w * s, h: r.h * s });
        let c = Rgba(theme.text.0, theme.text.1, theme.text.2, HOVER_ALPHA);
        if let Err(e) = self.visual.set_highlight_now(px, CARD_RADIUS * s, c) {
            log::debug(&format!("taskbar preview hover failed: {e}"));
        }
    }

    /// Turns Aero Peek on for `target` (a thumbnail's window), or off with
    /// `None`. Calling it again with the same target does nothing, so moving
    /// from card to card only switches when the window actually changes.
    fn set_peek(&mut self, target: Option<HWND>) {
        if self.peeking == target {
            return;
        }
        if let Some(prev) = self.peeking.take() {
            live_preview(false, prev, self.hwnd);
        }
        if let Some(h) = target
            && live_preview(true, h, self.hwnd)
        {
            self.peeking = Some(h);
        }
    }
}

/// `DwmActivateLivePreview`, which dwmapi exports by ordinal only (#113):
/// Windows' own Aero Peek. `on` 1 enters it for `target`, 0 leaves; type 3
/// means a window, 1 the desktop. Windows 10 added the fifth argument — 0
/// there works on 10 and 11.
type LivePreview = unsafe extern "system" fn(i32, HWND, HWND, u32, usize) -> i32;

fn live_preview(on: bool, target: HWND, sender: HWND) -> bool {
    static FN: OnceLock<Option<LivePreview>> = OnceLock::new();
    let f = FN.get_or_init(|| unsafe {
        let module = GetModuleHandleW(w!("dwmapi.dll")).ok()?;
        let proc = GetProcAddress(module, PCSTR(113 as *const u8))?;
        Some(std::mem::transmute::<unsafe extern "system" fn() -> isize, LivePreview>(proc))
    });
    let Some(f) = f else { return false };
    unsafe { f(if on { 1 } else { 0 }, target, sender, 3, 0) >= 0 }
}

/// How far (px) and in which direction the previews start out: back toward
/// their button.
fn slide_from(rect: RectI, anchor: RectI) -> (i32, i32) {
    let cx = (anchor.left + anchor.right) as f32 / 2.0 - (rect.left + rect.right) as f32 / 2.0;
    let cy = (anchor.top + anchor.bottom) as f32 / 2.0 - (rect.top + rect.bottom) as f32 / 2.0;
    let len = (cx * cx + cy * cy).sqrt().max(1.0);
    ((cx / len * SHOW_SLIDE).round() as i32, (cy / len * SHOW_SLIDE).round() as i32)
}

/// Ease out with a little overshoot: shoots just past the place, then settles
/// back on it.
fn ease_out_back(t: f32) -> f32 {
    const C1: f32 = 1.35;
    let t = t.clamp(0.0, 1.0) - 1.0;
    let c3 = C1 + 1.0;
    1.0 + c3 * t * t * t + C1 * t * t
}

impl Drop for Peek {
    fn drop(&mut self) {
        self.set_peek(None);
        self.thumbs.clear();
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: RectI = RectI { left: 0, top: 0, right: 1920, bottom: 1080 };

    #[test]
    fn cards_run_along_the_dock_without_touching() {
        let (v, (w, h)) = cards(3, true);
        assert!(v[0].rect.x == v[2].rect.x && v[1].rect.y >= v[0].rect.y + v[0].rect.h);
        assert_eq!(h, v[2].rect.y + v[2].rect.h + PAD);
        assert_eq!(w, CARD_W + 2.0 * PAD);
        let (row, (w, _)) = cards(3, false);
        assert!(row[0].rect.y == row[2].rect.y && w == row[2].rect.x + CARD_W + PAD);
    }

    #[test]
    fn too_many_previews_do_not_fit() {
        assert!(fits(5, true, 864.0));
        assert!(!fits(6, true, 864.0));
        assert!(fits(6, false, 1536.0));
        assert!(!fits(0, false, 1536.0));
    }

    #[test]
    fn a_picture_keeps_its_shape_and_is_never_enlarged() {
        let area = RectF { x: 10.0, y: 20.0, w: 200.0, h: 100.0 };
        assert_eq!(fitted((1600.0, 800.0), area), area);
        assert_eq!(fitted((800.0, 800.0), area), RectF { x: 60.0, y: 20.0, w: 100.0, h: 100.0 });
        assert_eq!(fitted((50.0, 20.0), area), RectF { x: 85.0, y: 60.0, w: 50.0, h: 20.0 });
    }

    #[test]
    fn the_close_button_is_its_own_part_of_a_card() {
        let (c, _) = cards(2, true);
        let mid = |r: RectF| (r.x + r.w / 2.0, r.y + r.h / 2.0);
        let (x, y) = mid(c[1].close);
        assert_eq!(hit(&c, x, y), Some(PeekHit::Close(1)));
        let (x, y) = mid(c[0].picture);
        assert_eq!(hit(&c, x, y), Some(PeekHit::Open(0)));
        assert_eq!(hit(&c, 1.0, 1.0), None);
    }

    #[test]
    fn the_pop_starts_at_the_button_and_settles_on_its_place() {
        // Ease-out with a gentle overshoot: starts at 0, passes 1 a little,
        // and lands on 1.
        assert!(ease_out_back(0.0).abs() < 1e-5);
        assert!((ease_out_back(1.0) - 1.0).abs() < 1e-6);
        let overshoot = (1..9).map(|i| ease_out_back(i as f32 / 10.0)).fold(0.0f32, f32::max);
        assert!(overshoot > 1.0 && overshoot < 1.1, "{overshoot}");
        // It starts back toward the button: the previews above a bottom
        // dock start a little lower.
        let peek = RectI { left: 552, top: 976, right: 780, bottom: 1136 };
        let button = RectI { left: 640, top: 1144, right: 700, bottom: 1190 };
        let (dx, dy) = slide_from(peek, button);
        assert!(dy > 0 && dy <= SHOW_SLIDE as i32, "dy={dy}");
        assert!(dx.abs() <= SHOW_SLIDE as i32);
    }
}
