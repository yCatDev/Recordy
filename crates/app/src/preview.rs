//! Scenes for looking at each window without a screen, with the `preview` feature:
//! `cargo run --features preview -- --snap out.png --scene drawing --size 1440x900`.
//!
//! The scenes show nothing of this computer except the folder of videos that the settings name.
//! `RECORDY_BACKDROP` may name a file of 2880 by 1800 RGBA pixels to lie behind the frame.

use crate::model::{Phase, Stroke, Tool};
use crate::ui::{self, Ui, rgb};
use crate::{store::Edits, videos};
use chrono::Local;
use recordy_engine::Finished;
use recordy_engine::audio::Microphone;
use rune::{Cx, El, Pixels, SurfaceFit, el};
use std::cell::{Cell, LazyCell};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq)]
enum Window {
    Library,
    Frame,
    Settings,
}

thread_local!(static WINDOW: Cell<Window> = const { Cell::new(Window::Library) });

thread_local!(static BACKDROP: LazyCell<Option<Pixels>> = const { LazyCell::new(|| {
    let rgba = std::fs::read(std::env::var_os("RECORDY_BACKDROP")?).ok()?;
    (rgba.len() == 2880 * 1800 * 4).then(|| Pixels::from_rgba(2880, 1800, rgba))
}) });

pub const SCENES: &[(&str, fn(&mut Ui))] = &[
    ("library", |ui| list(ui, false)),
    ("editing", |ui| list(ui, true)),
    // The edits on the disk, for trying the player: `--scene playing` without `--snap`.
    ("playing", |ui| {
        list(ui, false);
        let mut m = ui.0.borrow_mut();
        m.edits = Edits::load();
        let path = m.library.opened.take().map(|o| o.path);
        if let Some(path) = path {
            m.open(&path);
        }
    }),
    ("settings", |ui| {
        WINDOW.set(Window::Settings);
        let microphone = |name: &str| Microphone { id: name.into(), name: name.into() };
        ui.0.borrow_mut().microphones = vec![microphone("Desk microphone"), microphone("Headset")];
    }),
    ("ready", |ui| frame(ui, Phase::Ready)),
    ("drawing", |ui| {
        frame(ui, Phase::Ready);
        let mut m = ui.0.borrow_mut();
        m.ink.on = true;
        m.ink.tool = Tool::Arrow;
        let stroke = |tool, color, points: &[[f32; 2]]| Some(Stroke { tool, color: rgb(color), points: points.to_vec() });
        m.ink.steps = vec![
            stroke(Tool::Arrow, 0xFF5445, &[[80.0, 80.0], [300.0, 220.0]]),
            stroke(Tool::Box, 0xFFD23F, &[[400.0, 100.0], [560.0, 240.0]]),
            stroke(Tool::Pen, 0x3D8BFF, &[[100.0, 300.0], [160.0, 260.0], [220.0, 320.0], [280.0, 270.0]]),
        ];
    }),
    ("making", |ui| {
        let original = Finished { path: "a.mp4".into(), seconds: 42.0, bytes: 80_000_000 };
        frame(ui, Phase::Making { original: Some(original), progress: Arc::default() });
    }),
    ("failed", |ui| frame(ui, Phase::Failed { why: "The area is too small to record.".into(), original: None })),
];

fn frame(ui: &mut Ui, phase: Phase) {
    WINDOW.set(Window::Frame);
    let mut m = ui.0.borrow_mut();
    m.shown = true;
    m.area = [240.0, 150.0, 960.0, 540.0];
    m.phase = phase;
}

fn list(ui: &mut Ui, edit: bool) {
    let mut m = ui.0.borrow_mut();
    m.edits = Edits::default();
    m.library.videos = videos::scan(&m.settings.originals);
    m.library.rows = videos::rows(&m.library.videos, Local::now().date_naive());
    m.library.loaded = true;
    if let Some(longest) = m.library.videos.iter().filter(|v| !v.info.sounds.is_empty()).max_by(|a, b| a.info.seconds.total_cmp(&b.info.seconds)).map(|v| v.path.clone()) {
        m.open(&longest);
        if let Some(o) = &mut m.library.opened {
            for (wave, track) in o.waves.iter_mut().zip(o.lanes) {
                *wave = track.and_then(|t| recordy_engine::peaks(&longest, t, o.seconds, crate::model::WAVE).ok());
            }
            if edit {
                o.edit.cut(o.seconds * 0.12, o.seconds * 0.26);
                o.edit.speed = 1.5;
                o.marked = Some((o.seconds * 0.57, o.seconds * 0.73));
            }
        }
    }
}

pub fn view(ui: &Ui, cx: &mut Cx<Ui>) -> El {
    match WINDOW.get() {
        Window::Library => ui::library::view(ui, cx),
        Window::Settings => ui::preferences::view(ui, cx),
        Window::Frame => {
            let mut desktop = el().w_full().h_full().fill(rgb(0x8DB5B3));
            if let Some(pixels) = BACKDROP.with(|b| (**b).clone()) {
                desktop = desktop.pixels_fit(&pixels, SurfaceFit::Fill);
            }
            desktop.child(ui::ink::view(ui, cx).absolute(0.0, 0.0)).child(ui::frame::view(ui, cx).absolute(0.0, 0.0))
        }
    }
}
