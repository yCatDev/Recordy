//! Makes a web copy without the app:
//! `export <from> <to> [small|sharp] [speed=2] [cut=1.5-3] [novoice] [nosound]`.

use recordy_engine::{Edit, Progress, Quality, export};
use std::time::Instant;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (mut edit, mut quality) = (Edit::default(), Quality::Balanced);
    for a in &args[2..] {
        match a.split_once('=') {
            Some(("speed", v)) => edit.speed = v.parse()?,
            Some(("cut", v)) => {
                let (from, to) = v.split_once('-').ok_or("cut=<from>-<to>")?;
                edit.cut(from.parse()?, to.parse()?);
            }
            _ => match a.as_str() {
                "small" => quality = Quality::Small,
                "sharp" => quality = Quality::Sharp,
                "novoice" => edit.voice = false,
                "nosound" => edit.sound = false,
                other => return Err(format!("unknown: {other}").into()),
            },
        }
    }
    let since = Instant::now();
    let bytes = export(args[0].as_ref(), args[1].as_ref(), &edit, quality, &Progress::default())?;
    println!("{:.2} MB in {:?}", bytes as f64 / 1e6, since.elapsed());
    Ok(())
}
