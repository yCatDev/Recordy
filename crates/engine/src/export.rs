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
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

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
}

/// Writes `to` from the original `from`. An export that fails or is cancelled leaves no file.
pub fn export(from: &Path, to: &Path, edit: &Edit, quality: Quality, progress: &Progress) -> Result<u64> {
    let _com = Com::join();
    let part = to.with_extension("part");
    let whole = to.with_extension("new");
    let result = make(from, &part, &whole, edit, quality, progress).and_then(|()| Ok(std::fs::rename(&whole, to)?));
    std::fs::remove_file(&part).ok();
    if result.is_err() {
        std::fs::remove_file(&whole).ok();
    }
    result?;
    progress.percent.store(100, Relaxed);
    Ok(std::fs::metadata(to)?.len())
}

struct Body {
    file: BufWriter<File>,
    at: u64,
}

impl Body {
    fn add(&mut self, track: &mut Track, data: &[u8], dts: i64, pts: i64, key: bool) -> Result<()> {
        self.file.write_all(data)?;
        track.samples.push(Sample { offset: self.at, size: data.len() as u32, dts, pts, key });
        self.at += data.len() as u64;
        Ok(())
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
    config.gop_length = Some(FPS * 5);
    config.b_frames = Some(4);
    config.lookahead = Some(Lookahead::new(16));
    config.spatial_aq = Some(8);
    config.temporal_aq = Some(true);
    config.temporal_filter = Some(true);
    // The filter needs a driver from 2025; everything else works on older ones.
    if let Ok(encoder) = Encoder::with_d3d11(&config, &gpu.nvenc) {
        return Ok(encoder);
    }
    config.temporal_filter = None;
    Ok(Encoder::with_d3d11(&config, &gpu.nvenc)?)
}

fn make(from: &Path, part: &Path, whole: &Path, edit: &Edit, quality: Quality, progress: &Progress) -> Result<()> {
    let Some(info) = mp4::probe(from) else { return fail("This file is not a video that Recordy can read.") };
    let kept = edit.kept(info.seconds);
    if kept.is_empty() {
        return fail("Nothing is left of the video.");
    }
    let gpu = Gpu::open()?;
    let (width, height) = (info.width & !1, info.height & !1);
    let mut feed = Feed::new(&gpu, encoder(&gpu, width, height, quality)?)?;
    let (sps, pps) = feed.parameter_sets()?;
    let mut video = Track::new(Codec::H264 { width: width as u16, height: height as u16, sps, pps }, FPS);
    let mut sound = Track::new(Codec::Aac { name: "Sound", delay: DELAY }, RATE as u32);
    let mut body = Body { file: BufWriter::with_capacity(1 << 20, File::create(part)?), at: 0 };
    let mut mixer = Mixer::open(from, &info, edit, &kept)?;

    let mut pictures = Pictures::open(from, &gpu)?;
    let mut last: Option<u64> = None;
    let mut packets = Vec::new();
    let stop = kept.last().map_or(0.0, |k| k.1);
    loop {
        if progress.cancel.load(Relaxed) {
            return fail("The export was cancelled.");
        }
        let mut now = 0.0;
        let more = pictures.next(&mut |time, texture, slice| {
            now = time;
            // Half a tick: a time such as 0.0166666 must not fall into the tick before.
            let Some(at) = edit.place(time) else { return Ok(()) };
            let tick = (at * f64::from(FPS) + 0.5) as u64;
            if last.is_some_and(|l| tick <= l) || time >= stop {
                return Ok(());
            }
            last = Some(tick);
            feed.push(&gpu, &Picture::Decoded(texture, slice), tick, &mut |p| {
                packets.push(p);
                Ok(())
            })
        })?;
        for p in packets.drain(..) {
            body.add(&mut video, &mp4::to_avcc(&p.data), p.dts, p.pts as i64, p.keyframe)?;
            if let Some(mixer) = &mut mixer {
                mixer.until(p.dts as f64 / f64::from(FPS), &mut body, &mut sound)?;
            }
        }
        if now > 0.0 {
            progress.percent.store(((now / stop * 99.0) as u32).clamp(1, 99), Relaxed);
        }
        if !more || now >= stop {
            break;
        }
    }
    let Some(last) = last else { return fail("The video has no pictures.") };
    feed.finish(&mut |p| body.add(&mut video, &mp4::to_avcc(&p.data), p.dts, p.pts as i64, p.keyframe))?;
    video.end = ((edit.length(info.seconds) * f64::from(FPS)).round() as i64).max(last as i64 + 1);
    let mut tracks = vec![video];
    if let Some(mixer) = mixer {
        sound.end = mixer.finish(&mut body, &mut sound)?;
        tracks.push(sound);
    }
    body.file.flush()?;
    mp4::write_web(whole, &mut File::open(part)?, tracks).map_err(Error::from)
}

/// The sound of the result: the chosen tracks, without the cut parts, at the new speed.
struct Mixer {
    sources: Vec<Sound>,
    /// What stays, in samples of the original.
    kept: Vec<(u64, u64)>,
    part: usize,
    at: u64,
    stretch: Stretch,
    speed: f64,
    encoder: Aac,
    made: u64,
    frames: i64,
    total: u64,
}

/// A fade this long at each cut keeps it from clicking.
const FADE: u64 = RATE as u64 / 200;

impl Mixer {
    fn open(from: &Path, info: &mp4::Info, edit: &Edit, kept: &[(f64, f64)]) -> Result<Option<Self>> {
        let (voice, sound) = info.lanes();
        let tracks: Vec<usize> = [voice.filter(|_| edit.voice), sound.filter(|_| edit.sound)].into_iter().flatten().collect();
        if tracks.is_empty() {
            return Ok(None);
        }
        let sources = tracks.into_iter().map(|t| Sound::open(from, t)).collect::<Result<_>>()?;
        let samples = |t: f64| (t * RATE as f64).round() as u64;
        Ok(Some(Self {
            sources,
            kept: kept.iter().map(|k| (samples(k.0), samples(k.1))).collect(),
            part: 0,
            at: 0,
            stretch: Stretch::new(edit.speed),
            speed: edit.speed,
            encoder: Aac::new(128)?,
            made: 0,
            frames: 0,
            total: samples(edit.length(info.seconds)),
        }))
    }

    /// Makes the sound up to a moment of the result.
    fn until(&mut self, seconds: f64, body: &mut Body, track: &mut Track) -> Result<()> {
        let want = ((seconds.max(0.0) * RATE as f64) as u64).min(self.total);
        let (mut one, mut mix, mut fast) = (vec![[0.0; 2]; 4096], Vec::new(), Vec::new());
        while self.made < want {
            let Some(&(from, to)) = self.kept.get(self.part) else { break };
            let skipping = self.at < from;
            let n = (if skipping { from } else { to } - self.at).min(4096) as usize;
            mix.clear();
            mix.resize(n, [0.0f32; 2]);
            for source in &mut self.sources {
                source.take(&mut one[..n])?;
                mix.iter_mut().zip(&one).for_each(|(m, s)| *m = [m[0] + s[0], m[1] + s[1]]);
            }
            if !skipping {
                for (i, s) in mix.iter_mut().enumerate() {
                    let p = self.at + i as u64;
                    let near = (p - from).min(to - p);
                    let gain = if near < FADE { near as f32 / FADE as f32 } else { 1.0 };
                    *s = [soft(s[0]) * gain, soft(s[1]) * gain];
                }
                fast.clear();
                self.stretch.push(&mix, &mut fast);
                self.write(&fast, body, track)?;
            }
            self.at += n as u64;
            if self.at >= to {
                self.part += 1;
            }
        }
        Ok(())
    }

    fn write(&mut self, sound: &[[f32; 2]], body: &mut Body, track: &mut Track) -> Result<()> {
        let sound = &sound[..sound.len().min((self.total - self.made) as usize)];
        self.made += sound.len() as u64;
        let mut frames = Vec::new();
        self.encoder.push(sound, &mut |f| frames.push(f))?;
        self.add(frames, body, track)
    }

    fn add(&mut self, frames: Vec<Vec<u8>>, body: &mut Body, track: &mut Track) -> Result<()> {
        for f in frames {
            let at = self.frames * FRAME as i64;
            body.add(track, &f, at, at, true)?;
            self.frames += 1;
        }
        Ok(())
    }

    /// Makes the rest. Gives the length in samples.
    fn finish(mut self, body: &mut Body, track: &mut Track) -> Result<i64> {
        self.until(f64::MAX, body, track)?;
        // The stretcher keeps the last grain for itself; silence fills its place.
        let missing = (self.total - self.made).min((RATE as f64 * self.speed) as u64) as usize;
        self.write(&vec![[0.0; 2]; missing], body, track)?;
        let mut frames = Vec::new();
        let made = self.made as i64;
        std::mem::replace(&mut self.encoder, Aac::new(128)?).finish(&mut |f| frames.push(f))?;
        self.add(frames, body, track)?;
        Ok(made)
    }
}
