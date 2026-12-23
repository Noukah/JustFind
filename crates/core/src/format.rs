use bytemuck::{Pod, Zeroable};
use memmap2::Mmap;
use std::fs::{self, File};
use std::io::{BufWriter, Read, Write};
use std::path::Path;
use thiserror::Error;

pub const INDEX_MAGIC: [u8; 8] = *b"RUSTEV01";
pub const INDEX_VERSION: u32 = 1;
pub const MFT_MAP_MAGIC: [u8; 8] = *b"RSTMFT01";
pub const MFT_MAP_VERSION: u32 = 1;
pub const BLOCK_STRIDE: usize = 4096;
pub const MAX_PATH_DEPTH: usize = 256;
pub const ENTRY_FLAG_DIR: u16 = 0x0001;
pub const ROOT_PARENT_IDX: u32 = u32::MAX;
pub const DENSE_EMPTY_SENTINEL: u32 = u32::MAX;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub struct IndexHeader {
    pub magic: [u8; 8],
    pub version: u32,
    pub flags: u32,
    pub volume_guid: [u8; 16],
    pub usn_journal_id: u64,
    pub last_usn: i64,
    pub entry_count: u32,
    pub root_entry_idx: u32,
    pub drive_letter: u8,
    pub _pad: [u8; 7],
    pub entries_offset: u64,
    pub names_offset: u64,
    pub names_len: u64,
    pub block_index_offset: u64,
    pub block_count: u32,
    pub checksum_crc32: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub struct Entry {
    pub parent_idx: u32,
    pub name_offset: u32,
    pub name_len: u16,
    pub flags: u16,
}

impl Entry {
    #[inline]
    pub fn is_dir(&self) -> bool {
        (self.flags & ENTRY_FLAG_DIR) != 0
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub struct MftMapHeader {
    pub magic: [u8; 8],
    pub version: u32,
    pub mode: u32, // 0 = dense, 1 = sparse
    pub count: u32,
    pub max_record_num: u32,
    pub usn_journal_id: u64,
    pub last_usn: i64,
    pub checksum_crc32: u32,
    pub _pad: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub struct SparseMftEntry {
    pub frn: u64,
    pub entry_idx: u32,
    pub _pad: u32,
}

const _: () = assert!(std::mem::size_of::<IndexHeader>() == 104);
const _: () = assert!(std::mem::align_of::<IndexHeader>() == 8);
const _: () = assert!(std::mem::size_of::<Entry>() == 12);
const _: () = assert!(std::mem::align_of::<Entry>() == 4);
const _: () = assert!(std::mem::size_of::<MftMapHeader>() == 48);
const _: () = assert!(std::mem::align_of::<MftMapHeader>() == 8);
const _: () = assert!(std::mem::size_of::<SparseMftEntry>() == 16);
const _: () = assert!(std::mem::align_of::<SparseMftEntry>() == 8);

#[derive(Debug, Error)]
pub enum FormatError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("file too small or truncated")]
    Truncated,
    #[error("invalid magic bytes")]
    InvalidMagic,
    #[error("unsupported format version {0}")]
    UnsupportedVersion(u32),
    #[error("invalid section offset, alignment, or bounds")]
    InvalidBounds,
    #[error("checksum mismatch: expected {expected:#010x}, got {actual:#010x}")]
    ChecksumMismatch { expected: u32, actual: u32 },
    #[error("invalid mode {0} in MFT map")]
    InvalidMode(u32),
    #[error("names blob exceeds u32::MAX")]
    NamesTooLarge,
}

#[derive(Clone, Debug)]
pub struct IndexBuildInput<'a> {
    pub volume_guid: [u8; 16],
    pub usn_journal_id: u64,
    pub last_usn: i64,
    pub root_entry_idx: u32,
    pub drive_letter: u8,
    pub entries: &'a [Entry],
    pub names_blob: &'a [u8],
}

#[inline]
fn align_up(val: u64, align: u64) -> u64 {
    (val + (align - 1)) & !(align - 1)
}

pub fn build_block_index(entries: &[Entry], names_len: usize) -> Vec<u32> {
    if names_len == 0 || entries.is_empty() {
        return Vec::new();
    }
    let block_count = names_len.div_ceil(BLOCK_STRIDE);
    let mut blocks = vec![0u32; block_count];
    let mut current_entry: usize = 0;
    for (k, slot) in blocks.iter_mut().enumerate() {
        let target_off = (k * BLOCK_STRIDE) as u32;
        while current_entry + 1 < entries.len()
            && entries[current_entry + 1].name_offset <= target_off
        {
            current_entry += 1;
        }
        *slot = current_entry as u32;
    }
    blocks
}

pub fn write_index(path: &Path, input: &IndexBuildInput<'_>) -> Result<(), FormatError> {
    if input.names_blob.len() > u32::MAX as usize {
        return Err(FormatError::NamesTooLarge);
    }

    let entries_offset = std::mem::size_of::<IndexHeader>() as u64; // 104
    let entries_bytes = (input.entries.len() as u64)
        .checked_mul(std::mem::size_of::<Entry>() as u64)
        .ok_or(FormatError::InvalidBounds)?;
    let names_offset = align_up(entries_offset + entries_bytes, 8);
    let names_pad = (names_offset - (entries_offset + entries_bytes)) as usize;
    let names_len = input.names_blob.len() as u64;
    let block_index_offset = align_up(names_offset + names_len, 4);
    let block_pad = (block_index_offset - (names_offset + names_len)) as usize;
    let block_index = build_block_index(input.entries, input.names_blob.len());

    let mut header = IndexHeader {
        magic: INDEX_MAGIC,
        version: INDEX_VERSION,
        flags: 0,
        volume_guid: input.volume_guid,
        usn_journal_id: input.usn_journal_id,
        last_usn: input.last_usn,
        entry_count: input.entries.len() as u32,
        root_entry_idx: input.root_entry_idx,
        drive_letter: input.drive_letter,
        _pad: [0; 7],
        entries_offset,
        names_offset,
        names_len,
        block_index_offset,
        block_count: block_index.len() as u32,
        checksum_crc32: 0,
    };

    let entries_slice: &[u8] = bytemuck::cast_slice(input.entries);
    let blocks_slice: &[u8] = bytemuck::cast_slice(&block_index);
    let zero_pad = [0u8; 8];

    let mut hasher = crc32fast::Hasher::new();
    let header_bytes = bytemuck::bytes_of(&header);
    hasher.update(&header_bytes[..100]);
    hasher.update(entries_slice);
    if names_pad > 0 {
        hasher.update(&zero_pad[..names_pad]);
    }
    hasher.update(input.names_blob);
    if block_pad > 0 {
        hasher.update(&zero_pad[..block_pad]);
    }
    hasher.update(blocks_slice);
    header.checksum_crc32 = hasher.finalize();

    let tmp_path = path.with_extension("bin.tmp");
    {
        let file = File::create(&tmp_path)?;
        let mut w = BufWriter::new(file);
        w.write_all(bytemuck::bytes_of(&header))?;
        w.write_all(entries_slice)?;
        if names_pad > 0 {
            w.write_all(&zero_pad[..names_pad])?;
        }
        w.write_all(input.names_blob)?;
        if block_pad > 0 {
            w.write_all(&zero_pad[..block_pad])?;
        }
        w.write_all(blocks_slice)?;
        w.flush()?;
    }
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp_path, path)?;
    Ok(())
}

pub struct MmapIndex {
    mmap: Mmap,
    header: IndexHeader,
}

impl MmapIndex {
    pub fn open(path: &Path) -> Result<Self, FormatError> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        if (len as usize) < std::mem::size_of::<IndexHeader>() {
            return Err(FormatError::Truncated);
        }
        // Safety: index files are owned exclusively by ntfs-index-service and
        // replaced atomically only after closing the previous mapping.
        let mmap = unsafe { Mmap::map(&file)? };
        if mmap.len() < std::mem::size_of::<IndexHeader>() {
            return Err(FormatError::Truncated);
        }
        let header: IndexHeader =
            *bytemuck::from_bytes(&mmap[..std::mem::size_of::<IndexHeader>()]);
        if header.magic != INDEX_MAGIC {
            return Err(FormatError::InvalidMagic);
        }
        if header.version != INDEX_VERSION {
            return Err(FormatError::UnsupportedVersion(header.version));
        }
        if header.names_len > u32::MAX as u64 {
            return Err(FormatError::NamesTooLarge);
        }
        if header.entries_offset != std::mem::size_of::<IndexHeader>() as u64
            || !header.entries_offset.is_multiple_of(4)
            || !header.names_offset.is_multiple_of(8)
            || !header.block_index_offset.is_multiple_of(4)
        {
            return Err(FormatError::InvalidBounds);
        }

        let entries_bytes = (header.entry_count as u64)
            .checked_mul(std::mem::size_of::<Entry>() as u64)
            .ok_or(FormatError::InvalidBounds)?;
        let entries_end = header
            .entries_offset
            .checked_add(entries_bytes)
            .ok_or(FormatError::InvalidBounds)?;
        let names_end = header
            .names_offset
            .checked_add(header.names_len)
            .ok_or(FormatError::InvalidBounds)?;
        let blocks_bytes = (header.block_count as u64)
            .checked_mul(std::mem::size_of::<u32>() as u64)
            .ok_or(FormatError::InvalidBounds)?;
        let blocks_end = header
            .block_index_offset
            .checked_add(blocks_bytes)
            .ok_or(FormatError::InvalidBounds)?;

        let total_len = mmap.len() as u64;
        if entries_end > header.names_offset
            || names_end > header.block_index_offset
            || blocks_end > total_len
        {
            return Err(FormatError::InvalidBounds);
        }

        let mut hasher = crc32fast::Hasher::new();
        hasher.update(&mmap[..100]);
        hasher.update(&mmap[104..]);
        let actual = hasher.finalize();
        if actual != header.checksum_crc32 {
            return Err(FormatError::ChecksumMismatch {
                expected: header.checksum_crc32,
                actual,
            });
        }

        Ok(Self { mmap, header })
    }

    #[inline]
    pub fn header(&self) -> &IndexHeader {
        &self.header
    }

    #[inline]
    pub fn entries(&self) -> &[Entry] {
        let start = self.header.entries_offset as usize;
        let bytes = (self.header.entry_count as usize) * std::mem::size_of::<Entry>();
        bytemuck::cast_slice(&self.mmap[start..start + bytes])
    }

    #[inline]
    pub fn names_blob(&self) -> &[u8] {
        let start = self.header.names_offset as usize;
        let len = self.header.names_len as usize;
        &self.mmap[start..start + len]
    }

    #[inline]
    pub fn block_index(&self) -> &[u32] {
        let start = self.header.block_index_offset as usize;
        let bytes = (self.header.block_count as usize) * std::mem::size_of::<u32>();
        bytemuck::cast_slice(&self.mmap[start..start + bytes])
    }

    #[inline]
    pub fn entry_name_bytes(&self, idx: u32) -> Option<&[u8]> {
        let entry = self.entries().get(idx as usize)?;
        let start = entry.name_offset as usize;
        let end = start.checked_add(entry.name_len as usize)?;
        self.names_blob().get(start..end)
    }

    #[inline]
    pub fn entry_name(&self, idx: u32) -> Option<&str> {
        let bytes = self.entry_name_bytes(idx)?;
        std::str::from_utf8(bytes).ok()
    }

    pub fn offset_to_entry_idx(&self, byte_offset: u32) -> Option<u32> {
        let blocks = self.block_index();
        let entries = self.entries();
        if blocks.is_empty() || entries.is_empty() {
            return None;
        }
        let b = (byte_offset as usize / BLOCK_STRIDE).min(blocks.len() - 1);
        let mut idx = blocks[b] as usize;
        while idx + 1 < entries.len() && entries[idx + 1].name_offset <= byte_offset {
            idx += 1;
        }
        let e = entries[idx];
        let end = e.name_offset.saturating_add(e.name_len as u32);
        if byte_offset >= e.name_offset && byte_offset <= end {
            Some(idx as u32)
        } else {
            None
        }
    }

    /// Reconstructs the parent directory path (e.g. `C:\Users\Blue`) for `entry_idx`.
    /// Uses a fixed stack buffer (zero heap allocation) and stops at `MAX_PATH_DEPTH`
    /// to guard against corrupt parent cycles.
    pub fn reconstruct_parent_path(&self, entry_idx: u32, out: &mut String) {
        out.clear();
        let entries = self.entries();
        let Some(start_entry) = entries.get(entry_idx as usize) else {
            return;
        };
        let mut stack = [0u32; MAX_PATH_DEPTH];
        let mut depth = 0usize;
        let mut cur = start_entry.parent_idx;
        while cur != ROOT_PARENT_IDX && depth < MAX_PATH_DEPTH {
            let Some(e) = entries.get(cur as usize) else {
                break;
            };
            stack[depth] = cur;
            depth += 1;
            if e.parent_idx == cur {
                break;
            }
            cur = e.parent_idx;
        }
        out.push(self.header.drive_letter as char);
        out.push(':');
        let mut wrote_segment = false;
        for &node_idx in stack[..depth].iter().rev() {
            if let Some(name) = self.entry_name(node_idx) {
                if !name.is_empty() {
                    out.push('\\');
                    out.push_str(name);
                    wrote_segment = true;
                }
            }
        }
        if !wrote_segment {
            out.push('\\');
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MftMapData {
    Dense {
        indices: Vec<u32>,
        seqs: Vec<u16>,
    },
    Sparse {
        entries: Vec<SparseMftEntry>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MftMap {
    pub usn_journal_id: u64,
    pub last_usn: i64,
    pub data: MftMapData,
}

impl MftMap {
    pub fn lookup(&self, frn: u64) -> Option<u32> {
        let record_num = (frn & 0x0000_FFFF_FFFF_FFFF) as usize;
        let seq = (frn >> 48) as u16;
        match &self.data {
            MftMapData::Dense { indices, seqs } => {
                let idx = *indices.get(record_num)?;
                if idx == DENSE_EMPTY_SENTINEL {
                    return None;
                }
                if *seqs.get(record_num)? == seq {
                    Some(idx)
                } else {
                    None
                }
            }
            MftMapData::Sparse { entries } => entries
                .binary_search_by_key(&frn, |e| e.frn)
                .ok()
                .map(|pos| entries[pos].entry_idx),
        }
    }
}

pub fn write_mft_map(path: &Path, map: &MftMap) -> Result<(), FormatError> {
    let (mode, count, max_record_num, payload_a, payload_b): (u32, u32, u32, &[u8], &[u8]) =
        match &map.data {
            MftMapData::Dense { indices, seqs } => {
                if indices.len() != seqs.len() {
                    return Err(FormatError::InvalidBounds);
                }
                let max_rec = indices.len().saturating_sub(1) as u32;
                (
                    0,
                    indices.len() as u32,
                    max_rec,
                    bytemuck::cast_slice(indices),
                    bytemuck::cast_slice(seqs),
                )
            }
            MftMapData::Sparse { entries } => (
                1,
                entries.len() as u32,
                0,
                bytemuck::cast_slice(entries),
                &[],
            ),
        };

    let mut header = MftMapHeader {
        magic: MFT_MAP_MAGIC,
        version: MFT_MAP_VERSION,
        mode,
        count,
        max_record_num,
        usn_journal_id: map.usn_journal_id,
        last_usn: map.last_usn,
        checksum_crc32: 0,
        _pad: 0,
    };

    let mut hasher = crc32fast::Hasher::new();
    hasher.update(&bytemuck::bytes_of(&header)[..40]);
    hasher.update(payload_a);
    hasher.update(payload_b);
    header.checksum_crc32 = hasher.finalize();

    let tmp_path = path.with_extension("bin.tmp");
    {
        let file = File::create(&tmp_path)?;
        let mut w = BufWriter::new(file);
        w.write_all(bytemuck::bytes_of(&header))?;
        w.write_all(payload_a)?;
        w.write_all(payload_b)?;
        w.flush()?;
    }
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp_path, path)?;
    Ok(())
}

pub fn read_mft_map(path: &Path) -> Result<MftMap, FormatError> {
    let mut buf = Vec::new();
    File::open(path)?.read_to_end(&mut buf)?;
    let hdr_size = std::mem::size_of::<MftMapHeader>();
    if buf.len() < hdr_size {
        return Err(FormatError::Truncated);
    }
    let header: MftMapHeader = *bytemuck::from_bytes(&buf[..hdr_size]);
    if header.magic != MFT_MAP_MAGIC {
        return Err(FormatError::InvalidMagic);
    }
    if header.version != MFT_MAP_VERSION {
        return Err(FormatError::UnsupportedVersion(header.version));
    }
    let mut hasher = crc32fast::Hasher::new();
    hasher.update(&buf[..40]);
    hasher.update(&buf[hdr_size..]);
    let actual = hasher.finalize();
    if actual != header.checksum_crc32 {
        return Err(FormatError::ChecksumMismatch {
            expected: header.checksum_crc32,
            actual,
        });
    }

    let body = &buf[hdr_size..];
    let data = match header.mode {
        0 => {
            let n = if header.count == 0 {
                0usize
            } else {
                (header.max_record_num as usize)
                    .checked_add(1)
                    .ok_or(FormatError::InvalidBounds)?
            };
            let idx_bytes = n.checked_mul(4).ok_or(FormatError::InvalidBounds)?;
            let seq_bytes = n.checked_mul(2).ok_or(FormatError::InvalidBounds)?;
            let total = idx_bytes
                .checked_add(seq_bytes)
                .ok_or(FormatError::InvalidBounds)?;
            if body.len() != total {
                return Err(FormatError::InvalidBounds);
            }
            let mut indices = vec![0u32; n];
            let mut seqs = vec![0u16; n];
            bytemuck::cast_slice_mut(&mut indices).copy_from_slice(&body[..idx_bytes]);
            bytemuck::cast_slice_mut(&mut seqs).copy_from_slice(&body[idx_bytes..total]);
            MftMapData::Dense { indices, seqs }
        }
        1 => {
            let n = header.count as usize;
            let bytes = n
                .checked_mul(std::mem::size_of::<SparseMftEntry>())
                .ok_or(FormatError::InvalidBounds)?;
            if body.len() != bytes {
                return Err(FormatError::InvalidBounds);
            }
            let mut entries = vec![SparseMftEntry::zeroed(); n];
            bytemuck::cast_slice_mut(&mut entries).copy_from_slice(body);
            MftMapData::Sparse { entries }
        }
        other => return Err(FormatError::InvalidMode(other)),
    };

    Ok(MftMap {
        usn_journal_id: header.usn_journal_id,
        last_usn: header.last_usn,
        data,
    })
}
