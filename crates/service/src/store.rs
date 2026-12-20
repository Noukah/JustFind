use crate::ntfs_parse::{frn_record_num, UsnAction};
use file_index_core::format::{
    read_mft_map, write_index, write_mft_map, Entry, FormatError, IndexBuildInput, MftMap,
    MftMapData, MmapIndex, SparseMftEntry, DENSE_EMPTY_SENTINEL, ENTRY_FLAG_DIR, MAX_PATH_DEPTH,
    ROOT_PARENT_IDX,
};
use file_index_core::ipc::{FilterKind, ResultRow, SortColumn, SortOrder};
use file_index_core::query::{scan_mmap_index, Query};
use file_index_core::relevance::{score_name_only, score_path_only, MAX_LOCATION_BONUS};
use std::cmp::Ordering as CmpOrdering;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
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

        // Pass 1: assign entry indices (0 reserved for root)
        let mut frn_to_idx: HashMap<u64, u32> = HashMap::with_capacity(items.len() + 1);
        frn_to_idx.insert(root_frn, 0);
        let mut next_idx: u32 = 1;
        for item in items {
            if item.frn == root_frn {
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
            if !seen.insert(item.frn) {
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
        match action {
            UsnAction::Delete => {
                self.deltas.remove(&frn);
                if let Some(base_idx) = self.mft_map.lookup(frn) {
                    self.deleted_base.insert(base_idx);
                }
            }
            UsnAction::Create | UsnAction::Rename => {
                if let Some(base_idx) = self.mft_map.lookup(frn) {
                    self.deleted_base.insert(base_idx);
                }
                self.deltas.insert(
                    frn,
                    DeltaEntry {
                        frn,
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
                    for (d_i, d) in self.deltas.values().enumerate().skip(d_skip) {
                        if *take_remaining == 0 {
                            break;
                        }
                        self.reconstruct_delta_parent_path(d.parent_frn, &mut parent_buf);
                        rows_out.push(ResultRow {
                            drive: self.drive_letter,
                            entry_idx: base_len.saturating_add(d_i as u32),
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
            for (d_i, d) in self.deltas.values().enumerate() {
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
                        entry_idx: base_len.saturating_add(d_i as u32),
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
        let scan = scan_mmap_index(&self.index, query, gen_id, active_gen);
        if scan.cancelled {
            return (0, true);
        }
        if has_omit {
            let mut matched = 0u64;
            for idx in scan.matches {
                if idx == 0 || self.deleted_base.contains(&idx) {
                    continue;
                }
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
                        is_dir: entries[idx as usize].is_dir(),
                    });
                    *take_remaining -= 1;
                }
            }
            for (d_i, d) in self.deltas.values().enumerate() {
                if query.matches(&d.name, d.is_dir) {
                    self.reconstruct_delta_parent_path(d.parent_frn, &mut parent_buf);
                    if is_omitted(&d.name, &parent_buf, omit_lower) {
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
                            entry_idx: base_len.saturating_add(d_i as u32),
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
        for (d_i, d) in self.deltas.values().enumerate() {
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
                        entry_idx: base_len.saturating_add(d_i as u32),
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
        raw_text: &str,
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
        let mut parent_buf = String::with_capacity(128);
        let mut matched = 0u64;

        for idx in scan.matches {
            if idx == 0 || self.deleted_base.contains(&idx) {
                continue;
            }
            let Some(name) = self.index.entry_name(idx) else {
                continue;
            };
            let is_dir = entries[idx as usize].is_dir();
            if has_omit {
                self.index.reconstruct_parent_path(idx, &mut parent_buf);
                if is_omitted(name, &parent_buf, omit_lower) {
                    continue;
                }
                matched += 1;
                let (base_score, _, _) = score_name_only(name, is_dir, raw_text);
                if heap.len() >= k {
                    if let Some(worst) = heap.peek() {
                        if base_score + MAX_LOCATION_BONUS < worst.score {
                            continue;
                        }
                    }
                }
                let (loc_score, _) = score_path_only(&parent_buf);
                let total_score = base_score + loc_score;
                push_top_k(heap, k, total_score, self.drive_letter, idx, name, &parent_buf, is_dir);
            } else {
                matched += 1;
                let (base_score, _, _) = score_name_only(name, is_dir, raw_text);
                if heap.len() >= k {
                    if let Some(worst) = heap.peek() {
                        if base_score + MAX_LOCATION_BONUS < worst.score {
                            continue;
                        }
                    }
                }
                self.index.reconstruct_parent_path(idx, &mut parent_buf);
                let (loc_score, _) = score_path_only(&parent_buf);
                let total_score = base_score + loc_score;
                push_top_k(heap, k, total_score, self.drive_letter, idx, name, &parent_buf, is_dir);
            }
        }

        for (d_i, d) in self.deltas.values().enumerate() {
            if !query.matches(&d.name, d.is_dir) {
                continue;
            }
            if has_omit {
                self.reconstruct_delta_parent_path(d.parent_frn, &mut parent_buf);
                if is_omitted(&d.name, &parent_buf, omit_lower) {
                    continue;
                }
                matched += 1;
                let (base_score, _, _) = score_name_only(&d.name, d.is_dir, raw_text);
                if heap.len() >= k {
                    if let Some(worst) = heap.peek() {
                        if base_score + MAX_LOCATION_BONUS < worst.score {
                            continue;
                        }
                    }
                }
                let (loc_score, _) = score_path_only(&parent_buf);
                let total_score = base_score + loc_score;
                push_top_k(
                    heap,
                    k,
                    total_score,
                    self.drive_letter,
                    base_len.saturating_add(d_i as u32),
                    &d.name,
                    &parent_buf,
                    d.is_dir,
                );
            } else {
                matched += 1;
                let (base_score, _, _) = score_name_only(&d.name, d.is_dir, raw_text);
                if heap.len() >= k {
                    if let Some(worst) = heap.peek() {
                        if base_score + MAX_LOCATION_BONUS < worst.score {
                            continue;
                        }
                    }
                }
                self.reconstruct_delta_parent_path(d.parent_frn, &mut parent_buf);
                let (loc_score, _) = score_path_only(&parent_buf);
                let total_score = base_score + loc_score;
                push_top_k(
                    heap,
                    k,
                    total_score,
                    self.drive_letter,
                    base_len.saturating_add(d_i as u32),
                    &d.name,
                    &parent_buf,
                    d.is_dir,
                );
            }
        }
        (matched, false)
    }
}

/// Wrapper ordered as a min-heap (the *worst* of the Top-K sits at `.peek()`).
struct MinScoredRow {
    score: i32,
    name_lower: String,
    row: ResultRow,
}

impl PartialEq for MinScoredRow {
    fn eq(&self, other: &Self) -> bool {
        self.score == other.score && self.name_lower == other.name_lower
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
        // Reversed so BinaryHeap pops the LOWEST score (and alphabetically LAST name on ties).
        other
            .score
            .cmp(&self.score)
            .then_with(|| self.name_lower.cmp(&other.name_lower))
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
    if heap.len() < k {
        heap.push(MinScoredRow {
            score,
            name_lower: name.to_lowercase(),
            row: ResultRow {
                drive,
                entry_idx,
                name: name.to_string(),
                parent_path: parent_path.to_string(),
                is_dir,
            },
        });
        return;
    }
    let name_lower = name.to_lowercase();
    let better = heap
        .peek()
        .map(|worst| {
            score > worst.score || (score == worst.score && name_lower < worst.name_lower)
        })
        .unwrap_or(false);
    if better {
        heap.pop();
        heap.push(MinScoredRow {
            score,
            name_lower,
            row: ResultRow {
                drive,
                entry_idx,
                name: name.to_string(),
                parent_path: parent_path.to_string(),
                is_dir,
            },
        });
    }
}

fn is_omitted(name: &str, parent_path: &str, omit_lower: &[String]) -> bool {
    let name_l = name.to_ascii_lowercase();
    let parent_l = parent_path.to_ascii_lowercase();
    omit_lower
        .iter()
        .any(|pat| !pat.is_empty() && (name_l.contains(pat) || parent_l.contains(pat)))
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

#[derive(Default)]
pub struct MultiVolumeStore {
    pub volumes: Vec<VolumeStore>,
    pub scanning: bool,
    pub index_gen: u64,
}

impl MultiVolumeStore {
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
        let omit_lower: Vec<String> = omit_patterns
            .iter()
            .map(|p| p.trim().to_ascii_lowercase())
            .filter(|p| !p.is_empty())
            .collect();
        let needs_relevance_sort = sort_col == SortColumn::None && !text.trim().is_empty();
        let clamped_limit = (limit as usize).min(256);

        // Streaming Top-K relevance ranking (no 8,192 cutoff, lazy parent_path pruning)
        if needs_relevance_sort && (offset as usize).saturating_add(clamped_limit) <= 512 {
            let k = (offset as usize).saturating_add(clamped_limit);
            let mut heap: BinaryHeap<MinScoredRow> = BinaryHeap::with_capacity(k.min(256));
            let mut total_matches = 0u64;
            for vol in &self.volumes {
                let (m, cancelled) = vol.query_top_k_relevance(
                    &q,
                    text,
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
            items.sort_unstable_by(|a, b| {
                b.score
                    .cmp(&a.score)
                    .then_with(|| a.name_lower.cmp(&b.name_lower))
            });
            let start = (offset as usize).min(items.len());
            let end = (start + clamped_limit).min(items.len());
            let rows = items.into_iter().skip(start).take(end - start).map(|x| x.row).collect();
            return Some((total_matches, rows));
        }

        let needs_service_sort =
            needs_relevance_sort || matches!(sort_col, SortColumn::Name | SortColumn::Location);

        if !needs_service_sort {
            let mut skip = offset as u64;
            let mut take_rem = clamped_limit;
            let mut rows = Vec::with_capacity(take_rem);
            let mut total_matches = 0u64;

            for vol in &self.volumes {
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

        // Collect a bounded window (up to 8,192 rows) for explicit Name/Location or deep scroll
        let mut skip = 0u64;
        let mut take_rem = 8_192usize;
        let mut all_rows = Vec::with_capacity(256);
        let mut total_matches = 0u64;

        for vol in &self.volumes {
            let (m, cancelled) = vol.query_rows(
                &q,
                &omit_lower,
                gen_id,
                active_gen,
                &mut skip,
                &mut take_rem,
                &mut all_rows,
            );
            if cancelled || active_gen.load(Ordering::Relaxed) != gen_id {
                return None;
            }
            total_matches += m;
        }

        all_rows.sort_unstable_by(|a, b| {
            let ord = if needs_relevance_sort {
                let sa = score_name_only(&a.name, a.is_dir, text).0 + score_path_only(&a.parent_path).0;
                let sb = score_name_only(&b.name, b.is_dir, text).0 + score_path_only(&b.parent_path).0;
                sb.cmp(&sa)
                    .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            } else {
                match sort_col {
                    SortColumn::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                    SortColumn::Location => a
                        .parent_path
                        .to_lowercase()
                        .cmp(&b.parent_path.to_lowercase())
                        .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
                    _ => CmpOrdering::Equal,
                }
            };
            if needs_relevance_sort {
                ord
            } else {
                match sort_order {
                    SortOrder::Asc => ord,
                    SortOrder::Desc => ord.reverse(),
                }
            }
        });

        let start = (offset as usize).min(all_rows.len());
        let end = (start + clamped_limit).min(all_rows.len());
        Some((total_matches, all_rows[start..end].to_vec()))
    }

    pub fn compact_all(&mut self, force: bool) {
        for vol in &mut self.volumes {
            if force || vol.should_compact() {
                let _ = vol.compact();
            }
        }
    }
}
