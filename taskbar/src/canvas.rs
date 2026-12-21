//! A small immediate-mode 2D canvas over a Direct2D window target, used by the flyouts
//! (Start menu, quick settings, background apps). Draws in DIPs.
use crate::layout::Rect;
use crate::theme::rgba;
use std::collections::HashMap;
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::IWICBitmapSource;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows::core::{Interface, PCWSTR, Result, w};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Align {
    Left,
    Center,
    #[allow(dead_code)]
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Font {
    Text,
    Semibold,
    Icons,
}

struct Target {
    rt: ID2D1HwndRenderTarget,
    dc: Option<ID2D1DeviceContext>,
    brush: ID2D1SolidColorBrush,
    size: (u32, u32),
}

pub struct Canvas {
    factory: ID2D1Factory,
    dwrite: IDWriteFactory,
    target: Option<Target>,
    formats: HashMap<(Font, u32, Align), IDWriteTextFormat>,
    images: HashMap<String, ID2D1Bitmap>,
}

impl Canvas {
    pub fn new() -> Result<Self> {
        unsafe {
            Ok(Self {
                factory: D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?,
                dwrite: DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?,
                target: None,
                formats: HashMap::new(),
                images: HashMap::new(),
            })
        }
    }

    /// Start a frame for `hwnd` (sized to its client area), cleared to transparent.
    pub fn begin(&mut self, hwnd: HWND, dpi: f32) -> bool {
        unsafe {
            let mut rc = RECT::default();
            if GetClientRect(hwnd, &mut rc).is_err() {
                return false;
            }
            let size = (rc.right.max(1) as u32, rc.bottom.max(1) as u32);
            if self.target.is_none() {
                self.images.clear();
                let props = D2D1_RENDER_TARGET_PROPERTIES {
                    // Small, rarely redrawn surfaces: CPU rendering keeps the GPU driver out of the process.
                    r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    ..Default::default()
                };
                let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                    hwnd,
                    pixelSize: D2D_SIZE_U { width: size.0, height: size.1 },
                    presentOptions: D2D1_PRESENT_OPTIONS_NONE,
                };
                let Ok(rt) = self.factory.CreateHwndRenderTarget(&props, &hwnd_props) else { return false };
                rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
                let Ok(brush) = rt.CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, 1.0), None) else { return false };
                self.target = Some(Target { dc: rt.cast().ok(), rt, brush, size });
            }
            let t = self.target.as_mut().unwrap();
            if t.size != size {
                let _ = t.rt.Resize(&D2D_SIZE_U { width: size.0, height: size.1 });
                t.size = size;
            }
            t.rt.SetDpi(dpi, dpi);
            t.rt.BeginDraw();
            t.rt.Clear(Some(&rgba(0.0, 0.0, 0.0, 0.0)));
            true
        }
    }

    pub fn end(&mut self) {
        let Some(t) = &self.target else { return };
        if let Err(e) = unsafe { t.rt.EndDraw(None, None) }
            && e.code() == D2DERR_RECREATE_TARGET
        {
            self.target = None;
            self.images.clear();
        }
    }

    fn t(&self) -> &Target {
        self.target.as_ref().expect("draw call outside begin/end")
    }

    pub fn fill(&self, r: Rect, radius: f32, c: D2D1_COLOR_F) {
        let t = self.t();
        unsafe {
            t.brush.SetColor(&c);
            if radius > 0.0 {
                t.rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius }, &t.brush);
            } else {
                t.rt.FillRectangle(&r.d2d(), &t.brush);
            }
        }
    }

    pub fn stroke(&self, r: Rect, radius: f32, c: D2D1_COLOR_F, width: f32) {
        let t = self.t();
        unsafe {
            t.brush.SetColor(&c);
            let rr = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius };
            t.rt.DrawRoundedRectangle(&rr, &t.brush, width, None);
        }
    }

    pub fn circle(&self, cx: f32, cy: f32, radius: f32, c: D2D1_COLOR_F) {
        let t = self.t();
        unsafe {
            t.brush.SetColor(&c);
            let e = D2D1_ELLIPSE { point: windows_numerics::Vector2 { x: cx, y: cy }, radiusX: radius, radiusY: radius };
            t.rt.FillEllipse(&e, &t.brush);
        }
    }

    fn format(&mut self, font: Font, size: f32, align: Align) -> Option<IDWriteTextFormat> {
        let key = (font, (size * 10.0) as u32, align);
        if let Some(f) = self.formats.get(&key) {
            return Some(f.clone());
        }
        let (family, weight): (PCWSTR, _) = match font {
            Font::Text => (w!("Segoe UI Variable Text"), DWRITE_FONT_WEIGHT_NORMAL),
            Font::Semibold => (w!("Segoe UI Variable Text"), DWRITE_FONT_WEIGHT_SEMI_BOLD),
            Font::Icons => (w!("Segoe Fluent Icons"), DWRITE_FONT_WEIGHT_NORMAL),
        };
        unsafe {
            let f = self
                .dwrite
                .CreateTextFormat(family, None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!(""))
                .ok()?;
            let _ = f.SetTextAlignment(match align {
                Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            });
            let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            if font != Font::Icons
                && let Ok(sign) = self.dwrite.CreateEllipsisTrimmingSign(&f)
            {
                let trimming = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() };
                let _ = f.SetTrimming(&trimming, &sign);
            }
            self.formats.insert(key, f.clone());
            Some(f)
        }
    }

    pub fn text(&mut self, s: &str, r: Rect, font: Font, size: f32, c: D2D1_COLOR_F, align: Align) {
        let Some(format) = self.format(font, size, align) else { return };
        let utf16: Vec<u16> = s.encode_utf16().collect();
        let t = self.t();
        unsafe {
            t.brush.SetColor(&c);
            t.rt.DrawText(&utf16, &format, &r.d2d(), &t.brush, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
        }
    }

    /// A Segoe Fluent Icons glyph, centered in `r`.
    pub fn glyph(&mut self, g: char, r: Rect, size: f32, c: D2D1_COLOR_F) {
        self.text(&g.to_string(), r, Font::Icons, size, c, Align::Center);
    }

    pub fn measure(&mut self, s: &str, font: Font, size: f32) -> f32 {
        let Some(format) = self.format(font, size, Align::Left) else { return 0.0 };
        let utf16: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            self.dwrite
                .CreateTextLayout(&utf16, &format, 10_000.0, 100.0)
                .and_then(|l| {
                    let mut m = DWRITE_TEXT_METRICS::default();
                    l.GetMetrics(&mut m).map(|_| m.widthIncludingTrailingWhitespace)
                })
                .unwrap_or(0.0)
        }
    }

    /// Drop cached images whose key starts with `prefix` (e.g. old album art).
    pub fn forget_images(&mut self, prefix: &str) {
        self.images.retain(|k, _| !k.starts_with(prefix));
    }

    /// Draw a cached image; `make` supplies the pixels the first time `key` is seen.
    pub fn image(&mut self, key: &str, r: Rect, make: impl FnOnce() -> Option<IWICBitmapSource>) -> bool {
        if !self.images.contains_key(key) {
            let Some(src) = make() else { return false };
            let Some(bmp) = unsafe { self.t().rt.CreateBitmapFromWicBitmap(&src, None) }.ok() else { return false };
            self.images.insert(key.to_owned(), bmp);
        }
        let t = self.t();
        let bmp = &self.images[key];
        unsafe {
            match &t.dc {
                Some(dc) => dc.DrawBitmap(bmp, Some(&r.d2d()), 1.0, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None),
                None => t.rt.DrawBitmap(bmp, Some(&r.d2d()), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None),
            }
        }
        true
    }

}
