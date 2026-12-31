//! System output volume + mute monitoring on Linux, via `libpulse-binding` 2.30.1.
//!
//! On KDE Plasma 6 the audio server is PipeWire, which runs the `pipewire-pulse`
//! compatibility daemon, so ordinary libpulse clients work unchanged (see
//! docs/research-linux-wayland.md §5). We connect to the default sink and poll its
//! volume + mute every ~250 ms, emitting [`InputEvent::VolumeChanged`] whenever the value
//! changes. The first successful sample is treated as the baseline and emits no event.
//!
//! **Why polling instead of subscribe.** The app only needs ~2–4 Hz updates of a single
//! value, and polling is the simplest robust approach (a dropped subscription or a default-sink
//! change is handled naturally by re-resolving the default sink every cycle).
//!
//! **Threading / safety model.** `libpulse_binding::mainloop::threaded::Mainloop` is built on
//! `Rc` and is therefore `!Send`/`!Sync`: it must be created *and* used on a single thread. So
//! [`PulseVolume::spawn`] starts a dedicated thread that owns the mainloop, context and
//! introspector for their whole lifetime. PulseAudio dispatches introspect callbacks on the
//! mainloop's own internal C thread; we hand data back to our thread through
//! `Arc<Mutex<Option<T>>>` slots and wait by briefly taking the mainloop lock to read the
//! operation state, releasing it between polls so the C thread can always dispatch. This needs
//! no `unsafe` and none of the `Rc<RefCell<_>>` + `as_ptr()` signalling hack from the crate
//! docs. The connection result is reported back to `spawn` over a channel so a missing server
//! surfaces as a synchronous `Err`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use libpulse_binding as pulse;
use pulse::callbacks::ListResult;
use pulse::context::introspect::{Introspector, ServerInfo, SinkInfo};
use pulse::context::{Context, FlagSet, State};
use pulse::mainloop::threaded::Mainloop;
use pulse::operation::{Operation, State as OpState};
use pulse::volume::Volume;

use crate::app::InputEvent;

/// How often the default sink's volume+mute is sampled.
const POLL_INTERVAL: Duration = Duration::from_millis(250);
/// Upper bound for a single introspect round-trip to the (local) audio server.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);
/// Upper bound for the initial connection attempt.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);

/// A running volume monitor. Drains via [`PulseVolume::drain`].
pub struct PulseVolume {
    /// `VolumeChanged` events produced by the polling thread, drained by the run loop.
    queue: Arc<Mutex<Vec<InputEvent>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl PulseVolume {
    /// Connects to the default PulseAudio/PipeWire-pulse server and spawns the polling thread.
    ///
    /// Returns `Err` with a clear message when no pulse server is reachable — the caller should
    /// treat this as "volume reactions unavailable" and degrade gracefully.
    pub fn spawn() -> Result<PulseVolume, String> {
        let queue = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (result_tx, result_rx) = mpsc::channel::<Result<(), String>>();

        let thread = {
            let queue = Arc::clone(&queue);
            let stop = Arc::clone(&stop);
            thread::Builder::new()
                .name("catcursor-volume".into())
                .spawn(move || run_volume_thread(queue, stop, result_tx))
                .map_err(|e| format!("failed to spawn volume thread: {e}"))?
        };

        // Wait for the thread to report whether the connection succeeded.
        match result_rx.recv_timeout(CONNECT_TIMEOUT + Duration::from_secs(2)) {
            Ok(Ok(())) => Ok(PulseVolume { queue, stop, thread: Some(thread) }),
            Ok(Err(e)) => {
                stop.store(true, Ordering::Release);
                let _ = thread.join();
                Err(e)
            }
            Err(_) => {
                stop.store(true, Ordering::Release);
                let _ = thread.join();
                Err("timed out waiting for the volume monitor to connect to a pulse server"
                    .to_string())
            }
        }
    }

    /// Drains pending `VolumeChanged` events into `out` (called once per frame).
    pub fn drain(&mut self, out: &mut Vec<InputEvent>) {
        if let Ok(mut q) = self.queue.lock() {
            out.append(&mut q);
        }
    }
}

impl Drop for PulseVolume {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Dedicated-thread entry point: owns the mainloop/context, connects, then polls.
fn run_volume_thread(
    queue: Arc<Mutex<Vec<InputEvent>>>,
    stop: Arc<AtomicBool>,
    result_tx: mpsc::Sender<Result<(), String>>,
) {
    // Mainloop is !Send, so it is created and used entirely on this thread.
    let mut ml = match Mainloop::new() {
        Some(m) => m,
        None => {
            let _ = result_tx.send(Err("failed to create a PulseAudio mainloop".to_string()));
            return;
        }
    };
    let mut ctx = match Context::new(&ml, "catcursor") {
        Some(c) => c,
        None => {
            let _ = result_tx.send(Err(
                "failed to create a PulseAudio context (libpulse runtime too old?)".to_string(),
            ));
            return;
        }
    };
    if let Err(e) = ctx.connect(None, FlagSet::NOFLAGS, None) {
        let _ = result_tx.send(Err(format!("failed to initiate pulse connection: {e:?}")));
        return;
    }
    if let Err(e) = ml.start() {
        let _ = result_tx.send(Err(format!("failed to start pulse mainloop: {e:?}")));
        return;
    }

    if let Err(e) = wait_context_ready(&mut ml, &ctx, CONNECT_TIMEOUT) {
        let _ = result_tx.send(Err(e));
        ml.stop();
        return;
    }
    // Connected — tell spawn() we're good, then poll until asked to stop.
    let _ = result_tx.send(Ok(()));

    let intro = ctx.introspect();
    // `last` is the baseline: the first sample only records state and emits no event.
    let mut last: Option<(f32, bool)> = None;
    while !stop.load(Ordering::Acquire) {
        if let Some(sample) = poll_once(&mut ml, &intro) {
            let changed = last.map_or(false, |l| l != sample);
            if changed {
                if let Ok(mut q) = queue.lock() {
                    q.push(InputEvent::VolumeChanged { volume: sample.0, muted: sample.1 });
                }
            }
            last = Some(sample);
        }
        // Sleep in small slices so `stop` stays responsive.
        let slices = (POLL_INTERVAL.as_millis() / 10).max(1) as u32;
        for _ in 0..slices {
            if stop.load(Ordering::Acquire) {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
    ml.stop();
}

/// Blocks until the context reaches `Ready`, or returns `Err` on failure/timeout.
fn wait_context_ready(ml: &mut Mainloop, ctx: &Context, timeout: Duration) -> Result<(), String> {
    let start = Instant::now();
    loop {
        ml.lock();
        let st = ctx.get_state();
        ml.unlock();
        match st {
            State::Ready => return Ok(()),
            State::Failed | State::Terminated => {
                return Err(
                    "could not connect to a PulseAudio/PipeWire-pulse server \
                     (is pipewire-pulse or pulseaudio running?); volume reactions are disabled"
                        .to_string(),
                );
            }
            _ => {}
        }
        if start.elapsed() >= timeout {
            return Err(
                "timed out connecting to a PulseAudio/PipeWire-pulse server; \
                 volume reactions are disabled"
                    .to_string(),
            );
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// One polling cycle: resolve the current default sink, then read its volume + mute.
/// Returns `None` on any transient failure (the next cycle simply retries).
fn poll_once(ml: &mut Mainloop, intro: &Introspector) -> Option<(f32, bool)> {
    let name = fetch_default_sink_name(ml, intro)?;
    fetch_sink_sample(ml, intro, &name)
}

/// Asks the server for the current default sink's name.
fn fetch_default_sink_name(ml: &mut Mainloop, intro: &Introspector) -> Option<String> {
    let slot = Arc::new(Mutex::new(None::<String>));
    let slot2 = Arc::clone(&slot);
    ml.lock();
    let op = intro.get_server_info(move |info: &ServerInfo| {
        if let Ok(mut g) = slot2.lock() {
            *g = info.default_sink_name.as_deref().map(str::to_owned);
        }
    });
    ml.unlock();
    wait_op_done(ml, &op, REQUEST_TIMEOUT);
    drop(op);
    slot.lock().ok().and_then(|g| (*g).clone())
}

/// Reads one sink's average volume (as a fraction of NORMAL, 1.0 = 100%) and mute flag.
fn fetch_sink_sample(ml: &mut Mainloop, intro: &Introspector, name: &str) -> Option<(f32, bool)> {
    let slot = Arc::new(Mutex::new(None::<(f32, bool)>));
    let slot2 = Arc::clone(&slot);
    ml.lock();
    let op = intro.get_sink_info_by_name(name, move |res: ListResult<&SinkInfo>| {
        if let ListResult::Item(info) = res {
            // Raw ratio to PA_VOLUME_NORM (1.0 = 100%). Deliberately NOT VolumeLinear, which uses
            // PulseAudio's cubic software-volume curve and would not match the 0..1 linear value
            // catcore expects. Values can exceed 1.0 when over-amplified; catcore clamps.
            let avg = info.volume.avg();
            let fraction = avg.0 as f32 / Volume::NORMAL.0 as f32;
            let muted = info.mute;
            if let Ok(mut g) = slot2.lock() {
                *g = Some((fraction, muted));
            }
        }
    });
    ml.unlock();
    wait_op_done(ml, &op, REQUEST_TIMEOUT);
    drop(op);
    slot.lock().ok().and_then(|g| *g)
}

/// Waits until the operation leaves the `Running` state (callbacks have been dispatched) or the
/// timeout elapses. The mainloop lock is only held to read the state, and released between polls
/// so the internal C thread can always dispatch the completion callback.
fn wait_op_done<C: ?Sized>(ml: &mut Mainloop, op: &Operation<C>, timeout: Duration) -> bool {
    let start = Instant::now();
    loop {
        ml.lock();
        let st = op.get_state();
        ml.unlock();
        if st != OpState::Running {
            return true;
        }
        if start.elapsed() >= timeout {
            return false;
        }
        thread::sleep(Duration::from_millis(2));
    }
}
