#![windows_subsystem = "windows"]

use std::cell::RefCell;
use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::Duration;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateFontW, DeleteObject, GetSysColorBrush, COLOR_WINDOW, DEFAULT_CHARSET, DEFAULT_PITCH,
    FF_SWISS, FW_NORMAL, FW_SEMIBOLD, HFONT,
};
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW,
    RegSetValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE,
    REG_SZ,
};
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, ICC_PROGRESS_CLASS, INITCOMMONCONTROLSEX, PBM_SETPOS, PBM_SETRANGE32,
    PROGRESS_CLASSW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::Shell::{
    SHBrowseForFolderW, SHGetPathFromIDListW, BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS,
    BROWSEINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, GetSystemMetrics,
    GetWindowTextLengthW, GetWindowTextW, LoadCursorW, LoadImageW, MessageBoxW, PostMessageW,
    PostQuitMessage, RegisterClassW, SendMessageW, SetWindowTextW, ShowWindow, TranslateMessage,
    BM_GETCHECK, BM_SETCHECK, BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, ES_AUTOHSCROLL,
    ES_MULTILINE, ES_READONLY, HICON, ICON_BIG, ICON_SMALL, IDC_ARROW, IDYES, IMAGE_ICON,
    LR_DEFAULTCOLOR, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_YESNO, MSG,
    SM_CXICON, SM_CXSCREEN, SM_CXSMICON, SM_CYICON, SM_CYSCREEN, SM_CYSMICON, SW_HIDE, SW_SHOW,
    WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_SETFONT, WM_SETICON, WM_USER, WNDCLASSW, WS_BORDER,
    WS_CAPTION, WS_CHILD, WS_EX_CLIENTEDGE, WS_MINIMIZEBOX, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
    WS_VSCROLL,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const APP_NAME: &str = "JustFind";
const APP_VERSION: &str = "0.1.0";
const DEFAULT_INSTALL_DIR: &str = r"C:\Program Files\NtfsFileSearch";
const UNINSTALL_REG_KEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Uninstall\NtfsFileSearch";
const RUN_REG_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const START_MENU_SHORTCUT: &str =
    r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\JustFind.lnk";

const SERVICE_EXE: &[u8] = include_bytes!("../../../target/release/ntfs-index-service.exe");
const UI_EXE: &[u8] = include_bytes!("../../../target/release/desktop-search-ui.exe");

const TERMS_TEXT: &str = "TÉRMINOS Y CONDICIONES DE USO — JUSTFIND v0.1.0\r\n\
\r\n\
1. Funcionamiento 100 % local y privado:\r\n\
Esta aplicación indexa los nombres de archivos de tus discos NTFS localmente mediante la tabla maestra de archivos ($MFT) y el diario USN. No recopila telemetría ni envía información a internet.\r\n\
\r\n\
2. Privilegios del servicio NTFS:\r\n\
Para leer la $MFT sin solicitar permisos cada vez que abres el buscador, se instala el servicio de Windows 'NtfsIndexService'. La interfaz gráfica (desktop-search-ui.exe) se ejecuta siempre como usuario estándar sin privilegios elevados.\r\n\
\r\n\
3. Aviso en equipos compartidos:\r\n\
Al indexar desde la $MFT, los nombres y rutas de archivos de otros usuarios locales pueden aparecer en los resultados de búsqueda, aunque Windows mantiene intactos los permisos NTFS al intentar abrirlos.\r\n\
\r\n\
4. Desinstalación limpia:\r\n\
Puedes desinstalar la aplicación en cualquier momento desde Configuración de Windows > Aplicaciones instaladas, eliminando el servicio, los índices y los accesos directos.\r\n\
\r\n\
El software se entrega 'tal cual', sin garantías explícitas o implícitas.";

// Control IDs
const ID_CHK_ACCEPT: usize = 101;
const ID_BTN_NEXT: usize = 102;
const ID_BTN_BACK: usize = 103;
const ID_BTN_CANCEL: usize = 104;
const ID_EDIT_PATH: usize = 201;
const ID_BTN_BROWSE: usize = 202;
const ID_CHK_START_MENU: usize = 203;
const ID_CHK_DESKTOP: usize = 204;
const ID_CHK_AUTOSTART: usize = 205;
const ID_CHK_LAUNCH: usize = 301;

const WM_INSTALL_PROGRESS: u32 = WM_USER + 10;
const WM_INSTALL_DONE: u32 = WM_USER + 11;

struct WizardState {
    page: usize, // 0 = License, 1 = Destination & Options, 2 = Progress / Finish
    installing: bool,
    installed_ok: bool,
    install_dir: String,
    create_start_menu: bool,
    create_desktop: bool,
    auto_start: bool,
    font_regular: HFONT,
    font_title: HFONT,
    // Controls
    lbl_title: HWND,
    lbl_subtitle: HWND,
    edit_terms: HWND,
    chk_accept: HWND,
    lbl_path: HWND,
    edit_path: HWND,
    btn_browse: HWND,
    chk_start_menu: HWND,
    chk_desktop: HWND,
    chk_autostart: HWND,
    lbl_status: HWND,
    progress: HWND,
    chk_launch: HWND,
    btn_back: HWND,
    btn_next: HWND,
    btn_cancel: HWND,
}

thread_local! {
    static WIZARD: RefCell<Option<WizardState>> = const { RefCell::new(None) };
    static INSTALL_STATUS_MSG: RefCell<String> = const { RefCell::new(String::new()) };
    static INSTALL_ERR_MSG: RefCell<Option<String>> = const { RefCell::new(None) };
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn msg_box(
    parent: HWND,
    title: &str,
    text: &str,
    flags: windows::Win32::UI::WindowsAndMessaging::MESSAGEBOX_STYLE,
) -> windows::Win32::UI::WindowsAndMessaging::MESSAGEBOX_RESULT {
    let w_title = to_wide(title);
    let w_text = to_wide(text);
    unsafe { MessageBoxW(parent, PCWSTR(w_text.as_ptr()), PCWSTR(w_title.as_ptr()), flags) }
}

fn set_text(hwnd: HWND, text: &str) {
    let w = to_wide(text);
    unsafe {
        let _ = SetWindowTextW(hwnd, PCWSTR(w.as_ptr()));
    }
}

fn get_text(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len as usize) + 1];
        let copied = GetWindowTextW(hwnd, &mut buf);
        String::from_utf16_lossy(&buf[..copied as usize])
    }
}

fn is_checked(hwnd: HWND) -> bool {
    unsafe { SendMessageW(hwnd, BM_GETCHECK, WPARAM(0), LPARAM(0)).0 == 1 }
}

fn set_checked(hwnd: HWND, checked: bool) {
    unsafe {
        SendMessageW(
            hwnd,
            BM_SETCHECK,
            WPARAM(if checked { 1 } else { 0 }),
            LPARAM(0),
        );
    }
}

fn set_visible(hwnd: HWND, visible: bool) {
    unsafe {
        let _ = ShowWindow(hwnd, if visible { SW_SHOW } else { SW_HIDE });
    }
}

fn run_hidden(program: &str, args: &[&str]) -> bool {
    Command::new(program)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn set_reg_sz(root: HKEY, subkey: &str, name: &str, value: &str) {
    unsafe {
        let w_sub = to_wide(subkey);
        let mut hkey = HKEY::default();
        if RegCreateKeyExW(
            root,
            PCWSTR(w_sub.as_ptr()),
            0,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        )
        .is_ok()
        {
            let w_name = to_wide(name);
            let w_val = to_wide(value);
            let bytes = std::slice::from_raw_parts(w_val.as_ptr() as *const u8, w_val.len() * 2);
            let _ = RegSetValueExW(hkey, PCWSTR(w_name.as_ptr()), 0, REG_SZ, Some(bytes));
            let _ = RegCloseKey(hkey);
        }
    }
}

fn get_reg_sz(root: HKEY, subkey: &str, name: &str) -> Option<String> {
    unsafe {
        let w_sub = to_wide(subkey);
        let mut hkey = HKEY::default();
        RegOpenKeyExW(root, PCWSTR(w_sub.as_ptr()), 0, KEY_READ, &mut hkey)
            .ok()
            .ok()?;
        let w_name = to_wide(name);
        let mut size = 0u32;
        let ok = RegQueryValueExW(hkey, PCWSTR(w_name.as_ptr()), None, None, None, Some(&mut size))
            .is_ok();
        if !ok || size < 2 {
            let _ = RegCloseKey(hkey);
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        let ok = RegQueryValueExW(
            hkey,
            PCWSTR(w_name.as_ptr()),
            None,
            None,
            Some(buf.as_mut_ptr()),
            Some(&mut size),
        )
        .is_ok();
        let _ = RegCloseKey(hkey);
        if !ok {
            return None;
        }
        let u16s: Vec<u16> = buf
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|&c| c != 0)
            .collect();
        Some(String::from_utf16_lossy(&u16s))
    }
}

fn delete_reg_value(root: HKEY, subkey: &str, name: &str) {
    unsafe {
        let w_sub = to_wide(subkey);
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(root, PCWSTR(w_sub.as_ptr()), 0, KEY_SET_VALUE, &mut hkey).is_ok() {
            let w_name = to_wide(name);
            let _ = RegDeleteValueW(hkey, PCWSTR(w_name.as_ptr()));
            let _ = RegCloseKey(hkey);
        }
    }
}

fn browse_for_folder(owner: HWND) -> Option<String> {
    let title = to_wide("Selecciona la carpeta o disco de instalación:");
    let mut display = [0u16; 260];
    let bi = BROWSEINFOW {
        hwndOwner: owner,
        pszDisplayName: windows::core::PWSTR(display.as_mut_ptr()),
        lpszTitle: PCWSTR(title.as_ptr()),
        ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
        ..Default::default()
    };
    unsafe {
        let pidl = SHBrowseForFolderW(&bi);
        if pidl.is_null() {
            return None;
        }
        let mut path_buf = [0u16; 260];
        let ok = SHGetPathFromIDListW(pidl, &mut path_buf).as_bool();
        CoTaskMemFree(Some(pidl as *const _));
        if !ok {
            return None;
        }
        let len = path_buf.iter().position(|&c| c == 0).unwrap_or(path_buf.len());
        let mut picked = String::from_utf16_lossy(&path_buf[..len]);
        if !picked.to_ascii_lowercase().ends_with("ntfsfilesearch") {
            if !picked.ends_with('\\') {
                picked.push('\\');
            }
            picked.push_str("NtfsFileSearch");
        }
        Some(picked)
    }
}

fn stop_running_processes() {
    let _ = run_hidden("sc", &["stop", "NtfsIndexService"]);
    let _ = run_hidden("taskkill", &["/F", "/IM", "desktop-search-ui.exe"]);
    let _ = run_hidden("taskkill", &["/F", "/IM", "ntfs-index-service.exe"]);
    thread::sleep(Duration::from_millis(450));
}

fn create_shortcut(lnk_path: &str, target_exe: &Path, work_dir: &str) {
    let script = format!(
        "$ws = New-Object -ComObject WScript.Shell; \
         $lnk = $ws.CreateShortcut('{}'); \
         $lnk.TargetPath = '{}'; \
         $lnk.WorkingDirectory = '{}'; \
         $lnk.Description = '{}'; \
         $lnk.Save()",
        lnk_path,
        target_exe.display(),
        work_dir,
        APP_NAME
    );
    let _ = run_hidden(
        "powershell",
        &["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &script],
    );
}

fn desktop_shortcut_path() -> String {
    let pub_dir = std::env::var("PUBLIC").unwrap_or_else(|_| r"C:\Users\Public".to_string());
    format!(r"{pub_dir}\Desktop\JustFind.lnk")
}

fn report_progress(hwnd_raw: usize, pct: usize, msg: &str) {
    let text = msg.to_string();
    unsafe {
        // Store message via boxed pointer safely freed on UI thread
        let ptr = Box::into_raw(Box::new(text)) as isize;
        let _ = PostMessageW(
            HWND(hwnd_raw as *mut _),
            WM_INSTALL_PROGRESS,
            WPARAM(pct),
            LPARAM(ptr),
        );
    }
}

fn run_install_worker(
    hwnd_raw: usize,
    install_dir: String,
    create_start_menu: bool,
    create_desktop: bool,
    auto_start: bool,
) {
    let res: Result<(), String> = (|| {
        report_progress(hwnd_raw, 15, "Deteniendo versiones anteriores...");
        stop_running_processes();

        report_progress(hwnd_raw, 30, &format!("Creando carpeta {install_dir}..."));
        let dest = PathBuf::from(&install_dir);
        fs::create_dir_all(&dest).map_err(|e| format!("No se pudo crear {install_dir}: {e}"))?;

        let svc_path = dest.join("ntfs-index-service.exe");
        let ui_path = dest.join("desktop-search-ui.exe");
        let uninst_path = dest.join("FileSearch-Uninstall.exe");

        // Uninstall any previous service cleanly
        if let Some(old_dir) = get_reg_sz(HKEY_LOCAL_MACHINE, UNINSTALL_REG_KEY, "InstallLocation")
        {
            let old_svc = PathBuf::from(old_dir).join("ntfs-index-service.exe");
            if old_svc.exists() {
                let _ = run_hidden(&old_svc.to_string_lossy(), &["uninstall"]);
                thread::sleep(Duration::from_millis(350));
            }
        } else if svc_path.exists() {
            let _ = run_hidden(&svc_path.to_string_lossy(), &["uninstall"]);
            thread::sleep(Duration::from_millis(350));
        }

        report_progress(hwnd_raw, 50, "Copiando archivos del buscador y servicio...");
        fs::write(&svc_path, SERVICE_EXE)
            .map_err(|e| format!("No se pudo escribir ntfs-index-service.exe: {e}"))?;
        fs::write(&ui_path, UI_EXE)
            .map_err(|e| format!("No se pudo escribir desktop-search-ui.exe: {e}"))?;
        if let Ok(self_exe) = std::env::current_exe() {
            if self_exe != uninst_path {
                let _ = fs::copy(&self_exe, &uninst_path);
            }
        }

        report_progress(hwnd_raw, 72, "Registrando e iniciando servicio NTFS...");
        if !run_hidden(&svc_path.to_string_lossy(), &["install"]) {
            return Err("Falló el registro del servicio NtfsIndexService.".to_string());
        }

        report_progress(hwnd_raw, 88, "Creando accesos directos y registro...");
        if create_start_menu {
            create_shortcut(START_MENU_SHORTCUT, &ui_path, &install_dir);
        }
        if create_desktop {
            let desk = desktop_shortcut_path();
            create_shortcut(&desk, &ui_path, &install_dir);
        }

        if auto_start {
            let run_cmd = format!("\"{}\" --minimized", ui_path.display());
            set_reg_sz(HKEY_LOCAL_MACHINE, RUN_REG_KEY, "DesktopSearchUI", &run_cmd);
        } else {
            delete_reg_value(HKEY_LOCAL_MACHINE, RUN_REG_KEY, "DesktopSearchUI");
        }

        let uninst_cmd = format!("\"{}\" --uninstall", uninst_path.display());
        set_reg_sz(HKEY_LOCAL_MACHINE, UNINSTALL_REG_KEY, "DisplayName", APP_NAME);
        set_reg_sz(HKEY_LOCAL_MACHINE, UNINSTALL_REG_KEY, "DisplayVersion", APP_VERSION);
        set_reg_sz(HKEY_LOCAL_MACHINE, UNINSTALL_REG_KEY, "Publisher", APP_NAME);
        set_reg_sz(HKEY_LOCAL_MACHINE, UNINSTALL_REG_KEY, "InstallLocation", &install_dir);
        set_reg_sz(HKEY_LOCAL_MACHINE, UNINSTALL_REG_KEY, "UninstallString", &uninst_cmd);
        set_reg_sz(
            HKEY_LOCAL_MACHINE,
            UNINSTALL_REG_KEY,
            "DisplayIcon",
            &ui_path.to_string_lossy(),
        );

        report_progress(hwnd_raw, 100, "¡Instalación completada con éxito!");
        Ok(())
    })();

    let err_ptr = match res {
        Ok(()) => 0isize,
        Err(e) => Box::into_raw(Box::new(e)) as isize,
    };
    unsafe {
        let _ = PostMessageW(
            HWND(hwnd_raw as *mut _),
            WM_INSTALL_DONE,
            WPARAM(if err_ptr == 0 { 1 } else { 0 }),
            LPARAM(err_ptr),
        );
    }
}

impl WizardState {
    fn show_page(&mut self, page: usize) {
        self.page = page;
        // Page 0: License
        set_visible(self.edit_terms, page == 0);
        set_visible(self.chk_accept, page == 0);

        // Page 1: Folder & Options
        set_visible(self.lbl_path, page == 1);
        set_visible(self.edit_path, page == 1);
        set_visible(self.btn_browse, page == 1);
        set_visible(self.chk_start_menu, page == 1);
        set_visible(self.chk_desktop, page == 1);
        set_visible(self.chk_autostart, page == 1);

        // Page 2: Progress / Finish
        set_visible(self.lbl_status, page == 2);
        set_visible(self.progress, page == 2);
        set_visible(self.chk_launch, page == 2 && self.installed_ok);

        unsafe {
            match page {
                0 => {
                    set_text(self.lbl_title, &format!("Bienvenido a {APP_NAME} v{APP_VERSION}"));
                    set_text(
                        self.lbl_subtitle,
                        "Lee y acepta los términos y condiciones antes de continuar.",
                    );
                    set_visible(self.btn_back, false);
                    set_visible(self.btn_cancel, true);
                    let _ = EnableWindow(self.btn_cancel, true);
                    set_text(self.btn_next, "Siguiente >");
                    let _ = EnableWindow(self.btn_next, is_checked(self.chk_accept));
                }
                1 => {
                    set_text(self.lbl_title, "Carpeta de instalación y opciones");
                    set_text(
                        self.lbl_subtitle,
                        "Elige el disco/carpeta donde instalar el buscador y los accesos directos.",
                    );
                    set_visible(self.btn_back, true);
                    let _ = EnableWindow(self.btn_back, true);
                    set_visible(self.btn_cancel, true);
                    let _ = EnableWindow(self.btn_cancel, true);
                    set_text(self.btn_next, "Instalar");
                    let _ = EnableWindow(self.btn_next, true);
                }
                _ => {
                    set_visible(self.btn_back, false);
                    if self.installing {
                        set_text(self.lbl_title, &format!("Instalando {APP_NAME}..."));
                        set_text(self.lbl_subtitle, "Por favor espera unos segundos.");
                        set_text(self.btn_next, "Instalando...");
                        let _ = EnableWindow(self.btn_next, false);
                        let _ = EnableWindow(self.btn_cancel, false);
                    } else if self.installed_ok {
                        set_text(self.lbl_title, "¡Instalación completada!");
                        set_text(
                            self.lbl_subtitle,
                            &format!("{APP_NAME} quedó instalado y listo para usar."),
                        );
                        set_visible(self.btn_cancel, false);
                        set_text(self.btn_next, "Finalizar");
                        let _ = EnableWindow(self.btn_next, true);
                    } else {
                        set_text(self.lbl_title, "Error en la instalación");
                        set_text(self.lbl_subtitle, "Revisa el mensaje y vuelve a intentarlo.");
                        set_visible(self.btn_cancel, false);
                        set_text(self.btn_next, "Cerrar");
                        let _ = EnableWindow(self.btn_next, true);
                    }
                }
            }
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let ctrl_id = wparam.0 & 0xFFFF;
            let mut launch_after_close: Option<PathBuf> = None;
            let mut should_quit = false;

            WIZARD.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(wiz) = guard.as_mut() {
                        match ctrl_id {
                            ID_CHK_ACCEPT => {
                                if wiz.page == 0 {
                                    let _ = EnableWindow(wiz.btn_next, is_checked(wiz.chk_accept));
                                }
                            }
                            ID_BTN_BROWSE => {
                                if let Some(folder) = browse_for_folder(hwnd) {
                                    set_text(wiz.edit_path, &folder);
                                }
                            }
                            ID_BTN_BACK => {
                                if wiz.page == 1 {
                                    wiz.show_page(0);
                                }
                            }
                            ID_BTN_CANCEL => {
                                if !wiz.installing {
                                    should_quit = true;
                                }
                            }
                            ID_BTN_NEXT => match wiz.page {
                                0 => {
                                    if is_checked(wiz.chk_accept) {
                                        wiz.show_page(1);
                                    }
                                }
                                1 => {
                                    let dir = get_text(wiz.edit_path).trim().to_string();
                                    if dir.is_empty() {
                                        msg_box(
                                            hwnd,
                                            APP_NAME,
                                            "Selecciona una carpeta de instalación válida.",
                                            MB_OK | MB_ICONERROR,
                                        );
                                        return;
                                    }
                                    wiz.install_dir = dir.clone();
                                    wiz.create_start_menu = is_checked(wiz.chk_start_menu);
                                    wiz.create_desktop = is_checked(wiz.chk_desktop);
                                    wiz.auto_start = is_checked(wiz.chk_autostart);
                                    wiz.installing = true;
                                    wiz.installed_ok = false;
                                    wiz.show_page(2);
                                    SendMessageW(wiz.progress, PBM_SETPOS, WPARAM(5), LPARAM(0));

                                    let hwnd_raw = hwnd.0 as usize;
                                    let sm = wiz.create_start_menu;
                                    let dk = wiz.create_desktop;
                                    let au = wiz.auto_start;
                                    thread::spawn(move || {
                                        run_install_worker(hwnd_raw, dir, sm, dk, au);
                                    });
                                }
                                _ => {
                                    if wiz.installed_ok && is_checked(wiz.chk_launch) {
                                        launch_after_close = Some(
                                            PathBuf::from(&wiz.install_dir)
                                                .join("desktop-search-ui.exe"),
                                        );
                                    }
                                    should_quit = true;
                                }
                            },
                            _ => {}
                        }
                    }
                }
            });

            if let Some(ui_exe) = launch_after_close {
                let _ = Command::new("explorer.exe").arg(&ui_exe).spawn();
            }
            if should_quit {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        WM_INSTALL_PROGRESS => {
            let pct = wparam.0;
            let text = if lparam.0 != 0 {
                *Box::from_raw(lparam.0 as *mut String)
            } else {
                String::new()
            };
            INSTALL_STATUS_MSG.with(|m| *m.borrow_mut() = text.clone());
            WIZARD.with(|cell| {
                if let Ok(guard) = cell.try_borrow() {
                    if let Some(wiz) = guard.as_ref() {
                        SendMessageW(wiz.progress, PBM_SETPOS, WPARAM(pct), LPARAM(0));
                        set_text(wiz.lbl_status, &text);
                    }
                }
            });
            LRESULT(0)
        }
        WM_INSTALL_DONE => {
            let ok = wparam.0 != 0;
            let err = if lparam.0 != 0 {
                Some(*Box::from_raw(lparam.0 as *mut String))
            } else {
                None
            };
            INSTALL_ERR_MSG.with(|m| *m.borrow_mut() = err.clone());
            WIZARD.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(wiz) = guard.as_mut() {
                        wiz.installing = false;
                        wiz.installed_ok = ok;
                        if let Some(e) = &err {
                            set_text(wiz.lbl_status, &format!("Error: {e}"));
                        }
                        wiz.show_page(2);
                    }
                }
            });
            if let Some(e) = err {
                msg_box(
                    hwnd,
                    APP_NAME,
                    &format!("Error durante la instalación:\n\n{e}"),
                    MB_OK | MB_ICONERROR,
                );
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            let mut can_close = true;
            WIZARD.with(|cell| {
                if let Ok(guard) = cell.try_borrow() {
                    if let Some(wiz) = guard.as_ref() {
                        can_close = !wiz.installing;
                    }
                }
            });
            if can_close {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            WIZARD.with(|cell| {
                if let Some(wiz) = cell.borrow_mut().take() {
                    let _ = DeleteObject(wiz.font_regular);
                    let _ = DeleteObject(wiz.font_title);
                }
            });
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn do_uninstall() {
    let res = msg_box(
        HWND::default(),
        APP_NAME,
        &format!("¿Deseas desinstalar por completo {APP_NAME} y eliminar sus índices?"),
        MB_YESNO | MB_ICONQUESTION,
    );
    if res != IDYES {
        return;
    }

    let install_dir = get_reg_sz(HKEY_LOCAL_MACHINE, UNINSTALL_REG_KEY, "InstallLocation")
        .unwrap_or_else(|| DEFAULT_INSTALL_DIR.to_string());
    let svc_path = PathBuf::from(&install_dir).join("ntfs-index-service.exe");
    let _ = run_hidden("taskkill", &["/F", "/IM", "desktop-search-ui.exe"]);
    if svc_path.exists() {
        let _ = run_hidden(&svc_path.to_string_lossy(), &["uninstall", "--purge-config"]);
    }
    stop_running_processes();

    let _ = fs::remove_file(START_MENU_SHORTCUT);
    let _ = fs::remove_file(desktop_shortcut_path());
    delete_reg_value(HKEY_LOCAL_MACHINE, RUN_REG_KEY, "DesktopSearchUI");
    unsafe {
        let w_key = to_wide(UNINSTALL_REG_KEY);
        let _ = RegDeleteTreeW(HKEY_LOCAL_MACHINE, PCWSTR(w_key.as_ptr()));
    }

    let cleanup = format!("ping 127.0.0.1 -n 2 > nul & rd /s /q \"{install_dir}\"");
    let _ = Command::new("cmd")
        .args(["/C", &cleanup])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();

    msg_box(
        HWND::default(),
        APP_NAME,
        &format!("{APP_NAME} se desinstaló correctamente."),
        MB_OK | MB_ICONINFORMATION,
    );
}

fn run_wizard() -> windows::core::Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let icc = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_PROGRESS_CLASS,
        };
        let _ = InitCommonControlsEx(&icc);

        let hinst = GetModuleHandleW(None)?;
        let app_icon_big = LoadImageW(
            hinst,
            PCWSTR(std::ptr::without_provenance(1)),
            IMAGE_ICON,
            GetSystemMetrics(SM_CXICON),
            GetSystemMetrics(SM_CYICON),
            LR_DEFAULTCOLOR,
        )
        .ok()
        .map(|h| HICON(h.0))
        .unwrap_or_default();
        let app_icon_sm = LoadImageW(
            hinst,
            PCWSTR(std::ptr::without_provenance(1)),
            IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            LR_DEFAULTCOLOR,
        )
        .ok()
        .map(|h| HICON(h.0))
        .unwrap_or(app_icon_big);

        let cls = w!("AppSetupWizard");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            hIcon: app_icon_big,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hbrBackground: GetSysColorBrush(COLOR_WINDOW),
            lpszClassName: cls,
            ..Default::default()
        };
        RegisterClassW(&wc);

        let ww = 540;
        let wh = 420;
        let x = (GetSystemMetrics(SM_CXSCREEN) - ww) / 2;
        let y = (GetSystemMetrics(SM_CYSCREEN) - wh) / 2;

        let hwnd = CreateWindowExW(
            Default::default(),
            cls,
            w!("Instalador — JustFind"),
            WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_VISIBLE,
            x,
            y,
            ww,
            wh,
            None,
            None,
            hinst,
            None,
        )?;
        if !app_icon_big.0.is_null() {
            let _ = SendMessageW(
                hwnd,
                WM_SETICON,
                WPARAM(ICON_BIG as usize),
                LPARAM(app_icon_big.0 as isize),
            );
        }
        if !app_icon_sm.0.is_null() {
            let _ = SendMessageW(
                hwnd,
                WM_SETICON,
                WPARAM(ICON_SMALL as usize),
                LPARAM(app_icon_sm.0 as isize),
            );
        }

        let font_regular = CreateFontW(
            -14,
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            0,
            0,
            0,
            (DEFAULT_PITCH.0 | FF_SWISS.0) as u32,
            w!("Segoe UI"),
        );
        let font_title = CreateFontW(
            -20,
            0,
            0,
            0,
            FW_SEMIBOLD.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            0,
            0,
            0,
            (DEFAULT_PITCH.0 | FF_SWISS.0) as u32,
            w!("Segoe UI"),
        );

        let make_ctrl = |class: PCWSTR,
                         text: &str,
                         style: windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE,
                         ex: windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE,
                         cx: i32,
                         cy: i32,
                         cw: i32,
                         ch: i32,
                         id: usize,
                         font: HFONT|
         -> windows::core::Result<HWND> {
            let wt = to_wide(text);
            let h = CreateWindowExW(
                ex,
                class,
                PCWSTR(wt.as_ptr()),
                WS_CHILD | style,
                cx,
                cy,
                cw,
                ch,
                hwnd,
                windows::Win32::UI::WindowsAndMessaging::HMENU(id as *mut _),
                hinst,
                None,
            )?;
            SendMessageW(h, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
            Ok(h)
        };

        let lbl_title = make_ctrl(w!("STATIC"), "", WS_VISIBLE, Default::default(), 24, 18, 476, 28, 0, font_title)?;
        let lbl_subtitle = make_ctrl(w!("STATIC"), "", WS_VISIBLE, Default::default(), 24, 48, 476, 22, 0, font_regular)?;

        // Page 0: Terms & Conditions
        let edit_terms = make_ctrl(
            w!("EDIT"),
            TERMS_TEXT,
            WS_BORDER | WS_VSCROLL | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE((ES_MULTILINE | ES_READONLY) as u32),
            WS_EX_CLIENTEDGE,
            24,
            82,
            476,
            200,
            0,
            font_regular,
        )?;
        let chk_accept = make_ctrl(
            w!("BUTTON"),
            "Acepto los términos y condiciones",
            WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_AUTOCHECKBOX as u32),
            Default::default(),
            24,
            294,
            320,
            24,
            ID_CHK_ACCEPT,
            font_regular,
        )?;

        // Page 1: Destination folder & options
        let default_dir = get_reg_sz(HKEY_LOCAL_MACHINE, UNINSTALL_REG_KEY, "InstallLocation")
            .unwrap_or_else(|| DEFAULT_INSTALL_DIR.to_string());
        let lbl_path = make_ctrl(
            w!("STATIC"),
            "Carpeta de destino (puedes elegir disco C:, D:, etc.):",
            Default::default(),
            Default::default(),
            24,
            90,
            476,
            20,
            0,
            font_regular,
        )?;
        let edit_path = make_ctrl(
            w!("EDIT"),
            &default_dir,
            WS_BORDER | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            WS_EX_CLIENTEDGE,
            24,
            116,
            372,
            28,
            ID_EDIT_PATH,
            font_regular,
        )?;
        let btn_browse = make_ctrl(
            w!("BUTTON"),
            "Examinar...",
            WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_PUSHBUTTON as u32),
            Default::default(),
            404,
            115,
            96,
            30,
            ID_BTN_BROWSE,
            font_regular,
        )?;
        let chk_start_menu = make_ctrl(
            w!("BUTTON"),
            "Crear acceso directo en el Menú Inicio",
            WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_AUTOCHECKBOX as u32),
            Default::default(),
            24,
            168,
            400,
            24,
            ID_CHK_START_MENU,
            font_regular,
        )?;
        let chk_desktop = make_ctrl(
            w!("BUTTON"),
            "Crear acceso directo en el Escritorio",
            WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_AUTOCHECKBOX as u32),
            Default::default(),
            24,
            198,
            400,
            24,
            ID_CHK_DESKTOP,
            font_regular,
        )?;
        let chk_autostart = make_ctrl(
            w!("BUTTON"),
            "Iniciar automáticamente con Windows (en segundo plano)",
            WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_AUTOCHECKBOX as u32),
            Default::default(),
            24,
            228,
            440,
            24,
            ID_CHK_AUTOSTART,
            font_regular,
        )?;
        set_checked(chk_start_menu, true);
        set_checked(chk_desktop, true);
        set_checked(chk_autostart, true);

        // Page 2: Progress & Finish
        let lbl_status = make_ctrl(
            w!("STATIC"),
            "Preparando instalación...",
            Default::default(),
            Default::default(),
            24,
            110,
            476,
            24,
            0,
            font_regular,
        )?;
        let progress = make_ctrl(
            PROGRESS_CLASSW,
            "",
            Default::default(),
            Default::default(),
            24,
            144,
            476,
            24,
            0,
            font_regular,
        )?;
        SendMessageW(progress, PBM_SETRANGE32, WPARAM(0), LPARAM(100));

        let chk_launch = make_ctrl(
            w!("BUTTON"),
            "Iniciar al finalizar",
            WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_AUTOCHECKBOX as u32),
            Default::default(),
            24,
            196,
            400,
            24,
            ID_CHK_LAUNCH,
            font_regular,
        )?;
        set_checked(chk_launch, true);

        // Footer buttons
        let btn_back = make_ctrl(
            w!("BUTTON"),
            "< Atrás",
            WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_PUSHBUTTON as u32),
            Default::default(),
            204,
            336,
            92,
            30,
            ID_BTN_BACK,
            font_regular,
        )?;
        let btn_next = make_ctrl(
            w!("BUTTON"),
            "Siguiente >",
            WS_VISIBLE | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
            Default::default(),
            306,
            336,
            96,
            30,
            ID_BTN_NEXT,
            font_regular,
        )?;
        let btn_cancel = make_ctrl(
            w!("BUTTON"),
            "Cancelar",
            WS_VISIBLE | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_PUSHBUTTON as u32),
            Default::default(),
            412,
            336,
            88,
            30,
            ID_BTN_CANCEL,
            font_regular,
        )?;

        let mut state = WizardState {
            page: 0,
            installing: false,
            installed_ok: false,
            install_dir: default_dir,
            create_start_menu: true,
            create_desktop: true,
            auto_start: true,
            font_regular,
            font_title,
            lbl_title,
            lbl_subtitle,
            edit_terms,
            chk_accept,
            lbl_path,
            edit_path,
            btn_browse,
            chk_start_menu,
            chk_desktop,
            chk_autostart,
            lbl_status,
            progress,
            chk_launch,
            btn_back,
            btn_next,
            btn_cancel,
        };
        state.show_page(0);
        WIZARD.with(|cell| *cell.borrow_mut() = Some(state));

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        Ok(())
    }
}

fn do_quick_update() -> Result<(), String> {
    let install_dir = get_reg_sz(HKEY_LOCAL_MACHINE, UNINSTALL_REG_KEY, "InstallLocation")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_INSTALL_DIR.to_string());
    let dest = PathBuf::from(&install_dir);
    fs::create_dir_all(&dest).map_err(|e| format!("No se pudo acceder a {install_dir}: {e}"))?;

    stop_running_processes();

    let svc_path = dest.join("ntfs-index-service.exe");
    let ui_path = dest.join("desktop-search-ui.exe");
    let uninst_path = dest.join("FileSearch-Uninstall.exe");

    fs::write(&svc_path, SERVICE_EXE)
        .map_err(|e| format!("No se pudo actualizar ntfs-index-service.exe: {e}"))?;
    fs::write(&ui_path, UI_EXE)
        .map_err(|e| format!("No se pudo actualizar desktop-search-ui.exe: {e}"))?;
    if let Ok(self_exe) = std::env::current_exe() {
        if self_exe != uninst_path {
            let _ = fs::copy(&self_exe, &uninst_path);
        }
    }

    // Re-register/start service (preserves user's %AppData%\NtfsFileSearch\config.toml & shortcuts)
    if !run_hidden(&svc_path.to_string_lossy(), &["install"]) {
        let _ = run_hidden("sc", &["start", "NtfsIndexService"]);
    }
    set_reg_sz(HKEY_LOCAL_MACHINE, UNINSTALL_REG_KEY, "DisplayVersion", APP_VERSION);

    // Relaunch updated UI cleanly
    let _ = Command::new(&ui_path)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
    Ok(())
}

fn main() {
    let is_uninstall = std::env::args().any(|a| a == "--uninstall");
    let is_update = std::env::args().any(|a| a == "--update");
    if is_uninstall {
        do_uninstall();
    } else if is_update {
        if let Err(e) = do_quick_update() {
            msg_box(
                HWND::default(),
                APP_NAME,
                &format!("No se pudo completar la actualización:\n\n{e}"),
                MB_OK | MB_ICONERROR,
            );
        }
    } else if let Err(e) = run_wizard() {
        msg_box(
            HWND::default(),
            APP_NAME,
            &format!("No se pudo abrir el instalador:\n\n{e}"),
            MB_OK | MB_ICONERROR,
        );
    }
}
