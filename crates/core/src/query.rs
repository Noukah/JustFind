use crate::format::{Entry, MmapIndex};
use crate::ipc::FilterKind;
use memchr::{memchr, memchr2};
use std::sync::atomic::{AtomicU64, Ordering};

const CHUNK_ENTRIES: usize = 65_536;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TermKind {
    Substring {
        pattern: String,
        case_sensitive: bool,
        ascii_only: bool,
    },
    Wildcard {
        pattern: String,
        case_sensitive: bool,
    },
    Extensions(Vec<String>), // lowercase without leading dot
    FolderOnly,
    FileOnly,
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

        Self { clauses, filter }
    }

    pub fn is_empty(&self) -> bool {
        self.clauses.is_empty() && self.filter == FilterKind::All
    }

    #[inline]
    pub fn matches(&self, name: &str, is_dir: bool) -> bool {
        match self.filter {
            FilterKind::All => {}
            FilterKind::FoldersOnly => {
                if !is_dir {
                    return false;
                }
            }
            FilterKind::FilesOnly => {
                if is_dir {
                    return false;
                }
            }
            cat => {
                if is_dir || !matches_filter_category(name, cat) {
                    return false;
                }
            }
        }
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

#[inline]
fn matches_filter_category(name: &str, cat: FilterKind) -> bool {
    let Some((_, ext_raw)) = name.rsplit_once('.') else {
        return false;
    };
    let ext = ext_raw.to_ascii_lowercase();
    match cat {
        FilterKind::Images => matches!(
            ext.as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "ico" | "heic" | "tiff"
                | "tif" | "avif" | "raw" | "psd"
        ),
        FilterKind::Documents => matches!(
            ext.as_str(),
            "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "odt" | "ods" | "odp"
                | "rtf" | "txt" | "md" | "csv" | "epub"
        ),
        FilterKind::Media => matches!(
            ext.as_str(),
            "mp4" | "mkv" | "mov" | "avi" | "webm" | "wmv" | "mp3" | "wav" | "flac" | "ogg"
                | "m4a" | "aac" | "wma"
        ),
        FilterKind::Archives => matches!(
            ext.as_str(),
            "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" | "iso"
        ),
        FilterKind::Code => matches!(
            ext.as_str(),
            "rs" | "py" | "js" | "ts" | "jsx" | "tsx" | "mjs" | "cjs" | "c" | "h" | "cpp"
                | "hpp" | "cs" | "java" | "kt" | "go" | "rb" | "php" | "sql" | "html" | "htm"
                | "css" | "scss" | "less" | "json" | "toml" | "yaml" | "yml" | "xml" | "sh"
                | "ps1" | "bat" | "dart" | "swift" | "lua"
        ),
        FilterKind::Executables => matches!(
            ext.as_str(),
            "exe" | "msi" | "appx" | "msix" | "bat" | "cmd" | "ps1" | "lnk" | "com"
        ),
        _ => true,
    }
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
    let kind = if pattern.contains('*') || pattern.contains('?') {
        TermKind::Wildcard {
            pattern: if case_sensitive {
                pattern.to_string()
            } else {
                pattern.to_lowercase()
            },
            case_sensitive,
        }
    } else {
        let ascii_only = pattern.is_ascii();
        TermKind::Substring {
            pattern: if case_sensitive {
                pattern.to_string()
            } else {
                pattern.to_lowercase()
            },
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
                name.to_lowercase().contains(pattern.as_str())
            }
        }
        TermKind::Wildcard {
            pattern,
            case_sensitive,
        } => {
            if *case_sensitive {
                wildcard_match(pattern, name)
            } else {
                wildcard_match(pattern, &name.to_lowercase())
            }
        }
    };
    if term.negated {
        !raw
    } else {
        raw
    }
}

#[inline]
fn contains_cs(hay: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    if needle.len() > hay.len() {
        return false;
    }
    let first = needle[0];
    let mut pos = 0;
    while let Some(rel) = memchr(first, &hay[pos..]) {
        let idx = pos + rel;
        if idx + needle.len() > hay.len() {
            return false;
        }
        if &hay[idx..idx + needle.len()] == needle {
            return true;
        }
        pos = idx + 1;
    }
    false
}

#[inline]
fn contains_ascii_ci(hay: &[u8], needle_lower: &[u8]) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    if needle_lower.len() > hay.len() {
        return false;
    }
    let lo = needle_lower[0];
    let hi = lo.to_ascii_uppercase();
    let mut pos = 0;
    while let Some(rel) = if lo == hi {
        memchr(lo, &hay[pos..])
    } else {
        memchr2(lo, hi, &hay[pos..])
    } {
        let idx = pos + rel;
        if idx + needle_lower.len() > hay.len() {
            return false;
        }
        if hay[idx..idx + needle_lower.len()].eq_ignore_ascii_case(needle_lower) {
            return true;
        }
        pos = idx + 1;
    }
    false
}

fn wildcard_match(pat: &str, text: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let t: Vec<char> = text.chars().collect();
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

    let max_threads = std::thread::available_parallelism()
        .map(|n| n.get().min(4))
        .unwrap_or(1);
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
            if let Ok(name) = std::str::from_utf8(bytes) {
                if query.matches(name, entry.is_dir()) {
                    out.push((start + rel) as u32);
                }
            }
        }
    }
}
