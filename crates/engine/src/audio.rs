//! Sound from the microphone and from the computer, as 48 kHz stereo floats.

use crate::clock::{Moment, SECOND, now};
use crate::error::Result;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::KernelStreaming::{SPEAKER_FRONT_LEFT, SPEAKER_FRONT_RIGHT, WAVE_FORMAT_EXTENSIBLE};
use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
use windows::Win32::System::Com::*;
use windows::core::HSTRING;

pub const RATE: usize = 48_000;

#[derive(Clone, Debug, PartialEq)]
pub enum Device {
    /// A microphone by its Windows id, or the default one.
    Microphone(Option<String>),
    /// Everything the computer plays.
    Computer,
}

/// A microphone to choose in the settings.
#[derive(Clone, Debug, PartialEq)]
pub struct Microphone {
    pub id: String,
    pub name: String,
}

/// Joins this thread to COM for as long as the value lives.
pub(crate) struct Com;

impl Com {
    pub(crate) fn join() -> Self {
        // SAFETY: balanced by `Drop` when it succeeded; a thread already in another apartment
        // keeps it, and the calls below work from both kinds.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok() };
        Self
    }
}

pub fn microphones() -> Vec<Microphone> {
    let _com = Com::join();
    let list = || -> Result<Vec<Microphone>> {
        // SAFETY: plain COM calls; the strings are copied before they are freed.
        unsafe {
            let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let found = all.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
            let mut out = Vec::new();
            for i in 0..found.GetCount()? {
                let device = found.Item(i)?;
                let id = device.GetId()?;
                let name = device.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?.to_string();
                out.push(Microphone { id: id.to_string().unwrap_or_default(), name });
                CoTaskMemFree(Some(id.0.cast()));
            }
            Ok(out)
        }
    };
    list().unwrap_or_default()
}

/// Sound that arrives from a device and waits to be used. Every sample knows its moment.
#[derive(Default)]
struct Queue {
    samples: VecDeque<[f32; 2]>,
    /// When the first sample in the queue was heard.
    first: Moment,
}

/// How long a number of samples lasts.
fn span(samples: usize) -> i64 {
    samples as i64 * SECOND / RATE as i64
}

/// A device's times jitter by less than this. Only a larger step is a real gap.
const JITTER: i64 = SECOND / 80;
/// The longest that sound waits. Nobody takes it while the recording is paused.
const MOST: usize = RATE;

impl Queue {
    fn put(&mut self, at: Moment, frames: impl ExactSizeIterator<Item = [f32; 2]>) {
        let expected = self.first + span(self.samples.len());
        if self.samples.is_empty() {
            self.first = at;
        } else if at - expected > JITTER {
            // The device was silent for a while.
            let gap = ((at - expected) * RATE as i64 / SECOND) as usize;
            if gap > MOST {
                self.samples.clear();
                self.first = at;
            } else {
                self.samples.extend(std::iter::repeat_n([0.0; 2], gap));
            }
        }
        self.samples.extend(frames);
        self.skip(self.samples.len().saturating_sub(MOST));
    }

    fn skip(&mut self, n: usize) {
        self.samples.drain(..n);
        self.first += span(n);
    }

    /// Fills `out` with what was heard from the moment `at` on, and with silence where the
    /// device gave nothing.
    fn take(&mut self, at: Moment, out: &mut [[f32; 2]]) {
        out.fill([0.0; 2]);
        if self.samples.is_empty() {
            return;
        }
        let ahead = self.first - at;
        let start = if ahead > JITTER {
            (ahead * RATE as i64 / SECOND) as usize
        } else {
            if ahead < -JITTER {
                self.skip(((-ahead * RATE as i64 / SECOND) as usize).min(self.samples.len()));
            }
            0
        };
        if start >= out.len() {
            return;
        }
        let n = self.samples.len().min(out.len() - start);
        for slot in &mut out[start..start + n] {
            *slot = self.samples.pop_front().unwrap_or_default();
        }
        self.first += span(n);
    }
}

struct Shared {
    queue: Mutex<Queue>,
    on: AtomicBool,
    stop: AtomicBool,
    /// The loudest sample lately, as the bits of a float.
    level: AtomicU32,
}

/// Listens to a device on its own thread. The device is open only while the source is on.
pub struct Source {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Source {
    pub fn open(device: Device, on: bool) -> Self {
        let shared = Arc::new(Shared {
            queue: Mutex::default(),
            on: AtomicBool::new(on),
            stop: AtomicBool::new(false),
            level: AtomicU32::new(0),
        });
        let theirs = shared.clone();
        let thread = std::thread::Builder::new().name("sound".into()).spawn(move || listen(&device, &theirs)).ok();
        Self { shared, thread }
    }

    pub fn set_on(&self, on: bool) {
        self.shared.on.store(on, Relaxed);
    }

    pub fn is_on(&self) -> bool {
        self.shared.on.load(Relaxed)
    }

    /// How loud it is now, from 0 to 1.
    pub fn level(&self) -> f32 {
        if self.is_on() { f32::from_bits(self.shared.level.load(Relaxed)) } else { 0.0 }
    }

    /// Fills `out` with what was heard from the moment `at` on, or with silence.
    pub(crate) fn take(&self, at: Moment, out: &mut [[f32; 2]]) {
        self.shared.queue.lock().unwrap().take(at, out);
        if !self.is_on() {
            out.fill([0.0; 2]);
        }
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        self.shared.stop.store(true, Relaxed);
        if let Some(thread) = self.thread.take() {
            thread.join().ok();
        }
    }
}

fn listen(device: &Device, shared: &Shared) {
    let _com = Com::join();
    while !shared.stop.load(Relaxed) {
        if shared.on.load(Relaxed) {
            // A device that was unplugged, or a default one that changed, ends the inner loop:
            // open it again.
            if capture(device, shared).is_err() {
                shared.level.store(0, Relaxed);
                std::thread::sleep(Duration::from_millis(300));
            }
        } else {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn format() -> WAVEFORMATEXTENSIBLE {
    WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
            nChannels: 2,
            nSamplesPerSec: RATE as u32,
            nAvgBytesPerSec: RATE as u32 * 8,
            nBlockAlign: 8,
            wBitsPerSample: 32,
            cbSize: 22,
        },
        Samples: WAVEFORMATEXTENSIBLE_0 { wValidBitsPerSample: 32 },
        dwChannelMask: SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT,
        SubFormat: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
    }
}

fn capture(device: &Device, shared: &Shared) -> Result<()> {
    // SAFETY: the buffer is read only between `GetBuffer` and `ReleaseBuffer`, for the frame
    // count that WASAPI gave, in the format asked for.
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let (endpoint, flow) = match device {
            Device::Microphone(Some(id)) => match all.GetDevice(&HSTRING::from(id)) {
                Ok(found) => (found, 0),
                Err(_) => (all.GetDefaultAudioEndpoint(eCapture, eConsole)?, 0),
            },
            Device::Microphone(None) => (all.GetDefaultAudioEndpoint(eCapture, eConsole)?, 0),
            Device::Computer => (all.GetDefaultAudioEndpoint(eRender, eConsole)?, AUDCLNT_STREAMFLAGS_LOOPBACK),
        };
        let client: IAudioClient = endpoint.Activate(CLSCTX_ALL, None)?;
        let flags = flow | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        let format = format();
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, &raw const format.Format, None)?;
        let packets: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        let mut level = 0f32;
        while shared.on.load(Relaxed) && !shared.stop.load(Relaxed) {
            std::thread::sleep(Duration::from_millis(5));
            level *= 0.93;
            while packets.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags, mut at) = (std::ptr::null_mut(), 0, 0, 0u64);
                packets.GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut at))?;
                let wrong = at == 0 || flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 != 0;
                let at = if wrong { now() - span(frames as usize) } else { at as Moment };
                let mut queue = shared.queue.lock().unwrap();
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    queue.put(at, std::iter::repeat_n([0.0; 2], frames as usize));
                } else {
                    let samples = std::slice::from_raw_parts(data.cast::<[f32; 2]>(), frames as usize);
                    level = samples.iter().flatten().fold(level, |m, s| m.max(s.abs()));
                    queue.put(at, samples.iter().copied());
                }
                drop(queue);
                packets.ReleaseBuffer(frames)?;
            }
            shared.level.store(level.min(1.0).to_bits(), Relaxed);
        }
        client.Stop()?;
    }
    shared.level.store(0, Relaxed);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: i64 = SECOND / 1000;

    fn tone(ms: usize) -> impl ExactSizeIterator<Item = [f32; 2]> {
        std::iter::repeat_n([1.0; 2], ms * 48)
    }

    fn heard(q: &mut Queue, at: i64, ms: usize) -> Vec<bool> {
        let mut out = vec![[0.0; 2]; ms * 48];
        q.take(at * MS, &mut out);
        out.chunks(48).map(|c| c[24][0] > 0.0).collect()
    }

    #[test]
    fn sound_lands_at_the_moment_it_was_heard() {
        let mut q = Queue::default();
        q.put(130 * MS, tone(20));
        let got = heard(&mut q, 100, 100);
        assert_eq!(got.iter().position(|h| *h), Some(30));
        assert_eq!(got.iter().filter(|h| **h).count(), 20);
    }

    #[test]
    fn sound_from_before_is_dropped() {
        let mut q = Queue::default();
        q.put(0, tone(200));
        assert_eq!(heard(&mut q, 150, 100).iter().filter(|h| **h).count(), 50);
    }

    #[test]
    fn small_jitter_leaves_no_holes_and_a_real_gap_stays() {
        let mut q = Queue::default();
        q.put(0, tone(20));
        q.put(25 * MS, tone(20));
        q.put(100 * MS, tone(20));
        let got = heard(&mut q, 0, 120);
        assert!(got[..40].iter().all(|h| *h));
        assert!(got[41..99].iter().all(|h| !*h));
        assert!(got[101..119].iter().all(|h| *h));
    }

    #[test]
    fn nobody_listening_does_not_fill_the_memory() {
        let mut q = Queue::default();
        (0..300).for_each(|i| q.put(i * 20 * MS, tone(20)));
        assert_eq!(q.samples.len(), MOST);
        assert_eq!(q.first, 5000 * MS);
    }
}
