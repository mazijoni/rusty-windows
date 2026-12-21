//! Live window previews: hovering an app on the dock shows a card per window with a
//! DWM thumbnail (live, drawn by the compositor), its title and a close button.
//! Resting on a card "peeks" at that window: it alone shows on the desktop, the rest
//! fade away (DWM's live preview, as the Windows taskbar does). Never takes
//! activation, so the app you're in keeps focus.
use crate::canvas::{Align, Canvas, Font};
use crate::layout::Rect;
use crate::theme::{Theme, rgba};
use std::sync::OnceLock;
use windows::Win32::Foundation::{HINSTANCE, HWND, RECT};
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Imaging::IWICBitmapSource;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HRESULT, PCSTR, PCWSTR, w};

const CLASS: PCWSTR = w!("RustyTaskbarPreview");
pub const CARD_W: f32 = 224.0;
const TITLE_H: f32 = 34.0;
const THUMB_H: f32 = 126.0;
const CARD_H: f32 = TITLE_H + THUMB_H + 8.0;
const PAD: f32 = 8.0;
const GAP: f32 = 6.0;

/// dwmapi.dll ordinal 113 (undocumented, stable since Windows 7):
/// DwmpActivateLivePreview(on, window to show, window kept on top, trigger, reserved).
type LivePreviewFn = unsafe extern "system" fn(BOOL, HWND, HWND, u32, usize) -> HRESULT;
const LPT_TASKBAR: u32 = 1;

fn live_preview() -> Option<LivePreviewFn> {
    static F: OnceLock<Option<usize>> = OnceLock::new();
    let addr = *F.get_or_init(|| unsafe {
        let dll = LoadLibraryW(w!("dwmapi.dll")).ok()?;
        GetProcAddress(dll, PCSTR(113usize as *const u8)).map(|f| f as usize)
    });
    addr.map(|a| unsafe { std::mem::transmute::<usize, LivePreviewFn>(a) })
}

/// Show only `target` on the desktop (everything else fades), keeping `keep` (our
/// preview panel) above it. `None` ends the peek.
pub fn peek(target: Option<HWND>, keep: HWND) {
    let Some(f) = live_preview() else { return };
    unsafe {
        match target {
            Some(h) => {
                let _ = f(BOOL::from(true), h, keep, LPT_TASKBAR, 0);
            }
            None => {
                let _ = f(BOOL::from(false), HWND::default(), HWND::default(), LPT_TASKBAR, 0);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PHit {
    Card(usize),
    Close(usize),
}

pub struct Item {
    pub hwnd: HWND,
    pub title: String,
    thumb: Option<isize>,
    minimized: bool,
}

pub struct Preview {
    pub hwnd: HWND,
    /// The dock: stays in view while peeking.
    owner: HWND,
    canvas: Canvas,
    /// Group key while shown.
    pub group: Option<String>,
    /// The dock button it hangs from (screen px).
    pub anchor: RECT,
    pub items: Vec<Item>,
    pub rect: RECT,
    pub hover: Option<PHit>,
    pub pressed: Option<PHit>,
    pub tracking: bool,
    /// Consecutive checks with the pointer outside; closes after a few.
    pub misses: u8,
    /// The window being peeked at.
    pub peeking: Option<HWND>,
    cols: usize,
}

impl Preview {
    pub fn create(owner: HWND, wndproc: WNDPROC) -> Option<Self> {
        unsafe {
            let hinstance: HINSTANCE = GetModuleHandleW(None).ok()?.into();
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: wndproc,
                hInstance: hinstance,
                hCursor: LoadCursorW(None, IDC_ARROW).ok()?,
                lpszClassName: CLASS,
                ..Default::default()
            };
            RegisterClassExW(&class);
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                CLASS,
                w!("Rusty Taskbar previews"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                Some(owner),
                None,
                Some(hinstance),
                None,
            )
            .ok()?;
            Some(Self {
                hwnd,
                owner,
                canvas: Canvas::new().ok()?,
                group: None,
                anchor: RECT::default(),
                items: Vec::new(),
                rect: RECT::default(),
                hover: None,
                pressed: None,
                tracking: false,
                misses: 0,
                peeking: None,
                cols: 1,
            })
        }
    }

    pub fn is_open(&self) -> bool {
        self.group.is_some()
    }

    /// Set the windows to show (keeps thumbnails of windows already shown) and
    /// return the panel size in DIPs.
    pub fn set(&mut self, key: String, windows: Vec<(HWND, String)>, max_w: f32) -> (f32, f32) {
        let mut old: Vec<Item> = std::mem::take(&mut self.items);
        for (hwnd, title) in windows {
            let minimized = unsafe { IsIconic(hwnd) }.as_bool();
            let thumb = match old.iter().position(|i| i.hwnd == hwnd) {
                Some(p) => old.swap_remove(p).thumb.take(),
                None => None,
            };
            let thumb = match (thumb, minimized) {
                (Some(t), false) => Some(t),
                (Some(t), true) => {
                    unsafe {
                        let _ = DwmUnregisterThumbnail(t);
                    }
                    None
                }
                (None, false) => unsafe { DwmRegisterThumbnail(self.hwnd, hwnd) }.ok(),
                (None, true) => None,
            };
            self.items.push(Item { hwnd, title, thumb, minimized });
        }
        for i in old {
            if let Some(t) = i.thumb {
                unsafe {
                    let _ = DwmUnregisterThumbnail(t);
                }
            }
        }
        if self.group.as_deref() != Some(key.as_str()) {
            self.hover = None;
            self.pressed = None;
        }
        self.group = Some(key);
        self.misses = 0;
        let n = self.items.len().max(1);
        let fit = (((max_w - 2.0 * PAD + GAP) / (CARD_W + GAP)).floor() as usize).max(1);
        self.cols = n.min(fit);
        let rows = n.div_ceil(self.cols);
        (
            2.0 * PAD + self.cols as f32 * CARD_W + (self.cols - 1) as f32 * GAP,
            2.0 * PAD + rows as f32 * CARD_H + (rows - 1) as f32 * GAP,
        )
    }

    fn card(&self, i: usize) -> Rect {
        let (row, col) = (i / self.cols, i % self.cols);
        Rect::new(PAD + col as f32 * (CARD_W + GAP), PAD + row as f32 * (CARD_H + GAP), CARD_W, CARD_H)
    }

    fn close_rect(card: Rect) -> Rect {
        Rect::new(card.x + card.w - 32.0, card.y + 4.0, 28.0, 26.0)
    }

    fn thumb_area(card: Rect) -> Rect {
        Rect::new(card.x + 8.0, card.y + TITLE_H, card.w - 16.0, THUMB_H)
    }

    /// Move to `rect` (screen px), point the thumbnails at their cards and show.
    pub fn place(&mut self, rect: RECT, dpi: u32) {
        self.rect = rect;
        let s = dpi as f32 / 96.0;
        for (i, item) in self.items.iter().enumerate() {
            let Some(t) = item.thumb else { continue };
            let area = Self::thumb_area(self.card(i));
            let (aw, ah) = (area.w * s, area.h * s);
            let (sw, sh) = match unsafe { DwmQueryThumbnailSourceSize(t) } {
                Ok(sz) if sz.cx > 0 && sz.cy > 0 => (sz.cx as f32, sz.cy as f32),
                _ => (aw, ah),
            };
            let k = (aw / sw).min(ah / sh).min(1.0);
            let (w, h) = (sw * k, sh * k);
            let left = area.x * s + (aw - w) / 2.0;
            let top = area.y * s + (ah - h) / 2.0;
            let props = DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY | DWM_TNP_SOURCECLIENTAREAONLY,
                rcDestination: RECT {
                    left: left.round() as i32,
                    top: top.round() as i32,
                    right: (left + w).round() as i32,
                    bottom: (top + h).round() as i32,
                },
                opacity: 255,
                fVisible: BOOL::from(true),
                fSourceClientAreaOnly: BOOL::from(false),
                ..Default::default()
            };
            unsafe {
                let _ = DwmUpdateThumbnailProperties(t, &props);
            }
        }
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }

    /// Peek at card `i`'s window (None: stop peeking).
    pub fn set_peek(&mut self, i: Option<usize>) {
        let target = i.and_then(|i| self.items.get(i)).filter(|it| !it.minimized).map(|it| it.hwnd);
        if target == self.peeking {
            return;
        }
        // DWM keeps `keep` and the windows above it in view; the panel sits above the dock.
        peek(target, self.owner);
        self.peeking = target;
    }

    pub fn hide(&mut self) {
        self.set_peek(None);
        if self.group.take().is_none() {
            return;
        }
        for i in self.items.drain(..) {
            if let Some(t) = i.thumb {
                unsafe {
                    let _ = DwmUnregisterThumbnail(t);
                }
            }
        }
        self.hover = None;
        self.pressed = None;
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    /// `x`, `y` in DIPs.
    pub fn hit(&self, x: f32, y: f32) -> Option<PHit> {
        (0..self.items.len()).find_map(|i| {
            let card = self.card(i);
            if Self::close_rect(card).contains(x, y) {
                Some(PHit::Close(i))
            } else if card.contains(x, y) {
                Some(PHit::Card(i))
            } else {
                None
            }
        })
    }

    pub fn draw(&mut self, theme: &Theme, dpi: u32, icon_key: &str, icon: Option<IWICBitmapSource>, foreground: HWND) {
        if !self.canvas.begin(self.hwnd, dpi as f32) {
            return;
        }
        let radius = theme.radius();
        for (i, item) in self.items.iter().enumerate() {
            let card = self.card(i);
            let hovered = matches!(self.hover, Some(PHit::Card(j) | PHit::Close(j)) if j == i);
            if hovered {
                self.canvas.fill(card, radius, theme.overlay(if self.pressed.is_some() { 0.05 } else { 0.08 }));
            } else if item.hwnd == foreground {
                self.canvas.fill(card, radius, theme.overlay(0.04));
            }
            // Title row: icon, title, close button.
            let icon_r = Rect::new(card.x + 10.0, card.y + 9.0, 16.0, 16.0);
            if let Some(src) = &icon {
                let src = src.clone();
                self.canvas.image(icon_key, icon_r, || Some(src));
            }
            let title_r = Rect::new(card.x + 34.0, card.y, card.w - 34.0 - 36.0, TITLE_H);
            self.canvas.text(&item.title, title_r, Font::Text, 12.0, theme.text(), Align::Left);
            if hovered {
                let close = Self::close_rect(card);
                let on_close = self.hover == Some(PHit::Close(i));
                if on_close {
                    self.canvas.fill(close, radius.min(5.0), rgba(0.77, 0.17, 0.11, 1.0));
                }
                let c = if on_close { rgba(1.0, 1.0, 1.0, 1.0) } else { theme.dim_text() };
                self.canvas.glyph('\u{E8BB}', close, 10.0, c);
            }
            if item.hwnd == foreground {
                let bar = Rect::new(card.x + card.w / 2.0 - 10.0, card.y + card.h - 4.0, 20.0, 3.0);
                self.canvas.fill(bar, 1.5, theme.accent);
            }
            // Thumbnail area: DWM draws live windows on top; minimized ones get their icon.
            let area = Self::thumb_area(card);
            if item.thumb.is_none() {
                self.canvas.fill(area, radius, theme.overlay(0.05));
                if let Some(src) = &icon {
                    let src = src.clone();
                    self.canvas.image(icon_key, area.centered(40.0), || Some(src));
                }
                if item.minimized {
                    let label = Rect::new(area.x, area.y + area.h - 26.0, area.w, 20.0);
                    self.canvas.text("Minimized", label, Font::Text, 11.0, theme.dim_text(), Align::Center);
                }
            }
        }
        self.canvas.end();
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.hide();
        peek(None, HWND::default());
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}
