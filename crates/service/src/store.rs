use crate::ntfs_parse::{
    frn_record_num, is_extend_record, is_internal_ntfs_metadata, UsnAction,
};
use file_index_core::format::{
    read_mft_map, write_index, write_mft_map, Entry, FormatError, IndexBuildInput, MftMap,
    MftMapData, MmapIndex, SparseMftEntry, DENSE_EMPTY_SENTINEL, ENTRY_FLAG_DIR, MAX_PATH_DEPTH,
    ROOT_PARENT_IDX,
};
use file_index_core::ipc::{FilterKind, ResultRow, SortColumn, SortOrder};
use file_index_core::query::{scan_mmap_index, PathScratch, Query, TermKind};
use file_index_core::relevance::{score_path_for_query, QueryScorer, MAX_LOCATION_BONUS};
use file_index_core::text::{cmp_natural_folded, contains_ascii_ci, first_sort_key, fold_to_buf};
use std::cmp::Ordering as CmpOrdering;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const COMPACT_SOFT_DELTAS: usize = 4_000;
pub const COMPACT_HARD_DELTAS: usize = 50_000;
pub const COMPACT_IDLE_SECS: u64 = 60;

#[derive(Clone, Debug)]
pub struct RawMftItem {
    pub frn: u64,
    pub parent_frn: u64,
    pub name: String,
    pub is_dir: bool,
}

#[derive(Clone, Debug)]
struct DeltaEntry {
    frn: u64,
    delta_idx: u32,
    parent_frn: u64,
    name: String,
    is_dir: bool,
}

pub struct VolumeStore {
    pub drive_letter: u8,
    pub volume_guid: [u8; 16],
    pub index_path: PathBuf,
    pub mft_map_path: PathBuf,
    pub usn_journal_id: u64,
    pub last_usn: i64,
    pub index: MmapIndex,
    pub mft_map: MftMap,
    deleted_base: HashSet<u32>,
    deltas: HashMap<u64, DeltaEntry>,
    next_delta_idx: u32,
    delta_idx_to_frn: HashMap<u32, u64>,
    excluded_extend_frns: HashSet<u64>,
    delta_ops_since_compact: usize,
    last_delta_at: Option<Instant>,
}

impl VolumeStore {
    pub fn guid_hex(guid: &[u8; 16]) -> String {
        let mut s = String::with_capacity(32);
        for b in guid {
            s.push_str(&format!("{b:02x}"));
        }
        s
    }

    pub fn paths_for(data_dir: &Path, guid: &[u8; 16]) -> (PathBuf, PathBuf) {
        let hex = Self::guid_hex(guid);
        (
            data_dir.join(format!("index_{hex}.bin")),
            data_dir.join(format!("mft_map_{hex}.bin")),
        )
    }

    /// Loads persisted `index_{guid}.bin` and `mft_map_{guid}.bin`, verifying that
    /// `(usn_journal_id, last_usn)` match across both files.
    pub fn open_persisted(
        data_dir: &Path,
        volume_guid: [u8; 16],
    ) -> Result<Option<Self>, FormatError> {
        let (index_path, mft_map_path) = Self::paths_for(data_dir, &volume_guid);
        if !index_path.exists() || !mft_map_path.exists() {
            return Ok(None);
        }
        let index = match MmapIndex::open(&index_path) {
            Ok(i) => i,
            Err(_) => {
                let _ = std::fs::remove_file(&index_path);
                let _ = std::fs::remove_file(&mft_map_path);
                return Ok(None);
            }
        };
        let mft_map = match read_mft_map(&mft_map_path) {
            Ok(m) => m,
            Err(_) => {
                drop(index);
                let _ = std::fs::remove_file(&index_path);
                let _ = std::fs::remove_file(&mft_map_path);
                return Ok(None);
            }
        };
        if index.header().usn_journal_id != mft_map.usn_journal_id
            || index.header().last_usn != mft_map.last_usn
        {
            drop(index);
            let _ = std::fs::remove_file(&index_path);
            let _ = std::fs::remove_file(&mft_map_path);
            return Ok(None);
        }

        let hdr = *index.header();
        Ok(Some(Self {
            drive_letter: hdr.drive_letter,
            volume_guid: hdr.volume_guid,
            index_path,
            mft_map_path,
            usn_journal_id: hdr.usn_journal_id,
            last_usn: hdr.last_usn,
            index,
            mft_map,
            deleted_base: HashSet::new(),
            deltas: HashMap::new(),
            next_delta_idx: 0,
            delta_idx_to_frn: HashMap::new(),
            excluded_extend_frns: HashSet::new(),
            delta_ops_since_compact: 0,
            last_delta_at: None,
        }))
    }

    /// Builds a fresh per-volume store from a two-pass MFT enumeration.
    pub fn build_from_items(
        data_dir: &Path,
        drive_letter: u8,
        volume_guid: [u8; 16],
        usn_journal_id: u64,
        last_usn: i64,
        root_frn: u64,
        items: &[RawMftItem],
    ) -> Result<Self, FormatError> {
        std::fs::create_dir_all(data_dir)?;
        let (index_path, mft_map_path) = Self::paths_for(data_dir, &volume_guid);

        // Pass 0: collect `$Extend` (record 11) and all of its descendants so internal
        // NTFS metadata (`$UsnJrnl`, `$ObjId`, `$Quota`, `$RmMetadata`, `$TxfLog`, etc.)
        // is never grafted onto the volume root while legitimate `$`-prefixed user files stay.
        let excluded_extend_frns = collect_extend_frns(items);

        // Pass 1: assign entry indices (0 reserved for root)
        let mut frn_to_idx: HashMap<u64, u32> = HashMap::with_capacity(items.len() + 1);
        frn_to_idx.insert(root_frn, 0);
        let mut next_idx: u32 = 1;
        for item in items {
            if item.frn == root_frn
                || is_internal_ntfs_metadata(item.frn, &item.name)
                || excluded_extend_frns.contains(&item.frn)
            {
                continue;
            }
            if frn_to_idx.entry(item.frn).or_insert(next_idx) == &mut next_idx {
                next_idx += 1;
            }
        }

        // Pass 2: build entries + names_blob
        let mut entries: Vec<Entry> = Vec::with_capacity(next_idx as usize);
        let mut names_blob: Vec<u8> = Vec::with_capacity(items.len() * 24 + 16);
        entries.push(Entry {
            parent_idx: ROOT_PARENT_IDX,
            name_offset: 0,
            name_len: 0,
            flags: ENTRY_FLAG_DIR,
        });
        names_blob.push(0);

        let mut seen = HashSet::with_capacity(next_idx as usize);
        seen.insert(root_frn);

        for item in items {
            if is_internal_ntfs_metadata(item.frn, &item.name)
                || excluded_extend_frns.contains(&item.frn)
                || !seen.insert(item.frn)
            {
                continue;
            }
            let parent_idx = frn_to_idx
                .get(&item.parent_frn)
                .copied()
                .unwrap_or(0);
            let off = names_blob.len() as u32;
            let name_bytes = item.name.as_bytes();
            let capped_len = name_bytes.len().min(u16::MAX as usize);
            names_blob.extend_from_slice(&name_bytes[..capped_len]);
            names_blob.push(0);
            entries.push(Entry {
                parent_idx,
                name_offset: off,
                name_len: capped_len as u16,
                flags: if item.is_dir { ENTRY_FLAG_DIR } else { 0 },
            });
        }

        let mft_map = build_mft_map(&frn_to_idx, usn_journal_id, last_usn);

        write_index(
            &index_path,
            &IndexBuildInput {
                volume_guid,
                usn_journal_id,
                last_usn,
                root_entry_idx: 0,
                drive_letter,
                entries: &entries,
                names_blob: &names_blob,
            },
        )?;
        write_mft_map(&mft_map_path, &mft_map)?;

        let index = MmapIndex::open(&index_path)?;
        Ok(Self {
            drive_letter,
            volume_guid,
            index_path,
            mft_map_path,
            usn_journal_id,
            last_usn,
            index,
            mft_map,
            deleted_base: HashSet::new(),
            deltas: HashMap::new(),
            next_delta_idx: 0,
            delta_idx_to_frn: HashMap::new(),
            excluded_extend_frns,
            delta_ops_since_compact: 0,
            last_delta_at: None,
        })
    }

    pub fn total_entries(&self) -> u64 {
        let base = self.index.header().entry_count as usize;
        let active_base = base.saturating_sub(self.deleted_base.len());
        (active_base + self.deltas.len()) as u64
    }

    pub fn apply_usn(
        &mut self,
        action: UsnAction,
        frn: u64,
        parent_frn: u64,
        name: String,
        is_dir: bool,
        usn: i64,
    ) {
        if usn > self.last_usn {
            self.last_usn = usn;
        }
        let parent_is_extend =
            is_extend_record(parent_frn) || self.excluded_extend_frns.contains(&parent_frn);
        if is_internal_ntfs_metadata(frn, &name)
            || parent_is_extend
            || self.excluded_extend_frns.contains(&frn)
        {
            if parent_is_extend && action != UsnAction::Delete {
                self.excluded_extend_frns.insert(frn);
            }
            return;
        }
        match action {
            UsnAction::Delete => {
                if let Some(old) = self.deltas.remove(&frn) {
                    self.delta_idx_to_frn.remove(&old.delta_idx);
                }
                if let Some(base_idx) = self.mft_map.lookup(frn) {
                    self.deleted_base.insert(base_idx);
                }
            }
            UsnAction::Create | UsnAction::Rename => {
                if let Some(base_idx) = self.mft_map.lookup(frn) {
                    self.deleted_base.insert(base_idx);
                }
                let delta_idx = match self.deltas.get(&frn) {
                    Some(existing) => existing.delta_idx,
                    None => {
                        let idx = self.next_delta_idx;
                        self.next_delta_idx = self.next_delta_idx.saturating_add(1);
                        self.delta_idx_to_frn.insert(idx, frn);
                        idx
                    }
                };
                self.deltas.insert(
                    frn,
                    DeltaEntry {
                        frn,
                        delta_idx,
                        parent_frn,
                        name,
                        is_dir,
                    },
                );
            }
        }
        self.delta_ops_since_compact += 1;
        self.last_delta_at = Some(Instant::now());
    }

    pub fn should_compact(&self) -> bool {
        if self.delta_ops_since_compact >= COMPACT_HARD_DELTAS {
            return true;
        }
        if self.delta_ops_since_compact >= COMPACT_SOFT_DELTAS {
            if let Some(t) = self.last_delta_at {
                return t.elapsed() >= Duration::from_secs(COMPACT_IDLE_SECS);
            }
        }
        false
    }

    /// Compacts base `MmapIndex` + in-memory deltas into fresh `index_{guid}.bin`
    /// and `mft_map_{guid}.bin`, then remaps atomically.
    pub fn compact(&mut self) -> Result<(), FormatError> {
        if self.delta_ops_since_compact == 0 {
            return Ok(());
        }
        // Build reverse map from base entry_idx -> frn from mft_map
        let base_count = self.index.entries().len();
        let mut idx_to_frn = vec![0u64; base_count];
        match &self.mft_map.data {
            MftMapData::Dense { indices, seqs } => {
                for (rec, (&idx, &seq)) in indices.iter().zip(seqs.iter()).enumerate() {
                    if idx != DENSE_EMPTY_SENTINEL && (idx as usize) < base_count {
                        idx_to_frn[idx as usize] = ((seq as u64) << 48) | (rec as u64);
                    }
                }
            }
            MftMapData::Sparse { entries } => {
                for e in entries {
                    if (e.entry_idx as usize) < base_count {
                        idx_to_frn[e.entry_idx as usize] = e.frn;
                    }
                }
            }
        }

        let root_frn = idx_to_frn.first().copied().unwrap_or(5);
        let mut items: Vec<RawMftItem> =
            Vec::with_capacity(base_count.saturating_sub(self.deleted_base.len()) + self.deltas.len());

        for (i, entry) in self.index.entries().iter().enumerate() {
            let idx = i as u32;
            if idx == 0 || self.deleted_base.contains(&idx) {
                continue;
            }
            let frn = idx_to_frn[i];
            if frn == 0 {
                continue;
            }
            let parent_frn = if entry.parent_idx == ROOT_PARENT_IDX {
                root_frn
            } else {
                idx_to_frn
                    .get(entry.parent_idx as usize)
                    .copied()
                    .unwrap_or(root_frn)
            };
            let name = self.index.entry_name(idx).unwrap_or("").to_string();
            items.push(RawMftItem {
                frn,
                parent_frn,
                name,
                is_dir: entry.is_dir(),
            });
        }

        for d in self.deltas.values() {
            items.push(RawMftItem {
                frn: d.frn,
                parent_frn: d.parent_frn,
                name: d.name.clone(),
                is_dir: d.is_dir,
            });
        }

        let data_dir = self
            .index_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        let drive_letter = self.drive_letter;
        let volume_guid = self.volume_guid;
        let usn_journal_id = self.usn_journal_id;
        let last_usn = self.last_usn;

        // Release old mmap before replacing file on Windows
        let temp_empty_path = self.index_path.with_extension("old_placeholder");
        let _ = write_index(
            &temp_empty_path,
            &IndexBuildInput {
                volume_guid,
                usn_journal_id,
                last_usn,
                root_entry_idx: 0,
                drive_letter,
                entries: &[],
                names_blob: &[],
            },
        );
        if let Ok(placeholder) = MmapIndex::open(&temp_empty_path) {
            self.index = placeholder;
        }

        let rebuilt = Self::build_from_items(
            &data_dir,
            drive_letter,
            volume_guid,
            usn_journal_id,
            last_usn,
            root_frn,
            &items,
        )?;
        *self = rebuilt;
        let _ = std::fs::remove_file(&temp_empty_path);
        Ok(())
    }

    fn reconstruct_delta_parent_path(&self, mut parent_frn: u64, out: &mut String) {
        out.clear();
        let mut parts: Vec<String> = Vec::with_capacity(8);
        let mut depth = 0usize;
        while depth < MAX_PATH_DEPTH {
            if let Some(delta) = self.deltas.get(&parent_frn) {
                if !delta.name.is_empty() {
                    parts.push(delta.name.clone());
                }
                if delta.parent_frn == parent_frn {
                    break;
                }
                parent_frn = delta.parent_frn;
                depth += 1;
            } else if let Some(base_idx) = self.mft_map.lookup(parent_frn) {
                let mut base_path = String::new();
                if base_idx == 0 {
                    base_path.push(self.drive_letter as char);
                    base_path.push_str(":\\");
                } else {
                    self.index.reconstruct_parent_path(base_idx, &mut base_path);
                    if let Some(n) = self.index.entry_name(base_idx) {
                        if !n.is_empty() {
                            if !base_path.ends_with('\\') {
                                base_path.push('\\');
                            }
                            base_path.push_str(n);
                        }
                    }
                }
                out.push_str(&base_path);
                for p in parts.iter().rev() {
                    if !out.ends_with('\\') {
                        out.push('\\');
                    }
                    out.push_str(p);
                }
                return;
            } else {
                break;
            }
        }
        out.push(self.drive_letter as char);
        out.push(':');
        if parts.is_empty() {
            out.push('\\');
        } else {
            for p in parts.iter().rev() {
                out.push('\\');
                out.push_str(p);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn query_rows(
        &self,
        query: &Query,
        omit_lower: &[String],
        gen_id: u64,
        active_gen: &AtomicU64,
        skip: &mut u64,
        take_remaining: &mut usize,
        rows_out: &mut Vec<ResultRow>,
    ) -> (u64, bool) {
        let mut parent_buf = String::with_capacity(128);
        let has_omit = !omit_lower.is_empty();

        if query.is_empty() {
            let base_entries = self.index.entries();
            let base_len = base_entries.len() as u32;
            // O(1) fast-path when no omissions and no deleted base tombstones exist
            if !has_omit && self.deleted_base.is_empty() {
                let base_total = (base_entries.len().saturating_sub(1)) as u64;
                if *skip >= base_total {
                    *skip -= base_total;
                } else {
                    let start_idx = (*skip as usize) + 1;
                    *skip = 0;
                    let end_idx = (start_idx + *take_remaining).min(base_entries.len());
                    for (idx_usize, entry) in
                        base_entries.iter().enumerate().take(end_idx).skip(start_idx)
                    {
                        let idx = idx_usize as u32;
                        if let Some(name) = self.index.entry_name(idx) {
                            self.index.reconstruct_parent_path(idx, &mut parent_buf);
                            rows_out.push(ResultRow {
                                drive: self.drive_letter,
                                entry_idx: idx,
                                name: name.to_string(),
                                parent_path: parent_buf.clone(),
                                is_dir: entry.is_dir(),
                            });
                            *take_remaining -= 1;
                        }
                    }
                }
                let delta_total = self.deltas.len() as u64;
                if *skip >= delta_total {
                    *skip -= delta_total;
                } else if *take_remaining > 0 {
                    let d_skip = *skip as usize;
                    *skip = 0;
                    for d in self.deltas.values().skip(d_skip) {
                        if *take_remaining == 0 {
                            break;
                        }
                        self.reconstruct_delta_parent_path(d.parent_frn, &mut parent_buf);
                        rows_out.push(ResultRow {
                            drive: self.drive_letter,
                            entry_idx: base_len.saturating_add(d.delta_idx),
                            name: d.name.clone(),
                            parent_path: parent_buf.clone(),
                            is_dir: d.is_dir,
                        });
                        *take_remaining -= 1;
                    }
                }
                return (base_total + delta_total, false);
            }

            let mut matched = 0u64;
            for (i, entry) in base_entries.iter().enumerate() {
                let idx = i as u32;
                if idx == 0 || self.deleted_base.contains(&idx) {
                    continue;
                }
                if has_omit {
                    let Some(name) = self.index.entry_name(idx) else {
                        continue;
                    };
                    self.index.reconstruct_parent_path(idx, &mut parent_buf);
                    if is_omitted(name, &parent_buf, omit_lower) {
                        continue;
                    }
                    matched += 1;
                    if *skip > 0 {
                        *skip -= 1;
                        continue;
                    }
                    if *take_remaining > 0 {
                        rows_out.push(ResultRow {
                            drive: self.drive_letter,
                            entry_idx: idx,
                            name: name.to_string(),
                            parent_path: parent_buf.clone(),
                            is_dir: entry.is_dir(),
                        });
                        *take_remaining -= 1;
                    }
                } else {
                    matched += 1;
                    if *skip > 0 {
                        *skip -= 1;
                        continue;
                    }
                    if *take_remaining > 0 {
                        if let Some(name) = self.index.entry_name(idx) {
                            self.index.reconstruct_parent_path(idx, &mut parent_buf);
                            rows_out.push(ResultRow {
                                drive: self.drive_letter,
                                entry_idx: idx,
                                name: name.to_string(),
                                parent_path: parent_buf.clone(),
                                is_dir: entry.is_dir(),
                            });
                            *take_remaining -= 1;
                        }
                    }
                }
            }
            for d in self.deltas.values() {
                if has_omit {
                    self.reconstruct_delta_parent_path(d.parent_frn, &mut parent_buf);
                    if is_omitted(&d.name, &parent_buf, omit_lower) {
                        continue;
                    }
                }
                matched += 1;
                if *skip > 0 {
                    *skip -= 1;
                    continue;
                }
                if *take_remaining > 0 {
                    if !has_omit {
                        self.reconstruct_delta_parent_path(d.parent_frn, &mut parent_buf);
                    }
                    rows_out.push(ResultRow {
                        drive: self.drive_letter,
                        entry_idx: base_len.saturating_add(d.delta_idx),
                        name: d.name.clone(),
                        parent_path: parent_buf.clone(),
                        is_dir: d.is_dir,
                    });
                    *take_remaining -= 1;
                }
            }
            return (matched, false);
        }

        let entries = self.index.entries();
        let base_len = entries.len() as u32;
        let has_path = query.has_path_clauses();

        // Direct streaming path for path-only queries (avoids allocating an 8 MB Vec<u32> of
        // all volume indices and memoizes directory matches by `parent_idx`).
        if has_path && !query.has_name_terms() {
            let mut matched = 0u64;
            let simple_path = extract_simple_positive_path(query);
            let mut dir_cache: HashMap<u32, u8> = HashMap::new();
            let mut last_parent = u32::MAX;
            let mut last_parent_buf = String::with_capacity(128);
            let mut path_scratch = PathScratch::with_capacity(192);
            let mut fold_scratch = String::with_capacity(128);
            let mut omit_scratch = String::with_capacity(128);

            for (i, entry) in entries.iter().enumerate().skip(1) {
                if (i & 0xFFFF) == 0 && active_gen.load(Ordering::Relaxed) != gen_id {
                    return (0, true);
                }
                let idx = i as u32;
                if self.deleted_base.contains(&idx) {
                    continue;
                }
                let Some(name) = self.index.entry_name(idx) else {
                    continue;
                };
                let is_dir = entry.is_dir();
                if !query.matches_name_prefilter(name, is_dir) {
                    continue;
                }
                let p_idx = entry.parent_idx;
                let mut parent_loaded = false;
                if let Some((pat, pat_tail)) = simple_path {
                    let state = *dir_cache.entry(p_idx).or_insert_with(|| {
                        if last_parent != p_idx {
                            self.index.reconstruct_parent_path(idx, &mut last_parent_buf);
                            last_parent = p_idx;
                        }
                        parent_loaded = true;
                        classify_dir_for_simple_path(&last_parent_buf, pat, &mut fold_scratch)
                    });
                    if state == DIR_STATE_NO_MATCH {
                        // Only check full path if `name` could complete a relative tail
                        if let Some(tail) = pat_tail {
                            fold_to_buf(name, &mut fold_scratch);
                            if !fold_scratch.contains(tail) {
                                continue;
                            }
                        } else {
                            continue;
                        }
                    }
                    if !parent_loaded && last_parent != p_idx {
                        self.index.reconstruct_parent_path(idx, &mut last_parent_buf);
                        last_parent = p_idx;
                    }
                    if state != DIR_STATE_ALL_CHILDREN_MATCH
                        && !query.matches_entry_with_scratch(
                            self.drive_letter,
                            &last_parent_buf,
                            name,
                            is_dir,
                            &mut path_scratch,
                        )
                    {
                        continue;
                    }
                } else {
                    if last_parent != p_idx {
                        self.index.reconstruct_parent_path(idx, &mut last_parent_buf);
                        last_parent = p_idx;
                    }
                    if !query.matches_entry_with_scratch(
                        self.drive_letter,
                        &last_parent_buf,
                        name,
                        is_dir,
                        &mut path_scratch,
                    ) {
                        continue;
                    }
                }
                if has_omit && is_omitted_buf(name, &last_parent_buf, omit_lower, &mut omit_scratch)
                {
                    continue;
                }
                matched += 1;
                if *skip > 0 {
                    *skip -= 1;
                    continue;
                }
                if *take_remaining > 0 {
                    rows_out.push(ResultRow {
                        drive: self.drive_letter,
                        entry_idx: idx,
                        name: name.to_string(),
                        parent_path: last_parent_buf.clone(),
                        is_dir,
                    });
                    *take_remaining -= 1;
                }
            }
            for d in self.deltas.values() {
                if !query.matches_name_prefilter(&d.name, d.is_dir) {
                    continue;
                }
                self.reconstruct_delta_parent_path(d.parent_frn, &mut parent_buf);
                if !query.matches_entry(self.drive_letter, &parent_buf, &d.name, d.is_dir) {
                    continue;
                }
                if has_omit && is_omitted(&d.name, &parent_buf, omit_lower) {
                    continue;
                }
                matched += 1;
                if *skip > 0 {
                    *skip -= 1;
                    continue;
                }
                if *take_remaining > 0 {
                    rows_out.push(ResultRow {
                        drive: self.drive_letter,
                        entry_idx: base_len.saturating_add(d.delta_idx),
                        name: d.name.clone(),
                        parent_path: parent_buf.clone(),
                        is_dir: d.is_dir,
                    });
                    *take_remaining -= 1;
                }
            }
            return (matched, false);
        }

        let scan = scan_mmap_index(&self.index, query, gen_id, active_gen);
        if scan.cancelled {
            return (0, true);
        }
        if has_omit || has_path {
            let mut matched = 0u64;
            for idx in scan.matches {
                if idx == 0 || self.deleted_base.contains(&idx) {
                    continue;
                }
                let Some(name) = self.index.entry_name(idx) else {
                    continue;
                };
                let is_dir = entries[idx as usize].is_dir();
                self.index.reconstruct_parent_path(idx, &mut parent_buf);
                if has_path && !query.matches_entry(self.drive_letter, &parent_buf, name, is_dir) {
                    continue;
                }
                if has_omit && is_omitted(name, &parent_buf, omit_lower) {
                    continue;
                }
                matched += 1;
                if *skip > 0 {
                    *skip -= 1;
                    continue;
                }
                if *take_remaining > 0 {
                    rows_out.push(ResultRow {
                        drive: self.drive_letter,
                        entry_idx: idx,
                        name: name.to_string(),
                        parent_path: parent_buf.clone(),
                        is_dir,
                    });
                    *take_remaining -= 1;
                }
            }
            for d in self.deltas.values() {
                if query.matches_name_prefilter(&d.name, d.is_dir) {
                    self.reconstruct_delta_parent_path(d.parent_frn, &mut parent_buf);
                    if has_path
                        && !query.matches_entry(self.drive_letter, &parent_buf, &d.name, d.is_dir)
                    {
                        continue;
                    }
                    if has_omit && is_omitted(&d.name, &parent_buf, omit_lower) {
                        continue;
                    }
                    matched += 1;
                    if *skip > 0 {
                        *skip -= 1;
                        continue;
                    }
                    if *take_remaining > 0 {
                        rows_out.push(ResultRow {
                            drive: self.drive_letter,
                            entry_idx: base_len.saturating_add(d.delta_idx),
                            name: d.name.clone(),
                            parent_path: parent_buf.clone(),
                            is_dir: d.is_dir,
                        });
                        *take_remaining -= 1;
                    }
                }
            }
            return (matched, false);
        }

        let mut matched = 0u64;
        for idx in scan.matches {
            if idx == 0 || self.deleted_base.contains(&idx) {
                continue;
            }
            matched += 1;
            if *skip > 0 {
                *skip -= 1;
                continue;
            }
            if *take_remaining > 0 {
                if let Some(name) = self.index.entry_name(idx) {
                    self.index.reconstruct_parent_path(idx, &mut parent_buf);
                    rows_out.push(ResultRow {
                        drive: self.drive_letter,
                        entry_idx: idx,
                        name: name.to_string(),
                        parent_path: parent_buf.clone(),
                        is_dir: entries[idx as usize].is_dir(),
                    });
                    *take_remaining -= 1;
                }
            }
        }
        for d in self.deltas.values() {
            if query.matches(&d.name, d.is_dir) {
                matched += 1;
                if *skip > 0 {
                    *skip -= 1;
                    continue;
                }
                if *take_remaining > 0 {
                    self.reconstruct_delta_parent_path(d.parent_frn, &mut parent_buf);
                    rows_out.push(ResultRow {
                        drive: self.drive_letter,
                        entry_idx: base_len.saturating_add(d.delta_idx),
                        name: d.name.clone(),
                        parent_path: parent_buf.clone(),
                        is_dir: d.is_dir,
                    });
                    *take_remaining -= 1;
                }
            }
        }
        (matched, false)
    }

    /// Streaming Top-K relevance scan: evaluates ALL matches (no 8,192 cutoff) and
    /// prunes candidates using `score_name_only` + `MAX_LOCATION_BONUS` BEFORE
    /// reconstructing `parent_path`. Zero persistent RAM.
    #[allow(clippy::too_many_arguments)]
    fn query_top_k_relevance(
        &self,
        query: &Query,
        scorer: &QueryScorer,
        omit_lower: &[String],
        gen_id: u64,
        active_gen: &AtomicU64,
        k: usize,
        heap: &mut BinaryHeap<MinScoredRow>,
    ) -> (u64, bool) {
        let scan = scan_mmap_index(&self.index, query, gen_id, active_gen);
        if scan.cancelled {
            return (0, true);
        }
        let entries = self.index.entries();
        let base_len = entries.len() as u32;
        let has_omit = !omit_lower.is_empty();
        let has_path = query.has_path_clauses();
        let explicit_path_scope = query.has_positive_path_clause();
        let mut parent_buf = String::with_capacity(128);
        let mut path_scratch = PathScratch::with_capacity(192);
        let mut score_scratch = String::with_capacity(64);
        let mut omit_scratch = String::with_capacity(128);
        let mut last_parent_idx = u32::MAX;
        let mut matched = 0u64;

        for idx in scan.matches {
            if idx == 0 || self.deleted_base.contains(&idx) {
                continue;
            }
            let Some(name) = self.index.entry_name(idx) else {
                continue;
            };
            let entry = &entries[idx as usize];
            let is_dir = entry.is_dir();
            if has_omit || has_path {
                if last_parent_idx != entry.parent_idx {
                    self.index.reconstruct_parent_path(idx, &mut parent_buf);
                    last_parent_idx = entry.parent_idx;
                }
                if has_path
                    && !query.matches_entry_with_scratch(
                        self.drive_letter,
                        &parent_buf,
                        name,
                        is_dir,
                        &mut path_scratch,
                    )
                {
                    continue;
                }
                if has_omit && is_omitted_buf(name, &parent_buf, omit_lower, &mut omit_scratch) {
                    continue;
                }
                matched += 1;
                let (base_score, _, _) = scorer.score_name(name, is_dir, &mut score_scratch);
                if heap.len() >= k {
                    if let Some(worst) = heap.peek() {
                        if base_score + MAX_LOCATION_BONUS < worst.score {
                            continue;
                        }
                    }
                }
                let (loc_score, _) = score_path_for_query(&parent_buf, explicit_path_scope);
                let total_score = base_score + loc_score;
                push_top_k(heap, k, total_score, self.drive_letter, idx, name, &parent_buf, is_dir);
            } else {
                matched += 1;
                let (base_score, _, _) = scorer.score_name(name, is_dir, &mut score_scratch);
                if heap.len() >= k {
                    if let Some(worst) = heap.peek() {
                        if base_score + MAX_LOCATION_BONUS < worst.score {
                            continue;
                        }
                    }
                }
                if last_parent_idx != entry.parent_idx {
                    self.index.reconstruct_parent_path(idx, &mut parent_buf);
                    last_parent_idx = entry.parent_idx;
                }
                let (loc_score, _) = score_path_for_query(&parent_buf, explicit_path_scope);
                let total_score = base_score + loc_score;
                push_top_k(heap, k, total_score, self.drive_letter, idx, name, &parent_buf, is_dir);
            }
        }

        for d in self.deltas.values() {
            if !query.matches_name_prefilter(&d.name, d.is_dir) {
                continue;
            }
            if has_omit || has_path {
                self.reconstruct_delta_parent_path(d.parent_frn, &mut parent_buf);
                if has_path
                    && !query.matches_entry_with_scratch(
                        self.drive_letter,
                        &parent_buf,
                        &d.name,
                        d.is_dir,
                        &mut path_scratch,
                    )
                {
                    continue;
                }
                if has_omit && is_omitted_buf(&d.name, &parent_buf, omit_lower, &mut omit_scratch) {
                    continue;
                }
                matched += 1;
                let (base_score, _, _) = scorer.score_name(&d.name, d.is_dir, &mut score_scratch);
                if heap.len() >= k {
                    if let Some(worst) = heap.peek() {
                        if base_score + MAX_LOCATION_BONUS < worst.score {
                            continue;
                        }
                    }
                }
                let (loc_score, _) = score_path_for_query(&parent_buf, explicit_path_scope);
                let total_score = base_score + loc_score;
                push_top_k(
                    heap,
                    k,
                    total_score,
                    self.drive_letter,
                    base_len.saturating_add(d.delta_idx),
                    &d.name,
                    &parent_buf,
                    d.is_dir,
                );
            } else {
                matched += 1;
                let (base_score, _, _) = scorer.score_name(&d.name, d.is_dir, &mut score_scratch);
                if heap.len() >= k {
                    if let Some(worst) = heap.peek() {
                        if base_score + MAX_LOCATION_BONUS < worst.score {
                            continue;
                        }
                    }
                }
                self.reconstruct_delta_parent_path(d.parent_frn, &mut parent_buf);
                let (loc_score, _) = score_path_for_query(&parent_buf, explicit_path_scope);
                let total_score = base_score + loc_score;
                push_top_k(
                    heap,
                    k,
                    total_score,
                    self.drive_letter,
                    base_len.saturating_add(d.delta_idx),
                    &d.name,
                    &parent_buf,
                    d.is_dir,
                );
            }
        }
        (matched, false)
    }

    /// Counts direct active children `(files, dirs)` of `entry_idx` in memory.
    /// Handles base folders, delta-created folders, and base folders renamed into `deltas`.
    pub fn count_direct_children(&self, entry_idx: u32) -> (u64, u64) {
        let entries = self.index.entries();
        let base_len = entries.len() as u32;
        let mut files = 0u64;
        let mut dirs = 0u64;

        if entry_idx < base_len {
            for (i, entry) in entries.iter().enumerate().skip(1) {
                if entry.parent_idx == entry_idx && !self.deleted_base.contains(&(i as u32)) {
                    if entry.is_dir() {
                        dirs += 1;
                    } else {
                        files += 1;
                    }
                }
            }
            for d in self.deltas.values() {
                if self.mft_map.lookup(d.parent_frn) == Some(entry_idx) {
                    if d.is_dir {
                        dirs += 1;
                    } else {
                        files += 1;
                    }
                }
            }
        } else {
            let delta_idx = entry_idx - base_len;
            if let Some(&frn) = self.delta_idx_to_frn.get(&delta_idx) {
                for d in self.deltas.values() {
                    if d.parent_frn == frn {
                        if d.is_dir {
                            dirs += 1;
                        } else {
                            files += 1;
                        }
                    }
                }
                if let Some(old_base_idx) = self.mft_map.lookup(frn) {
                    for (i, entry) in entries.iter().enumerate().skip(1) {
                        if entry.parent_idx == old_base_idx
                            && !self.deleted_base.contains(&(i as u32))
                        {
                            if entry.is_dir() {
                                dirs += 1;
                            } else {
                                files += 1;
                            }
                        }
                    }
                }
            }
        }

        (files, dirs)
    }
}

/// Wrapper ordered as a min-heap (the *worst* of the Top-K sits at `.peek()`).
struct MinScoredRow {
    score: i32,
    name_folded: String,
    row: ResultRow,
}

impl MinScoredRow {
    /// Strict total order: highest score first, then natural folded name, then `(drive, entry_idx)`.
    #[inline]
    fn cmp_best_first(&self, other: &Self) -> CmpOrdering {
        other
            .score
            .cmp(&self.score)
            .then_with(|| cmp_natural_folded(&self.name_folded, &other.name_folded))
            .then_with(|| self.row.drive.cmp(&other.row.drive))
            .then_with(|| self.row.entry_idx.cmp(&other.row.entry_idx))
    }
}

impl PartialEq for MinScoredRow {
    fn eq(&self, other: &Self) -> bool {
        self.cmp_best_first(other) == CmpOrdering::Equal
    }
}

impl Eq for MinScoredRow {}

impl PartialOrd for MinScoredRow {
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}

impl Ord for MinScoredRow {
    fn cmp(&self, other: &Self) -> CmpOrdering {
        // BinaryHeap is a max-heap: the WORST item (greatest under `cmp_best_first`) sits at `.peek()`.
        self.cmp_best_first(other)
    }
}

#[allow(clippy::too_many_arguments)]
fn push_top_k(
    heap: &mut BinaryHeap<MinScoredRow>,
    k: usize,
    score: i32,
    drive: u8,
    entry_idx: u32,
    name: &str,
    parent_path: &str,
    is_dir: bool,
) {
    if k == 0 {
        return;
    }
    let mut name_folded = String::with_capacity(name.len());
    fold_to_buf(name, &mut name_folded);
    if heap.len() >= k {
        let better = heap
            .peek()
            .map(|worst| {
                worst
                    .score
                    .cmp(&score)
                    .then_with(|| cmp_natural_folded(&name_folded, &worst.name_folded))
                    .then_with(|| drive.cmp(&worst.row.drive))
                    .then_with(|| entry_idx.cmp(&worst.row.entry_idx))
                    == CmpOrdering::Less
            })
            .unwrap_or(false);
        if !better {
            return;
        }
        heap.pop();
    }
    heap.push(MinScoredRow {
        score,
        name_folded,
        row: ResultRow {
            drive,
            entry_idx,
            name: name.to_string(),
            parent_path: parent_path.to_string(),
            is_dir,
        },
    });
}

/// Zero-allocation alphabetical sort key for `SortColumn::Type` (matches UI badge ordering).
#[inline]
fn type_sort_key(name: &str, is_dir: bool) -> &str {
    if is_dir {
        return "DIR";
    }
    if let Some((_, ext)) = name.rsplit_once('.') {
        if !ext.is_empty() && ext.len() <= 16 && ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return ext;
        }
    }
    "FILE"
}

/// Top-K heap entry for global multi-volume Name / Location / Type sorting without truncating
/// secondary volumes (`C:` + `D:` are always merged in exact global order).
struct SortedHeapRow {
    sort_col: SortColumn,
    sort_order: SortOrder,
    first_key: u32,
    key: String,
    name: String,
    drive: u8,
    entry_idx: u32,
    is_dir: bool,
    parent_frn_or_none: Option<u64>,
    parent_path_opt: Option<String>,
}

impl SortedHeapRow {
    fn cmp_logical(&self, other: &Self) -> CmpOrdering {
        let primary = self.first_key.cmp(&other.first_key);
        let base = if primary != CmpOrdering::Equal {
            primary
        } else if matches!(self.sort_col, SortColumn::Location | SortColumn::Type) {
            cmp_natural_folded(&self.key, &other.key)
                .then_with(|| cmp_natural_folded(&self.name, &other.name))
                .then_with(|| self.drive.cmp(&other.drive))
                .then_with(|| self.entry_idx.cmp(&other.entry_idx))
        } else {
            cmp_natural_folded(&self.name, &other.name)
                .then_with(|| self.drive.cmp(&other.drive))
                .then_with(|| self.entry_idx.cmp(&other.entry_idx))
        };
        match self.sort_order {
            SortOrder::Asc => base,
            SortOrder::Desc => base.reverse(),
        }
    }
}

impl PartialEq for SortedHeapRow {
    fn eq(&self, other: &Self) -> bool {
        self.cmp_logical(other) == CmpOrdering::Equal
    }
}

impl Eq for SortedHeapRow {}

impl PartialOrd for SortedHeapRow {
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}

impl Ord for SortedHeapRow {
    fn cmp(&self, other: &Self) -> CmpOrdering {
        // Max-heap on the logical order so `.peek()` is always the WORST item in Top-K.
        self.cmp_logical(other)
    }
}

#[allow(clippy::too_many_arguments)]
fn push_sorted_top_k(
    heap: &mut BinaryHeap<SortedHeapRow>,
    k: usize,
    sort_col: SortColumn,
    sort_order: SortOrder,
    key: &str,
    name: &str,
    drive: u8,
    entry_idx: u32,
    is_dir: bool,
    parent_frn_or_none: Option<u64>,
    parent_path_opt: Option<String>,
) {
    if k == 0 {
        return;
    }
    let cand_first = if matches!(sort_col, SortColumn::Location | SortColumn::Type) {
        first_sort_key(key)
    } else {
        first_sort_key(name)
    };
    if heap.len() < k {
        heap.push(SortedHeapRow {
            sort_col,
            sort_order,
            first_key: cand_first,
            key: key.to_string(),
            name: name.to_string(),
            drive,
            entry_idx,
            is_dir,
            parent_frn_or_none,
            parent_path_opt,
        });
        return;
    }
    if let Some(worst) = heap.peek() {
        // O(1) monotonic single-scalar rejection eliminates ~99.9% of full string comparisons
        let fast = cand_first.cmp(&worst.first_key);
        let ord = if fast != CmpOrdering::Equal {
            fast
        } else if matches!(sort_col, SortColumn::Location | SortColumn::Type) {
            cmp_natural_folded(key, &worst.key)
                .then_with(|| cmp_natural_folded(name, &worst.name))
                .then_with(|| drive.cmp(&worst.drive))
                .then_with(|| entry_idx.cmp(&worst.entry_idx))
        } else {
            cmp_natural_folded(name, &worst.name)
                .then_with(|| drive.cmp(&worst.drive))
                .then_with(|| entry_idx.cmp(&worst.entry_idx))
        };
        let better = match sort_order {
            SortOrder::Asc => ord == CmpOrdering::Less,
            SortOrder::Desc => ord == CmpOrdering::Greater,
        };
        if better {
            heap.pop();
            heap.push(SortedHeapRow {
                sort_col,
                sort_order,
                first_key: cand_first,
                key: key.to_string(),
                name: name.to_string(),
                drive,
                entry_idx,
                is_dir,
                parent_frn_or_none,
                parent_path_opt,
            });
        }
    }
}

const DIR_STATE_NO_MATCH: u8 = 0;
const DIR_STATE_CHECK_CHILD: u8 = 1;
const DIR_STATE_ALL_CHILDREN_MATCH: u8 = 2;

/// Collects `$Extend` (MFT record 11) and every descendant FRN under `$Extend`.
/// Runs with minimal transient memory (seeded only by `$Extend` children, depth-capped at 64).
fn collect_extend_frns(items: &[RawMftItem]) -> HashSet<u64> {
    let mut excluded_frns: HashSet<u64> = HashSet::new();
    let mut excluded_dirs: HashSet<u64> = HashSet::new();
    for item in items {
        if is_extend_record(item.frn) || is_extend_record(item.parent_frn) {
            excluded_frns.insert(item.frn);
            if item.is_dir {
                excluded_dirs.insert(item.frn);
            }
        }
    }
    if !excluded_dirs.is_empty() {
        for _ in 0..64 {
            let mut added = false;
            for item in items {
                if excluded_dirs.contains(&item.parent_frn) && excluded_frns.insert(item.frn) {
                    if item.is_dir {
                        excluded_dirs.insert(item.frn);
                    }
                    added = true;
                }
            }
            if !added {
                break;
            }
        }
    }
    excluded_frns
}

/// Extracts `(pattern, optional_last_segment_lowercase)` when a query has a single simple
/// positive, non-wildcard, case-insensitive `Path` term with no negated `Path` terms.
fn extract_simple_positive_path(query: &Query) -> Option<(&str, Option<&str>)> {
    let mut found: Option<&str> = None;
    for clause in &query.clauses {
        for term in &clause.alts {
            if let TermKind::Path {
                pattern,
                pattern_chars,
                case_sensitive,
                ..
            } = &term.kind
            {
                if term.negated
                    || *case_sensitive
                    || clause.alts.len() > 1
                    || pattern_chars.is_some()
                {
                    return None;
                }
                if found.is_some() {
                    return None;
                }
                found = Some(pattern.as_str());
            }
        }
    }
    let pat = found?;
    let bytes = pat.as_bytes();
    let is_rooted = bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\';
    let tail = if is_rooted {
        None
    } else {
        pat.rsplit('\\').next().filter(|s| !s.is_empty())
    };
    Some((pat, tail))
}

fn classify_dir_for_simple_path(parent_path: &str, pat_folded: &str, scratch: &mut String) -> u8 {
    fold_to_buf(parent_path, scratch);
    let bytes = pat_folded.as_bytes();
    let is_rooted =
        bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\';
    if is_rooted {
        if scratch.starts_with(pat_folded) {
            DIR_STATE_ALL_CHILDREN_MATCH
        } else if scratch.len() >= pat_folded.len() {
            DIR_STATE_NO_MATCH
        } else {
            DIR_STATE_CHECK_CHILD
        }
    } else if scratch.contains(pat_folded) {
        DIR_STATE_ALL_CHILDREN_MATCH
    } else {
        DIR_STATE_NO_MATCH
    }
}

/// Zero-allocation omit pattern check (uses SIMD `memchr2` for ASCII strings and
/// reuses `scratch` only for non-ASCII paths/names).
#[inline]
fn is_omitted_buf(name: &str, parent_path: &str, omit_lower: &[String], scratch: &mut String) -> bool {
    let name_ascii = name.is_ascii();
    let parent_ascii = parent_path.is_ascii();
    if name_ascii && parent_ascii {
        let nb = name.as_bytes();
        let pb = parent_path.as_bytes();
        return omit_lower.iter().any(|pat| {
            !pat.is_empty()
                && (contains_ascii_ci(nb, pat.as_bytes()) || contains_ascii_ci(pb, pat.as_bytes()))
        });
    }
    let name_hit = if name_ascii {
        let nb = name.as_bytes();
        omit_lower
            .iter()
            .any(|pat| !pat.is_empty() && contains_ascii_ci(nb, pat.as_bytes()))
    } else {
        fold_to_buf(name, scratch);
        omit_lower
            .iter()
            .any(|pat| !pat.is_empty() && scratch.contains(pat.as_str()))
    };
    if name_hit {
        return true;
    }
    if parent_ascii {
        let pb = parent_path.as_bytes();
        omit_lower
            .iter()
            .any(|pat| !pat.is_empty() && contains_ascii_ci(pb, pat.as_bytes()))
    } else {
        fold_to_buf(parent_path, scratch);
        omit_lower
            .iter()
            .any(|pat| !pat.is_empty() && scratch.contains(pat.as_str()))
    }
}

#[inline]
fn is_omitted(name: &str, parent_path: &str, omit_lower: &[String]) -> bool {
    let mut scratch = String::new();
    is_omitted_buf(name, parent_path, omit_lower, &mut scratch)
}

fn build_mft_map(frn_to_idx: &HashMap<u64, u32>, usn_journal_id: u64, last_usn: i64) -> MftMap {
    let max_rec = frn_to_idx
        .keys()
        .map(|&f| frn_record_num(f))
        .max()
        .unwrap_or(0);
    let count = frn_to_idx.len() as u64;
    let use_dense = max_rec <= count.saturating_mul(2).max(1024) && max_rec < u32::MAX as u64;

    let data = if use_dense {
        let len = (max_rec as usize) + 1;
        let mut indices = vec![DENSE_EMPTY_SENTINEL; len];
        let mut seqs = vec![0u16; len];
        for (&frn, &idx) in frn_to_idx {
            let rec = frn_record_num(frn) as usize;
            let seq = (frn >> 48) as u16;
            indices[rec] = idx;
            seqs[rec] = seq;
        }
        MftMapData::Dense { indices, seqs }
    } else {
        let mut entries: Vec<SparseMftEntry> = frn_to_idx
            .iter()
            .map(|(&frn, &entry_idx)| SparseMftEntry {
                frn,
                entry_idx,
                _pad: 0,
            })
            .collect();
        entries.sort_unstable_by_key(|e| e.frn);
        MftMapData::Sparse { entries }
    };

    MftMap {
        usn_journal_id,
        last_usn,
        data,
    }
}

/// RAII guard that keeps `MultiVolumeStore::is_scanning()` true while at least
/// one volume worker is actively scanning.
pub struct ScanGuard {
    counter: Arc<AtomicUsize>,
}

impl Drop for ScanGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Default)]
pub struct MultiVolumeStore {
    pub volumes: Vec<VolumeStore>,
    active_scans: Arc<AtomicUsize>,
    pub index_gen: u64,
}

impl MultiVolumeStore {
    pub fn is_scanning(&self) -> bool {
        self.active_scans.load(Ordering::Acquire) > 0
    }

    pub fn begin_scan(&self) -> ScanGuard {
        self.active_scans.fetch_add(1, Ordering::AcqRel);
        ScanGuard {
            counter: Arc::clone(&self.active_scans),
        }
    }

    pub fn total_entries(&self) -> u64 {
        self.volumes.iter().map(|v| v.total_entries()).sum()
    }

    pub fn upsert_volume(&mut self, store: VolumeStore) {
        if let Some(slot) = self
            .volumes
            .iter_mut()
            .find(|v| v.volume_guid == store.volume_guid)
        {
            *slot = store;
        } else {
            self.volumes.push(store);
        }
        self.index_gen += 1;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn query(
        &self,
        text: &str,
        filter: FilterKind,
        sort_col: SortColumn,
        sort_order: SortOrder,
        omit_patterns: &[String],
        offset: u32,
        limit: u32,
        gen_id: u64,
        active_gen: &AtomicU64,
    ) -> Option<(u64, Vec<ResultRow>)> {
        let q = Query::parse(text, filter);
        let required_drive = q.required_drive();
        let explicit_path_scope = q.has_positive_path_clause();
        let explicit_paths = q.explicit_path_patterns();
        let has_path = q.has_path_clauses();
        let omit_lower: Vec<String> = omit_patterns
            .iter()
            .map(|p| p.trim().to_ascii_lowercase())
            .filter(|p| {
                !p.is_empty()
                    && (!explicit_path_scope
                        || !explicit_paths.iter().any(|ep| ep.contains(p.as_str())))
            })
            .collect();
        let needs_relevance_sort = sort_col == SortColumn::None && q.has_name_terms();
        let clamped_limit = (limit as usize).min(256);

        // Streaming Top-K relevance ranking (no 8,192 cutoff, lazy parent_path pruning)
        if needs_relevance_sort && (offset as usize).saturating_add(clamped_limit) <= 512 {
            let k = (offset as usize).saturating_add(clamped_limit);
            let scorer = QueryScorer::new(text);
            let mut heap: BinaryHeap<MinScoredRow> = BinaryHeap::with_capacity(k.min(256));
            let mut total_matches = 0u64;
            for vol in &self.volumes {
                if let Some(req) = required_drive {
                    if vol.drive_letter.to_ascii_uppercase() != req {
                        continue;
                    }
                }
                let (m, cancelled) = vol.query_top_k_relevance(
                    &q,
                    &scorer,
                    &omit_lower,
                    gen_id,
                    active_gen,
                    k,
                    &mut heap,
                );
                if cancelled || active_gen.load(Ordering::Relaxed) != gen_id {
                    return None;
                }
                total_matches += m;
            }
            let mut items: Vec<MinScoredRow> = heap.into_vec();
            items.sort_unstable_by(|a, b| a.cmp_best_first(b));
            let start = (offset as usize).min(items.len());
            let end = (start + clamped_limit).min(items.len());
            let rows = items.into_iter().skip(start).take(end - start).map(|x| x.row).collect();
            return Some((total_matches, rows));
        }

        // For unsorted queries OR deep relevance scroll (> 512), stream directly from mmap so
        // EVERY offset from 0 to total_matches returns real rows (never blank after 8,192!).
        if !matches!(
            sort_col,
            SortColumn::Name | SortColumn::Location | SortColumn::Type
        ) {
            let mut skip = offset as u64;
            let mut take_rem = clamped_limit;
            let mut rows = Vec::with_capacity(take_rem);
            let mut total_matches = 0u64;

            for vol in &self.volumes {
                if let Some(req) = required_drive {
                    if vol.drive_letter.to_ascii_uppercase() != req {
                        continue;
                    }
                }
                let (m, cancelled) = vol.query_rows(
                    &q,
                    &omit_lower,
                    gen_id,
                    active_gen,
                    &mut skip,
                    &mut take_rem,
                    &mut rows,
                );
                if cancelled || active_gen.load(Ordering::Relaxed) != gen_id {
                    return None;
                }
                total_matches += m;
            }
            return Some((total_matches, rows));
        }

        // Streaming Top-K global sort for Name / Location across ALL volumes (`C:` + `D:`)
        // so secondary volumes are never starved by a per-volume truncation cap.
        if (offset as usize).saturating_add(clamped_limit) <= 512 {
            let k = (offset as usize).saturating_add(clamped_limit);
            let mut heap: BinaryHeap<SortedHeapRow> = BinaryHeap::with_capacity(k.min(256));
            let mut total_matches = 0u64;
            let mut parent_buf = String::with_capacity(128);
            let mut path_scratch = PathScratch::with_capacity(192);
            let mut omit_scratch = String::with_capacity(128);
            let has_omit = !omit_lower.is_empty();

            for vol in &self.volumes {
                if let Some(req) = required_drive {
                    if vol.drive_letter.to_ascii_uppercase() != req {
                        continue;
                    }
                }
                let entries = vol.index.entries();
                let base_len = entries.len() as u32;
                let mut last_parent_idx = u32::MAX;
                let scan_indices: Option<Vec<u32>> =
                    if q.is_empty() || (has_path && !q.has_name_terms()) {
                        None
                    } else {
                        let scan = scan_mmap_index(&vol.index, &q, gen_id, active_gen);
                        if scan.cancelled || active_gen.load(Ordering::Relaxed) != gen_id {
                            return None;
                        }
                        Some(scan.matches)
                    };

                if let Some(matches) = scan_indices {
                    for idx in matches {
                        if idx == 0 || vol.deleted_base.contains(&idx) {
                            continue;
                        }
                        let Some(name) = vol.index.entry_name(idx) else {
                            continue;
                        };
                        let entry = &entries[idx as usize];
                        let is_dir = entry.is_dir();
                        let need_parent = has_omit || has_path || sort_col == SortColumn::Location;
                        if need_parent && last_parent_idx != entry.parent_idx {
                            vol.index.reconstruct_parent_path(idx, &mut parent_buf);
                            last_parent_idx = entry.parent_idx;
                        }
                        if has_path
                            && !q.matches_entry_with_scratch(
                                vol.drive_letter,
                                &parent_buf,
                                name,
                                is_dir,
                                &mut path_scratch,
                            )
                        {
                            continue;
                        }
                        if has_omit && is_omitted_buf(name, &parent_buf, &omit_lower, &mut omit_scratch) {
                            continue;
                        }
                        total_matches += 1;
                        let key = match sort_col {
                            SortColumn::Location => parent_buf.as_str(),
                            SortColumn::Type => type_sort_key(name, is_dir),
                            _ => "",
                        };
                        let p_opt = if sort_col == SortColumn::Location {
                            Some(parent_buf.clone())
                        } else {
                            None
                        };
                        push_sorted_top_k(
                            &mut heap,
                            k,
                            sort_col,
                            sort_order,
                            key,
                            name,
                            vol.drive_letter,
                            idx,
                            is_dir,
                            None,
                            p_opt,
                        );
                    }
                } else {
                    for (i, entry) in entries.iter().enumerate().skip(1) {
                        if (i & 0xFFFF) == 0 && active_gen.load(Ordering::Relaxed) != gen_id {
                            return None;
                        }
                        let idx = i as u32;
                        if vol.deleted_base.contains(&idx) {
                            continue;
                        }
                        let Some(name) = vol.index.entry_name(idx) else {
                            continue;
                        };
                        let is_dir = entry.is_dir();
                        if !q.is_empty() && !q.matches_name_prefilter(name, is_dir) {
                            continue;
                        }
                        let need_parent = has_omit || has_path || sort_col == SortColumn::Location;
                        if need_parent && last_parent_idx != entry.parent_idx {
                            vol.index.reconstruct_parent_path(idx, &mut parent_buf);
                            last_parent_idx = entry.parent_idx;
                        }
                        if has_path
                            && !q.matches_entry_with_scratch(
                                vol.drive_letter,
                                &parent_buf,
                                name,
                                is_dir,
                                &mut path_scratch,
                            )
                        {
                            continue;
                        }
                        if has_omit && is_omitted_buf(name, &parent_buf, &omit_lower, &mut omit_scratch) {
                            continue;
                        }
                        total_matches += 1;
                        let key = match sort_col {
                            SortColumn::Location => parent_buf.as_str(),
                            SortColumn::Type => type_sort_key(name, is_dir),
                            _ => "",
                        };
                        let p_opt = if sort_col == SortColumn::Location {
                            Some(parent_buf.clone())
                        } else {
                            None
                        };
                        push_sorted_top_k(
                            &mut heap,
                            k,
                            sort_col,
                            sort_order,
                            key,
                            name,
                            vol.drive_letter,
                            idx,
                            is_dir,
                            None,
                            p_opt,
                        );
                    }
                }

                for (&frn, d) in &vol.deltas {
                    if !q.is_empty() && !q.matches_name_prefilter(&d.name, d.is_dir) {
                        continue;
                    }
                    let need_parent = has_omit || has_path || sort_col == SortColumn::Location;
                    if need_parent {
                        vol.reconstruct_delta_parent_path(d.parent_frn, &mut parent_buf);
                    }
                    if has_path
                        && !q.matches_entry(vol.drive_letter, &parent_buf, &d.name, d.is_dir)
                    {
                        continue;
                    }
                    if has_omit && is_omitted(&d.name, &parent_buf, &omit_lower) {
                        continue;
                    }
                    total_matches += 1;
                    let key = match sort_col {
                        SortColumn::Location => parent_buf.as_str(),
                        SortColumn::Type => type_sort_key(&d.name, d.is_dir),
                        _ => "",
                    };
                    let p_opt = if sort_col == SortColumn::Location {
                        Some(parent_buf.clone())
                    } else {
                        None
                    };
                    push_sorted_top_k(
                        &mut heap,
                        k,
                        sort_col,
                        sort_order,
                        key,
                        &d.name,
                        vol.drive_letter,
                        base_len.saturating_add(d.delta_idx),
                        d.is_dir,
                        Some(frn),
                        p_opt,
                    );
                }
            }

            let mut items: Vec<SortedHeapRow> = heap.into_vec();
            items.sort_unstable_by(|a, b| a.cmp_logical(b));
            let start = (offset as usize).min(items.len());
            let end = (start + clamped_limit).min(items.len());
            let mut rows = Vec::with_capacity(end - start);
            for item in items.into_iter().skip(start).take(end - start) {
                let parent_path = if let Some(p) = item.parent_path_opt {
                    p
                } else if let Some(vol) = self
                    .volumes
                    .iter()
                    .find(|v| v.drive_letter == item.drive)
                {
                    if let Some(frn) = item.parent_frn_or_none {
                        if let Some(d) = vol.deltas.get(&frn) {
                            vol.reconstruct_delta_parent_path(d.parent_frn, &mut parent_buf);
                        } else {
                            parent_buf.clear();
                        }
                    } else {
                        vol.index
                            .reconstruct_parent_path(item.entry_idx, &mut parent_buf);
                    }
                    parent_buf.clone()
                } else {
                    String::new()
                };
                rows.push(ResultRow {
                    drive: item.drive,
                    entry_idx: item.entry_idx,
                    name: item.name,
                    parent_path,
                    is_dir: item.is_dir,
                });
            }
            return Some((total_matches, rows));
        }

        // Lightweight index-only sorting for deep Name / Location scroll (> 512)
        const MAX_SORT_REFS: usize = 250_000;
        let mut refs: Vec<(u16, u32, Option<u64>)> = Vec::with_capacity(1024);
        let mut total_matches = 0u64;
        let mut parent_buf = String::with_capacity(128);
        let has_omit = !omit_lower.is_empty();

        for (v_i, vol) in self.volumes.iter().enumerate() {
            if let Some(req) = required_drive {
                if vol.drive_letter.to_ascii_uppercase() != req {
                    continue;
                }
            }
            let vol_idx = v_i as u16;
            if q.is_empty() {
                let entries = vol.index.entries();
                for (i, _e) in entries.iter().enumerate() {
                    let idx = i as u32;
                    if idx == 0 || vol.deleted_base.contains(&idx) {
                        continue;
                    }
                    if has_omit {
                        let Some(name) = vol.index.entry_name(idx) else {
                            continue;
                        };
                        vol.index.reconstruct_parent_path(idx, &mut parent_buf);
                        if is_omitted(name, &parent_buf, &omit_lower) {
                            continue;
                        }
                    }
                    total_matches += 1;
                    if refs.len() < MAX_SORT_REFS {
                        refs.push((vol_idx, idx, None));
                    }
                }
                let base_len = entries.len() as u32;
                for (&frn, d) in &vol.deltas {
                    if has_omit {
                        vol.reconstruct_delta_parent_path(d.parent_frn, &mut parent_buf);
                        if is_omitted(&d.name, &parent_buf, &omit_lower) {
                            continue;
                        }
                    }
                    total_matches += 1;
                    if refs.len() < MAX_SORT_REFS {
                        refs.push((vol_idx, base_len.saturating_add(d.delta_idx), Some(frn)));
                    }
                }
            } else {
                let entries = vol.index.entries();
                let scan_indices: Option<Vec<u32>> = if has_path && !q.has_name_terms() {
                    None
                } else {
                    let scan = scan_mmap_index(&vol.index, &q, gen_id, active_gen);
                    if scan.cancelled || active_gen.load(Ordering::Relaxed) != gen_id {
                        return None;
                    }
                    Some(scan.matches)
                };
                if let Some(matches) = scan_indices {
                    for idx in matches {
                        if idx == 0 || vol.deleted_base.contains(&idx) {
                            continue;
                        }
                        if has_omit || has_path {
                            let Some(name) = vol.index.entry_name(idx) else {
                                continue;
                            };
                            let is_dir = entries[idx as usize].is_dir();
                            vol.index.reconstruct_parent_path(idx, &mut parent_buf);
                            if has_path
                                && !q.matches_entry(vol.drive_letter, &parent_buf, name, is_dir)
                            {
                                continue;
                            }
                            if has_omit && is_omitted(name, &parent_buf, &omit_lower) {
                                continue;
                            }
                        }
                        total_matches += 1;
                        if refs.len() < MAX_SORT_REFS {
                            refs.push((vol_idx, idx, None));
                        }
                    }
                } else {
                    for (i, entry) in entries.iter().enumerate().skip(1) {
                        if (i & 0xFFFF) == 0 && active_gen.load(Ordering::Relaxed) != gen_id {
                            return None;
                        }
                        let idx = i as u32;
                        if vol.deleted_base.contains(&idx) {
                            continue;
                        }
                        let Some(name) = vol.index.entry_name(idx) else {
                            continue;
                        };
                        let is_dir = entry.is_dir();
                        if !q.matches_name_prefilter(name, is_dir) {
                            continue;
                        }
                        vol.index.reconstruct_parent_path(idx, &mut parent_buf);
                        if !q.matches_entry(vol.drive_letter, &parent_buf, name, is_dir) {
                            continue;
                        }
                        if has_omit && is_omitted(name, &parent_buf, &omit_lower) {
                            continue;
                        }
                        total_matches += 1;
                        if refs.len() < MAX_SORT_REFS {
                            refs.push((vol_idx, idx, None));
                        }
                    }
                }
                let base_len = entries.len() as u32;
                for (&frn, d) in &vol.deltas {
                    if q.matches_name_prefilter(&d.name, d.is_dir) {
                        if has_omit || has_path {
                            vol.reconstruct_delta_parent_path(d.parent_frn, &mut parent_buf);
                            if has_path
                                && !q.matches_entry(
                                    vol.drive_letter,
                                    &parent_buf,
                                    &d.name,
                                    d.is_dir,
                                )
                            {
                                continue;
                            }
                            if has_omit && is_omitted(&d.name, &parent_buf, &omit_lower) {
                                continue;
                            }
                        }
                        total_matches += 1;
                        if refs.len() < MAX_SORT_REFS {
                            refs.push((vol_idx, base_len.saturating_add(d.delta_idx), Some(frn)));
                        }
                    }
                }
            }
        }

        // Fallback to direct streaming if the user somehow scrolled past MAX_SORT_REFS
        if (offset as usize) >= refs.len() && (offset as u64) < total_matches {
            let mut skip = offset as u64;
            let mut take_rem = clamped_limit;
            let mut rows = Vec::with_capacity(take_rem);
            for vol in &self.volumes {
                if let Some(req) = required_drive {
                    if vol.drive_letter.to_ascii_uppercase() != req {
                        continue;
                    }
                }
                let (_, cancelled) = vol.query_rows(
                    &q,
                    &omit_lower,
                    gen_id,
                    active_gen,
                    &mut skip,
                    &mut take_rem,
                    &mut rows,
                );
                if cancelled || active_gen.load(Ordering::Relaxed) != gen_id {
                    return None;
                }
            }
            return Some((total_matches, rows));
        }

        let volumes = &self.volumes;
        let get_name = |v: u16, idx: u32, frn: Option<u64>| -> &str {
            let vol = &volumes[v as usize];
            match frn {
                Some(f) => vol.deltas.get(&f).map(|d| d.name.as_str()).unwrap_or(""),
                None => vol.index.entry_name(idx).unwrap_or(""),
            }
        };

        if sort_col == SortColumn::Name {
            refs.sort_unstable_by(|&(va, ia, fa), &(vb, ib, fb)| {
                let na = get_name(va, ia, fa);
                let nb = get_name(vb, ib, fb);
                let ord = cmp_natural_folded(na, nb);
                match sort_order {
                    SortOrder::Asc => ord,
                    SortOrder::Desc => ord.reverse(),
                }
            });
        } else {
            let mut pa = String::with_capacity(128);
            let mut pb = String::with_capacity(128);
            // Precompute parent strings once only for Location sort
            let mut loc_items: Vec<(String, u16, u32, Option<u64>)> =
                Vec::with_capacity(refs.len());
            for (v, idx, frn) in refs.drain(..) {
                let vol = &volumes[v as usize];
                match frn {
                    Some(f) => {
                        if let Some(d) = vol.deltas.get(&f) {
                            vol.reconstruct_delta_parent_path(d.parent_frn, &mut pa);
                        } else {
                            pa.clear();
                        }
                    }
                    None => vol.index.reconstruct_parent_path(idx, &mut pa),
                }
                pb.clear();
                pb.push_str(&pa);
                loc_items.push((std::mem::take(&mut pb), v, idx, frn));
            }
            loc_items.sort_unstable_by(|(la, va, ia, fa), (lb, vb, ib, fb)| {
                let ord = cmp_natural_folded(la, lb)
                    .then_with(|| cmp_natural_folded(get_name(*va, *ia, *fa), get_name(*vb, *ib, *fb)));
                match sort_order {
                    SortOrder::Asc => ord,
                    SortOrder::Desc => ord.reverse(),
                }
            });
            let start = (offset as usize).min(loc_items.len());
            let end = (start + clamped_limit).min(loc_items.len());
            let mut rows = Vec::with_capacity(end - start);
            for (parent_path, v, idx, frn) in loc_items.into_iter().skip(start).take(end - start) {
                let vol = &volumes[v as usize];
                let (name, is_dir) = match frn {
                    Some(f) => vol
                        .deltas
                        .get(&f)
                        .map(|d| (d.name.clone(), d.is_dir))
                        .unwrap_or_default(),
                    None => (
                        vol.index.entry_name(idx).unwrap_or("").to_string(),
                        vol.index.entries()[idx as usize].is_dir(),
                    ),
                };
                rows.push(ResultRow {
                    drive: vol.drive_letter,
                    entry_idx: idx,
                    name,
                    parent_path,
                    is_dir,
                });
            }
            return Some((total_matches, rows));
        }

        let start = (offset as usize).min(refs.len());
        let end = (start + clamped_limit).min(refs.len());
        let mut rows = Vec::with_capacity(end - start);
        for &(v, idx, frn) in &refs[start..end] {
            let vol = &volumes[v as usize];
            match frn {
                Some(f) => {
                    if let Some(d) = vol.deltas.get(&f) {
                        vol.reconstruct_delta_parent_path(d.parent_frn, &mut parent_buf);
                        rows.push(ResultRow {
                            drive: vol.drive_letter,
                            entry_idx: idx,
                            name: d.name.clone(),
                            parent_path: parent_buf.clone(),
                            is_dir: d.is_dir,
                        });
                    }
                }
                None => {
                    let name = vol.index.entry_name(idx).unwrap_or("").to_string();
                    let is_dir = vol.index.entries()[idx as usize].is_dir();
                    vol.index.reconstruct_parent_path(idx, &mut parent_buf);
                    rows.push(ResultRow {
                        drive: vol.drive_letter,
                        entry_idx: idx,
                        name,
                        parent_path: parent_buf.clone(),
                        is_dir,
                    });
                }
            }
        }
        Some((total_matches, rows))
    }

    pub fn count_folder_children(
        &self,
        drive: u8,
        entry_idx: u32,
        expected_index_gen: u64,
    ) -> Option<(u64, u64)> {
        if self.index_gen != expected_index_gen {
            return None;
        }
        let target_drive = drive.to_ascii_uppercase();
        let Some(vol) = self
            .volumes
            .iter()
            .find(|v| v.drive_letter.to_ascii_uppercase() == target_drive)
        else {
            return Some((0, 0));
        };
        Some(vol.count_direct_children(entry_idx))
    }

    /// Single-pass deterministic streaming export bounded at `max_rows.min(100_000)` and
    /// `<= 512 KB` estimated payload per chunk so no frame ever approaches `MAX_FRAME_BYTES`.
    pub fn export_query<F>(
        &self,
        text: &str,
        filter: FilterKind,
        omit_patterns: &[String],
        max_rows: u32,
        stop: &AtomicBool,
        mut on_chunk: F,
    ) where
        F: FnMut(Vec<ResultRow>) -> bool,
    {
        const MAX_EXPORT_ROWS_CAP: usize = 100_000;
        const MAX_CHUNK_ROWS: usize = 512;
        const MAX_CHUNK_EST_BYTES: usize = 480_000;

        let cap = (max_rows as usize).min(MAX_EXPORT_ROWS_CAP);
        if cap == 0 {
            return;
        }
        let q = Query::parse(text, filter);
        let required_drive = q.required_drive();
        let explicit_path_scope = q.has_positive_path_clause();
        let explicit_paths = q.explicit_path_patterns();
        let has_path = q.has_path_clauses();
        let omit_lower: Vec<String> = omit_patterns
            .iter()
            .map(|p| p.trim().to_ascii_lowercase())
            .filter(|p| {
                !p.is_empty()
                    && (!explicit_path_scope
                        || !explicit_paths.iter().any(|ep| ep.contains(p.as_str())))
            })
            .collect();
        let has_omit = !omit_lower.is_empty();

        let mut chunk: Vec<ResultRow> = Vec::with_capacity(MAX_CHUNK_ROWS);
        let mut chunk_bytes = 0usize;
        let mut emitted = 0usize;
        let mut parent_buf = String::with_capacity(128);
        let mut path_scratch = PathScratch::with_capacity(192);
        let mut omit_scratch = String::with_capacity(128);

        let mut push_row = |row: ResultRow, stop_early: &mut bool| {
            let est = 32 + row.name.len() + row.parent_path.len();
            if !chunk.is_empty()
                && (chunk.len() >= MAX_CHUNK_ROWS || chunk_bytes + est > MAX_CHUNK_EST_BYTES)
            {
                let batch = std::mem::replace(&mut chunk, Vec::with_capacity(MAX_CHUNK_ROWS));
                chunk_bytes = 0;
                if !on_chunk(batch) {
                    *stop_early = true;
                    return;
                }
            }
            chunk_bytes += est;
            chunk.push(row);
            emitted += 1;
            if emitted >= cap {
                *stop_early = true;
            }
        };

        let mut stop_early = false;
        for vol in &self.volumes {
            if stop_early || stop.load(Ordering::Relaxed) {
                break;
            }
            if let Some(req) = required_drive {
                if vol.drive_letter.to_ascii_uppercase() != req {
                    continue;
                }
            }
            let entries = vol.index.entries();
            let base_len = entries.len() as u32;
            let mut last_parent = u32::MAX;
            for (i, entry) in entries.iter().enumerate().skip(1) {
                if stop_early {
                    break;
                }
                if (i & 0xFFFF) == 0 && stop.load(Ordering::Relaxed) {
                    stop_early = true;
                    break;
                }
                let idx = i as u32;
                if vol.deleted_base.contains(&idx) {
                    continue;
                }
                let Some(name) = vol.index.entry_name(idx) else {
                    continue;
                };
                let is_dir = entry.is_dir();
                if !q.is_empty() && !q.matches_name_prefilter(name, is_dir) {
                    continue;
                }
                if last_parent != entry.parent_idx {
                    vol.index.reconstruct_parent_path(idx, &mut parent_buf);
                    last_parent = entry.parent_idx;
                }
                if has_path
                    && !q.matches_entry_with_scratch(
                        vol.drive_letter,
                        &parent_buf,
                        name,
                        is_dir,
                        &mut path_scratch,
                    )
                {
                    continue;
                }
                if has_omit && is_omitted_buf(name, &parent_buf, &omit_lower, &mut omit_scratch) {
                    continue;
                }
                push_row(
                    ResultRow {
                        drive: vol.drive_letter,
                        entry_idx: idx,
                        name: name.to_string(),
                        parent_path: parent_buf.clone(),
                        is_dir,
                    },
                    &mut stop_early,
                );
            }
            for d in vol.deltas.values() {
                if stop_early || stop.load(Ordering::Relaxed) {
                    break;
                }
                if !q.is_empty() && !q.matches_name_prefilter(&d.name, d.is_dir) {
                    continue;
                }
                vol.reconstruct_delta_parent_path(d.parent_frn, &mut parent_buf);
                if has_path
                    && !q.matches_entry_with_scratch(
                        vol.drive_letter,
                        &parent_buf,
                        &d.name,
                        d.is_dir,
                        &mut path_scratch,
                    )
                {
                    continue;
                }
                if has_omit && is_omitted_buf(&d.name, &parent_buf, &omit_lower, &mut omit_scratch)
                {
                    continue;
                }
                push_row(
                    ResultRow {
                        drive: vol.drive_letter,
                        entry_idx: base_len.saturating_add(d.delta_idx),
                        name: d.name.clone(),
                        parent_path: parent_buf.clone(),
                        is_dir: d.is_dir,
                    },
                    &mut stop_early,
                );
            }
        }

        if !chunk.is_empty() && !stop.load(Ordering::Relaxed) {
            let _ = on_chunk(chunk);
        }
    }

    pub fn compact_all(&mut self, force: bool) {
        for vol in &mut self.volumes {
            if force || vol.should_compact() {
                let _ = vol.compact();
            }
        }
    }
}
