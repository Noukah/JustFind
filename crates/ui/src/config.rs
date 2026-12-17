use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemePreset {
    #[default]
    DarkUnified,
    LightUnified,
}

impl ThemePreset {
    pub fn is_dark(self) -> bool {
        matches!(self, ThemePreset::DarkUnified)
    }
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
    /// Exact tokens from the updated Figma `Ventana search` (node 20:126) & `Barra de búsqueda`
    pub fn dark_unified() -> Self {
        Self {
            bg_window: "#212121".into(),
            bg_search_bar: "#434343".into(),
            text_search_bar: "#FFFFFF".into(),
            text_placeholder: "#818181".into(),
            menu_text: "#787878".into(),
            bg_header: "#2B2B2B".into(),
            bg_info_bar: "#434343".into(),
            bg_row_selected: "#FFFFFF24".into(),
            bg_row_hover: "#FFFFFF12".into(),
            divider: "#FFFFFF2B".into(),
            accent: "#6EA8FE".into(),
            text_primary: "#FFFFFF".into(),
            text_secondary: "#A6A6A6".into(),
            icon_tint: "#FFFFFF".into(),
        }
    }

    pub fn light_unified() -> Self {
        Self {
            bg_window: "#F5F5F7".into(),
            bg_search_bar: "#E5E5EA".into(),
            text_search_bar: "#1C1C1E".into(),
            text_placeholder: "#8E8E93".into(),
            menu_text: "#6E6E73".into(),
            bg_header: "#EAEAEF".into(),
            bg_info_bar: "#E5E5EA".into(),
            bg_row_selected: "#007AFF29".into(),
            bg_row_hover: "#0000000D".into(),
            divider: "#00000022".into(),
            accent: "#007AFF".into(),
            text_primary: "#1C1C1E".into(),
            text_secondary: "#636366".into(),
            icon_tint: "#1C1C1E".into(),
        }
    }

    pub fn for_preset(preset: ThemePreset) -> Self {
        match preset {
            ThemePreset::DarkUnified => Self::dark_unified(),
            ThemePreset::LightUnified => Self::light_unified(),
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub theme_preset: ThemePreset,
    pub theme_tokens: ThemeTokens,
    pub hotkey: HotkeyConfig,
    pub language: LanguagePref,
    pub start_with_windows: bool,
    pub omit_noisy_paths: bool,
    pub omission_patterns: Vec<String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            theme_preset: ThemePreset::DarkUnified,
            theme_tokens: ThemeTokens::dark_unified(),
            hotkey: HotkeyConfig::default(),
            language: LanguagePref::Auto,
            start_with_windows: true,
            omit_noisy_paths: false,
            omission_patterns: vec![
                r"\AppData\Local\Temp".into(),
                r"\$Recycle.Bin".into(),
                r"\Windows\Temp".into(),
                r"\Cache\".into(),
                r"\Code Cache\".into(),
                ".tmp".into(),
            ],
        }
    }
}

impl AppConfig {
    pub fn default_path() -> PathBuf {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("RustEverything").join("config.toml")
    }

    pub fn load_from(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let content =
            toml::to_string_pretty(self).map_err(|e| std::io::Error::other(e.to_string()))?;
        let tmp = path.with_extension("toml.tmp");
        fs::write(&tmp, content)?;
        if path.exists() {
            let _ = fs::remove_file(path);
        }
        fs::rename(&tmp, path)?;
        Ok(())
    }

    pub fn apply_preset(&mut self, preset: ThemePreset) {
        self.theme_preset = preset;
        self.theme_tokens = ThemeTokens::for_preset(preset);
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
        (0.13, 0.13, 0.13, 1.0)
    }
}
