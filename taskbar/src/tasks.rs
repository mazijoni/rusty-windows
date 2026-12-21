//! Tracks which top-level windows belong on the taskbar and groups them by app.
use crate::shell::{expand_env, resolve_link};
use crate::util::from_wide;
use std::collections::{HashMap, HashSet};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, PWSTR};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum IconSource {
    File(String),
    Window(isize),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    /// Lower-cased exe path, or `hwnd:<ptr>` for windows that can't be grouped.
    pub key: String,
    /// Display name (tooltip).
    pub name: String,
    /// Path to launch for a new instance (exe or .lnk).
    pub launch: Option<String>,
    pub icon: IconSource,
    pub pinned: bool,
    /// Stable order: first-seen first.
    pub windows: Vec<HWND>,
}

pub struct PinnedApp {
    pub path: String,
    pub key: String,
    pub name: String,
}

impl PinnedApp {
    pub fn new(raw: &str) -> Self {
        let path = expand_env(raw);
        let target = if path.to_lowercase().ends_with(".lnk") { resolve_link(&path) } else { Some(path.clone()) };
        let name = if path.to_lowercase().ends_with(".lnk") { file_stem(&path) } else { app_name(&path) };
        let key = target.map_or_else(|| format!("pin:{}", path.to_lowercase()), |t| t.to_lowercase());
        Self { path, key, name }
    }
}

#[derive(Default)]
pub struct TaskModel {
    /// Only pinned apps on the dock (running apps that aren't pinned are left out).
    pub pinned_only: bool,
    pub groups: Vec<Group>,
    pub foreground: HWND,
    pub flashing: HashSet<isize>,
    /// Window -> z-order index from the last enumeration (0 = topmost).
    zorder: HashMap<isize, usize>,
    exe_cache: HashMap<u32, Option<String>>,
    names: HashMap<String, String>,
}

impl TaskModel {
    /// Re-enumerate windows. Returns true if anything visible changed.
    pub fn refresh(&mut self, own: HWND, pinned: &[PinnedApp]) -> bool {
        let windows = enumerate(own);

        let mut live_pids = HashSet::new();
        let mut entries = Vec::with_capacity(windows.len());
        for &h in &windows {
            let mut pid = 0u32;
            unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
            live_pids.insert(pid);
            let exe = self.exe_cache.entry(pid).or_insert_with(|| process_path(pid)).clone();
            let groupable = exe.as_deref().is_some_and(|p| !p.to_lowercase().ends_with("\\applicationframehost.exe"));
            let key = match (&exe, groupable) {
                (Some(p), true) => p.to_lowercase(),
                _ => format!("hwnd:{:x}", h.0 as usize),
            };
            entries.push((h, key, exe.filter(|_| groupable)));
        }
        self.exe_cache.retain(|pid, _| live_pids.contains(pid));
        self.zorder = windows.iter().enumerate().map(|(i, h)| (h.0 as isize, i)).collect();

        // Pinned first (config order), then previously-running groups in their old order.
        let mut seen = HashSet::new();
        let mut groups: Vec<Group> = pinned
            .iter()
            .filter(|p| seen.insert(p.key.clone())) // the same app pinned twice shows once
            .map(|p| Group {
                key: p.key.clone(),
                name: p.name.clone(),
                launch: Some(p.path.clone()),
                icon: IconSource::File(p.path.clone()),
                pinned: true,
                windows: Vec::new(),
            })
            .collect();
        for old in &self.groups {
            if !old.pinned && !groups.iter().any(|g| g.key == old.key) {
                groups.push(Group { windows: Vec::new(), ..old.clone() });
            }
        }

        // Surviving windows keep their previous order inside a group.
        let live: HashSet<isize> = windows.iter().map(|h| h.0 as isize).collect();
        let mut placed = HashSet::new();
        for g in &mut groups {
            if let Some(old) = self.groups.iter().find(|o| o.key == g.key) {
                for &w in &old.windows {
                    if live.contains(&(w.0 as isize)) && placed.insert(w.0 as isize) {
                        g.windows.push(w);
                    }
                }
            }
        }
        // New windows: oldest (bottom of z-order) first.
        for (h, key, exe) in entries.into_iter().rev() {
            if !placed.insert(h.0 as isize) {
                continue;
            }
            let found = groups.iter().position(|g| g.key == key).or_else(|| {
                groups.iter().position(|g| g.pinned && same_app(&g.key, &key))
            });
            match found.map(|i| &mut groups[i]) {
                Some(g) => g.windows.push(h),
                None => groups.push(Group {
                    name: match &exe {
                        Some(p) => self.names.entry(p.clone()).or_insert_with(|| app_name(p)).clone(),
                        None => window_title(h),
                    },
                    icon: exe.clone().map_or(IconSource::Window(h.0 as isize), IconSource::File),
                    key,
                    launch: exe,
                    pinned: false,
                    windows: vec![h],
                }),
            }
        }
        groups.retain(|g| g.pinned || (!g.windows.is_empty() && !self.pinned_only));

        let fg = unsafe { GetForegroundWindow() };
        self.flashing.retain(|w| live.contains(w) && *w != fg.0 as isize);

        let changed = groups != self.groups || fg != self.foreground;
        self.groups = groups;
        self.foreground = fg;
        changed
    }

    /// The group's most recently active window (topmost in z-order).
    pub fn most_recent(&self, g: &Group) -> Option<HWND> {
        g.windows.iter().copied().min_by_key(|w| self.zorder.get(&(w.0 as isize)).copied().unwrap_or(usize::MAX))
    }
}

/// Self-updating apps (Discord, Slack, Squirrel installers...) pin a stub exe but run
/// a same-named exe from a versioned subfolder: `app\\app.exe` vs `app\\app-1.2\\app.exe`.
fn same_app(pinned: &str, running: &str) -> bool {
    let Some((dir, name)) = pinned.rsplit_once('\\') else { return false };
    running.ends_with(&format!("\\{name}")) && running.starts_with(&format!("{dir}\\"))
}

pub fn enumerate(own: HWND) -> Vec<HWND> {
    unsafe extern "system" fn cb(h: HWND, lp: LPARAM) -> BOOL {
        let (out, own) = unsafe { &mut *(lp.0 as *mut (Vec<HWND>, HWND)) };
        if h != *own && is_task_window(h) {
            out.push(h);
        }
        true.into()
    }
    let mut state = (Vec::with_capacity(64), own);
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut state as *mut _ as isize));
    }
    state.0
}

/// Same rules the Windows taskbar uses (approximately).
pub fn is_task_window(h: HWND) -> bool {
    unsafe {
        if !IsWindowVisible(h).as_bool() {
            return false;
        }
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
        if ex & WS_EX_APPWINDOW.0 == 0 {
            if ex & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) != 0 {
                return false;
            }
            if GetWindow(h, GW_OWNER).is_ok_and(|o| !o.is_invalid()) {
                return false;
            }
        }
        if is_cloaked(h) || GetWindowTextLengthW(h) == 0 {
            return false;
        }
        !matches!(
            class_name(h).as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Windows.UI.Core.CoreWindow"
        )
    }
}

/// Cloaked windows live on other virtual desktops or are suspended UWP frames.
fn is_cloaked(h: HWND) -> bool {
    let mut cloaked = 0u32;
    unsafe { DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut u32 as *mut _, 4) }.is_ok() && cloaked != 0
}

pub fn class_name(h: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetClassNameW(h, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..n])
}

pub fn window_title(h: HWND) -> String {
    let mut buf = [0u16; 512];
    let n = unsafe { GetWindowTextW(h, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..n])
}

fn file_stem(path: &str) -> String {
    std::path::Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The app's display name from its version resource ("Discord", "Visual Studio Code"), or the file name.
pub fn app_name(exe: &str) -> String {
    file_description(exe).unwrap_or_else(|| file_stem(exe))
}

fn file_description(path: &str) -> Option<String> {
    use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
    use windows::core::PCWSTR;
    let p = crate::util::wide(path);
    unsafe {
        let size = GetFileVersionInfoSizeW(PCWSTR(p.as_ptr()), None);
        if size == 0 {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        GetFileVersionInfoW(PCWSTR(p.as_ptr()), None, size, buf.as_mut_ptr() as *mut _).ok()?;
        let mut ptr = std::ptr::null_mut();
        let mut len = 0u32;
        let translation = crate::util::wide(r"\VarFileInfo\Translation");
        if !VerQueryValueW(buf.as_ptr() as *const _, PCWSTR(translation.as_ptr()), &mut ptr, &mut len).as_bool() || len < 4 {
            return None;
        }
        let lang = *(ptr as *const u16);
        let codepage = *(ptr as *const u16).add(1);
        let query = crate::util::wide(&format!(r"\StringFileInfo\{lang:04x}{codepage:04x}\FileDescription"));
        if !VerQueryValueW(buf.as_ptr() as *const _, PCWSTR(query.as_ptr()), &mut ptr, &mut len).as_bool() || len == 0 {
            return None;
        }
        let name = from_wide(std::slice::from_raw_parts(ptr as *const u16, len as usize)).trim().to_owned();
        (!name.is_empty()).then_some(name)
    }
}

fn process_path(pid: u32) -> Option<String> {
    unsafe {
        let proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(proc, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(proc);
        ok.ok()?;
        Some(from_wide(&buf[..len as usize]))
    }
}

pub fn activate(h: HWND) {
    unsafe {
        if IsIconic(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        }
        let _ = SetForegroundWindow(h);
    }
}

pub fn minimize(h: HWND) {
    unsafe {
        let _ = ShowWindow(h, SW_MINIMIZE);
    }
}

pub fn close(h: HWND) {
    unsafe {
        let _ = PostMessageW(Some(h), WM_CLOSE, Default::default(), Default::default());
    }
}

/// `--list-windows`: print what the taskbar would show.
pub fn debug_list(pinned: &[PinnedApp]) {
    let mut model = TaskModel::default();
    model.refresh(HWND::default(), pinned);
    for g in &model.groups {
        println!("{}{}", g.key, if g.pinned { "  [pinned]" } else { "" });
        for &w in &g.windows {
            println!("    {:>10x}  {:<32}  {}", w.0 as usize, class_name(w), window_title(w));
        }
    }
}
