//! Flyout panels by the dock: launcher, quick settings, background apps, Rusty settings.
//! One reusable popup window; it activates (for keyboard input) and closes when
//! it loses activation, like the Windows flyouts.
use crate::canvas::Canvas;
use crate::layout::Rect;
use crate::launcher::LHit;
use crate::quick::QHit;
use crate::settings_ui::SetHit;
use windows::Win32::Graphics::Imaging::IWICBitmapSource;
use crate::theme::Theme;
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
    /// Quick settings.
    Q(QHit),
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
