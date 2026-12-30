//! The list of videos, with a player and a simple editor.

use super::{BODY, BUTTON, CHOSEN, INK, MONO, MUTED, RAISED, RED, SMALL, STRONG, TEXT, TITLE, Ui, WHITE, act, icons, line, record_button, tool};
use crate::model::{Model, Opened, SPEEDS, WAVE};
use crate::videos::{Row, clock, day_name, megabytes};
use crate::win;
use chrono::Local;
use rune::{
    Color, Cursor, Cx, El, Key, KeyEvent, LineCap, Phase, PlayerState, ScrollSpec, Shape, SurfaceFit, TextStyle, Tx, canvas, col, el, icon, row, text,
};
use std::borrow::Cow;
use std::time::Duration;

const PICTURES: f32 = 52.0;
const LANE: f32 = 44.0;
const GAP: f32 = 4.0;
const TIMELINE: f32 = PICTURES + 2.0 * (LANE + GAP);

pub fn view(ui: &Ui, _: &mut Cx<Ui>) -> El {
    let m = ui.0.borrow();
    let right = match &m.library.opened {
        Some(o) => editor(&m, o),
        None => empty(&m),
    };
    row().w_full().h_full().items_stretch().fill(INK).child(list(&m)).child(right)
}

pub fn poll(ui: &mut Ui, _: f64, tx: &mut Tx) -> bool {
    let mut m = ui.0.borrow_mut();
    let making = !m.jobs.is_empty();
    if making {
        tx.wake_after(Duration::from_millis(250));
    }
    let Some(o) = &mut m.library.opened else { return making };
    if !o.ready && !matches!(o.player.state(), PlayerState::Loading) {
        // The sound tracks are known only now. Once: each change wakes this window again.
        o.ready = true;
        o.sync();
    }
    let moving = o.player.is_playing() || o.player.is_seeking() || o.saving.is_some();
    if moving {
        o.follow();
        tx.wake_after(Duration::from_millis(33));
    }
    moving || making
}

pub fn on_key(ui: &mut Ui, event: &KeyEvent, tx: &mut Tx) -> bool {
    let mut m = ui.0.borrow_mut();
    if event.is_command('c') {
        m.save(tx);
        return true;
    }
    let Some(o) = &mut m.library.opened else { return false };
    let step = if event.mods.shift { 1.0 } else { 5.0 };
    match &event.key {
        Key::Text(t) if t == " " => o.toggle(),
        Key::Left => o.player.seek((o.player.time() - step).max(0.0)),
        Key::Right => o.player.seek((o.player.time() + step).min(o.seconds)),
        Key::Delete | Key::Backspace if o.marked.is_some() => cut(&mut m),
        Key::Escape if o.marked.is_some() => o.marked = None,
        _ => return false,
    }
    true
}

fn cut(m: &mut Model) {
    if let Some((from, to)) = m.library.opened.as_mut().and_then(|o| o.marked.take()) {
        m.edit(|e, _| e.cut(from, to));
    }
}

// --- the list ------------------------------------------------------------------------------

fn list(m: &Model) -> El {
    let record = record_button("record").on_press(act(|m, _| m.show_frame()));
    let head = row().w_full().h(44.0).pl(12.0).pr(4.0).items_center().justify_between().child(text("Videos").font(TITLE).color(TEXT)).child(record);
    let rows = col()
        .key("rows")
        .w_full()
        .virtual_rows(
            m.library.rows.len(),
            64.0,
            |ui: &Ui, i| {
                let m = ui.0.borrow();
                Cow::Owned(match m.library.rows.get(i) {
                    Some(Row::Day(day)) => format!("day {day}"),
                    Some(Row::Video(v)) => m.library.videos.get(*v).map_or_else(String::new, |v| v.path.to_string_lossy().into_owned()),
                    None => String::new(),
                })
            },
            list_row,
        )
        .on_visible_rows(|ui: &mut Ui, seen| ui.0.borrow_mut().want_pictures(seen));
    let scroll = col().key("scroll").w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec { stick_bottom: false }).child(rows);
    col().key("list").w(280.0).h_full().px(12.0).pt(16.0).gap(8.0).border_sides([0.0, 1.0, 0.0, 0.0], line()).child(head).child(scroll)
}

fn list_row(ui: &Ui, i: usize) -> El {
    let m = ui.0.borrow();
    let v = match m.library.rows.get(i) {
        Some(Row::Day(day)) => return el().px(12.0).pt(12.0).pb(6.0).child(text(day.clone()).font(STRONG).color(MUTED)),
        Some(Row::Video(v)) => m.library.videos.get(*v),
        None => None,
    };
    let Some(v) = v else { return el() };
    let chosen = m.library.opened.as_ref().is_some_and(|o| o.path == v.path);
    let mut picture = el().size(85.0, 48.0).radius(6.0).clip_rounded(6.0).fill(RAISED);
    if let Some(p) = m.library.pictures.get(&v.path).and_then(|p| p.frame(0)).filter(|p| p.is_ready()) {
        picture = picture.pixels_fit(p.pixels(), SurfaceFit::Fill);
    }
    let time = v.at.format("%H:%M").to_string();
    // A percentage while its web copy is being made.
    let edited = match m.jobs.iter().rfind(|j| j.original == v.path) {
        Some(job) => format!(" · {}%", job.progress.percent()),
        None if m.edits.is_edited(&v.path) => " · edited".into(),
        None => String::new(),
    };
    let about = format!("{} · {}{edited}", clock(v.info.seconds), megabytes(v.bytes));
    let path = v.path.clone();
    el().w_full().pb(2.0).child(
        row()
            .role("button")
            .label(format!("Video from {time}, {about}"))
            .w_full()
            .py(8.0)
            .pl(8.0)
            .pr(12.0)
            .gap(12.0)
            .items_center()
            .radius(10.0)
            .fill(if chosen { CHOSEN } else { Color::TRANSPARENT })
            .hover(if chosen { CHOSEN } else { RAISED })
            .cursor(Cursor::Pointer)
            .on_press(act(move |m, _| m.open(&path)))
            .child(picture)
            .child(col().gap(2.0).child(text(time).font(TextStyle::new(15.0, 500.0)).color(TEXT)).child(text(about).font(SMALL).color(MUTED).nowrap())),
    )
}

fn empty(m: &Model) -> El {
    let middle = col().grow(1.0).h_full().center().gap(8.0);
    if !m.library.loaded {
        return middle;
    }
    middle
        .child(text("No videos yet").font(TITLE).color(TEXT))
        .child(text(format!("Press {} and record an area.", m.settings.keys.shown(crate::store::Action::Open))).font(BODY).color(MUTED))
}

// --- the editor ----------------------------------------------------------------------------

fn editor(m: &Model, o: &Opened) -> El {
    col()
        .key("editor")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .px(24.0)
        .pt(16.0)
        .pb(20.0)
        .gap(16.0)
        .child(header(m, o))
        .child(
            el().key("picture")
                .role("button")
                .label("Play or pause")
                .w_full()
                .grow(1.0)
                .min_h(80.0)
                .radius(12.0)
                .clip_rounded(12.0)
                .fill(super::rgb(0x0E0F10))
                .video(&o.player, SurfaceFit::Fit)
                .on_press(act(|m, _| {
                    if let Some(o) = &mut m.library.opened {
                        o.toggle();
                    }
                })),
        )
        .child(timeline(o))
        .child(footer(m, o))
}

fn header(m: &Model, o: &Opened) -> El {
    let v = m.library.videos.iter().find(|v| v.path == o.path);
    let title = v.map_or_else(
        || o.path.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
        |v| format!("{}, {}", day_name(v.at.date_naive(), Local::now().date_naive()), v.at.format("%H:%M")),
    );
    let about = v.map_or_else(String::new, |v| format!("{} × {} · original {}", v.info.width, v.info.height, megabytes(v.bytes)));
    row()
        .w_full()
        .h(44.0)
        .gap(4.0)
        .items_center()
        .child(text(title).font(TextStyle::new(16.0, 600.0)).color(TEXT).nowrap())
        .child(text(about).font(SMALL).color(MUTED).truncate().grow(1.0).pl(8.0))
        .child(tool("folder", "Show in folder", &icons::FOLDER, TEXT).on_press(act(|m, _| {
            if let Some(o) = &m.library.opened {
                win::reveal(&o.path);
            }
        })))
        .child(tool("bin", "Move to Recycle Bin", &icons::TRASH, TEXT).on_press(act(|m, _| m.recycle())))
}

fn timeline(o: &Opened) -> El {
    let play = if o.player.is_playing() { ("Pause", &icons::PAUSE) } else { ("Play", &icons::PLAY) };
    let play = super::tool_on("play", play.0, play.1).h(PICTURES).on_press(act(|m, _| {
        if let Some(o) = &mut m.library.opened {
            o.toggle();
        }
    }));
    let side = col()
        .gap(GAP)
        .child(play)
        .child(lane_switch("voice", "Voice", o.waves[0].is_some(), o.edit.voice, [&icons::MICROPHONE, &icons::MICROPHONE_OFF]).on_press(act(|m, _| {
            m.edit(|e, _| e.voice = !e.voice);
        })))
        .child(lane_switch("sound", "Computer sound", o.waves[1].is_some(), o.edit.sound, [&icons::SPEAKER, &icons::SPEAKER_OFF]).on_press(act(|m, _| {
            m.edit(|e, _| e.sound = !e.sound);
        })));

    let part = |t: f64| (t / o.seconds.max(0.01)).clamp(0.0, 1.0) as f32;
    let mut strip = row().w_full().h(PICTURES).radius(8.0).clip_rounded(8.0).fill(RAISED);
    for (i, p) in o.strip.frames().iter().enumerate() {
        let tile = el().key(format!("tile-{i}")).grow(1.0).flex_basis(0.0).h_full();
        strip = strip.child(if p.is_ready() { tile.pixels_fit(p.pixels(), SurfaceFit::Fill) } else { tile });
    }
    let mut area = col()
        .key("timeline")
        .grow(1.0)
        .min_w(0.0)
        .h(TIMELINE)
        .gap(GAP)
        .cursor(Cursor::Text)
        .on_layout(|ui: &mut Ui, r| ui.0.borrow_mut().library.timeline = r[2])
        .on_drag(|ui: &mut Ui, d, tx| {
            tx.instant();
            let mut m = ui.0.borrow_mut();
            let Some(o) = m.library.opened.as_mut().filter(|o| o.saving.is_none()) else { return };
            let at = f64::from((d.x / d.w.max(1.0)).clamp(0.0, 1.0)) * o.seconds;
            match d.phase {
                Phase::Down => {
                    o.player.pause();
                    o.marked = None;
                    o.marking = Some(at);
                    o.player.seek_fast(at);
                }
                Phase::Move | Phase::Up => {
                    if let Some(from) = o.marking
                        && (d.dx.abs() >= 5.0 || o.marked.is_some())
                    {
                        o.marked = Some((from.min(at), from.max(at)));
                    }
                    if d.phase == Phase::Up {
                        o.marking = None;
                        o.player.seek(at);
                    } else {
                        o.player.seek_fast(at);
                    }
                }
            }
        })
        .child(strip)
        .child(wave("voice-wave", o.waves[0].as_deref(), o.edit.voice, TEXT, "Voice was not recorded"))
        .child(wave("sound-wave", o.waves[1].as_deref(), o.edit.sound, MUTED, "Computer sound was not recorded"));

    for (i, &(from, to)) in o.edit.cuts.iter().enumerate() {
        area = area.child(
            el().key(format!("cut-{i}"))
                .role("button")
                .label(format!("Restore {} to {}", clock(from), clock(to)))
                .help("Restore this part")
                .pin_frac(Some(part(from)), Some(0.0), None, Some(0.0))
                .w_frac(part(to) - part(from))
                .center()
                .radius(4.0)
                .clip_rounded(4.0)
                .fill(INK)
                .hover(RAISED)
                .border(1.0, line())
                .cursor(Cursor::Pointer)
                .on_press(act(move |m, _| {
                    m.edit(|e, _| {
                        e.cuts.remove(i);
                    });
                }))
                .child(icon(&icons::UNDO, 20.0).color(TEXT)),
        );
    }
    if let Some((from, to)) = o.marked {
        area = area.child(
            el().key("marked")
                .pin_frac(Some(part(from)), Some(0.0), None, Some(0.0))
                .w_frac(part(to) - part(from))
                .fill(WHITE.alpha(0.22))
                .border_sides([0.0, 3.0, 0.0, 3.0], WHITE)
                .inert(),
        );
    }
    area = area.child(
        el().key("head").pin_frac(Some(part(o.player.time())), None, None, None).w(0.0).h(TIMELINE).instant_changes().child(
            el().absolute(-2.0, -5.0).size(4.0, TIMELINE + 10.0).radius(2.0).fill(WHITE).border(1.0, INK),
        ),
    );
    let mut whole = row().w_full().gap(8.0).child(side).child(area);
    if let (Some((from, to)), None) = (o.marked, o.marking) {
        whole = whole.child(marked_tools(part((from + to) / 2.0)));
    }
    whole
}

/// The buttons over a marked part of the timeline.
fn marked_tools(middle: f32) -> El {
    const WIDTH: f32 = 270.0;
    let word = |key: &'static str, words: &'static str| {
        row()
            .key(key)
            .role("button")
            .label(words)
            .h(44.0)
            .px(14.0)
            .gap(10.0)
            .items_center()
            .radius(10.0)
            .hover(WHITE.alpha(0.1))
            .cursor(Cursor::Pointer)
    };
    let bar = row()
        .key("marked-tools")
        .h(56.0)
        .padding(5.0)
        .gap(4.0)
        .items_center()
        .radius(16.0)
        .fill(INK)
        .border(1.0, line())
        .shadow(12.0, 32.0, INK.alpha(0.5))
        .child(word("cut", "Cut").child(icon(&icons::CUT, 20.0).color(TEXT)).child(text("Cut").font(STRONG).color(TEXT)).on_press(act(|m, _| cut(m))))
        .child(word("keep", "Keep only this").child(text("Keep only this").font(STRONG).color(TEXT).nowrap()).on_press(act(|m, _| {
            if let Some((from, to)) = m.library.opened.as_mut().and_then(|o| o.marked.take()) {
                m.edit(|e, length| e.keep_only(from, to, length));
            }
        })))
        .child(tool("unmark", "Clear selection", &icons::CLOSE, TEXT).on_press(act(|m, _| {
            if let Some(o) = &mut m.library.opened {
                o.marked = None;
            }
        })));
    // The timeline starts after the buttons at its left.
    let holder = el().pin(Some(52.0), Some(-68.0), Some(0.0), None).h(56.0);
    holder.child(el().pin_frac(Some(middle.clamp(0.18, 0.82)), Some(0.0), None, None).w(0.0).h(56.0).child(
        row().absolute(-WIDTH / 2.0, 0.0).w(WIDTH).justify_center().child(bar),
    ))
}

fn lane_switch(key: &'static str, name: &str, there: bool, on: bool, pictures: [&'static rune::Icon; 2]) -> El {
    if !there {
        return tool(key, format!("{name} was not recorded"), pictures[1], super::rgb(0x6F777A)).disabled(true);
    }
    let (words, picture, color) = if on { (format!("Mute {name}"), pictures[0], TEXT) } else { (format!("Unmute {name}"), pictures[1], MUTED) };
    tool(key, words, picture, color)
}

fn wave(key: &'static str, peaks: Option<&[f32]>, on: bool, color: Color, missing: &'static str) -> El {
    let lane = el().key(key).w_full().h(LANE).radius(8.0).clip_rounded(8.0).fill(RAISED);
    let Some(peaks) = peaks else {
        return lane.px(14.0).center_y().child(text(missing).font(SMALL).color(MUTED));
    };
    let color = if on { color } else { color.alpha(0.22) };
    let step = 1000.0 / WAVE as f32;
    let shape = peaks.iter().enumerate().fold(Shape::new().view_box(1000.0, LANE), |shape, (i, p)| {
        let (x, h) = ((i as f32 + 0.5) * step, 1.0 + p.sqrt() * (LANE / 2.0 - 6.0));
        shape.line([x, LANE / 2.0 - h], [x, LANE / 2.0 + h], 2.0, LineCap::Butt, color)
    });
    lane.child(canvas(shape).w_full().h_full())
}

fn footer(m: &Model, o: &Opened) -> El {
    let mut speeds = row().padding(4.0).gap(2.0).radius(12.0).fill(RAISED);
    for s in SPEEDS {
        let on = o.edit.speed == s;
        speeds = speeds.child(
            el().key(format!("speed-{s}"))
                .role("button")
                .label(format!("{s} times"))
                .size(52.0, 36.0)
                .center()
                .radius(9.0)
                .fill(if on { TEXT } else { Color::TRANSPARENT })
                .hover(if on { TEXT } else { WHITE.alpha(0.1) })
                .cursor(Cursor::Pointer)
                .on_press(act(move |m, _| m.edit(|e, _| e.speed = s)))
                .child(text(format!("{s}×")).font(STRONG).color(if on { INK } else { TEXT })),
        );
    }
    let edited = o.edit != recordy_engine::Edit::default();
    let (note, color) = match (&o.error, edited) {
        (Some(e), _) => (e.clone(), RED),
        (None, true) => (format!("New length {}. The original does not change.", clock(o.edit.length(o.seconds))), MUTED),
        (None, false) => ("Drag across the timeline to select a part.".into(), MUTED),
    };
    let percent = o.saving.as_ref().map(|p| p.percent());
    let words = match percent {
        Some(p) => format!("Saving {p}%"),
        None if o.copied => "Copied".into(),
        None if m.is_fresh() => "Copy web file".into(),
        None => "Save and copy".into(),
    };
    let mut save = el()
        .key("save")
        .role("button")
        .label(words.clone())
        .w(164.0)
        .h(44.0)
        .center()
        .radius(10.0)
        .clip_rounded(10.0)
        .fill(TEXT)
        .hover_brightness(1.08)
        .press_brightness(0.94)
        .cursor(Cursor::Pointer)
        .on_press(act(|m, tx| m.save(tx)))
        .child(text(words).font(BUTTON).color(INK).nowrap());
    if let Some(p) = percent {
        save = save.child(el().pin(Some(0.0), None, None, Some(0.0)).h(3.0).w(1.64 * p as f32).fill(INK));
    }
    row()
        .w_full()
        .gap(20.0)
        .items_center()
        .child(text(format!("{} / {}", clock(o.player.time()), clock(o.seconds))).font(MONO).color(TEXT).nowrap())
        .child(speeds)
        .child(text(note.clone()).font(SMALL).color(color).truncate().help_when_truncated(note).grow(1.0).min_w(0.0))
        .child(save)
}

