use crate::config::ColorTokenTarget;
use std::time::Instant;

pub const MAIN_MENU_SPRING_MS: f32 = 190.0;
pub const SUB_FADE_IN_MS: f32 = 140.0;
pub const SUB_FADE_OUT_MS: f32 = 100.0;
pub const SAFE_TRIANGLE_TIMEOUT_MS: u64 = 420;
pub const MODE_EXPAND_TAU_MS: f32 = 48.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsCategory {
    Themes,
    Language,
    Shortcuts,
    More,
}

impl SettingsCategory {
    pub const ALL: [SettingsCategory; 4] = [
        SettingsCategory::Themes,
        SettingsCategory::Language,
        SettingsCategory::Shortcuts,
        SettingsCategory::More,
    ];
}

/// Evaluates the damped spring pop-up frame (`scale`, `alpha`) for the primary settings category menu,
/// matching the feel of the FloatingBar's `SpringPop` entrance.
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

/// Signed area test for whether point `p` lies inside triangle `(a, b, c)` (with generous padding
/// on the submenu vertical edge so diagonal movement never accidentally drops the submenu).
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
    /// Builds a generous safe aim triangle from cursor anchor `(ax, ay)` (shifted slightly back
    /// from the submenu edge so slight pointer jitter stays inside the cone) to the facing
    /// vertical edge of the submenu rectangle.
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
        Some(format!(
            "#{r}{r}{g}{g}{b}{b}"
        )
        .to_ascii_uppercase())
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
    pub picker_open: bool,
    pub picker_alpha: f32,
    pub picker_target_alpha: f32,
    pub picker_target: ColorTokenTarget,
    pub editing_hex: Option<ColorTokenTarget>,
    pub hex_buf: String,
    pub saving_theme: bool,
    pub theme_name_buf: String,
    pub safe_triangle: Option<SafeTriangle>,
    pub pending_category: Option<SettingsCategory>,
    pub last_main_cursor: Option<(f32, f32)>,
    /// Expanding-label animation weights `[Dark, Light, System]` in `0.0..=1.0`.
    pub mode_weights: [f32; 3],
    pub mode_target_idx: usize,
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
            picker_open: false,
            picker_alpha: 0.0,
            picker_target_alpha: 0.0,
            picker_target: ColorTokenTarget::Accent,
            editing_hex: None,
            hex_buf: String::new(),
            saving_theme: false,
            theme_name_buf: String::new(),
            safe_triangle: None,
            pending_category: None,
            last_main_cursor: None,
            mode_weights: [1.0, 0.0, 0.0],
            mode_target_idx: 0,
        }
    }
}

impl SettingsCascadeState {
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
        self.saving_theme = false;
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
        self.saving_theme = false;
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
        self.saving_theme = false;
        self.safe_triangle = None;
        self.pending_category = None;
        self.last_main_cursor = None;
    }

    pub fn close_level2_immediate(&mut self) {
        self.presets_open = false;
        self.presets_alpha = 0.0;
        self.presets_target_alpha = 0.0;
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
            self.saving_theme = false;
        }
        self.active_category = Some(cat);
        if changed || restart_fade || self.sub_target_alpha < 0.99 {
            self.sub_alpha = if changed { 0.0 } else { self.sub_alpha };
            self.sub_target_alpha = 1.0;
        }
    }

    pub fn toggle_presets(&mut self) {
        if self.presets_open && self.presets_target_alpha > 0.5 {
            self.presets_target_alpha = 0.0;
        } else {
            self.picker_target_alpha = 0.0;
            self.presets_open = true;
            self.presets_alpha = self.presets_alpha.min(0.1);
            self.presets_target_alpha = 1.0;
        }
    }

    pub fn toggle_picker(&mut self, target: ColorTokenTarget) {
        if self.picker_open && self.picker_target_alpha > 0.5 && self.picker_target == target {
            self.picker_target_alpha = 0.0;
        } else {
            self.presets_target_alpha = 0.0;
            self.picker_target = target;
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

        active
    }
}
