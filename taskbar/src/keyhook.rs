//! Opens our Start menu on a lone Windows-key tap, and keeps the Windows Start menu
//! from opening. Win+A, Win+V and Win+1..9 are ours; other Win+<key> shortcuts pass through untouched.
//!
//! Runs on its own thread with its own message loop, so a busy UI thread can never
//! delay keyboard input (low-level hooks must answer within a few hundred ms).
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering::Relaxed};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Posted to the dock when the Windows key is tapped on its own.
pub const WM_WIN_TAP: u32 = WM_APP + 6;
/// Posted for the Win+<key> shortcuts we own; wParam = the virtual key
/// (A quick settings, V clipboard history, 1-9 dock apps).
pub const WM_WIN_KEY: u32 = WM_APP + 7;
/// An unassigned virtual key, used to "mask" the Win release (same trick as AutoHotkey).
const MASK_KEY: u16 = 0xE8;
/// Tags the keys we send ourselves, so the hook can skip exactly those. (Checking the
/// "injected" flag instead would also skip keyboards whose software, such as Logitech
/// G Hub, re-sends every key press as injected input.)
const OUR_TAG: usize = 0x5255_5354; // "RUST"

static TARGET: AtomicIsize = AtomicIsize::new(0);
static WIN_DOWN: AtomicBool = AtomicBool::new(false);
static WIN_USED: AtomicBool = AtomicBool::new(false);
/// We swallowed a Win+<key> combo: the Win release must be masked too.
static SWALLOWED: AtomicBool = AtomicBool::new(false);
static INSTALLED: AtomicBool = AtomicBool::new(false);
pub static ENABLED: AtomicBool = AtomicBool::new(false);
/// Win+V opens our clipboard history instead of Windows'.
pub static CLIPBOARD: AtomicBool = AtomicBool::new(false);
/// Win+E opens the chosen file manager instead of File Explorer.
pub static FILES: AtomicBool = AtomicBool::new(false);

fn ours(vk: u16) -> bool {
    let held = |k: VIRTUAL_KEY| unsafe { GetAsyncKeyState(k.0 as i32) } as u16 & 0x8000 != 0;
    if held(VK_SHIFT) || held(VK_CONTROL) || held(VK_MENU) {
        return false; // Win+Shift+1 etc. keep their Windows meaning
    }
    vk == VK_A.0
        || (vk == VK_V.0 && CLIPBOARD.load(Relaxed))
        || (vk == VK_E.0 && FILES.load(Relaxed))
        || (0x31..=0x39).contains(&vk)
}

pub fn start(target: HWND) {
    TARGET.store(target.0 as isize, Relaxed);
    if INSTALLED.swap(true, Relaxed) {
        return;
    }
    std::thread::spawn(|| unsafe {
        let module = GetModuleHandleW(None).ok().map(|m| m.into());
        let hook = match SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), module, 0) {
            Ok(h) => h,
            Err(e) => {
                crate::util::debug_log(|| format!("keyhook: install failed: {e}"));
                INSTALLED.store(false, Relaxed);
                return;
            }
        };
        crate::util::debug_log(|| "keyhook: installed".into());
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            DispatchMessageW(&msg);
        }
        let _ = UnhookWindowsHookEx(hook);
    });
}

fn key(vk: u16, up: bool, extended: bool) -> INPUT {
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    if extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk), dwFlags: flags, dwExtraInfo: OUR_TAG, ..Default::default() } },
    }
}

unsafe extern "system" fn hook_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && ENABLED.load(Relaxed) {
        let k = unsafe { &*(lp.0 as *const KBDLLHOOKSTRUCT) };
        let sent_by_us = k.dwExtraInfo == OUR_TAG;
        if !sent_by_us {
            let vk = k.vkCode as u16;
            let is_win = vk == VK_LWIN.0 || vk == VK_RWIN.0;
            let down = matches!(wp.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            if is_win {
                crate::util::debug_log(|| {
                    format!(
                        "keyhook: win {} (injected={}, extra={:#x}, used={}, swallowed={})",
                        if down { "down" } else { "up" },
                        k.flags.0 & LLKHF_INJECTED.0 != 0,
                        k.dwExtraInfo,
                        WIN_USED.load(Relaxed),
                        SWALLOWED.load(Relaxed)
                    )
                });
                if down {
                    if !WIN_DOWN.swap(true, Relaxed) {
                        WIN_USED.store(false, Relaxed);
                        SWALLOWED.store(false, Relaxed);
                    }
                } else {
                    WIN_DOWN.store(false, Relaxed);
                    if SWALLOWED.swap(false, Relaxed) {
                        // Windows only saw Win down/up (we ate the A): mask it so Start stays shut.
                        let inputs = [key(MASK_KEY, false, false), key(MASK_KEY, true, false), key(vk, true, true)];
                        unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
                        return LRESULT(1);
                    }
                    if !WIN_USED.load(Relaxed) {
                        // Lone tap: swallow this release and replay it after a dummy key, so
                        // Windows sees "Win+<nothing>" and doesn't open its own Start menu.
                        let inputs = [key(MASK_KEY, false, false), key(MASK_KEY, true, false), key(vk, true, true)];
                        unsafe {
                            SendInput(&inputs, size_of::<INPUT>() as i32);
                            let _ = PostMessageW(Some(HWND(TARGET.load(Relaxed) as _)), WM_WIN_TAP, WPARAM(0), LPARAM(0));
                        }
                        return LRESULT(1);
                    }
                }
            } else if WIN_DOWN.load(Relaxed) {
                WIN_USED.store(true, Relaxed);
                if ours(vk) {
                    if down {
                        SWALLOWED.store(true, Relaxed);
                        unsafe {
                            let _ = PostMessageW(Some(HWND(TARGET.load(Relaxed) as _)), WM_WIN_KEY, WPARAM(vk as usize), LPARAM(0));
                        }
                    }
                    return LRESULT(1);
                }
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}
