//! Makes the small copy that is quick to send: H.264 and AAC in an MP4 that starts at once.

use crate::aac::{Aac, DELAY, FRAME};
use crate::audio::{Com, RATE};
use crate::edit::Edit;
use crate::error::{Error, Result, fail};
use crate::gpu::{Feed, Gpu, Picture};
use crate::mp4::{self, Codec, Sample, Track};
use crate::read::{Pictures, Sound};
use crate::recorder::{FPS, soft};
use crate::stretch::Stretch;
use rusty_nvenc::{ColorDescription, Config, Encoder, Lookahead, MultiPass, Preset, RateControl, TargetQuality};
use std::fs::{File, OpenOptions};
use std::io::{self, BufReader, BufWriter, Read, Seek, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::thread::ScopedJoinHandle;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Quality {
    Small,
    #[default]
    Balanced,
    Sharp,
}

impl Quality {
    /// The constant quality, and the most bits a second at 1920 x 1080.
    fn target(self) -> (u8, f64) {
        match self {
            Quality::Small => (35, 3.0e6),
            Quality::Balanced => (31, 7.0e6),
            Quality::Sharp => (26, 16.0e6),
        }
    }
}

/// How far an export is, and the way to stop it.
#[derive(Debug, Default)]
pub struct Progress {
    percent: AtomicU32,
    cancel: AtomicBool,
}

impl Progress {
    pub fn percent(&self) -> u32 {
        self.percent.load(Relaxed)
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Relaxed)
    }
}

/// Pictures between two key pictures.
const GOP: u32 = FPS * 5;
/// The picture is made in this many parts at once. One encoder session cannot keep a graphics
/// card busy, and newer cards have two or three encoders.
const LANES: u64 = 3;

/// Writes `to` from the original `from`. An export that fails or is cancelled leaves no file.
/// Exports wait for each other: each one can use the whole encoder.
pub fn export(from: &Path, to: &Path, edit: &Edit, quality: Quality, progress: &Progress) -> Result<u64> {
    static TURN: Mutex<()> = Mutex::new(());
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let whole = to.with_extension("new");
    let result = make(from, &whole, edit, quality, progress).and_then(|()| Ok(std::fs::rename(&whole, to)?));
    if result.is_err() {
        std::fs::remove_file(&whole).ok();
    }
    result?;
    progress.percent.store(100, Relaxed);
    Ok(std::fs::metadata(to)?.len())
}

/// What the threads of one export share.
struct Job<'a> {
    from: &'a Path,
    whole: &'a Path,
    edit: &'a Edit,
    quality: Quality,
    info: mp4::Info,
    kept: Vec<(f64, f64)>,
    /// The length of the result, in ticks of the picture, and how much is made.
    total: u64,
    made: AtomicU64,
    progress: &'a Progress,
    failure: Mutex<Option<Error>>,
}

impl Job<'_> {
    /// Ends a thread of an export that was cancelled, or that failed in another thread.
    fn check(&self) -> Result<()> {
        if self.progress.is_cancelled() {
            return fail("The export was cancelled.");
        }
        match &*self.failure.lock().unwrap() {
            Some(e) => Err(e.clone()),
            None => Ok(()),
        }
    }

    /// Runs one thread's part, and lets the others know when it fails.
    fn run<T>(&self, part: impl FnOnce() -> Result<T>) -> Result<T> {
        let _com = Com::join();
        part().inspect_err(|e| {
            self.failure.lock().unwrap().get_or_insert(e.clone());
        })
    }

    fn body(&self, name: &str) -> Result<Body> {
        /// Windows deletes the file when it is closed, even by a crash.
        const DELETE_ON_CLOSE: u32 = 0x0400_0000;
        let path = self.whole.with_extension(format!("{name}.part"));
        let file = OpenOptions::new().read(true).write(true).create(true).truncate(true).custom_flags(DELETE_ON_CLOSE).open(path)?;
        Ok(Body { file: BufWriter::with_capacity(1 << 20, file), samples: Vec::new() })
    }
}

/// Encoded samples of one track, one after another in a file of their own.
struct Body {
    file: BufWriter<File>,
    samples: Vec<Sample>,
}

impl Body {
    fn add(&mut self, data: &[u8], dts: i64, pts: i64, key: bool) -> Result<()> {
        self.file.write_all(data)?;
        // Its place in the result is known when everything is made.
        self.samples.push(Sample { offset: 0, size: data.len() as u32, dts, pts, key });
        Ok(())
    }

    fn read(self) -> Result<(Vec<Sample>, Box<dyn Read>)> {
        let mut file = self.file.into_inner().map_err(io::IntoInnerError::into_error)?;
        file.rewind()?;
        Ok((self.samples, Box::new(BufReader::with_capacity(1 << 20, file))))
    }
}

fn encoder(gpu: &Gpu, width: u32, height: u32, quality: Quality) -> Result<Encoder> {
    let (level, most) = quality.target();
    // Twice the pixels need less than twice the bits.
    let scale = (f64::from(width) * f64::from(height) / (1920.0 * 1080.0)).powf(0.75);
    let mut target = TargetQuality::new(level);
    target.max_bitrate = Some((most * scale).max(1.0e6) as u32);
    let mut config = Config::h264(width, height);
    config.color = Some(ColorDescription::BT709);
    config.frame_rate = (FPS, 1);
    config.preset = Preset::P7;
    config.rate_control = RateControl::ConstantQuality(target);
    config.multi_pass = Some(MultiPass::QuarterResolution);
    config.gop_length = Some(GOP);
    config.b_frames = Some(4);
    config.lookahead = Some(Lookahead::new(16));
    config.spatial_aq = Some(8);
    config.temporal_aq = Some(true);
    // The temporal filter of newer drivers is left out. It takes 40% of the time, and screens have
    // no noise to remove: in our tests it changed VMAF by 0.02 to 0.23 of 100.
    Ok(Encoder::with_d3d11(&config, &gpu.nvenc)?)
}

fn make(from: &Path, whole: &Path, edit: &Edit, quality: Quality, progress: &Progress) -> Result<()> {
    let Some(info) = mp4::probe(from) else { return fail("This file is not a video that Recordy can read.") };
    let kept = edit.kept(info.seconds);
    if kept.is_empty() {
        return fail("Nothing is left of the video.");
    }
    let total = ((edit.length(info.seconds) * f64::from(FPS)).round() as u64).max(1);
    let job = &Job { from, whole, edit, quality, info, kept, total, made: AtomicU64::new(0), progress, failure: Mutex::default() };
    job.check()?;
    let (lanes, sound) = std::thread::scope(|threads| {
        let sound = threads.spawn(|| job.run(|| Mixer::open(job)?.map(|m| m.make(job)).transpose()));
        let lanes: Vec<_> = lanes(total).into_iter().map(|(from, to)| threads.spawn(move || job.run(|| lane(job, from, to)))).collect();
        (lanes.into_iter().map(end).collect::<Vec<_>>(), end(sound))
    });
    job.check()?;

    let mut video: Option<Track> = None;
    let mut data: Box<dyn Read> = Box::new(io::empty());
    let mut reorder = 0;
    for lane in lanes {
        let Some(lane) = lane? else { continue };
        let (samples, more) = lane.body.read()?;
        data = Box::new(data.chain(more));
        reorder = lane.reorder;
        match &mut video {
            None => video = Some(Track { samples, ..Track::new(lane.codec, FPS) }),
            // One index describes every part, so all must be encoded alike.
            Some(v) if v.codec != lane.codec => return fail("The encoder changed its settings on the way."),
            Some(v) => v.samples.extend(samples),
        }
    }
    let Some(mut video) = video else { return fail("The video has no pictures.") };
    order(&mut video.samples, reorder);
    let last = video.samples.iter().map(|s| s.pts).max().unwrap_or(0);
    video.end = (total as i64).max(last + 1);
    let mut tracks = vec![(video, data)];
    if let Some((body, end)) = sound? {
        let (samples, data) = body.read()?;
        tracks.push((Track { samples, end, ..Track::new(Codec::Aac { name: "Sound", delay: DELAY }, RATE as u32) }, data));
    }
    mp4::write_web(whole, tracks).map_err(Error::from)
}

fn end<T>(thread: ScopedJoinHandle<Result<T>>) -> Result<T> {
    thread.join().unwrap_or_else(|_| fail("The export stopped by itself."))
}

/// Splits the result into parts of about the same length. Each starts where a key picture would
/// be anyway. A part of less than two of these steps is not worth an encoder.
fn lanes(total: u64) -> Vec<(u64, u64)> {
    let gop = u64::from(GOP);
    let n = (total / (2 * gop)).clamp(1, LANES);
    let start = |i: u64| if i == n { total } else { i * total / n / gop * gop };
    (0..n).map(|i| (start(i), start(i + 1))).collect()
}

/// Gives the pictures of all parts one row of decoding times: the shown times in order, moved
/// back by as many pictures as the encoder may hold one back.
fn order(samples: &mut [Sample], reorder: usize) {
    let mut times: Vec<i64> = samples.iter().map(|s| s.pts).collect();
    times.sort_unstable();
    let first = times.first().copied().unwrap_or(0);
    for (i, s) in samples.iter_mut().enumerate() {
        s.dts = if i < reorder { first - (reorder - i) as i64 } else { times[i - reorder] };
    }
}

struct Lane {
    body: Body,
    codec: Codec,
    reorder: usize,
}

/// Encodes the pictures of the result from one tick to another. `None` when there are none.
fn lane(job: &Job, from: u64, to: u64) -> Result<Option<Lane>> {
    let gpu = Gpu::open()?;
    let (width, height) = (job.info.width & !1, job.info.height & !1);
    let mut feed = Feed::new(&gpu, encoder(&gpu, width, height, job.quality)?)?;
    let (sps, pps) = feed.parameter_sets()?;
    let codec = Codec::H264 { width: width as u16, height: height as u16, sps, pps };
    let reorder = feed.reorder();
    let mut body = job.body(&format!("picture-{from}"))?;
    let mut pictures = Pictures::open(job.from, &gpu)?;
    let start = job.edit.origin(from as f64 / f64::from(FPS));
    if start > 1.0 {
        pictures.seek(start - 0.1)?;
    }
    let stop = job.kept.last().map_or(0.0, |k| k.1);
    let (mut last, mut packets, mut ended) = (None, Vec::new(), false);
    while !ended {
        job.check()?;
        let more = pictures.next(&mut |time, texture, slice| {
            if time >= stop {
                ended = true;
                return Ok(());
            }
            let Some(at) = job.edit.place(time) else { return Ok(()) };
            // Half a tick: a time such as 0.0166666 must not fall into the tick before.
            let tick = (at * f64::from(FPS) + 0.5) as u64;
            if tick >= to {
                ended = true;
                return Ok(());
            }
            if tick < from || last.is_some_and(|l| tick <= l) {
                return Ok(());
            }
            job.made.fetch_add(tick - last.unwrap_or(from), Relaxed);
            last = Some(tick);
            feed.push(&gpu, &Picture::Decoded(texture, slice), tick, &mut |p| {
                packets.push(p);
                Ok(())
            })
        })?;
        for p in packets.drain(..) {
            body.add(&mp4::to_avcc(&p.data), p.dts, p.pts as i64, p.keyframe)?;
        }
        let percent = job.made.load(Relaxed) * 99 / job.total;
        job.progress.percent.fetch_max((percent as u32).clamp(1, 99), Relaxed);
        ended |= !more;
    }
    if last.is_none() {
        return Ok(None);
    }
    feed.finish(&mut |p| body.add(&mp4::to_avcc(&p.data), p.dts, p.pts as i64, p.keyframe))?;
    Ok(Some(Lane { body, codec, reorder }))
}

/// The sound of the result: the chosen tracks, without the cut parts, at the new speed.
struct Mixer {
    sources: Vec<Sound>,
    /// What stays, in samples of the original.
    kept: Vec<(u64, u64)>,
    stretch: Stretch,
    speed: f64,
    encoder: Aac,
    body: Body,
    made: u64,
    total: u64,
}

/// A fade this long at each cut keeps it from clicking.
const FADE: u64 = RATE as u64 / 200;

impl Mixer {
    fn open(job: &Job) -> Result<Option<Self>> {
        let (edit, (voice, sound)) = (job.edit, job.info.lanes());
        let tracks: Vec<usize> = [voice.filter(|_| edit.voice), sound.filter(|_| edit.sound)].into_iter().flatten().collect();
        if tracks.is_empty() {
            return Ok(None);
        }
        let sources = tracks.into_iter().map(|t| Sound::open(job.from, t)).collect::<Result<_>>()?;
        let samples = |t: f64| (t * RATE as f64).round() as u64;
        Ok(Some(Self {
            sources,
            kept: job.kept.iter().map(|k| (samples(k.0), samples(k.1))).collect(),
            stretch: Stretch::new(edit.speed),
            speed: edit.speed,
            encoder: Aac::new(128)?,
            body: job.body("sound")?,
            made: 0,
            total: samples(edit.length(job.info.seconds)),
        }))
    }

    /// Makes all of it. Gives the length in samples too.
    fn make(mut self, job: &Job) -> Result<(Body, i64)> {
        let (mut one, mut mix, mut fast) = (vec![[0.0; 2]; 4096], Vec::new(), Vec::new());
        let mut at = 0;
        for (from, to) in std::mem::take(&mut self.kept) {
            while at < to && self.made < self.total {
                job.check()?;
                let skipping = at < from;
                let n = (if skipping { from } else { to } - at).min(4096) as usize;
                mix.clear();
                mix.resize(n, [0.0f32; 2]);
                for source in &mut self.sources {
                    source.take(&mut one[..n])?;
                    mix.iter_mut().zip(&one).for_each(|(m, s)| *m = [m[0] + s[0], m[1] + s[1]]);
                }
                if !skipping {
                    for (i, s) in mix.iter_mut().enumerate() {
                        let p = at + i as u64;
                        let near = (p - from).min(to - p);
                        let gain = if near < FADE { near as f32 / FADE as f32 } else { 1.0 };
                        *s = [soft(s[0]) * gain, soft(s[1]) * gain];
                    }
                    fast.clear();
                    self.stretch.push(&mix, &mut fast);
                    self.write(&fast)?;
                }
                at += n as u64;
            }
        }
        // The stretcher keeps the last grain for itself; silence fills its place.
        let missing = (self.total - self.made).min((RATE as f64 * self.speed) as u64) as usize;
        self.write(&vec![[0.0; 2]; missing])?;
        let body = &mut self.body;
        let mut failed = Ok(());
        self.encoder.finish(&mut |f| add(body, &f, &mut failed))?;
        failed?;
        Ok((self.body, self.made as i64))
    }

    fn write(&mut self, sound: &[[f32; 2]]) -> Result<()> {
        let sound = &sound[..sound.len().min((self.total - self.made) as usize)];
        self.made += sound.len() as u64;
        let body = &mut self.body;
        let mut failed = Ok(());
        self.encoder.push(sound, &mut |f| add(body, &f, &mut failed))?;
        failed
    }
}

/// Adds a piece of sound. The encoder's callback cannot fail, so it leaves the reason here.
fn add(body: &mut Body, frame: &[u8], failed: &mut Result<()>) {
    let at = (body.samples.len() * FRAME) as i64;
    if failed.is_ok() {
        *failed = body.add(frame, at, at, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_meet_at_key_pictures_and_cover_everything() {
        assert_eq!(lanes(1), [(0, 1)]);
        assert_eq!(lanes(1199), [(0, 1199)]);
        assert_eq!(lanes(1201), [(0, 600), (600, 1201)]);
        assert_eq!(lanes(33_201), [(0, 11_000 / 300 * 300), (10_800, 21_900), (21_900, 33_201)]);
    }

    #[test]
    fn decoding_times_go_up_over_the_seam_and_never_pass_the_shown_ones() {
        // Two parts as an encoder with four pictures between two others gives them.
        let part = [0, 5, 1, 2, 3, 4, 9, 6, 7, 8];
        let shown = part.iter().copied().chain(part.iter().map(|p| p + 13));
        let mut samples: Vec<Sample> = shown.map(|pts| Sample { offset: 0, size: 1, dts: 0, pts, key: false }).collect();
        order(&mut samples, 4);
        assert!(samples.windows(2).all(|w| w[0].dts < w[1].dts));
        assert!(samples.iter().all(|s| s.dts <= s.pts));
        assert_eq!(samples[0].dts, -4);
    }
}
