//! System output-volume monitoring via Core Audio COM interfaces, polled on a dedicated
//! thread — `docs/research-windows.md` §4.
//!
//! Polling (not `RegisterControlChangeNotify`) is deliberate: at 4 Hz the callback
//! machinery (apartment message pump + `IMMNotificationClient` for device changes)
//! adds complexity for no benefit — the cat's volume reaction is a visual ear-twitch.
//!
//! The thread owns the whole COM chain: `CoInitializeEx(STA)` → `IMMDeviceEnumerator` →
//! default eRender/eConsole `IMMDevice` → `IAudioEndpointVolume`. The endpoint is
//! re-acquired when a call fails (default device unplugged/switched) and periodically
//! (~every 10 s) so a default-device *switch* that leaves the old endpoint valid is
//! still noticed (§4.2). The first successful sample is a silent baseline; only changes
//! emit `InputEvent::VolumeChanged`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::Duration;

use windows::Win32::Media::Audio::{eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
};

use crate::app::InputEvent;

/// Poll interval — 4 Hz (§4.2).
const POLL_INTERVAL: Duration = Duration::from_millis(250);
/// Re-acquire the endpoint chain every N ticks even when healthy (~10 s at 4 Hz) so
/// default-device switches are picked up (§4.2).
const REACQUIRE_EVERY_TICKS: u32 = 40;

/// Owns the volume polling thread. Dropping it signals the thread to exit and joins it
/// (worst-case wait = one poll interval). `Send` — all fields are.
pub struct VolumePoller {
    rx: mpsc::Receiver<InputEvent>,
    shutdown: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl VolumePoller {
    /// Spawns the polling thread. Cannot fail the caller: if the OS refuses the thread
    /// spawn (practically unheard of) the poller degrades to a silent no-op and the
    /// error is logged, because the required API returns `Self`, not `Result`.
    pub fn spawn() -> VolumePoller {
        let (tx, rx) = mpsc::channel::<InputEvent>();
        let shutdown = Arc::new(AtomicBool::new(false));
        let thread = {
            let shutdown = Arc::clone(&shutdown);
            thread::Builder::new()
                .name("catcursor-volume".to_string())
                .spawn(move || poll_thread_main(tx, shutdown))
        };
        match thread {
            Ok(handle) => VolumePoller { rx, shutdown, thread: Some(handle) },
            Err(e) => {
                // `tx` was dropped with the failed closure, so `rx` is disconnected and
                // `drain` simply yields nothing.
                eprintln!("catcursor: failed to spawn volume poll thread: {e}");
                VolumePoller { rx, shutdown, thread: None }
            }
        }
    }

    /// Drains pending `VolumeChanged` events into `out` (non-blocking). Call once per
    /// frame on the main thread.
    pub fn drain(&mut self, out: &mut Vec<InputEvent>) {
        while let Ok(ev) = self.rx.try_recv() {
            out.push(ev);
        }
    }
}

impl Drop for VolumePoller {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

/// Acquires the default render endpoint's volume interface. Every COM call here is the
/// unavoidable FFI kind (§4.1); the required feature flags (`Win32_Media_Audio`,
/// `Win32_Media_Audio_Endpoints`, `Win32_System_Com`, `Win32_System_Com_StructuredStorage`,
/// `Win32_System_Variant`) are already in Cargo.toml.
fn acquire_endpoint() -> windows::core::Result<IAudioEndpointVolume> {
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }?;
    let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }?;
    // COM reference counting keeps the endpoint alive after `enumerator`/`device` drop,
    // so only the IAudioEndpointVolume needs to be stored.
    let endpoint: IAudioEndpointVolume = unsafe { device.Activate(CLSCTX_ALL, None) }?;
    Ok(endpoint)
}

/// Polls `(master_volume_scalar 0.0..=1.0, muted)` once. On any COM error the caller
/// drops the endpoint and re-acquires it next tick (§4.2).
fn poll_endpoint(endpoint: &IAudioEndpointVolume) -> windows::core::Result<(f32, bool)> {
    let volume = unsafe { endpoint.GetMasterVolumeLevelScalar() }?;
    let muted = unsafe { endpoint.GetMute() }?.as_bool();
    Ok((volume, muted))
}

fn poll_thread_main(tx: mpsc::Sender<InputEvent>, shutdown: Arc<AtomicBool>) {
    // Each thread needs its own COM init; STA is the conventional choice (§4.2).
    // HRESULT, not Result — `.ok()` maps S_OK/S_FALSE to Ok. If init fails (e.g.
    // RPC_E_CHANGED_MODE) we cannot poll at all, so the thread exits silently; the
    // app simply never sees volume events.
    if unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok().is_err() {
        return;
    }

    let mut endpoint: Option<IAudioEndpointVolume> = None;
    let mut ticks_since_acquire: u32 = 0;
    // `None` until the first successful sample — the baseline must not emit an event.
    let mut last: Option<(f32, bool)> = None;

    while !shutdown.load(Ordering::SeqCst) {
        if endpoint.is_none() || ticks_since_acquire >= REACQUIRE_EVERY_TICKS {
            match acquire_endpoint() {
                Ok(ep) => {
                    endpoint = Some(ep);
                    ticks_since_acquire = 0;
                }
                Err(_) => endpoint = None, // no default device (yet) — retry next tick
            }
        }

        if let Some(ep) = &endpoint {
            match poll_endpoint(ep) {
                Ok(sample) => {
                    ticks_since_acquire += 1;
                    if let Some(last_sample) = last {
                        if last_sample != sample {
                            // Unbounded send: never blocks this worker; volume changes
                            // are rare (user-driven), so the queue cannot grow
                            // meaningfully even if the main thread stalls.
                            let _ = tx.send(InputEvent::VolumeChanged {
                                volume: sample.0,
                                muted: sample.1,
                            });
                        }
                    }
                    last = Some(sample);
                }
                Err(_) => {
                    // Device unplugged/invalidated — re-acquire on the next tick.
                    endpoint = None;
                }
            }
        }

        thread::sleep(POLL_INTERVAL);
    }

    drop(endpoint);
    unsafe { CoUninitialize() };
}
