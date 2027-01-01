use crate::config::{derive_theme_tokens, hex_to_hsv, AppConfig, ColorTokenTarget, ThemePreset};
use crate::themes::ThemeEntry;
use std::time::Instant;

pub const MAIN_MENU_SPRING_MS: f32 = 190.0;
pub const SUB_FADE_IN_MS: f32 = 140.0;
pub const SUB_FADE_OUT_MS: f32 = 100.0;
pub const SAFE_TRIANGLE_TIMEOUT_MS: u64 = 420;
pub const MODE_EXPAND_TAU_MS: f32 = 48.0;
pub const SAVE_HOVER_TAU_MS: f32 = 45.0;
pub const HOLD_DELETE_MS: f32 = 1600.0;
pub const DELETE_FADE_MS: f32 = 240.0;
pub const ENTER_DELETE_ARM_MS: u64 = 220;
pub const PICKER_DRAG_COOLDOWN_MS: u64 = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrashHoldSource {
    Mouse,
    EnterKey,
}

#[derive(Clone, Debug)]
pub struct TrashHoldState {
    pub idx: usize,
    pub name: String,
    pub started_at: Instant,
    pub source: TrashHoldSource,
}

#[derive(Clone, Debug)]
pub struct DeletingTheme {
    pub name: String,
    pub elapsed_ms: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsCategory {
    Themes,
    Language,
    Shortcuts,
    Update,
    More,
}

impl SettingsCategory {
    pub fn visible_categories(update_available: bool) -> &'static [SettingsCategory] {
        if update_available {
            &[
                SettingsCategory::Themes,
                SettingsCategory::Language,
                SettingsCategory::Shortcuts,
                SettingsCategory::Update,
                SettingsCategory::More,
            ]
        } else {
            &[
                SettingsCategory::Themes,
                SettingsCategory::Language,
                SettingsCategory::Shortcuts,
                SettingsCategory::More,
            ]
        }
    }
}

/// Maps `ColorTokenTarget` to index `[0=Accent, 1=Foreground, 2=Background]`.
pub const fn color_target_idx(tgt: ColorTokenTarget) -> usize {
    match tgt {
        ColorTokenTarget::Accent => 0,
        ColorTokenTarget::Foreground => 1,
        ColorTokenTarget::Background => 2,
    }
}

/// In-memory snapshot captured before live-previewing presets (hover / arrow keys)
/// so cancelling restores the user's exact prior palette with zero disk writes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeSnapshot {
    pub theme_preset: ThemePreset,
    pub custom_bg: String,
    pub custom_fg: String,
    pub custom_accent: String,
    pub active_custom_theme: Option<String>,
    pub active_catalog_theme: Option<String>,
}

impl ThemeSnapshot {
    pub fn capture(cfg: &AppConfig) -> Self {
        Self {
            theme_preset: cfg.theme_preset,
            custom_bg: cfg.custom_bg.clone(),
            custom_fg: cfg.custom_fg.clone(),
            custom_accent: cfg.custom_accent.clone(),
            active_custom_theme: cfg.active_custom_theme.clone(),
            active_catalog_theme: cfg.active_catalog_theme.clone(),
        }
    }

    pub fn restore_into(&self, cfg: &mut AppConfig) {
        cfg.theme_preset = self.theme_preset;
        cfg.custom_bg = self.custom_bg.clone();
        cfg.custom_fg = self.custom_fg.clone();
        cfg.custom_accent = self.custom_accent.clone();
        cfg.active_custom_theme = self.active_custom_theme.clone();
        cfg.active_catalog_theme = self.active_catalog_theme.clone();
        cfg.theme_tokens =
            derive_theme_tokens(&cfg.custom_bg, &cfg.custom_fg, &cfg.custom_accent);
    }
}

/// Returns `true` when the active palette differs from ALL existing built-in, imported,
/// and user-saved themes (preventing saving identical duplicates).
pub fn has_unsaved_theme_changes(cfg: &AppConfig, catalog: &[ThemeEntry]) -> bool {
    let matches_palette = |bg: &str, fg: &str, acc: &str| {
        cfg.custom_bg.eq_ignore_ascii_case(bg)
            && cfg.custom_fg.eq_ignore_ascii_case(fg)
            && cfg.custom_accent.eq_ignore_ascii_case(acc)
    };
    if catalog
        .iter()
        .any(|t| matches_palette(&t.bg, &t.fg, &t.accent))
    {
        return false;
    }
    if cfg
        .custom_themes
        .iter()
        .any(|t| matches_palette(&t.bg, &t.fg, &t.accent))
    {
        return false;
    }
    true
}

/// Evaluates the damped spring pop-up frame (`scale`, `alpha`) for the primary settings category menu.
pub fn eval_main_menu_spring(progress: f32) -> (f32, f32) {
    let t = progress.clamp(0.0, 1.0);
    if t >= 1.0 {
        return (1.0, 1.0);
    }
    let raw = |x: f32| 1.0 - (-4.5 * x).exp() * (7.0 * x).cos();
    let norm = raw(1.0).max(0.001);
    let spring = raw(t) / norm;
    let scale = 0.92 + 0.08 * spring;
    let alpha = (t / 0.5).clamp(0.0, 1.0);
    (scale, alpha)
}

/// Smooth ease-out fade alpha for level-1/level-2 dropdown panels.
pub fn step_fade(alpha: f32, target: f32, dt_ms: f32) -> f32 {
    if (alpha - target).abs() < 0.002 {
        return target;
    }
    let dur = if target > alpha {
        SUB_FADE_IN_MS
    } else {
        SUB_FADE_OUT_MS
    };
    let step = (dt_ms / dur.max(1.0)).clamp(0.0, 1.0);
    if target > alpha {
        (alpha + step).min(target)
    } else {
        (alpha - step).max(target)
    }
}

/// Signed area test for whether point `p` lies inside triangle `(a, b, c)`.
pub fn point_in_triangle(
    p: (f32, f32),
    a: (f32, f32),
    b: (f32, f32),
    c: (f32, f32),
) -> bool {
    let sign = |p1: (f32, f32), p2: (f32, f32), p3: (f32, f32)| -> f32 {
        (p1.0 - p3.0) * (p2.1 - p3.1) - (p2.0 - p3.0) * (p1.1 - p3.1)
    };
    let d1 = sign(p, a, b);
    let d2 = sign(p, b, c);
    let d3 = sign(p, c, a);
    let has_neg = (d1 < 0.0) || (d2 < 0.0) || (d3 < 0.0);
    let has_pos = (d1 > 0.0) || (d2 > 0.0) || (d3 > 0.0);
    !(has_neg && has_pos)
}

#[derive(Clone, Copy, Debug)]
pub struct SafeTriangle {
    pub ax: f32,
    pub ay: f32,
    pub bx: f32,
    pub by: f32,
    pub cx: f32,
    pub cy: f32,
    pub created_at: Instant,
}

impl SafeTriangle {
    pub fn toward_submenu(
        ax: f32,
        ay: f32,
        sub_left: f32,
        sub_top: f32,
        sub_right: f32,
        sub_bottom: f32,
        opened_right: bool,
    ) -> Self {
        let (apex_x, edge_x) = if opened_right {
            (ax - 6.0, sub_left + 4.0)
        } else {
            (ax + 6.0, sub_right - 4.0)
        };
        Self {
            ax: apex_x,
            ay,
            bx: edge_x,
            by: sub_top - 24.0,
            cx: edge_x,
            cy: sub_bottom + 24.0,
            created_at: Instant::now(),
        }
    }

    pub fn contains_active(&self, px: f32, py: f32, now: Instant) -> bool {
        if now.saturating_duration_since(self.created_at).as_millis() as u64
            > SAFE_TRIANGLE_TIMEOUT_MS
        {
            return false;
        }
        point_in_triangle(
            (px, py),
            (self.ax, self.ay),
            (self.bx, self.by),
            (self.cx, self.cy),
        )
    }
}

/// Validates and normalizes user-typed `#RRGGBB` / `RRGGBB` / `#RGB` hex colors.
pub fn parse_user_hex(input: &str) -> Option<String> {
    let s = input.trim().trim_start_matches('#');
    if !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    if s.len() == 6 {
        Some(format!("#{}", s.to_ascii_uppercase()))
    } else if s.len() == 3 {
        let bytes = s.as_bytes();
        let (r, g, b) = (bytes[0] as char, bytes[1] as char, bytes[2] as char);
        Some(format!("#{r}{r}{g}{g}{b}{b}").to_ascii_uppercase())
    } else {
        None
    }
}

#[derive(Clone, Debug)]
pub struct SettingsCascadeState {
    pub main_open: bool,
    pub main_anim_elapsed_ms: f32,
    pub main_closing: bool,
    pub active_category: Option<SettingsCategory>,
    pub sub_alpha: f32,
    pub sub_target_alpha: f32,
    pub sub_opened_right: bool,
    pub presets_open: bool,
    pub presets_alpha: f32,
    pub presets_target_alpha: f32,
    pub presets_scroll: usize,
    pub presets_highlight: Option<usize>,
    pub presets_snapshot: Option<ThemeSnapshot>,
    /// Polarity locked while the `Presets` dropdown is open so borderline themes never swap the list.
    pub presets_polarity_dark: Option<bool>,
    /// Last real screen cursor `(x, y)` inside `Presets` so synthetic `WM_MOUSEMOVE` events never hijack keyboard navigation.
    pub last_presets_cursor_px: Option<(i32, i32)>,
    pub picker_open: bool,
    pub picker_alpha: f32,
    pub picker_target_alpha: f32,
    pub picker_target: ColorTokenTarget,
    /// Persistent HSV state per channel `[Accent, Foreground, Background]` so dragging to pure
    /// white (`s = 0`) or pure black (`v = 0`) never snaps the hue bar back to red (`0°`).
    pub picker_hsv: [(f32, f32, f32); 3],
    pub picker_drag_cooldown_until: Option<Instant>,
    pub editing_hex: Option<ColorTokenTarget>,
    pub hex_buf: String,
    pub hex_select_all: bool,
    pub saving_theme: bool,
    pub theme_name_buf: String,
    /// Animated opacity fraction `0.0..=1.0` for the `Guardar tema` button hover (`0.30 -> 0.70`).
    pub save_hover_frac: f32,
    pub save_hovered: bool,
    /// Hold-to-delete progress state for custom theme trash icon (mouse hold or long-press Enter).
    pub trash_hold: Option<TrashHoldState>,
    /// Short Enter press waiting to either commit (tap) or arm hold-to-delete (long press).
    pub enter_hold_pending: Option<(usize, String, Instant)>,
    /// Active fade-out animation before removing a deleted custom theme from disk & list.
    pub deleting_theme: Option<DeletingTheme>,
    pub safe_triangle: Option<SafeTriangle>,
    pub pending_category: Option<SettingsCategory>,
    pub last_main_cursor: Option<(f32, f32)>,
    /// Expanding-label animation weights `[Dark, Light, System]` in `0.0..=1.0`.
    pub mode_weights: [f32; 3],
    pub mode_target_idx: usize,
    /// Controls dynamic insertion of the `Update ●` row between `Atajos` and `Más`.
    pub update_available: bool,
    pub shortcut_error: Option<(String, Instant)>,
}

impl Default for SettingsCascadeState {
    fn default() -> Self {
        Self {
            main_open: false,
            main_anim_elapsed_ms: 0.0,
            main_closing: false,
            active_category: None,
            sub_alpha: 0.0,
            sub_target_alpha: 0.0,
            sub_opened_right: true,
            presets_open: false,
            presets_alpha: 0.0,
            presets_target_alpha: 0.0,
            presets_scroll: 0,
            presets_highlight: None,
            presets_snapshot: None,
            presets_polarity_dark: None,
            last_presets_cursor_px: None,
            picker_open: false,
            picker_alpha: 0.0,
            picker_target_alpha: 0.0,
            picker_target: ColorTokenTarget::Accent,
            picker_hsv: [(217.0, 0.76, 0.96), (240.0, 0.01, 0.96), (240.0, 0.11, 0.11)],
            picker_drag_cooldown_until: None,
            editing_hex: None,
            hex_buf: String::new(),
            hex_select_all: false,
            saving_theme: false,
            theme_name_buf: String::new(),
            save_hover_frac: 0.0,
            save_hovered: false,
            trash_hold: None,
            enter_hold_pending: None,
            deleting_theme: None,
            safe_triangle: None,
            pending_category: None,
            last_main_cursor: None,
            mode_weights: [1.0, 0.0, 0.0],
            mode_target_idx: 0,
            update_available: false,
            shortcut_error: None,
        }
    }
}

impl SettingsCascadeState {
    /// Returns `true` when any level-2 dropdown or inline editor is active, locking
    /// hover-based switching on the primary category menu so accidental crossings never close it.
    pub fn hover_locked_by_level2(&self) -> bool {
        (self.presets_open && self.presets_target_alpha > 0.5)
            || (self.picker_open && self.picker_target_alpha > 0.5)
            || self.editing_hex.is_some()
            || self.saving_theme
            || self
                .picker_drag_cooldown_until
                .is_some_and(|until| Instant::now() < until)
    }

    pub fn sync_picker_hsv_from_config(&mut self, cfg: &AppConfig) {
        self.picker_hsv[0] = hex_to_hsv(&cfg.custom_accent);
        self.picker_hsv[1] = hex_to_hsv(&cfg.custom_fg);
        self.picker_hsv[2] = hex_to_hsv(&cfg.custom_bg);
    }

    pub fn sync_single_picker_hsv(&mut self, tgt: ColorTokenTarget, hex: &str) {
        let idx = color_target_idx(tgt);
        let (h, s, v) = hex_to_hsv(hex);
        let keep_h = if s < 0.005 || v < 0.005 {
            self.picker_hsv[idx].0
        } else {
            h
        };
        self.picker_hsv[idx] = (keep_h, s, v);
    }

    pub fn trash_hold_progress(&self, idx: usize, now: Instant) -> f32 {
        match &self.trash_hold {
            Some(hold) if hold.idx == idx => {
                (now.saturating_duration_since(hold.started_at).as_secs_f32() * 1000.0
                    / HOLD_DELETE_MS)
                    .clamp(0.0, 1.0)
            }
            _ => 0.0,
        }
    }

    /// Returns row opacity `0.0..=1.0` while a custom theme is fading out after hold-to-delete.
    pub fn deleting_row_alpha(&self, name: &str) -> f32 {
        match &self.deleting_theme {
            Some(d) if d.name.eq_ignore_ascii_case(name) => {
                let t = (d.elapsed_ms / DELETE_FADE_MS).clamp(0.0, 1.0);
                // Smooth ease-out fade
                (1.0 - t) * (1.0 - t)
            }
            _ => 1.0,
        }
    }

    pub fn is_theme_deleting(&self, name: &str) -> bool {
        self.deleting_theme
            .as_ref()
            .is_some_and(|d| d.name.eq_ignore_ascii_case(name))
    }

    /// Returns the name of a custom theme whose fade-out animation just finished.
    pub fn take_finished_delete(&mut self) -> Option<String> {
        if self
            .deleting_theme
            .as_ref()
            .is_some_and(|d| d.elapsed_ms >= DELETE_FADE_MS)
        {
            self.deleting_theme.take().map(|d| d.name)
        } else {
            None
        }
    }

    pub fn snap_mode_index(&mut self, idx: usize) {
        let clamped = idx.min(2);
        self.mode_target_idx = clamped;
        self.mode_weights = [
            if clamped == 0 { 1.0 } else { 0.0 },
            if clamped == 1 { 1.0 } else { 0.0 },
            if clamped == 2 { 1.0 } else { 0.0 },
        ];
    }

    pub fn set_mode_target(&mut self, idx: usize) {
        self.mode_target_idx = idx.min(2);
    }

    pub fn open_main(&mut self) {
        self.main_open = true;
        self.main_closing = false;
        self.main_anim_elapsed_ms = 0.0;
        self.active_category = None;
        self.sub_alpha = 0.0;
        self.sub_target_alpha = 0.0;
        self.close_level2_immediate();
        self.editing_hex = None;
        self.hex_select_all = false;
        self.saving_theme = false;
        self.save_hovered = false;
        self.save_hover_frac = 0.0;
        self.trash_hold = None;
        self.enter_hold_pending = None;
        self.safe_triangle = None;
        self.pending_category = None;
        self.last_main_cursor = None;
    }

    pub fn close_all(&mut self) {
        self.main_closing = true;
        self.sub_target_alpha = 0.0;
        self.presets_target_alpha = 0.0;
        self.picker_target_alpha = 0.0;
        self.editing_hex = None;
        self.hex_select_all = false;
        self.saving_theme = false;
        self.trash_hold = None;
        self.enter_hold_pending = None;
        self.safe_triangle = None;
        self.pending_category = None;
        self.last_main_cursor = None;
    }

    pub fn close_all_immediate(&mut self) {
        self.main_open = false;
        self.main_closing = false;
        self.main_anim_elapsed_ms = 0.0;
        self.active_category = None;
        self.sub_alpha = 0.0;
        self.sub_target_alpha = 0.0;
        self.close_level2_immediate();
        self.editing_hex = None;
        self.hex_select_all = false;
        self.saving_theme = false;
        self.save_hovered = false;
        self.save_hover_frac = 0.0;
        self.trash_hold = None;
        self.enter_hold_pending = None;
        self.safe_triangle = None;
        self.pending_category = None;
        self.last_main_cursor = None;
    }

    pub fn close_level2_immediate(&mut self) {
        self.presets_open = false;
        self.presets_alpha = 0.0;
        self.presets_target_alpha = 0.0;
        self.presets_highlight = None;
        self.presets_snapshot = None;
        self.presets_polarity_dark = None;
        self.last_presets_cursor_px = None;
        self.trash_hold = None;
        self.enter_hold_pending = None;
        self.picker_open = false;
        self.picker_alpha = 0.0;
        self.picker_target_alpha = 0.0;
    }

    pub fn select_category(&mut self, cat: SettingsCategory, restart_fade: bool) {
        let changed = self.active_category != Some(cat);
        if changed {
            self.presets_target_alpha = 0.0;
            self.picker_target_alpha = 0.0;
            self.editing_hex = None;
            self.hex_select_all = false;
            self.saving_theme = false;
            self.trash_hold = None;
            self.enter_hold_pending = None;
        }
        self.active_category = Some(cat);
        if changed || restart_fade || self.sub_target_alpha < 0.99 {
            self.sub_alpha = if changed { 0.0 } else { self.sub_alpha };
            self.sub_target_alpha = 1.0;
        }
    }

    pub fn toggle_presets(&mut self, cfg: &AppConfig) -> Option<ThemeSnapshot> {
        if self.presets_open && self.presets_target_alpha > 0.5 {
            self.presets_target_alpha = 0.0;
            self.trash_hold = None;
            self.enter_hold_pending = None;
            self.presets_highlight = None;
            self.presets_polarity_dark = None;
            self.last_presets_cursor_px = None;
            self.presets_snapshot.take()
        } else {
            self.picker_target_alpha = 0.0;
            self.presets_open = true;
            self.presets_alpha = self.presets_alpha.min(0.1);
            self.presets_target_alpha = 1.0;
            self.presets_snapshot = Some(ThemeSnapshot::capture(cfg));
            self.presets_polarity_dark = Some(cfg.is_dark());
            self.last_presets_cursor_px = None;
            self.presets_highlight = None;
            self.trash_hold = None;
            self.enter_hold_pending = None;
            None
        }
    }

    pub fn commit_presets_selection(&mut self) {
        self.presets_snapshot = None;
        self.presets_target_alpha = 0.0;
        self.presets_highlight = None;
        self.presets_polarity_dark = None;
        self.last_presets_cursor_px = None;
        self.trash_hold = None;
        self.enter_hold_pending = None;
    }

    pub fn cancel_presets_preview(&mut self, cfg: &mut AppConfig) -> bool {
        self.presets_target_alpha = 0.0;
        self.presets_highlight = None;
        self.presets_polarity_dark = None;
        self.last_presets_cursor_px = None;
        self.trash_hold = None;
        self.enter_hold_pending = None;
        if let Some(snap) = self.presets_snapshot.take() {
            snap.restore_into(cfg);
            self.sync_picker_hsv_from_config(cfg);
            true
        } else {
            false
        }
    }

    pub fn toggle_picker(&mut self, target: ColorTokenTarget, cfg: &AppConfig) {
        if self.picker_open && self.picker_target_alpha > 0.5 && self.picker_target == target {
            self.picker_target_alpha = 0.0;
        } else {
            self.presets_target_alpha = 0.0;
            self.picker_target = target;
            self.sync_single_picker_hsv(target, cfg.get_custom_color(target));
            self.picker_open = true;
            self.picker_alpha = self.picker_alpha.min(0.1);
            self.picker_target_alpha = 1.0;
        }
    }

    pub fn main_frame(&self) -> (f32, f32) {
        if !self.main_open {
            return (1.0, 0.0);
        }
        if self.main_closing {
            let t = (1.0 - self.main_anim_elapsed_ms / SUB_FADE_OUT_MS).clamp(0.0, 1.0);
            return (0.96 + 0.04 * t, t);
        }
        eval_main_menu_spring(self.main_anim_elapsed_ms / MAIN_MENU_SPRING_MS)
    }

    /// Advances all cascade animations by `dt_ms`. Returns `true` while any animation is active.
    pub fn tick(&mut self, dt_ms: f32) -> bool {
        let mut active = false;

        if self.main_open {
            if self.main_closing {
                self.main_anim_elapsed_ms += dt_ms;
                if self.main_anim_elapsed_ms >= SUB_FADE_OUT_MS {
                    self.close_all_immediate();
                    return false;
                }
                active = true;
            } else if self.main_anim_elapsed_ms < MAIN_MENU_SPRING_MS {
                self.main_anim_elapsed_ms =
                    (self.main_anim_elapsed_ms + dt_ms).min(MAIN_MENU_SPRING_MS);
                active = true;
            }
        }

        if self.active_category.is_some() {
            let next = step_fade(self.sub_alpha, self.sub_target_alpha, dt_ms);
            if (next - self.sub_alpha).abs() > 0.0005 {
                self.sub_alpha = next;
                active = true;
            }
            if self.sub_target_alpha == 0.0 && self.sub_alpha <= 0.002 {
                self.active_category = None;
                self.sub_alpha = 0.0;
            }
        }

        if self.presets_open {
            let next = step_fade(self.presets_alpha, self.presets_target_alpha, dt_ms);
            if (next - self.presets_alpha).abs() > 0.0005 {
                self.presets_alpha = next;
                active = true;
            }
            if self.presets_target_alpha == 0.0 && self.presets_alpha <= 0.002 {
                self.presets_open = false;
                self.presets_alpha = 0.0;
            }
        }

        if self.picker_open {
            let next = step_fade(self.picker_alpha, self.picker_target_alpha, dt_ms);
            if (next - self.picker_alpha).abs() > 0.0005 {
                self.picker_alpha = next;
                active = true;
            }
            if self.picker_target_alpha == 0.0 && self.picker_alpha <= 0.002 {
                self.picker_open = false;
                self.picker_alpha = 0.0;
            }
        }

        // Expanding-label exponential easing (frame-rate independent at 60–240 Hz).
        let k = (1.0 - (-dt_ms / MODE_EXPAND_TAU_MS).exp()).clamp(0.05, 1.0);
        for i in 0..3 {
            let tgt = if i == self.mode_target_idx { 1.0 } else { 0.0 };
            let cur = self.mode_weights[i];
            if (cur - tgt).abs() > 0.003 {
                self.mode_weights[i] = cur + (tgt - cur) * k;
                active = true;
            } else {
                self.mode_weights[i] = tgt;
            }
        }

        // Smooth hover transition on `Guardar tema` button (30% <-> 70% accent opacity).
        let sk = (1.0 - (-dt_ms / SAVE_HOVER_TAU_MS).exp()).clamp(0.05, 1.0);
        let stgt = if self.save_hovered { 1.0 } else { 0.0 };
        if (self.save_hover_frac - stgt).abs() > 0.005 {
            self.save_hover_frac += (stgt - self.save_hover_frac) * sk;
            active = true;
        } else {
            self.save_hover_frac = stgt;
        }

        if self.trash_hold.is_some() || self.enter_hold_pending.is_some() {
            active = true;
        }

        if let Some(del) = self.deleting_theme.as_mut() {
            del.elapsed_ms = (del.elapsed_ms + dt_ms).min(DELETE_FADE_MS);
            active = true;
        }

        if let Some((_, until)) = self.shortcut_error {
            if Instant::now() >= until {
                self.shortcut_error = None;
                active = true;
            }
        }

        active
    }
}
