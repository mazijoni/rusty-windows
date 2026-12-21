//! Live system status for the dock and quick settings: volume, network, battery,
//! and the Wi-Fi / Bluetooth radios. Event-driven: Windows notifies us of changes.
use crate::util::from_wide;
use windows::Devices::Radios::{Radio, RadioKind, RadioState};
use windows::Networking::Connectivity::{NetworkConnectivityLevel, NetworkInformation, NetworkStatusChangedEventHandler};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};
use windows::Win32::Media::Audio::{
    AUDIO_VOLUME_NOTIFICATION_DATA, IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{
    CLSCTX_ALL, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, STGM_READ,
};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};
use windows::core::implement;

/// Posted when something changed. WPARAM: 1 = audio, 2 = network.
pub const WM_STATUS_CHANGED: u32 = WM_APP + 3;
/// Posted by the radio worker. WPARAM: wifi | bluetooth << 2 (0 = none, 1 = off, 2 = on).
pub const WM_RADIOS: u32 = WM_APP + 4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Net {
    #[default]
    Offline,
    /// Signal bars 0-5.
    Wifi(u8),
    Ethernet,
    Cellular,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub has_audio: bool,
    pub volume: f32,
    pub muted: bool,
    pub device: String,
    pub net: Net,
    pub net_name: String,
    pub internet: bool,
    /// (percent, charging)
    pub battery: Option<(u8, bool)>,
    pub wifi_radio: Option<bool>,
    pub bt_radio: Option<bool>,
}

impl Status {
    pub fn net_glyph(&self) -> char {
        match self.net {
            Net::Offline => '\u{E871}',
            Net::Ethernet => '\u{E839}',
            Net::Cellular => '\u{E704}',
            Net::Wifi(0..=1) => '\u{E872}',
            Net::Wifi(2) => '\u{E873}',
            Net::Wifi(3) => '\u{E874}',
            Net::Wifi(_) => '\u{E701}',
        }
    }

    pub fn volume_glyph(&self) -> char {
        match (self.muted || !self.has_audio, self.volume) {
            (true, _) => '\u{E74F}',
            (_, v) if v <= 0.001 => '\u{E992}',
            (_, v) if v < 0.34 => '\u{E993}',
            (_, v) if v < 0.67 => '\u{E994}',
            _ => '\u{E995}',
        }
    }

    pub fn battery_glyph(&self) -> Option<char> {
        let (pct, charging) = self.battery?;
        Some(match (charging, pct) {
            (true, _) => '\u{EA93}',
            (_, 100..) => '\u{E83F}',
            (_, p) => char::from_u32(0xE850 + (p as u32 / 10).min(9)).unwrap_or('\u{E83F}'),
        })
    }

    /// Glyphs shown in the dock's status button, left to right.
    pub fn dock_glyphs(&self) -> Vec<char> {
        let mut g = vec![self.net_glyph(), self.volume_glyph()];
        g.extend(self.battery_glyph());
        g
    }

    pub fn net_label(&self) -> String {
        match self.net {
            Net::Offline => "Not connected".into(),
            _ if !self.internet => format!("{} (no internet)", self.net_name_or_kind()),
            _ => self.net_name_or_kind(),
        }
    }

    fn net_name_or_kind(&self) -> String {
        if !self.net_name.is_empty() {
            return self.net_name.clone();
        }
        match self.net {
            Net::Wifi(_) => "Wi-Fi".into(),
            Net::Ethernet => "Ethernet".into(),
            Net::Cellular => "Cellular".into(),
            Net::Offline => "Not connected".into(),
        }
    }
}

#[implement(IAudioEndpointVolumeCallback)]
struct VolumeCallback {
    hwnd: isize,
}

impl IAudioEndpointVolumeCallback_Impl for VolumeCallback_Impl {
    fn OnNotify(&self, _data: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> windows::core::Result<()> {
        post(self.hwnd, WM_STATUS_CHANGED, 1);
        Ok(())
    }
}

fn post(hwnd: isize, msg: u32, wp: usize) {
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as _)), msg, WPARAM(wp), LPARAM(0));
    }
}

pub struct SystemStatus {
    hwnd: isize,
    endpoint: Option<(IAudioEndpointVolume, IAudioEndpointVolumeCallback)>,
    pub status: Status,
}

impl SystemStatus {
    pub fn new(hwnd: HWND) -> Self {
        let hwnd = hwnd.0 as isize;
        let handler = NetworkStatusChangedEventHandler::new(move |_| {
            post(hwnd, WM_STATUS_CHANGED, 2);
            Ok(())
        });
        let _ = NetworkInformation::NetworkStatusChanged(&handler);
        let mut s = Self { hwnd, endpoint: None, status: Status::default() };
        s.refresh_device();
        s.refresh_net();
        s.refresh_battery();
        s.refresh_radios();
        s
    }

    /// (Re)attach to the current default output device (it may have changed).
    pub fn refresh_device(&mut self) {
        if let Some((ep, cb)) = self.endpoint.take() {
            unsafe {
                let _ = ep.UnregisterControlChangeNotify(&cb);
            }
        }
        self.status.device.clear();
        unsafe {
            let attach = || -> windows::core::Result<(IAudioEndpointVolume, IAudioEndpointVolumeCallback, String)> {
                let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER)?;
                let device = devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
                let ep: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
                let cb: IAudioEndpointVolumeCallback = VolumeCallback { hwnd: self.hwnd }.into();
                ep.RegisterControlChangeNotify(&cb)?;
                let name = device
                    .OpenPropertyStore(STGM_READ)
                    .and_then(|props| props.GetValue(&PKEY_Device_FriendlyName))
                    .and_then(|v| PropVariantToStringAlloc(&v))
                    .map(|p| {
                        let s = from_wide(p.as_wide());
                        CoTaskMemFree(Some(p.0 as _));
                        s
                    })
                    .unwrap_or_default();
                Ok((ep, cb, name))
            };
            if let Ok((ep, cb, name)) = attach() {
                self.endpoint = Some((ep, cb));
                self.status.device = name;
            }
        }
        self.refresh_volume();
    }

    pub fn refresh_volume(&mut self) {
        let Some((ep, _)) = &self.endpoint else {
            self.status.has_audio = false;
            return;
        };
        unsafe {
            self.status.has_audio = true;
            self.status.volume = ep.GetMasterVolumeLevelScalar().unwrap_or(0.0);
            self.status.muted = ep.GetMute().map(|b| b.as_bool()).unwrap_or(false);
        }
    }

    pub fn set_volume(&mut self, v: f32) {
        let v = v.clamp(0.0, 1.0);
        if let Some((ep, _)) = &self.endpoint {
            unsafe {
                let _ = ep.SetMasterVolumeLevelScalar(v, std::ptr::null());
                if self.status.muted && v > 0.0 {
                    let _ = ep.SetMute(false, std::ptr::null());
                }
            }
        }
        self.refresh_volume();
    }

    pub fn toggle_mute(&mut self) {
        if let Some((ep, _)) = &self.endpoint {
            unsafe {
                let _ = ep.SetMute(!self.status.muted, std::ptr::null());
            }
        }
        self.refresh_volume();
    }

    pub fn refresh_net(&mut self) {
        let s = &mut self.status;
        s.net = Net::Offline;
        s.net_name.clear();
        s.internet = false;
        let Ok(profile) = NetworkInformation::GetInternetConnectionProfile() else { return };
        let level = profile.GetNetworkConnectivityLevel().unwrap_or(NetworkConnectivityLevel::None);
        if level == NetworkConnectivityLevel::None {
            return;
        }
        s.internet = level == NetworkConnectivityLevel::InternetAccess;
        s.net_name = profile.ProfileName().map(|h| h.to_string_lossy()).unwrap_or_default();
        s.net = if profile.IsWlanConnectionProfile().unwrap_or(false) {
            Net::Wifi(profile.GetSignalBars().and_then(|b| b.Value()).unwrap_or(4))
        } else if profile.IsWwanConnectionProfile().unwrap_or(false) {
            Net::Cellular
        } else {
            Net::Ethernet
        };
    }

    pub fn refresh_battery(&mut self) {
        let mut ps = SYSTEM_POWER_STATUS::default();
        self.status.battery = None;
        if unsafe { GetSystemPowerStatus(&mut ps) }.is_ok() && ps.BatteryFlag & 128 == 0 && ps.BatteryLifePercent <= 100 {
            self.status.battery = Some((ps.BatteryLifePercent, ps.ACLineStatus == 1));
        }
    }

    /// Query radio states on a worker thread (the WinRT calls can take a while).
    pub fn refresh_radios(&self) {
        let hwnd = self.hwnd;
        std::thread::spawn(move || post(hwnd, WM_RADIOS, query_radios(None)));
    }

    /// Turn Wi-Fi or Bluetooth on/off on a worker thread, then report the new states.
    pub fn set_radio(&mut self, wifi: bool, on: bool) {
        if wifi {
            self.status.wifi_radio = Some(on);
        } else {
            self.status.bt_radio = Some(on);
        }
        let hwnd = self.hwnd;
        std::thread::spawn(move || post(hwnd, WM_RADIOS, query_radios(Some((wifi, on)))));
    }

    pub fn on_radios(&mut self, packed: usize) {
        let decode = |v: usize| match v & 3 {
            1 => Some(false),
            2 => Some(true),
            _ => None,
        };
        self.status.wifi_radio = decode(packed);
        self.status.bt_radio = decode(packed >> 2);
    }
}

impl Drop for SystemStatus {
    fn drop(&mut self) {
        if let Some((ep, cb)) = self.endpoint.take() {
            unsafe {
                let _ = ep.UnregisterControlChangeNotify(&cb);
            }
        }
    }
}

/// Optionally change one radio, then return the packed states of both.
fn query_radios(change: Option<(bool, bool)>) -> usize {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let run = || -> windows::core::Result<usize> {
        let _ = Radio::RequestAccessAsync()?.join();
        let radios = Radio::GetRadiosAsync()?.join()?;
        let (mut wifi, mut bt) = (0usize, 0usize);
        for i in 0..radios.Size()? {
            let radio = radios.GetAt(i)?;
            let kind = radio.Kind()?;
            let is_wifi = kind == RadioKind::WiFi;
            if !is_wifi && kind != RadioKind::Bluetooth {
                continue;
            }
            if let Some((want_wifi, on)) = change
                && want_wifi == is_wifi
            {
                let state = if on { RadioState::On } else { RadioState::Off };
                let _ = radio.SetStateAsync(state)?.join();
            }
            let code = if radio.State()? == RadioState::On { 2 } else { 1 };
            if is_wifi { wifi = code } else { bt = code }
        }
        Ok(wifi | bt << 2)
    };
    run().unwrap_or(0)
}
