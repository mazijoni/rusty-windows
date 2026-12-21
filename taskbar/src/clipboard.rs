//! Clipboard history (Win+V, or `;` in the launcher). Text only, kept in memory for
//! this session and never written to disk. Respects the formats password managers set
//! to keep secrets out of clipboard history.
use crate::util::wide;
use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::core::PCWSTR;

const CF_UNICODETEXT: u32 = 13;
const MAX_ITEMS: usize = 60;
const MAX_CHARS: usize = 200_000;

#[derive(Default)]
pub struct History {
    pub items: Vec<String>,
}

pub fn listen(hwnd: HWND) {
    unsafe {
        let _ = AddClipboardFormatListener(hwnd);
    }
}

fn format(name: &str) -> u32 {
    let n = wide(name);
    unsafe { RegisterClipboardFormatW(PCWSTR(n.as_ptr())) }
}

/// Clipboard content apps asked history tools to skip (passwords etc.).
fn excluded() -> bool {
    unsafe {
        if IsClipboardFormatAvailable(format("ExcludeClipboardContentFromMonitorProcessing")).is_ok()
            || IsClipboardFormatAvailable(format("Clipboard Viewer Ignore")).is_ok()
        {
            return true;
        }
        // "CanIncludeInClipboardHistory" = 0 means "not in history".
        let fmt = format("CanIncludeInClipboardHistory");
        if IsClipboardFormatAvailable(fmt).is_ok()
            && let Ok(h) = GetClipboardData(fmt)
        {
            let mem = HGLOBAL(h.0);
            let p = GlobalLock(mem) as *const u32;
            let allowed = !p.is_null() && *p != 0;
            let _ = GlobalUnlock(mem);
            return !allowed;
        }
        false
    }
}

fn read_text(owner: HWND) -> Option<String> {
    unsafe {
        // Another app may hold the clipboard for a moment.
        let mut opened = false;
        for _ in 0..5 {
            if OpenClipboard(Some(owner)).is_ok() {
                opened = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        if !opened {
            return None;
        }
        let text = (|| {
            if excluded() || IsClipboardFormatAvailable(CF_UNICODETEXT).is_err() {
                return None;
            }
            let h: HANDLE = GetClipboardData(CF_UNICODETEXT).ok()?;
            let mem = HGLOBAL(h.0);
            let p = GlobalLock(mem) as *const u16;
            if p.is_null() {
                return None;
            }
            let max = (GlobalSize(mem) / 2).min(MAX_CHARS);
            let len = (0..max).take_while(|&i| *p.add(i) != 0).count();
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, len));
            let _ = GlobalUnlock(mem);
            Some(s)
        })();
        let _ = CloseClipboard();
        text
    }
}

impl History {
    /// WM_CLIPBOARDUPDATE: remember new text (most recent first, no duplicates).
    pub fn on_update(&mut self, owner: HWND) {
        let Some(text) = read_text(owner) else { return };
        if text.trim().is_empty() {
            return;
        }
        self.items.retain(|t| *t != text);
        self.items.insert(0, text);
        self.items.truncate(MAX_ITEMS);
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }
}

/// One line for a list row.
pub fn preview(text: &str) -> String {
    let line = text.split(['\r', '\n']).map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let lines = text.lines().filter(|l| !l.trim().is_empty()).count();
    let mut s: String = line.chars().take(120).collect();
    if lines > 1 {
        s.push_str(&format!("   (+{} lines)", lines - 1));
    }
    s
}
