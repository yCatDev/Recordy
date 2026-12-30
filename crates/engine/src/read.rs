//! Decodes a video file with Windows Media Foundation: pictures on the GPU, sound as floats.

use crate::aac::start_media;
use crate::audio::RATE;
use crate::error::{Error, Result, fail};
use crate::gpu::Gpu;
use std::path::Path;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::core::{GUID, HSTRING, Interface};

const ALL: u32 = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
const SECOND: f64 = 10_000_000.0;

fn open(path: &Path, gpu: Option<&Gpu>) -> Result<IMFSourceReader> {
    start_media()?;
    // SAFETY: plain COM calls with live objects.
    unsafe {
        let mut options = None;
        MFCreateAttributes(&mut options, 3)?;
        let Some(options) = options else { return fail("Media Foundation gave no attributes.") };
        options.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
        if let Some(gpu) = gpu {
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let Some(manager) = manager else { return fail("Media Foundation gave no device manager.") };
            manager.ResetDevice(&gpu.device, token)?;
            options.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, &manager)?;
        }
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path), &options)?;
        reader.SetStreamSelection(ALL, false)?;
        Ok(reader)
    }
}

/// The index of the `nth` stream of a kind.
fn stream(reader: &IMFSourceReader, kind: GUID, nth: usize) -> Option<u32> {
    // SAFETY: plain COM calls with live objects.
    (0..64u32)
        .map_while(|i| unsafe { reader.GetNativeMediaType(i, 0) }.ok().map(|t| (i, t)))
        .filter(|(_, t)| unsafe { t.GetGUID(&MF_MT_MAJOR_TYPE) }.is_ok_and(|k| k == kind))
        .nth(nth)
        .map(|(i, _)| i)
}

fn wanted(major: &GUID, sub: &GUID) -> Result<IMFMediaType> {
    // SAFETY: plain COM calls with live objects.
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, major)?;
        t.SetGUID(&MF_MT_SUBTYPE, sub)?;
        Ok(t)
    }
}

enum Read {
    Sample(f64, IMFSample),
    Nothing,
    End,
}

fn read(reader: &IMFSourceReader, stream: u32) -> Result<Read> {
    let (mut flags, mut time, mut sample) = (0, 0, None);
    // SAFETY: the out pointers live through the call.
    unsafe { reader.ReadSample(stream, 0, None, Some(&mut flags), Some(&mut time), Some(&mut sample))? };
    if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
        return fail("The video could not be read to its end.");
    }
    Ok(match sample {
        Some(sample) => Read::Sample(time as f64 / SECOND, sample),
        None if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 => Read::End,
        None => Read::Nothing,
    })
}

pub struct Pictures {
    reader: IMFSourceReader,
    stream: u32,
    /// Windows counts from the first decoding time, a few pictures before the first shown one.
    lead: f64,
}

impl Pictures {
    pub fn open(path: &Path, gpu: &Gpu) -> Result<Self> {
        let reader = open(path, Some(gpu))?;
        let Some(stream) = stream(&reader, MFMediaType_Video, 0) else { return fail("The file has no picture.") };
        // SAFETY: plain COM calls with live objects.
        unsafe {
            reader.SetStreamSelection(stream, true)?;
            reader.SetCurrentMediaType(stream, None, &wanted(&MFMediaType_Video, &MFVideoFormat_NV12)?)?;
        }
        let mut pictures = Self { reader, stream, lead: 0.0 };
        let mut first = None;
        while first.is_none() && pictures.next(&mut |time, _, _| Ok(first = Some(time)))? {}
        pictures.seek(0.0)?;
        // A longer time is a video that really starts later than its sound.
        pictures.lead = first.filter(|t| (0.0..0.25).contains(t)).unwrap_or(0.0);
        Ok(pictures)
    }

    /// Goes to the last key picture before a moment. The next picture may come before that moment.
    pub fn seek(&mut self, seconds: f64) -> Result<()> {
        let at = PROPVARIANT::from(((seconds.max(0.0) + self.lead) * SECOND) as i64);
        // SAFETY: plain COM call with live objects; a null format means units of 100 ns.
        Ok(unsafe { self.reader.SetCurrentPosition(&GUID::zeroed(), &at)? })
    }

    /// The next picture: its time in seconds, and where it lies on the GPU while `f` runs.
    /// `false` at the end of the file.
    pub fn next(&mut self, f: &mut impl FnMut(f64, &ID3D11Texture2D, u32) -> Result<()>) -> Result<bool> {
        match read(&self.reader, self.stream)? {
            Read::Nothing => Ok(true),
            Read::End => Ok(false),
            Read::Sample(time, sample) => {
                // SAFETY: the texture lives as long as `sample`, which outlives `f`.
                let (texture, slice) = unsafe {
                    let buffer: IMFDXGIBuffer = sample
                        .GetBufferByIndex(0)?
                        .cast()
                        .map_err(|_| Error("The graphics card cannot decode this video.".into()))?;
                    let mut texture: Option<ID3D11Texture2D> = None;
                    buffer.GetResource(&ID3D11Texture2D::IID, (&raw mut texture).cast())?;
                    (texture.ok_or_else(|| Error("The picture is not on the graphics card.".into()))?, buffer.GetSubresourceIndex()?)
                };
                f(time - self.lead, &texture, slice)?;
                Ok(true)
            }
        }
    }
}

/// One sound track, from its start, as 48 kHz stereo.
pub struct Sound {
    reader: IMFSourceReader,
    stream: u32,
    rate: u32,
    channels: usize,
    ready: Vec<[f32; 2]>,
    /// How much of `ready` was given out.
    used: usize,
    /// Samples put into `ready` since the start.
    placed: u64,
    ended: bool,
}

impl Sound {
    pub fn open(path: &Path, track: usize) -> Result<Self> {
        let reader = open(path, None)?;
        let Some(stream) = stream(&reader, MFMediaType_Audio, track) else { return fail("The file has no such sound track.") };
        // SAFETY: plain COM calls with live objects.
        let (rate, channels) = unsafe {
            reader.SetStreamSelection(stream, true)?;
            let exact = wanted(&MFMediaType_Audio, &MFAudioFormat_Float)?;
            exact.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE as u32)?;
            exact.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
            if reader.SetCurrentMediaType(stream, None, &exact).is_err() {
                reader.SetCurrentMediaType(stream, None, &wanted(&MFMediaType_Audio, &MFAudioFormat_Float)?)?;
            }
            let given = reader.GetCurrentMediaType(stream)?;
            (given.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?, given.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)? as usize)
        };
        Ok(Self { reader, stream, rate, channels: channels.max(1), ready: Vec::new(), used: 0, placed: 0, ended: false })
    }

    /// Fills `out` with what comes next, and with silence after the end.
    pub fn take(&mut self, out: &mut [[f32; 2]]) -> Result<()> {
        while self.ready.len() - self.used < out.len() && !self.ended {
            self.ready.drain(..self.used);
            self.used = 0;
            self.decode()?;
        }
        let n = out.len().min(self.ready.len() - self.used);
        out[..n].copy_from_slice(&self.ready[self.used..self.used + n]);
        out[n..].fill([0.0; 2]);
        self.used += n;
        Ok(())
    }

    pub fn ended(&self) -> bool {
        self.ended && self.used == self.ready.len()
    }

    fn decode(&mut self) -> Result<()> {
        let (time, sample) = match read(&self.reader, self.stream)? {
            Read::End => {
                self.ended = true;
                return Ok(());
            }
            Read::Nothing => return Ok(()),
            Read::Sample(time, sample) => (time, sample),
        };
        // SAFETY: the locked bytes are read before `Unlock`; the format asked for is floats.
        let sound = unsafe {
            let buffer = sample.ConvertToContiguousBuffer()?;
            let (mut from, mut size) = (std::ptr::null_mut(), 0);
            buffer.Lock(&mut from, None, Some(&mut size))?;
            let floats = std::slice::from_raw_parts(from.cast::<f32>(), size as usize / 4);
            let sound: Vec<[f32; 2]> = floats.chunks_exact(self.channels).map(|s| [s[0], s[1.min(self.channels - 1)]]).collect();
            buffer.Unlock()?;
            sound
        };
        // Keep to the file's own times: fill a hole with silence, drop what comes before zero.
        let at = (time * RATE as f64).round() as i64 - self.placed as i64;
        if at > RATE as i64 / 50 {
            self.ready.resize(self.ready.len() + at as usize, [0.0; 2]);
            self.placed += at as u64;
        }
        let early = if time < 0.0 { ((-time) * f64::from(self.rate)).round() as usize } else { 0 };
        let sound = &sound[early.min(sound.len())..];
        let before = self.ready.len();
        if self.rate as usize == RATE {
            self.ready.extend_from_slice(sound);
        } else {
            let step = f64::from(self.rate) / RATE as f64;
            let n = (sound.len() as f64 / step) as usize;
            self.ready.extend((0..n).map(|i| {
                let p = i as f64 * step;
                let (a, w) = (p as usize, p.fract() as f32);
                let b = (a + 1).min(sound.len() - 1);
                [sound[a][0] * (1.0 - w) + sound[b][0] * w, sound[a][1] * (1.0 - w) + sound[b][1] * w]
            }));
        }
        self.placed += (self.ready.len() - before) as u64;
        Ok(())
    }
}

/// The loudest sample in each of `count` equal parts of a sound track, from 0 to 1.
pub fn peaks(path: &Path, track: usize, seconds: f64, count: usize) -> Result<Vec<f32>> {
    let _com = crate::audio::Com::join();
    let mut sound = Sound::open(path, track)?;
    let mut out = vec![0f32; count];
    let mut buffer = vec![[0.0; 2]; ((seconds * RATE as f64) as usize / count.max(1)).max(1)];
    for peak in &mut out {
        if sound.ended() {
            break;
        }
        sound.take(&mut buffer)?;
        *peak = buffer.iter().flatten().fold(0f32, |m, s| m.max(s.abs())).min(1.0);
    }
    Ok(out)
}

