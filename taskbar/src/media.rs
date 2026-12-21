//! What's playing (Spotify, browsers, anything that reports to Windows' media controls),
//! with play/pause and skip. A worker thread owns the WinRT session manager; it tells
//! the dock when something changed and the dock reads the latest snapshot.
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session, GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as PlaybackStatus,
};
use windows::Storage::Streams::DataReader;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

/// Posted to the dock when what's playing changed.
pub const WM_MEDIA_CHANGED: u32 = WM_APP + 9;

#[derive(Clone, Default)]
pub struct MediaInfo {
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub can_prev: bool,
    pub can_next: bool,
    /// Encoded album art (PNG/JPEG), and a key that changes with it.
    pub art: Option<Arc<Vec<u8>>>,
    pub art_key: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaCmd {
    Refresh,
    PlayPause,
    Next,
    Prev,
}

pub struct Media {
    tx: Sender<MediaCmd>,
    state: Arc<Mutex<Option<MediaInfo>>>,
}

impl Media {
    pub fn start(notify: HWND) -> Self {
        let (tx, rx) = channel::<MediaCmd>();
        let state: Arc<Mutex<Option<MediaInfo>>> = Arc::new(Mutex::new(None));
        let (tx2, state2, hwnd) = (tx.clone(), state.clone(), notify.0 as isize);
        std::thread::spawn(move || {
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let Ok(manager) = Manager::RequestAsync().and_then(|op| op.join()) else { return };
            let refresh = {
                let tx = tx2.clone();
                move || {
                    let _ = tx.send(MediaCmd::Refresh);
                }
            };
            let r = refresh.clone();
            let _ = manager.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
                r();
                Ok(())
            }));
            let r = refresh.clone();
            let _ = manager.SessionsChanged(&TypedEventHandler::new(move |_, _| {
                r();
                Ok(())
            }));
            let mut watched: Option<(Session, i64, i64)> = None;
            let mut last_art: (String, Option<Arc<Vec<u8>>>) = (String::new(), None);
            let _ = tx2.send(MediaCmd::Refresh);
            while let Ok(cmd) = rx.recv() {
                let session = manager.GetCurrentSession().ok();
                if let Some(s) = &session {
                    let act = match cmd {
                        MediaCmd::PlayPause => s.TryTogglePlayPauseAsync().ok(),
                        MediaCmd::Next => s.TrySkipNextAsync().ok(),
                        MediaCmd::Prev => s.TrySkipPreviousAsync().ok(),
                        MediaCmd::Refresh => None,
                    };
                    if let Some(op) = act {
                        let _ = op.join();
                    }
                }
                // Follow the current session's own change events.
                let same = match (&watched, &session) {
                    (Some((w, _, _)), Some(s)) => w == s,
                    (None, None) => true,
                    _ => false,
                };
                if !same {
                    if let Some((w, a, b)) = watched.take() {
                        let _ = w.RemoveMediaPropertiesChanged(a);
                        let _ = w.RemovePlaybackInfoChanged(b);
                    }
                    if let Some(s) = &session {
                        let (r1, r2) = (refresh.clone(), refresh.clone());
                        let a = s.MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
                            r1();
                            Ok(())
                        }));
                        let b = s.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
                            r2();
                            Ok(())
                        }));
                        if let (Ok(a), Ok(b)) = (a, b) {
                            watched = Some((s.clone(), a, b));
                        }
                    }
                }
                // Drain a burst of change events into one read.
                while rx.try_recv().is_ok() {}
                let info = session.as_ref().and_then(|s| read(s, &mut last_art));
                if let Ok(mut g) = state2.lock() {
                    *g = info;
                }
                unsafe {
                    let _ = PostMessageW(Some(HWND(hwnd as _)), WM_MEDIA_CHANGED, WPARAM(0), LPARAM(0));
                }
            }
        });
        Self { tx, state }
    }

    pub fn info(&self) -> Option<MediaInfo> {
        self.state.lock().ok().and_then(|g| g.clone())
    }

    pub fn send(&self, cmd: MediaCmd) {
        let _ = self.tx.send(cmd);
    }
}

fn read(s: &Session, last_art: &mut (String, Option<Arc<Vec<u8>>>)) -> Option<MediaInfo> {
    let props = s.TryGetMediaPropertiesAsync().ok()?.join().ok()?;
    let title = props.Title().map(|h| h.to_string_lossy()).unwrap_or_default();
    let artist = props.Artist().map(|h| h.to_string_lossy()).unwrap_or_default();
    if title.is_empty() {
        return None;
    }
    let playback = s.GetPlaybackInfo().ok();
    let playing = playback.as_ref().and_then(|p| p.PlaybackStatus().ok()) == Some(PlaybackStatus::Playing);
    let controls = playback.as_ref().and_then(|p| p.Controls().ok());
    let can_prev = controls.as_ref().and_then(|c| c.IsPreviousEnabled().ok()).unwrap_or(true);
    let can_next = controls.as_ref().and_then(|c| c.IsNextEnabled().ok()).unwrap_or(true);
    let art_key = format!("{title}\u{1}{artist}");
    if last_art.0 != art_key {
        let bytes = (|| {
            let stream = props.Thumbnail().ok()?.OpenReadAsync().ok()?.join().ok()?;
            let size = stream.Size().ok()? as u32;
            if size == 0 || size > 8 << 20 {
                return None;
            }
            let reader = DataReader::CreateDataReader(&stream).ok()?;
            reader.LoadAsync(size).ok()?.join().ok()?;
            let mut buf = vec![0u8; size as usize];
            reader.ReadBytes(&mut buf).ok()?;
            Some(Arc::new(buf))
        })();
        *last_art = (art_key.clone(), bytes);
    }
    Some(MediaInfo { title, artist, playing, can_prev, can_next, art: last_art.1.clone(), art_key })
}

/// Decode album art into a bitmap the canvas can draw.
pub fn decode_art(bytes: &[u8]) -> Option<IWICBitmapSource> {
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let stream = wic.CreateStream().ok()?;
        stream.InitializeFromMemory(bytes).ok()?;
        let decoder = wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand).ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        // Album art is shown at ~50 DIPs: keep at most 128 px.
        let (mut w, mut h) = (0u32, 0u32);
        frame.GetSize(&mut w, &mut h).ok()?;
        let k = (128.0 / w.max(h).max(1) as f32).min(1.0);
        let scaler = wic.CreateBitmapScaler().ok()?;
        scaler
            .Initialize(&frame, ((w as f32 * k) as u32).max(1), ((h as f32 * k) as u32).max(1), WICBitmapInterpolationModeHighQualityCubic)
            .ok()?;
        let conv = wic.CreateFormatConverter().ok()?;
        conv.Initialize(&scaler, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom).ok()?;
        // Copy the pixels so the bitmap doesn't depend on `bytes` staying alive.
        let bmp = wic.CreateBitmapFromSource(&conv, WICBitmapCacheOnLoad).ok()?;
        Some(bmp.into())
    }
}
