use crate::config::{is_hex_dark, CustomTheme};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

const EMBEDDED_THEMES_JSON: &str = include_str!("../../../assets/themes.json");
const MAX_IMPORTED_THEMES: usize = 24;
const MAX_THEME_FILE_BYTES: u64 = 512 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeSource {
    Builtin,
    UserSaved,
    ImportedLocal,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeEntry {
    pub name: String,
    pub bg: String,
    pub fg: String,
    pub accent: String,
    pub is_dark: bool,
    pub source: ThemeSource,
    /// Index into `AppConfig::custom_themes` when `source == ThemeSource::UserSaved`.
    pub custom_idx: Option<usize>,
}

impl ThemeEntry {
    pub fn from_palette(
        name: String,
        bg: String,
        fg: String,
        accent: String,
        source: ThemeSource,
        custom_idx: Option<usize>,
    ) -> Self {
        let is_dark = is_hex_dark(&bg);
        Self {
            name,
            bg,
            fg,
            accent,
            is_dark,
            source,
            custom_idx,
        }
    }
}

/// Loads all embedded official themes from `assets/themes.json` (Base16/Tinted & popular palettes),
/// plus local user drop-in `.json` themes and locally installed Windows Terminal / VS Code schemes.
pub fn load_theme_catalog() -> Vec<ThemeEntry> {
    let mut out = Vec::with_capacity(32);
    let mut seen: HashSet<String> = HashSet::new();

    for t in parse_theme_objects(EMBEDDED_THEMES_JSON) {
        let key = t.0.to_ascii_lowercase();
        if seen.insert(key) {
            out.push(ThemeEntry::from_palette(
                t.0,
                t.1,
                t.2,
                t.3,
                ThemeSource::Builtin,
                None,
            ));
        }
    }

    let mut imported = 0usize;
    let mut try_push = |name: String, bg: String, fg: String, acc: String| -> bool {
        if imported >= MAX_IMPORTED_THEMES {
            return false;
        }
        let clean = name.trim();
        if clean.is_empty() {
            return true;
        }
        let key = clean.to_ascii_lowercase();
        if seen.insert(key) {
            imported += 1;
            out.push(ThemeEntry::from_palette(
                clean.chars().take(32).collect(),
                bg,
                fg,
                acc,
                ThemeSource::ImportedLocal,
                None,
            ));
        }
        imported < MAX_IMPORTED_THEMES
    };

    // 1. User drop-in JSON themes: `%AppData%\NtfsFileSearch\themes\*.json`
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let dir = PathBuf::from(appdata).join("NtfsFileSearch").join("themes");
        for path in list_json_files(&dir, 16) {
            if let Some(text) = read_bounded_utf8(&path) {
                for (n, b, f, a) in parse_theme_objects(&text) {
                    try_push(n, b, f, a);
                }
            }
        }
    }

    // 2. Windows Terminal schemes (`settings.json`)
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let pkgs = PathBuf::from(local).join("Packages");
        for wt_rel in [
            r"Microsoft.WindowsTerminal_8wekyb3d8bbwe\LocalState\settings.json",
            r"Microsoft.WindowsTerminalPreview_8wekyb3d8bbwe\LocalState\settings.json",
        ] {
            let path = pkgs.join(wt_rel);
            if let Some(text) = read_bounded_utf8(&path) {
                for (n, b, f, a) in parse_theme_objects(&text) {
                    try_push(n, b, f, a);
                }
            }
        }
    }

    // 3. VS Code / Antigravity user-installed extension themes (bounded shallow scan)
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        let prof = PathBuf::from(profile);
        for ext_root in [
            prof.join(".vscode").join("extensions"),
            prof.join(".antigravity").join("extensions"),
        ] {
            if let Ok(entries) = fs::read_dir(&ext_root) {
                let mut full = false;
                for ext in entries.flatten().take(48) {
                    if full {
                        break;
                    }
                    let themes_dir = ext.path().join("themes");
                    for tf in list_json_files(&themes_dir, 4) {
                        if full {
                            break;
                        }
                        if let Some(text) = read_bounded_utf8(&tf) {
                            let fallback_name = tf
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .unwrap_or("Theme");
                            for (n, b, f, a) in parse_single_theme_with_fallback(&text, fallback_name) {
                                if !try_push(n, b, f, a) {
                                    full = true;
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    out
}

/// Builds the polarity-filtered theme list (`dark` or `light`) combining catalog + user-saved themes.
pub fn filter_themes_for_polarity(
    catalog: &[ThemeEntry],
    custom_themes: &[CustomTheme],
    want_dark: bool,
    is_es: bool,
) -> Vec<ThemeEntry> {
    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for entry in catalog {
        if entry.is_dark == want_dark {
            let mut item = entry.clone();
            if !is_es && item.name == "Oscuro predeterminado" {
                item.name = "Default Dark".to_string();
            } else if !is_es && item.name == "Claro predeterminado" {
                item.name = "Default Light".to_string();
            }
            seen.insert(item.name.to_ascii_lowercase());
            out.push(item);
        }
    }

    for (idx, ct) in custom_themes.iter().enumerate() {
        let dark = is_hex_dark(&ct.bg);
        if dark == want_dark && seen.insert(ct.name.to_ascii_lowercase()) {
            out.push(ThemeEntry::from_palette(
                ct.name.clone(),
                ct.bg.clone(),
                ct.fg.clone(),
                ct.accent.clone(),
                ThemeSource::UserSaved,
                Some(idx),
            ));
        }
    }

    out
}

fn read_bounded_utf8(path: &Path) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_THEME_FILE_BYTES {
        return None;
    }
    fs::read_to_string(path).ok()
}

fn list_json_files(dir: &Path, limit: usize) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        })
        .collect();
    files.sort();
    files.truncate(limit);
    files
}

fn normalize_hex6(val: &str) -> Option<String> {
    let s = val.trim().trim_start_matches('#');
    if !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    match s.len() {
        6 => Some(format!("#{}", s.to_ascii_uppercase())),
        8 => Some(format!("#{}", s[..6].to_ascii_uppercase())),
        3 => {
            let b = s.as_bytes();
            let (r, g, bl) = (b[0] as char, b[1] as char, b[2] as char);
            Some(format!("#{r}{r}{g}{g}{bl}{bl}").to_ascii_uppercase())
        }
        _ => None,
    }
}

/// Extracts `"key": "value"` string pairs inside a single flat JSON object slice.
fn extract_json_string(obj: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let mut search = obj;
    while let Some(pos) = search.find(&needle) {
        let after = search[pos + needle.len()..].trim_start();
        if let Some(rest) = after.strip_prefix(':') {
            let rest = rest.trim_start();
            if let Some(val_rest) = rest.strip_prefix('"') {
                if let Some(end) = find_unescaped_quote(val_rest) {
                    return Some(val_rest[..end].replace("\\\"", "\""));
                }
            }
            return None;
        }
        search = &search[pos + needle.len()..];
    }
    None
}

fn find_unescaped_quote(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == b'"' {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Parses an array of flat JSON objects `{...}` (supports `themes.json`, Base16, Windows Terminal schemes).
pub fn parse_theme_objects(text: &str) -> Vec<(String, String, String, String)> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut obj_start = None;
    let mut in_str = false;
    let mut esc = false;

    for (i, &b) in bytes.iter().enumerate() {
        if in_str {
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                in_str = false;
            }
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'{' => {
                // Capture top-level theme objects (depth 0) AND Windows Terminal scheme entries (depth 1 inside `"schemes": [...]`)
                if depth == 0 || (depth == 1 && text.contains("\"schemes\"")) {
                    obj_start = Some(i);
                }
                depth += 1;
            }
            b'}' => {
                depth = depth.saturating_sub(1);
                if let Some(start) = obj_start {
                    let slice = &text[start..=i];
                    if let Some(parsed) = parse_flat_theme_object(slice) {
                        out.push(parsed);
                    }
                    if depth <= 1 {
                        obj_start = None;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

fn parse_single_theme_with_fallback(
    text: &str,
    fallback_name: &str,
) -> Vec<(String, String, String, String)> {
    let mut parsed = parse_theme_objects(text);
    if !parsed.is_empty() {
        return parsed;
    }
    if let Some((n, b, f, a)) = parse_vscode_theme(text, fallback_name) {
        parsed.push((n, b, f, a));
    }
    parsed
}

fn parse_flat_theme_object(obj: &str) -> Option<(String, String, String, String)> {
    // 1. JustFind / Simple JSON: `{ "name", "bg", "fg", "accent" }`
    if let (Some(name), Some(bg), Some(fg), Some(acc)) = (
        extract_json_string(obj, "name"),
        extract_json_string(obj, "bg").and_then(|v| normalize_hex6(&v)),
        extract_json_string(obj, "fg").and_then(|v| normalize_hex6(&v)),
        extract_json_string(obj, "accent").and_then(|v| normalize_hex6(&v)),
    ) {
        return Some((name, bg, fg, acc));
    }

    // 2. Base16 / Tinted Theming: `{ "name"|"scheme", "base00", "base05", "base0D" }`
    if let (Some(name), Some(bg), Some(fg), Some(acc)) = (
        extract_json_string(obj, "name").or_else(|| extract_json_string(obj, "scheme")),
        extract_json_string(obj, "base00").and_then(|v| normalize_hex6(&v)),
        extract_json_string(obj, "base05").and_then(|v| normalize_hex6(&v)),
        extract_json_string(obj, "base0D")
            .or_else(|| extract_json_string(obj, "base0d"))
            .and_then(|v| normalize_hex6(&v)),
    ) {
        return Some((name, bg, fg, acc));
    }

    // 3. Windows Terminal color scheme: `{ "name", "background", "foreground", "blue"|"cyan"|"purple" }`
    if let (Some(name), Some(bg), Some(fg), Some(acc)) = (
        extract_json_string(obj, "name"),
        extract_json_string(obj, "background").and_then(|v| normalize_hex6(&v)),
        extract_json_string(obj, "foreground").and_then(|v| normalize_hex6(&v)),
        extract_json_string(obj, "blue")
            .or_else(|| extract_json_string(obj, "cyan"))
            .or_else(|| extract_json_string(obj, "purple"))
            .and_then(|v| normalize_hex6(&v)),
    ) {
        return Some((name, bg, fg, acc));
    }

    // 4. VS Code theme with nested `"colors"` block
    parse_vscode_theme(obj, "")
}

fn parse_vscode_theme(text: &str, fallback_name: &str) -> Option<(String, String, String, String)> {
    let bg = extract_json_string(text, "editor.background").and_then(|v| normalize_hex6(&v))?;
    let fg = extract_json_string(text, "editor.foreground")
        .or_else(|| extract_json_string(text, "foreground"))
        .and_then(|v| normalize_hex6(&v))?;
    let acc = extract_json_string(text, "focusBorder")
        .or_else(|| extract_json_string(text, "activityBarBadge.background"))
        .or_else(|| extract_json_string(text, "button.background"))
        .or_else(|| extract_json_string(text, "textLink.foreground"))
        .and_then(|v| normalize_hex6(&v))?;
    let name = extract_json_string(text, "name")
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| fallback_name.to_string());
    if name.trim().is_empty() {
        return None;
    }
    Some((name, bg, fg, acc))
}
