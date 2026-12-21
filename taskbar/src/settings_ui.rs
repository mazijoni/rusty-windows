//! Rusty settings panel: theme, accent, corners, backdrop, dock and system options.
//! Every change applies immediately and is saved to the config file.
use crate::canvas::{Align, Canvas, Font};
use crate::config::{Backdrop, Config, Corners, Edge, Style};
use crate::layout::Rect;
use crate::theme::{ACCENTS, PRESETS, Theme, hex};

pub const W: f32 = 560.0;
const PAD: f32 = 24.0;
const ROW_H: f32 = 40.0;
const THEME_ROW_H: f32 = 52.0;
const SECTION_H: f32 = 34.0;
const TITLE_H: f32 = 58.0;
const FOOTER_H: f32 = 56.0;
const SWATCH: f32 = 30.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Toggle {
    Autohide,
    Clock,
    HideTaskbar,
    Launcher,
    Tray,
    Previews,
    Running,
    Clipboard,
    Autostart,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetHit {
    Close,
    Theme(usize),
    /// None = the theme's own / Windows accent.
    Accent(Option<usize>),
    Corners(Corners),
    Backdrop(Backdrop),
    Style(Style),
    Size(u32),
    Edge(Edge),
    Toggle(Toggle),
    /// true = Arke, false = File Explorer.
    FileManager(bool),
    EditConfig,
}

enum Row {
    Section(&'static str),
    Theme,
    Accent,
    Segments(&'static str, Vec<(&'static str, SetHit)>),
    Switch(&'static str, &'static str, Toggle),
}

fn rows() -> Vec<Row> {
    let mut rows = vec![
        Row::Section("Appearance"),
        Row::Theme,
        Row::Accent,
        Row::Segments(
            "Corners",
            vec![("Sharp", SetHit::Corners(Corners::Sharp)), ("Soft", SetHit::Corners(Corners::Soft)), ("Round", SetHit::Corners(Corners::Round))],
        ),
        Row::Segments(
            "Background",
            vec![
                ("Acrylic", SetHit::Backdrop(Backdrop::Acrylic)),
                ("Blur", SetHit::Backdrop(Backdrop::Blur)),
                ("Solid", SetHit::Backdrop(Backdrop::Solid)),
            ],
        ),
        Row::Section("Dock"),
        Row::Segments("Style", vec![("Floating dock", SetHit::Style(Style::Dock)), ("Full-width bar", SetHit::Style(Style::Bar))]),
        Row::Segments("Size", vec![("Small", SetHit::Size(48)), ("Medium", SetHit::Size(60)), ("Large", SetHit::Size(72))]),
        Row::Segments("Position", vec![("Bottom", SetHit::Edge(Edge::Bottom)), ("Top", SetHit::Edge(Edge::Top))]),
        Row::Switch("Auto-hide", "Slide away when not in use", Toggle::Autohide),
        Row::Switch("Clock", "", Toggle::Clock),
        Row::Switch("Background apps button", "The ^ with tray icons", Toggle::Tray),
        Row::Switch("Running apps", "Show apps that aren't pinned", Toggle::Running),
        Row::Switch("Window previews", "Hover an app; rest on one to see only it", Toggle::Previews),
        Row::Section("System"),
        Row::Switch("Hide the Windows taskbar", "", Toggle::HideTaskbar),
        Row::Switch("Windows key opens the launcher", "Win+A quick settings, Win+1\u{2026}9 dock apps", Toggle::Launcher),
        Row::Switch("Clipboard history", "Win+V; text only, forgotten when you sign out", Toggle::Clipboard),
        Row::Switch("Start with Windows", "", Toggle::Autostart),
    ];
    // Only offer Arke when it's installed (any other program: `file_manager` in the config file).
    if crate::files::arke_path().is_some() {
        let at = rows.len() - 1;
        rows.insert(at, Row::Segments("File manager", vec![("File Explorer", SetHit::FileManager(false)), ("Arke", SetHit::FileManager(true))]));
    }
    rows
}

fn row_h(r: &Row) -> f32 {
    match r {
        Row::Section(_) => SECTION_H,
        Row::Theme => THEME_ROW_H,
        _ => ROW_H,
    }
}

pub fn height() -> f32 {
    TITLE_H + rows().iter().map(row_h).sum::<f32>() + 8.0 + FOOTER_H
}

fn segment_widths(c: &mut Canvas, segs: &[(&str, SetHit)]) -> Vec<f32> {
    segs.iter().map(|(label, _)| c.measure(label, Font::Text, 12.0) + 26.0).collect()
}

/// Hit areas. Needs the canvas to measure segment labels.
pub fn items(c: &mut Canvas) -> Vec<(Rect, SetHit)> {
    let mut out = vec![(Rect::new(W - 52.0, 12.0, 36.0, 34.0), SetHit::Close)];
    let mut y = TITLE_H;
    for row in rows() {
        let h = row_h(&row);
        let right = W - PAD;
        match &row {
            Row::Theme => {
                let n = PRESETS.len() as f32;
                for i in 0..PRESETS.len() {
                    let x = right - (n - i as f32) * SWATCH;
                    out.push((Rect::new(x, y + (h - SWATCH) / 2.0, SWATCH, SWATCH), SetHit::Theme(i)));
                }
            }
            Row::Accent => {
                let n = ACCENTS.len() as f32;
                for i in 0..ACCENTS.len() {
                    let x = right - (n - i as f32) * 26.0;
                    out.push((Rect::new(x, y + (h - 26.0) / 2.0, 26.0, 26.0), SetHit::Accent(Some(i))));
                }
                let auto_w = 62.0;
                out.push((Rect::new(right - n * 26.0 - auto_w - 8.0, y + (h - 24.0) / 2.0, auto_w, 24.0), SetHit::Accent(None)));
            }
            Row::Segments(_, segs) => {
                let widths = segment_widths(c, segs);
                let mut x = right - widths.iter().sum::<f32>();
                for ((_, hit), w) in segs.iter().zip(widths) {
                    out.push((Rect::new(x, y + (h - 28.0) / 2.0, w, 28.0), *hit));
                    x += w;
                }
            }
            Row::Switch(_, _, t) => {
                out.push((Rect::new(PAD - 8.0, y, W - 2.0 * PAD + 16.0, h), SetHit::Toggle(*t)));
            }
            Row::Section(_) => {}
        }
        y += h;
    }
    out.push((Rect::new(PAD - 8.0, height() - FOOTER_H + 12.0, 150.0, 32.0), SetHit::EditConfig));
    out
}

pub fn toggle_on(cfg: &Config, autostart: bool, t: Toggle) -> bool {
    match t {
        Toggle::Autohide => cfg.autohide,
        Toggle::Clock => cfg.show_clock,
        Toggle::HideTaskbar => cfg.hide_system_taskbar,
        Toggle::Launcher => cfg.custom_start_menu,
        Toggle::Tray => cfg.system_tray,
        Toggle::Previews => cfg.window_previews,
        Toggle::Running => cfg.running_apps,
        Toggle::Clipboard => cfg.clipboard_history,
        Toggle::Autostart => autostart,
    }
}

fn selected(cfg: &Config, hit: SetHit) -> bool {
    match hit {
        SetHit::Theme(i) => PRESETS[i].id.eq_ignore_ascii_case(&cfg.theme),
        SetHit::Accent(None) => cfg.accent.eq_ignore_ascii_case("system"),
        SetHit::Accent(Some(i)) => crate::theme::parse_hex(&cfg.accent).is_some_and(|c| crate::theme::to_hex(c) == crate::theme::to_hex(hex(ACCENTS[i]))),
        SetHit::Corners(v) => cfg.corners == v,
        SetHit::Backdrop(v) => cfg.backdrop == v,
        SetHit::Style(v) => cfg.style == v,
        SetHit::Size(h) => cfg.height() == h,
        SetHit::Edge(v) => cfg.edge == v,
        SetHit::FileManager(arke) => cfg.file_manager.eq_ignore_ascii_case("arke") == arke && (arke || cfg.file_manager.eq_ignore_ascii_case("explorer")),
        _ => false,
    }
}

/// Apply a click to the config. Returns false for things the app handles itself.
pub fn apply(cfg: &mut Config, hit: SetHit) -> bool {
    match hit {
        SetHit::Theme(i) => cfg.theme = PRESETS[i].id.to_string(),
        SetHit::Accent(None) => cfg.accent = "system".into(),
        SetHit::Accent(Some(i)) => cfg.accent = crate::theme::to_hex(hex(ACCENTS[i])),
        SetHit::Corners(v) => cfg.corners = v,
        SetHit::Backdrop(v) => cfg.backdrop = v,
        SetHit::Style(v) => {
            cfg.style = v;
            cfg.height = None;
        }
        SetHit::Size(h) => cfg.height = Some(h),
        SetHit::Edge(v) => cfg.edge = v,
        SetHit::FileManager(arke) => cfg.file_manager = if arke { "arke" } else { "explorer" }.into(),
        SetHit::Toggle(Toggle::Autohide) => cfg.autohide = !cfg.autohide,
        SetHit::Toggle(Toggle::Clock) => cfg.show_clock = !cfg.show_clock,
        SetHit::Toggle(Toggle::HideTaskbar) => cfg.hide_system_taskbar = !cfg.hide_system_taskbar,
        SetHit::Toggle(Toggle::Launcher) => cfg.custom_start_menu = !cfg.custom_start_menu,
        SetHit::Toggle(Toggle::Tray) => cfg.system_tray = !cfg.system_tray,
        SetHit::Toggle(Toggle::Previews) => cfg.window_previews = !cfg.window_previews,
        SetHit::Toggle(Toggle::Running) => cfg.running_apps = !cfg.running_apps,
        SetHit::Toggle(Toggle::Clipboard) => cfg.clipboard_history = !cfg.clipboard_history,
        SetHit::Toggle(Toggle::Autostart) | SetHit::Close | SetHit::EditConfig => return false,
    }
    true
}

pub fn tooltip(hit: SetHit) -> Option<String> {
    match hit {
        SetHit::Theme(i) => Some(PRESETS[i].name.to_string()),
        SetHit::Accent(Some(i)) => Some(crate::theme::to_hex(hex(ACCENTS[i]))),
        _ => None,
    }
}

pub fn draw(c: &mut Canvas, theme: &Theme, cfg: &Config, autostart: bool, hover: Option<SetHit>) {
    let text = theme.text();
    let dim = theme.dim_text();
    let r = theme.radius();
    let items = items(c);
    let h_total = height();

    c.text("Rusty settings", Rect::new(PAD, 0.0, 300.0, TITLE_H), Font::Semibold, 17.0, text, Align::Left);

    // Row labels and section headers.
    let mut y = TITLE_H;
    for row in rows() {
        let h = row_h(&row);
        match &row {
            Row::Section(name) => {
                c.text(name, Rect::new(PAD, y + 8.0, 300.0, h - 8.0), Font::Semibold, 12.0, theme.accent, Align::Left);
            }
            Row::Theme => {
                let name = PRESETS.iter().find(|p| p.id.eq_ignore_ascii_case(&cfg.theme)).map_or("Windows", |p| p.name);
                c.text("Theme", Rect::new(PAD, y + 6.0, 140.0, 22.0), Font::Text, 13.0, text, Align::Left);
                c.text(name, Rect::new(PAD, y + 26.0, 140.0, 18.0), Font::Text, 11.0, dim, Align::Left);
            }
            Row::Accent => c.text("Accent", Rect::new(PAD, y, 140.0, h), Font::Text, 13.0, text, Align::Left),
            Row::Segments(label, _) => c.text(label, Rect::new(PAD, y, 140.0, h), Font::Text, 13.0, text, Align::Left),
            Row::Switch(label, sub, _) => {
                if sub.is_empty() {
                    c.text(label, Rect::new(PAD, y, 330.0, h), Font::Text, 13.0, text, Align::Left);
                } else {
                    c.text(label, Rect::new(PAD, y + 2.0, 330.0, 20.0), Font::Text, 13.0, text, Align::Left);
                    c.text(sub, Rect::new(PAD, y + 20.0, 330.0, 16.0), Font::Text, 11.0, dim, Align::Left);
                }
            }
        }
        y += h;
    }

    // Segment groups get a shared track behind them.
    let mut tracks: Vec<Rect> = Vec::new();
    for (rect, hit) in &items {
        if matches!(hit, SetHit::Corners(_) | SetHit::Backdrop(_) | SetHit::Style(_) | SetHit::Size(_) | SetHit::Edge(_)) {
            match tracks.last_mut() {
                Some(t) if (t.y - rect.y).abs() < 0.5 && (t.x + t.w - rect.x).abs() < 0.5 => t.w += rect.w,
                _ => tracks.push(*rect),
            }
        }
    }
    for t in tracks {
        c.fill(t, r, theme.overlay(0.06));
    }

    for (rect, hit) in items {
        let hovered = hover == Some(hit);
        let sel = selected(cfg, hit);
        match hit {
            SetHit::Close => {
                if hovered {
                    c.fill(rect, r, theme.overlay(0.08));
                }
                c.glyph('\u{E8BB}', rect, 11.0, text);
            }
            SetHit::Theme(i) => {
                let p = &PRESETS[i];
                let (cx, cy) = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
                if sel {
                    c.circle(cx, cy, 14.0, theme.accent);
                } else if hovered {
                    c.circle(cx, cy, 14.0, theme.overlay(0.25));
                }
                c.circle(cx, cy, 11.5, theme.border());
                c.circle(cx, cy, 11.0, hex(p.bg));
                let accent = if p.id == "windows" && cfg.theme == "windows" { theme.accent } else { hex(p.accent) };
                c.circle(cx, cy, 4.5, accent);
            }
            SetHit::Accent(None) => {
                let fill = if sel { theme.accent } else if hovered { theme.overlay(0.12) } else { theme.overlay(0.06) };
                c.fill(rect, 12.0_f32.min(r * 2.0).max(3.0), fill);
                c.text("Auto", rect, Font::Text, 12.0, if sel { theme.on_accent() } else { text }, Align::Center);
            }
            SetHit::Accent(Some(i)) => {
                let (cx, cy) = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
                if sel {
                    c.circle(cx, cy, 12.0, text);
                } else if hovered {
                    c.circle(cx, cy, 12.0, theme.overlay(0.3));
                }
                c.circle(cx, cy, 9.0, hex(ACCENTS[i]));
            }
            SetHit::Corners(_) | SetHit::Backdrop(_) | SetHit::Style(_) | SetHit::Size(_) | SetHit::Edge(_) | SetHit::FileManager(_) => {
                let label = rows()
                    .into_iter()
                    .find_map(|row| match row {
                        Row::Segments(_, segs) => segs.into_iter().find(|(_, h)| *h == hit).map(|(l, _)| l),
                        _ => None,
                    })
                    .unwrap_or("");
                let inner = Rect::new(rect.x + 2.0, rect.y + 2.0, rect.w - 4.0, rect.h - 4.0);
                if sel {
                    c.fill(inner, (r - 1.0).max(1.0), theme.accent);
                } else if hovered {
                    c.fill(inner, (r - 1.0).max(1.0), theme.overlay(0.08));
                }
                c.text(label, rect, Font::Text, 12.0, if sel { theme.on_accent() } else { text }, Align::Center);
            }
            SetHit::Toggle(t) => {
                if hovered {
                    c.fill(rect, r, theme.overlay(0.04));
                }
                let on = toggle_on(cfg, autostart, t);
                let sw = Rect::new(rect.x + rect.w - 8.0 - 42.0, rect.y + (rect.h - 22.0) / 2.0, 42.0, 22.0);
                if on {
                    c.fill(sw, 11.0, theme.accent);
                    c.circle(sw.x + sw.w - 11.0, sw.y + 11.0, 7.0, theme.on_accent());
                } else {
                    c.stroke(sw, 11.0, theme.indicator(), 1.2);
                    c.circle(sw.x + 11.0, sw.y + 11.0, 6.0, theme.indicator());
                }
            }
            SetHit::EditConfig => {
                c.fill(rect, r, theme.overlay(if hovered { 0.12 } else { 0.07 }));
                c.glyph('\u{E70F}', Rect::new(rect.x + 4.0, rect.y, 28.0, rect.h), 12.0, text);
                c.text("Edit config file", Rect::new(rect.x + 30.0, rect.y, rect.w - 34.0, rect.h), Font::Text, 12.0, text, Align::Left);
            }
        }
    }

    // Footer.
    c.fill(Rect::new(0.0, h_total - FOOTER_H, W, 1.0), 0.0, theme.border());
    let version = concat!("Rusty Taskbar ", env!("CARGO_PKG_VERSION"));
    c.text(version, Rect::new(W - PAD - 200.0, h_total - FOOTER_H, 200.0, FOOTER_H), Font::Text, 11.0, dim, Align::Right);
}
