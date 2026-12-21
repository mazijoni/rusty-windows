//! AppBar registration (reserves screen space like the real taskbar) and
//! optional hiding of the Windows taskbar.
use crate::config::Edge;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering::Relaxed};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_DWORD, RRF_RT_REG_DWORD, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

pub const WM_APPBAR: u32 = WM_APP + 1;

static REGISTERED: AtomicIsize = AtomicIsize::new(0);
static TRAY_HIDDEN: AtomicBool = AtomicBool::new(false);
static TRAY_PREV_STATE: AtomicU32 = AtomicU32::new(0);

fn data(hwnd: HWND) -> APPBARDATA {
    APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, hWnd: hwnd, ..Default::default() }
}

pub fn register(hwnd: HWND) {
    let mut d = data(hwnd);
    d.uCallbackMessage = WM_APPBAR;
    unsafe { SHAppBarMessage(ABM_NEW, &mut d) };
    REGISTERED.store(hwnd.0 as isize, Relaxed);
}

pub fn unregister() {
    let h = REGISTERED.swap(0, Relaxed);
    if h != 0 {
        let mut d = data(HWND(h as _));
        unsafe { SHAppBarMessage(ABM_REMOVE, &mut d) };
    }
}

pub struct Monitor {
    pub handle: HMONITOR,
    pub rect: RECT,
    /// Desktop area not covered by appbars (e.g. a visible Windows taskbar).
    pub work: RECT,
}

pub fn primary_monitor() -> Monitor {
    unsafe {
        let handle = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(handle, &mut info);
        Monitor { handle, rect: info.rcMonitor, work: info.rcWork }
    }
}

pub fn monitor_dpi(mon: HMONITOR) -> u32 {
    let (mut x, mut y) = (96, 96);
    unsafe {
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut x, &mut y);
    }
    x
}

/// Reserve a strip of `thickness` px along `edge` (so maximized windows avoid it).
/// Returns the strip the shell granted us.
pub fn reserve(hwnd: HWND, edge: Edge, thickness: i32) -> RECT {
    let mon = primary_monitor().rect;
    let mut d = data(hwnd);
    let clamp = |rc: &mut RECT| match edge {
        Edge::Bottom => rc.top = rc.bottom - thickness,
        Edge::Top => rc.bottom = rc.top + thickness,
    };
    d.uEdge = if edge == Edge::Bottom { ABE_BOTTOM } else { ABE_TOP };
    d.rc = mon;
    clamp(&mut d.rc);
    unsafe {
        SHAppBarMessage(ABM_QUERYPOS, &mut d);
        clamp(&mut d.rc);
        SHAppBarMessage(ABM_SETPOS, &mut d);
    }
    d.rc
}

/// Give reserved space back while staying registered (we still want fullscreen notifications).
pub fn release(hwnd: HWND) {
    unregister();
    register(hwnd);
}

/// Move/resize without touching z-order: re-asserting "topmost" here used to push the
/// dock above other apps' popup menus.
pub fn move_window(hwnd: HWND, rc: RECT) {
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            None,
            rc.left,
            rc.top,
            rc.right - rc.left,
            rc.bottom - rc.top,
            SWP_NOACTIVATE | SWP_NOZORDER,
        );
    }
}

pub fn move_y(hwnd: HWND, x: i32, y: i32) {
    unsafe {
        let _ = SetWindowPos(hwnd, None, x, y, 0, 0, SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER);
    }
}

/// A fullscreen app opened (or closed) on our monitor: get out of its way.
pub fn set_topmost(hwnd: HWND, topmost: bool) {
    let after = if topmost { HWND_TOPMOST } else { HWND_BOTTOM };
    unsafe {
        let _ = SetWindowPos(hwnd, Some(after), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
}

/// Explorer's taskbar windows (never our own `Shell_TrayWnd`).
fn tray_windows() -> Vec<HWND> {
    let me = unsafe { GetCurrentProcessId() };
    let mut out = Vec::new();
    for class in [w!("Shell_TrayWnd"), w!("Shell_SecondaryTrayWnd")] {
        let mut prev = None;
        unsafe {
            while let Ok(h) = FindWindowExW(None, prev, class, None) {
                let mut pid = 0;
                GetWindowThreadProcessId(h, Some(&mut pid));
                if pid != me {
                    out.push(h);
                }
                prev = Some(h);
            }
        }
    }
    out
}

pub fn is_tray(h: HWND) -> bool {
    TRAY_HIDDEN.load(Relaxed) && matches!(crate::tasks::class_name(h).as_str(), "Shell_TrayWnd" | "Shell_SecondaryTrayWnd")
}

// The Windows taskbar's original auto-hide state is also kept in the registry while it's
// hidden, so it can be restored even if we're killed (next start, or `--restore`).
const MARKER_KEY: PCWSTR = w!(r"Software\RustyWindows");
const MARKER_VALUE: PCWSTR = w!("TaskbarStateBeforeHide");

fn read_marker() -> Option<u32> {
    let mut data = 0u32;
    let mut size = 4u32;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            MARKER_KEY,
            MARKER_VALUE,
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut _),
            Some(&mut size),
        )
    }
    .is_ok()
    .then_some(data)
}

fn write_marker(state: u32) {
    unsafe {
        let _ = RegSetKeyValueW(
            HKEY_CURRENT_USER,
            MARKER_KEY,
            MARKER_VALUE,
            REG_DWORD.0,
            Some(&state as *const u32 as *const _),
            4,
        );
    }
}

fn clear_marker() {
    unsafe {
        let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, MARKER_KEY, MARKER_VALUE);
    }
}

fn set_taskbar_state(main: HWND, state: u32) {
    let mut d = data(main);
    d.lParam = LPARAM(state as isize);
    unsafe { SHAppBarMessage(ABM_SETSTATE, &mut d) };
}

/// Hide the Windows taskbar. It is switched to auto-hide so it releases its reserved
/// screen space; the previous state is restored by `restore_system_taskbar`.
pub fn hide_system_taskbar() {
    let trays = tray_windows();
    let Some(&main) = trays.first() else { return };
    if !TRAY_HIDDEN.swap(true, Relaxed) {
        let prev = read_marker().unwrap_or_else(|| {
            let mut d = data(main);
            let state = unsafe { SHAppBarMessage(ABM_GETSTATE, &mut d) } as u32;
            write_marker(state);
            state
        });
        TRAY_PREV_STATE.store(prev, Relaxed);
    }
    set_taskbar_state(main, ABS_AUTOHIDE);
    for h in trays {
        unsafe {
            let _ = ShowWindow(h, SW_HIDE);
        }
    }
}

pub fn restore_system_taskbar() {
    if !TRAY_HIDDEN.swap(false, Relaxed) {
        // Not hidden by this run, but maybe by one that was killed.
        restore_after_crash();
        return;
    }
    let trays = tray_windows();
    if let Some(&main) = trays.first() {
        set_taskbar_state(main, TRAY_PREV_STATE.load(Relaxed));
    }
    for h in trays {
        unsafe {
            let _ = ShowWindow(h, SW_SHOWNA);
        }
    }
    clear_marker();
}

/// Undo a hide left behind by a previous run that didn't exit cleanly.
pub fn restore_after_crash() {
    let Some(prev) = read_marker() else { return };
    let trays = tray_windows();
    let Some(&main) = trays.first() else { return };
    set_taskbar_state(main, prev);
    for h in trays {
        unsafe {
            let _ = ShowWindow(h, SW_SHOWNA);
        }
    }
    clear_marker();
}

/// Used from the panic hook: never leave the user without a taskbar.
pub fn emergency_cleanup() {
    crate::preview::peek(None, HWND::default()); // never leave the desktop faded out
    unregister();
    restore_system_taskbar();
}

/// Process id owning the Windows taskbar (for the targeted "re-hide" event hook).
pub fn tray_pid() -> Option<u32> {
    let h = *tray_windows().first()?;
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    (pid != 0).then_some(pid)
}

/// Posted when the mouse touches the screen edge (auto-hide trigger).
pub const WM_EDGE_HIT: u32 = WM_APP + 5;

unsafe extern "system" fn edge_wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_MOUSEMOVE => {
                if let Ok(owner) = GetWindow(hwnd, GW_OWNER) {
                    let _ = PostMessageW(Some(owner), WM_EDGE_HIT, WPARAM(0), LPARAM(0));
                }
                LRESULT(0)
            }
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

/// An invisible strip along the whole screen edge that reveals the auto-hidden dock,
/// wherever along the edge the mouse arrives (not just under the dock).
pub fn create_edge_trigger(owner: HWND) -> Option<HWND> {
    unsafe {
        let hinstance: HINSTANCE = GetModuleHandleW(None).ok()?.into();
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(edge_wndproc),
            hInstance: hinstance,
            hCursor: LoadCursorW(None, IDC_ARROW).ok()?,
            lpszClassName: w!("RustyTaskbarEdge"),
            ..Default::default()
        };
        RegisterClassExW(&class);
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_LAYERED,
            w!("RustyTaskbarEdge"),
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
        // Alpha 1/255: invisible, but still receives the mouse (alpha 0 would not).
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 1, LWA_ALPHA);
        Some(hwnd)
    }
}

pub fn place_edge_trigger(trigger: HWND, edge: Edge, show: bool) {
    let mon = primary_monitor().rect;
    let h = 2;
    let y = if edge == Edge::Bottom { mon.bottom - h } else { mon.top };
    unsafe {
        if show {
            let _ = SetWindowPos(
                trigger,
                Some(HWND_TOPMOST),
                mon.left,
                y,
                mon.right - mon.left,
                h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        } else {
            let _ = ShowWindow(trigger, SW_HIDE);
        }
    }
}
