//! Port of `CatCursor/System/SoundEngine.swift` — the cat-cursor audio engine.
//!
//! Plays the original cat-cursor-xi.vercel.app MP3 recordings via rodio, matching the
//! site's exact coat pitch scaling, non-repeating meow/mew selection, loop boundaries,
//! state transition cues (`rub`/`drop`/`fall`), and smooth fade-in / fade-out envelopes.
//!
//! ## rodio 0.23 mapping (verified against the rodio-0.23.0 crate source)
//!
//! | Swift (AVFoundation)                       | rodio 0.23 (this port) |
//! |--------------------------------------------|------------------------|
//! | `AVAudioEngine` + `mainMixerNode`          | `DeviceSinkBuilder::open_default_sink()` → `MixerDeviceSink` (kept alive) + `Mixer` (`sink.mixer().clone()`); opened lazily in `ensure_started` |
//! | `AVAudioPlayerNode` per voice              | one `Player` per voice (`Player::connect_new(&mixer)`) |
//! | `AVAudioUnitVarispeed.rate`                | `Player::set_speed(f32)` — resampling with pitch+speed coupled, same semantics as varispeed |
//! | `player.volume`                            | `Player::set_volume(f32)` |
//! | `mainMixerNode.outputVolume` (master gain) | distributed per player: every voice gain `x` is applied as `x * effective_master()` (a linear gain distributes over a sum mix; rodio's `Mixer` has no master gain stage) |
//! | `scheduleBuffer(buf, options: .loops)`     | pre-sliced `SamplesBuffer` + `Source::repeat_infinite()` |
//! | `scheduleBuffer(buf)` (one-shot)           | `Player::append(buffer.clone())` |
//! | `AVAudioFile` decode to 44.1 kHz mono      | `Decoder::new_mp3` → `Vec<f32>` → `SamplesBuffer`; the bundled assets already are 44.1 kHz mono and the `Mixer` converts sources to the device format |
//! | `DispatchQueue.main.asyncAfter(2.4)`       | deadline timestamp checked per-frame in `sync_state` (this engine is frame-driven) |
//! | `CACurrentMediaTime()`                     | `Instant` elapsed seconds since engine creation (only differences are used) |
//! | `Int.random` / `Float.random`              | small xorshift64* PRNG seeded from `RandomState` (avoids an extra dependency) |
//!
//! When no audio output device exists, `ensure_started` fails and the engine degrades
//! to a silent no-op; asset decoding is device-independent, so `loaded_asset_count()`
//! still reports the decoded assets.
//!
//! Deviations from the Swift original (all forced by the rodio API, see report):
//! - Voices/`Player`s are created lazily on first `ensure_started` (rodio players need a
//!   live `Mixer`) instead of eagerly in `init`; assets decode lazily on first use.
//! - `stop_all` drops the device sink (rodio has no "stop but keep" stream) and
//!   `ensure_started` re-opens it — equivalent to Swift's `engine.stop()` / `engine.start()`.
//! - The purr-preview stop timer is checked per-frame in `sync_state` instead of a
//!   main-queue `DispatchWorkItem`.

#![allow(dead_code)] // Not yet wired into the platform layer (main.rs only declares `mod sound;`).

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::OnceLock;
use std::time::Instant;

use catcore::types::{CatClip, CatCoat, CatSoundCategory, CatSoundCue, CatSoundPolicy};
use rodio::buffer::SamplesBuffer;
use rodio::mixer::Mixer;
use rodio::{ChannelCount, Decoder, DeviceSinkBuilder, MixerDeviceSink, Player, SampleRate, Source};

/// Number of round-robin one-shot voices (Swift: `for _ in 0..<6`).
const ONE_SHOT_VOICE_COUNT: usize = 6;

/// Bundled sound identifiers. Raw string values match the Swift `SoundID` enum
/// (and the embedded MP3 file names) exactly.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SoundID {
    Meow1,
    Meow2,
    Meow3,
    Meow4,
    Mew1,
    Mew2,
    Pat,
    Pats,
    Rub,
    Drop,
    Fall,
    Roll,
    Purr,
    Sleep,
}

impl SoundID {
    /// Swift `CaseIterable.allCases` order.
    pub const ALL: [SoundID; 14] = [
        SoundID::Meow1,
        SoundID::Meow2,
        SoundID::Meow3,
        SoundID::Meow4,
        SoundID::Mew1,
        SoundID::Mew2,
        SoundID::Pat,
        SoundID::Pats,
        SoundID::Rub,
        SoundID::Drop,
        SoundID::Fall,
        SoundID::Roll,
        SoundID::Purr,
        SoundID::Sleep,
    ];

    /// Exact raw string value, identical to the Swift `rawValue`.
    pub fn as_str(self) -> &'static str {
        match self {
            SoundID::Meow1 => "meow1",
            SoundID::Meow2 => "meow2",
            SoundID::Meow3 => "meow3",
            SoundID::Meow4 => "meow4",
            SoundID::Mew1 => "mew1",
            SoundID::Mew2 => "mew2",
            SoundID::Pat => "pat",
            SoundID::Pats => "pats",
            SoundID::Rub => "rub",
            SoundID::Drop => "drop",
            SoundID::Fall => "fall",
            SoundID::Roll => "roll",
            SoundID::Purr => "purr",
            SoundID::Sleep => "sleep",
        }
    }

    /// Exact loop `(startSec, durationSec)` from `JV.loops` in `cat-cursor-xi.vercel.app`.
    pub fn loop_window(self) -> Option<(f64, f64)> {
        match self {
            SoundID::Roll => Some((0.1, 0.46)),
            SoundID::Purr => Some((0.1, 8.03263)),
            SoundID::Sleep => Some((0.1, 5.37363)),
            _ => None,
        }
    }

    /// Embedded MP3 asset, so the app ships as a single binary.
    fn asset_bytes(self) -> &'static [u8] {
        match self {
            SoundID::Meow1 => &include_bytes!("../resources/sounds/meow1.mp3")[..],
            SoundID::Meow2 => &include_bytes!("../resources/sounds/meow2.mp3")[..],
            SoundID::Meow3 => &include_bytes!("../resources/sounds/meow3.mp3")[..],
            SoundID::Meow4 => &include_bytes!("../resources/sounds/meow4.mp3")[..],
            SoundID::Mew1 => &include_bytes!("../resources/sounds/mew1.mp3")[..],
            SoundID::Mew2 => &include_bytes!("../resources/sounds/mew2.mp3")[..],
            SoundID::Pat => &include_bytes!("../resources/sounds/pat.mp3")[..],
            SoundID::Pats => &include_bytes!("../resources/sounds/pats.mp3")[..],
            SoundID::Rub => &include_bytes!("../resources/sounds/rub.mp3")[..],
            SoundID::Drop => &include_bytes!("../resources/sounds/drop.mp3")[..],
            SoundID::Fall => &include_bytes!("../resources/sounds/fall.mp3")[..],
            SoundID::Roll => &include_bytes!("../resources/sounds/roll.mp3")[..],
            SoundID::Purr => &include_bytes!("../resources/sounds/purr.mp3")[..],
            SoundID::Sleep => &include_bytes!("../resources/sounds/sleep.mp3")[..],
        }
    }
}

/// Decoded PCM of one MP3 asset (interleaved `f32` samples).
struct DecodedSound {
    channels: ChannelCount,
    sample_rate: SampleRate,
    samples: Vec<f32>,
}

/// Port of `decodeMP3(at:)`: decodes an embedded MP3 fully into memory.
///
/// The Swift original converts everything into the engine's 44.1 kHz mono format; the
/// bundled assets already are 44.1 kHz mono, and rodio's `Mixer` converts each source to
/// the device format automatically, so no explicit sample-rate/channel conversion is needed.
fn decode_mp3(bytes: &'static [u8]) -> Option<DecodedSound> {
    // rodio's `Decoder<R>` requires `R: Read + Seek + Send + Sync + 'static`; the embedded
    // assets are `&'static [u8]` (include_bytes!), so `Cursor<&'static [u8]>` qualifies.
    let decoder = Decoder::new_mp3(Cursor::new(bytes)).ok()?;
    let channels = decoder.channels();
    let sample_rate = decoder.sample_rate();
    let samples: Vec<f32> = decoder.collect();
    if samples.is_empty() {
        return None;
    }
    Some(DecodedSound {
        channels,
        sample_rate,
        samples,
    })
}

/// Port of `sliceBuffer(_:startSec:durationSec:)` — cuts the exact loop window out of
/// decoded PCM. Frame-accurate across all channels; the Swift original copies channel 0
/// only, which produces identical results for the bundled mono assets.
fn slice_buffer(src: &DecodedSound, start_sec: f64, duration_sec: f64) -> Option<DecodedSound> {
    let sr = src.sample_rate.get() as f64;
    let channels = src.channels.get() as usize;
    let total = src.samples.len() / channels;
    if total == 0 {
        return None;
    }
    // Swift: `startIdx = min(max(0, Int((startSec * sr).rounded())), max(0, total - 1))`
    let start_idx = ((start_sec * sr).round() as i64).clamp(0, (total as i64 - 1).max(0)) as usize;
    // Swift: `desiredEnd = Int(((startSec + durationSec) * sr).rounded())`
    let desired_end = ((start_sec + duration_sec) * sr).round() as i64;
    // Swift: `endIdx = min(total, max(startIdx + 1, desiredEnd))`
    let end_idx = desired_end.clamp(start_idx as i64 + 1, total as i64) as usize;
    let count = end_idx - start_idx;
    // Swift: `guard count > 0 ... else { return nil }`
    if count == 0 {
        return None;
    }
    let samples = src.samples[start_idx * channels..end_idx * channels].to_vec();
    Some(DecodedSound {
        channels: src.channels,
        sample_rate: src.sample_rate,
        samples,
    })
}

/// Pre-decoded audio assets (Swift: `buffers` + `loopBuffers`).
struct AssetBank {
    /// Full decoded buffers (Swift: `buffers`).
    buffers: HashMap<SoundID, SamplesBuffer>,
    /// Loop-window slices (Swift: `loopBuffers`).
    loop_buffers: HashMap<SoundID, SamplesBuffer>,
}

impl AssetBank {
    fn buffer(&self, id: SoundID) -> Option<&SamplesBuffer> {
        self.buffers.get(&id)
    }

    /// Swift: `loopBuffers[id] ?? buffers[id]`.
    fn loop_or_full_buffer(&self, id: SoundID) -> Option<&SamplesBuffer> {
        self.loop_buffers.get(&id).or_else(|| self.buffers.get(&id))
    }
}

/// Port of `loadAllAssets()`: decodes every bundled MP3 and cuts the loop windows.
fn load_all_assets() -> AssetBank {
    let mut buffers = HashMap::new();
    let mut loop_buffers = HashMap::new();
    for id in SoundID::ALL {
        let Some(decoded) = decode_mp3(id.asset_bytes()) else {
            continue;
        };
        if let Some((start_sec, duration_sec)) = id.loop_window() {
            if let Some(sliced) = slice_buffer(&decoded, start_sec, duration_sec) {
                loop_buffers.insert(
                    id,
                    SamplesBuffer::new(sliced.channels, sliced.sample_rate, sliced.samples),
                );
            }
        }
        buffers.insert(
            id,
            SamplesBuffer::new(decoded.channels, decoded.sample_rate, decoded.samples),
        );
    }
    AssetBank {
        buffers,
        loop_buffers,
    }
}

/// Port of `OneShotVoice` (Swift: `AVAudioPlayerNode` + `AVAudioUnitVarispeed` per voice).
struct OneShotVoice {
    player: Player,
    active_category: Option<CatSoundCategory>,
    /// Last scheduled per-voice gain. rodio has no mixer master gain stage, so the master
    /// volume is re-applied on top of this whenever it changes (see
    /// [`SoundEngine::apply_mixer_output_volume`]).
    base_gain: f32,
}

/// Port of `LoopChannel`.
struct LoopChannel {
    #[allow(dead_code)]
    sound: SoundID,
    player: Player,
    is_playing: bool,
    current_gain: f32,
    target_gain: f32,
    fade_duration: f64,
}

/// The voice pool. Swift creates these in `init` and attaches them to the `AVAudioEngine`;
/// rodio `Player`s need a live `Mixer`, so the bank is created lazily by `ensure_started`
/// and dropped by `stop_all` (the rodio equivalent of `engine.stop()`).
struct VoiceBank {
    one_shot_voices: Vec<OneShotVoice>,
    fall_voice: OneShotVoice,
    loop_channels: HashMap<SoundID, LoopChannel>,
}

impl VoiceBank {
    fn new(mixer: &Mixer) -> VoiceBank {
        // Swift `init()`: 6 round-robin one-shot voices + the dedicated fall voice.
        let one_shot_voices = (0..ONE_SHOT_VOICE_COUNT)
            .map(|_| attach_voice(mixer))
            .collect();
        let fall_voice = attach_voice(mixer);

        // Swift `init()`: loop channels for purr / roll / sleep, starting at volume 0.
        let mut loop_channels = HashMap::new();
        for id in [SoundID::Purr, SoundID::Roll, SoundID::Sleep] {
            let player = Player::connect_new(mixer);
            player.set_volume(0.0);
            loop_channels.insert(
                id,
                LoopChannel {
                    sound: id,
                    player,
                    is_playing: false,
                    current_gain: 0.0,
                    target_gain: 0.0,
                    fade_duration: 0.2,
                },
            );
        }
        VoiceBank {
            one_shot_voices,
            fall_voice,
            loop_channels,
        }
    }
}

/// Port of `attachVoice(_:)`: creates a one-shot voice connected to the mixer.
/// Swift attaches `player → varispeed → mainMixerNode`; rodio's `Player` applies speed
/// and volume internally, so a single `Player::connect_new` replaces that chain.
fn attach_voice(mixer: &Mixer) -> OneShotVoice {
    OneShotVoice {
        player: Player::connect_new(mixer),
        active_category: None,
        base_gain: 1.0, // AVAudioPlayerNode's default volume is 1.0
    }
}

/// Port of the `DispatchWorkItem` scheduled by `triggerPurrPreview()`: the preview voice
/// is stopped 2.4 s after it starts. Checked per-frame from `sync_state`.
#[derive(Clone, Copy)]
struct PurrPreview {
    voice_index: usize,
    stop_at: f64,
}

/// Tiny PRNG (xorshift64*) replacing Swift's `Int.random` / `Float.random` without adding
/// a dependency. Seeded from `RandomState` (OS-seeded); only the distributions matter,
/// never the exact values.
struct SmallRng(u64);

impl SmallRng {
    fn new() -> SmallRng {
        use std::hash::{BuildHasher, Hasher};
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u64(0x9E37_79B9_7F4A_7C15);
        let seed = hasher.finish();
        // xorshift must not start at 0.
        SmallRng(if seed == 0 {
            0x2545_F491_4F6C_DD1D
        } else {
            seed
        })
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Swift `Int.random(in: 0..<n)` (n > 0).
    fn index(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }

    /// Swift `Int.random(in: 0...1)`.
    fn int_0_to_1(&mut self) -> usize {
        (self.next_u64() & 1) as usize
    }

    /// Swift `Float.random(in: 0...1)` — returns a value in [0, 1).
    fn unit_f32(&mut self) -> f32 {
        // 24-bit mantissa, matching f32 precision.
        (self.next_u64() >> 40) as f32 / 16_777_216.0
    }
}

/// Result of one per-frame gain-envelope step (see [`envelope_step`]).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Envelope {
    /// Apply this gain to the channel (Swift sets `ch.player.volume`).
    Gain(f32),
    /// Gain fell below the silence threshold: stop the channel (Swift's
    /// `currentGain < 0.003` branch).
    Silent,
    /// Target equals current gain: nothing to do.
    Hold,
}

/// Pure port of the per-channel envelope math in `advanceLoopFades(dt:)`.
/// Extracted as a free function so the exact Swift fade math is unit-testable
/// without an audio device; [`SoundEngine::advance_loop_fades`] applies the result.
fn envelope_step(current_gain: f32, target_gain: f32, fade_duration: f64, dt: f64) -> Envelope {
    if target_gain > current_gain {
        let step = (dt / fade_duration.max(0.02)) as f32;
        Envelope::Gain(target_gain.min(current_gain + step))
    } else if target_gain < current_gain {
        // Smooth exponential tail matching WebAudio `setTargetAtTime(0, now, out / 3)`
        let tau = (fade_duration / 3.0).max(0.015);
        let gain = current_gain * (-dt / tau).exp() as f32;
        if gain < 0.003 {
            Envelope::Silent
        } else {
            Envelope::Gain(gain)
        }
    } else {
        Envelope::Hold
    }
}

/// Audio engine playing the original cat-cursor-xi.vercel.app MP3 recordings, matching
/// the site's exact coat pitch scaling, non-repeating meow/mew selection, loop boundaries,
/// state transition cues (`rub`/`drop`/`fall`), and smooth fade-in / fade-out envelopes.
///
/// Port of the Swift `SoundEngine` (`@MainActor final class`); all state is mutated through
/// `&mut self` methods and the engine is driven per-frame by [`SoundEngine::sync_state`].
pub struct SoundEngine {
    sound_policy: CatSoundPolicy,
    master_volume: f32,
    coat: CatCoat,

    // Output device (lazy — opened in `ensure_started`, dropped in `stop_all`).
    sink: Option<MixerDeviceSink>,
    mixer: Option<Mixer>,
    voices: Option<VoiceBank>,
    is_engine_started: bool,

    // Pre-decoded assets (lazy on first use; independent of the audio device).
    assets: OnceLock<AssetBank>,

    // Original site playback state (`mV` in `ui.js`)
    last_group_play_time: HashMap<String, f64>,
    meow_cursor: usize,
    next_voice_index: usize,
    last_synced_clip: Option<CatClip>,
    sleep_entered_at: f64,
    purr_preview: Option<PurrPreview>,

    clock_origin: Instant,
    rng: SmallRng,
}

impl Default for SoundEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl SoundEngine {
    /// Port of `init()`. The Swift original eagerly attaches voices and loads assets;
    /// this port defers both — voices until an output device is open (rodio `Player`s
    /// need a live `Mixer`) and asset decoding until first use.
    pub fn new() -> SoundEngine {
        SoundEngine {
            sound_policy: CatSoundPolicy::default(),
            master_volume: 0.65,
            coat: CatCoat::Black,
            sink: None,
            mixer: None,
            voices: None,
            is_engine_started: false,
            assets: OnceLock::new(),
            last_group_play_time: HashMap::new(),
            meow_cursor: 0,
            next_voice_index: 0,
            last_synced_clip: None,
            sleep_entered_at: -1e9,
            purr_preview: None,
            clock_origin: Instant::now(),
            rng: SmallRng::new(),
        }
    }

    // MARK: - Public properties (Swift property observers ported as setters)

    /// Swift `soundPolicy` getter.
    pub fn sound_policy(&self) -> CatSoundPolicy {
        self.sound_policy
    }

    /// Swift `soundPolicy` setter — the `didSet` observer applies the policy change.
    pub fn set_sound_policy(&mut self, policy: CatSoundPolicy) {
        self.sound_policy = policy;
        self.apply_sound_policy_change();
    }

    /// Swift `enabled` (derived from `soundPolicy.masterEnabled`).
    pub fn enabled(&self) -> bool {
        self.sound_policy.master_enabled
    }

    /// Swift `enabled` setter — mutating `soundPolicy` triggers its `didSet` observer.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.sound_policy.master_enabled = enabled;
        self.apply_sound_policy_change();
    }

    /// Swift `masterVolume` getter (default 0.65).
    pub fn master_volume(&self) -> f32 {
        self.master_volume
    }

    /// Swift `masterVolume` setter — the `didSet` observer re-applies the output volume.
    pub fn set_master_volume(&mut self, volume: f32) {
        self.master_volume = volume;
        self.apply_mixer_output_volume();
    }

    /// Swift `coat` getter (default `.black`).
    pub fn coat(&self) -> CatCoat {
        self.coat
    }

    /// Swift `coat` setter (plain property, no observer).
    pub fn set_coat(&mut self, coat: CatCoat) {
        self.coat = coat;
    }

    /// Number of successfully decoded MP3 assets (14 when all bundled sounds are present).
    /// Decoding is lazy and device-independent, so this works without an audio device.
    pub fn loaded_asset_count(&self) -> usize {
        self.assets().buffers.len()
    }

    /// Lazy asset bank (Swift loads eagerly in `init`; this port decodes on first use).
    fn assets(&self) -> &AssetBank {
        self.assets.get_or_init(load_all_assets)
    }

    /// Monotonic seconds — port of `CACurrentMediaTime()` (only differences are used).
    fn now(&self) -> f64 {
        self.clock_origin.elapsed().as_secs_f64()
    }

    /// The master gain value from `applyMixerOutputVolume()`:
    /// `soundPolicy.masterEnabled ? min(max(masterVolume, 0), 1) : 0`.
    fn effective_master(&self) -> f32 {
        if self.sound_policy.master_enabled {
            self.master_volume.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    // MARK: - Public Playback API

    /// Plays a discrete one-shot sound cue (clicks, meows, Inspector preview buttons).
    pub fn play(&mut self, cue: CatSoundCue) {
        if !self.sound_policy.allows_cue(cue) || self.master_volume <= 0.01 {
            return;
        }
        self.ensure_started();
        if !self.is_engine_started {
            return;
        }

        match cue {
            CatSoundCue::Meow { pitch } => {
                // Matches `mV.meow(loud)`: loud -> cycle meow1..4 (gap 0.7s), soft -> mew1..2 (gap 0.35s)
                self.play_meow(pitch > 0.90);
            }
            CatSoundCue::PawTap { intensity } => {
                // Matches `mV.paw(side)`: both paws -> `pats`, single paw -> `pat` (vary 0.16)
                let sound = if intensity >= 0.95 {
                    SoundID::Pats
                } else {
                    SoundID::Pat
                };
                self.play_one_shot(
                    sound,
                    CatSoundCategory::Click,
                    1.0,
                    0.16,
                    1.0,
                    sound.as_str(),
                    0.04,
                );
            }
            CatSoundCue::SpinDizzy => {
                self.play_fall();
            }
            CatSoundCue::Purr => {
                // One-shot preview (e.g. Mechanism Inspector button): 2.2s purr preview
                self.trigger_purr_preview();
            }
            CatSoundCue::RollWhoosh => {
                self.play_one_shot(
                    SoundID::Roll,
                    CatSoundCategory::Scroll,
                    1.0,
                    0.08,
                    0.85,
                    "rollOneShot",
                    0.25,
                );
            }
            CatSoundCue::WakeStretch => {
                let soft_pool = [SoundID::Mew1, SoundID::Mew2];
                let choice = soft_pool[self.rng.index(soft_pool.len())];
                let rate = self.coat_rate();
                self.play_one_shot(choice, CatSoundCategory::Sleep, rate, 0.10, 0.55, "wake", 0.4);
            }
        }
    }

    /// Synchronizes continuous loops (`purr`, `roll`, `sleep`) and state-edge transitions
    /// (`rub`, `drop`, `fall`) on every animation frame, mirroring `mV.change(state, prev)`
    /// and `mV.frame(state)` from `cat-cursor-xi.vercel.app`. Called every frame at 60 Hz.
    pub fn sync_state(&mut self, clip: CatClip, new_coat: CatCoat, dt: f64, active: bool) {
        self.coat = new_coat;

        if !active {
            self.stop_all_active_playback(true);
            return;
        }

        let now = self.now();

        if !self.sound_policy.master_enabled || self.master_volume <= 0.01 {
            if self.last_synced_clip != Some(clip) {
                self.last_synced_clip = Some(clip);
                if clip == CatClip::Sleep {
                    self.sleep_entered_at = now;
                }
            }
            self.stop_all_active_playback(false);
            return;
        }

        // 1. State transition triggers (`mV.change(O, oA)`)
        if self.last_synced_clip != Some(clip) {
            let prev = self.last_synced_clip;
            self.last_synced_clip = Some(clip);

            let is_grab_now = clip == CatClip::Stretch || clip == CatClip::Drag;
            let was_grab_prev = prev == Some(CatClip::Stretch) || prev == Some(CatClip::Drag);
            if is_grab_now && !was_grab_prev {
                let grab_category = if clip == CatClip::Drag {
                    CatSoundCategory::Click
                } else {
                    CatSoundCategory::Sleep
                };
                self.play_one_shot(SoundID::Rub, grab_category, 1.0, 0.10, 1.0, "rub", 0.06);
            } else if was_grab_prev && !is_grab_now && clip != CatClip::SpinAndFall {
                let release_category = if prev == Some(CatClip::Drag) {
                    CatSoundCategory::Click
                } else {
                    CatSoundCategory::Sleep
                };
                self.play_one_shot(SoundID::Drop, release_category, 1.0, 0.10, 1.0, "drop", 0.06);
            }

            if clip == CatClip::SpinAndFall {
                self.play_fall();
            } else if prev == Some(CatClip::SpinAndFall) {
                self.stop_fall_voice();
            }

            if clip == CatClip::Sleep {
                self.sleep_entered_at = now;
            }
        }

        // 2. Continuous loop states (`mV.frame(O)`)
        let rate = self.coat_rate();
        let purr_active =
            clip == CatClip::PurrAndTurn && self.sound_policy.allows_category(CatSoundCategory::Shake);
        self.set_loop(SoundID::Purr, purr_active, rate, 0.35, 0.60);
        let roll_active =
            clip == CatClip::Roll && self.sound_policy.allows_category(CatSoundCategory::Scroll);
        self.set_loop(SoundID::Roll, roll_active, 1.0, 0.08, 0.12);
        let sleep_active = clip == CatClip::Sleep
            && self.sound_policy.allows_category(CatSoundCategory::Sleep)
            && (now - self.sleep_entered_at) < 14.0;
        self.set_loop(SoundID::Sleep, sleep_active, rate, 1.20, 1.60);

        self.advance_loop_fades(dt);

        // Port of the `DispatchWorkItem` from `triggerPurrPreview()`.
        self.check_purr_preview_deadline(now);
    }

    /// Port of `stopAll()`.
    pub fn stop_all(&mut self) {
        self.stop_all_active_playback(true);
        if self.is_engine_started {
            // Swift: `engine.stop(); isEngineStarted = false`. rodio's `MixerDeviceSink`
            // has no "stop but keep" — dropping the sink stops the device stream, and
            // `ensure_started` re-opens it on the next sound (like `engine.start()`).
            self.voices = None;
            self.mixer = None;
            self.sink = None;
            self.is_engine_started = false;
        }
    }

    // MARK: - Policy & Mixer Helpers

    /// Port of `applyMixerOutputVolume()`. Swift sets `engine.mainMixerNode.outputVolume`;
    /// rodio's `Mixer` has no master gain stage, so the same linear gain is distributed
    /// onto every voice (`voice gain * master` per player — identical for a sum mix).
    fn apply_mixer_output_volume(&mut self) {
        let master = self.effective_master();
        let Some(bank) = self.voices.as_mut() else {
            return;
        };
        for voice in &mut bank.one_shot_voices {
            voice.player.set_volume(voice.base_gain * master);
        }
        bank.fall_voice
            .player
            .set_volume(bank.fall_voice.base_gain * master);
        for ch in bank.loop_channels.values_mut() {
            ch.player.set_volume(ch.current_gain * master);
        }
    }

    /// Port of `applySoundPolicyChange()` (the `soundPolicy` `didSet` observer).
    fn apply_sound_policy_change(&mut self) {
        self.apply_mixer_output_volume();
        if !self.sound_policy.master_enabled {
            self.stop_all_active_playback(false);
            return;
        }
        if !self.sound_policy.allows_category(CatSoundCategory::Scroll) {
            self.stop_loop(SoundID::Roll);
        }
        if !self.sound_policy.allows_category(CatSoundCategory::Shake) {
            self.stop_loop(SoundID::Purr);
            self.stop_fall_voice();
            // Swift: `purrPreviewStopWork?.cancel(); purrPreviewStopWork = nil`
            self.purr_preview = None;
        }
        if !self.sound_policy.allows_category(CatSoundCategory::Sleep) {
            self.stop_loop(SoundID::Sleep);
        }
        let policy = self.sound_policy;
        if let Some(bank) = self.voices.as_mut() {
            for voice in &mut bank.one_shot_voices {
                if let Some(category) = voice.active_category {
                    if !policy.allows_category(category) {
                        voice.player.stop();
                        voice.active_category = None;
                    }
                }
            }
        }
    }

    /// Port of `stopAllActivePlayback(clearLastClip:)`.
    fn stop_all_active_playback(&mut self, clear_last_clip: bool) {
        // Swift: `purrPreviewStopWork?.cancel(); purrPreviewStopWork = nil`
        self.purr_preview = None;
        if clear_last_clip {
            self.last_synced_clip = None;
        }
        if let Some(bank) = self.voices.as_mut() {
            for voice in &mut bank.one_shot_voices {
                voice.player.stop();
                voice.active_category = None;
            }
        }
        self.stop_fall_voice();
        self.fade_out_all_loops(true);
    }

    /// Port of `stopLoop(_:)`.
    fn stop_loop(&mut self, id: SoundID) {
        let Some(bank) = self.voices.as_mut() else {
            return;
        };
        let Some(ch) = bank.loop_channels.get_mut(&id) else {
            return;
        };
        if !ch.is_playing {
            return;
        }
        ch.player.stop();
        ch.is_playing = false;
        ch.current_gain = 0.0;
        ch.target_gain = 0.0;
        ch.player.set_volume(0.0);
    }

    // MARK: - Internal Playback Logic

    /// Port of `coatRate()` — per-coat playback rates (varispeed semantics: pitch and
    /// speed are coupled, exactly like rodio's `Player::set_speed`).
    fn coat_rate(&self) -> f32 {
        match self.coat {
            CatCoat::Black => 1.06,
            CatCoat::Orange => 0.88,
            CatCoat::Tuxedo => 1.04,
            CatCoat::White => 1.08,
            CatCoat::Gray => 0.96,
        }
    }

    /// Port of `playMeow(loud:)`.
    fn play_meow(&mut self, loud: bool) {
        let loud_pool = [SoundID::Meow1, SoundID::Meow2, SoundID::Meow3, SoundID::Meow4];
        let soft_pool = [SoundID::Mew1, SoundID::Mew2];
        let chosen = if loud {
            // Exact non-repeating advance: `p = (p + 1 + floor(random * 2)) % len`
            self.meow_cursor = (self.meow_cursor + 1 + self.rng.int_0_to_1()) % loud_pool.len();
            loud_pool[self.meow_cursor]
        } else {
            soft_pool[self.rng.index(soft_pool.len())]
        };
        let rate = self.coat_rate();
        self.play_one_shot(
            chosen,
            CatSoundCategory::Meow,
            rate,
            0.10,
            1.0,
            "meow",
            if loud { 0.70 } else { 0.35 },
        );
    }

    /// Port of `playFall()`.
    fn play_fall(&mut self) {
        if !self.sound_policy.allows_category(CatSoundCategory::Shake) || self.master_volume <= 0.01
        {
            return;
        }
        self.ensure_started();
        if !self.is_engine_started {
            return;
        }
        let Some(buf) = self.assets().buffer(SoundID::Fall).cloned() else {
            return;
        };
        let now = self.now();
        if let Some(prev) = self.last_group_play_time.get("fall") {
            if now - prev < 0.15 {
                return;
            }
        }
        self.last_group_play_time.insert("fall".to_string(), now);

        let master = self.effective_master();
        let Some(bank) = self.voices.as_mut() else {
            return;
        };
        let voice = &mut bank.fall_voice;
        voice.player.stop();
        voice.player.set_speed(1.0);
        voice.base_gain = 1.0;
        // Swift: `fallVoice.player.volume = 1.0` (times the master gain here).
        voice.player.set_volume(master);
        voice.player.append(buf);
        voice.player.play();
    }

    /// Port of `stopFallVoice()`.
    fn stop_fall_voice(&mut self) {
        let Some(bank) = self.voices.as_mut() else {
            return;
        };
        // Swift: `if fallVoice.player.isPlaying { fallVoice.player.stop() }`.
        // rodio: `Player::empty()` (no queued sources) approximates "not playing".
        if !bank.fall_voice.player.empty() {
            bank.fall_voice.player.stop();
        }
    }

    /// Port of `triggerPurrPreview()`.
    fn trigger_purr_preview(&mut self) {
        if !self.sound_policy.allows_category(CatSoundCategory::Shake) || self.master_volume <= 0.01
        {
            return;
        }
        let Some(buf) = self.assets().loop_or_full_buffer(SoundID::Purr).cloned() else {
            return;
        };
        // Without an output device there are no voices; degradation is a silent no-op.
        if self.voices.is_none() {
            return;
        }
        // Swift: `purrPreviewStopWork?.cancel()` — cancelling the previous timer does NOT
        // stop the previous preview voice; it keeps playing to the end of its buffer.
        self.purr_preview = None;

        let master = self.effective_master();
        let rate = self.coat_rate();
        let voice_index = self.next_voice_index;
        self.next_voice_index = (self.next_voice_index + 1) % ONE_SHOT_VOICE_COUNT;
        let stop_at = self.now() + 2.4;

        let Some(bank) = self.voices.as_mut() else {
            return;
        };
        let Some(voice) = bank.one_shot_voices.get_mut(voice_index) else {
            return;
        };
        voice.player.stop();
        voice.active_category = Some(CatSoundCategory::Shake);
        voice.base_gain = 0.9;
        voice.player.set_speed(rate);
        voice.player.set_volume(0.9 * master);
        voice.player.append(buf);
        voice.player.play();

        self.purr_preview = Some(PurrPreview {
            voice_index,
            stop_at,
        });
    }

    /// Port of `playOneShot(_:category:rate:vary:gain:group:gap:)`.
    #[allow(clippy::too_many_arguments)]
    fn play_one_shot(
        &mut self,
        id: SoundID,
        category: CatSoundCategory,
        rate: f32,
        vary: f32,
        gain: f32,
        group: &str,
        gap: f64,
    ) {
        if !self.sound_policy.allows_category(category) || self.master_volume <= 0.01 {
            return;
        }
        self.ensure_started();
        if !self.is_engine_started {
            return;
        }
        let Some(buf) = self.assets().buffer(id).cloned() else {
            return;
        };

        let now = self.now();
        if let Some(prev) = self.last_group_play_time.get(group) {
            if now - prev < gap {
                return;
            }
        }
        self.last_group_play_time.insert(group.to_string(), now);

        let jitter = 1.0 + (self.rng.unit_f32() - 0.5) * vary;
        let master = self.effective_master();
        let voice_index = self.next_voice_index;
        self.next_voice_index = (self.next_voice_index + 1) % ONE_SHOT_VOICE_COUNT;

        let Some(bank) = self.voices.as_mut() else {
            return;
        };
        let Some(voice) = bank.one_shot_voices.get_mut(voice_index) else {
            return;
        };
        voice.player.stop();
        voice.active_category = Some(category);
        voice.base_gain = gain;
        // Swift: `voice.varispeed.rate = max(0.5, min(2.0, rate * jitter))`
        voice.player.set_speed((rate * jitter).clamp(0.5, 2.0));
        voice.player.set_volume(gain * master);
        voice.player.append(buf);
        voice.player.play();
    }

    /// Port of `setLoop(_:active:rate:fadeIn:fadeOut:)`.
    fn set_loop(&mut self, id: SoundID, active: bool, rate: f32, fade_in: f64, fade_out: f64) {
        if active {
            let is_playing = self
                .voices
                .as_ref()
                .and_then(|bank| bank.loop_channels.get(&id))
                .map_or(false, |ch| ch.is_playing);
            if !is_playing {
                self.ensure_started();
                if !self.is_engine_started {
                    return;
                }
                let Some(buf) = self.assets().loop_or_full_buffer(id).cloned() else {
                    return;
                };
                let master = self.effective_master();
                let Some(bank) = self.voices.as_mut() else {
                    return;
                };
                let Some(ch) = bank.loop_channels.get_mut(&id) else {
                    return;
                };
                ch.player.stop();
                ch.player.set_speed(rate);
                ch.current_gain = 0.001;
                ch.player.set_volume(ch.current_gain * master);
                // Swift: `scheduleBuffer(buf, at: nil, options: .loops, ...)` — the
                // pre-sliced loop window repeated gaplessly.
                ch.player.append(buf.repeat_infinite());
                ch.player.play();
                ch.is_playing = true;
                ch.target_gain = 1.0;
                ch.fade_duration = fade_in.max(0.02);
            } else {
                let Some(bank) = self.voices.as_mut() else {
                    return;
                };
                let Some(ch) = bank.loop_channels.get_mut(&id) else {
                    return;
                };
                // Swift: `else if abs(ch.varispeed.rate - rate) > 0.005 { ch.varispeed.rate = rate }`
                if (ch.player.speed() - rate).abs() > 0.005 {
                    ch.player.set_speed(rate);
                }
                ch.target_gain = 1.0;
                ch.fade_duration = fade_in.max(0.02);
            }
        } else {
            let Some(bank) = self.voices.as_mut() else {
                return;
            };
            let Some(ch) = bank.loop_channels.get_mut(&id) else {
                return;
            };
            if ch.is_playing {
                ch.target_gain = 0.0;
                ch.fade_duration = fade_out.max(0.02);
            }
        }
    }

    /// Port of `fadeOutAllLoops(immediate:)`.
    fn fade_out_all_loops(&mut self, immediate: bool) {
        let Some(bank) = self.voices.as_mut() else {
            return;
        };
        for ch in bank.loop_channels.values_mut() {
            if !ch.is_playing {
                continue;
            }
            if immediate {
                ch.player.stop();
                ch.is_playing = false;
                ch.current_gain = 0.0;
                ch.target_gain = 0.0;
                ch.player.set_volume(0.0);
            } else {
                ch.target_gain = 0.0;
                ch.fade_duration = 0.15;
            }
        }
    }

    /// Port of `advanceLoopFades(dt:)` — per-frame fade in/out envelopes for the loop
    /// channels. The pure gain math lives in [`envelope_step`] so it is unit-testable
    /// without an audio device.
    fn advance_loop_fades(&mut self, raw_dt: f64) {
        let dt = raw_dt.clamp(1.0 / 240.0, 0.1);
        let master = self.effective_master();
        let Some(bank) = self.voices.as_mut() else {
            return;
        };
        for ch in bank.loop_channels.values_mut() {
            if !ch.is_playing {
                continue;
            }
            match envelope_step(ch.current_gain, ch.target_gain, ch.fade_duration, dt) {
                Envelope::Gain(gain) => {
                    ch.current_gain = gain;
                    ch.player.set_volume(gain * master);
                }
                Envelope::Silent => {
                    ch.current_gain = 0.0;
                    ch.player.set_volume(0.0);
                    ch.player.stop();
                    ch.is_playing = false;
                }
                Envelope::Hold => {}
            }
        }
    }

    /// Port of the `DispatchWorkItem` scheduled in `triggerPurrPreview()`: stops the
    /// preview voice 2.4 s after it started. The Swift original runs this on the main
    /// queue; this engine is driven per-frame by `sync_state`, so the deadline is checked
    /// there instead (fires within one frame of the deadline at 60 Hz).
    fn check_purr_preview_deadline(&mut self, now: f64) {
        let Some(preview) = self.purr_preview else {
            return;
        };
        if now < preview.stop_at {
            return;
        }
        self.purr_preview = None;
        if let Some(bank) = self.voices.as_mut() {
            if let Some(voice) = bank.one_shot_voices.get_mut(preview.voice_index) {
                voice.player.stop();
                voice.active_category = None;
            }
        }
    }

    /// Port of `ensureStarted()`: opens the default output device on first use.
    /// Without an audio device the engine stays a silent no-op (`is_engine_started` false).
    fn ensure_started(&mut self) {
        if self.is_engine_started {
            // Swift: `if engine.isRunning { isEngineStarted = true; return }`
            return;
        }
        match DeviceSinkBuilder::open_default_sink() {
            Ok(sink) => {
                let mixer = sink.mixer().clone();
                self.voices = Some(VoiceBank::new(&mixer));
                self.mixer = Some(mixer);
                self.sink = Some(sink);
                self.is_engine_started = true;
                // Swift `init` calls `applyMixerOutputVolume()`; apply it to the fresh voices.
                self.apply_mixer_output_volume();
            }
            Err(_) => {
                // Swift: `catch { isEngineStarted = false }`
                self.is_engine_started = false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// (a) All 14 embedded MP3s decode to non-empty PCM with rodio's symphonia backend —
    /// validates the assets and the `mp3` feature without needing an audio device.
    #[test]
    fn decodes_all_14_embedded_mp3_assets() {
        for id in SoundID::ALL {
            let decoded = decode_mp3(id.asset_bytes())
                .unwrap_or_else(|| panic!("failed to decode {}", id.as_str()));
            assert!(
                !decoded.samples.is_empty(),
                "{} decoded to empty PCM",
                id.as_str()
            );
            assert_eq!(decoded.channels.get(), 1, "{} should be mono", id.as_str());
            assert_eq!(
                decoded.sample_rate.get(),
                44_100,
                "{} should be 44.1 kHz",
                id.as_str()
            );
        }

        // The full asset bank loads every sound plus the 3 loop-window slices.
        let bank = load_all_assets();
        assert_eq!(bank.buffers.len(), 14);
        assert_eq!(bank.loop_buffers.len(), 3);
        for id in [SoundID::Roll, SoundID::Purr, SoundID::Sleep] {
            let full = bank.buffers[&id].total_duration().unwrap_or(Duration::ZERO);
            let sliced = bank.loop_buffers[&id]
                .total_duration()
                .unwrap_or(Duration::ZERO);
            assert!(sliced > Duration::ZERO, "{} loop slice is empty", id.as_str());
            assert!(
                sliced < full,
                "{} loop slice ({:?}) should be shorter than the full buffer ({:?})",
                id.as_str(),
                sliced,
                full
            );
        }
    }

    /// The loop windows are cut to the exact `(startSec, durationSec)` of the Swift original.
    #[test]
    fn loop_slice_durations_match_windows() {
        for id in [SoundID::Roll, SoundID::Purr, SoundID::Sleep] {
            let decoded = decode_mp3(id.asset_bytes()).expect("decode");
            let (start_sec, duration_sec) = id.loop_window().expect("loop window");
            let sliced = slice_buffer(&decoded, start_sec, duration_sec).expect("slice");
            let frames = sliced.samples.len() / sliced.channels.get() as usize;
            let seconds = frames as f64 / sliced.sample_rate.get() as f64;
            // The window is cut exactly, unless the decoded audio ends earlier (clamped).
            assert!(
                seconds <= duration_sec + 0.001,
                "{} slice {:.5}s exceeds window {:.5}s",
                id.as_str(),
                seconds,
                duration_sec
            );
            assert!(
                seconds > duration_sec - 0.1,
                "{} slice {:.5}s much shorter than window {:.5}s",
                id.as_str(),
                seconds,
                duration_sec
            );
        }
    }

    /// (b) `coatRate()` values match the Swift constants exactly.
    #[test]
    fn coat_rate_matches_swift_constants() {
        let mut engine = SoundEngine::new();
        // Default coat is Black (Swift: `public var coat: CatCoat = .black`).
        assert_eq!(engine.coat(), CatCoat::Black);
        assert_eq!(engine.coat_rate(), 1.06);

        let expected = [
            (CatCoat::Black, 1.06f32),
            (CatCoat::Orange, 0.88),
            (CatCoat::Tuxedo, 1.04),
            (CatCoat::White, 1.08),
            (CatCoat::Gray, 0.96),
        ];
        for (coat, rate) in expected {
            engine.set_coat(coat);
            assert_eq!(engine.coat_rate(), rate, "coat {:?}", coat);
        }
    }

    /// (c) `CatSoundCue -> CatSoundCategory` mapping matches the Swift original.
    #[test]
    fn cue_categories_match_swift() {
        assert_eq!(
            CatSoundCue::Meow { pitch: 1.0 }.category(),
            CatSoundCategory::Meow
        );
        assert_eq!(
            CatSoundCue::Meow { pitch: 0.5 }.category(),
            CatSoundCategory::Meow
        );
        assert_eq!(CatSoundCue::Purr.category(), CatSoundCategory::Shake);
        assert_eq!(
            CatSoundCue::PawTap { intensity: 1.0 }.category(),
            CatSoundCategory::Click
        );
        assert_eq!(
            CatSoundCue::PawTap { intensity: 0.2 }.category(),
            CatSoundCategory::Click
        );
        assert_eq!(CatSoundCue::SpinDizzy.category(), CatSoundCategory::Shake);
        assert_eq!(CatSoundCue::RollWhoosh.category(), CatSoundCategory::Scroll);
        assert_eq!(CatSoundCue::WakeStretch.category(), CatSoundCategory::Sleep);
    }

    /// (c) `allows_cue` requires both the master switch and the per-category switch.
    #[test]
    fn policy_gating_requires_master_and_category() {
        let all_cues = [
            CatSoundCue::Meow { pitch: 1.0 },
            CatSoundCue::Purr,
            CatSoundCue::PawTap { intensity: 1.0 },
            CatSoundCue::SpinDizzy,
            CatSoundCue::RollWhoosh,
            CatSoundCue::WakeStretch,
        ];

        let mut policy = CatSoundPolicy::default();
        for cue in all_cues {
            assert!(policy.allows_cue(cue), "default policy should allow {:?}", cue);
        }

        // Master mute gates everything.
        policy.master_enabled = false;
        for cue in all_cues {
            assert!(!policy.allows_cue(cue), "master mute should gate {:?}", cue);
        }

        // Per-category switches gate only their own category.
        policy.master_enabled = true;
        policy.shake_enabled = false;
        assert!(!policy.allows_cue(CatSoundCue::Purr));
        assert!(!policy.allows_cue(CatSoundCue::SpinDizzy));
        assert!(policy.allows_cue(CatSoundCue::Meow { pitch: 1.0 }));
        assert!(policy.allows_cue(CatSoundCue::RollWhoosh));
        assert!(policy.allows_cue(CatSoundCue::WakeStretch));

        policy.meow_enabled = false;
        assert!(!policy.allows_cue(CatSoundCue::Meow { pitch: 1.0 }));
        assert!(policy.allows_cue(CatSoundCue::PawTap { intensity: 1.0 }));

        policy.scroll_enabled = false;
        assert!(!policy.allows_cue(CatSoundCue::RollWhoosh));

        policy.sleep_enabled = false;
        assert!(!policy.allows_cue(CatSoundCue::WakeStretch));

        policy.click_enabled = false;
        assert!(!policy.allows_cue(CatSoundCue::PawTap { intensity: 1.0 }));
    }

    /// (c) Engine-level gating: a disallowed cue never reaches `ensure_started`, and the
    /// policy setter applies immediately (Swift `didSet` semantics).
    #[test]
    fn engine_policy_setter_applies_gating() {
        let mut engine = SoundEngine::new();
        assert!(engine.enabled());
        assert_eq!(engine.master_volume(), 0.65);
        assert_eq!(engine.sound_policy(), CatSoundPolicy::default());

        engine.set_sound_policy(CatSoundPolicy {
            master_enabled: false,
            ..CatSoundPolicy::default()
        });
        assert!(!engine.enabled());

        // Gated paths return before `ensure_started`, so no device is opened — this is
        // deterministic on machines with and without audio hardware.
        engine.play(CatSoundCue::Meow { pitch: 1.0 });
        engine.play(CatSoundCue::Purr);
        engine.sync_state(CatClip::PurrAndTurn, CatCoat::Black, 1.0 / 60.0, true);
        engine.sync_state(CatClip::Sleep, CatCoat::Black, 1.0 / 60.0, true);
        assert!(!engine.is_engine_started);

        // `enabled` setter mutates the policy and re-applies it (Swift `didSet`).
        engine.set_enabled(true);
        assert!(engine.enabled());
        assert!(engine.sound_policy().master_enabled);
    }

    /// With master volume at zero every playback path is a silent no-op and no audio
    /// device is opened (Swift: `masterVolume > 0.01` guards).
    #[test]
    fn zero_master_volume_is_a_noop() {
        let mut engine = SoundEngine::new();
        engine.set_master_volume(0.0);
        engine.play(CatSoundCue::Meow { pitch: 0.95 });
        engine.play(CatSoundCue::PawTap { intensity: 1.0 });
        engine.play(CatSoundCue::Purr);
        engine.play(CatSoundCue::SpinDizzy);
        engine.play(CatSoundCue::RollWhoosh);
        engine.play(CatSoundCue::WakeStretch);
        engine.sync_state(CatClip::PurrAndTurn, CatCoat::White, 1.0 / 60.0, true);
        engine.sync_state(CatClip::Roll, CatCoat::White, 1.0 / 60.0, true);
        engine.sync_state(CatClip::Sleep, CatCoat::White, 1.0 / 60.0, true);
        assert!(!engine.is_engine_started);
        // Asset decoding is independent of playback gating.
        assert_eq!(engine.loaded_asset_count(), 14);
    }

    /// `loaded_asset_count()` reports the decoded assets without any audio device.
    #[test]
    fn loaded_asset_count_works_without_audio_device() {
        let engine = SoundEngine::new();
        assert_eq!(engine.loaded_asset_count(), 14);
    }

    /// Raw string values match the Swift `SoundID` enum exactly.
    #[test]
    fn sound_id_raw_values_match_swift() {
        let expected = [
            "meow1", "meow2", "meow3", "meow4", "mew1", "mew2", "pat", "pats", "rub", "drop",
            "fall", "roll", "purr", "sleep",
        ];
        for (id, raw) in SoundID::ALL.iter().zip(expected.iter()) {
            assert_eq!(id.as_str(), *raw);
        }
    }

    /// Loop windows match the Swift `loopWindow` values exactly.
    #[test]
    fn loop_windows_match_swift() {
        assert_eq!(SoundID::Roll.loop_window(), Some((0.1, 0.46)));
        assert_eq!(SoundID::Purr.loop_window(), Some((0.1, 8.03263)));
        assert_eq!(SoundID::Sleep.loop_window(), Some((0.1, 5.37363)));
        for id in SoundID::ALL {
            if !matches!(id, SoundID::Roll | SoundID::Purr | SoundID::Sleep) {
                assert_eq!(id.loop_window(), None, "{}", id.as_str());
            }
        }
    }

    /// `sliceBuffer` cuts the exact sample window (Swift index math ported 1:1).
    #[test]
    fn slice_buffer_cuts_exact_window() {
        // 44.1 kHz mono ramp: sample value == frame index.
        let samples: Vec<f32> = (0..44_100).map(|i| i as f32).collect();
        let src = DecodedSound {
            channels: ChannelCount::new(1).expect("nonzero"),
            sample_rate: SampleRate::new(44_100).expect("nonzero"),
            samples,
        };

        // roll window (0.1, 0.46) — expected indices from the Swift formula.
        let start = (0.1f64 * 44_100.0).round() as usize;
        let end = ((0.1f64 + 0.46f64) * 44_100.0).round() as usize;
        let sliced = slice_buffer(&src, 0.1, 0.46).expect("slice");
        assert_eq!(sliced.samples.len(), end - start);
        assert_eq!(sliced.samples[0], start as f32);
        assert_eq!(*sliced.samples.last().expect("nonempty"), (end - 1) as f32);

        // A window extending past the end is clamped to the buffer.
        let tail_start = (0.9f64 * 44_100.0).round() as usize;
        let tail = slice_buffer(&src, 0.9, 10.0).expect("slice");
        assert_eq!(tail.samples.len(), 44_100 - tail_start);

        // Empty source -> None (Swift: `guard count > 0 ... else { return nil }`).
        let empty = DecodedSound {
            channels: ChannelCount::new(1).expect("nonzero"),
            sample_rate: SampleRate::new(44_100).expect("nonzero"),
            samples: Vec::new(),
        };
        assert!(slice_buffer(&empty, 0.1, 0.46).is_none());
    }

    /// The fade envelope math matches `advanceLoopFades(dt:)` exactly.
    #[test]
    fn envelope_step_matches_swift_fade_math() {
        // Fade in: linear step `dt / max(0.02, fadeDuration)`, clamped to the target.
        let dt = 1.0f64 / 60.0;
        match envelope_step(0.001, 1.0, 0.35, dt) {
            Envelope::Gain(g) => {
                let step = (dt / 0.35f64.max(0.02)) as f32;
                let expected = 1.0f32.min(0.001 + step);
                assert!((g - expected).abs() < 1e-6, "gain {g} != expected {expected}");
            }
            other => panic!("expected Gain, got {other:?}"),
        }
        // The step is clamped so the gain never overshoots the target.
        match envelope_step(0.999, 1.0, 0.35, dt) {
            Envelope::Gain(g) => assert_eq!(g, 1.0),
            other => panic!("expected Gain, got {other:?}"),
        }
        // Fade out: exponential tail `currentGain *= exp(-dt / max(0.015, fadeDuration/3))`.
        match envelope_step(0.5, 0.0, 0.6, dt) {
            Envelope::Gain(g) => {
                let tau = (0.6f64 / 3.0).max(0.015);
                let expected = 0.5f32 * (-dt / tau).exp() as f32;
                assert!((g - expected).abs() < 1e-6, "gain {g} != expected {expected}");
            }
            other => panic!("expected Gain, got {other:?}"),
        }
        // Below the 0.003 threshold the channel stops (Swift's silent branch).
        assert_eq!(envelope_step(0.001, 0.0, 0.6, dt), Envelope::Silent);
        // Equal gains -> no-op.
        assert_eq!(envelope_step(0.5, 0.5, 0.6, dt), Envelope::Hold);
    }

    /// The loud-meow pool advances the cursor by +1 or +2 (mod 4) and never repeats,
    /// matching Swift's `p = (p + 1 + floor(random * 2)) % len`.
    #[test]
    fn meow_cursor_advances_non_repeating() {
        let mut engine = SoundEngine::new();
        // Gate the meow category so `play_one_shot` returns before `ensure_started`
        // (the cursor advance in `play_meow` happens regardless, as in Swift) — this
        // keeps the test deterministic on machines with audio hardware.
        engine.set_sound_policy(CatSoundPolicy {
            meow_enabled: false,
            ..CatSoundPolicy::default()
        });

        let mut cursor_values = Vec::new();
        for _ in 0..16 {
            engine.play_meow(true);
            cursor_values.push(engine.meow_cursor);
        }
        for &c in &cursor_values {
            assert!(c < 4, "cursor {c} out of range");
        }
        for pair in cursor_values.windows(2) {
            assert_ne!(pair[0], pair[1], "meow cursor must never repeat");
            let advance = (pair[1] + 4 - pair[0]) % 4;
            assert!(
                advance == 1 || advance == 2,
                "advance must be +1 or +2 (mod 4), got {advance}"
            );
        }
    }

    /// End-to-end smoke test of the real rodio playback paths (device open, one-shots,
    /// looping channels, fades, stop). On a machine without an audio device every path
    /// degrades to a silent no-op; on a machine with one this exercises real playback
    /// (brief sounds may be audible) and must not panic or hang.
    #[test]
    fn smoke_test_real_playback_paths() {
        let mut engine = SoundEngine::new();
        engine.sync_state(CatClip::Idle, CatCoat::Black, 1.0 / 60.0, true);
        engine.sync_state(CatClip::Drag, CatCoat::Black, 1.0 / 60.0, true); // rub trigger
        engine.sync_state(CatClip::Idle, CatCoat::Black, 1.0 / 60.0, true); // drop trigger
        engine.sync_state(CatClip::PurrAndTurn, CatCoat::Orange, 1.0 / 60.0, true); // purr loop
        for _ in 0..30 {
            engine.sync_state(CatClip::PurrAndTurn, CatCoat::Orange, 1.0 / 60.0, true);
        }
        engine.sync_state(CatClip::Roll, CatCoat::Orange, 1.0 / 60.0, true); // roll loop
        engine.sync_state(CatClip::Sleep, CatCoat::Orange, 1.0 / 60.0, true); // sleep loop
        engine.sync_state(CatClip::SpinAndFall, CatCoat::Orange, 1.0 / 60.0, true); // fall
        engine.play(CatSoundCue::Meow { pitch: 0.95 });
        engine.play(CatSoundCue::Meow { pitch: 0.5 });
        engine.play(CatSoundCue::PawTap { intensity: 1.0 });
        engine.play(CatSoundCue::Purr);
        engine.play(CatSoundCue::RollWhoosh);
        engine.play(CatSoundCue::WakeStretch);
        engine.play(CatSoundCue::SpinDizzy);
        engine.set_master_volume(0.5);
        engine.set_sound_policy(CatSoundPolicy {
            shake_enabled: false,
            ..CatSoundPolicy::default()
        });
        eprintln!(
            "smoke test: audio device {}",
            if engine.is_engine_started {
                "OPENED — real rodio playback paths exercised"
            } else {
                "unavailable — engine degraded to a silent no-op"
            }
        );
        engine.stop_all();
        assert!(!engine.is_engine_started);
        assert_eq!(engine.loaded_asset_count(), 14);
    }
}
