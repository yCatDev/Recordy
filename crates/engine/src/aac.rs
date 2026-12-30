//! AAC through the encoder that comes with Windows.

use crate::error::Result;
use std::mem::ManuallyDrop;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};

/// Samples in one AAC frame.
pub const FRAME: usize = 1024;
/// Samples of silence the encoder puts before the sound.
pub const DELAY: u32 = 1024;

/// Starts Media Foundation for the process. It stays up until the process ends.
pub(crate) fn start_media() -> Result<()> {
    static ONCE: std::sync::OnceLock<Result<()>> = std::sync::OnceLock::new();
    ONCE.get_or_init(|| {
        // SAFETY: no requirements.
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) }.map_err(Into::into)
    })
    .clone()
}

pub struct Aac {
    encoder: IMFTransform,
    waiting: Vec<i16>,
    fed: i64,
}

impl Aac {
    /// `kbps` is 96, 128, 160 or 192: what the encoder supports.
    pub fn new(kbps: u32) -> Result<Self> {
        start_media()?;
        // SAFETY: plain COM calls on objects this function makes.
        unsafe {
            let encoder: IMFTransform = CoCreateInstance(&AACMFTEncoder, None, CLSCTX_ALL)?;
            let common = |subtype| -> Result<IMFMediaType> {
                let t = MFCreateMediaType()?;
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                t.SetGUID(&MF_MT_SUBTYPE, subtype)?;
                t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
                t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, 48_000)?;
                t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
                Ok(t)
            };
            let output = common(&MFAudioFormat_AAC)?;
            output.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, kbps * 1000 / 8)?;
            output.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)?;
            let input = common(&MFAudioFormat_PCM)?;
            input.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
            input.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 192_000)?;
            encoder.SetInputType(0, &input, 0)?;
            encoder.SetOutputType(0, &output, 0)?;
            encoder.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            encoder.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(Self { encoder, waiting: Vec::new(), fed: 0 })
        }
    }

    /// Encodes sound; `out` gets each finished frame.
    pub fn push(&mut self, sound: &[[f32; 2]], out: &mut impl FnMut(Vec<u8>)) -> Result<()> {
        self.waiting.extend(sound.iter().flatten().map(|s| (s.clamp(-1.0, 1.0) * 32767.0) as i16));
        let whole = self.waiting.len() / (FRAME * 2) * (FRAME * 2);
        for block in self.waiting[..whole].chunks_exact(FRAME * 2) {
            feed(&self.encoder, block, self.fed)?;
            self.fed += FRAME as i64;
            drain(&self.encoder, out)?;
        }
        self.waiting.drain(..whole);
        Ok(())
    }

    /// Encodes what is left, padded with silence.
    pub fn finish(mut self, out: &mut impl FnMut(Vec<u8>)) -> Result<()> {
        // One more frame of silence pushes the encoder's delay out of the last real one.
        let pad = FRAME - self.waiting.len() / 2 % FRAME + FRAME;
        self.push(&vec![[0.0; 2]; pad], out)?;
        // SAFETY: no requirements.
        unsafe {
            self.encoder.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)?;
            self.encoder.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)?;
        }
        drain(&self.encoder, out)
    }
}

fn feed(encoder: &IMFTransform, block: &[i16], at: i64) -> Result<()> {
    // SAFETY: the locked buffer holds at least `bytes` bytes, as asked for.
    unsafe {
        let bytes = size_of_val(block);
        let buffer = MFCreateMemoryBuffer(bytes as u32)?;
        let mut to = std::ptr::null_mut();
        buffer.Lock(&mut to, None, None)?;
        std::ptr::copy_nonoverlapping(block.as_ptr().cast::<u8>(), to, bytes);
        buffer.Unlock()?;
        buffer.SetCurrentLength(bytes as u32)?;
        let sample = MFCreateSample()?;
        sample.AddBuffer(&buffer)?;
        sample.SetSampleTime(at * 10_000_000 / 48_000)?;
        sample.SetSampleDuration(FRAME as i64 * 10_000_000 / 48_000)?;
        encoder.ProcessInput(0, &sample, 0)?;
    }
    Ok(())
}

fn drain(encoder: &IMFTransform, out: &mut impl FnMut(Vec<u8>)) -> Result<()> {
    loop {
        // SAFETY: the sample in `slot` is dropped once, below; the locked bytes are copied out
        // before `Unlock`.
        unsafe {
            let sample = MFCreateSample()?;
            sample.AddBuffer(&MFCreateMemoryBuffer(8192)?)?;
            let mut slot = [MFT_OUTPUT_DATA_BUFFER { pSample: ManuallyDrop::new(Some(sample.clone())), ..Default::default() }];
            let mut status = 0;
            let result = encoder.ProcessOutput(0, &mut slot, &mut status);
            ManuallyDrop::drop(&mut slot[0].pSample);
            ManuallyDrop::drop(&mut slot[0].pEvents);
            match result {
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                other => other?,
            }
            let buffer = sample.ConvertToContiguousBuffer()?;
            let (mut from, mut size) = (std::ptr::null_mut(), 0);
            buffer.Lock(&mut from, None, Some(&mut size))?;
            let frame = std::slice::from_raw_parts(from, size as usize).to_vec();
            buffer.Unlock()?;
            if !frame.is_empty() {
                out(frame);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_of_sound_gives_a_frame_for_every_1024_samples() {
        let _com = crate::audio::Com::join();
        let tone: Vec<[f32; 2]> = (0..48_000).map(|i| [(i as f32 * 0.05).sin() * 0.5; 2]).collect();
        let mut frames = 0;
        let mut count = |f: Vec<u8>| {
            assert!(f.len() < 2000);
            frames += 1;
        };
        let mut aac = Aac::new(128).unwrap();
        tone.chunks(777).for_each(|c| aac.push(c, &mut count).unwrap());
        aac.finish(&mut count).unwrap();
        assert!((48..=50).contains(&frames), "{frames}");
    }
}
