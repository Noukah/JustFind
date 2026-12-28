use crate::format_helpers::file_type_badge;
use crate::state::join_row_path;
use file_index_core::ipc::{read_frame, write_frame, ClientRequest, FilterKind, ResultRow, ServiceEvent, PIPE_NAME};
use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Pipes::WaitNamedPipeW;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_USER};

pub const MAX_EXPORT_ROWS: u32 = 100_000;
pub const WM_EXPORT_DONE: u32 = WM_USER + 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportFormat {
    Txt,
    Csv,
}

impl ExportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            ExportFormat::Txt => "txt",
            ExportFormat::Csv => "csv",
        }
    }
}

/// Escapes a field according to RFC 4180 for CSV export.
pub fn csv_escape(field: &str) -> String {
    if field.contains([',', '"', '\r', '\n']) {
        let mut out = String::with_capacity(field.len() + 2);
        out.push('"');
        for ch in field.chars() {
            if ch == '"' {
                out.push('"');
            }
            out.push(ch);
        }
        out.push('"');
        out
    } else {
        field.to_string()
    }
}

/// Writes absolute paths separated by CRLF for TXT export.
pub fn write_rows_txt<W: Write>(writer: &mut W, rows: &[ResultRow]) -> io::Result<()> {
    for row in rows {
        writer.write_all(join_row_path(row).as_bytes())?;
        writer.write_all(b"\r\n")?;
    }
    Ok(())
}

/// Writes RFC 4180 CSV rows directly from `ResultRow` (zero disk `stat` calls).
/// Prepends a UTF-8 BOM (`\u{FEFF}`) when `write_header == true` for Excel compatibility.
pub fn write_rows_csv<W: Write>(
    writer: &mut W,
    rows: &[ResultRow],
    write_header: bool,
    is_es: bool,
) -> io::Result<()> {
    if write_header {
        writer.write_all(b"\xEF\xBB\xBF")?;
        if is_es {
            writer.write_all(b"Nombre,Ubicacion,Tipo,RutaCompleta\r\n")?;
        } else {
            writer.write_all(b"Name,Location,Type,FullPath\r\n")?;
        }
    }
    for row in rows {
        let full = join_row_path(row);
        let badge = file_type_badge(&row.name, row.is_dir);
        let line = format!(
            "{},{},{},{}\r\n",
            csv_escape(&row.name),
            csv_escape(&row.parent_path),
            csv_escape(&badge),
            csv_escape(&full),
        );
        writer.write_all(line.as_bytes())?;
    }
    Ok(())
}

/// Computes `%USERPROFILE%\Downloads\JustFind_YYYYMMDD_HHMMSS.{csv|txt}` (fallback `%USERPROFILE%`).
pub fn default_export_path(format: ExportFormat) -> PathBuf {
    let profile = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let downloads = profile.join("Downloads");
    let dir = if downloads.is_dir() { downloads } else { profile };
    let st = unsafe { GetLocalTime() };
    dir.join(format!(
        "JustFind_{:04}{:02}{:02}_{:02}{:02}{:02}.{}",
        st.wYear,
        st.wMonth,
        st.wDay,
        st.wHour,
        st.wMinute,
        st.wSecond,
        format.extension()
    ))
}

pub type ExportSlot = Arc<Mutex<Option<Result<(PathBuf, usize), String>>>>;

fn open_export_pipe() -> io::Result<File> {
    let wide: Vec<u16> = OsStr::new(PIPE_NAME)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    for _ in 0..5 {
        match OpenOptions::new().read(true).write(true).open(PIPE_NAME) {
            Ok(f) => return Ok(f),
            Err(e) if e.raw_os_error() == Some(231) => {
                // ERROR_PIPE_BUSY: wait briefly for an available instance
                unsafe {
                    let _ = WaitNamedPipeW(PCWSTR(wide.as_ptr()), 500);
                }
            }
            Err(e) => return Err(e),
        }
    }
    OpenOptions::new().read(true).write(true).open(PIPE_NAME)
}

#[allow(clippy::too_many_arguments)]
pub fn spawn_export_job(
    hwnd_raw: usize,
    format: ExportFormat,
    text: String,
    filter: FilterKind,
    omit_patterns: Vec<String>,
    is_es: bool,
    result_slot: ExportSlot,
) {
    std::thread::spawn(move || {
        let outcome = (|| -> Result<(PathBuf, usize), String> {
            let mut pipe =
                open_export_pipe().map_err(|e| format!("No se pudo abrir pipe: {e}"))?;
            write_frame(
                &mut pipe,
                &ClientRequest::ExportQuery {
                    text,
                    filter,
                    omit_patterns,
                    max_rows: MAX_EXPORT_ROWS,
                },
            )
            .map_err(|e| format!("Error enviando ExportQuery: {e}"))?;

            let out_path = default_export_path(format);
            let file =
                File::create(&out_path).map_err(|e| format!("Error creando archivo: {e}"))?;
            let mut writer = BufWriter::with_capacity(64 * 1024, file);
            let mut header_written = false;
            let mut total_rows = 0usize;

            loop {
                match read_frame::<_, ServiceEvent>(&mut pipe) {
                    Ok(ServiceEvent::ExportChunk { rows, done }) => {
                        if !rows.is_empty() {
                            match format {
                                ExportFormat::Txt => write_rows_txt(&mut writer, &rows),
                                ExportFormat::Csv => {
                                    let res =
                                        write_rows_csv(&mut writer, &rows, !header_written, is_es);
                                    header_written = true;
                                    res
                                }
                            }
                            .map_err(|e| format!("Error escribiendo archivo: {e}"))?;
                            total_rows += rows.len();
                        }
                        if done {
                            if format == ExportFormat::Csv && !header_written {
                                write_rows_csv(&mut writer, &[], true, is_es)
                                    .map_err(|e| format!("Error escribiendo cabecera: {e}"))?;
                            }
                            writer
                                .flush()
                                .map_err(|e| format!("Error cerrando archivo: {e}"))?;
                            return Ok((out_path, total_rows));
                        }
                    }
                    Ok(ServiceEvent::Error { message }) => return Err(message),
                    Ok(_) => continue, // Ignore unrelated broadcasts
                    Err(e) => return Err(format!("Error leyendo ExportChunk: {e}")),
                }
            }
        })();

        *result_slot.lock().unwrap() = Some(outcome);
        if hwnd_raw != 0 {
            unsafe {
                let _ = PostMessageW(
                    HWND(hwnd_raw as *mut _),
                    WM_EXPORT_DONE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    });
}
