//! Which file manager opens folders: File Explorer, Arke (https://github.com/Koimsurai/Arke)
//! or any other program that takes a folder on its command line. Used by the launcher's
//! file results, "show in folder" and Win+E.
use std::path::{Path, PathBuf};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::core::{HSTRING, Interface};

/// What the `file_manager` setting points at.
pub enum Manager {
    Explorer,
    Arke(PathBuf),
    Other(PathBuf),
}

/// Where Arke is installed, if it is (looked up once).
pub fn arke_path() -> Option<PathBuf> {
    static PATH: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    PATH.get_or_init(find_arke).clone()
}

fn find_arke() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from)?;
    let candidates = [local.join(r"Programs\arke\arke.exe"), local.join(r"Programs\Arke\arke.exe")];
    candidates.into_iter().find(|p| p.is_file()).or_else(|| {
        // Scoop installs.
        let home = std::env::var_os("USERPROFILE").map(PathBuf::from)?;
        let scoop = home.join(r"scoop\apps\arke\current\arke.exe");
        scoop.is_file().then_some(scoop)
    })
}

/// `setting` is "explorer", "arke", or the path to a program.
pub fn manager(setting: &str) -> Manager {
    match setting.trim() {
        "" | "explorer" => Manager::Explorer,
        s if s.eq_ignore_ascii_case("arke") => arke_path().map_or(Manager::Explorer, Manager::Arke),
        path => {
            let p = PathBuf::from(path);
            if p.is_file() { Manager::Other(p) } else { Manager::Explorer }
        }
    }
}

fn spawn(exe: &Path, args: &[&str]) {
    let _ = std::process::Command::new(exe).args(args).spawn();
}

/// Open a folder.
pub fn open_folder(setting: &str, folder: &str) {
    match manager(setting) {
        Manager::Explorer => crate::shell::open(folder, None),
        Manager::Arke(exe) | Manager::Other(exe) => spawn(&exe, &[folder]),
    }
}

/// Open the file manager on its own (Win+E).
pub fn open_home(setting: &str) {
    match manager(setting) {
        Manager::Explorer => crate::shell::open("explorer.exe", None),
        Manager::Arke(exe) | Manager::Other(exe) => spawn(&exe, &[]),
    }
}

fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Show a file selected in its folder.
pub fn show_file(setting: &str, path: &str) {
    let p = Path::new(path);
    let (Some(parent), Some(name)) = (p.parent(), p.file_name()) else { return };
    let (parent, name) = (parent.to_string_lossy(), name.to_string_lossy());
    match manager(setting) {
        Manager::Explorer => crate::shell::open("explorer.exe", Some(&format!("/select,\"{path}\""))),
        // Arke's integration API: open the folder and select the item.
        Manager::Arke(exe) => {
            let req = format!(r#"{{"v":1,"cmd":"open","path":{},"select":[{}]}}"#, json_string(&parent), json_string(&name));
            spawn(&exe, &["--api", &req]);
        }
        Manager::Other(exe) => spawn(&exe, &[&parent]),
    }
}

/// The target of a .lnk shortcut (Windows' Recent folder is full of them).
pub fn resolve_link(lnk: &str) -> Option<String> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        link.cast::<IPersistFile>().ok()?.Load(&HSTRING::from(lnk), STGM_READ).ok()?;
        let mut buf = [0u16; 1024];
        link.GetPath(&mut buf, std::ptr::null_mut(), 0).ok()?;
        let s = crate::util::from_wide(&buf);
        (!s.is_empty()).then_some(s)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn json_escapes() {
        assert_eq!(super::json_string(r#"C:\a "b""#), r#""C:\\a \"b\"""#);
    }
}
