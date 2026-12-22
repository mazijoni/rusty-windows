// No console window in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod appbar;
mod audio;
mod bluetooth;
mod calc;
mod clipboard;
mod canvas;
mod config;
mod files;
mod flyout;
mod icons;
mod keyhook;
mod launcher;
mod media;
mod layout;
mod preview;
mod quick;
mod render;
mod settings_ui;
mod shell;
mod status;
mod tasks;
mod theme;
mod tooltip;
mod tray;
mod util;
mod wifi;

use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Controls::{ICC_WIN95_CLASSES, INITCOMMONCONTROLSEX, InitCommonControlsEx};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows::core::w;

/// The installer, also used by "Update Rusty" in the launcher.
pub const INSTALL_URL: &str = "https://raw.githubusercontent.com/mazijoni/rusty-windows/main/install.ps1";

const USAGE: &str = "\
rusty-taskbar [OPTIONS]

  (no options)     start the taskbar
  --quit           close the running taskbar
  --restore        show the Windows taskbar again (if a crash left it hidden)
  --replace        restart: close the running taskbar and take its place
  --list-windows   print the windows the taskbar would show, then exit
  --version        print the version
  --help           show this help";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);
    unsafe {
        if !args.is_empty() {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS); // let CLI output reach the terminal
        }
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let icc = INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_WIN95_CLASSES,
        };
        let _ = InitCommonControlsEx(&icc);
    }

    if has("--help") || has("-h") {
        println!("{USAGE}");
        return;
    }
    if has("--version") || has("-V") {
        println!("rusty-taskbar {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if has("--quit") {
        app::quit_running();
        return;
    }
    if has("--restore") {
        app::quit_running();
        std::thread::sleep(std::time::Duration::from_millis(500));
        appbar::restore_after_crash();
        return;
    }
    if has("--list-windows") {
        let cfg = config::load();
        let pins: Vec<_> = cfg.pinned.iter().map(|p| tasks::PinnedApp::new(p)).collect();
        tasks::debug_list(&pins);
        return;
    }

    // --replace: take over from a running instance (used by "Restart Rusty" and the installer).
    let instance = if has("--replace") {
        app::quit_running();
        (0..50).find_map(|_| {
            std::thread::sleep(std::time::Duration::from_millis(100));
            single_instance()
        })
    } else {
        single_instance()
    };
    let Some(_instance) = instance else { return };
    std::panic::set_hook(Box::new(|info| {
        appbar::emergency_cleanup();
        util::error_box(&format!("Rusty Taskbar crashed:\n\n{info}"));
    }));
    if let Err(e) = app::run() {
        appbar::emergency_cleanup();
        util::error_box(&format!("Rusty Taskbar failed:\n\n{e}"));
    }
}

/// Returns None if another instance is already running.
fn single_instance() -> Option<HANDLE> {
    unsafe {
        let handle = CreateMutexW(None, false, w!("Local\\RustyWindowsTaskbar")).ok()?;
        (GetLastError() != ERROR_ALREADY_EXISTS).then_some(handle)
    }
}
