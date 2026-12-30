//! Windows notifications: what Recordy says while its own windows are closed.

use crate::store;
use crate::ui::Ui;
use rune::AppHandle;
use rune_notify::{Identity, Notification};
use std::path::{Path, PathBuf};

const ORIGINAL: &str = "original";
const WEB: &str = "web";
const FOLDER: &str = "folder";

pub struct Notice {
    /// A later notice with the same name takes the place of an older one.
    pub name: String,
    pub title: &'static str,
    pub text: String,
    /// The original that a click opens, and the web copy that the button shows in its folder.
    pub video: Option<(PathBuf, Option<PathBuf>)>,
}

/// The name of this program for Windows. The Start menu entry carries the same.
pub fn id() -> String {
    // A Recordy under test does not touch what Windows knows about the real one.
    if std::env::var_os("RECORDY_HOME").is_some() { "yCatDev.Recordy.Test".into() } else { "yCatDev.Recordy".into() }
}

/// Tells Windows who the notices come from. Call it before any window opens.
pub fn register() {
    let icon = store::home().join("icon.png");
    if !icon.exists() {
        std::fs::create_dir_all(store::home()).ok();
        std::fs::write(&icon, include_bytes!("../assets/icon.png")).ok();
    }
    if let Err(e) = rune_notify::register(&Identity::new(id(), "Recordy").icon(icon)) {
        eprintln!("recordy: no notifications: {e}");
    }
}

/// Makes a click on a notice open its video, or its folder.
pub fn listen(app: AppHandle<Ui>) {
    rune_notify::on_click(move |click| {
        if click.action() == Some(FOLDER) {
            if let Some(web) = click.get(WEB) {
                crate::win::reveal(Path::new(web));
            }
        } else if let Some(original) = click.get(ORIGINAL).map(PathBuf::from) {
            app.update(move |ui, _| {
                ui.0.borrow_mut().open_library(Some(original));
                ui.refresh();
            });
        }
    });
}

pub fn show(notice: &Notice) {
    let mut n = Notification::new(&notice.name, notice.title).body(&notice.text);
    if let Some((original, web)) = &notice.video {
        n = n.info(ORIGINAL, original.to_string_lossy());
        if let Some(web) = web {
            n = n.info(WEB, web.to_string_lossy()).action(FOLDER, "Show in folder");
        }
    }
    if !rune_notify::post(&n) {
        eprintln!("recordy: Windows did not show a notification: {}", notice.title);
    }
}

pub fn remove(name: &str) {
    rune_notify::remove(&[name]);
}
