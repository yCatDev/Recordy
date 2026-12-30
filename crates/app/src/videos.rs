//! The list of recorded videos, newest first.

use chrono::{DateTime, Datelike, Local, NaiveDate};
use recordy_engine::mp4::{self, Info};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Clone, Debug, PartialEq)]
pub struct Video {
    pub path: PathBuf,
    pub at: DateTime<Local>,
    pub bytes: u64,
    pub info: Info,
}

/// Reads a folder. Files that are not videos, or are still being written, are left out.
pub fn scan(folder: &Path) -> Vec<Video> {
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut out: Vec<Video> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4")) {
                return None;
            }
            let meta = entry.metadata().ok()?;
            let info = mp4::probe(&path)?;
            let at = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH).into();
            Some(Video { path, at, bytes: meta.len(), info })
        })
        .collect();
    out.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| b.path.cmp(&a.path)));
    out
}

/// A row of the list: the heading of a day, or a video by its index.
#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Day(String),
    Video(usize),
}

pub fn rows(videos: &[Video], today: NaiveDate) -> Vec<Row> {
    let mut out = Vec::new();
    let mut last = None;
    for (i, v) in videos.iter().enumerate() {
        let day = v.at.date_naive();
        if last != Some(day) {
            out.push(Row::Day(day_name(day, today)));
            last = Some(day);
        }
        out.push(Row::Video(i));
    }
    out
}

pub fn day_name(day: NaiveDate, today: NaiveDate) -> String {
    match (today - day).num_days() {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        _ if day.year() == today.year() => day.format("%B %-d").to_string(),
        _ => day.format("%B %-d, %Y").to_string(),
    }
}

/// `1:05`, or `1:02:03` for long ones.
pub fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0).round() as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

pub fn megabytes(bytes: u64) -> String {
    let mb = bytes as f64 / 1e6;
    if mb < 10.0 { format!("{mb:.1} MB") } else { format!("{mb:.0} MB") }
}

/// The name of a new recording, free in its folder.
pub fn new_name(folder: &Path, now: DateTime<Local>) -> PathBuf {
    let stem = now.format("Recordy %Y-%m-%d %H-%M-%S").to_string();
    (1..)
        .map(|n| folder.join(if n == 1 { format!("{stem}.mp4") } else { format!("{stem} ({n}).mp4") }))
        .find(|p| !p.exists())
        .unwrap_or_else(|| folder.join(format!("{stem}.mp4")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn video(day: u32, hour: u32) -> Video {
        Video { path: format!("{day}-{hour}.mp4").into(), at: Local.with_ymd_and_hms(2026, 12, day, hour, 0, 0).unwrap(), bytes: 1, info: Info::default() }
    }

    #[test]
    fn every_day_gets_one_heading() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 30).unwrap();
        let list = [video(30, 14), video(30, 11), video(29, 22), video(27, 20)];
        let day = |s: &str| Row::Day(s.into());
        assert_eq!(
            rows(&list, today),
            [day("Today"), Row::Video(0), Row::Video(1), day("Yesterday"), Row::Video(2), day("December 27"), Row::Video(3)]
        );
        assert_eq!(day_name(NaiveDate::from_ymd_opt(2025, 3, 1).unwrap(), today), "March 1, 2025");
    }

    #[test]
    fn times_and_sizes_read_well() {
        assert_eq!((clock(41.6), clock(65.0), clock(3723.0)), ("0:42".into(), "1:05".into(), "1:02:03".into()));
        assert_eq!((megabytes(1_230_000), megabytes(80_400_000)), ("1.2 MB".into(), "80 MB".into()));
    }
}
