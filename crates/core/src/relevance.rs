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

/// Fast first-pass score using only `name` and `is_dir` (zero `parent_path` allocation).
/// Returns `(base_score, match_tier, kind_rank)`.
pub fn score_name_only(name: &str, is_dir: bool, query: &str) -> (i32, u8, u8) {
    let first_token = query
        .split_whitespace()
        .find(|t| !t.is_empty() && !t.contains(':'))
        .unwrap_or("");
    let (match_tier, match_score) = if first_token.is_empty() {
        (1u8, 0i32)
    } else {
        let name_l = name.to_lowercase();
        let tok_l = first_token.to_lowercase();
        let stem_l = name_l
            .rsplit_once('.')
            .map(|(s, _)| s)
            .unwrap_or(name_l.as_str());
        if name_l == tok_l || stem_l == tok_l {
            (0, 60)
        } else if name_l.starts_with(&tok_l) {
            (1, 45)
        } else if is_word_boundary_match(&name_l, &tok_l) {
            (2, 25)
        } else {
            (3, 5)
        }
    };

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
    (match_score + kind_score - len_penalty, match_tier, kind_rank)
}

/// Second-pass location score computed only for candidates that can enter the Top-K.
/// Returns `(location_score, path_penalty)`.
pub fn score_path_only(parent_path: &str) -> (i32, u8) {
    let p = parent_path.to_lowercase();
    let p_slash = if p.ends_with('\\') {
        p
    } else {
        format!("{p}\\")
    };

    const NOISY_MARKERS: &[&str] = &[
        "\\windows\\",
        "\\winsxs\\",
        "\\appdata\\",
        "\\programdata\\",
        "\\cache\\",
        "\\caches\\",
        "\\cachedfiles\\",
        "\\temp\\",
        "\\tmp\\",
        "\\node_modules\\",
        "\\.git\\",
        "\\.vscode\\",
        "\\.cache\\",
        "\\.npm\\",
        "\\.cargo\\",
        "\\packages\\",
        "\\$recycle.bin\\",
        "\\system32\\",
        "\\syswow64\\",
    ];
    if NOISY_MARKERS.iter().any(|m| p_slash.contains(m)) {
        return (-55, 2);
    }

    const USER_MARKERS: &[&str] = &[
        "\\desktop\\",
        "\\escritorio\\",
        "\\documents\\",
        "\\documentos\\",
        "\\downloads\\",
        "\\descargas\\",
        "\\pictures\\",
        "\\imágenes\\",
        "\\imagenes\\",
        "\\videos\\",
        "\\vídeos\\",
        "\\music\\",
        "\\música\\",
        "\\musica\\",
        "\\onedrive\\",
        "\\projects\\",
        "\\proyectos\\",
    ];
    if USER_MARKERS.iter().any(|m| p_slash.contains(m)) {
        return (40, 0);
    }

    (0, 1)
}

pub fn classify_match_relevance(
    name: &str,
    parent_path: &str,
    is_dir: bool,
    query: &str,
) -> MatchRelevance {
    let (base_score, match_tier, kind_rank) = score_name_only(name, is_dir, query);
    let (loc_score, path_penalty) = score_path_only(parent_path);
    MatchRelevance {
        score: base_score + loc_score,
        match_tier,
        kind_rank,
        path_penalty,
    }
}

fn classify_file_kind(name: &str) -> u8 {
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
        // 1: Normal / executable / other files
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
