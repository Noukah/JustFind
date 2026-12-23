#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod color_picker;
mod icons;
mod metadata;
mod pipe_client;
mod renderer;
mod shell_win32;
mod vsync;

use file_index_core::ipc::{ClientRequest, FilterKind, ServiceEvent, SortColumn, SortOrder};
use desktop_search_ui::config::{
    hex_to_hsv, hsv_to_hex, AppConfig, HotkeyConfig, TableColumn, ThemePreset,
};
use desktop_search_ui::i18n::{resolve_strings, Strings};
use desktop_search_ui::shortcuts::{resolve_shortcut, KeyEvent, LogicalKey, ShortcutCommand};
use desktop_search_ui::state::{
    join_row_path, AppState, FloatingEntranceStyle, RowActionFocus, UiAction, WindowMode,
    FLOATING_MAX_ROWS, FLOATING_W,
};
use metadata::{MetadataCache, WM_METADATA_READY};
use pipe_client::{PipeClient, PipeMsg, WM_PIPE_EVENT};
use renderer::{default_main_size, HitTarget, Renderer};
use vsync::{VsyncPacer, WM_VSYNC_TICK};
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem};
use tray_icon::{TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows::core::w;
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, GetDpiForWindow, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, VK_APPS, VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN,
    VK_END, VK_ESCAPE, VK_F10, VK_F11, VK_F5, VK_HOME, VK_LEFT, VK_MENU, VK_NEXT, VK_OEM_COMMA,
    VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect, GetMessageW,
    GetSystemMetrics, GetWindowRect, IsIconic, IsWindowVisible, IsZoomed, KillTimer, LoadCursorW,
    PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SendMessageW,
    SetCursor, SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow, TranslateMessage,
    CS_DBLCLKS, HTBOTTOMRIGHT, HWND_BROADCAST, IDC_ARROW, IDC_SIZEWE, MINMAXINFO, MSG,
    SC_MAXIMIZE, SC_RESTORE, SIZE_MAXIMIZED, SIZE_MINIMIZED, SIZE_RESTORED, SM_CXSCREEN,
    SM_CXVIRTUALSCREEN, SM_CYSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    SWP_NOZORDER, SW_HIDE, SW_SHOW, SW_SHOWMAXIMIZED, WM_CHAR, WM_CLOSE, WM_DESTROY,
    WM_GETMINMAXINFO, WM_HOTKEY, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCHITTEST, WM_PAINT, WM_RBUTTONUP, WM_SETFOCUS,
    WM_SIZE, WM_SYSCHAR, WM_SYSCOMMAND, WM_SYSKEYDOWN, WM_TIMER, WM_USER, WNDCLASSW,
    WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_OVERLAPPEDWINDOW,
    WS_POPUP,
};

const WM_TRAY_WAKE: u32 = WM_USER + 4;
const CARET_TIMER_ID: usize = 2;
const REFRESH_TIMER_ID: usize = 3;
const META_TIMER_ID: usize = 4;
const COPY_TOAST_TIMER_ID: usize = 5;

struct UiRuntime {
    hwnd: HWND,
    floating_hwnd: HWND,
    dpi: f32,
    width_dip: f32,
    height_dip: f32,
    floating_x: i32,
    floating_y: i32,
    hover: HitTarget,
    dragging_scrollbar: bool,
    dragging_h_scrollbar: bool,
    dragging_col_div: Option<usize>,
    drag_col_header: Option<(TableColumn, f32)>,
    drag_col_reordering: bool,
    dragging_sv_pad: bool,
    dragging_hue_bar: bool,
    wheel_accum: i32,
    query_in_flight: bool,
    pending_scroll_query: bool,
    dirty_index_refresh: bool,
    pending_total_entries: Option<u64>,
    last_user_activity: Instant,
    copy_toast_until: Option<Instant>,
    anim_last_tick: Option<Instant>,
    suppress_focus_loss: bool,
    restore_msg: u32,
    config_path: PathBuf,
    config: AppConfig,
    strings: &'static Strings,
    state: AppState,
    renderer: Renderer,
    pipe: PipeClient,
    meta: MetadataCache,
    vsync: VsyncPacer,
    _tray: Option<TrayIcon>,
    tray_menu_rx: Receiver<MenuEvent>,
    tray_icon_rx: Receiver<TrayIconEvent>,
    tray_id_open: MenuId,
    tray_id_float: MenuId,
    tray_id_exit: MenuId,
}

thread_local! {
    static RUNTIME: RefCell<Option<UiRuntime>> = const { RefCell::new(None) };
}

impl UiRuntime {
    fn scale(&self) -> f32 {
        self.dpi / 96.0
    }

    fn is_copy_toast_active(&self) -> bool {
        self.copy_toast_until
            .map(|until| Instant::now() < until)
            .unwrap_or(false)
    }

    fn trigger_copy_toast(&mut self) {
        self.copy_toast_until = Some(Instant::now() + Duration::from_millis(1600));
        unsafe {
            SetTimer(self.hwnd, COPY_TOAST_TIMER_ID, 1650, None);
        }
        self.invalidate();
    }

    fn invalidate(&mut self) {
        if self.state.mode == WindowMode::FloatingBar {
            self.height_dip = self.state.anim_height;
            let copied_toast = self.is_copy_toast_active();
            self.renderer.paint_floating_layered(
                self.floating_hwnd,
                self.floating_x,
                self.floating_y,
                self.dpi,
                &self.state,
                &self.config,
                self.strings,
                &self.meta,
                copied_toast,
                self.hover,
            );
        } else {
            unsafe {
                let _ = InvalidateRect(self.hwnd, None, false);
            }
        }
    }

    fn start_anim_timer(&mut self) {
        self.anim_last_tick = Some(Instant::now());
        self.vsync.set_active(true, self.hwnd);
    }

    fn stop_anim_timer(&mut self) {
        self.anim_last_tick = None;
        self.vsync.set_active(false, self.hwnd);
    }

    fn reset_caret_blink(&mut self) {
        self.state.caret_visible = true;
        unsafe {
            SetTimer(self.hwnd, CARET_TIMER_ID, 530, None);
        }
    }

    fn stop_caret_blink(&mut self) {
        self.state.caret_visible = false;
        unsafe {
            let _ = KillTimer(self.hwnd, CARET_TIMER_ID);
        }
    }

    fn dispatch_query(&mut self) {
        let limit = match self.state.mode {
            WindowMode::FloatingBar => FLOATING_MAX_ROWS as u32,
            _ => 64,
        };
        let omit_patterns = if self.config.omit_noisy_paths {
            self.config.omission_patterns.clone()
        } else {
            Vec::new()
        };
        self.query_in_flight = true;
        self.pending_scroll_query = false;
        self.pipe.send(ClientRequest::Query {
            gen_id: self.state.query_gen,
            text: self.state.query.clone(),
            offset: self.state.scroll_offset,
            limit,
            filter: self.state.filter,
            sort_col: self.state.sort_col,
            sort_order: self.state.sort_order,
            omit_patterns,
        });
    }

    /// Backpressure-driven live scroll: never cancels an in-flight scroll query;
    /// if a reply is already in flight, marks `pending_scroll_query` so the latest
    /// `scroll_offset` is dispatched the instant the current reply renders.
    fn request_scroll_query(&mut self) {
        self.last_user_activity = Instant::now();
        if !self.query_in_flight {
            self.dispatch_query();
        } else {
            self.pending_scroll_query = true;
        }
        self.invalidate();
    }

    fn arm_index_refresh_debounce(&mut self) {
        self.dirty_index_refresh = true;
        unsafe {
            SetTimer(self.hwnd, REFRESH_TIMER_ID, 350, None);
        }
    }

    fn request_visible_metadata(&self) {
        if self.state.mode == WindowMode::Hidden || self.state.rows.is_empty() {
            return;
        }
        let paths: Vec<String> = self.state.rows.iter().map(join_row_path).collect();
        self.meta.request_visible(paths);
    }

    fn schedule_visible_metadata(&self) {
        if self.state.mode == WindowMode::Hidden || self.state.rows.is_empty() {
            return;
        }
        if self.dragging_scrollbar || self.last_user_activity.elapsed() < Duration::from_millis(90)
        {
            unsafe {
                SetTimer(self.hwnd, META_TIMER_ID, 90, None);
            }
        } else {
            self.request_visible_metadata();
        }
    }

    fn sort_visible_by_metadata_if_needed(&mut self) {
        let order = self.state.sort_order;
        let meta = &self.meta;
        match self.state.sort_col {
            SortColumn::Modified => {
                self.state.rows.sort_by(|a, b| {
                    let ma = meta.get(&join_row_path(a)).unwrap_or_default();
                    let mb = meta.get(&join_row_path(b)).unwrap_or_default();
                    let ord = ma.cmp(&mb);
                    match order {
                        SortOrder::Asc => ord,
                        SortOrder::Desc => ord.reverse(),
                    }
                });
            }
            SortColumn::Size => {
                self.state.rows.sort_by(|a, b| {
                    let sa = if a.is_dir {
                        None
                    } else {
                        meta.get_meta(&join_row_path(a)).and_then(|m| m.size_bytes)
                    };
                    let sb = if b.is_dir {
                        None
                    } else {
                        meta.get_meta(&join_row_path(b)).and_then(|m| m.size_bytes)
                    };
                    let ord = sa.cmp(&sb).then_with(|| a.name.cmp(&b.name));
                    match order {
                        SortOrder::Asc => ord,
                        SortOrder::Desc => ord.reverse(),
                    }
                });
            }
            _ => {}
        }
    }

    fn set_capturing_hotkey(&mut self, capturing: bool) {
        if self.state.capturing_hotkey == capturing {
            return;
        }
        self.state.capturing_hotkey = capturing;
        if capturing {
            self.state.capturing_open_main_hotkey = false;
            shell_win32::unregister_global_hotkey(self.hwnd);
        } else {
            let _ = shell_win32::register_global_hotkey(self.hwnd, &self.config.hotkey);
        }
        self.invalidate();
    }

    fn set_capturing_open_main_hotkey(&mut self, capturing: bool) {
        if self.state.capturing_open_main_hotkey == capturing {
            return;
        }
        if capturing && self.state.capturing_hotkey {
            self.set_capturing_hotkey(false);
        }
        self.state.capturing_open_main_hotkey = capturing;
        self.invalidate();
    }

    fn apply_new_open_main_hotkey(&mut self, new_cfg: HotkeyConfig) {
        self.config.open_main_hotkey = new_cfg;
        let _ = self.config.save_to(&self.config_path);
        self.state.capturing_open_main_hotkey = false;
        self.state.status_error = None;
        self.invalidate();
    }

    fn apply_new_hotkey(&mut self, new_cfg: HotkeyConfig) {
        shell_win32::unregister_global_hotkey(self.hwnd);
        match shell_win32::register_global_hotkey(self.hwnd, &new_cfg) {
            Ok(()) => {
                self.config.hotkey = new_cfg;
                let _ = self.config.save_to(&self.config_path);
                self.state.status_error = None;
            }
            Err(e) => {
                // Re-register previous hotkey so user isn't left without one
                let _ = shell_win32::register_global_hotkey(self.hwnd, &self.config.hotkey);
                self.state.status_error = Some(format!(
                    "Atajo {} ocupado ({e})",
                    new_cfg.display_label()
                ));
            }
        }
        self.state.capturing_hotkey = false;
        self.invalidate();
    }

    fn sync_client_size(&mut self) {
        unsafe {
            let mut rc = RECT::default();
            if GetClientRect(self.hwnd, &mut rc).is_ok() {
                self.dpi = GetDpiForWindow(self.hwnd) as f32;
                let s = self.scale();
                let cw = (rc.right - rc.left).max(1) as u32;
                let ch = (rc.bottom - rc.top).max(1) as u32;
                self.width_dip = cw as f32 / s;
                self.height_dip = ch as f32 / s;
                self.renderer.resize(cw, ch, self.dpi);
            }
        }
    }

    fn capture_main_window_geometry(&mut self) {
        unsafe {
            if !IsWindowVisible(self.hwnd).as_bool() || IsIconic(self.hwnd).as_bool() {
                return;
            }
            let zoomed = IsZoomed(self.hwnd).as_bool();
            let mut next = self.config.main_window.clone();
            next.maximized = zoomed;
            if !zoomed {
                let mut wr = RECT::default();
                if GetWindowRect(self.hwnd, &mut wr).is_ok() {
                    next.x = Some(wr.left);
                    next.y = Some(wr.top);
                }
                let w_dip = self.width_dip.round().max(520.0) as u32;
                let h_dip = self.height_dip.round().max(360.0) as u32;
                next.width_dip = Some(w_dip);
                next.height_dip = Some(h_dip);
            }
            if next != self.config.main_window {
                self.config.main_window = next;
                let _ = self.config.save_to(&self.config_path);
            }
        }
    }

    fn apply_action(&mut self, action: UiAction) {
        match action {
            UiAction::None => {}
            UiAction::HideWindow => unsafe {
                self.capture_main_window_geometry();
                self.stop_anim_timer();
                let _ = KillTimer(self.hwnd, CARET_TIMER_ID);
                let _ = ShowWindow(self.floating_hwnd, SW_HIDE);
                let _ = ShowWindow(self.hwnd, SW_HIDE);
                self.renderer.release_floating_surface();
                shell_win32::trim_working_set();
            },
            UiAction::ShowMainWindow => {
                self.suppress_focus_loss = true;
                unsafe {
                    let _ = ShowWindow(self.floating_hwnd, SW_HIDE);
                }
                let (def_w, def_h) = default_main_size();
                let mw = self
                    .config
                    .main_window
                    .width_dip
                    .map(|v| (v as f32).max(520.0))
                    .unwrap_or(def_w);
                let mh = self
                    .config
                    .main_window
                    .height_dip
                    .map(|v| (v as f32).max(360.0))
                    .unwrap_or(def_h);
                self.dpi = unsafe { GetDpiForWindow(self.hwnd) as f32 };
                let s = self.scale();
                let mut wr = RECT {
                    left: 0,
                    top: 0,
                    right: (mw * s).round() as i32,
                    bottom: (mh * s).round() as i32,
                };
                unsafe {
                    let _ = AdjustWindowRectExForDpi(
                        &mut wr,
                        WS_OVERLAPPEDWINDOW,
                        false,
                        WS_EX_APPWINDOW,
                        self.dpi as u32,
                    );
                }
                let outer_w = wr.right - wr.left;
                let outer_h = wr.bottom - wr.top;
                let (cx, cy) = unsafe {
                    let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
                    let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
                    let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
                    let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
                    let saved_ok = match (self.config.main_window.x, self.config.main_window.y) {
                        (Some(sx), Some(sy)) => {
                            sx + outer_w > vx + 60
                                && sx < vx + vw - 60
                                && sy + 40 > vy
                                && sy < vy + vh - 60
                        }
                        _ => false,
                    };
                    if saved_ok {
                        (
                            self.config.main_window.x.unwrap(),
                            self.config.main_window.y.unwrap(),
                        )
                    } else {
                        (
                            ((GetSystemMetrics(SM_CXSCREEN) - outer_w) / 2).max(20),
                            ((GetSystemMetrics(SM_CYSCREEN) - outer_h) / 2).max(20),
                        )
                    }
                };
                shell_win32::clear_card_region(self.hwnd);
                shell_win32::set_window_chrome(self.hwnd, true, self.config.theme_preset.is_dark());
                shell_win32::enable_dwm_rounded_corners(self.hwnd);
                shell_win32::set_taskbar_visible(self.hwnd, true);
                unsafe {
                    let _ = SetWindowPos(
                        self.hwnd,
                        HWND::default(),
                        cx,
                        cy,
                        outer_w,
                        outer_h,
                        SWP_NOZORDER,
                    );
                    if self.config.main_window.maximized {
                        self.state.maximized = true;
                        let _ = ShowWindow(self.hwnd, SW_SHOWMAXIMIZED);
                    } else {
                        self.state.maximized = false;
                        let _ = ShowWindow(self.hwnd, SW_SHOW);
                    }
                    let _ = SetForegroundWindow(self.hwnd);
                }
                self.sync_client_size();
                self.suppress_focus_loss = false;
                self.state.focused = true;
                self.reset_caret_blink();
                self.dispatch_query();
                self.invalidate();
            }
            UiAction::ShowFloatingBar { focus } => {
                self.suppress_focus_loss = true;
                self.capture_main_window_geometry();
                unsafe {
                    let _ = ShowWindow(self.hwnd, SW_HIDE);
                }
                self.dpi = unsafe { GetDpiForWindow(self.floating_hwnd) as f32 };
                let s = self.scale();
                let card_h = self.state.anim_height;
                self.width_dip = FLOATING_W;
                self.height_dip = card_h;
                let pw = (FLOATING_W * s).round() as i32;
                let (cx, cy) = unsafe {
                    (
                        (GetSystemMetrics(SM_CXSCREEN) - pw) / 2,
                        (GetSystemMetrics(SM_CYSCREEN) / 4).max(60),
                    )
                };
                self.floating_x = cx;
                self.floating_y = cy;
                self.state.focused = focus;
                self.invalidate();
                if focus {
                    shell_win32::force_foreground_topmost(self.floating_hwnd);
                } else {
                    unsafe {
                        let _ = ShowWindow(self.floating_hwnd, SW_SHOW);
                    }
                }
                self.suppress_focus_loss = false;
                if focus {
                    self.reset_caret_blink();
                }
                self.start_anim_timer();
                self.dispatch_query();
                self.invalidate();
            }
            UiAction::FocusFloatingBar => {
                shell_win32::force_foreground_topmost(self.floating_hwnd);
                self.reset_caret_blink();
                self.invalidate();
            }
            UiAction::QueryChanged => {
                self.last_user_activity = Instant::now();
                self.reset_caret_blink();
                self.start_anim_timer();
                self.dispatch_query();
                self.invalidate();
            }
        }
    }

    fn launch_selected(&mut self) {
        if let Some(path) = self.state.selected_full_path() {
            match shell_win32::open_file(self.hwnd, &path) {
                Ok(()) => {
                    let act = self.state.on_launch_result(true, None);
                    self.apply_action(act);
                }
                Err(msg) => {
                    let act = self.state.on_launch_result(false, Some(msg));
                    self.apply_action(act);
                }
            }
            self.invalidate();
        }
    }

    fn handle_pipe_messages(&mut self) {
        while let Ok(msg) = self.pipe.msg_rx.try_recv() {
            match msg {
                PipeMsg::Connected => {
                    self.state.connected = true;
                    self.state.status_error = None;
                    self.dispatch_query();
                }
                PipeMsg::Disconnected => {
                    self.state.connected = false;
                    self.query_in_flight = false;
                    self.pending_scroll_query = false;
                }
                PipeMsg::Event(ev) => match ev {
                    ServiceEvent::StatusReply {
                        total_entries,
                        scanning,
                        paused,
                        index_gen,
                    } => {
                        self.state.total_entries = total_entries;
                        self.state.scanning = scanning;
                        if !scanning {
                            self.state.scanning_drives_mask = 0;
                        }
                        self.state.paused = paused;
                        self.state.index_gen = index_gen;
                    }
                    ServiceEvent::ScanProgress {
                        drive,
                        percent,
                        entries,
                    } => {
                        self.state.on_scan_progress(drive, percent, entries);
                    }
                    ServiceEvent::IndexChanged {
                        total_entries,
                        index_gen,
                    } => {
                        // Buffer total_entries and do NOT wipe MetadataCache: applied smoothly
                        // once the 350 ms debounce expires so neither dates nor Info bar flicker.
                        self.pending_total_entries = Some(total_entries);
                        self.state.index_gen = index_gen;
                        if self.state.mode != WindowMode::Hidden {
                            self.arm_index_refresh_debounce();
                        }
                    }
                    ServiceEvent::QueryResult {
                        gen_id,
                        total_matches,
                        rows,
                    } => {
                        if gen_id == self.state.query_gen {
                            self.state.total_matches = total_matches;
                            self.state.rows = rows;
                            let vis = self.renderer.visible_rows.max(1) as u64;
                            let max_off = total_matches.saturating_sub(vis).min(u32::MAX as u64) as u32;
                            if self.state.scroll_offset > max_off {
                                self.state.scroll_offset = max_off;
                            }
                            self.schedule_visible_metadata();
                            self.sort_visible_by_metadata_if_needed();
                            if self.state.selected_row >= self.state.rows.len() {
                                self.state.selected_row = 0;
                            }
                            if self.state.sync_floating_height() {
                                self.start_anim_timer();
                            }
                            self.query_in_flight = false;
                            if self.pending_scroll_query {
                                self.dispatch_query();
                            }
                        }
                    }
                    ServiceEvent::Error { message } => {
                        self.state.status_error = Some(message);
                    }
                },
            }
        }
        self.invalidate();
    }

    fn handle_click(&mut self, dip_x: f32, dip_y: f32, double: bool) {
        let hit = self.renderer.hit_test(dip_x, dip_y);
        match hit {
            HitTarget::MenuHeader(idx) => {
                self.state.settings_open = false;
                self.state.capturing_hotkey = false;
                self.state.open_menu = if self.state.open_menu == Some(idx) {
                    None
                } else {
                    self.state.anim_overlay_alpha = 0.0;
                    Some(idx)
                };
                self.start_anim_timer();
                self.invalidate();
            }
            HitTarget::MenuItem(m, i) => {
                self.state.open_menu = None;
                match (m, i) {
                    (0, 0) => self.launch_selected(),
                    (0, 1) => self.pipe.send(ClientRequest::Rescan),
                    (0, 2) => {
                        self.state.mode = WindowMode::Hidden;
                        self.apply_action(UiAction::HideWindow);
                    }
                    (0, 3) => {
                        self.capture_main_window_geometry();
                        unsafe { PostQuitMessage(0) }
                    }
                    (1, 0) => {
                        let act = self.state.on_global_hotkey();
                        self.apply_action(act);
                    }
                    (1, 1) => self.toggle_maximize(),
                    (1, 2) => {
                        self.config.show_col_size = !self.config.show_col_size;
                        let _ = self.config.save_to(&self.config_path);
                    }
                    (1, 3) => {
                        self.config.show_col_type = !self.config.show_col_type;
                        let _ = self.config.save_to(&self.config_path);
                    }
                    (2, 0) => self.set_filter(FilterKind::All),
                    (2, 1) => self.set_filter(FilterKind::FoldersOnly),
                    (2, 2) => self.set_filter(FilterKind::FilesOnly),
                    (2, 3) => self.set_filter(FilterKind::Images),
                    (2, 4) => self.set_filter(FilterKind::Documents),
                    (2, 5) => self.set_filter(FilterKind::Media),
                    (2, 6) => self.set_filter(FilterKind::Archives),
                    (2, 7) => self.set_filter(FilterKind::Code),
                    (2, 8) => self.set_filter(FilterKind::Executables),
                    (2, 9) => {
                        self.config.omit_noisy_paths = !self.config.omit_noisy_paths;
                        let _ = self.config.save_to(&self.config_path);
                        self.state.query_gen += 1;
                        self.state.scroll_offset = 0;
                        self.state.selected_row = 0;
                        self.state.has_user_selection = false;
                        self.dispatch_query();
                    }
                    (3, 0) => self.state.settings_open = true,
                    (3, 1) => {
                        let next = !self.state.paused;
                        self.state.paused = next;
                        self.pipe.send(ClientRequest::SetPaused(next));
                    }
                    _ => {}
                }
                self.invalidate();
            }
            HitTarget::BtnMore => {
                self.state.open_menu = None;
                self.state.info_menu_open = false;
                self.state.settings_open = !self.state.settings_open;
                if self.state.settings_open {
                    self.state.anim_overlay_alpha = 0.0;
                    self.start_anim_timer();
                }
                self.invalidate();
            }
            HitTarget::BtnClear => {
                let act = self.state.on_clear_button();
                self.apply_action(act);
            }
            HitTarget::ColHeader(col) => {
                self.drag_col_header = Some((col, dip_x));
                self.drag_col_reordering = false;
                self.renderer.drag_col_drop_slot = None;
                unsafe {
                    SetCapture(self.hwnd);
                }
            }
            HitTarget::ColDivider(div_idx) => {
                self.dragging_col_div = Some(div_idx);
                unsafe {
                    SetCapture(self.hwnd);
                }
            }
            HitTarget::ScrollbarTrack | HitTarget::ScrollbarThumb => {
                self.dragging_scrollbar = true;
                let cap_hwnd = if self.state.mode == WindowMode::FloatingBar {
                    self.floating_hwnd
                } else {
                    self.hwnd
                };
                unsafe {
                    SetCapture(cap_hwnd);
                }
                self.scroll_to_dip_y(dip_y);
            }
            HitTarget::HScrollbarTrack | HitTarget::HScrollbarThumb => {
                self.dragging_h_scrollbar = true;
                unsafe {
                    SetCapture(self.hwnd);
                }
                self.h_scroll_to_dip_x(dip_x);
            }
            HitTarget::OverlayPanel => {}
            HitTarget::OverlayBackdrop => {
                self.state.open_menu = None;
                self.state.settings_open = false;
                self.state.info_menu_open = false;
                self.set_capturing_hotkey(false);
                self.set_capturing_open_main_hotkey(false);
                self.invalidate();
            }
            HitTarget::InfoBarName => {
                if let Some(path) = self.state.selected_full_path() {
                    shell_win32::set_clipboard_text(self.hwnd, &path);
                    self.trigger_copy_toast();
                }
            }
            HitTarget::InfoBarLocation => {
                if let Some(path) = self.state.selected_full_path() {
                    shell_win32::reveal_in_folder(self.hwnd, &path);
                }
            }
            HitTarget::InfoTagToggle(idx) => {
                match idx {
                    0 => self.config.info_tags.file_type = !self.config.info_tags.file_type,
                    1 => self.config.info_tags.size = !self.config.info_tags.size,
                    2 => self.config.info_tags.location = !self.config.info_tags.location,
                    3 => self.config.info_tags.modified = !self.config.info_tags.modified,
                    4 => self.config.info_tags.created = !self.config.info_tags.created,
                    5 => self.config.info_tags.attrs = !self.config.info_tags.attrs,
                    6 => self.config.info_tags.drive = !self.config.info_tags.drive,
                    _ => {}
                }
                let _ = self.config.save_to(&self.config_path);
                self.invalidate();
            }
            HitTarget::RowActionReveal(idx) => {
                self.state.selected_row = idx;
                self.state.has_user_selection = true;
                let h = if self.state.mode == WindowMode::FloatingBar {
                    self.floating_hwnd
                } else {
                    self.hwnd
                };
                if let Some(row) = self.state.rows.get(idx) {
                    let path = join_row_path(row);
                    shell_win32::reveal_in_folder(h, &path);
                }
                self.invalidate();
            }
            HitTarget::RowActionCopy(idx) => {
                self.state.selected_row = idx;
                self.state.has_user_selection = true;
                let h = if self.state.mode == WindowMode::FloatingBar {
                    self.floating_hwnd
                } else {
                    self.hwnd
                };
                if let Some(row) = self.state.rows.get(idx) {
                    let path = join_row_path(row);
                    shell_win32::set_clipboard_text(h, &path);
                    self.trigger_copy_toast();
                }
            }
            HitTarget::ResultRow(idx) => {
                self.state.open_menu = None;
                self.state.selected_row = idx;
                self.state.has_user_selection = true;
                if let Some(row) = self.state.rows.get(idx) {
                    let path = join_row_path(row);
                    if self.meta.get_meta(&path).is_none() {
                        self.meta.request_single(path);
                    }
                }
                self.start_anim_timer();
                if double {
                    self.launch_selected();
                } else {
                    self.invalidate();
                }
            }
            HitTarget::SettingsTheme(preset) => {
                self.config.apply_preset(preset);
                shell_win32::set_window_chrome(
                    self.hwnd,
                    self.state.mode == WindowMode::MainWindow,
                    self.config.is_dark(),
                );
                let _ = self.config.save_to(&self.config_path);
                self.invalidate();
            }
            HitTarget::SettingsColorTarget(tgt) => {
                self.renderer.active_color_target = tgt;
                self.invalidate();
            }
            HitTarget::SettingsColorSvPad => {
                self.dragging_sv_pad = true;
                unsafe {
                    SetCapture(self.hwnd);
                }
                self.apply_sv_pick(dip_x, dip_y);
            }
            HitTarget::SettingsColorHueBar => {
                self.dragging_hue_bar = true;
                unsafe {
                    SetCapture(self.hwnd);
                }
                self.apply_hue_pick(dip_x);
            }
            HitTarget::SettingsColorReset => {
                let reset_preset = if self.config.is_dark() {
                    ThemePreset::DarkUnified
                } else {
                    ThemePreset::LightUnified
                };
                self.config.apply_preset(reset_preset);
                shell_win32::set_window_chrome(
                    self.hwnd,
                    self.state.mode == WindowMode::MainWindow,
                    self.config.is_dark(),
                );
                let _ = self.config.save_to(&self.config_path);
                self.invalidate();
            }
            HitTarget::SettingsToggleRelativeDates => {
                self.config.relative_dates = !self.config.relative_dates;
                let _ = self.config.save_to(&self.config_path);
                self.invalidate();
            }
            HitTarget::SettingsToggleDimWeak => {
                self.config.dim_weak_results = !self.config.dim_weak_results;
                let _ = self.config.save_to(&self.config_path);
                self.invalidate();
            }
            HitTarget::SettingsEntrance(is_center) => {
                self.config.floating_center_expand = is_center;
                self.state.floating_entrance_style = if is_center {
                    FloatingEntranceStyle::CenterExpand
                } else {
                    FloatingEntranceStyle::SpringPop
                };
                let _ = self.config.save_to(&self.config_path);
                self.invalidate();
            }
            HitTarget::SettingsLang(lang) => {
                self.config.language = lang;
                self.strings = resolve_strings(lang);
                let _ = self.config.save_to(&self.config_path);
                self.invalidate();
            }
            HitTarget::SettingsHotkey => {
                let next = !self.state.capturing_hotkey;
                self.set_capturing_hotkey(next);
            }
            HitTarget::SettingsOpenMainHotkey => {
                let next = !self.state.capturing_open_main_hotkey;
                self.set_capturing_open_main_hotkey(next);
            }
            HitTarget::SettingsToggleStartup => {
                self.config.start_with_windows = !self.config.start_with_windows;
                shell_win32::sync_start_with_windows(self.config.start_with_windows);
                let _ = self.config.save_to(&self.config_path);
                self.invalidate();
            }
            HitTarget::SettingsOpenFloating => {
                self.state.settings_open = false;
                self.state.capturing_hotkey = false;
                let act = self.state.on_global_hotkey();
                self.apply_action(act);
            }
            HitTarget::SettingsClose => {
                self.state.settings_open = false;
                self.set_capturing_hotkey(false);
                self.set_capturing_open_main_hotkey(false);
                self.invalidate();
            }
            _ => {
                if self.state.open_menu.is_some() {
                    self.state.open_menu = None;
                    self.invalidate();
                }
            }
        }
    }

    fn apply_sv_pick(&mut self, dip_x: f32, dip_y: f32) {
        let r = self.renderer.sv_rect;
        if r.w <= 1.0 || r.h <= 1.0 {
            return;
        }
        let s = ((dip_x - r.x) / r.w).clamp(0.0, 1.0);
        let v = 1.0 - ((dip_y - r.y) / r.h).clamp(0.0, 1.0);
        let tgt = self.renderer.active_color_target;
        let (h, _, _) = hex_to_hsv(self.config.get_custom_color(tgt));
        self.config.set_custom_color(tgt, hsv_to_hex(h, s, v));
        shell_win32::set_window_chrome(
            self.hwnd,
            self.state.mode == WindowMode::MainWindow,
            self.config.is_dark(),
        );
        self.invalidate();
    }

    fn apply_hue_pick(&mut self, dip_x: f32) {
        let r = self.renderer.hue_rect;
        if r.w <= 1.0 {
            return;
        }
        let h = ((dip_x - r.x) / r.w).clamp(0.0, 1.0) * 359.5;
        let tgt = self.renderer.active_color_target;
        let (_, s, v) = hex_to_hsv(self.config.get_custom_color(tgt));
        self.config.set_custom_color(tgt, hsv_to_hex(h, s.max(0.01), v.max(0.01)));
        shell_win32::set_window_chrome(
            self.hwnd,
            self.state.mode == WindowMode::MainWindow,
            self.config.is_dark(),
        );
        self.invalidate();
    }

    fn resize_col_divider(&mut self, div_idx: usize, dip_x: f32) {
        if div_idx >= self.renderer.col_layout.len() {
            return;
        }
        let (left_col, left_x, _) = self.renderer.col_layout[div_idx];
        let min_l = left_col.min_width();
        let new_left_w = (dip_x - left_x).clamp(min_l, 1200.0).round() as u32;
        self.config.col_widths.set(left_col, new_left_w);
        self.invalidate();
    }

    fn update_col_reorder(&mut self, dip_x: f32) {
        let mut slot = self.renderer.col_layout.len();
        for (idx, &(_, cx, cw)) in self.renderer.col_layout.iter().enumerate() {
            if dip_x < cx + cw * 0.5 {
                slot = idx;
                break;
            }
        }
        if self.renderer.drag_col_drop_slot != Some(slot) {
            self.renderer.drag_col_drop_slot = Some(slot);
            self.invalidate();
        }
    }

    fn scroll_to_dip_y(&mut self, dip_y: f32) {
        let sb = self.renderer.scrollbar;
        if !sb.visible || sb.track_h <= sb.thumb_h {
            return;
        }
        let usable = (sb.track_h - sb.thumb_h).max(1.0);
        let rel = (dip_y - sb.track_y - sb.thumb_h * 0.5).clamp(0.0, usable);
        let frac = rel / usable;
        let new_offset = sb.frac_to_offset(frac);
        if new_offset != self.state.scroll_offset {
            self.state.scroll_offset = new_offset;
            self.request_scroll_query();
        }
    }

    fn h_scroll_to_dip_x(&mut self, dip_x: f32) {
        let hsb = self.renderer.h_scrollbar;
        if !hsb.visible || hsb.track_w <= hsb.thumb_w {
            return;
        }
        let usable = (hsb.track_w - hsb.thumb_w).max(1.0);
        let rel = (dip_x - hsb.track_x - hsb.thumb_w * 0.5).clamp(0.0, usable);
        let frac = rel / usable;
        let next = hsb.frac_to_offset(frac);
        if (next - self.state.h_scroll_offset).abs() > 0.25 {
            self.state.h_scroll_offset = next;
            self.invalidate();
        }
    }

    fn set_filter(&mut self, filter: FilterKind) {
        self.state.filter = filter;
        self.state.query_gen += 1;
        self.state.selected_row = 0;
        self.state.has_user_selection = false;
        self.state.scroll_offset = 0;
        self.dispatch_query();
    }

    fn toggle_maximize(&mut self) {
        self.state.maximized = !self.state.maximized;
        unsafe {
            let cmd = if self.state.maximized {
                SC_MAXIMIZE
            } else {
                SC_RESTORE
            };
            SendMessageW(self.hwnd, WM_SYSCOMMAND, WPARAM(cmd as usize), LPARAM(0));
        }
    }

    fn execute_shortcut(&mut self, hwnd: HWND, cmd: ShortcutCommand) -> Option<String> {
        use ShortcutCommand as C;
        match cmd {
            C::SelectAll => {
                self.state.select_all();
                self.reset_caret_blink();
                self.invalidate();
            }
            C::Copy => {
                if let Some(sel) = self.state.selected_text().map(str::to_string) {
                    shell_win32::set_clipboard_text(hwnd, &sel);
                } else if let Some(path) = self.state.selected_full_path() {
                    shell_win32::set_clipboard_text(hwnd, &path);
                }
            }
            C::Cut => {
                let (cut, act) = self.state.cut_selected_text();
                if let Some(txt) = cut {
                    shell_win32::set_clipboard_text(hwnd, &txt);
                }
                self.apply_action(act);
            }
            C::Paste => {
                if let Some(clip) = shell_win32::get_clipboard_text(hwnd) {
                    let clean = clip.replace(['\r', '\n'], " ");
                    let act = self.state.insert_text(&clean);
                    self.apply_action(act);
                }
            }
            C::DeleteBack => {
                let act = self.state.delete_back();
                self.apply_action(act);
            }
            C::DeleteForward => {
                let act = self.state.delete_forward();
                self.apply_action(act);
            }
            C::DeleteWordBack => {
                let act = self.state.delete_word_back();
                self.apply_action(act);
            }
            C::MoveCursorLeft { select } => {
                if !select && self.state.step_action_focus(-1) {
                    self.invalidate();
                } else {
                    self.state.move_cursor_left(select);
                    self.reset_caret_blink();
                    self.invalidate();
                }
            }
            C::MoveCursorRight { select } => {
                if !select && self.state.step_action_focus(1) {
                    self.invalidate();
                } else {
                    self.state.move_cursor_right(select);
                    self.reset_caret_blink();
                    self.invalidate();
                }
            }
            C::MoveCursorHome { select } => {
                self.state.move_cursor_home(select);
                self.reset_caret_blink();
                self.invalidate();
            }
            C::MoveCursorEnd { select } => {
                self.state.move_cursor_end(select);
                self.reset_caret_blink();
                self.invalidate();
            }
            C::MoveSelection(delta) => {
                let vis = self.renderer.visible_rows.max(1);
                let max_off = self.renderer.scrollbar.max_offset.min(u32::MAX as u64) as u32;
                if delta > 0
                    && matches!(self.state.mode, WindowMode::MainWindow | WindowMode::FloatingBar)
                    && self.state.selected_row + 1 >= vis.min(self.state.rows.len())
                    && self.state.scroll_offset < max_off
                {
                    self.state.scroll_offset = self.state.scroll_offset.saturating_add(1).min(max_off);
                    self.state.has_user_selection = true;
                    self.request_scroll_query();
                } else if delta < 0
                    && matches!(self.state.mode, WindowMode::MainWindow | WindowMode::FloatingBar)
                    && self.state.selected_row == 0
                    && self.state.scroll_offset > 0
                {
                    self.state.scroll_offset = self.state.scroll_offset.saturating_sub(1);
                    self.state.has_user_selection = true;
                    self.request_scroll_query();
                } else {
                    self.state.move_selection(delta);
                    self.start_anim_timer();
                    self.invalidate();
                }
            }
            C::PageMove(dir) => {
                let step = self.renderer.visible_rows.max(1) as u32;
                let max_off = self.renderer.scrollbar.max_offset.min(u32::MAX as u64) as u32;
                let next = if dir > 0 {
                    self.state.scroll_offset.saturating_add(step).min(max_off)
                } else {
                    self.state.scroll_offset.saturating_sub(step)
                };
                if next != self.state.scroll_offset {
                    self.state.scroll_offset = next;
                    self.state.has_user_selection = true;
                    self.request_scroll_query();
                } else {
                    let target = if dir > 0 {
                        self.state.rows.len().saturating_sub(1)
                    } else {
                        0
                    };
                    self.state.selected_row = target;
                    self.state.has_user_selection = true;
                    self.start_anim_timer();
                    self.invalidate();
                }
            }
            C::JumpToStart => {
                self.state.selected_row = 0;
                self.state.has_user_selection = true;
                if self.state.scroll_offset != 0 {
                    self.state.scroll_offset = 0;
                    self.request_scroll_query();
                } else {
                    self.start_anim_timer();
                    self.invalidate();
                }
            }
            C::JumpToEnd => {
                let max_off = self.renderer.scrollbar.max_offset.min(u32::MAX as u64) as u32;
                self.state.has_user_selection = true;
                if self.state.scroll_offset != max_off {
                    self.state.scroll_offset = max_off;
                    self.state.selected_row = self.renderer.visible_rows.saturating_sub(1);
                    self.request_scroll_query();
                } else {
                    self.state.selected_row = self.state.rows.len().saturating_sub(1);
                    self.start_anim_timer();
                    self.invalidate();
                }
            }
            C::OpenSelected => {
                if self.state.mode == WindowMode::FloatingBar {
                    match self.state.action_focus {
                        RowActionFocus::Reveal => {
                            if let Some(path) = self.state.selected_full_path() {
                                shell_win32::reveal_in_folder(hwnd, &path);
                            }
                            self.invalidate();
                            return None;
                        }
                        RowActionFocus::Copy => {
                            if let Some(path) = self.state.selected_full_path() {
                                shell_win32::set_clipboard_text(hwnd, &path);
                                self.trigger_copy_toast();
                            }
                            return None;
                        }
                        RowActionFocus::None => {}
                    }
                }
                self.launch_selected();
            }
            C::RevealInFolder => {
                if let Some(path) = self.state.selected_full_path() {
                    shell_win32::reveal_in_folder(hwnd, &path);
                }
            }
            C::CopySelectedPath => {
                if let Some(path) = self.state.selected_full_path() {
                    shell_win32::set_clipboard_text(hwnd, &path);
                    if self.state.mode == WindowMode::FloatingBar {
                        self.trigger_copy_toast();
                    }
                }
            }
            C::OpenContextMenu => {
                if let Some(path) = self.state.selected_full_path() {
                    self.state.context_menu_open = true;
                    self.invalidate();
                    return Some(path);
                }
            }
            C::FocusAndSelectAll => {
                self.state.open_menu = None;
                self.state.settings_open = false;
                self.state.capturing_hotkey = false;
                self.state.select_all();
                self.reset_caret_blink();
                self.invalidate();
            }
            C::RescanIndex => {
                self.pipe.send(ClientRequest::Rescan);
            }
            C::ToggleSettings => {
                if self.state.mode == WindowMode::MainWindow {
                    self.state.open_menu = None;
                    self.state.settings_open = !self.state.settings_open;
                    self.state.capturing_hotkey = false;
                    if self.state.settings_open {
                        self.state.anim_overlay_alpha = 0.0;
                        self.start_anim_timer();
                    }
                    self.invalidate();
                }
            }
            C::ToggleMaximize => {
                if self.state.mode == WindowMode::MainWindow {
                    self.toggle_maximize();
                }
            }
            C::OpenInMain => {
                if self.state.mode == WindowMode::FloatingBar {
                    let act = self.state.on_open_main_window();
                    self.apply_action(act);
                }
            }
            C::Escape => {
                let act = self.state.on_escape();
                self.apply_action(act);
                self.invalidate();
            }
        }
        None
    }
}

fn win32_vk_to_logical(vk: u16) -> Option<LogicalKey> {
    match vk {
        0x41..=0x5A => Some(LogicalKey::Char((vk as u8) as char)),
        v if v == VK_OEM_COMMA.0 => Some(LogicalKey::Char(',')),
        v if v == VK_RETURN.0 => Some(LogicalKey::Enter),
        v if v == VK_ESCAPE.0 => Some(LogicalKey::Escape),
        v if v == VK_BACK.0 => Some(LogicalKey::Backspace),
        v if v == VK_DELETE.0 => Some(LogicalKey::Delete),
        v if v == VK_LEFT.0 => Some(LogicalKey::Left),
        v if v == VK_RIGHT.0 => Some(LogicalKey::Right),
        v if v == VK_UP.0 => Some(LogicalKey::Up),
        v if v == VK_DOWN.0 => Some(LogicalKey::Down),
        v if v == VK_HOME.0 => Some(LogicalKey::Home),
        v if v == VK_END.0 => Some(LogicalKey::End),
        v if v == VK_PRIOR.0 => Some(LogicalKey::PageUp),
        v if v == VK_NEXT.0 => Some(LogicalKey::PageDown),
        v if v == VK_F5.0 => Some(LogicalKey::F5),
        v if v == VK_F10.0 => Some(LogicalKey::F10),
        v if v == VK_F11.0 => Some(LogicalKey::F11),
        v if v == VK_APPS.0 => Some(LogicalKey::ContextMenu),
        _ => None,
    }
}

fn loword_i16(lparam: LPARAM) -> f32 {
    (lparam.0 as i16) as f32
}

fn hiword_i16(lparam: LPARAM) -> f32 {
    ((lparam.0 >> 16) as i16) as f32
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if let Some(res) = shell_win32::handle_context_menu_msg(msg, wparam, lparam) {
        return res;
    }

    // Check dynamic single-instance restore message
    let mut is_restore = false;
    RUNTIME.with(|cell| {
        if let Ok(guard) = cell.try_borrow() {
            if let Some(rt) = guard.as_ref() {
                if msg == rt.restore_msg && msg != 0 {
                    is_restore = true;
                }
            }
        }
    });
    if is_restore {
        RUNTIME.with(|cell| {
            if let Ok(mut guard) = cell.try_borrow_mut() {
                if let Some(rt) = guard.as_mut() {
                    let act = rt.state.on_open_main_window();
                    rt.apply_action(act);
                }
            }
        });
        return LRESULT(0);
    }

    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            RUNTIME.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(rt) = guard.as_mut() {
                        if hwnd == rt.hwnd {
                            let toast = rt.is_copy_toast_active();
                            rt.renderer.paint(
                                &rt.state,
                                &rt.config,
                                rt.strings,
                                &rt.meta,
                                rt.width_dip,
                                rt.height_dip,
                                rt.hover,
                                toast,
                            );
                        }
                    }
                }
            });
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_SIZE => {
            RUNTIME.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(rt) = guard.as_mut() {
                        if hwnd != rt.hwnd || wparam.0 == SIZE_MINIMIZED as usize {
                            return;
                        }
                        if wparam.0 == SIZE_MAXIMIZED as usize {
                            rt.state.maximized = true;
                        } else if wparam.0 == SIZE_RESTORED as usize {
                            rt.state.maximized = false;
                        }
                        let mut rc = RECT::default();
                        if GetClientRect(hwnd, &mut rc).is_ok() {
                            rt.dpi = GetDpiForWindow(hwnd) as f32;
                            let s = rt.scale();
                            let pw = (rc.right - rc.left).max(1) as u32;
                            let ph = (rc.bottom - rc.top).max(1) as u32;
                            rt.width_dip = pw as f32 / s;
                            rt.height_dip = ph as f32 / s;
                            rt.renderer.resize(pw, ph, rt.dpi);
                            let content_w: f32 = rt
                                .config
                                .visible_columns()
                                .iter()
                                .map(|&c| (rt.config.col_widths.get(c) as f32).max(c.min_width()))
                                .sum();
                            let table_w = (rt.width_dip.max(460.0) - 46.0).max(300.0);
                            let max_h = (content_w - table_w).max(0.0);
                            rt.state.h_scroll_offset = rt.state.h_scroll_offset.clamp(0.0, max_h);
                            rt.invalidate();
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            let mmi = lparam.0 as *mut MINMAXINFO;
            if !mmi.is_null() {
                let mut min_w = 520;
                let mut min_h = 360;
                RUNTIME.with(|cell| {
                    if let Ok(guard) = cell.try_borrow() {
                        if let Some(rt) = guard.as_ref() {
                            if rt.state.mode == WindowMode::MainWindow {
                                let s = rt.scale();
                                min_w = (520.0 * s).round() as i32;
                                min_h = (360.0 * s).round() as i32;
                            } else {
                                min_w = 100;
                                min_h = 40;
                            }
                        }
                    }
                });
                (*mmi).ptMinTrackSize.x = min_w;
                (*mmi).ptMinTrackSize.y = min_h;
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_NCHITTEST => {
            let mut grip = false;
            RUNTIME.with(|cell| {
                if let Ok(guard) = cell.try_borrow() {
                    if let Some(rt) = guard.as_ref() {
                        if rt.state.mode == WindowMode::MainWindow && !rt.state.maximized {
                            let mut wr = RECT::default();
                            if GetWindowRect(hwnd, &mut wr).is_ok() {
                                let px = loword_i16(lparam) as i32;
                                let py = hiword_i16(lparam) as i32;
                                let g = (22.0 * rt.scale()).round() as i32;
                                if px >= wr.right - g && py >= wr.bottom - g {
                                    grip = true;
                                }
                            }
                        }
                    }
                }
            });
            if grip {
                return LRESULT(HTBOTTOMRIGHT as isize);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_TIMER => {
            let timer_id = wparam.0;
            RUNTIME.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(rt) = guard.as_mut() {
                        if timer_id == CARET_TIMER_ID {
                            rt.state.caret_visible = !rt.state.caret_visible;
                            rt.invalidate();
                        } else if timer_id == META_TIMER_ID {
                            if rt.dragging_scrollbar {
                                SetTimer(hwnd, META_TIMER_ID, 90, None);
                            } else {
                                let _ = KillTimer(hwnd, META_TIMER_ID);
                                rt.request_visible_metadata();
                            }
                        } else if timer_id == REFRESH_TIMER_ID {
                            if rt.dragging_scrollbar
                                || rt.dragging_col_div.is_some()
                                || rt.last_user_activity.elapsed() < Duration::from_millis(350)
                            {
                                SetTimer(hwnd, REFRESH_TIMER_ID, 350, None);
                            } else {
                                let _ = KillTimer(hwnd, REFRESH_TIMER_ID);
                                if let Some(total) = rt.pending_total_entries.take() {
                                    rt.state.total_entries = total;
                                }
                                if rt.dirty_index_refresh {
                                    rt.dirty_index_refresh = false;
                                    if rt.state.mode != WindowMode::Hidden {
                                        rt.dispatch_query();
                                    }
                                }
                            }
                        } else if timer_id == COPY_TOAST_TIMER_ID {
                            let _ = KillTimer(hwnd, COPY_TOAST_TIMER_ID);
                            rt.copy_toast_until = None;
                            rt.invalidate();
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_VSYNC_TICK => {
            RUNTIME.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(rt) = guard.as_mut() {
                        rt.vsync.ack_tick();
                        let now = Instant::now();
                        let dt_ms = rt
                            .anim_last_tick
                            .map(|prev| {
                                (now.saturating_duration_since(prev).as_secs_f32() * 1000.0)
                                    .clamp(1.0, 50.0)
                            })
                            .unwrap_or(16.0);
                        rt.anim_last_tick = Some(now);
                        let animating = rt.state.tick_animation(dt_ms);
                        rt.invalidate();
                        if !animating {
                            rt.stop_anim_timer();
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_PIPE_EVENT => {
            RUNTIME.with(|cell| {
                if let Some(rt) = cell.borrow_mut().as_mut() {
                    rt.handle_pipe_messages();
                }
            });
            LRESULT(0)
        }
        WM_METADATA_READY => {
            RUNTIME.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(rt) = guard.as_mut() {
                        rt.sort_visible_by_metadata_if_needed();
                        rt.invalidate();
                    }
                }
            });
            LRESULT(0)
        }
        WM_HOTKEY => {
            if wparam.0 as i32 == shell_win32::GLOBAL_HOTKEY_ID {
                RUNTIME.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(rt) = guard.as_mut() {
                            if !rt.state.capturing_hotkey {
                                let act = rt.state.on_global_hotkey();
                                rt.apply_action(act);
                            }
                        }
                    }
                });
            }
            LRESULT(0)
        }
        WM_TRAY_WAKE => {
            let mut should_quit = false;
            RUNTIME.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(rt) = guard.as_mut() {
                        let menu_events: Vec<MenuEvent> = rt.tray_menu_rx.try_iter().collect();
                        for ev in menu_events {
                            if ev.id == rt.tray_id_open {
                                let act = rt.state.on_open_main_window();
                                rt.apply_action(act);
                            } else if ev.id == rt.tray_id_float {
                                let act = rt.state.on_global_hotkey();
                                rt.apply_action(act);
                            } else if ev.id == rt.tray_id_exit {
                                should_quit = true;
                            }
                        }
                        let icon_events: Vec<TrayIconEvent> = rt.tray_icon_rx.try_iter().collect();
                        for ev in icon_events {
                            if matches!(ev, TrayIconEvent::DoubleClick { .. }) {
                                let act = rt.state.on_open_main_window();
                                rt.apply_action(act);
                            }
                        }
                    }
                }
            });
            if should_quit {
                RUNTIME.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(rt) = guard.as_mut() {
                            rt.capture_main_window_geometry();
                        }
                    }
                });
                shell_win32::unregister_global_hotkey(hwnd);
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        WM_SETFOCUS => {
            RUNTIME.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(rt) = guard.as_mut() {
                        rt.state.focused = true;
                        rt.reset_caret_blink();
                        rt.invalidate();
                    }
                }
            });
            LRESULT(0)
        }
        WM_KILLFOCUS => {
            RUNTIME.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(rt) = guard.as_mut() {
                        let is_active_hwnd = match rt.state.mode {
                            WindowMode::MainWindow => hwnd == rt.hwnd,
                            WindowMode::FloatingBar => hwnd == rt.floating_hwnd,
                            WindowMode::Hidden => false,
                        };
                        if is_active_hwnd && !rt.suppress_focus_loss {
                            rt.stop_caret_blink();
                            let act = rt.state.on_focus_lost();
                            rt.apply_action(act);
                            rt.invalidate();
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let vk = wparam.0 as u16;
            let mut handled = false;
            let mut ctx_menu_path: Option<String> = None;
            RUNTIME.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(rt) = guard.as_mut() {
                        let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
                        let alt = (GetKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0;
                        let shift = (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;

                        if rt.state.capturing_hotkey {
                            handled = true;
                            if vk == VK_ESCAPE.0 {
                                rt.set_capturing_hotkey(false);
                            } else if let Some(key_name) = shell_win32::vk_to_key_name(vk) {
                                if alt || ctrl || shift {
                                    rt.apply_new_hotkey(HotkeyConfig {
                                        alt,
                                        ctrl,
                                        shift,
                                        key: key_name,
                                    });
                                }
                            }
                            return;
                        }

                        if rt.state.capturing_open_main_hotkey {
                            handled = true;
                            if vk == VK_ESCAPE.0 {
                                rt.set_capturing_open_main_hotkey(false);
                            } else if let Some(key_name) = shell_win32::vk_to_key_name(vk) {
                                if alt || ctrl || shift {
                                    rt.apply_new_open_main_hotkey(HotkeyConfig {
                                        alt,
                                        ctrl,
                                        shift,
                                        key: key_name,
                                    });
                                }
                            }
                            return;
                        }

                        // Custom `open_main_hotkey` check while in FloatingBar (supports Alt/Ctrl/Shift combos)
                        if rt.state.mode == WindowMode::FloatingBar {
                            if let Some(key_name) = shell_win32::vk_to_key_name(vk) {
                                let target_hk = &rt.config.open_main_hotkey;
                                if ctrl == target_hk.ctrl
                                    && alt == target_hk.alt
                                    && shift == target_hk.shift
                                    && key_name.eq_ignore_ascii_case(&target_hk.key)
                                {
                                    handled = true;
                                    ctx_menu_path =
                                        rt.execute_shortcut(hwnd, ShortcutCommand::OpenInMain);
                                    return;
                                }
                            }
                        }

                        if msg == WM_SYSKEYDOWN {
                            return;
                        }
                        if let Some(logical) = win32_vk_to_logical(vk) {
                            let ev = KeyEvent {
                                key: logical,
                                primary: ctrl,
                                word_mod: ctrl,
                                shift,
                            };
                            if let Some(cmd) = resolve_shortcut(ev) {
                                // Skip default hardcoded OpenInMain so a rebound custom hotkey takes full ownership
                                if cmd == ShortcutCommand::OpenInMain {
                                    return;
                                }
                                handled = true;
                                ctx_menu_path = rt.execute_shortcut(hwnd, cmd);
                            }
                        }
                    }
                }
            });
            if let Some(path) = ctx_menu_path {
                let _ = shell_win32::show_context_menu(hwnd, &path);
                RUNTIME.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(rt) = guard.as_mut() {
                            rt.state.context_menu_open = false;
                            rt.invalidate();
                        }
                    }
                });
            }
            if handled {
                LRESULT(0)
            } else {
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
        }
        WM_SYSCHAR => {
            let mut swallow = false;
            RUNTIME.with(|cell| {
                if let Ok(guard) = cell.try_borrow() {
                    if let Some(rt) = guard.as_ref() {
                        swallow = rt.state.capturing_hotkey || rt.state.capturing_open_main_hotkey;
                    }
                }
            });
            if swallow {
                LRESULT(0)
            } else {
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
        }
        WM_CHAR => {
            let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
            if !ctrl {
                if let Some(ch) = char::from_u32(wparam.0 as u32) {
                    if !ch.is_control() {
                        RUNTIME.with(|cell| {
                            if let Ok(mut guard) = cell.try_borrow_mut() {
                                if let Some(rt) = guard.as_mut() {
                                    if rt.state.capturing_hotkey
                                        || rt.state.capturing_open_main_hotkey
                                    {
                                        return;
                                    }
                                    let mut buf = [0u8; 4];
                                    let act = rt.state.insert_text(ch.encode_utf8(&mut buf));
                                    rt.apply_action(act);
                                }
                            }
                        });
                    }
                }
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            RUNTIME.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(rt) = guard.as_mut() {
                        let s = rt.scale();
                        let dip_x = loword_i16(lparam) / s;
                        let dip_y = hiword_i16(lparam) / s;
                        if rt.dragging_scrollbar {
                            rt.scroll_to_dip_y(dip_y);
                        } else if rt.dragging_h_scrollbar {
                            rt.h_scroll_to_dip_x(dip_x);
                        } else if rt.dragging_sv_pad {
                            rt.apply_sv_pick(dip_x, dip_y);
                        } else if rt.dragging_hue_bar {
                            rt.apply_hue_pick(dip_x);
                        } else if let Some(div_idx) = rt.dragging_col_div {
                            rt.resize_col_divider(div_idx, dip_x);
                        } else if let Some((_, start_x)) = rt.drag_col_header {
                            if !rt.drag_col_reordering && (dip_x - start_x).abs() >= 8.0 {
                                rt.drag_col_reordering = true;
                            }
                            if rt.drag_col_reordering {
                                rt.update_col_reorder(dip_x);
                            }
                        } else {
                            let hit = rt.renderer.hit_test(dip_x, dip_y);
                            if matches!(hit, HitTarget::ColDivider(_)) {
                                if let Ok(c) = LoadCursorW(None, IDC_SIZEWE) {
                                    SetCursor(c);
                                }
                            }
                            if let (Some(cur_m), HitTarget::MenuHeader(next_m)) =
                                (rt.state.open_menu, hit)
                            {
                                if cur_m != next_m {
                                    rt.state.open_menu = Some(next_m);
                                    rt.hover = hit;
                                    rt.invalidate();
                                    return;
                                }
                            }
                            if hit != rt.hover {
                                rt.hover = hit;
                                rt.invalidate();
                            }
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            RUNTIME.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(rt) = guard.as_mut() {
                        if rt.dragging_scrollbar
                            || rt.dragging_h_scrollbar
                            || rt.dragging_col_div.is_some()
                            || rt.drag_col_header.is_some()
                            || rt.dragging_sv_pad
                            || rt.dragging_hue_bar
                        {
                            let save_cfg = rt.dragging_sv_pad
                                || rt.dragging_hue_bar
                                || rt.dragging_col_div.is_some();
                            let col_drag = rt.drag_col_header.take();
                            let was_reorder = rt.drag_col_reordering;
                            let drop_slot = rt.renderer.drag_col_drop_slot.take();

                            rt.dragging_scrollbar = false;
                            rt.dragging_h_scrollbar = false;
                            rt.dragging_col_div = None;
                            rt.drag_col_reordering = false;
                            rt.dragging_sv_pad = false;
                            rt.dragging_hue_bar = false;
                            let _ = ReleaseCapture();

                            if let Some((col, _)) = col_drag {
                                if was_reorder {
                                    if let Some(slot) = drop_slot {
                                        rt.config.move_column(col, slot);
                                        let _ = rt.config.save_to(&rt.config_path);
                                    }
                                } else {
                                    let sc = col.sort_column();
                                    let act = rt.state.toggle_sort(sc);
                                    if matches!(sc, SortColumn::Size | SortColumn::Modified) {
                                        rt.sort_visible_by_metadata_if_needed();
                                    } else {
                                        rt.apply_action(act);
                                    }
                                }
                                rt.invalidate();
                            } else if save_cfg {
                                let _ = rt.config.save_to(&rt.config_path);
                            }
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            RUNTIME.with(|cell| {
                if let Some(rt) = cell.borrow_mut().as_mut() {
                    let s = rt.scale();
                    rt.handle_click(loword_i16(lparam) / s, hiword_i16(lparam) / s, false);
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            RUNTIME.with(|cell| {
                if let Some(rt) = cell.borrow_mut().as_mut() {
                    let s = rt.scale();
                    rt.handle_click(loword_i16(lparam) / s, hiword_i16(lparam) / s, true);
                }
            });
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let mut path_to_show = None;
            RUNTIME.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(rt) = guard.as_mut() {
                        if rt.state.open_menu.is_some() || rt.state.settings_open {
                            return;
                        }
                        let s = rt.scale();
                        let hit = rt.renderer.hit_test(loword_i16(lparam) / s, hiword_i16(lparam) / s);
                        if matches!(
                            hit,
                            HitTarget::InfoBarArea | HitTarget::InfoBarName | HitTarget::InfoBarLocation
                        ) {
                            rt.state.info_menu_open = !rt.state.info_menu_open;
                            rt.state.anim_overlay_alpha = 0.0;
                            rt.start_anim_timer();
                            rt.invalidate();
                            return;
                        }
                        let row_idx = match hit {
                            HitTarget::ResultRow(idx)
                            | HitTarget::RowActionReveal(idx)
                            | HitTarget::RowActionCopy(idx) => Some(idx),
                            _ => None,
                        };
                        if let Some(idx) = row_idx {
                            rt.state.selected_row = idx;
                            rt.state.has_user_selection = true;
                            rt.state.context_menu_open = true;
                            path_to_show = rt.state.selected_full_path();
                            rt.invalidate();
                        }
                    }
                }
            });
            if let Some(path) = path_to_show {
                let _ = shell_win32::show_context_menu(hwnd, &path);
                RUNTIME.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(rt) = guard.as_mut() {
                            rt.state.context_menu_open = false;
                            rt.invalidate();
                        }
                    }
                });
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as i16) as i32;
            RUNTIME.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(rt) = guard.as_mut() {
                        if rt.state.open_menu.is_some() || rt.state.settings_open {
                            return;
                        }
                        let shift = (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
                        if shift && rt.state.mode == WindowMode::MainWindow && rt.renderer.h_scrollbar.visible {
                            let step = -(delta as f32) * 0.45;
                            let next = (rt.state.h_scroll_offset + step)
                                .clamp(0.0, rt.renderer.h_scrollbar.max_offset);
                            if (next - rt.state.h_scroll_offset).abs() > 0.25 {
                                rt.state.h_scroll_offset = next;
                                rt.invalidate();
                            }
                            return;
                        }
                        if (rt.wheel_accum > 0 && delta < 0) || (rt.wheel_accum < 0 && delta > 0) {
                            rt.wheel_accum = 0;
                        }
                        rt.wheel_accum += delta;
                        // 120 = 1 standard wheel notch = 3 rows -> 40 delta units per row
                        let rows_step = rt.wheel_accum / 40;
                        if rows_step != 0 {
                            rt.wheel_accum -= rows_step * 40;
                            let max_off =
                                rt.renderer.scrollbar.max_offset.min(u32::MAX as u64) as u32;
                            let next = if rows_step < 0 {
                                rt.state
                                    .scroll_offset
                                    .saturating_add((-rows_step) as u32)
                                    .min(max_off)
                            } else {
                                rt.state.scroll_offset.saturating_sub(rows_step as u32)
                            };
                            if next != rt.state.scroll_offset {
                                rt.state.scroll_offset = next;
                                rt.request_scroll_query();
                            }
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_CLOSE => {
            // Intercept close -> hide to system tray
            RUNTIME.with(|cell| {
                if let Some(rt) = cell.borrow_mut().as_mut() {
                    rt.state.mode = WindowMode::Hidden;
                    rt.apply_action(UiAction::HideWindow);
                }
            });
            LRESULT(0)
        }
        WM_DESTROY => {
            RUNTIME.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(rt) = guard.as_mut() {
                        rt.capture_main_window_geometry();
                        rt.vsync.shutdown();
                    }
                }
            });
            shell_win32::unregister_global_hotkey(hwnd);
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn main() -> windows::core::Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);

        let restore_msg = RegisterWindowMessageW(w!("DesktopSearchUI_RestoreMain"));
        let _mutex = CreateMutexW(None, false, w!("Local\\DesktopSearchUI_SingleInstance"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = PostMessageW(HWND_BROADCAST, restore_msg, WPARAM(0), LPARAM(0));
            return Ok(());
        }

        let start_minimized = std::env::args().any(|a| a == "--minimized");
        let config_path = AppConfig::default_path();
        let config = AppConfig::load_from(&config_path);
        let strings = resolve_strings(config.language);

        let hinstance = GetModuleHandleW(None)?;
        let class_name = w!("DesktopSearchMainClass");
        let wc = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wndproc),
            hInstance: hinstance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc);

        let (mw, mh) = default_main_size();
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW,
            class_name,
            w!("JustFind"),
            WS_OVERLAPPEDWINDOW,
            100,
            100,
            mw as i32,
            mh as i32,
            None,
            None,
            hinstance,
            None,
        )?;

        // Dedicated WS_EX_LAYERED HWND for the FloatingBar (never bound to HwndRenderTarget,
        // so UpdateLayeredWindow renders true 8-bit per-pixel antialiased curves cleanly).
        let floating_hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            class_name,
            w!("JustFind Quick Search"),
            WS_POPUP,
            0,
            0,
            FLOATING_W as i32,
            46,
            None,
            None,
            hinstance,
            None,
        )?;

        let dpi = GetDpiForWindow(hwnd) as f32;
        let renderer = Renderer::new(hwnd, dpi)?;
        let hwnd_raw = hwnd.0 as usize;

        // Tray menu & wake handlers
        let tray_menu = Menu::new();
        let item_open = MenuItem::new(strings.tray_open, true, None);
        let item_float = MenuItem::new(strings.tray_quick_search, true, None);
        let item_exit = MenuItem::new(strings.tray_exit, true, None);
        let tray_id_open = item_open.id().clone();
        let tray_id_float = item_float.id().clone();
        let tray_id_exit = item_exit.id().clone();
        let _ = tray_menu.append(&item_open);
        let _ = tray_menu.append(&item_float);
        let _ = tray_menu.append(&item_exit);

        let tray = icons::load_tray_icon().ok().and_then(|ic| {
            TrayIconBuilder::new()
                .with_menu(Box::new(tray_menu))
                .with_tooltip("JustFind")
                .with_icon(ic)
                .build()
                .ok()
        });

        let (tray_menu_tx, tray_menu_rx) = mpsc::channel::<MenuEvent>();
        let (tray_icon_tx, tray_icon_rx) = mpsc::channel::<TrayIconEvent>();

        MenuEvent::set_event_handler(Some(move |ev| {
            let _ = tray_menu_tx.send(ev);
            let _ = PostMessageW(HWND(hwnd_raw as *mut _), WM_TRAY_WAKE, WPARAM(0), LPARAM(0));
        }));
        TrayIconEvent::set_event_handler(Some(move |ev| {
            let _ = tray_icon_tx.send(ev);
            let _ = PostMessageW(HWND(hwnd_raw as *mut _), WM_TRAY_WAKE, WPARAM(0), LPARAM(0));
        }));

        // Native Win32 Global Hotkey directly on hwnd (receives WM_HOTKEY even when hidden in tray)
        let mut hk_error = None;
        if let Err(e) = shell_win32::register_global_hotkey(hwnd, &config.hotkey) {
            hk_error = Some(format!(
                "Atajo {} ocupado ({e}); cámbialo en Configuración",
                config.hotkey.display_label()
            ));
        }

        let pipe = PipeClient::start(hwnd_raw);
        let meta = MetadataCache::new(hwnd_raw);
        let initial_mode = if start_minimized {
            WindowMode::Hidden
        } else {
            WindowMode::MainWindow
        };
        let mut state = AppState::new(initial_mode);
        state.floating_entrance_style = if config.floating_center_expand {
            FloatingEntranceStyle::CenterExpand
        } else {
            FloatingEntranceStyle::SpringPop
        };
        state.status_error = hk_error;

        let mut rt = UiRuntime {
            hwnd,
            floating_hwnd,
            dpi,
            width_dip: mw,
            height_dip: mh,
            floating_x: 0,
            floating_y: 0,
            hover: HitTarget::None,
            dragging_scrollbar: false,
            dragging_h_scrollbar: false,
            dragging_col_div: None,
            drag_col_header: None,
            drag_col_reordering: false,
            dragging_sv_pad: false,
            dragging_hue_bar: false,
            wheel_accum: 0,
            query_in_flight: false,
            pending_scroll_query: false,
            dirty_index_refresh: false,
            pending_total_entries: None,
            last_user_activity: Instant::now(),
            copy_toast_until: None,
            anim_last_tick: None,
            suppress_focus_loss: false,
            restore_msg,
            config_path,
            config,
            strings,
            state,
            renderer,
            pipe,
            meta,
            vsync: VsyncPacer::new(),
            _tray: tray,
            tray_menu_rx,
            tray_icon_rx,
            tray_id_open,
            tray_id_float,
            tray_id_exit,
        };

        if start_minimized {
            rt.apply_action(UiAction::HideWindow);
        } else {
            rt.apply_action(UiAction::ShowMainWindow);
        }

        RUNTIME.with(|cell| *cell.borrow_mut() = Some(rt));

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        RUNTIME.with(|cell| *cell.borrow_mut() = None);
        Ok(())
    }
}
