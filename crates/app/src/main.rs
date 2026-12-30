//! Recordy: records an area of the screen and makes a small copy to share.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod geometry;
mod keys;
mod model;
mod notices;
#[cfg(feature = "preview")]
mod preview;
mod store;
mod ui;
mod videos;
mod win;

use model::{Handles, Model};
use rune::{
    App, AppSpec, OverlayInput, OverlayLevel, OverlayOptions, OverlayPlacement, OverlaySpec, Tray, TrayEvent, TrayIcon, TrayItem, TraySpec, Tx,
};
use std::cell::RefCell;
use std::rc::Rc;
use store::{Action, Edits, Settings};
use ui::Ui;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |name: &str| args.iter().any(|a| a == name);
    if has("--install") {
        match win::install() {
            Ok(to) => println!("Recordy is in the Start menu. The program is {}", to.display()),
            Err(e) => {
                eprintln!("Recordy was not installed: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    if has("--uninstall") {
        if let Err(e) = win::uninstall() {
            eprintln!("Recordy was not removed: {e}");
            std::process::exit(1);
        }
        return;
    }
    #[cfg(feature = "preview")]
    if has("--snap") || has("--scene") {
        return App::new(spec()).run();
    }
    run(has("--hidden"));
}

#[cfg(feature = "preview")]
const VIEW: fn(&Ui, &mut rune::Cx<Ui>) -> rune::El = preview::view;
#[cfg(not(feature = "preview"))]
const VIEW: fn(&Ui, &mut rune::Cx<Ui>) -> rune::El = ui::library::view;

fn spec() -> AppSpec<Ui> {
    AppSpec {
        #[cfg(feature = "preview")]
        scenes: preview::SCENES,
        min_size: Some((860.0, 560.0)),
        fonts: ui::FONTS,
        families: ui::FAMILIES,
        poll: Some(ui::library::poll),
        on_key: Some(ui::library::on_key),
        ..AppSpec::new("Recordy", (1200.0, 820.0), || Ui(Rc::new(RefCell::new(Model::new(Settings::load(), Edits::load())))), VIEW)
    }
}

fn overlay(level: OverlayLevel, hidden: bool, input: OverlayInput) -> OverlayOptions {
    OverlayOptions { placement: Some(OverlayPlacement::FullScreen), level, exclude_from_capture: hidden, input, ..Default::default() }
}

fn run(hidden: bool) {
    notices::register();
    let ui = Ui(Rc::new(RefCell::new(Model::new(Settings::load(), Edits::load()))));
    let first = ui.clone();
    let mut app = App::new_with(spec(), move || first).windowless().keep_running().allow_unmodified_shortcuts().on_close(|ui: &mut Ui, _: &mut Tx| {
        if let Some(o) = &ui.0.borrow().library.opened {
            o.player.pause();
        }
    });
    let ink = app.overlay(
        OverlaySpec::new("Recordy drawing", (640.0, 360.0), ui::ink::view).options(overlay(OverlayLevel::Status, false, OverlayInput::None)),
        ui.clone(),
    );
    let frame = app.overlay(
        OverlaySpec::new("Recordy frame", (640.0, 360.0), ui::frame::view)
            .options(overlay(OverlayLevel::AboveStatus, true, OverlayInput::Regions))
            .poll(ui::frame::poll),
        ui.clone(),
    );
    let handle = app.handle();
    let opener = handle.clone();
    let open = move || {
        opener.update(|ui, _| {
            ui.0.borrow_mut().show_frame();
            ui.refresh();
        });
    };
    if !win::first(open.clone()) {
        return;
    }
    notices::listen(handle.clone());
    let tray = tray(&handle, &ui.0.borrow().settings);
    ui.0.borrow_mut().tray = tray;
    // Windows gives keys only to a program that already runs its event loop.
    handle.update(|ui, _| ui.0.borrow_mut().bind_keys());
    ui.0.borrow_mut().handles = Some(Handles { app: handle, frame, ink });
    drop(ui);
    if !hidden {
        open();
    }
    app.run();
}

fn tray(app: &rune::AppHandle<Ui>, settings: &Settings) -> Option<Tray> {
    let icon = TrayIcon::from_png(include_bytes!("../assets/tray.png")).ok()?;
    let app = app.clone();
    let spec = TraySpec::new("recordy", "Recordy", icon).tooltip("Recordy").menu(tray_menu(settings, "Quit Recordy"));
    Tray::new(spec, move |event| {
        let id = match event {
            TrayEvent::Activate { .. } => "open".to_string(),
            TrayEvent::Menu(id) => id,
            _ => return,
        };
        app.update(move |ui, tx| {
            pick(&mut ui.0.borrow_mut(), &id, tx);
            ui.refresh();
        });
    })
    .ok()
}

fn tray_menu(settings: &Settings, quit: &str) -> Vec<TrayItem> {
    let mut open = TrayItem::action("open", "Open recording frame");
    if let Ok(keys) = settings.keys.get(Action::Open).parse() {
        open = open.key_equivalent(keys);
    }
    vec![
        open,
        TrayItem::action("videos", "Videos"),
        TrayItem::Separator,
        TrayItem::action("originals", "Originals folder"),
        TrayItem::action("web", "Web copies folder"),
        TrayItem::Separator,
        TrayItem::action("settings", "Settings"),
        TrayItem::action("quit", quit),
    ]
}

fn pick(m: &mut Model, id: &str, tx: &mut Tx) {
    let folder = |path: &std::path::Path| {
        std::fs::create_dir_all(path).ok();
        win::reveal(path);
    };
    match id {
        "open" => m.show_frame(),
        "videos" => m.open_library(None),
        "originals" => folder(&m.settings.originals),
        "web" => folder(&m.settings.web),
        "settings" => ui::preferences::open(m),
        "quit" => m.quit(tx),
        _ => {}
    }
}
