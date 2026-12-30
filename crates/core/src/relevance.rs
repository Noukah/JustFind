use crate::text::{contains_ascii_ci, fold_to_buf};

/// Maximum possible bonus from `score_path_only` (used for pruning before reconstructing paths).
pub const MAX_LOCATION_BONUS: i32 = 40;

/// Relevance metadata used both for additive Top-K ranking in `ntfs-index-service`
/// and for visual hierarchy (Top Hit accent + weak-match dimming) in `desktop-search-ui`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MatchRelevance {
    /// Combined additive score (higher is better).
    pub score: i32,
    /// 0 = exact (or stem exact), 1 = prefix, 2 = word boundary, 3 = internal substring.
    pub match_tier: u8,
    /// 0 = user content file, 1 = normal/executable file, 2 = code/web file, 3 = technical/noise, 4 = folder.
    pub kind_rank: u8,
    /// 0 = user folder, 1 = normal folder, 2 = system/cache/noisy folder.
    pub path_penalty: u8,
}

impl MatchRelevance {
    /// True when the result deserves the subtle Top Hit vertical accent pill on row 0.
    pub fn is_strong_top_hit(self) -> bool {
        self.kind_rank <= 1 && self.match_tier <= 1 && self.path_penalty <= 1
    }

    /// True when the result is an internal substring match, technical noise file, or in a system/cache path.
    pub fn is_weak(self) -> bool {
        self.match_tier >= 3 || self.kind_rank == 3 || self.path_penalty >= 2
    }
}

/// Precompiled per-query scorer that avoids lowercasing/folding tokens and filenames
/// on every matched entry during Top-K streaming ranking.
pub struct QueryScorer {
    primary_folded: String,
    extra_folded: Vec<String>,
    all_ascii: bool,
}

impl QueryScorer {
    pub fn new(query: &str) -> Self {
        let mut tokens: Vec<String> = Vec::new();
        for raw in query.split_whitespace() {
            if raw.is_empty()
                || raw == "|"
                || raw.starts_with('!')
                || raw.contains(':')
                || raw.contains('\\')
                || raw.contains('/')
            {
                continue;
            }
            let cleaned = raw.trim_matches(|c| c == '"' || c == '*' || c == '?');
            if cleaned.is_empty() {
                continue;
            }
            let mut folded = String::with_capacity(cleaned.len());
            fold_to_buf(cleaned, &mut folded);
            if !folded.is_empty() {
                tokens.push(folded);
            }
        }
        let all_ascii = tokens.iter().all(|t| t.is_ascii());
        let primary_folded = if tokens.is_empty() {
            String::new()
        } else {
            tokens.remove(0)
        };
        Self {
            primary_folded,
            extra_folded: tokens,
            all_ascii,
        }
    }

    /// Scores `(name, is_dir)` using zero heap allocations on ASCII filenames.
    /// Returns `(base_score, match_tier, kind_rank)`.
    #[inline]
    pub fn score_name(&self, name: &str, is_dir: bool, scratch: &mut String) -> (i32, u8, u8) {
        let (match_tier, match_score) = if self.primary_folded.is_empty() {
            (1u8, 0i32)
        } else if self.all_ascii && name.is_ascii() {
            score_token_ascii(name.as_bytes(), self.primary_folded.as_bytes())
        } else {
            fold_to_buf(name, scratch);
            score_token_str(scratch.as_str(), &self.primary_folded)
        };

        // Multi-term bonus: reward extra query tokens matching at prefix or word boundary
        let mut extra_bonus = 0i32;
        if !self.extra_folded.is_empty() {
            if self.all_ascii && name.is_ascii() {
                let nb = name.as_bytes();
                for tok in &self.extra_folded {
                    let (t, _) = score_token_ascii(nb, tok.as_bytes());
                    extra_bonus += match t {
                        0 | 1 => 12,
                        2 => 6,
                        _ => 0,
                    };
                }
            } else {
                if self.primary_folded.is_empty() {
                    fold_to_buf(name, scratch);
                }
                for tok in &self.extra_folded {
                    let (t, _) = score_token_str(scratch.as_str(), tok);
                    extra_bonus += match t {
                        0 | 1 => 12,
                        2 => 6,
                        _ => 0,
                    };
                }
            }
        }

        let (kind_rank, kind_score) = if is_dir {
            // Folders always sink to the bottom in mixed search results (unaffected when filter = FoldersOnly).
            (4, -100)
        } else {
            let kr = classify_file_kind(name);
            let ks = match kr {
                0 => 35,  // Personal / content files (images, PDFs, docs, media, archives)
                1 => 5,   // Normal / executable files
                2 => -15, // Code / web files (.js, .ts, .css, .map, .json...)
                _ => -35, // Technical / noise files (.dll, .sys, .dat, .log, .tmp...)
            };
            (kr, ks)
        };

        let len_penalty = (name.len() / 4).min(15) as i32;
        (
            match_score + extra_bonus + kind_score - len_penalty,
            match_tier,
            kind_rank,
        )
    }
}

#[inline]
fn is_sep_byte(b: u8) -> bool {
    matches!(
        b,
        b' ' | b'_' | b'-' | b'.' | b'(' | b'[' | b'{' | b'/' | b'\\' | b'+' | b','
    )
}

#[inline]
fn score_token_ascii(name: &[u8], tok_lower: &[u8]) -> (u8, i32) {
    let stem = name
        .iter()
        .rposition(|&b| b == b'.')
        .map(|i| &name[..i])
        .unwrap_or(name);
    if name.eq_ignore_ascii_case(tok_lower) || stem.eq_ignore_ascii_case(tok_lower) {
        return (0, 60);
    }
    if name.len() >= tok_lower.len() && name[..tok_lower.len()].eq_ignore_ascii_case(tok_lower) {
        return (1, 45);
    }
    // Check word-boundary match without allocation
    let mut pos = 0;
    while pos + tok_lower.len() <= name.len() {
        if (pos == 0 || is_sep_byte(name[pos - 1]))
            && name[pos..pos + tok_lower.len()].eq_ignore_ascii_case(tok_lower)
        {
            return (2, 25);
        }
        pos += 1;
    }
    (3, 5)
}

#[inline]
fn score_token_str(name_folded: &str, tok_folded: &str) -> (u8, i32) {
    let stem = name_folded
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(name_folded);
    if name_folded == tok_folded || stem == tok_folded {
        (0, 60)
    } else if name_folded.starts_with(tok_folded) {
        (1, 45)
    } else if is_word_boundary_match(name_folded, tok_folded) {
        (2, 25)
    } else {
        (3, 5)
    }
}

/// Fast first-pass score using only `name` and `is_dir`.
/// Returns `(base_score, match_tier, kind_rank)`.
pub fn score_name_only(name: &str, is_dir: bool, query: &str) -> (i32, u8, u8) {
    let scorer = QueryScorer::new(query);
    let mut scratch = String::new();
    scorer.score_name(name, is_dir, &mut scratch)
}

/// Second-pass location score computed only for candidates that can enter the Top-K.
/// When `explicit_path_scope` is `true`, skips the `NOISY_MARKERS` penalty so results inside
/// an explicitly requested path retain natural priority.
/// Uses `contains_ascii_ci` directly on bytes (zero heap allocations for ASCII paths).
/// Returns `(location_score, path_penalty)`.
pub fn score_path_for_query(parent_path: &str, explicit_path_scope: bool) -> (i32, u8) {
    let pb = parent_path.as_bytes();
    let ends_slash = pb.last() == Some(&b'\\');

    const NOISY_MARKERS: &[&[u8]] = &[
        b"\\windows\\",
        b"\\winsxs\\",
        b"\\appdata\\",
        b"\\programdata\\",
        b"\\cache\\",
        b"\\caches\\",
        b"\\cachedfiles\\",
        b"\\temp\\",
        b"\\tmp\\",
        b"\\node_modules\\",
        b"\\.git\\",
        b"\\.vscode\\",
        b"\\.cache\\",
        b"\\.npm\\",
        b"\\.cargo\\",
        b"\\packages\\",
        b"\\$recycle.bin\\",
        b"\\system32\\",
        b"\\syswow64\\",
    ];
    if !explicit_path_scope && NOISY_MARKERS.iter().any(|m| path_has_marker(pb, ends_slash, m)) {
        return (-55, 2);
    }

    // Mildly demote third-party SDK/repo/build internals without dimming them as system noise
    const REPO_NOISE_MARKERS: &[&[u8]] = &[
        b"\\docs\\contributing\\",
        b"\\site-packages\\",
        b"\\vendor\\",
        b"\\flutter\\",
        b"\\windowsapps\\",
        b"\\target\\debug\\",
        b"\\target\\release\\",
    ];
    if !explicit_path_scope
        && REPO_NOISE_MARKERS
            .iter()
            .any(|m| path_has_marker(pb, ends_slash, m))
    {
        return (-25, 1);
    }

    const APP_MARKERS_ASCII: &[&[u8]] = &[
        b"\\start menu\\programs\\",
        b"\\steamapps\\common\\",
        b"\\appdata\\local\\programs\\",
    ];
    if APP_MARKERS_ASCII
        .iter()
        .any(|m| path_has_marker(pb, ends_slash, m))
    {
        return (38, 0);
    }

    const USER_MARKERS_ASCII: &[&[u8]] = &[
        b"\\desktop\\",
        b"\\escritorio\\",
        b"\\documents\\",
        b"\\documentos\\",
        b"\\downloads\\",
        b"\\descargas\\",
        b"\\pictures\\",
        b"\\imagenes\\",
        b"\\videos\\",
        b"\\music\\",
        b"\\musica\\",
        b"\\onedrive\\",
        b"\\projects\\",
        b"\\proyectos\\",
    ];
    if USER_MARKERS_ASCII
        .iter()
        .any(|m| path_has_marker(pb, ends_slash, m))
    {
        return (40, 0);
    }

    if !parent_path.is_ascii() {
        let mut folded = String::with_capacity(parent_path.len() + 1);
        fold_to_buf(parent_path, &mut folded);
        if !folded.ends_with('\\') {
            folded.push('\\');
        }
        if USER_MARKERS_ASCII
            .iter()
            .any(|m| path_has_marker(folded.as_bytes(), true, m))
        {
            return (40, 0);
        }
    }

    (0, 1)
}

#[inline]
fn path_has_marker(path_bytes: &[u8], ends_slash: bool, marker_with_slashes: &[u8]) -> bool {
    if contains_ascii_ci(path_bytes, marker_with_slashes) {
        return true;
    }
    if !ends_slash && marker_with_slashes.len() >= 2 {
        let without_trailing = &marker_with_slashes[..marker_with_slashes.len() - 1];
        if path_bytes.len() >= without_trailing.len()
            && path_bytes[path_bytes.len() - without_trailing.len()..]
                .eq_ignore_ascii_case(without_trailing)
        {
            return true;
        }
    }
    false
}

/// Convenience wrapper for `score_path_for_query(parent_path, false)`.
pub fn score_path_only(parent_path: &str) -> (i32, u8) {
    score_path_for_query(parent_path, false)
}

pub fn classify_match_relevance_scoped(
    name: &str,
    parent_path: &str,
    is_dir: bool,
    query: &str,
    explicit_path_scope: bool,
) -> MatchRelevance {
    let (base_score, match_tier, kind_rank) = score_name_only(name, is_dir, query);
    let (loc_score, path_penalty) = score_path_for_query(parent_path, explicit_path_scope);
    MatchRelevance {
        score: base_score + loc_score,
        match_tier,
        kind_rank,
        path_penalty,
    }
}

pub fn classify_match_relevance(
    name: &str,
    parent_path: &str,
    is_dir: bool,
    query: &str,
) -> MatchRelevance {
    classify_match_relevance_scoped(name, parent_path, is_dir, query, false)
}

/// Returns `true` for installer, uninstaller, updater, redist, or helper executables
/// that should never outrank real apps or user files.
pub fn is_noisy_executable(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if !(lower.ends_with(".exe") || lower.ends_with(".msi")) {
        return false;
    }
    const NOISY_EXE_MARKERS: &[&str] = &[
        "uninstall",
        "unins000",
        "unins001",
        "vcredist",
        "vc_redist",
        "dxsetup",
        "crashhandler",
        "crashpad",
        "crashreport",
        "updater",
        "update_helper",
        "bootstrapper",
        "redist",
    ];
    NOISY_EXE_MARKERS.iter().any(|m| lower.contains(m))
}

fn classify_file_kind(name: &str) -> u8 {
    if is_noisy_executable(name) {
        return 3;
    }
    let Some((_, ext_raw)) = name.rsplit_once('.') else {
        return 1;
    };
    let ext = ext_raw.to_ascii_lowercase();
    match ext.as_str() {
        // 0: Personal / content files (images, docs, media, archives)
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "ico" | "heic" | "tiff"
        | "tif" | "avif" | "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "odt"
        | "ods" | "odp" | "rtf" | "txt" | "md" | "csv" | "epub" | "mp4" | "mkv" | "mov"
        | "avi" | "webm" | "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" | "zip" | "rar"
        | "7z" | "tar" | "gz" => 0,
        // 2: Code / web files (deprioritized vs personal files, not buried as deeply as .dll/.sys)
        "js" | "ts" | "jsx" | "tsx" | "mjs" | "cjs" | "css" | "scss" | "less" | "map" | "json"
        | "xml" | "yaml" | "yml" | "html" | "htm" | "php" | "sql" | "pyc" | "wasm" => 2,
        // 3: Technical / noise files
        "dll" | "sys" | "dat" | "log" | "mui" | "tmp" | "bak" | "etl" | "pak" | "cat"
        | "manifest" | "pdb" | "obj" | "cache" | "lock" | "o" | "so" | "dylib" => 3,
        // 1: Normal / executable / shortcut / other files
        _ => 1,
    }
}

fn is_word_boundary_match(name_lower: &str, token_lower: &str) -> bool {
    let mut search_from = 0usize;
    while let Some(rel) = name_lower[search_from..].find(token_lower) {
        let idx = search_from + rel;
        if idx == 0 {
            return true;
        }
        if let Some(prev) = name_lower[..idx].chars().next_back() {
            if matches!(
                prev,
                ' ' | '_' | '-' | '.' | '(' | '[' | '{' | '/' | '\\' | '+' | ','
            ) {
                return true;
            }
        }
        search_from = idx + token_lower.len().max(1);
    }
    false
}
