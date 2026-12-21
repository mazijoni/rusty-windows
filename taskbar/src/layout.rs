//! Pure layout math, in DIPs.
use crate::config::Alignment;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Start,
    Group(usize),
    /// Opens the background-apps flyout.
    Chevron,
    /// Network / volume / battery status; opens quick settings.
    Quick,
    Clock,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
    pub fn center(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
    /// Square of side `s` centered in this rect.
    pub fn centered(&self, s: f32) -> Rect {
        let (cx, cy) = self.center();
        Rect::new(cx - s / 2.0, cy - s / 2.0, s, s)
    }
    pub fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.x, top: self.y, right: self.x + self.w, bottom: self.y + self.h }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct LayoutItem {
    pub rect: Rect,
    pub hit: Hit,
}

/// What goes in the dock/bar.
#[derive(Clone, Copy, Debug)]
pub struct Content {
    pub groups: usize,
    pub chevron: bool,
    /// Number of status glyphs (0 = no status button).
    pub status_glyphs: usize,
    pub clock: bool,
}

impl Content {
    fn has_right(&self) -> bool {
        self.chevron || self.status_glyphs > 0 || self.clock
    }
    fn quick_w(&self) -> f32 {
        if self.status_glyphs == 0 { 0.0 } else { 16.0 + self.status_glyphs as f32 * GLYPH_W }
    }
    fn right_width(&self) -> f32 {
        (if self.chevron { CHEVRON_W + GAP } else { 0.0 }) + self.quick_w() + if self.clock { GAP + CLOCK_W } else { 0.0 }
    }
}

#[derive(Debug, Default)]
pub struct Layout {
    pub items: Vec<LayoutItem>,
    /// X of the divider line between apps and the tray/clock (dock only).
    pub divider: Option<f32>,
}

const GAP: f32 = 4.0;
const MARGIN: f32 = 12.0;
const CLOCK_W: f32 = 76.0;
const CHEVRON_W: f32 = 32.0;
pub const GLYPH_W: f32 = 22.0;
const DOCK_PAD: f32 = 6.0;
const DIVIDER: f32 = 13.0;

/// Background-apps chevron, status button, clock: left to right from `x`.
fn push_right(items: &mut Vec<LayoutItem>, mut x: f32, y: f32, h: f32, c: &Content) -> f32 {
    if c.chevron {
        items.push(LayoutItem { rect: Rect::new(x, y, CHEVRON_W, h), hit: Hit::Chevron });
        x += CHEVRON_W + GAP;
    }
    if c.status_glyphs > 0 {
        items.push(LayoutItem { rect: Rect::new(x, y, c.quick_w(), h), hit: Hit::Quick });
        x += c.quick_w();
    }
    if c.clock {
        x += GAP;
        items.push(LayoutItem { rect: Rect::new(x, y, CLOCK_W, h), hit: Hit::Clock });
        x += CLOCK_W;
    }
    x
}

/// Full-width bar: start + apps (centered or left), tray/quick/clock on the right.
pub fn bar(width: f32, height: f32, align: Alignment, c: &Content) -> Layout {
    let mut items = Vec::with_capacity(c.groups + 4);
    let right = width - GAP - c.right_width();
    push_right(&mut items, right, GAP, height - 2.0 * GAP, c);

    let slots = (c.groups + 1) as f32;
    let mut btn = (height - 8.0).clamp(24.0, 44.0);
    let avail = (right - 2.0 * MARGIN).max(btn);
    if slots * (btn + GAP) - GAP > avail {
        btn = ((avail + GAP) / slots - GAP).max(16.0);
    }
    let strip = slots * (btn + GAP) - GAP;
    let x0 = match align {
        Alignment::Center => ((width - strip) / 2.0).min(right - MARGIN - strip).max(MARGIN),
        Alignment::Left => MARGIN,
    };
    let y = (height - btn) / 2.0;
    for i in 0..=c.groups {
        let hit = if i == 0 { Hit::Start } else { Hit::Group(i - 1) };
        items.push(LayoutItem { rect: Rect::new(x0 + i as f32 * (btn + GAP), y, btn, btn), hit });
    }
    Layout { items, divider: None }
}

/// Dock: sized to its content. Returns (width, layout); buttons shrink to fit `max_width`.
pub fn dock(height: f32, max_width: f32, c: &Content) -> (f32, Layout) {
    let slots = (c.groups + 1) as f32;
    let fixed = 2.0 * DOCK_PAD + if c.has_right() { DIVIDER + c.right_width() } else { 0.0 };
    let mut btn = height - 2.0 * DOCK_PAD;
    if slots * (btn + GAP) - GAP + fixed > max_width {
        btn = ((max_width - fixed + GAP) / slots - GAP).max(16.0);
    }
    let y = (height - btn) / 2.0;
    let mut items = Vec::with_capacity(c.groups + 4);
    let mut x = DOCK_PAD;
    for i in 0..=c.groups {
        let hit = if i == 0 { Hit::Start } else { Hit::Group(i - 1) };
        items.push(LayoutItem { rect: Rect::new(x, y, btn, btn), hit });
        x += btn + GAP;
    }
    x -= GAP;
    let mut divider = None;
    if c.has_right() {
        divider = Some(x + DIVIDER / 2.0);
        x = push_right(&mut items, x + DIVIDER, y, btn, c);
    }
    (x + DOCK_PAD, Layout { items, divider })
}
