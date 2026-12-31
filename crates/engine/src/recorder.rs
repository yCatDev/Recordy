//! A recording in progress.

use crate::aac::Aac;
use crate::audio::{Com, Device, RATE, Source};
use crate::capture::{Area, Capture};
use crate::clock::Clock;
use crate::error::{Error, Result};
use crate::gpu::{Converter, Feed, Gpu, Picture};
use crate::mp4::{self, Codec, Recording, Track};
use rusty_nvenc::{ColorDescription, Config, Encoder, Packet, Preset, RateControl};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub const FPS: u32 = 60;
/// Constant quality of the original: hard to tell from the screen.
const QUALITY: u8 = 21;
/// Sound is written this long after it was heard, so that the devices have given it by then.
const SOUND_DELAY: Duration = Duration::from_millis(60);

#[derive(Clone, Debug)]
pub struct Options {
    pub area: Area,
    pub path: PathBuf,
    pub microphone: Option<String>,
    pub voice: bool,
    pub sound: bool,
    /// Whether the mouse cursor is in the picture.
    pub cursor: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Finished {
    pub path: PathBuf,
    pub seconds: f64,
    pub bytes: u64,
}

struct Shared {
    clock: Clock,
    stop: AtomicBool,
    voice: Source,
    sound: Source,
    /// Whether each source was ever on. A track that never had sound is left out of the file.
    had: [AtomicBool; 2],
    cursor: AtomicBool,
    failure: Mutex<Option<Error>>,
}

impl Shared {
    fn fail(&self, e: Error) {
        self.failure.lock().unwrap().get_or_insert(e);
        self.stop.store(true, Relaxed);
    }
}

pub struct Recorder {
    shared: Arc<Shared>,
    path: PathBuf,
    threads: Vec<JoinHandle<()>>,
}

enum Piece {
    Video(Packet),
    Sound(usize, Vec<u8>),
    /// The length of a track, in its own ticks.
    End(usize, i64),
}

impl Recorder {
    /// Starts to record. Returns when the first picture is there, or says why it cannot.
    pub fn start(options: Options) -> Result<Self> {
        let shared = Arc::new(Shared {
            // Until the first picture is there, no time passes.
            clock: Clock::new(),
            stop: AtomicBool::new(false),
            voice: Source::open(Device::Microphone(options.microphone.clone()), options.voice),
            sound: Source::open(Device::Computer, options.sound),
            had: [AtomicBool::new(options.voice), AtomicBool::new(options.sound)],
            cursor: AtomicBool::new(options.cursor),
            failure: Mutex::default(),
        });
        let (pieces, written) = channel();
        let (ready, started) = channel();
        let spawn = |name: &str, f: Box<dyn FnOnce() + Send>| std::thread::Builder::new().name(name.into()).spawn(f);

        let (video, theirs) = (shared.clone(), pieces.clone());
        let area = options.area;
        let picture = spawn(
            "picture",
            Box::new(move || {
                let _com = Com::join();
                if let Err(e) = record_picture(&video, area, &theirs, &ready) {
                    ready.send(Err(e.clone())).ok();
                    video.fail(e);
                }
            }),
        )?;
        let (width, height, sps, pps) = match started.recv() {
            Ok(Ok(v)) => v,
            other => {
                shared.stop.store(true, Relaxed);
                picture.join().ok();
                return Err(other.err().map_or_else(|| Error("The recording did not start.".into()), |_| shared.failure.lock().unwrap().clone().unwrap_or(Error("The recording did not start.".into()))));
            }
        };

        let sound_track = |name| Track::new(Codec::Aac { name, delay: crate::aac::DELAY }, RATE as u32);
        let mut tracks = vec![
            Track::new(Codec::H264 { width: width as u16, height: height as u16, sps, pps }, FPS),
            sound_track(mp4::MIX),
            sound_track(mp4::VOICE),
            sound_track(mp4::SOUND),
        ];
        // Players play the mix. The parts are there for editing.
        tracks[2].enabled = false;
        tracks[3].enabled = false;
        let file = match Recording::create(&options.path, tracks) {
            Ok(file) => file,
            Err(e) => {
                shared.stop.store(true, Relaxed);
                picture.join().ok();
                return Err(e.into());
            }
        };

        let theirs = shared.clone();
        let sound = spawn(
            "mixer",
            Box::new(move || {
                let _com = Com::join();
                if let Err(e) = record_sound(&theirs, &pieces) {
                    theirs.fail(e);
                }
            }),
        )?;
        let theirs = shared.clone();
        let writer = spawn(
            "writer",
            Box::new(move || {
                if let Err(e) = write(file, &written, &theirs.had) {
                    theirs.fail(e);
                }
            }),
        )?;
        shared.clock.set_paused(false);
        Ok(Self { shared, path: options.path, threads: vec![picture, sound, writer] })
    }

    pub fn set_paused(&self, paused: bool) {
        self.shared.clock.set_paused(paused);
    }

    pub fn set_voice(&self, on: bool) {
        self.shared.had[0].fetch_or(on, Relaxed);
        self.shared.voice.set_on(on);
    }

    pub fn set_sound(&self, on: bool) {
        self.shared.had[1].fetch_or(on, Relaxed);
        self.shared.sound.set_on(on);
    }

    pub fn set_cursor(&self, on: bool) {
        self.shared.cursor.store(on, Relaxed);
    }

    /// How loud the voice and the computer are, from 0 to 1.
    pub fn levels(&self) -> (f32, f32) {
        (self.shared.voice.level(), self.shared.sound.level())
    }

    pub fn elapsed(&self) -> Duration {
        self.shared.clock.elapsed()
    }

    /// Why the recording stopped by itself, if it did.
    pub fn failure(&self) -> Option<Error> {
        self.shared.failure.lock().unwrap().clone()
    }

    /// Stops and closes the file. Takes a moment: call it off the UI thread.
    pub fn stop(mut self) -> Result<Finished> {
        self.shared.clock.set_paused(true);
        let seconds = self.shared.clock.elapsed().as_secs_f64();
        self.end();
        if let Some(e) = self.failure() {
            return Err(e);
        }
        let bytes = std::fs::metadata(&self.path)?.len();
        Ok(Finished { path: self.path.clone(), seconds, bytes })
    }

    fn end(&mut self) {
        self.shared.stop.store(true, Relaxed);
        for thread in self.threads.drain(..) {
            thread.join().ok();
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.shared.clock.set_paused(true);
        self.end();
    }
}

type Started = Result<(u32, u32, Vec<u8>, Vec<u8>)>;

fn record_picture(shared: &Shared, area: Area, out: &Sender<Piece>, ready: &Sender<Started>) -> Result<()> {
    let gpu = Gpu::open()?;
    let mut cursor = shared.cursor.load(Relaxed);
    let capture = Capture::start(&gpu, area, cursor)?;
    let Area { width, height, .. } = capture.area;
    let mut config = Config::h264(width, height);
    config.color = Some(ColorDescription::BT709);
    config.frame_rate = (FPS, 1);
    config.preset = Preset::P4;
    config.rate_control = RateControl::constant_quality(QUALITY);
    config.gop_length = Some(FPS * 2);
    config.b_frames = Some(2);
    config.spatial_aq = Some(8);
    let mut feed = Feed::new(&gpu, Encoder::with_d3d11(&config, &gpu.nvenc)?)?;
    let converter = Converter::new(&gpu, &capture.latest, width, height)?;
    let (sps, pps) = feed.parameter_sets()?;
    ready.send(Ok((width, height, sps, pps))).ok();

    let mut send = |packet| {
        out.send(Piece::Video(packet)).ok();
        Ok(())
    };
    let tick = |t: Duration| (t.as_secs_f64() * f64::from(FPS)) as u64;
    let mut next = 0u64;
    while !shared.stop.load(Relaxed) {
        let wanted = shared.cursor.load(Relaxed);
        if wanted != cursor {
            cursor = wanted;
            capture.set_cursor(cursor);
        }
        capture.update(&gpu)?;
        let Some(now) = shared.clock.running() else {
            std::thread::sleep(Duration::from_millis(5));
            continue;
        };
        let due = Duration::from_secs_f64(next as f64 / f64::from(FPS));
        if now < due {
            std::thread::sleep((due - now).min(Duration::from_millis(10)));
            continue;
        }
        // When the PC was too busy, the pictures it missed are skipped, not queued.
        let at = tick(now).max(next);
        feed.push(&gpu, &Picture::Desktop(&converter), at, &mut send)?;
        next = at + 1;
    }
    let end = tick(shared.clock.elapsed()).max(next);
    feed.finish(&mut send)?;
    out.send(Piece::End(0, end as i64)).ok();
    Ok(())
}

fn record_sound(shared: &Shared, out: &Sender<Piece>) -> Result<()> {
    let mut encoders = [Aac::new(160)?, Aac::new(128)?, Aac::new(160)?];
    let mut done = 0usize;
    let (mut voice, mut sound, mut mix) = (Vec::new(), Vec::new(), Vec::new());
    loop {
        let stopping = shared.stop.load(Relaxed);
        let paused = shared.clock.running().is_none();
        let now = shared.clock.elapsed();
        // The devices give sound a little after it was heard.
        if stopping || paused {
            std::thread::sleep(SOUND_DELAY);
        }
        let until = if stopping || paused { now } else { now.saturating_sub(SOUND_DELAY) };
        let want = (until.as_secs_f64() * RATE as f64) as usize;
        while want > done {
            let (at, left) = shared.clock.when(Duration::from_nanos((done as u64 * 1_000_000_000).div_ceil(RATE as u64)));
            // Up to the pause, whose other side is at another moment.
            let left = (left.as_secs_f64() * RATE as f64).ceil().max(1.0) as usize;
            let n = (want - done).min(left);
            for (source, buffer) in [(&shared.voice, &mut voice), (&shared.sound, &mut sound)] {
                buffer.resize(n, [0.0; 2]);
                source.take(at, buffer);
            }
            mix.clear();
            mix.extend(voice.iter().zip(&sound).map(|(a, b)| [soft(a[0] + b[0]), soft(a[1] + b[1])]));
            for (i, buffer) in [&mix, &voice, &sound].into_iter().enumerate() {
                encoders[i].push(buffer, &mut |frame| {
                    out.send(Piece::Sound(i + 1, frame)).ok();
                })?;
            }
            done += n;
        }
        if stopping {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    for (i, encoder) in encoders.into_iter().enumerate() {
        encoder.finish(&mut |frame| {
            out.send(Piece::Sound(i + 1, frame)).ok();
        })?;
        out.send(Piece::End(i + 1, done as i64)).ok();
    }
    Ok(())
}

/// Keeps two loud sounds together from clipping hard.
pub(crate) fn soft(v: f32) -> f32 {
    let a = v.abs();
    if a <= 0.8 { v } else { v.signum() * (0.8 + 0.2 * ((a - 0.8) / 0.2).tanh()) }
}

fn write(mut file: Recording, pieces: &Receiver<Piece>, had: &[AtomicBool; 2]) -> Result<()> {
    let mut ends = [None; 4];
    let mut frames = [0i64; 4];
    let mut flushed = Instant::now();
    for piece in pieces {
        match piece {
            Piece::Video(p) => file.push(0, mp4::to_avcc(&p.data), p.dts, p.pts as i64, p.keyframe),
            Piece::Sound(track, data) => {
                let at = frames[track] * crate::aac::FRAME as i64;
                file.push(track, data, at, at, true);
                frames[track] += 1;
            }
            Piece::End(track, end) => ends[track] = Some(end),
        }
        if flushed.elapsed() > Duration::from_secs(1) {
            file.flush()?;
            flushed = Instant::now();
        }
    }
    let (voice, sound) = (had[0].load(Relaxed), had[1].load(Relaxed));
    for (track, keep) in [(1, voice || sound), (2, voice), (3, sound)] {
        if !keep {
            ends[track] = None;
        }
    }
    Ok(file.finish(&ends)?)
}

#[cfg(test)]
mod tests {
    use super::soft;

    #[test]
    fn loud_sounds_stay_in_range() {
        assert_eq!(soft(0.5), 0.5);
        assert!(soft(2.0) <= 1.0 && soft(-2.0) >= -1.0);
        assert!(soft(1.0) > soft(0.9));
    }
}
