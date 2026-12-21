//! System tray host ("background apps").
//!
//! `Shell_NotifyIcon` and `SHAppBarMessage` deliver their data with WM_COPYDATA to the
//! first window of class `Shell_TrayWnd`. We own a topmost window of that class, keep
//! our own copy of the notification icons, and forward *every* message to Explorer's
//! tray so it stays in sync (nothing is lost when we exit). Same approach as RetroBar.
use std::cell::{Cell, RefCell};
use std::time::Instant;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{GUID, Interface, PCWSTR, w};

pub const WM_TRAY_CHANGED: u32 = WM_APP + 2;
const TRAY_CLASS: PCWSTR = w!("Shell_TrayWnd");

const SHELLTRAY_SIGNATURE: u32 = 0x3475_3423;
const COPYDATA_NOTIFYICON: usize = 1;
const COPYDATA_ICON_IDENTIFIER: usize = 3;

const NIM_ADD: u32 = 0;
const NIM_MODIFY: u32 = 1;
const NIM_DELETE: u32 = 2;
const NIM_SETFOCUS: u32 = 3;
const NIM_SETVERSION: u32 = 4;
const NIF_MESSAGE: u32 = 0x01;
const NIF_ICON: u32 = 0x02;
const NIF_TIP: u32 = 0x04;
const NIF_STATE: u32 = 0x08;
const NIF_GUID: u32 = 0x20;
const NIS_HIDDEN: u32 = 0x01;
const NIN_SELECT: u32 = WM_USER;

/// NOTIFYICONDATAW as marshalled to the tray: handles are always 32-bit.
#[repr(C)]
#[derive(Clone, Copy)]
struct NotifyIconData {
    cb_size: u32,
    hwnd: u32,
    uid: u32,
    flags: u32,
    callback_message: u32,
    hicon: u32,
    tip: [u16; 128],
    state: u32,
    state_mask: u32,
    info: [u16; 256],
    version_or_timeout: u32,
    info_title: [u16; 64],
    info_flags: u32,
    guid: GUID,
    balloon_icon: u32,
}

/// Sent by Shell_NotifyIconGetRect (apps positioning popups next to their icon).
#[repr(C)]
#[derive(Clone, Copy)]
struct IconIdentifier {
    magic: u32,
    message: u32,
    cb_size: u32,
    padding: u32,
    hwnd: u32,
    uid: u32,
    guid: GUID,
}

#[derive(Clone)]
pub struct TrayItem {
    pub hwnd: HWND,
    pub uid: u32,
    pub guid: Option<GUID>,
    pub callback: u32,
    pub version: u32,
    pub tip: String,
    pub icon: Option<IWICBitmapSource>,
    /// Changes whenever the icon image changes (render cache key).
    pub icon_id: u64,
    pub hidden: bool,
}

impl TrayItem {
    /// First line of the tooltip.
    pub fn title(&self) -> &str {
        self.tip.lines().next().unwrap_or("").trim()
    }
}

struct Store {
    items: Vec<TrayItem>,
    main: HWND,
    tray: HWND,
    wic: Option<IWICImagingFactory>,
    /// Screen rect per item (index-aligned with `items()` output), for Shell_NotifyIconGetRect.
    rects: Vec<(HWND, u32, RECT)>,
    next_id: u64,
}

thread_local! {
    static STORE: RefCell<Store> = const {
        RefCell::new(Store {
            items: Vec::new(),
            main: HWND(std::ptr::null_mut()),
            tray: HWND(std::ptr::null_mut()),
            wic: None,
            rects: Vec::new(),
            next_id: 1,
        })
    };
    static LAST_ANNOUNCE: Cell<Option<Instant>> = const { Cell::new(None) };
}

fn h32(v: u32) -> HWND {
    HWND(v as usize as _)
}

pub fn start(main: HWND) {
    unsafe {
        let hinstance: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(tray_wndproc),
            hInstance: hinstance,
            lpszClassName: TRAY_CLASS,
            ..Default::default()
        };
        RegisterClassExW(&class);
        let Ok(tray) = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            TRAY_CLASS,
            PCWSTR::null(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance),
            None,
        ) else {
            return;
        };
        // Let elevated apps register icons with us too.
        let _ = ChangeWindowMessageFilterEx(tray, WM_COPYDATA, MSGFLT_ALLOW, None);
        STORE.with_borrow_mut(|s| {
            s.main = main;
            s.tray = tray;
            s.wic = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok();
        });
    }
    raise_and_announce();
}

pub fn stop() {
    let tray = STORE.with_borrow_mut(|s| {
        s.items.clear();
        std::mem::take(&mut s.tray)
    });
    if !tray.is_invalid() {
        unsafe {
            let _ = DestroyWindow(tray);
        }
    }
}

fn our_tray() -> HWND {
    STORE.with_borrow(|s| s.tray)
}

/// Put our tray window in front of Explorer's and ask every app to (re)add its icons.
pub fn raise_and_announce() {
    let tray = our_tray();
    if tray.is_invalid() {
        return;
    }
    unsafe {
        let _ = SetWindowPos(tray, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        LAST_ANNOUNCE.set(Some(Instant::now()));
        let msg = RegisterWindowMessageW(w!("TaskbarCreated"));
        let _ = PostMessageW(Some(HWND_BROADCAST), msg, WPARAM(0), LPARAM(0));
    }
}

/// True right after we broadcast TaskbarCreated ourselves (so we don't react to our own echo).
pub fn announced_recently() -> bool {
    LAST_ANNOUNCE.get().is_some_and(|t| t.elapsed().as_millis() < 3000)
}

/// Explorer re-asserts its tray now and then; make sure apps keep finding ours first.
pub fn ensure_on_top() {
    let ours = our_tray();
    if ours.is_invalid() {
        return;
    }
    if unsafe { FindWindowW(TRAY_CLASS, None) }.ok() != Some(ours) {
        raise_and_announce();
    }
}

/// Explorer's real tray window (not ours).
pub fn explorer_tray() -> Option<HWND> {
    let me = unsafe { GetCurrentProcessId() };
    let mut prev = None;
    unsafe {
        while let Ok(h) = FindWindowExW(None, prev, TRAY_CLASS, None) {
            let mut pid = 0;
            GetWindowThreadProcessId(h, Some(&mut pid));
            if pid != me {
                return Some(h);
            }
            prev = Some(h);
        }
    }
    None
}

fn forward(wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(explorer) = explorer_tray() else { return LRESULT(0) };
    let mut result = 0usize;
    unsafe {
        let _ = SendMessageTimeoutW(explorer, WM_COPYDATA, wp, lp, SMTO_ABORTIFHUNG, 2000, Some(&mut result));
    }
    LRESULT(result as isize)
}

unsafe extern "system" fn tray_wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_COPYDATA && lp.0 != 0 {
        let cds = unsafe { &*(lp.0 as *const COPYDATASTRUCT) };
        return match cds.dwData {
            COPYDATA_NOTIFYICON => {
                let ok = unsafe { on_notify(cds) };
                forward(wp, lp);
                LRESULT(ok as isize)
            }
            COPYDATA_ICON_IDENTIFIER => unsafe { on_identify(cds) }.unwrap_or_else(|| forward(wp, lp)),
            // COPYDATA_APPBAR (SHAppBarMessage) and anything else: Explorer handles it.
            _ => forward(wp, lp),
        };
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

unsafe fn read<T: Copy>(cds: &COPYDATASTRUCT, offset: usize) -> Option<T> {
    let len = cds.cbData as usize;
    if cds.lpData.is_null() || len <= offset {
        return None;
    }
    // Older apps send shorter structs: zero-fill the rest.
    let mut out = unsafe { std::mem::zeroed::<T>() };
    let n = (len - offset).min(size_of::<T>());
    unsafe {
        std::ptr::copy_nonoverlapping((cds.lpData as *const u8).add(offset), &mut out as *mut T as *mut u8, n);
    }
    Some(out)
}

unsafe fn on_notify(cds: &COPYDATASTRUCT) -> bool {
    let (Some(signature), Some(message), Some(nid)) =
        (unsafe { read::<u32>(cds, 0) }, unsafe { read::<u32>(cds, 4) }, unsafe { read::<NotifyIconData>(cds, 8) })
    else {
        return false;
    };
    if signature != SHELLTRAY_SIGNATURE {
        return false;
    }
    let Ok((ok, changed, main)) = STORE.with(|s| s.try_borrow_mut().map(|mut s| {
        let (ok, changed) = s.apply(message, &nid);
        (ok, changed, s.main)
    })) else {
        return false;
    };
    if changed {
        unsafe {
            let _ = PostMessageW(Some(main), WM_TRAY_CHANGED, WPARAM(0), LPARAM(0));
        }
    }
    ok
}

unsafe fn on_identify(cds: &COPYDATASTRUCT) -> Option<LRESULT> {
    let id = unsafe { read::<IconIdentifier>(cds, 0) }?;
    let by_guid = id.guid != GUID::zeroed();
    STORE.with_borrow(|s| {
        let rc = s
            .items
            .iter()
            .find(|i| if by_guid { i.guid == Some(id.guid) } else { i.hwnd == h32(id.hwnd) && i.uid == id.uid })
            .and_then(|i| s.rects.iter().find(|(h, u, _)| *h == i.hwnd && *u == i.uid))
            .map(|(_, _, rc)| *rc)?;
        let pack = |lo: i32, hi: i32| LRESULT(((hi as u16 as u32) << 16 | lo as u16 as u32) as isize);
        match id.message {
            1 => Some(pack(rc.left, rc.top)),
            2 => Some(pack(rc.right - rc.left, rc.bottom - rc.top)),
            _ => None,
        }
    })
}

impl Store {
    fn find(&self, nid: &NotifyIconData) -> Option<usize> {
        let by_guid = nid.flags & NIF_GUID != 0 && nid.guid != GUID::zeroed();
        self.items.iter().position(|i| {
            if by_guid { i.guid == Some(nid.guid) } else { i.hwnd == h32(nid.hwnd) && i.uid == nid.uid }
        })
    }

    /// Returns (success reported to the app, whether the visible tray changed).
    fn apply(&mut self, message: u32, nid: &NotifyIconData) -> (bool, bool) {
        let found = self.find(nid);
        match message {
            NIM_ADD => {
                let idx = found.unwrap_or_else(|| {
                    let by_guid = nid.flags & NIF_GUID != 0 && nid.guid != GUID::zeroed();
                    self.items.push(TrayItem {
                        hwnd: h32(nid.hwnd),
                        uid: nid.uid,
                        guid: by_guid.then_some(nid.guid),
                        callback: 0,
                        version: 0,
                        tip: String::new(),
                        icon: None,
                        icon_id: 0,
                        hidden: false,
                    });
                    self.items.len() - 1
                });
                self.update(idx, nid);
                (true, true)
            }
            NIM_MODIFY => match found {
                Some(idx) => {
                    self.update(idx, nid);
                    (true, true)
                }
                None => (false, false),
            },
            NIM_DELETE => match found {
                Some(idx) => {
                    self.items.remove(idx);
                    (true, true)
                }
                None => (false, false),
            },
            NIM_SETVERSION => match found {
                Some(idx) => {
                    self.items[idx].version = nid.version_or_timeout;
                    (true, false)
                }
                None => (false, false),
            },
            NIM_SETFOCUS => (true, false),
            _ => (false, false),
        }
    }

    fn update(&mut self, idx: usize, nid: &NotifyIconData) {
        if nid.flags & NIF_ICON != 0 {
            let icon = (nid.hicon != 0).then(|| self.to_wic(HICON(nid.hicon as usize as _))).flatten();
            self.next_id += 1;
            let id = self.next_id;
            let item = &mut self.items[idx];
            item.icon = icon;
            item.icon_id = id;
        }
        let item = &mut self.items[idx];
        if nid.flags & NIF_MESSAGE != 0 {
            item.callback = nid.callback_message;
        }
        if nid.flags & NIF_TIP != 0 {
            item.tip = crate::util::from_wide(&nid.tip);
        }
        if nid.flags & NIF_STATE != 0 && nid.state_mask & NIS_HIDDEN != 0 {
            item.hidden = nid.state & NIS_HIDDEN != 0;
        }
    }

    /// Copy the icon's pixels now: the app may destroy the HICON right after the call.
    fn to_wic(&self, icon: HICON) -> Option<IWICBitmapSource> {
        let wic = self.wic.as_ref()?;
        unsafe {
            let bmp = wic.CreateBitmapFromHICON(icon).ok()?;
            let conv = wic.CreateFormatConverter().ok()?;
            conv.Initialize(&bmp, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeMedianCut)
                .ok()?;
            conv.cast().ok()
        }
    }
}

/// Visible icons whose owner is still alive (apps that crash never send NIM_DELETE).
pub fn items() -> Vec<TrayItem> {
    STORE.with_borrow_mut(|s| {
        s.items.retain(|i| unsafe { IsWindow(Some(i.hwnd)) }.as_bool());
        s.items.iter().filter(|i| !i.hidden && i.icon.is_some()).cloned().collect()
    })
}

pub fn set_rects(rects: Vec<(HWND, u32, RECT)>) {
    STORE.with_borrow_mut(|s| s.rects = rects);
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TrayMouse {
    Left,
    Right,
    Double,
    Hover,
}

/// Deliver a mouse event to the icon's owner, in the format its NOTIFYICON version expects.
pub fn send(item: &TrayItem, kind: TrayMouse, at: POINT) {
    if item.callback == 0 {
        return;
    }
    let post = |msg: u32| unsafe {
        let (wp, lp) = if item.version >= 4 {
            let wp = (at.y as u16 as usize) << 16 | at.x as u16 as usize;
            let lp = (item.uid as u16 as isize) << 16 | msg as u16 as isize;
            (wp, lp)
        } else {
            (item.uid as usize, msg as isize)
        };
        let _ = PostMessageW(Some(item.hwnd), item.callback, WPARAM(wp), LPARAM(lp));
    };
    if kind != TrayMouse::Hover {
        // The app will want to show a window or menu: let it take the foreground.
        let mut pid = 0;
        unsafe {
            GetWindowThreadProcessId(item.hwnd, Some(&mut pid));
            let _ = windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(pid);
        }
    }
    match kind {
        TrayMouse::Left => {
            post(WM_LBUTTONDOWN);
            post(WM_LBUTTONUP);
            if item.version >= 4 {
                post(NIN_SELECT);
            }
        }
        TrayMouse::Right => {
            post(WM_RBUTTONDOWN);
            post(WM_RBUTTONUP);
            if item.version >= 4 {
                post(WM_CONTEXTMENU);
            }
        }
        TrayMouse::Double => {
            post(WM_LBUTTONDBLCLK);
            post(WM_LBUTTONUP);
        }
        TrayMouse::Hover => post(WM_MOUSEMOVE),
    }
}
