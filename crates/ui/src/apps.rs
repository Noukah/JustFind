use crate::format_helpers::find_query_match_ranges;
use file_index_core::text::{cmp_natural_folded, fold_to_buf};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::{SystemTime, UNIX_EPOCH};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{
    CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::Common::{ITEMIDLIST, STRRET, STRRET_CSTR, STRRET_OFFSET, STRRET_WSTR};
use windows::Win32::UI::Shell::{
    FOLDERID_AppsFolder, IEnumIDList, IShellFolder, SHBindToObject, SHGetDesktopFolder,
    SHGetKnownFolderIDList, ShellExecuteW, SHCONTF_NONFOLDERS, SHGDN_FORPARSING, SHGDN_NORMAL,
};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SW_SHOW, WM_USER};

pub const WM_APPS_LOADED: u32 = WM_USER + 9;
pub const MAX_APP_USAGE_ENTRIES: usize = 128;
pub const MAX_HYBRID_APPS: usize = 2;
pub const DEFAULT_APP_PREFIX: &str = ">";

/// A launchable Windows application (Win32 Start Menu shortcut, Steam/Epic game, or Microsoft Store / UWP app).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledApp {
    pub name: String,
    pub name_folded: String,
    /// `AppUserModelID` or Shell parsing path launched via `explorer.exe shell:AppsFolder\<aumid>`.
    pub aumid: String,
    pub is_store_app: bool,
}

impl InstalledApp {
    pub fn new(name: String, aumid: String, is_store_app: bool) -> Self {
        let mut name_folded = String::with_capacity(name.len());
        fold_to_buf(&name, &mut name_folded);
        Self {
            name,
            name_folded,
            aumid,
            is_store_app,
        }
    }
}

/// Checks if `query` activates app-only mode using the user-configured `prefix`.
/// Returns `Some(rest_after_prefix)` when active, or `None` for normal hybrid search.
pub fn parse_app_prefix<'a>(query: &'a str, prefix: &str) -> Option<&'a str> {
    let p = prefix.trim();
    if p.is_empty() {
        return None;
    }
    let trimmed = query.trim_start();
    trimmed.strip_prefix(p).map(str::trim_start)
}

/// Normalizes a user-edited app prefix (never empty, max 8 chars, no internal newlines).
pub fn normalize_app_prefix(raw: &str) -> String {
    let clean: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(8)
        .collect();
    if clean.is_empty() {
        DEFAULT_APP_PREFIX.to_string()
    } else {
        clean
    }
}

/// Compact frecency store persisted in `%AppData%\NtfsFileSearch\app_usage.txt` (≤ 128 entries, < 4 KB).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppUsageTracker {
    entries: HashMap<String, (u32, u64)>, // key (lowercase AUMID/path) -> (count, last_unix_secs)
}

impl AppUsageTracker {
    pub fn default_path() -> PathBuf {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("NtfsFileSearch").join("app_usage.txt")
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(text) = fs::read_to_string(path) else {
            return Self::default();
        };
        let mut entries = HashMap::new();
        for line in text.lines() {
            let mut parts = line.splitn(3, '\t');
            let (Some(count_s), Some(ts_s), Some(key)) = (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let trimmed = key.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let (Ok(count), Ok(ts)) = (count_s.parse::<u32>(), ts_s.parse::<u64>()) {
                if count > 0 {
                    entries.insert(trimmed.to_ascii_lowercase(), (count, ts));
                }
            }
        }
        Self { entries }
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut rows: Vec<(&String, &(u32, u64))> = self.entries.iter().collect();
        rows.sort_by(|a, b| b.1 .1.cmp(&a.1 .1).then_with(|| b.1 .0.cmp(&a.1 .0)));
        let mut out = String::new();
        for (key, (count, ts)) in rows.into_iter().take(MAX_APP_USAGE_ENTRIES) {
            let clean_key = key.replace(['\t', '\r', '\n'], " ");
            out.push_str(&format!("{count}\t{ts}\t{clean_key}\n"));
        }
        let tmp = path.with_extension("txt.tmp");
        fs::write(&tmp, out)?;
        if path.exists() {
            let _ = fs::remove_file(path);
        }
        fs::rename(&tmp, path)?;
        Ok(())
    }

    pub fn record_launch(&mut self, key: &str, now_unix: u64) {
        let norm = key.trim().to_ascii_lowercase();
        if norm.is_empty() {
            return;
        }
        let entry = self.entries.entry(norm).or_insert((0, now_unix));
        entry.0 = entry.0.saturating_add(1);
        entry.1 = now_unix;
        if self.entries.len() > MAX_APP_USAGE_ENTRIES {
            let mut ranked: Vec<(String, f64)> = self
                .entries
                .keys()
                .map(|k| (k.clone(), self.frecency_score(k, now_unix)))
                .collect();
            ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
            ranked.truncate(MAX_APP_USAGE_ENTRIES);
            let keep: HashMap<String, (u32, u64)> = ranked
                .into_iter()
                .filter_map(|(k, _)| self.entries.remove(&k).map(|v| (k, v)))
                .collect();
            self.entries = keep;
        }
    }

    pub fn frecency_score(&self, key: &str, now_unix: u64) -> f64 {
        let Some(&(count, last_ts)) = self.entries.get(&key.to_ascii_lowercase()) else {
            return 0.0;
        };
        let age = now_unix.saturating_sub(last_ts);
        let weight = if age < 3_600 {
            4.0
        } else if age < 86_400 {
            2.0
        } else if age < 604_800 {
            1.5
        } else if age < 2_592_000 {
            1.0
        } else {
            0.5
        };
        (count as f64) * weight
    }
}

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn is_word_sep(b: u8) -> bool {
    matches!(b, b' ' | b'_' | b'-' | b'.' | b'(' | b'[' | b'/')
}

fn score_app_match(app: &InstalledApp, q_folded: &str) -> Option<(u8, i32)> {
    if q_folded.is_empty() {
        return Some((1, 0));
    }
    let name = app.name_folded.as_str();
    if name == q_folded {
        return Some((0, 120));
    }
    if name.starts_with(q_folded) {
        return Some((1, 90));
    }
    let nb = name.as_bytes();
    let qb = q_folded.as_bytes();
    let mut from = 0usize;
    while let Some(pos) = name[from..].find(q_folded) {
        let idx = from + pos;
        if idx > 0 && is_word_sep(nb[idx - 1]) {
            return Some((2, 60));
        }
        from = idx + 1;
        if from + qb.len() > nb.len() {
            break;
        }
    }
    // Check acronym match (e.g. "vsc" -> "Visual Studio Code")
    if qb.len() >= 2 && qb.iter().all(|b| b.is_ascii_alphanumeric()) {
        let initials: Vec<u8> = name
            .split(|c: char| !c.is_alphanumeric())
            .filter_map(|w| w.bytes().next())
            .collect();
        if initials.len() >= qb.len() && initials[..qb.len()].eq_ignore_ascii_case(qb) {
            return Some((2, 55));
        }
    }
    if name.contains(q_folded) {
        return Some((3, 25));
    }
    // Multi-token AND match (e.g. "studio code")
    let tokens: Vec<&str> = q_folded.split_whitespace().collect();
    if tokens.len() >= 2 && tokens.iter().all(|t| name.contains(t)) {
        return Some((2, 50));
    }
    None
}

/// Ranks matching installed apps for either hybrid mode (`strict_hybrid = true`, max 2 strong hits)
/// or app-only mode (`strict_hybrid = false`, full list sorted by match + frecency + natural name).
pub fn match_apps(
    catalog: &[InstalledApp],
    query: &str,
    usage: &AppUsageTracker,
    now_unix: u64,
    limit: usize,
    strict_hybrid: bool,
) -> Vec<InstalledApp> {
    if catalog.is_empty() || limit == 0 {
        return Vec::new();
    }
    let trimmed = query.trim();
    if strict_hybrid
        && (trimmed.is_empty()
            || trimmed.contains('\\')
            || trimmed.contains('/')
            || trimmed.contains(':')
            || trimmed.starts_with('.')
            || trimmed.contains("*."))
    {
        return Vec::new();
    }

    let mut q_folded = String::with_capacity(trimmed.len());
    fold_to_buf(trimmed, &mut q_folded);

    let mut scored: Vec<(f64, &InstalledApp)> = Vec::new();
    for app in catalog {
        let Some((tier, base_score)) = score_app_match(app, &q_folded) else {
            continue;
        };
        let frec = usage.frecency_score(&app.aumid, now_unix);
        if strict_hybrid {
            // Hybrid mode keeps normal file search clean: only surface exact/prefix apps,
            // or word-boundary apps that the user has previously launched (or acronym hits).
            if tier > 2 || (tier == 2 && frec <= 0.0 && q_folded.len() < 3) {
                continue;
            }
        }
        let len_pen = (app.name.len() as f64 * 0.35).min(12.0);
        let boost = (frec * 18.0).min(120.0);
        let total = base_score as f64 + boost - len_pen;
        scored.push((total, app));
    }

    scored.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| cmp_natural_folded(&a.1.name_folded, &b.1.name_folded))
    });

    let take_n = if strict_hybrid {
        limit.min(MAX_HYBRID_APPS)
    } else {
        limit
    };
    scored
        .into_iter()
        .take(take_n)
        .map(|(_, app)| app.clone())
        .collect()
}

/// Highlights matching query segments inside an app display name (reusing UTF-8 safe helper).
pub fn find_app_match_ranges(app_name: &str, query: &str, prefix: &str) -> Vec<(usize, usize)> {
    let clean_q = parse_app_prefix(query, prefix).unwrap_or(query);
    if clean_q.trim().is_empty() {
        return Vec::new();
    }
    find_query_match_ranges(app_name, clean_q)
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// Launches any Win32 shortcut, game, or Microsoft Store / UWP app via `explorer.exe shell:AppsFolder\<aumid>`.
pub fn launch_app(hwnd: HWND, aumid: &str) -> Result<(), String> {
    let trimmed = aumid.trim();
    if trimmed.is_empty() {
        return Err("Aplicación inválida".to_string());
    }
    let verb = to_wide("open");
    let exe = to_wide("explorer.exe");
    let target = format!(r"shell:AppsFolder\{trimmed}");
    let args = to_wide(&target);
    let res = unsafe {
        ShellExecuteW(
            hwnd,
            PCWSTR(verb.as_ptr()),
            PCWSTR(exe.as_ptr()),
            PCWSTR(args.as_ptr()),
            PCWSTR::null(),
            SW_SHOW,
        )
    };
    if res.0 as isize <= 32 {
        Err(format!("No se pudo lanzar la aplicación: {trimmed}"))
    } else {
        Ok(())
    }
}

unsafe fn strret_to_string(sr: &STRRET, child_pidl: *const ITEMIDLIST) -> Option<String> {
    match sr.uType {
        t if t == STRRET_WSTR.0 as u32 => {
            let p = sr.Anonymous.pOleStr;
            if p.is_null() {
                return None;
            }
            let s = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as *const _));
            s
        }
        t if t == STRRET_OFFSET.0 as u32 => {
            if child_pidl.is_null() {
                return None;
            }
            let base = child_pidl as *const u8;
            let mut ptr = base.add(sr.Anonymous.uOffset as usize);
            let mut bytes = Vec::new();
            while *ptr != 0 {
                bytes.push(*ptr);
                ptr = ptr.add(1);
            }
            String::from_utf8(bytes).ok()
        }
        t if t == STRRET_CSTR.0 as u32 => {
            let cstr = &sr.Anonymous.cStr;
            let len = cstr.iter().position(|&b| b == 0).unwrap_or(cstr.len());
            Some(String::from_utf8_lossy(&cstr[..len]).into_owned())
        }
        _ => None,
    }
}

/// Enumerates all installed Windows desktop apps, games, and Microsoft Store (UWP/MSIX) apps
/// directly from `FOLDERID_AppsFolder` (single lightweight pass, typically 50–180 entries, < 30 KB RAM).
pub fn enumerate_installed_apps() -> Vec<InstalledApp> {
    let mut apps: Vec<InstalledApp> = Vec::new();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let res = (|| -> windows::core::Result<()> {
            let pidl_apps = SHGetKnownFolderIDList(&FOLDERID_AppsFolder, Default::default(), None)?;
            let desktop: IShellFolder = SHGetDesktopFolder()?;
            let apps_folder: IShellFolder =
                SHBindToObject(Some(&desktop), pidl_apps, None)?;
            CoTaskMemFree(Some(pidl_apps as *const _));

            let mut enum_list: Option<IEnumIDList> = None;
            let hr = apps_folder.EnumObjects(None, SHCONTF_NONFOLDERS.0 as u32, &mut enum_list);
            if hr.is_err() {
                return Ok(());
            }
            let Some(enum_list) = enum_list else {
                return Ok(());
            };

            let mut batch: [*mut ITEMIDLIST; 1] = [std::ptr::null_mut()];
            let mut fetched = 0u32;
            while enum_list.Next(&mut batch, Some(&mut fetched)).is_ok() && fetched == 1 {
                let child = batch[0];
                if !child.is_null() {
                    let mut sr_name = STRRET::default();
                    let name = apps_folder
                        .GetDisplayNameOf(child, SHGDN_NORMAL, &mut sr_name)
                        .ok()
                        .and_then(|()| strret_to_string(&sr_name, child));
                    let mut sr_aumid = STRRET::default();
                    let aumid = apps_folder
                        .GetDisplayNameOf(child, SHGDN_FORPARSING, &mut sr_aumid)
                        .ok()
                        .and_then(|()| strret_to_string(&sr_aumid, child));
                    CoTaskMemFree(Some(child as *const _));

                    if let (Some(name), Some(aumid)) = (name, aumid) {
                        let name_t = name.trim();
                        let aumid_t = aumid.trim();
                        if !name_t.is_empty() && !aumid_t.is_empty() {
                            let is_store = aumid_t.contains('!');
                            apps.push(InstalledApp::new(
                                name_t.to_string(),
                                aumid_t.to_string(),
                                is_store,
                            ));
                        }
                    }
                }
                fetched = 0;
                batch[0] = std::ptr::null_mut();
            }
            Ok(())
        })();
        let _ = res;
        CoUninitialize();
    }

    // Deduplicate by folded name + AUMID and sort naturally
    apps.sort_by(|a, b| {
        cmp_natural_folded(&a.name_folded, &b.name_folded).then_with(|| a.aumid.cmp(&b.aumid))
    });
    apps.dedup_by(|a, b| a.aumid.eq_ignore_ascii_case(&b.aumid));
    apps
}

/// Non-blocking background loader for `FOLDERID_AppsFolder`.
pub struct AppCatalogLoader {
    pub rx: Receiver<Vec<InstalledApp>>,
}

impl AppCatalogLoader {
    pub fn start(hwnd_raw: usize) -> Self {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let apps = enumerate_installed_apps();
            let _ = tx.send(apps);
            if hwnd_raw != 0 {
                unsafe {
                    let _ = PostMessageW(
                        HWND(hwnd_raw as *mut _),
                        WM_APPS_LOADED,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
        });
        Self { rx }
    }
}
