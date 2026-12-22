//! Quick settings (Win+A): toggles, volume and what's playing on the main page, with
//! Wi-Fi, Bluetooth and Sound pages behind the tiles' arrows, like Windows' own panel.
use crate::audio::{AppAudio, Output};
use crate::bluetooth::{self, BtState};
use crate::canvas::{Align, Canvas, Font};
use crate::launcher::POWER;
use crate::layout::Rect;
use crate::media::MediaInfo;
use crate::status::Status;
use crate::theme::{Theme, rgba};
use crate::wifi::WifiState;
use windows::Win32::Graphics::Imaging::IWICBitmapSource;

pub const W: f32 = 360.0;
const PAD: f32 = 14.0;
const TILE_W: f32 = 100.0;
const TILE_H: f32 = 52.0;
const TILE_GAP: f32 = 14.0;
const TILE_ROW: f32 = 82.0;
const MORE_W: f32 = 30.0;
const VOLUME_Y: f32 = 190.0;
const SLIDER_X0: f32 = 62.0;
const SLIDER_X1: f32 = W - 104.0;
const MEDIA_Y: f32 = 244.0;
const MEDIA_H: f32 = 80.0;
const FOOTER_H: f32 = 64.0;
const HEADER_H: f32 = 52.0;
const PAGE_FOOTER_H: f32 = 48.0;
const ROW_H: f32 = 44.0;
const SECTION_H: f32 = 30.0;
const LIST_MAX: f32 = 400.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Main,
    Wifi,
    Bluetooth,
    Sound,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tile {
    Wifi,
    Bluetooth,
    DarkMode,
    Mic,
    Awake,
    Project,
}

const TILES: [Tile; 6] = [Tile::Wifi, Tile::Bluetooth, Tile::DarkMode, Tile::Mic, Tile::Awake, Tile::Project];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QHit {
    Tile(Tile),
    /// The arrow on a tile: open its page.
    More(Tile),
    Mute,
    Slider,
    /// Arrow beside the volume slider: the Sound page.
    SoundMore,
    MediaPrev,
    MediaPlay,
    MediaNext,
    Network,
    Settings,
    /// Power button in the footer: swaps the footer for the power buttons (and back).
    Power,
    /// One of the power buttons; index into `launcher::POWER`.
    PowerCmd(usize),
    Back,
    /// The on/off switch in a page header (Wi-Fi, Bluetooth).
    PageToggle,
    Net(usize),
    NetAction,
    Password,
    Bt(usize),
    BtAction(usize),
    Output(usize),
    AppMute(usize),
    AppSlider(usize),
    /// "More … settings" at the bottom of a page.
    PageSettings,
}

/// What quick settings shows. The app keeps it up to date.
#[derive(Default)]
pub struct Quick {
    pub page: Option<Page>,
    /// Wi-Fi page: the network whose row is open (connect / password / disconnect).
    pub expanded: Option<usize>,
    pub password: String,
    /// First visible list row on a page.
    pub scroll: usize,
    pub wifi: WifiState,
    pub bt: BtState,
    pub outputs: Vec<Output>,
    pub apps: Vec<AppAudio>,
    pub mic_muted: Option<bool>,
    pub awake: bool,
    pub dark: bool,
    /// The footer shows the power buttons.
    pub power: bool,
}

/// The settings page each page links to.
pub fn settings_uri(page: Page) -> &'static str {
    match page {
        Page::Main => "ms-settings:",
        Page::Wifi => "ms-settings:network-wifi",
        Page::Bluetooth => "ms-settings:bluetooth",
        Page::Sound => "ms-settings:sound",
    }
}

/// Power button `i` in the footer (left of the close button).
fn power_button(h: f32, i: usize) -> Rect {
    let bw = (W - 2.0 * PAD - 48.0) / POWER.len() as f32;
    Rect::new(PAD + i as f32 * bw, h - 56.0, bw, 48.0)
}

fn tile_label(t: Tile) -> &'static str {
    match t {
        Tile::Wifi => "Wi-Fi",
        Tile::Bluetooth => "Bluetooth",
        Tile::DarkMode => "Dark mode",
        Tile::Mic => "Microphone",
        Tile::Awake => "Keep awake",
        Tile::Project => "Project",
    }
}

fn has_page(t: Tile) -> bool {
    matches!(t, Tile::Wifi | Tile::Bluetooth)
}

/// One list row on a page.
enum Row {
    Section(&'static str),
    Item(QHit, f32),
}

impl Quick {
    pub fn page(&self) -> Page {
        self.page.unwrap_or(Page::Main)
    }

    pub fn open(&mut self, page: Page) {
        self.page = Some(page);
        self.expanded = None;
        self.password.clear();
        self.scroll = 0;
    }

    fn tile_on(&self, t: Tile, s: &Status) -> Option<bool> {
        match t {
            Tile::Wifi => s.wifi_radio,
            Tile::Bluetooth => s.bt_radio,
            Tile::DarkMode => Some(self.dark),
            Tile::Mic => self.mic_muted,
            Tile::Awake => Some(self.awake),
            Tile::Project => Some(false),
        }
    }

    fn rows(&self) -> Vec<Row> {
        match self.page() {
            Page::Main => Vec::new(),
            Page::Wifi => (0..self.wifi.networks.len())
                .map(|i| {
                    let mut h = ROW_H;
                    if self.expanded == Some(i) {
                        let n = &self.wifi.networks[i];
                        h += if !n.connected && n.secured { 92.0 } else { 48.0 };
                        if self.wifi.error.is_some() {
                            h += 20.0;
                        }
                    }
                    Row::Item(QHit::Net(i), h)
                })
                .collect(),
            Page::Bluetooth => (0..self.bt.devices.len()).map(|i| Row::Item(QHit::Bt(i), ROW_H)).collect(),
            Page::Sound => {
                let mut r = vec![Row::Section("Output")];
                r.extend((0..self.outputs.len()).map(|i| Row::Item(QHit::Output(i), 40.0)));
                r.push(Row::Section("Apps"));
                r.extend((0..self.apps.len()).map(|i| Row::Item(QHit::AppSlider(i), ROW_H)));
                r
            }
        }
    }

    /// Visible rows of a page and where they go (row-granular scrolling).
    fn visible_rows(&self) -> (Vec<(Rect, Row)>, f32, bool) {
        let mut y = HEADER_H;
        let mut out = Vec::new();
        let rows = self.rows();
        let total = rows.len();
        let mut more = false;
        for (i, row) in rows.into_iter().enumerate().skip(self.scroll) {
            let h = match &row {
                Row::Section(_) => SECTION_H,
                Row::Item(_, h) => *h,
            };
            if y + h > HEADER_H + LIST_MAX {
                more = i < total;
                break;
            }
            out.push((Rect::new(8.0, y, W - 16.0, h), row));
            y += h;
        }
        let list_h = (y - HEADER_H).max(if out.is_empty() { 80.0 } else { 0.0 });
        (out, list_h, more || self.scroll > 0)
    }

    pub fn height(&self, media: bool) -> f32 {
        match self.page() {
            Page::Main => MEDIA_Y + if media { MEDIA_H } else { 0.0 } + FOOTER_H,
            _ => {
                let (_, list_h, _) = self.visible_rows();
                HEADER_H + list_h + 8.0 + PAGE_FOOTER_H
            }
        }
    }

    pub fn wheel(&mut self, delta: i32) {
        if self.page() == Page::Main {
            return;
        }
        let n = self.rows().len();
        self.scroll = if delta < 0 { (self.scroll + 1).min(n.saturating_sub(1)) } else { self.scroll.saturating_sub(1) };
        // Don't scroll past the end (keep at least a screenful).
        while self.scroll > 0 && !self.visible_rows().2 {
            self.scroll -= 1;
        }
    }

    /// Hit areas, in DIPs.
    pub fn items(&self, media: bool) -> Vec<(Rect, QHit)> {
        let h = self.height(media);
        let mut out = Vec::new();
        match self.page() {
            Page::Main => {
                for (i, &t) in TILES.iter().enumerate() {
                    let (row, col) = (i / 3, i % 3);
                    let r = Rect::new(18.0 + col as f32 * (TILE_W + TILE_GAP), 18.0 + row as f32 * TILE_ROW, TILE_W, TILE_H);
                    if has_page(t) {
                        out.push((Rect::new(r.x + r.w - MORE_W, r.y, MORE_W, r.h), QHit::More(t)));
                        out.push((Rect::new(r.x, r.y, r.w - MORE_W, r.h), QHit::Tile(t)));
                    } else {
                        out.push((r, QHit::Tile(t)));
                    }
                }
                out.push((Rect::new(PAD, VOLUME_Y, 40.0, 40.0), QHit::Mute));
                out.push((Rect::new(SLIDER_X0 - 10.0, VOLUME_Y, SLIDER_X1 - SLIDER_X0 + 20.0, 40.0), QHit::Slider));
                out.push((Rect::new(W - PAD - 36.0, VOLUME_Y, 36.0, 40.0), QHit::SoundMore));
                if media {
                    for (i, hit) in [QHit::MediaPrev, QHit::MediaPlay, QHit::MediaNext].into_iter().enumerate() {
                        out.push((Rect::new(W - 24.0 - 3.0 * 38.0 + i as f32 * 38.0, MEDIA_Y + 18.0, 36.0, 36.0), hit));
                    }
                }
                if self.power {
                    for i in 0..POWER.len() {
                        out.push((power_button(h, i), QHit::PowerCmd(i)));
                    }
                    out.push((Rect::new(W - PAD - 40.0, h - 52.0, 40.0, 40.0), QHit::Power));
                } else {
                    out.push((Rect::new(PAD, h - 52.0, W - 190.0, 40.0), QHit::Network));
                    out.push((Rect::new(W - PAD - 84.0, h - 52.0, 40.0, 40.0), QHit::Power));
                    out.push((Rect::new(W - PAD - 40.0, h - 52.0, 40.0, 40.0), QHit::Settings));
                }
            }
            page => {
                out.push((Rect::new(8.0, 8.0, 36.0, 36.0), QHit::Back));
                if matches!(page, Page::Wifi | Page::Bluetooth) {
                    out.push((Rect::new(W - PAD - 50.0, 12.0, 50.0, 28.0), QHit::PageToggle));
                }
                let (rows, _, _) = self.visible_rows();
                for (r, row) in rows {
                    let Row::Item(hit, _) = row else { continue };
                    match hit {
                        QHit::Net(i) => {
                            if self.expanded == Some(i) {
                                let n = &self.wifi.networks[i];
                                let by = r.y + ROW_H + if !n.connected && n.secured { 48.0 } else { 4.0 };
                                if !n.connected && n.secured {
                                    out.push((Rect::new(r.x + 44.0, r.y + ROW_H + 4.0, r.w - 56.0, 36.0), QHit::Password));
                                }
                                out.push((Rect::new(r.x + r.w - 122.0, by, 110.0, 34.0), QHit::NetAction));
                            }
                            out.push((Rect::new(r.x, r.y, r.w, ROW_H), hit));
                        }
                        QHit::Bt(i) => {
                            if self.bt.devices.get(i).is_some_and(|d| d.can_connect) {
                                out.push((Rect::new(r.x + r.w - 104.0, r.y + 7.0, 96.0, 30.0), QHit::BtAction(i)));
                            }
                            out.push((r, hit));
                        }
                        QHit::AppSlider(i) => {
                            out.push((Rect::new(r.x + 4.0, r.y + 4.0, 36.0, 36.0), QHit::AppMute(i)));
                            out.push((Rect::new(r.x + 150.0, r.y, r.w - 150.0 - 44.0, r.h), QHit::AppSlider(i)));
                        }
                        other => out.push((r, other)),
                    }
                }
                out.push((Rect::new(PAD, h - PAGE_FOOTER_H + 6.0, W - 2.0 * PAD, 36.0), QHit::PageSettings));
            }
        }
        out
    }

    /// Value 0..1 for a pointer at `x` on a slider hit area.
    pub fn slider_value(&self, hit: QHit, r: Rect, x: f32) -> f32 {
        match hit {
            QHit::Slider => ((x - SLIDER_X0) / (SLIDER_X1 - SLIDER_X0)).clamp(0.0, 1.0),
            _ => ((x - r.x - 10.0) / (r.w - 20.0)).clamp(0.0, 1.0),
        }
    }

    // ---------------- drawing ----------------

    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &self,
        c: &mut Canvas,
        theme: &Theme,
        s: &Status,
        media: Option<&MediaInfo>,
        art: Option<IWICBitmapSource>,
        hover: Option<QHit>,
        pressed: Option<QHit>,
    ) {
        match self.page() {
            Page::Main => self.draw_main(c, theme, s, media, art, hover, pressed),
            _ => self.draw_page(c, theme, s, hover, pressed),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_main(
        &self,
        c: &mut Canvas,
        theme: &Theme,
        s: &Status,
        media: Option<&MediaInfo>,
        art: Option<IWICBitmapSource>,
        hover: Option<QHit>,
        pressed: Option<QHit>,
    ) {
        let (text, dim, rad) = (theme.text(), theme.dim_text(), theme.radius());
        let h = self.height(media.is_some());

        // Tiles.
        for (i, &t) in TILES.iter().enumerate() {
            let (row, col) = (i / 3, i % 3);
            let r = Rect::new(18.0 + col as f32 * (TILE_W + TILE_GAP), 18.0 + row as f32 * TILE_ROW, TILE_W, TILE_H);
            let on = self.tile_on(t, s);
            let lit = on == Some(true);
            let hov = hover == Some(QHit::Tile(t)) || hover == Some(QHit::More(t));
            let prs = pressed == Some(QHit::Tile(t)) || pressed == Some(QHit::More(t));
            let mut fill = if lit { theme.accent } else { theme.overlay(0.08) };
            if hov {
                fill.a *= if lit { 0.88 } else { 1.5 };
            }
            if prs {
                fill.a *= 0.8;
            }
            if on.is_none() {
                fill = theme.overlay(0.04); // not available on this PC
            }
            c.fill(r, rad, fill);
            if !lit {
                c.stroke(r, rad, theme.border(), 1.0);
            }
            let fg = if lit { theme.on_accent() } else if on.is_none() { theme.overlay(0.35) } else { text };
            let glyph = match t {
                Tile::Wifi => '\u{E701}',
                Tile::Bluetooth => '\u{E702}',
                Tile::DarkMode => '\u{E708}',
                Tile::Mic => {
                    if lit {
                        '\u{F781}'
                    } else {
                        '\u{E720}'
                    }
                }
                Tile::Awake => '\u{EC32}',
                Tile::Project => '\u{E7F4}',
            };
            if has_page(t) {
                let main = Rect::new(r.x, r.y, r.w - MORE_W, r.h);
                c.glyph(glyph, main, 16.0, fg);
                let sep = if lit { theme.on_accent() } else { theme.border() };
                let mut sep = sep;
                sep.a = sep.a.min(0.35);
                c.fill(Rect::new(r.x + r.w - MORE_W, r.y + 12.0, 1.0, r.h - 24.0), 0.0, sep);
                c.glyph('\u{E76C}', Rect::new(r.x + r.w - MORE_W, r.y, MORE_W, r.h), 10.0, fg);
            } else {
                c.glyph(glyph, r, 16.0, fg);
            }
            let label = match (t, on) {
                (Tile::Mic, Some(true)) => "Mic muted",
                _ => tile_label(t),
            };
            c.text(label, Rect::new(r.x - 6.0, r.y + r.h + 4.0, r.w + 12.0, 20.0), Font::Text, 12.0, text, Align::Center);
        }

        // Volume.
        let mute = Rect::new(PAD, VOLUME_Y, 40.0, 40.0);
        if hover == Some(QHit::Mute) {
            c.fill(mute, rad, theme.overlay(0.08));
        }
        c.glyph(s.volume_glyph(), mute, 16.0, text);
        let v = if s.muted { 0.0 } else { s.volume };
        slider(c, theme, SLIDER_X0, SLIDER_X1, VOLUME_Y + 20.0, v, matches!(hover, Some(QHit::Slider)) || pressed == Some(QHit::Slider));
        c.text(&format!("{}", (s.volume * 100.0).round() as i32), Rect::new(SLIDER_X1 + 8.0, VOLUME_Y, 36.0, 40.0), Font::Text, 13.0, text, Align::Center);
        let more = Rect::new(W - PAD - 36.0, VOLUME_Y, 36.0, 40.0);
        if hover == Some(QHit::SoundMore) {
            c.fill(more, rad, theme.overlay(0.08));
        }
        c.glyph('\u{E76C}', more, 11.0, dim);

        // Now playing.
        if let Some(m) = media {
            let card = Rect::new(PAD, MEDIA_Y, W - 2.0 * PAD, MEDIA_H - 12.0);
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
            let tw = W - 24.0 - 3.0 * 38.0 - tx - 6.0;
            c.text(&m.title, Rect::new(tx, card.y + 14.0, tw, 20.0), Font::Semibold, 13.0, text, Align::Left);
            c.text(&m.artist, Rect::new(tx, card.y + 34.0, tw, 18.0), Font::Text, 12.0, dim, Align::Left);
            for (i, hit) in [QHit::MediaPrev, QHit::MediaPlay, QHit::MediaNext].into_iter().enumerate() {
                let r = Rect::new(W - 24.0 - 3.0 * 38.0 + i as f32 * 38.0, MEDIA_Y + 18.0, 36.0, 36.0);
                let (glyph, enabled) = match hit {
                    QHit::MediaPrev => ('\u{E892}', m.can_prev),
                    QHit::MediaNext => ('\u{E893}', m.can_next),
                    _ => (if m.playing { '\u{E769}' } else { '\u{E768}' }, true),
                };
                if hover == Some(hit) && enabled {
                    c.fill(r, rad, theme.overlay(if pressed == Some(hit) { 0.05 } else { 0.09 }));
                }
                c.glyph(glyph, r, if hit == QHit::MediaPlay { 16.0 } else { 13.0 }, if enabled { text } else { theme.overlay(0.3) });
            }
        }

        // Footer: network, battery, power, settings; or the power buttons.
        c.fill(Rect::new(0.0, h - FOOTER_H, W, 1.0), 0.0, theme.border());
        if self.power {
            for (i, (glyph, name)) in POWER.iter().enumerate() {
                let b = power_button(h, i);
                let hit = QHit::PowerCmd(i);
                if hover == Some(hit) {
                    c.fill(b, rad, theme.overlay(if pressed == Some(hit) { 0.05 } else { 0.09 }));
                }
                c.glyph(*glyph, Rect::new(b.x, b.y + 2.0, b.w, 24.0), 14.0, text);
                c.text(name, Rect::new(b.x, b.y + 26.0, b.w, 16.0), Font::Text, 10.0, theme.dim_text(), Align::Center);
            }
            let close = Rect::new(W - PAD - 40.0, h - 52.0, 40.0, 40.0);
            if hover == Some(QHit::Power) {
                c.fill(close, rad, theme.overlay(0.08));
            }
            c.glyph('\u{E711}', close, 12.0, text);
            return;
        }
        let net = Rect::new(PAD, h - 52.0, W - 190.0, 40.0);
        if hover == Some(QHit::Network) {
            c.fill(net, rad, theme.overlay(0.06));
        }
        c.glyph(s.net_glyph(), Rect::new(net.x, net.y, 40.0, 40.0), 15.0, text);
        c.text(&s.net_label(), Rect::new(net.x + 40.0, net.y, net.w - 44.0, 40.0), Font::Text, 12.0, text, Align::Left);
        if let (Some((pct, _)), Some(g)) = (s.battery, s.battery_glyph()) {
            let r = Rect::new(W - 160.0, h - 52.0, 60.0, 40.0);
            c.glyph(g, Rect::new(r.x, r.y, 22.0, 40.0), 15.0, text);
            c.text(&format!("{pct}%"), Rect::new(r.x + 22.0, r.y, 38.0, 40.0), Font::Text, 12.0, text, Align::Left);
        }
        let power = Rect::new(W - PAD - 84.0, h - 52.0, 40.0, 40.0);
        if hover == Some(QHit::Power) {
            c.fill(power, rad, theme.overlay(0.08));
        }
        c.glyph('\u{E7E8}', power, 15.0, text);
        let gear = Rect::new(W - PAD - 40.0, h - 52.0, 40.0, 40.0);
        if hover == Some(QHit::Settings) {
            c.fill(gear, rad, theme.overlay(0.08));
        }
        c.glyph('\u{E713}', gear, 15.0, text);
    }

    fn draw_page(&self, c: &mut Canvas, theme: &Theme, s: &Status, hover: Option<QHit>, pressed: Option<QHit>) {
        let (text, dim, rad) = (theme.text(), theme.dim_text(), theme.radius());
        let page = self.page();
        let h = self.height(false);

        // Header: back, title, on/off.
        let back = Rect::new(8.0, 8.0, 36.0, 36.0);
        if hover == Some(QHit::Back) {
            c.fill(back, rad, theme.overlay(0.08));
        }
        c.glyph('\u{E72B}', back, 13.0, text);
        let title = match page {
            Page::Wifi => "Wi-Fi",
            Page::Bluetooth => "Bluetooth",
            _ => "Sound",
        };
        c.text(title, Rect::new(52.0, 0.0, 200.0, HEADER_H), Font::Semibold, 15.0, text, Align::Left);
        let radio = match page {
            Page::Wifi => s.wifi_radio,
            Page::Bluetooth => s.bt_radio,
            _ => None,
        };
        if matches!(page, Page::Wifi | Page::Bluetooth) {
            let on = radio == Some(true);
            let sw = Rect::new(W - PAD - 46.0, 15.0, 42.0, 22.0);
            if on {
                c.fill(sw, 11.0, theme.accent);
                c.circle(sw.x + sw.w - 11.0, sw.y + 11.0, 7.0, theme.on_accent());
            } else {
                c.stroke(sw, 11.0, theme.indicator(), 1.2);
                c.circle(sw.x + 11.0, sw.y + 11.0, 6.0, theme.indicator());
            }
        }
        c.fill(Rect::new(0.0, HEADER_H - 1.0, W, 1.0), 0.0, theme.border());

        let (rows, list_h, scrolls) = self.visible_rows();
        if rows.is_empty() {
            let msg = match page {
                Page::Wifi if radio == Some(false) => "Wi-Fi is off.",
                Page::Wifi if self.wifi.unavailable => "Can't list networks. Windows may need location access turned on for apps.",
                Page::Wifi => "Looking for networks\u{2026}",
                Page::Bluetooth if radio == Some(false) => "Bluetooth is off.",
                Page::Bluetooth if self.bt.loading => "Looking for devices\u{2026}",
                Page::Bluetooth => "No paired devices. Pair one in Bluetooth settings.",
                _ => "",
            };
            c.text(msg, Rect::new(PAD, HEADER_H, W - 2.0 * PAD, list_h), Font::Text, 12.0, dim, Align::Center);
        }
        for (r, row) in rows {
            match row {
                Row::Section(label) => {
                    c.text(label, Rect::new(r.x + 8.0, r.y + 4.0, r.w, r.h - 4.0), Font::Semibold, 12.0, dim, Align::Left);
                }
                Row::Item(hit, _) => self.draw_row(c, theme, r, hit, hover, pressed),
            }
        }
        if scrolls {
            c.text("\u{2195} scroll for more", Rect::new(PAD, HEADER_H + list_h - 2.0, W - 2.0 * PAD, 12.0), Font::Text, 9.0, dim, Align::Right);
        }

        // Footer link.
        c.fill(Rect::new(0.0, h - PAGE_FOOTER_H, W, 1.0), 0.0, theme.border());
        let link = Rect::new(PAD, h - PAGE_FOOTER_H + 6.0, W - 2.0 * PAD, 36.0);
        if hover == Some(QHit::PageSettings) {
            c.fill(link, rad, theme.overlay(0.06));
        }
        let label = match page {
            Page::Wifi => "More Wi-Fi settings",
            Page::Bluetooth => "More Bluetooth settings",
            _ => "More sound settings",
        };
        c.text(label, Rect::new(link.x + 10.0, link.y, link.w - 20.0, link.h), Font::Text, 12.0, text, Align::Left);
        c.glyph('\u{E76C}', Rect::new(link.x + link.w - 30.0, link.y, 24.0, link.h), 10.0, dim);
    }

    fn draw_row(&self, c: &mut Canvas, theme: &Theme, r: Rect, hit: QHit, hover: Option<QHit>, pressed: Option<QHit>) {
        let (text, dim, rad) = (theme.text(), theme.dim_text(), theme.radius());
        let top = Rect::new(r.x, r.y, r.w, ROW_H);
        match hit {
            QHit::Net(i) => {
                let Some(n) = self.wifi.networks.get(i) else { return };
                let open = self.expanded == Some(i);
                if open {
                    c.fill(r, rad, theme.overlay(0.06));
                } else if hover == Some(hit) {
                    c.fill(top, rad, theme.overlay(0.05));
                }
                let bars = match n.bars {
                    0..=1 => '\u{E872}',
                    2 => '\u{E873}',
                    3 => '\u{E874}',
                    _ => '\u{E701}',
                };
                c.glyph(bars, Rect::new(r.x + 4.0, r.y, 36.0, ROW_H), 15.0, text);
                if n.secured {
                    c.glyph('\u{E72E}', Rect::new(r.x + 22.0, r.y + 22.0, 14.0, 14.0), 8.0, text);
                }
                let sub = if n.connected { Some("Connected") } else if n.secured { None } else { Some("Open network") };
                match sub {
                    Some(sub) => {
                        c.text(&n.ssid, Rect::new(r.x + 44.0, r.y + 4.0, r.w - 56.0, 20.0), Font::Text, 13.0, text, Align::Left);
                        c.text(sub, Rect::new(r.x + 44.0, r.y + 23.0, r.w - 56.0, 16.0), Font::Text, 11.0, dim, Align::Left);
                    }
                    None => c.text(&n.ssid, Rect::new(r.x + 44.0, r.y, r.w - 56.0, ROW_H), Font::Text, 13.0, text, Align::Left),
                }
                if open {
                    let needs_pw = !n.connected && n.secured;
                    if needs_pw {
                        let field = Rect::new(r.x + 44.0, r.y + ROW_H + 4.0, r.w - 56.0, 36.0);
                        c.fill(field, rad.min(6.0), theme.overlay(0.06));
                        c.stroke(field, rad.min(6.0), theme.accent, 1.0);
                        let shown = if self.password.is_empty() {
                            "Password (leave empty if saved)".to_string()
                        } else {
                            "\u{2022}".repeat(self.password.chars().count())
                        };
                        let col = if self.password.is_empty() { dim } else { text };
                        c.text(&shown, Rect::new(field.x + 10.0, field.y, field.w - 20.0, field.h), Font::Text, 12.0, col, Align::Left);
                    }
                    let by = r.y + ROW_H + if needs_pw { 48.0 } else { 4.0 };
                    let btn = Rect::new(r.x + r.w - 122.0, by, 110.0, 34.0);
                    let label = if n.connected { "Disconnect" } else { "Connect" };
                    let primary = !n.connected;
                    let mut fill = if primary { theme.accent } else { theme.overlay(0.1) };
                    if hover == Some(QHit::NetAction) {
                        fill.a *= if primary { 0.88 } else { 1.4 };
                    }
                    if pressed == Some(QHit::NetAction) {
                        fill.a *= 0.8;
                    }
                    c.fill(btn, rad.min(6.0), fill);
                    c.text(label, btn, Font::Semibold, 12.0, if primary { theme.on_accent() } else { text }, Align::Center);
                    if let Some(err) = &self.wifi.error {
                        c.text(err, Rect::new(r.x + 44.0, by + 36.0, r.w - 56.0, 18.0), Font::Text, 11.0, rgba(0.93, 0.36, 0.33, 1.0), Align::Left);
                    }
                }
            }
            QHit::Bt(i) => {
                let Some(d) = self.bt.devices.get(i) else { return };
                if hover == Some(hit) {
                    c.fill(r, rad, theme.overlay(0.05));
                }
                let glyph = match d.kind {
                    bluetooth::Kind::Audio => '\u{E7F6}',
                    bluetooth::Kind::Input => '\u{E765}',
                    bluetooth::Kind::Phone => '\u{E8EA}',
                    bluetooth::Kind::Other => '\u{E702}',
                };
                c.glyph(glyph, Rect::new(r.x + 4.0, r.y, 36.0, r.h), 15.0, text);
                let tw = r.w - 56.0 - if d.can_connect { 104.0 } else { 0.0 };
                c.text(&d.name, Rect::new(r.x + 44.0, r.y + 4.0, tw, 20.0), Font::Text, 13.0, text, Align::Left);
                let sub = if d.busy { "Working\u{2026}" } else if d.connected { "Connected" } else { "Paired" };
                c.text(sub, Rect::new(r.x + 44.0, r.y + 23.0, tw, 16.0), Font::Text, 11.0, dim, Align::Left);
                if d.can_connect {
                    let btn = Rect::new(r.x + r.w - 104.0, r.y + 7.0, 96.0, 30.0);
                    let mut fill = theme.overlay(0.1);
                    if hover == Some(QHit::BtAction(i)) {
                        fill.a *= 1.5;
                    }
                    c.fill(btn, rad.min(6.0), fill);
                    let label = if d.busy { "\u{2026}" } else if d.connected { "Disconnect" } else { "Connect" };
                    c.text(label, btn, Font::Text, 12.0, text, Align::Center);
                }
            }
            QHit::Output(i) => {
                let Some(o) = self.outputs.get(i) else { return };
                if hover == Some(hit) {
                    c.fill(r, rad, theme.overlay(0.05));
                }
                c.glyph('\u{E7F5}', Rect::new(r.x + 4.0, r.y, 36.0, r.h), 14.0, text);
                c.text(&o.name, Rect::new(r.x + 44.0, r.y, r.w - 84.0, r.h), Font::Text, 12.5, text, Align::Left);
                if o.default {
                    c.fill(Rect::new(r.x, r.y + 10.0, 3.0, r.h - 20.0), 1.5, theme.accent);
                    c.glyph('\u{E73E}', Rect::new(r.x + r.w - 36.0, r.y, 30.0, r.h), 13.0, theme.accent);
                }
            }
            QHit::AppSlider(i) => {
                let Some(a) = self.apps.get(i) else { return };
                let mute = Rect::new(r.x + 4.0, r.y + 4.0, 36.0, 36.0);
                if hover == Some(QHit::AppMute(i)) {
                    c.fill(mute, rad, theme.overlay(0.08));
                }
                let glyph = if a.muted { '\u{E74F}' } else if a.volume < 0.34 { '\u{E993}' } else if a.volume < 0.67 { '\u{E994}' } else { '\u{E995}' };
                c.glyph(glyph, mute, 14.0, text);
                c.text(&a.name, Rect::new(r.x + 44.0, r.y, 104.0, r.h), Font::Text, 12.0, text, Align::Left);
                let x0 = r.x + 160.0;
                let x1 = r.x + r.w - 54.0;
                let v = if a.muted { 0.0 } else { a.volume };
                let active = hover == Some(hit) || pressed == Some(hit);
                slider(c, theme, x0, x1, r.y + r.h / 2.0, v, active);
                c.text(&format!("{}", (a.volume * 100.0).round() as i32), Rect::new(x1 + 6.0, r.y, 40.0, r.h), Font::Text, 12.0, dim, Align::Center);
            }
            _ => {}
        }
    }
}

fn slider(c: &mut Canvas, theme: &Theme, x0: f32, x1: f32, cy: f32, v: f32, active: bool) {
    let x = x0 + (x1 - x0) * v.clamp(0.0, 1.0);
    c.fill(Rect::new(x0, cy - 2.0, x1 - x0, 4.0), 2.0, theme.overlay(0.2));
    c.fill(Rect::new(x0, cy - 2.0, x - x0, 4.0), 2.0, theme.accent);
    c.circle(x, cy, 10.0, if theme.dark { rgba(0.27, 0.27, 0.27, 1.0) } else { rgba(1.0, 1.0, 1.0, 1.0) });
    c.circle(x, cy, if active { 7.0 } else { 5.5 }, theme.accent);
}
