//! Shared zero-dependency text folding, byte search, and natural Unicode comparison
//! used across `file-index-core`, `ntfs-index-service`, and `desktop-search-ui`.

use memchr::{memchr, memchr2};
use std::cmp::Ordering;

/// Folds a single Unicode character to lowercase and strips common Latin diacritics
/// so searches like `album`, `imagenes`, or `nino` match `Álbum`, `Imágenes`, and `niño`.
#[inline]
pub fn fold_latin_char(ch: char) -> char {
    match ch {
        'á' | 'à' | 'ä' | 'â' | 'ã' | 'å' | 'Á' | 'À' | 'Ä' | 'Â' | 'Ã' | 'Å' => 'a',
        'é' | 'è' | 'ë' | 'ê' | 'É' | 'È' | 'Ë' | 'Ê' => 'e',
        'í' | 'ì' | 'ï' | 'î' | 'Í' | 'Ì' | 'Ï' | 'Î' => 'i',
        'ó' | 'ò' | 'ö' | 'ô' | 'õ' | 'Ó' | 'Ò' | 'Ö' | 'Ô' | 'Õ' => 'o',
        'ú' | 'ù' | 'ü' | 'û' | 'Ú' | 'Ù' | 'Ü' | 'Û' => 'u',
        'ñ' | 'Ñ' => 'n',
        'ç' | 'Ç' => 'c',
        c if c.is_ascii() => (c as u8).to_ascii_lowercase() as char,
        c => c.to_lowercase().next().unwrap_or(c),
    }
}

/// Writes the lowercase, diacritic-folded representation of `s` into reusable buffer `out`.
#[inline]
pub fn fold_to_buf(s: &str, out: &mut String) {
    out.clear();
    out.reserve(s.len());
    for ch in s.chars() {
        out.push(fold_latin_char(ch));
    }
}

/// Returns the monotonic primary sort bucket for the first character of `s`
/// (matching `cmp_natural_folded`). Digits share bucket `'0'` so numeric runs
/// are never pruned prematurely.
#[inline]
pub fn first_sort_key(s: &str) -> u32 {
    match s.as_bytes().first() {
        None => 0,
        Some(&b) if b.is_ascii() => {
            if b.is_ascii_digit() {
                b'0' as u32
            } else {
                b.to_ascii_lowercase() as u32
            }
        }
        Some(_) => match s.chars().next() {
            None => 0,
            Some(ch) => {
                let f = fold_latin_char(ch);
                if f.is_ascii_digit() {
                    b'0' as u32
                } else {
                    f as u32
                }
            }
        },
    }
}

/// Allocation-free case-sensitive substring search using SIMD `memchr`.
#[inline]
pub fn contains_cs(hay: &[u8], needle: &[u8]) -> bool {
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

/// Allocation-free ASCII case-insensitive substring search using SIMD `memchr2`.
#[inline]
pub fn contains_ascii_ci(hay: &[u8], needle_lower: &[u8]) -> bool {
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

/// Zero-allocation natural, diacritic-folded, case-insensitive Unicode comparison.
/// Places `Álbum` with `A` and compares numeric runs by value (`file2` < `file10`).
pub fn cmp_natural_folded(a: &str, b: &str) -> Ordering {
    let mut ia = a.chars().peekable();
    let mut ib = b.chars().peekable();

    loop {
        match (ia.peek().copied(), ib.peek().copied()) {
            (None, None) => break,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(ca), Some(cb)) if ca.is_ascii_digit() && cb.is_ascii_digit() => {
                // Skip leading zeros first, then compare significant digit run lengths and values
                let mut za = 0usize;
                let mut zb = 0usize;
                while ia.peek() == Some(&'0') {
                    za += 1;
                    ia.next();
                }
                while ib.peek() == Some(&'0') {
                    zb += 1;
                    ib.next();
                }
                let mut la = 0usize;
                let mut lb = 0usize;
                let mut first_diff = Ordering::Equal;
                loop {
                    let da = ia.peek().copied().filter(|c| c.is_ascii_digit());
                    let db = ib.peek().copied().filter(|c| c.is_ascii_digit());
                    match (da, db) {
                        (Some(xa), Some(xb)) => {
                            ia.next();
                            ib.next();
                            la += 1;
                            lb += 1;
                            if first_diff == Ordering::Equal {
                                first_diff = xa.cmp(&xb);
                            }
                        }
                        (Some(_), None) => {
                            while ia.peek().is_some_and(|c| c.is_ascii_digit()) {
                                ia.next();
                                la += 1;
                            }
                            break;
                        }
                        (None, Some(_)) => {
                            while ib.peek().is_some_and(|c| c.is_ascii_digit()) {
                                ib.next();
                                lb += 1;
                            }
                            break;
                        }
                        (None, None) => break,
                    }
                }
                let ord = la.cmp(&lb).then(first_diff).then_with(|| zb.cmp(&za));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (Some(ca), Some(cb)) => {
                ia.next();
                ib.next();
                let ord = fold_latin_char(ca).cmp(&fold_latin_char(cb));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
    }
    a.cmp(b)
}
