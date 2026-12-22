//! Sound beyond the master volume: output devices (and switching the default),
//! per-app volume, the microphone, and connecting Bluetooth headphones/speakers.
use crate::util::from_wide;
use std::collections::HashMap;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioMeterInformation};
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::KernelStreaming::{IKsControl, KSIDENTIFIER, KSIDENTIFIER_0, KSIDENTIFIER_0_0, KSPROPERTY_TYPE_GET};
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{CLSCTX_ALL, CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, STGM_READ};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows::core::{GUID, HRESULT, Interface, PCWSTR, PWSTR};

fn enumerator() -> Option<IMMDeviceEnumerator> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER) }.ok()
}

fn take_pwstr(p: PWSTR) -> String {
    unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as _));
        s
    }
}

fn friendly_name(device: &IMMDevice) -> String {
    unsafe {
        device
            .OpenPropertyStore(STGM_READ)
            .and_then(|props| props.GetValue(&PKEY_Device_FriendlyName))
            .and_then(|v| PropVariantToStringAlloc(&v))
            .map(take_pwstr)
            .unwrap_or_default()
    }
}

// ---------------- output devices ----------------

#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    pub id: String,
    pub name: String,
    pub default: bool,
}

/// Active playback devices, the default one marked.
pub fn outputs() -> Vec<Output> {
    let Some(e) = enumerator() else { return Vec::new() };
    unsafe {
        let default = e.GetDefaultAudioEndpoint(eRender, eConsole).and_then(|d| d.GetId()).map(take_pwstr).unwrap_or_default();
        let Ok(list) = e.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else { return Vec::new() };
        let n = list.GetCount().unwrap_or(0);
        (0..n)
            .filter_map(|i| {
                let d = list.Item(i).ok()?;
                let id = take_pwstr(d.GetId().ok()?);
                Some(Output { default: id == default, name: friendly_name(&d), id })
            })
            .collect()
    }
}

// Windows has no public API to change the default device; every audio switcher
// (EarTrumpet, SoundSwitch...) uses this long-stable undocumented interface.
#[allow(non_snake_case)]
mod policy {
    use windows::Win32::Media::Audio::ERole;
    use windows::core::{HRESULT, IUnknown, PCWSTR, interface};

    #[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
    pub unsafe trait IPolicyConfig: IUnknown {
        fn GetMixFormat(&self, id: PCWSTR, format: *mut *mut core::ffi::c_void) -> HRESULT;
        fn GetDeviceFormat(&self, id: PCWSTR, default: i32, format: *mut *mut core::ffi::c_void) -> HRESULT;
        fn ResetDeviceFormat(&self, id: PCWSTR) -> HRESULT;
        fn SetDeviceFormat(&self, id: PCWSTR, endpoint: *mut core::ffi::c_void, mix: *mut core::ffi::c_void) -> HRESULT;
        fn GetProcessingPeriod(&self, id: PCWSTR, default: i32, a: *mut i64, b: *mut i64) -> HRESULT;
        fn SetProcessingPeriod(&self, id: PCWSTR, period: *mut i64) -> HRESULT;
        fn GetShareMode(&self, id: PCWSTR, mode: *mut core::ffi::c_void) -> HRESULT;
        fn SetShareMode(&self, id: PCWSTR, mode: *mut core::ffi::c_void) -> HRESULT;
        fn GetPropertyValue(&self, id: PCWSTR, key: *const core::ffi::c_void, value: *mut core::ffi::c_void) -> HRESULT;
        fn SetPropertyValue(&self, id: PCWSTR, key: *const core::ffi::c_void, value: *mut core::ffi::c_void) -> HRESULT;
        fn SetDefaultEndpoint(&self, id: PCWSTR, role: ERole) -> HRESULT;
        fn SetEndpointVisibility(&self, id: PCWSTR, visible: i32) -> HRESULT;
    }

    pub fn set_default(pc: &IPolicyConfig, id: PCWSTR, role: ERole) -> HRESULT {
        unsafe { pc.SetDefaultEndpoint(id, role) }
    }
}
use policy::IPolicyConfig;

const CLSID_POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

/// Make `id` the default playback device (for all roles, like the Windows picker).
pub fn set_default_output(id: &str) -> bool {
    unsafe {
        let Ok(pc) = CoCreateInstance::<_, IPolicyConfig>(&CLSID_POLICY_CONFIG, None, CLSCTX_ALL) else { return false };
        let w = crate::util::wide(id);
        [eConsole, eMultimedia, eCommunications].iter().all(|&role| policy::set_default(&pc, PCWSTR(w.as_ptr()), role).is_ok())
    }
}

// ---------------- microphone ----------------

fn mic_endpoint() -> Option<IAudioEndpointVolume> {
    let e = enumerator()?;
    unsafe { e.GetDefaultAudioEndpoint(eCapture, eConsole).ok()?.Activate(CLSCTX_ALL, None).ok() }
}

/// None = no microphone.
pub fn mic_muted() -> Option<bool> {
    unsafe { mic_endpoint()?.GetMute().ok().map(|b| b.as_bool()) }
}

pub fn set_mic_muted(muted: bool) {
    if let Some(ep) = mic_endpoint() {
        unsafe {
            let _ = ep.SetMute(muted, std::ptr::null());
        }
    }
}

// ---------------- per-app volume ----------------

#[derive(Clone, Debug, PartialEq)]
pub struct AppAudio {
    /// Lower-case exe path: what the dock groups apps by.
    pub exe: String,
    pub name: String,
    pub volume: f32,
    pub muted: bool,
    /// Making sound right now.
    pub playing: bool,
}

fn process_path(pid: u32) -> Option<String> {
    unsafe {
        let proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(proc, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = windows::Win32::Foundation::CloseHandle(proc);
        ok.ok()?;
        Some(from_wide(&buf[..len as usize]))
    }
}

/// Run `f` on each app's audio sessions on the default output (an app may have several,
/// e.g. a browser's tabs). Sessions of the same exe are grouped.
fn with_sessions(mut f: impl FnMut(&str, &IAudioSessionControl2)) {
    let Some(e) = enumerator() else { return };
    unsafe {
        let Ok(device) = e.GetDefaultAudioEndpoint(eRender, eConsole) else { return };
        let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { return };
        let Ok(sessions) = manager.GetSessionEnumerator() else { return };
        let mut paths: HashMap<u32, Option<String>> = HashMap::new();
        for i in 0..sessions.GetCount().unwrap_or(0) {
            let Ok(ctl) = sessions.GetSession(i) else { continue };
            let Ok(ctl2) = ctl.cast::<IAudioSessionControl2>() else { continue };
            if ctl2.IsSystemSoundsSession() == HRESULT(0) {
                continue; // S_OK means "yes, system sounds"
            }
            if ctl2.GetState().is_ok_and(|s| s == AudioSessionStateExpired) {
                continue;
            }
            let Ok(pid) = ctl2.GetProcessId() else { continue };
            let Some(path) = paths.entry(pid).or_insert_with(|| process_path(pid)).clone() else { continue };
            f(&path.to_lowercase(), &ctl2);
        }
    }
}

/// Apps with audio sessions, one entry per exe.
pub fn apps() -> Vec<AppAudio> {
    let mut out: Vec<AppAudio> = Vec::new();
    with_sessions(|exe, ctl| unsafe {
        let Ok(vol) = ctl.cast::<ISimpleAudioVolume>() else { return };
        let volume = vol.GetMasterVolume().unwrap_or(1.0);
        let muted = vol.GetMute().map(|b| b.as_bool()).unwrap_or(false);
        let peak = ctl.cast::<IAudioMeterInformation>().and_then(|m| m.GetPeakValue()).unwrap_or(0.0);
        match out.iter_mut().find(|a| a.exe == exe) {
            Some(a) => {
                a.playing |= peak > 0.0005;
                a.volume = a.volume.max(volume);
                a.muted &= muted;
            }
            None => out.push(AppAudio {
                exe: exe.to_string(),
                name: crate::tasks::app_name(exe),
                volume,
                muted,
                playing: peak > 0.0005,
            }),
        }
    });
    out
}

pub fn set_app_volume(exe: &str, v: f32) {
    let v = v.clamp(0.0, 1.0);
    with_sessions(|e, ctl| unsafe {
        if e == exe
            && let Ok(vol) = ctl.cast::<ISimpleAudioVolume>()
        {
            let _ = vol.SetMasterVolume(v, std::ptr::null());
            if v > 0.0 {
                let _ = vol.SetMute(false, std::ptr::null());
            }
        }
    });
}

pub fn set_app_muted(exe: &str, muted: bool) {
    with_sessions(|e, ctl| unsafe {
        if e == exe
            && let Ok(vol) = ctl.cast::<ISimpleAudioVolume>()
        {
            let _ = vol.SetMute(muted, std::ptr::null());
        }
    });
}

// ---------------- Bluetooth audio ----------------

/// KSPROPSETID_BtAudio: ask a Bluetooth audio device's driver to (re)connect or disconnect.
/// The approach Windows' own Bluetooth audio panel uses, via the endpoint's kernel filter.
const KSPROPSETID_BT_AUDIO: GUID = GUID::from_u128(0x7fa06c40_b8f6_4c7e_8556_e8c33a12e54d);
const KSPROPERTY_ONESHOT_RECONNECT: u32 = 0;
const KSPROPERTY_ONESHOT_DISCONNECT: u32 = 1;

/// The kernel-streaming filters of every Bluetooth audio endpoint (connected or not),
/// with the filter's device id (which contains the device's Bluetooth address).
fn bt_filters() -> Vec<(String, IKsControl)> {
    let Some(e) = enumerator() else { return Vec::new() };
    let mut out = Vec::new();
    unsafe {
        for flow in [eRender, eCapture] {
            let Ok(list) = e.EnumAudioEndpoints(flow, DEVICE_STATE(DEVICE_STATEMASK_ALL)) else { continue };
            for i in 0..list.GetCount().unwrap_or(0) {
                let found = (|| -> Option<(String, IKsControl)> {
                    let ep = list.Item(i).ok()?;
                    let topo = ep.Activate::<IDeviceTopology>(CLSCTX_ALL, None).ok()?;
                    let part: IPart = topo.GetConnector(0).ok()?.GetConnectedTo().ok()?.cast().ok()?;
                    let filter_id = take_pwstr(part.GetTopologyObject().ok()?.GetDeviceId().ok()?);
                    if !filter_id.to_lowercase().contains("bthenum") && !filter_id.to_lowercase().contains("bthhfenum") {
                        return None;
                    }
                    let w = crate::util::wide(&filter_id);
                    let filter = e.GetDevice(PCWSTR(w.as_ptr())).ok()?;
                    let ks = filter.Activate::<IKsControl>(CLSCTX_ALL, None).ok()?;
                    Some((filter_id.to_lowercase(), ks))
                })();
                out.extend(found);
            }
        }
    }
    out
}

/// Whether a Bluetooth device (by address) has audio we can connect.
pub fn bt_audio_address(address: u64) -> String {
    format!("{address:012x}")
}

/// Connect (or disconnect) a Bluetooth audio device. Returns false if it has no audio endpoint.
pub fn bt_audio_connect(address: u64, connect: bool) -> bool {
    let addr = bt_audio_address(address);
    let mut done = false;
    for (id, ks) in bt_filters() {
        if !id.contains(&addr) {
            continue;
        }
        let prop = KSIDENTIFIER {
            Anonymous: KSIDENTIFIER_0 {
                Anonymous: KSIDENTIFIER_0_0 {
                    Set: KSPROPSETID_BT_AUDIO,
                    Id: if connect { KSPROPERTY_ONESHOT_RECONNECT } else { KSPROPERTY_ONESHOT_DISCONNECT },
                    Flags: KSPROPERTY_TYPE_GET,
                },
            },
        };
        let mut returned = 0u32;
        unsafe {
            if ks.KsProperty(&prop, size_of::<KSIDENTIFIER>() as u32, std::ptr::null_mut(), 0, &mut returned).is_ok() {
                done = true;
            }
        }
    }
    done
}

/// Addresses (12 hex digits) of Bluetooth devices that have audio endpoints.
pub fn bt_audio_addresses() -> Vec<String> {
    bt_filters().into_iter().map(|(id, _)| id).collect()
}
