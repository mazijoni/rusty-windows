//! Loads app icons (48px system image list, or the window's own icon) into WIC bitmaps.
use crate::tasks::IconSource;
use crate::util::wide;
use std::collections::HashMap;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::UI::Controls::{IImageList, ILD_TRANSPARENT};
use windows::Win32::UI::Shell::{SHFILEINFOW, SHGFI_SYSICONINDEX, SHGetFileInfoW, SHGetImageList, SHIL_EXTRALARGE};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Interface, PCWSTR};

pub struct IconLoader {
    wic: IWICImagingFactory,
    image_list: Option<IImageList>,
    cache: HashMap<IconSource, Option<IWICBitmapSource>>,
}

impl IconLoader {
    pub fn new() -> windows::core::Result<Self> {
        unsafe {
            Ok(Self {
                wic: CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?,
                image_list: SHGetImageList(SHIL_EXTRALARGE as i32).ok(),
                cache: HashMap::new(),
            })
        }
    }

    pub fn get(&mut self, src: &IconSource) -> Option<IWICBitmapSource> {
        if let Some(cached) = self.cache.get(src) {
            return cached.clone();
        }
        let bitmap = match src {
            IconSource::File(path) => self.file_icon(path).and_then(|icon| {
                let b = self.to_wic(icon);
                unsafe {
                    let _ = DestroyIcon(icon);
                }
                b
            }),
            // Window icons are owned by the window: don't destroy them.
            IconSource::Window(h) => window_icon(HWND(*h as _)).and_then(|icon| self.to_wic(icon)),
        };
        // Windows sometimes set their icon after showing; retry those later instead of caching a miss.
        if bitmap.is_some() || matches!(src, IconSource::File(_)) {
            self.cache.insert(src.clone(), bitmap.clone());
        }
        bitmap
    }

    pub fn retain(&mut self, keep: impl Fn(&IconSource) -> bool) {
        self.cache.retain(|k, _| keep(k));
    }

    fn file_icon(&self, path: &str) -> Option<HICON> {
        let list = self.image_list.as_ref()?;
        let p = wide(path);
        let mut info = SHFILEINFOW::default();
        unsafe {
            let ok = SHGetFileInfoW(
                PCWSTR(p.as_ptr()),
                FILE_FLAGS_AND_ATTRIBUTES(0),
                Some(&mut info),
                size_of::<SHFILEINFOW>() as u32,
                SHGFI_SYSICONINDEX,
            );
            if ok == 0 {
                return None;
            }
            list.GetIcon(info.iIcon, ILD_TRANSPARENT.0).ok()
        }
    }

    fn to_wic(&self, icon: HICON) -> Option<IWICBitmapSource> {
        unsafe {
            let bmp = self.wic.CreateBitmapFromHICON(icon).ok()?;
            let conv = self.wic.CreateFormatConverter().ok()?;
            conv.Initialize(&bmp, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeMedianCut)
                .ok()?;
            conv.cast().ok()
        }
    }
}

fn window_icon(h: HWND) -> Option<HICON> {
    unsafe {
        for kind in [ICON_BIG, ICON_SMALL2, ICON_SMALL] {
            let mut result = 0usize;
            let ok = SendMessageTimeoutW(
                h,
                WM_GETICON,
                WPARAM(kind as usize),
                LPARAM(0),
                SMTO_ABORTIFHUNG | SMTO_BLOCK,
                100,
                Some(&mut result),
            );
            if ok.0 != 0 && result != 0 {
                return Some(HICON(result as _));
            }
        }
        for idx in [GCLP_HICON, GCLP_HICONSM] {
            let v = GetClassLongPtrW(h, idx);
            if v != 0 {
                return Some(HICON(v as _));
            }
        }
        None
    }
}
