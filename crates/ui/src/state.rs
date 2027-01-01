use crate::apps::{
    match_apps, now_unix_secs, parse_app_prefix, AppUsageTracker, InstalledApp,
};
use crate::config::QueryHistory;
use crate::folder_tree::ExpandedFolder;
use file_index_core::ipc::{FilterKind, ResultRow, SortColumn, SortOrder};
use std::collections::{BTreeSet, HashMap};

pub const MAX_FOLDER_COUNT_CACHE: usize = 64;
pub const MAX_MULTI_SELECT: usize = 500;
pub const HISTORY_VISIBLE_ROWS: usize = 8;
pub const HISTORY_ROW_H: f32 = 30.0;

pub const FLOATING_COMPACT_H: f32 = 46.0;
pub const FLOATING_HEADER_H: f32 = 48.0;
pub const FLOATING_ROW_H: f32 = 48.0;
pub const FLOATING_LIST_PAD_Y: f32 = 8.0;
pub const FLOATING_FOOTER_H: f32 = 26.0;
pub const FLOATING_MIN_ROWS: usize = 1;
pub const FLOATING_MAX_ROWS: usize = 9;
pub const FLOATING_EXPANDED_H: f32 = FLOATING_HEADER_H
    + FLOATING_LIST_PAD_Y * 2.0
    + (FLOATING_MAX_ROWS as f32) * FLOATING_ROW_H
    + FLOATING_FOOTER_H;
pub const FLOATING_W: f32 = 613.0;
pub const MAIN_W: f32 = 817.0;
pub const MAIN_H: f32 = 623.0;
pub const EXPAND_DURATION_MS: f32 = 240.0;
pub const COLLAPSE_DURATION_MS: f32 = 200.0;
pub const ENTRANCE_SPRING_DURATION_MS: f32 = 200.0;
pub const ENTRANCE_CENTER_DURATION_MS: f32 = 190.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FloatingEntranceStyle {
    /// Default: subtle damped spring pop-up (`92% -> ~102% -> 100%`) with fade.
    #[default]
    SpringPop,
    /// Decoupled alternative: expands horizontally from center (`45% -> 100%`) with expo ease-out.
    CenterExpand,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FloatingEntranceFrame {
    pub scale: f32,
    pub width_frac: f32,
    pub alpha: f32,
}

impl Default for FloatingEntranceFrame {
    fn default() -> Self {
        Self {
            scale: 1.0,
            width_frac: 1.0,
            alpha: 1.0,
        }
    }
}

pub fn eval_floating_entrance(
    style: FloatingEntranceStyle,
    progress: f32,
) -> FloatingEntranceFrame {
    let t = progress.clamp(0.0, 1.0);
    if t >= 1.0 {
        return FloatingEntranceFrame::default();
    }
    match style {
        FloatingEntranceStyle::SpringPop => {
            // Normalized damped harmonic spring: starts at 0.0, peaks ~1.22 (~101.8% scale), settles at 1.0.
            let raw = |x: f32| 1.0 - (-4.2 * x).exp() * (7.2 * x).cos();
            let norm = raw(1.0).max(0.001);
            let spring = raw(t) / norm;
            FloatingEntranceFrame {
                scale: 0.92 + 0.08 * spring,
                width_frac: 1.0,
                alpha: (t / 0.55).clamp(0.0, 1.0),
            }
        }
        FloatingEntranceStyle::CenterExpand => {
            let ease = if t >= 1.0 {
                1.0
            } else {
                1.0 - 2.0_f32.powf(-10.0 * t)
            };
            FloatingEntranceFrame {
                scale: 1.0,
                width_frac: 0.45 + 0.55 * ease,
                alpha: (t / 0.45).clamp(0.0, 1.0),
            }
        }
    }
}

pub fn floating_target_height(row_count: usize) -> f32 {
    let clamped = row_count.clamp(FLOATING_MIN_ROWS, FLOATING_MAX_ROWS) as f32;
    FLOATING_HEADER_H + FLOATING_LIST_PAD_Y * 2.0 + clamped * FLOATING_ROW_H + FLOATING_FOOTER_H
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowMode {
    Hidden,
    MainWindow,
    FloatingBar,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RowActionFocus {
    #[default]
    None,
    Reveal,
    Copy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FloatingPhase {
    Compact,
    Expanded,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiAction {
    None,
    HideWindow,
    ShowMainWindow,
    ShowFloatingBar { focus: bool },
    FocusFloatingBar,
    QueryChanged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotkeySlot {
    GlobalFloating,
    OpenMain,
    Preview,
}

#[derive(Clone, Debug)]
pub struct AppState {
    pub mode: WindowMode,
    pub focused: bool,
    pub maximized: bool,
    pub query: String,
    pub cursor_pos: usize,
    pub sel_anchor: Option<usize>,
    pub filter: FilterKind,
    pub sort_col: SortColumn,
    pub sort_order: SortOrder,
    pub col_name_ratio: f32,
    pub col_loc_ratio: f32,
    pub caret_visible: bool,
    pub anim_sel_row: f32,
    pub anim_overlay_alpha: f32,
    pub selected_row: usize,
    pub has_user_selection: bool,
    pub action_focus: RowActionFocus,
    pub capturing_hotkey: Option<HotkeySlot>,
    pub preview_session_active: bool,
    pub folder_count_req_id: u64,
    pub folder_counts: HashMap<(u8, u32), (u64, u64)>,
    pub expanded_folder: Option<ExpandedFolder>,
    pub selected_paths: BTreeSet<String>,
    pub row_selection_anchor: Option<usize>,
    pub app_catalog: Vec<InstalledApp>,
    pub app_rows: Vec<InstalledApp>,
    pub app_usage: AppUsageTracker,
    pub app_mode: bool,
    pub selected_app: Option<usize>,
    pub editing_app_prefix: bool,
    pub history: QueryHistory,
    pub history_open: bool,
    pub history_index: usize,
    pub history_scroll: usize,
    pub scroll_offset: u32,
    pub h_scroll_offset: f32,
    pub rows: Vec<ResultRow>,
    pub total_matches: u64,
    pub total_entries: u64,
    pub index_gen: u64,
    pub connected: bool,
    pub scanning: bool,
    pub scanning_drives_mask: u32,
    pub drive_progress: [u8; 26],
    pub paused: bool,
    pub scan_percent: u8,
    pub status_error: Option<String>,
    pub context_menu_open: bool,
    pub settings_open: bool,
    pub update_available: bool,
    pub info_menu_open: bool,
    pub open_menu: Option<usize>,
    pub query_gen: u64,
    pub anim_height: f32,
    pub anim_from: f32,
    pub anim_target: f32,
    pub anim_elapsed_ms: f32,
    pub anim_duration_ms: f32,
    pub floating_entrance_style: FloatingEntranceStyle,
    pub entrance_active: bool,
    pub entrance_elapsed_ms: f32,
    pub entrance_duration_ms: f32,
}

impl Default for AppState {
    fn default() -> Self {
        Self::new(WindowMode::MainWindow)
    }
}

impl AppState {
    pub fn new(initial_mode: WindowMode) -> Self {
        Self {
            mode: initial_mode,
            focused: initial_mode != WindowMode::Hidden,
            maximized: false,
            query: String::new(),
            cursor_pos: 0,
            sel_anchor: None,
            filter: FilterKind::All,
            sort_col: SortColumn::None,
            sort_order: SortOrder::Asc,
            col_name_ratio: 0.37,
            col_loc_ratio: 0.39,
            caret_visible: true,
            anim_sel_row: 0.0,
            anim_overlay_alpha: 0.0,
            selected_row: 0,
            has_user_selection: false,
            action_focus: RowActionFocus::None,
            capturing_hotkey: None,
            preview_session_active: false,
            folder_count_req_id: 0,
            folder_counts: HashMap::new(),
            expanded_folder: None,
            selected_paths: BTreeSet::new(),
            row_selection_anchor: None,
            app_catalog: Vec::new(),
            app_rows: Vec::new(),
            app_usage: AppUsageTracker::default(),
            app_mode: false,
            selected_app: None,
            editing_app_prefix: false,
            history: QueryHistory::default(),
            history_open: false,
            history_index: 0,
            history_scroll: 0,
            scroll_offset: 0,
            h_scroll_offset: 0.0,
            rows: Vec::new(),
            total_matches: 0,
            total_entries: 0,
            index_gen: 0,
            connected: false,
            scanning: false,
            scanning_drives_mask: 0,
            drive_progress: [0u8; 26],
            paused: false,
            scan_percent: 0,
            status_error: None,
            context_menu_open: false,
            settings_open: false,
            update_available: false,
            info_menu_open: false,
            open_menu: None,
            query_gen: 0,
            anim_height: FLOATING_COMPACT_H,
            anim_from: FLOATING_COMPACT_H,
            anim_target: FLOATING_COMPACT_H,
            anim_elapsed_ms: 0.0,
            anim_duration_ms: EXPAND_DURATION_MS,
            floating_entrance_style: FloatingEntranceStyle::default(),
            entrance_active: false,
            entrance_elapsed_ms: 0.0,
            entrance_duration_ms: ENTRANCE_SPRING_DURATION_MS,
        }
    }

    pub fn trigger_floating_entrance(&mut self) {
        self.entrance_active = true;
        self.entrance_elapsed_ms = 0.0;
        self.entrance_duration_ms = match self.floating_entrance_style {
            FloatingEntranceStyle::SpringPop => ENTRANCE_SPRING_DURATION_MS,
            FloatingEntranceStyle::CenterExpand => ENTRANCE_CENTER_DURATION_MS,
        };
    }

    pub fn floating_entrance_frame(&self) -> FloatingEntranceFrame {
        if !self.entrance_active || self.entrance_duration_ms <= 0.0 {
            return FloatingEntranceFrame::default();
        }
        eval_floating_entrance(
            self.floating_entrance_style,
            self.entrance_elapsed_ms / self.entrance_duration_ms,
        )
    }

    pub fn floating_phase(&self) -> FloatingPhase {
        if self.query.is_empty() && !self.history_open {
            FloatingPhase::Compact
        } else {
            FloatingPhase::Expanded
        }
    }

    pub fn floating_history_height(&self) -> f32 {
        let count = self.history.entries.len().min(HISTORY_VISIBLE_ROWS) as f32;
        FLOATING_HEADER_H + 24.0 + count * HISTORY_ROW_H + 28.0
    }

    pub fn show_clear_button(&self) -> bool {
        !self.query.is_empty()
    }

    fn start_height_anim(&mut self, target: f32, duration_ms: f32) -> bool {
        if (self.anim_target - target).abs() < 0.5 {
            return false;
        }
        self.anim_from = self.anim_height;
        self.anim_target = target;
        self.anim_elapsed_ms = 0.0;
        self.anim_duration_ms = duration_ms;
        true
    }

    pub fn needs_height_anim(&self) -> bool {
        (self.anim_height - self.anim_target).abs() >= 0.5
    }

    /// Updates the floating bar target height to fit the current state (`history`, compact, or `1..=9` rows).
    /// Returns `true` whenever a height animation is active or needs to start.
    pub fn sync_floating_height(&mut self) -> bool {
        if self.mode != WindowMode::FloatingBar {
            return false;
        }
        let (target, dur) = if self.history_open && !self.history.entries.is_empty() {
            (self.floating_history_height(), EXPAND_DURATION_MS)
        } else if self.query.is_empty() {
            (FLOATING_COMPACT_H, COLLAPSE_DURATION_MS)
        } else {
            let total_vis = if self.app_mode {
                self.app_rows.len()
            } else {
                self.app_rows.len() + self.rows.len()
            };
            let t = floating_target_height(total_vis);
            let d = if t > self.anim_height {
                EXPAND_DURATION_MS
            } else {
                COLLAPSE_DURATION_MS
            };
            (t, d)
        };
        let started = self.start_height_anim(target, dur);
        started || self.needs_height_anim()
    }

    pub fn tick_animation(&mut self, dt_ms: f32) -> bool {
        let mut active = false;
        if (self.anim_height - self.anim_target).abs() >= 0.5 {
            self.anim_elapsed_ms = (self.anim_elapsed_ms + dt_ms).min(self.anim_duration_ms);
            let t = (self.anim_elapsed_ms / self.anim_duration_ms).clamp(0.0, 1.0);
            let ease = if t < 0.5 {
                4.0 * t * t * t
            } else {
                1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
            };
            self.anim_height = self.anim_from + (self.anim_target - self.anim_from) * ease;
            active = true;
        } else {
            self.anim_height = self.anim_target;
        }

        // Smooth selection pill slide (~90 ms exponential smoothing)
        let target_row = self.selected_row as f32;
        if (self.anim_sel_row - target_row).abs() > 0.01 {
            let k = (dt_ms / 45.0).clamp(0.15, 0.65);
            self.anim_sel_row += (target_row - self.anim_sel_row) * k;
            active = true;
        } else {
            self.anim_sel_row = target_row;
        }

        // Smooth dropdown/modal fade-in (~120 ms)
        let overlay_target = if self.open_menu.is_some()
            || self.settings_open
            || self.info_menu_open
            || self.history_open
        {
            1.0
        } else {
            0.0
        };
        if (self.anim_overlay_alpha - overlay_target).abs() > 0.02 {
            let step = dt_ms / 120.0;
            if self.anim_overlay_alpha < overlay_target {
                self.anim_overlay_alpha = (self.anim_overlay_alpha + step).min(overlay_target);
            } else {
                self.anim_overlay_alpha = (self.anim_overlay_alpha - step).max(overlay_target);
            }
            active = true;
        } else {
            self.anim_overlay_alpha = overlay_target;
        }

        if self.entrance_active {
            self.entrance_elapsed_ms =
                (self.entrance_elapsed_ms + dt_ms).min(self.entrance_duration_ms);
            if self.entrance_elapsed_ms >= self.entrance_duration_ms {
                self.entrance_active = false;
            } else {
                active = true;
            }
        }

        active
    }

    pub fn toggle_sort(&mut self, col: SortColumn) -> UiAction {
        if self.sort_col == col {
            self.sort_order = match self.sort_order {
                SortOrder::Asc => SortOrder::Desc,
                SortOrder::Desc => SortOrder::Asc,
            };
        } else {
            self.sort_col = col;
            self.sort_order = SortOrder::Asc;
        }
        self.clear_view_overlays();
        self.scroll_offset = 0;
        self.selected_row = 0;
        self.has_user_selection = false;
        self.action_focus = RowActionFocus::None;
        self.anim_sel_row = 0.0;
        self.query_gen += 1;
        UiAction::QueryChanged
    }

    pub fn clear_view_overlays(&mut self) {
        self.expanded_folder = None;
        self.selected_paths.clear();
        self.row_selection_anchor = None;
        self.history_open = false;
    }

    pub fn insert_folder_count(
        &mut self,
        drive: u8,
        entry_idx: u32,
        index_gen: u64,
        files: u64,
        dirs: u64,
    ) -> bool {
        if index_gen != self.index_gen {
            return false;
        }
        if self.folder_counts.len() >= MAX_FOLDER_COUNT_CACHE {
            self.folder_counts.clear();
        }
        self.folder_counts
            .insert((drive.to_ascii_uppercase(), entry_idx), (files, dirs));
        true
    }

    pub fn get_folder_count(&self, row: &ResultRow) -> Option<(u64, u64)> {
        if !row.is_dir {
            return None;
        }
        self.folder_counts
            .get(&(row.drive.to_ascii_uppercase(), row.entry_idx))
            .copied()
    }

    /// Recomputes `app_mode` and `app_rows` for the current `query` using the user's `prefix`.
    pub fn refresh_app_matches(&mut self, prefix: &str, max_app_only: usize) {
        let now = now_unix_secs();
        if let Some(rest) = parse_app_prefix(&self.query, prefix) {
            self.app_mode = true;
            self.app_rows =
                match_apps(&self.app_catalog, rest, &self.app_usage, now, max_app_only, false);
            if self.app_rows.is_empty() {
                self.selected_app = None;
            } else if self.selected_app.is_none_or(|i| i >= self.app_rows.len()) {
                self.selected_app = Some(0);
            }
        } else {
            self.app_mode = false;
            self.app_rows = match_apps(
                &self.app_catalog,
                &self.query,
                &self.app_usage,
                now,
                crate::apps::MAX_HYBRID_APPS,
                true,
            );
            if self.app_rows.is_empty() {
                self.selected_app = None;
            } else if !self.has_user_selection {
                self.selected_app = Some(0);
            } else if self.selected_app.is_some_and(|i| i >= self.app_rows.len()) {
                self.selected_app = Some(self.app_rows.len() - 1);
            }
        }
    }

    pub fn active_app(&self) -> Option<&InstalledApp> {
        self.selected_app.and_then(|i| self.app_rows.get(i))
    }

    /// Returns the active path (selected inline child if any, otherwise selected `ResultRow`).
    pub fn selected_active_path(&self) -> Option<String> {
        if let Some(exp) = &self.expanded_folder {
            if let Some(ci) = exp.selected_child {
                if let Some(child) = exp.children.get(ci) {
                    return Some(child.full_path.clone());
                }
            }
        }
        self.selected_full_path()
    }

    /// Returns whether the currently active selection is a directory.
    pub fn selected_active_is_dir(&self) -> bool {
        if let Some(exp) = &self.expanded_folder {
            if let Some(ci) = exp.selected_child {
                if let Some(child) = exp.children.get(ci) {
                    return child.is_dir;
                }
            }
        }
        self.rows
            .get(self.selected_row)
            .is_some_and(|r| r.is_dir)
    }

    pub fn select_single_path(&mut self, path: String, row_idx: Option<usize>) {
        self.selected_paths.clear();
        self.selected_paths.insert(path);
        if let Some(idx) = row_idx {
            self.selected_row = idx;
            self.row_selection_anchor = Some(idx);
        }
        self.has_user_selection = true;
    }

    pub fn toggle_select_path(&mut self, path: String, row_idx: Option<usize>) {
        if self.selected_paths.is_empty() && self.has_user_selection {
            if let Some(prev) = self.selected_active_path() {
                self.selected_paths.insert(prev);
            }
        }
        if self.selected_paths.contains(&path) {
            self.selected_paths.remove(&path);
        } else if self.selected_paths.len() < MAX_MULTI_SELECT {
            self.selected_paths.insert(path);
        }
        if let Some(idx) = row_idx {
            self.selected_row = idx;
            self.row_selection_anchor = Some(idx);
        }
        self.has_user_selection = true;
    }

    pub fn select_range_rows(&mut self, target_idx: usize) {
        if self.rows.is_empty() {
            return;
        }
        let max_idx = self.rows.len() - 1;
        let clamped_target = target_idx.min(max_idx);
        let anchor = self.row_selection_anchor.unwrap_or(self.selected_row).min(max_idx);
        let (lo, hi) = if anchor <= clamped_target {
            (anchor, clamped_target)
        } else {
            (clamped_target, anchor)
        };
        self.selected_paths.clear();
        for row in self.rows[lo..=hi].iter().take(MAX_MULTI_SELECT) {
            self.selected_paths.insert(join_row_path(row));
        }
        self.selected_row = clamped_target;
        self.row_selection_anchor = Some(anchor);
        self.has_user_selection = true;
        self.expanded_folder = None;
    }

    pub fn select_range_from_anchor(&mut self, anchor_idx: usize, target_idx: usize) {
        if self.rows.is_empty() {
            return;
        }
        let max_idx = self.rows.len() - 1;
        let a = anchor_idx.min(max_idx);
        let t = target_idx.min(max_idx);
        let (lo, hi) = if a <= t { (a, t) } else { (t, a) };
        self.selected_paths.clear();
        for row in self.rows[lo..=hi].iter().take(MAX_MULTI_SELECT) {
            self.selected_paths.insert(join_row_path(row));
        }
        self.selected_row = t;
        self.row_selection_anchor = Some(a);
        self.has_user_selection = true;
        self.expanded_folder = None;
    }

    pub fn select_all_loaded_rows(&mut self) {
        if self.rows.is_empty() {
            return;
        }
        self.selected_paths.clear();
        for row in self.rows.iter().take(MAX_MULTI_SELECT) {
            self.selected_paths.insert(join_row_path(row));
        }
        self.has_user_selection = true;
        self.expanded_folder = None;
    }

    /// Returns all active selected paths for copy / Drag & Drop (falls back to single active row).
    pub fn active_selected_paths(&self) -> Vec<String> {
        if !self.selected_paths.is_empty() {
            self.selected_paths.iter().cloned().collect()
        } else {
            self.selected_active_path().into_iter().collect()
        }
    }

    pub fn is_path_selected(&self, path: &str) -> bool {
        self.selected_paths.contains(path)
    }

    pub fn close_history(&mut self) -> bool {
        if !self.history_open {
            return false;
        }
        self.history_open = false;
        self.history_index = 0;
        self.history_scroll = 0;
        self.sync_floating_height();
        true
    }

    pub fn open_history(&mut self) -> bool {
        if self.history.entries.is_empty() {
            return false;
        }
        self.open_menu = None;
        self.settings_open = false;
        self.info_menu_open = false;
        self.history_open = true;
        self.history_index = 0;
        self.history_scroll = 0;
        self.sync_floating_height();
        true
    }

    pub fn ensure_history_visible(&mut self) {
        if self.history_index < self.history_scroll {
            self.history_scroll = self.history_index;
        } else if self.history_index >= self.history_scroll + HISTORY_VISIBLE_ROWS {
            self.history_scroll = self.history_index + 1 - HISTORY_VISIBLE_ROWS;
        }
        let max_sc = self.history.entries.len().saturating_sub(HISTORY_VISIBLE_ROWS);
        if self.history_scroll > max_sc {
            self.history_scroll = max_sc;
        }
    }

    pub fn on_global_hotkey(&mut self) -> UiAction {
        if self.context_menu_open {
            return UiAction::None;
        }
        self.open_menu = None;
        self.settings_open = false;
        self.info_menu_open = false;
        self.history_open = false;
        self.capturing_hotkey = None;
        match self.mode {
            WindowMode::FloatingBar if self.focused => {
                self.mode = WindowMode::Hidden;
                self.focused = false;
                self.preview_session_active = false;
                UiAction::HideWindow
            }
            WindowMode::FloatingBar => {
                self.focused = true;
                UiAction::FocusFloatingBar
            }
            WindowMode::Hidden | WindowMode::MainWindow => {
                self.mode = WindowMode::FloatingBar;
                self.focused = true;
                let target = if self.query.is_empty() {
                    FLOATING_COMPACT_H
                } else {
                    floating_target_height(self.rows.len())
                };
                self.anim_height = target;
                self.anim_from = target;
                self.anim_target = target;
                self.trigger_floating_entrance();
                UiAction::ShowFloatingBar { focus: true }
            }
        }
    }

    /// Tracks scanning progress independently per drive letter so multi-volume scans
    /// keep `self.scanning == true` until every active volume reports `100%`.
    pub fn on_scan_progress(&mut self, drive: u8, percent: u8, total_entries: u64) {
        self.total_entries = total_entries;
        let d_upper = drive.to_ascii_uppercase();
        if d_upper.is_ascii_uppercase() {
            let idx = (d_upper - b'A') as usize;
            let bit = 1u32 << idx;
            let clamped = percent.min(100);
            self.drive_progress[idx] = clamped;
            if clamped >= 100 {
                self.scanning_drives_mask &= !bit;
            } else {
                self.scanning_drives_mask |= bit;
            }
        }
        self.scanning = self.scanning_drives_mask != 0;
        if self.scanning {
            let mut sum = 0u32;
            let mut count = 0u32;
            for idx in 0..26 {
                if (self.scanning_drives_mask & (1u32 << idx)) != 0 {
                    sum += self.drive_progress[idx] as u32;
                    count += 1;
                }
            }
            self.scan_percent = sum.checked_div(count).unwrap_or(0) as u8;
        } else {
            self.scan_percent = 100;
        }
    }

    pub fn on_open_main_window(&mut self) -> UiAction {
        self.mode = WindowMode::MainWindow;
        self.focused = true;
        self.open_menu = None;
        self.history_open = false;
        self.action_focus = RowActionFocus::None;
        self.entrance_active = false;
        UiAction::ShowMainWindow
    }

    pub fn on_escape(&mut self) -> UiAction {
        if self.editing_app_prefix {
            self.editing_app_prefix = false;
            return UiAction::None;
        }
        if self.capturing_hotkey.is_some() {
            self.capturing_hotkey = None;
            return UiAction::None;
        }
        if self.settings_open {
            self.settings_open = false;
            return UiAction::None;
        }
        if self.info_menu_open {
            self.info_menu_open = false;
            return UiAction::None;
        }
        if self.open_menu.is_some() {
            self.open_menu = None;
            return UiAction::None;
        }
        if self.history_open {
            self.close_history();
            return UiAction::None;
        }
        if self.mode == WindowMode::MainWindow && self.selection_range().is_some() {
            self.sel_anchor = None;
            return UiAction::None;
        }
        if self.selected_paths.len() > 1 {
            self.selected_paths.clear();
            return UiAction::None;
        }
        if self.mode == WindowMode::MainWindow && self.expanded_folder.is_some() {
            self.expanded_folder = None;
            return UiAction::None;
        }
        if self.mode == WindowMode::FloatingBar {
            self.query.clear();
            self.cursor_pos = 0;
            self.sel_anchor = None;
            self.selected_row = 0;
            self.scroll_offset = 0;
            self.status_error = None;
            self.anim_height = FLOATING_COMPACT_H;
            self.anim_target = FLOATING_COMPACT_H;
            self.mode = WindowMode::Hidden;
            self.focused = false;
            self.preview_session_active = false;
            return UiAction::HideWindow;
        }
        UiAction::None
    }

    pub fn on_focus_lost(&mut self) -> UiAction {
        self.focused = false;
        self.open_menu = None;
        self.history_open = false;
        if self.mode == WindowMode::FloatingBar && !self.context_menu_open && self.query.is_empty()
        {
            self.mode = WindowMode::Hidden;
            self.preview_session_active = false;
            return UiAction::HideWindow;
        }
        UiAction::None
    }

    pub fn on_clear_button(&mut self) -> UiAction {
        if self.query.is_empty() {
            return UiAction::None;
        }
        self.query.clear();
        self.cursor_pos = 0;
        self.sel_anchor = None;
        self.selected_row = 0;
        self.has_user_selection = false;
        self.action_focus = RowActionFocus::None;
        self.clear_view_overlays();
        self.scroll_offset = 0;
        self.status_error = None;
        self.query_gen += 1;
        if self.mode == WindowMode::FloatingBar {
            self.start_height_anim(FLOATING_COMPACT_H, COLLAPSE_DURATION_MS);
        }
        UiAction::QueryChanged
    }

    pub fn on_text_changed(&mut self, new_text: String) -> UiAction {
        if self.query == new_text {
            return UiAction::None;
        }
        let was_empty = self.query.is_empty();
        self.query = new_text;
        self.cursor_pos = self.cursor_pos.min(self.query.len());
        self.sel_anchor = None;
        self.selected_row = 0;
        self.has_user_selection = false;
        self.action_focus = RowActionFocus::None;
        self.clear_view_overlays();
        self.scroll_offset = 0;
        self.status_error = None;
        self.query_gen += 1;
        if self.mode == WindowMode::FloatingBar {
            if was_empty && !self.query.is_empty() {
                self.start_height_anim(
                    floating_target_height(self.rows.len()),
                    EXPAND_DURATION_MS,
                );
            } else if !was_empty && self.query.is_empty() {
                self.start_height_anim(FLOATING_COMPACT_H, COLLAPSE_DURATION_MS);
            }
        }
        UiAction::QueryChanged
    }

    pub fn on_launch_result(&mut self, ok: bool, err_msg: Option<String>) -> UiAction {
        if ok {
            self.status_error = None;
            if self.mode == WindowMode::FloatingBar {
                self.query.clear();
                self.cursor_pos = 0;
                self.sel_anchor = None;
                self.selected_row = 0;
                self.selected_app = None;
                self.app_rows.clear();
                self.app_mode = false;
                self.scroll_offset = 0;
                self.anim_height = FLOATING_COMPACT_H;
                self.anim_target = FLOATING_COMPACT_H;
                self.mode = WindowMode::Hidden;
                self.focused = false;
                self.preview_session_active = false;
                return UiAction::HideWindow;
            }
        } else {
            self.status_error = err_msg;
        }
        UiAction::None
    }

    pub fn move_selection(&mut self, delta: isize) {
        self.action_focus = RowActionFocus::None;
        let app_len = self.app_rows.len();
        if self.app_mode {
            if app_len == 0 {
                self.selected_app = None;
                return;
            }
            let cur = self.selected_app.unwrap_or(0) as isize;
            let next = (cur + delta).clamp(0, (app_len - 1) as isize) as usize;
            self.selected_app = Some(next);
            self.has_user_selection = true;
            return;
        }
        if let Some(ai) = self.selected_app {
            if delta > 0 {
                if ai + 1 < app_len {
                    self.selected_app = Some(ai + 1);
                } else if !self.rows.is_empty() {
                    self.selected_app = None;
                    self.selected_row = 0;
                    self.row_selection_anchor = Some(0);
                    self.selected_paths.clear();
                }
            } else if delta < 0 && ai > 0 {
                self.selected_app = Some(ai - 1);
            }
            self.has_user_selection = true;
            return;
        }
        if delta < 0 && self.selected_row == 0 && app_len > 0 {
            self.selected_app = Some(app_len - 1);
            self.selected_paths.clear();
            self.has_user_selection = true;
            return;
        }
        if self.rows.is_empty() {
            self.selected_row = 0;
            return;
        }
        let max_idx = self.rows.len() - 1;
        let next = (self.selected_row as isize + delta).clamp(0, max_idx as isize) as usize;
        self.selected_row = next;
        self.row_selection_anchor = Some(next);
        self.selected_paths.clear();
        self.has_user_selection = true;
    }

    pub fn step_action_focus(&mut self, dir: isize) -> bool {
        if self.mode != WindowMode::FloatingBar || !self.has_user_selection || self.rows.is_empty()
        {
            return false;
        }
        let next = match (self.action_focus, dir.signum()) {
            (RowActionFocus::None, 1) => RowActionFocus::Reveal,
            (RowActionFocus::Reveal, 1) => RowActionFocus::Copy,
            (RowActionFocus::Copy, 1) => RowActionFocus::Copy,
            (RowActionFocus::Copy, -1) => RowActionFocus::Reveal,
            (RowActionFocus::Reveal, -1) => RowActionFocus::None,
            (RowActionFocus::None, -1) => return false,
            _ => self.action_focus,
        };
        if next != self.action_focus {
            self.action_focus = next;
            true
        } else {
            // Keep focus locked on Copy when pressing Right at rightmost action
            self.action_focus == RowActionFocus::Copy && dir > 0
        }
    }

    pub fn selected_full_path(&self) -> Option<String> {
        let row = self.rows.get(self.selected_row)?;
        Some(join_row_path(row))
    }

    // --- UTF-8 safe text editing & selection ---

    pub fn selection_range(&self) -> Option<(usize, usize)> {
        let anchor = self.sel_anchor?;
        let a = anchor.min(self.query.len());
        let b = self.cursor_pos.min(self.query.len());
        if a == b {
            None
        } else if a < b {
            Some((a, b))
        } else {
            Some((b, a))
        }
    }

    pub fn selected_text(&self) -> Option<&str> {
        let (a, b) = self.selection_range()?;
        self.query.get(a..b)
    }

    pub fn select_all(&mut self) {
        if self.query.is_empty() {
            self.cursor_pos = 0;
            self.sel_anchor = None;
        } else {
            self.sel_anchor = Some(0);
            self.cursor_pos = self.query.len();
        }
    }

    pub fn insert_text(&mut self, text: &str) -> UiAction {
        if text.is_empty() {
            return UiAction::None;
        }
        let mut next = self.query.clone();
        let insert_at = if let Some((a, b)) = self.selection_range() {
            next.replace_range(a..b, text);
            a + text.len()
        } else {
            let pos = self.cursor_pos.min(next.len());
            next.insert_str(pos, text);
            pos + text.len()
        };
        let act = self.on_text_changed(next);
        self.cursor_pos = insert_at.min(self.query.len());
        self.sel_anchor = None;
        act
    }

    pub fn delete_back(&mut self) -> UiAction {
        if let Some((a, b)) = self.selection_range() {
            let mut next = self.query.clone();
            next.replace_range(a..b, "");
            let act = self.on_text_changed(next);
            self.cursor_pos = a.min(self.query.len());
            self.sel_anchor = None;
            return act;
        }
        let pos = self.cursor_pos.min(self.query.len());
        if pos == 0 {
            return UiAction::None;
        }
        let prev = prev_char_boundary(&self.query, pos);
        let mut next = self.query.clone();
        next.replace_range(prev..pos, "");
        let act = self.on_text_changed(next);
        self.cursor_pos = prev.min(self.query.len());
        self.sel_anchor = None;
        act
    }

    pub fn delete_forward(&mut self) -> UiAction {
        if let Some((a, b)) = self.selection_range() {
            let mut next = self.query.clone();
            next.replace_range(a..b, "");
            let act = self.on_text_changed(next);
            self.cursor_pos = a.min(self.query.len());
            self.sel_anchor = None;
            return act;
        }
        let pos = self.cursor_pos.min(self.query.len());
        if pos >= self.query.len() {
            return UiAction::None;
        }
        let end = next_char_boundary(&self.query, pos);
        let mut next = self.query.clone();
        next.replace_range(pos..end, "");
        let act = self.on_text_changed(next);
        self.cursor_pos = pos.min(self.query.len());
        self.sel_anchor = None;
        act
    }

    pub fn delete_word_back(&mut self) -> UiAction {
        if self.selection_range().is_some() {
            return self.delete_back();
        }
        let pos = self.cursor_pos.min(self.query.len());
        if pos == 0 {
            return UiAction::None;
        }
        let prefix = &self.query[..pos];
        let trimmed = prefix.trim_end();
        let start = if trimmed.is_empty() {
            0
        } else {
            trimmed
                .rfind(|c: char| c.is_whitespace() || matches!(c, '\\' | '/' | '.' | '-' | '_'))
                .map(|i| {
                    let ch_len = trimmed[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
                    if i + ch_len == trimmed.len() {
                        i
                    } else {
                        i + ch_len
                    }
                })
                .unwrap_or(0)
        };
        let mut next = self.query.clone();
        next.replace_range(start..pos, "");
        let act = self.on_text_changed(next);
        self.cursor_pos = start.min(self.query.len());
        self.sel_anchor = None;
        act
    }

    pub fn cut_selected_text(&mut self) -> (Option<String>, UiAction) {
        let Some(sel) = self.selected_text().map(str::to_string) else {
            return (None, UiAction::None);
        };
        let act = self.delete_back();
        (Some(sel), act)
    }

    pub fn move_cursor_left(&mut self, select: bool) {
        let pos = self.cursor_pos.min(self.query.len());
        if !select {
            if let Some((a, _)) = self.selection_range() {
                self.cursor_pos = a;
                self.sel_anchor = None;
                return;
            }
            self.sel_anchor = None;
            self.cursor_pos = prev_char_boundary(&self.query, pos);
        } else {
            if self.sel_anchor.is_none() {
                self.sel_anchor = Some(pos);
            }
            self.cursor_pos = prev_char_boundary(&self.query, pos);
            if self.sel_anchor == Some(self.cursor_pos) {
                self.sel_anchor = None;
            }
        }
    }

    pub fn move_cursor_right(&mut self, select: bool) {
        let pos = self.cursor_pos.min(self.query.len());
        if !select {
            if let Some((_, b)) = self.selection_range() {
                self.cursor_pos = b;
                self.sel_anchor = None;
                return;
            }
            self.sel_anchor = None;
            self.cursor_pos = next_char_boundary(&self.query, pos);
        } else {
            if self.sel_anchor.is_none() {
                self.sel_anchor = Some(pos);
            }
            self.cursor_pos = next_char_boundary(&self.query, pos);
            if self.sel_anchor == Some(self.cursor_pos) {
                self.sel_anchor = None;
            }
        }
    }

    pub fn move_cursor_home(&mut self, select: bool) {
        let pos = self.cursor_pos.min(self.query.len());
        if select {
            if self.sel_anchor.is_none() {
                self.sel_anchor = Some(pos);
            }
        } else {
            self.sel_anchor = None;
        }
        self.cursor_pos = 0;
        if self.sel_anchor == Some(self.cursor_pos) {
            self.sel_anchor = None;
        }
    }

    pub fn move_cursor_end(&mut self, select: bool) {
        let pos = self.cursor_pos.min(self.query.len());
        if select {
            if self.sel_anchor.is_none() {
                self.sel_anchor = Some(pos);
            }
        } else {
            self.sel_anchor = None;
        }
        self.cursor_pos = self.query.len();
        if self.sel_anchor == Some(self.cursor_pos) {
            self.sel_anchor = None;
        }
    }
}

fn prev_char_boundary(s: &str, idx: usize) -> usize {
    let mut i = idx.min(s.len());
    if i == 0 {
        return 0;
    }
    i -= 1;
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn next_char_boundary(s: &str, idx: usize) -> usize {
    let mut i = idx.min(s.len());
    if i >= s.len() {
        return s.len();
    }
    i += 1;
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

pub fn join_row_path(row: &ResultRow) -> String {
    if row.parent_path.ends_with('\\') {
        format!("{}{}", row.parent_path, row.name)
    } else {
        format!("{}\\{}", row.parent_path, row.name)
    }
}
