use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{SystemTime, UNIX_EPOCH};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{GetLastError, HWND, LPARAM, WPARAM};
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};
use windows::Win32::Security::Cryptography::{
    BCryptCloseAlgorithmProvider, BCryptCreateHash, BCryptDestroyHash, BCryptFinishHash,
    BCryptHashData, BCryptOpenAlgorithmProvider, BCRYPT_ALG_HANDLE, BCRYPT_HASH_HANDLE,
    BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS, BCRYPT_SHA256_ALGORITHM,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SW_SHOW, WM_USER};

pub const WM_UPDATE_EVENT: u32 = WM_USER + 11;
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const RELEASES_API_HOST: &str = "api.github.com";
pub const RELEASES_API_PATH: &str = "/repos/Noukah/JustFind/releases/latest";
pub const UPDATE_CHECK_INTERVAL_SECS: u64 = 86_400; // 24 hours
const MAX_JSON_BYTES: usize = 256 * 1024;
const MAX_SETUP_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateInfo {
    pub version: String,
    pub tag: String,
    pub notes: String,
    pub setup_url: String,
    pub sha256_url: Option<String>,
}

#[derive(Clone, Debug)]
pub enum UpdateEvent {
    Available(UpdateInfo),
    UpToDate,
    DownloadProgress(u8),
    ReadyToInstall(PathBuf),
    Error(String),
}

pub struct UpdaterHandle {
    pub rx: Receiver<UpdateEvent>,
    tx: Sender<UpdateEvent>,
    notify_hwnd: usize,
    pub checking: bool,
    pub downloading: bool,
    pub download_pct: u8,
    pub available: Option<UpdateInfo>,
    pub dismissed: bool,
    pub last_error: Option<String>,
}

impl UpdaterHandle {
    pub fn new(notify_hwnd: usize) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            rx,
            tx,
            notify_hwnd,
            checking: false,
            downloading: false,
            download_pct: 0,
            available: None,
            dismissed: false,
            last_error: None,
        }
    }

    pub fn spawn_check(&mut self) {
        if self.checking || self.downloading {
            return;
        }
        self.checking = true;
        self.last_error = None;
        let tx = self.tx.clone();
        let hwnd = self.notify_hwnd;
        let _ = std::thread::Builder::new()
            .name("justfind-updater-check".into())
            .spawn(move || {
                let ev = match check_latest_release() {
                    Ok(Some(info)) => UpdateEvent::Available(info),
                    Ok(None) => UpdateEvent::UpToDate,
                    Err(e) => UpdateEvent::Error(e),
                };
                let _ = tx.send(ev);
                post_wake(hwnd);
            });
    }

    pub fn spawn_download(&mut self, info: UpdateInfo) {
        if self.downloading {
            return;
        }
        self.downloading = true;
        self.download_pct = 0;
        self.last_error = None;
        let tx = self.tx.clone();
        let hwnd = self.notify_hwnd;
        let _ = std::thread::Builder::new()
            .name("justfind-updater-dl".into())
            .spawn(move || {
                let ev = match download_and_verify(&info, &tx, hwnd) {
                    Ok(path) => UpdateEvent::ReadyToInstall(path),
                    Err(e) => UpdateEvent::Error(e),
                };
                let _ = tx.send(ev);
                post_wake(hwnd);
            });
    }
}

fn post_wake(hwnd: usize) {
    if hwnd != 0 {
        unsafe {
            let _ = PostMessageW(HWND(hwnd as *mut _), WM_UPDATE_EVENT, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Parses semver-like tag strings (`"v0.2.1"`, `"0.2.1"`, `"v1.0.0-beta"`) into `(major, minor, patch)`.
pub fn parse_version_tuple(raw: &str) -> Option<(u32, u32, u32)> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    let core = trimmed.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let maj = parts.next()?.parse::<u32>().ok()?;
    let min = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    let pat = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    Some((maj, min, pat))
}

pub fn is_newer_version(latest: &str, current: &str) -> bool {
    match (parse_version_tuple(latest), parse_version_tuple(current)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

/// Strictly allows only official GitHub HTTPS release hosts.
pub fn is_allowed_update_host(host: &str) -> bool {
    let h = host.to_ascii_lowercase();
    matches!(
        h.as_str(),
        "api.github.com"
            | "github.com"
            | "objects.githubusercontent.com"
            | "release-assets.githubusercontent.com"
    )
}

fn split_https_url(url: &str) -> Option<(String, String)> {
    let rest = url.strip_prefix("https://")?;
    let (host, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if host.is_empty() || !is_allowed_update_host(host) {
        return None;
    }
    Some((host.to_string(), path.to_string()))
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn extract_json_str(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let mut s = json;
    while let Some(pos) = s.find(&needle) {
        let after = s[pos + needle.len()..].trim_start();
        if let Some(rest) = after.strip_prefix(':') {
            let rest = rest.trim_start();
            if let Some(val_rest) = rest.strip_prefix('"') {
                let mut out = String::new();
                let mut chars = val_rest.chars();
                while let Some(ch) = chars.next() {
                    if ch == '\\' {
                        match chars.next()? {
                            'n' => out.push('\n'),
                            'r' => {}
                            't' => out.push(' '),
                            '"' => out.push('"'),
                            '\\' => out.push('\\'),
                            other => out.push(other),
                        }
                    } else if ch == '"' {
                        return Some(out);
                    } else {
                        out.push(ch);
                    }
                }
            }
            return None;
        }
        s = &s[pos + needle.len()..];
    }
    None
}

fn extract_release_asset_urls(json: &str) -> (Option<String>, Option<String>) {
    let mut setup_url = None;
    let mut sha_url = None;
    let mut search = json;
    while let Some(pos) = search.find("\"browser_download_url\"") {
        let slice = &search[pos..];
        if let Some(url) = extract_json_str(slice, "browser_download_url") {
            let lower = url.to_ascii_lowercase();
            if lower.ends_with(".exe") && lower.contains("setup") {
                setup_url = Some(url);
            } else if lower.ends_with(".sha256") {
                sha_url = Some(url);
            }
        }
        search = &search[pos + 22..];
    }
    (setup_url, sha_url)
}

pub fn parse_release_json(json: &str) -> Option<UpdateInfo> {
    let tag = extract_json_str(json, "tag_name")?;
    let (setup_url_opt, sha256_url) = extract_release_asset_urls(json);
    let setup_url = setup_url_opt?;
    let version = tag.trim().trim_start_matches(['v', 'V']).to_string();
    let notes_raw = extract_json_str(json, "body").unwrap_or_default();
    let notes = notes_raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('|') && !l.starts_with('#'))
        .take(4)
        .collect::<Vec<_>>()
        .join("\n");
    Some(UpdateInfo {
        version,
        tag,
        notes,
        setup_url,
        sha256_url,
    })
}

fn check_latest_release() -> Result<Option<UpdateInfo>, String> {
    let body = http_get_bytes(RELEASES_API_HOST, RELEASES_API_PATH, MAX_JSON_BYTES, None)?;
    let text = String::from_utf8_lossy(&body);
    let Some(info) = parse_release_json(&text) else {
        return Ok(None);
    };
    if is_newer_version(&info.version, CURRENT_VERSION) {
        Ok(Some(info))
    } else {
        Ok(None)
    }
}

fn download_and_verify(
    info: &UpdateInfo,
    tx: &Sender<UpdateEvent>,
    hwnd: usize,
) -> Result<PathBuf, String> {
    let (s_host, s_path) =
        split_https_url(&info.setup_url).ok_or("URL de actualización no permitida")?;
    let tmp_dir = std::env::temp_dir().join("JustFindUpdate");
    let _ = fs::create_dir_all(&tmp_dir);
    let exe_path = tmp_dir.join("FileSearch-Setup.exe");

    let tx_cb = tx.clone();
    let setup_bytes = http_get_bytes(
        &s_host,
        &s_path,
        MAX_SETUP_BYTES,
        Some(&mut |pct| {
            let _ = tx_cb.send(UpdateEvent::DownloadProgress(pct));
            post_wake(hwnd);
        }),
    )?;

    if let Some(sha_url) = &info.sha256_url {
        let (h_host, h_path) =
            split_https_url(sha_url).ok_or("URL de SHA-256 no permitida")?;
        let sha_bytes = http_get_bytes(&h_host, &h_path, 4096, None)?;
        let expected_hex = String::from_utf8_lossy(&sha_bytes)
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let actual_hex = sha256_hex(&setup_bytes)?;
        if expected_hex.len() != 64 || actual_hex != expected_hex {
            return Err("Verificación SHA-256 fallida (descarga cancelada)".into());
        }
    }

    let mut f = File::create(&exe_path).map_err(|e| format!("No se pudo guardar instalador: {e}"))?;
    f.write_all(&setup_bytes)
        .map_err(|e| format!("Error al escribir instalador: {e}"))?;
    Ok(exe_path)
}

pub fn launch_installer_update(hwnd: HWND, setup_path: &Path) -> Result<(), String> {
    let verb = to_wide("runas");
    let file = to_wide(&setup_path.to_string_lossy());
    let args = to_wide("--update");
    let res = unsafe {
        ShellExecuteW(
            hwnd,
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR(args.as_ptr()),
            PCWSTR::null(),
            SW_SHOW,
        )
    };
    if (res.0 as isize) <= 32 {
        Err("Se canceló o falló la ejecución del actualizador".into())
    } else {
        Ok(())
    }
}

fn http_get_bytes(
    host: &str,
    path: &str,
    max_bytes: usize,
    mut on_progress: Option<&mut dyn FnMut(u8)>,
) -> Result<Vec<u8>, String> {
    unsafe {
        let ua = to_wide("JustFind-Updater/1.0");
        let h_session = WinHttpOpen(
            PCWSTR(ua.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if h_session.is_null() {
            let err = GetLastError().0;
            return Err(format!("WinHttpOpen falló ({err})"));
        }
        let _ = WinHttpSetTimeouts(h_session, 10_000, 10_000, 15_000, 30_000);
        let h_host = to_wide(host);
        let h_conn = WinHttpConnect(h_session, PCWSTR(h_host.as_ptr()), 443, 0);
        if h_conn.is_null() {
            let err = GetLastError().0;
            let _ = WinHttpCloseHandle(h_session);
            return Err(format!("No se pudo conectar con GitHub ({err})"));
        }
        let verb = to_wide("GET");
        let w_path = to_wide(path);
        let h_req = WinHttpOpenRequest(
            h_conn,
            PCWSTR(verb.as_ptr()),
            PCWSTR(w_path.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        );
        if h_req.is_null() {
            let err = GetLastError().0;
            let _ = WinHttpCloseHandle(h_conn);
            let _ = WinHttpCloseHandle(h_session);
            return Err(format!("WinHttpOpenRequest falló ({err})"));
        }

        // WinHttpSendRequest takes an explicit slice length; do NOT include a trailing NUL.
        let headers: Vec<u16> = "Accept: application/vnd.github+json\r\n"
            .encode_utf16()
            .collect();
        let ok_send = WinHttpSendRequest(h_req, Some(&headers), None, 0, 0, 0);
        if ok_send.is_err() {
            let err = GetLastError().0;
            let _ = WinHttpCloseHandle(h_req);
            let _ = WinHttpCloseHandle(h_conn);
            let _ = WinHttpCloseHandle(h_session);
            return Err(format!("Sin conexión con GitHub Releases (send {err})"));
        }
        if WinHttpReceiveResponse(h_req, std::ptr::null_mut()).is_err() {
            let err = GetLastError().0;
            let _ = WinHttpCloseHandle(h_req);
            let _ = WinHttpCloseHandle(h_conn);
            let _ = WinHttpCloseHandle(h_session);
            return Err(format!("Sin conexión con GitHub Releases (recv {err})"));
        }

        let mut status_code: u32 = 0;
        let mut status_sz = std::mem::size_of::<u32>() as u32;
        if WinHttpQueryHeaders(
            h_req,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status_code as *mut u32 as *mut _),
            &mut status_sz,
            std::ptr::null_mut(),
        )
        .is_ok()
            && !(200..300).contains(&status_code)
        {
            let _ = WinHttpCloseHandle(h_req);
            let _ = WinHttpCloseHandle(h_conn);
            let _ = WinHttpCloseHandle(h_session);
            return Err(format!("GitHub respondió HTTP {status_code}"));
        }

        let mut content_len: u32 = 0;
        let mut len_sz = std::mem::size_of::<u32>() as u32;
        let _ = WinHttpQueryHeaders(
            h_req,
            WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut content_len as *mut u32 as *mut _),
            &mut len_sz,
            std::ptr::null_mut(),
        );

        let mut out = Vec::with_capacity((content_len as usize).min(max_bytes));
        let mut buf = [0u8; 16 * 1024];
        let mut last_pct = 0u8;
        loop {
            let mut avail = 0u32;
            if WinHttpQueryDataAvailable(h_req, &mut avail).is_err() || avail == 0 {
                break;
            }
            let mut read = 0u32;
            let to_read = (avail as usize).min(buf.len()) as u32;
            if WinHttpReadData(h_req, buf.as_mut_ptr() as *mut _, to_read, &mut read).is_err()
                || read == 0
            {
                break;
            }
            if out.len() + read as usize > max_bytes {
                let _ = WinHttpCloseHandle(h_req);
                let _ = WinHttpCloseHandle(h_conn);
                let _ = WinHttpCloseHandle(h_session);
                return Err("Respuesta excede el límite permitido".into());
            }
            out.extend_from_slice(&buf[..read as usize]);
            if let Some(cb) = on_progress.as_mut() {
                if content_len > 0 {
                    let pct = ((out.len() as u64 * 100) / content_len as u64).min(99) as u8;
                    if pct != last_pct {
                        last_pct = pct;
                        cb(pct);
                    }
                }
            }
        }
        let _ = WinHttpCloseHandle(h_req);
        let _ = WinHttpCloseHandle(h_conn);
        let _ = WinHttpCloseHandle(h_session);
        Ok(out)
    }
}

/// Computes SHA-256 hex digest using Windows native `BCrypt` (zero external crypto crates).
pub fn sha256_hex(data: &[u8]) -> Result<String, String> {
    unsafe {
        let mut alg = BCRYPT_ALG_HANDLE::default();
        BCryptOpenAlgorithmProvider(
            &mut alg,
            BCRYPT_SHA256_ALGORITHM,
            None,
            BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0),
        )
        .ok()
        .map_err(|_| "BCryptOpenAlgorithmProvider falló".to_string())?;

        let mut hash = BCRYPT_HASH_HANDLE::default();
        let create_res = BCryptCreateHash(alg, &mut hash, None, None, 0).ok();
        if create_res.is_err() {
            let _ = BCryptCloseAlgorithmProvider(alg, 0);
            return Err("BCryptCreateHash falló".into());
        }
        let hash_res = BCryptHashData(hash, data, 0).ok();
        let mut digest = [0u8; 32];
        let fin_res = if hash_res.is_ok() {
            BCryptFinishHash(hash, &mut digest, 0).ok()
        } else {
            hash_res
        };
        let _ = BCryptDestroyHash(hash);
        let _ = BCryptCloseAlgorithmProvider(alg, 0);
        fin_res.map_err(|_| "Error al calcular SHA-256".to_string())?;

        let mut hex = String::with_capacity(64);
        for b in digest {
            hex.push_str(&format!("{b:02x}"));
        }
        Ok(hex)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore]
    fn live_github_release_check() {
        let body =
            http_get_bytes(RELEASES_API_HOST, RELEASES_API_PATH, MAX_JSON_BYTES, None)
                .expect("WinHTTP GET should succeed against GitHub Releases");
        let text = String::from_utf8_lossy(&body);
        let info = parse_release_json(&text).expect("Release JSON should parse");
        println!("LIVE RELEASE: tag={} version={} url={}", info.tag, info.version, info.setup_url);
        assert!(info.setup_url.starts_with("https://"));
    }
}
