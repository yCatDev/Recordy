//! A small MP4 writer and reader for H.264 video and AAC sound.
//!
//! A recording is written in fragments, so a crash or a power cut leaves a file that still plays
//! up to the last fragment. [`Recording::finish`] then turns it into an ordinary MP4: it hides
//! the fragment headers inside one `mdat` and appends a full index.
//!
//! A web copy is written by [`write_web`] with its index first, so a chat can start playing it
//! before the download ends.

use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

/// Names of the sound tracks in a recording. The first one is what ordinary players play.
pub const MIX: &str = "Mix";
pub const VOICE: &str = "Voice";
pub const SOUND: &str = "Computer sound";

#[derive(Clone, Debug, PartialEq)]
pub enum Codec {
    H264 { width: u16, height: u16, sps: Vec<u8>, pps: Vec<u8> },
    /// AAC-LC, 48 kHz, stereo. `delay` is the encoder's priming, in samples.
    Aac { name: &'static str, delay: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub offset: u64,
    pub size: u32,
    pub dts: i64,
    pub pts: i64,
    pub key: bool,
}

#[derive(Clone, Debug)]
pub struct Track {
    pub codec: Codec,
    /// Ticks in a second.
    pub timescale: u32,
    pub samples: Vec<Sample>,
    /// Where the track ends, in ticks from its first picture or sound.
    pub end: i64,
    pub enabled: bool,
}

impl Track {
    pub fn new(codec: Codec, timescale: u32) -> Self {
        Self { codec, timescale, samples: Vec::new(), end: 0, enabled: true }
    }

    fn is_video(&self) -> bool {
        matches!(self.codec, Codec::H264 { .. })
    }

    /// The part of the media timeline before the first picture or sound that counts.
    fn lead(&self) -> i64 {
        match self.codec {
            Codec::Aac { delay, .. } => i64::from(delay),
            Codec::H264 { .. } => match self.samples.first() {
                Some(first) => self.samples.iter().take(16).map(|s| s.pts).min().unwrap_or(first.pts) - first.dts,
                None => 0,
            },
        }
    }

    fn durations(&self) -> Vec<u32> {
        let n = self.samples.len();
        (0..n)
            .map(|i| {
                let next = if i + 1 < n {
                    self.samples[i + 1].dts
                } else {
                    let tail = if self.is_video() {
                        self.samples[0].dts + self.lead() + self.end
                    } else {
                        self.samples[i].dts + 1024
                    };
                    tail.max(self.samples[i].dts + 1)
                };
                (next - self.samples[i].dts).max(0) as u32
            })
            .collect()
    }
}

// --- boxes ---------------------------------------------------------------------------------

struct Boxes(Vec<u8>);

impl Boxes {
    fn new() -> Self {
        Self(Vec::new())
    }
    fn u8(&mut self, v: u8) -> &mut Self {
        self.0.push(v);
        self
    }
    fn u16(&mut self, v: u16) -> &mut Self {
        self.0.extend(v.to_be_bytes());
        self
    }
    fn u32(&mut self, v: u32) -> &mut Self {
        self.0.extend(v.to_be_bytes());
        self
    }
    fn u64(&mut self, v: u64) -> &mut Self {
        self.0.extend(v.to_be_bytes());
        self
    }
    fn raw(&mut self, v: &[u8]) -> &mut Self {
        self.0.extend_from_slice(v);
        self
    }
    fn zeros(&mut self, n: usize) -> &mut Self {
        self.0.resize(self.0.len() + n, 0);
        self
    }
    fn put(&mut self, kind: &[u8; 4], f: impl FnOnce(&mut Self)) -> &mut Self {
        let at = self.0.len();
        self.u32(0).raw(kind);
        f(self);
        let size = (self.0.len() - at) as u32;
        self.0[at..at + 4].copy_from_slice(&size.to_be_bytes());
        self
    }
    /// A box with a version and flags.
    fn full(&mut self, kind: &[u8; 4], version: u8, flags: u32, f: impl FnOnce(&mut Self)) -> &mut Self {
        self.put(kind, |b| {
            b.u32(u32::from(version) << 24 | flags);
            f(b);
        })
    }
    fn matrix(&mut self) -> &mut Self {
        for v in [0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x4000_0000] {
            self.u32(v);
        }
        self
    }
}

const MOVIE_SCALE: u64 = 1000;

fn ftyp() -> Vec<u8> {
    let mut b = Boxes::new();
    b.put(b"ftyp", |b| {
        b.raw(b"isom").u32(0x200).raw(b"isomiso2avc1mp41");
    });
    b.0
}

fn descriptor(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![tag, 0x80, 0x80, 0x80, body.len() as u8];
    out.extend_from_slice(body);
    out
}

fn sample_entry(b: &mut Boxes, codec: &Codec) {
    match codec {
        Codec::H264 { width, height, sps, pps } => {
            b.put(b"avc1", |b| {
                b.zeros(6).u16(1).zeros(16).u16(*width).u16(*height);
                b.u32(0x48_0000).u32(0x48_0000).u32(0).u16(1).zeros(32).u16(24).u16(0xffff);
                b.put(b"avcC", |b| {
                    b.u8(1).u8(sps[1]).u8(sps[2]).u8(sps[3]).u8(0xff).u8(0xe1);
                    b.u16(sps.len() as u16).raw(sps).u8(1).u16(pps.len() as u16).raw(pps);
                    if matches!(sps[1], 100 | 110 | 122 | 144) {
                        b.u8(0xfd).u8(0xf8).u8(0xf8).u8(0);
                    }
                });
            });
        }
        Codec::Aac { .. } => {
            b.put(b"mp4a", |b| {
                b.zeros(6).u16(1).zeros(8).u16(2).u16(16).zeros(4).u32(48_000 << 16);
                b.full(b"esds", 0, 0, |b| {
                    // AAC-LC, 48 kHz, two channels.
                    let specific = descriptor(5, &[0x11, 0x90]);
                    let mut config = vec![0x40, 0x15, 0, 0, 0];
                    config.extend(192_000u32.to_be_bytes());
                    config.extend(160_000u32.to_be_bytes());
                    config.extend(specific);
                    let mut es = vec![0, 0, 0];
                    es.extend(descriptor(4, &config));
                    es.extend(descriptor(6, &[2]));
                    b.raw(&descriptor(3, &es));
                });
            });
        }
    }
}

fn runs(values: impl Iterator<Item = u32>) -> Vec<(u32, u32)> {
    let mut out: Vec<(u32, u32)> = Vec::new();
    for v in values {
        match out.last_mut() {
            Some((n, last)) if *last == v => *n += 1,
            _ => out.push((1, v)),
        }
    }
    out
}

fn stbl(b: &mut Boxes, t: &Track, indexed: bool) {
    let samples: &[Sample] = if indexed { &t.samples } else { &[] };
    b.put(b"stbl", |b| {
        b.full(b"stsd", 0, 0, |b| {
            b.u32(1);
            sample_entry(b, &t.codec);
        });
        let times = if indexed && !samples.is_empty() { runs(t.durations().into_iter()) } else { Vec::new() };
        b.full(b"stts", 0, 0, |b| {
            b.u32(times.len() as u32);
            for (n, d) in times {
                b.u32(n).u32(d);
            }
        });
        if t.is_video() {
            if samples.iter().any(|s| s.pts != s.dts) {
                let shifts = runs(samples.iter().map(|s| (s.pts - s.dts) as u32));
                b.full(b"ctts", 0, 0, |b| {
                    b.u32(shifts.len() as u32);
                    for (n, d) in shifts {
                        b.u32(n).u32(d);
                    }
                });
            }
            if indexed {
                let keys: Vec<u32> = samples.iter().enumerate().filter(|(_, s)| s.key).map(|(i, _)| i as u32 + 1).collect();
                b.full(b"stss", 0, 0, |b| {
                    b.u32(keys.len() as u32);
                    keys.iter().for_each(|k| {
                        b.u32(*k);
                    });
                });
            }
        }
        // A chunk is a run of samples that lie next to each other in the file.
        let mut chunks: Vec<(u64, u32)> = Vec::new();
        let mut next = u64::MAX;
        for s in samples {
            match chunks.last_mut() {
                Some((_, n)) if s.offset == next => *n += 1,
                _ => chunks.push((s.offset, 1)),
            }
            next = s.offset + u64::from(s.size);
        }
        let mut table: Vec<(u32, u32)> = Vec::new();
        for (i, (_, n)) in chunks.iter().enumerate() {
            if table.last().is_none_or(|(_, last)| last != n) {
                table.push((i as u32 + 1, *n));
            }
        }
        b.full(b"stsc", 0, 0, |b| {
            b.u32(table.len() as u32);
            for (first, n) in table {
                b.u32(first).u32(n).u32(1);
            }
        });
        b.full(b"stsz", 0, 0, |b| {
            b.u32(0).u32(samples.len() as u32);
            samples.iter().for_each(|s| {
                b.u32(s.size);
            });
        });
        b.full(b"co64", 0, 0, |b| {
            b.u32(chunks.len() as u32);
            chunks.iter().for_each(|(at, _)| {
                b.u64(*at);
            });
        });
    });
}

fn moov(tracks: &[Track], indexed: bool) -> Vec<u8> {
    let length = |t: &Track| if indexed { t.end.max(0) as u64 * MOVIE_SCALE / u64::from(t.timescale) } else { 0 };
    let longest = tracks.iter().map(length).max().unwrap_or(0);
    let mut b = Boxes::new();
    b.put(b"moov", |b| {
        b.full(b"mvhd", 1, 0, |b| {
            b.u64(0).u64(0).u32(MOVIE_SCALE as u32).u64(longest).u32(0x10000).u16(0x100).zeros(10).matrix().zeros(24);
            b.u32(tracks.len() as u32 + 1);
        });
        for (i, t) in tracks.iter().enumerate() {
            let (w, h) = match t.codec {
                Codec::H264 { width, height, .. } => (width, height),
                Codec::Aac { .. } => (0, 0),
            };
            b.put(b"trak", |b| {
                b.full(b"tkhd", 1, if t.enabled { 7 } else { 6 }, |b| {
                    b.u64(0).u64(0).u32(i as u32 + 1).u32(0).u64(length(t)).zeros(8).u16(0);
                    b.u16(u16::from(!t.is_video())).u16(if t.is_video() { 0 } else { 0x100 }).u16(0).matrix();
                    b.u32(u32::from(w) << 16).u32(u32::from(h) << 16);
                });
                let lead = if indexed { t.lead() } else if let Codec::Aac { delay, .. } = t.codec { i64::from(delay) } else { 0 };
                if lead > 0 {
                    b.put(b"edts", |b| {
                        b.full(b"elst", 1, 0, |b| {
                            b.u32(1).u64(length(t)).u64(lead as u64).u32(0x10000);
                        });
                    });
                }
                b.put(b"mdia", |b| {
                    let span = if indexed { t.durations().iter().map(|d| u64::from(*d)).sum() } else { 0 };
                    b.full(b"mdhd", 1, 0, |b| {
                        b.u64(0).u64(0).u32(t.timescale).u64(span).u16(0x55c4).u16(0);
                    });
                    let (kind, name) = match t.codec {
                        Codec::H264 { .. } => (b"vide", "Video"),
                        Codec::Aac { name, .. } => (b"soun", name),
                    };
                    b.full(b"hdlr", 0, 0, |b| {
                        b.u32(0).raw(kind).zeros(12).raw(name.as_bytes()).u8(0);
                    });
                    b.put(b"minf", |b| {
                        if t.is_video() {
                            b.full(b"vmhd", 0, 1, |b| {
                                b.zeros(8);
                            });
                        } else {
                            b.full(b"smhd", 0, 0, |b| {
                                b.zeros(4);
                            });
                        }
                        b.put(b"dinf", |b| {
                            b.full(b"dref", 0, 0, |b| {
                                b.u32(1).full(b"url ", 0, 1, |_| {});
                            });
                        });
                        stbl(b, t, indexed);
                    });
                });
            });
        }
        if !indexed {
            b.put(b"mvex", |b| {
                for i in 0..tracks.len() {
                    b.full(b"trex", 0, 0, |b| {
                        b.u32(i as u32 + 1).u32(1).u32(0).u32(0).u32(0);
                    });
                }
            });
        }
    });
    b.0
}

// --- a recording ---------------------------------------------------------------------------

struct Pending {
    data: Vec<u8>,
    dts: i64,
    pts: i64,
    key: bool,
}

/// Writes a recording that is safe to lose power on.
pub struct Recording {
    file: BufWriter<File>,
    at: u64,
    hole: u64,
    tracks: Vec<Track>,
    pending: Vec<Vec<Pending>>,
    sequence: u32,
}

impl Recording {
    pub fn create(path: &Path, tracks: Vec<Track>) -> io::Result<Self> {
        let mut file = BufWriter::with_capacity(1 << 20, File::create_new(path)?);
        let head = ftyp();
        file.write_all(&head)?;
        let hole = head.len() as u64;
        // Room for the header of the `mdat` that `finish` wraps around everything below.
        let mut b = Boxes::new();
        b.put(b"free", |b| {
            b.zeros(8);
        });
        b.raw(&moov(&tracks, false));
        file.write_all(&b.0)?;
        file.flush()?;
        let pending = tracks.iter().map(|_| Vec::new()).collect();
        Ok(Self { file, at: hole + b.0.len() as u64, hole, tracks, pending, sequence: 0 })
    }

    pub fn push(&mut self, track: usize, data: Vec<u8>, dts: i64, pts: i64, key: bool) {
        self.pending[track].push(Pending { data, dts, pts, key });
    }

    /// Writes what was pushed since the last call as one fragment.
    pub fn flush(&mut self) -> io::Result<()> {
        if self.pending.iter().all(Vec::is_empty) {
            return Ok(());
        }
        self.sequence += 1;
        // Sizes do not depend on the offsets, so the first pass tells where the data starts.
        let header = self.moof(0).len();
        let header = self.moof(header as u32 + 8);
        self.file.write_all(&header)?;
        let size: usize = self.pending.iter().flatten().map(|p| p.data.len()).sum();
        self.file.write_all(&(size as u32 + 8).to_be_bytes())?;
        self.file.write_all(b"mdat")?;
        self.at += header.len() as u64 + 8;
        for (track, pending) in self.tracks.iter_mut().zip(&mut self.pending) {
            for p in pending.drain(..) {
                self.file.write_all(&p.data)?;
                track.samples.push(Sample { offset: self.at, size: p.data.len() as u32, dts: p.dts, pts: p.pts, key: p.key });
                self.at += p.data.len() as u64;
            }
        }
        self.file.flush()
    }

    fn moof(&self, data_at: u32) -> Vec<u8> {
        let mut offset = data_at;
        let mut b = Boxes::new();
        b.put(b"moof", |b| {
            b.full(b"mfhd", 0, 0, |b| {
                b.u32(self.sequence);
            });
            for (i, pending) in self.pending.iter().enumerate().filter(|(_, p)| !p.is_empty()) {
                let first = self.tracks[i].samples.first().map_or(pending[0].dts, |s| s.dts);
                let usual = if self.tracks[i].is_video() { 1 } else { 1024 };
                b.put(b"traf", |b| {
                    b.full(b"tfhd", 0, 0x2_0000, |b| {
                        b.u32(i as u32 + 1);
                    });
                    b.full(b"tfdt", 1, 0, |b| {
                        b.u64((pending[0].dts - first) as u64);
                    });
                    b.full(b"trun", 0, 0xf01, |b| {
                        b.u32(pending.len() as u32).u32(offset);
                        for (j, p) in pending.iter().enumerate() {
                            let next = pending.get(j + 1).map_or(p.dts + usual, |n| n.dts);
                            b.u32((next - p.dts) as u32).u32(p.data.len() as u32);
                            b.u32(if p.key { 0x200_0000 } else { 0x101_0000 }).u32((p.pts - p.dts) as u32);
                        }
                    });
                });
                offset += pending.iter().map(|p| p.data.len() as u32).sum::<u32>();
            }
        });
        b.0
    }

    /// Ends the file as an ordinary MP4. `ends` is each track's length in its own ticks, or
    /// `None` for a track to leave out.
    pub fn finish(mut self, ends: &[Option<i64>]) -> io::Result<()> {
        self.flush()?;
        let mut tracks = Vec::new();
        for (mut t, end) in self.tracks.into_iter().zip(ends) {
            let Some(end) = *end else { continue };
            if t.samples.is_empty() {
                continue;
            }
            t.end = end;
            tracks.push(t);
        }
        self.file.write_all(&moov(&tracks, true))?;
        self.file.flush()?;
        let mut file = self.file.into_inner().map_err(|e| e.into_error())?;
        // The index is on the disk before the old one is hidden.
        file.sync_data()?;
        file.seek(SeekFrom::Start(self.hole))?;
        let mut head = Boxes::new();
        head.u32(1).raw(b"mdat").u64(self.at - self.hole);
        file.write_all(&head.0)?;
        file.sync_data()
    }
}

// --- a web copy ----------------------------------------------------------------------------

/// Writes a finished MP4 with its index first. With each track comes its data: the samples one
/// after another. Their offsets are set here.
pub fn write_web(path: &Path, tracks: Vec<(Track, Box<dyn Read>)>) -> io::Result<()> {
    let (mut tracks, mut data): (Vec<_>, Vec<_>) = tracks.into_iter().unzip();
    // Half a second of each track in turn, so that a player need not jump through the file.
    let mut plan = Vec::new();
    let mut next = vec![0; tracks.len()];
    let mut at = 0;
    for half in 1.. {
        for (i, t) in tracks.iter_mut().enumerate() {
            let until = half * i64::from(t.timescale) / 2;
            let from = at;
            while let Some(s) = t.samples.get_mut(next[i]).filter(|s| s.dts < until) {
                s.offset = at;
                at += u64::from(s.size);
                next[i] += 1;
            }
            plan.push((i, at - from));
        }
        if tracks.iter().zip(&next).all(|(t, n)| *n == t.samples.len()) {
            break;
        }
    }
    let head = ftyp();
    let start = (head.len() + moov(&tracks, true).len() + 16) as u64;
    for t in &mut tracks {
        t.samples.iter_mut().for_each(|s| s.offset += start);
    }
    let mut out = BufWriter::with_capacity(1 << 20, File::create(path)?);
    out.write_all(&head)?;
    out.write_all(&moov(&tracks, true))?;
    let mut b = Boxes::new();
    b.u32(1).raw(b"mdat").u64(at + 16);
    out.write_all(&b.0)?;
    for (i, size) in plan {
        if io::copy(&mut data[i].by_ref().take(size), &mut out)? != size {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
    }
    out.flush()
}

// --- H.264 ---------------------------------------------------------------------------------

/// Splits an Annex B stream into its units.
pub fn units(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    starts
        .iter()
        .enumerate()
        .map(|(n, &from)| {
            let mut to = starts.get(n + 1).map_or(data.len(), |next| next - 3);
            while to > from && data[to - 1] == 0 {
                to -= 1;
            }
            &data[from..to]
        })
        .filter(|u| !u.is_empty())
        .collect()
}

/// An Annex B picture in the form MP4 stores: sizes instead of start codes, no parameter sets.
pub fn to_avcc(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 16);
    for unit in units(data).into_iter().filter(|u| !matches!(u[0] & 31, 7..=9)) {
        out.extend((unit.len() as u32).to_be_bytes());
        out.extend_from_slice(unit);
    }
    out
}

/// The sequence and picture parameter sets in an Annex B stream.
pub fn parameter_sets(data: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let all = units(data);
    let find = |kind| all.iter().find(|u| u[0] & 31 == kind).map(|u| u.to_vec());
    Some((find(7)?, find(8)?))
}

// --- reading -------------------------------------------------------------------------------

/// What a list of videos needs to know about a file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Info {
    pub seconds: f64,
    pub width: u32,
    pub height: u32,
    /// The names of the sound tracks, in file order.
    pub sounds: Vec<String>,
}

impl Info {
    /// Which sound track holds the voice alone, and which the computer's sound alone. A file
    /// that Recordy did not make has one mixed track, which counts as the computer's sound.
    pub fn lanes(&self) -> (Option<usize>, Option<usize>) {
        let find = |name: &str| self.sounds.iter().position(|s| s == name);
        let (voice, sound) = (find(VOICE), find(SOUND));
        if voice.is_none() && sound.is_none() && !self.sounds.is_empty() {
            return (None, Some(0));
        }
        (voice, sound)
    }
}

/// Reads the index of an MP4. `None` when the file is not an MP4 with a picture.
pub fn probe(path: &Path) -> Option<Info> {
    let mut file = BufReader::new(File::open(path).ok()?);
    let end = file.seek(SeekFrom::End(0)).ok()?;
    let mut at = 0u64;
    let (mut found, mut fragment) = (None, None);
    while at + 8 <= end {
        file.seek(SeekFrom::Start(at)).ok()?;
        let mut head = [0u8; 16];
        let n = (end - at).min(16) as usize;
        file.read_exact(&mut head[..n]).ok()?;
        let (size, skip) = match u32::from_be_bytes(head[..4].try_into().ok()?) {
            0 => (end - at, 8),
            1 => (u64::from_be_bytes(head[8..].try_into().ok()?), 16),
            s => (u64::from(s), 8),
        };
        if size < skip {
            break;
        }
        let kind = &head[4..8];
        if (kind == b"moov" || kind == b"moof") && size < 256 << 20 && at + size <= end {
            file.seek(SeekFrom::Start(at + skip)).ok()?;
            let mut body = vec![0; (size - skip) as usize];
            file.read_exact(&mut body).ok()?;
            *if kind == b"moov" { &mut found } else { &mut fragment } = Some(body);
        }
        at += size;
    }
    let body = found?;
    let mut info = Info::default();
    let mut scale = 0;
    for (kind, b) in children(&body) {
        match &kind {
            b"mvhd" => {
                let wide = *b.first()? == 1;
                let scale = be32(b, if wide { 20 } else { 12 })?;
                let length = if wide { u64::from(be32(b, 24)?) << 32 | u64::from(be32(b, 28)?) } else { u64::from(be32(b, 16)?) };
                info.seconds = length as f64 / f64::from(scale.max(1));
            }
            b"trak" => {
                let (mut size, mut handler, mut name) = ((0, 0), [0; 4], String::new());
                for (kind, b) in children(b) {
                    match &kind {
                        b"tkhd" if b.len() >= 8 => size = (be32(b, b.len() - 8)? >> 16, be32(b, b.len() - 4)? >> 16),
                        b"mdia" => {
                            for (kind, b) in children(b) {
                                if &kind == b"hdlr" && b.len() >= 24 {
                                    handler = b[8..12].try_into().ok()?;
                                    name = String::from_utf8_lossy(&b[24..]).trim_matches('\0').to_string();
                                } else if &kind == b"mdhd" && scale == 0 {
                                    // The picture comes first in a recording of ours.
                                    scale = be32(b, if *b.first()? == 1 { 20 } else { 12 })?;
                                }
                            }
                        }
                        _ => {}
                    }
                }
                match &handler {
                    b"vide" => (info.width, info.height) = size,
                    b"soun" => info.sounds.push(name),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    if info.seconds == 0.0
        && let Some(end) = fragment.as_deref().and_then(fragment_end)
    {
        // A recording that was cut off by a crash: its last fragment tells how long it is.
        info.seconds = end as f64 / f64::from(scale.max(1));
    }
    (info.width > 0).then_some(info)
}

/// Where the first track of a fragment ends, in its own ticks.
fn fragment_end(moof: &[u8]) -> Option<u64> {
    let (_, track) = children(moof).find(|(kind, _)| kind == b"traf")?;
    let mut end = 0;
    for (kind, b) in children(track) {
        match &kind {
            b"tfdt" => end += u64::from(be32(b, 4)?) << 32 | u64::from(be32(b, 8)?),
            // Our own `trun`: a count, an offset, then four numbers for each sample.
            b"trun" => end += b.get(12..)?.chunks_exact(16).filter_map(|s| be32(s, 0)).map(u64::from).sum::<u64>(),
            _ => {}
        }
    }
    Some(end)
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn children(mut b: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    std::iter::from_fn(move || {
        let size = be32(b, 0)? as usize;
        let kind = b.get(4..8)?.try_into().ok()?;
        let body = b.get(8..size)?;
        b = &b[size..];
        Some((kind, body))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPS: [u8; 8] = [0x67, 100, 0, 40, 0xac, 1, 2, 3];
    const PPS: [u8; 4] = [0x68, 0xee, 0x3c, 0x80];

    fn video() -> Track {
        Track::new(Codec::H264 { width: 640, height: 360, sps: SPS.to_vec(), pps: PPS.to_vec() }, 60)
    }

    fn sound(name: &'static str) -> Track {
        Track::new(Codec::Aac { name, delay: 1024 }, 48_000)
    }

    fn temp(name: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("recordy-test-{}-{name}", std::process::id()));
        std::fs::remove_file(&path).ok();
        path
    }

    #[test]
    fn splits_units_and_drops_parameter_sets() {
        let stream = [&[0, 0, 0, 1][..], &SPS, &[0, 0, 1], &PPS, &[0, 0, 0, 1, 0x65, 9, 8, 7]].concat();
        assert_eq!(parameter_sets(&stream), Some((SPS.to_vec(), PPS.to_vec())));
        assert_eq!(to_avcc(&stream), [0, 0, 0, 4, 0x65, 9, 8, 7]);
    }

    #[test]
    fn a_recording_is_readable_before_and_after_it_ends() {
        let path = temp("recording.mp4");
        let mut rec = Recording::create(&path, vec![video(), sound(MIX), sound(VOICE), sound(SOUND)]).unwrap();
        for i in 0..120 {
            rec.push(0, vec![i as u8; 100], i, i, i % 60 == 0);
            rec.push(1, vec![1; 20], i * 1024, i * 1024, true);
            rec.push(2, vec![2; 20], i * 1024, i * 1024, true);
            rec.push(3, vec![3; 20], i * 1024, i * 1024, true);
            if i % 50 == 49 {
                rec.flush().unwrap();
            }
        }
        let early = probe(&path).unwrap();
        assert_eq!((early.width, early.height, early.sounds.len()), (640, 360, 3));
        // Two fragments of 50 pictures are on the disk, and nobody closed the file.
        assert_eq!(early.seconds, 100.0 / 60.0);

        rec.finish(&[Some(120), Some(96_000), None, Some(96_000)]).unwrap();
        let info = probe(&path).unwrap();
        assert_eq!(info.seconds, 2.0);
        assert_eq!(info.sounds, [MIX, SOUND]);
        assert_eq!(info.lanes(), (None, Some(1)));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_web_copy_has_its_index_first_and_its_tracks_side_by_side() {
        let path = temp("web.mp4");
        // Two seconds of each: 120 pictures, and 94 pieces of sound.
        let samples = |n: i64, step: i64, size| (0..n).map(|i| Sample { offset: 0, size, dts: i * step, pts: i * step, key: i == 0 }).collect();
        let (mut picture, mut voice) = (video(), sound(MIX));
        (picture.samples, picture.end) = (samples(120, 1, 100), 120);
        (voice.samples, voice.end) = (samples(94, 1024, 20), 96_000);
        let data = |of: u8, size: usize| Box::new(io::Cursor::new(vec![of; size])) as Box<dyn Read>;
        write_web(&path, vec![(picture, data(7, 12_000)), (voice, data(8, 94 * 20))]).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let find = |kind: &[u8]| bytes.windows(4).position(|w| w == kind).unwrap();
        assert!(find(b"moov") < find(b"mdat"));
        // The first chunks of the picture: half a second each, with the sound between them.
        let at = find(b"co64") + 12;
        let chunk = |i: usize| u64::from_be_bytes(bytes[at + 8 * i..at + 8 * i + 8].try_into().unwrap()) as usize;
        assert_eq!(bytes[chunk(0)..chunk(0) + 3000], [7; 3000]);
        assert_eq!(bytes[chunk(0) + 3000..chunk(1)], [8; 24 * 20]);
        assert_eq!(bytes[chunk(1)], 7);
        assert_eq!(probe(&path).unwrap().seconds, 2.0);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_foreign_file_with_one_track_counts_as_computer_sound() {
        let info = Info { sounds: vec!["SoundHandler".into()], ..Info::default() };
        assert_eq!(info.lanes(), (None, Some(0)));
    }
}
