pub const USN_REASON_DATA_OVERWRITE: u32 = 0x0000_0001;
pub const USN_REASON_DATA_EXTEND: u32 = 0x0000_0002;
pub const USN_REASON_FILE_CREATE: u32 = 0x0000_0100;
pub const USN_REASON_FILE_DELETE: u32 = 0x0000_0200;
pub const USN_REASON_RENAME_OLD_NAME: u32 = 0x0000_1000;
pub const USN_REASON_RENAME_NEW_NAME: u32 = 0x0000_2000;
pub const USN_REASON_CLOSE: u32 = 0x8000_0000;
pub const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;

pub const NTFS_ROOT_RECORD_NUM: u64 = 5;
pub const NTFS_EXTEND_RECORD_NUM: u64 = 11;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UsnAction {
    Create,
    Delete,
    Rename,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedUsnRecord {
    pub frn: u64,
    pub parent_frn: u64,
    pub usn: i64,
    pub reason: u32,
    pub is_dir: bool,
    pub name: String,
}

#[inline]
pub fn frn_record_num(frn: u64) -> u64 {
    frn & 0x0000_FFFF_FFFF_FFFF
}

#[inline]
pub fn is_extend_record(frn: u64) -> bool {
    frn_record_num(frn) == NTFS_EXTEND_RECORD_NUM
}

/// Excludes reserved NTFS metadata records `0..=15` (preserving root `5`).
/// Descendants of `$Extend` (record `11`, e.g. `$UsnJrnl`, `$RmMetadata`, `$TxfLog`)
/// are filtered in `VolumeStore` using parent-FRN propagation so legitimate files
/// starting with `$` (such as `$Recycle.Bin` or `$schema.json`) remain indexed.
#[inline]
pub fn is_internal_ntfs_metadata(frn: u64, _name: &str) -> bool {
    let rec = frn_record_num(frn);
    rec < 16 && rec != NTFS_ROOT_RECORD_NUM
}

/// Maps a closed USN record's `reason` bitmask to an index action.
/// `FILE_DELETE` prevails over `FILE_CREATE` if both bits are present.
/// `RENAME_OLD_NAME` and pure data writes (`DATA_OVERWRITE`/`DATA_EXTEND`) are ignored.
pub fn classify_usn_reason(reason: u32) -> Option<UsnAction> {
    if (reason & USN_REASON_FILE_DELETE) != 0 {
        return Some(UsnAction::Delete);
    }
    if (reason & USN_REASON_FILE_CREATE) != 0 {
        return Some(UsnAction::Create);
    }
    if (reason & USN_REASON_RENAME_NEW_NAME) != 0 {
        return Some(UsnAction::Rename);
    }
    None
}

/// Decodes a sequence of `USN_RECORD_V2` structs from a raw buffer starting at `offset`
/// (typically `8` after the leading 8-byte next-USN cursor returned by Windows).
pub fn parse_usn_v2_buffer(buf: &[u8], start_offset: usize) -> Vec<ParsedUsnRecord> {
    let mut out = Vec::new();
    let mut pos = start_offset;

    while pos + 60 <= buf.len() {
        let record_len = u32::from_le_bytes(buf[pos..pos + 4].try_into().unwrap()) as usize;
        if record_len < 60 || pos + record_len > buf.len() {
            break;
        }
        let major_ver = u16::from_le_bytes(buf[pos + 4..pos + 6].try_into().unwrap());
        if major_ver == 2 {
            let frn = u64::from_le_bytes(buf[pos + 8..pos + 16].try_into().unwrap());
            let parent_frn = u64::from_le_bytes(buf[pos + 16..pos + 24].try_into().unwrap());
            let usn = i64::from_le_bytes(buf[pos + 24..pos + 32].try_into().unwrap());
            let reason = u32::from_le_bytes(buf[pos + 40..pos + 44].try_into().unwrap());
            let attrs = u32::from_le_bytes(buf[pos + 52..pos + 56].try_into().unwrap());
            let name_len = u16::from_le_bytes(buf[pos + 56..pos + 58].try_into().unwrap()) as usize;
            let name_off = u16::from_le_bytes(buf[pos + 58..pos + 60].try_into().unwrap()) as usize;

            if name_off >= 60 && name_off + name_len <= record_len && name_len.is_multiple_of(2) {
                let raw_utf16 = &buf[pos + name_off..pos + name_off + name_len];
                let units: Vec<u16> = raw_utf16
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|&c| u16::from_le_bytes(c))
                    .collect();
                let name = String::from_utf16_lossy(&units);
                if !is_internal_ntfs_metadata(frn, &name) {
                    out.push(ParsedUsnRecord {
                        frn,
                        parent_frn,
                        usn,
                        reason,
                        is_dir: (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0,
                        name,
                    });
                }
            }
        }
        pos += record_len;
    }

    out
}

/// Helper for tests: encodes a single `USN_RECORD_V2` into bytes (8-byte aligned).
pub fn encode_usn_v2_record(rec: &ParsedUsnRecord) -> Vec<u8> {
    let utf16: Vec<u16> = rec.name.encode_utf16().collect();
    let name_bytes_len = utf16.len() * 2;
    let unaligned = 60 + name_bytes_len;
    let record_len = (unaligned + 7) & !7;
    let mut b = vec![0u8; record_len];
    b[0..4].copy_from_slice(&(record_len as u32).to_le_bytes());
    b[4..6].copy_from_slice(&2u16.to_le_bytes()); // major 2
    b[6..8].copy_from_slice(&0u16.to_le_bytes()); // minor 0
    b[8..16].copy_from_slice(&rec.frn.to_le_bytes());
    b[16..24].copy_from_slice(&rec.parent_frn.to_le_bytes());
    b[24..32].copy_from_slice(&rec.usn.to_le_bytes());
    b[40..44].copy_from_slice(&rec.reason.to_le_bytes());
    let attrs = if rec.is_dir {
        FILE_ATTRIBUTE_DIRECTORY
    } else {
        0
    };
    b[52..56].copy_from_slice(&attrs.to_le_bytes());
    b[56..58].copy_from_slice(&(name_bytes_len as u16).to_le_bytes());
    b[58..60].copy_from_slice(&60u16.to_le_bytes());
    for (i, unit) in utf16.iter().enumerate() {
        let off = 60 + i * 2;
        b[off..off + 2].copy_from_slice(&unit.to_le_bytes());
    }
    b
}
