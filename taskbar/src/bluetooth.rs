//! Paired Bluetooth devices for quick settings: which are connected, and connecting or
//! disconnecting audio devices (headphones, speakers). Runs on a worker thread.
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use windows::Devices::Bluetooth::{BluetoothConnectionStatus, BluetoothDevice, BluetoothLEDevice, BluetoothMajorClass};
use windows::Devices::Enumeration::DeviceInformation;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

/// Posted when the device list changed.
pub const WM_BLUETOOTH: u32 = WM_APP + 11;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Audio,
    Input,
    Phone,
    Other,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub name: String,
    pub address: u64,
    pub kind: Kind,
    pub connected: bool,
    /// We can connect/disconnect it (Bluetooth audio).
    pub can_connect: bool,
    /// A connect/disconnect is under way.
    pub busy: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BtState {
    pub loading: bool,
    pub devices: Vec<Device>,
}

enum Cmd {
    Refresh,
    Connect(u64, bool),
}

pub struct Bluetooth {
    tx: Sender<Cmd>,
    state: Arc<Mutex<BtState>>,
}

impl Bluetooth {
    pub fn start(notify: HWND) -> Self {
        let (tx, rx) = channel::<Cmd>();
        let state = Arc::new(Mutex::new(BtState::default()));
        let (st, hwnd) = (state.clone(), notify.0 as isize);
        std::thread::spawn(move || {
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let post = || unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as _)), WM_BLUETOOTH, WPARAM(0), LPARAM(0));
            };
            while let Ok(cmd) = rx.recv() {
                match cmd {
                    Cmd::Refresh => {
                        if let Ok(mut s) = st.lock() {
                            s.loading = s.devices.is_empty();
                        }
                        post();
                    }
                    Cmd::Connect(addr, on) => {
                        crate::audio::bt_audio_connect(addr, on);
                        // Give the device a moment to (dis)connect before re-reading.
                        std::thread::sleep(std::time::Duration::from_millis(2500));
                    }
                }
                let devices = paired();
                if let Ok(mut s) = st.lock() {
                    s.devices = devices;
                    s.loading = false;
                }
                post();
            }
        });
        Self { tx, state }
    }

    pub fn refresh(&self) {
        let _ = self.tx.send(Cmd::Refresh);
    }

    pub fn set_connected(&self, address: u64, on: bool) {
        if let Ok(mut s) = self.state.lock()
            && let Some(d) = s.devices.iter_mut().find(|d| d.address == address)
        {
            d.busy = true;
        }
        let _ = self.tx.send(Cmd::Connect(address, on));
    }

    pub fn snapshot(&self) -> BtState {
        self.state.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

fn kind_of(class: Option<BluetoothMajorClass>) -> Kind {
    match class {
        Some(BluetoothMajorClass::AudioVideo) => Kind::Audio,
        Some(BluetoothMajorClass::Peripheral) => Kind::Input,
        Some(BluetoothMajorClass::Phone) => Kind::Phone,
        _ => Kind::Other,
    }
}

/// Paired classic and Bluetooth LE devices, connected first.
fn paired() -> Vec<Device> {
    let audio = crate::audio::bt_audio_addresses();
    let mut out: Vec<Device> = Vec::new();
    let find = |selector: windows::core::Result<windows::core::HSTRING>| -> Vec<DeviceInformation> {
        selector
            .and_then(|s| DeviceInformation::FindAllAsyncAqsFilter(&s))
            .and_then(|op| op.join())
            .map(|c| (0..c.Size().unwrap_or(0)).filter_map(|i| c.GetAt(i).ok()).collect())
            .unwrap_or_default()
    };
    for info in find(BluetoothDevice::GetDeviceSelectorFromPairingState(true)) {
        let Ok(id) = info.Id() else { continue };
        let Ok(dev) = BluetoothDevice::FromIdAsync(&id).and_then(|op| op.join()) else { continue };
        let address = dev.BluetoothAddress().unwrap_or(0);
        let class = dev.ClassOfDevice().and_then(|c| c.MajorClass()).ok();
        let hex = crate::audio::bt_audio_address(address);
        out.push(Device {
            name: dev.Name().map(|h| h.to_string_lossy()).unwrap_or_default(),
            address,
            kind: kind_of(class),
            connected: dev.ConnectionStatus().is_ok_and(|s| s == BluetoothConnectionStatus::Connected),
            can_connect: audio.iter().any(|f| f.contains(&hex)),
            busy: false,
        });
    }
    for info in find(BluetoothLEDevice::GetDeviceSelectorFromPairingState(true)) {
        let Ok(id) = info.Id() else { continue };
        let Ok(dev) = BluetoothLEDevice::FromIdAsync(&id).and_then(|op| op.join()) else { continue };
        let address = dev.BluetoothAddress().unwrap_or(0);
        if out.iter().any(|d| d.address == address) {
            continue;
        }
        out.push(Device {
            name: dev.Name().map(|h| h.to_string_lossy()).unwrap_or_default(),
            address,
            kind: Kind::Input,
            connected: dev.ConnectionStatus().is_ok_and(|s| s == BluetoothConnectionStatus::Connected),
            can_connect: false,
            busy: false,
        });
    }
    out.retain(|d| !d.name.is_empty());
    out.sort_by(|a, b| b.connected.cmp(&a.connected).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    out
}
