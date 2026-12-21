//! Flyout panels above the dock: Start menu, quick settings, background apps.
//! One reusable popup window; it activates (for keyboard input) and closes when
//! it loses activation, like the Windows flyouts.
use crate::canvas::{Align, Canvas, Font};
use crate::layout::Rect;
use crate::launcher::LHit;
use crate::media::MediaInfo;
use crate::settings_ui::SetHit;
use windows::Win32::Graphics::Imaging::IWICBitmapSource;
use crate::status::Status;
use crate::theme::{Theme, rgba};
use crate::tray::TrayItem;
use windows::Win32::Foundation::{HINSTANCE, HWND, RECT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

pub const CLASS: PCWSTR = w!("RustyTaskbarFlyout");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Launcher,
    Tray,
    Quick,
    Settings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FHit {
    /// Rusty's own entry among the background apps.
    Rusty,
    Tray(usize),
    Wifi,
    Bluetooth,
    Settings,
    Mute,
    Slider,
    Device,
    Network,
    MediaPrev,
    MediaPlay,
    MediaNext,
    Launch(LHit),
    Set(SetHit),
}

pub struct Flyout {
    pub hwnd: HWND,
    pub canvas: Canvas,
    pub kind: Option<Kind>,
    /// Size in DIPs.
    pub size: (f32, f32),
    pub rect: RECT,
    pub hover: Option<FHit>,
    pub pressed: Option<FHit>,
    pub dragging: bool,
    pub tracking: bool,
    /// Hit areas of the settings panel (they depend on measured text).
    pub set_items: Vec<(Rect, SetHit)>,
}

impl Flyout {
    pub fn create(owner: HWND, wndproc: WNDPROC) -> Option<Self> {
        unsafe {
            let hinstance: HINSTANCE = GetModuleHandleW(None).ok()?.into();
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style: CS_DBLCLKS,
                lpfnWndProc: wndproc,
                hInstance: hinstance,
                hCursor: LoadCursorW(None, IDC_ARROW).ok()?,
                lpszClassName: CLASS,
                ..Default::default()
            };
            RegisterClassExW(&class);
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                CLASS,
                w!("Rusty Taskbar"),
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
                canvas: Canvas::new().ok()?,
                kind: None,
                size: (0.0, 0.0),
                rect: RECT::default(),
                hover: None,
                pressed: None,
                dragging: false,
                tracking: false,
                set_items: Vec::new(),
            })
        }
    }
}

// ---------------- background apps (tray overflow) ----------------

const CELL: f32 = 40.0;
const TRAY_PAD: f32 = 8.0;

fn tray_cols(n: usize) -> usize {
    n.clamp(1, 6)
}

/// `n` = number of app tray icons; Rusty's own icon comes first.
pub fn tray_size(n: usize) -> (f32, f32) {
    let n = n + 1;
    let cols = tray_cols(n);
    let rows = n.div_ceil(cols).max(1);
    (cols as f32 * CELL + 2.0 * TRAY_PAD, rows as f32 * CELL + 2.0 * TRAY_PAD)
}

pub fn tray_items(n: usize) -> Vec<(Rect, FHit)> {
    let cols = tray_cols(n + 1);
    (0..=n)
        .map(|i| {
            let (row, col) = (i / cols, i % cols);
            let hit = if i == 0 { FHit::Rusty } else { FHit::Tray(i - 1) };
            (Rect::new(TRAY_PAD + col as f32 * CELL, TRAY_PAD + row as f32 * CELL, CELL, CELL), hit)
        })
        .collect()
}

pub fn draw_tray(
    c: &mut Canvas,
    theme: &Theme,
    items: &[TrayItem],
    rusty_icon: Option<IWICBitmapSource>,
    hover: Option<FHit>,
    pressed: Option<FHit>,
) {
    for (r, hit) in tray_items(items.len()) {
        if hover == Some(hit) {
            let a = if pressed == Some(hit) { 0.04 } else { 0.08 };
            c.fill(Rect::new(r.x + 2.0, r.y + 2.0, r.w - 4.0, r.h - 4.0), theme.radius(), theme.overlay(a));
        }
        let s = if pressed == Some(hit) { 16.0 } else { 18.0 };
        match hit {
            FHit::Rusty => {
                let icon = rusty_icon.clone();
                if !c.image("rusty", r.centered(s), || icon) {
                    c.glyph('\u{E713}', r, 14.0, theme.text());
                }
            }
            FHit::Tray(i) => {
                let item = &items[i];
                let icon = item.icon.clone();
                c.image(&format!("tray:{}", item.icon_id), r.centered(s), || icon);
            }
            _ => {}
        }
    }
}

// ---------------- quick settings ----------------

pub const QUICK_W: f32 = 360.0;
const QUICK_H: f32 = 262.0;
/// Room for the now-playing card.
const MEDIA_H: f32 = 80.0;
const MEDIA_Y: f32 = 204.0;

pub fn quick_height(media: bool) -> f32 {
    QUICK_H + if media { MEDIA_H } else { 0.0 }
}
const TILE_W: f32 = 100.0;
const TILE_GAP: f32 = 14.0;
const SLIDER_X0: f32 = 62.0;
const SLIDER_X1: f32 = QUICK_W - 64.0;
const VOLUME_Y: f32 = 112.0;

pub fn quick_items(s: &Status, media: bool) -> Vec<(Rect, FHit)> {
    let h = quick_height(media);
    let mut tiles = Vec::new();
    if s.wifi_radio.is_some() {
        tiles.push(FHit::Wifi);
    }
    if s.bt_radio.is_some() {
        tiles.push(FHit::Bluetooth);
    }
    tiles.push(FHit::Settings);
    let mut items: Vec<(Rect, FHit)> = tiles
        .into_iter()
        .enumerate()
        .map(|(i, h)| (Rect::new(18.0 + i as f32 * (TILE_W + TILE_GAP), 18.0, TILE_W, 52.0), h))
        .collect();
    items.push((Rect::new(14.0, VOLUME_Y, 40.0, 40.0), FHit::Mute));
    items.push((Rect::new(SLIDER_X0 - 10.0, VOLUME_Y, SLIDER_X1 - SLIDER_X0 + 20.0, 40.0), FHit::Slider));
    items.push((Rect::new(14.0, 160.0, QUICK_W - 28.0, 36.0), FHit::Device));
    if media {
        for (i, hit) in [FHit::MediaPrev, FHit::MediaPlay, FHit::MediaNext].into_iter().enumerate() {
            items.push((Rect::new(QUICK_W - 24.0 - 3.0 * 38.0 + i as f32 * 38.0, MEDIA_Y + 18.0, 36.0, 36.0), hit));
        }
    }
    items.push((Rect::new(14.0, h - 52.0, QUICK_W - 80.0, 40.0), FHit::Network));
    items
}

/// Volume for a pointer x position on the slider.
pub fn slider_value(x: f32) -> f32 {
    ((x - SLIDER_X0) / (SLIDER_X1 - SLIDER_X0)).clamp(0.0, 1.0)
}

pub fn draw_quick(
    c: &mut Canvas,
    theme: &Theme,
    s: &Status,
    media: Option<&MediaInfo>,
    art: Option<IWICBitmapSource>,
    hover: Option<FHit>,
    pressed: Option<FHit>,
) {
    let h = quick_height(media.is_some());
    let text = theme.text();
    let dim = theme.dim_text();
    let on_accent = theme.on_accent();
    let rad = theme.radius();

    // Now playing.
    if let Some(m) = media {
        let card = Rect::new(14.0, MEDIA_Y, QUICK_W - 28.0, MEDIA_H - 12.0);
        c.fill(card, rad, theme.overlay(0.05));
        let art_r = Rect::new(card.x + 10.0, card.y + 9.0, 50.0, 50.0);
        let has_art = match art {
            Some(src) => c.image(&format!("art:{}", m.art_key), art_r, || Some(src)),
            None => false,
        };
        if !has_art {
            c.fill(art_r, rad.min(6.0), theme.overlay(0.08));
            c.glyph('\u{E8D6}', art_r, 18.0, dim);
        }
        let tx = art_r.x + art_r.w + 12.0;
        let tw = QUICK_W - 24.0 - 3.0 * 38.0 - tx - 6.0;
        c.text(&m.title, Rect::new(tx, card.y + 14.0, tw, 20.0), Font::Semibold, 13.0, text, Align::Left);
        c.text(&m.artist, Rect::new(tx, card.y + 34.0, tw, 18.0), Font::Text, 12.0, dim, Align::Left);
    }

    for (r, hit) in quick_items(s, media.is_some()) {
        let hovered = hover == Some(hit);
        let pressed = pressed == Some(hit);
        match hit {
            FHit::Wifi | FHit::Bluetooth | FHit::Settings => {
                let (on, glyph, label) = match hit {
                    FHit::Wifi => (s.wifi_radio == Some(true), '\u{E701}', "Wi-Fi"),
                    FHit::Bluetooth => (s.bt_radio == Some(true), '\u{E702}', "Bluetooth"),
                    _ => (false, '\u{E713}', "All settings"),
                };
                let mut fill = if on { theme.accent } else { theme.overlay(0.08) };
                if hovered {
                    fill.a *= if on { 0.88 } else { 1.5 };
                }
                if pressed {
                    fill.a *= 0.8;
                }
                c.fill(r, rad, fill);
                if !on {
                    c.stroke(r, rad, theme.border(), 1.0);
                }
                c.glyph(glyph, r, 16.0, if on { on_accent } else { text });
                c.text(label, Rect::new(r.x - 6.0, r.y + r.h + 4.0, r.w + 12.0, 20.0), Font::Text, 12.0, text, Align::Center);
            }
            FHit::Mute => {
                if hovered {
                    c.fill(r, rad, theme.overlay(0.08));
                }
                c.glyph(s.volume_glyph(), r, 16.0, text);
            }
            FHit::Slider => {
                let cy = r.y + r.h / 2.0;
                let v = if s.muted { 0.0 } else { s.volume };
                let x = SLIDER_X0 + (SLIDER_X1 - SLIDER_X0) * v;
                c.fill(Rect::new(SLIDER_X0, cy - 2.0, SLIDER_X1 - SLIDER_X0, 4.0), 2.0, theme.overlay(0.2));
                c.fill(Rect::new(SLIDER_X0, cy - 2.0, x - SLIDER_X0, 4.0), 2.0, theme.accent);
                c.circle(x, cy, 10.0, if theme.dark { rgba(0.27, 0.27, 0.27, 1.0) } else { rgba(1.0, 1.0, 1.0, 1.0) });
                c.circle(x, cy, if hovered || pressed { 7.0 } else { 5.5 }, theme.accent);
                let pct = format!("{}", (s.volume * 100.0).round() as i32);
                c.text(&pct, Rect::new(SLIDER_X1 + 12.0, r.y, 40.0, r.h), Font::Text, 13.0, text, Align::Center);
            }
            FHit::Device => {
                if hovered {
                    c.fill(r, rad, theme.overlay(0.06));
                }
                c.glyph('\u{E7F5}', Rect::new(r.x, r.y, 40.0, r.h), 14.0, dim);
                let name = if s.has_audio { s.device.as_str() } else { "No audio device" };
                c.text(name, Rect::new(r.x + 40.0, r.y, r.w - 64.0, r.h), Font::Text, 12.0, dim, Align::Left);
                c.glyph('\u{E76C}', Rect::new(r.x + r.w - 30.0, r.y, 24.0, r.h), 10.0, dim);
            }
            FHit::MediaPrev | FHit::MediaPlay | FHit::MediaNext => {
                let m = media.cloned().unwrap_or_default();
                let (glyph, enabled) = match hit {
                    FHit::MediaPrev => ('\u{E892}', m.can_prev),
                    FHit::MediaNext => ('\u{E893}', m.can_next),
                    _ => (if m.playing { '\u{E769}' } else { '\u{E768}' }, true),
                };
                if hovered && enabled {
                    c.fill(r, rad, theme.overlay(if pressed { 0.05 } else { 0.09 }));
                }
                let color = if enabled { text } else { theme.overlay(0.3) };
                c.glyph(glyph, r, if hit == FHit::MediaPlay { 16.0 } else { 13.0 }, color);
            }
            FHit::Network => {
                if hovered {
                    c.fill(r, rad, theme.overlay(0.06));
                }
                c.glyph(s.net_glyph(), Rect::new(r.x, r.y, 40.0, r.h), 15.0, text);
                c.text(&s.net_label(), Rect::new(r.x + 40.0, r.y, r.w - 44.0, r.h), Font::Text, 12.0, text, Align::Left);
            }
            _ => {}
        }
    }

    // Footer strip with battery on the right.
    c.fill(Rect::new(0.0, h - 64.0, QUICK_W, 1.0), 0.0, theme.border());
    if let (Some((pct, _)), Some(g)) = (s.battery, s.battery_glyph()) {
        let r = Rect::new(QUICK_W - 66.0, h - 52.0, 56.0, 40.0);
        c.glyph(g, Rect::new(r.x, r.y, 22.0, r.h), 15.0, text);
        c.text(&format!("{pct}%"), Rect::new(r.x + 22.0, r.y, 34.0, r.h), Font::Text, 12.0, text, Align::Left);
    }
}
