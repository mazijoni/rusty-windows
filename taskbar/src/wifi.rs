//! Wi-Fi networks for quick settings: scan, connect (with a password if needed) and
//! disconnect. All WinRT calls run on a worker thread; results come back as a message.
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use windows::Devices::WiFi::{WiFiAdapter, WiFiAvailableNetwork, WiFiConnectionStatus, WiFiReconnectionKind};
use windows::Networking::Connectivity::NetworkAuthenticationType;
use windows::Security::Credentials::PasswordCredential;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};
use windows::core::HSTRING;

/// Posted when the network list or a connection attempt changed.
pub const WM_WIFI: u32 = WM_APP + 10;

#[derive(Clone, Debug, PartialEq)]
pub struct Network {
    pub ssid: String,
    /// 0-4.
    pub bars: u8,
    pub secured: bool,
    pub connected: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WifiState {
    pub scanning: bool,
    pub networks: Vec<Network>,
    /// The last connection attempt failed (shown under the network).
    pub error: Option<String>,
    /// No Wi-Fi adapter, or Windows didn't let us see networks.
    pub unavailable: bool,
}

enum Cmd {
    Scan,
    Connect(String, Option<String>),
    Disconnect,
}

pub struct Wifi {
    tx: Sender<Cmd>,
    pub state: Arc<Mutex<WifiState>>,
}

impl Wifi {
    pub fn start(notify: HWND) -> Self {
        let (tx, rx) = channel::<Cmd>();
        let state = Arc::new(Mutex::new(WifiState::default()));
        let (st, hwnd) = (state.clone(), notify.0 as isize);
        std::thread::spawn(move || {
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let post = || unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as _)), WM_WIFI, WPARAM(0), LPARAM(0));
            };
            let adapter = || -> Option<WiFiAdapter> {
                let _ = WiFiAdapter::RequestAccessAsync().ok()?.join();
                let list = WiFiAdapter::FindAllAdaptersAsync().ok()?.join().ok()?;
                (list.Size().ok()? > 0).then(|| list.GetAt(0).ok()).flatten()
            };
            while let Ok(cmd) = rx.recv() {
                let Some(a) = adapter() else {
                    if let Ok(mut s) = st.lock() {
                        *s = WifiState { unavailable: true, ..Default::default() };
                    }
                    post();
                    continue;
                };
                match cmd {
                    Cmd::Scan => {}
                    Cmd::Disconnect => {
                        let _ = a.Disconnect();
                    }
                    Cmd::Connect(ssid, password) => {
                        let error = connect(&a, &ssid, password.as_deref()).err();
                        if let Ok(mut s) = st.lock() {
                            s.error = error;
                        }
                    }
                }
                if let Ok(mut s) = st.lock() {
                    s.scanning = true;
                }
                post();
                let _ = a.ScanAsync().and_then(|op| op.join());
                let networks = list(&a);
                if let Ok(mut s) = st.lock() {
                    s.unavailable = networks.is_none();
                    s.networks = networks.unwrap_or_default();
                    s.scanning = false;
                }
                post();
            }
        });
        Self { tx, state }
    }

    pub fn scan(&self) {
        let _ = self.tx.send(Cmd::Scan);
    }

    pub fn connect(&self, ssid: &str, password: Option<String>) {
        let _ = self.tx.send(Cmd::Connect(ssid.to_string(), password));
    }

    pub fn disconnect(&self) {
        let _ = self.tx.send(Cmd::Disconnect);
    }

    pub fn snapshot(&self) -> WifiState {
        self.state.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

fn connected_ssid(a: &WiFiAdapter) -> Option<String> {
    let profile = a.NetworkAdapter().ok()?.GetConnectedProfileAsync().ok()?.join().ok()?;
    profile.ProfileName().ok().map(|h| h.to_string_lossy())
}

fn find(a: &WiFiAdapter, ssid: &str) -> Option<WiFiAvailableNetwork> {
    let nets = a.NetworkReport().ok()?.AvailableNetworks().ok()?;
    (0..nets.Size().ok()?).filter_map(|i| nets.GetAt(i).ok()).find(|n| n.Ssid().is_ok_and(|s| s.to_string_lossy() == ssid))
}

/// One entry per network name (strongest signal), connected first, then by signal.
fn list(a: &WiFiAdapter) -> Option<Vec<Network>> {
    let current = connected_ssid(a);
    let nets = a.NetworkReport().ok()?.AvailableNetworks().ok()?;
    let mut out: Vec<Network> = Vec::new();
    for i in 0..nets.Size().ok()? {
        let Ok(n) = nets.GetAt(i) else { continue };
        let ssid = n.Ssid().map(|h| h.to_string_lossy()).unwrap_or_default();
        if ssid.is_empty() {
            continue; // hidden networks
        }
        let bars = n.SignalBars().unwrap_or(0).min(4);
        let auth = n.SecuritySettings().and_then(|s| s.NetworkAuthenticationType()).unwrap_or(NetworkAuthenticationType::None);
        let secured = !matches!(auth, NetworkAuthenticationType::Open80211 | NetworkAuthenticationType::None);
        match out.iter_mut().find(|x| x.ssid == ssid) {
            Some(x) => x.bars = x.bars.max(bars),
            None => out.push(Network { connected: current.as_deref() == Some(ssid.as_str()), ssid, bars, secured }),
        }
    }
    out.sort_by(|x, y| y.connected.cmp(&x.connected).then(y.bars.cmp(&x.bars)).then(x.ssid.cmp(&y.ssid)));
    Some(out)
}

fn connect(a: &WiFiAdapter, ssid: &str, password: Option<&str>) -> Result<(), String> {
    let net = find(a, ssid).ok_or("That network is out of range.")?;
    let kind = WiFiReconnectionKind::Automatic;
    let result = match password {
        Some(pw) => {
            let cred = PasswordCredential::new().map_err(|e| e.message())?;
            cred.SetPassword(&HSTRING::from(pw)).map_err(|e| e.message())?;
            a.ConnectWithPasswordCredentialAsync(&net, kind, &cred)
        }
        None => a.ConnectAsync(&net, kind),
    }
    .and_then(|op| op.join())
    .map_err(|e| e.message())?;
    match result.ConnectionStatus() {
        Ok(WiFiConnectionStatus::Success) => Ok(()),
        Ok(WiFiConnectionStatus::InvalidCredential) => Err("Wrong password.".into()),
        Ok(WiFiConnectionStatus::Timeout) => Err("The network didn't answer.".into()),
        Ok(WiFiConnectionStatus::AccessRevoked) => Err("Windows blocked access to Wi-Fi.".into()),
        _ => Err("Couldn't connect.".into()),
    }
}
