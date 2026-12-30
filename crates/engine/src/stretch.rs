//! Plays sound faster without raising its pitch.

const GRAIN: usize = 1536;
const HOP: usize = GRAIN / 2;
const SEARCH: usize = 384;

/// Joins short grains of the sound where their waves fit best (WSOLA).
pub struct Stretch {
    speed: f64,
    input: Vec<[f32; 2]>,
    /// Where the next grain should start in `input`.
    at: f64,
    /// What would have followed the last grain.
    tail: Vec<[f32; 2]>,
}

impl Stretch {
    pub fn new(speed: f64) -> Self {
        Self { speed, input: Vec::new(), at: 0.0, tail: Vec::new() }
    }

    pub fn push(&mut self, sound: &[[f32; 2]], out: &mut Vec<[f32; 2]>) {
        if self.speed == 1.0 {
            out.extend_from_slice(sound);
            return;
        }
        self.input.extend_from_slice(sound);
        while self.at as usize + SEARCH + GRAIN <= self.input.len() {
            let ideal = self.at as usize;
            let start = if self.tail.is_empty() { ideal } else { self.best(ideal) };
            let grain = &self.input[start..start + GRAIN];
            if self.tail.is_empty() {
                out.extend_from_slice(&grain[..HOP]);
            } else {
                out.extend(self.tail.iter().zip(grain).enumerate().map(|(i, (a, b))| {
                    let w = i as f32 / HOP as f32;
                    [a[0] * (1.0 - w) + b[0] * w, a[1] * (1.0 - w) + b[1] * w]
                }));
            }
            self.tail = grain[HOP..].to_vec();
            self.at += HOP as f64 * self.speed;
            let used = (self.at as usize).saturating_sub(SEARCH).min(self.input.len());
            self.input.drain(..used);
            self.at -= used as f64;
        }
    }

    fn best(&self, ideal: usize) -> usize {
        let mono = |s: &[f32; 2]| s[0] + s[1];
        let tail: Vec<f32> = self.tail.iter().step_by(4).map(mono).collect();
        let score = |start: usize| {
            let (mut dot, mut energy) = (0.0, 1e-6);
            for (a, b) in tail.iter().zip(self.input[start..start + HOP].iter().step_by(4)) {
                let b = mono(b);
                dot += a * b;
                energy += b * b;
            }
            dot / energy.sqrt()
        };
        let range = ideal.saturating_sub(SEARCH)..ideal + SEARCH;
        let rough = range.clone().step_by(8).max_by(|a, b| score(*a).total_cmp(&score(*b))).unwrap_or(ideal);
        (rough.saturating_sub(7).max(range.start)..rough + 8).max_by(|a, b| score(*a).total_cmp(&score(*b))).unwrap_or(ideal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(n: usize) -> Vec<[f32; 2]> {
        (0..n).map(|i| [(i as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin(); 2]).collect()
    }

    fn crossings(s: &[[f32; 2]]) -> usize {
        s.windows(2).filter(|w| w[0][0] <= 0.0 && w[1][0] > 0.0).count()
    }

    #[test]
    fn faster_is_shorter_at_the_same_pitch() {
        for speed in [1.5, 2.0, 4.0] {
            let mut out = Vec::new();
            let mut stretch = Stretch::new(speed);
            tone(48_000 * 4).chunks(1000).for_each(|c| stretch.push(c, &mut out));
            let expected = 48_000.0 * 4.0 / speed;
            assert!((out.len() as f64 - expected).abs() < 3000.0, "{} at {speed}", out.len());
            let pitch = crossings(&out) as f64 / (out.len() as f64 / 48_000.0);
            assert!((pitch - 440.0).abs() < 9.0, "{pitch} Hz at {speed}");
        }
    }
}
