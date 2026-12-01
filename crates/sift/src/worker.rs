use crate::explorer::HoveredVideo;
use sift_core::bitmap::Frame;
use sift_core::mf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

pub const WM_APP_FRAMES_READY: u32 = WM_APP + 10;

pub struct ReadyPayload {
    pub gen_id: u64,
    pub hover: HoveredVideo,
    pub frames: Vec<Frame>,
}

struct Job {
    gen_id: u64,
    hover: HoveredVideo,
    frame_count: u8,
    max_dim: u32,
}

pub struct FrameWorker {
    tx: mpsc::Sender<Job>,
    current_gen: Arc<AtomicU64>,
    ready: Arc<Mutex<Option<ReadyPayload>>>,
}

impl FrameWorker {
    pub fn spawn(notify_hwnd: HWND) -> Self {
        let (tx, rx) = mpsc::channel::<Job>();
        let current_gen = Arc::new(AtomicU64::new(0));
        let ready = Arc::new(Mutex::new(None));

        let gen_ref = Arc::clone(&current_gen);
        let ready_ref = Arc::clone(&ready);
        let hwnd_raw = notify_hwnd.0 as usize;

        thread::spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            while let Ok(mut job) = rx.recv() {
                // Drain queued older jobs and keep only the newest hover target.
                while let Ok(newer) = rx.try_recv() {
                    job = newer;
                }
                if gen_ref.load(Ordering::Acquire) != job.gen_id {
                    continue;
                }

                if let Ok(frames) =
                    mf::load_or_extract_frames(&job.hover.path, job.frame_count, job.max_dim)
                {
                    if !frames.is_empty() && gen_ref.load(Ordering::Acquire) == job.gen_id {
                        if let Ok(mut slot) = ready_ref.lock() {
                            *slot = Some(ReadyPayload {
                                gen_id: job.gen_id,
                                hover: job.hover,
                                frames,
                            });
                        }
                        unsafe {
                            let _ = PostMessageW(
                                HWND(hwnd_raw as *mut _),
                                WM_APP_FRAMES_READY,
                                WPARAM(job.gen_id as usize),
                                LPARAM(0),
                            );
                        }
                    }
                }
            }
            unsafe {
                CoUninitialize();
            }
        });

        Self {
            tx,
            current_gen,
            ready,
        }
    }

    pub fn cancel_pending(&self) -> u64 {
        self.current_gen.fetch_add(1, Ordering::AcqRel) + 1
    }

    pub fn request(&self, hover: HoveredVideo, frame_count: u8, max_dim: u32) -> u64 {
        let gen_id = self.cancel_pending();
        let _ = self.tx.send(Job {
            gen_id,
            hover,
            frame_count,
            max_dim,
        });
        gen_id
    }

    pub fn take_ready(&self, expected_gen: u64) -> Option<ReadyPayload> {
        let mut slot = self.ready.lock().ok()?;
        let payload = slot.take()?;
        if payload.gen_id == expected_gen
            && self.current_gen.load(Ordering::Acquire) == expected_gen
        {
            Some(payload)
        } else {
            None
        }
    }
}
