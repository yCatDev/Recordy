//! What Recordy looks like: colours, type, and the few controls that every window uses.

pub mod frame;
pub mod icons;
pub mod ink;
pub mod library;
pub mod preferences;

use crate::model::Model;
use rune::{Color, Cursor, El, Icon, TextStyle, Tx, el, icon, row, text};
use std::cell::RefCell;
use std::rc::Rc;

/// The state of each window: all of them look at one model.
#[derive(Clone)]
pub struct Ui(pub Rc<RefCell<Model>>);

impl Ui {
    /// Draws the other windows again after a change.
    pub fn refresh(&self) {
        let model = self.0.borrow();
        if let Some(h) = &model.handles {
            h.app.update(|_, _| {});
            h.frame.update(|_, _| {});
            h.ink.update(|_, _| {});
        }
    }
}

/// A handler that changes the model and lets every window show it.
pub fn act(f: impl Fn(&mut Model, &mut Tx) + 'static) -> impl Fn(&mut Ui, &mut Tx) + 'static {
    move |ui, tx| {
        f(&mut ui.0.borrow_mut(), tx);
        ui.refresh();
    }
}

// Rune's colours are linear light. The test below names each one the usual way.
pub const INK: Color = linear(0.00857, 0.00972, 0.01096);
pub const RAISED: Color = linear(0.01850, 0.02122, 0.02416);
pub const CHOSEN: Color = linear(0.02519, 0.02956, 0.03434);
pub const TEXT: Color = linear(0.83880, 0.85499, 0.84687);
pub const MUTED: Color = linear(0.36625, 0.39676, 0.40724);
pub const RED: Color = linear(1.00000, 0.08866, 0.05951);
pub const AMBER: Color = linear(0.91310, 0.47932, 0.04667);
pub const WHITE: Color = linear(1.00000, 1.00000, 1.00000);

const fn linear(r: f32, g: f32, b: f32) -> Color {
    Color { r, g, b, a: 1.0 }
}

pub fn rgb(v: u32) -> Color {
    Color::srgb(v)
}

pub fn line() -> Color {
    WHITE.alpha(0.14)
}

pub const TITLE: TextStyle = TextStyle::new(18.0, 600.0);
pub const HEADING: TextStyle = TextStyle::new(15.0, 600.0);
pub const BUTTON: TextStyle = TextStyle::new(15.0, 600.0);
pub const BODY: TextStyle = TextStyle::new(14.0, 400.0);
pub const STRONG: TextStyle = TextStyle::new(14.0, 500.0);
pub const SMALL: TextStyle = TextStyle::new(13.0, 400.0);
pub const MONO: TextStyle = TextStyle::new(14.0, 500.0).mono();
pub const KEY: TextStyle = TextStyle::new(12.0, 500.0).mono();

pub const FONTS: &[&[u8]] = &[include_bytes!("../../assets/fonts/Geist.ttf"), include_bytes!("../../assets/fonts/GeistMono.ttf")];
pub const FAMILIES: (&str, &str) = ("Geist", "Geist Mono");

/// A square button with a picture. `name` is its tooltip and its name for a screen reader.
pub fn tool(key: &str, name: impl Into<String>, picture: &'static Icon, color: Color) -> El {
    let name = name.into();
    el().key(key)
        .role("button")
        .label(name.clone())
        .help(name)
        .size(44.0, 44.0)
        .center()
        .radius(10.0)
        .hover(WHITE.alpha(0.1))
        .press(WHITE.alpha(0.16))
        .cursor(Cursor::Pointer)
        .hit()
        .child(icon(picture, 20.0).color(color))
}

/// The same button, pressed in.
pub fn tool_on(key: &str, name: impl Into<String>, picture: &'static Icon) -> El {
    tool(key, name, picture, INK).fill(TEXT).hover(WHITE).press(TEXT)
}

/// The round sign of a recording.
fn dot(radius: f32) -> El {
    el().size(12.0, 12.0).radius(radius).fill(INK)
}

/// The red button that starts a recording from another window.
pub fn record_button(key: &str) -> El {
    row()
        .key(key)
        .role("button")
        .label("Record")
        .h(44.0)
        .px(16.0)
        .gap(10.0)
        .center()
        .radius(10.0)
        .fill(RED)
        .hover_brightness(1.08)
        .press_brightness(0.94)
        .cursor(Cursor::Pointer)
        .hit()
        .child(dot(6.0))
        .child(text("Record").font(BUTTON).color(INK).nowrap())
}

/// The name of a key, small, inside a button.
pub fn key_cap(keys: String) -> El {
    el().px(6.0).py(3.0).radius(5.0).fill(INK.alpha(0.16)).child(text(keys).font(KEY).color(INK).nowrap())
}

/// The main button of the panel: a sign, a word and its key.
pub fn pill(key: &str, words: &str, keys: String, square: bool, fill: Color) -> El {
    row()
        .key(key)
        .role("button")
        .label(words)
        .h(44.0)
        .pl(16.0)
        .pr(12.0)
        .gap(10.0)
        .items_center()
        .radius(10.0)
        .fill(fill)
        .hover_brightness(1.08)
        .press_brightness(0.94)
        .cursor(Cursor::Pointer)
        .hit()
        .child(dot(if square { 2.0 } else { 6.0 }))
        .child(text(words).font(BUTTON).color(INK).nowrap())
        .child(key_cap(keys))
}

pub fn divider() -> El {
    el().w(1.0).h(24.0).mx(4.0).fill(line())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_palette_is_the_one_of_the_design() {
        for (color, hex) in [
            (INK, 0x17191B),
            (RAISED, 0x25282B),
            (CHOSEN, 0x2C3034),
            (TEXT, 0xECEEED),
            (MUTED, 0xA3A9AB),
            (RED, 0xFF5445),
            (AMBER, 0xF5B83D),
            (WHITE, 0xFFFFFF),
        ] {
            let exact = rgb(hex);
            let near = |a: f32, b: f32| (a - b).abs() < 1e-4;
            assert!(near(color.r, exact.r) && near(color.g, exact.g) && near(color.b, exact.b), "{hex:x}");
        }
    }
}
