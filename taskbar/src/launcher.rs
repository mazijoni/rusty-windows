//! The launcher: one search box for apps, open windows, Windows settings, commands,
//! maths and the web. Learns what you open most, and shows favorites and recent apps
//! when empty. Prefixes narrow the search: `>` commands, `=` maths, `@` windows,
//! `,` settings, `;` clipboard history, `/` files, `#` themes, `?` help.
//!
//! Apps come from the shell's AppsFolder (`shell:AppsFolder`): everything installed,
//! including Store apps.
use crate::calc;
use crate::canvas::{Align, Canvas, Font};
use crate::layout::Rect;
use crate::theme::{PRESETS, Theme};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{DeleteObject, HPALETTE};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_DOWN, VK_ESCAPE, VK_RETURN, VK_UP};
use windows::Win32::UI::Shell::*;
use windows::core::{Interface, PWSTR};

pub const W: f32 = 680.0;
const SEARCH_H: f32 = 60.0;
const ROW_H: f32 = 44.0;
const MAX_ROWS: usize = 8;
const FOOTER_H: f32 = 36.0;
const PAD: f32 = 10.0;
const SECTION_H: f32 = 30.0;
const FAV_COLS: usize = 7;
const FAV_H: f32 = 86.0;
const MAX_FAVS: usize = 14;
const MAX_RECENT: usize = 5;
const ICON_PX: i32 = 48;

pub struct LauncherApp {
    pub name: String,
    /// AppsFolder parsing name: an AUMID or a (known-folder) path.
    pub id: String,
    lower: String,
    initials: String,
    item: IShellItem,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmd {
    Lock,
    Sleep,
    Restart,
    ShutDown,
    SignOut,
    DarkMode,
    EmptyBin,
    ShowDesktop,
    TaskView,
    Autohide,
    Settings,
    EditConfig,
    RestartRusty,
    UpdateRusty,
    ExitRusty,
    ClearClipboard,
    Theme(usize),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    App(String),
    Window(isize),
    Uri(String),
    Command(Cmd),
    Copy(String),
    Web(String),
    /// A file or folder: Enter opens it, Ctrl+Enter shows it in File Explorer.
    File(String),
    /// Clipboard history entry: paste it into the window you were in.
    Paste(String),
    /// Help row: typing this prefix.
    Prefix(char),
}

#[derive(Clone)]
pub enum Icon {
    App(usize),
    Image(String, Option<IWICBitmapSource>),
    Glyph(char),
}

#[derive(Clone)]
pub struct Entry {
    pub title: String,
    pub kind: &'static str,
    pub icon: Icon,
    pub target: Target,
}

pub struct WindowInfo {
    pub hwnd: isize,
    pub title: String,
    pub app: String,
    pub icon: Option<IWICBitmapSource>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LHit {
    Fav(usize),
    Row(usize),
    /// A power button in the footer; index into [`POWER`].
    Power(usize),
}

/// The power buttons: glyph and name. App maps the index to the command.
pub const POWER: [(char, &str); 5] = [
    ('\u{E72E}', "Lock"),
    ('\u{E708}', "Sleep"),
    ('\u{F3B1}', "Sign out"),
    ('\u{E777}', "Restart"),
    ('\u{E7E8}', "Shut down"),
];

pub enum KeyResult {
    None,
    Redraw,
    Close,
    Run(Target, bool),
}

const SETTINGS: &[(&str, &str, &str)] = &[
    ("Display", "ms-settings:display", "screen resolution scale monitor hdr"),
    ("Sound", "ms-settings:sound", "audio volume speakers headphones microphone"),
    ("Bluetooth & devices", "ms-settings:bluetooth", "devices pair mouse keyboard"),
    ("Wi-Fi", "ms-settings:network-wifi", "wifi wireless network internet"),
    ("Network & internet", "ms-settings:network-status", "ethernet internet vpn proxy"),
    ("Personalization", "ms-settings:personalization", "theme look"),
    ("Background", "ms-settings:personalization-background", "wallpaper desktop picture"),
    ("Colors", "ms-settings:colors", "accent dark mode light mode theme"),
    ("Night light", "ms-settings:nightlight", "blue light warm"),
    ("Apps", "ms-settings:appsfeatures", "uninstall programs installed"),
    ("Default apps", "ms-settings:defaultapps", "browser open with"),
    ("Startup apps", "ms-settings:startupapps", "autostart boot login"),
    ("Accounts", "ms-settings:accounts", "user profile sign-in password"),
    ("Date & time", "ms-settings:dateandtime", "clock timezone"),
    ("Language & region", "ms-settings:regionlanguage", "keyboard layout input locale"),
    ("Windows Update", "ms-settings:windowsupdate", "updates upgrade patch"),
    ("Privacy & security", "ms-settings:privacy", "permissions camera location defender"),
    ("Storage", "ms-settings:storagesense", "disk space cleanup drive"),
    ("Power & battery", "ms-settings:powersleep", "sleep battery energy"),
    ("Mouse", "ms-settings:mousetouchpad", "pointer cursor scroll"),
    ("Touchpad", "ms-settings:devices-touchpad", "gestures trackpad"),
    ("Keyboard", "ms-settings:keyboard", "typing"),
    ("Notifications", "ms-settings:notifications", "do not disturb focus alerts"),
    ("Gaming", "ms-settings:gaming-gamebar", "game bar xbox"),
    ("About this PC", "ms-settings:about", "system specs version rename"),
    ("Control Panel", "control.exe", "classic legacy"),
    ("Device Manager", "devmgmt.msc", "drivers hardware"),
    ("Task Manager", "taskmgr.exe", "processes performance kill"),
];

fn commands() -> Vec<(String, Cmd, char, &'static str)> {
    let mut c: Vec<(String, Cmd, char, &'static str)> = vec![
        ("Lock".into(), Cmd::Lock, '\u{E72E}', "lock screen"),
        ("Sleep".into(), Cmd::Sleep, '\u{E708}', "suspend"),
        ("Restart".into(), Cmd::Restart, '\u{E777}', "reboot"),
        ("Shut down".into(), Cmd::ShutDown, '\u{E7E8}', "power off turn off"),
        ("Sign out".into(), Cmd::SignOut, '\u{F3B1}', "log off logout"),
        ("Toggle dark mode".into(), Cmd::DarkMode, '\u{E706}', "light theme night"),
        ("Empty Recycle Bin".into(), Cmd::EmptyBin, '\u{E74D}', "trash delete"),
        ("Show desktop".into(), Cmd::ShowDesktop, '\u{E7F4}', "minimize all"),
        ("Task View".into(), Cmd::TaskView, '\u{E7C4}', "windows desktops overview"),
        ("Toggle dock auto-hide".into(), Cmd::Autohide, '\u{E737}', "rusty dock hide"),
        ("Rusty settings".into(), Cmd::Settings, '\u{E713}', "preferences customize dock"),
        ("Edit Rusty config file".into(), Cmd::EditConfig, '\u{E70F}', "toml settings"),
        ("Restart Rusty".into(), Cmd::RestartRusty, '\u{E72C}', "reload"),
        ("Update Rusty to the latest release".into(), Cmd::UpdateRusty, '\u{E896}', "upgrade download new version github"),
        ("Exit Rusty".into(), Cmd::ExitRusty, '\u{E8BB}', "quit close"),
        ("Clear clipboard history".into(), Cmd::ClearClipboard, '\u{E74D}', "clipboard forget"),
    ];
    for (i, p) in PRESETS.iter().enumerate() {
        c.push((format!("Theme: {}", p.name), Cmd::Theme(i), '\u{E790}', "theme look colors"));
    }
    c
}

/// How well `q` (lower-case) matches `name` (lower-case). Higher is better.
fn score(q: &str, name: &str, initials: &str) -> Option<f32> {
    if q.is_empty() {
        return Some(0.0);
    }
    if name == q {
        return Some(10.0);
    }
    if name.starts_with(q) {
        return Some(8.0);
    }
    if name.split([' ', '-', '_', '.', '&', ':']).any(|w| w.starts_with(q)) {
        return Some(6.0);
    }
    if q.len() >= 2 && initials.starts_with(q) {
        return Some(5.5);
    }
    if name.contains(q) {
        return Some(4.0);
    }
    // Letters in order ("vsc" -> "visual studio code").
    let mut chars = name.chars();
    q.chars().all(|c| chars.any(|n| n == c)).then_some(2.0)
}

fn initials(lower: &str) -> String {
    lower.split([' ', '-', '_', '.']).filter_map(|w| w.chars().next()).collect()
}

// ---------------- usage (frecency) ----------------

#[derive(Default, Serialize, Deserialize)]
struct Usage {
    #[serde(default)]
    used: HashMap<String, (u32, u64)>,
}

fn usage_path() -> PathBuf {
    crate::config::path().with_file_name("usage.toml")
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn usage_key(t: &Target) -> Option<String> {
    match t {
        Target::App(id) => Some(format!("app:{id}")),
        Target::Uri(u) => Some(format!("uri:{u}")),
        Target::Command(c) => Some(format!("cmd:{c:?}")),
        _ => None,
    }
}

impl Usage {
    fn load() -> Self {
        std::fs::read_to_string(usage_path()).ok().and_then(|s| toml::from_str(&s).ok()).unwrap_or_default()
    }
    fn save(&self) {
        if let Ok(s) = toml::to_string(self) {
            let _ = std::fs::write(usage_path(), s);
        }
    }
    /// Bonus for things you open often and recently.
    fn bonus(&self, t: &Target) -> f32 {
        let Some((count, last)) = usage_key(t).and_then(|k| self.used.get(&k).copied()) else { return 0.0 };
        let age = now().saturating_sub(last);
        let recency = if age < 3600 { 1.0 } else if age < 86_400 { 0.6 } else if age < 7 * 86_400 { 0.3 } else { 0.0 };
        (1.0 + count as f32).ln() * 0.8 + recency
    }
}

// ---------------- files ----------------

pub struct FileEntry {
    name: String,
    lower: String,
    path: String,
    dir: bool,
    place: String,
}

type FileIndex = Arc<Mutex<Option<(Instant, Arc<Vec<FileEntry>>)>>>;

/// Posted to the dock when the file index is ready (so `/` results can refresh).
pub const WM_FILES_READY: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 8;
const MAX_FILES: usize = 40_000;

fn known_folder(id: &windows::core::GUID) -> Option<PathBuf> {
    unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None) }.ok().map(|p| PathBuf::from(take_string(p)))
}

fn walk(dir: &Path, place: &str, depth: u32, out: &mut Vec<FileEntry>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        if out.len() >= MAX_FILES {
            return;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name.eq_ignore_ascii_case("desktop.ini") || name.starts_with("~$") {
            continue;
        }
        let Ok(ft) = e.file_type() else { continue };
        let dir = ft.is_dir();
        let path = e.path();
        out.push(FileEntry { lower: name.to_lowercase(), name: name.clone(), path: path.to_string_lossy().into_owned(), dir, place: place.to_string() });
        const SKIP: [&str; 6] = ["node_modules", "target", "$recycle.bin", "appdata", "__pycache__", "venv"];
        if dir && depth > 0 && !SKIP.contains(&name.to_lowercase().as_str()) && !ft.is_symlink() {
            walk(&path, place, depth - 1, out);
        }
    }
}

/// Recent files (Windows' Recent folder) and your user folders, a few levels deep.
fn index_files() -> Vec<FileEntry> {
    let mut out = Vec::new();
    if let Some(recent) = known_folder(&FOLDERID_Recent)
        && let Ok(rd) = std::fs::read_dir(recent)
    {
        let mut links: Vec<(SystemTime, PathBuf)> =
            rd.flatten().filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
        links.sort_by_key(|l| std::cmp::Reverse(l.0));
        for (_, p) in links.into_iter().take(150) {
            if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")) {
                let name = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                let dir = !name.contains('.');
                out.push(FileEntry { lower: name.to_lowercase(), name, path: p.to_string_lossy().into_owned(), dir, place: "Recent".into() });
            }
        }
    }
    for (id, place) in [
        (&FOLDERID_Desktop, "Desktop"),
        (&FOLDERID_Downloads, "Downloads"),
        (&FOLDERID_Documents, "Documents"),
        (&FOLDERID_Pictures, "Pictures"),
        (&FOLDERID_Videos, "Videos"),
        (&FOLDERID_Music, "Music"),
    ] {
        if let Some(dir) = known_folder(id) {
            walk(&dir, place, 3, &mut out);
        }
    }
    out
}

pub struct Launcher {
    pub apps: Vec<LauncherApp>,
    loaded: Option<Instant>,
    pub query: String,
    rows: Vec<Entry>,
    favorites: Vec<usize>,
    windows: Vec<WindowInfo>,
    selected: usize,
    offset: usize,
    items: Vec<(Rect, LHit)>,
    icons: HashMap<String, Option<IWICBitmapSource>>,
    prewarm_next: usize,
    wic: Option<IWICImagingFactory>,
    usage: Usage,
    clips: Vec<String>,
    files: FileIndex,
    /// Height of the last draw (the footer sits at the bottom).
    drawn_h: f32,
}

impl Launcher {
    pub fn new() -> Self {
        Self {
            apps: Vec::new(),
            loaded: None,
            query: String::new(),
            rows: Vec::new(),
            favorites: Vec::new(),
            windows: Vec::new(),
            selected: 0,
            offset: 0,
            items: Vec::new(),
            icons: HashMap::new(),
            prewarm_next: 0,
            wic: unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }.ok(),
            usage: Usage::load(),
            clips: Vec::new(),
            files: Arc::new(Mutex::new(None)),
            drawn_h: 0.0,
        }
    }

    /// Re-index files in the background if the index is missing or old.
    fn refresh_files(&self, notify: isize) {
        let stale = match self.files.lock() {
            Ok(g) => g.as_ref().is_none_or(|(t, _)| t.elapsed() > Duration::from_secs(300)),
            Err(_) => false,
        };
        if !stale {
            return;
        }
        let slot = self.files.clone();
        if let Ok(mut g) = slot.lock() {
            // Mark as fresh now so concurrent opens don't start a second walk.
            let old = g.as_ref().map(|(_, v)| v.clone()).unwrap_or_default();
            *g = Some((Instant::now(), old));
        }
        std::thread::spawn(move || {
            let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED) };
            let files = Arc::new(index_files());
            if let Ok(mut g) = slot.lock() {
                *g = Some((Instant::now(), files));
            }
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                    Some(windows::Win32::Foundation::HWND(notify as _)),
                    WM_FILES_READY,
                    Default::default(),
                    Default::default(),
                );
            }
        });
    }

    fn file_list(&self) -> Arc<Vec<FileEntry>> {
        self.files.lock().ok().and_then(|g| g.as_ref().map(|(_, v)| v.clone())).unwrap_or_default()
    }

    /// The file index arrived: refresh `/` results if they're showing.
    pub fn on_files_ready(&mut self) -> bool {
        if self.query.starts_with('/') || self.query.trim().len() >= 3 {
            let (sel, off) = (self.selected, self.offset);
            self.rebuild();
            self.selected = sel.min(self.rows.len().saturating_sub(1));
            self.offset = off;
            return true;
        }
        false
    }

    /// Load (or refresh, if stale) the app list. Returns true if it was reloaded.
    pub fn ensure_loaded(&mut self) -> bool {
        if self.loaded.is_some_and(|t| t.elapsed() < Duration::from_secs(60)) {
            return false;
        }
        self.apps = enumerate_apps();
        self.loaded = Some(Instant::now());
        self.prewarm_next = 0;
        true
    }

    /// Default favorites for a first run: useful system apps plus what's pinned to the dock.
    /// `files_app` is the name of the file manager to put first ("File Explorer", "Arke").
    pub fn default_favorites(&self, dock_names: &[String], files_app: &str) -> Vec<String> {
        const WELL_KNOWN: [&str; 4] = ["Settings", "Terminal", "Notepad", "Calculator"];
        let mut favs: Vec<String> = Vec::new();
        let names = std::iter::once(files_app.to_string()).chain(WELL_KNOWN.iter().map(|s| s.to_string()));
        for name in names.chain(dock_names.iter().cloned()) {
            if let Some(app) = self.apps.iter().find(|a| a.name.eq_ignore_ascii_case(&name))
                && !favs.contains(&app.id)
            {
                favs.push(app.id.clone());
            }
        }
        favs.truncate(MAX_FAVS);
        favs
    }

    pub fn set_favorites(&mut self, ids: &[String]) {
        self.favorites = ids.iter().filter_map(|id| self.apps.iter().position(|a| &a.id == id)).take(MAX_FAVS).collect();
        if self.query.is_empty() {
            self.rebuild();
        }
    }

    pub fn is_favorite(&self, id: &str) -> bool {
        self.favorites.iter().any(|&i| self.apps[i].id == id)
    }

    pub fn open(&mut self, windows: Vec<WindowInfo>, clips: Vec<String>, notify: isize) {
        self.windows = windows;
        self.clips = clips;
        self.query.clear();
        self.rebuild();
        self.refresh_files(notify);
    }

    /// Remember that something was opened (for ranking).
    pub fn record(&mut self, t: &Target) {
        if let Some(k) = usage_key(t) {
            let e = self.usage.used.entry(k).or_insert((0, 0));
            e.0 += 1;
            e.1 = now();
            self.usage.save();
        }
    }

    // ---- results ----

    fn rebuild(&mut self) {
        self.selected = 0;
        self.offset = 0;
        let q = self.query.trim().to_lowercase();
        if q.is_empty() {
            // Recently used apps.
            let mut recent: Vec<(u64, usize)> = self
                .apps
                .iter()
                .enumerate()
                .filter_map(|(i, a)| self.usage.used.get(&format!("app:{}", a.id)).map(|(_, last)| (*last, i)))
                .collect();
            recent.sort_by_key(|r| std::cmp::Reverse(r.0));
            self.rows = recent.into_iter().take(MAX_RECENT).map(|(_, i)| self.app_entry(i)).collect();
            return;
        }
        if q.starts_with('?') {
            self.rows = [
                ('>', "Commands: lock, sleep, restart, themes, dark mode…", '\u{E8A9}'),
                ('=', "Calculator: 2+2, sqrt(2)*pi, 15% * 80", '\u{E8EF}'),
                ('@', "Open windows", '\u{E737}'),
                (',', "Windows settings", '\u{E713}'),
                (';', "Clipboard history (Win+V)", '\u{E77F}'),
                ('/', "Files: recent, Desktop, Documents, Downloads…", '\u{E8A5}'),
                ('#', "Themes", '\u{E790}'),
            ]
            .into_iter()
            .map(|(p, text, g)| Entry { title: format!("{p}   {text}"), kind: "Prefix", icon: Icon::Glyph(g), target: Target::Prefix(p) })
            .collect();
            return;
        }
        let (mode, rest) = match q.chars().next() {
            Some(c @ ('>' | '=' | '@' | ',' | ';' | '/' | '#')) => (Some(c), q[1..].trim().to_string()),
            _ => (None, q.clone()),
        };
        let mut scored: Vec<(f32, Entry)> = Vec::new();

        // Maths first: it's what you meant if it parses.
        let math_input = if mode == Some('=') { Some(rest.as_str()) } else if mode.is_none() && calc::looks_like_math(&q) { Some(q.as_str()) } else { None };
        if let Some(expr) = math_input
            && let Some(v) = calc::eval(expr)
        {
            let result = calc::format(v);
            scored.push((100.0, Entry {
                title: result.clone(),
                kind: "Enter to copy",
                icon: Icon::Glyph('\u{E8EF}'),
                target: Target::Copy(result),
            }));
        }
        if mode.is_none() {
            for i in 0..self.apps.len() {
                let a = &self.apps[i];
                if let Some(s) = score(&rest, &a.lower, &a.initials) {
                    let t = Target::App(a.id.clone());
                    scored.push((s + 1.0 + self.usage.bonus(&t), self.app_entry(i)));
                }
            }
        }
        if mode.is_none() || mode == Some('@') {
            for w in &self.windows {
                let title = w.title.to_lowercase();
                let app = w.app.to_lowercase();
                let by_title = score(&rest, &title, &initials(&title));
                let by_app = score(&rest, &app, &initials(&app)).map(|s| s - 0.5);
                let s = match (by_title, by_app) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    (a, b) => a.or(b),
                };
                if let Some(s) = s {
                    scored.push((s + 0.6, Entry {
                        title: w.title.clone(),
                        kind: "Window",
                        icon: Icon::Image(format!("win:{}", w.hwnd), w.icon.clone()),
                        target: Target::Window(w.hwnd),
                    }));
                }
            }
        }
        if mode.is_none() || mode == Some(',') {
            for (name, uri, words) in SETTINGS {
                let lower = name.to_lowercase();
                let s = score(&rest, &lower, &initials(&lower))
                    .or_else(|| (rest.len() >= 3 && words.split(' ').any(|w| w.starts_with(&rest))).then_some(3.0));
                if let Some(s) = s {
                    let t = Target::Uri(uri.to_string());
                    scored.push((s + 0.3 + self.usage.bonus(&t), Entry {
                        title: name.to_string(),
                        kind: "Settings",
                        icon: Icon::Glyph('\u{E713}'),
                        target: t,
                    }));
                }
            }
        }
        if mode.is_none() || mode == Some('>') {
            for (name, cmd, glyph, words) in commands() {
                let lower = name.to_lowercase();
                let s = score(&rest, &lower, &initials(&lower))
                    .or_else(|| (rest.len() >= 3 && words.split(' ').any(|w| w.starts_with(&rest))).then_some(3.0));
                if let Some(s) = s {
                    let t = Target::Command(cmd);
                    scored.push((s + 0.2 + self.usage.bonus(&t), Entry { title: name, kind: "Command", icon: Icon::Glyph(glyph), target: t }));
                }
            }
        }
        if mode == Some('#') {
            for (i, p) in PRESETS.iter().enumerate() {
                let lower = p.name.to_lowercase();
                if let Some(s) = score(&rest, &lower, &initials(&lower)) {
                    scored.push((s - i as f32 * 0.01, Entry {
                        title: format!("Theme: {}", p.name),
                        kind: "Theme",
                        icon: Icon::Glyph('\u{E790}'),
                        target: Target::Command(Cmd::Theme(i)),
                    }));
                }
            }
        }
        if mode == Some(';') {
            // Clipboard history keeps its own order (newest first).
            let needle = rest.as_str();
            self.rows = self
                .clips
                .iter()
                .filter(|t| needle.is_empty() || t.to_lowercase().contains(needle))
                .take(60)
                .map(|t| Entry { title: crate::clipboard::preview(t), kind: "Paste", icon: Icon::Glyph('\u{E77F}'), target: Target::Paste(t.clone()) })
                .collect();
            return;
        }
        // Files: everything under `/`, only recent ones in the general search.
        if (mode == Some('/') && !rest.is_empty()) || (mode.is_none() && rest.chars().count() >= 3) {
            let files = self.file_list();
            for f in files.iter().filter(|f| mode.is_some() || f.place == "Recent") {
                // Only real matches (no letters-in-order guesses: too noisy over thousands of files).
                if let Some(s) = score(&rest, &f.lower, &initials(&f.lower)).filter(|s| *s >= 4.0) {
                    let bonus = if f.place == "Recent" { 0.8 } else { 0.0 };
                    let base = if mode.is_some() { 0.0 } else { -1.5 };
                    scored.push((s + bonus + base, Entry {
                        title: f.name.clone(),
                        kind: if f.dir { "Folder" } else { "File" },
                        icon: Icon::Glyph(if f.dir { '\u{E8B7}' } else { '\u{E8A5}' }),
                        target: Target::File(f.path.clone()),
                    }));
                }
            }
        }
        scored.sort_by(|a, b| b.0.total_cmp(&a.0));
        self.rows = scored.into_iter().map(|(_, e)| e).take(60).collect();
        if mode.is_none() && !rest.is_empty() {
            self.rows.push(Entry {
                title: format!("Search the web for \u{201C}{}\u{201D}", self.query.trim()),
                kind: "Web",
                icon: Icon::Glyph('\u{E774}'),
                target: Target::Web(self.query.trim().to_string()),
            });
        }
    }

    fn app_entry(&self, i: usize) -> Entry {
        let a = &self.apps[i];
        Entry { title: a.name.clone(), kind: "App", icon: Icon::App(i), target: Target::App(a.id.clone()) }
    }

    pub fn target(&self, hit: LHit) -> Option<Target> {
        match hit {
            LHit::Fav(i) => Some(Target::App(self.apps.get(*self.favorites.get(i)?)?.id.clone())),
            LHit::Row(i) => self.rows.get(i).map(|e| e.target.clone()),
            LHit::Power(_) => None,
        }
    }

    /// Typing a help row's prefix.
    pub fn use_prefix(&mut self, p: char) {
        self.query = format!("{p}");
        self.rebuild();
    }

    // ---- geometry ----

    fn visible_rows(&self) -> usize {
        self.rows.len().min(MAX_ROWS)
    }

    fn fav_rows(&self) -> usize {
        self.favorites.len().div_ceil(FAV_COLS)
    }

    pub fn height(&self) -> f32 {
        let body = if self.query.is_empty() {
            let favs = if self.favorites.is_empty() { 0.0 } else { SECTION_H + self.fav_rows() as f32 * FAV_H };
            let recent = if self.rows.is_empty() { 0.0 } else { SECTION_H + self.rows.len() as f32 * ROW_H };
            if favs + recent == 0.0 { 70.0 } else { favs + recent }
        } else {
            self.visible_rows().max(1) as f32 * ROW_H
        };
        SEARCH_H + 1.0 + PAD + body + PAD + FOOTER_H
    }

    fn layout(&mut self) {
        self.items.clear();
        let mut y = SEARCH_H + 1.0 + PAD;
        if self.query.is_empty() && !self.favorites.is_empty() {
            y += SECTION_H;
            let tile_w = (W - 2.0 * PAD) / FAV_COLS as f32;
            for i in 0..self.favorites.len() {
                let (row, col) = (i / FAV_COLS, i % FAV_COLS);
                self.items.push((Rect::new(PAD + col as f32 * tile_w, y + row as f32 * FAV_H, tile_w, FAV_H), LHit::Fav(i)));
            }
            y += self.fav_rows() as f32 * FAV_H;
        }
        if self.query.is_empty() && !self.rows.is_empty() {
            y += SECTION_H;
        }
        let n = if self.query.is_empty() { self.rows.len() } else { self.visible_rows() };
        for slot in 0..n {
            let i = slot + self.offset;
            self.items.push((Rect::new(PAD, y + slot as f32 * ROW_H, W - 2.0 * PAD, ROW_H), LHit::Row(i)));
        }
        if self.drawn_h > 0.0 {
            for i in 0..POWER.len() {
                self.items.push((power_rect(self.drawn_h, i), LHit::Power(i)));
            }
        }
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<LHit> {
        self.items.iter().find(|(r, _)| r.contains(x, y)).map(|(_, h)| *h)
    }

    // ---- input ----

    pub fn on_char(&mut self, c: char) -> bool {
        match c {
            '\u{8}' => {
                if self.query.pop().is_none() {
                    return false;
                }
            }
            // Ctrl+Backspace: delete the last word.
            '\u{7f}' => {
                let trimmed = self.query.trim_end().len();
                let cut = self.query[..trimmed].rfind(' ').map_or(0, |i| i + 1);
                self.query.truncate(cut);
            }
            c if !c.is_control() => self.query.push(c),
            _ => return false,
        }
        self.rebuild();
        true
    }

    pub fn on_key(&mut self, vk: u16, ctrl: bool) -> KeyResult {
        match vk {
            v if v == VK_ESCAPE.0 => {
                if self.query.is_empty() {
                    return KeyResult::Close;
                }
                self.query.clear();
                self.rebuild();
                KeyResult::Redraw
            }
            v if v == VK_RETURN.0 => match self.rows.get(self.selected).filter(|_| !self.query.is_empty()) {
                Some(e) => KeyResult::Run(e.target.clone(), ctrl),
                None => KeyResult::None,
            },
            v if v == VK_DOWN.0 || v == VK_UP.0 => {
                if self.rows.is_empty() {
                    return KeyResult::None;
                }
                let last = self.rows.len() - 1;
                self.selected = if v == VK_DOWN.0 { (self.selected + 1).min(last) } else { self.selected.saturating_sub(1) };
                if self.selected < self.offset {
                    self.offset = self.selected;
                } else if self.selected >= self.offset + MAX_ROWS {
                    self.offset = self.selected + 1 - MAX_ROWS;
                }
                KeyResult::Redraw
            }
            // Ctrl+1..9 opens a favorite.
            v if ctrl && (0x31..=0x39).contains(&v) => match self.favorites.get((v - 0x31) as usize) {
                Some(&i) => KeyResult::Run(Target::App(self.apps[i].id.clone()), false),
                None => KeyResult::None,
            },
            _ => KeyResult::None,
        }
    }

    pub fn wheel(&mut self, delta: i32) {
        if self.query.is_empty() || self.rows.len() <= MAX_ROWS {
            return;
        }
        let max = self.rows.len() - MAX_ROWS;
        self.offset = if delta < 0 { (self.offset + 2).min(max) } else { self.offset.saturating_sub(2) };
        self.selected = self.selected.clamp(self.offset, self.offset + MAX_ROWS - 1);
    }

    // ---- icons ----

    fn icon(&mut self, idx: usize) -> Option<IWICBitmapSource> {
        let app = self.apps.get(idx)?;
        if let Some(cached) = self.icons.get(&app.id) {
            return cached.clone();
        }
        let icon = self.wic.as_ref().and_then(|wic| shell_icon(wic, &app.item, ICON_PX));
        self.icons.insert(app.id.clone(), icon.clone());
        icon
    }

    /// Load a few icons ahead of time (called on an idle timer). Returns true while there's more.
    pub fn prewarm(&mut self, count: usize) -> bool {
        let end = (self.prewarm_next + count).min(self.apps.len());
        for i in self.prewarm_next..end {
            self.icon(i);
        }
        self.prewarm_next = end;
        end < self.apps.len()
    }

    // ---- drawing ----

    pub fn draw(&mut self, c: &mut Canvas, theme: &Theme, h: f32, hover: Option<LHit>) {
        self.drawn_h = h;
        self.layout();
        let text = theme.text();
        let dim = theme.dim_text();
        let r = theme.radius();

        // Search line.
        c.glyph('\u{E721}', Rect::new(14.0, 0.0, 36.0, SEARCH_H), 17.0, dim);
        let text_r = Rect::new(54.0, 0.0, W - 200.0, SEARCH_H);
        if self.query.is_empty() {
            c.text("Search apps, windows, settings\u{2026}   ? for help", text_r, Font::Text, 17.0, dim, Align::Left);
            c.fill(Rect::new(text_r.x, SEARCH_H / 2.0 - 11.0, 1.5, 22.0), 0.0, theme.accent);
        } else {
            c.text(&self.query, text_r, Font::Text, 17.0, text, Align::Left);
            let caret = text_r.x + c.measure(&self.query, Font::Text, 17.0).min(text_r.w);
            c.fill(Rect::new(caret + 1.0, SEARCH_H / 2.0 - 11.0, 1.5, 22.0), 0.0, theme.accent);
        }
        let mode = match self.query.chars().next() {
            Some('>') => Some("Commands"),
            Some('=') => Some("Calculator"),
            Some('@') => Some("Windows"),
            Some(',') => Some("Settings"),
            Some(';') => Some("Clipboard"),
            Some('/') => Some("Files"),
            Some('#') => Some("Themes"),
            Some('?') => Some("Help"),
            _ => None,
        };
        if let Some(mode) = mode {
            let w = c.measure(mode, Font::Semibold, 12.0) + 20.0;
            let chip = Rect::new(W - w - 16.0, SEARCH_H / 2.0 - 12.0, w, 24.0);
            let mut bg = theme.accent;
            bg.a = 0.22;
            c.fill(chip, 12.0_f32.min(r * 2.0).max(3.0), bg);
            c.text(mode, chip, Font::Semibold, 12.0, text, Align::Center);
        }
        c.fill(Rect::new(0.0, SEARCH_H, W, 1.0), 0.0, theme.border());

        // Body.
        let mut y = SEARCH_H + 1.0 + PAD;
        if self.query.is_empty() {
            if !self.favorites.is_empty() {
                c.text("Favorites", Rect::new(PAD + 8.0, y, 200.0, SECTION_H), Font::Semibold, 12.0, dim, Align::Left);
                y += SECTION_H + self.fav_rows() as f32 * FAV_H;
            }
            if !self.rows.is_empty() {
                c.text("Recent", Rect::new(PAD + 8.0, y, 200.0, SECTION_H), Font::Semibold, 12.0, dim, Align::Left);
            }
            if self.favorites.is_empty() && self.rows.is_empty() {
                c.text(
                    "Start typing. Right-click any app to add it to Favorites.",
                    Rect::new(0.0, y, W, 50.0),
                    Font::Text,
                    13.0,
                    dim,
                    Align::Center,
                );
            }
        } else if self.rows.is_empty() {
            c.text("No results", Rect::new(0.0, y, W, ROW_H), Font::Text, 13.0, dim, Align::Center);
        }

        for (rect, hit) in self.items.clone() {
            match hit {
                LHit::Fav(i) => {
                    if hover == Some(hit) {
                        c.fill(Rect::new(rect.x + 3.0, rect.y + 3.0, rect.w - 6.0, rect.h - 6.0), r, theme.overlay(0.07));
                    }
                    let idx = self.favorites[i];
                    let key = format!("app:{}", self.apps[idx].id);
                    let icon = self.icon(idx);
                    c.image(&key, Rect::new(rect.x + (rect.w - 36.0) / 2.0, rect.y + 12.0, 36.0, 36.0), || icon);
                    let name = self.apps[idx].name.clone();
                    c.text(&name, Rect::new(rect.x + 4.0, rect.y + 54.0, rect.w - 8.0, 22.0), Font::Text, 11.5, text, Align::Center);
                    if i < 9 && hover == Some(hit) {
                        c.text(&format!("Ctrl+{}", i + 1), Rect::new(rect.x, rect.y + 2.0, rect.w - 6.0, 14.0), Font::Text, 9.0, dim, Align::Right);
                    }
                }
                LHit::Row(i) => {
                    let Some(e) = self.rows.get(i).cloned() else { continue };
                    let selected = i == self.selected && !self.query.is_empty();
                    if selected || hover == Some(hit) {
                        c.fill(rect, r, theme.overlay(if selected { 0.10 } else { 0.06 }));
                    }
                    if selected {
                        c.fill(Rect::new(rect.x + 2.0, rect.y + 12.0, 3.0, rect.h - 24.0), 1.5, theme.accent);
                    }
                    let icon_r = Rect::new(rect.x + 14.0, rect.y + (ROW_H - 26.0) / 2.0, 26.0, 26.0);
                    match &e.icon {
                        Icon::App(idx) => {
                            let key = format!("app:{}", self.apps[*idx].id);
                            let icon = self.icon(*idx);
                            c.image(&key, icon_r, || icon);
                        }
                        Icon::Image(key, src) => {
                            if !c.image(key, icon_r, || src.clone()) {
                                c.glyph('\u{E737}', icon_r, 15.0, text);
                            }
                        }
                        Icon::Glyph(g) => c.glyph(*g, icon_r, 15.0, text),
                    }
                    let big = matches!(e.target, Target::Copy(_));
                    if let Target::File(path) = &e.target {
                        // Name, and where it lives underneath (files often share names).
                        c.text(&e.title, Rect::new(rect.x + 52.0, rect.y + 4.0, rect.w - 170.0, 20.0), Font::Text, 13.5, text, Align::Left);
                        c.text(&file_location(path), Rect::new(rect.x + 52.0, rect.y + 23.0, rect.w - 170.0, 16.0), Font::Text, 11.0, dim, Align::Left);
                    } else {
                        c.text(&e.title, Rect::new(rect.x + 52.0, rect.y, rect.w - 170.0, rect.h), if big { Font::Semibold } else { Font::Text }, if big { 17.0 } else { 13.5 }, text, Align::Left);
                    }
                    c.text(e.kind, Rect::new(rect.x + rect.w - 130.0, rect.y, 116.0, rect.h), Font::Text, 11.5, dim, Align::Right);
                }
                LHit::Power(_) => {}
            }
        }

        // Scroll hint for long result lists.
        if !self.query.is_empty() && self.rows.len() > MAX_ROWS {
            let track = self.visible_rows() as f32 * ROW_H;
            let top = SEARCH_H + 1.0 + PAD;
            let thumb = (track * MAX_ROWS as f32 / self.rows.len() as f32).max(20.0);
            let pos = top + (track - thumb) * self.offset as f32 / (self.rows.len() - MAX_ROWS) as f32;
            c.fill(Rect::new(W - 5.0, pos, 3.0, thumb), 1.5, theme.overlay(0.25));
        }

        // Footer hints.
        c.fill(Rect::new(0.0, h - FOOTER_H, W, 1.0), 0.0, theme.border());
        c.fill(Rect::new(0.0, h - FOOTER_H + 1.0, W, FOOTER_H - 1.0), 0.0, theme.overlay(0.025));
        let hint = if let Some(LHit::Power(i)) = hover {
            POWER[i].1
        } else if self.query.starts_with(';') {
            "\u{21B5} paste into the window you were in   \u{00B7}   kept until you sign out"
        } else if self.query.starts_with('/') {
            "\u{21B5} open   \u{00B7}   Ctrl+\u{21B5} show in its folder"
        } else if self.query.is_empty() {
            "Ctrl+1\u{2026}9 open a favorite   \u{00B7}   right-click to add or remove favorites"
        } else {
            "\u{2191}\u{2193} select   \u{00B7}   \u{21B5} open   \u{00B7}   Ctrl+\u{21B5} as administrator   \u{00B7}   Esc clear"
        };
        let footer = Rect::new(16.0, h - FOOTER_H, power_rect(h, 0).x - 16.0 - 12.0, FOOTER_H);
        c.text(hint, footer, Font::Text, 11.0, dim, Align::Left);
        for (i, (glyph, _)) in POWER.iter().enumerate() {
            let b = power_rect(h, i);
            if hover == Some(LHit::Power(i)) {
                c.fill(b, r, theme.overlay(0.09));
            }
            c.glyph(*glyph, b, 13.0, text);
        }
    }
}

/// Power button `i`, in a row at the right end of the footer.
fn power_rect(h: f32, i: usize) -> Rect {
    const BW: f32 = 34.0;
    let x0 = W - 8.0 - BW * POWER.len() as f32;
    Rect::new(x0 + i as f32 * BW, h - FOOTER_H + 3.0, BW, FOOTER_H - 6.0)
}

/// "~\\Documents\\project" for a file's folder; "Recently opened" for Recent-folder links.
fn file_location(path: &str) -> String {
    if path.to_lowercase().contains("\\microsoft\\windows\\recent\\") {
        return "Recently opened".into();
    }
    let parent = Path::new(path).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    match std::env::var("USERPROFILE") {
        Ok(home) if parent.to_lowercase().starts_with(&home.to_lowercase()) => format!("~{}", &parent[home.len()..]),
        _ => parent,
    }
}

fn take_string(p: PWSTR) -> String {
    unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as _));
        s
    }
}

fn enumerate_apps() -> Vec<LauncherApp> {
    let mut apps = Vec::new();
    unsafe {
        let Ok(folder) = SHGetKnownFolderItem::<IShellItem>(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None) else {
            return apps;
        };
        let Ok(items) = folder.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) else { return apps };
        loop {
            let mut batch = [None];
            let mut fetched = 0u32;
            if items.Next(&mut batch, Some(&mut fetched)).is_err() || fetched == 0 {
                break;
            }
            let Some(item) = batch[0].take() else { break };
            let name = item.GetDisplayName(SIGDN_NORMALDISPLAY).map(take_string).unwrap_or_default();
            let id = item.GetDisplayName(SIGDN_PARENTRELATIVEPARSING).map(take_string).unwrap_or_default();
            let lower = name.to_lowercase();
            // Skip uninstallers, readmes and web links that installers drop into Start.
            if name.is_empty() || id.is_empty() || lower.contains("uninstall") || id.starts_with("http") {
                continue;
            }
            apps.push(LauncherApp { initials: initials(&lower), name, id, lower, item });
        }
    }
    apps.sort_by(|a, b| a.lower.cmp(&b.lower));
    apps.dedup_by(|a, b| a.lower == b.lower && a.id == b.id);
    apps
}

fn shell_icon(wic: &IWICImagingFactory, item: &IShellItem, px: i32) -> Option<IWICBitmapSource> {
    unsafe {
        let factory: IShellItemImageFactory = item.cast().ok()?;
        let hbmp = factory.GetImage(SIZE { cx: px, cy: px }, SIIGBF_ICONONLY).ok()?;
        let bmp = wic.CreateBitmapFromHBITMAP(hbmp, HPALETTE::default(), WICBitmapUsePremultipliedAlpha);
        let _ = DeleteObject(hbmp.into());
        let conv = wic.CreateFormatConverter().ok()?;
        conv.Initialize(&bmp.ok()?, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeMedianCut)
            .ok()?;
        conv.cast().ok()
    }
}

/// Launch an AppsFolder id, optionally as administrator.
pub fn launch(id: &str, admin: bool) {
    let target = format!("shell:AppsFolder\\{id}");
    if admin {
        crate::shell::open_verb("runas", &target);
    } else {
        crate::shell::open(&target, None);
    }
}
