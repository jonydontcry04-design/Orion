//! Audio output for the guest. The guest submits interleaved 32-bit float
//! frames; a thread of the runtime's own feeds them to the system's default
//! output device in its shared mode, one device period at a time.
//!
//! When there is no output device, or it refuses the stream, the same queue
//! is drained by a timed device that plays nothing, so a guest's audio code
//! runs the same way on a machine without sound. Which one is in use is part
//! of the statistics, never hidden.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use orion_abi::AudioStats;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
    IAudioClient, IAudioRenderClient, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVEFORMATEXTENSIBLE_0, eConsole,
    eRender,
};
use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

pub const BACKEND_DEVICE: u32 = 1;
pub const BACKEND_SILENT: u32 = 2;
/// Output is always stereo; a mono stream is copied to both sides.
const OUT_CHANNELS: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    /// The default output device, or the silent one when that fails.
    Auto,
    /// Never touch a device.
    Silent,
}

#[derive(Debug, PartialEq, Eq)]
pub enum AudioError {
    BadFormat,
    Thread,
}

struct Shared {
    /// Interleaved stereo samples waiting to be played.
    queue: Mutex<VecDeque<f32>>,
    capacity_frames: usize,
    stop: AtomicBool,
    submitted: AtomicU64,
    played: AtomicU64,
    underruns: AtomicU64,
    period_ns: AtomicU64,
    gain: f32,
}

impl Shared {
    /// Moves up to `out.len() / 2` frames from the queue into `out`, fills the
    /// rest with silence, and counts an underrun when a fed stream ran dry.
    fn fill(&self, out: &mut [f32]) {
        let mut queue = self.queue.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let take = out.len().min(queue.len());
        for (slot, sample) in out.iter_mut().zip(queue.drain(..take)) {
            *slot = sample * self.gain;
        }
        drop(queue);
        out[take..].fill(0.0);
        self.played.fetch_add((take / OUT_CHANNELS) as u64, Ordering::Relaxed);
        if take < out.len() && self.submitted.load(Ordering::Relaxed) > self.played.load(Ordering::Relaxed).saturating_sub(1) && take > 0 {
            self.underruns.fetch_add(1, Ordering::Relaxed);
        } else if take == 0 && !out.is_empty() && self.submitted.load(Ordering::Relaxed) > 0 && !self.stop.load(Ordering::Relaxed) {
            // Nothing at all to play although the guest has started feeding.
            self.underruns.fetch_add(1, Ordering::Relaxed);
        }
    }
}

pub struct AudioOut {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    backend: u32,
    rate: u32,
    channels: u32,
    /// Why the device was not used, when it was asked for.
    pub fallback_reason: Option<String>,
}

struct Device {
    client: IAudioClient,
    render: IAudioRenderClient,
    event: HANDLE,
    buffer_frames: u32,
    period_ns: u64,
}

fn open_device(rate: u32) -> windows::core::Result<Device> {
    // SAFETY: standard WASAPI set-up on this thread; every pointer passed is
    // a live local and the format structure outlives `Initialize`.
    unsafe {
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let block = (OUT_CHANNELS * size_of::<f32>()) as u16;
        let format = WAVEFORMATEXTENSIBLE {
            Format: WAVEFORMATEX {
                wFormatTag: 0xFFFE,
                nChannels: OUT_CHANNELS as u16,
                nSamplesPerSec: rate,
                nAvgBytesPerSec: rate * u32::from(block),
                nBlockAlign: block,
                wBitsPerSample: 32,
                cbSize: 22,
            },
            Samples: WAVEFORMATEXTENSIBLE_0 { wValidBitsPerSample: 32 },
            dwChannelMask: 3,
            SubFormat: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
        };
        let mut period = 0i64;
        client.GetDevicePeriod(Some(&mut period), None)?;
        // The system converts our format to the device's mix format.
        let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 0, 0, (&raw const format).cast(), None)?;
        let event = CreateEventW(None, false, false, None)?;
        let ready = (|| {
            client.SetEventHandle(event)?;
            let buffer_frames = client.GetBufferSize()?;
            let render: IAudioRenderClient = client.GetService()?;
            Ok((buffer_frames, render))
        })();
        match ready {
            Ok((buffer_frames, render)) => Ok(Device { client, render, event, buffer_frames, period_ns: period.max(0) as u64 * 100 }),
            Err(error) => {
                let _ = CloseHandle(event);
                Err(error)
            }
        }
    }
}

fn run_device(device: Device, shared: &Shared) {
    // SAFETY: the buffer returned by `GetBuffer` holds `frames` stereo float
    // frames until `ReleaseBuffer`; nothing else writes to it.
    unsafe {
        if device.client.Start().is_ok() {
            while !shared.stop.load(Ordering::Relaxed) {
                if WaitForSingleObject(device.event, 200) != WAIT_OBJECT_0 {
                    continue;
                }
                let Ok(padding) = device.client.GetCurrentPadding() else { break };
                let frames = device.buffer_frames.saturating_sub(padding);
                if frames == 0 {
                    continue;
                }
                let Ok(buffer) = device.render.GetBuffer(frames) else { break };
                shared.fill(std::slice::from_raw_parts_mut(buffer.cast::<f32>(), frames as usize * OUT_CHANNELS));
                if device.render.ReleaseBuffer(frames, 0).is_err() {
                    break;
                }
            }
            let _ = device.client.Stop();
        }
        let _ = CloseHandle(device.event);
    }
}

fn run_silent(rate: u32, shared: &Shared) {
    const PERIOD: Duration = Duration::from_millis(10);
    shared.period_ns.store(PERIOD.as_nanos() as u64, Ordering::Relaxed);
    let started = Instant::now();
    let mut consumed = 0u64;
    let mut scratch = Vec::new();
    while !shared.stop.load(Ordering::Relaxed) {
        std::thread::sleep(PERIOD);
        // What a device at this rate would have consumed by now.
        let due = (started.elapsed().as_secs_f64() * f64::from(rate)) as u64;
        let frames = due.saturating_sub(consumed).min(u64::from(rate)) as usize;
        consumed = due;
        scratch.resize(frames * OUT_CHANNELS, 0.0);
        shared.fill(&mut scratch);
    }
}

impl AudioOut {
    /// Opens an output stream. `gain` scales every sample before it reaches
    /// the device; the queue holds at most half a second.
    pub fn open(rate: u32, channels: u32, backend: Backend, gain: f32) -> Result<Self, AudioError> {
        if !(8_000..=192_000).contains(&rate) || !(1..=2).contains(&channels) {
            return Err(AudioError::BadFormat);
        }
        let shared = Arc::new(Shared {
            queue: Mutex::new(VecDeque::new()),
            capacity_frames: rate as usize / 2,
            stop: AtomicBool::new(false),
            submitted: AtomicU64::new(0),
            played: AtomicU64::new(0),
            underruns: AtomicU64::new(0),
            period_ns: AtomicU64::new(0),
            gain: gain.clamp(0.0, 1.0),
        });
        let (ready, opened) = mpsc::channel::<Result<(), String>>();
        let worker = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("orion-audio".into())
            .spawn(move || {
                if backend == Backend::Auto {
                    // SAFETY: COM is initialised and released on this thread
                    // only; the device is dropped before `CoUninitialize`.
                    unsafe {
                        if CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() {
                            match open_device(rate) {
                                Ok(device) => {
                                    worker.period_ns.store(device.period_ns, Ordering::Relaxed);
                                    let _ = ready.send(Ok(()));
                                    run_device(device, &worker);
                                    CoUninitialize();
                                    return;
                                }
                                Err(error) => {
                                    let _ = ready.send(Err(format!("{:#010x} {}", error.code().0, error.message())));
                                }
                            }
                            CoUninitialize();
                        } else {
                            let _ = ready.send(Err("COM could not be initialised on the audio thread".into()));
                        }
                    }
                } else {
                    let _ = ready.send(Err(String::new()));
                }
                run_silent(rate, &worker);
            })
            .map_err(|_| AudioError::Thread)?;
        let (backend, fallback_reason) = match opened.recv_timeout(Duration::from_secs(10)) {
            Ok(Ok(())) => (BACKEND_DEVICE, None),
            Ok(Err(reason)) => (BACKEND_SILENT, Some(reason).filter(|r| !r.is_empty())),
            Err(_) => (BACKEND_SILENT, Some("the audio thread did not answer".to_owned())),
        };
        Ok(Self { shared, thread: Some(thread), backend, rate, channels, fallback_reason })
    }

    /// Queues frames in the stream's own channel count. Returns how many were
    /// accepted; fewer than offered means the queue is full and the guest
    /// should wait a little.
    pub fn submit(&self, samples: &[f32]) -> usize {
        let channels = self.channels as usize;
        let offered = samples.len() / channels;
        let mut queue = self.shared.queue.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let room = self.shared.capacity_frames.saturating_sub(queue.len() / OUT_CHANNELS);
        let accepted = offered.min(room);
        for frame in samples[..accepted * channels].chunks_exact(channels) {
            // A sample that is not a number would poison the device's mix.
            let clean = |s: f32| if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 };
            queue.push_back(clean(frame[0]));
            queue.push_back(clean(frame[channels - 1]));
        }
        drop(queue);
        self.shared.submitted.fetch_add(accepted as u64, Ordering::Relaxed);
        accepted
    }

    pub fn stats(&self) -> AudioStats {
        let queued = self.shared.queue.lock().unwrap_or_else(std::sync::PoisonError::into_inner).len() / OUT_CHANNELS;
        AudioStats {
            submitted_frames: self.shared.submitted.load(Ordering::Relaxed),
            played_frames: self.shared.played.load(Ordering::Relaxed),
            queued_frames: queued as u64,
            underruns: self.shared.underruns.load(Ordering::Relaxed),
            period_ns: self.shared.period_ns.load(Ordering::Relaxed),
            backend: self.backend,
            rate: self.rate,
        }
    }

    /// Stops the stream and waits for its thread.
    pub fn close(mut self) -> AudioStats {
        self.stop();
        self.stats()
    }

    fn stop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for AudioOut {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_silent_device_consumes_at_the_stream_rate() {
        let out = AudioOut::open(48_000, 2, Backend::Silent, 1.0).unwrap();
        let tone: Vec<f32> = (0..4_800 * 2).map(|i| (i as f32 * 0.01).sin()).collect();
        assert_eq!(out.submit(&tone), 4_800);
        std::thread::sleep(Duration::from_millis(250));
        let stats = out.close();
        assert_eq!((stats.backend, stats.submitted_frames, stats.played_frames, stats.queued_frames), (BACKEND_SILENT, 4_800, 4_800, 0));
        assert_eq!(stats.period_ns, 10_000_000);
    }

    #[test]
    fn the_queue_has_a_ceiling_and_bad_samples_become_silence() {
        let out = AudioOut::open(8_000, 1, Backend::Silent, 1.0).unwrap();
        let flood = vec![f32::NAN; 10_000];
        let accepted = out.submit(&flood);
        assert!(accepted <= 4_000, "{accepted}");
        let queue = out.shared.queue.lock().unwrap();
        assert!(queue.iter().all(|s| *s == 0.0));
        drop(queue);
        assert_eq!(AudioOut::open(1, 2, Backend::Silent, 1.0).err(), Some(AudioError::BadFormat));
        assert_eq!(AudioOut::open(48_000, 6, Backend::Silent, 1.0).err(), Some(AudioError::BadFormat));
    }

    #[test]
    fn the_default_device_or_its_fallback_plays_a_quiet_stream() {
        // Whatever this machine has: a device, or the reason there is none.
        let out = AudioOut::open(48_000, 2, Backend::Auto, 0.0).unwrap();
        let silence = vec![0.0f32; 4_800 * 2];
        let started = Instant::now();
        let mut sent = 0;
        while sent < 48_000 / 4 && started.elapsed() < Duration::from_secs(5) {
            sent += out.submit(&silence);
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(300));
        let stats = out.stats();
        assert!(stats.backend == BACKEND_DEVICE || out.fallback_reason.is_some(), "a fallback names its reason");
        assert!(stats.played_frames > 0, "the stream was consumed: {stats:?}");
        assert!(stats.period_ns > 0);
    }
}
