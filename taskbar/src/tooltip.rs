//! Dock labels: a small rounded acrylic popup above the hovered item, like the
//! labels over macOS dock icons. Click-through and never activates.
use crate::config::Backdrop;
use crate::theme::{self, Theme, rgba};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::ValidateRect;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

const CLASS: PCWSTR = w!("RustyTaskbarLabel");
const PAD_X: f32 = 10.0;
const HEIGHT: f32 = 26.0;

pub struct Tooltip {
    hwnd: HWND,
    factory: ID2D1Factory,
    dwrite: IDWriteFactory,
    format: IDWriteTextFormat,
    target: Option<(ID2D1HwndRenderTarget, ID2D1SolidColorBrush)>,
    theme: Option<Theme>,
    current: Option<(String, i32, i32, u32)>,
}

unsafe extern "system" fn label_wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                // Content is drawn directly when shown; DWM keeps it.
                let _ = ValidateRect(Some(hwnd), None);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

impl Tooltip {
    pub fn new(owner: HWND) -> Option<Self> {
        unsafe {
            let hinstance: HINSTANCE = GetModuleHandleW(None).ok()?.into();
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(label_wndproc),
                hInstance: hinstance,
                lpszClassName: CLASS,
                ..Default::default()
            };
            RegisterClassExW(&class);
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
                CLASS,
                None,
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
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok()?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
            let format = dwrite
                .CreateTextFormat(
                    w!("Segoe UI Variable Text"),
                    None,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    12.0,
                    w!(""),
                )
                .ok()?;
            format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER).ok()?;
            format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER).ok()?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP).ok()?;
            Some(Self { hwnd, factory, dwrite, format, target: None, theme: None, current: None })
        }
    }

    /// Windows keeps an owned window above its owner: owning the label by the flyout keeps
    /// labels over background-app icons in front of the panel (it otherwise covered them
    /// whenever it was brought forward).
    pub fn set_owner(&self, owner: HWND) {
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_HWNDPARENT, owner.0 as isize);
        }
    }

    pub fn set_theme(&mut self, theme: Theme) {
        self.theme = Some(theme);
        theme::apply_window_style(self.hwnd, Backdrop::Acrylic, &theme, true, true);
        self.current = None; // force a redraw with the new colors
    }

    /// Show `text` centered on `x`, its bottom edge `gap` px above `y` (or top edge below it).
    pub fn show(&mut self, text: &str, x: i32, y: i32, above: bool, gap: i32, dpi: u32) {
        let key = (text.to_owned(), x, y, dpi);
        if self.current.as_ref() == Some(&key) {
            return;
        }
        let Some(theme) = self.theme else { return };
        let scale = dpi as f32 / 96.0;
        let utf16: Vec<u16> = text.encode_utf16().collect();
        let text_w = unsafe {
            self.dwrite
                .CreateTextLayout(&utf16, &self.format, 2000.0, HEIGHT)
                .and_then(|l| {
                    let mut m = DWRITE_TEXT_METRICS::default();
                    l.GetMetrics(&mut m).map(|_| m.widthIncludingTrailingWhitespace)
                })
                .unwrap_or(60.0)
        };
        let w = ((text_w + 2.0 * PAD_X) * scale).ceil() as i32;
        let h = (HEIGHT * scale).round() as i32;
        let left = x - w / 2;
        let top = if above { y - h - gap } else { y + gap };
        unsafe {
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), left, top, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
        self.draw(&utf16, w as u32, h as u32, dpi as f32, &theme);
        self.current = Some(key);
    }

    fn draw(&mut self, text: &[u16], w: u32, h: u32, dpi: f32, theme: &Theme) {
        unsafe {
            if self.target.is_none() {
                let props = D2D1_RENDER_TARGET_PROPERTIES {
                    r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    ..Default::default()
                };
                let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                    hwnd: self.hwnd,
                    pixelSize: D2D_SIZE_U { width: w, height: h },
                    presentOptions: D2D1_PRESENT_OPTIONS_NONE,
                };
                self.target = self.factory.CreateHwndRenderTarget(&props, &hwnd_props).ok().and_then(|rt| {
                    rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
                    let brush = rt.CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, 1.0), None).ok()?;
                    Some((rt, brush))
                });
            }
            let Some((rt, brush)) = &self.target else { return };
            let _ = rt.Resize(&D2D_SIZE_U { width: w, height: h });
            rt.SetDpi(dpi, dpi);
            let s = 96.0 / dpi;
            let rect = D2D_RECT_F { left: 0.0, top: 0.0, right: w as f32 * s, bottom: h as f32 * s };
            rt.BeginDraw();
            rt.Clear(Some(&rgba(0.0, 0.0, 0.0, 0.0)));
            brush.SetColor(&theme.text());
            rt.DrawText(text, &self.format, &rect, brush, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
            if rt.EndDraw(None, None).is_err() {
                self.target = None;
            }
        }
    }

    pub fn hide(&mut self) {
        if self.current.take().is_some() {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }
}

impl Drop for Tooltip {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}
