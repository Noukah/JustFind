use everything_core::ipc::{FilterKind, ResultRow, SortColumn, SortOrder};

pub const FLOATING_COMPACT_H: f32 = 46.0;
pub const FLOATING_EXPANDED_H: f32 = 465.0;
pub const FLOATING_W: f32 = 613.0;
pub const MAIN_W: f32 = 817.0;
pub const MAIN_H: f32 = 623.0;
pub const EXPAND_DURATION_MS: f32 = 240.0;
pub const COLLAPSE_DURATION_MS: f32 = 200.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowMode {
    Hidden,
    MainWindow,
    FloatingBar,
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
    pub capturing_hotkey: bool,
    pub scroll_offset: u32,
    pub rows: Vec<ResultRow>,
    pub total_matches: u64,
    pub total_entries: u64,
    pub index_gen: u64,
    pub connected: bool,
    pub scanning: bool,
    pub paused: bool,
    pub scan_percent: u8,
    pub status_error: Option<String>,
    pub context_menu_open: bool,
    pub settings_open: bool,
    pub open_menu: Option<usize>,
    pub query_gen: u64,
    pub anim_height: f32,
    pub anim_from: f32,
    pub anim_target: f32,
    pub anim_elapsed_ms: f32,
    pub anim_duration_ms: f32,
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
            capturing_hotkey: false,
            scroll_offset: 0,
            rows: Vec::new(),
            total_matches: 0,
            total_entries: 0,
            index_gen: 0,
            connected: false,
            scanning: false,
            paused: false,
            scan_percent: 0,
            status_error: None,
            context_menu_open: false,
            settings_open: false,
            open_menu: None,
            query_gen: 0,
            anim_height: FLOATING_COMPACT_H,
            anim_from: FLOATING_COMPACT_H,
            anim_target: FLOATING_COMPACT_H,
            anim_elapsed_ms: 0.0,
            anim_duration_ms: EXPAND_DURATION_MS,
        }
    }

    pub fn floating_phase(&self) -> FloatingPhase {
        if self.query.is_empty() {
            FloatingPhase::Compact
        } else {
            FloatingPhase::Expanded
        }
    }

    pub fn show_clear_button(&self) -> bool {
        !self.query.is_empty()
    }

    fn start_height_anim(&mut self, target: f32, duration_ms: f32) {
        if (self.anim_target - target).abs() < 0.5 {
            return;
        }
        self.anim_from = self.anim_height;
        self.anim_target = target;
        self.anim_elapsed_ms = 0.0;
        self.anim_duration_ms = duration_ms;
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
        let overlay_target = if self.open_menu.is_some() || self.settings_open {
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
        self.scroll_offset = 0;
        self.selected_row = 0;
        self.has_user_selection = false;
        self.anim_sel_row = 0.0;
        self.query_gen += 1;
        UiAction::QueryChanged
    }

    pub fn on_global_hotkey(&mut self) -> UiAction {
        if self.context_menu_open {
            return UiAction::None;
        }
        self.open_menu = None;
        self.settings_open = false;
        self.capturing_hotkey = false;
        match self.mode {
            WindowMode::FloatingBar if self.focused => {
                self.mode = WindowMode::Hidden;
                self.focused = false;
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
                    FLOATING_EXPANDED_H
                };
                self.anim_height = target;
                self.anim_from = target;
                self.anim_target = target;
                UiAction::ShowFloatingBar { focus: true }
            }
        }
    }

    pub fn on_open_main_window(&mut self) -> UiAction {
        self.mode = WindowMode::MainWindow;
        self.focused = true;
        self.open_menu = None;
        UiAction::ShowMainWindow
    }

    pub fn on_escape(&mut self) -> UiAction {
        if self.capturing_hotkey {
            self.capturing_hotkey = false;
            return UiAction::None;
        }
        if self.settings_open {
            self.settings_open = false;
            return UiAction::None;
        }
        if self.open_menu.is_some() {
            self.open_menu = None;
            return UiAction::None;
        }
        if self.mode == WindowMode::MainWindow && self.selection_range().is_some() {
            self.sel_anchor = None;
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
            return UiAction::HideWindow;
        }
        UiAction::None
    }

    pub fn on_focus_lost(&mut self) -> UiAction {
        self.focused = false;
        self.open_menu = None;
        if self.mode == WindowMode::FloatingBar && !self.context_menu_open && self.query.is_empty()
        {
            self.mode = WindowMode::Hidden;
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
        self.scroll_offset = 0;
        self.status_error = None;
        self.query_gen += 1;
        if self.mode == WindowMode::FloatingBar {
            if was_empty && !self.query.is_empty() {
                self.start_height_anim(FLOATING_EXPANDED_H, EXPAND_DURATION_MS);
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
                self.scroll_offset = 0;
                self.anim_height = FLOATING_COMPACT_H;
                self.anim_target = FLOATING_COMPACT_H;
                self.mode = WindowMode::Hidden;
                self.focused = false;
                return UiAction::HideWindow;
            }
        } else {
            self.status_error = err_msg;
        }
        UiAction::None
    }

    pub fn move_selection(&mut self, delta: isize) {
        if self.rows.is_empty() {
            self.selected_row = 0;
            return;
        }
        let max_idx = self.rows.len() - 1;
        let next = (self.selected_row as isize + delta).clamp(0, max_idx as isize) as usize;
        self.selected_row = next;
        self.has_user_selection = true;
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
