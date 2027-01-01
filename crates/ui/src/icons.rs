use file_index_core::ipc::SortOrder;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use tray_icon::Icon;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, SIZE, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap, ID2D1RenderTarget, D2D1_BITMAP_PROPERTIES,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP,
};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, FILE_FLAGS_AND_ATTRIBUTES,
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON,
    SHGFI_SMALLICON, SHGFI_USEFILEATTRIBUTES, SIIGBF_ICONONLY, SIIGBF_RESIZETOFIT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetIconInfo, PostMessageW, HICON, ICONINFO, WM_USER,
};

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
const ARROW_RIGHT_2X: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/arrow_right_2x.bgra"));
const ARROW_RIGHT_2X_DARK: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/arrow_right_2x_dark.bgra"));
const PALETTE_2X: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/palette_2x.bgra"));
const PALETTE_2X_DARK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/palette_2x_dark.bgra"));
const GLOBE_2X: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/globe_2x.bgra"));
const GLOBE_2X_DARK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/globe_2x_dark.bgra"));
const SHORTCUTS_2X: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/shortcuts_2x.bgra"));
const SHORTCUTS_2X_DARK: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/shortcuts_2x_dark.bgra"));
const PLUS_2X: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/plus_2x.bgra"));
const PLUS_2X_DARK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/plus_2x_dark.bgra"));
const MOON_OUTLINE_2X: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/moon_outline_2x.bgra"));
const MOON_OUTLINE_2X_DARK: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/moon_outline_2x_dark.bgra"));
const MOON_FILL_2X: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/moon_fill_2x.bgra"));
const MOON_FILL_2X_DARK: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/moon_fill_2x_dark.bgra"));
const SUN_OUTLINE_2X: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/sun_outline_2x.bgra"));
const SUN_OUTLINE_2X_DARK: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/sun_outline_2x_dark.bgra"));
const SUN_FILL_2X: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/sun_fill_2x.bgra"));
const SUN_FILL_2X_DARK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/sun_fill_2x_dark.bgra"));
const DESKTOP_OUTLINE_2X: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/desktop_outline_2x.bgra"));
const DESKTOP_OUTLINE_2X_DARK: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/desktop_outline_2x_dark.bgra"));
const DESKTOP_FILL_2X: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/desktop_fill_2x.bgra"));
const DESKTOP_FILL_2X_DARK: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/desktop_fill_2x_dark.bgra"));
const BOOKMARK_2X: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/bookmark_2x.bgra"));
const BOOKMARK_2X_DARK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/bookmark_2x_dark.bgra"));
const TRASH_2X: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/trash_2x.bgra"));
const TRASH_2X_DARK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/trash_2x_dark.bgra"));
const CHECKMARK_2X: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/checkmark_2x.bgra"));
const CHECKMARK_2X_DARK: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/checkmark_2x_dark.bgra"));
const RETURN_BACK_2X: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/return_back_2x.bgra"));
const RETURN_BACK_2X_DARK: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/return_back_2x_dark.bgra"));
const NEWS_2X: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/news_2x.bgra"));
const NEWS_2X_DARK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/news_2x_dark.bgra"));
const TRAY_32: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/tray_32.rgba"));

const MAX_CACHED_SYS_ICONS: usize = 256;
const MAX_REAL_ICONS: usize = 64;
const REAL_ICON_SIZE_PX: i32 = 32;

pub const WM_APP_ICON_READY: u32 = WM_USER + 10;

/// CPU-side premultiplied BGRA bitmap shared safely across separate Direct2D render targets.
pub struct RawBgraIcon {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// Returns `true` for executable/shortcut file types whose individual icons should be extracted
/// asynchronously instead of showing a generic extension icon.
pub fn should_fetch_real_file_icon(name: &str, is_dir: bool) -> bool {
    if is_dir {
        return false;
    }
    let Some(dot) = name.rfind('.') else {
        return false;
    };
    matches!(
        name[dot..].to_ascii_lowercase().as_str(),
        ".exe" | ".lnk" | ".url" | ".msi" | ".appref-ms"
    )
}

struct RealCacheInner {
    map: HashMap<String, Option<Arc<RawBgraIcon>>>,
    order: VecDeque<String>,
    pending: HashSet<String>,
}

/// Bounded background extractor + CPU cache for real Windows/Store app & executable icons
/// (`SIIGBF_ICONONLY` at 32×32 px). Each `ID2D1RenderTarget` uploads cached bytes into its own
/// `IconSet::real_cache`.
pub struct RealIconCache {
    inner: Arc<Mutex<RealCacheInner>>,
    tx: Sender<(String, String)>,
}

impl RealIconCache {
    pub fn new(notify_hwnd: usize) -> Self {
        let inner = Arc::new(Mutex::new(RealCacheInner {
            map: HashMap::with_capacity(MAX_REAL_ICONS),
            order: VecDeque::with_capacity(MAX_REAL_ICONS),
            pending: HashSet::new(),
        }));
        let (tx, rx) = mpsc::channel::<(String, String)>();
        let worker_inner = Arc::clone(&inner);
        let _ = std::thread::Builder::new()
            .name("real-icon-loader".to_string())
            .spawn(move || unsafe {
                let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                let did_init = hr.is_ok();
                while let Ok((key, parsing_name)) = rx.recv() {
                    let extracted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        fetch_real_icon_bgra(&parsing_name)
                    }))
                    .ok()
                    .flatten()
                    .map(Arc::new);

                    let should_notify = if let Ok(mut guard) = worker_inner.lock() {
                        guard.pending.remove(&key);
                        if !guard.map.contains_key(&key) {
                            while guard.map.len() >= MAX_REAL_ICONS {
                                if let Some(oldest) = guard.order.pop_front() {
                                    guard.map.remove(&oldest);
                                } else {
                                    guard.map.clear();
                                    break;
                                }
                            }
                            guard.order.push_back(key.clone());
                        }
                        let had_icon = extracted.is_some();
                        guard.map.insert(key, extracted);
                        had_icon
                    } else {
                        false
                    };

                    if should_notify && notify_hwnd != 0 {
                        let _ = PostMessageW(
                            HWND(notify_hwnd as *mut _),
                            WM_APP_ICON_READY,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
                if did_init {
                    CoUninitialize();
                }
            });
        Self { inner, tx }
    }

    /// Returns `Some(Some(raw))` when ready, `Some(None)` when extraction failed/unavailable
    /// (cached so broken targets aren't retried every frame), or `None` when queued in background.
    pub fn get_or_request(&self, key: &str, parsing_name: &str) -> Option<Option<Arc<RawBgraIcon>>> {
        let mut guard = self.inner.lock().ok()?;
        if let Some(entry) = guard.map.get(key) {
            return Some(entry.clone());
        }
        if !guard.pending.contains(key) && guard.pending.len() < MAX_REAL_ICONS {
            guard.pending.insert(key.to_string());
            let _ = self.tx.send((key.to_string(), parsing_name.to_string()));
        }
        None
    }
}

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
    arrow_right_light: ID2D1Bitmap,
    arrow_right_dark: ID2D1Bitmap,
    palette_light: ID2D1Bitmap,
    palette_dark: ID2D1Bitmap,
    globe_light: ID2D1Bitmap,
    globe_dark: ID2D1Bitmap,
    shortcuts_light: ID2D1Bitmap,
    shortcuts_dark: ID2D1Bitmap,
    plus_light: ID2D1Bitmap,
    plus_dark: ID2D1Bitmap,
    moon_outline_light: ID2D1Bitmap,
    moon_outline_dark: ID2D1Bitmap,
    moon_fill_light: ID2D1Bitmap,
    moon_fill_dark: ID2D1Bitmap,
    sun_outline_light: ID2D1Bitmap,
    sun_outline_dark: ID2D1Bitmap,
    sun_fill_light: ID2D1Bitmap,
    sun_fill_dark: ID2D1Bitmap,
    desktop_outline_light: ID2D1Bitmap,
    desktop_outline_dark: ID2D1Bitmap,
    desktop_fill_light: ID2D1Bitmap,
    desktop_fill_dark: ID2D1Bitmap,
    bookmark_light: ID2D1Bitmap,
    bookmark_dark: ID2D1Bitmap,
    trash_light: ID2D1Bitmap,
    trash_dark: ID2D1Bitmap,
    checkmark_light: ID2D1Bitmap,
    checkmark_dark: ID2D1Bitmap,
    return_back_light: ID2D1Bitmap,
    return_back_dark: ID2D1Bitmap,
    news_light: ID2D1Bitmap,
    news_dark: ID2D1Bitmap,
    sys_cache: HashMap<String, Option<ID2D1Bitmap>>,
    real_cache: HashMap<String, ID2D1Bitmap>,
    real_order: VecDeque<String>,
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
            arrow_right_light: upload_bitmap(target, ARROW_RIGHT_2X, 60, 60)?,
            arrow_right_dark: upload_bitmap(target, ARROW_RIGHT_2X_DARK, 60, 60)?,
            palette_light: upload_bitmap(target, PALETTE_2X, 60, 60)?,
            palette_dark: upload_bitmap(target, PALETTE_2X_DARK, 60, 60)?,
            globe_light: upload_bitmap(target, GLOBE_2X, 60, 60)?,
            globe_dark: upload_bitmap(target, GLOBE_2X_DARK, 60, 60)?,
            shortcuts_light: upload_bitmap(target, SHORTCUTS_2X, 60, 60)?,
            shortcuts_dark: upload_bitmap(target, SHORTCUTS_2X_DARK, 60, 60)?,
            plus_light: upload_bitmap(target, PLUS_2X, 60, 60)?,
            plus_dark: upload_bitmap(target, PLUS_2X_DARK, 60, 60)?,
            moon_outline_light: upload_bitmap(target, MOON_OUTLINE_2X, 60, 60)?,
            moon_outline_dark: upload_bitmap(target, MOON_OUTLINE_2X_DARK, 60, 60)?,
            moon_fill_light: upload_bitmap(target, MOON_FILL_2X, 60, 60)?,
            moon_fill_dark: upload_bitmap(target, MOON_FILL_2X_DARK, 60, 60)?,
            sun_outline_light: upload_bitmap(target, SUN_OUTLINE_2X, 60, 60)?,
            sun_outline_dark: upload_bitmap(target, SUN_OUTLINE_2X_DARK, 60, 60)?,
            sun_fill_light: upload_bitmap(target, SUN_FILL_2X, 60, 60)?,
            sun_fill_dark: upload_bitmap(target, SUN_FILL_2X_DARK, 60, 60)?,
            desktop_outline_light: upload_bitmap(target, DESKTOP_OUTLINE_2X, 60, 60)?,
            desktop_outline_dark: upload_bitmap(target, DESKTOP_OUTLINE_2X_DARK, 60, 60)?,
            desktop_fill_light: upload_bitmap(target, DESKTOP_FILL_2X, 60, 60)?,
            desktop_fill_dark: upload_bitmap(target, DESKTOP_FILL_2X_DARK, 60, 60)?,
            bookmark_light: upload_bitmap(target, BOOKMARK_2X, 60, 60)?,
            bookmark_dark: upload_bitmap(target, BOOKMARK_2X_DARK, 60, 60)?,
            trash_light: upload_bitmap(target, TRASH_2X, 60, 60)?,
            trash_dark: upload_bitmap(target, TRASH_2X_DARK, 60, 60)?,
            checkmark_light: upload_bitmap(target, CHECKMARK_2X, 60, 60)?,
            checkmark_dark: upload_bitmap(target, CHECKMARK_2X_DARK, 60, 60)?,
            return_back_light: upload_bitmap(target, RETURN_BACK_2X, 60, 60)?,
            return_back_dark: upload_bitmap(target, RETURN_BACK_2X_DARK, 60, 60)?,
            news_light: upload_bitmap(target, NEWS_2X, 60, 60)?,
            news_dark: upload_bitmap(target, NEWS_2X_DARK, 60, 60)?,
            sys_cache: HashMap::with_capacity(64),
            real_cache: HashMap::with_capacity(MAX_REAL_ICONS),
            real_order: VecDeque::with_capacity(MAX_REAL_ICONS),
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

    pub fn arrow_up(&self, dark_theme: bool) -> &ID2D1Bitmap {
        if dark_theme { &self.arrow_up_light } else { &self.arrow_up_dark }
    }

    pub fn arrow_down(&self, dark_theme: bool) -> &ID2D1Bitmap {
        if dark_theme { &self.arrow_down_light } else { &self.arrow_down_dark }
    }

    pub fn arrow_right(&self, dark_theme: bool) -> &ID2D1Bitmap {
        if dark_theme { &self.arrow_right_light } else { &self.arrow_right_dark }
    }

    pub fn palette(&self, dark_theme: bool) -> &ID2D1Bitmap {
        if dark_theme { &self.palette_light } else { &self.palette_dark }
    }

    pub fn globe(&self, dark_theme: bool) -> &ID2D1Bitmap {
        if dark_theme { &self.globe_light } else { &self.globe_dark }
    }

    pub fn shortcuts(&self, dark_theme: bool) -> &ID2D1Bitmap {
        if dark_theme { &self.shortcuts_light } else { &self.shortcuts_dark }
    }

    pub fn plus(&self, dark_theme: bool) -> &ID2D1Bitmap {
        if dark_theme { &self.plus_light } else { &self.plus_dark }
    }

    pub fn moon(&self, filled: bool, dark_theme: bool) -> &ID2D1Bitmap {
        match (filled, dark_theme) {
            (true, true) => &self.moon_fill_light,
            (true, false) => &self.moon_fill_dark,
            (false, true) => &self.moon_outline_light,
            (false, false) => &self.moon_outline_dark,
        }
    }

    pub fn sun(&self, filled: bool, dark_theme: bool) -> &ID2D1Bitmap {
        match (filled, dark_theme) {
            (true, true) => &self.sun_fill_light,
            (true, false) => &self.sun_fill_dark,
            (false, true) => &self.sun_outline_light,
            (false, false) => &self.sun_outline_dark,
        }
    }

    pub fn desktop(&self, filled: bool, dark_theme: bool) -> &ID2D1Bitmap {
        match (filled, dark_theme) {
            (true, true) => &self.desktop_fill_light,
            (true, false) => &self.desktop_fill_dark,
            (false, true) => &self.desktop_outline_light,
            (false, false) => &self.desktop_outline_dark,
        }
    }

    pub fn bookmark(&self, dark_theme: bool) -> &ID2D1Bitmap {
        if dark_theme { &self.bookmark_light } else { &self.bookmark_dark }
    }

    pub fn trash(&self, dark_theme: bool) -> &ID2D1Bitmap {
        if dark_theme { &self.trash_light } else { &self.trash_dark }
    }

    pub fn checkmark(&self, dark_theme: bool) -> &ID2D1Bitmap {
        if dark_theme { &self.checkmark_light } else { &self.checkmark_dark }
    }

    pub fn return_back(&self, dark_theme: bool) -> &ID2D1Bitmap {
        if dark_theme { &self.return_back_light } else { &self.return_back_dark }
    }

    pub fn news(&self, dark_theme: bool) -> &ID2D1Bitmap {
        if dark_theme { &self.news_light } else { &self.news_dark }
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

    /// Uploads a cached real app/executable icon onto `target` (never blocks on disk I/O).
    /// Returns `None` while still loading or if extraction failed so callers can fall back to
    /// `get_system_icon`.
    pub fn get_real_icon(
        &mut self,
        target: &ID2D1RenderTarget,
        cache: &RealIconCache,
        key: &str,
        parsing_name: &str,
    ) -> Option<ID2D1Bitmap> {
        if let Some(bmp) = self.real_cache.get(key) {
            return Some(bmp.clone());
        }
        let raw = cache.get_or_request(key, parsing_name)??;
        let bmp = upload_bitmap(target, &raw.bgra, raw.width, raw.height).ok()?;
        while self.real_cache.len() >= MAX_REAL_ICONS {
            if let Some(oldest) = self.real_order.pop_front() {
                self.real_cache.remove(&oldest);
            } else {
                self.real_cache.clear();
                break;
            }
        }
        self.real_order.push_back(key.to_string());
        self.real_cache.insert(key.to_string(), bmp.clone());
        Some(bmp)
    }
}

fn fetch_real_icon_bgra(parsing_name: &str) -> Option<RawBgraIcon> {
    if parsing_name.is_empty() {
        return None;
    }
    let wide: Vec<u16> = OsStr::new(parsing_name)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).ok()?;
        let hbmp = factory
            .GetImage(
                SIZE {
                    cx: REAL_ICON_SIZE_PX,
                    cy: REAL_ICON_SIZE_PX,
                },
                SIIGBF_ICONONLY | SIIGBF_RESIZETOFIT,
            )
            .ok()?;
        let raw = hbitmap_to_raw_bgra(hbmp);
        let _ = DeleteObject(hbmp);
        raw
    }
}

fn hbitmap_to_raw_bgra(hbmp: HBITMAP) -> Option<RawBgraIcon> {
    unsafe {
        let mut bm = BITMAP::default();
        let got = GetObjectW(
            hbmp,
            std::mem::size_of::<BITMAP>() as i32,
            Some(&mut bm as *mut _ as *mut _),
        );
        if got == 0 || bm.bmWidth <= 0 || bm.bmHeight <= 0 {
            return None;
        }
        let w = bm.bmWidth as u32;
        let h = bm.bmHeight as u32;
        if w > 256 || h > 256 {
            return None;
        }

        let hdc = CreateCompatibleDC(None);
        if hdc.0.is_null() {
            return None;
        }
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
            hbmp,
            0,
            h,
            Some(pixels.as_mut_ptr() as *mut _),
            &mut bmi,
            DIB_RGB_COLORS,
        );
        let _ = DeleteDC(hdc);
        if lines <= 0 {
            return None;
        }

        let has_alpha = pixels.as_chunks::<4>().0.iter().any(|p| p[3] != 0);
        if !has_alpha {
            let has_rgb = pixels
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[0] != 0 || p[1] != 0 || p[2] != 0);
            if !has_rgb {
                return None;
            }
            for px in pixels.as_chunks_mut::<4>().0 {
                if px[0] != 0 || px[1] != 0 || px[2] != 0 {
                    px[3] = 255;
                }
            }
        } else {
            // Only premultiply when straight-alpha pixels (RGB > A) are present, avoiding dark halos
            // on icons already premultiplied by the Shell while keeping Direct2D strictly valid.
            let needs_premul = pixels
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[0] > p[3] || p[1] > p[3] || p[2] > p[3]);
            if needs_premul {
                for px in pixels.as_chunks_mut::<4>().0 {
                    let a = px[3] as u16;
                    px[0] = ((px[0] as u16 * a) / 255) as u8;
                    px[1] = ((px[1] as u16 * a) / 255) as u8;
                    px[2] = ((px[2] as u16 * a) / 255) as u8;
                }
            }
        }

        Some(RawBgraIcon {
            width: w,
            height: h,
            bgra: pixels,
        })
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

#[cfg(test)]
mod tests {
    use super::should_fetch_real_file_icon;

    #[test]
    fn real_icon_extension_filter() {
        assert!(should_fetch_real_file_icon("Spotify.exe", false));
        assert!(should_fetch_real_file_icon("VALORANT.LNK", false));
        assert!(should_fetch_real_file_icon("Game.url", false));
        assert!(should_fetch_real_file_icon("setup.msi", false));
        assert!(should_fetch_real_file_icon("tool.appref-ms", false));
        assert!(!should_fetch_real_file_icon("Spotify.exe", true));
        assert!(!should_fetch_real_file_icon("image.png", false));
        assert!(!should_fetch_real_file_icon("readme", false));
        assert!(!should_fetch_real_file_icon("exe", false));
    }
}
