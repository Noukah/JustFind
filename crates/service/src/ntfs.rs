use crate::ntfs_parse::{
    classify_usn_reason, parse_usn_v2_buffer, ParsedUsnRecord, UsnAction, USN_REASON_FILE_CREATE,
    USN_REASON_FILE_DELETE, USN_REASON_RENAME_NEW_NAME,
};
use crate::store::RawMftItem;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_HANDLE_EOF, ERROR_IO_PENDING, ERROR_JOURNAL_ENTRY_DELETED,
    ERROR_JOURNAL_NOT_ACTIVE, GENERIC_READ, GENERIC_WRITE, HANDLE,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, GetDriveTypeW, GetLogicalDriveStringsW, GetVolumeInformationW,
    GetVolumeNameForVolumeMountPointW, FILE_FLAGS_AND_ATTRIBUTES, FILE_FLAG_OVERLAPPED,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::Ioctl::{
    CREATE_USN_JOURNAL_DATA, FSCTL_CREATE_USN_JOURNAL, FSCTL_ENUM_USN_DATA,
    FSCTL_GET_NTFS_VOLUME_DATA, FSCTL_QUERY_USN_JOURNAL, FSCTL_READ_USN_JOURNAL,
    MFT_ENUM_DATA_V0, NTFS_VOLUME_DATA_BUFFER, READ_USN_JOURNAL_DATA_V0, USN_JOURNAL_DATA_V0,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject, INFINITE};
use windows::Win32::System::WindowsProgramming::DRIVE_FIXED;
use windows::Win32::System::IO::{CancelIoEx, DeviceIoControl, GetOverlappedResult, OVERLAPPED};

#[derive(Clone, Debug)]
pub struct NtfsVolumeInfo {
    pub drive_letter: u8,
    pub volume_guid: [u8; 16],
    pub device_path: String,
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn parse_guid_bytes(guid_str: &str) -> [u8; 16] {
    // Extracts 32 hex digits from `\\?\Volume{xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx}\`
    let hex: Vec<u8> = guid_str
        .bytes()
        .filter(|b| b.is_ascii_hexdigit())
        .collect();
    let mut out = [0u8; 16];
    if hex.len() >= 32 {
        for i in 0..16 {
            let hi = (hex[i * 2] as char).to_digit(16).unwrap_or(0) as u8;
            let lo = (hex[i * 2 + 1] as char).to_digit(16).unwrap_or(0) as u8;
            out[i] = (hi << 4) | lo;
        }
    }
    out
}

pub fn enumerate_fixed_ntfs_volumes() -> Vec<NtfsVolumeInfo> {
    let mut out = Vec::new();
    let mut buf = [0u16; 256];
    let len = unsafe { GetLogicalDriveStringsW(Some(&mut buf)) } as usize;
    if len == 0 || len > buf.len() {
        return out;
    }
    for slice in buf[..len].split(|&c| c == 0) {
        if slice.len() < 3 {
            continue;
        }
        let drive_str = String::from_utf16_lossy(slice);
        let wide = to_wide(&drive_str);
        let dtype = unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) };
        if dtype != DRIVE_FIXED {
            continue;
        }
        let mut fs_name = [0u16; 32];
        let ok = unsafe {
            GetVolumeInformationW(
                PCWSTR(wide.as_ptr()),
                None,
                None,
                None,
                None,
                Some(&mut fs_name),
            )
        };
        if ok.is_err() {
            continue;
        }
        let fs_str = String::from_utf16_lossy(
            &fs_name[..fs_name.iter().position(|&c| c == 0).unwrap_or(fs_name.len())],
        );
        if !fs_str.eq_ignore_ascii_case("NTFS") {
            continue;
        }
        let mut vol_name = [0u16; 64];
        let guid = if unsafe {
            GetVolumeNameForVolumeMountPointW(PCWSTR(wide.as_ptr()), &mut vol_name).is_ok()
        } {
            let s = String::from_utf16_lossy(
                &vol_name[..vol_name.iter().position(|&c| c == 0).unwrap_or(vol_name.len())],
            );
            parse_guid_bytes(&s)
        } else {
            let mut fallback = [0u8; 16];
            fallback[0] = drive_str.as_bytes()[0];
            fallback
        };
        let drive_letter = drive_str.as_bytes()[0].to_ascii_uppercase();
        out.push(NtfsVolumeInfo {
            drive_letter,
            volume_guid: guid,
            device_path: format!(r"\\.\{}:", drive_letter as char),
        });
    }
    out
}

pub struct VolumeHandle {
    pub handle: HANDLE,
}

unsafe impl Send for VolumeHandle {}
unsafe impl Sync for VolumeHandle {}

impl VolumeHandle {
    pub fn open_read(device_path: &str) -> windows::core::Result<Self> {
        Self::open_with_access(device_path, GENERIC_READ.0)
    }

    pub fn open_read_write(device_path: &str) -> windows::core::Result<Self> {
        Self::open_with_access(device_path, GENERIC_READ.0 | GENERIC_WRITE.0)
    }

    fn open_with_access(device_path: &str, access: u32) -> windows::core::Result<Self> {
        let wide = to_wide(device_path);
        let handle = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                access,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(FILE_FLAG_OVERLAPPED.0),
                None,
            )?
        };
        Ok(Self { handle })
    }

    pub fn cancel_pending(&self) {
        unsafe {
            let _ = CancelIoEx(self.handle, None);
        }
    }
}

impl Drop for VolumeHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.handle);
        }
    }
}

fn ioctl_overlapped(
    handle: HANDLE,
    code: u32,
    in_buf: Option<&[u8]>,
    out_buf: &mut [u8],
) -> Result<u32, windows::core::Error> {
    unsafe {
        let event = CreateEventW(None, true, false, None)?;
        let mut ov = OVERLAPPED {
            hEvent: event,
            ..Default::default()
        };
        let mut returned = 0u32;
        let res = DeviceIoControl(
            handle,
            code,
            in_buf.map(|b| b.as_ptr() as *const _),
            in_buf.map(|b| b.len() as u32).unwrap_or(0),
            Some(out_buf.as_mut_ptr() as *mut _),
            out_buf.len() as u32,
            Some(&mut returned),
            Some(&mut ov),
        );
        let final_res = match res {
            Ok(()) => Ok(returned),
            Err(e) => {
                if GetLastError() == ERROR_IO_PENDING {
                    let _ = WaitForSingleObject(event, INFINITE);
                    GetOverlappedResult(handle, &ov, &mut returned, true).map(|_| returned)
                } else {
                    Err(e)
                }
            }
        };
        let _ = CloseHandle(event);
        final_res
    }
}

pub fn query_or_create_journal(
    device_path: &str,
    vol: &VolumeHandle,
) -> Result<USN_JOURNAL_DATA_V0, windows::core::Error> {
    let mut journal = USN_JOURNAL_DATA_V0::default();
    let out_bytes = unsafe {
        std::slice::from_raw_parts_mut(
            &mut journal as *mut _ as *mut u8,
            std::mem::size_of::<USN_JOURNAL_DATA_V0>(),
        )
    };
    match ioctl_overlapped(vol.handle, FSCTL_QUERY_USN_JOURNAL, None, out_bytes) {
        Ok(_) => Ok(journal),
        Err(e) => {
            if unsafe { GetLastError() } == ERROR_JOURNAL_NOT_ACTIVE {
                let rw = VolumeHandle::open_read_write(device_path)?;
                let create = CREATE_USN_JOURNAL_DATA {
                    MaximumSize: 32 * 1024 * 1024,
                    AllocationDelta: 8 * 1024 * 1024,
                };
                let in_bytes = unsafe {
                    std::slice::from_raw_parts(
                        &create as *const _ as *const u8,
                        std::mem::size_of::<CREATE_USN_JOURNAL_DATA>(),
                    )
                };
                let mut dummy = [0u8; 0];
                ioctl_overlapped(rw.handle, FSCTL_CREATE_USN_JOURNAL, Some(in_bytes), &mut dummy)?;
                ioctl_overlapped(vol.handle, FSCTL_QUERY_USN_JOURNAL, None, out_bytes)?;
                Ok(journal)
            } else {
                Err(e)
            }
        }
    }
}

/// Estimates total MFT records using `FSCTL_GET_NTFS_VOLUME_DATA` so scan progress reflects
/// real NTFS progress instead of a hardcoded 50%.
pub fn estimate_mft_record_count(vol: &VolumeHandle) -> Option<u64> {
    let mut data = NTFS_VOLUME_DATA_BUFFER::default();
    let out_bytes = unsafe {
        std::slice::from_raw_parts_mut(
            &mut data as *mut _ as *mut u8,
            std::mem::size_of::<NTFS_VOLUME_DATA_BUFFER>(),
        )
    };
    ioctl_overlapped(vol.handle, FSCTL_GET_NTFS_VOLUME_DATA, None, out_bytes).ok()?;
    let seg = data.BytesPerFileRecordSegment as u64;
    let valid = data.MftValidDataLength.max(0) as u64;
    if seg == 0 || valid == 0 {
        return None;
    }
    Some((valid / seg).max(1))
}

pub fn scan_mft(
    vol: &VolumeHandle,
    high_usn: i64,
    stop: &Arc<AtomicBool>,
    mut on_progress: impl FnMut(u64),
) -> Result<Vec<RawMftItem>, windows::core::Error> {
    let mut med = MFT_ENUM_DATA_V0 {
        StartFileReferenceNumber: 0,
        LowUsn: 0,
        HighUsn: high_usn,
    };
    let mut buf = vec![0u8; 64 * 1024];
    let mut items = Vec::with_capacity(131_072);
    let mut next_report = 20_000usize;

    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let in_bytes = unsafe {
            std::slice::from_raw_parts(
                &med as *const _ as *const u8,
                std::mem::size_of::<MFT_ENUM_DATA_V0>(),
            )
        };
        match ioctl_overlapped(vol.handle, FSCTL_ENUM_USN_DATA, Some(in_bytes), &mut buf) {
            Ok(bytes_ret) => {
                let n = bytes_ret as usize;
                if n <= 8 {
                    break;
                }
                let next_frn = u64::from_le_bytes(buf[0..8].try_into().unwrap());
                med.StartFileReferenceNumber = next_frn;
                for rec in parse_usn_v2_buffer(&buf[..n], 8) {
                    items.push(RawMftItem {
                        frn: rec.frn,
                        parent_frn: rec.parent_frn,
                        name: rec.name,
                        is_dir: rec.is_dir,
                    });
                }
                if items.len() >= next_report {
                    on_progress(items.len() as u64);
                    next_report = items.len() + 20_000;
                }
            }
            Err(e) => {
                if unsafe { GetLastError() } == ERROR_HANDLE_EOF {
                    break;
                }
                return Err(e);
            }
        }
    }
    on_progress(items.len() as u64);
    Ok(items)
}

pub enum UsnReadStatus {
    Records {
        next_usn: i64,
        records: Vec<(UsnAction, ParsedUsnRecord)>,
    },
    JournalResetNeeded,
}

pub fn read_usn_batch(
    vol: &VolumeHandle,
    journal_id: u64,
    start_usn: i64,
    timeout_secs: u64,
) -> Result<UsnReadStatus, windows::core::Error> {
    let rujd = READ_USN_JOURNAL_DATA_V0 {
        StartUsn: start_usn,
        ReasonMask: USN_REASON_FILE_CREATE | USN_REASON_FILE_DELETE | USN_REASON_RENAME_NEW_NAME,
        ReturnOnlyOnClose: 1,
        Timeout: timeout_secs,
        BytesToWaitFor: 1,
        UsnJournalID: journal_id,
    };
    let in_bytes = unsafe {
        std::slice::from_raw_parts(
            &rujd as *const _ as *const u8,
            std::mem::size_of::<READ_USN_JOURNAL_DATA_V0>(),
        )
    };
    let mut buf = vec![0u8; 64 * 1024];
    match ioctl_overlapped(vol.handle, FSCTL_READ_USN_JOURNAL, Some(in_bytes), &mut buf) {
        Ok(bytes_ret) => {
            let n = bytes_ret as usize;
            if n < 8 {
                return Ok(UsnReadStatus::Records {
                    next_usn: start_usn,
                    records: Vec::new(),
                });
            }
            let next_usn = i64::from_le_bytes(buf[0..8].try_into().unwrap());
            let parsed = parse_usn_v2_buffer(&buf[..n], 8);
            let mut actions = Vec::new();
            for rec in parsed {
                if let Some(act) = classify_usn_reason(rec.reason) {
                    actions.push((act, rec));
                }
            }
            Ok(UsnReadStatus::Records {
                next_usn,
                records: actions,
            })
        }
        Err(e) => {
            let code = unsafe { GetLastError() };
            if code == ERROR_JOURNAL_ENTRY_DELETED || code == ERROR_JOURNAL_NOT_ACTIVE {
                Ok(UsnReadStatus::JournalResetNeeded)
            } else {
                Err(e)
            }
        }
    }
}
