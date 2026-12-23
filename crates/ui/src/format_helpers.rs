/// Returns a shortened path keeping the drive prefix (e.g. `C:\…\Trabajo\2026`)
/// and the last `max_segments` folders, or the full path if already short.
pub fn short_parent_path(path: &str, max_segments: usize) -> String {
    let trimmed = path.trim_end_matches(['\\', '/']);
    if trimmed.is_empty() {
        return path.to_string();
    }
    let sep = if trimmed.contains('\\') { '\\' } else { '/' };
    let parts: Vec<&str> = trimmed.split(['\\', '/']).filter(|s| !s.is_empty()).collect();
    if parts.len() <= max_segments.saturating_add(1) {
        return path.to_string();
    }
    let tail_start = parts.len().saturating_sub(max_segments);
    let tail = parts[tail_start..].join(&sep.to_string());
    let first = parts[0];
    if first.len() == 2 && first.as_bytes()[0].is_ascii_alphabetic() && first.as_bytes()[1] == b':' {
        format!("{first}{sep}…{sep}{tail}")
    } else {
        format!("…{sep}{tail}")
    }
}

/// Returns a compact uppercase badge label for a file or folder (zero extra RAM).
pub fn file_type_badge(name: &str, is_dir: bool) -> String {
    if is_dir {
        return "DIR".to_string();
    }
    if let Some((_, ext)) = name.rsplit_once('.') {
        let len = ext.len();
        if (1..=4).contains(&len) && ext.chars().all(|c| c.is_ascii_alphanumeric()) {
            return ext.to_ascii_uppercase();
        }
        if len > 4 && ext.chars().all(|c| c.is_ascii_alphanumeric()) {
            return ext[..4].to_ascii_uppercase();
        }
    }
    "FILE".to_string()
}

/// Formats a Unix timestamp relative to `now_unix`, falling back to `fallback_date` for older files.
pub fn format_relative_time(
    modified_unix: Option<i64>,
    now_unix: i64,
    fallback_date: &str,
    is_es: bool,
) -> String {
    let Some(ts) = modified_unix else {
        return fallback_date.to_string();
    };
    let diff = now_unix.saturating_sub(ts);
    if diff < 0 {
        return fallback_date.to_string();
    }
    if diff < 60 {
        return if is_es {
            "ahora".to_string()
        } else {
            "now".to_string()
        };
    }
    if diff < 3_600 {
        let mins = diff / 60;
        return if is_es {
            format!("hace {mins} min")
        } else {
            format!("{mins}m ago")
        };
    }
    if diff < 86_400 {
        let hrs = diff / 3_600;
        return if is_es {
            format!("hace {hrs} h")
        } else {
            format!("{hrs}h ago")
        };
    }
    if diff < 172_800 {
        return if is_es {
            "ayer".to_string()
        } else {
            "yesterday".to_string()
        };
    }
    if diff < 7 * 86_400 {
        let days = diff / 86_400;
        return if is_es {
            format!("hace {days} d")
        } else {
            format!("{days}d ago")
        };
    }
    // Format "YYYY-MM-DD HH:MM" -> "12 dic 2025" / "12 dic"
    if fallback_date.len() >= 10 {
        let year = &fallback_date[0..4];
        let month = fallback_date[5..7].parse::<usize>().unwrap_or(0);
        let day = fallback_date[8..10].trim_start_matches('0');
        let day = if day.is_empty() { "0" } else { day };
        let months_es = [
            "", "ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sep", "oct", "nov", "dic",
        ];
        let months_en = [
            "", "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        let m_lbl = if is_es {
            months_es.get(month).copied().unwrap_or("")
        } else {
            months_en.get(month).copied().unwrap_or("")
        };
        if !m_lbl.is_empty() {
            return if is_es {
                format!("{day} {m_lbl} {year}")
            } else {
                format!("{m_lbl} {day}, {year}")
            };
        }
    }
    fallback_date.to_string()
}

/// Finds all UTF-8-safe, merged byte ranges inside `name` matching every whitespace-separated
/// token of `query` (case-insensitive).
pub fn find_query_match_ranges(name: &str, query: &str) -> Vec<(usize, usize)> {
    if name.is_empty() || query.is_empty() {
        return Vec::new();
    }
    let name_chars: Vec<(usize, char)> = name.char_indices().collect();
    let name_folded: Vec<char> = name_chars
        .iter()
        .map(|(_, ch)| file_index_core::text::fold_latin_char(*ch))
        .collect();
    let mut ranges: Vec<(usize, usize)> = Vec::new();

    for token in query.split_whitespace() {
        if token.is_empty()
            || token == "|"
            || token.starts_with('!')
            || token.contains(':')
            || token.contains('\\')
            || token.contains('/')
        {
            continue;
        }
        let cleaned = token.trim_matches(|c| c == '"' || c == '*' || c == '?');
        let needle_chars: Vec<char> = cleaned
            .chars()
            .map(file_index_core::text::fold_latin_char)
            .collect();
        if needle_chars.is_empty() || name_folded.len() < needle_chars.len() {
            continue;
        }
        let mut i = 0;
        while i <= name_folded.len() - needle_chars.len() {
            if name_folded[i..i + needle_chars.len()] == needle_chars[..] {
                let start = name_chars[i].0;
                let end = if i + needle_chars.len() < name_chars.len() {
                    name_chars[i + needle_chars.len()].0
                } else {
                    name.len()
                };
                ranges.push((start, end));
                i += needle_chars.len();
            } else {
                i += 1;
            }
        }
    }

    if ranges.len() <= 1 {
        return ranges;
    }
    ranges.sort_unstable_by_key(|&(s, e)| (s, e));
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
    for (s, e) in ranges {
        if let Some(last) = merged.last_mut() {
            if s <= last.1 {
                last.1 = last.1.max(e);
                continue;
            }
        }
        merged.push((s, e));
    }
    merged
}
