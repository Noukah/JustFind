#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod color_picker;
mod dnd;
mod icons;
mod pipe_client;
mod renderer;
mod settings_window;
mod shell_win32;
mod vsync;

use file_index_core::ipc::{ClientRequest, FilterKind, ServiceEvent, SortColumn, SortOrder};
use desktop_search_ui::apps::{
    launch_app, normalize_app_prefix, now_unix_secs, AppCatalogLoader, AppUsageTracker,
    WM_APPS_LOADED,
};
use desktop_search_ui::config::{
    derive_theme_tokens, AppConfig, HotkeyConfig, QueryHistory, TableColumn, ThemeMode,
    ThemePreset,
};
use desktop_search_ui::crash_guard;
use desktop_search_ui::export::{spawn_export_job, ExportFormat, ExportSlot, WM_EXPORT_DONE};
use desktop_search_ui::folder_tree::{
    can_drill_into, FolderLoadResult, FolderTreeLoader, DEFAULT_INLINE_VISIBLE,
    WM_FOLDER_TREE_READY,
};
use desktop_search_ui::i18n::{resolve_strings, Strings};
use desktop_search_ui::metadata::{MetadataCache, WM_METADATA_READY};
use desktop_search_ui::quicklook::{QuickLookClient, QuickLookCommand, WM_QUICKLOOK_STATUS};
use desktop_search_ui::settings_cascade::{
    color_target_idx, has_unsaved_theme_changes, parse_user_hex, DeletingTheme, SafeTriangle,
    SettingsCascadeState, SettingsCategory, TrashHoldSource, TrashHoldState, ENTER_DELETE_ARM_MS,
    PICKER_DRAG_COOLDOWN_MS,
};
use desktop_search_ui::shortcuts::{resolve_shortcut, KeyEvent, LogicalKey, ShortcutCommand};
use desktop_search_ui::themes::{load_theme_catalog, ThemeSource};
use desktop_search_ui::updater::{
    launch_installer_update, UpdateEvent, UpdaterHandle, UPDATE_CHECK_INTERVAL_SECS,
    WM_UPDATE_EVENT,
};
use desktop_search_ui::state::{
    join_row_path, AppState, FloatingEntranceStyle, HotkeySlot, RowActionFocus, UiAction,
    WindowMode, FLOATING_MAX_ROWS, FLOATING_W, MAX_MULTI_SELECT,
};
use pipe_client::{PipeClient, PipeMsg, WM_PIPE_EVENT};
use renderer::{default_main_size, HitTarget, Renderer, SETTINGS_CONTENT_H};
use settings_window::{
    CascadeHit, PopupKind, SettingsWindowManager, UpdateView, PRESETS_MAX_VISIBLE,
};
use vsync::{VsyncPacer, WM_VSYNC_TICK};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem};
use tray_icon::{TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, ClientToScreen, EndPaint, InvalidateRect, PAINTSTRUCT,
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, GetDpiForWindow, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyState, ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE,
    TRACKMOUSEEVENT, VK_APPS, VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F10,
    VK_F11, VK_F5, VK_HOME, VK_LEFT, VK_MENU, VK_NEXT, VK_OEM_COMMA, VK_PRIOR, VK_RETURN, VK_RIGHT,
    VK_SHIFT, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect, GetCursorPos,
    GetForegroundWindow, GetMessageW,
    GetSystemMetrics, GetWindowRect, IsIconic, IsWindowVisible, IsZoomed, KillTimer, LoadCursorW,
    LoadImageW, PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SendMessageW,
    SetCursor, SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow, TranslateMessage,
    CS_DBLCLKS, HICON, HTBOTTOMRIGHT, HWND_BROADCAST, HWND_NOTOPMOST, HWND_TOPMOST, ICON_BIG,
    ICON_SMALL, IDC_ARROW, IDC_SIZEWE, IMAGE_ICON, LR_DEFAULTCOLOR, MINMAXINFO, MSG, SC_MAXIMIZE,
    SC_RESTORE, SIZE_MAXIMIZED, SIZE_MINIMIZED, SIZE_RESTORED, SM_CXDRAG, SM_CXICON, SM_CXSCREEN,
    SM_CXSMICON, SM_CXVIRTUALSCREEN, SM_CYDRAG, SM_CYICON, SM_CYSCREEN, SM_CYSMICON,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_SHOW, SW_SHOWMAXIMIZED, WM_ACTIVATEAPP, WM_CHAR,
    WM_CLOSE, WM_DESTROY, WM_GETMINMAXINFO, WM_HOTKEY, WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_MOVE, WM_NCHITTEST, WM_PAINT, WM_RBUTTONUP, WM_SETFOCUS, WM_SETICON, WM_SETTINGCHANGE,
    WM_SIZE, WM_SYSCHAR, WM_SYSCOMMAND, WM_SYSKEYDOWN, WM_TIMER, WM_USER, MA_NOACTIVATE, WNDCLASSW,
    WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_OVERLAPPEDWINDOW,
    WS_POPUP,
};

const WM_TRAY_WAKE: u32 = WM_USER + 4;
const CARET_TIMER_ID: usize = 2;
const REFRESH_TIMER_ID: usize = 3;
const META_TIMER_ID: usize = 4;
const TOAST_TIMER_ID: usize = 5;
const QUICKLOOK_SWITCH_TIMER_ID: usize = 6;
const FOLDER_COUNT_TIMER_ID: usize = 7;
const DRAG_AUTOSCROLL_TIMER_ID: usize = 8;
const SAFE_TRIANGLE_TIMER_ID: usize = 9;
const TRASH_HOLD_TIMER_ID: usize = 10;
const WM_MOUSELEAVE: u32 = 0x02A3;

fn theme_mode_idx(mode: ThemeMode) -> usize {
    match mode {
        ThemeMode::Dark => 0,
        ThemeMode::Light => 1,
        ThemeMode::System => 2,
    }
}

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
    dragging_inline_scrollbar: bool,
    dragging_h_scrollbar: bool,
    dragging_col_div: Option<usize>,
    drag_col_header: Option<(TableColumn, f32)>,
    drag_col_reordering: bool,
    dragging_sv_pad: bool,
    dragging_hue_bar: bool,
    dragging_popup_sv: bool,
    dragging_popup_hue: bool,
    cascade: SettingsCascadeState,
    settings_win: SettingsWindowManager,
    last_mouse_dip: (f32, f32),
    drag_pending: Option<(i32, i32, Vec<String>)>,
    internal_drag: Option<(Vec<String>, Option<dnd::DragPreviewWindow>)>,
    drag_select_anchor: Option<u32>,
    drag_selected_by_idx: BTreeMap<u32, String>,
    drag_autoscroll_dir: i8,
    drag_autoscroll_ms: u32,
    deferred_collapse_row: Option<(usize, String)>,
    ole_initialized: bool,
    wheel_accum: i32,
    query_in_flight: bool,
    in_flight_query_offset: u32,
    rows_offset: u32,
    pending_scroll_query: bool,
    dirty_index_refresh: bool,
    pending_total_entries: Option<u64>,
    last_user_activity: Instant,
    status_toast: Option<(String, Instant)>,
    settings_scroll: f32,
    suppress_next_char: bool,
    suppress_next_syschar: bool,
    anim_last_tick: Option<Instant>,
    suppress_focus_loss: bool,
    restore_msg: u32,
    config_path: PathBuf,
    history_path: PathBuf,
    app_usage_path: PathBuf,
    config: AppConfig,
    strings: &'static Strings,
    state: AppState,
    renderer: Renderer,
    pipe: PipeClient,
    quicklook: QuickLookClient,
    updater: UpdaterHandle,
    manual_update_check: bool,
    app_loader: AppCatalogLoader,
    folder_loader: FolderTreeLoader,
    tree_req_id: u64,
    export_in_progress: bool,
    export_result: ExportSlot,
    meta: MetadataCache,
    real_icons: icons::RealIconCache,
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

    fn show_toast(&mut self, msg: String, ms: u64) {
        self.status_toast = Some((msg, Instant::now() + Duration::from_millis(ms)));
        unsafe {
            SetTimer(self.hwnd, TOAST_TIMER_ID, ms.saturating_add(50) as u32, None);
        }
        self.invalidate();
    }

    fn trigger_copy_toast(&mut self) {
        self.show_toast(self.strings.float_copied.to_string(), 1600);
    }

    fn schedule_quicklook_switch(&self) {
        if self.state.preview_session_active
            && self.config.preview_follow_selection
            && !(self.state.mode == WindowMode::FloatingBar && self.state.query.is_empty())
        {
            unsafe {
                SetTimer(self.hwnd, QUICKLOOK_SWITCH_TIMER_ID, 50, None);
            }
        }
    }

    fn trigger_quicklook_toggle(&mut self) {
        if self.state.mode == WindowMode::FloatingBar && self.state.query.is_empty() {
            return;
        }
        let paths = self.state.active_selected_paths();
        if paths.is_empty() {
            return;
        }
        if self.state.mode == WindowMode::FloatingBar {
            unsafe {
                let _ = SetWindowPos(
                    self.floating_hwnd,
                    HWND_NOTOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
        self.state.preview_session_active = !self.state.preview_session_active;
        if !self.state.preview_session_active {
            unsafe {
                let _ = KillTimer(self.hwnd, QUICKLOOK_SWITCH_TIMER_ID);
            }
        }
        self.quicklook.send_paths(QuickLookCommand::Toggle, paths);
    }

    fn record_history(&mut self) {
        if self.state.history.push(&self.state.query) {
            let _ = self.state.history.save_to(&self.history_path);
        }
    }

    fn schedule_folder_count(&self) {
        if self.state.mode == WindowMode::Hidden || !self.state.connected {
            return;
        }
        if let Some(row) = self.state.rows.get(self.state.selected_row) {
            if row.is_dir && self.state.get_folder_count(row).is_none() {
                unsafe {
                    SetTimer(self.hwnd, FOLDER_COUNT_TIMER_ID, 100, None);
                }
            }
        }
    }

    fn request_folder_count_now(&mut self) {
        if !self.state.connected {
            return;
        }
        if let Some(row) = self.state.rows.get(self.state.selected_row) {
            if row.is_dir && self.state.get_folder_count(row).is_none() {
                self.state.folder_count_req_id += 1;
                self.pipe.send(ClientRequest::FolderChildCount {
                    req_id: self.state.folder_count_req_id,
                    drive: row.drive,
                    entry_idx: row.entry_idx,
                    index_gen: self.state.index_gen,
                });
            }
        }
    }

    fn toggle_folder_expand(&mut self, row_idx: usize) {
        if self.state.mode != WindowMode::MainWindow {
            return;
        }
        let Some(row) = self.state.rows.get(row_idx) else {
            return;
        };
        if !row.is_dir {
            return;
        }
        let full = join_row_path(row);
        if self
            .state
            .expanded_folder
            .as_ref()
            .is_some_and(|e| e.origin_full_path.eq_ignore_ascii_case(&full))
        {
            self.state.expanded_folder = None;
            self.invalidate();
            return;
        }
        self.tree_req_id += 1;
        self.folder_loader.request(
            self.tree_req_id,
            full.clone(),
            full,
            Vec::new(),
            self.strings.folder_access_denied.to_string(),
        );
    }

    fn expand_folder_only(&mut self, row_idx: usize) {
        if self.state.mode != WindowMode::MainWindow {
            return;
        }
        let Some(row) = self.state.rows.get(row_idx) else {
            return;
        };
        if !row.is_dir {
            return;
        }
        let full = join_row_path(row);
        if self
            .state
            .expanded_folder
            .as_ref()
            .is_some_and(|e| e.origin_full_path.eq_ignore_ascii_case(&full))
        {
            return;
        }
        self.tree_req_id += 1;
        self.folder_loader.request(
            self.tree_req_id,
            full.clone(),
            full,
            Vec::new(),
            self.strings.folder_access_denied.to_string(),
        );
    }

    fn drill_into_subfolder(&mut self, child_idx: usize) {
        let Some(exp) = self.state.expanded_folder.as_ref() else {
            return;
        };
        let Some(child) = exp.children.get(child_idx) else {
            return;
        };
        if !child.is_dir {
            return;
        }
        let origin = exp.origin_full_path.clone();
        let mut stack = exp.parent_stack.clone();
        stack.push(exp.parent_full_path.clone());
        let next_path = child.full_path.clone();
        if !can_drill_into(&origin, &stack, &next_path) {
            return;
        }
        self.tree_req_id += 1;
        self.folder_loader.request(
            self.tree_req_id,
            origin,
            next_path,
            stack,
            self.strings.folder_access_denied.to_string(),
        );
    }

    fn step_up_folder(&mut self) {
        let Some(exp) = self.state.expanded_folder.as_ref() else {
            return;
        };
        if exp.parent_stack.is_empty() {
            self.state.expanded_folder = None;
            self.schedule_folder_count();
            self.invalidate();
            return;
        }
        let origin = exp.origin_full_path.clone();
        let mut stack = exp.parent_stack.clone();
        let prev_path = stack.pop().unwrap_or_else(|| origin.clone());
        self.tree_req_id += 1;
        self.folder_loader.request(
            self.tree_req_id,
            origin,
            prev_path,
            stack,
            self.strings.folder_access_denied.to_string(),
        );
    }

    fn inline_scroll_to_dip_y(&mut self, dip_y: f32) {
        let sb = self.renderer.inline_scrollbar;
        if !sb.visible {
            return;
        }
        let usable = (sb.track_h - sb.thumb_h).max(1.0);
        let rel = (dip_y - sb.track_y - sb.thumb_h * 0.5).clamp(0.0, usable);
        let frac = rel / usable;
        let max_vis = self.renderer.last_max_inline_visible.max(1);
        if let Some(exp) = self.state.expanded_folder.as_mut() {
            let max_sc = exp.max_inline_scroll(max_vis);
            let next = (frac * max_sc as f32).round().clamp(0.0, max_sc as f32) as usize;
            if next != exp.inline_scroll {
                exp.inline_scroll = next;
                self.invalidate();
            }
        }
    }

    fn drag_autoscroll_step(&self, dip_y: f32) -> (i8, u32) {
        let bounds = &self.renderer.row_hit_bounds;
        let (Some(&(_, top, _)), Some(&(_, _, bot))) = (bounds.first(), bounds.last()) else {
            return (0, 0);
        };
        let zone = if self.state.mode == WindowMode::FloatingBar {
            36.0
        } else {
            32.0
        };
        if dip_y <= top + zone {
            let ms = if dip_y < top - 18.0 {
                45
            } else if dip_y < top {
                75
            } else {
                130
            };
            (-1, ms)
        } else if dip_y >= bot - zone {
            let ms = if dip_y > bot + 18.0 {
                45
            } else if dip_y > bot {
                75
            } else {
                130
            };
            (1, ms)
        } else {
            (0, 0)
        }
    }

    fn update_drag_autoscroll_timer(&mut self, dip_y: f32) {
        let (dir, ms) = if self.drag_select_anchor.is_some() {
            self.drag_autoscroll_step(dip_y)
        } else {
            (0, 0)
        };
        if dir == 0 {
            if self.drag_autoscroll_dir != 0 {
                self.drag_autoscroll_dir = 0;
                self.drag_autoscroll_ms = 0;
                unsafe {
                    let _ = KillTimer(self.hwnd, DRAG_AUTOSCROLL_TIMER_ID);
                }
            }
        } else if dir != self.drag_autoscroll_dir || ms != self.drag_autoscroll_ms {
            self.drag_autoscroll_dir = dir;
            self.drag_autoscroll_ms = ms;
            unsafe {
                SetTimer(self.hwnd, DRAG_AUTOSCROLL_TIMER_ID, ms, None);
            }
        }
    }

    fn stop_drag_selection(&mut self) {
        let had_anchor = self.drag_select_anchor.take().is_some();
        self.drag_selected_by_idx.clear();
        if self.drag_autoscroll_dir != 0 {
            self.drag_autoscroll_dir = 0;
            self.drag_autoscroll_ms = 0;
            unsafe {
                let _ = KillTimer(self.hwnd, DRAG_AUTOSCROLL_TIMER_ID);
            }
        }
        if had_anchor {
            unsafe {
                let _ = ReleaseCapture();
            }
        }
    }

    fn start_drag_selection(&mut self, local_idx: usize) {
        let global_anchor = self.rows_offset.saturating_add(local_idx as u32);
        self.drag_select_anchor = Some(global_anchor);
        self.drag_selected_by_idx.clear();
        if let Some(row) = self.state.rows.get(local_idx) {
            self.drag_selected_by_idx
                .insert(global_anchor, join_row_path(row));
        }
        self.drag_autoscroll_dir = 0;
        self.drag_autoscroll_ms = 0;
    }

    fn sync_drag_selection_at_dip_y(&mut self, dip_y: f32) -> bool {
        let Some(anchor) = self.drag_select_anchor else {
            return false;
        };
        if self.state.rows.is_empty() {
            return false;
        }
        let max_local = self.state.rows.len() - 1;
        let local_idx = if self.drag_autoscroll_dir > 0
            && self.rows_offset.saturating_add(self.state.rows.len() as u32) as u64
                >= self.state.total_matches
        {
            max_local
        } else {
            let Some(idx) = self.row_idx_at_dip_y(dip_y) else {
                return false;
            };
            idx.min(max_local)
        };
        let target = self.rows_offset.saturating_add(local_idx as u32);
        let (lo, hi) = if anchor <= target {
            (anchor, target)
        } else {
            (target, anchor)
        };
        let prev_row = self.state.selected_row;
        let prev_count = self.state.selected_paths.len();

        // Remove entries outside the current contiguous range if the user reversed direction.
        self.drag_selected_by_idx.retain(|&g, _| g >= lo && g <= hi);
        for (i, row) in self.state.rows.iter().enumerate() {
            let g = self.rows_offset.saturating_add(i as u32);
            if g >= lo
                && g <= hi
                && (self.drag_selected_by_idx.len() < MAX_MULTI_SELECT
                    || self.drag_selected_by_idx.contains_key(&g))
            {
                self.drag_selected_by_idx.insert(g, join_row_path(row));
            }
        }
        self.state.selected_paths.clear();
        for path in self.drag_selected_by_idx.values().take(MAX_MULTI_SELECT) {
            self.state.selected_paths.insert(path.clone());
        }
        self.state.selected_row = local_idx;
        self.state.has_user_selection = true;
        self.state.expanded_folder = None;
        prev_row != local_idx || prev_count != self.state.selected_paths.len()
    }

    fn row_idx_at_dip_y(&self, dip_y: f32) -> Option<usize> {
        let bounds = &self.renderer.row_hit_bounds;
        if bounds.is_empty() {
            return None;
        }
        for &(idx, top, bot) in bounds {
            if dip_y >= top && dip_y < bot {
                return Some(idx);
            }
        }
        if let Some(&(first_idx, first_top, _)) = bounds.first() {
            if dip_y < first_top {
                return Some(first_idx);
            }
        }
        if let Some(&(last_idx, _, last_bot)) = bounds.last() {
            if dip_y >= last_bot {
                return Some(last_idx);
            }
        }
        None
    }

    fn start_export(&mut self, format: ExportFormat) {
        if self.export_in_progress {
            self.show_toast(self.strings.export_busy.to_string(), 2000);
            return;
        }
        if !self.state.connected {
            self.show_toast(self.strings.status_disconnected.to_string(), 2500);
            return;
        }
        if self.state.total_matches == 0 && !self.state.query.is_empty() {
            self.show_toast(self.strings.export_empty.to_string(), 2000);
            return;
        }
        self.export_in_progress = true;
        let omit_patterns = if self.config.omit_noisy_paths {
            self.config.omission_patterns.clone()
        } else {
            Vec::new()
        };
        let is_es = self.strings.info_folder == "Carpeta";
        spawn_export_job(
            self.hwnd.0 as usize,
            format,
            self.state.query.clone(),
            self.state.filter,
            omit_patterns,
            is_es,
            Arc::clone(&self.export_result),
        );
    }

    fn invalidate(&mut self) {
        if self.state.mode == WindowMode::FloatingBar {
            if self.state.sync_floating_height() {
                self.start_anim_timer();
            }
            self.height_dip = self.state.anim_height;
            let now = Instant::now();
            let toast_text = self
                .status_toast
                .as_ref()
                .and_then(|(m, u)| (now < *u).then_some(m.as_str()));
            self.renderer.paint_floating_layered(
                self.floating_hwnd,
                self.floating_x,
                self.floating_y,
                self.dpi,
                &self.state,
                &self.config,
                self.strings,
                &self.meta,
                &self.real_icons,
                toast_text,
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
        let max_apps = match self.state.mode {
            WindowMode::FloatingBar => FLOATING_MAX_ROWS,
            _ => 64,
        };
        self.state
            .refresh_app_matches(&self.config.app_prefix, max_apps);
        if self.state.app_mode {
            self.query_in_flight = false;
            self.pending_scroll_query = false;
            return;
        }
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
        self.in_flight_query_offset = self.state.scroll_offset;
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

    fn set_capturing_hotkey(&mut self, slot: Option<HotkeySlot>) {
        let prev = self.state.capturing_hotkey;
        if prev == slot {
            return;
        }
        if prev == Some(HotkeySlot::GlobalFloating) {
            let _ = shell_win32::register_global_hotkey(self.hwnd, &self.config.hotkey);
        }
        self.state.capturing_hotkey = slot;
        if slot == Some(HotkeySlot::GlobalFloating) {
            shell_win32::unregister_global_hotkey(self.hwnd);
        }
        self.invalidate();
        if self.cascade.main_open {
            self.sync_settings_popups();
        }
    }

    fn apply_captured_hotkey(&mut self, slot: HotkeySlot, new_cfg: HotkeyConfig) {
        match slot {
            HotkeySlot::GlobalFloating => {
                shell_win32::unregister_global_hotkey(self.hwnd);
                match shell_win32::register_global_hotkey(self.hwnd, &new_cfg) {
                    Ok(()) => {
                        self.config.hotkey = new_cfg;
                        let _ = self.config.save_to(&self.config_path);
                        self.state.status_error = None;
                    }
                    Err(e) => {
                        let _ = shell_win32::register_global_hotkey(self.hwnd, &self.config.hotkey);
                        let msg = format!("Atajo {} ocupado ({e})", new_cfg.display_label());
                        self.state.status_error = Some(msg.clone());
                        self.cascade.shortcut_error =
                            Some((msg, Instant::now() + Duration::from_secs(3)));
                        self.start_anim_timer();
                    }
                }
            }
            HotkeySlot::OpenMain => {
                self.config.open_main_hotkey = new_cfg;
                let _ = self.config.save_to(&self.config_path);
                self.state.status_error = None;
            }
            HotkeySlot::Preview => {
                self.config.preview_hotkey = new_cfg;
                let _ = self.config.save_to(&self.config_path);
                self.state.status_error = None;
            }
        }
        self.state.capturing_hotkey = None;
        self.invalidate();
        if self.cascade.main_open {
            self.sync_settings_popups();
        }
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

    fn perform_full_exit(&mut self) {
        self.internal_drag = None;
        self.stop_drag_selection();
        self.capture_main_window_geometry();
        let _ = self.config.save_to(&self.config_path);
        self.stop_anim_timer();
        self.vsync.shutdown();
        unsafe {
            for tid in [
                CARET_TIMER_ID,
                META_TIMER_ID,
                REFRESH_TIMER_ID,
                TOAST_TIMER_ID,
                QUICKLOOK_SWITCH_TIMER_ID,
                FOLDER_COUNT_TIMER_ID,
                DRAG_AUTOSCROLL_TIMER_ID,
            ] {
                let _ = KillTimer(self.hwnd, tid);
            }
            let _ = ShowWindow(self.floating_hwnd, SW_HIDE);
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        shell_win32::unregister_global_hotkey(self.hwnd);
        // Dropping the tray icon immediately removes it from the Windows notification area.
        self._tray = None;
        unsafe { PostQuitMessage(0) };
    }

    fn apply_action(&mut self, action: UiAction) {
        match action {
            UiAction::None => {}
            UiAction::HideWindow => unsafe {
                self.internal_drag = None;
                self.stop_drag_selection();
                self.capture_main_window_geometry();
                self.stop_anim_timer();
                let _ = KillTimer(self.hwnd, CARET_TIMER_ID);
                let _ = KillTimer(self.hwnd, QUICKLOOK_SWITCH_TIMER_ID);
                let _ = KillTimer(self.hwnd, FOLDER_COUNT_TIMER_ID);
                let _ = ShowWindow(self.floating_hwnd, SW_HIDE);
                let _ = ShowWindow(self.hwnd, SW_HIDE);
                self.close_settings_cascade_immediate();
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
                shell_win32::set_window_chrome(self.hwnd, true, self.config.is_dark());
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
                        let _ = SetWindowPos(
                            self.floating_hwnd,
                            HWND_TOPMOST,
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                        );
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
        let owner = if self.state.mode == WindowMode::FloatingBar {
            self.floating_hwnd
        } else {
            self.hwnd
        };
        if let Some(app) = self.state.active_app().cloned() {
            self.record_history();
            let res = launch_app(owner, &app.aumid);
            if res.is_ok() {
                self.state
                    .app_usage
                    .record_launch(&app.aumid, now_unix_secs());
                let _ = self.state.app_usage.save_to(&self.app_usage_path);
                let act = self.state.on_launch_result(true, None);
                self.apply_action(act);
            } else if let Err(msg) = res {
                let act = self.state.on_launch_result(false, Some(msg));
                self.apply_action(act);
            }
            self.invalidate();
            return;
        }
        if let Some(path) = self.state.selected_active_path() {
            let is_dir = self.state.selected_active_is_dir();
            self.record_history();
            // Open directories directly via `explorer.exe` so protected folders (e.g. `Prefetch`)
            // trigger Windows' native admin permission prompt just like Everything.
            let res = if is_dir {
                shell_win32::open_folder_in_explorer(owner, &path)
            } else {
                shell_win32::open_file(owner, &path)
            };
            match res {
                Ok(()) => {
                    let lower = path.to_ascii_lowercase();
                    if lower.ends_with(".exe") || lower.ends_with(".lnk") || lower.ends_with(".url")
                    {
                        self.state.app_usage.record_launch(&path, now_unix_secs());
                        let _ = self.state.app_usage.save_to(&self.app_usage_path);
                    }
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
                        if index_gen != self.state.index_gen {
                            self.state.folder_counts.clear();
                        }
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
                        if index_gen != self.state.index_gen {
                            self.state.folder_counts.clear();
                        }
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
                            let prev_sel_path = self.state.selected_full_path();
                            self.rows_offset = self.in_flight_query_offset;
                            self.state.total_matches = total_matches;
                            self.state.rows = rows;
                            let vis = self.renderer.visible_rows.max(1) as u64;
                            let max_off = total_matches.saturating_sub(vis).min(u32::MAX as u64) as u32;
                            if self.state.scroll_offset > max_off {
                                self.state.scroll_offset = max_off;
                            }
                            if let Some(exp) = &self.state.expanded_folder {
                                let parent_pos = self.state.rows.iter().position(|r| {
                                    r.is_dir
                                        && join_row_path(r)
                                            .eq_ignore_ascii_case(&exp.origin_full_path)
                                });
                                if let Some(pidx) = parent_pos {
                                    if exp.selected_child.is_none() {
                                        self.state.selected_row = pidx;
                                    }
                                } else {
                                    self.state.expanded_folder = None;
                                }
                            }
                            self.schedule_visible_metadata();
                            self.sort_visible_by_metadata_if_needed();
                            if self.state.selected_row >= self.state.rows.len() {
                                self.state.selected_row = 0;
                            }
                            if self.drag_select_anchor.is_some() {
                                self.sync_drag_selection_at_dip_y(self.last_mouse_dip.1);
                            }
                            if self.state.selected_full_path() != prev_sel_path {
                                self.schedule_quicklook_switch();
                            }
                            self.schedule_folder_count();
                            if self.state.sync_floating_height() {
                                self.start_anim_timer();
                            }
                            self.query_in_flight = false;
                            if self.pending_scroll_query {
                                self.dispatch_query();
                            }
                        }
                    }
                    ServiceEvent::FolderChildCountReply {
                        req_id: _,
                        drive,
                        entry_idx,
                        index_gen,
                        files,
                        dirs,
                    } => {
                        self.state
                            .insert_folder_count(drive, entry_idx, index_gen, files, dirs);
                    }
                    ServiceEvent::ExportChunk { .. } => {}
                    ServiceEvent::HelloReply { version, compatible } => {
                        if !compatible {
                            self.state.status_error = Some(format!(
                                "Versión IPC incompatible (UI v{} / servicio v{version}); reinstala JustFind",
                                file_index_core::ipc::IPC_PROTOCOL_VERSION
                            ));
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

    #[allow(clippy::too_many_arguments)]
    fn handle_click(
        &mut self,
        dip_x: f32,
        dip_y: f32,
        px: i32,
        py: i32,
        ctrl: bool,
        shift: bool,
        double: bool,
    ) {
        let hit = self.renderer.hit_test(dip_x, dip_y);
        match hit {
            HitTarget::MenuHeader(idx) => {
                self.close_settings_cascade();
                self.settings_scroll = 0.0;
                self.set_capturing_hotkey(None);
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
                    (0, 2) => self.start_export(ExportFormat::Csv),
                    (0, 3) => self.start_export(ExportFormat::Txt),
                    (0, 4) => {
                        self.state.mode = WindowMode::Hidden;
                        self.state.preview_session_active = false;
                        self.apply_action(UiAction::HideWindow);
                    }
                    (0, 5) => {
                        self.perform_full_exit();
                        return;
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
                        self.state.clear_view_overlays();
                        self.state.query_gen += 1;
                        self.state.scroll_offset = 0;
                        self.state.selected_row = 0;
                        self.state.has_user_selection = false;
                        self.dispatch_query();
                    }
                    (3, 0) => {
                        self.open_settings_cascade();
                        self.settings_scroll = 0.0;
                    }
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
                self.settings_scroll = 0.0;
                self.set_capturing_hotkey(None);
                if self.cascade.main_open && !self.cascade.main_closing {
                    self.close_settings_cascade();
                } else {
                    self.open_settings_cascade();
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
                self.close_settings_cascade();
                self.settings_scroll = 0.0;
                self.state.info_menu_open = false;
                self.state.close_history();
                self.set_capturing_hotkey(None);
                self.invalidate();
            }
            HitTarget::InfoBarName => {
                if let Some(path) = self.state.selected_active_path() {
                    shell_win32::set_clipboard_text(self.hwnd, &path);
                    self.trigger_copy_toast();
                }
            }
            HitTarget::InfoBarLocation => {
                if let Some(path) = self.state.selected_active_path() {
                    self.record_history();
                    shell_win32::reveal_in_folder(self.hwnd, &path);
                }
            }
            HitTarget::InlineScrollbarTrack | HitTarget::InlineScrollbarThumb => {
                self.dragging_inline_scrollbar = true;
                unsafe {
                    SetCapture(self.hwnd);
                }
                self.inline_scroll_to_dip_y(dip_y);
            }
            HitTarget::InlineBackRow => {
                self.step_up_folder();
            }
            HitTarget::FolderExpandToggle(idx) => {
                self.toggle_folder_expand(idx);
            }
            HitTarget::InlineChildRow(child_idx) => {
                let mut open_dir = false;
                if let Some(exp) = self.state.expanded_folder.as_mut() {
                    if let Some(child) = exp.children.get(child_idx) {
                        let path = child.full_path.clone();
                        let is_dir = child.is_dir;
                        exp.selected_child = Some(child_idx);
                        if ctrl {
                            self.state.toggle_select_path(path.clone(), None);
                        } else {
                            self.state.select_single_path(path.clone(), None);
                        }
                        if double {
                            if is_dir {
                                open_dir = true;
                            } else {
                                self.launch_selected();
                            }
                        } else {
                            let drag_paths = self.state.active_selected_paths();
                            self.drag_pending = Some((px, py, drag_paths));
                            self.schedule_quicklook_switch();
                            self.invalidate();
                        }
                    }
                }
                if open_dir {
                    self.drill_into_subfolder(child_idx);
                }
            }
            HitTarget::InlineOverflowRow => {
                if let Some(exp) = &self.state.expanded_folder {
                    let p = exp.parent_full_path.clone();
                    self.record_history();
                    let _ = shell_win32::open_file(self.hwnd, &p);
                }
            }
            HitTarget::HistoryItem(idx) => {
                if let Some(q) = self.state.history.entries.get(idx).cloned() {
                    self.state.close_history();
                    let act = self.state.on_text_changed(q);
                    self.state.cursor_pos = self.state.query.len();
                    self.apply_action(act);
                }
            }
            HitTarget::HistoryDelete(idx) => {
                if self.state.history.remove(idx) {
                    let _ = self.state.history.save_to(&self.history_path);
                    if self.state.history.entries.is_empty() {
                        self.state.close_history();
                    } else if self.state.history_index >= self.state.history.entries.len() {
                        self.state.history_index = self.state.history.entries.len() - 1;
                    }
                    self.state.sync_floating_height();
                    self.start_anim_timer();
                    self.invalidate();
                }
            }
            HitTarget::HistoryClear => {
                self.state.history.clear();
                let _ = self.state.history.save_to(&self.history_path);
                self.state.close_history();
                self.start_anim_timer();
                self.invalidate();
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
            HitTarget::RowSelectMargin(idx) => {
                self.state.open_menu = None;
                if let Some(exp) = self.state.expanded_folder.as_mut() {
                    exp.selected_child = None;
                }
                let row_path = self.state.rows.get(idx).map(join_row_path);
                self.deferred_collapse_row = None;
                self.drag_pending = None;
                self.stop_drag_selection();

                if ctrl {
                    if let Some(p) = row_path.clone() {
                        self.state.toggle_select_path(p, Some(idx));
                    }
                    self.start_drag_selection(idx);
                } else if shift {
                    self.state.select_range_rows(idx);
                    self.start_drag_selection(self.state.row_selection_anchor.unwrap_or(idx));
                } else {
                    self.state.selected_row = idx;
                    self.state.row_selection_anchor = Some(idx);
                    self.state.selected_paths.clear();
                    if let Some(p) = row_path.clone() {
                        self.state.selected_paths.insert(p);
                    }
                    self.state.has_user_selection = true;
                    self.start_drag_selection(idx);
                }
                if let Some(p) = row_path {
                    if self.meta.get_meta(&p).is_none() {
                        self.meta.request_single(p);
                    }
                }
                self.start_anim_timer();
                self.schedule_quicklook_switch();
                self.schedule_folder_count();
                if double {
                    self.stop_drag_selection();
                    self.launch_selected();
                } else {
                    let cap_hwnd = if self.state.mode == WindowMode::FloatingBar {
                        self.floating_hwnd
                    } else {
                        self.hwnd
                    };
                    unsafe {
                        SetCapture(cap_hwnd);
                    }
                    self.invalidate();
                }
            }
            HitTarget::AppRow(ai) => {
                self.state.open_menu = None;
                self.state.selected_app = Some(ai);
                self.state.has_user_selection = true;
                if double || self.state.mode == WindowMode::FloatingBar {
                    self.launch_selected();
                } else {
                    self.invalidate();
                }
            }
            HitTarget::ResultRow(idx) => {
                self.state.open_menu = None;
                self.state.selected_app = None;
                if let Some(exp) = self.state.expanded_folder.as_mut() {
                    exp.selected_child = None;
                }
                let row_path = self.state.rows.get(idx).map(join_row_path);
                let was_selected = row_path
                    .as_deref()
                    .is_some_and(|p| self.state.is_path_selected(p));
                self.deferred_collapse_row = None;
                self.stop_drag_selection();
                self.drag_pending = None;

                if ctrl {
                    if let Some(p) = row_path.clone() {
                        self.state.toggle_select_path(p, Some(idx));
                    }
                } else if shift {
                    self.state.select_range_rows(idx);
                } else if self.state.selected_paths.len() > 1 && was_selected {
                    // Defer collapsing multi-selection until mouse-up so user can drag all selected rows
                    self.deferred_collapse_row = row_path.clone().map(|p| (idx, p));
                } else {
                    self.state.selected_row = idx;
                    self.state.row_selection_anchor = Some(idx);
                    self.state.selected_paths.clear();
                    if let Some(p) = row_path.clone() {
                        self.state.selected_paths.insert(p);
                    }
                    self.state.has_user_selection = true;
                }
                if let Some(p) = row_path {
                    if self.meta.get_meta(&p).is_none() {
                        self.meta.request_single(p);
                    }
                }
                self.start_anim_timer();
                self.schedule_quicklook_switch();
                self.schedule_folder_count();
                if double {
                    self.launch_selected();
                } else {
                    if !ctrl && !shift {
                        // Dragging the body of any row initiates Drag & Drop; sweep multi-select
                        // lives exclusively on the lateral margins (`RowSelectMargin`).
                        let drag_paths = self.state.active_selected_paths();
                        if !drag_paths.is_empty() {
                            self.drag_pending = Some((px, py, drag_paths));
                        }
                    }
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
                let next = if self.state.capturing_hotkey == Some(HotkeySlot::GlobalFloating) {
                    None
                } else {
                    Some(HotkeySlot::GlobalFloating)
                };
                self.set_capturing_hotkey(next);
            }
            HitTarget::SettingsOpenMainHotkey => {
                let next = if self.state.capturing_hotkey == Some(HotkeySlot::OpenMain) {
                    None
                } else {
                    Some(HotkeySlot::OpenMain)
                };
                self.set_capturing_hotkey(next);
            }
            HitTarget::SettingsPreviewHotkey => {
                let next = if self.state.capturing_hotkey == Some(HotkeySlot::Preview) {
                    None
                } else {
                    Some(HotkeySlot::Preview)
                };
                self.set_capturing_hotkey(next);
            }
            HitTarget::SettingsTogglePreviewFollow => {
                self.config.preview_follow_selection = !self.config.preview_follow_selection;
                let _ = self.config.save_to(&self.config_path);
                self.invalidate();
            }
            HitTarget::SettingsToggleStartup => {
                self.config.start_with_windows = !self.config.start_with_windows;
                shell_win32::sync_start_with_windows(self.config.start_with_windows);
                let _ = self.config.save_to(&self.config_path);
                self.invalidate();
            }
            HitTarget::SettingsToggleCloseExits => {
                self.config.close_exits_app = !self.config.close_exits_app;
                let _ = self.config.save_to(&self.config_path);
                self.invalidate();
            }
            HitTarget::SettingsAppPrefix => {
                self.set_capturing_hotkey(None);
                self.state.editing_app_prefix = !self.state.editing_app_prefix;
                if !self.state.editing_app_prefix {
                    self.config.app_prefix = normalize_app_prefix(&self.config.app_prefix);
                    let _ = self.config.save_to(&self.config_path);
                }
                self.invalidate();
            }
            HitTarget::SettingsOpenFloating => {
                self.state.settings_open = false;
                self.settings_scroll = 0.0;
                self.set_capturing_hotkey(None);
                let act = self.state.on_global_hotkey();
                self.apply_action(act);
            }
            HitTarget::SettingsClose => {
                self.state.settings_open = false;
                self.settings_scroll = 0.0;
                self.set_capturing_hotkey(None);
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

    fn open_settings_cascade(&mut self) {
        self.state.open_menu = None;
        self.state.info_menu_open = false;
        self.state.settings_open = true;
        self.cascade.open_main();
        self.cascade.snap_mode_index(theme_mode_idx(self.config.theme_mode));
        self.cascade.sync_picker_hsv_from_config(&self.config);
        self.update_settings_anchor();
        self.sync_settings_popups();
        self.start_anim_timer();
    }

    fn close_settings_cascade(&mut self) {
        unsafe {
            let _ = KillTimer(self.hwnd, TRASH_HOLD_TIMER_ID);
        }
        if self.cascade.cancel_presets_preview(&mut self.config) {
            self.apply_theme_refresh();
        }
        if self.cascade.main_open && !self.cascade.main_closing {
            self.cascade.close_all();
            self.cascade.main_anim_elapsed_ms = 0.0;
            self.state.settings_open = false;
            self.state.editing_app_prefix = false;
            self.start_anim_timer();
        } else if !self.cascade.main_open {
            self.state.settings_open = false;
        }
    }

    fn close_settings_cascade_immediate(&mut self) {
        unsafe {
            let _ = KillTimer(self.hwnd, SAFE_TRIANGLE_TIMER_ID);
            let _ = KillTimer(self.hwnd, TRASH_HOLD_TIMER_ID);
            if self.dragging_popup_sv || self.dragging_popup_hue {
                let _ = ReleaseCapture();
            }
        }
        let restored = self.cascade.cancel_presets_preview(&mut self.config);
        self.cascade.close_all_immediate();
        self.settings_win.hide_all();
        self.state.settings_open = false;
        self.state.editing_app_prefix = false;
        self.dragging_popup_sv = false;
        self.dragging_popup_hue = false;
        if restored {
            shell_win32::set_window_chrome(
                self.hwnd,
                self.state.mode == WindowMode::MainWindow,
                self.config.is_dark(),
            );
            self.invalidate();
        }
    }

    fn close_all_menus_on_deactivate(&mut self) {
        self.close_settings_cascade_immediate();
        self.state.open_menu = None;
        self.state.info_menu_open = false;
        self.state.close_history();
        self.set_capturing_hotkey(None);
        self.invalidate();
    }

    fn update_settings_anchor(&mut self) {
        let r = self.renderer.last_more_rect;
        let s = self.scale();
        let mut tl = POINT {
            x: (r.x * s).round() as i32,
            y: (r.y * s).round() as i32,
        };
        let mut br = POINT {
            x: ((r.x + r.w) * s).round() as i32,
            y: ((r.y + r.h) * s).round() as i32,
        };
        unsafe {
            let _ = ClientToScreen(self.hwnd, &mut tl);
            let _ = ClientToScreen(self.hwnd, &mut br);
        }
        self.settings_win.main_anchor_rect_px = RECT {
            left: tl.x,
            top: tl.y,
            right: br.x,
            bottom: br.y,
        };
    }

    fn sync_settings_popups(&mut self) {
        let show_update = self.updater.available.is_some() && !self.updater.dismissed;
        self.state.update_available = show_update;
        self.cascade.update_available = show_update;
        if !self.cascade.main_open || self.state.mode != WindowMode::MainWindow {
            self.settings_win.hide_all();
            return;
        }
        self.update_settings_anchor();
        let update_view = UpdateView {
            info: self.updater.available.as_ref(),
            checking: self.updater.checking,
            downloading: self.updater.downloading,
            download_pct: self.updater.download_pct,
            error: self.updater.last_error.as_deref(),
        };
        self.settings_win.sync_and_render(
            self.hwnd,
            settings_popup_wndproc,
            self.dpi,
            &mut self.cascade,
            &self.state,
            &self.config,
            self.strings,
            update_view,
        );
    }

    fn active_preset_index(&self) -> Option<usize> {
        let is_es = self.strings.info_folder == "Carpeta";
        let active_label = self
            .cascade
            .presets_snapshot
            .as_ref()
            .and_then(|s| s.active_custom_theme.as_deref().or(s.active_catalog_theme.as_deref()))
            .map(str::to_string)
            .unwrap_or_else(|| self.config.active_preset_label(is_es));
        self.settings_win.last_visible_presets.iter().position(|entry| {
            entry.name.eq_ignore_ascii_case(&active_label)
                || (entry.source == ThemeSource::Builtin
                    && active_label.eq_ignore_ascii_case("Oscuro")
                    && entry.name.starts_with("Oscuro pred"))
        })
    }

    fn start_trash_hold(&mut self, idx: usize, name: String, source: TrashHoldSource) {
        self.cascade.trash_hold = Some(TrashHoldState {
            idx,
            name,
            started_at: Instant::now(),
            source,
        });
        unsafe {
            SetTimer(self.hwnd, TRASH_HOLD_TIMER_ID, 33, None);
        }
        self.start_anim_timer();
        self.sync_settings_popups();
    }

    fn cancel_trash_hold(&mut self, release_capture: bool) {
        let was_mouse = self
            .cascade
            .trash_hold
            .as_ref()
            .is_some_and(|h| h.source == TrashHoldSource::Mouse);
        self.cascade.trash_hold = None;
        self.cascade.enter_hold_pending = None;
        unsafe {
            let _ = KillTimer(self.hwnd, TRASH_HOLD_TIMER_ID);
            if release_capture && was_mouse {
                let _ = ReleaseCapture();
            }
        }
    }

    fn finalize_deleted_theme(&mut self, name: String) {
        let deleted = self.config.delete_custom_theme(&name);
        if deleted {
            if let Some(snap) = self.cascade.presets_snapshot.as_mut() {
                if snap
                    .active_custom_theme
                    .as_deref()
                    .is_some_and(|a| a.eq_ignore_ascii_case(&name))
                {
                    snap.active_custom_theme = None;
                }
            }
            let _ = self.config.save_to(&self.config_path);
            self.show_toast(self.strings.settings_theme_deleted.to_string(), 1800);
        }
        let is_es = self.strings.info_folder == "Carpeta";
        let polarity = self
            .cascade
            .presets_polarity_dark
            .unwrap_or_else(|| self.config.is_dark());
        let new_count = desktop_search_ui::themes::filter_themes_for_polarity(
            &self.settings_win.theme_catalog,
            &self.config.custom_themes,
            polarity,
            is_es,
        )
        .len();
        if new_count == 0 {
            self.cascade.presets_highlight = None;
            self.cascade.presets_scroll = 0;
        } else {
            if let Some(h) = self.cascade.presets_highlight {
                self.cascade.presets_highlight = Some(h.min(new_count - 1));
            }
            let max_sc = new_count.saturating_sub(PRESETS_MAX_VISIBLE);
            self.cascade.presets_scroll = self.cascade.presets_scroll.min(max_sc);
        }
        self.apply_theme_refresh();
    }

    /// Unified hold-to-delete & fade-out completion driver invoked by BOTH `WM_VSYNC_TICK`
    /// and `TRASH_HOLD_TIMER_ID` so low-priority `WM_TIMER` starvation never misses a delete.
    fn poll_trash_hold(&mut self) {
        let now = Instant::now();

        // 1. Promote a held Enter press on a UserSaved theme into a full circular hold-to-delete.
        if let Some((idx, name, pressed_at)) = self.cascade.enter_hold_pending.clone() {
            let enter_down = unsafe { (GetAsyncKeyState(VK_RETURN.0 as i32) as u16 & 0x8000) != 0 };
            if !enter_down {
                // Short tap (released before arm threshold) -> select theme!
                self.cascade.enter_hold_pending = None;
                unsafe {
                    let _ = KillTimer(self.hwnd, TRASH_HOLD_TIMER_ID);
                }
                self.commit_preset_at(idx);
                return;
            }
            if now.saturating_duration_since(pressed_at).as_millis() as u64 >= ENTER_DELETE_ARM_MS {
                self.cascade.enter_hold_pending = None;
                self.start_trash_hold(idx, name, TrashHoldSource::EnterKey);
                return;
            }
        }

        // 2. Drive active hold-to-delete ring (mouse or Enter key).
        if let Some(hold) = self.cascade.trash_hold.clone() {
            let still_down = match hold.source {
                TrashHoldSource::Mouse => {
                    unsafe { (GetAsyncKeyState(0x01) as u16 & 0x8000) != 0 }
                }
                TrashHoldSource::EnterKey => {
                    unsafe { (GetAsyncKeyState(VK_RETURN.0 as i32) as u16 & 0x8000) != 0 }
                }
            };
            if !still_down {
                self.cancel_trash_hold(true);
                self.sync_settings_popups();
                return;
            }
            let prog = self.cascade.trash_hold_progress(hold.idx, now);
            if prog >= 1.0 {
                self.cancel_trash_hold(true);
                // Start smooth fade-out animation before actually removing from list & config.toml.
                self.cascade.deleting_theme = Some(DeletingTheme {
                    name: hold.name,
                    elapsed_ms: 0.0,
                });
                self.start_anim_timer();
                self.sync_settings_popups();
                return;
            }
            self.sync_settings_popups();
        }

        // 3. Finalize theme deletion once fade-out completes.
        if let Some(done_name) = self.cascade.take_finished_delete() {
            self.finalize_deleted_theme(done_name);
        }
    }

    fn preview_preset_at(&mut self, idx: usize) {
        let Some(entry) = self.settings_win.last_visible_presets.get(idx).cloned() else {
            return;
        };
        if self.cascade.is_theme_deleting(&entry.name) {
            return;
        }
        if self.cascade.presets_highlight == Some(idx) {
            return;
        }
        self.cascade.presets_highlight = Some(idx);
        self.config.custom_bg = entry.bg;
        self.config.custom_fg = entry.fg;
        self.config.custom_accent = entry.accent;
        match entry.source {
            ThemeSource::UserSaved => {
                self.config.theme_preset = ThemePreset::Custom;
                self.config.active_custom_theme = Some(entry.name);
                self.config.active_catalog_theme = None;
            }
            ThemeSource::Builtin | ThemeSource::ImportedLocal => {
                self.config.theme_preset = ThemePreset::Custom;
                self.config.active_custom_theme = None;
                self.config.active_catalog_theme = Some(entry.name);
            }
        }
        self.config.theme_tokens = derive_theme_tokens(
            &self.config.custom_bg,
            &self.config.custom_fg,
            &self.config.custom_accent,
        );
        self.cascade.sync_picker_hsv_from_config(&self.config);
        self.apply_theme_refresh();
    }

    fn commit_preset_at(&mut self, idx: usize) {
        let Some(entry) = self.settings_win.last_visible_presets.get(idx).cloned() else {
            return;
        };
        if self.cascade.is_theme_deleting(&entry.name) {
            return;
        }
        match entry.source {
            ThemeSource::UserSaved => {
                self.config.apply_custom_theme(&entry.name);
            }
            ThemeSource::Builtin | ThemeSource::ImportedLocal => {
                self.config.apply_catalog_palette(
                    &entry.name,
                    &entry.bg,
                    &entry.fg,
                    &entry.accent,
                );
            }
        }
        self.cascade.commit_presets_selection();
        self.cascade.sync_picker_hsv_from_config(&self.config);
        let _ = self.config.save_to(&self.config_path);
        self.start_anim_timer();
        self.apply_theme_refresh();
    }

    fn apply_theme_refresh(&mut self) {
        self.cascade.set_mode_target(theme_mode_idx(self.config.theme_mode));
        shell_win32::set_window_chrome(
            self.hwnd,
            self.state.mode == WindowMode::MainWindow,
            self.config.is_dark(),
        );
        self.invalidate();
        self.sync_settings_popups();
    }

    fn apply_popup_sv_pick(&mut self, dip_x: f32, dip_y: f32) {
        let (rx, ry, rw, rh) = self.settings_win.picker_sv_rect;
        if rw <= 1.0 || rh <= 1.0 {
            return;
        }
        let s = ((dip_x - rx) / rw).clamp(0.0, 1.0);
        let v = 1.0 - ((dip_y - ry) / rh).clamp(0.0, 1.0);
        let tgt = self.cascade.picker_target;
        let idx = color_target_idx(tgt);
        let h = self.cascade.picker_hsv[idx].0;
        self.cascade.picker_hsv[idx] = (h, s, v);
        self.config
            .set_custom_color(tgt, desktop_search_ui::config::hsv_to_hex(h, s, v));
        self.apply_theme_refresh();
    }

    fn apply_popup_hue_pick(&mut self, dip_x: f32) {
        let (rx, _, rw, _) = self.settings_win.picker_hue_rect;
        if rw <= 1.0 {
            return;
        }
        let h = ((dip_x - rx) / rw).clamp(0.0, 1.0) * 359.5;
        let tgt = self.cascade.picker_target;
        let idx = color_target_idx(tgt);
        let (_, s, v) = self.cascade.picker_hsv[idx];
        self.cascade.picker_hsv[idx] = (h, s, v);
        self.config
            .set_custom_color(tgt, desktop_search_ui::config::hsv_to_hex(h, s, v));
        self.apply_theme_refresh();
    }

    fn handle_popup_move(&mut self, kind: PopupKind, dip_x: f32, dip_y: f32) {
        if self.dragging_popup_sv {
            self.apply_popup_sv_pick(dip_x, dip_y);
            return;
        }
        if self.dragging_popup_hue {
            self.apply_popup_hue_pick(dip_x);
            return;
        }
        let hit = self.settings_win.hit_test(kind, dip_x, dip_y);

        // Track `Guardar tema` animated hover (30% <-> 70% accent opacity).
        let next_save_hovered = kind == PopupKind::Sub && hit == CascadeHit::SaveThemeBtn;
        if self.cascade.save_hovered != next_save_hovered {
            self.cascade.save_hovered = next_save_hovered;
            self.start_anim_timer();
        }

        // Cancel mouse hold-to-delete if pointer moves off the active trash button.
        if let Some(hold) = &self.cascade.trash_hold {
            if hold.source == TrashHoldSource::Mouse {
                let h_idx = hold.idx;
                let still_on = kind == PopupKind::Presets
                    && matches!(hit, CascadeHit::PresetCustomDelete(i) if i == h_idx);
                if !still_on {
                    self.cancel_trash_hold(true);
                    self.sync_settings_popups();
                }
            }
        }

        // Live-preview presets on REAL pointer motion only (ignore synthesized WM_MOUSEMOVE so
        // arrow-key navigation never snaps back to the stationary mouse row).
        if kind == PopupKind::Presets {
            let mut pt = POINT::default();
            if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                let cur_px = (pt.x, pt.y);
                let moved = self.cascade.last_presets_cursor_px != Some(cur_px);
                self.cascade.last_presets_cursor_px = Some(cur_px);
                if moved {
                    if let CascadeHit::PresetEntry(idx) = &hit {
                        self.preview_preset_at(*idx);
                    }
                }
            }
        }

        if kind != PopupKind::Main {
            // Pointer safely entered the submenu (or level-2 popup): cancel any pending category switch.
            if self.cascade.pending_category.take().is_some() {
                unsafe {
                    let _ = KillTimer(self.hwnd, SAFE_TRIANGLE_TIMER_ID);
                }
            }
            self.cascade.safe_triangle = None;
        }
        if kind == PopupKind::Main {
            // Lock category hover switching while any level-2 popup or inline edit is open
            // (explicit click required to change category so crossing over never loses the picker).
            if self.cascade.hover_locked_by_level2() {
                if self.cascade.pending_category.take().is_some() {
                    unsafe {
                        let _ = KillTimer(self.hwnd, SAFE_TRIANGLE_TIMER_ID);
                    }
                }
                self.cascade.safe_triangle = None;
                if self.settings_win.hover_popup != Some(kind) || self.settings_win.hover_hit != hit
                {
                    self.settings_win.hover_popup = Some(kind);
                    self.settings_win.hover_hit = hit;
                    self.sync_settings_popups();
                }
                return;
            }
            let mut pt = POINT::default();
            let _ = unsafe { GetCursorPos(&mut pt) };
            let px = pt.x as f32;
            let py = pt.y as f32;
            let prev = self.cascade.last_main_cursor.unwrap_or((px, py));
            let dx = px - prev.0;
            let moving_toward_sub = if self.cascade.sub_opened_right {
                dx > 0.5
            } else {
                dx < -0.5
            };
            let moving_away_from_sub = if self.cascade.sub_opened_right {
                dx < -2.0
            } else {
                dx > 2.0
            };
            self.cascade.last_main_cursor = Some((px, py));

            if let CascadeHit::Category(next_cat) = hit {
                if self.cascade.active_category == Some(next_cat) {
                    if self.cascade.pending_category.take().is_some() {
                        unsafe {
                            let _ = KillTimer(self.hwnd, SAFE_TRIANGLE_TIMER_ID);
                        }
                    }
                    // Anchor safe triangle at previous cursor point when heading toward submenu.
                    if let Some((sl, st, sr, sb)) = self.settings_win.sub_screen_rect_px(self.scale())
                    {
                        let anchor = if moving_toward_sub { prev } else { (px, py) };
                        self.cascade.safe_triangle = Some(SafeTriangle::toward_submenu(
                            anchor.0,
                            anchor.1,
                            sl,
                            st,
                            sr,
                            sb,
                            self.cascade.sub_opened_right,
                        ));
                    }
                } else {
                    let tri_blocks = !moving_away_from_sub
                        && self
                            .cascade
                            .safe_triangle
                            .is_some_and(|tri| tri.contains_active(px, py, Instant::now()));
                    if tri_blocks {
                        // Defer switch briefly: if user glides diagonally to submenu it cancels,
                        // if user pauses on this row the timer switches cleanly without extra wiggle.
                        self.cascade.pending_category = Some(next_cat);
                        unsafe {
                            SetTimer(self.hwnd, SAFE_TRIANGLE_TIMER_ID, 150, None);
                        }
                        return;
                    }
                    unsafe {
                        let _ = KillTimer(self.hwnd, SAFE_TRIANGLE_TIMER_ID);
                    }
                    self.cascade.pending_category = None;
                    self.cascade.select_category(next_cat, true);
                    self.set_capturing_hotkey(None);
                    self.state.editing_app_prefix = false;
                    self.sync_settings_popups();
                    if let Some((sl, st, sr, sb)) =
                        self.settings_win.sub_screen_rect_px(self.scale())
                    {
                        self.cascade.safe_triangle = Some(SafeTriangle::toward_submenu(
                            px,
                            py,
                            sl,
                            st,
                            sr,
                            sb,
                            self.cascade.sub_opened_right,
                        ));
                    }
                    self.start_anim_timer();
                }
            } else {
                unsafe {
                    let _ = KillTimer(self.hwnd, SAFE_TRIANGLE_TIMER_ID);
                }
                self.cascade.pending_category = None;
                self.cascade.safe_triangle = None;
            }
        }
        if self.settings_win.hover_popup != Some(kind) || self.settings_win.hover_hit != hit {
            self.settings_win.hover_popup = Some(kind);
            self.settings_win.hover_hit = hit;
            self.sync_settings_popups();
        }
    }

    fn handle_popup_click(&mut self, kind: PopupKind, hwnd_popup: HWND, dip_x: f32, dip_y: f32) {
        let hit = self.settings_win.hit_test(kind, dip_x, dip_y);
        self.settings_win.pressed_hit = hit.clone();
        // Clicking anywhere else in the submenu commits/cancels inline edits cleanly.
        if !matches!(hit, CascadeHit::ColorHex(_)) && self.cascade.editing_hex.is_some() {
            self.commit_hex_edit();
        }
        if !matches!(hit, CascadeHit::SaveThemeBtn) && self.cascade.saving_theme {
            self.cascade.saving_theme = false;
            self.cascade.theme_name_buf.clear();
        }
        if !matches!(hit, CascadeHit::PresetCustomDelete(_))
            && (self.cascade.trash_hold.is_some() || self.cascade.enter_hold_pending.is_some())
        {
            self.cancel_trash_hold(true);
        }
        // Clicking anywhere else inside `Temas` (or blank area of `Main`) dismisses open Level-2 popups cleanly.
        if matches!(kind, PopupKind::Sub | PopupKind::Main) {
            let mut restored_theme = false;
            let mut dismissed_any = false;
            if self.cascade.presets_open
                && self.cascade.presets_target_alpha > 0.5
                && !matches!(hit, CascadeHit::PresetsBtn)
            {
                restored_theme = self.cascade.cancel_presets_preview(&mut self.config);
                dismissed_any = true;
            }
            if self.cascade.picker_open
                && self.cascade.picker_target_alpha > 0.5
                && !matches!(hit, CascadeHit::ColorSwatch(_) | CascadeHit::ColorHex(_))
            {
                self.cascade.picker_target_alpha = 0.0;
                dismissed_any = true;
            }
            if dismissed_any {
                self.start_anim_timer();
                if restored_theme {
                    self.apply_theme_refresh();
                } else {
                    self.sync_settings_popups();
                }
            }
        }
        match hit {
            CascadeHit::Category(cat) => {
                if self.cascade.active_category != Some(cat)
                    && self.cascade.cancel_presets_preview(&mut self.config)
                {
                    self.apply_theme_refresh();
                }
                self.cascade.safe_triangle = None;
                self.cascade.select_category(cat, true);
                self.set_capturing_hotkey(None);
                self.state.editing_app_prefix = false;
                self.start_anim_timer();
                self.sync_settings_popups();
            }
            CascadeHit::ThemeModeBtn(mode) => {
                let _ = self.cascade.cancel_presets_preview(&mut self.config);
                let sys_dark = shell_win32::is_system_dark_mode();
                self.config.apply_theme_mode(mode, sys_dark);
                self.cascade.set_mode_target(theme_mode_idx(mode));
                self.cascade.presets_scroll = 0;
                self.cascade.sync_picker_hsv_from_config(&self.config);
                let _ = self.config.save_to(&self.config_path);
                self.start_anim_timer();
                self.apply_theme_refresh();
            }
            CascadeHit::ResetThemeBtn => {
                if !self.config.is_default_palette() {
                    let _ = self.cascade.cancel_presets_preview(&mut self.config);
                    let reset_preset = if self.config.is_dark() {
                        ThemePreset::DarkUnified
                    } else {
                        ThemePreset::LightUnified
                    };
                    self.config.apply_preset(reset_preset);
                    self.cascade.sync_picker_hsv_from_config(&self.config);
                    let _ = self.config.save_to(&self.config_path);
                    self.show_toast(self.strings.settings_theme_reset.to_string(), 1600);
                    self.apply_theme_refresh();
                } else {
                    self.sync_settings_popups();
                }
            }
            CascadeHit::PresetsBtn => {
                if let Some(snap) = self.cascade.toggle_presets(&self.config) {
                    snap.restore_into(&mut self.config);
                    self.cascade.sync_picker_hsv_from_config(&self.config);
                    self.start_anim_timer();
                    self.apply_theme_refresh();
                } else {
                    self.start_anim_timer();
                    self.sync_settings_popups();
                }
            }
            CascadeHit::ColorSwatch(tgt) => {
                if self.cascade.cancel_presets_preview(&mut self.config) {
                    self.apply_theme_refresh();
                }
                self.cascade.toggle_picker(tgt, &self.config);
                self.start_anim_timer();
                self.sync_settings_popups();
            }
            CascadeHit::ColorHex(tgt) => {
                if self.cascade.editing_hex != Some(tgt) {
                    self.cascade.editing_hex = Some(tgt);
                    self.cascade.hex_buf = self.config.get_custom_color(tgt).to_ascii_uppercase();
                    self.cascade.hex_select_all = true;
                }
                self.sync_settings_popups();
            }
            CascadeHit::SaveThemeBtn => {
                if has_unsaved_theme_changes(&self.config, &self.settings_win.theme_catalog)
                    && !self.cascade.saving_theme
                {
                    self.cascade.saving_theme = true;
                    self.cascade.theme_name_buf.clear();
                }
                self.sync_settings_popups();
            }
            CascadeHit::PresetEntry(idx) => {
                self.commit_preset_at(idx);
            }
            CascadeHit::PresetCustomDelete(idx) => {
                if let Some(entry) = self.settings_win.last_visible_presets.get(idx).cloned() {
                    if entry.source == ThemeSource::UserSaved
                        && !self.cascade.is_theme_deleting(&entry.name)
                    {
                        unsafe {
                            SetCapture(hwnd_popup);
                        }
                        self.start_trash_hold(idx, entry.name, TrashHoldSource::Mouse);
                    }
                }
            }
            CascadeHit::PresetScrollMore => {
                let total = self.settings_win.last_visible_presets.len();
                let max_sc = total.saturating_sub(PRESETS_MAX_VISIBLE);
                self.cascade.presets_scroll = (self.cascade.presets_scroll + 3).min(max_sc);
                self.sync_settings_popups();
            }
            CascadeHit::PresetScrollUp => {
                self.cascade.presets_scroll = self.cascade.presets_scroll.saturating_sub(3);
                self.sync_settings_popups();
            }
            CascadeHit::PickerSvPad => {
                self.dragging_popup_sv = true;
                unsafe {
                    SetCapture(hwnd_popup);
                }
                self.apply_popup_sv_pick(dip_x, dip_y);
            }
            CascadeHit::PickerHueBar => {
                self.dragging_popup_hue = true;
                unsafe {
                    SetCapture(hwnd_popup);
                }
                self.apply_popup_hue_pick(dip_x);
            }
            CascadeHit::LangItem(pref) => {
                self.config.language = pref;
                self.strings = resolve_strings(pref);
                let _ = self.config.save_to(&self.config_path);
                self.invalidate();
                self.sync_settings_popups();
            }
            CascadeHit::ShortcutGlobal => {
                let next = if self.state.capturing_hotkey == Some(HotkeySlot::GlobalFloating) {
                    None
                } else {
                    Some(HotkeySlot::GlobalFloating)
                };
                self.state.editing_app_prefix = false;
                self.set_capturing_hotkey(next);
                self.sync_settings_popups();
            }
            CascadeHit::ShortcutOpenMain => {
                let next = if self.state.capturing_hotkey == Some(HotkeySlot::OpenMain) {
                    None
                } else {
                    Some(HotkeySlot::OpenMain)
                };
                self.state.editing_app_prefix = false;
                self.set_capturing_hotkey(next);
                self.sync_settings_popups();
            }
            CascadeHit::ShortcutPreview => {
                let next = if self.state.capturing_hotkey == Some(HotkeySlot::Preview) {
                    None
                } else {
                    Some(HotkeySlot::Preview)
                };
                self.state.editing_app_prefix = false;
                self.set_capturing_hotkey(next);
                self.sync_settings_popups();
            }
            CascadeHit::ShortcutAppPrefix => {
                self.set_capturing_hotkey(None);
                self.state.editing_app_prefix = !self.state.editing_app_prefix;
                if !self.state.editing_app_prefix {
                    self.config.app_prefix = normalize_app_prefix(&self.config.app_prefix);
                    let _ = self.config.save_to(&self.config_path);
                }
                self.sync_settings_popups();
            }
            CascadeHit::UpdateNowBtn => {
                if let Some(info) = self.updater.available.clone() {
                    self.updater.spawn_download(info);
                    self.sync_settings_popups();
                }
            }
            CascadeHit::UpdateLaterBtn => {
                self.updater.dismissed = true;
                self.state.update_available = false;
                self.cascade.update_available = false;
                if self.cascade.active_category == Some(SettingsCategory::Update) {
                    self.cascade.active_category = None;
                    self.cascade.sub_target_alpha = 0.0;
                }
                self.invalidate();
                self.sync_settings_popups();
            }
            CascadeHit::MoreEntrance(is_center) => {
                self.config.floating_center_expand = is_center;
                self.state.floating_entrance_style = if is_center {
                    FloatingEntranceStyle::CenterExpand
                } else {
                    FloatingEntranceStyle::SpringPop
                };
                let _ = self.config.save_to(&self.config_path);
                self.sync_settings_popups();
            }
            CascadeHit::MoreRelativeDates => {
                self.config.relative_dates = !self.config.relative_dates;
                let _ = self.config.save_to(&self.config_path);
                self.invalidate();
                self.sync_settings_popups();
            }
            CascadeHit::MorePreviewFollow => {
                self.config.preview_follow_selection = !self.config.preview_follow_selection;
                let _ = self.config.save_to(&self.config_path);
                self.sync_settings_popups();
            }
            CascadeHit::MoreStartWindows => {
                self.config.start_with_windows = !self.config.start_with_windows;
                shell_win32::sync_start_with_windows(self.config.start_with_windows);
                let _ = self.config.save_to(&self.config_path);
                self.sync_settings_popups();
            }
            CascadeHit::MoreCloseExits => {
                self.config.close_exits_app = !self.config.close_exits_app;
                let _ = self.config.save_to(&self.config_path);
                self.sync_settings_popups();
            }
            CascadeHit::MoreAutoUpdates => {
                self.config.auto_check_updates = !self.config.auto_check_updates;
                let _ = self.config.save_to(&self.config_path);
                self.sync_settings_popups();
            }
            CascadeHit::MoreCheckUpdatesBtn => {
                self.manual_update_check = true;
                self.updater.dismissed = false;
                self.updater.spawn_check();
                self.sync_settings_popups();
            }
            CascadeHit::MoreOpenFloating => {
                self.close_settings_cascade_immediate();
                self.set_capturing_hotkey(None);
                let act = self.state.on_global_hotkey();
                self.apply_action(act);
            }
            CascadeHit::None => {
                self.sync_settings_popups();
            }
        }
    }

    fn commit_hex_edit(&mut self) {
        self.cascade.hex_select_all = false;
        if let Some(tgt) = self.cascade.editing_hex.take() {
            if let Some(norm) = parse_user_hex(&self.cascade.hex_buf) {
                self.config.set_custom_color(tgt, norm.clone());
                self.cascade.sync_single_picker_hsv(tgt, &norm);
                let _ = self.config.save_to(&self.config_path);
                self.apply_theme_refresh();
            } else {
                self.sync_settings_popups();
            }
        }
        self.cascade.hex_buf.clear();
    }

    fn apply_sv_pick(&mut self, dip_x: f32, dip_y: f32) {
        let r = self.renderer.sv_rect;
        if r.w <= 1.0 || r.h <= 1.0 {
            return;
        }
        let s = ((dip_x - r.x) / r.w).clamp(0.0, 1.0);
        let v = 1.0 - ((dip_y - r.y) / r.h).clamp(0.0, 1.0);
        let tgt = self.renderer.active_color_target;
        let idx = color_target_idx(tgt);
        let h = self.cascade.picker_hsv[idx].0;
        self.cascade.picker_hsv[idx] = (h, s, v);
        self.config
            .set_custom_color(tgt, desktop_search_ui::config::hsv_to_hex(h, s, v));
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
        let idx = color_target_idx(tgt);
        let (_, s, v) = self.cascade.picker_hsv[idx];
        self.cascade.picker_hsv[idx] = (h, s, v);
        self.config
            .set_custom_color(tgt, desktop_search_ui::config::hsv_to_hex(h, s, v));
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
        self.state.clear_view_overlays();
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
                } else {
                    let paths = self.state.active_selected_paths();
                    if !paths.is_empty() {
                        shell_win32::set_clipboard_text(hwnd, &paths.join("\r\n"));
                        self.trigger_copy_toast();
                    }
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
                if !select && self.state.mode == WindowMode::MainWindow {
                    if let Some(exp) = &self.state.expanded_folder {
                        let on_origin = self
                            .state
                            .rows
                            .get(self.state.selected_row)
                            .is_some_and(|r| {
                                r.is_dir
                                    && join_row_path(r)
                                        .eq_ignore_ascii_case(&exp.origin_full_path)
                            });
                        if on_origin {
                            if exp.selected_child.is_none() {
                                self.step_up_folder();
                            }
                            // When inside child rows, user must move back up to parent row to close/step up
                            return None;
                        }
                    }
                }
                if !select && self.state.step_action_focus(-1) {
                    self.invalidate();
                } else {
                    self.state.move_cursor_left(select);
                    self.reset_caret_blink();
                    self.invalidate();
                }
            }
            C::MoveCursorRight { select } => {
                if !select && self.state.mode == WindowMode::MainWindow {
                    if let Some(exp) = &self.state.expanded_folder {
                        if let Some(ci) = exp.selected_child {
                            if exp.children.get(ci).is_some_and(|c| c.is_dir) {
                                self.drill_into_subfolder(ci);
                                return None;
                            }
                        }
                    }
                    if self.state.has_user_selection
                        && self
                            .state
                            .expanded_folder
                            .as_ref()
                            .is_none_or(|e| e.selected_child.is_none())
                        && self
                            .state
                            .rows
                            .get(self.state.selected_row)
                            .is_some_and(|r| r.is_dir)
                    {
                        self.expand_folder_only(self.state.selected_row);
                        return None;
                    }
                }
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
                if self.state.history_open && !self.state.history.entries.is_empty() {
                    if delta < 0 && self.state.history_index == 0 {
                        self.state.close_history();
                        self.invalidate();
                        return None;
                    }
                    let max_i = self.state.history.entries.len() - 1;
                    self.state.history_index =
                        (self.state.history_index as isize + delta).clamp(0, max_i as isize) as usize;
                    self.state.ensure_history_visible();
                    self.invalidate();
                    return None;
                }
                if delta > 0
                    && self.state.mode == WindowMode::FloatingBar
                    && self.state.query.is_empty()
                    && !self.state.history.entries.is_empty()
                {
                    self.state.open_history();
                    self.start_anim_timer();
                    self.invalidate();
                    return None;
                }
                if self.state.mode == WindowMode::MainWindow {
                    if let Some(exp) = self.state.expanded_folder.as_mut() {
                        let max_vis = self.renderer.last_max_inline_visible.max(1);
                        if let Some(ci) = exp.selected_child {
                            if delta > 0 {
                                if ci + 1 < exp.children.len() {
                                    exp.selected_child = Some(ci + 1);
                                    exp.ensure_selected_visible(max_vis);
                                    self.schedule_quicklook_switch();
                                    self.invalidate();
                                    return None;
                                }
                                // Move past last child into next ResultRow
                                exp.selected_child = None;
                                self.state.move_selection(1);
                                self.schedule_quicklook_switch();
                                self.schedule_folder_count();
                                self.invalidate();
                                return None;
                            } else if ci > 0 {
                                exp.selected_child = Some(ci - 1);
                                exp.ensure_selected_visible(max_vis);
                                self.schedule_quicklook_switch();
                                self.invalidate();
                                return None;
                            } else {
                                exp.selected_child = None;
                                self.schedule_quicklook_switch();
                                self.schedule_folder_count();
                                self.invalidate();
                                return None;
                            }
                        } else if delta > 0 && !exp.children.is_empty() {
                            let parent_idx = self.state.rows.iter().position(|r| {
                                r.is_dir
                                    && join_row_path(r)
                                        .eq_ignore_ascii_case(&exp.origin_full_path)
                            });
                            if parent_idx == Some(self.state.selected_row) {
                                exp.selected_child = Some(0);
                                exp.ensure_selected_visible(max_vis);
                                self.schedule_quicklook_switch();
                                self.invalidate();
                                return None;
                            }
                        }
                    }
                }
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
                    self.schedule_quicklook_switch();
                    self.schedule_folder_count();
                    self.invalidate();
                }
            }
            C::ExtendSelection(delta) => {
                if !self.state.rows.is_empty() {
                    let max_idx = self.state.rows.len() - 1;
                    let target =
                        (self.state.selected_row as isize + delta).clamp(0, max_idx as isize) as usize;
                    self.state.select_range_rows(target);
                    self.invalidate();
                }
            }
            C::SelectAllRows => {
                self.state.select_all_loaded_rows();
                self.invalidate();
            }
            C::ExpandFolder => {
                if self.state.mode == WindowMode::MainWindow {
                    self.toggle_folder_expand(self.state.selected_row);
                }
            }
            C::CollapseFolder => {
                if self.state.expanded_folder.take().is_some() {
                    self.schedule_folder_count();
                    self.invalidate();
                }
            }
            C::OpenHistory => {
                if self.state.history_open {
                    self.state.close_history();
                } else {
                    self.state.open_history();
                }
                self.start_anim_timer();
                self.invalidate();
            }
            C::PageMove(dir) => {
                self.state.expanded_folder = None;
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
                    self.schedule_quicklook_switch();
                    self.schedule_folder_count();
                    self.invalidate();
                }
            }
            C::JumpToStart => {
                self.state.expanded_folder = None;
                self.state.selected_row = 0;
                self.state.has_user_selection = true;
                if self.state.scroll_offset != 0 {
                    self.state.scroll_offset = 0;
                    self.request_scroll_query();
                } else {
                    self.start_anim_timer();
                    self.schedule_quicklook_switch();
                    self.schedule_folder_count();
                    self.invalidate();
                }
            }
            C::JumpToEnd => {
                self.state.expanded_folder = None;
                let max_off = self.renderer.scrollbar.max_offset.min(u32::MAX as u64) as u32;
                self.state.has_user_selection = true;
                if self.state.scroll_offset != max_off {
                    self.state.scroll_offset = max_off;
                    self.state.selected_row = self.renderer.visible_rows.saturating_sub(1);
                    self.request_scroll_query();
                } else {
                    self.state.selected_row = self.state.rows.len().saturating_sub(1);
                    self.start_anim_timer();
                    self.schedule_quicklook_switch();
                    self.schedule_folder_count();
                    self.invalidate();
                }
            }
            C::OpenSelected => {
                if self.state.history_open {
                    if let Some(q) = self
                        .state
                        .history
                        .entries
                        .get(self.state.history_index)
                        .cloned()
                    {
                        self.state.close_history();
                        let act = self.state.on_text_changed(q);
                        self.state.cursor_pos = self.state.query.len();
                        self.apply_action(act);
                    }
                    return None;
                }
                if self.state.mode == WindowMode::FloatingBar {
                    match self.state.action_focus {
                        RowActionFocus::Reveal => {
                            if let Some(path) = self.state.selected_active_path() {
                                self.record_history();
                                shell_win32::reveal_in_folder(hwnd, &path);
                            }
                            self.invalidate();
                            return None;
                        }
                        RowActionFocus::Copy => {
                            let paths = self.state.active_selected_paths();
                            if !paths.is_empty() {
                                shell_win32::set_clipboard_text(hwnd, &paths.join("\r\n"));
                                self.trigger_copy_toast();
                            }
                            return None;
                        }
                        RowActionFocus::None => {}
                    }
                }
                if let Some(exp) = &self.state.expanded_folder {
                    if let Some(ci) = exp.selected_child {
                        if exp.children.get(ci).is_some_and(|c| c.is_dir) {
                            self.drill_into_subfolder(ci);
                            return None;
                        }
                    }
                }
                self.launch_selected();
            }
            C::RevealInFolder => {
                if let Some(path) = self.state.selected_active_path() {
                    self.record_history();
                    shell_win32::reveal_in_folder(hwnd, &path);
                }
            }
            C::CopySelectedPath => {
                let paths = self.state.active_selected_paths();
                if !paths.is_empty() {
                    shell_win32::set_clipboard_text(hwnd, &paths.join("\r\n"));
                    self.trigger_copy_toast();
                }
            }
            C::OpenContextMenu => {
                if let Some(path) = self.state.selected_active_path() {
                    self.state.context_menu_open = true;
                    self.invalidate();
                    return Some(path);
                }
            }
            C::FocusAndSelectAll => {
                self.state.open_menu = None;
                self.state.settings_open = false;
                self.settings_scroll = 0.0;
                self.set_capturing_hotkey(None);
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
                    self.settings_scroll = 0.0;
                    self.set_capturing_hotkey(None);
                    if self.cascade.main_open && !self.cascade.main_closing {
                        self.close_settings_cascade();
                    } else {
                        self.open_settings_cascade();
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
                    self.record_history();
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
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        wndproc_inner(hwnd, msg, wparam, lparam)
    })) {
        Ok(res) => res,
        Err(_) => {
            crash_guard::append_crash_log("WNDPROC_PANIC", &format!("msg=0x{msg:X}"));
            let _ = ReleaseCapture();
            RUNTIME.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(rt) = guard.as_mut() {
                        rt.internal_drag = None;
                        rt.stop_drag_selection();
                        rt.state.context_menu_open = false;
                        rt.state.open_menu = None;
                        rt.show_toast("Error recuperado (ver crash.log)".to_string(), 3000);
                    }
                }
            });
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
    }
}

unsafe fn wndproc_inner(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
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
                            let now = Instant::now();
                            let toast_text = rt
                                .status_toast
                                .as_ref()
                                .and_then(|(m, u)| (now < *u).then_some(m.as_str()));
                            rt.renderer.paint(
                                &rt.state,
                                &rt.config,
                                rt.strings,
                                &rt.meta,
                                &rt.real_icons,
                                rt.width_dip,
                                rt.height_dip,
                                rt.hover,
                                toast_text,
                                rt.settings_scroll,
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
                            if rt.cascade.main_open {
                                rt.sync_settings_popups();
                            }
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_MOVE => {
            RUNTIME.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(rt) = guard.as_mut() {
                        if hwnd == rt.hwnd && rt.cascade.main_open {
                            rt.sync_settings_popups();
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_SETTINGCHANGE => {
            RUNTIME.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(rt) = guard.as_mut() {
                        if rt.config.theme_mode == ThemeMode::System
                            && rt.config.sync_system_theme(shell_win32::is_system_dark_mode())
                        {
                            let _ = rt.config.save_to(&rt.config_path);
                            rt.apply_theme_refresh();
                        }
                    }
                }
            });
            DefWindowProcW(hwnd, msg, wparam, lparam)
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
                        } else if timer_id == TOAST_TIMER_ID {
                            let _ = KillTimer(hwnd, TOAST_TIMER_ID);
                            rt.status_toast = None;
                            rt.invalidate();
                        } else if timer_id == QUICKLOOK_SWITCH_TIMER_ID {
                            let _ = KillTimer(hwnd, QUICKLOOK_SWITCH_TIMER_ID);
                            if rt.state.preview_session_active
                                && rt.config.preview_follow_selection
                                && !(rt.state.mode == WindowMode::FloatingBar
                                    && rt.state.query.is_empty())
                            {
                                if let Some(path) = rt.state.selected_active_path() {
                                    rt.quicklook.send(QuickLookCommand::Switch, path);
                                }
                            }
                        } else if timer_id == FOLDER_COUNT_TIMER_ID {
                            let _ = KillTimer(hwnd, FOLDER_COUNT_TIMER_ID);
                            rt.request_folder_count_now();
                        } else if timer_id == SAFE_TRIANGLE_TIMER_ID {
                            let _ = KillTimer(hwnd, SAFE_TRIANGLE_TIMER_ID);
                            if let Some(pending) = rt.cascade.pending_category.take() {
                                let mut pt = POINT::default();
                                if GetCursorPos(&mut pt).is_ok()
                                    && rt.settings_win.is_point_inside_any(pt)
                                    && rt.cascade.active_category != Some(pending)
                                {
                                    // Confirm user stayed inside main menu (didn't enter submenu)
                                    let on_sub = rt
                                        .settings_win
                                        .sub_screen_rect_px(rt.scale())
                                        .is_some_and(|(l, t, r, b)| {
                                            let px = pt.x as f32;
                                            let py = pt.y as f32;
                                            px >= l && px <= r && py >= t && py <= b
                                        });
                                    if !on_sub {
                                        rt.cascade.safe_triangle = None;
                                        rt.cascade.select_category(pending, true);
                                        rt.settings_win.hover_popup = Some(PopupKind::Main);
                                        rt.settings_win.hover_hit = CascadeHit::Category(pending);
                                        rt.set_capturing_hotkey(None);
                                        rt.state.editing_app_prefix = false;
                                        rt.start_anim_timer();
                                        rt.sync_settings_popups();
                                    }
                                }
                            }
                        } else if timer_id == TRASH_HOLD_TIMER_ID {
                            rt.poll_trash_hold();
                            if rt.cascade.trash_hold.is_none()
                                && rt.cascade.enter_hold_pending.is_none()
                            {
                                let _ = KillTimer(hwnd, TRASH_HOLD_TIMER_ID);
                            }
                        } else if timer_id == DRAG_AUTOSCROLL_TIMER_ID {
                            let lbtn = (GetKeyState(0x01) as u16 & 0x8000) != 0;
                            if !lbtn || rt.drag_select_anchor.is_none() {
                                rt.stop_drag_selection();
                            } else if !rt.query_in_flight {
                                // Step strictly 1 row per completed IPC response so no file is ever skipped,
                                // even in FloatingBar (limit = 9) or during fast edge drags.
                                let max_off =
                                    rt.renderer.scrollbar.max_offset.min(u32::MAX as u64) as u32;
                                let dir = rt.drag_autoscroll_dir;
                                if dir > 0 && rt.state.scroll_offset < max_off {
                                    rt.state.scroll_offset =
                                        rt.state.scroll_offset.saturating_add(1).min(max_off);
                                    rt.request_scroll_query();
                                } else if dir < 0 && rt.state.scroll_offset > 0 {
                                    rt.state.scroll_offset =
                                        rt.state.scroll_offset.saturating_sub(1);
                                    rt.request_scroll_query();
                                } else {
                                    if rt.sync_drag_selection_at_dip_y(rt.last_mouse_dip.1) {
                                        rt.invalidate();
                                    }
                                    rt.drag_autoscroll_dir = 0;
                                    rt.drag_autoscroll_ms = 0;
                                    let _ = KillTimer(hwnd, DRAG_AUTOSCROLL_TIMER_ID);
                                }
                            }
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
                        let was_cascade_open = rt.cascade.main_open;
                        let cascade_anim = rt.cascade.tick(dt_ms);
                        if rt.cascade.trash_hold.is_some()
                            || rt.cascade.enter_hold_pending.is_some()
                            || rt.cascade.deleting_theme.is_some()
                        {
                            rt.poll_trash_hold();
                        }
                        rt.invalidate();
                        if was_cascade_open || rt.cascade.main_open {
                            rt.sync_settings_popups();
                        }
                        if !animating
                            && !cascade_anim
                            && rt.cascade.trash_hold.is_none()
                            && rt.cascade.enter_hold_pending.is_none()
                            && rt.cascade.deleting_theme.is_none()
                        {
                            rt.stop_anim_timer();
                        }
                    }
                }
            });
            LRESULT(0)
        }
        icons::WM_APP_ICON_READY => {
            RUNTIME.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(rt) = guard.as_mut() {
                        rt.invalidate();
                    }
                }
            });
            LRESULT(0)
        }
        WM_APPS_LOADED => {
            RUNTIME.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(rt) = guard.as_mut() {
                        while let Ok(catalog) = rt.app_loader.rx.try_recv() {
                            rt.state.app_catalog = catalog;
                        }
                        let max_apps = match rt.state.mode {
                            WindowMode::FloatingBar => FLOATING_MAX_ROWS,
                            _ => 64,
                        };
                        rt.state
                            .refresh_app_matches(&rt.config.app_prefix, max_apps);
                        rt.invalidate();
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
        WM_FOLDER_TREE_READY => {
            RUNTIME.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(rt) = guard.as_mut() {
                        while let Ok(FolderLoadResult::Ready { req_id, folder }) =
                            rt.folder_loader.rx.try_recv()
                        {
                            if req_id == rt.tree_req_id && rt.state.mode == WindowMode::MainWindow {
                                let already_same_origin = rt
                                    .state
                                    .expanded_folder
                                    .as_ref()
                                    .is_some_and(|e| {
                                        e.origin_full_path.eq_ignore_ascii_case(&folder.origin_full_path)
                                    });
                                let desired = folder
                                    .total_inline_entries()
                                    .clamp(1, DEFAULT_INLINE_VISIBLE);
                                let origin_path = folder.origin_full_path.clone();
                                rt.state.expanded_folder = Some(folder);
                                if !already_same_origin {
                                    // Auto-center parent folder when expanded near the bottom so all 9 inline rows fit
                                    let vis = rt.renderer.visible_rows.max(1);
                                    if let Some(parent_vis) = rt.state.rows.iter().position(|r| {
                                        r.is_dir
                                            && join_row_path(r).eq_ignore_ascii_case(&origin_path)
                                    }) {
                                        if vis.saturating_sub(parent_vis + 1) < desired {
                                            let max_parent_vis = vis.saturating_sub(desired + 1);
                                            let target_vis = (vis / 2).min(max_parent_vis);
                                            let shift = parent_vis.saturating_sub(target_vis) as u32;
                                            let max_off = rt
                                                .renderer
                                                .scrollbar
                                                .max_offset
                                                .min(u32::MAX as u64) as u32;
                                            let next_off = rt
                                                .state
                                                .scroll_offset
                                                .saturating_add(shift)
                                                .min(max_off);
                                            if next_off != rt.state.scroll_offset {
                                                let actual = (next_off - rt.state.scroll_offset) as usize;
                                                rt.state.scroll_offset = next_off;
                                                rt.state.selected_row = parent_vis.saturating_sub(actual);
                                                rt.dispatch_query();
                                            }
                                        }
                                    }
                                }
                                rt.invalidate();
                            }
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_EXPORT_DONE => {
            RUNTIME.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(rt) = guard.as_mut() {
                        rt.export_in_progress = false;
                        let res = rt.export_result.lock().unwrap().take();
                        if let Some(res) = res {
                            match res {
                                Ok((_, count)) => {
                                    rt.show_toast(
                                        format!("{count} {}", rt.strings.export_done_suffix),
                                        2500,
                                    );
                                }
                                Err(_) => {
                                    rt.show_toast(rt.strings.export_failed.to_string(), 2500);
                                }
                            }
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_QUICKLOOK_STATUS => {
            if wparam.0 == 0 {
                RUNTIME.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(rt) = guard.as_mut() {
                            rt.state.preview_session_active = false;
                            rt.show_toast(rt.strings.status_quicklook_missing.to_string(), 2500);
                        }
                    }
                });
            }
            LRESULT(0)
        }
        WM_UPDATE_EVENT => {
            let mut ready_path: Option<PathBuf> = None;
            RUNTIME.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(rt) = guard.as_mut() {
                        let events: Vec<UpdateEvent> = rt.updater.rx.try_iter().collect();
                        for ev in events {
                            match ev {
                                UpdateEvent::Available(info) => {
                                    rt.updater.checking = false;
                                    rt.updater.available = Some(info);
                                    rt.config.last_update_check_unix = now_unix_secs();
                                    let _ = rt.config.save_to(&rt.config_path);
                                    let show = !rt.updater.dismissed;
                                    rt.state.update_available = show;
                                    rt.cascade.update_available = show;
                                    rt.manual_update_check = false;
                                    rt.invalidate();
                                    rt.sync_settings_popups();
                                }
                                UpdateEvent::UpToDate => {
                                    rt.updater.checking = false;
                                    rt.updater.available = None;
                                    rt.state.update_available = false;
                                    rt.cascade.update_available = false;
                                    rt.config.last_update_check_unix = now_unix_secs();
                                    let _ = rt.config.save_to(&rt.config_path);
                                    if rt.manual_update_check {
                                        rt.show_toast(
                                            rt.strings.settings_update_uptodate.to_string(),
                                            2200,
                                        );
                                    }
                                    rt.manual_update_check = false;
                                    rt.invalidate();
                                    rt.sync_settings_popups();
                                }
                                UpdateEvent::DownloadProgress(pct) => {
                                    rt.updater.download_pct = pct;
                                    rt.sync_settings_popups();
                                }
                                UpdateEvent::ReadyToInstall(path) => {
                                    rt.updater.downloading = false;
                                    rt.updater.download_pct = 100;
                                    ready_path = Some(path);
                                    rt.sync_settings_popups();
                                }
                                UpdateEvent::Error(msg) => {
                                    rt.updater.checking = false;
                                    rt.updater.downloading = false;
                                    rt.updater.last_error = Some(msg.clone());
                                    if rt.manual_update_check {
                                        rt.show_toast(
                                            format!("{}: {msg}", rt.strings.settings_update_error),
                                            3000,
                                        );
                                    }
                                    rt.manual_update_check = false;
                                    rt.sync_settings_popups();
                                }
                            }
                        }
                    }
                }
            });
            if let Some(path) = ready_path {
                let launch_res = launch_installer_update(hwnd, &path);
                RUNTIME.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(rt) = guard.as_mut() {
                            match launch_res {
                                Ok(()) => rt.perform_full_exit(),
                                Err(msg) => {
                                    rt.updater.last_error = Some(msg);
                                    rt.sync_settings_popups();
                                }
                            }
                        }
                    }
                });
            }
            LRESULT(0)
        }
        WM_HOTKEY => {
            if wparam.0 as i32 == shell_win32::GLOBAL_HOTKEY_ID {
                RUNTIME.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(rt) = guard.as_mut() {
                            if rt.state.capturing_hotkey.is_none() {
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
                            rt.perform_full_exit();
                        }
                    }
                });
            }
            LRESULT(0)
        }
        WM_SETFOCUS => {
            RUNTIME.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(rt) = guard.as_mut() {
                        if hwnd == rt.floating_hwnd && rt.state.mode == WindowMode::FloatingBar {
                            let _ = SetWindowPos(
                                rt.floating_hwnd,
                                HWND_TOPMOST,
                                0,
                                0,
                                0,
                                0,
                                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                            );
                        }
                        rt.state.focused = true;
                        rt.reset_caret_blink();
                        rt.invalidate();
                    }
                }
            });
            LRESULT(0)
        }
        WM_ACTIVATEAPP => {
            if wparam.0 == 0 {
                RUNTIME.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(rt) = guard.as_mut() {
                            rt.close_all_menus_on_deactivate();
                        }
                    }
                });
            }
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
                            let fg = GetForegroundWindow();
                            let stay_in_app = fg == rt.hwnd || rt.settings_win.is_any_hwnd(fg);
                            if !stay_in_app {
                                rt.close_all_menus_on_deactivate();
                            }
                            if rt.state.mode == WindowMode::FloatingBar || !stay_in_app {
                                rt.stop_caret_blink();
                                let act = rt.state.on_focus_lost();
                                rt.apply_action(act);
                                rt.invalidate();
                            }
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

                        if rt.cascade.editing_hex.is_some() {
                            handled = true;
                            if vk == VK_ESCAPE.0 {
                                rt.cascade.editing_hex = None;
                                rt.cascade.hex_buf.clear();
                                rt.cascade.hex_select_all = false;
                                rt.suppress_next_char = true;
                                rt.sync_settings_popups();
                            } else if vk == VK_RETURN.0 {
                                rt.commit_hex_edit();
                                rt.suppress_next_char = true;
                            } else if vk == VK_BACK.0 {
                                if rt.cascade.hex_select_all {
                                    rt.cascade.hex_buf.clear();
                                    rt.cascade.hex_select_all = false;
                                } else {
                                    rt.cascade.hex_buf.pop();
                                }
                                rt.suppress_next_char = true;
                                rt.sync_settings_popups();
                            } else if ctrl && vk == b'V' as u16 {
                                if let Some(clip) = shell_win32::get_clipboard_text(hwnd) {
                                    let trimmed = clip.trim().chars().take(7).collect::<String>();
                                    rt.cascade.hex_buf = trimmed;
                                    rt.cascade.hex_select_all = false;
                                    if let Some(norm) = parse_user_hex(&rt.cascade.hex_buf) {
                                        if let Some(tgt) = rt.cascade.editing_hex {
                                            rt.config.set_custom_color(tgt, norm.clone());
                                            rt.cascade.sync_single_picker_hsv(tgt, &norm);
                                            rt.apply_theme_refresh();
                                        }
                                    } else {
                                        rt.sync_settings_popups();
                                    }
                                }
                                rt.suppress_next_char = true;
                            }
                            return;
                        }
                        if rt.cascade.saving_theme {
                            handled = true;
                            if vk == VK_ESCAPE.0 {
                                rt.cascade.saving_theme = false;
                                rt.cascade.theme_name_buf.clear();
                                rt.suppress_next_char = true;
                                rt.sync_settings_popups();
                            } else if vk == VK_RETURN.0 {
                                let name = rt.cascade.theme_name_buf.clone();
                                if rt.config.save_custom_theme(&name) {
                                    let _ = rt.config.save_to(&rt.config_path);
                                    rt.show_toast(
                                        rt.strings.settings_theme_saved.to_string(),
                                        1800,
                                    );
                                }
                                rt.cascade.saving_theme = false;
                                rt.cascade.theme_name_buf.clear();
                                rt.suppress_next_char = true;
                                rt.apply_theme_refresh();
                            } else if vk == VK_BACK.0 {
                                rt.cascade.theme_name_buf.pop();
                                rt.suppress_next_char = true;
                                rt.sync_settings_popups();
                            }
                            return;
                        }
                        if rt.state.editing_app_prefix {
                            handled = true;
                            if vk == VK_ESCAPE.0 || vk == VK_RETURN.0 {
                                rt.state.editing_app_prefix = false;
                                rt.config.app_prefix =
                                    normalize_app_prefix(&rt.config.app_prefix);
                                let _ = rt.config.save_to(&rt.config_path);
                                rt.suppress_next_char = true;
                                rt.invalidate();
                                rt.sync_settings_popups();
                            } else if vk == VK_BACK.0 {
                                rt.config.app_prefix.pop();
                                rt.suppress_next_char = true;
                                rt.invalidate();
                                rt.sync_settings_popups();
                            }
                            return;
                        }
                        if rt.cascade.main_open && rt.state.capturing_hotkey.is_none() {
                            if vk == VK_ESCAPE.0 {
                                handled = true;
                                rt.suppress_next_char = true;
                                if rt.cascade.presets_open && rt.cascade.presets_target_alpha > 0.5
                                {
                                    let restored =
                                        rt.cascade.cancel_presets_preview(&mut rt.config);
                                    rt.start_anim_timer();
                                    if restored {
                                        rt.apply_theme_refresh();
                                    } else {
                                        rt.sync_settings_popups();
                                    }
                                } else if rt.cascade.picker_open
                                    && rt.cascade.picker_target_alpha > 0.5
                                {
                                    rt.cascade.picker_target_alpha = 0.0;
                                    rt.start_anim_timer();
                                    rt.sync_settings_popups();
                                } else {
                                    rt.close_settings_cascade();
                                    rt.invalidate();
                                }
                                return;
                            }
                            if rt.cascade.presets_open
                                && rt.cascade.presets_target_alpha > 0.5
                                && matches!(vk, x if x == VK_UP.0 || x == VK_DOWN.0 || x == VK_RETURN.0)
                            {
                                handled = true;
                                rt.suppress_next_char = true;
                                let total = rt.settings_win.last_visible_presets.len();
                                if total > 0 {
                                    if vk == VK_RETURN.0 {
                                        // Ignore auto-repeat WM_KEYDOWN while holding Enter to delete!
                                        let is_repeat = (lparam.0 & (1 << 30)) != 0;
                                        if !is_repeat
                                            && rt.cascade.enter_hold_pending.is_none()
                                            && rt.cascade.trash_hold.is_none()
                                        {
                                            let idx_opt = rt
                                                .cascade
                                                .presets_highlight
                                                .or_else(|| rt.active_preset_index());
                                            if let Some(idx) = idx_opt {
                                                if let Some(entry) = rt
                                                    .settings_win
                                                    .last_visible_presets
                                                    .get(idx)
                                                    .cloned()
                                                {
                                                    if entry.source == ThemeSource::UserSaved
                                                        && !rt
                                                            .cascade
                                                            .is_theme_deleting(&entry.name)
                                                    {
                                                        rt.cascade.presets_highlight = Some(idx);
                                                        rt.cascade.enter_hold_pending = Some((
                                                            idx,
                                                            entry.name,
                                                            Instant::now(),
                                                        ));
                                                        SetTimer(
                                                            rt.hwnd,
                                                            TRASH_HOLD_TIMER_ID,
                                                            33,
                                                            None,
                                                        );
                                                        rt.start_anim_timer();
                                                    } else if !rt
                                                        .cascade
                                                        .is_theme_deleting(&entry.name)
                                                    {
                                                        rt.commit_preset_at(idx);
                                                    }
                                                }
                                            }
                                        }
                                    } else {
                                        // Cancel any pending hold-to-delete when moving with arrow keys.
                                        if rt.cascade.trash_hold.is_some()
                                            || rt.cascade.enter_hold_pending.is_some()
                                        {
                                            rt.cancel_trash_hold(true);
                                        }
                                        // Snapshot stationary cursor so synthesized WM_MOUSEMOVE never snaps back.
                                        let mut cur_pt = POINT::default();
                                        if GetCursorPos(&mut cur_pt).is_ok() {
                                            rt.cascade.last_presets_cursor_px =
                                                Some((cur_pt.x, cur_pt.y));
                                        }
                                        let cur = rt
                                            .cascade
                                            .presets_highlight
                                            .or_else(|| rt.active_preset_index());
                                        let mut next = if vk == VK_DOWN.0 {
                                            match cur {
                                                Some(i) => (i + 1).min(total - 1),
                                                None => 0,
                                            }
                                        } else {
                                            match cur {
                                                Some(i) => i.saturating_sub(1),
                                                None => total - 1,
                                            }
                                        };
                                        // Skip a row that is currently fading out.
                                        if rt.settings_win.last_visible_presets.get(next).is_some_and(
                                            |e| rt.cascade.is_theme_deleting(&e.name),
                                        ) {
                                            if vk == VK_DOWN.0 && next + 1 < total {
                                                next += 1;
                                            } else if vk == VK_UP.0 && next > 0 {
                                                next -= 1;
                                            }
                                        }
                                        if next < rt.cascade.presets_scroll {
                                            rt.cascade.presets_scroll = next;
                                        } else if next
                                            >= rt.cascade.presets_scroll + PRESETS_MAX_VISIBLE
                                        {
                                            rt.cascade.presets_scroll =
                                                next + 1 - PRESETS_MAX_VISIBLE;
                                        }
                                        rt.settings_win.hover_popup = Some(PopupKind::Presets);
                                        rt.settings_win.hover_hit = CascadeHit::PresetEntry(next);
                                        rt.preview_preset_at(next);
                                    }
                                }
                                return;
                            }
                            if matches!(vk, x if x == VK_UP.0 || x == VK_DOWN.0 || x == VK_RETURN.0)
                            {
                                handled = true;
                                rt.suppress_next_char = true;
                                return;
                            }
                        }
                        if let Some(slot) = rt.state.capturing_hotkey {
                            handled = true;
                            if vk == VK_ESCAPE.0 {
                                rt.set_capturing_hotkey(None);
                            } else if let Some(key_name) = shell_win32::vk_to_key_name(vk) {
                                if alt || ctrl || shift {
                                    rt.apply_captured_hotkey(
                                        slot,
                                        HotkeyConfig {
                                            alt,
                                            ctrl,
                                            shift,
                                            key: key_name,
                                        },
                                    );
                                }
                            }
                            return;
                        }

                        // Configurable QuickLook preview hotkey (active in MainWindow & non-empty FloatingBar)
                        if let Some(key_name) = shell_win32::vk_to_key_name(vk) {
                            let prev_hk = &rt.config.preview_hotkey;
                            if ctrl == prev_hk.ctrl
                                && alt == prev_hk.alt
                                && shift == prev_hk.shift
                                && key_name.eq_ignore_ascii_case(&prev_hk.key)
                            {
                                handled = true;
                                rt.suppress_next_char = true;
                                rt.suppress_next_syschar = true;
                                rt.trigger_quicklook_toggle();
                                return;
                            }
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

                        if rt.state.history_open && vk == VK_DELETE.0 {
                            handled = true;
                            let idx = rt.state.history_index;
                            if rt.state.history.remove(idx) {
                                let _ = rt.state.history.save_to(&rt.history_path);
                                if rt.state.history.entries.is_empty() {
                                    rt.state.close_history();
                                } else if rt.state.history_index >= rt.state.history.entries.len() {
                                    rt.state.history_index = rt.state.history.entries.len() - 1;
                                }
                                rt.state.sync_floating_height();
                                rt.start_anim_timer();
                                rt.invalidate();
                            }
                            return;
                        }

                        if let Some(logical) = win32_vk_to_logical(vk) {
                            let ev = KeyEvent {
                                key: logical,
                                primary: ctrl,
                                word_mod: ctrl,
                                shift,
                                alt,
                            };
                            if let Some(cmd) = resolve_shortcut(ev) {
                                // Skip default hardcoded OpenInMain so a rebound custom hotkey takes full ownership
                                if cmd == ShortcutCommand::OpenInMain {
                                    return;
                                }
                                handled = true;
                                if msg == WM_SYSKEYDOWN {
                                    rt.suppress_next_syschar = true;
                                }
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
        WM_KEYUP => {
            let vk = wparam.0 as u16;
            let mut handled = false;
            if vk == VK_RETURN.0 {
                RUNTIME.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(rt) = guard.as_mut() {
                            if let Some((idx, _, _)) = rt.cascade.enter_hold_pending.take() {
                                handled = true;
                                let _ = KillTimer(hwnd, TRASH_HOLD_TIMER_ID);
                                rt.commit_preset_at(idx);
                            } else if rt
                                .cascade
                                .trash_hold
                                .as_ref()
                                .is_some_and(|h| h.source == TrashHoldSource::EnterKey)
                            {
                                handled = true;
                                rt.cancel_trash_hold(false);
                                rt.sync_settings_popups();
                            }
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
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(rt) = guard.as_mut() {
                        if rt.suppress_next_syschar {
                            rt.suppress_next_syschar = false;
                            swallow = true;
                        } else {
                            swallow = rt.state.capturing_hotkey.is_some();
                        }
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
            let mut consumed_suppress = false;
            RUNTIME.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(rt) = guard.as_mut() {
                        if rt.suppress_next_char {
                            rt.suppress_next_char = false;
                            consumed_suppress = true;
                        }
                    }
                }
            });
            if !consumed_suppress && !ctrl {
                if let Some(ch) = char::from_u32(wparam.0 as u32) {
                    if !ch.is_control() {
                        RUNTIME.with(|cell| {
                            if let Ok(mut guard) = cell.try_borrow_mut() {
                                if let Some(rt) = guard.as_mut() {
                                    if rt.state.capturing_hotkey.is_some() {
                                        return;
                                    }
                                    if rt.cascade.editing_hex.is_some() {
                                        if ch.is_ascii_hexdigit() || ch == '#' {
                                            if rt.cascade.hex_select_all {
                                                rt.cascade.hex_buf.clear();
                                                rt.cascade.hex_select_all = false;
                                            }
                                            if rt.cascade.hex_buf.len() < 7 {
                                                rt.cascade.hex_buf.push(ch.to_ascii_uppercase());
                                                if let Some(norm) =
                                                    parse_user_hex(&rt.cascade.hex_buf)
                                                {
                                                    if let Some(tgt) = rt.cascade.editing_hex {
                                                        rt.config
                                                            .set_custom_color(tgt, norm.clone());
                                                        rt.cascade
                                                            .sync_single_picker_hsv(tgt, &norm);
                                                        rt.apply_theme_refresh();
                                                        return;
                                                    }
                                                }
                                                rt.sync_settings_popups();
                                            }
                                        }
                                        return;
                                    }
                                    if rt.cascade.saving_theme {
                                        if rt.cascade.theme_name_buf.chars().count() < 32 {
                                            rt.cascade.theme_name_buf.push(ch);
                                            rt.sync_settings_popups();
                                        }
                                        return;
                                    }
                                    if rt.state.editing_app_prefix {
                                        if rt.config.app_prefix.chars().count() < 8 {
                                            rt.config.app_prefix.push(ch);
                                            rt.invalidate();
                                            rt.sync_settings_popups();
                                        }
                                        return;
                                    }
                                    if rt.state.history_open {
                                        rt.state.close_history();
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
            let mut drag_to_start: Option<(Vec<String>, Option<dnd::DragPreviewWindow>)> = None;
            RUNTIME.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(rt) = guard.as_mut() {
                        let s = rt.scale();
                        let px = loword_i16(lparam) as i32;
                        let py = hiword_i16(lparam) as i32;
                        let dip_x = px as f32 / s;
                        let dip_y = py as f32 / s;
                        rt.last_mouse_dip = (dip_x, dip_y);
                        if rt.internal_drag.is_some() {
                            let lbtn = (GetKeyState(0x01) as u16 & 0x8000) != 0;
                            if !lbtn {
                                rt.internal_drag = None;
                                rt.suppress_focus_loss = false;
                                let _ = ReleaseCapture();
                                rt.invalidate();
                                return;
                            }
                            let mut pt = POINT::default();
                            if GetCursorPos(&mut pt).is_ok() {
                                if dnd::is_point_inside_windows(pt, rt.hwnd, rt.floating_hwnd) {
                                    if let Some((_, Some(prev))) = &rt.internal_drag {
                                        prev.move_to(pt);
                                    }
                                    if let Ok(c) = LoadCursorW(None, IDC_ARROW) {
                                        SetCursor(c);
                                    }
                                } else {
                                    // Cursor crossed outside JustFind: hand off seamlessly to native OLE DnD,
                                    // keeping the preview alive so dragging back inside re-shows it.
                                    if let Some((paths, preview)) = rt.internal_drag.take() {
                                        let _ = ReleaseCapture();
                                        if !rt.ole_initialized && OleInitialize(None).is_ok() {
                                            rt.ole_initialized = true;
                                        }
                                        drag_to_start = Some((paths, preview));
                                    }
                                }
                            }
                            return;
                        }
                        if let Some((sx, sy, _)) = &rt.drag_pending {
                            let lbtn = (GetKeyState(0x01) as u16 & 0x8000) != 0;
                            if !lbtn {
                                rt.drag_pending = None;
                            } else {
                                let cx_drag = GetSystemMetrics(SM_CXDRAG).max(4);
                                let cy_drag = GetSystemMetrics(SM_CYDRAG).max(4);
                                if (px - *sx).abs() >= cx_drag || (py - *sy).abs() >= cy_drag {
                                    if let Some((_, _, paths)) = rt.drag_pending.take() {
                                        rt.deferred_collapse_row = None;
                                        rt.suppress_focus_loss = true;
                                        let mut pt = POINT::default();
                                        let inside = GetCursorPos(&mut pt).is_ok()
                                            && dnd::is_point_inside_windows(
                                                pt,
                                                rt.hwnd,
                                                rt.floating_hwnd,
                                            );
                                        if inside {
                                            let preview = dnd::DragPreviewWindow::create(&paths, pt);
                                            rt.internal_drag = Some((paths, preview));
                                            let cap_hwnd =
                                                if rt.state.mode == WindowMode::FloatingBar {
                                                    rt.floating_hwnd
                                                } else {
                                                    rt.hwnd
                                                };
                                            SetCapture(cap_hwnd);
                                            if let Ok(c) = LoadCursorW(None, IDC_ARROW) {
                                                SetCursor(c);
                                            }
                                        } else {
                                            let _ = ReleaseCapture();
                                            if !rt.ole_initialized && OleInitialize(None).is_ok() {
                                                rt.ole_initialized = true;
                                            }
                                            let preview = dnd::DragPreviewWindow::create(&paths, pt);
                                            drag_to_start = Some((paths, preview));
                                        }
                                    }
                                    return;
                                }
                            }
                        }
                        if rt.dragging_scrollbar {
                            rt.scroll_to_dip_y(dip_y);
                        } else if rt.dragging_inline_scrollbar {
                            rt.inline_scroll_to_dip_y(dip_y);
                        } else if rt.drag_select_anchor.is_some() {
                            let lbtn = (GetKeyState(0x01) as u16 & 0x8000) != 0;
                            if !lbtn {
                                rt.stop_drag_selection();
                            } else {
                                if rt.sync_drag_selection_at_dip_y(dip_y) {
                                    rt.invalidate();
                                }
                                rt.update_drag_autoscroll_timer(dip_y);
                            }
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
            if let Some((paths, preview)) = drag_to_start {
                let (mh, fh) = RUNTIME.with(|cell| {
                    cell.try_borrow()
                        .ok()
                        .and_then(|g| g.as_ref().map(|rt| (rt.hwnd, rt.floating_hwnd)))
                        .unwrap_or((HWND::default(), HWND::default()))
                });
                let _ = dnd::start_file_drag(&paths, mh, fh, preview);
                RUNTIME.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(rt) = guard.as_mut() {
                            rt.suppress_focus_loss = false;
                            rt.invalidate();
                        }
                    }
                });
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            RUNTIME.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(rt) = guard.as_mut() {
                        rt.drag_pending = None;
                        if rt.internal_drag.take().is_some() {
                            rt.suppress_focus_loss = false;
                            let _ = ReleaseCapture();
                            rt.invalidate();
                        }
                        rt.stop_drag_selection();
                        if let Some((idx, path)) = rt.deferred_collapse_row.take() {
                            rt.state.select_single_path(path, Some(idx));
                            rt.schedule_folder_count();
                            rt.schedule_quicklook_switch();
                            rt.invalidate();
                        }
                        if rt.dragging_scrollbar
                            || rt.dragging_inline_scrollbar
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
                            rt.dragging_inline_scrollbar = false;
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
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(rt) = guard.as_mut() {
                        let s = rt.scale();
                        let px = loword_i16(lparam) as i32;
                        let py = hiword_i16(lparam) as i32;
                        let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
                        let shift = (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
                        rt.handle_click(px as f32 / s, py as f32 / s, px, py, ctrl, shift, false);
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            RUNTIME.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(rt) = guard.as_mut() {
                        let s = rt.scale();
                        let px = loword_i16(lparam) as i32;
                        let py = hiword_i16(lparam) as i32;
                        let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
                        let shift = (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
                        rt.handle_click(px as f32 / s, py as f32 / s, px, py, ctrl, shift, true);
                    }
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
                        if let HitTarget::InlineChildRow(ci) = hit {
                            if let Some(exp) = rt.state.expanded_folder.as_mut() {
                                if let Some(child) = exp.children.get(ci) {
                                    exp.selected_child = Some(ci);
                                    path_to_show = Some(child.full_path.clone());
                                    rt.state.context_menu_open = true;
                                    rt.invalidate();
                                }
                            }
                            return;
                        }
                        let row_idx = match hit {
                            HitTarget::ResultRow(idx)
                            | HitTarget::RowSelectMargin(idx)
                            | HitTarget::RowActionReveal(idx)
                            | HitTarget::RowActionCopy(idx) => Some(idx),
                            _ => None,
                        };
                        if let Some(idx) = row_idx {
                            let row_path = rt.state.rows.get(idx).map(join_row_path);
                            if !row_path
                                .as_deref()
                                .is_some_and(|p| rt.state.is_path_selected(p))
                            {
                                rt.state.selected_row = idx;
                                rt.state.selected_paths.clear();
                                if let Some(p) = row_path.clone() {
                                    rt.state.selected_paths.insert(p);
                                }
                            }
                            rt.state.has_user_selection = true;
                            rt.state.context_menu_open = true;
                            path_to_show = row_path;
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
                        if rt.state.settings_open {
                            let pad = 16.0_f32;
                            let panel_h =
                                SETTINGS_CONTENT_H.min((rt.height_dip.max(320.0) - pad * 2.0).max(160.0));
                            let max_scroll = (SETTINGS_CONTENT_H - panel_h).max(0.0);
                            if max_scroll > 0.5 {
                                let step = -(delta as f32) * 0.4;
                                let next = (rt.settings_scroll + step).clamp(0.0, max_scroll);
                                if (next - rt.settings_scroll).abs() > 0.25 {
                                    rt.settings_scroll = next;
                                    rt.invalidate();
                                }
                            }
                            return;
                        }
                        if rt.state.open_menu.is_some() {
                            return;
                        }
                        if rt.state.mode == WindowMode::MainWindow {
                            if let Some(in_r) = rt.renderer.inline_list_rect {
                                let (mx, my) = rt.last_mouse_dip;
                                if in_r.contains(mx, my) {
                                    let max_vis = rt.renderer.last_max_inline_visible.max(1);
                                    if let Some(exp) = rt.state.expanded_folder.as_mut() {
                                        let max_sc = exp.max_inline_scroll(max_vis);
                                        if max_sc > 0 {
                                            let next = if delta < 0 {
                                                exp.inline_scroll.saturating_add(2).min(max_sc)
                                            } else {
                                                exp.inline_scroll.saturating_sub(2)
                                            };
                                            if next != exp.inline_scroll {
                                                exp.inline_scroll = next;
                                                rt.invalidate();
                                            }
                                            return;
                                        }
                                    }
                                }
                            }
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
            RUNTIME.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(rt) = guard.as_mut() {
                        if rt.config.close_exits_app {
                            rt.perform_full_exit();
                        } else {
                            rt.state.mode = WindowMode::Hidden;
                            rt.state.preview_session_active = false;
                            rt.apply_action(UiAction::HideWindow);
                        }
                    }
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

unsafe extern "system" fn settings_popup_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        settings_popup_wndproc_inner(hwnd, msg, wparam, lparam)
    })) {
        Ok(res) => res,
        Err(_) => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn settings_popup_wndproc_inner(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE => {
            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            let _ = TrackMouseEvent(&mut tme);
            RUNTIME.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(rt) = guard.as_mut() {
                        if let Some(kind) = rt.settings_win.kind_of_hwnd(hwnd) {
                            let s = rt.scale();
                            rt.handle_popup_move(kind, loword_i16(lparam) / s, hiword_i16(lparam) / s);
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            RUNTIME.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(rt) = guard.as_mut() {
                        if !rt.dragging_popup_sv && !rt.dragging_popup_hue {
                            let kind = rt.settings_win.kind_of_hwnd(hwnd);
                            if rt.settings_win.hover_popup == kind {
                                rt.settings_win.hover_popup = None;
                                rt.settings_win.hover_hit = CascadeHit::None;
                            }
                            if kind == Some(PopupKind::Sub) && rt.cascade.save_hovered {
                                rt.cascade.save_hovered = false;
                                rt.start_anim_timer();
                            }
                            if kind == Some(PopupKind::Presets)
                                && rt
                                    .cascade
                                    .trash_hold
                                    .as_ref()
                                    .is_some_and(|h| h.source == TrashHoldSource::Mouse)
                            {
                                rt.cancel_trash_hold(true);
                            }
                            rt.sync_settings_popups();
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            RUNTIME.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(rt) = guard.as_mut() {
                        if let Some(kind) = rt.settings_win.kind_of_hwnd(hwnd) {
                            let s = rt.scale();
                            rt.handle_popup_click(
                                kind,
                                hwnd,
                                loword_i16(lparam) / s,
                                hiword_i16(lparam) / s,
                            );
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
                        let had_pressed = rt.settings_win.pressed_hit != CascadeHit::None;
                        rt.settings_win.pressed_hit = CascadeHit::None;
                        let had_mouse_hold = rt
                            .cascade
                            .trash_hold
                            .as_ref()
                            .is_some_and(|h| h.source == TrashHoldSource::Mouse);
                        if had_mouse_hold {
                            rt.cancel_trash_hold(true);
                        }
                        if rt.dragging_popup_sv || rt.dragging_popup_hue {
                            rt.dragging_popup_sv = false;
                            rt.dragging_popup_hue = false;
                            rt.cascade.picker_drag_cooldown_until = Some(
                                Instant::now() + Duration::from_millis(PICKER_DRAG_COOLDOWN_MS),
                            );
                            let _ = ReleaseCapture();
                            let _ = rt.config.save_to(&rt.config_path);
                        }
                        if had_pressed || had_mouse_hold {
                            rt.sync_settings_popups();
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            RUNTIME.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(rt) = guard.as_mut() {
                        if rt.settings_win.kind_of_hwnd(hwnd) == Some(PopupKind::Presets) {
                            let delta = ((wparam.0 >> 16) as i16) as i32;
                            let total = rt.settings_win.last_visible_presets.len();
                            let max_sc = total.saturating_sub(PRESETS_MAX_VISIBLE);
                            if delta < 0 {
                                rt.cascade.presets_scroll =
                                    (rt.cascade.presets_scroll + 1).min(max_sc);
                            } else {
                                rt.cascade.presets_scroll =
                                    rt.cascade.presets_scroll.saturating_sub(1);
                            }
                            rt.sync_settings_popups();
                        }
                    }
                }
            });
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn main() -> windows::core::Result<()> {
    crash_guard::install_panic_hook();
    crash_guard::install_seh_filter();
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
        let history_path = QueryHistory::default_path();
        let app_usage_path = AppUsageTracker::default_path();
        let mut config = AppConfig::load_from(&config_path);
        if config.theme_mode == ThemeMode::System {
            config.sync_system_theme(shell_win32::is_system_dark_mode());
        }
        let strings = resolve_strings(config.language);

        let hinstance = GetModuleHandleW(None)?;
        let app_icon_big = LoadImageW(
            hinstance,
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
            hinstance,
            PCWSTR(std::ptr::without_provenance(1)),
            IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            LR_DEFAULTCOLOR,
        )
        .ok()
        .map(|h| HICON(h.0))
        .unwrap_or(app_icon_big);

        let class_name = w!("DesktopSearchMainClass");
        let wc = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wndproc),
            hInstance: hinstance.into(),
            hIcon: app_icon_big,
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
        let quicklook = QuickLookClient::new(hwnd_raw);
        let updater = UpdaterHandle::new(hwnd_raw);
        let app_loader = AppCatalogLoader::start(hwnd_raw);
        let folder_loader = FolderTreeLoader::new(hwnd_raw);
        let meta = MetadataCache::new(hwnd_raw);
        let real_icons = icons::RealIconCache::new(hwnd_raw);
        let initial_mode = if start_minimized {
            WindowMode::Hidden
        } else {
            WindowMode::MainWindow
        };
        let mut state = AppState::new(initial_mode);
        state.history = QueryHistory::load_from(&history_path);
        state.app_usage = AppUsageTracker::load_from(&app_usage_path);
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
            dragging_inline_scrollbar: false,
            dragging_h_scrollbar: false,
            dragging_col_div: None,
            drag_col_header: None,
            drag_col_reordering: false,
            dragging_sv_pad: false,
            dragging_hue_bar: false,
            dragging_popup_sv: false,
            dragging_popup_hue: false,
            cascade: SettingsCascadeState::default(),
            settings_win: SettingsWindowManager::new(load_theme_catalog())?,
            last_mouse_dip: (0.0, 0.0),
            drag_pending: None,
            internal_drag: None,
            drag_select_anchor: None,
            drag_selected_by_idx: BTreeMap::new(),
            drag_autoscroll_dir: 0,
            drag_autoscroll_ms: 0,
            deferred_collapse_row: None,
            ole_initialized: false,
            wheel_accum: 0,
            query_in_flight: false,
            in_flight_query_offset: 0,
            rows_offset: 0,
            pending_scroll_query: false,
            dirty_index_refresh: false,
            pending_total_entries: None,
            last_user_activity: Instant::now(),
            status_toast: None,
            settings_scroll: 0.0,
            suppress_next_char: false,
            suppress_next_syschar: false,
            anim_last_tick: None,
            suppress_focus_loss: false,
            restore_msg,
            config_path,
            history_path,
            app_usage_path,
            config,
            strings,
            state,
            renderer,
            pipe,
            quicklook,
            updater,
            manual_update_check: false,
            app_loader,
            folder_loader,
            tree_req_id: 0,
            export_in_progress: false,
            export_result: Arc::new(Mutex::new(None)),
            meta,
            real_icons,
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

        if rt.config.auto_check_updates
            && now_unix_secs().saturating_sub(rt.config.last_update_check_unix)
                >= UPDATE_CHECK_INTERVAL_SECS
        {
            rt.updater.spawn_check();
        }

        RUNTIME.with(|cell| *cell.borrow_mut() = Some(rt));

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let was_ole = RUNTIME.with(|cell| {
            cell.borrow_mut()
                .take()
                .is_some_and(|rt| rt.ole_initialized)
        });
        if was_ole {
            OleUninitialize();
        }
        Ok(())
    }
}
