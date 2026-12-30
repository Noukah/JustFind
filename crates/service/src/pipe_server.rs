use crate::store::MultiVolumeStore;
use file_index_core::ipc::{
    decode_frame, encode_frame, ClientRequest, ServiceEvent, IPC_PROTOCOL_VERSION, MAX_FRAME_BYTES,
};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, LocalFree, ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, HANDLE, HLOCAL,
    INVALID_HANDLE_VALUE,
};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::Storage::FileSystem::{
    FlushFileBuffers, ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED,
    PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject, INFINITE};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

pub const PIPE_SDDL: &str = "D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x0012019b;;;IU)S:(ML;;NW;;;ME)";
pub const DEFAULT_RESCAN_COOLDOWN_SECS: u64 = 60;

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

pub struct ServerContext {
    pub store: Arc<RwLock<MultiVolumeStore>>,
    pub stop: Arc<AtomicBool>,
    pub paused: Arc<AtomicBool>,
    pub rescan_cooldown: Duration,
    last_rescan: Mutex<Option<Instant>>,
    rescan_callback: Arc<dyn Fn() + Send + Sync>,
    next_client_id: AtomicU64,
    clients: Mutex<Vec<(u64, std::sync::mpsc::Sender<ServiceEvent>)>>,
}

impl ServerContext {
    pub fn new(
        store: Arc<RwLock<MultiVolumeStore>>,
        stop: Arc<AtomicBool>,
        rescan_cooldown: Duration,
        rescan_callback: Arc<dyn Fn() + Send + Sync>,
    ) -> Arc<Self> {
        Arc::new(Self {
            store,
            stop,
            paused: Arc::new(AtomicBool::new(false)),
            rescan_cooldown,
            last_rescan: Mutex::new(None),
            rescan_callback,
            next_client_id: AtomicU64::new(1),
            clients: Mutex::new(Vec::new()),
        })
    }

    pub fn broadcast(&self, ev: ServiceEvent) {
        let mut clients = self.clients.lock().unwrap();
        clients.retain(|(_, tx)| tx.send(ev.clone()).is_ok());
    }

    pub fn try_trigger_rescan(&self) -> Result<(), String> {
        {
            let guard = self.store.read().unwrap();
            if guard.is_scanning() {
                return Err("Escaneo ya en curso".to_string());
            }
        }
        let mut last = self.last_rescan.lock().unwrap();
        if let Some(prev) = *last {
            let elapsed = prev.elapsed();
            if elapsed < self.rescan_cooldown {
                let rem = (self.rescan_cooldown - elapsed).as_secs().max(1);
                return Err(format!("Espera {rem}s antes de reescanear nuevamente"));
            }
        }
        *last = Some(Instant::now());
        drop(last);
        (self.rescan_callback)();
        Ok(())
    }

    pub fn handle_request(&self, req: ClientRequest, active_gen: &AtomicU64) -> Option<ServiceEvent> {
        match req {
            ClientRequest::Hello { version } => Some(ServiceEvent::HelloReply {
                version: IPC_PROTOCOL_VERSION,
                compatible: version == IPC_PROTOCOL_VERSION,
            }),
            ClientRequest::Status => {
                let s = self.store.read().unwrap();
                Some(ServiceEvent::StatusReply {
                    total_entries: s.total_entries(),
                    scanning: s.is_scanning(),
                    paused: self.paused.load(Ordering::Relaxed),
                    index_gen: s.index_gen,
                })
            }
            ClientRequest::SetPaused(p) => {
                self.paused.store(p, Ordering::Relaxed);
                let s = self.store.read().unwrap();
                let reply = ServiceEvent::StatusReply {
                    total_entries: s.total_entries(),
                    scanning: s.is_scanning(),
                    paused: p,
                    index_gen: s.index_gen,
                };
                self.broadcast(reply.clone());
                Some(reply)
            }
            ClientRequest::Rescan => match self.try_trigger_rescan() {
                Ok(()) => {
                    let s = self.store.read().unwrap();
                    Some(ServiceEvent::StatusReply {
                        total_entries: s.total_entries(),
                        scanning: true,
                        paused: self.paused.load(Ordering::Relaxed),
                        index_gen: s.index_gen,
                    })
                }
                Err(msg) => Some(ServiceEvent::Error { message: msg }),
            },
            ClientRequest::Query {
                gen_id,
                text,
                offset,
                limit,
                filter,
                sort_col,
                sort_order,
                omit_patterns,
            } => {
                active_gen.store(gen_id, Ordering::Relaxed);
                let s = self.store.read().unwrap();
                s.query(
                    &text,
                    filter,
                    sort_col,
                    sort_order,
                    &omit_patterns,
                    offset,
                    limit,
                    gen_id,
                    active_gen,
                )
                .map(|(total_matches, rows)| ServiceEvent::QueryResult {
                    gen_id,
                    total_matches,
                    rows,
                })
            }
            ClientRequest::FolderChildCount {
                req_id,
                drive,
                entry_idx,
                index_gen,
            } => {
                let s = self.store.read().unwrap();
                s.count_folder_children(drive, entry_idx, index_gen)
                    .map(|(files, dirs)| ServiceEvent::FolderChildCountReply {
                        req_id,
                        drive,
                        entry_idx,
                        index_gen,
                        files,
                        dirs,
                    })
            }
            ClientRequest::ExportQuery { .. } => None,
        }
    }
}

struct PipeHandle(HANDLE);
unsafe impl Send for PipeHandle {}
unsafe impl Sync for PipeHandle {}

impl Drop for PipeHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = DisconnectNamedPipe(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

fn create_pipe_instance(
    pipe_name: &str,
    sddl: Option<&str>,
    first: bool,
) -> windows::core::Result<PipeHandle> {
    let wide_name = to_wide(pipe_name);
    let mut open_mode = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
    if first {
        open_mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    let pipe_mode = PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;

    unsafe {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        let mut sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: std::ptr::null_mut(),
            bInheritHandle: false.into(),
        };
        let sa_ptr = if let Some(sddl_str) = sddl {
            let wide_sddl = to_wide(sddl_str);
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(wide_sddl.as_ptr()),
                SDDL_REVISION_1,
                &mut sd,
                None,
            )?;
            sa.lpSecurityDescriptor = sd.0;
            Some(&sa as *const SECURITY_ATTRIBUTES)
        } else {
            None
        };

        let h = CreateNamedPipeW(
            PCWSTR(wide_name.as_ptr()),
            open_mode,
            pipe_mode,
            PIPE_UNLIMITED_INSTANCES,
            64 * 1024,
            64 * 1024,
            0,
            sa_ptr,
        );

        if !sd.0.is_null() {
            let _ = LocalFree(HLOCAL(sd.0));
        }

        if h == INVALID_HANDLE_VALUE {
            return Err(windows::core::Error::from_win32());
        }
        Ok(PipeHandle(h))
    }
}

fn read_exact_overlapped(handle: HANDLE, buf: &mut [u8], stop: &AtomicBool) -> std::io::Result<()> {
    let mut offset = 0;
    while offset < buf.len() {
        if stop.load(Ordering::Relaxed) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "stopped",
            ));
        }
        unsafe {
            let event = CreateEventW(None, true, false, None)
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            let mut ov = OVERLAPPED {
                hEvent: event,
                ..Default::default()
            };
            let mut read = 0u32;
            let res = ReadFile(
                handle,
                Some(&mut buf[offset..]),
                Some(&mut read),
                Some(&mut ov),
            );
            let final_read = match res {
                Ok(()) => Ok(read),
                Err(e) => {
                    if GetLastError() == ERROR_IO_PENDING {
                        let _ = WaitForSingleObject(event, INFINITE);
                        GetOverlappedResult(handle, &ov, &mut read, true).map(|_| read)
                    } else {
                        Err(e)
                    }
                }
            };
            let _ = CloseHandle(event);
            let n = final_read.map_err(|e| std::io::Error::other(e.to_string()))? as usize;
            if n == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "pipe closed",
                ));
            }
            offset += n;
        }
    }
    Ok(())
}

fn write_all_overlapped(handle: HANDLE, buf: &[u8]) -> std::io::Result<()> {
    let mut offset = 0;
    while offset < buf.len() {
        unsafe {
            let event = CreateEventW(None, true, false, None)
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            let mut ov = OVERLAPPED {
                hEvent: event,
                ..Default::default()
            };
            let mut written = 0u32;
            let res = WriteFile(
                handle,
                Some(&buf[offset..]),
                Some(&mut written),
                Some(&mut ov),
            );
            let final_written = match res {
                Ok(()) => Ok(written),
                Err(e) => {
                    if GetLastError() == ERROR_IO_PENDING {
                        let _ = WaitForSingleObject(event, INFINITE);
                        GetOverlappedResult(handle, &ov, &mut written, true).map(|_| written)
                    } else {
                        Err(e)
                    }
                }
            };
            let _ = CloseHandle(event);
            let n = final_written.map_err(|e| std::io::Error::other(e.to_string()))? as usize;
            if n == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::WriteZero,
                    "pipe write zero",
                ));
            }
            offset += n;
        }
    }
    Ok(())
}

pub fn run_pipe_server(
    pipe_name: String,
    sddl: Option<String>,
    ctx: Arc<ServerContext>,
    ready_signal: Option<std::sync::mpsc::Sender<()>>,
) -> windows::core::Result<()> {
    let mut first = true;
    let mut signaled = false;

    while !ctx.stop.load(Ordering::Relaxed) {
        let pipe = create_pipe_instance(&pipe_name, sddl.as_deref(), first)?;
        first = false;

        if !signaled {
            if let Some(tx) = &ready_signal {
                let _ = tx.send(());
            }
            signaled = true;
        }

        let connected = unsafe {
            let event = CreateEventW(None, true, false, None)?;
            let mut ov = OVERLAPPED {
                hEvent: event,
                ..Default::default()
            };
            let res = ConnectNamedPipe(pipe.0, Some(&mut ov));
            let ok = match res {
                Ok(()) => true,
                Err(_) => {
                    let err = GetLastError();
                    if err == ERROR_PIPE_CONNECTED {
                        true
                    } else if err == ERROR_IO_PENDING {
                        // Poll every 100ms so `stop` can cancel cleanly via CancelIoEx
                        loop {
                            let wait = WaitForSingleObject(event, 100);
                            if wait.0 == 0 {
                                let mut dummy = 0u32;
                                break GetOverlappedResult(pipe.0, &ov, &mut dummy, false).is_ok();
                            }
                            if ctx.stop.load(Ordering::Relaxed) {
                                let _ = CancelIoEx(pipe.0, Some(&ov));
                                let _ = WaitForSingleObject(event, 500);
                                break false;
                            }
                        }
                    } else {
                        false
                    }
                }
            };
            let _ = CloseHandle(event);
            ok
        };

        if !connected || ctx.stop.load(Ordering::Relaxed) {
            break;
        }

        let client_ctx = Arc::clone(&ctx);
        std::thread::spawn(move || handle_client(pipe, client_ctx));
    }

    Ok(())
}

fn handle_client(pipe: PipeHandle, ctx: Arc<ServerContext>) {
    let client_id = ctx.next_client_id.fetch_add(1, Ordering::Relaxed);
    let active_gen = AtomicU64::new(0);
    let (tx, rx) = std::sync::mpsc::channel::<ServiceEvent>();
    {
        ctx.clients.lock().unwrap().push((client_id, tx.clone()));
    }

    let raw_handle = pipe.0 .0 as usize;
    let stop_writer = Arc::clone(&ctx.stop);
    let writer_thread = std::thread::spawn(move || {
        let h = HANDLE(raw_handle as *mut _);
        while let Ok(ev) = rx.recv() {
            if stop_writer.load(Ordering::Relaxed) {
                break;
            }
            if let Ok(frame) = encode_frame(&ev) {
                if write_all_overlapped(h, &frame).is_err() {
                    break;
                }
            }
        }
    });

    let mut len_buf = [0u8; 4];
    loop {
        if read_exact_overlapped(pipe.0, &mut len_buf, &ctx.stop).is_err() {
            break;
        }
        let len = u32::from_le_bytes(len_buf) as usize;
        if len > MAX_FRAME_BYTES {
            let _ = tx.send(ServiceEvent::Error {
                message: format!("Trama excede límite máximo de {MAX_FRAME_BYTES} bytes"),
            });
            break;
        }
        let mut payload = vec![0u8; len];
        if read_exact_overlapped(pipe.0, &mut payload, &ctx.stop).is_err() {
            break;
        }
        let req: ClientRequest = match decode_frame(&payload) {
            Ok(r) => r,
            Err(e) => {
                let _ = tx.send(ServiceEvent::Error {
                    message: format!("Error decodificando solicitud: {e}"),
                });
                break;
            }
        };
        if let ClientRequest::ExportQuery {
            text,
            filter,
            omit_patterns,
            max_rows,
        } = req
        {
            // Detach from broadcasts and join writer thread before streaming directly on the pipe.
            ctx.clients.lock().unwrap().retain(|(id, _)| *id != client_id);
            drop(tx);
            let _ = writer_thread.join();

            let mut write_ok = true;
            {
                let s = ctx.store.read().unwrap();
                s.export_query(&text, filter, &omit_patterns, max_rows, &ctx.stop, |rows| {
                    if let Ok(frame) = encode_frame(&ServiceEvent::ExportChunk { rows, done: false }) {
                        if write_all_overlapped(pipe.0, &frame).is_err() {
                            write_ok = false;
                            return false;
                        }
                    }
                    true
                });
            }
            if write_ok {
                if let Ok(frame) =
                    encode_frame(&ServiceEvent::ExportChunk { rows: Vec::new(), done: true })
                {
                    let _ = write_all_overlapped(pipe.0, &frame);
                }
                unsafe {
                    let _ = FlushFileBuffers(pipe.0);
                }
            }
            drop(pipe);
            return;
        }
        if let Some(reply) = ctx.handle_request(req, &active_gen) {
            if tx.send(reply).is_err() {
                break;
            }
        }
    }

    ctx.clients.lock().unwrap().retain(|(id, _)| *id != client_id);
    drop(tx);
    let _ = writer_thread.join();
    drop(pipe);
}
