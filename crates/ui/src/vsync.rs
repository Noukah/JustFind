//! Native monitor refresh-rate animation pacer backed by `DwmFlush()`.
//!
//! Uses a single background thread parked on a `Condvar` when idle (< 0.1% CPU, zero ticks)
//! and posts coalesced `WM_VSYNC_TICK` messages while animations are running.
//! Falls back automatically to a 16 ms sleep if DWM is unavailable (e.g. basic RDP / locked session).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_USER};

pub const WM_VSYNC_TICK: u32 = WM_USER + 5;

struct PacerState {
    active: bool,
    stop: bool,
    target_hwnd: usize,
}

pub struct VsyncPacer {
    shared: Arc<(Mutex<PacerState>, Condvar)>,
    tick_in_flight: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl VsyncPacer {
    pub fn new() -> Self {
        let shared = Arc::new((
            Mutex::new(PacerState {
                active: false,
                stop: false,
                target_hwnd: 0,
            }),
            Condvar::new(),
        ));
        let tick_in_flight = Arc::new(AtomicBool::new(false));

        let shared_t = Arc::clone(&shared);
        let inflight_t = Arc::clone(&tick_in_flight);
        let handle = thread::Builder::new()
            .name("justfind-vsync".to_string())
            .spawn(move || {
                let (lock, cvar) = &*shared_t;
                loop {
                    let target = {
                        let mut st = lock.lock().unwrap();
                        while !st.stop && !st.active {
                            st = cvar.wait(st).unwrap();
                        }
                        if st.stop {
                            break;
                        }
                        st.target_hwnd
                    };

                    // Never hold the mutex across DwmFlush so shutdown/set_active return immediately.
                    let t0 = Instant::now();
                    let res = unsafe { DwmFlush() };
                    if res.is_err() || t0.elapsed() < Duration::from_millis(1) {
                        thread::sleep(Duration::from_millis(16));
                    }

                    let still_active = {
                        let st = lock.lock().unwrap();
                        !st.stop && st.active && st.target_hwnd == target
                    };
                    if still_active && target != 0 {
                        // Coalesce ticks so 240 Hz displays never flood the UI message queue.
                        if inflight_t
                            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
                            .is_ok()
                        {
                            let posted = unsafe {
                                PostMessageW(
                                    HWND(target as *mut _),
                                    WM_VSYNC_TICK,
                                    WPARAM(0),
                                    LPARAM(0),
                                )
                            };
                            if posted.is_err() {
                                inflight_t.store(false, Ordering::Release);
                            }
                        }
                    }
                }
            })
            .ok();

        Self {
            shared,
            tick_in_flight,
            thread: handle,
        }
    }

    pub fn set_active(&self, active: bool, hwnd: HWND) {
        let (lock, cvar) = &*self.shared;
        let mut st = lock.lock().unwrap();
        st.active = active;
        st.target_hwnd = hwnd.0 as usize;
        if active {
            cvar.notify_all();
        } else {
            self.tick_in_flight.store(false, Ordering::Release);
        }
    }

    pub fn ack_tick(&self) {
        self.tick_in_flight.store(false, Ordering::Release);
    }

    pub fn shutdown(&mut self) {
        {
            let (lock, cvar) = &*self.shared;
            let mut st = lock.lock().unwrap();
            st.stop = true;
            st.active = false;
            cvar.notify_all();
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Default for VsyncPacer {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for VsyncPacer {
    fn drop(&mut self) {
        self.shutdown();
    }
}
