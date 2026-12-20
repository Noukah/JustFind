use std::collections::HashMap;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, SYSTEMTIME, WPARAM};
use windows::Win32::Storage::FileSystem::{
    GetFileAttributesExW, GetFileExInfoStandard, FILE_ATTRIBUTE_DIRECTORY,
    WIN32_FILE_ATTRIBUTE_DATA,
};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_USER};

pub const WM_METADATA_READY: u32 = WM_USER + 2;

#[derive(Clone, Debug)]
pub struct FileMeta {
    pub modified: String,
    pub modified_unix: Option<i64>,
    pub created: String,
    pub size_bytes: Option<u64>,
    pub attrs: u32,
}

impl Default for FileMeta {
    fn default() -> Self {
        Self {
            modified: "—".to_string(),
            modified_unix: None,
            created: "—".to_string(),
            size_bytes: None,
            attrs: 0,
        }
    }
}

pub fn format_attributes(attrs: u32, is_es: bool) -> String {
    let mut parts = Vec::new();
    if (attrs & 0x01) != 0 {
        parts.push(if is_es { "Solo lectura" } else { "Read-only" });
    }
    if (attrs & 0x02) != 0 {
        parts.push(if is_es { "Oculto" } else { "Hidden" });
    }
    if (attrs & 0x04) != 0 {
        parts.push(if is_es { "Sistema" } else { "System" });
    }
    parts.join(", ")
}

pub fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

enum MetaRequest {
    /// Atomically replace the active batch with these visible paths (~50-64 rows, ~10 KB RAM).
    ReplaceBatch(Vec<String>),
    /// Fetch one selected path immediately without evicting the active batch.
    Single(String),
}

/// Holds metadata ONLY for the currently visible batch (~50-64 rows, ~10 KB RAM),
/// keyed by full path so it is immune to `index_gen` bumps and swaps atomically without flicker.
pub struct MetadataCache {
    cache: Arc<Mutex<HashMap<String, FileMeta>>>,
    tx: Sender<MetaRequest>,
}

impl MetadataCache {
    pub fn new(hwnd_raw: usize) -> Self {
        let cache = Arc::new(Mutex::new(HashMap::with_capacity(64)));
        let (tx, rx) = mpsc::channel::<MetaRequest>();
        let cache_bg = Arc::clone(&cache);

        std::thread::spawn(move || {
            while let Ok(mut req) = rx.recv() {
                // Coalesce bursty scroll batches to the newest one, keeping any Single request
                let mut pending_single: Option<String> = None;
                while let Ok(newer) = rx.try_recv() {
                    match newer {
                        MetaRequest::ReplaceBatch(_) => req = newer,
                        MetaRequest::Single(p) => pending_single = Some(p),
                    }
                }

                let mut updated = false;
                match req {
                    MetaRequest::ReplaceBatch(paths) => {
                        let prev_snapshot: HashMap<String, FileMeta> = {
                            let guard = cache_bg.lock().unwrap();
                            guard.clone()
                        };
                        let mut next_map = HashMap::with_capacity(paths.len());
                        for path in paths {
                            if let Some(existing) = prev_snapshot.get(&path) {
                                next_map.insert(path, existing.clone());
                            } else {
                                let meta = query_file_meta(&path).unwrap_or_default();
                                next_map.insert(path, meta);
                                updated = true;
                            }
                        }
                        // Atomic swap: never clears to `—` before the new batch is ready,
                        // and strictly evicts scrolled-away rows to keep RAM at ~10 KB.
                        *cache_bg.lock().unwrap() = next_map;
                    }
                    MetaRequest::Single(path) => {
                        let already = cache_bg.lock().unwrap().contains_key(&path);
                        if !already {
                            let meta = query_file_meta(&path).unwrap_or_default();
                            cache_bg.lock().unwrap().insert(path, meta);
                            updated = true;
                        }
                    }
                }

                if let Some(path) = pending_single {
                    let already = cache_bg.lock().unwrap().contains_key(&path);
                    if !already {
                        let meta = query_file_meta(&path).unwrap_or_default();
                        cache_bg.lock().unwrap().insert(path, meta);
                        updated = true;
                    }
                }

                if updated && hwnd_raw != 0 {
                    unsafe {
                        let _ = PostMessageW(
                            HWND(hwnd_raw as *mut _),
                            WM_METADATA_READY,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
            }
        });

        Self { cache, tx }
    }

    pub fn get(&self, path: &str) -> Option<String> {
        let guard = self.cache.lock().unwrap();
        guard.get(path).map(|m| m.modified.clone())
    }

    pub fn get_meta(&self, path: &str) -> Option<FileMeta> {
        let guard = self.cache.lock().unwrap();
        guard.get(path).cloned()
    }

    pub fn request_visible(&self, paths: Vec<String>) {
        if !paths.is_empty() {
            let _ = self.tx.send(MetaRequest::ReplaceBatch(paths));
        }
    }

    pub fn request_single(&self, path: String) {
        let _ = self.tx.send(MetaRequest::Single(path));
    }
}

fn query_file_meta(path: &str) -> Option<FileMeta> {
    let wide: Vec<u16> = OsStr::new(path)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut data = WIN32_FILE_ATTRIBUTE_DATA::default();
    unsafe {
        GetFileAttributesExW(
            PCWSTR(wide.as_ptr()),
            GetFileExInfoStandard,
            &mut data as *mut _ as *mut _,
        )
        .ok()?;
        let mut utc = SYSTEMTIME::default();
        FileTimeToSystemTime(&data.ftLastWriteTime, &mut utc).ok()?;
        let mut local = SYSTEMTIME::default();
        if SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).is_err() {
            local = utc;
        }
        let modified = format!(
            "{:04}-{:02}-{:02} {:02}:{:02}",
            local.wYear, local.wMonth, local.wDay, local.wHour, local.wMinute
        );
        let created = format_filetime(&data.ftCreationTime).unwrap_or_else(|| "—".to_string());
        let ft_raw = ((data.ftLastWriteTime.dwHighDateTime as u64) << 32)
            | (data.ftLastWriteTime.dwLowDateTime as u64);
        const WIN_TO_UNIX_EPOCH_100NS: u64 = 116_444_736_000_000_000;
        let modified_unix = ft_raw
            .checked_sub(WIN_TO_UNIX_EPOCH_100NS)
            .map(|d| (d / 10_000_000) as i64);
        let is_dir = (data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
        let size_bytes = if is_dir {
            None
        } else {
            Some(((data.nFileSizeHigh as u64) << 32) | (data.nFileSizeLow as u64))
        };
        Some(FileMeta {
            modified,
            modified_unix,
            created,
            size_bytes,
            attrs: data.dwFileAttributes,
        })
    }
}

fn format_filetime(ft: &windows::Win32::Foundation::FILETIME) -> Option<String> {
    unsafe {
        let mut utc = SYSTEMTIME::default();
        FileTimeToSystemTime(ft, &mut utc).ok()?;
        let mut local = SYSTEMTIME::default();
        if SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).is_err() {
            local = utc;
        }
        Some(format!(
            "{:04}-{:02}-{:02} {:02}:{:02}",
            local.wYear, local.wMonth, local.wDay, local.wHour, local.wMinute
        ))
    }
}
