//! What the user changed in a video. The original file never changes.

#[derive(Clone, Debug, PartialEq)]
pub struct Edit {
    /// Parts to leave out, in seconds of the original, in order and apart from each other.
    pub cuts: Vec<(f64, f64)>,
    pub speed: f64,
    pub voice: bool,
    pub sound: bool,
}

impl Default for Edit {
    fn default() -> Self {
        Self { cuts: Vec::new(), speed: 1.0, voice: true, sound: true }
    }
}

/// Cuts closer than this grow together, and shorter leftovers are not worth keeping.
const NEAR: f64 = 0.05;

impl Edit {
    pub fn cut(&mut self, from: f64, to: f64) {
        if to - from < NEAR {
            return;
        }
        self.cuts.push((from, to));
        self.cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut merged: Vec<(f64, f64)> = Vec::new();
        for c in self.cuts.drain(..) {
            match merged.last_mut() {
                Some(last) if c.0 <= last.1 + NEAR => last.1 = last.1.max(c.1),
                _ => merged.push(c),
            }
        }
        self.cuts = merged;
    }

    /// Cuts everything of a video that is `length` long but this part.
    pub fn keep_only(&mut self, from: f64, to: f64, length: f64) {
        self.cut(0.0, from);
        self.cut(to, length);
    }

    /// The parts that stay.
    pub fn kept(&self, length: f64) -> Vec<(f64, f64)> {
        let mut out = Vec::new();
        let mut at = 0.0;
        for &(from, to) in &self.cuts {
            if from.min(length) - at > NEAR {
                out.push((at, from.min(length)));
            }
            at = to;
        }
        if length - at > NEAR {
            out.push((at, length));
        }
        out
    }

    /// How long the result is.
    pub fn length(&self, length: f64) -> f64 {
        self.kept(length).iter().map(|(a, b)| b - a).sum::<f64>() / self.speed
    }

    /// Where a moment of the original lands in the result, or `None` when it is cut out.
    pub fn place(&self, t: f64) -> Option<f64> {
        let mut gone = 0.0;
        for &(from, to) in &self.cuts {
            if t < from {
                break;
            }
            if t < to {
                return None;
            }
            gone += to - from;
        }
        Some((t - gone) / self.speed)
    }

    /// The moment of the original that lands at `t` of the result: `place` the other way round.
    pub fn origin(&self, t: f64) -> f64 {
        let mut at = t * self.speed;
        for &(from, to) in &self.cuts {
            if at < from {
                break;
            }
            at += to - from;
        }
        at
    }

    /// The end of the cut that `t` is in: where playback goes on.
    pub fn skip(&self, t: f64) -> Option<f64> {
        self.cuts.iter().find(|c| t >= c.0 && t < c.1).map(|c| c.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cuts_that_touch_become_one() {
        let mut e = Edit::default();
        e.cut(5.0, 8.0);
        e.cut(1.0, 2.0);
        e.cut(7.0, 9.0);
        assert_eq!(e.cuts, [(1.0, 2.0), (5.0, 9.0)]);
        assert_eq!(e.kept(10.0), [(0.0, 1.0), (2.0, 5.0), (9.0, 10.0)]);
        assert_eq!(e.length(10.0), 5.0);
    }

    #[test]
    fn a_moment_lands_after_what_was_cut_before_it() {
        let mut e = Edit { speed: 2.0, ..Edit::default() };
        e.cut(2.0, 4.0);
        assert_eq!(e.place(1.0), Some(0.5));
        assert_eq!(e.place(3.0), None);
        assert_eq!(e.place(6.0), Some(2.0));
        assert_eq!([e.origin(0.5), e.origin(1.0), e.origin(2.0)], [1.0, 4.0, 6.0]);
        assert_eq!(e.skip(2.0), Some(4.0));
        assert_eq!(e.skip(4.0), None);
    }

    #[test]
    fn keeping_one_part_cuts_both_sides() {
        let mut e = Edit::default();
        e.keep_only(3.0, 5.0, 10.0);
        assert_eq!(e.kept(10.0), [(3.0, 5.0)]);
        let mut whole = Edit::default();
        whole.keep_only(0.0, 10.0, 10.0);
        assert_eq!(whole, Edit::default());
    }
}
