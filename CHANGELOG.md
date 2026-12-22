# Changelog

## 0.5.2

- **The Windows key opens Rusty's Start menu with more keyboards.** Keyboards whose software re-sends key presses
  (Logitech G Hub, for example) were ignored, so Windows' own Start menu opened instead.
- **Power buttons:** Lock, Sleep, Sign out, Restart and Shut down are now separate buttons. They sit at the bottom
  right of the Start menu; hover one to see its name. In quick settings, the power icon opens a row of them.

## 0.5.1

- **Sleep works.** Choosing Sleep used to do nothing, because Windows needs apps to switch on the shutdown
  permission first and Rusty didn't.
- **Power button** in the Start menu footer and in quick settings: Lock, Sleep, Sign out, Restart, Shut down.

## 0.5.0

- **Quick settings pages, like Windows':** the arrows on Wi-Fi and Bluetooth, and beside the volume, open
  - **Wi-Fi:** nearby networks with signal strength; connect (with a password if needed) or disconnect.
  - **Bluetooth:** paired devices and whether they're connected; connect or disconnect headphones and speakers.
  - **Sound:** choose the output device, and a volume slider for every app.
- **New tiles:** Dark mode, Microphone (mute it from anywhere), Keep awake (the PC and screen won't sleep while it's on)
  and Project. The settings gear moved to the corner.
- **Which app is making that sound?** Apps playing audio get a speaker badge on the dock. Scroll over an app to
  change just its volume; right-click it to mute it.
- Fixed: labels over background-app icons slipped behind the panel, and sat on top of the icon when the dock is at the
  top.

## 0.4.0

- **Drag apps to reorder them** on the dock. Dropping a running app among the pinned ones pins it there.
- **Running apps** switch: show only pinned apps if you like.
- **Live window previews:** hover an app on the dock to see each of its windows; rest on one to see only that window
  on the desktop; click to switch, ✕ to close.
- **Now playing** in quick settings, with play/pause and skip (Spotify, browsers and anything else that reports to
  Windows' media controls).
- **Clipboard history:** <kbd>Win</kbd> <kbd>V</kbd>, or `;` in the launcher. Enter pastes into the window you were in.
- **File search:** `/` in the launcher searches Desktop, Documents, Downloads, Pictures, Videos, Music and recent files.
- **Themes from the launcher:** `#`.
- **<kbd>Win</kbd> <kbd>1</kbd>…<kbd>9</kbd>** open or switch to the apps on the dock.
- **Choose your file manager:** folders from the launcher, "show in its folder" and <kbd>Win</kbd> <kbd>E</kbd> can open
  in [Arke](https://github.com/Koimsurai/Arke) (or any other program) instead of File Explorer.
- **Update Rusty** command in the launcher (`>update`) installs the latest release.
- An installer that downloads the latest release and checks its checksum, plus an entry in Settings > Apps for
  uninstalling.
- Fixed: Rusty settings was cut off when the dock is at the top of the screen.
- Fixed: apps pinned from some shortcuts were saved with a folder id (`{6D80…}\…`) instead of a real path, so they
  didn't match their running windows; the same app pinned twice showed twice.

## 0.3.0

- A new launcher in place of the Start menu: apps, windows, settings, commands, maths and web search in one box.
- Rusty settings: nine themes, accent colors, corners, backdrop, dock style, size and position, all live.
- Rusty's own icon among the background apps.
- Fixed: the dock hid while the pointer was beside it at the same height.

## 0.2.0

- Quick settings (volume, output device, Wi-Fi, Bluetooth, network, battery) and a background-apps panel.
- Hides the Windows taskbar while running and restores it on exit or crash.
- Faster show/hide animation, synced to the display.

## 0.1.0

- First version: a floating, auto-hiding dock with pinned and running apps.
