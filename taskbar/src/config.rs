use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Style {
    /// Floating, content-sized, rounded (macOS-like).
    #[default]
    Dock,
    /// Full-width bar (Windows-like).
    Bar,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Edge {
    #[default]
    Bottom,
    Top,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Alignment {
    #[default]
    Center,
    Left,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Backdrop {
    #[default]
    Acrylic,
    Blur,
    Solid,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Corners {
    Sharp,
    Soft,
    #[default]
    Round,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Config {
    pub theme: String,
    pub accent: String,
    pub corners: Corners,
    pub style: Style,
    pub autohide: bool,
    pub edge: Edge,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    pub alignment: Alignment,
    pub backdrop: Backdrop,
    pub show_clock: bool,
    pub system_tray: bool,
    /// Hovering an app with several windows shows live previews of them.
    pub window_previews: bool,
    /// Show running apps that aren't pinned.
    pub running_apps: bool,
    /// Win+V opens Rusty's clipboard history.
    pub clipboard_history: bool,
    /// "explorer", "arke", or the path to another file manager.
    pub file_manager: String,
    pub custom_start_menu: bool,
    pub hide_system_taskbar: bool,
    pub search_url: String,
    pub pinned: Vec<String>,
    /// Start menu pins (AppsFolder ids). None = not set up yet.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_pins: Option<Vec<String>>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: "windows".into(),
            accent: "system".into(),
            corners: Corners::Round,
            style: Style::Dock,
            autohide: true,
            edge: Edge::Bottom,
            height: None,
            alignment: Alignment::Center,
            backdrop: Backdrop::Acrylic,
            show_clock: true,
            system_tray: true,
            window_previews: true,
            running_apps: true,
            clipboard_history: true,
            file_manager: "explorer".into(),
            custom_start_menu: true,
            hide_system_taskbar: true,
            search_url: "https://www.google.com/search?q={}".into(),
            pinned: Vec::new(),
            start_pins: None,
        }
    }
}

impl Config {
    /// Height in DIPs.
    pub fn height(&self) -> u32 {
        self.height.unwrap_or(match self.style {
            Style::Dock => 60,
            Style::Bar => 48,
        })
        .clamp(24, 200)
    }
}

const HEADER: &str = "\
# Rusty Taskbar settings. Most of these can be changed in Rusty settings (the Rusty icon
# under ^ on the dock). After editing by hand, right-click the dock -> \"Reload settings\".
#
# theme               = \"windows\" | \"midnight\" | \"graphite\" | \"ember\" | \"forest\" | \"ocean\" | \"rose\" | \"paper\" | \"sand\"
# accent              = \"system\" (the theme's / Windows' accent) or a color like \"#7c8cff\"
# corners             = \"sharp\" | \"soft\" | \"round\"
# style               = \"dock\" (floating, macOS-like) | \"bar\" (full width, Windows-like)
# autohide            = slide away when the mouse leaves; push the cursor to the screen edge to show
# edge                = \"bottom\" | \"top\"
# height              = size in DIPs (default 60 for dock, 48 for bar; scaled by monitor DPI)
# alignment           = \"center\" | \"left\"  (bar only)
# show_clock          = show the clock
# system_tray         = collect background-app (notification area) icons behind the ^ button
# running_apps        = show running apps that aren't pinned (false: only pinned apps)
# window_previews     = hovering an app shows live previews of its windows; resting on one shows only it
# clipboard_history   = Win+V opens Rusty's clipboard history (text, kept in memory until sign-out)
# file_manager        = \"explorer\" | \"arke\" | path to another file manager's .exe: opens folders
#                       from the launcher, \"show in its folder\" (Ctrl+Enter) and Win+E
# custom_start_menu   = the Windows key and Start button open Rusty's launcher (Win+A: quick settings)
# search_url          = web search used by the launcher; {} is replaced by your query
# backdrop            = \"acrylic\" | \"blur\" | \"solid\"
# hide_system_taskbar = hide the Windows taskbar while Rusty Taskbar runs (restored on exit)
# pinned              = .exe or .lnk paths, shown in this order (%ENV_VARS% are expanded)
# start_pins          = apps pinned in the Start menu (right-click an app there to change)

";

pub fn path() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    base.join("rusty-windows").join("taskbar.toml")
}

/// Load settings. On first run, create the file and import the Windows taskbar's pins.
pub fn load() -> Config {
    let path = path();
    match std::fs::read_to_string(&path) {
        Ok(text) => match toml::from_str(&text) {
            Ok(cfg) => cfg,
            Err(e) => {
                crate::util::error_box(&format!(
                    "Could not parse {}:\n\n{e}\n\nUsing default settings.",
                    path.display()
                ));
                Config::default()
            }
        },
        Err(_) => {
            let cfg = Config { pinned: import_windows_pins(), ..Config::default() };
            save(&cfg);
            cfg
        }
    }
}

pub fn save(cfg: &Config) {
    let path = path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(body) = toml::to_string_pretty(cfg) {
        let _ = std::fs::write(&path, format!("{HEADER}{body}"));
    }
}

/// Shortcuts pinned to the Windows taskbar live in this folder.
fn import_windows_pins() -> Vec<String> {
    let Some(appdata) = std::env::var_os("APPDATA") else { return Vec::new() };
    let dir = PathBuf::from(appdata).join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar");
    let mut pins: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")))
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    pins.sort_by_key(|p| p.to_lowercase());
    pins
}

pub fn save_if_missing(cfg: &Config) {
    if !path().exists() {
        save(cfg);
    }
}
