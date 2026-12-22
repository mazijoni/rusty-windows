//! Window, message loop and event wiring.
use crate::appbar::{self, WM_APPBAR, WM_EDGE_HIT};
use crate::config::{self, Config, Edge, Style};
use crate::flyout::{self, FHit, Flyout, Kind};
use crate::icons::IconLoader;
use crate::clipboard;
use crate::files;
use crate::keyhook::{self, WM_WIN_KEY, WM_WIN_TAP};
use crate::layout::{self, Content, Hit, Layout};
use crate::audio;
use crate::bluetooth::{Bluetooth, WM_BLUETOOTH};
use crate::preview::{PHit, Preview};
use crate::quick::{self, Page, QHit, Quick, Tile};
use crate::wifi::{WM_WIFI, Wifi};
use crate::render::{Frame, Renderer};
use crate::shell;
use crate::media::{Media, MediaCmd, MediaInfo, WM_MEDIA_CHANGED};
use crate::launcher::{self, Cmd, KeyResult, Launcher, Target, WM_FILES_READY, WindowInfo};
use crate::settings_ui::{self, SetHit, Toggle};
use crate::status::{SystemStatus, WM_RADIOS, WM_STATUS_CHANGED};
use crate::tasks::{self, IconSource, PinnedApp, TaskModel};
use crate::theme::{self, PRESETS, Theme};
use crate::tooltip::Tooltip;
use crate::tray::{self, TrayItem, TrayMouse, WM_TRAY_CHANGED};
use crate::util::{from_wide, wide};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering::Relaxed};
use std::time::Instant;
use windows::Win32::Foundation::*;
use windows::Win32::Globalization::{DATE_LONGDATE, DATE_SHORTDATE, GetDateFormatEx, GetTimeFormatEx, TIME_NOSECONDS};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::Graphics::Imaging::IWICBitmapSource;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Shutdown::{EWX_LOGOFF, ExitWindowsEx, LockWorkStation, SHUTDOWN_REASON};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, ReleaseCapture, SendInput, SetCapture,
    TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_A, VK_CONTROL, VK_D, VK_E, VK_ESCAPE, VK_MENU, VK_N, VK_RETURN, VK_TAB, VK_V,
};
use windows::Win32::UI::Shell::{ABN_FULLSCREENAPP, ABN_POSCHANGED};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, Result, w};

const CLASS_NAME: PCWSTR = w!("RustyWindowsTaskbar");
const TIMER_REFRESH: usize = 1;
const TIMER_CLOCK: usize = 2;
const TIMER_REHIDE: usize = 3;
const TIMER_HIDE: usize = 5;
const TIMER_PREWARM: usize = 7;
const TIMER_PREVIEW: usize = 8;
const TIMER_PREVIEW_CHECK: usize = 9;
const PREVIEW_DELAY_MS: u32 = 380;
const TIMER_PEEK: usize = 10;
/// While the dock is shown: which apps are making sound (speaker badges).
const TIMER_AUDIO: usize = 11;
/// Resting on a preview card this long shows only that window.
const PEEK_DELAY_MS: u32 = 300;
/// HSHELL_REDRAW | HSHELL_HIGHBIT (not exported by windows-rs).
const HSHELL_FLASH: u32 = 0x8006;

/// Gap between the floating dock and the screen edge, in DIPs.
const DOCK_MARGIN: f32 = 8.0;
/// Gap between the dock and a flyout above it, in DIPs.
const FLYOUT_GAP: f32 = 10.0;
const HIDE_DELAY_MS: u32 = 180;
const SHOW_ANIM_MS: f32 = 130.0;
const HIDE_ANIM_MS: f32 = 150.0;

const CMD_NEW: u32 = 1;
const CMD_PIN: u32 = 2;
const CMD_UNPIN: u32 = 3;
const CMD_CLOSE: u32 = 4;
const CMD_MUTE_APP: u32 = 5;
const CMD_TASKMGR: u32 = 10;
const CMD_SETTINGS: u32 = 11;
const CMD_RELOAD: u32 = 12;
const CMD_EXIT: u32 = 13;
const CMD_AUTOSTART: u32 = 14;
const CMD_HIDE_WINDOWS_TASKBAR: u32 = 15;
const CMD_AUTOHIDE: u32 = 16;
const CMD_RUSTY_SETTINGS: u32 = 17;
const CMD_START_PIN: u32 = 20;
const CMD_START_UNPIN: u32 = 21;
const CMD_LOCK: u32 = 30;
const CMD_SIGN_OUT: u32 = 31;
const CMD_SLEEP: u32 = 32;
const CMD_RESTART: u32 = 33;
const CMD_SHUT_DOWN: u32 = 34;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    /// While true the message loop runs frame-by-frame, synced to the display (DwmFlush).
    static ANIMATING: Cell<bool> = const { Cell::new(false) };
}
static MAIN_HWND: AtomicIsize = AtomicIsize::new(0);
static SHELLHOOK_MSG: AtomicU32 = AtomicU32::new(u32::MAX);
static TASKBAR_CREATED_MSG: AtomicU32 = AtomicU32::new(u32::MAX);

/// Run `f` with the app state. Returns None on re-entrant calls (e.g. a message sent
/// synchronously while we're already handling one), which then fall back to defaults.
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|cell| {
        let Ok(mut guard) = cell.try_borrow_mut() else {
            crate::util::debug_log(|| "with_app: re-entrant call skipped".into());
            return None;
        };
        Some(f(guard.as_mut()?))
    })
}

fn main_hwnd() -> HWND {
    HWND(MAIN_HWND.load(Relaxed) as _)
}

fn invalidate(hwnd: HWND) {
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

fn cursor_pos() -> POINT {
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    pt
}

/// Coalesce bursts of window events into one re-enumeration.
fn schedule_refresh() {
    unsafe { SetTimer(Some(main_hwnd()), TIMER_REFRESH, 16, None) };
}

/// Bring `hwnd` to the foreground even when Windows' focus-stealing rules would refuse
/// (e.g. when opened from the keyboard hook): holding Alt lifts the restriction.
fn force_foreground(hwnd: HWND) {
    unsafe {
        if SetForegroundWindow(hwnd).as_bool() && GetForegroundWindow() == hwnd {
            return;
        }
        let key = |up: bool| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT { wVk: VK_MENU, dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() }, ..Default::default() },
            },
        };
        SendInput(&[key(false)], size_of::<INPUT>() as i32);
        let _ = SetForegroundWindow(hwnd);
        SendInput(&[key(true)], size_of::<INPUT>() as i32);
    }
}

/// Side effects that must run *outside* the app borrow, since they may
/// synchronously send messages back to our windows.
enum Action {
    Activate(HWND),
    /// Activate after a keyboard shortcut we swallowed (Windows' focus rules need a nudge).
    ActivateForced(HWND),
    /// Bring back the window you were in and paste the clipboard into it.
    Paste(HWND),
    Minimize(HWND),
    Close(Vec<HWND>),
    Open(String, Option<String>),
    /// Win + key (N = notification center).
    WinKey(u16),
    Tray(TrayItem, TrayMouse),
    Menu(MenuRequest),
    Exit,
}

/// Focus `h` and press Ctrl+V in it.
fn paste_into(h: HWND) {
    if h.is_invalid() {
        return;
    }
    force_foreground(h);
    std::thread::sleep(std::time::Duration::from_millis(60));
    let key = |vk: u16, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY(vk),
                dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() },
                ..Default::default()
            },
        },
    };
    unsafe {
        SendInput(&[key(VK_CONTROL.0, false), key(VK_V.0, false), key(VK_V.0, true), key(VK_CONTROL.0, true)], size_of::<INPUT>() as i32);
    }
}

fn execute(action: Action) {
    match action {
        Action::Activate(h) => tasks::activate(h),
        Action::ActivateForced(h) => {
            unsafe {
                if IsIconic(h).as_bool() {
                    let _ = ShowWindow(h, SW_RESTORE);
                }
            }
            force_foreground(h);
        }
        Action::Paste(h) => paste_into(h),
        Action::Minimize(h) => tasks::minimize(h),
        Action::Close(ws) => ws.into_iter().for_each(tasks::close),
        Action::Open(target, args) => shell::open(&target, args.as_deref()),
        Action::WinKey(k) => shell::press_win(Some(k)),
        Action::Tray(item, kind) => tray::send(&item, kind, cursor_pos()),
        Action::Menu(req) => run_menu(req),
        Action::Exit => unsafe {
            let _ = DestroyWindow(main_hwnd());
        },
    }
}

#[derive(Clone)]
enum MenuCtx {
    Group(String),
    Bar,
    StartApp(String),
    Power,
}

struct MenuRequest {
    owner: HWND,
    items: Vec<(u32, String, bool)>,
    ctx: MenuCtx,
    /// Keep the menu off this rect (the dock), so it never covers or hides behind it.
    exclude: RECT,
    above: bool,
}

/// Show a native popup menu and act on the chosen command.
fn run_menu(req: MenuRequest) {
    with_app(|a| {
        a.menu_open = true;
        a.label_suppressed = true;
        a.update_tooltip();
    });
    let cmd = unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        for (id, label, checked) in &req.items {
            if *id == 0 {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            } else {
                let text = wide(label);
                let flags = MF_STRING | if *checked { MF_CHECKED } else { MF_UNCHECKED };
                let _ = AppendMenuW(menu, flags, *id as usize, PCWSTR(text.as_ptr()));
            }
        }
        let pt = cursor_pos();
        // The owner must be foreground so the menu closes when you click elsewhere.
        if GetForegroundWindow() != req.owner {
            let _ = SetForegroundWindow(req.owner);
        }
        let align = if req.above { TPM_BOTTOMALIGN } else { TPM_TOPALIGN };
        let params = TPMPARAMS { cbSize: size_of::<TPMPARAMS>() as u32, rcExclude: req.exclude };
        let flags = (TPM_RETURNCMD | TPM_RIGHTBUTTON | align | TPM_VERTICAL).0;
        let cmd = TrackPopupMenuEx(menu, flags, pt.x, pt.y, req.owner, Some(&params));
        let _ = PostMessageW(Some(req.owner), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        cmd.0 as u32
    };
    with_app(|a| {
        a.menu_open = false;
        a.schedule_hide();
    });
    if cmd != 0
        && let Some(Some(action)) = with_app(|a| a.on_menu(cmd, &req.ctx))
    {
        execute(action);
    }
}

struct App {
    hwnd: HWND,
    cfg: Config,
    pinned: Vec<PinnedApp>,
    model: TaskModel,
    tray_items: Vec<TrayItem>,
    renderer: Renderer,
    icons: IconLoader,
    tooltip: Option<Tooltip>,
    sys: SystemStatus,
    launcher: Launcher,
    clips: clipboard::History,
    quick: Quick,
    /// A quick-settings slider being dragged, and its hit area (DIPs).
    quick_drag: Option<(QHit, layout::Rect)>,
    wifi: Wifi,
    bt: Bluetooth,
    /// Keep-awake is on (the PC and screen don't sleep).
    awake: bool,
    /// Apps with audio, for the dock's speaker badges and per-app volume.
    app_audio: Vec<audio::AppAudio>,
    media: Media,
    media_info: Option<MediaInfo>,
    media_art: Option<(String, Option<IWICBitmapSource>)>,
    /// The window that was in front before the launcher took focus (for pasting).
    prev_fg: HWND,
    rusty_icon: Option<IWICBitmapSource>,
    flyout: Option<Flyout>,
    preview: Option<Preview>,
    edge_trigger: Option<HWND>,
    theme: Theme,
    dpi: u32,
    size: (u32, u32),
    layout: Layout,
    hover: Option<Hit>,
    pressed: Option<Hit>,
    tracking_mouse: bool,
    time: Vec<u16>,
    date: Vec<u16>,
    long_date: String,
    hooks: Vec<HWINEVENTHOOK>,
    rehide_hook: Option<HWINEVENTHOOK>,

    // Placement & auto-hide.
    reserved: bool,
    monitor: RECT,
    work: RECT,
    /// The strip along the edge we place ourselves in (reserved or free work area).
    strip: RECT,
    shown_rect: RECT,
    hidden_y: i32,
    cur_y: i32,
    /// Target state.
    visible: bool,
    anim: Option<(i32, i32, Instant)>,
    menu_open: bool,
    fullscreen: bool,
    /// Hide the label after a click until the pointer moves to another item.
    label_suppressed: bool,
    /// Dragging an app to a new place: (its group index now, x where the press started, moved far enough yet).
    drag: Option<(usize, i32, bool)>,
}

impl App {
    fn new(hwnd: HWND) -> Result<Self> {
        let cfg = config::load();
        let theme = Theme::from_config(&cfg);
        Ok(Self {
            hwnd,
            pinned: cfg.pinned.iter().map(|p| PinnedApp::new(p)).collect(),
            cfg,
            model: TaskModel::default(),
            tray_items: Vec::new(),
            renderer: Renderer::new()?,
            icons: IconLoader::new()?,
            tooltip: Tooltip::new(hwnd),
            sys: SystemStatus::new(hwnd),
            launcher: Launcher::new(),
            clips: clipboard::History::default(),
            quick: Quick::default(),
            quick_drag: None,
            wifi: Wifi::start(hwnd),
            bt: Bluetooth::start(hwnd),
            awake: false,
            app_audio: Vec::new(),
            media: Media::start(hwnd),
            media_info: None,
            media_art: None,
            prev_fg: HWND::default(),
            rusty_icon: None,
            flyout: Flyout::create(hwnd, Some(flyout_wndproc)),
            preview: Preview::create(hwnd, Some(preview_wndproc)),
            edge_trigger: appbar::create_edge_trigger(hwnd),
            theme,
            dpi: 96,
            size: (0, 0),
            layout: Layout::default(),
            hover: None,
            pressed: None,
            tracking_mouse: false,
            time: Vec::new(),
            date: Vec::new(),
            long_date: String::new(),
            hooks: Vec::new(),
            rehide_hook: None,
            reserved: false,
            monitor: RECT::default(),
            work: RECT::default(),
            strip: RECT::default(),
            shown_rect: RECT::default(),
            hidden_y: 0,
            cur_y: 0,
            visible: true,
            anim: None,
            menu_open: false,
            fullscreen: false,
            label_suppressed: false,
            drag: None,
        })
    }

    fn start(&mut self) {
        // Our own icon, for our entry among the background apps.
        self.rusty_icon = std::env::current_exe()
            .ok()
            .and_then(|p| self.icons.get(&IconSource::File(p.to_string_lossy().into_owned())));
        self.apply_style();
        self.apply_theme_to_popups();
        // Labels must stay above the flyout (see Tooltip::set_owner).
        if let (Some(t), Some(f)) = (&self.tooltip, &self.flyout) {
            t.set_owner(f.hwnd);
        }
        appbar::register(self.hwnd);
        clipboard::listen(self.hwnd);
        if self.cfg.system_tray {
            tray::start(self.hwnd);
        }
        self.apply_system_taskbar_setting();
        self.apply_start_menu_setting();
        self.reposition();
        unsafe {
            let _ = RegisterShellHookWindow(self.hwnd);
            let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
            for (lo, hi) in [(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND), (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED)] {
                let hook = SetWinEventHook(lo, hi, None, Some(win_event), 0, 0, flags);
                if !hook.is_invalid() {
                    self.hooks.push(hook);
                }
            }
        }
        self.refresh();
        self.update_clock();
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
        // Show briefly on launch so you know it's there, then tuck away.
        if self.cfg.autohide {
            self.set_timer(TIMER_HIDE, 1200);
        }
        // Load the Start menu's app list and icons in the background, a few at a time.
        self.set_timer(TIMER_PREWARM, 1500);
    }

    fn shutdown(&mut self) {
        keyhook::ENABLED.store(false, Relaxed);
        unsafe {
            for hook in self.hooks.drain(..).chain(self.rehide_hook.take()) {
                let _ = UnhookWinEvent(hook);
            }
            let _ = DeregisterShellHookWindow(self.hwnd);
        }
        tray::stop();
        appbar::unregister();
        appbar::restore_system_taskbar();
    }

    fn set_timer(&self, id: usize, ms: u32) {
        unsafe { SetTimer(Some(self.hwnd), id, ms, None) };
    }

    fn kill_timer(&self, id: usize) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), id);
        }
    }

    fn is_dock(&self) -> bool {
        self.cfg.style == Style::Dock
    }

    fn apply_style(&self) {
        theme::apply_window_style(self.hwnd, self.cfg.backdrop, &self.theme, self.is_dock(), true);
        if let Some(f) = &self.flyout {
            theme::apply_window_style(f.hwnd, self.cfg.backdrop, &self.theme, true, true);
        }
        if let Some(p) = &self.preview {
            theme::apply_window_style(p.hwnd, self.cfg.backdrop, &self.theme, true, true);
        }
    }

    fn apply_theme_to_popups(&mut self) {
        theme::apply_menu_theme(self.theme.dark);
        let theme = self.theme;
        if let Some(t) = &mut self.tooltip {
            t.set_theme(theme);
        }
    }

    fn apply_start_menu_setting(&self) {
        keyhook::ENABLED.store(self.cfg.custom_start_menu, Relaxed);
        keyhook::CLIPBOARD.store(self.cfg.clipboard_history, Relaxed);
        keyhook::FILES.store(!matches!(files::manager(&self.cfg.file_manager), files::Manager::Explorer), Relaxed);
        if self.cfg.custom_start_menu {
            keyhook::start(self.hwnd);
        }
    }

    fn apply_system_taskbar_setting(&mut self) {
        if self.cfg.hide_system_taskbar {
            appbar::hide_system_taskbar();
            // Explorer re-shows its taskbar now and then; watch for that, scoped to explorer only.
            if self.rehide_hook.is_none()
                && let Some(pid) = appbar::tray_pid()
            {
                let hook = unsafe {
                    SetWinEventHook(EVENT_OBJECT_SHOW, EVENT_OBJECT_SHOW, None, Some(win_event), pid, 0, WINEVENT_OUTOFCONTEXT)
                };
                self.rehide_hook = (!hook.is_invalid()).then_some(hook);
            }
        } else {
            if let Some(hook) = self.rehide_hook.take() {
                unsafe {
                    let _ = UnhookWinEvent(hook);
                }
            }
            appbar::restore_system_taskbar();
        }
    }

    // ---- placement ----

    /// Work out which strip of the screen we live in (negotiating with the shell
    /// if we reserve space), then place the window.
    fn reposition(&mut self) {
        let mon = appbar::primary_monitor();
        self.dpi = appbar::monitor_dpi(mon.handle);
        self.monitor = mon.rect;
        self.work = mon.work;
        let thickness = self.px(self.cfg.height() as f32) + 2 * self.margin_px();
        self.strip = if self.cfg.autohide {
            // Auto-hide floats over windows, like macOS: don't reserve space.
            if self.reserved {
                appbar::release(self.hwnd);
                self.reserved = false;
            }
            let w = mon.work;
            match self.cfg.edge {
                Edge::Bottom => RECT { top: w.bottom - thickness, ..w },
                Edge::Top => RECT { bottom: w.top + thickness, ..w },
            }
        } else {
            self.reserved = true;
            appbar::reserve(self.hwnd, self.cfg.edge, thickness)
        };
        self.renderer.set_dpi(self.dpi as f32);
        self.update_edge_trigger();
        self.place();
    }

    fn update_edge_trigger(&self) {
        if let Some(t) = self.edge_trigger {
            appbar::place_edge_trigger(t, self.cfg.edge, self.cfg.autohide && !self.fullscreen);
        }
    }

    fn px(&self, dips: f32) -> i32 {
        (dips * self.dpi as f32 / 96.0).round() as i32
    }

    fn margin_px(&self) -> i32 {
        if self.is_dock() { self.px(DOCK_MARGIN) } else { 0 }
    }

    fn content(&self) -> Content {
        Content {
            groups: self.model.groups.len(),
            chevron: self.cfg.system_tray,
            status_glyphs: self.sys.status.dock_glyphs().len(),
            clock: self.cfg.show_clock,
        }
    }

    /// Size the window to its content (dock) or the strip (bar), and move it.
    fn place(&mut self) {
        let scale = self.dpi as f32 / 96.0;
        let h_dip = self.cfg.height() as f32;
        let h = self.px(h_dip);
        let margin = self.margin_px();
        let strip_w = self.strip.right - self.strip.left;
        let content = self.content();

        let width = if self.is_dock() {
            let max = (strip_w - 2 * margin) as f32 / scale;
            let (w, layout) = layout::dock(h_dip, max, &content);
            self.layout = layout;
            self.px(w)
        } else {
            self.layout = layout::bar(strip_w as f32 / scale, h_dip, self.cfg.alignment, &content);
            strip_w
        };
        let left = self.strip.left + (strip_w - width) / 2;
        let top = self.strip.top + margin;
        self.shown_rect = RECT { left, top, right: left + width, bottom: top + h };
        // Hidden = fully off the screen edge (and the window hidden).
        self.hidden_y = match self.cfg.edge {
            Edge::Bottom => self.monitor.bottom,
            Edge::Top => self.monitor.top - h,
        };
        let target = if self.visible { top } else { self.hidden_y };
        match &mut self.anim {
            // Mid-slide (e.g. a window opened): keep sliding, just towards the new spot.
            Some((_, to, _)) => *to = target,
            None => {
                self.cur_y = target;
                if !self.visible {
                    unsafe {
                        let _ = ShowWindow(self.hwnd, SW_HIDE);
                    }
                }
            }
        }
        appbar::move_window(self.hwnd, RECT { top: self.cur_y, bottom: self.cur_y + h, ..self.shown_rect });
        self.size = (width.max(1) as u32, h.max(1) as u32);
        self.renderer.resize(self.size.0, self.size.1);
        self.publish_tray_rects();
        self.update_tooltip();
        invalidate(self.hwnd);
    }

    /// Where apps' tray icons are, for apps that ask (e.g. to place a popup). Icons in
    /// the closed flyout report the chevron, like Windows does for hidden icons.
    fn publish_tray_rects(&self) {
        let chevron = self.item_screen_rect(Hit::Chevron).unwrap_or(self.shown_rect);
        let flyout_cells = match &self.flyout {
            Some(f) if f.kind == Some(Kind::Tray) => flyout::tray_items(self.tray_items.len()),
            _ => Vec::new(),
        };
        let rects = self
            .tray_items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                let rc = flyout_cells
                    .get(i + 1)
                    .and_then(|(r, _)| self.flyout.as_ref().map(|f| self.flyout_screen_rect(f, *r)))
                    .unwrap_or(chevron);
                (item.hwnd, item.uid, rc)
            })
            .collect();
        tray::set_rects(rects);
    }

    fn screen_rect(&self, r: layout::Rect) -> RECT {
        let s = self.dpi as f32 / 96.0;
        let left = self.shown_rect.left + (r.x * s).round() as i32;
        let top = self.shown_rect.top + (r.y * s).round() as i32;
        RECT { left, top, right: left + (r.w * s).round() as i32, bottom: top + (r.h * s).round() as i32 }
    }

    fn item_screen_rect(&self, hit: Hit) -> Option<RECT> {
        self.layout.items.iter().find(|i| i.hit == hit).map(|i| self.screen_rect(i.rect))
    }

    fn flyout_screen_rect(&self, f: &Flyout, r: layout::Rect) -> RECT {
        let s = self.dpi as f32 / 96.0;
        let left = f.rect.left + (r.x * s).round() as i32;
        let top = f.rect.top + (r.y * s).round() as i32;
        RECT { left, top, right: left + (r.w * s).round() as i32, bottom: top + (r.h * s).round() as i32 }
    }

    fn dips(&self) -> (f32, f32) {
        let s = 96.0 / self.dpi as f32;
        (self.size.0 as f32 * s, self.size.1 as f32 * s)
    }

    // ---- auto-hide ----

    fn set_visible(&mut self, visible: bool) {
        crate::util::debug_log(|| format!("set_visible({visible}) from visible={}", self.visible));
        self.kill_timer(TIMER_HIDE);
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        if visible {
            // Volume may have changed while hidden (keyboard keys, another device).
            self.sys.refresh_volume();
            self.app_audio = audio::apps();
            self.set_timer(TIMER_AUDIO, 1000);
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    None,
                    self.shown_rect.left,
                    self.cur_y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
            invalidate(self.hwnd);
        } else {
            self.hover = None;
            self.pressed = None;
            self.close_preview();
        }
        self.update_tooltip();
        let to = if visible { self.shown_rect.top } else { self.hidden_y };
        self.anim = Some((self.cur_y, to, Instant::now()));
        ANIMATING.set(true);
    }

    /// One animation frame; called once per display refresh while ANIMATING.
    fn tick_anim(&mut self) {
        let Some((from, to, start)) = self.anim else {
            ANIMATING.set(false);
            return;
        };
        let dur = if self.visible { SHOW_ANIM_MS } else { HIDE_ANIM_MS };
        let t = (start.elapsed().as_secs_f32() * 1000.0 / dur).min(1.0);
        let eased = 1.0 - (1.0 - t).powi(3); // ease-out cubic
        self.cur_y = from + ((to - from) as f32 * eased).round() as i32;
        appbar::move_y(self.hwnd, self.shown_rect.left, self.cur_y);
        if t >= 1.0 {
            self.anim = None;
            ANIMATING.set(false);
            if !self.visible {
                unsafe {
                    let _ = ShowWindow(self.hwnd, SW_HIDE);
                }
            }
        }
    }

    /// The band along the screen edge at the dock's height, the full width of the screen
    /// (moving sideways past the dock's ends doesn't hide it), plus the gap below it.
    fn cursor_in_zone(&self) -> bool {
        let pt = cursor_pos();
        let mut zone = self.shown_rect;
        zone.left = self.monitor.left;
        zone.right = self.monitor.right;
        match self.cfg.edge {
            Edge::Bottom => zone.bottom = zone.bottom.max(self.monitor.bottom),
            Edge::Top => zone.top = zone.top.min(self.monitor.top),
        }
        pt.x >= zone.left && pt.x < zone.right && pt.y >= zone.top && pt.y < zone.bottom
    }

    fn flyout_open(&self) -> bool {
        self.flyout.as_ref().is_some_and(|f| f.kind.is_some())
    }

    fn preview_open(&self) -> bool {
        self.preview.as_ref().is_some_and(Preview::is_open)
    }

    fn schedule_hide(&self) {
        if self.cfg.autohide && self.visible && !self.menu_open && !self.flyout_open() && !self.preview_open() {
            self.set_timer(TIMER_HIDE, HIDE_DELAY_MS);
        }
    }

    fn on_hide_timer(&mut self) {
        self.kill_timer(TIMER_HIDE);
        crate::util::debug_log(|| {
            format!(
                "hide timer: menu={} visible={} flyout={} preview={} in_zone={} popup={}",
                self.menu_open,
                self.visible,
                self.flyout_open(),
                self.preview_open(),
                self.cursor_in_zone(),
                popup_menu_open()
            )
        });
        if self.menu_open || !self.cfg.autohide || !self.visible || self.flyout_open() || self.preview_open() {
            return;
        }
        // Stay up while resting in the gap under the dock (no mouse events arrive there)
        // or while a tray app's popup menu is open.
        if self.cursor_in_zone() || popup_menu_open() {
            self.set_timer(TIMER_HIDE, HIDE_DELAY_MS);
        } else {
            self.set_visible(false);
        }
    }

    fn on_edge_hit(&mut self) {
        crate::util::debug_log(|| {
            format!(
                "edge hit: visible={} anim={} fullscreen={} menu={} flyout={} preview={} cur_y={} shown_top={}",
                self.visible,
                self.anim.is_some(),
                self.fullscreen,
                self.menu_open,
                self.flyout_open(),
                self.preview_open(),
                self.cur_y,
                self.shown_rect.top
            )
        });
        if !self.cfg.autohide || self.fullscreen {
            return;
        }
        if self.visible {
            self.schedule_hide(); // the hide timer keeps checking while the cursor rests here
        } else {
            self.set_visible(true);
        }
    }

    fn on_fullscreen(&mut self, on: bool) {
        self.fullscreen = on;
        appbar::set_topmost(self.hwnd, !on);
        self.update_edge_trigger();
        if on && self.cfg.autohide {
            self.close_flyout();
            self.close_preview();
            self.set_visible(false);
        }
    }

    // ---- state ----

    fn refresh(&mut self) {
        if self.drag.is_some_and(|d| d.2) {
            schedule_refresh(); // after the drop
            return;
        }
        self.model.pinned_only = !self.cfg.running_apps;
        let changed = self.model.refresh(self.hwnd, &self.pinned);
        let fullscreen = is_fullscreen(self.model.foreground, &self.monitor);
        if fullscreen != self.fullscreen {
            self.on_fullscreen(fullscreen);
        }
        if !changed {
            return;
        }
        self.prune_icon_caches();
        self.place();
        self.sync_preview();
    }

    fn on_tray_changed(&mut self) {
        self.tray_items = tray::items();
        if self.flyout.as_ref().is_some_and(|f| f.kind == Some(Kind::Tray)) {
            self.layout_flyout();
        }
        self.place();
    }

    fn on_status_changed(&mut self, what: usize) {
        let before = self.sys.status.dock_glyphs().len();
        match what {
            1 => self.sys.refresh_volume(),
            2 => self.sys.refresh_net(),
            _ => self.sys.refresh_battery(),
        }
        if self.sys.status.dock_glyphs().len() != before {
            self.place();
        }
        invalidate(self.hwnd);
        self.invalidate_flyout();
    }

    fn on_media_changed(&mut self) {
        let info = self.media.info();
        let had = self.media_info.is_some();
        if let Some(m) = &info
            && self.media_art.as_ref().is_none_or(|(k, _)| *k != m.art_key)
        {
            let art = m.art.as_ref().and_then(|b| crate::media::decode_art(b));
            self.media_art = Some((m.art_key.clone(), art));
            if let Some(f) = &mut self.flyout {
                f.canvas.forget_images("art:");
            }
        }
        self.media_info = info;
        if self.flyout.as_ref().and_then(|f| f.kind) == Some(Kind::Quick) {
            if had != self.media_info.is_some() {
                self.layout_flyout();
            }
            self.invalidate_flyout();
        }
    }

    fn prune_icon_caches(&mut self) {
        let live: HashSet<IconSource> = self.model.groups.iter().map(|g| g.icon.clone()).collect();
        self.icons.retain(|k| live.contains(k));
        self.renderer.retain_bitmaps(|k| live.contains(k));
    }

    fn update_theme(&mut self) {
        self.theme = Theme::from_config(&self.cfg);
        self.apply_style();
        self.apply_theme_to_popups();
        invalidate(self.hwnd);
        self.invalidate_flyout();
    }

    fn reload_config(&mut self) {
        self.cfg = config::load();
        if !self.cfg.autohide && !self.visible {
            self.visible = true;
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
        }
        self.reload_pins();
        self.apply_system_taskbar_setting();
        self.apply_start_menu_setting();
        self.update_theme();
        self.reposition();
    }

    fn save_and_apply(&mut self) {
        config::save(&self.cfg);
        self.reload_config();
    }

    fn reload_pins(&mut self) {
        self.pinned = self.cfg.pinned.iter().map(|p| PinnedApp::new(p)).collect();
        self.refresh();
    }

    fn update_clock(&mut self) {
        unsafe {
            let st = GetLocalTime();
            let mut buf = [0u16; 128];
            let n = GetTimeFormatEx(PCWSTR::null(), TIME_NOSECONDS, Some(&st), PCWSTR::null(), Some(&mut buf));
            let time = buf[..(n.max(1) - 1) as usize].to_vec();
            let n = GetDateFormatEx(PCWSTR::null(), DATE_SHORTDATE, Some(&st), PCWSTR::null(), Some(&mut buf), PCWSTR::null());
            let date = buf[..(n.max(1) - 1) as usize].to_vec();
            GetDateFormatEx(PCWSTR::null(), DATE_LONGDATE, Some(&st), PCWSTR::null(), Some(&mut buf), PCWSTR::null());
            self.long_date = from_wide(&buf);
            if time != self.time || date != self.date {
                self.time = time;
                self.date = date;
                invalidate(self.hwnd);
            }
            // Wake exactly once per minute, just after it ticks over.
            let ms = (60 - st.wSecond as u32) * 1000 - st.wMilliseconds as u32 + 20;
            SetTimer(Some(self.hwnd), TIMER_CLOCK, ms, None);
        }
    }

    fn on_prewarm(&mut self) {
        // First run: load the app list, then icons in small batches so the UI stays responsive.
        if self.launcher.ensure_loaded() {
            self.ensure_favorites();
        }
        if self.launcher.prewarm(12) {
            self.set_timer(TIMER_PREWARM, 30);
        } else {
            self.kill_timer(TIMER_PREWARM);
        }
    }

    fn ensure_favorites(&mut self) {
        if self.cfg.start_pins.is_none() {
            let dock_names: Vec<String> = self.pinned.iter().map(|p| p.name.clone()).collect();
            let files_app = match files::manager(&self.cfg.file_manager) {
                files::Manager::Arke(_) => "Arke",
                _ => "File Explorer",
            };
            self.cfg.start_pins = Some(self.launcher.default_favorites(&dock_names, files_app));
            config::save(&self.cfg);
        }
        self.launcher.set_favorites(self.cfg.start_pins.as_deref().unwrap_or_default());
    }

    /// Open windows, for the launcher's `@` search.
    fn window_infos(&mut self) -> Vec<WindowInfo> {
        let mut out = Vec::new();
        for g in &self.model.groups {
            let icon = self.icons.get(&g.icon);
            for &w in &g.windows {
                out.push(WindowInfo { hwnd: w.0 as isize, title: tasks::window_title(w), app: g.name.clone(), icon: icon.clone() });
            }
        }
        out
    }

    fn paint(&mut self) {
        let (width, height) = self.dips();
        let open = self.flyout.as_ref().and_then(|f| f.kind).map(|k| match k {
            Kind::Launcher => Hit::Start,
            Kind::Tray | Kind::Settings => Hit::Chevron,
            Kind::Quick => Hit::Quick,
        });
        let frame = Frame {
            width,
            height,
            layout: &self.layout,
            model: &self.model,
            status: &self.sys.status,
            open,
            hover: self.hover,
            pressed: self.pressed,
            theme: &self.theme,
            backdrop: self.cfg.backdrop,
            edge: self.cfg.edge,
            dock: self.is_dock(),
            visible: true,
            time: &self.time,
            date: &self.date,
            audio: &self.group_audio(),
        };
        self.renderer.draw(self.hwnd, &frame, &mut self.icons);
    }

    // ---- flyouts ----

    fn toggle_flyout(&mut self, kind: Kind) {
        if self.flyout.as_ref().is_some_and(|f| f.kind == Some(kind)) {
            self.close_flyout();
        } else {
            self.open_flyout(kind);
        }
    }

    fn flyout_size(&self, kind: Kind) -> (f32, f32) {
        let scale = self.dpi as f32 / 96.0;
        // Room between the dock and the far side of the screen (flyouts open away from the dock).
        let room = match self.cfg.edge {
            Edge::Bottom => self.shown_rect.top - self.work.top,
            Edge::Top => self.work.bottom - self.shown_rect.bottom,
        };
        let max_h = (room as f32 / scale - 2.0 * FLYOUT_GAP).max(200.0);
        match kind {
            Kind::Launcher => (launcher::W, self.launcher.height().min(max_h)),
            Kind::Settings => (settings_ui::W, settings_ui::height().min(max_h)),
            Kind::Tray => flyout::tray_size(self.tray_items.len()),
            Kind::Quick => (quick::W, self.quick.height(self.media_info.is_some()).min(max_h.max(300.0))),
        }
    }

    fn open_flyout(&mut self, kind: Kind) {
        match kind {
            Kind::Launcher => {
                if self.launcher.ensure_loaded() {
                    self.ensure_favorites();
                    self.set_timer(TIMER_PREWARM, 200);
                }
                let windows = self.window_infos();
                self.launcher.open(windows, self.clips.items.clone(), self.hwnd.0 as isize);
            }
            Kind::Quick => {
                self.sys.refresh_device();
                self.sys.refresh_net();
                self.sys.refresh_battery();
                self.sys.refresh_radios();
                self.quick.open(Page::Main);
                self.quick.page = None;
                self.quick.mic_muted = audio::mic_muted();
                self.quick.dark = theme::system_dark_mode();
                self.quick.awake = self.awake;
            }
            Kind::Tray | Kind::Settings => {}
        }
        self.close_preview();
        let fg = unsafe { GetForegroundWindow() };
        if !self.flyout_open() && fg != self.hwnd && !fg.is_invalid() {
            self.prev_fg = fg;
        }
        if !self.visible {
            self.set_visible(true);
        }
        self.kill_timer(TIMER_HIDE);
        self.label_suppressed = true;
        let Some(f) = &mut self.flyout else { return };
        f.kind = Some(kind);
        f.hover = None;
        f.pressed = None;
        f.dragging = false;
        self.layout_flyout();
        let Some(f) = &self.flyout else { return };
        let hwnd = f.hwnd;
        theme::apply_window_style(hwnd, self.cfg.backdrop, &self.theme, true, true);
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        force_foreground(hwnd);
        invalidate(hwnd);
        invalidate(self.hwnd);
        self.update_tooltip();
        self.publish_tray_rects();
    }

    /// Size and position the open flyout above its dock button.
    fn layout_flyout(&mut self) {
        let Some(kind) = self.flyout.as_ref().and_then(|f| f.kind) else { return };
        let (w_dip, h_dip) = self.flyout_size(kind);
        let (w, h) = (self.px(w_dip), self.px(h_dip));
        let anchor = match kind {
            Kind::Launcher => Hit::Start,
            Kind::Tray | Kind::Settings => Hit::Chevron,
            Kind::Quick => Hit::Quick,
        };
        let button = self.item_screen_rect(anchor).unwrap_or(self.shown_rect);
        // The launcher and settings open centered on screen; the others over their button.
        let centered = matches!(kind, Kind::Launcher | Kind::Settings);
        let cx = if centered { (self.work.left + self.work.right) / 2 } else { (button.left + button.right) / 2 };
        let gap = self.px(FLYOUT_GAP);
        let left = (cx - w / 2).clamp(self.work.left + gap, (self.work.right - w - gap).max(self.work.left + gap));
        let top = match (kind, self.cfg.edge) {
            // The launcher keeps its top edge fixed while results grow and shrink.
            (Kind::Launcher, _) => self.work.top + (self.work.bottom - self.work.top) * 18 / 100,
            (_, Edge::Bottom) => self.shown_rect.top - gap - h,
            (_, Edge::Top) => self.shown_rect.bottom + gap,
        };
        let Some(f) = &mut self.flyout else { return };
        f.size = (w_dip, h_dip);
        f.rect = RECT { left, top, right: left + w, bottom: top + h };
        unsafe {
            let _ = SetWindowPos(f.hwnd, Some(HWND_TOPMOST), left, top, w, h, SWP_NOACTIVATE);
        }
        invalidate(f.hwnd);
    }

    fn close_flyout(&mut self) {
        let Some(f) = &mut self.flyout else { return };
        if f.kind.take().is_none() {
            return;
        }
        f.hover = None;
        f.pressed = None;
        f.dragging = false;
        let hwnd = f.hwnd;
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        invalidate(self.hwnd);
        self.update_tooltip();
        self.publish_tray_rects();
        self.schedule_hide();
    }

    fn invalidate_flyout(&self) {
        if let Some(f) = &self.flyout
            && f.kind.is_some()
        {
            invalidate(f.hwnd);
        }
    }

    fn paint_flyout(&mut self) {
        let dpi = self.dpi as f32;
        let theme = self.theme;
        let Some(f) = &mut self.flyout else { return };
        let Some(kind) = f.kind else { return };
        if !f.canvas.begin(f.hwnd, dpi) {
            return;
        }
        match kind {
            Kind::Tray => flyout::draw_tray(&mut f.canvas, &theme, &self.tray_items, self.rusty_icon.clone(), f.hover, f.pressed),
            Kind::Quick => {
                let art = self.media_art.as_ref().and_then(|(_, a)| a.clone());
                let q = |h: Option<FHit>| match h {
                    Some(FHit::Q(q)) => Some(q),
                    _ => None,
                };
                let (hover, pressed) = (q(f.hover), q(f.pressed));
                self.quick.draw(&mut f.canvas, &theme, &self.sys.status, self.media_info.as_ref(), art, hover, pressed)
            }
            Kind::Launcher => {
                let hover = match f.hover {
                    Some(FHit::Launch(h)) => Some(h),
                    _ => None,
                };
                self.launcher.draw(&mut f.canvas, &theme, f.size.1, hover);
            }
            Kind::Settings => {
                let hover = match f.hover {
                    Some(FHit::Set(h)) => Some(h),
                    _ => None,
                };
                settings_ui::draw(&mut f.canvas, &theme, &self.cfg, shell::autostart_enabled(), hover);
            }
        }
        f.canvas.end();
    }

    fn flyout_hit(&mut self, x: i32, y: i32) -> Option<FHit> {
        let s = 96.0 / self.dpi as f32;
        let (x, y) = (x as f32 * s, y as f32 * s);
        let f = self.flyout.as_mut()?;
        match f.kind? {
            Kind::Tray => flyout::tray_items(self.tray_items.len()).into_iter().find(|(r, _)| r.contains(x, y)).map(|(_, h)| h),
            Kind::Quick => self.quick.items(self.media_info.is_some()).into_iter().find(|(r, _)| r.contains(x, y)).map(|(_, h)| FHit::Q(h)),
            Kind::Launcher => self.launcher.hit(x, y).map(FHit::Launch),
            Kind::Settings => {
                f.set_items = settings_ui::items(&mut f.canvas);
                f.set_items.iter().find(|(r, _)| r.contains(x, y)).map(|(_, h)| FHit::Set(*h))
            }
        }
    }

    fn flyout_tooltip(&self, hit: FHit) -> Option<(String, RECT)> {
        let f = self.flyout.as_ref()?;
        let (text, r) = match hit {
            FHit::Rusty => ("Rusty Taskbar (settings)".to_string(), flyout::tray_items(self.tray_items.len()).first()?.0),
            FHit::Tray(i) => {
                let r = flyout::tray_items(self.tray_items.len()).get(i + 1)?.0;
                (self.tray_items.get(i)?.title().to_owned(), r)
            }
            FHit::Set(h) => (settings_ui::tooltip(h)?, f.set_items.iter().find(|(_, x)| *x == h)?.0),
            _ => return None,
        };
        (!text.is_empty()).then(|| (text, self.flyout_screen_rect(f, r)))
    }

    fn on_flyout_move(&mut self, x: i32, y: i32) {
        let hit = self.flyout_hit(x, y);
        let dragging = self.flyout.as_ref().is_some_and(|f| f.dragging);
        if dragging {
            let s = 96.0 / self.dpi as f32;
            self.drag_quick_slider(x as f32 * s);
            return;
        }
        let Some(f) = &mut self.flyout else { return };
        if !f.tracking {
            let mut tme = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: f.hwnd,
                dwHoverTime: 0,
            };
            f.tracking = unsafe { TrackMouseEvent(&mut tme) }.is_ok();
        }
        if f.hover != hit {
            f.hover = hit;
            invalidate(f.hwnd);
            if let Some(FHit::Tray(i)) = hit
                && let Some(item) = self.tray_items.get(i)
            {
                tray::send(item, TrayMouse::Hover, cursor_pos());
            }
            self.label_suppressed = false;
            self.update_tooltip();
        }
    }

    fn on_flyout_leave(&mut self) {
        let Some(f) = &mut self.flyout else { return };
        f.tracking = false;
        if f.hover.take().is_some() {
            invalidate(f.hwnd);
        }
        self.update_tooltip();
    }

    /// Move a quick-settings slider (volume or an app's volume) to `x` (DIPs).
    fn drag_quick_slider(&mut self, x: f32) {
        let Some((hit, r)) = self.quick_drag else { return };
        let v = self.quick.slider_value(hit, r, x);
        match hit {
            QHit::Slider => {
                self.sys.set_volume(v);
                invalidate(self.hwnd);
            }
            QHit::AppSlider(i) => {
                if let Some(a) = self.quick.apps.get_mut(i) {
                    a.volume = v;
                    a.muted = false;
                    audio::set_app_volume(&a.exe.clone(), v);
                }
            }
            _ => {}
        }
        self.invalidate_flyout();
    }

    fn on_flyout_down(&mut self, x: i32, y: i32) {
        let hit = self.flyout_hit(x, y);
        let s = 96.0 / self.dpi as f32;
        self.quick_drag = match hit {
            Some(FHit::Q(q @ (QHit::Slider | QHit::AppSlider(_)))) => {
                let media = self.media_info.is_some();
                self.quick.items(media).into_iter().find(|(_, h)| *h == q).map(|(r, _)| (q, r))
            }
            _ => None,
        };
        if self.quick_drag.is_some() {
            self.drag_quick_slider(x as f32 * s);
        }
        let dragging = self.quick_drag.is_some();
        let Some(f) = &mut self.flyout else { return };
        f.pressed = hit;
        f.dragging = dragging;
        invalidate(f.hwnd);
        self.label_suppressed = true;
        self.update_tooltip();
    }

    fn on_flyout_up(&mut self, x: i32, y: i32) -> Option<Action> {
        let hit = self.flyout_hit(x, y);
        let f = self.flyout.as_mut()?;
        let pressed = f.pressed.take();
        f.dragging = false;
        invalidate(f.hwnd);
        if hit != pressed {
            return None;
        }
        match hit? {
            FHit::Rusty => {
                self.open_flyout(Kind::Settings);
                None
            }
            FHit::Tray(i) => Some(Action::Tray(self.tray_items.get(i)?.clone(), TrayMouse::Left)),
            FHit::Launch(launcher::LHit::Power) | FHit::Q(QHit::Power) => self.power_menu(),
            FHit::Q(q) => self.on_quick(q),
            FHit::Launch(h) => {
                let target = self.launcher.target(h)?;
                self.run_target(target, ctrl_down())
            }
            FHit::Set(h) => self.on_setting(h),
        }
    }

    /// Lock / sleep / sign out / restart / shut down, from the power buttons.
    fn power_menu(&mut self) -> Option<Action> {
        let items = [(CMD_LOCK, "Lock"), (CMD_SLEEP, "Sleep"), (CMD_SIGN_OUT, "Sign out"), (0, ""), (CMD_RESTART, "Restart"), (CMD_SHUT_DOWN, "Shut down")];
        Some(Action::Menu(MenuRequest {
            owner: self.flyout.as_ref()?.hwnd,
            items: items.iter().map(|(id, label)| (*id, label.to_string(), false)).collect(),
            ctx: MenuCtx::Power,
            exclude: RECT::default(),
            above: true,
        }))
    }

    /// Open whatever a launcher result points at.
    fn run_target(&mut self, target: Target, admin: bool) -> Option<Action> {
        self.launcher.record(&target);
        match target {
            Target::Prefix(p) => {
                self.launcher.use_prefix(p);
                self.layout_flyout();
                None
            }
            Target::Command(cmd) => self.run_command(cmd),
            other => {
                self.close_flyout();
                match other {
                    Target::App(id) => {
                        launcher::launch(&id, admin);
                        None
                    }
                    Target::Window(h) => Some(Action::Activate(HWND(h as _))),
                    Target::File(path) => {
                        // Recent items are shortcuts: act on what they point at.
                        let real = if path.to_lowercase().ends_with(".lnk") { shell::resolve_link(&path).unwrap_or(path.clone()) } else { path.clone() };
                        let fm = &self.cfg.file_manager;
                        if admin {
                            files::show_file(fm, &real);
                            None
                        } else if std::path::Path::new(&real).is_dir() {
                            files::open_folder(fm, &real);
                            None
                        } else {
                            Some(Action::Open(path, None))
                        }
                    }
                    Target::Paste(text) => {
                        shell::copy_text(self.hwnd, &text);
                        Some(Action::Paste(self.prev_fg))
                    }
                    Target::Uri(uri) => Some(Action::Open(uri, None)),
                    Target::Copy(text) => {
                        shell::copy_text(self.hwnd, &text);
                        None
                    }
                    Target::Web(q) => Some(Action::Open(self.cfg.search_url.replace("{}", &url_encode(&q)), None)),
                    _ => None,
                }
            }
        }
    }

    fn run_command(&mut self, cmd: Cmd) -> Option<Action> {
        let power = |a: &mut App, code| a.on_menu(code, &MenuCtx::Power);
        match cmd {
            Cmd::Lock => power(self, CMD_LOCK),
            Cmd::Sleep => power(self, CMD_SLEEP),
            Cmd::Restart => power(self, CMD_RESTART),
            Cmd::ShutDown => power(self, CMD_SHUT_DOWN),
            Cmd::SignOut => power(self, CMD_SIGN_OUT),
            Cmd::Settings => {
                self.open_flyout(Kind::Settings);
                None
            }
            Cmd::Theme(i) => {
                self.cfg.theme = PRESETS[i].id.to_string();
                self.save_and_apply();
                self.layout_flyout();
                None
            }
            other => {
                self.close_flyout();
                match other {
                    Cmd::DarkMode => {
                        shell::toggle_dark_mode();
                        None
                    }
                    Cmd::EmptyBin => {
                        shell::empty_recycle_bin();
                        None
                    }
                    Cmd::ShowDesktop => Some(Action::WinKey(VK_D.0)),
                    Cmd::TaskView => Some(Action::WinKey(VK_TAB.0)),
                    Cmd::Autohide => self.on_menu(CMD_AUTOHIDE, &MenuCtx::Bar),
                    Cmd::EditConfig => self.on_menu(CMD_SETTINGS, &MenuCtx::Bar),
                    Cmd::UpdateRusty => {
                        // The installer downloads the latest release, replaces this copy and restarts it.
                        let script = format!("irm {} | iex", crate::INSTALL_URL);
                        let _ = std::process::Command::new("powershell.exe")
                            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &script])
                            .spawn();
                        None
                    }
                    Cmd::RestartRusty => {
                        if let Ok(exe) = std::env::current_exe() {
                            let _ = std::process::Command::new(exe).arg("--replace").spawn();
                        }
                        None
                    }
                    Cmd::ExitRusty => Some(Action::Exit),
                    Cmd::ClearClipboard => {
                        self.clips.clear();
                        None
                    }
                    _ => None,
                }
            }
        }
    }

    fn on_setting(&mut self, hit: SetHit) -> Option<Action> {
        match hit {
            SetHit::Close => self.close_flyout(),
            SetHit::EditConfig => {
                self.close_flyout();
                return self.on_menu(CMD_SETTINGS, &MenuCtx::Bar);
            }
            SetHit::Toggle(Toggle::Autostart) => shell::set_autostart(!shell::autostart_enabled()),
            other => {
                if settings_ui::apply(&mut self.cfg, other) {
                    self.save_and_apply();
                    self.layout_flyout();
                }
            }
        }
        self.invalidate_flyout();
        None
    }

    /// Refresh what the Sound page lists.
    fn refresh_sound(&mut self) {
        self.quick.outputs = audio::outputs();
        let mut apps = audio::apps();
        apps.sort_by(|a, b| b.playing.cmp(&a.playing).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        self.quick.apps = apps;
    }

    fn set_awake(&mut self, on: bool) {
        use windows::Win32::System::Power::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState};
        self.awake = on;
        self.quick.awake = on;
        unsafe {
            SetThreadExecutionState(if on { ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED } else { ES_CONTINUOUS });
        }
    }

    fn on_quick(&mut self, hit: QHit) -> Option<Action> {
        let mut relayout = false;
        let action = match hit {
            QHit::Tile(Tile::Wifi) => {
                let on = self.sys.status.wifi_radio != Some(true);
                self.sys.set_radio(true, on);
                None
            }
            QHit::Tile(Tile::Bluetooth) => {
                let on = self.sys.status.bt_radio != Some(true);
                self.sys.set_radio(false, on);
                None
            }
            QHit::Tile(Tile::DarkMode) => {
                shell::toggle_dark_mode();
                self.quick.dark = !self.quick.dark;
                None
            }
            QHit::Tile(Tile::Mic) => {
                if let Some(m) = self.quick.mic_muted {
                    audio::set_mic_muted(!m);
                }
                self.quick.mic_muted = audio::mic_muted();
                None
            }
            QHit::Tile(Tile::Awake) => {
                self.set_awake(!self.awake);
                None
            }
            QHit::Tile(Tile::Project) => {
                self.close_flyout();
                Some(Action::WinKey(0x50)) // Win+P
            }
            QHit::More(Tile::Wifi) => {
                self.quick.open(Page::Wifi);
                self.quick.wifi = self.wifi.snapshot();
                self.wifi.scan();
                relayout = true;
                None
            }
            QHit::More(Tile::Bluetooth) => {
                self.quick.open(Page::Bluetooth);
                self.quick.bt = self.bt.snapshot();
                self.bt.refresh();
                relayout = true;
                None
            }
            QHit::More(_) => None,
            QHit::SoundMore => {
                self.quick.open(Page::Sound);
                self.refresh_sound();
                relayout = true;
                None
            }
            QHit::Mute => {
                self.sys.toggle_mute();
                invalidate(self.hwnd);
                None
            }
            QHit::Slider | QHit::AppSlider(_) | QHit::Password => None,
            QHit::MediaPlay | QHit::MediaNext | QHit::MediaPrev => {
                let cmd = match hit {
                    QHit::MediaPlay => MediaCmd::PlayPause,
                    QHit::MediaNext => MediaCmd::Next,
                    _ => MediaCmd::Prev,
                };
                // Flip the icon at once; the real state follows.
                if cmd == MediaCmd::PlayPause
                    && let Some(m) = &mut self.media_info
                {
                    m.playing = !m.playing;
                }
                self.media.send(cmd);
                None
            }
            QHit::Network => {
                if self.sys.status.wifi_radio.is_some() {
                    return self.on_quick(QHit::More(Tile::Wifi));
                }
                self.close_flyout();
                Some(Action::Open("ms-settings:network-status".into(), None))
            }
            QHit::Settings => {
                self.close_flyout();
                Some(Action::Open("ms-settings:".into(), None))
            }
            QHit::Power => self.power_menu(),
            QHit::Back => {
                self.quick.page = None;
                self.quick.expanded = None;
                relayout = true;
                None
            }
            QHit::PageToggle => {
                let wifi = self.quick.page() == Page::Wifi;
                let cur = if wifi { self.sys.status.wifi_radio } else { self.sys.status.bt_radio };
                self.sys.set_radio(wifi, cur != Some(true));
                None
            }
            QHit::Net(i) => {
                self.quick.expanded = if self.quick.expanded == Some(i) { None } else { Some(i) };
                self.quick.password.clear();
                self.quick.wifi.error = None;
                relayout = true;
                None
            }
            QHit::NetAction => {
                let n = self.quick.expanded.and_then(|i| self.quick.wifi.networks.get(i)).cloned()?;
                if n.connected {
                    self.wifi.disconnect();
                } else {
                    let pw = (!self.quick.password.is_empty()).then(|| self.quick.password.clone());
                    self.wifi.connect(&n.ssid, pw);
                }
                self.quick.password.clear();
                self.quick.wifi.scanning = true;
                None
            }
            QHit::Bt(i) => {
                let d = self.quick.bt.devices.get(i)?;
                if d.can_connect {
                    return self.on_quick(QHit::BtAction(i));
                }
                self.close_flyout();
                Some(Action::Open("ms-settings:bluetooth".into(), None))
            }
            QHit::BtAction(i) => {
                let d = self.quick.bt.devices.get_mut(i)?;
                if !d.busy {
                    d.busy = true;
                    self.bt.set_connected(d.address, !d.connected);
                }
                None
            }
            QHit::Output(i) => {
                let id = self.quick.outputs.get(i)?.id.clone();
                audio::set_default_output(&id);
                self.sys.refresh_device();
                self.refresh_sound();
                invalidate(self.hwnd);
                None
            }
            QHit::AppMute(i) => {
                let a = self.quick.apps.get(i)?.clone();
                audio::set_app_muted(&a.exe, !a.muted);
                self.refresh_sound();
                None
            }
            QHit::PageSettings => {
                let uri = quick::settings_uri(self.quick.page());
                self.close_flyout();
                Some(Action::Open(uri.into(), None))
            }
        };
        if relayout {
            self.layout_flyout();
        }
        self.invalidate_flyout();
        action
    }

    /// The audio entry for a dock app (matched by exe, which covers browsers' helper processes).
    fn audio_for(&self, i: usize) -> Option<&audio::AppAudio> {
        let g = self.model.groups.get(i)?;
        let key = g.launch.as_deref().map(|l| l.to_lowercase()).filter(|l| l.ends_with(".exe")).unwrap_or_else(|| g.key.clone());
        self.app_audio.iter().find(|a| a.exe == key || a.exe == g.key)
    }

    fn group_audio(&self) -> Vec<Option<(bool, bool)>> {
        (0..self.model.groups.len()).map(|i| self.audio_for(i).map(|a| (a.playing, a.muted))).collect()
    }

    /// Re-read which apps make sound; repaint when the badges change.
    fn on_audio_timer(&mut self) {
        if !self.visible {
            self.kill_timer(TIMER_AUDIO);
            return;
        }
        let before = self.group_audio();
        self.app_audio = audio::apps();
        if self.group_audio() != before {
            invalidate(self.hwnd);
        }
    }

    /// Scroll over a dock app: change that app's volume only.
    fn on_dock_wheel(&mut self, delta: i32) {
        let Some(Hit::Group(i)) = self.hover else { return };
        if self.app_audio.is_empty() {
            self.app_audio = audio::apps();
        }
        let Some(a) = self.audio_for(i).cloned() else { return };
        let v = (a.volume + delta as f32 / 120.0 * 0.05).clamp(0.0, 1.0);
        audio::set_app_volume(&a.exe, v);
        if let Some(e) = self.app_audio.iter_mut().find(|e| e.exe == a.exe) {
            e.volume = v;
            e.muted = false;
        }
        self.close_preview();
        self.label_suppressed = false;
        self.update_tooltip();
        invalidate(self.hwnd);
    }

    fn on_flyout_right(&mut self, x: i32, y: i32) -> Option<Action> {
        match self.flyout_hit(x, y)? {
            FHit::Rusty => Some(self.dock_menu(None)),
            FHit::Tray(i) => Some(Action::Tray(self.tray_items.get(i)?.clone(), TrayMouse::Right)),
            FHit::Launch(h) => {
                let Target::App(id) = self.launcher.target(h)? else { return None };
                let item = if self.launcher.is_favorite(&id) {
                    (CMD_START_UNPIN, "Remove from favorites".to_string(), false)
                } else {
                    (CMD_START_PIN, "Add to favorites".to_string(), false)
                };
                Some(Action::Menu(MenuRequest {
                    owner: self.flyout.as_ref()?.hwnd,
                    items: vec![item],
                    ctx: MenuCtx::StartApp(id),
                    exclude: RECT::default(),
                    above: false,
                }))
            }
            _ => None,
        }
    }

    fn on_flyout_double(&mut self, x: i32, y: i32) -> Option<Action> {
        match self.flyout_hit(x, y)? {
            FHit::Tray(i) => Some(Action::Tray(self.tray_items.get(i)?.clone(), TrayMouse::Double)),
            _ => None,
        }
    }

    fn on_flyout_wheel(&mut self, delta: i32) {
        match self.flyout.as_ref().and_then(|f| f.kind) {
            Some(Kind::Launcher) => self.launcher.wheel(delta),
            Some(Kind::Quick) if self.quick.page() == Page::Main => {
                let v = self.sys.status.volume + delta as f32 / 120.0 * 0.02;
                self.sys.set_volume(v);
                invalidate(self.hwnd);
            }
            Some(Kind::Quick) => {
                self.quick.wheel(delta);
                self.layout_flyout();
            }
            _ => return,
        }
        self.invalidate_flyout();
    }

    fn on_flyout_key(&mut self, vk: u16) -> Option<Action> {
        let kind = self.flyout.as_ref().and_then(|f| f.kind)?;
        if kind == Kind::Quick && self.quick.page() != Page::Main {
            match vk {
                v if v == VK_ESCAPE.0 => {
                    if self.quick.expanded.take().is_none() {
                        self.quick.page = None;
                    }
                    self.layout_flyout();
                }
                v if v == VK_RETURN.0 && self.quick.expanded.is_some() => return self.on_quick(QHit::NetAction),
                _ => {}
            }
            return None;
        }
        if kind != Kind::Launcher {
            if vk == VK_ESCAPE.0 {
                self.close_flyout();
            }
            return None;
        }
        match self.launcher.on_key(vk, ctrl_down()) {
            KeyResult::None => None,
            KeyResult::Redraw => {
                self.layout_flyout();
                None
            }
            KeyResult::Close => {
                self.close_flyout();
                None
            }
            KeyResult::Run(target, admin) => self.run_target(target, admin),
        }
    }

    /// Win+A quick settings, Win+V clipboard history, Win+1..9 the dock's apps.
    fn on_win_key(&mut self, vk: u16) -> Option<Action> {
        match vk {
            v if v == VK_A.0 => {
                self.toggle_flyout(Kind::Quick);
                None
            }
            v if v == VK_E.0 => {
                files::open_home(&self.cfg.file_manager);
                None
            }
            v if v == VK_V.0 => {
                let showing = self.flyout.as_ref().and_then(|f| f.kind) == Some(Kind::Launcher) && self.launcher.query.starts_with(';');
                if showing {
                    self.close_flyout();
                } else {
                    self.open_flyout(Kind::Launcher);
                    self.launcher.use_prefix(';');
                    self.layout_flyout();
                }
                None
            }
            0x31..=0x39 => {
                let i = (vk - 0x31) as usize;
                self.model.groups.get(i)?;
                self.close_flyout();
                match self.on_click(Hit::Group(i))? {
                    Action::Activate(h) => Some(Action::ActivateForced(h)),
                    other => Some(other),
                }
            }
            _ => None,
        }
    }

    fn on_flyout_char(&mut self, c: char) {
        // Typing a Wi-Fi password.
        if self.flyout.as_ref().and_then(|f| f.kind) == Some(Kind::Quick)
            && self.quick.page() == Page::Wifi
            && self.quick.expanded.is_some()
        {
            match c {
                '\u{8}' => {
                    self.quick.password.pop();
                }
                c if !c.is_control() && self.quick.password.len() < 128 => self.quick.password.push(c),
                _ => return,
            }
            self.invalidate_flyout();
            return;
        }
        if self.flyout.as_ref().and_then(|f| f.kind) == Some(Kind::Launcher) && self.launcher.on_char(c) {
            // Results change the height; the top edge stays put.
            self.layout_flyout();
        }
    }

    // ---- dock input ----

    fn hit_test(&self, x: i32, y: i32) -> Option<Hit> {
        let s = 96.0 / self.dpi as f32;
        let (x, y) = (x as f32 * s, y as f32 * s);
        self.layout.items.iter().find(|i| i.rect.contains(x, y)).map(|i| i.hit)
    }

    fn set_hover(&mut self, hit: Option<Hit>) {
        if hit == self.hover {
            return;
        }
        self.hover = hit;
        self.label_suppressed = false;
        self.on_hover_preview(hit);
        self.update_tooltip();
        invalidate(self.hwnd);
    }

    // ---- window previews ----

    /// The group whose windows to preview when `hit` is hovered.
    fn preview_group(&self, hit: Option<Hit>) -> Option<usize> {
        let Some(Hit::Group(i)) = hit else { return None };
        let ok = self.cfg.window_previews && !self.flyout_open() && !self.menu_open && self.pressed.is_none();
        (ok && !self.model.groups.get(i)?.windows.is_empty()).then_some(i)
    }

    fn on_hover_preview(&mut self, hit: Option<Hit>) {
        match self.preview_group(hit) {
            // Already showing one: switch at once, like moving along macOS' dock.
            Some(i) if self.preview_open() => self.show_preview(i),
            Some(_) => self.set_timer(TIMER_PREVIEW, PREVIEW_DELAY_MS),
            None => {
                self.kill_timer(TIMER_PREVIEW);
                // Leaving the dock (towards the previews) keeps them; another button closes them.
                if hit.is_some() {
                    self.close_preview();
                }
            }
        }
    }

    fn on_preview_timer(&mut self) {
        self.kill_timer(TIMER_PREVIEW);
        if let Some(i) = self.preview_group(self.hover) {
            self.show_preview(i);
        }
    }

    fn show_preview(&mut self, i: usize) {
        crate::util::debug_log(|| format!("show_preview({i})"));
        let Some(g) = self.model.groups.get(i) else { return };
        let key = g.key.clone();
        let windows: Vec<(HWND, String)> = g.windows.iter().map(|&w| (w, tasks::window_title(w))).collect();
        let Some(anchor) = self.item_screen_rect(Hit::Group(i)) else { return };
        let scale = self.dpi as f32 / 96.0;
        let gap = self.px(FLYOUT_GAP);
        let max_w = (self.work.right - self.work.left - 2 * gap) as f32 / scale;
        let (dpi, work, edge, shown) = (self.dpi, self.work, self.cfg.edge, self.shown_rect);
        let Some(p) = &mut self.preview else { return };
        let (w_dip, h_dip) = p.set(key, windows, max_w);
        let (w, h) = ((w_dip * scale).round() as i32, (h_dip * scale).round() as i32);
        let cx = (anchor.left + anchor.right) / 2;
        let left = (cx - w / 2).clamp(work.left + gap, (work.right - w - gap).max(work.left + gap));
        let top = match edge {
            Edge::Bottom => shown.top - gap - h,
            Edge::Top => shown.bottom + gap,
        };
        p.anchor = anchor;
        p.place(RECT { left, top, right: left + w, bottom: top + h }, dpi);
        invalidate(p.hwnd);
        self.set_timer(TIMER_PREVIEW_CHECK, 100);
        self.update_tooltip();
    }

    fn close_preview(&mut self) {
        crate::util::debug_log(|| format!("close_preview (open={})", self.preview_open()));
        self.kill_timer(TIMER_PREVIEW);
        let Some(p) = &mut self.preview else { return };
        if !p.is_open() {
            return;
        }
        p.hide();
        self.kill_timer(TIMER_PREVIEW_CHECK);
        self.kill_timer(TIMER_PEEK);
        self.update_tooltip();
        self.schedule_hide();
    }

    /// Windows opened or closed while the previews show: update them in place.
    fn sync_preview(&mut self) {
        let Some(key) = self.preview.as_ref().and_then(|p| p.group.clone()) else { return };
        match self.model.groups.iter().position(|g| g.key == key && !g.windows.is_empty()) {
            Some(i) => self.show_preview(i),
            None => self.close_preview(),
        }
    }

    /// Close the previews once the pointer has been away from them and their button for a moment.
    fn on_preview_check(&mut self) {
        let pt = cursor_pos();
        let menu_open = self.menu_open;
        let Some(p) = &mut self.preview else { return };
        if !p.is_open() {
            self.kill_timer(TIMER_PREVIEW_CHECK);
            return;
        }
        let inside = |r: RECT| pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom;
        let a = p.anchor;
        // The button plus the gap between it and the panel.
        let bridge = RECT { left: a.left, right: a.right, top: a.top.min(p.rect.bottom), bottom: a.bottom.max(p.rect.top) };
        if inside(p.rect) || inside(bridge) || menu_open {
            p.misses = 0;
        } else {
            p.misses += 1;
            if p.misses >= 3 {
                self.close_preview();
            }
        }
    }

    fn paint_preview(&mut self) {
        let Some(key) = self.preview.as_ref().and_then(|p| p.group.clone()) else { return };
        let icon = self.model.groups.iter().find(|g| g.key == key).map(|g| g.icon.clone());
        let icon = icon.and_then(|src| self.icons.get(&src));
        let (theme, dpi, fg) = (self.theme, self.dpi, self.model.foreground);
        let Some(p) = &mut self.preview else { return };
        p.draw(&theme, dpi, &format!("icon:{key}"), icon, fg);
    }

    fn on_preview_move(&mut self, x: i32, y: i32) {
        let s = 96.0 / self.dpi as f32;
        let Some(p) = &mut self.preview else { return };
        if !p.tracking {
            let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: p.hwnd, dwHoverTime: 0 };
            p.tracking = unsafe { TrackMouseEvent(&mut tme) }.is_ok();
        }
        let hit = p.hit(x as f32 * s, y as f32 * s);
        p.misses = 0;
        if p.hover == hit {
            return;
        }
        p.hover = hit;
        invalidate(p.hwnd);
        match hit {
            // Already peeking: follow the pointer at once; otherwise wait a moment.
            Some(PHit::Card(i)) if p.peeking.is_some() => p.set_peek(Some(i)),
            Some(PHit::Card(_)) => self.set_timer(TIMER_PEEK, PEEK_DELAY_MS),
            Some(PHit::Close(_)) => {}
            None => {
                p.set_peek(None);
                self.kill_timer(TIMER_PEEK);
            }
        }
    }

    fn on_peek_timer(&mut self) {
        self.kill_timer(TIMER_PEEK);
        let Some(p) = &mut self.preview else { return };
        if let Some(PHit::Card(i)) = p.hover {
            p.set_peek(Some(i));
        }
    }

    fn on_preview_leave(&mut self) {
        let Some(p) = &mut self.preview else { return };
        p.tracking = false;
        p.set_peek(None);
        if p.hover.take().is_some() {
            invalidate(p.hwnd);
        }
        self.kill_timer(TIMER_PEEK);
    }

    fn on_preview_down(&mut self, x: i32, y: i32) {
        let s = 96.0 / self.dpi as f32;
        let Some(p) = &mut self.preview else { return };
        p.pressed = p.hit(x as f32 * s, y as f32 * s);
        invalidate(p.hwnd);
    }

    fn on_preview_up(&mut self, x: i32, y: i32, middle: bool) -> Option<Action> {
        let s = 96.0 / self.dpi as f32;
        let p = self.preview.as_mut()?;
        let hit = p.hit(x as f32 * s, y as f32 * s);
        let pressed = p.pressed.take();
        invalidate(p.hwnd);
        if !middle && hit != pressed {
            return None;
        }
        p.set_peek(None);
        match hit? {
            PHit::Close(i) => Some(Action::Close(vec![p.items.get(i)?.hwnd])),
            PHit::Card(i) if middle => Some(Action::Close(vec![p.items.get(i)?.hwnd])),
            PHit::Card(i) => {
                let h = p.items.get(i)?.hwnd;
                self.close_preview();
                Some(Action::Activate(h))
            }
        }
    }

    fn tooltip_text(&self, hit: Hit) -> String {
        match hit {
            Hit::Start => "Start".into(),
            Hit::Group(i) => {
                let name = self.model.groups.get(i).map(|g| g.name.clone()).unwrap_or_default();
                match self.audio_for(i) {
                    Some(a) if a.muted => format!("{name}  \u{00B7}  muted"),
                    Some(a) => format!("{name}  \u{00B7}  volume {}%  (scroll to change)", (a.volume * 100.0).round()),
                    None => name,
                }
            }
            Hit::Chevron => "Background apps".into(),
            Hit::Quick => {
                let s = &self.sys.status;
                let vol = if s.muted { "Muted".to_string() } else { format!("Volume {}%", (s.volume * 100.0).round()) };
                format!("{}  \u{00B7}  {vol}", s.net_label())
            }
            Hit::Clock => self.long_date.clone(),
        }
    }

    fn update_tooltip(&mut self) {
        let can_show = self.visible && self.anim.is_none() && self.pressed.is_none() && !self.label_suppressed;
        // Labels for flyout items take priority (e.g. background-app names).
        let flyout_target = self
            .flyout
            .as_ref()
            .and_then(|f| f.hover)
            .filter(|_| can_show)
            .and_then(|h| self.flyout_tooltip(h))
            // Beside the item, on the side away from the dock (above it for a bottom dock).
            .map(|(t, rc)| (t, rc, if self.cfg.edge == Edge::Bottom { rc.top } else { rc.bottom }));
        let target = flyout_target.or_else(|| {
            // Dock labels only when no flyout or previews are open (they'd overlap them).
            let hit = self.hover.filter(|_| can_show && !self.flyout_open() && !self.preview_open())?;
            let text = self.tooltip_text(hit);
            let rc = self.item_screen_rect(hit)?;
            let y = if self.cfg.edge == Edge::Bottom { self.shown_rect.top } else { self.shown_rect.bottom };
            (!text.is_empty()).then_some((text, rc, y))
        });
        let above = self.cfg.edge == Edge::Bottom;
        let gap = self.px(8.0);
        let dpi = self.dpi;
        let Some(tooltip) = &mut self.tooltip else { return };
        match target {
            Some((text, rc, y)) => tooltip.show(&text, (rc.left + rc.right) / 2, y, above, gap, dpi),
            None => tooltip.hide(),
        }
    }

    fn on_mouse_move(&mut self, x: i32, y: i32) {
        if !self.tracking_mouse {
            let mut tme = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.hwnd,
                dwHoverTime: 0,
            };
            self.tracking_mouse = unsafe { TrackMouseEvent(&mut tme) }.is_ok();
        }
        if self.cfg.autohide {
            self.kill_timer(TIMER_HIDE);
        }
        if self.on_drag_move(x) {
            return;
        }
        self.set_hover(self.hit_test(x, y));
    }

    // ---- drag to reorder ----

    /// Returns true while a drag is under way (the move is consumed).
    fn on_drag_move(&mut self, x: i32) -> bool {
        let Some((index, start_x, active)) = self.drag else { return false };
        if !active {
            if (x - start_x).abs() < self.px(6.0) {
                return false;
            }
            self.close_preview();
            self.kill_timer(TIMER_PREVIEW);
            self.label_suppressed = true;
            self.update_tooltip();
        }
        // The app slot whose center is nearest the pointer.
        let s = 96.0 / self.dpi as f32;
        let xd = x as f32 * s;
        let target = self
            .layout
            .items
            .iter()
            .filter_map(|it| match it.hit {
                Hit::Group(i) => Some((i, (it.rect.center().0 - xd).abs())),
                _ => None,
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map_or(index, |t| t.0);
        if target != index && index < self.model.groups.len() && target < self.model.groups.len() {
            let g = self.model.groups.remove(index);
            self.model.groups.insert(target, g);
        }
        self.drag = Some((target, start_x, true));
        self.pressed = Some(Hit::Group(target));
        self.hover = Some(Hit::Group(target));
        invalidate(self.hwnd);
        true
    }

    /// Drop: remember the new order. An app dropped among the pinned ones gets pinned there.
    fn finish_drag(&mut self) {
        let Some((index, _, true)) = self.drag.take() else {
            self.drag = None;
            return;
        };
        let last_pinned = self.model.groups.iter().rposition(|g| g.pinned);
        if let Some(g) = self.model.groups.get_mut(index)
            && !g.pinned
            && last_pinned.is_some_and(|lp| index < lp)
            && g.launch.is_some()
        {
            g.pinned = true;
        }
        let raw_for = |key: &str, cfg: &Config| cfg.pinned.iter().find(|p| PinnedApp::new(p).key == key).cloned();
        let pinned: Vec<String> = self
            .model
            .groups
            .iter()
            .filter(|g| g.pinned)
            .filter_map(|g| raw_for(&g.key, &self.cfg).or_else(|| g.launch.clone()))
            .collect();
        if pinned != self.cfg.pinned {
            self.cfg.pinned = pinned;
            config::save(&self.cfg);
            self.pinned = self.cfg.pinned.iter().map(|p| PinnedApp::new(p)).collect();
        }
        self.pressed = None;
        self.refresh();
        self.place();
        invalidate(self.hwnd);
    }

    fn on_mouse_leave(&mut self) {
        crate::util::debug_log(|| "dock: mouse leave".into());
        self.tracking_mouse = false;
        self.set_hover(None);
        self.schedule_hide();
    }

    fn on_click(&mut self, hit: Hit) -> Option<Action> {
        match hit {
            Hit::Start => {
                if self.cfg.custom_start_menu {
                    self.toggle_flyout(Kind::Launcher);
                } else {
                    shell::press_win(None);
                }
                None
            }
            Hit::Chevron => {
                self.toggle_flyout(Kind::Tray);
                None
            }
            Hit::Quick => {
                self.toggle_flyout(Kind::Quick);
                None
            }
            Hit::Clock => {
                self.close_flyout();
                Some(Action::WinKey(VK_N.0))
            }
            Hit::Group(i) => {
                self.close_flyout();
                self.close_preview();
                let g = self.model.groups.get(i)?;
                let fg = self.model.foreground;
                match g.windows.as_slice() {
                    [] => g.launch.clone().map(|p| Action::Open(p, None)),
                    [w] if *w == fg && !unsafe { IsIconic(*w) }.as_bool() => Some(Action::Minimize(*w)),
                    [w] => Some(Action::Activate(*w)),
                    ws => {
                        // Several windows: cycle through them, starting from the most recent.
                        let next = match ws.iter().position(|w| *w == fg) {
                            Some(i) => ws[(i + 1) % ws.len()],
                            None => self.model.most_recent(g)?,
                        };
                        Some(Action::Activate(next))
                    }
                }
            }
        }
    }

    fn on_middle_click(&self, hit: Hit) -> Option<Action> {
        let Hit::Group(i) = hit else { return None };
        self.model.groups.get(i)?.launch.clone().map(|p| Action::Open(p, None))
    }

    fn dock_menu(&mut self, hit: Option<Hit>) -> Action {
        self.close_flyout();
        self.close_preview();
        let group = match hit {
            Some(Hit::Group(i)) => self.model.groups.get(i),
            _ => None,
        };
        let (items, ctx): (Vec<(u32, &str, bool)>, MenuCtx) = match group {
            Some(g) => {
                let mut items = Vec::new();
                if g.launch.is_some() {
                    items.push((CMD_NEW, "New window", false));
                    items.push(if g.pinned { (CMD_UNPIN, "Unpin from dock", false) } else { (CMD_PIN, "Pin to dock", false) });
                }
                if let Some(i) = self.model.groups.iter().position(|x| x.key == g.key)
                    && let Some(a) = self.audio_for(i)
                {
                    items.push((0, "", false));
                    items.push((CMD_MUTE_APP, "Mute this app", a.muted));
                }
                if !g.windows.is_empty() {
                    items.push((0, "", false));
                    items.push((CMD_CLOSE, if g.windows.len() == 1 { "Close window" } else { "Close all windows" }, false));
                }
                (items, MenuCtx::Group(g.key.clone()))
            }
            None => (
                vec![
                    (CMD_RUSTY_SETTINGS, "Rusty settings", false),
                    (CMD_TASKMGR, "Task Manager", false),
                    (0, "", false),
                    (CMD_AUTOHIDE, "Automatically hide", self.cfg.autohide),
                    (CMD_HIDE_WINDOWS_TASKBAR, "Hide Windows taskbar", self.cfg.hide_system_taskbar),
                    (CMD_AUTOSTART, "Start with Windows", shell::autostart_enabled()),
                    (0, "", false),
                    (CMD_SETTINGS, "Edit settings", false),
                    (CMD_RELOAD, "Reload settings", false),
                    (0, "", false),
                    (CMD_EXIT, "Exit Rusty Taskbar", false),
                ],
                MenuCtx::Bar,
            ),
        };
        Action::Menu(MenuRequest {
            owner: self.hwnd,
            items: items.into_iter().map(|(id, s, c)| (id, s.to_string(), c)).collect(),
            ctx,
            exclude: self.shown_rect,
            above: self.cfg.edge == Edge::Bottom,
        })
    }

    fn on_menu(&mut self, cmd: u32, ctx: &MenuCtx) -> Option<Action> {
        let group = match ctx {
            MenuCtx::Group(key) => self.model.groups.iter().find(|g| &g.key == key).cloned(),
            _ => None,
        };
        match cmd {
            CMD_NEW => group?.launch.map(|p| Action::Open(p, None)),
            CMD_PIN => {
                self.cfg.pinned.push(shell::expand_known_folder(&group?.launch?));
                config::save(&self.cfg);
                self.reload_pins();
                None
            }
            CMD_UNPIN => {
                let key = group?.key;
                self.cfg.pinned.retain(|p| PinnedApp::new(p).key != key);
                config::save(&self.cfg);
                self.reload_pins();
                None
            }
            CMD_CLOSE => Some(Action::Close(group?.windows)),
            CMD_MUTE_APP => {
                let key = group?.key;
                let i = self.model.groups.iter().position(|g| g.key == key)?;
                let a = self.audio_for(i)?.clone();
                audio::set_app_muted(&a.exe, !a.muted);
                self.app_audio = audio::apps();
                invalidate(self.hwnd);
                None
            }
            CMD_TASKMGR => Some(Action::Open("taskmgr.exe".into(), None)),
            CMD_RUSTY_SETTINGS => {
                self.open_flyout(Kind::Settings);
                None
            }
            CMD_AUTOHIDE => {
                self.cfg.autohide = !self.cfg.autohide;
                self.save_and_apply();
                None
            }
            CMD_HIDE_WINDOWS_TASKBAR => {
                self.cfg.hide_system_taskbar = !self.cfg.hide_system_taskbar;
                self.save_and_apply();
                None
            }
            CMD_AUTOSTART => {
                shell::set_autostart(!shell::autostart_enabled());
                None
            }
            CMD_SETTINGS => {
                config::save_if_missing(&self.cfg);
                Some(Action::Open("notepad.exe".into(), Some(format!("\"{}\"", config::path().display()))))
            }
            CMD_RELOAD => {
                self.reload_config();
                None
            }
            CMD_EXIT => Some(Action::Exit),
            CMD_START_PIN | CMD_START_UNPIN => {
                let MenuCtx::StartApp(id) = ctx else { return None };
                let pins = self.cfg.start_pins.get_or_insert_with(Vec::new);
                pins.retain(|p| p != id);
                if cmd == CMD_START_PIN {
                    pins.push(id.clone());
                }
                config::save(&self.cfg);
                self.launcher.set_favorites(self.cfg.start_pins.as_deref().unwrap_or_default());
                self.layout_flyout();
                None
            }
            CMD_LOCK | CMD_SIGN_OUT | CMD_SLEEP | CMD_RESTART | CMD_SHUT_DOWN => {
                self.close_flyout();
                unsafe {
                    match cmd {
                        CMD_LOCK => {
                            let _ = LockWorkStation();
                        }
                        CMD_SIGN_OUT => {
                            let _ = ExitWindowsEx(EWX_LOGOFF, SHUTDOWN_REASON(0));
                        }
                        CMD_SLEEP => {
                            // SetSuspendState needs the shutdown privilege switched on in our
                            // token; it's present but off by default, and without it the call
                            // silently does nothing.
                            enable_shutdown_privilege();
                            if SetSuspendState(0, 0, 0) == 0 {
                                let err = windows::core::Error::from_thread();
                                crate::util::debug_log(|| format!("SetSuspendState failed: {err}"));
                            }
                        }
                        CMD_RESTART => return Some(Action::Open("shutdown.exe".into(), Some("/r /t 0".into()))),
                        _ => return Some(Action::Open("shutdown.exe".into(), Some("/s /t 0".into()))),
                    }
                }
                None
            }
            _ => None,
        }
    }
}

/// Switch on SeShutdownPrivilege for this process (needed for sleep).
fn enable_shutdown_privilege() {
    use windows::Win32::Foundation::{CloseHandle, HANDLE, LUID};
    use windows::Win32::Security::{
        AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED, SE_SHUTDOWN_NAME,
        TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token).is_err() {
            return;
        }
        let mut luid = LUID::default();
        if LookupPrivilegeValueW(None, SE_SHUTDOWN_NAME, &mut luid).is_ok() {
            let tp = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }],
            };
            let _ = AdjustTokenPrivileges(token, false, Some(&tp), 0, None, None);
        }
        let _ = CloseHandle(token);
    }
}

/// A game or video covering our whole monitor: no caption, not merely maximized.
/// (With the Windows taskbar hidden, maximized windows also cover the monitor.)
fn is_fullscreen(h: HWND, monitor: &RECT) -> bool {
    if h.is_invalid() {
        return false;
    }
    unsafe {
        if IsZoomed(h).as_bool() || h == GetDesktopWindow() || h == GetShellWindow() {
            return false;
        }
        if matches!(tasks::class_name(h).as_str(), "Progman" | "WorkerW") {
            return false;
        }
        let style = GetWindowLongPtrW(h, GWL_STYLE) as u32;
        if style & WS_CAPTION.0 == WS_CAPTION.0 {
            return false;
        }
        let mut r = RECT::default();
        GetWindowRect(h, &mut r).is_ok()
            && r.left <= monitor.left
            && r.top <= monitor.top
            && r.right >= monitor.right
            && r.bottom >= monitor.bottom
    }
}

fn ctrl_down() -> bool {
    unsafe { GetKeyState(VK_CONTROL.0 as i32) < 0 }
}

fn url_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            b' ' => "+".to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// A native popup menu (ours or a tray app's) is on screen.
fn popup_menu_open() -> bool {
    unsafe { FindWindowW(w!("#32768"), None).is_ok_and(|h| IsWindowVisible(h).as_bool()) }
}

unsafe extern "system" fn win_event(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if id_object != OBJID_WINDOW.0 || id_child != CHILDID_SELF as i32 {
        return;
    }
    if event == EVENT_OBJECT_SHOW {
        if appbar::is_tray(hwnd) {
            unsafe { SetTimer(Some(main_hwnd()), TIMER_REHIDE, 50, None) };
        }
        return;
    }
    if event == EVENT_SYSTEM_FOREGROUND {
        tray::ensure_on_top();
    }
    schedule_refresh();
}

fn lparam_point(lp: LPARAM) -> (i32, i32) {
    ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32)
}

unsafe extern "system" fn flyout_wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let (x, y) = lparam_point(lp);
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(hwnd, &mut ps);
                with_app(App::paint_flyout);
                let _ = EndPaint(hwnd, &ps);
                return LRESULT(0);
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_ACTIVATE => {
                // Clicking anywhere else closes the flyout, like Windows' own flyouts.
                if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE {
                    with_app(App::close_flyout);
                }
                return LRESULT(0);
            }
            WM_MOUSEMOVE => {
                with_app(|a| a.on_flyout_move(x, y));
                return LRESULT(0);
            }
            WM_MOUSELEAVE => {
                with_app(App::on_flyout_leave);
                return LRESULT(0);
            }
            WM_LBUTTONDOWN => {
                SetCapture(hwnd);
                with_app(|a| a.on_flyout_down(x, y));
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                let _ = ReleaseCapture();
                if let Some(Some(action)) = with_app(|a| a.on_flyout_up(x, y)) {
                    execute(action);
                }
                return LRESULT(0);
            }
            WM_LBUTTONDBLCLK => {
                if let Some(Some(action)) = with_app(|a| a.on_flyout_double(x, y)) {
                    execute(action);
                }
                return LRESULT(0);
            }
            WM_RBUTTONUP => {
                if let Some(Some(action)) = with_app(|a| a.on_flyout_right(x, y)) {
                    execute(action);
                }
                return LRESULT(0);
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp.0 >> 16) & 0xFFFF) as i16 as i32;
                with_app(|a| a.on_flyout_wheel(delta));
                return LRESULT(0);
            }
            WM_KEYDOWN => {
                if let Some(Some(action)) = with_app(|a| a.on_flyout_key(wp.0 as u16)) {
                    execute(action);
                }
                return LRESULT(0);
            }
            WM_CHAR => {
                if let Some(c) = char::from_u32(wp.0 as u32) {
                    with_app(|a| a.on_flyout_char(c));
                }
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

unsafe extern "system" fn preview_wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let (x, y) = lparam_point(lp);
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(hwnd, &mut ps);
                with_app(App::paint_preview);
                let _ = EndPaint(hwnd, &ps);
                return LRESULT(0);
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
            WM_MOUSEMOVE => {
                with_app(|a| a.on_preview_move(x, y));
                return LRESULT(0);
            }
            WM_MOUSELEAVE => {
                with_app(App::on_preview_leave);
                return LRESULT(0);
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                SetCapture(hwnd);
                with_app(|a| a.on_preview_down(x, y));
                return LRESULT(0);
            }
            WM_LBUTTONUP | WM_MBUTTONUP => {
                if msg == WM_LBUTTONUP {
                    let _ = ReleaseCapture();
                }
                if let Some(Some(action)) = with_app(|a| a.on_preview_up(x, y, msg == WM_MBUTTONUP)) {
                    execute(action);
                }
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(hwnd, &mut ps);
                with_app(App::paint);
                let _ = EndPaint(hwnd, &ps);
                return LRESULT(0);
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
            WM_MOUSEMOVE => {
                let (x, y) = lparam_point(lp);
                with_app(|a| a.on_mouse_move(x, y));
                return LRESULT(0);
            }
            WM_MOUSELEAVE => {
                with_app(App::on_mouse_leave);
                return LRESULT(0);
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                let (x, y) = lparam_point(lp);
                SetCapture(hwnd);
                with_app(|a| {
                    a.pressed = a.hit_test(x, y);
                    a.drag = match a.pressed {
                        Some(Hit::Group(i)) => Some((i, x, false)),
                        _ => None,
                    };
                    a.update_tooltip();
                    invalidate(hwnd);
                });
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                let (x, y) = lparam_point(lp);
                let _ = ReleaseCapture();
                let action = with_app(|a| {
                    if a.drag.is_some_and(|d| d.2) {
                        a.finish_drag();
                        return None;
                    }
                    a.drag = None;
                    let pressed = a.pressed.take();
                    a.label_suppressed = true;
                    let hit = a.hit_test(x, y);
                    invalidate(hwnd);
                    match hit {
                        Some(h) if hit == pressed => a.on_click(h),
                        _ => None,
                    }
                });
                if let Some(Some(action)) = action {
                    execute(action);
                }
                return LRESULT(0);
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp.0 >> 16) & 0xFFFF) as i16 as i32;
                with_app(|a| a.on_dock_wheel(delta));
                return LRESULT(0);
            }
            WM_CAPTURECHANGED => {
                // Lost the mouse mid-drag (Alt+Tab, a popup...): drop where it is.
                with_app(|a| {
                    if a.drag.is_some_and(|d| d.2) {
                        a.finish_drag();
                    }
                });
                return LRESULT(0);
            }
            WM_MBUTTONUP => {
                let (x, y) = lparam_point(lp);
                if let Some(Some(action)) = with_app(|a| a.hit_test(x, y).and_then(|h| a.on_middle_click(h))) {
                    execute(action);
                }
                return LRESULT(0);
            }
            WM_RBUTTONUP => {
                let (x, y) = lparam_point(lp);
                if let Some(action) = with_app(|a| {
                    let hit = a.hit_test(x, y);
                    a.dock_menu(hit)
                }) {
                    execute(action);
                }
                return LRESULT(0);
            }
            WM_TIMER => {
                match wp.0 {
                    TIMER_REFRESH => {
                        let _ = KillTimer(Some(hwnd), TIMER_REFRESH);
                        with_app(App::refresh);
                    }
                    TIMER_CLOCK => {
                        with_app(App::update_clock);
                    }
                    TIMER_HIDE => {
                        with_app(App::on_hide_timer);
                    }
                    TIMER_PREWARM => {
                        with_app(App::on_prewarm);
                    }
                    TIMER_PREVIEW => {
                        with_app(App::on_preview_timer);
                    }
                    TIMER_PREVIEW_CHECK => {
                        with_app(App::on_preview_check);
                    }
                    TIMER_PEEK => {
                        with_app(App::on_peek_timer);
                    }
                    TIMER_AUDIO => {
                        with_app(App::on_audio_timer);
                    }
                    TIMER_REHIDE => {
                        let _ = KillTimer(Some(hwnd), TIMER_REHIDE);
                        appbar::hide_system_taskbar();
                    }
                    _ => {}
                }
                return LRESULT(0);
            }
            WM_TRAY_CHANGED => {
                with_app(App::on_tray_changed);
                return LRESULT(0);
            }
            WM_STATUS_CHANGED => {
                with_app(|a| a.on_status_changed(wp.0));
                return LRESULT(0);
            }
            WM_RADIOS => {
                with_app(|a| {
                    a.sys.on_radios(wp.0);
                    a.invalidate_flyout();
                });
                return LRESULT(0);
            }
            WM_EDGE_HIT => {
                with_app(App::on_edge_hit);
                return LRESULT(0);
            }
            WM_WIN_TAP => {
                with_app(|a| a.toggle_flyout(Kind::Launcher));
                return LRESULT(0);
            }
            WM_WIN_KEY => {
                if let Some(Some(action)) = with_app(|a| a.on_win_key(wp.0 as u16)) {
                    execute(action);
                }
                return LRESULT(0);
            }
            WM_CLIPBOARDUPDATE => {
                with_app(|a| a.clips.on_update(a.hwnd));
                return LRESULT(0);
            }
            WM_WIFI => {
                with_app(|a| {
                    let mut st = a.wifi.snapshot();
                    if a.quick.wifi.error.is_none() && st.error.is_some() && a.quick.expanded.is_none() {
                        st.error = None;
                    }
                    a.quick.wifi = st;
                    if a.flyout.as_ref().and_then(|f| f.kind) == Some(Kind::Quick) && a.quick.page() == Page::Wifi {
                        a.sys.refresh_net();
                        a.layout_flyout();
                    }
                });
                return LRESULT(0);
            }
            WM_BLUETOOTH => {
                with_app(|a| {
                    a.quick.bt = a.bt.snapshot();
                    if a.flyout.as_ref().and_then(|f| f.kind) == Some(Kind::Quick) && a.quick.page() == Page::Bluetooth {
                        a.layout_flyout();
                    }
                });
                return LRESULT(0);
            }
            WM_MEDIA_CHANGED => {
                with_app(App::on_media_changed);
                return LRESULT(0);
            }
            WM_FILES_READY => {
                with_app(|a| {
                    if a.flyout.as_ref().and_then(|f| f.kind) == Some(Kind::Launcher) && a.launcher.on_files_ready() {
                        a.layout_flyout();
                    }
                });
                return LRESULT(0);
            }
            WM_APPBAR => {
                match wp.0 as u32 {
                    ABN_POSCHANGED => {
                        with_app(App::reposition);
                    }
                    // Ignored: the shell sends this for fullscreen apps on *any* monitor, which
                    // disabled the dock while a video played on a second screen. We detect
                    // fullscreen ourselves (see `is_fullscreen`).
                    ABN_FULLSCREENAPP => {}
                    _ => {}
                }
                return LRESULT(0);
            }
            WM_DPICHANGED | WM_DISPLAYCHANGE => {
                with_app(App::reposition);
                return LRESULT(0);
            }
            WM_SETTINGCHANGE => {
                let what = if lp.0 != 0 { PCWSTR(lp.0 as *const u16).to_string().unwrap_or_default() } else { String::new() };
                match what.as_str() {
                    "ImmersiveColorSet" => {
                        with_app(App::update_theme);
                    }
                    "intl" => {
                        with_app(App::update_clock);
                    }
                    _ => {}
                }
            }
            WM_DWMCOLORIZATIONCOLORCHANGED => {
                with_app(App::update_theme);
            }
            WM_TIMECHANGE => {
                with_app(App::update_clock);
            }
            WM_POWERBROADCAST => {
                with_app(|a| {
                    a.update_clock();
                    a.on_status_changed(3);
                });
            }
            WM_ENDSESSION if wp.0 != 0 => {
                with_app(App::shutdown);
            }
            WM_DESTROY => {
                with_app(App::shutdown);
                PostQuitMessage(0);
                return LRESULT(0);
            }
            _ if msg == SHELLHOOK_MSG.load(Relaxed) => {
                if wp.0 as u32 == HSHELL_FLASH {
                    with_app(|a| {
                        a.model.flashing.insert(lp.0);
                        invalidate(hwnd);
                    });
                }
                schedule_refresh();
                return LRESULT(0);
            }
            _ if msg == TASKBAR_CREATED_MSG.load(Relaxed) => {
                // Ignore the echo of our own broadcast (sent so apps re-add tray icons).
                if tray::announced_recently() {
                    return LRESULT(0);
                }
                // Explorer restarted: get back in front of its new tray, re-register.
                tray::raise_and_announce();
                with_app(|a| {
                    appbar::register(hwnd);
                    if a.cfg.hide_system_taskbar {
                        if let Some(h) = a.rehide_hook.take() {
                            let _ = UnhookWinEvent(h);
                        }
                        a.apply_system_taskbar_setting();
                    }
                    a.reposition();
                    let _ = RegisterShellHookWindow(hwnd);
                });
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

pub fn run() -> Result<()> {
    unsafe {
        let hinstance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wndproc),
            hInstance: hinstance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        if RegisterClassExW(&class) == 0 {
            return Err(windows::core::Error::from_thread());
        }
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            CLASS_NAME,
            w!("Rusty Taskbar"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance),
            None,
        )?;
        MAIN_HWND.store(hwnd.0 as isize, Relaxed);
        SHELLHOOK_MSG.store(RegisterWindowMessageW(w!("SHELLHOOK")), Relaxed);
        let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
        TASKBAR_CREATED_MSG.store(taskbar_created, Relaxed);
        let _ = ChangeWindowMessageFilterEx(hwnd, taskbar_created, MSGFLT_ALLOW, None);

        let app = App::new(hwnd)?;
        APP.with(|cell| *cell.borrow_mut() = Some(app));
        with_app(App::start);

        message_loop();
        APP.with(|cell| cell.borrow_mut().take());
    }
    Ok(())
}

/// Blocks in GetMessage when idle (zero CPU). While the dock slides, it instead drains
/// the queue and advances one frame per display refresh, so motion is smooth at any Hz.
fn message_loop() {
    let mut msg = MSG::default();
    unsafe {
        loop {
            if ANIMATING.get() {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_QUIT {
                        return;
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                if DwmFlush().is_err() {
                    std::thread::sleep(std::time::Duration::from_millis(8));
                }
                with_app(App::tick_anim);
            } else {
                if GetMessageW(&mut msg, None, 0, 0).0 <= 0 {
                    return;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

/// `--quit`: ask a running instance to exit cleanly.
pub fn quit_running() -> bool {
    unsafe {
        match FindWindowW(CLASS_NAME, None) {
            Ok(h) => PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0)).is_ok(),
            Err(_) => false,
        }
    }
}
