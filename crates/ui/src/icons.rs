use file_index_core::ipc::SortOrder;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use tray_icon::Icon;
use windows::core::PCWSTR;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap, ID2D1RenderTarget, D2D1_BITMAP_PROPERTIES,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, FILE_FLAGS_AND_ATTRIBUTES,
};
use windows::Win32::UI::Shell::{
    SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_SMALLICON, SHGFI_USEFILEATTRIBUTES,
};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};

const CLOSE_2X: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/close_2x.bgra"));
const SEARCH_2X: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/search_2x.bgra"));
const MORE_2X: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/more_2x.bgra"));
const CLOSE_2X_DARK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/close_2x_dark.bgra"));
const SEARCH_2X_DARK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/search_2x_dark.bgra"));
const MORE_2X_DARK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/more_2x_dark.bgra"));
const ARROW_UP_2X: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/arrow_up_2x.bgra"));
const ARROW_DOWN_2X: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/arrow_down_2x.bgra"));
const ARROW_UP_2X_DARK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/arrow_up_2x_dark.bgra"));
const ARROW_DOWN_2X_DARK: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/arrow_down_2x_dark.bgra"));
const TRAY_32: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/tray_32.rgba"));

const MAX_CACHED_SYS_ICONS: usize = 256;

pub struct IconSet {
    close_light: ID2D1Bitmap,
    search_light: ID2D1Bitmap,
    more_light: ID2D1Bitmap,
    close_dark: ID2D1Bitmap,
    search_dark: ID2D1Bitmap,
    more_dark: ID2D1Bitmap,
    arrow_up_light: ID2D1Bitmap,
    arrow_down_light: ID2D1Bitmap,
    arrow_up_dark: ID2D1Bitmap,
    arrow_down_dark: ID2D1Bitmap,
    sys_cache: HashMap<String, Option<ID2D1Bitmap>>,
}

fn upload_bitmap(
    target: &ID2D1RenderTarget,
    bgra: &[u8],
    width: u32,
    height: u32,
) -> windows::core::Result<ID2D1Bitmap> {
    let props = D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
    };
    unsafe {
        target.CreateBitmap(
            D2D_SIZE_U { width, height },
            Some(bgra.as_ptr() as *const _),
            width * 4,
            &props,
        )
    }
}

impl IconSet {
    pub fn load(target: &ID2D1RenderTarget) -> windows::core::Result<Self> {
        Ok(Self {
            close_light: upload_bitmap(target, CLOSE_2X, 60, 60)?,
            search_light: upload_bitmap(target, SEARCH_2X, 60, 60)?,
            more_light: upload_bitmap(target, MORE_2X, 60, 60)?,
            close_dark: upload_bitmap(target, CLOSE_2X_DARK, 60, 60)?,
            search_dark: upload_bitmap(target, SEARCH_2X_DARK, 60, 60)?,
            more_dark: upload_bitmap(target, MORE_2X_DARK, 60, 60)?,
            arrow_up_light: upload_bitmap(target, ARROW_UP_2X, 60, 60)?,
            arrow_down_light: upload_bitmap(target, ARROW_DOWN_2X, 60, 60)?,
            arrow_up_dark: upload_bitmap(target, ARROW_UP_2X_DARK, 60, 60)?,
            arrow_down_dark: upload_bitmap(target, ARROW_DOWN_2X_DARK, 60, 60)?,
            sys_cache: HashMap::with_capacity(64),
        })
    }

    pub fn close(&self, dark_theme: bool) -> &ID2D1Bitmap {
        if dark_theme { &self.close_light } else { &self.close_dark }
    }

    pub fn search(&self, dark_theme: bool) -> &ID2D1Bitmap {
        if dark_theme { &self.search_light } else { &self.search_dark }
    }

    pub fn more(&self, dark_theme: bool) -> &ID2D1Bitmap {
        if dark_theme { &self.more_light } else { &self.more_dark }
    }

    pub fn sort_arrow(&self, order: SortOrder, dark_theme: bool) -> &ID2D1Bitmap {
        match (order, dark_theme) {
            (SortOrder::Asc, true) => &self.arrow_up_light,
            (SortOrder::Asc, false) => &self.arrow_up_dark,
            (SortOrder::Desc, true) => &self.arrow_down_light,
            (SortOrder::Desc, false) => &self.arrow_down_dark,
        }
    }

    /// Returns the native OS shell icon for a file/folder, cached by extension
    /// using `SHGFI_USEFILEATTRIBUTES` (zero disk I/O, ~1 KB per unique extension).
    pub fn get_system_icon(
        &mut self,
        target: &ID2D1RenderTarget,
        name: &str,
        is_dir: bool,
    ) -> Option<ID2D1Bitmap> {
        let key = if is_dir {
            "<dir>".to_string()
        } else if let Some(dot) = name.rfind('.') {
            let ext = &name[dot..];
            if ext.len() <= 16 {
                ext.to_ascii_lowercase()
            } else {
                "<file>".to_string()
            }
        } else {
            "<file>".to_string()
        };

        if let Some(entry) = self.sys_cache.get(&key) {
            return entry.clone();
        }
        if self.sys_cache.len() >= MAX_CACHED_SYS_ICONS {
            self.sys_cache.clear();
        }

        let bmp = fetch_shell_icon_bitmap(target, &key, is_dir);
        self.sys_cache.insert(key, bmp.clone());
        bmp
    }
}

fn fetch_shell_icon_bitmap(
    target: &ID2D1RenderTarget,
    key: &str,
    is_dir: bool,
) -> Option<ID2D1Bitmap> {
    let query_name = if is_dir {
        "folder".to_string()
    } else if key == "<file>" {
        "file".to_string()
    } else {
        format!("file{key}")
    };
    let wide: Vec<u16> = OsStr::new(&query_name)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let attrs: FILE_FLAGS_AND_ATTRIBUTES = if is_dir {
        FILE_ATTRIBUTE_DIRECTORY
    } else {
        FILE_ATTRIBUTE_NORMAL
    };
    let mut shfi = SHFILEINFOW::default();
    let ok = unsafe {
        SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            attrs,
            Some(&mut shfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_SMALLICON | SHGFI_USEFILEATTRIBUTES,
        )
    };
    if ok == 0 || shfi.hIcon.0.is_null() {
        return None;
    }
    let bmp = hicon_to_d2d_bitmap(target, shfi.hIcon);
    unsafe {
        let _ = DestroyIcon(shfi.hIcon);
    }
    bmp
}

fn hicon_to_d2d_bitmap(target: &ID2D1RenderTarget, hicon: HICON) -> Option<ID2D1Bitmap> {
    unsafe {
        let mut info = ICONINFO::default();
        GetIconInfo(hicon, &mut info).ok()?;

        let mut bm = BITMAP::default();
        let got = GetObjectW(
            info.hbmColor,
            std::mem::size_of::<BITMAP>() as i32,
            Some(&mut bm as *mut _ as *mut _),
        );
        if got == 0 || bm.bmWidth <= 0 || bm.bmHeight <= 0 {
            let _ = DeleteObject(info.hbmColor);
            let _ = DeleteObject(info.hbmMask);
            return None;
        }
        let w = bm.bmWidth as u32;
        let h = bm.bmHeight as u32;

        let hdc = CreateCompatibleDC(None);
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32), // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut pixels = vec![0u8; (w * h * 4) as usize];
        let lines = GetDIBits(
            hdc,
            info.hbmColor,
            0,
            h,
            Some(pixels.as_mut_ptr() as *mut _),
            &mut bmi,
            DIB_RGB_COLORS,
        );

        let has_alpha = pixels.as_chunks::<4>().0.iter().any(|p| p[3] != 0);
        if lines > 0 && !has_alpha {
            // Legacy icon without alpha channel: derive alpha from hbmMask
            let mut mask_pixels = vec![0u8; (w * h * 4) as usize];
            let m_lines = GetDIBits(
                hdc,
                info.hbmMask,
                0,
                h,
                Some(mask_pixels.as_mut_ptr() as *mut _),
                &mut bmi,
                DIB_RGB_COLORS,
            );
            if m_lines > 0 {
                for (px, mpx) in pixels
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(mask_pixels.as_chunks::<4>().0.iter())
                {
                    px[3] = if mpx[0] == 0 { 255 } else { 0 };
                }
            } else {
                for px in pixels.as_chunks_mut::<4>().0 {
                    px[3] = 255;
                }
            }
        }

        // Premultiply RGB by alpha for Direct2D `D2D1_ALPHA_MODE_PREMULTIPLIED`
        for px in pixels.as_chunks_mut::<4>().0 {
            let a = px[3] as u16;
            px[0] = ((px[0] as u16 * a) / 255) as u8;
            px[1] = ((px[1] as u16 * a) / 255) as u8;
            px[2] = ((px[2] as u16 * a) / 255) as u8;
        }

        let _ = DeleteDC(hdc);
        let _ = DeleteObject(info.hbmColor);
        let _ = DeleteObject(info.hbmMask);

        if lines <= 0 {
            return None;
        }
        upload_bitmap(target, &pixels, w, h).ok()
    }
}

pub fn load_tray_icon() -> Result<Icon, tray_icon::BadIcon> {
    Icon::from_rgba(TRAY_32.to_vec(), 32, 32)
}
