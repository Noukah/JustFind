use file_index_core::ipc::SortColumn;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
    System,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomTheme {
    pub name: String,
    pub bg: String,
    pub fg: String,
    pub accent: String,
}

/// Remembers the user's last active theme/palette independently for dark & light modes
/// so switching `Dark <-> Light <-> System` never resets customized colors.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedThemeRef {
    pub name: Option<String>,
    pub bg: String,
    pub fg: String,
    pub accent: String,
    pub is_custom: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemePreset {
    /// Industry-standard neutral dark (`#18181B` / `#F4F4F5` / `#3B82F6`).
    #[default]
    DarkUnified,
    Obsidian,
    Midnight,
    Forest,
    /// Industry-standard clean light (`#FFFFFF` / `#18181B` / `#2563EB`).
    LightUnified,
    NordLight,
    WarmSand,
    Custom,
}

impl ThemePreset {
    pub fn palette_rgb(self) -> (&'static str, &'static str, &'static str) {
        match self {
            ThemePreset::DarkUnified | ThemePreset::Custom => ("#18181B", "#F4F4F5", "#3B82F6"),
            ThemePreset::Obsidian => ("#0F0F12", "#FAFAFA", "#6366F1"),
            ThemePreset::Midnight => ("#0F172A", "#F1F5F9", "#38BDF8"),
            ThemePreset::Forest => ("#111A16", "#ECFDF5", "#10B981"),
            ThemePreset::LightUnified => ("#FFFFFF", "#18181B", "#2563EB"),
            ThemePreset::NordLight => ("#F8FAFC", "#0F172A", "#0284C7"),
            ThemePreset::WarmSand => ("#FAF8F5", "#292524", "#D97706"),
        }
    }

    pub fn is_dark(self) -> bool {
        let (bg, _, _) = self.palette_rgb();
        is_hex_dark(bg)
    }

    pub fn label_es(self) -> &'static str {
        match self {
            ThemePreset::DarkUnified => "Oscuro",
            ThemePreset::Obsidian => "Obsidiana",
            ThemePreset::Midnight => "Midnight",
            ThemePreset::Forest => "Bosque",
            ThemePreset::LightUnified => "Claro",
            ThemePreset::NordLight => "Nord",
            ThemePreset::WarmSand => "Arena",
            ThemePreset::Custom => "Personalizado",
        }
    }

    pub fn label_en(self) -> &'static str {
        match self {
            ThemePreset::DarkUnified => "Dark",
            ThemePreset::Obsidian => "Obsidian",
            ThemePreset::Midnight => "Midnight",
            ThemePreset::Forest => "Forest",
            ThemePreset::LightUnified => "Light",
            ThemePreset::NordLight => "Nord",
            ThemePreset::WarmSand => "Sand",
            ThemePreset::Custom => "Custom",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ColorTokenTarget {
    Background,
    Foreground,
    Accent,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeTokens {
    pub bg_window: String,
    pub bg_search_bar: String,
    pub text_search_bar: String,
    pub text_placeholder: String,
    pub menu_text: String,
    pub bg_header: String,
    pub bg_info_bar: String,
    pub bg_row_selected: String,
    pub bg_row_hover: String,
    pub divider: String,
    pub accent: String,
    pub text_primary: String,
    pub text_secondary: String,
    pub icon_tint: String,
}

impl Default for ThemeTokens {
    fn default() -> Self {
        Self::dark_unified()
    }
}

impl ThemeTokens {
    pub fn dark_unified() -> Self {
        derive_theme_tokens("#18181B", "#F4F4F5", "#3B82F6")
    }

    pub fn light_unified() -> Self {
        derive_theme_tokens("#FFFFFF", "#18181B", "#2563EB")
    }

    pub fn for_preset(preset: ThemePreset) -> Self {
        let (bg, fg, acc) = preset.palette_rgb();
        derive_theme_tokens(bg, fg, acc)
    }

    pub fn is_dark(&self) -> bool {
        is_hex_dark(&self.bg_window)
    }
}

/// Derives all surface, divider, hover, selection, and text tokens cleanly from
/// the 3 master colors (`background`, `foreground`, `accent`).
pub fn derive_theme_tokens(bg_hex: &str, fg_hex: &str, acc_hex: &str) -> ThemeTokens {
    let (br, bg, bb, _) = parse_hex_rgba(bg_hex);
    let (fr, fg, fb, _) = parse_hex_rgba(fg_hex);
    let (ar, ag, ab, _) = parse_hex_rgba(acc_hex);
    let dark = luminance(br, bg, bb) < 0.5;

    let mix = |t: f32| -> String {
        format_rgb_hex(
            br + (fr - br) * t,
            bg + (fg - bg) * t,
            bb + (fb - bb) * t,
        )
    };
    let with_alpha = |r: f32, g: f32, b: f32, a: f32| -> String {
        format_rgba_hex(r, g, b, a)
    };

    ThemeTokens {
        bg_window: format_rgb_hex(br, bg, bb),
        bg_header: mix(if dark { 0.055 } else { 0.035 }),
        bg_search_bar: mix(if dark { 0.085 } else { 0.055 }),
        bg_info_bar: mix(if dark { 0.065 } else { 0.045 }),
        text_search_bar: format_rgb_hex(fr, fg, fb),
        text_primary: format_rgb_hex(fr, fg, fb),
        text_secondary: mix(if dark { 0.64 } else { 0.60 }),
        text_placeholder: mix(if dark { 0.45 } else { 0.44 }),
        menu_text: mix(if dark { 0.62 } else { 0.58 }),
        bg_row_hover: with_alpha(fr, fg, fb, if dark { 0.06 } else { 0.045 }),
        bg_row_selected: with_alpha(ar, ag, ab, if dark { 0.18 } else { 0.14 }),
        divider: with_alpha(fr, fg, fb, if dark { 0.13 } else { 0.12 }),
        accent: format_rgb_hex(ar, ag, ab),
        icon_tint: format_rgb_hex(fr, fg, fb),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TableColumn {
    Name,
    Location,
    Type,
    Size,
    Modified,
}

impl TableColumn {
    pub fn default_order() -> Vec<TableColumn> {
        vec![
            TableColumn::Name,
            TableColumn::Location,
            TableColumn::Type,
            TableColumn::Size,
            TableColumn::Modified,
        ]
    }

    pub fn min_width(self) -> f32 {
        match self {
            TableColumn::Name => 110.0,
            TableColumn::Location => 100.0,
            TableColumn::Type => 50.0,
            TableColumn::Size => 62.0,
            TableColumn::Modified => 88.0,
        }
    }

    /// Single canonical mapping from every table column to its IPC `SortColumn`.
    /// Adding a new `TableColumn` variant forces a compile-time decision here.
    pub const fn sort_column(self) -> SortColumn {
        match self {
            TableColumn::Name => SortColumn::Name,
            TableColumn::Location => SortColumn::Location,
            TableColumn::Type => SortColumn::Type,
            TableColumn::Size => SortColumn::Size,
            TableColumn::Modified => SortColumn::Modified,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TableColumnWidths {
    /// Fixed column widths in DIPs (stay constant when resizing the window, like Everything).
    pub name: u32,
    pub location: u32,
    pub file_type: u32,
    pub size: u32,
    pub modified: u32,
}

impl Default for TableColumnWidths {
    fn default() -> Self {
        Self {
            name: 350,
            location: 350,
            file_type: 75,
            size: 100,
            modified: 190,
        }
    }
}

impl TableColumnWidths {
    pub fn get(&self, col: TableColumn) -> u32 {
        match col {
            TableColumn::Name => self.name.max(50),
            TableColumn::Location => self.location.max(50),
            TableColumn::Type => self.file_type.max(30),
            TableColumn::Size => self.size.max(40),
            TableColumn::Modified => self.modified.max(50),
        }
    }

    pub fn set(&mut self, col: TableColumn, weight: u32) {
        let v = weight.max(30);
        match col {
            TableColumn::Name => self.name = v,
            TableColumn::Location => self.location = v,
            TableColumn::Type => self.file_type = v,
            TableColumn::Size => self.size = v,
            TableColumn::Modified => self.modified = v,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct InfoBarTags {
    pub file_type: bool,
    pub size: bool,
    pub location: bool,
    pub modified: bool,
    pub created: bool,
    pub attrs: bool,
    pub drive: bool,
}

impl Default for InfoBarTags {
    fn default() -> Self {
        Self {
            file_type: true,
            size: true,
            location: true,
            modified: true,
            created: false,
            attrs: false,
            drive: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeyConfig {
    pub alt: bool,
    pub ctrl: bool,
    pub shift: bool,
    pub key: String,
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            alt: true,
            ctrl: false,
            shift: false,
            key: "Space".into(),
        }
    }
}

impl HotkeyConfig {
    pub fn default_open_main() -> Self {
        Self {
            alt: false,
            ctrl: true,
            shift: true,
            key: "Enter".into(),
        }
    }

    pub fn default_preview() -> Self {
        Self {
            alt: false,
            ctrl: true,
            shift: false,
            key: "Space".into(),
        }
    }

    pub fn display_label(&self) -> String {
        let mut parts = Vec::new();
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.alt {
            parts.push("Alt");
        }
        if self.shift {
            parts.push("Shift");
        }
        parts.push(self.key.as_str());
        parts.join("+")
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LanguagePref {
    #[default]
    Auto,
    Es,
    En,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MainWindowGeometry {
    /// Client width in DIPs (`None` uses default `MAIN_W`).
    pub width_dip: Option<u32>,
    /// Client height in DIPs (`None` uses default `MAIN_H`).
    pub height_dip: Option<u32>,
    /// Outer window top-left X in virtual screen pixels.
    pub x: Option<i32>,
    /// Outer window top-left Y in virtual screen pixels.
    pub y: Option<i32>,
    pub maximized: bool,
}

fn default_true() -> bool {
    true
}

fn default_app_prefix() -> String {
    ">".to_string()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    #[serde(default)]
    pub theme_mode: ThemeMode,
    pub theme_preset: ThemePreset,
    pub theme_tokens: ThemeTokens,
    pub custom_bg: String,
    pub custom_fg: String,
    pub custom_accent: String,
    #[serde(default)]
    pub custom_themes: Vec<CustomTheme>,
    #[serde(default)]
    pub active_custom_theme: Option<String>,
    #[serde(default)]
    pub active_catalog_theme: Option<String>,
    #[serde(default)]
    pub last_dark_theme: Option<SavedThemeRef>,
    #[serde(default)]
    pub last_light_theme: Option<SavedThemeRef>,
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
    #[serde(default)]
    pub last_update_check_unix: u64,
    pub hotkey: HotkeyConfig,
    #[serde(default = "HotkeyConfig::default_open_main")]
    pub open_main_hotkey: HotkeyConfig,
    #[serde(default = "HotkeyConfig::default_preview")]
    pub preview_hotkey: HotkeyConfig,
    #[serde(default = "default_true")]
    pub preview_follow_selection: bool,
    #[serde(default = "default_app_prefix")]
    pub app_prefix: String,
    pub language: LanguagePref,
    pub start_with_windows: bool,
    #[serde(default)]
    pub close_exits_app: bool,
    pub omit_noisy_paths: bool,
    pub omission_patterns: Vec<String>,
    pub show_col_size: bool,
    pub show_col_type: bool,
    pub column_order: Vec<TableColumn>,
    pub col_widths: TableColumnWidths,
    pub relative_dates: bool,
    pub dim_weak_results: bool,
    pub floating_center_expand: bool,
    pub info_tags: InfoBarTags,
    pub main_window: MainWindowGeometry,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            theme_mode: ThemeMode::Dark,
            theme_preset: ThemePreset::DarkUnified,
            theme_tokens: ThemeTokens::dark_unified(),
            custom_bg: "#18181B".into(),
            custom_fg: "#F4F4F5".into(),
            custom_accent: "#3B82F6".into(),
            custom_themes: Vec::new(),
            active_custom_theme: None,
            active_catalog_theme: None,
            last_dark_theme: None,
            last_light_theme: None,
            auto_check_updates: true,
            last_update_check_unix: 0,
            hotkey: HotkeyConfig::default(),
            open_main_hotkey: HotkeyConfig::default_open_main(),
            preview_hotkey: HotkeyConfig::default_preview(),
            preview_follow_selection: true,
            app_prefix: default_app_prefix(),
            language: LanguagePref::Auto,
            start_with_windows: true,
            close_exits_app: false,
            omit_noisy_paths: false,
            omission_patterns: vec![
                r"\AppData\Local\Temp".into(),
                r"\$Recycle.Bin".into(),
                r"\Windows\Temp".into(),
                r"\Cache\".into(),
                r"\Code Cache\".into(),
                ".tmp".into(),
            ],
            show_col_size: true,
            show_col_type: false,
            column_order: TableColumn::default_order(),
            col_widths: TableColumnWidths::default(),
            relative_dates: true,
            dim_weak_results: true,
            floating_center_expand: false,
            info_tags: InfoBarTags::default(),
            main_window: MainWindowGeometry::default(),
        }
    }
}

impl AppConfig {
    pub fn default_path() -> PathBuf {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("NtfsFileSearch").join("config.toml")
    }

    pub fn load_from(path: &Path) -> Self {
        if let Ok(text) = fs::read_to_string(path) {
            if let Ok(cfg) = toml::from_str::<Self>(&text) {
                return cfg;
            }
        }
        // Automatic fallback to last known valid `.toml.bak` backup if main config is missing/corrupt.
        let bak = path.with_extension("toml.bak");
        if let Ok(text) = fs::read_to_string(&bak) {
            if let Ok(cfg) = toml::from_str::<Self>(&text) {
                return cfg;
            }
        }
        Self::default()
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let content =
            toml::to_string_pretty(self).map_err(|e| std::io::Error::other(e.to_string()))?;
        let tmp = path.with_extension("toml.tmp");
        let bak = path.with_extension("toml.bak");
        fs::write(&tmp, content)?;
        if path.exists() {
            // Preserve the last valid config as `.toml.bak` before replacing the primary file.
            if let Ok(prev) = fs::read_to_string(path) {
                if toml::from_str::<Self>(&prev).is_ok() {
                    let _ = fs::copy(path, &bak);
                }
            }
            let _ = fs::remove_file(path);
        }
        fs::rename(&tmp, path)?;
        Ok(())
    }

    /// Records the current active palette into `last_dark_theme` or `last_light_theme`.
    pub fn remember_current_polarity_theme(&mut self) {
        let is_custom = self.active_custom_theme.is_some();
        let name = self
            .active_custom_theme
            .clone()
            .or_else(|| self.active_catalog_theme.clone());
        let saved = SavedThemeRef {
            name,
            bg: self.custom_bg.clone(),
            fg: self.custom_fg.clone(),
            accent: self.custom_accent.clone(),
            is_custom,
        };
        if self.is_dark() {
            self.last_dark_theme = Some(saved);
        } else {
            self.last_light_theme = Some(saved);
        }
    }

    /// Returns `true` when the active palette matches the built-in default for its polarity.
    pub fn is_default_palette(&self) -> bool {
        let (db, df, da) = if self.is_dark() {
            ThemePreset::DarkUnified.palette_rgb()
        } else {
            ThemePreset::LightUnified.palette_rgb()
        };
        self.custom_bg.eq_ignore_ascii_case(db)
            && self.custom_fg.eq_ignore_ascii_case(df)
            && self.custom_accent.eq_ignore_ascii_case(da)
    }

    pub fn apply_preset(&mut self, preset: ThemePreset) {
        self.theme_preset = preset;
        self.active_custom_theme = None;
        self.active_catalog_theme = None;
        if preset == ThemePreset::Custom {
            self.theme_tokens =
                derive_theme_tokens(&self.custom_bg, &self.custom_fg, &self.custom_accent);
        } else {
            let (bg, fg, acc) = preset.palette_rgb();
            self.custom_bg = bg.to_string();
            self.custom_fg = fg.to_string();
            self.custom_accent = acc.to_string();
            self.theme_tokens = derive_theme_tokens(bg, fg, acc);
            if self.theme_mode != ThemeMode::System {
                self.theme_mode = if self.is_dark() {
                    ThemeMode::Dark
                } else {
                    ThemeMode::Light
                };
            }
        }
        self.remember_current_polarity_theme();
    }

    pub fn apply_theme_mode(&mut self, mode: ThemeMode, system_is_dark: bool) {
        // Save the outgoing polarity palette before switching!
        self.remember_current_polarity_theme();
        self.theme_mode = mode;
        let want_dark = match mode {
            ThemeMode::Dark => true,
            ThemeMode::Light => false,
            ThemeMode::System => system_is_dark,
        };
        if self.is_dark() != want_dark {
            let remembered = if want_dark {
                self.last_dark_theme.clone()
            } else {
                self.last_light_theme.clone()
            };
            if let Some(saved) = remembered {
                self.custom_bg = saved.bg;
                self.custom_fg = saved.fg;
                self.custom_accent = saved.accent;
                if saved.is_custom {
                    self.active_custom_theme = saved.name;
                    self.active_catalog_theme = None;
                    self.theme_preset = ThemePreset::Custom;
                } else {
                    self.active_custom_theme = None;
                    self.active_catalog_theme = saved.name;
                    self.theme_preset = if want_dark {
                        ThemePreset::DarkUnified
                    } else {
                        ThemePreset::LightUnified
                    };
                }
                self.theme_tokens =
                    derive_theme_tokens(&self.custom_bg, &self.custom_fg, &self.custom_accent);
            } else {
                let preset = if want_dark {
                    ThemePreset::DarkUnified
                } else {
                    ThemePreset::LightUnified
                };
                self.active_custom_theme = None;
                self.active_catalog_theme = None;
                self.theme_preset = preset;
                let (bg, fg, acc) = preset.palette_rgb();
                self.custom_bg = bg.to_string();
                self.custom_fg = fg.to_string();
                self.custom_accent = acc.to_string();
                self.theme_tokens = derive_theme_tokens(bg, fg, acc);
            }
        }
    }

    pub fn sync_system_theme(&mut self, system_is_dark: bool) -> bool {
        if self.theme_mode != ThemeMode::System || self.is_dark() == system_is_dark {
            return false;
        }
        self.apply_theme_mode(ThemeMode::System, system_is_dark);
        true
    }

    pub fn save_custom_theme(&mut self, raw_name: &str) -> bool {
        let name = raw_name.trim();
        if name.is_empty() {
            return false;
        }
        let clean: String = name.chars().take(32).collect();
        let entry = CustomTheme {
            name: clean.clone(),
            bg: self.custom_bg.clone(),
            fg: self.custom_fg.clone(),
            accent: self.custom_accent.clone(),
        };
        if let Some(existing) = self
            .custom_themes
            .iter_mut()
            .find(|t| t.name.eq_ignore_ascii_case(&clean))
        {
            *existing = entry;
        } else {
            if self.custom_themes.len() >= 24 {
                self.custom_themes.remove(0);
            }
            self.custom_themes.push(entry);
        }
        self.theme_preset = ThemePreset::Custom;
        self.active_custom_theme = Some(clean);
        self.active_catalog_theme = None;
        self.remember_current_polarity_theme();
        true
    }

    pub fn delete_custom_theme(&mut self, name: &str) -> bool {
        let before = self.custom_themes.len();
        self.custom_themes
            .retain(|t| !t.name.eq_ignore_ascii_case(name));
        if self
            .active_custom_theme
            .as_deref()
            .is_some_and(|a| a.eq_ignore_ascii_case(name))
        {
            self.active_custom_theme = None;
        }
        if self
            .last_dark_theme
            .as_ref()
            .is_some_and(|t| t.is_custom && t.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(name)))
        {
            self.last_dark_theme = None;
        }
        if self
            .last_light_theme
            .as_ref()
            .is_some_and(|t| t.is_custom && t.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(name)))
        {
            self.last_light_theme = None;
        }
        self.custom_themes.len() != before
    }

    pub fn apply_custom_theme(&mut self, name: &str) -> bool {
        let Some(found) = self
            .custom_themes
            .iter()
            .find(|t| t.name.eq_ignore_ascii_case(name))
            .cloned()
        else {
            return false;
        };
        self.custom_bg = found.bg;
        self.custom_fg = found.fg;
        self.custom_accent = found.accent;
        self.theme_preset = ThemePreset::Custom;
        self.active_custom_theme = Some(found.name);
        self.active_catalog_theme = None;
        self.theme_tokens =
            derive_theme_tokens(&self.custom_bg, &self.custom_fg, &self.custom_accent);
        if self.theme_mode != ThemeMode::System {
            self.theme_mode = if self.is_dark() {
                ThemeMode::Dark
            } else {
                ThemeMode::Light
            };
        }
        self.remember_current_polarity_theme();
        true
    }

    pub fn apply_catalog_palette(&mut self, name: &str, bg: &str, fg: &str, acc: &str) {
        self.custom_bg = bg.to_string();
        self.custom_fg = fg.to_string();
        self.custom_accent = acc.to_string();
        self.theme_preset = ThemePreset::Custom;
        self.active_custom_theme = None;
        self.active_catalog_theme = Some(name.to_string());
        self.theme_tokens = derive_theme_tokens(bg, fg, acc);
        if self.theme_mode != ThemeMode::System {
            self.theme_mode = if self.is_dark() {
                ThemeMode::Dark
            } else {
                ThemeMode::Light
            };
        }
        self.remember_current_polarity_theme();
    }

    pub fn active_preset_label(&self, is_es: bool) -> String {
        if let Some(name) = &self.active_custom_theme {
            return name.clone();
        }
        if let Some(name) = &self.active_catalog_theme {
            if !is_es && name == "Oscuro predeterminado" {
                return "Default Dark".to_string();
            }
            if !is_es && name == "Claro predeterminado" {
                return "Default Light".to_string();
            }
            return name.clone();
        }
        if self.theme_preset == ThemePreset::DarkUnified {
            return if is_es {
                "Oscuro predeterminado".to_string()
            } else {
                "Default Dark".to_string()
            };
        }
        if self.theme_preset == ThemePreset::LightUnified {
            return if is_es {
                "Claro predeterminado".to_string()
            } else {
                "Default Light".to_string()
            };
        }
        if is_es {
            self.theme_preset.label_es().to_string()
        } else {
            self.theme_preset.label_en().to_string()
        }
    }

    /// Elevated neutral surface derived from Background + Foreground (~12% mix),
    /// matching Figma's `#434343` resting control pills across dark & light themes.
    pub fn surface_elevated(&self) -> String {
        let (br, bg, bb, _) = parse_hex_rgba(&self.theme_tokens.bg_window);
        let (fr, fg, fb, _) = parse_hex_rgba(&self.theme_tokens.text_primary);
        let t = if self.is_dark() { 0.14 } else { 0.085 };
        format_rgb_hex(br + (fr - br) * t, bg + (fg - bg) * t, bb + (fb - bb) * t)
    }

    /// Slightly brighter elevated neutral surface for popup dropdown cards (e.g. `Presets` list).
    pub fn surface_popup(&self) -> String {
        let (br, bg, bb, _) = parse_hex_rgba(&self.theme_tokens.bg_window);
        let (fr, fg, fb, _) = parse_hex_rgba(&self.theme_tokens.text_primary);
        let t = if self.is_dark() { 0.04 } else { 0.02 };
        format_rgb_hex(br + (fr - br) * t, bg + (fg - bg) * t, bb + (fb - bb) * t)
    }

    pub fn set_custom_color(&mut self, target: ColorTokenTarget, hex: String) {
        match target {
            ColorTokenTarget::Background => self.custom_bg = hex,
            ColorTokenTarget::Foreground => self.custom_fg = hex,
            ColorTokenTarget::Accent => self.custom_accent = hex,
        }
        self.theme_preset = ThemePreset::Custom;
        self.active_custom_theme = None;
        self.active_catalog_theme = None;
        self.theme_tokens =
            derive_theme_tokens(&self.custom_bg, &self.custom_fg, &self.custom_accent);
        self.remember_current_polarity_theme();
    }

    pub fn get_custom_color(&self, target: ColorTokenTarget) -> &str {
        match target {
            ColorTokenTarget::Background => &self.custom_bg,
            ColorTokenTarget::Foreground => &self.custom_fg,
            ColorTokenTarget::Accent => &self.custom_accent,
        }
    }

    pub fn is_dark(&self) -> bool {
        self.theme_tokens.is_dark()
    }

    /// Returns active table columns in the user's preferred order (always guaranteeing all 5 exist).
    pub fn visible_columns(&self) -> Vec<TableColumn> {
        let mut order: Vec<TableColumn> = Vec::with_capacity(5);
        for &c in &self.column_order {
            if !order.contains(&c) {
                order.push(c);
            }
        }
        for c in TableColumn::default_order() {
            if !order.contains(&c) {
                order.push(c);
            }
        }
        order
            .into_iter()
            .filter(|&c| match c {
                TableColumn::Type => self.show_col_type,
                TableColumn::Size => self.show_col_size,
                _ => true,
            })
            .collect()
    }

    /// Reorders `col` to sit at `target_visible_idx` within `visible_columns()`.
    pub fn move_column(&mut self, col: TableColumn, target_visible_idx: usize) {
        let mut full = Vec::with_capacity(5);
        for &c in &self.column_order {
            if !full.contains(&c) {
                full.push(c);
            }
        }
        for c in TableColumn::default_order() {
            if !full.contains(&c) {
                full.push(c);
            }
        }
        let vis = self.visible_columns();
        let clamped_vis = target_visible_idx.min(vis.len());
        let anchor_col = vis.get(clamped_vis).copied();
        if anchor_col == Some(col) {
            return;
        }
        full.retain(|&c| c != col);
        let insert_at = match anchor_col {
            Some(a) => full.iter().position(|&c| c == a).unwrap_or(full.len()),
            None => full.len(),
        };
        full.insert(insert_at, col);
        self.column_order = full;
    }
}

pub fn parse_hex_rgba(hex: &str) -> (f32, f32, f32, f32) {
    let h = hex.trim().trim_start_matches('#');
    let parse_byte = |i: usize| -> f32 {
        u8::from_str_radix(&h[i..i + 2], 16).unwrap_or(0) as f32 / 255.0
    };
    if h.len() == 6 {
        (parse_byte(0), parse_byte(2), parse_byte(4), 1.0)
    } else if h.len() == 8 {
        (parse_byte(0), parse_byte(2), parse_byte(4), parse_byte(6))
    } else {
        (0.094, 0.094, 0.106, 1.0)
    }
}

pub fn luminance(r: f32, g: f32, b: f32) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

pub fn is_hex_dark(hex: &str) -> bool {
    let (r, g, b, _) = parse_hex_rgba(hex);
    luminance(r, g, b) < 0.5
}

/// Picks a high-contrast foreground color (`#18181B` or `#FFFFFF`) for filled accent buttons.
pub fn contrast_text_for(hex: &str) -> &'static str {
    let (r, g, b, _) = parse_hex_rgba(hex);
    if luminance(r, g, b) > 0.52 {
        "#18181B"
    } else {
        "#FFFFFF"
    }
}

pub fn format_rgb_hex(r: f32, g: f32, b: f32) -> String {
    let ri = (r.clamp(0.0, 1.0) * 255.0).round() as u8;
    let gi = (g.clamp(0.0, 1.0) * 255.0).round() as u8;
    let bi = (b.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{ri:02X}{gi:02X}{bi:02X}")
}

pub fn format_rgba_hex(r: f32, g: f32, b: f32, a: f32) -> String {
    let ri = (r.clamp(0.0, 1.0) * 255.0).round() as u8;
    let gi = (g.clamp(0.0, 1.0) * 255.0).round() as u8;
    let bi = (b.clamp(0.0, 1.0) * 255.0).round() as u8;
    let ai = (a.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{ri:02X}{gi:02X}{bi:02X}{ai:02X}")
}

/// Converts `(h: 0..360, s: 0..1, v: 0..1)` to `(r, g, b)` in `0..1`.
pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (f32, f32, f32) {
    let h = h.rem_euclid(360.0);
    let s = s.clamp(0.0, 1.0);
    let v = v.clamp(0.0, 1.0);
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let m = v - c;
    let (r1, g1, b1) = match h as u32 {
        0..=59 => (c, x, 0.0),
        60..=119 => (x, c, 0.0),
        120..=179 => (0.0, c, x),
        180..=239 => (0.0, x, c),
        240..=299 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    (r1 + m, g1 + m, b1 + m)
}

pub fn hsv_to_hex(h: f32, s: f32, v: f32) -> String {
    let (r, g, b) = hsv_to_rgb(h, s, v);
    format_rgb_hex(r, g, b)
}

/// Converts a `#RRGGBB` color to `(h: 0..360, s: 0..1, v: 0..1)`.
pub fn hex_to_hsv(hex: &str) -> (f32, f32, f32) {
    let (r, g, b, _) = parse_hex_rgba(hex);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d < 1e-5 {
        0.0
    } else if (max - r).abs() < 1e-5 {
        60.0 * (((g - b) / d).rem_euclid(6.0))
    } else if (max - g).abs() < 1e-5 {
        60.0 * (((b - r) / d) + 2.0)
    } else {
        60.0 * (((r - g) / d) + 4.0)
    };
    let s = if max < 1e-5 { 0.0 } else { d / max };
    (h.rem_euclid(360.0), s.clamp(0.0, 1.0), max.clamp(0.0, 1.0))
}

pub const MAX_RECENT_QUERIES: usize = 25;

/// Bounded LRU list of recent searches persisted outside `config.toml` (`history.txt`)
/// so manual comments and edits in `config.toml` are never overwritten.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QueryHistory {
    pub entries: Vec<String>,
}

impl QueryHistory {
    pub fn default_path() -> PathBuf {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("NtfsFileSearch").join("history.txt")
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(text) = fs::read_to_string(path) else {
            return Self::default();
        };
        let mut entries = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if !entries.iter().any(|e: &String| e.eq_ignore_ascii_case(trimmed)) {
                entries.push(trimmed.to_string());
                if entries.len() >= MAX_RECENT_QUERIES {
                    break;
                }
            }
        }
        Self { entries }
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut content = String::new();
        for entry in self.entries.iter().take(MAX_RECENT_QUERIES) {
            content.push_str(entry);
            content.push('\n');
        }
        let tmp = path.with_extension("txt.tmp");
        fs::write(&tmp, content)?;
        if path.exists() {
            let _ = fs::remove_file(path);
        }
        fs::rename(&tmp, path)?;
        Ok(())
    }

    /// Inserts `query` at index 0 (deduplicating case-insensitively) and caps at 25 entries.
    /// Returns `true` if the history changed.
    pub fn push(&mut self, query: &str) -> bool {
        let clean = query.replace(['\r', '\n'], " ");
        let trimmed = clean.trim();
        if trimmed.is_empty() {
            return false;
        }
        if let Some(first) = self.entries.first() {
            if first == trimmed {
                return false;
            }
        }
        self.entries.retain(|e| !e.eq_ignore_ascii_case(trimmed));
        self.entries.insert(0, trimmed.to_string());
        self.entries.truncate(MAX_RECENT_QUERIES);
        true
    }

    pub fn remove(&mut self, idx: usize) -> bool {
        if idx < self.entries.len() {
            self.entries.remove(idx);
            true
        } else {
            false
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}
