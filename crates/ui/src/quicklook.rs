use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::mpsc::{self, Sender};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, LocalFree, GENERIC_WRITE, HANDLE, HLOCAL, HWND, LPARAM, WPARAM,
};
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::{
    GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, WriteFile, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_NONE, OPEN_EXISTING,
    SECURITY_ANONYMOUS, SECURITY_SQOS_PRESENT,
};
use windows::Win32::System::Pipes::WaitNamedPipeW;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_USER};

pub const WM_QUICKLOOK_STATUS: u32 = WM_USER + 6;
const QUICKLOOK_PIPE_TIMEOUT_MS: u32 = 150;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuickLookCommand {
    Toggle,
    Switch,
}

/// Builds the per-user QuickLook Named Pipe path (`\\.\pipe\QuickLook.App.Pipe.<SID>`).
pub fn format_pipe_name(sid: &str) -> String {
    format!(r"\\.\pipe\QuickLook.App.Pipe.{sid}")
}

/// Builds a QuickLook IPC command line (`QuickLook.App.PipeMessages.{Toggle|Switch}|<path>\n`).
pub fn format_pipe_message(cmd: QuickLookCommand, path: &str) -> String {
    let verb = match cmd {
        QuickLookCommand::Toggle => "Toggle",
        QuickLookCommand::Switch => "Switch",
    };
    format!("QuickLook.App.PipeMessages.{verb}|{path}\n")
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn resolve_current_user_sid() -> Result<String, String> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)
            .map_err(|e| format!("OpenProcessToken: {e}"))?;

        let mut needed: u32 = 0;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut needed);
        if needed == 0 {
            let _ = CloseHandle(token);
            return Err("GetTokenInformation returned size 0".to_string());
        }

        let mut buf = vec![0u8; needed as usize];
        let ok = GetTokenInformation(
            token,
            TokenUser,
            Some(buf.as_mut_ptr() as *mut _),
            needed,
            &mut needed,
        );
        let _ = CloseHandle(token);
        ok.map_err(|e| format!("GetTokenInformation: {e}"))?;

        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut sid_str = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut sid_str)
            .map_err(|e| format!("ConvertSidToStringSidW: {e}"))?;
        if sid_str.is_null() {
            return Err("ConvertSidToStringSidW returned null".to_string());
        }
        let sid = sid_str
            .to_string()
            .map_err(|e| format!("SID UTF-16 decode: {e}"));
        let _ = LocalFree(HLOCAL(sid_str.0 as *mut _));
        sid
    }
}

fn send_pipe_message(pipe_name: &str, msg: &str) -> bool {
    let pipe_w = to_wide(pipe_name);
    let flags = FILE_FLAGS_AND_ATTRIBUTES(SECURITY_SQOS_PRESENT.0 | SECURITY_ANONYMOUS.0);
    unsafe {
        if !WaitNamedPipeW(PCWSTR(pipe_w.as_ptr()), QUICKLOOK_PIPE_TIMEOUT_MS).as_bool() {
            let _ = GetLastError();
            return false;
        }
        let Ok(handle) = CreateFileW(
            PCWSTR(pipe_w.as_ptr()),
            GENERIC_WRITE.0,
            FILE_SHARE_NONE,
            None,
            OPEN_EXISTING,
            flags,
            None,
        ) else {
            return false;
        };
        let bytes = msg.as_bytes();
        let mut written = 0u32;
        let ok = WriteFile(handle, Some(bytes), Some(&mut written), None).is_ok()
            && written as usize == bytes.len();
        let _ = CloseHandle(handle);
        ok
    }
}

/// Locates Microsoft PowerToys Peek (`PowerToys.Peek.UI.exe`) if installed.
pub fn find_powertoys_peek_exe() -> Option<PathBuf> {
    let candidates = [
        std::env::var_os("LOCALAPPDATA")
            .map(|p| PathBuf::from(p).join(r"PowerToys\WinUI3Apps\PowerToys.Peek.UI.exe")),
        std::env::var_os("ProgramFiles")
            .map(|p| PathBuf::from(p).join(r"PowerToys\WinUI3Apps\PowerToys.Peek.UI.exe")),
        std::env::var_os("ProgramFiles(x86)")
            .map(|p| PathBuf::from(p).join(r"PowerToys\WinUI3Apps\PowerToys.Peek.UI.exe")),
    ];
    candidates.into_iter().flatten().find(|p| p.is_file())
}

/// Non-blocking single-thread client for QuickLook's outbound Named Pipe with
/// fallback to PowerToys Peek (`PowerToys.Peek.UI.exe`) on `Toggle`.
/// Coalesces bursty `Switch` messages (latest-wins) while preserving `Toggle` order.
pub struct QuickLookClient {
    tx: Sender<(QuickLookCommand, Vec<String>)>,
}

impl QuickLookClient {
    pub fn new(hwnd_raw: usize) -> Self {
        let (tx, rx) = mpsc::channel::<(QuickLookCommand, Vec<String>)>();
        std::thread::spawn(move || {
            let mut cached_pipe: Option<String> = None;
            let mut cached_peek: Option<Option<PathBuf>> = None;
            while let Ok(mut first) = rx.recv() {
                // Coalesce consecutive Switch commands to the newest selection, keeping any Toggle.
                let mut queued: Vec<(QuickLookCommand, Vec<String>)> = Vec::new();
                if first.0 == QuickLookCommand::Switch {
                    while let Ok(next) = rx.try_recv() {
                        if next.0 == QuickLookCommand::Switch {
                            first = next;
                        } else {
                            queued.push(next);
                        }
                    }
                }

                let mut batch = Vec::with_capacity(1 + queued.len());
                batch.push(first);
                batch.extend(queued);

                for (cmd, paths) in batch {
                    if paths.is_empty() {
                        continue;
                    }
                    let mut sent_quicklook = false;
                    let pipe_name = match &cached_pipe {
                        Some(name) => Some(name.clone()),
                        None => resolve_current_user_sid().ok().map(|sid| {
                            let name = format_pipe_name(&sid);
                            cached_pipe = Some(name.clone());
                            name
                        }),
                    };
                    if let Some(name) = pipe_name {
                        let msg = format_pipe_message(cmd, &paths[0]);
                        sent_quicklook = send_pipe_message(&name, &msg);
                    }
                    if sent_quicklook {
                        continue;
                    }

                    // Fallback to PowerToys Peek CLI when QuickLook Named Pipe is unavailable.
                    let peek_exe = cached_peek
                        .get_or_insert_with(find_powertoys_peek_exe)
                        .clone();
                    match cmd {
                        QuickLookCommand::Toggle => {
                            let spawned = peek_exe
                                .as_ref()
                                .is_some_and(|exe| {
                                    std::process::Command::new(exe).args(&paths).spawn().is_ok()
                                });
                            if !spawned {
                                // Re-check once in case PowerToys was installed/updated while running.
                                let fresh = find_powertoys_peek_exe();
                                let retry_ok = fresh.as_ref().is_some_and(|exe| {
                                    std::process::Command::new(exe).args(&paths).spawn().is_ok()
                                });
                                cached_peek = Some(fresh);
                                if !retry_ok {
                                    unsafe {
                                        let _ = PostMessageW(
                                            HWND(hwnd_raw as *mut _),
                                            WM_QUICKLOOK_STATUS,
                                            WPARAM(0),
                                            LPARAM(0),
                                        );
                                    }
                                }
                            }
                        }
                        QuickLookCommand::Switch => {
                            // Peek has no Named Pipe; never spawn new processes on arrow navigation.
                            if peek_exe.is_none() {
                                unsafe {
                                    let _ = PostMessageW(
                                        HWND(hwnd_raw as *mut _),
                                        WM_QUICKLOOK_STATUS,
                                        WPARAM(0),
                                        LPARAM(0),
                                    );
                                }
                            }
                        }
                    }
                }
            }
        });
        Self { tx }
    }

    pub fn send(&self, cmd: QuickLookCommand, path: String) {
        self.send_paths(cmd, vec![path]);
    }

    pub fn send_paths(&self, cmd: QuickLookCommand, paths: Vec<String>) {
        let _ = self.tx.send((cmd, paths));
    }
}
