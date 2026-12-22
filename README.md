<h1 align="center">Rusty Taskbar</h1>

<p align="center">A fast, lightweight dock, launcher and quick settings for Windows 11, written in Rust.<br>
It takes the place of the Windows taskbar and Start menu while it runs, and puts them back when it stops.</p>

<p align="center">
  <a href="https://github.com/mazijoni/rusty-windows/releases/latest"><img src="https://img.shields.io/github/v/release/mazijoni/rusty-windows?label=download&color=e8743b" alt="Latest release"></a>
  <a href="https://github.com/mazijoni/rusty-windows/actions/workflows/ci.yml"><img src="https://github.com/mazijoni/rusty-windows/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/mazijoni/rusty-windows?color=e8743b" alt="MIT license"></a>
</p>

<p align="center"><img src="docs/screenshots/dock.png" alt="The floating dock with Start, pinned apps, background apps, network, volume and the clock"></p>

- **Small and quick.** One ~1 MB program, raw Win32 and Direct2D. Nothing polls in the background, so it sits at 0% CPU when idle.
- **Reversible.** Quit it and the Windows taskbar comes back, even after a crash (`rusty-taskbar --restore` if it ever doesn't).
- **Yours.** Nine themes, any accent color, corner styles, dock or full-width bar, top or bottom. Every setting applies live.

## Install

Open **PowerShell** and run:

```powershell
irm https://raw.githubusercontent.com/mazijoni/rusty-windows/main/install.ps1 | iex
```

It downloads the latest release, checks its SHA-256 checksum, installs it for your user only (no administrator rights needed),
sets it to start with Windows and launches it.

You need Windows 11 on an x64 PC.

**Other ways:**

- **Zip:** download `rusty-taskbar-<version>-windows-x64.zip` from the [latest release](https://github.com/mazijoni/rusty-windows/releases/latest),
  unzip it, right-click `install.ps1` and choose **Run with PowerShell**.
- **Without installing:** download `rusty-taskbar.exe` from the release and run it.
- **From source:** clone the repo and run `.\install.ps1 -FromSource` (needs [Rust](https://rustup.rs)).

> [!NOTE]
> Rusty Taskbar isn't code-signed yet, so Windows SmartScreen may say it "protected your PC". Choose **More info**, then
> **Run anyway**. Each release is built from source by [this workflow](.github/workflows/release.yml) and lists the
> checksums of its files in `SHA256SUMS`.

**Update:** type `>update` in the launcher, or run the install line again. Your settings are kept.

**Uninstall:** go to Windows **Settings > Apps > Installed apps > Rusty Taskbar > Uninstall**. Or run `uninstall.ps1`
(add `-RemoveSettings` to delete your settings too). The Windows taskbar comes back.

## What you get

### A dock that stays out of the way

Floating and sized to its contents, like the macOS dock. It slides away when you're not using it; push the pointer to the
screen edge to bring it back. Pinned apps (imported from your Windows taskbar) and running windows, one icon per app, with
a dot for each running one. Drag an app to move it; drop a running app among your pinned ones to pin it there.

### Live window previews

Hover an app to see a live thumbnail of each of its windows. Rest on one and only that window shows on the desktop; click
it to switch to it, or close it with the ✕.

<p align="center"><img src="docs/screenshots/previews.png" alt="Live previews of two console windows above the dock"></p>

### One box for everything

<kbd>Win</kbd> or the Start button opens a search for apps (including Store apps), open windows, Windows settings, files,
commands and maths, with web search as the fallback. It learns what you open most. Favorites and recent apps show when
it's empty.

<p align="center"><img src="docs/screenshots/launcher.png" alt="The launcher listing its search prefixes"></p>
<p align="center"><img src="docs/screenshots/calculator.png" alt="The launcher working out 12*(3+4) + sqrt(2)"></p>

| Type | To search |
|---|---|
| `>` | commands: lock, sleep, restart, dark mode, empty Recycle Bin, update… |
| `=` | maths: `12*(3+4)`, `sqrt(2)*pi`, `15% * 80` (Enter copies the result) |
| `@` | open windows |
| `,` | Windows settings |
| `;` | clipboard history (also <kbd>Win</kbd> <kbd>V</kbd>): Enter pastes into the window you were in |
| `/` | files in Desktop, Documents, Downloads, Pictures, Videos, Music and recent files |
| `#` | themes |
| `?` | this list |

<kbd>Ctrl</kbd> <kbd>Enter</kbd> runs an app as administrator, or shows a file in its folder.

### Quick settings

<kbd>Win</kbd> <kbd>A</kbd> or the network/volume button: Wi-Fi, Bluetooth, dark mode, microphone mute, keep awake and
project; volume; what's playing with play/pause and skip; network and battery. The arrows open full pages, like
Windows' own:

- **Wi-Fi:** nearby networks; connect (with a password) or disconnect.
- **Bluetooth:** paired devices; connect or disconnect headphones and speakers.
- **Sound:** pick the output device, and set each app's volume.

<p align="center"><img src="docs/screenshots/quick-settings.png" alt="Quick settings with Wi-Fi, Bluetooth, volume and media controls"></p>

### Make it yours

Nine themes, each with its own colors, plus any accent color, three corner styles and three backgrounds:

<p align="center"><img src="docs/screenshots/themes.png" alt="Rusty settings in the Midnight, Ember, Forest and Paper themes"></p>

Click `^` on the dock, then the Rusty icon, for **Rusty settings**. Changes apply as you click them.

<p align="center"><img src="docs/screenshots/settings.png" width="420" alt="Rusty settings: themes, accent colors, corners, dock style, size, position and switches"></p>

### Sound, per app

Apps making sound get a little speaker on their dock icon, so you can see what's playing. Scroll over an app to change
just its volume, or right-click it to mute it. Windows only has this hidden in the volume mixer.

### And the rest

- **Background apps:** every tray icon, in its own `^` panel. Click, right-click and double-click work as usual.
- **Clipboard history:** <kbd>Win</kbd> <kbd>V</kbd>. Text only, kept in memory until you sign out. Content that password
  managers mark as private is skipped.
- **<kbd>Win</kbd> <kbd>1</kbd>…<kbd>9</kbd>:** open or switch to the apps on the dock.
- **Your file manager:** folders from the launcher, "show in its folder" and <kbd>Win</kbd> <kbd>E</kbd> open in File
  Explorer, [Arke](https://github.com/Koimsurai/Arke) (pick it in Rusty settings when it's installed), or any other
  program that takes a folder on its command line (`file_manager` in the settings file).

## Shortcuts and mouse

| | |
|---|---|
| <kbd>Win</kbd> | launcher |
| <kbd>Win</kbd> <kbd>A</kbd> | quick settings |
| <kbd>Win</kbd> <kbd>V</kbd> | clipboard history |
| <kbd>Win</kbd> <kbd>1</kbd>…<kbd>9</kbd> | apps on the dock |
| <kbd>Win</kbd> <kbd>E</kbd> | your file manager (when it isn't File Explorer) |
| Click an app | open, switch to or minimize it (cycles through its windows) |
| Drag an app | move it on the dock |
| Scroll over an app | change that app's volume |
| Middle-click an app | new window |
| Right-click an app | new window, pin/unpin, close |
| Right-click the dock | Rusty settings, Task Manager, auto-hide, exit… |
| Click the clock | Windows' notification center |

Other <kbd>Win</kbd> shortcuts (<kbd>Win</kbd> <kbd>E</kbd>, <kbd>Win</kbd> <kbd>D</kbd>, <kbd>Win</kbd> <kbd>X</kbd>…) work as usual.

## Settings file

Everything lives in `%APPDATA%\rusty-windows\taskbar.toml`, with a comment for each option at the top. Edit it from the
dock's right-click menu (**Edit settings**, then **Reload settings**).

`theme`, `accent`, `corners`, `style` (`dock`/`bar`), `autohide`, `edge` (`bottom`/`top`), `height`, `backdrop`
(`acrylic`/`blur`/`solid`), `show_clock`, `system_tray`, `running_apps`, `window_previews`, `clipboard_history`,
`file_manager` (`explorer`/`arke`/a path), `custom_start_menu`,
`hide_system_taskbar`, `search_url`, `pinned`, `start_pins` (launcher favorites).

Command line: `--quit`, `--restore` (show the Windows taskbar again), `--replace` (restart), `--list-windows`,
`--version`, `--help`. Set `RUSTY_DEBUG=1` to log to `%TEMP%\rusty-taskbar.log`.

## Build it

With [Rust](https://rustup.rs) and the Visual Studio C++ build tools:

```powershell
git clone https://github.com/mazijoni/rusty-windows
cd rusty-windows
cargo build --release
.\target\release\rusty-taskbar.exe
```

| File | |
|---|---|
| `app.rs` | windows, message loop, input, auto-hide animation, menus |
| `preview.rs` | live window previews and peek |
| `launcher.rs` / `calc.rs` | launcher (apps from `shell:AppsFolder`, files, ranking, prefixes) and its calculator |
| `clipboard.rs` / `media.rs` | clipboard history; now playing (Windows media controls) |
| `quick.rs` | quick settings and its Wi-Fi, Bluetooth and Sound pages |
| `audio.rs` / `wifi.rs` / `bluetooth.rs` | outputs, per-app volume, microphone; Wi-Fi networks; Bluetooth devices |
| `files.rs` | the chosen file manager (File Explorer, Arke or another) |
| `settings_ui.rs` | Rusty settings panel |
| `flyout.rs` / `canvas.rs` | flyout panels and their drawing |
| `tray.rs` | system tray host (owns a `Shell_TrayWnd`, forwards everything to Explorer) |
| `status.rs` | volume (Core Audio), network, battery, Wi-Fi/Bluetooth radios |
| `keyhook.rs` | the Windows key and Win+A / V / 1…9 |
| `tasks.rs` | which windows belong in the dock, grouping, app names |
| `render.rs` / `layout.rs` | Direct2D drawing (on change only) and geometry |
| `appbar.rs` | screen-space reservation, hiding and restoring the Windows taskbar |
| `tooltip.rs`, `icons.rs`, `theme.rs`, `shell.rs`, `config.rs` | labels, icons, theming, shell helpers, settings |

### Releasing

Bump `version` in `Cargo.toml`, add a section for it to [CHANGELOG.md](CHANGELOG.md) and push to `main`. The
[release workflow](.github/workflows/release.yml) sees the new version, tests and builds it, and publishes a GitHub release
with the exe, a zip, the install scripts and checksums.

## Known limitations

- The dock is on the primary monitor only. Other monitors have no taskbar while the Windows one is hidden.
- Tray icons of apps running as administrator can't be clicked unless Rusty Taskbar runs as administrator too.
- Other programs that replace the taskbar or hook the Windows key will conflict with it. Use one at a time.

MIT licensed.
