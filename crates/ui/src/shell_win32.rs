use desktop_search_ui::config::HotkeyConfig;
use desktop_search_ui::crash_guard;
use desktop_search_ui::folder_tree::is_reserved_windows_name;
use std::cell::RefCell;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows::core::{Interface, PCSTR, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_COLOR_DEFAULT, DWMWA_COLOR_NONE,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::{SetWindowRgn, HRGN};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::ProcessStatus::EmptyWorkingSet;
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_DWORD, REG_SZ, REG_VALUE_TYPE,
};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentProcess, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
    MOD_SHIFT,
};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    IContextMenu, IContextMenu2, IContextMenu3, IShellFolder, SHBindToParent, SHParseDisplayName,
    ShellExecuteW, CMINVOKECOMMANDINFOEX, CMF_NORMAL, SEE_MASK_UNICODE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, BringWindowToTop, CreatePopupMenu, DestroyMenu, GetCursorPos,
    GetForegroundWindow, GetWindowLongPtrW, GetWindowThreadProcessId, IsWindowVisible,
    PostMessageW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    TrackPopupMenuEx, GWL_EXSTYLE, GWL_STYLE, HWND_TOPMOST, MF_STRING, SWP_FRAMECHANGED,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, SW_SHOW, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, WM_DRAWITEM, WM_INITMENUPOPUP, WM_MEASUREITEM, WM_MENUCHAR, WM_NULL,
    WS_EX_APPWINDOW, WS_EX_TOOLWINDOW, WS_OVERLAPPEDWINDOW, WS_POPUP, WS_VISIBLE,
};

thread_local! {
    static ACTIVE_CM2: RefCell<Option<IContextMenu2>> = const { RefCell::new(None) };
    static ACTIVE_CM3: RefCell<Option<IContextMenu3>> = const { RefCell::new(None) };
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn is_unsafe_device_path(path: &str) -> bool {
    let trimmed = path.trim();
    if trimmed.starts_with(r"\\.\") {
        return true;
    }
    let name = std::path::Path::new(trimmed)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");
    !name.is_empty() && is_reserved_windows_name(name)
}

pub fn open_folder_in_explorer(hwnd: HWND, path: &str) -> Result<(), String> {
    if path.trim().starts_with(r"\\.\") {
        return Err(format!("Ruta de dispositivo no permitida: {path}"));
    }
    let verb = to_wide("open");
    let exe = to_wide("explorer.exe");
    let args = to_wide(&format!("\"{path}\""));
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
    let code = res.0 as isize;
    if code <= 32 {
        Err(format!("No se pudo abrir en el Explorador ({code}): {path}"))
    } else {
        Ok(())
    }
}

pub fn open_file(hwnd: HWND, path: &str) -> Result<(), String> {
    if is_unsafe_device_path(path) {
        return Err(format!("Ruta reservada de Windows bloqueada: {path}"));
    }
    let verb = to_wide("open");
    let file = to_wide(path);
    let dir = std::path::Path::new(path)
        .parent()
        .map(|p| to_wide(&p.to_string_lossy()));
    let dir_ptr = dir
        .as_ref()
        .map(|w| PCWSTR(w.as_ptr()))
        .unwrap_or(PCWSTR::null());
    let res = unsafe {
        ShellExecuteW(
            hwnd,
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR::null(),
            dir_ptr,
            SW_SHOW,
        )
    };
    let code = res.0 as isize;
    if code == 5 {
        // On protected Windows folders (e.g. `C:\Windows\Prefetch`) or restricted files,
        // delegate to Explorer so Windows shows its native permission / admin prompt.
        let p = std::path::Path::new(path);
        if p.is_dir() {
            return open_folder_in_explorer(hwnd, path);
        }
        reveal_in_folder(hwnd, path);
        return Ok(());
    }
    if code <= 32 {
        let msg = match code {
            2 | 3 => format!("Archivo o ruta no encontrada: {path}"),
            5 => format!("Acceso denegado por Windows: {path}"),
            31 => format!("Sin aplicación asociada para abrir: {path}"),
            _ => format!("No se pudo abrir ({code}): {path}"),
        };
        Err(msg)
    } else {
        Ok(())
    }
}

pub fn reveal_in_folder(hwnd: HWND, path: &str) {
    let verb = to_wide("open");
    let exe = to_wide("explorer.exe");
    let args = to_wide(&format!("/select,\"{path}\""));
    unsafe {
        let _ = ShellExecuteW(
            hwnd,
            PCWSTR(verb.as_ptr()),
            PCWSTR(exe.as_ptr()),
            PCWSTR(args.as_ptr()),
            PCWSTR::null(),
            SW_SHOW,
        );
    }
}

/// Forwards owner-drawn submenu messages (`IContextMenu2`/`3`) while a native
/// Windows context menu is open on `hwnd`.
pub fn handle_context_menu_msg(
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> Option<LRESULT> {
    if !matches!(msg, WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR) {
        return None;
    }
    let mut handled = None;
    ACTIVE_CM3.with(|cell| {
        if let Some(cm3) = cell.borrow().as_ref() {
            let mut lres = LRESULT(0);
            if unsafe { cm3.HandleMenuMsg2(msg, wparam, lparam, Some(&mut lres)) }.is_ok() {
                handled = Some(lres);
            }
        }
    });
    if handled.is_some() {
        return handled;
    }
    ACTIVE_CM2.with(|cell| {
        if let Some(cm2) = cell.borrow().as_ref() {
            if unsafe { cm2.HandleMenuMsg(msg, wparam, lparam) }.is_ok() {
                handled = Some(LRESULT(0));
            }
        }
    });
    handled
}

/// Lightweight safe fallback menu when a third-party shell extension fails or throws.
fn show_basic_context_menu(hwnd: HWND, path: &str) -> Result<(), String> {
    unsafe {
        let hmenu = CreatePopupMenu().map_err(|e| format!("CreatePopupMenu falló: {e}"))?;
        let lbl_open = to_wide("Abrir");
        let lbl_reveal = to_wide("Abrir ubicación en Explorador");
        let lbl_copy = to_wide("Copiar ruta");
        let _ = AppendMenuW(hmenu, MF_STRING, 1, PCWSTR(lbl_open.as_ptr()));
        let _ = AppendMenuW(hmenu, MF_STRING, 2, PCWSTR(lbl_reveal.as_ptr()));
        let _ = AppendMenuW(hmenu, MF_STRING, 3, PCWSTR(lbl_copy.as_ptr()));

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenuEx(
            hmenu,
            (TPM_RETURNCMD | TPM_RIGHTBUTTON).0,
            pt.x,
            pt.y,
            hwnd,
            None,
        );
        let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(hmenu);

        if cmd.as_bool() {
            match cmd.0 {
                1 => {
                    let _ = if std::path::Path::new(path).is_dir() {
                        open_folder_in_explorer(hwnd, path)
                    } else {
                        open_file(hwnd, path)
                    };
                }
                2 => reveal_in_folder(hwnd, path),
                3 => {
                    let _ = set_clipboard_text(hwnd, path);
                }
                _ => {}
            }
        }
        Ok(())
    }
}

fn show_shell_context_menu_inner(hwnd: HWND, path: &str) -> Result<(), String> {
    unsafe {
        let wide = to_wide(path);
        let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
        SHParseDisplayName(PCWSTR(wide.as_ptr()), None, &mut pidl, 0, None)
            .map_err(|e| format!("SHParseDisplayName falló: {e}"))?;

        let mut child_pidl: *mut ITEMIDLIST = std::ptr::null_mut();
        let parent_folder: IShellFolder = SHBindToParent(pidl, Some(&mut child_pidl))
            .map_err(|e| {
                CoTaskMemFree(Some(pidl as *const _));
                format!("SHBindToParent falló: {e}")
            })?;

        let pidls = [child_pidl as *const ITEMIDLIST];
        let cm: IContextMenu = parent_folder
            .GetUIObjectOf(hwnd, &pidls, None)
            .map_err(|e| {
                CoTaskMemFree(Some(pidl as *const _));
                format!("GetUIObjectOf falló: {e}")
            })?;

        let hmenu = CreatePopupMenu().map_err(|e| {
            CoTaskMemFree(Some(pidl as *const _));
            format!("CreatePopupMenu falló: {e}")
        })?;

        let _ = cm.QueryContextMenu(hmenu, 0, 1, 0x7FFF, CMF_NORMAL);

        ACTIVE_CM2.with(|c| *c.borrow_mut() = cm.cast::<IContextMenu2>().ok());
        ACTIVE_CM3.with(|c| *c.borrow_mut() = cm.cast::<IContextMenu3>().ok());

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenuEx(
            hmenu,
            (TPM_RETURNCMD | TPM_RIGHTBUTTON).0,
            pt.x,
            pt.y,
            hwnd,
            None,
        );
        let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));

        ACTIVE_CM2.with(|c| *c.borrow_mut() = None);
        ACTIVE_CM3.with(|c| *c.borrow_mut() = None);

        if cmd.as_bool() && cmd.0 >= 1 {
            let offset = (cmd.0 - 1) as usize;
            let ici = CMINVOKECOMMANDINFOEX {
                cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                fMask: SEE_MASK_UNICODE,
                hwnd,
                lpVerb: PCSTR(offset as *const u8),
                lpVerbW: PCWSTR(offset as *const u16),
                nShow: SW_SHOW.0,
                ptInvoke: pt,
                ..Default::default()
            };
            let _ = cm.InvokeCommand(&ici as *const _ as *const _);
        }

        let _ = DestroyMenu(hmenu);
        CoTaskMemFree(Some(pidl as *const _));
        Ok(())
    }
}

/// Opens the native Shell context menu with panic/error isolation, automatically falling back
/// to a safe built-in menu (`Abrir`, `Abrir ubicación`, `Copiar ruta`) if a third-party DLL fails.
pub fn show_context_menu(hwnd: HWND, path: &str) -> Result<(), String> {
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        show_shell_context_menu_inner(hwnd, path)
    }));
    match outcome {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => {
            ACTIVE_CM2.with(|c| *c.borrow_mut() = None);
            ACTIVE_CM3.with(|c| *c.borrow_mut() = None);
            crash_guard::append_crash_log("CTXMENU", &format!("{path}: {e}"));
            show_basic_context_menu(hwnd, path)
        }
        Err(_) => {
            ACTIVE_CM2.with(|c| *c.borrow_mut() = None);
            ACTIVE_CM3.with(|c| *c.borrow_mut() = None);
            crash_guard::append_crash_log("CTXMENU_PANIC", path);
            show_basic_context_menu(hwnd, path)
        }
    }
}

pub fn set_taskbar_visible(hwnd: HWND, visible: bool) {
    unsafe {
        let was_visible = IsWindowVisible(hwnd).as_bool();
        if was_visible {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        let mut ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        if visible {
            ex &= !(WS_EX_TOOLWINDOW.0 as isize);
            ex |= WS_EX_APPWINDOW.0 as isize;
        } else {
            ex &= !(WS_EX_APPWINDOW.0 as isize);
            ex |= WS_EX_TOOLWINDOW.0 as isize;
        }
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex);
        if was_visible {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
    }
}

/// Reliably brings a topmost popup window (like the FloatingBar invoked via global hotkey
/// while the app is hidden in the tray) to the foreground with keyboard focus.
pub fn force_foreground_topmost(hwnd: HWND) {
    unsafe {
        let fg = GetForegroundWindow();
        let fg_tid = if !fg.0.is_null() {
            GetWindowThreadProcessId(fg, None)
        } else {
            0
        };
        let cur_tid = GetCurrentThreadId();
        let attached = fg_tid != 0 && fg_tid != cur_tid && AttachThreadInput(cur_tid, fg_tid, true).as_bool();

        let _ = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
        );
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);

        if attached {
            let _ = AttachThreadInput(cur_tid, fg_tid, false);
        }
    }
}

pub fn clear_card_region(hwnd: HWND) {
    unsafe {
        let _ = SetWindowRgn(hwnd, HRGN::default(), true);
    }
}

pub fn enable_dwm_rounded_corners(hwnd: HWND) {
    unsafe {
        let pref = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &pref as *const _ as *const _,
            std::mem::size_of_val(&pref) as u32,
        );
    }
}

/// Toggles between native OS window chrome (`WS_OVERLAPPEDWINDOW` with native
/// minimize/maximize/close buttons) and frameless popup (`WS_POPUP`) for the floating bar.
pub fn set_window_chrome(hwnd: HWND, native_titlebar: bool, dark_titlebar: bool) {
    unsafe {
        let visible_bit = if IsWindowVisible(hwnd).as_bool() {
            WS_VISIBLE.0
        } else {
            0
        };
        let style = if native_titlebar {
            WS_OVERLAPPEDWINDOW.0 | visible_bit
        } else {
            WS_POPUP.0 | visible_bit
        };
        SetWindowLongPtrW(hwnd, GWL_STYLE, style as isize);
        let dark: windows::Win32::Foundation::BOOL = dark_titlebar.into();
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const _ as *const _,
            std::mem::size_of_val(&dark) as u32,
        );
        // On Windows 11, DWM draws a 1 px border/frame around the full HWND rect even when
        // clipped with SetWindowRgn. Disable DWM rounding & border for the frameless FloatingBar,
        // and restore native rounding & border for MainWindow.
        let corner_pref = if native_titlebar {
            DWMWCP_ROUND
        } else {
            DWMWCP_DONOTROUND
        };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner_pref as *const _ as *const _,
            std::mem::size_of_val(&corner_pref) as u32,
        );
        let border_color: u32 = if native_titlebar {
            DWMWA_COLOR_DEFAULT
        } else {
            DWMWA_COLOR_NONE
        };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &border_color as *const _ as *const _,
            std::mem::size_of_val(&border_color) as u32,
        );
        let _ = SetWindowPos(
            hwnd,
            HWND::default(),
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER,
        );
    }
}

pub fn trim_working_set() {
    unsafe {
        let _ = EmptyWorkingSet(GetCurrentProcess());
    }
}

pub fn is_system_dark_mode() -> bool {
    unsafe {
        let subkey = to_wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
        let val_name = to_wide("AppsUseLightTheme");
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(subkey.as_ptr()), 0, KEY_READ, &mut hkey)
            .is_err()
        {
            return true;
        }
        let mut data: u32 = 0;
        let mut size = std::mem::size_of::<u32>() as u32;
        let mut kind = REG_VALUE_TYPE::default();
        let res = RegQueryValueExW(
            hkey,
            PCWSTR(val_name.as_ptr()),
            None,
            Some(&mut kind),
            Some(&mut data as *mut u32 as *mut u8),
            Some(&mut size),
        );
        let _ = RegCloseKey(hkey);
        if res.is_ok() && kind == REG_DWORD {
            data == 0
        } else {
            true
        }
    }
}

pub fn sync_start_with_windows(enabled: bool) {
    unsafe {
        let subkey = to_wide(r"Software\Microsoft\Windows\CurrentVersion\Run");
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        )
        .is_err()
        {
            return;
        }
        let val_name = to_wide("DesktopSearchUI");
        if enabled {
            if let Ok(exe) = std::env::current_exe() {
                let cmd = format!("\"{}\" --minimized", exe.display());
                let wide_cmd = to_wide(&cmd);
                let bytes = std::slice::from_raw_parts(
                    wide_cmd.as_ptr() as *const u8,
                    wide_cmd.len() * 2,
                );
                let _ = RegSetValueExW(hkey, PCWSTR(val_name.as_ptr()), 0, REG_SZ, Some(bytes));
            }
        } else {
            let _ = RegDeleteValueW(hkey, PCWSTR(val_name.as_ptr()));
        }
        let _ = RegCloseKey(hkey);
    }
}

pub fn get_clipboard_text(hwnd: HWND) -> Option<String> {
    const CF_UNICODETEXT: u32 = 13;
    unsafe {
        if OpenClipboard(hwnd).is_err() {
            return None;
        }
        let result = (|| {
            let h = GetClipboardData(CF_UNICODETEXT).ok()?;
            let ptr = GlobalLock(windows::Win32::Foundation::HGLOBAL(h.0)) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let mut len = 0usize;
            while *ptr.add(len) != 0 && len < 2048 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(ptr, len);
            let s = String::from_utf16_lossy(slice);
            let _ = GlobalUnlock(windows::Win32::Foundation::HGLOBAL(h.0));
            Some(s)
        })();
        let _ = CloseClipboard();
        result
    }
}

pub fn set_clipboard_text(hwnd: HWND, text: &str) -> bool {
    const CF_UNICODETEXT: u32 = 13;
    let wide = to_wide(text);
    let byte_len = wide.len() * 2;
    unsafe {
        if OpenClipboard(hwnd).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let ok = if let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, byte_len) {
            let ptr = GlobalLock(hmem) as *mut u16;
            if !ptr.is_null() {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
                let _ = GlobalUnlock(hmem);
                SetClipboardData(
                    CF_UNICODETEXT,
                    windows::Win32::Foundation::HANDLE(hmem.0),
                )
                .is_ok()
            } else {
                false
            }
        } else {
            false
        };
        let _ = CloseClipboard();
        ok
    }
}

pub const GLOBAL_HOTKEY_ID: i32 = 1;

pub fn register_global_hotkey(hwnd: HWND, cfg: &HotkeyConfig) -> Result<(), String> {
    let mut mods = MOD_NOREPEAT;
    if cfg.alt {
        mods |= MOD_ALT;
    }
    if cfg.ctrl {
        mods |= MOD_CONTROL;
    }
    if cfg.shift {
        mods |= MOD_SHIFT;
    }
    let vk = key_name_to_vk(&cfg.key);
    unsafe {
        RegisterHotKey(hwnd, GLOBAL_HOTKEY_ID, HOT_KEY_MODIFIERS(mods.0), vk)
            .map_err(|e| e.to_string())
    }
}

pub fn unregister_global_hotkey(hwnd: HWND) {
    unsafe {
        let _ = UnregisterHotKey(hwnd, GLOBAL_HOTKEY_ID);
    }
}

fn key_name_to_vk(key: &str) -> u32 {
    let up = key.to_ascii_uppercase();
    match up.as_str() {
        "SPACE" => 0x20,
        "ENTER" => 0x0D,
        "TAB" => 0x09,
        "INSERT" => 0x2D,
        "HOME" => 0x24,
        "END" => 0x23,
        "F1" => 0x70,
        "F2" => 0x71,
        "F3" => 0x72,
        "F4" => 0x73,
        "F5" => 0x74,
        "F6" => 0x75,
        "F7" => 0x76,
        "F8" => 0x77,
        "F9" => 0x78,
        "F10" => 0x79,
        "F11" => 0x7A,
        "F12" => 0x7B,
        s if s.len() == 1 => {
            let b = s.as_bytes()[0];
            if b.is_ascii_alphanumeric() {
                b as u32
            } else {
                0x20
            }
        }
        _ => 0x20,
    }
}

pub fn vk_to_key_name(vk: u16) -> Option<String> {
    match vk {
        0x20 => Some("Space".into()),
        0x0D => Some("Enter".into()),
        0x09 => Some("Tab".into()),
        0x2D => Some("Insert".into()),
        0x24 => Some("Home".into()),
        0x23 => Some("End".into()),
        0x30..=0x39 => Some(((vk as u8) as char).to_string()),
        0x41..=0x5A => Some(((vk as u8) as char).to_string()),
        0x70..=0x7B => Some(format!("F{}", vk - 0x70 + 1)),
        _ => None,
    }
}
