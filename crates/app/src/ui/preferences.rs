//! The settings window.

use super::{BODY, HEADING, INK, KEY, MUTED, RAISED, RED, SMALL, STRONG, TEXT, Ui, WHITE, act, line};
use crate::model::Model;
use crate::store::{Action, Size};
use rune::{Color, Cursor, Cx, El, FileDialogOptions, Key, KeyEvent, Mods, SharedWindowSpec, Tx, col, el, row, text};
use std::path::Path;

pub const SIZE: (f32, f32) = (560.0, 780.0);

pub fn open(m: &mut Model) {
    m.autostart = rune::login_item::status().is_enabled();
    m.find_microphones();
    if let Some(h) = &m.handles {
        h.app.open_shared_window(SharedWindowSpec::new("settings", "Recordy settings", SIZE, view).on_key(on_key).on_close(|ui: &mut Ui, _: &mut Tx| {
            let mut m = ui.0.borrow_mut();
            m.binding = None;
            m.bind_keys();
        }));
    }
}

pub fn view(ui: &Ui, _: &mut Cx<Ui>) -> El {
    let m = ui.0.borrow();
    let s = &m.settings;
    let sizes = Size::ALL.into_iter().map(|size| {
        let on = s.size == size;
        el().key(size.name())
            .role("button")
            .grow(1.0)
            .flex_basis(0.0)
            .h(44.0)
            .center()
            .radius(9.0)
            .fill(if on { TEXT } else { Color::TRANSPARENT })
            .hover(if on { TEXT } else { WHITE.alpha(0.1) })
            .cursor(Cursor::Pointer)
            .on_press(act(move |m, _| m.set_size(size)))
            .child(text(size.name()).font(STRONG).color(if on { INK } else { TEXT }))
    });
    let mut keys = col().w_full().gap(6.0).children(Action::ALL.into_iter().map(|a| key_row(&m, a)));
    if let Some(e) = &m.key_error {
        keys = keys.child(text(e.clone()).font(SMALL).color(RED).wrap());
    }
    let sections = col()
        .w_full()
        .px(28.0)
        .pt(4.0)
        .pb(20.0)
        .child(section("Folders", true).child(folder("Originals", &s.originals, false)).child(folder("Web copies", &s.web, true)))
        .child(
            section("Web copy", false)
                .child(row().w_full().padding(4.0).gap(4.0).radius(12.0).fill(RAISED).children(sizes))
                .child(text(s.size.about()).font(SMALL).color(MUTED)),
        )
        .child(section("Microphone", false).child(microphones(&m)))
        .child(section("Keys", false).child(keys))
        .child(
            section("Behavior", false)
                .child(switch("copy", "Copy the web file when it is ready", s.copy, |m| {
                    m.settings.copy = !m.settings.copy;
                    m.settings.save();
                }))
                .child(switch("autostart", "Start with Windows", m.autostart, |m| {
                    let options = rune::LoginItemOptions::new().arg("--hidden");
                    if let Ok(status) = rune::login_item::set_enabled_with(!m.autostart, &options) {
                        m.autostart = status.is_enabled();
                    }
                })),
        );
    col().w_full().h_full().fill(INK).child(col().key("scroll").w_full().h_full().scroll(rune::ScrollSpec { stick_bottom: false }).child(sections))
}

fn section(name: &'static str, first: bool) -> El {
    let s = col().w_full().py(18.0).gap(12.0).child(text(name).font(HEADING).color(TEXT));
    if first { s } else { s.border_sides([1.0, 0.0, 0.0, 0.0], WHITE.alpha(0.1)) }
}

fn field(key: String) -> El {
    row().key(key).h(44.0).px(14.0).items_center().radius(10.0).fill(RAISED).border(1.0, line())
}

fn folder(name: &'static str, path: &Path, web: bool) -> El {
    let shown = path.display().to_string();
    let start = path.to_path_buf();
    row()
        .w_full()
        .gap(12.0)
        .items_center()
        .child(text(name).font(BODY).color(TEXT).w(92.0))
        .child(field(format!("{name}-path")).grow(1.0).min_w(0.0).child(text(shown.clone()).font(BODY).color(TEXT).truncate_middle().help_when_truncated(shown)))
        .child(
            field(format!("{name}-change"))
                .role("button")
                .label(format!("Change the folder for {name}"))
                .hover(WHITE.alpha(0.1))
                .cursor(Cursor::Pointer)
                .on_press(move |_: &mut Ui, tx: &mut Tx| {
                    let directory = start.exists().then(|| start.clone());
                    let options = FileDialogOptions { title: format!("Folder for {name}"), directory, ..Default::default() };
                    tx.open_folder(options, move |ui: &mut Ui, answer, _| {
                        if let Ok(Some(path)) = answer {
                            ui.0.borrow_mut().set_folder(web, path);
                            ui.refresh();
                        }
                    });
                })
                .child(text("Change").font(STRONG).color(TEXT)),
        )
}

fn microphones(m: &Model) -> El {
    let chosen = m.settings.microphone.as_ref();
    let mut all: Vec<(Option<(String, String)>, String)> = vec![(None, "Windows default".into())];
    all.extend(m.microphones.iter().map(|d| (Some((d.id.clone(), d.name.clone())), d.name.clone())));
    if let Some((id, name)) = chosen
        && !m.microphones.iter().any(|d| d.id == *id)
    {
        all.push((chosen.cloned(), format!("{name} (not connected)")));
    }
    col().w_full().radius(10.0).clip_rounded(10.0).fill(RAISED).children(all.into_iter().enumerate().map(|(i, (device, name))| {
        let on = device.as_ref().map(|d| &d.0) == chosen.map(|d| &d.0);
        let dot = el().size(16.0, 16.0).radius(8.0).border(1.5, if on { TEXT } else { MUTED }).center();
        let dot = if on { dot.child(el().size(8.0, 8.0).radius(4.0).fill(TEXT)) } else { dot };
        row()
            .key(format!("microphone-{i}"))
            .role("radio")
            .label(name.clone())
            .checked(on)
            .w_full()
            .h(40.0)
            .px(14.0)
            .gap(12.0)
            .items_center()
            .hover(WHITE.alpha(0.06))
            .cursor(Cursor::Pointer)
            .on_press(act(move |m, _| {
                m.settings.microphone = device.clone();
                m.settings.save();
            }))
            .child(dot)
            .child(text(name).font(BODY).color(TEXT).truncate())
    }))
}

fn key_row(m: &Model, action: Action) -> El {
    let waiting = m.binding == Some(action);
    let words = if waiting { "Press a key".to_string() } else { m.settings.keys.shown(action) };
    row().w_full().h(36.0).items_center().justify_between().child(text(action.name()).font(BODY).color(TEXT)).child(
        field(format!("key-{}", action.name()))
            .role("button")
            .label(format!("Change the key for {}, now {}", action.name(), m.settings.keys.shown(action)))
            .h(36.0)
            .border(1.0, if waiting { TEXT } else { line() })
            .hover(WHITE.alpha(0.1))
            .cursor(Cursor::Pointer)
            .on_press(act(move |m, _| {
                m.binding = if m.binding == Some(action) { None } else { Some(action) };
                m.key_error = None;
                m.bind_keys();
            }))
            .child(text(words).font(KEY).color(TEXT)),
    )
}

fn switch(key: &'static str, name: &'static str, on: bool, flip: fn(&mut Model)) -> El {
    let knob = el().size(20.0, 20.0).radius(10.0).fill(if on { INK } else { TEXT });
    let track = row().w(44.0).h(26.0).px(3.0).items_center().radius(13.0).fill(if on { TEXT } else { super::rgb(0x4A5054) });
    let track = if on { track.justify_end() } else { track }.child(knob);
    row()
        .key(key)
        .role("switch")
        .label(name)
        .checked(on)
        .w_full()
        .h(32.0)
        .items_center()
        .justify_between()
        .cursor(Cursor::Pointer)
        .on_press(act(move |m, _| flip(m)))
        .child(text(name).font(BODY).color(TEXT))
        .child(track)
}

fn on_key(ui: &mut Ui, event: &KeyEvent, _: &mut Tx) -> bool {
    let mut m = ui.0.borrow_mut();
    let Some(action) = m.binding else { return false };
    if event.key == Key::Escape {
        m.binding = None;
        m.bind_keys();
        return true;
    }
    let Some(keys) = accelerator(&event.key, event.mods) else { return true };
    m.bind(action, keys);
    drop(m);
    ui.refresh();
    true
}

/// The key that was pressed, as text for Windows. A key that types needs Ctrl or Alt with it,
/// or it could not be typed any more.
fn accelerator(key: &Key, mods: Mods) -> Option<String> {
    let (name, types) = match key {
        Key::Function(n) => (format!("f{n}"), false),
        Key::Command(c) if c.is_ascii_alphanumeric() => (c.to_string(), true),
        Key::Text(t) if t.len() == 1 && t.chars().all(|c| c.is_ascii_alphanumeric()) => (t.to_lowercase(), true),
        Key::Insert => ("insert".into(), false),
        Key::Pause => ("pause".into(), false),
        Key::PrintScreen => ("printscreen".into(), false),
        _ => return None,
    };
    let control = mods.ctrl || mods.cmd;
    if types && !control && !mods.alt {
        return None;
    }
    let mut out = String::new();
    for (on, word) in [(control, "ctrl+"), (mods.alt, "alt+"), (mods.shift, "shift+")] {
        if on {
            out.push_str(word);
        }
    }
    let keys = out + &name;
    keys.parse::<rune::Shortcut>().is_ok().then_some(keys)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_letter_alone_is_not_a_key_for_every_program() {
        assert_eq!(accelerator(&Key::Text("r".into()), Mods::default()), None);
        assert_eq!(accelerator(&Key::Function(9), Mods::default()).as_deref(), Some("f9"));
        let mods = Mods { cmd: true, shift: true, ..Mods::default() };
        assert_eq!(accelerator(&Key::Command('r'), mods).as_deref(), Some("ctrl+shift+r"));
    }
}
