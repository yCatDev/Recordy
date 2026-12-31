//! The recording frame and its panel. Windows leaves this window out of the video.

use super::{AMBER, INK, MONO, MUTED, RED, SMALL, STRONG, TEXT, Ui, WHITE, act, divider, icons, line, pill, tool, tool_on};
use crate::geometry::{self, Grip};
use crate::model::{INKS, Model, Phase, Tool};
use crate::store::Action;
use crate::videos::{clock, megabytes};
use crate::win;
use recordy_engine::Recorder;
use rune::{Color, Cursor, Cx, DragItem, El, Phase as Press, SurfaceFit, Tx, col, el, row, text};
use std::time::Duration;

const CORNER: f32 = 28.0;
const THICK: f32 = 4.0;
const HOLD: f32 = 9.0;

pub fn view(ui: &Ui, _: &mut Cx<Ui>) -> El {
    let m = ui.0.borrow();
    let mut root = el().w_full().h_full();
    if !m.shown {
        return root;
    }
    let ready = matches!(m.phase, Phase::Ready);
    if ready {
        root = root.children(dim(&m));
    }
    let color = match &m.phase {
        Phase::Live { paused: true, .. } => AMBER,
        Phase::Live { .. } => RED,
        _ => WHITE,
    };
    root.children(outline(&m, color, ready)).child(panels(&m))
}

/// While the panel shows a time, a level or a percentage, it looks again ten times a second.
pub fn poll(ui: &mut Ui, _: f64, tx: &mut Tx) -> bool {
    let busy = matches!(ui.0.borrow().phase, Phase::Live { .. } | Phase::Making { .. });
    if !busy {
        return false;
    }
    tx.wake_after(Duration::from_millis(100));
    let failed = match &ui.0.borrow().phase {
        Phase::Live { recorder, .. } => recorder.failure(),
        _ => None,
    };
    if let Some(e) = failed {
        ui.0.borrow_mut().phase = Phase::Failed { why: e.to_string(), original: None };
        ui.refresh();
    }
    true
}

/// Shade over everything that will not be recorded.
fn dim(m: &Model) -> Vec<El> {
    let [x, y, w, h] = m.area;
    let [sw, sh] = m.screen.size;
    [[0.0, 0.0, sw, y], [0.0, y + h, sw, sh - y - h], [0.0, y, x, h], [x + w, y, sw - x - w, h]]
        .into_iter()
        .enumerate()
        .map(|(i, [x, y, w, h])| el().key(format!("dim-{i}")).absolute(x, y).size(w.max(0.0), h.max(0.0)).fill(INK.alpha(0.38)).instant_changes())
        .collect()
}

fn grip(key: &'static str, grip: Grip, at: [f32; 4], cursor: Cursor) -> El {
    let [x, y, w, h] = at;
    pull(el().key(key).absolute(x, y).size(w, h).hit().cursor(cursor).instant_changes(), grip)
}

/// Lets the mouse move or resize the frame by this element.
fn pull(element: El, grip: Grip) -> El {
    element.on_drag(move |ui: &mut Ui, d, tx| {
        tx.instant();
        let mut m = ui.0.borrow_mut();
        match d.phase {
            Press::Down => m.hold(grip),
            Press::Move => m.drag(d.dx, d.dy),
            Press::Up => {
                m.drag(d.dx, d.dy);
                m.release();
                drop(m);
                ui.refresh();
            }
        }
    })
}

fn outline(m: &Model, color: Color, ready: bool) -> Vec<El> {
    let [x, y, w, h] = m.area;
    let bar = |key: String, x: f32, y: f32, w: f32, h: f32, c: Color| el().key(key).absolute(x, y).size(w, h).fill(c).instant_changes();
    let mut out = Vec::new();
    // A thin line with a dark one around it can be seen on any picture. It lies outside the
    // area, so a recording never shows it even where Windows cannot leave the window out.
    for (name, off, c) in [("shade", 2.0, INK.alpha(0.55)), ("line", 1.0, color)] {
        out.push(bar(format!("{name}-n"), x - off, y - off, w + 2.0 * off, 1.0, c));
        out.push(bar(format!("{name}-s"), x - off, y + h + off - 1.0, w + 2.0 * off, 1.0, c));
        out.push(bar(format!("{name}-w"), x - off, y - off, 1.0, h + 2.0 * off, c));
        out.push(bar(format!("{name}-e"), x + w + off - 1.0, y - off, 1.0, h + 2.0 * off, c));
    }
    for (i, (right, below)) in [(false, false), (true, false), (false, true), (true, true)].into_iter().enumerate() {
        let left = if right { x + w - CORNER + THICK } else { x - THICK };
        let top = if below { y + h } else { y - THICK };
        out.push(bar(format!("corner-h{i}"), left, top, CORNER, THICK, color));
        let left = if right { x + w } else { x - THICK };
        let top = if below { y + h - CORNER + THICK } else { y - THICK };
        out.push(bar(format!("corner-v{i}"), left, top, THICK, CORNER, color));
    }
    if ready {
        let c = CORNER;
        out.extend([
            grip("edge-n", Grip::Edge, [x, y - HOLD, w, 2.0 * HOLD], Cursor::Move),
            grip("edge-s", Grip::Edge, [x, y + h - HOLD, w, 2.0 * HOLD], Cursor::Move),
            grip("edge-w", Grip::Edge, [x - HOLD, y, 2.0 * HOLD, h], Cursor::Move),
            grip("edge-e", Grip::Edge, [x + w - HOLD, y, 2.0 * HOLD, h], Cursor::Move),
            grip("corner-nw", Grip::NorthWest, [x - HOLD, y - HOLD, c, c], Cursor::ResizeNwse),
            grip("corner-ne", Grip::NorthEast, [x + w + HOLD - c, y - HOLD, c, c], Cursor::ResizeNesw),
            grip("corner-sw", Grip::SouthWest, [x - HOLD, y + h + HOLD - c, c, c], Cursor::ResizeNesw),
            grip("corner-se", Grip::SouthEast, [x + w + HOLD - c, y + h + HOLD - c, c, c], Cursor::ResizeNwse),
        ]);
        let px = geometry::pixels(m.area, m.screen.origin, m.screen.scale);
        let top = if y >= 40.0 { y - 38.0 } else { y + 12.0 };
        out.push(
            el().key("size")
                .absolute(x.max(4.0), top)
                .px(9.0)
                .py(5.0)
                .radius(7.0)
                .fill(INK)
                .instant_changes()
                .child(text(format!("{} × {}", px.width & !1, px.height & !1)).font(MONO).color(TEXT).nowrap()),
        );
    }
    out
}

/// The widest panel, for placing it.
const WIDEST: f32 = 620.0;

fn panels(m: &Model) -> El {
    let drawing = m.ink.on && matches!(m.phase, Phase::Ready | Phase::Live { .. });
    let size = [WIDEST, if drawing { 120.0 } else { 56.0 }];
    let [middle, top] = match m.held {
        Some((Grip::Edge, from)) => geometry::panel_on_the_move(from, m.area, m.screen.size, size),
        _ => geometry::panel(m.area, m.screen.size, size),
    };
    let mut stack = col().key("panels").absolute(middle - WIDEST / 2.0, top).w(WIDEST).items_center().gap(8.0).instant_changes();
    stack = stack.child(match &m.phase {
        Phase::Ready => controls(m, None),
        Phase::Starting => message("Starting", "Recordy opens the screen and the sound."),
        Phase::Live { recorder, paused } => controls(m, Some((recorder, *paused))),
        Phase::Making { original, progress } => match original {
            None => message("Saving the original", "One moment."),
            Some(o) => making(m, o.bytes, progress.percent()),
        },
        Phase::Done { bytes, .. } => done(m, *bytes),
        Phase::Failed { why, original } => failed(m, why, original.is_some()),
    });
    if drawing { stack.child(drawing_tools(m)) } else { stack }
}

/// The dark capsule that every panel sits in.
fn capsule(key: &'static str) -> El {
    row().key(key).h(56.0).padding(5.0).gap(4.0).items_center().radius(16.0).fill(INK).border(1.0, line()).shadow(12.0, 32.0, INK.alpha(0.5)).hit()
}

/// Before a recording, a panel also moves the frame: by any place without a button.
fn handle(m: &Model, panel: El) -> El {
    if matches!(m.phase, Phase::Ready) { pull(panel.cursor(Cursor::Move), Grip::Edge) } else { panel }
}

/// A small line under a sound button that shows how loud it is.
fn level(on: bool, value: f32) -> El {
    // Quiet speech should already move it.
    let part = value.clamp(0.0, 1.0).sqrt();
    let track = el().absolute(12.0, 37.0).size(20.0, 2.0).radius(1.0);
    if on { track.fill(WHITE.alpha(0.2)).child(el().h(2.0).w(20.0 * part).radius(1.0).fill(TEXT)) } else { track }
}

fn controls(m: &Model, live: Option<(&Recorder, bool)>) -> El {
    let keys = |a| m.settings.keys.shown(a);
    let mut bar = handle(m, capsule("controls"));
    if let Some((recorder, paused)) = live {
        bar = bar.child(pill("stop", "Stop", keys(Action::Record), true, TEXT).on_press(act(|m, _| m.stop())));
        let (name, picture, color) = if paused { ("Resume", &icons::PLAY, AMBER) } else { ("Pause", &icons::PAUSE, TEXT) };
        bar = bar.child(tool("pause", format!("{name} ({})", keys(Action::Pause)), picture, color).on_press(act(|m, _| m.toggle_pause())));
        let time = recorder.elapsed().as_secs();
        let time = if time >= 3600 { clock(time as f64) } else { format!("{:02}:{:02}", time / 60, time % 60) };
        bar = bar.child(el().w(66.0).center().child(text(time).font(MONO).color(if paused { AMBER } else { TEXT }).nowrap()));
    } else {
        bar = bar.child(pill("record", "Record", keys(Action::Record), false, RED).on_press(act(|m, _| m.record())));
    }
    let (voice, sound) = (m.settings.voice, m.settings.sound);
    let levels = live.map_or((0.0, 0.0), |(r, paused)| if paused { (0.0, 0.0) } else { r.levels() });
    let switch = |key, name: &str, on: bool, pictures: [&'static rune::Icon; 2], value| {
        let state = if on { "on" } else { "off" };
        let (picture, color) = if on { (pictures[0], TEXT) } else { (pictures[1], MUTED) };
        tool(key, format!("{name} is {state}"), picture, color).child(level(on && live.is_some(), value))
    };
    let cursor = if m.settings.cursor {
        tool("cursor", "Mouse cursor is in the video", &icons::MOUSE, TEXT)
    } else {
        tool("cursor", "Mouse cursor is not in the video", &icons::MOUSE_OFF, MUTED)
    };
    bar = bar
        .child(divider())
        .child(switch("voice", "Microphone", voice, [&icons::MICROPHONE, &icons::MICROPHONE_OFF], levels.0).on_press(act(|m, _| m.toggle_voice())))
        .child(switch("sound", "Computer sound", sound, [&icons::SPEAKER, &icons::SPEAKER_OFF], levels.1).on_press(act(|m, _| m.toggle_sound())))
        .child(cursor.on_press(act(|m, _| m.toggle_cursor())))
        .child(divider());
    let draw = format!("{} ({})", if m.ink.on { "Stop drawing" } else { "Draw on screen" }, keys(Action::Draw));
    let draw = if m.ink.on { tool_on("draw", draw, &icons::PEN) } else { tool("draw", draw, &icons::PEN, TEXT) };
    bar = bar.child(draw.on_press(act(|m, _| m.toggle_ink())));
    if live.is_some() {
        return bar;
    }
    bar.child(divider())
        .child(tool("videos", "Videos", &icons::VIDEOS, TEXT).on_press(act(|m, _| {
            m.hide_frame();
            m.open_library(None);
        })))
        .child(tool("settings", "Settings", &icons::SETTINGS, TEXT).on_press(act(|m, _| super::preferences::open(m))))
        .child(tool("close", "Close", &icons::CLOSE, TEXT).on_press(act(|m, _| m.hide_frame())))
}

fn drawing_tools(m: &Model) -> El {
    let mut bar = handle(m, capsule("drawing"));
    for (tool_, key, name, picture) in
        [(Tool::Pen, "pen", "Pen", &icons::PEN), (Tool::Arrow, "arrow", "Arrow", &icons::ARROW), (Tool::Box, "box", "Box", &icons::BOX)]
    {
        let mut b = tool(key, name, picture, TEXT);
        if m.ink.tool == tool_ {
            b = b.border(2.0, TEXT);
        }
        bar = bar.child(b.on_press(act(move |m, _| m.ink.tool = tool_)));
    }
    bar = bar.child(divider());
    for (i, (name, color)) in INKS.into_iter().enumerate() {
        let mut dot = el().size(18.0, 18.0).radius(9.0).fill(super::rgb(color));
        let mut ring = el().size(28.0, 28.0).radius(14.0).center();
        if m.ink.color == i {
            ring = ring.border(2.0, TEXT);
        }
        dot = ring.child(dot);
        bar = bar.child(
            el().key(name)
                .role("button")
                .label(name)
                .help(name)
                .size(36.0, 44.0)
                .center()
                .radius(10.0)
                .hover(WHITE.alpha(0.1))
                .cursor(Cursor::Pointer)
                .hit()
                .child(dot)
                .on_press(act(move |m, _| m.ink.color = i)),
        );
    }
    let name = |action: Action| format!("{} ({})", action.name(), m.settings.keys.shown(action));
    bar.child(divider())
        .child(tool("undo", name(Action::Undo), &icons::UNDO, TEXT).on_press(act(|m, _| m.press(Action::Undo))))
        .child(tool("clear", name(Action::Clear), &icons::TRASH, TEXT).on_press(act(|m, _| m.press(Action::Clear))))
}

fn two_lines(first: impl Into<String>, second: impl Into<String>) -> El {
    col().px(10.0).gap(2.0).shrink().child(text(first.into()).font(STRONG).color(TEXT).truncate()).child(text(second.into()).font(SMALL).color(MUTED).truncate())
}

fn message(first: &str, second: &str) -> El {
    capsule("message").px(10.0).child(two_lines(first, second))
}

fn making(m: &Model, bytes: u64, percent: u32) -> El {
    capsule("making")
        .clip_rounded(16.0)
        .child(two_lines("Making the web copy", format!("Original saved, {}. You can close this.", megabytes(bytes))).w(290.0))
        .child(el().w(56.0).pr(10.0).items_end().child(text(format!("{percent}%")).font(MONO).color(TEXT).nowrap()))
        .child(divider())
        .child(pill("new", "New", m.settings.keys.shown(Action::Record), false, RED).on_press(act(|m, _| m.record_key())))
        .child(tool("close", "Close. A notification comes when the copy is ready.", &icons::CLOSE, TEXT).on_press(act(|m, _| m.close_panel())))
        .child(el().pin_frac(Some(0.0), None, None, Some(0.0)).h(3.0).w_frac(percent as f32 / 100.0).fill(TEXT))
}

fn done(m: &Model, bytes: [u64; 2]) -> El {
    let Phase::Done { picture, .. } = &m.phase else { return el() };
    let mut thumb = el()
        .key("file")
        .label("Drag the file from here")
        .help("Drag the file from here")
        .size(78.0, 44.0)
        .radius(10.0)
        .clip_rounded(10.0)
        .fill(super::RAISED)
        .hit()
        .cursor(Cursor::Grab)
        .drag_out(|ui: &Ui| match &ui.0.borrow().phase {
            Phase::Done { web, .. } => Some(DragItem::new().file(web)),
            _ => None,
        });
    if let Some(p) = picture.frame(0).filter(|p| p.is_ready()) {
        thumb = thumb.pixels_fit(p.pixels(), SurfaceFit::Fill);
    }
    let first = if m.settings.copy { "Copied. Press Ctrl+V in the chat." } else { "The web file is ready." };
    capsule("done")
        .child(thumb)
        .child(two_lines(first, format!("Web {}, original {}", megabytes(bytes[1]), megabytes(bytes[0]))))
        .child(tool("edit", "Edit", &icons::CUT, TEXT).on_press(act(|m, _| {
            if let Phase::Done { original, .. } = &m.phase {
                let path = original.clone();
                m.hide_frame();
                m.phase = Phase::Ready;
                m.open_library(Some(path));
            }
        })))
        .child(tool("copy", "Copy the web file", &icons::COPY, TEXT).on_press(act(|m, tx| {
            if let Phase::Done { web, .. } = &m.phase {
                tx.copy_rich(rune::ClipboardContent::default().with_files([web.clone()]));
            }
        })))
        .child(tool("folder", "Show in folder", &icons::FOLDER, TEXT).on_press(act(|m, _| {
            if let Phase::Done { web, .. } = &m.phase {
                win::reveal(web);
            }
        })))
        .child(divider())
        .child(pill("new", "New", m.settings.keys.shown(Action::Record), false, RED).on_press(act(|m, _| m.record_key())))
        .child(tool("close", "Close", &icons::CLOSE, TEXT).on_press(act(|m, _| m.close_panel())))
}

fn failed(m: &Model, why: &str, saved: bool) -> El {
    let first = if saved { "The original is saved, but not the web copy" } else { "The recording stopped" };
    capsule("failed")
        .max_w(WIDEST)
        .child(two_lines(first, why).help(why))
        .child(divider())
        .child(pill("again", "New", m.settings.keys.shown(Action::Record), false, RED).on_press(act(|m, _| m.record_key())))
}
