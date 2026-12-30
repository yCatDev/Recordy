//! The state that every window shows, and what the user can do with it.

use crate::geometry::{self, Grip, Rect};
use crate::store::{Action, Edits, Settings, Size};
use crate::ui::Ui;
use crate::videos::{self, Row, Video};
use crate::win;
use chrono::Local;
use recordy_engine::audio::Microphone;
use recordy_engine::{Edit, Finished, Options, Progress, Recorder, export};
use rune::{
    AppHandle, ClipboardContent, Color, DisplayTarget, MediaSource, OverlayHandle, OverlayInput, Player, ShortcutId, ThumbnailPrecision, Thumbnails,
    Tx,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// What the panel shows.
pub enum Phase {
    /// The frame is on the screen and can be moved.
    Ready,
    Starting,
    Live { recorder: Recorder, paused: bool },
    /// The original is being closed, then the web copy is being made.
    Making { original: Option<Finished>, progress: Arc<Progress> },
    Done { original: PathBuf, web: PathBuf, bytes: [u64; 2], picture: Thumbnails },
    Failed { why: String, original: Option<PathBuf> },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    #[default]
    Pen,
    Arrow,
    Box,
}

pub struct Stroke {
    pub tool: Tool,
    pub color: Color,
    /// In points from the frame's corner. An arrow and a box have two.
    pub points: Vec<[f32; 2]>,
}

/// The drawing on the screen.
pub struct Ink {
    pub on: bool,
    pub tool: Tool,
    pub color: usize,
    pub strokes: Vec<Stroke>,
}

/// The display that the frame is on.
#[derive(Clone, Debug)]
pub struct Screen {
    pub origin: (i32, i32),
    pub scale: f32,
    /// In points.
    pub size: [f32; 2],
}

/// The video that is open in the list window.
pub struct Opened {
    pub path: PathBuf,
    pub player: Player,
    pub seconds: f64,
    pub edit: Edit,
    /// A part of the timeline, in seconds, that the user marked.
    pub marked: Option<(f64, f64)>,
    pub marking: Option<f64>,
    pub strip: Thumbnails,
    /// The loudness of the voice and of the computer, or `None` when it was not recorded.
    pub waves: [Option<Vec<f32>>; 2],
    pub lanes: [Option<usize>; 2],
    pub saving: Option<Arc<Progress>>,
    pub copied: bool,
    pub error: Option<String>,
    /// Whether the player knows its sound tracks, so that one could be chosen.
    pub ready: bool,
}

pub struct Library {
    pub videos: Vec<Video>,
    pub rows: Vec<Row>,
    pub pictures: HashMap<PathBuf, Thumbnails>,
    pub opened: Option<Opened>,
    pub loaded: bool,
    pub timeline: f32,
}

pub struct Handles {
    pub app: AppHandle<Ui>,
    pub frame: OverlayHandle<Ui>,
    pub ink: OverlayHandle<Ui>,
}

pub struct Model {
    pub settings: Settings,
    pub edits: Edits,
    pub phase: Phase,
    pub shown: bool,
    pub screen: Screen,
    pub area: Rect,
    pub held: Option<(Grip, Rect)>,
    pub ink: Ink,
    pub library: Library,
    pub microphones: Vec<Microphone>,
    /// The action whose new key the settings wait for.
    pub binding: Option<Action>,
    pub key_error: Option<String>,
    pub autostart: bool,
    pub handles: Option<Handles>,
    keys: Vec<ShortcutId>,
}

pub const INKS: [(&str, u32); 4] = [("Red", 0xFF5445), ("Yellow", 0xFFD23F), ("Blue", 0x3D8BFF), ("White", 0xFFFFFF)];
pub const SPEEDS: [f64; 4] = [1.0, 1.5, 2.0, 4.0];
const STRIP: usize = 8;
pub const WAVE: usize = 160;

impl Model {
    pub fn new(settings: Settings, edits: Edits) -> Self {
        let screen = Screen { origin: (0, 0), scale: 1.0, size: [1440.0, 900.0] };
        Self {
            area: settings.area.map_or_else(|| geometry::first(screen.size), |a| geometry::fit(a, screen.size)),
            screen,
            settings,
            edits,
            phase: Phase::Ready,
            shown: false,
            held: None,
            ink: Ink { on: false, tool: Tool::default(), color: 0, strokes: Vec::new() },
            library: Library { videos: Vec::new(), rows: Vec::new(), pictures: HashMap::new(), opened: None, loaded: false, timeline: 0.0 },
            microphones: Vec::new(),
            binding: None,
            key_error: None,
            autostart: false,
            handles: None,
            keys: Vec::new(),
        }
    }

    /// Runs `job` on its own thread, then `done` with the answer on the UI thread.
    fn work<R: Send + 'static>(&self, job: impl FnOnce() -> R + Send + 'static, done: impl FnOnce(&mut Model, R, &mut Tx) + Send + 'static) {
        let Some(handles) = &self.handles else { return };
        let app = handles.app.clone();
        std::thread::spawn(move || {
            let answer = job();
            app.update(move |ui, tx| {
                done(&mut ui.0.borrow_mut(), answer, tx);
                ui.refresh();
            });
        });
    }

    // --- the frame -------------------------------------------------------------------------

    /// Shows the frame on the display where the mouse is.
    pub fn show_frame(&mut self) {
        if matches!(self.phase, Phase::Done { .. } | Phase::Failed { .. }) {
            self.phase = Phase::Ready;
        }
        let Some(handles) = &self.handles else { return };
        if matches!(self.phase, Phase::Ready) {
            let mouse = win::mouse();
            let displays = rune::displays();
            let inside = |d: &&rune::Display| {
                (d.position.0..d.position.0 + d.size.0 as i32).contains(&mouse.0) && (d.position.1..d.position.1 + d.size.1 as i32).contains(&mouse.1)
            };
            if let Some(d) = displays.iter().find(inside).or_else(|| displays.iter().find(|d| d.primary)) {
                let scale = d.scale as f32;
                self.screen = Screen { origin: d.position, scale, size: [d.size.0 as f32 / scale, d.size.1 as f32 / scale] };
                self.area = self.settings.area.map_or_else(|| geometry::first(self.screen.size), |a| geometry::fit(a, self.screen.size));
                let target = d.id.clone().map_or(DisplayTarget::Primary, DisplayTarget::Id);
                handles.frame.set_display(target.clone());
                handles.ink.set_display(target);
            }
        }
        self.shown = true;
        handles.frame.show();
        self.place_ink();
        self.bind_keys();
    }

    pub fn hide_frame(&mut self) {
        if matches!(self.phase, Phase::Starting | Phase::Live { .. }) {
            return;
        }
        self.shown = false;
        self.ink.on = false;
        self.ink.strokes.clear();
        if let Some(handles) = &self.handles {
            handles.frame.hide();
        }
        self.place_ink();
        self.bind_keys();
    }

    pub fn hold(&mut self, grip: Grip) {
        if matches!(self.phase, Phase::Ready) {
            self.held = Some((grip, self.area));
        }
    }

    pub fn drag(&mut self, dx: f32, dy: f32) {
        if let Some((grip, from)) = self.held {
            self.area = geometry::drag(from, grip, dx, dy, self.screen.size);
        }
    }

    pub fn release(&mut self) {
        if self.held.take().is_some() {
            self.settings.area = Some(self.area);
            self.settings.save();
        }
    }

    // --- drawing ---------------------------------------------------------------------------

    pub fn toggle_ink(&mut self) {
        if self.shown && matches!(self.phase, Phase::Ready | Phase::Live { .. }) {
            self.ink.on = !self.ink.on;
            self.place_ink();
        }
    }

    /// Shows the drawing only while there is one, and lets the mouse through unless it draws.
    pub fn place_ink(&self) {
        let Some(handles) = &self.handles else { return };
        handles.ink.set_input(if self.ink.on { OverlayInput::Regions } else { OverlayInput::None });
        if self.shown && (self.ink.on || !self.ink.strokes.is_empty()) {
            handles.ink.show();
        } else {
            handles.ink.hide();
        }
    }

    pub fn start_stroke(&mut self, at: [f32; 2]) {
        let color = crate::ui::rgb(INKS[self.ink.color].1);
        self.ink.strokes.push(Stroke { tool: self.ink.tool, color, points: vec![at] });
    }

    pub fn draw(&mut self, at: [f32; 2]) {
        if let Some(stroke) = self.ink.strokes.last_mut() {
            if stroke.tool != Tool::Pen {
                stroke.points.truncate(1);
            }
            stroke.points.push(at);
        }
    }

    pub fn undo_stroke(&mut self) {
        self.ink.strokes.pop();
        self.place_ink();
    }

    pub fn clear_ink(&mut self) {
        self.ink.strokes.clear();
        self.place_ink();
    }

    // --- recording -------------------------------------------------------------------------

    /// The one key: record, stop, or make room for the next recording.
    pub fn record_key(&mut self) {
        match self.phase {
            Phase::Ready => self.record(),
            Phase::Live { .. } => self.stop(),
            Phase::Done { .. } | Phase::Failed { .. } => self.phase = Phase::Ready,
            Phase::Starting | Phase::Making { .. } => {}
        }
    }

    pub fn record(&mut self) {
        if !self.shown || !matches!(self.phase, Phase::Ready) {
            return;
        }
        if let Some(opened) = &self.library.opened {
            opened.player.pause();
        }
        self.phase = Phase::Starting;
        self.held = None;
        let s = &self.settings;
        let (folder, voice, sound) = (s.originals.clone(), s.voice, s.sound);
        let microphone = s.microphone.as_ref().map(|m| m.0.clone());
        let area = geometry::pixels(self.area, self.screen.origin, self.screen.scale);
        self.work(
            move || {
                std::fs::create_dir_all(&folder).map_err(|e| format!("Recordy cannot use the folder {}: {e}", folder.display()))?;
                let path = videos::new_name(&folder, Local::now());
                Recorder::start(Options { area, path, microphone, voice, sound }).map_err(|e| e.to_string())
            },
            |m, answer, _| {
                m.phase = match answer {
                    Ok(recorder) => {
                        // The switches may have moved while it started.
                        recorder.set_voice(m.settings.voice);
                        recorder.set_sound(m.settings.sound);
                        Phase::Live { recorder, paused: false }
                    }
                    Err(why) => Phase::Failed { why, original: None },
                };
            },
        );
    }

    pub fn toggle_pause(&mut self) {
        if let Phase::Live { recorder, paused } = &mut self.phase {
            *paused = !*paused;
            recorder.set_paused(*paused);
        }
    }

    pub fn toggle_voice(&mut self) {
        self.settings.voice = !self.settings.voice;
        if let Phase::Live { recorder, .. } = &self.phase {
            recorder.set_voice(self.settings.voice);
        }
        self.settings.save();
    }

    pub fn toggle_sound(&mut self) {
        self.settings.sound = !self.settings.sound;
        if let Phase::Live { recorder, .. } = &self.phase {
            recorder.set_sound(self.settings.sound);
        }
        self.settings.save();
    }

    pub fn stop(&mut self) {
        let progress = Arc::new(Progress::default());
        let making = Phase::Making { original: None, progress: progress.clone() };
        let recorder = match std::mem::replace(&mut self.phase, making) {
            Phase::Live { recorder, .. } => recorder,
            other => {
                self.phase = other;
                return;
            }
        };
        self.ink.on = false;
        self.ink.strokes.clear();
        self.place_ink();
        self.work(
            move || recorder.stop().map_err(|e| e.to_string()),
            move |m, answer, _| match answer {
                Ok(original) => m.make_web(original, progress),
                Err(why) => m.phase = Phase::Failed { why, original: None },
            },
        );
    }

    /// Makes the first web copy of a new recording.
    fn make_web(&mut self, original: Finished, progress: Arc<Progress>) {
        self.phase = Phase::Making { original: Some(original.clone()), progress: progress.clone() };
        self.scan();
        let (web, size) = (self.settings.web_copy(&original.path), self.settings.size);
        let (from, to) = (original.path.clone(), web.clone());
        self.work(
            move || make_copy(&from, &to, &Edit::default(), size, &progress),
            move |m, answer, tx| match answer {
                Ok(bytes) => {
                    m.edits.made(&original.path, &Edit::default(), size);
                    m.edits.save();
                    if m.settings.copy {
                        copy_file(tx, &web);
                    }
                    let picture = m.picture(&web, original.seconds.min(1.0) / 2.0, 200);
                    m.phase = Phase::Done { original: original.path, web, bytes: [original.bytes, bytes], picture };
                }
                Err(why) => m.phase = Phase::Failed { why, original: Some(original.path) },
            },
        );
    }

    fn picture(&self, path: &Path, at: f64, size: u32) -> Thumbnails {
        let mut request = Thumbnails::request(MediaSource::from(path.to_path_buf())).at(at).max_size(size).precision(ThumbnailPrecision::NearestKeyframe);
        if let Some(waker) = self.waker() {
            request = request.waker(waker);
        }
        request.start()
    }

    fn waker(&self) -> Option<rune::Waker> {
        let handles = self.handles.as_ref()?;
        let (app, frame) = (handles.app.clone(), handles.frame.clone());
        Some(Arc::new(move || {
            app.update(|_, _| {});
            frame.update(|_, _| {});
        }))
    }

    // --- the list --------------------------------------------------------------------------

    pub fn open_library(&mut self, path: Option<PathBuf>) {
        if let Some(path) = path {
            self.open(&path);
        }
        self.scan();
        if let Some(handles) = &self.handles {
            handles.app.open();
            handles.app.focus();
        }
    }

    pub fn scan(&mut self) {
        let folder = self.settings.originals.clone();
        self.work(
            move || videos::scan(&folder),
            |m, found, _| {
                m.library.rows = videos::rows(&found, Local::now().date_naive());
                m.library.videos = found;
                m.library.loaded = true;
                let gone = m.library.opened.as_ref().is_some_and(|o| !m.library.videos.iter().any(|v| v.path == o.path));
                if gone {
                    m.library.opened = None;
                }
                if m.library.opened.is_none()
                    && let Some(first) = m.library.videos.first().map(|v| v.path.clone())
                {
                    m.open(&first);
                }
            },
        );
    }

    /// Asks for the pictures of the rows that can be seen.
    pub fn want_pictures(&mut self, rows: std::ops::Range<usize>) -> bool {
        let mut asked = false;
        for i in rows {
            let Some(Row::Video(v)) = self.library.rows.get(i) else { continue };
            let Some(video) = self.library.videos.get(*v) else { continue };
            if !self.library.pictures.contains_key(&video.path) {
                let picture = self.picture(&video.path, (video.info.seconds * 0.4).min(5.0), 180);
                self.library.pictures.insert(video.path.clone(), picture);
                asked = true;
            }
        }
        asked
    }

    pub fn open(&mut self, path: &Path) {
        if self.library.opened.as_ref().is_some_and(|o| o.path == path) {
            return;
        }
        let Some(info) = self.library.videos.iter().find(|v| v.path == path).map(|v| v.info.clone()).or_else(|| recordy_engine::mp4::probe(path)) else {
            return;
        };
        let seconds = info.seconds;
        let source = MediaSource::from(path.to_path_buf());
        let player = Player::new(source.clone());
        let times = (0..STRIP).map(|i| (i as f64 + 0.5) * seconds / STRIP as f64);
        let mut strip = Thumbnails::request(source).times(times).max_size(180).precision(ThumbnailPrecision::NearestKeyframe);
        if let Some(waker) = self.waker() {
            player.set_waker(waker.clone());
            strip = strip.waker(waker);
        }
        let (voice, sound) = info.lanes();
        let opened = Opened {
            path: path.to_path_buf(),
            edit: self.edits.get(path),
            player,
            seconds,
            marked: None,
            marking: None,
            strip: strip.start(),
            waves: [voice.map(|_| Vec::new()), sound.map(|_| Vec::new())],
            lanes: [voice, sound],
            saving: None,
            copied: false,
            error: None,
            ready: false,
        };
        opened.sync();
        self.library.opened = Some(opened);
        for (lane, track) in [voice, sound].into_iter().enumerate() {
            let Some(track) = track else { continue };
            let (path, same) = (path.to_path_buf(), path.to_path_buf());
            self.work(
                move || recordy_engine::peaks(&path, track, seconds, WAVE),
                move |m, answer, _| {
                    if let Some(o) = m.library.opened.as_mut().filter(|o| o.path == same) {
                        o.waves[lane] = Some(answer.unwrap_or_default());
                    }
                },
            );
        }
    }

    /// Changes the edit of the open video and keeps it.
    pub fn edit(&mut self, change: impl FnOnce(&mut Edit, f64)) {
        let Some(o) = &mut self.library.opened else { return };
        if o.saving.is_some() {
            return;
        }
        let before = o.edit.clone();
        change(&mut o.edit, o.seconds);
        if o.edit.kept(o.seconds).is_empty() {
            // A video without any part left cannot be played or saved.
            o.edit = before;
            return;
        }
        o.copied = false;
        o.error = None;
        o.sync();
        self.edits.set(&o.path, &o.edit);
        self.edits.save();
    }

    pub fn is_fresh(&self) -> bool {
        self.library.opened.as_ref().is_some_and(|o| self.edits.is_fresh(&o.path, self.settings.size) && self.settings.web_copy(&o.path).exists())
    }

    /// Copies the web file of the open video, and makes it first when it is missing or old.
    pub fn save(&mut self, tx: &mut Tx) {
        let fresh = self.is_fresh();
        let size = self.settings.size;
        let Some(o) = &mut self.library.opened else { return };
        if o.saving.is_some() {
            return;
        }
        let web = self.settings.web_copy(&o.path);
        if fresh {
            copy_file(tx, &web);
            o.copied = true;
            return;
        }
        let progress = Arc::new(Progress::default());
        o.player.pause();
        o.marked = None;
        o.error = None;
        o.saving = Some(progress.clone());
        let (from, to, edit) = (o.path.clone(), web.clone(), o.edit.clone());
        let (path, made) = (o.path.clone(), o.edit.clone());
        self.work(
            move || make_copy(&from, &to, &edit, size, &progress),
            move |m, answer, tx| {
                if answer.is_ok() {
                    m.edits.made(&path, &made, size);
                    m.edits.save();
                    copy_file(tx, &web);
                }
                if let Some(o) = m.library.opened.as_mut().filter(|o| o.path == path) {
                    o.saving = None;
                    o.copied = answer.is_ok();
                    o.error = answer.err();
                }
            },
        );
    }

    /// Moves the open video and its web copy to the Recycle Bin.
    pub fn recycle(&mut self) {
        let Some(o) = self.library.opened.take_if(|o| o.saving.is_none()) else { return };
        let path = o.path.clone();
        // The player holds the file open.
        drop(o);
        self.library.pictures.remove(&path);
        let next = self.library.videos.iter().position(|v| v.path == path).and_then(|i| {
            let v = &self.library.videos;
            v.get(i + 1).or_else(|| i.checked_sub(1).and_then(|i| v.get(i))).map(|v| v.path.clone())
        });
        let web = self.settings.web_copy(&path);
        self.work(
            move || {
                let mut files = vec![path.as_path()];
                if web.exists() {
                    files.push(&web);
                }
                // The player lets go of the file on its own thread, a moment later.
                let gone = (0..20).any(|_| {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    win::recycle(&files)
                });
                (gone, path)
            },
            move |m, (gone, path), _| {
                if gone {
                    m.edits.forget(&path);
                    m.edits.save();
                    if let Some(next) = next {
                        m.open(&next);
                    }
                } else {
                    m.open(&path);
                    if let Some(o) = &mut m.library.opened {
                        o.error = Some("Windows could not move the video to the Recycle Bin.".into());
                    }
                }
                m.scan();
            },
        );
    }

    // --- settings --------------------------------------------------------------------------

    pub fn set_size(&mut self, size: Size) {
        self.settings.size = size;
        self.settings.save();
    }

    pub fn find_microphones(&self) {
        self.work(recordy_engine::audio::microphones, |m, found, _| m.microphones = found);
    }

    pub fn set_folder(&mut self, web: bool, folder: PathBuf) {
        if web {
            self.settings.web = folder;
        } else {
            self.settings.originals = folder;
            self.library.opened = None;
            self.library.loaded = false;
            self.scan();
        }
        self.settings.save();
    }

    /// Gives an action a new key, or says why it cannot.
    pub fn bind(&mut self, action: Action, keys: String) {
        self.binding = None;
        let taken = Action::ALL.into_iter().find(|a| *a != action && self.settings.keys.get(*a) == keys);
        if taken.is_none() {
            self.settings.keys.set(action, keys);
            self.settings.save();
        }
        self.bind_keys();
        if let Some(other) = taken {
            self.key_error = Some(format!("That key already means \"{}\".", other.name()));
        }
    }

    /// Takes the keys from Windows. The recording keys are taken only while the frame is
    /// there, so other programs keep them the rest of the time.
    pub fn bind_keys(&mut self) {
        let Some(handles) = &self.handles else { return };
        for id in self.keys.drain(..) {
            handles.app.unregister_shortcut(id).ok();
        }
        self.key_error = None;
        if self.binding.is_some() {
            return;
        }
        for action in Action::ALL {
            if action != Action::Open && !self.shown {
                continue;
            }
            let bound = self.settings.keys.get(action).parse::<rune::Shortcut>().and_then(|keys| {
                handles.app.register_shortcut(keys, move |ui, _| {
                    ui.0.borrow_mut().press(action);
                    ui.refresh();
                })
            });
            match bound {
                Ok(id) => self.keys.push(id),
                Err(e) => {
                    let keys = self.settings.keys.shown(action);
                    eprintln!("recordy: {keys}: {e}");
                    self.key_error = Some(format!("Windows did not give Recordy the key {keys}. Another program may use it."));
                }
            }
        }
    }

    pub fn press(&mut self, action: Action) {
        match action {
            Action::Record => self.record_key(),
            Action::Pause => self.toggle_pause(),
            Action::Draw => self.toggle_ink(),
            Action::Open => self.show_frame(),
        }
    }
}

impl Opened {
    /// Makes the player sound like the edit.
    pub fn sync(&self) {
        let [voice, sound] = self.lanes;
        let voice = voice.filter(|_| self.edit.voice);
        let sound = sound.filter(|_| self.edit.sound);
        self.player.set_rate(self.edit.speed as f32);
        // With both lanes on, the mix that comes first in the file is what to play.
        let track = match (voice, sound) {
            (Some(_), Some(_)) => Some(0),
            (one, other) => one.or(other),
        };
        self.player.set_muted(track.is_none());
        if let Some(id) = track.and_then(|t| self.player.audio_tracks().get(t).map(|t| t.id)) {
            self.player.select_audio_track(id);
        }
    }

    pub fn toggle(&mut self) {
        if self.player.is_playing() {
            self.player.pause();
            return;
        }
        let at = self.player.time();
        let kept = self.edit.kept(self.seconds);
        let end = kept.last().map_or(self.seconds, |k| k.1);
        if at >= end - 0.05 {
            self.player.seek(kept.first().map_or(0.0, |k| k.0));
        }
        self.sync();
        self.player.play();
    }

    /// Jumps over the cut parts while playing.
    pub fn follow(&self) {
        if !self.player.is_playing() || self.player.is_seeking() {
            return;
        }
        // The player may land a hair before the end of a cut. That is not inside it.
        if let Some(to) = self.edit.skip(self.player.time() + 0.02) {
            if to >= self.seconds - 0.05 {
                self.player.pause();
            } else {
                self.player.seek(to);
            }
        }
    }
}

fn make_copy(from: &Path, to: &Path, edit: &Edit, size: Size, progress: &Progress) -> Result<u64, String> {
    if let Some(folder) = to.parent() {
        std::fs::create_dir_all(folder).map_err(|e| format!("Recordy cannot use the folder {}: {e}", folder.display()))?;
    }
    export(from, to, edit, size.quality(), progress).map_err(|e| e.to_string())
}

fn copy_file(tx: &mut Tx, path: &Path) {
    tx.copy_rich(ClipboardContent::default().with_files([path.to_path_buf()]));
}
