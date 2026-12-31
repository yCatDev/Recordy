//! Records an area without the app: `record <x> <y> <width> <height> <seconds> <file> [voice] [sound] [pause] [nocursor] [switch]`.
//! `switch` shows or hides the mouse cursor in the middle.

use recordy_engine::{Area, Options, Recorder};
use std::time::{Duration, Instant};

windows::core::link!("user32.dll" "system" fn SetProcessDpiAwarenessContext(context: isize) -> i32);

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Real pixels on every monitor (per monitor, version 2), as in the app.
    // SAFETY: called before anything asks for a size.
    unsafe { SetProcessDpiAwarenessContext(-4) };
    let args: Vec<String> = std::env::args().skip(1).collect();
    let n = |i: usize| args[i].parse::<i32>();
    let has = |word: &str| args.iter().any(|a| a == word);
    let half = Duration::from_secs_f64(args[4].parse::<f64>()? / 2.0);
    let since = Instant::now();
    let recorder = Recorder::start(Options {
        area: Area { x: n(0)?, y: n(1)?, width: n(2)? as u32, height: n(3)? as u32 },
        path: args[5].clone().into(),
        microphone: None,
        voice: has("voice"),
        sound: has("sound"),
        cursor: !has("nocursor"),
    })?;
    println!("started in {:?}", since.elapsed());
    std::thread::sleep(half);
    println!("levels {:?}", recorder.levels());
    if has("pause") {
        recorder.set_paused(true);
        std::thread::sleep(Duration::from_secs(1));
        recorder.set_paused(false);
    }
    if has("switch") {
        recorder.set_cursor(has("nocursor"));
    }
    std::thread::sleep(half);
    let since = Instant::now();
    println!("{:?}, closed in {:?}", recorder.stop()?, since.elapsed());
    Ok(())
}
