//! Direct2D/DirectWrite rendering. Draws only on WM_PAINT; no render loop.
use crate::config::{Backdrop, Edge};
use crate::icons::IconLoader;
use crate::layout::{Hit, Layout, Rect};
use crate::tasks::{IconSource, TaskModel};
use crate::status::Status;
use crate::theme::{Theme, rgba};
use std::collections::HashMap;
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows::core::{Interface, Result, w};

pub struct Frame<'a> {
    pub width: f32,
    pub height: f32,
    pub layout: &'a Layout,
    pub model: &'a TaskModel,
    pub status: &'a Status,
    /// The dock button whose flyout is open (drawn highlighted).
    pub open: Option<Hit>,
    pub hover: Option<Hit>,
    pub pressed: Option<Hit>,
    pub theme: &'a Theme,
    pub backdrop: Backdrop,
    pub edge: Edge,
    /// Dock style: no edge line, divider before the clock, bigger icons.
    pub dock: bool,
    /// False while auto-hidden: draw nothing (the window is an invisible trigger strip).
    pub visible: bool,
    pub time: &'a [u16],
    pub date: &'a [u16],
    /// Per app (group index): (making sound, muted) for the speaker badge.
    pub audio: &'a [Option<(bool, bool)>],
}

struct Target {
    rt: ID2D1HwndRenderTarget,
    dc: Option<ID2D1DeviceContext>,
    brush: ID2D1SolidColorBrush,
}

pub struct Renderer {
    factory: ID2D1Factory,
    text: IDWriteTextFormat,
    glyphs: IDWriteTextFormat,
    glyph_small: IDWriteTextFormat,
    target: Option<Target>,
    bitmaps: HashMap<IconSource, ID2D1Bitmap>,
    dpi: f32,
}

impl Renderer {
    pub fn new() -> Result<Self> {
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let text = dwrite.CreateTextFormat(
                w!("Segoe UI Variable Text"),
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                12.0,
                w!(""),
            )?;
            text.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING)?;
            text.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            let glyphs = dwrite.CreateTextFormat(
                w!("Segoe Fluent Icons"),
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                15.0,
                w!(""),
            )?;
            glyphs.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            glyphs.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            let glyph_small = dwrite.CreateTextFormat(
                w!("Segoe Fluent Icons"),
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                11.0,
                w!(""),
            )?;
            glyph_small.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            glyph_small.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            Ok(Self { factory, text, glyphs, glyph_small, target: None, bitmaps: HashMap::new(), dpi: 96.0 })
        }
    }

    pub fn set_dpi(&mut self, dpi: f32) {
        self.dpi = dpi;
        if let Some(t) = &self.target {
            unsafe { t.rt.SetDpi(dpi, dpi) };
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if let Some(t) = &self.target
            && unsafe { t.rt.Resize(&D2D_SIZE_U { width, height }) }.is_err()
        {
            self.discard();
        }
    }

    pub fn retain_bitmaps(&mut self, keep: impl Fn(&IconSource) -> bool) {
        self.bitmaps.retain(|k, _| keep(k));
    }

    fn discard(&mut self) {
        self.target = None;
        self.bitmaps.clear();
    }

    fn create_target(&self, hwnd: HWND) -> Result<Target> {
        unsafe {
            let mut rc = RECT::default();
            GetClientRect(hwnd, &mut rc)?;
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                // A 48px strip redrawn only on change renders in well under 1 ms on the CPU,
                // and skipping the GPU path keeps the D3D driver (~40 MB) out of the process.
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: self.dpi,
                dpiY: self.dpi,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd,
                pixelSize: D2D_SIZE_U { width: rc.right as u32, height: rc.bottom as u32 },
                presentOptions: D2D1_PRESENT_OPTIONS_NONE,
            };
            let rt = self.factory.CreateHwndRenderTarget(&props, &hwnd_props)?;
            // ClearType needs an opaque background; we draw over a translucent backdrop.
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = rt.CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, 1.0), None)?;
            Ok(Target { dc: rt.cast().ok(), rt, brush })
        }
    }

    pub fn draw(&mut self, hwnd: HWND, f: &Frame, icons: &mut IconLoader) {
        if self.target.is_none() {
            self.bitmaps.clear();
            self.target = self.create_target(hwnd).ok();
        }
        let Some(t) = &self.target else { return };
        let (rt, brush, theme) = (&t.rt, &t.brush, f.theme);
        let px = 96.0 / self.dpi; // one physical pixel, in DIPs

        let fill = |r: Rect, radius: f32, c: D2D1_COLOR_F| unsafe {
            brush.SetColor(&c);
            if radius > 0.0 {
                rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius }, brush);
            } else {
                rt.FillRectangle(&r.d2d(), brush);
            }
        };

        unsafe {
            rt.BeginDraw();
            if !f.visible {
                rt.Clear(Some(&rgba(0.0, 0.0, 0.0, 0.0)));
                let _ = rt.EndDraw(None, None);
                return;
            }
            rt.Clear(Some(&theme.background(f.backdrop)));
            if !f.dock {
                let line_y = if f.edge == Edge::Bottom { 0.0 } else { f.height - px };
                fill(Rect::new(0.0, line_y, f.width, px), 0.0, theme.border());
            }

            if let Some(x) = f.layout.divider {
                fill(Rect::new(x, f.height * 0.28, px.max(1.0), f.height * 0.44), 0.0, theme.border());
            }

            let bitmaps = &mut self.bitmaps;
            let mut bitmap = |src: &IconSource, wic: &mut dyn FnMut() -> Option<windows::Win32::Graphics::Imaging::IWICBitmapSource>| {
                if let Some(b) = bitmaps.get(src) {
                    return Some(b.clone());
                }
                let b = wic().and_then(|w| rt.CreateBitmapFromWicBitmap(&w, None).ok())?;
                bitmaps.insert(src.clone(), b.clone());
                Some(b)
            };
            let draw_icon = |bmp: Option<ID2D1Bitmap>, dest: Rect| match (&bmp, &t.dc) {
                (Some(b), Some(dc)) => {
                    dc.DrawBitmap(b, Some(&dest.d2d()), 1.0, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None)
                }
                (Some(b), None) => rt.DrawBitmap(b, Some(&dest.d2d()), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None),
                (None, _) => fill(dest, 4.0, theme.indicator()),
            };

            for item in &f.layout.items {
                let r = item.rect;
                let hovered = f.hover == Some(item.hit);
                let pressed = hovered && f.pressed == Some(item.hit);
                match item.hit {
                    Hit::Start => {
                        if f.open == Some(Hit::Start) {
                            fill(r, 4.0, theme.overlay(0.09));
                        } else if hovered {
                            fill(r, 4.0, theme.overlay(if pressed { 0.04 } else { 0.06 }));
                        }
                        let s = (r.w * 0.41).min(24.0) * if pressed { 0.85 } else { 1.0 };
                        let tile = Rect::new(0.0, 0.0, s / 2.0 - 0.5, s / 2.0 - 0.5);
                        let o = r.centered(s);
                        let blue = if theme.dark { rgba(0.29, 0.68, 1.0, 1.0) } else { rgba(0.0, 0.47, 0.84, 1.0) };
                        for (dx, dy) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
                            let x = o.x + dx * (tile.w + 1.0);
                            let y = o.y + dy * (tile.h + 1.0);
                            fill(Rect::new(x, y, tile.w, tile.h), 1.0, blue);
                        }
                    }
                    Hit::Group(i) => {
                        let Some(g) = f.model.groups.get(i) else { continue };
                        let active = g.windows.contains(&f.model.foreground);
                        let flashing = !active && g.windows.iter().any(|w| f.model.flashing.contains(&(w.0 as isize)));
                        let bg = match (active, hovered) {
                            (true, true) => 0.11,
                            (true, false) => 0.08,
                            (false, true) => 0.06,
                            _ => 0.0,
                        };
                        if flashing {
                            fill(r, 4.0, rgba(0.95, 0.55, 0.1, 0.6));
                        } else if bg > 0.0 {
                            fill(r, 4.0, theme.overlay(if pressed { bg * 0.6 } else { bg }));
                        }

                        let size = if f.dock { r.w * 0.72 } else { (r.w * 0.6).min(24.0) };
                        let size = size * if pressed { 0.85 } else { 1.0 };
                        let mut dest = r.centered(size);
                        dest.y -= if f.dock { 2.5 } else { 1.0 };
                        let bmp = bitmap(&g.icon, &mut || icons.get(&g.icon));
                        draw_icon(bmp, dest);

                        // Speaker badge: this app is making sound (or is muted).
                        if let Some(Some((playing, muted))) = f.audio.get(i)
                            && (*playing || *muted)
                        {
                            let d = (size * 0.42).clamp(14.0, 20.0);
                            let badge = Rect::new(dest.x + dest.w - d * 0.7, dest.y - d * 0.25, d, d);
                            fill(badge, d / 2.0, if *muted { rgba(0.45, 0.45, 0.48, 1.0) } else { theme.accent });
                            brush.SetColor(&if *muted { rgba(1.0, 1.0, 1.0, 1.0) } else { theme.on_accent() });
                            let g: Vec<u16> = (if *muted { '\u{E74F}' } else { '\u{E995}' }).to_string().encode_utf16().collect();
                            rt.DrawText(&g, &self.glyph_small, &badge.d2d(), brush, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
                        }

                        if !g.windows.is_empty() {
                            let (cx, _) = r.center();
                            let color = if active { theme.accent } else { theme.indicator() };
                            if f.dock {
                                // macOS-style dot under running apps.
                                let d = 4.0;
                                fill(Rect::new(cx - d / 2.0, r.y + r.h - d - 0.5, d, d), d / 2.0, color);
                            } else {
                                let w = if active { 16.0 } else if hovered { 10.0 } else { 6.0 };
                                fill(Rect::new(cx - w / 2.0, r.y + r.h - 4.0, w, 3.0), 1.5, color);
                            }
                        }
                    }
                    Hit::Chevron => {
                        let open = f.open == Some(Hit::Chevron);
                        let bg = if open { 0.09 } else if hovered { 0.06 } else { 0.0 };
                        let pill = Rect::new(r.x, r.y + r.h * 0.18, r.w, r.h * 0.64);
                        if bg > 0.0 {
                            fill(pill, 4.0, theme.overlay(bg));
                        }
                        brush.SetColor(&theme.text());
                        // Chevron up when closed, down when the flyout is open.
                        let g: Vec<u16> = if open { "\u{E70D}" } else { "\u{E70E}" }.encode_utf16().collect();
                        let _ = self.glyphs.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                        rt.DrawText(&g, &self.glyph_small, &pill.d2d(), brush, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
                    }
                    Hit::Quick => {
                        let open = f.open == Some(Hit::Quick);
                        let bg = if open { 0.09 } else if hovered { 0.06 } else { 0.0 };
                        let pill = Rect::new(r.x, r.y + r.h * 0.18, r.w, r.h * 0.64);
                        if bg > 0.0 {
                            fill(pill, 4.0, theme.overlay(bg));
                        }
                        brush.SetColor(&theme.text());
                        for (i, g) in f.status.dock_glyphs().into_iter().enumerate() {
                            let slot = Rect::new(r.x + 8.0 + i as f32 * crate::layout::GLYPH_W, pill.y, crate::layout::GLYPH_W, pill.h);
                            let g: Vec<u16> = g.to_string().encode_utf16().collect();
                            rt.DrawText(&g, &self.glyphs, &slot.d2d(), brush, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
                        }
                    }
                    Hit::Clock => {
                        if hovered {
                            fill(Rect::new(r.x, r.y + r.h * 0.18, r.w, r.h * 0.64), 4.0, theme.overlay(0.06));
                        }
                        brush.SetColor(&theme.text());
                        let half = r.h / 2.0;
                        let inner = Rect::new(r.x, r.y, r.w - 8.0, half);
                        let _ = self.text.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_FAR);
                        rt.DrawText(f.time, &self.text, &inner.d2d(), brush, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
                        let inner = Rect::new(r.x, r.y + half + 1.0, r.w - 8.0, half - 1.0);
                        let _ = self.text.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
                        rt.DrawText(f.date, &self.text, &inner.d2d(), brush, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
                    }
                }
            }

            if let Err(e) = rt.EndDraw(None, None)
                && e.code() == D2DERR_RECREATE_TARGET
            {
                self.discard();
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
        }
    }
}
