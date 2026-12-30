use crate::metadata::{filetime_to_local_str_and_unix, FileMeta};
use file_index_core::ipc::ResultRow;
use file_index_core::text::cmp_natural_folded;
use std::cmp::Ordering;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::sync::mpsc::{self, Receiver, Sender};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, HWND, INVALID_HANDLE_VALUE, LPARAM, WIN32_ERROR, WPARAM,
};
use windows::Win32::Storage::FileSystem::{
    FindClose, FindFirstFileW, FindNextFileW, FILE_ATTRIBUTE_DIRECTORY, WIN32_FIND_DATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_USER};

pub const MAX_INLINE_CHILDREN: usize = 200;
pub const MAX_FOLDER_DEPTH: usize = 32;
pub const DEFAULT_INLINE_VISIBLE: usize = 9;
pub const WM_FOLDER_TREE_READY: u32 = WM_USER + 7;

/// Returns `true` for reserved Windows DOS device names (`CON`, `PRN`, `AUX`, `NUL`,
/// `COM1`..`COM9`, `LPT1`..`LPT9`, with or without extensions) and device prefixes (`\\.\`).
pub fn is_reserved_windows_name(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.starts_with(r"\\.\") {
        return true;
    }
    let stem = trimmed.split('.').next().unwrap_or(trimmed);
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Checks whether drilling into `next_path` would exceed `MAX_FOLDER_DEPTH` or form a cycle.
pub fn can_drill_into(origin_path: &str, parent_stack: &[String], next_path: &str) -> bool {
    if parent_stack.len() >= MAX_FOLDER_DEPTH || next_path.starts_with(r"\\.\") {
        return false;
    }
    let next_norm = next_path.trim_end_matches(['\\', '/']);
    if next_norm.eq_ignore_ascii_case(origin_path.trim_end_matches(['\\', '/'])) {
        return false;
    }
    !parent_stack
        .iter()
        .any(|p| p.trim_end_matches(['\\', '/']).eq_ignore_ascii_case(next_norm))
}

#[derive(Clone, Debug)]
pub struct InlineChildRow {
    pub name: String,
    pub full_path: String,
    pub is_dir: bool,
    pub meta: FileMeta,
}

#[derive(Clone, Debug)]
pub struct ExpandedFolder {
    /// Full path of the `ResultRow` in the main list where this inline accordion is anchored.
    pub origin_full_path: String,
    /// Full path of the directory currently displayed inside the accordion.
    pub parent_full_path: String,
    /// Stack of ancestor folder paths when drilled into subfolders (`empty` at origin).
    pub parent_stack: Vec<String>,
    pub children: Vec<InlineChildRow>,
    pub has_more: bool,
    pub error_msg: Option<String>,
    pub selected_child: Option<usize>,
    pub inline_scroll: usize,
}

impl ExpandedFolder {
    pub fn is_nested(&self) -> bool {
        !self.parent_stack.is_empty()
    }

    pub fn current_folder_label(&self) -> &str {
        self.parent_full_path
            .trim_end_matches(['\\', '/'])
            .rsplit(['\\', '/'])
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.parent_full_path)
    }

    /// Total inline slots occupied below the origin row (`optional back + children + overflow/error`).
    pub fn total_inline_entries(&self) -> usize {
        let back = usize::from(self.is_nested());
        if self.error_msg.is_some() {
            back + 1
        } else {
            back + self.children.len() + usize::from(self.has_more)
        }
    }

    pub fn max_inline_scroll(&self, max_visible: usize) -> usize {
        self.total_inline_entries().saturating_sub(max_visible)
    }

    pub fn ensure_selected_visible(&mut self, max_visible: usize) {
        let Some(sel) = self.selected_child else {
            return;
        };
        let eff_max = max_visible.saturating_sub(usize::from(self.is_nested())).max(1);
        if sel < self.inline_scroll {
            self.inline_scroll = sel;
        } else if sel >= self.inline_scroll + eff_max {
            self.inline_scroll = sel + 1 - eff_max;
        }
        let max_sc = self.children.len().saturating_sub(eff_max);
        if self.inline_scroll > max_sc {
            self.inline_scroll = max_sc;
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum DisplayRow<'a> {
    Result {
        row_idx: usize,
        row: &'a ResultRow,
    },
    InlineBack {
        label: &'a str,
    },
    InlineChild {
        child_idx: usize,
        child: &'a InlineChildRow,
    },
    InlineOverflow {
        parent_path: &'a str,
    },
    InlineInfo {
        message: &'a str,
    },
}

fn join_clean_path(parent: &str, name: &str) -> String {
    if parent.ends_with('\\') || parent.ends_with('/') {
        format!("{parent}{name}")
    } else {
        format!("{parent}\\{name}")
    }
}

/// Projects base `rows` with optional accordion `expanded` children inserted directly
/// below their matching origin row.
pub fn project_rows<'a>(
    rows: &'a [ResultRow],
    expanded: Option<&'a ExpandedFolder>,
    max_inline_visible: usize,
) -> Vec<DisplayRow<'a>> {
    let mut out = Vec::with_capacity(rows.len() + max_inline_visible + 2);
    let max_vis = max_inline_visible.max(1);
    for (row_idx, row) in rows.iter().enumerate() {
        out.push(DisplayRow::Result { row_idx, row });
        if let Some(exp) = expanded {
            let full = join_clean_path(&row.parent_path, &row.name);
            if row.is_dir && full.eq_ignore_ascii_case(&exp.origin_full_path) {
                let mut child_budget = max_vis;
                if exp.is_nested() {
                    out.push(DisplayRow::InlineBack {
                        label: exp.current_folder_label(),
                    });
                    child_budget = child_budget.saturating_sub(1).max(1);
                }
                if let Some(msg) = &exp.error_msg {
                    out.push(DisplayRow::InlineInfo {
                        message: msg.as_str(),
                    });
                } else {
                    let start = exp.inline_scroll.min(exp.children.len());
                    let take_children = exp
                        .children
                        .len()
                        .saturating_sub(start)
                        .min(child_budget);
                    for (offset, child) in exp.children[start..start + take_children]
                        .iter()
                        .enumerate()
                    {
                        out.push(DisplayRow::InlineChild {
                            child_idx: start + offset,
                            child,
                        });
                    }
                    let remaining_slots = child_budget.saturating_sub(take_children);
                    let at_end = start + take_children >= exp.children.len();
                    if exp.has_more && (at_end || remaining_slots > 0) {
                        out.push(DisplayRow::InlineOverflow {
                            parent_path: exp.parent_full_path.as_str(),
                        });
                    }
                }
            }
        }
    }
    out
}

fn extended_search_pattern(parent_path: &str) -> Vec<u16> {
    let trimmed = parent_path.trim_end_matches(['\\', '/']);
    let extended = if trimmed.starts_with(r"\\?\") {
        format!(r"{trimmed}\*")
    } else if let Some(unc) = trimmed.strip_prefix(r"\\") {
        format!(r"\\?\UNC\{unc}\*")
    } else {
        format!(r"\\?\{trimmed}\*")
    };
    OsStr::new(&extended)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

pub enum FolderLoadResult {
    Ready {
        req_id: u64,
        folder: ExpandedFolder,
    },
}

struct FolderLoadRequest {
    req_id: u64,
    origin_path: String,
    parent_path: String,
    parent_stack: Vec<String>,
    access_denied_msg: String,
}

/// Asynchronous directory enumerator using standard user NTFS permissions (`FindFirstFileW`).
pub struct FolderTreeLoader {
    tx: Sender<FolderLoadRequest>,
    pub rx: Receiver<FolderLoadResult>,
}

impl FolderTreeLoader {
    pub fn new(hwnd_raw: usize) -> Self {
        let (tx, req_rx) = mpsc::channel::<FolderLoadRequest>();
        let (res_tx, rx) = mpsc::channel::<FolderLoadResult>();

        std::thread::spawn(move || {
            while let Ok(mut req) = req_rx.recv() {
                while let Ok(newer) = req_rx.try_recv() {
                    req = newer;
                }
                let folder = enumerate_dir_depth1(
                    req.origin_path,
                    &req.parent_path,
                    req.parent_stack,
                    &req.access_denied_msg,
                );
                if res_tx
                    .send(FolderLoadResult::Ready {
                        req_id: req.req_id,
                        folder,
                    })
                    .is_err()
                {
                    break;
                }
                if hwnd_raw != 0 {
                    unsafe {
                        let _ = PostMessageW(
                            HWND(hwnd_raw as *mut _),
                            WM_FOLDER_TREE_READY,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
            }
        });

        Self { tx, rx }
    }

    pub fn request(
        &self,
        req_id: u64,
        origin_path: String,
        parent_path: String,
        parent_stack: Vec<String>,
        access_denied_msg: String,
    ) {
        let _ = self.tx.send(FolderLoadRequest {
            req_id,
            origin_path,
            parent_path,
            parent_stack,
            access_denied_msg,
        });
    }
}

fn enumerate_dir_depth1(
    origin_full_path: String,
    parent_path: &str,
    parent_stack: Vec<String>,
    access_denied_msg: &str,
) -> ExpandedFolder {
    let clean_parent = parent_path.trim_end_matches('\\').to_string();
    let display_parent = if clean_parent.len() == 2 && clean_parent.ends_with(':') {
        format!("{clean_parent}\\")
    } else {
        clean_parent
    };

    let pattern = extended_search_pattern(&display_parent);
    let mut data = WIN32_FIND_DATAW::default();
    let mut children: Vec<InlineChildRow> = Vec::with_capacity(64);
    let mut has_more = false;
    let mut error_msg: Option<String> = None;

    unsafe {
        match FindFirstFileW(PCWSTR(pattern.as_ptr()), &mut data) {
            Ok(handle) if handle != INVALID_HANDLE_VALUE => {
                loop {
                    let len = data
                        .cFileName
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(data.cFileName.len());
                    let name = String::from_utf16_lossy(&data.cFileName[..len]);
                    if name != "." && name != ".." && !is_reserved_windows_name(&name) {
                        if children.len() >= MAX_INLINE_CHILDREN {
                            has_more = true;
                            break;
                        }
                        let is_dir = (data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
                        let (modified, modified_unix) =
                            filetime_to_local_str_and_unix(data.ftLastWriteTime);
                        let (created, _) = filetime_to_local_str_and_unix(data.ftCreationTime);
                        let size_bytes = if is_dir {
                            None
                        } else {
                            Some(((data.nFileSizeHigh as u64) << 32) | (data.nFileSizeLow as u64))
                        };
                        let full_path = join_clean_path(&display_parent, &name);
                        children.push(InlineChildRow {
                            name,
                            full_path,
                            is_dir,
                            meta: FileMeta {
                                modified,
                                modified_unix,
                                created,
                                size_bytes,
                                attrs: data.dwFileAttributes,
                            },
                        });
                    }
                    if FindNextFileW(handle, &mut data).is_err() {
                        break;
                    }
                }
                let _ = FindClose(handle);
            }
            Ok(_) => {}
            Err(e) => {
                if WIN32_ERROR(e.code().0 as u32 & 0xFFFF) == ERROR_ACCESS_DENIED {
                    error_msg = Some(access_denied_msg.to_string());
                }
            }
        }
    }

    children.sort_unstable_by(|a, b| match (a.is_dir, b.is_dir) {
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        _ => cmp_natural_folded(&a.name, &b.name),
    });

    ExpandedFolder {
        origin_full_path,
        parent_full_path: display_parent,
        parent_stack,
        children,
        has_more,
        error_msg,
        selected_child: None,
        inline_scroll: 0,
    }
}
