use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};
use windows::Win32::System::Diagnostics::Debug::{
    SetUnhandledExceptionFilter, EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS,
};

const MAX_CRASH_LOG_BYTES: u64 = 64 * 1024;
const KEEP_CRASH_LOG_BYTES: usize = 32 * 1024;
const RESTART_WINDOW_SECS: u64 = 60;
const MAX_RESTARTS_PER_WINDOW: usize = 2;

pub fn app_data_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("NtfsFileSearch")
}

pub fn crash_log_path() -> PathBuf {
    app_data_dir().join("crash.log")
}

fn restart_tracker_path() -> PathBuf {
    app_data_dir().join("crash_restarts.txt")
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Appends a diagnostic entry to `%AppData%\NtfsFileSearch\crash.log`, rotating to keep ≤ 64 KB.
pub fn append_crash_log(kind: &str, detail: &str) {
    let path = crash_log_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(meta) = fs::metadata(&path) {
        if meta.len() > MAX_CRASH_LOG_BYTES {
            if let Ok(bytes) = fs::read(&path) {
                let start = bytes.len().saturating_sub(KEEP_CRASH_LOG_BYTES);
                let _ = fs::write(&path, &bytes[start..]);
            }
        }
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
        let ts = now_unix_secs();
        let line = format!("[{ts}] [{kind}] {detail}\n");
        let _ = f.write_all(line.as_bytes());
        let _ = f.flush();
    }
}

/// Pure anti-loop guard: allows at most `max_restarts` timestamps within `window_secs`.
pub fn allow_auto_restart(
    history: &[u64],
    now: u64,
    window_secs: u64,
    max_restarts: usize,
) -> (bool, Vec<u64>) {
    let mut recent: Vec<u64> = history
        .iter()
        .copied()
        .filter(|&ts| now.saturating_sub(ts) <= window_secs)
        .collect();
    if recent.len() >= max_restarts {
        return (false, recent);
    }
    recent.push(now);
    (true, recent)
}

fn record_and_check_restart_budget() -> bool {
    let path = restart_tracker_path();
    let now = now_unix_secs();
    let prev: Vec<u64> = fs::read_to_string(&path)
        .ok()
        .map(|s| s.lines().filter_map(|l| l.trim().parse::<u64>().ok()).collect())
        .unwrap_or_default();
    let (allowed, updated) =
        allow_auto_restart(&prev, now, RESTART_WINDOW_SECS, MAX_RESTARTS_PER_WINDOW);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let body: String = updated.iter().map(|t| format!("{t}\n")).collect();
    let _ = fs::write(&path, body);
    allowed
}

/// Installs a global Rust panic hook logging all panics (UI and background threads) to `crash.log`.
pub fn install_panic_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let name = thread.name().unwrap_or("unnamed");
        let loc = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown".to_string());
        let msg = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "non-string panic payload".to_string()
        };
        append_crash_log("PANIC", &format!("thread={name} loc={loc} msg={msg}"));
        prev(info);
    }));
}

unsafe extern "system" fn seh_unhandled_filter(info: *const EXCEPTION_POINTERS) -> i32 {
    if !info.is_null() {
        let rec = (*info).ExceptionRecord;
        if !rec.is_null() {
            let code = (*rec).ExceptionCode.0 as u32;
            let addr = (*rec).ExceptionAddress as usize;
            append_crash_log("SEH", &format!("code=0x{code:08X} addr=0x{addr:X}"));
        } else {
            append_crash_log("SEH", "unhandled native exception (no record)");
        }
    } else {
        append_crash_log("SEH", "unhandled native exception (null pointers)");
    }

    if record_and_check_restart_budget() {
        if let Ok(exe) = std::env::current_exe() {
            let _ = std::process::Command::new(exe).arg("--minimized").spawn();
        }
    } else {
        append_crash_log("SEH", "auto-restart suppressed by anti-loop guard");
    }

    EXCEPTION_CONTINUE_SEARCH
}

/// Installs a native Win32 SEH filter that logs third-party DLL faults and relaunches minimized
/// with an anti-loop cap (max 2 restarts in 60 seconds).
pub fn install_seh_filter() {
    unsafe {
        let _ = SetUnhandledExceptionFilter(Some(seh_unhandled_filter));
    }
}
