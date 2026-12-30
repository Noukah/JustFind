use file_index_core::ipc::{
    decode_frame, encode_frame, ClientRequest, ServiceEvent, IPC_PROTOCOL_VERSION,
    MAX_FRAME_BYTES, PIPE_NAME,
};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_IO_PENDING, HANDLE, LPARAM, WPARAM,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_FLAGS_AND_ATTRIBUTES, FILE_FLAG_OVERLAPPED,
    FILE_GENERIC_READ, FILE_WRITE_DATA, OPEN_EXISTING,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject, INFINITE};
use windows::Win32::System::IO::{GetOverlappedResult, OVERLAPPED};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_USER};

pub const WM_PIPE_EVENT: u32 = WM_USER + 1;

pub enum PipeMsg {
    Connected,
    Disconnected,
    Event(ServiceEvent),
}

pub struct PipeClient {
    req_tx: Sender<ClientRequest>,
    pub msg_rx: Receiver<PipeMsg>,
    stop: Arc<AtomicBool>,
}

impl PipeClient {
    pub fn start(hwnd_raw: usize) -> Self {
        let (req_tx, req_rx) = mpsc::channel::<ClientRequest>();
        let (msg_tx, msg_rx) = mpsc::channel::<PipeMsg>();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);

        std::thread::spawn(move || {
            run_client_loop(hwnd_raw, req_rx, msg_tx, stop_bg);
        });

        Self {
            req_tx,
            msg_rx,
            stop,
        }
    }

    pub fn send(&self, req: ClientRequest) {
        let _ = self.req_tx.send(req);
    }
}

impl Drop for PipeClient {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn notify_ui(hwnd_raw: usize) {
    if hwnd_raw != 0 {
        unsafe {
            let hwnd = windows::Win32::Foundation::HWND(hwnd_raw as *mut _);
            let _ = PostMessageW(hwnd, WM_PIPE_EVENT, WPARAM(0), LPARAM(0));
        }
    }
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn write_all_ov(handle: HANDLE, buf: &[u8]) -> std::io::Result<()> {
    let mut off = 0;
    while off < buf.len() {
        unsafe {
            let ev = CreateEventW(None, true, false, None)
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            let mut ov = OVERLAPPED {
                hEvent: ev,
                ..Default::default()
            };
            let mut written = 0u32;
            let res = WriteFile(handle, Some(&buf[off..]), Some(&mut written), Some(&mut ov));
            let final_w = match res {
                Ok(()) => Ok(written),
                Err(e) => {
                    if GetLastError() == ERROR_IO_PENDING {
                        let _ = WaitForSingleObject(ev, INFINITE);
                        GetOverlappedResult(handle, &ov, &mut written, true).map(|_| written)
                    } else {
                        Err(e)
                    }
                }
            };
            let _ = CloseHandle(ev);
            let n = final_w.map_err(|e| std::io::Error::other(e.to_string()))? as usize;
            if n == 0 {
                return Err(std::io::Error::new(std::io::ErrorKind::WriteZero, "zero"));
            }
            off += n;
        }
    }
    Ok(())
}

fn read_exact_ov(handle: HANDLE, buf: &mut [u8]) -> std::io::Result<()> {
    let mut off = 0;
    while off < buf.len() {
        unsafe {
            let ev = CreateEventW(None, true, false, None)
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            let mut ov = OVERLAPPED {
                hEvent: ev,
                ..Default::default()
            };
            let mut read = 0u32;
            let res = ReadFile(handle, Some(&mut buf[off..]), Some(&mut read), Some(&mut ov));
            let final_r = match res {
                Ok(()) => Ok(read),
                Err(e) => {
                    if GetLastError() == ERROR_IO_PENDING {
                        let _ = WaitForSingleObject(ev, INFINITE);
                        GetOverlappedResult(handle, &ov, &mut read, true).map(|_| read)
                    } else {
                        Err(e)
                    }
                }
            };
            let _ = CloseHandle(ev);
            let n = final_r.map_err(|e| std::io::Error::other(e.to_string()))? as usize;
            if n == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "eof",
                ));
            }
            off += n;
        }
    }
    Ok(())
}

fn run_client_loop(
    hwnd_raw: usize,
    req_rx: Receiver<ClientRequest>,
    msg_tx: Sender<PipeMsg>,
    stop: Arc<AtomicBool>,
) {
    let mut backoff_ms = 200u64;
    let wide_pipe = to_wide(PIPE_NAME);

    while !stop.load(Ordering::Relaxed) {
        let handle = unsafe {
            CreateFileW(
                PCWSTR(wide_pipe.as_ptr()),
                FILE_GENERIC_READ.0 | FILE_WRITE_DATA.0,
                Default::default(),
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(FILE_FLAG_OVERLAPPED.0),
                None,
            )
        };

        let Ok(h) = handle else {
            // Drain queued requests while disconnected
            while req_rx.try_recv().is_ok() {}
            std::thread::sleep(Duration::from_millis(backoff_ms));
            backoff_ms = (backoff_ms * 2).min(5_000);
            continue;
        };

        backoff_ms = 200;
        let _ = msg_tx.send(PipeMsg::Connected);
        notify_ui(hwnd_raw);

        // Protocol handshake + initial status
        if let Ok(hello) = encode_frame(&ClientRequest::Hello {
            version: IPC_PROTOCOL_VERSION,
        }) {
            let _ = write_all_ov(h, &hello);
        }
        if let Ok(frame) = encode_frame(&ClientRequest::Status) {
            let _ = write_all_ov(h, &frame);
        }

        let disconnected = Arc::new(AtomicBool::new(false));
        let disc_r = Arc::clone(&disconnected);
        let msg_tx_r = msg_tx.clone();
        let h_raw = h.0 as usize;

        let reader = std::thread::spawn(move || {
            let rh = HANDLE(h_raw as *mut _);
            let mut len_buf = [0u8; 4];
            loop {
                if read_exact_ov(rh, &mut len_buf).is_err() {
                    break;
                }
                let len = u32::from_le_bytes(len_buf) as usize;
                if len > MAX_FRAME_BYTES {
                    break;
                }
                let mut payload = vec![0u8; len];
                if read_exact_ov(rh, &mut payload).is_err() {
                    break;
                }
                if let Ok(ev) = decode_frame::<ServiceEvent>(&payload) {
                    if msg_tx_r.send(PipeMsg::Event(ev)).is_err() {
                        break;
                    }
                    notify_ui(hwnd_raw);
                }
            }
            disc_r.store(true, Ordering::Relaxed);
        });

        while !stop.load(Ordering::Relaxed) && !disconnected.load(Ordering::Relaxed) {
            match req_rx.recv_timeout(Duration::from_millis(100)) {
                Ok(first) => {
                    // Three-slot draining: coalesce bursty Query and FolderChildCount requests
                    // (latest-wins) while preserving all control messages (Status, Rescan, SetPaused).
                    let mut latest_query: Option<ClientRequest> = None;
                    let mut latest_folder_count: Option<ClientRequest> = None;
                    let mut controls: Vec<ClientRequest> = Vec::new();
                    let mut push_req = |r: ClientRequest| match r {
                        ClientRequest::Query { .. } => latest_query = Some(r),
                        ClientRequest::FolderChildCount { .. } => latest_folder_count = Some(r),
                        other => controls.push(other),
                    };
                    push_req(first);
                    while let Ok(next) = req_rx.try_recv() {
                        push_req(next);
                    }
                    let mut write_failed = false;
                    for item in latest_query
                        .into_iter()
                        .chain(latest_folder_count)
                        .chain(controls)
                    {
                        if let Ok(frame) = encode_frame(&item) {
                            if write_all_ov(h, &frame).is_err() {
                                write_failed = true;
                                break;
                            }
                        }
                    }
                    if write_failed {
                        break;
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }

        unsafe {
            let _ = CloseHandle(h);
        }
        let _ = reader.join();
        let _ = msg_tx.send(PipeMsg::Disconnected);
        notify_ui(hwnd_raw);
    }
}
