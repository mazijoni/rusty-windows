//! Colors, theme presets and window styling (backdrop, corners, dark menus).
use crate::config::{Backdrop, Config, Corners};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::Controls::MARGINS;
use windows::core::{BOOL, PCSTR, PCWSTR, w};

pub const fn rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

/// 0xRRGGBB -> color.
pub const fn hex(v: u32) -> D2D1_COLOR_F {
    rgba(((v >> 16) & 0xFF) as f32 / 255.0, ((v >> 8) & 0xFF) as f32 / 255.0, (v & 0xFF) as f32 / 255.0, 1.0)
}

/// "#rrggbb" -> color.
pub fn parse_hex(s: &str) -> Option<D2D1_COLOR_F> {
    let s = s.trim().trim_start_matches('#');
    (s.len() == 6).then(|| u32::from_str_radix(s, 16).ok().map(hex)).flatten()
}

pub fn to_hex(c: D2D1_COLOR_F) -> String {
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    format!("#{:02x}{:02x}{:02x}", b(c.r), b(c.g), b(c.b))
}

pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    /// Background, text and accent (0xRRGGBB). Ignored for "windows", which follows the system.
    pub bg: u32,
    pub fg: u32,
    pub accent: u32,
    pub dark: bool,
}

pub const PRESETS: [Preset; 9] = [
    Preset { id: "windows", name: "Windows", bg: 0x202020, fg: 0xffffff, accent: 0x60cdff, dark: true },
    Preset { id: "midnight", name: "Midnight", bg: 0x0f1222, fg: 0xe8ebff, accent: 0x7c8cff, dark: true },
    Preset { id: "graphite", name: "Graphite", bg: 0x18181b, fg: 0xfafafa, accent: 0xd4d4d8, dark: true },
    Preset { id: "ember", name: "Ember", bg: 0x1d1210, fg: 0xffeee6, accent: 0xff7a45, dark: true },
    Preset { id: "forest", name: "Forest", bg: 0x0e1a13, fg: 0xe4f5ea, accent: 0x4ade80, dark: true },
    Preset { id: "ocean", name: "Ocean", bg: 0x0a1822, fg: 0xe0f2fe, accent: 0x38bdf8, dark: true },
    Preset { id: "rose", name: "Rose", bg: 0x1f1117, fg: 0xffe4ec, accent: 0xfb7185, dark: true },
    Preset { id: "paper", name: "Paper", bg: 0xf4f4f5, fg: 0x18181b, accent: 0x2563eb, dark: false },
    Preset { id: "sand", name: "Sand", bg: 0xf3ece2, fg: 0x2b2118, accent: 0xc2410c, dark: false },
];

/// Accent swatches offered in settings ("system" = Windows accent / the theme's own).
pub const ACCENTS: [u32; 8] = [0x7c8cff, 0x38bdf8, 0x34d399, 0xfbbf24, 0xf97316, 0xfb7185, 0xa78bfa, 0xe5e5e5];

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub dark: bool,
    pub accent: D2D1_COLOR_F,
    pub bg: D2D1_COLOR_F,
    pub fg: D2D1_COLOR_F,
    /// Acrylic tint, 0xAABBGGRR.
    pub tint: u32,
    pub corners: Corners,
}

impl Theme {
    pub fn from_config(cfg: &Config) -> Self {
        let preset = PRESETS.iter().find(|p| p.id.eq_ignore_ascii_case(&cfg.theme)).unwrap_or(&PRESETS[0]);
        let (dark, bg, fg, accent, tint_alpha) = if preset.id == "windows" {
            let dark = reg_dword(
                w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
                w!("SystemUsesLightTheme"),
            )
            .is_none_or(|v| v == 0);
            // AccentColor is stored as 0xAABBGGRR.
            let accent = reg_dword(w!(r"Software\Microsoft\Windows\DWM"), w!("AccentColor"))
                .map(|v| {
                    let c = |shift: u32| ((v >> shift) & 0xFF) as f32 / 255.0;
                    rgba(c(0), c(8), c(16), 1.0)
                })
                .unwrap_or(rgba(0.0, 0.47, 0.84, 1.0));
            // Windows uses a lighter accent shade on dark surfaces.
            let accent = if dark { mix(accent, rgba(1.0, 1.0, 1.0, 1.0), 0.45) } else { accent };
            let (bg, fg) = if dark { (hex(0x1c1c1c), hex(0xffffff)) } else { (hex(0xeeeeee), hex(0x111111)) };
            (dark, bg, fg, accent, 0x99)
        } else {
            (preset.dark, hex(preset.bg), hex(preset.fg), hex(preset.accent), 0xC4)
        };
        let accent = if cfg.accent.eq_ignore_ascii_case("system") { accent } else { parse_hex(&cfg.accent).unwrap_or(accent) };
        let b = |v: f32| (v * 255.0).round() as u32;
        let tint = tint_alpha << 24 | b(bg.b) << 16 | b(bg.g) << 8 | b(bg.r);
        Self { dark, accent, bg, fg, tint, corners: cfg.corners }
    }

    pub fn text(&self) -> D2D1_COLOR_F {
        self.fg
    }

    pub fn dim_text(&self) -> D2D1_COLOR_F {
        rgba(self.fg.r, self.fg.g, self.fg.b, 0.62)
    }

    /// Translucent overlay used for hover / active backgrounds.
    pub fn overlay(&self, alpha: f32) -> D2D1_COLOR_F {
        rgba(self.fg.r, self.fg.g, self.fg.b, if self.dark { alpha } else { alpha * 1.1 })
    }

    pub fn border(&self) -> D2D1_COLOR_F {
        rgba(self.fg.r, self.fg.g, self.fg.b, if self.dark { 0.09 } else { 0.12 })
    }

    pub fn background(&self, backdrop: Backdrop) -> D2D1_COLOR_F {
        match backdrop {
            Backdrop::Solid => self.bg,
            // The compositor supplies the tinted blur; we draw on a clear surface.
            _ => rgba(0.0, 0.0, 0.0, 0.0),
        }
    }

    pub fn indicator(&self) -> D2D1_COLOR_F {
        rgba(self.fg.r, self.fg.g, self.fg.b, 0.55)
    }

    /// Readable text/icon color on top of the accent.
    pub fn on_accent(&self) -> D2D1_COLOR_F {
        let l = 0.2126 * self.accent.r + 0.7152 * self.accent.g + 0.0722 * self.accent.b;
        if l > 0.55 { rgba(0.05, 0.05, 0.05, 1.0) } else { rgba(1.0, 1.0, 1.0, 1.0) }
    }

    /// Corner radius for hover highlights and controls.
    pub fn radius(&self) -> f32 {
        match self.corners {
            Corners::Sharp => 1.0,
            Corners::Soft => 4.0,
            Corners::Round => 7.0,
        }
    }
}

pub fn mix(a: D2D1_COLOR_F, b: D2D1_COLOR_F, t: f32) -> D2D1_COLOR_F {
    rgba(a.r + (b.r - a.r) * t, a.g + (b.g - a.g) * t, a.b + (b.b - a.b) * t, a.a + (b.a - a.a) * t)
}

fn reg_dword(key: PCWSTR, value: PCWSTR) -> Option<u32> {
    let mut data = 0u32;
    let mut size = 4u32;
    let err = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            value,
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    err.is_ok().then_some(data)
}

pub fn system_dark_mode() -> bool {
    reg_dword(w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"), w!("AppsUseLightTheme"))
        .is_none_or(|v| v == 0)
}

fn set_attr<T>(hwnd: HWND, attr: DWMWINDOWATTRIBUTE, value: &T) {
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd, attr, value as *const T as *const _, size_of::<T>() as u32);
    }
}

/// Configure DWM: dark mode, corners, outline, and the backdrop.
///
/// The documented system backdrops (DWMWA_SYSTEMBACKDROP_TYPE) fall back to a flat color
/// whenever the window is inactive -- and a taskbar never activates. So, like Explorer's
/// own taskbar, we use the compositor's accent policy, which blurs regardless of focus.
pub fn apply_window_style(hwnd: HWND, backdrop: Backdrop, theme: &Theme, rounded: bool, visible: bool) {
    set_attr(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &BOOL::from(theme.dark));
    // Stay visible while peeking at a window from the previews (like Explorer's taskbar).
    set_attr(hwnd, DWMWA_EXCLUDED_FROM_PEEK, &BOOL::from(true));
    let corner = match (rounded, theme.corners) {
        (false, _) | (_, Corners::Sharp) => DWMWCP_DONOTROUND,
        (true, Corners::Soft) => DWMWCP_ROUNDSMALL,
        (true, Corners::Round) => DWMWCP_ROUND,
    };
    set_attr(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &corner);
    // A hairline outline (COLORREF 0x00BBGGRR) mixed from the theme's background and text.
    let border = if rounded && visible {
        let c = mix(theme.bg, theme.fg, if theme.dark { 0.16 } else { 0.18 });
        let b = |v: f32| (v * 255.0).round() as u32;
        b(c.b) << 16 | b(c.g) << 8 | b(c.r)
    } else {
        DWMWA_COLOR_NONE
    };
    set_attr(hwnd, DWMWA_BORDER_COLOR, &border);
    let (state, tint) = match backdrop {
        _ if !visible => (ACCENT_DISABLED, 0),
        Backdrop::Acrylic => (ACCENT_ENABLE_ACRYLICBLURBEHIND, theme.tint),
        Backdrop::Blur => (ACCENT_ENABLE_BLURBEHIND, 0),
        Backdrop::Solid => (ACCENT_DISABLED, 0),
    };
    set_accent(hwnd, state, tint);
    let m = if backdrop == Backdrop::Solid && visible { 0 } else { -1 };
    let margins = MARGINS { cxLeftWidth: m, cxRightWidth: m, cyTopHeight: m, cyBottomHeight: m };
    unsafe {
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
    }
}

const ACCENT_DISABLED: u32 = 0;
const ACCENT_ENABLE_BLURBEHIND: u32 = 3;
const ACCENT_ENABLE_ACRYLICBLURBEHIND: u32 = 4;
const WCA_ACCENT_POLICY: u32 = 19;

#[repr(C)]
struct AccentPolicy {
    state: u32,
    flags: u32,
    tint: u32,
    animation: u32,
}

#[repr(C)]
struct CompositionData {
    attribute: u32,
    data: *mut core::ffi::c_void,
    size: usize,
}

/// user32!SetWindowCompositionAttribute (undocumented, stable since Windows 10).
fn set_accent(hwnd: HWND, state: u32, tint: u32) {
    unsafe {
        let Ok(user32) = LoadLibraryW(w!("user32.dll")) else { return };
        let Some(f) = GetProcAddress(user32, PCSTR(c"SetWindowCompositionAttribute".as_ptr().cast())) else { return };
        let set: unsafe extern "system" fn(HWND, *mut CompositionData) -> BOOL = std::mem::transmute(f);
        let mut policy = AccentPolicy { state, flags: 0, tint, animation: 0 };
        let mut data = CompositionData {
            attribute: WCA_ACCENT_POLICY,
            data: &mut policy as *mut _ as *mut _,
            size: size_of::<AccentPolicy>(),
        };
        let _ = set(hwnd, &mut data);
    }
}

/// Make native popup menus follow the theme. Uses uxtheme's undocumented
/// SetPreferredAppMode (ordinal 135) / FlushMenuThemes (ordinal 136), as Explorer does.
pub fn apply_menu_theme(dark: bool) {
    unsafe {
        let Ok(ux) = LoadLibraryW(w!("uxtheme.dll")) else { return };
        if let Some(f) = GetProcAddress(ux, PCSTR(135 as *const u8)) {
            let set_mode: extern "system" fn(i32) -> i32 = std::mem::transmute(f);
            set_mode(if dark { 2 } else { 3 }); // ForceDark / ForceLight
        }
        if let Some(f) = GetProcAddress(ux, PCSTR(136 as *const u8)) {
            let flush: extern "system" fn() = std::mem::transmute(f);
            flush();
        }
    }
}
