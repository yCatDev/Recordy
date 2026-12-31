//! What Recordy keeps between runs: settings, and the edits of each video.

use crate::geometry::Rect;
use recordy_engine::{Edit, Quality};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Settings and edits live here. `RECORDY_HOME` moves them, for tests.
pub fn home() -> PathBuf {
    match std::env::var_os("RECORDY_HOME") {
        Some(home) => home.into(),
        None => PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("Recordy"),
    }
}

fn load<T: Default + for<'a> Deserialize<'a>>(name: &str) -> T {
    std::fs::read(home().join(name)).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

/// Writes a new file and swaps it in, so a crash cannot leave half of one.
fn save<T: Serialize>(name: &str, value: &T) {
    let write = || -> std::io::Result<()> {
        std::fs::create_dir_all(home())?;
        let new = home().join(format!("{name}.new"));
        std::fs::write(&new, serde_json::to_vec_pretty(value)?)?;
        std::fs::rename(new, home().join(name))
    };
    if let Err(e) = write() {
        eprintln!("recordy: could not save {name}: {e}");
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Size {
    Small,
    #[default]
    Balanced,
    Sharp,
}

impl Size {
    pub const ALL: [Size; 3] = [Size::Small, Size::Balanced, Size::Sharp];

    pub fn name(self) -> &'static str {
        match self {
            Size::Small => "Small",
            Size::Balanced => "Balanced",
            Size::Sharp => "Sharp",
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            Size::Small => "The smallest file. Fine detail becomes softer.",
            Size::Balanced => "Text stays sharp. Good for Telegram and for agents.",
            Size::Sharp => "Closest to the original. The file is larger.",
        }
    }

    pub fn quality(self) -> Quality {
        match self {
            Size::Small => Quality::Small,
            Size::Balanced => Quality::Balanced,
            Size::Sharp => Quality::Sharp,
        }
    }
}

/// An action with a key that works in every program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Record,
    Pause,
    Draw,
    Undo,
    Redo,
    Clear,
    Open,
}

impl Action {
    pub const ALL: [Action; 7] =
        [Action::Record, Action::Pause, Action::Draw, Action::Undo, Action::Redo, Action::Clear, Action::Open];

    pub fn name(self) -> &'static str {
        match self {
            Action::Record => "Record and stop",
            Action::Pause => "Pause and resume",
            Action::Draw => "Draw on screen",
            Action::Undo => "Undo drawing",
            Action::Redo => "Redo drawing",
            Action::Clear => "Clear drawing",
            Action::Open => "Open Recordy",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Keys {
    pub record: String,
    pub pause: String,
    pub draw: String,
    pub undo: String,
    pub redo: String,
    pub clear: String,
    pub open: String,
}

impl Default for Keys {
    fn default() -> Self {
        Self {
            record: "f9".into(),
            pause: "f10".into(),
            draw: "f8".into(),
            undo: "ctrl+z".into(),
            redo: "ctrl+y".into(),
            clear: "shift+f8".into(),
            open: "ctrl+shift+r".into(),
        }
    }
}

impl Keys {
    pub fn get(&self, action: Action) -> &str {
        match action {
            Action::Record => &self.record,
            Action::Pause => &self.pause,
            Action::Draw => &self.draw,
            Action::Undo => &self.undo,
            Action::Redo => &self.redo,
            Action::Clear => &self.clear,
            Action::Open => &self.open,
        }
    }

    pub fn set(&mut self, action: Action, keys: String) {
        *match action {
            Action::Record => &mut self.record,
            Action::Pause => &mut self.pause,
            Action::Draw => &mut self.draw,
            Action::Undo => &mut self.undo,
            Action::Redo => &mut self.redo,
            Action::Clear => &mut self.clear,
            Action::Open => &mut self.open,
        } = keys;
    }

    /// The key as people write it: `Ctrl+Shift+R`.
    pub fn shown(&self, action: Action) -> String {
        let part = |p: &str| {
            if p == "printscreen" {
                return "PrintScreen".into();
            }
            let mut chars = p.chars();
            chars.next().map(|c| c.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default()
        };
        self.get(action).split('+').map(part).collect::<Vec<_>>().join("+")
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub originals: PathBuf,
    pub web: PathBuf,
    pub size: Size,
    /// A microphone's Windows id and name, or the default one.
    pub microphone: Option<(String, String)>,
    pub keys: Keys,
    pub copy: bool,
    pub voice: bool,
    pub sound: bool,
    /// Whether the mouse cursor is in the video.
    pub cursor: bool,
    pub area: Option<Rect>,
}

impl Default for Settings {
    fn default() -> Self {
        let videos = PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join("Videos").join("Recordy");
        Self {
            web: videos.join("Web"),
            originals: videos,
            size: Size::default(),
            microphone: None,
            keys: Keys::default(),
            copy: true,
            voice: true,
            sound: false,
            cursor: true,
            area: None,
        }
    }
}

impl Settings {
    pub fn load() -> Self {
        load("settings.json")
    }

    pub fn save(&self) {
        save("settings.json", self);
    }

    /// Where the web copy of an original goes.
    pub fn web_copy(&self, original: &Path) -> PathBuf {
        let name = original.file_stem().unwrap_or_default().to_string_lossy();
        // In one folder with the originals, the copy needs a name of its own.
        if original.parent() == Some(&self.web) { self.web.join(format!("{name} web.mp4")) } else { self.web.join(format!("{name}.mp4")) }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    cuts: Vec<(f64, f64)>,
    speed: f64,
    voice: bool,
    sound: bool,
}

impl Default for Kept {
    fn default() -> Self {
        Self::from(&Edit::default())
    }
}

impl From<&Edit> for Kept {
    fn from(e: &Edit) -> Self {
        Self { cuts: e.cuts.clone(), speed: e.speed, voice: e.voice, sound: e.sound }
    }
}

impl Kept {
    fn edit(&self) -> Edit {
        let mut edit = Edit { cuts: Vec::new(), speed: self.speed.clamp(0.5, 8.0), voice: self.voice, sound: self.sound };
        self.cuts.iter().for_each(|c| edit.cut(c.0, c.1));
        edit
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Entry {
    edit: Kept,
    /// The edit and the size that the web copy on the disk was made with.
    made: Option<(Kept, Size)>,
}

/// The edits of every video, by the path of the original.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Edits(BTreeMap<String, Entry>);

impl Edits {
    pub fn load() -> Self {
        load("edits.json")
    }

    pub fn save(&self) {
        save("edits.json", self);
    }

    fn key(path: &Path) -> String {
        path.to_string_lossy().replace('/', "\\").to_lowercase()
    }

    pub fn get(&self, path: &Path) -> Edit {
        self.0.get(&Self::key(path)).map(|e| e.edit.edit()).unwrap_or_default()
    }

    pub fn is_edited(&self, path: &Path) -> bool {
        self.0.get(&Self::key(path)).is_some_and(|e| e.edit != Kept::default())
    }

    pub fn set(&mut self, path: &Path, edit: &Edit) {
        self.0.entry(Self::key(path)).or_default().edit = edit.into();
    }

    /// Notes that the web copy was made with this edit.
    pub fn made(&mut self, path: &Path, edit: &Edit, size: Size) {
        self.0.entry(Self::key(path)).or_default().made = Some((edit.into(), size));
    }

    /// Whether the web copy, if it exists, still shows the video as it is edited now.
    pub fn is_fresh(&self, path: &Path, size: Size) -> bool {
        self.0.get(&Self::key(path)).is_some_and(|e| e.made.as_ref().is_some_and(|(edit, s)| *edit == e.edit && *s == size))
    }

    pub fn forget(&mut self, path: &Path) {
        self.0.remove(&Self::key(path));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_a_round_trip_and_unknown_or_missing_fields() {
        let mut s = Settings::default();
        s.keys.set(Action::Record, "ctrl+f9".into());
        let json = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<Settings>(&json).unwrap(), s);
        let partial: Settings = serde_json::from_str(r#"{"copy":false,"future":1}"#).unwrap();
        assert!(!partial.copy && partial.voice);
        assert_eq!(s.keys.shown(Action::Record), "Ctrl+F9");
        assert_eq!(s.keys.shown(Action::Open), "Ctrl+Shift+R");
        s.keys.set(Action::Open, "shift+printscreen".into());
        assert_eq!(s.keys.shown(Action::Open), "Shift+PrintScreen");
        // The file of a version that had fewer keys.
        let old: Settings = serde_json::from_str(r#"{"keys":{"record":"f9","open":"shift+f11"}}"#).unwrap();
        assert_eq!((old.keys.get(Action::Open), old.keys.get(Action::Undo)), ("shift+f11", "ctrl+z"));
        // And of one that always recorded the mouse cursor.
        assert!(old.cursor);
    }

    #[test]
    fn a_web_copy_is_fresh_until_the_edit_or_the_size_changes() {
        let (path, mut edits) = (Path::new("C:/a/B.mp4"), Edits::default());
        assert!(!edits.is_fresh(path, Size::Balanced));
        edits.made(path, &Edit::default(), Size::Balanced);
        assert!(edits.is_fresh(Path::new("c:\\A/b.mp4"), Size::Balanced));
        assert!(!edits.is_fresh(path, Size::Sharp));
        let mut edit = Edit::default();
        edit.cut(1.0, 2.0);
        edits.set(path, &edit);
        assert!(edits.is_edited(path) && !edits.is_fresh(path, Size::Balanced));
        assert_eq!(edits.get(path), edit);
    }

    #[test]
    fn a_web_copy_never_lands_on_its_original() {
        let mut s = Settings { originals: "C:/v".into(), web: "C:/v/Web".into(), ..Settings::default() };
        assert_eq!(s.web_copy(Path::new("C:/v/one.mp4")), Path::new("C:/v/Web/one.mp4"));
        s.web = "C:/v".into();
        assert_eq!(s.web_copy(Path::new("C:/v/one.mp4")), Path::new("C:/v/one web.mp4"));
    }
}
