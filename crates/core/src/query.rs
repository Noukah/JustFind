use crate::format::{Entry, MmapIndex};
use crate::ipc::FilterKind;
use crate::text::{contains_ascii_ci, contains_cs, fold_latin_char, fold_to_buf};
use std::sync::atomic::{AtomicU64, Ordering};

const CHUNK_ENTRIES: usize = 65_536;
const PARALLEL_THRESHOLD: usize = 131_072;

/// Reusable scratch buffers for zero-allocation full-path matching inside tight loops.
#[derive(Default)]
pub struct PathScratch {
    pub full_path: String,
    pub full_path_folded: String,
    pub name_folded: String,
}

impl PathScratch {
    pub fn with_capacity(cap: usize) -> Self {
        Self {
            full_path: String::with_capacity(cap),
            full_path_folded: String::with_capacity(cap),
            name_folded: String::with_capacity(64),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TermKind {
    Substring {
        pattern: String,
        case_sensitive: bool,
        ascii_only: bool,
    },
    Wildcard {
        pattern: String,
        pattern_chars: Vec<char>, // precompiled once at parse time
        case_sensitive: bool,
        ascii_only: bool,
    },
    Extensions(Vec<String>), // lowercase without leading dot
    FolderOnly,
    FileOnly,
    Drive(u8), // uppercase ASCII drive letter, e.g. b'C'
    Path {
        pattern: String, // normalized to '\', folded when !case_sensitive
        pattern_chars: Option<Vec<char>>, // precompiled only when wildcard chars present
        case_sensitive: bool,
        is_rooted: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Term {
    pub negated: bool,
    pub kind: TermKind,
}

/// Disjunction of terms (`a|b`), combined via AND across `Query::clauses`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrClause {
    pub alts: Vec<Term>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
    pub clauses: Vec<OrClause>,
    pub filter: FilterKind,
}

impl Query {
    pub fn parse(input: &str, filter: FilterKind) -> Self {
        let tokens = tokenize(input);
        let mut clauses: Vec<OrClause> = Vec::new();
        let mut cur_alts: Vec<Term> = Vec::new();
        let mut expect_or = false;

        for tok in tokens {
            if tok == "|" {
                if !cur_alts.is_empty() {
                    expect_or = true;
                }
                continue;
            }
            if let Some(term) = parse_term(&tok) {
                if expect_or {
                    cur_alts.push(term);
                    expect_or = false;
                } else {
                    if !cur_alts.is_empty() {
                        clauses.push(OrClause {
                            alts: std::mem::take(&mut cur_alts),
                        });
                    }
                    cur_alts.push(term);
                }
            }
        }
        if !cur_alts.is_empty() {
            clauses.push(OrClause { alts: cur_alts });
        }

        // Query planner: evaluate cheapest/most-selective AND clauses first to short-circuit early.
        clauses.sort_unstable_by_key(clause_cost);

        Self { clauses, filter }
    }

    pub fn is_empty(&self) -> bool {
        self.clauses.is_empty() && self.filter == FilterKind::All
    }

    /// Returns `Some(drive_upper)` only when every clause requires the exact same
    /// positive drive letter (e.g. `C: foo`, `C:\Windows\System32`, or `C: | C:\Users`).
    /// Returns `None` for unconstrained queries, `C: | D:`, or negated drives like `!C:`.
    pub fn required_drive(&self) -> Option<u8> {
        let mut required: Option<u8> = None;
        for clause in &self.clauses {
            let mut clause_drive: Option<u8> = None;
            let mut all_same = !clause.alts.is_empty();
            for term in &clause.alts {
                let d = term_required_drive(term);
                match (clause_drive, d) {
                    (_, None) => {
                        all_same = false;
                        break;
                    }
                    (None, Some(letter)) => clause_drive = Some(letter),
                    (Some(prev), Some(letter)) if prev == letter => {}
                    (Some(_), Some(_)) => {
                        all_same = false;
                        break;
                    }
                }
            }
            if all_same {
                if let Some(d) = clause_drive {
                    match required {
                        None => required = Some(d),
                        Some(prev) if prev == d => {}
                        Some(_) => return None,
                    }
                }
            }
        }
        required
    }

    /// True if any clause contains a `Drive` or `Path` term (positive or negated).
    pub fn has_path_clauses(&self) -> bool {
        self.clauses.iter().any(|c| {
            c.alts
                .iter()
                .any(|t| matches!(t.kind, TermKind::Drive(_) | TermKind::Path { .. }))
        })
    }

    /// True if any clause contains a positive (non-negated) `Path` term.
    pub fn has_positive_path_clause(&self) -> bool {
        self.clauses
            .iter()
            .any(|c| c.alts.iter().any(|t| !t.negated && matches!(t.kind, TermKind::Path { .. })))
    }

    /// True if any clause contains a positive filename term (substring, wildcard, or extension).
    pub fn has_name_terms(&self) -> bool {
        self.clauses.iter().any(|c| {
            c.alts.iter().any(|t| {
                !t.negated
                    && matches!(
                        t.kind,
                        TermKind::Substring { .. }
                            | TermKind::Wildcard { .. }
                            | TermKind::Extensions(_)
                    )
            })
        })
    }

    /// Returns all positive normalized path patterns (used to bypass matching `omit_patterns`).
    pub fn explicit_path_patterns(&self) -> Vec<&str> {
        let mut out = Vec::new();
        for clause in &self.clauses {
            for term in &clause.alts {
                if !term.negated {
                    if let TermKind::Path { pattern, .. } = &term.kind {
                        out.push(pattern.as_str());
                    }
                }
            }
        }
        out
    }

    /// Phase-1 name-only prefilter for parallel scanning over `names_blob`.
    /// `Drive` and `Path` terms conservatively pass so Phase-2 validates them against full paths.
    #[inline]
    pub fn matches_name_prefilter(&self, name: &str, is_dir: bool) -> bool {
        if !self.matches_filter_bytes(name.as_bytes(), is_dir) {
            return false;
        }
        for clause in &self.clauses {
            let mut any = false;
            for term in &clause.alts {
                if matches!(term.kind, TermKind::Drive(_) | TermKind::Path { .. })
                    || term_matches(term, name, is_dir)
                {
                    any = true;
                    break;
                }
            }
            if !any {
                return false;
            }
        }
        true
    }

    /// Zero-UTF8-validation fast prefilter for ASCII entry names during bulk `names_blob` scans.
    #[inline]
    fn matches_name_prefilter_bytes(&self, name_bytes: &[u8], is_dir: bool) -> bool {
        if name_bytes.is_ascii() {
            if !self.matches_filter_bytes(name_bytes, is_dir) {
                return false;
            }
            for clause in &self.clauses {
                let mut any = false;
                for term in &clause.alts {
                    if matches!(term.kind, TermKind::Drive(_) | TermKind::Path { .. })
                        || term_matches_ascii_bytes(term, name_bytes, is_dir)
                    {
                        any = true;
                        break;
                    }
                }
                if !any {
                    return false;
                }
            }
            return true;
        }
        match std::str::from_utf8(name_bytes) {
            Ok(name) => self.matches_name_prefilter(name, is_dir),
            Err(_) => false,
        }
    }

    /// Full entry match evaluating `FilterKind`, filename terms, `Drive`, and `Path` clauses.
    #[inline]
    pub fn matches_entry(
        &self,
        drive_letter: u8,
        parent_path: &str,
        name: &str,
        is_dir: bool,
    ) -> bool {
        let mut scratch = PathScratch::default();
        self.matches_entry_with_scratch(drive_letter, parent_path, name, is_dir, &mut scratch)
    }

    /// Zero-allocation variant of `matches_entry` reusing caller-owned `PathScratch`.
    #[inline]
    pub fn matches_entry_with_scratch(
        &self,
        drive_letter: u8,
        parent_path: &str,
        name: &str,
        is_dir: bool,
        scratch: &mut PathScratch,
    ) -> bool {
        if !self.matches_filter_bytes(name.as_bytes(), is_dir) {
            return false;
        }
        if !self.has_path_clauses() {
            return self.matches_clauses_name_only(name, is_dir);
        }

        let drive_upper = drive_letter.to_ascii_uppercase();
        let mut has_full = false;
        let mut has_full_folded = false;

        for clause in &self.clauses {
            let mut any = false;
            for term in &clause.alts {
                let matched = match &term.kind {
                    TermKind::Drive(expected) => {
                        let raw = drive_upper == *expected;
                        if term.negated {
                            !raw
                        } else {
                            raw
                        }
                    }
                    TermKind::Path {
                        pattern,
                        pattern_chars,
                        case_sensitive,
                        is_rooted,
                    } => {
                        if !has_full {
                            build_full_path(
                                drive_upper,
                                parent_path,
                                name,
                                &mut scratch.full_path,
                            );
                            has_full = true;
                        }
                        let raw = if *case_sensitive {
                            path_matches(
                                pattern,
                                pattern_chars.as_deref(),
                                *is_rooted,
                                &scratch.full_path,
                            )
                        } else {
                            if !has_full_folded {
                                fold_to_buf(&scratch.full_path, &mut scratch.full_path_folded);
                                has_full_folded = true;
                            }
                            path_matches(
                                pattern,
                                pattern_chars.as_deref(),
                                *is_rooted,
                                &scratch.full_path_folded,
                            )
                        };
                        if term.negated {
                            !raw
                        } else {
                            raw
                        }
                    }
                    _ => term_matches(term, name, is_dir),
                };
                if matched {
                    any = true;
                    break;
                }
            }
            if !any {
                return false;
            }
        }
        true
    }

    #[inline]
    pub fn matches(&self, name: &str, is_dir: bool) -> bool {
        self.matches_name_prefilter(name, is_dir)
    }

    #[inline]
    fn matches_filter_bytes(&self, name_bytes: &[u8], is_dir: bool) -> bool {
        match self.filter {
            FilterKind::All => true,
            FilterKind::FoldersOnly => is_dir,
            FilterKind::FilesOnly => !is_dir,
            cat => !is_dir && matches_filter_category_bytes(name_bytes, cat),
        }
    }

    #[inline]
    fn matches_clauses_name_only(&self, name: &str, is_dir: bool) -> bool {
        for clause in &self.clauses {
            let mut any = false;
            for term in &clause.alts {
                if term_matches(term, name, is_dir) {
                    any = true;
                    break;
                }
            }
            if !any {
                return false;
            }
        }
        true
    }
}

fn term_required_drive(term: &Term) -> Option<u8> {
    if term.negated {
        return None;
    }
    match &term.kind {
        TermKind::Drive(d) => Some(*d),
        TermKind::Path { pattern, .. } => rooted_drive_letter(pattern),
        _ => None,
    }
}

fn rooted_drive_letter(s: &str) -> Option<u8> {
    let b = s.as_bytes();
    if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')
    {
        Some(b[0].to_ascii_uppercase())
    } else {
        None
    }
}

fn build_full_path(drive_upper: u8, parent_path: &str, name: &str, out: &mut String) {
    out.clear();
    if parent_path.is_empty() {
        out.push(drive_upper as char);
        out.push(':');
        out.push('\\');
        out.push_str(name);
        return;
    }
    out.push_str(parent_path);
    if !name.is_empty() {
        if !parent_path.ends_with('\\') {
            out.push('\\');
        }
        out.push_str(name);
    }
}

fn clause_cost(clause: &OrClause) -> u32 {
    let mut worst = 0u32;
    for t in &clause.alts {
        let c = match &t.kind {
            TermKind::FolderOnly | TermKind::FileOnly => 0,
            TermKind::Extensions(_) => 10,
            TermKind::Substring { pattern, .. } => {
                // Longer substrings reject faster during bulk scans
                30u32.saturating_sub(pattern.len().min(10) as u32)
            }
            TermKind::Wildcard { .. } => 40,
            TermKind::Drive(_) => 80,
            TermKind::Path { .. } => 100,
        };
        if c > worst {
            worst = c;
        }
    }
    // Single-alt clauses run slightly ahead of OR disjunctions at the same cost
    worst.saturating_mul(2) + u32::from(clause.alts.len() > 1)
}

fn normalize_path_pattern(raw: &str, case_sensitive: bool) -> (String, Option<Vec<char>>, bool) {
    let mut pattern = String::with_capacity(raw.len());
    for ch in raw.chars() {
        let mapped = if ch == '/' { '\\' } else { ch };
        if case_sensitive {
            pattern.push(mapped);
        } else {
            pattern.push(fold_latin_char(mapped));
        }
    }
    let is_rooted = rooted_drive_letter(&pattern).is_some();
    let pattern_chars = if pattern.contains('*') || pattern.contains('?') {
        let mut pat = String::with_capacity(pattern.len() + 2);
        if !is_rooted && !pattern.starts_with('*') {
            pat.push('*');
        }
        pat.push_str(&pattern);
        if !pattern.ends_with('*') {
            pat.push('*');
        }
        Some(pat.chars().collect())
    } else {
        None
    };
    (pattern, pattern_chars, is_rooted)
}

#[inline]
fn path_matches(
    pattern: &str,
    pattern_chars: Option<&[char]>,
    is_rooted: bool,
    full_path: &str,
) -> bool {
    if pattern.is_empty() {
        return true;
    }
    if let Some(p_chars) = pattern_chars {
        let t_chars: Vec<char> = full_path.chars().collect();
        return wildcard_match_chars(p_chars, &t_chars);
    }
    if is_rooted {
        full_path.starts_with(pattern)
    } else {
        full_path.contains(pattern)
    }
}

/// Allocation-free extension category matching using `eq_ignore_ascii_case`.
#[inline]
fn matches_filter_category_bytes(name_bytes: &[u8], cat: FilterKind) -> bool {
    let Some(dot) = name_bytes.iter().rposition(|&b| b == b'.') else {
        return false;
    };
    let ext = &name_bytes[dot + 1..];
    match cat {
        FilterKind::Images => matches_any_ext_ci(
            ext,
            &[
                b"png", b"jpg", b"jpeg", b"gif", b"webp", b"bmp", b"svg", b"ico", b"heic", b"tiff",
                b"tif", b"avif", b"raw", b"psd",
            ],
        ),
        FilterKind::Documents => matches_any_ext_ci(
            ext,
            &[
                b"pdf", b"doc", b"docx", b"xls", b"xlsx", b"ppt", b"pptx", b"odt", b"ods", b"odp",
                b"rtf", b"txt", b"md", b"csv", b"epub",
            ],
        ),
        FilterKind::Media => matches_any_ext_ci(
            ext,
            &[
                b"mp4", b"mkv", b"mov", b"avi", b"webm", b"wmv", b"mp3", b"wav", b"flac", b"ogg",
                b"m4a", b"aac", b"wma",
            ],
        ),
        FilterKind::Archives => matches_any_ext_ci(
            ext,
            &[b"zip", b"rar", b"7z", b"tar", b"gz", b"bz2", b"xz", b"iso"],
        ),
        FilterKind::Code => matches_any_ext_ci(
            ext,
            &[
                b"rs", b"py", b"js", b"ts", b"jsx", b"tsx", b"mjs", b"cjs", b"c", b"h", b"cpp",
                b"hpp", b"cs", b"java", b"kt", b"go", b"rb", b"php", b"sql", b"html", b"htm",
                b"css", b"scss", b"less", b"json", b"toml", b"yaml", b"yml", b"xml", b"sh",
                b"ps1", b"bat", b"dart", b"swift", b"lua",
            ],
        ),
        FilterKind::Executables => matches_any_ext_ci(
            ext,
            &[
                b"exe", b"msi", b"appx", b"msix", b"bat", b"cmd", b"ps1", b"lnk", b"com",
            ],
        ),
        _ => true,
    }
}

#[inline]
fn matches_any_ext_ci(ext: &[u8], list: &[&[u8]]) -> bool {
    list.iter().any(|cand| ext.eq_ignore_ascii_case(cand))
}

fn tokenize(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let chars = input.chars().peekable();

    for ch in chars {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
            }
            '|' if !in_quotes => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                out.push("|".to_string());
            }
            c if c.is_whitespace() && !in_quotes => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            _ => cur.push(ch),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn parse_term(raw: &str) -> Option<Term> {
    let (negated, rest) = if let Some(stripped) = raw.strip_prefix('!') {
        (true, stripped)
    } else {
        (false, raw)
    };
    if rest.is_empty() {
        return None;
    }
    let lower_prefix = rest.to_ascii_lowercase();
    if lower_prefix == "folder:" {
        return Some(Term {
            negated,
            kind: TermKind::FolderOnly,
        });
    }
    if lower_prefix == "file:" {
        return Some(Term {
            negated,
            kind: TermKind::FileOnly,
        });
    }
    if let Some(ext_list) = strip_ascii_prefix_ci(rest, "ext:") {
        let exts: Vec<String> = ext_list
            .split(';')
            .map(|s| s.trim().trim_start_matches('.').to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        if exts.is_empty() {
            return None;
        }
        return Some(Term {
            negated,
            kind: TermKind::Extensions(exts),
        });
    }
    let (case_sensitive, pattern) = if let Some(p) = strip_ascii_prefix_ci(rest, "case:") {
        (true, p)
    } else {
        (false, rest)
    };
    if pattern.is_empty() {
        return None;
    }
    if let Some(path_raw) = strip_ascii_prefix_ci(pattern, "path:") {
        let (cs, pat_raw) = if !case_sensitive {
            if let Some(p2) = strip_ascii_prefix_ci(path_raw, "case:") {
                (true, p2)
            } else {
                (false, path_raw)
            }
        } else {
            (true, path_raw)
        };
        if pat_raw.is_empty() {
            return None;
        }
        let pat_bytes = pat_raw.as_bytes();
        if pat_bytes.len() == 2 && pat_bytes[0].is_ascii_alphabetic() && pat_bytes[1] == b':' {
            return Some(Term {
                negated,
                kind: TermKind::Drive(pat_bytes[0].to_ascii_uppercase()),
            });
        }
        let (norm, pattern_chars, is_rooted) = normalize_path_pattern(pat_raw, cs);
        return Some(Term {
            negated,
            kind: TermKind::Path {
                pattern: norm,
                pattern_chars,
                case_sensitive: cs,
                is_rooted,
            },
        });
    }
    let pat_bytes = pattern.as_bytes();
    // Exact drive token: "C:", "d:"
    if pat_bytes.len() == 2 && pat_bytes[0].is_ascii_alphabetic() && pat_bytes[1] == b':' {
        return Some(Term {
            negated,
            kind: TermKind::Drive(pat_bytes[0].to_ascii_uppercase()),
        });
    }
    // Rooted drive path: "C:\", "D:/", "C:\Windows\System32", "D:/Proyectos"
    if let Some(drive) = rooted_drive_letter(pattern) {
        if pat_bytes.len() == 3 {
            return Some(Term {
                negated,
                kind: TermKind::Drive(drive),
            });
        }
        let (norm, pattern_chars, is_rooted) = normalize_path_pattern(pattern, case_sensitive);
        return Some(Term {
            negated,
            kind: TermKind::Path {
                pattern: norm,
                pattern_chars,
                case_sensitive,
                is_rooted,
            },
        });
    }
    // Relative path token containing '\' or '/'
    if pattern.contains('\\') || pattern.contains('/') {
        let (norm, pattern_chars, is_rooted) = normalize_path_pattern(pattern, case_sensitive);
        return Some(Term {
            negated,
            kind: TermKind::Path {
                pattern: norm,
                pattern_chars,
                case_sensitive,
                is_rooted,
            },
        });
    }
    let normalized = if case_sensitive {
        pattern.to_string()
    } else {
        let mut s = String::with_capacity(pattern.len());
        fold_to_buf(pattern, &mut s);
        s
    };
    let ascii_only = normalized.is_ascii();
    let kind = if normalized.contains('*') || normalized.contains('?') {
        let pattern_chars = normalized.chars().collect();
        TermKind::Wildcard {
            pattern: normalized,
            pattern_chars,
            case_sensitive,
            ascii_only,
        }
    } else {
        TermKind::Substring {
            pattern: normalized,
            case_sensitive,
            ascii_only,
        }
    };
    Some(Term { negated, kind })
}

fn strip_ascii_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let p = prefix.as_bytes();
    if s.as_bytes()
        .get(..p.len())
        .is_some_and(|b| b.eq_ignore_ascii_case(p))
    {
        Some(&s[p.len()..])
    } else {
        None
    }
}

/// Zero-allocation fast matcher for pure ASCII entry names (no UTF-8 validation or heap allocs).
#[inline]
fn term_matches_ascii_bytes(term: &Term, name: &[u8], is_dir: bool) -> bool {
    let raw = match &term.kind {
        TermKind::FolderOnly => is_dir,
        TermKind::FileOnly => !is_dir,
        TermKind::Extensions(exts) => {
            if is_dir {
                false
            } else if let Some(dot) = name.iter().rposition(|&b| b == b'.') {
                let ext = &name[dot + 1..];
                exts.iter().any(|e| ext.eq_ignore_ascii_case(e.as_bytes()))
            } else {
                false
            }
        }
        TermKind::Substring {
            pattern,
            case_sensitive,
            ascii_only,
        } => {
            if !ascii_only {
                false
            } else if *case_sensitive {
                contains_cs(name, pattern.as_bytes())
            } else {
                contains_ascii_ci(name, pattern.as_bytes())
            }
        }
        TermKind::Wildcard {
            pattern,
            case_sensitive,
            ascii_only,
            ..
        } => {
            if !ascii_only {
                false
            } else if *case_sensitive {
                wildcard_match_bytes(pattern.as_bytes(), name, true)
            } else {
                wildcard_match_bytes(pattern.as_bytes(), name, false)
            }
        }
        TermKind::Drive(_) | TermKind::Path { .. } => return true,
    };
    if term.negated {
        !raw
    } else {
        raw
    }
}

#[inline]
fn term_matches(term: &Term, name: &str, is_dir: bool) -> bool {
    let raw = match &term.kind {
        TermKind::FolderOnly => is_dir,
        TermKind::FileOnly => !is_dir,
        TermKind::Extensions(exts) => {
            if is_dir {
                false
            } else if let Some(dot) = name.rfind('.') {
                let ext = &name[dot + 1..];
                exts.iter().any(|e| ext.eq_ignore_ascii_case(e))
            } else {
                false
            }
        }
        TermKind::Substring {
            pattern,
            case_sensitive,
            ascii_only,
        } => {
            if *case_sensitive {
                contains_cs(name.as_bytes(), pattern.as_bytes())
            } else if *ascii_only && name.is_ascii() {
                contains_ascii_ci(name.as_bytes(), pattern.as_bytes())
            } else {
                let mut folded = String::with_capacity(name.len());
                fold_to_buf(name, &mut folded);
                folded.contains(pattern.as_str())
            }
        }
        TermKind::Wildcard {
            pattern,
            pattern_chars,
            case_sensitive,
            ascii_only,
        } => {
            if *ascii_only && name.is_ascii() {
                wildcard_match_bytes(pattern.as_bytes(), name.as_bytes(), *case_sensitive)
            } else if *case_sensitive {
                let t_chars: Vec<char> = name.chars().collect();
                wildcard_match_chars(pattern_chars, &t_chars)
            } else {
                let t_chars: Vec<char> = name.chars().map(fold_latin_char).collect();
                wildcard_match_chars(pattern_chars, &t_chars)
            }
        }
        TermKind::Drive(_) | TermKind::Path { .. } => return true,
    };
    if term.negated {
        !raw
    } else {
        raw
    }
}

#[inline]
fn wildcard_match_bytes(pat: &[u8], text: &[u8], case_sensitive: bool) -> bool {
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_pi, mut star_ti) = (None::<usize>, 0usize);

    while ti < text.len() {
        let eq = pi < pat.len()
            && (pat[pi] == b'?'
                || if case_sensitive {
                    pat[pi] == text[ti]
                } else {
                    pat[pi] == text[ti].to_ascii_lowercase()
                });
        if eq {
            pi += 1;
            ti += 1;
        } else if pi < pat.len() && pat[pi] == b'*' {
            star_pi = Some(pi);
            pi += 1;
            star_ti = ti;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < pat.len() && pat[pi] == b'*' {
        pi += 1;
    }
    pi == pat.len()
}

fn wildcard_match_chars(p: &[char], t: &[char]) -> bool {
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_pi, mut star_ti) = (None::<usize>, 0usize);

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            pi += 1;
            star_ti = ti;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

pub struct ScanOutput {
    pub matches: Vec<u32>,
    pub cancelled: bool,
}

/// Scans an `MmapIndex` in parallel using `std::thread::scope` (up to 4 threads),
/// with cooperative cancellation checked at each chunk boundary.
pub fn scan_mmap_index(
    index: &MmapIndex,
    query: &Query,
    gen_id: u64,
    active_gen: &AtomicU64,
) -> ScanOutput {
    let entries = index.entries();
    let names_blob = index.names_blob();
    let total = entries.len();
    if total == 0 {
        return ScanOutput {
            matches: Vec::new(),
            cancelled: false,
        };
    }

    let max_threads = if total < PARALLEL_THRESHOLD {
        1
    } else {
        std::thread::available_parallelism()
            .map(|n| n.get().min(4))
            .unwrap_or(1)
    };
    let num_chunks = total.div_ceil(CHUNK_ENTRIES);
    let threads = max_threads.min(num_chunks).max(1);

    if threads == 1 {
        let mut out = Vec::new();
        for chunk_start in (0..total).step_by(CHUNK_ENTRIES) {
            if active_gen.load(Ordering::Relaxed) != gen_id {
                return ScanOutput {
                    matches: Vec::new(),
                    cancelled: true,
                };
            }
            let chunk_end = (chunk_start + CHUNK_ENTRIES).min(total);
            scan_slice(
                entries,
                names_blob,
                chunk_start,
                chunk_end,
                query,
                &mut out,
            );
        }
        return ScanOutput {
            matches: out,
            cancelled: false,
        };
    }

    let per_thread = total.div_ceil(threads);
    let mut partial: Vec<Vec<u32>> = vec![Vec::new(); threads];
    let mut cancelled = false;

    std::thread::scope(|s| {
        let mut handles = Vec::with_capacity(threads);
        for (t_idx, slot) in partial.iter_mut().enumerate() {
            let start = t_idx * per_thread;
            let end = (start + per_thread).min(total);
            handles.push(s.spawn(move || {
                let mut pos = start;
                while pos < end {
                    if active_gen.load(Ordering::Relaxed) != gen_id {
                        return true;
                    }
                    let c_end = (pos + CHUNK_ENTRIES).min(end);
                    scan_slice(entries, names_blob, pos, c_end, query, slot);
                    pos = c_end;
                }
                false
            }));
        }
        for h in handles {
            if h.join().unwrap_or(true) {
                cancelled = true;
            }
        }
    });

    if cancelled {
        return ScanOutput {
            matches: Vec::new(),
            cancelled: true,
        };
    }

    let total_matches: usize = partial.iter().map(|v| v.len()).sum();
    let mut merged = Vec::with_capacity(total_matches);
    for mut v in partial {
        merged.append(&mut v);
    }
    ScanOutput {
        matches: merged,
        cancelled: false,
    }
}

#[inline]
fn scan_slice(
    entries: &[Entry],
    names_blob: &[u8],
    start: usize,
    end: usize,
    query: &Query,
    out: &mut Vec<u32>,
) {
    for (rel, entry) in entries[start..end].iter().enumerate() {
        let off = entry.name_offset as usize;
        let len = entry.name_len as usize;
        if let Some(bytes) = names_blob.get(off..off + len) {
            if query.matches_name_prefilter_bytes(bytes, entry.is_dir()) {
                out.push((start + rel) as u32);
            }
        }
    }
}
