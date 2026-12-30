//! The time of a recording: it stands still while the recording is paused.

use std::sync::Mutex;
use std::time::Duration;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

/// A moment in Windows' own time, in units of 100 ns. Sound packets carry the same.
pub type Moment = i64;

pub const SECOND: i64 = 10_000_000;

pub fn now() -> Moment {
    let (mut count, mut rate) = (0, 0);
    // SAFETY: the out pointers live through the calls, which cannot fail since Windows XP.
    unsafe {
        QueryPerformanceCounter(&mut count).ok();
        QueryPerformanceFrequency(&mut rate).ok();
    }
    (i128::from(count) * i128::from(SECOND) / i128::from(rate.max(1))) as i64
}

/// A stretch without a pause: when it began, and how much was recorded before it.
#[derive(Clone, Copy, Debug)]
struct Run {
    since: Moment,
    before: i64,
}

#[derive(Debug, Default)]
struct State {
    runs: Vec<Run>,
    /// What was recorded, while paused.
    paused: Option<i64>,
}

#[derive(Debug)]
pub struct Clock(Mutex<State>);

impl Clock {
    /// A clock that waits for [`Clock::set_paused`] to start it.
    pub fn new() -> Self {
        Self(Mutex::new(State { runs: Vec::new(), paused: Some(0) }))
    }

    fn read(&self) -> (i64, bool) {
        let state = self.0.lock().unwrap();
        match (state.paused, state.runs.last()) {
            (None, Some(run)) => (run.before + now() - run.since, true),
            (at, _) => (at.unwrap_or(0), false),
        }
    }

    pub fn elapsed(&self) -> Duration {
        Duration::from_nanos(self.read().0.max(0) as u64 * 100)
    }

    /// The time, unless the recording is paused.
    pub fn running(&self) -> Option<Duration> {
        self.read().1.then(|| self.elapsed())
    }

    pub fn set_paused(&self, paused: bool) {
        let mut state = self.0.lock().unwrap();
        match (paused, state.paused, state.runs.last().copied()) {
            (true, None, Some(run)) => state.paused = Some(run.before + now() - run.since),
            (false, Some(before), _) => {
                state.runs.push(Run { since: now(), before });
                state.paused = None;
            }
            _ => {}
        }
    }

    /// When the moment `at` of the recording really was, and how long the time ran on from
    /// there without a pause.
    pub fn when(&self, at: Duration) -> (Moment, Duration) {
        let at = (at.as_nanos() / 100) as i64;
        let state = self.0.lock().unwrap();
        let i = state.runs.iter().rposition(|r| r.before <= at).unwrap_or(0);
        let Some(run) = state.runs.get(i) else { return (now(), Duration::MAX) };
        let left = state.runs.get(i + 1).map_or(Duration::MAX, |next| Duration::from_nanos((next.before - at) as u64 * 100));
        (run.since + at - run.before, left)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pause_takes_no_time() {
        let clock = Clock::new();
        assert_eq!(clock.running(), None);
        clock.set_paused(false);
        clock.set_paused(true);
        let at = clock.elapsed();
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(clock.elapsed(), at);
        clock.set_paused(false);
        std::thread::sleep(Duration::from_millis(5));
        assert!(clock.running().unwrap() > at);
        assert!(clock.elapsed() < at + Duration::from_millis(20));
    }

    #[test]
    fn moments_before_and_after_a_pause_keep_their_real_time() {
        let run = |since, before| Run { since, before };
        let clock = Clock(Mutex::new(State { runs: vec![run(1000, 0), run(9000, 500)], paused: None }));
        let units = |n: u64| Duration::from_nanos(n * 100);
        assert_eq!(clock.when(units(100)), (1100, units(400)));
        assert_eq!(clock.when(units(500)), (9000, Duration::MAX));
        assert_eq!(clock.when(units(700)), (9200, Duration::MAX));
    }
}
