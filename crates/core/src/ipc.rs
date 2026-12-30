use bincode::Options;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::io::{Read, Write};
use thiserror::Error;

pub const PIPE_NAME: &str = r"\\.\pipe\ntfs_index_ipc";
pub const MAX_FRAME_BYTES: usize = 1_048_576; // 1 MiB
pub const IPC_PROTOCOL_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FilterKind {
    #[default]
    All,
    FoldersOnly,
    FilesOnly,
    Images,
    Documents,
    Media,
    Archives,
    Code,
    Executables,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SortColumn {
    #[default]
    None,
    Name,
    Location,
    Type,
    Size,
    Modified,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SortOrder {
    #[default]
    Asc,
    Desc,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResultRow {
    pub drive: u8,
    pub entry_idx: u32,
    pub name: String,
    pub parent_path: String,
    pub is_dir: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClientRequest {
    Status,
    Rescan,
    SetPaused(bool),
    Query {
        gen_id: u64,
        text: String,
        offset: u32,
        limit: u32,
        filter: FilterKind,
        sort_col: SortColumn,
        sort_order: SortOrder,
        omit_patterns: Vec<String>,
    },
    FolderChildCount {
        req_id: u64,
        drive: u8,
        entry_idx: u32,
        index_gen: u64,
    },
    ExportQuery {
        text: String,
        filter: FilterKind,
        omit_patterns: Vec<String>,
        max_rows: u32,
    },
    Hello {
        version: u32,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServiceEvent {
    StatusReply {
        total_entries: u64,
        scanning: bool,
        paused: bool,
        index_gen: u64,
    },
    ScanProgress {
        drive: u8,
        percent: u8,
        entries: u64,
    },
    IndexChanged {
        total_entries: u64,
        index_gen: u64,
    },
    QueryResult {
        gen_id: u64,
        total_matches: u64,
        rows: Vec<ResultRow>,
    },
    Error {
        message: String,
    },
    FolderChildCountReply {
        req_id: u64,
        drive: u8,
        entry_idx: u32,
        index_gen: u64,
        files: u64,
        dirs: u64,
    },
    ExportChunk {
        rows: Vec<ResultRow>,
        done: bool,
    },
    HelloReply {
        version: u32,
        compatible: bool,
    },
}

#[derive(Debug, Error)]
pub enum IpcError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("frame size {0} exceeds limit of {MAX_FRAME_BYTES} bytes")]
    FrameTooLarge(usize),
    #[error("serialization error: {0}")]
    Codec(#[from] bincode::Error),
}

fn codec() -> impl Options {
    bincode::DefaultOptions::new().with_limit(MAX_FRAME_BYTES as u64)
}

pub fn encode_frame<T: Serialize>(msg: &T) -> Result<Vec<u8>, IpcError> {
    let payload = codec().serialize(msg)?;
    if payload.len() > MAX_FRAME_BYTES {
        return Err(IpcError::FrameTooLarge(payload.len()));
    }
    let mut out = Vec::with_capacity(4 + payload.len());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&payload);
    Ok(out)
}

pub fn decode_frame<T: DeserializeOwned>(payload: &[u8]) -> Result<T, IpcError> {
    if payload.len() > MAX_FRAME_BYTES {
        return Err(IpcError::FrameTooLarge(payload.len()));
    }
    Ok(codec().deserialize(payload)?)
}

pub fn write_frame<W: Write, T: Serialize>(writer: &mut W, msg: &T) -> Result<(), IpcError> {
    let frame = encode_frame(msg)?;
    writer.write_all(&frame)?;
    writer.flush()?;
    Ok(())
}

pub fn read_frame<R: Read, T: DeserializeOwned>(reader: &mut R) -> Result<T, IpcError> {
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf)?;
    let len = u32::from_le_bytes(len_buf) as usize;
    if len > MAX_FRAME_BYTES {
        return Err(IpcError::FrameTooLarge(len));
    }
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload)?;
    decode_frame(&payload)
}
