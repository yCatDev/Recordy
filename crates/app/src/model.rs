//! The state that every window shows, and what the user can do with it.

use crate::geometry::{self, Grip, Rect};
use crate::keys::{self, Hook};
use crate::notices::{self, Notice};
use crate::store::{Action, Edits, Settings, Size};
use crate::ui::Ui;
use crate::videos::{self, Row, Video};
use crate::win;
use chrono::Local;
use recordy_engine::audio::Microphone;
use recordy_engine::{Edit, Finished, Options, Progress, Recorder, export};
use rune::{
    AppHandle, ClipboardContent, Color, DisplayTarget, MediaSource, OverlayHandle, OverlayInput, Player, ShortcutId, ThumbnailPrecision, Thumbnails,
    Tray, Tx,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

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
    /// What the user did, in order: a stroke, or `None` where everything was cleared.
    pub steps: Vec<Option<Stroke>>,
    undone: Vec<Option<Stroke>>,
    /// Whether the mouse is drawing the last stroke now.
    drawing: bool,
}

impl Ink {
    /// The strokes that can be seen.
    pub fn strokes(&self) -> impl Iterator<Item = &Stroke> {
        self.steps.rsplit(Option::is_none).next().unwrap_or_default().iter().flatten()
    }

    pub fn is_empty(&self) -> bool {
        self.strokes().next().is_none()
    }

    fn step(&mut self, step: Option<Stroke>) {
        self.undone.clear();
        self.steps.push(step);
    }

    pub fn start(&mut self, at: [f32; 2]) {
        let color = crate::ui::rgb(INKS[self.color].1);
        self.step(Some(Stroke { tool: self.tool, color, points: vec![at] }));
        self.drawing = true;
    }

    pub fn draw(&mut self, at: [f32; 2]) {
        // Undo may have taken the stroke away from under the mouse.
        if let Some(Some(stroke)) = self.steps.last_mut().filter(|_| self.drawing) {
            if stroke.tool != Tool::Pen {
                stroke.points.truncate(1);
            }
            stroke.points.push(at);
        }
    }

    pub fn finish(&mut self) {
        self.drawing = false;
    }

    fn undo(&mut self) {
        self.finish();
        self.undone.extend(self.steps.pop());
    }

    fn redo(&mut self) {
        self.finish();
        self.steps.extend(self.undone.pop());
    }

    /// Clears the screen. Undo brings the strokes back.
    fn clear(&mut self) {
        self.finish();
        if !self.is_empty() {
            self.step(None);
        }
    }

    /// Stops drawing and forgets everything.
    fn end(&mut self) {
        self.on = false;
        self.finish();
        self.steps.clear();
        self.undone.clear();
    }
}

/// A web copy that is being made. It goes on while every window is closed.
pub struct Job {
    pub original: PathBuf,
    web: PathBuf,
    edit: Edit,
    size: Size,
    /// The user asked for it in the list of videos. The first copy of a recording comes by itself.
    asked: bool,
    pub progress: Arc<Progress>,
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
    pub jobs: Vec<Job>,
    /// The user quit, and Recordy finishes the web copies first.
    quitting: bool,
    /// Notices that wait, so that they do not appear in a recording.
    held_back: Vec<Notice>,
    pub tray: Option<Tray>,
    pub microphones: Vec<Microphone>,
    /// The action whose new key the settings wait for.
    pub binding: Option<Action>,
    pub key_error: Option<String>,
    pub autostart: bool,
    pub handles: Option<Handles>,
    /// The keys that Windows gives to Recordy.
    keys: Vec<(Action, String, ShortcutId)>,
    /// The keys that another program has. The hook takes them before it.
    taken: Arc<Mutex<Vec<(Action, String)>>>,
    taker: Option<Hook>,
    /// Hears the new key that the settings wait for.
    listener: Option<Hook>,
}

pub const INKS: [(&str, u32); 4] = [("Red", 0xFF5445), ("Yellow", 0xFFD23F), ("Blue", 0x3D8BFF), ("White", 0xFFFFFF)];
pub const SPEEDS: [f64; 4] = [1.0, 1.5, 2.0, 4.0];
const STRIP: usize = 8;
/// The name of the notice that Recordy will quit.
const QUITTING: &str = "quitting";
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
            ink: Ink { on: false, tool: Tool::default(), color: 0, steps: Vec::new(), undone: Vec::new(), drawing: false },
            library: Library { videos: Vec::new(), rows: Vec::new(), pictures: HashMap::new(), opened: None, loaded: false, timeline: 0.0 },
            jobs: Vec::new(),
            quitting: false,
            held_back: Vec::new(),
            tray: None,
            microphones: Vec::new(),
            binding: None,
            key_error: None,
            autostart: false,
            handles: None,
            keys: Vec::new(),
            taken: Arc::default(),
            taker: None,
            listener: None,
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
        self.stay();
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
        self.ink.end();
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
            self.ink.finish();
            self.place_ink();
            self.bind_keys();
        }
    }

    /// Shows the drawing only while there is one, and lets the mouse through unless it draws.
    pub fn place_ink(&self) {
        let Some(handles) = &self.handles else { return };
        handles.ink.set_input(if self.ink.on { OverlayInput::Regions } else { OverlayInput::None });
        if self.shown && (self.ink.on || !self.ink.is_empty()) {
            handles.ink.show();
        } else {
            handles.ink.hide();
        }
    }

    // --- recording -------------------------------------------------------------------------

    /// The one key: record, stop, or make room for the next recording.
    pub fn record_key(&mut self) {
        match self.phase {
            Phase::Ready => self.record(),
            Phase::Live { .. } => self.stop(),
            Phase::Done { .. } | Phase::Failed { .. } | Phase::Making { original: Some(_), .. } => self.phase = Phase::Ready,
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
        let (folder, voice, sound, cursor) = (s.originals.clone(), s.voice, s.sound, s.cursor);
        let microphone = s.microphone.as_ref().map(|m| m.0.clone());
        let area = geometry::pixels(self.area, self.screen.origin, self.screen.scale);
        self.work(
            move || {
                std::fs::create_dir_all(&folder).map_err(|e| format!("Recordy cannot use the folder {}: {e}", folder.display()))?;
                let path = videos::new_name(&folder, Local::now());
                Recorder::start(Options { area, path, microphone, voice, sound, cursor }).map_err(|e| e.to_string())
            },
            |m, answer, _| {
                m.phase = match answer {
                    Ok(recorder) => {
                        // The switches may have moved while it started.
                        recorder.set_voice(m.settings.voice);
                        recorder.set_sound(m.settings.sound);
                        recorder.set_cursor(m.settings.cursor);
                        Phase::Live { recorder, paused: false }
                    }
                    Err(why) => Phase::Failed { why, original: None },
                };
                if m.quitting {
                    m.stop();
                    m.hide_frame();
                    m.quit_when_done();
                }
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

    pub fn toggle_cursor(&mut self) {
        self.settings.cursor = !self.settings.cursor;
        if let Phase::Live { recorder, .. } = &self.phase {
            recorder.set_cursor(self.settings.cursor);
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
        self.ink.end();
        self.place_ink();
        self.bind_keys();
        self.work(
            move || recorder.stop().map_err(|e| e.to_string()),
            move |m, answer, _| {
                match answer {
                    Ok(original) => m.make_web(original, progress),
                    Err(why) => m.phase = Phase::Failed { why, original: None },
                }
                m.held_back.drain(..).for_each(|n| notices::show(&n));
                m.quit_when_done();
            },
        );
    }

    /// Makes the first web copy of a new recording.
    fn make_web(&mut self, original: Finished, progress: Arc<Progress>) {
        let path = original.path.clone();
        self.phase = Phase::Making { original: Some(original), progress: progress.clone() };
        self.scan();
        self.start_job(path, Edit::default(), false, progress);
    }

    /// Closes the panel. The web copy goes on, and a notice tells when it is ready.
    pub fn close_panel(&mut self) {
        self.phase = Phase::Ready;
        self.hide_frame();
    }

    // --- web copies ------------------------------------------------------------------------

    fn start_job(&mut self, original: PathBuf, edit: Edit, asked: bool, progress: Arc<Progress>) {
        let (web, size) = (self.settings.web_copy(&original), self.settings.size);
        self.jobs.push(Job { original: original.clone(), web: web.clone(), edit: edit.clone(), size, asked, progress: progress.clone() });
        self.update_tray();
        let same = progress.clone();
        self.work(move || make_copy(&original, &web, &edit, size, &progress), move |m, answer, tx| m.end_job(&same, answer, tx));
    }

    fn end_job(&mut self, progress: &Arc<Progress>, answer: Result<u64, String>, tx: &mut Tx) {
        let Some(i) = self.jobs.iter().position(|j| Arc::ptr_eq(&j.progress, progress)) else { return };
        let job = self.jobs.remove(i);
        // Cancelled: the video is gone, or a newer copy of it is on its way.
        if job.progress.is_cancelled() {
            self.leave_panel(&job);
        } else {
            let copied = answer.is_ok() && (job.asked || self.settings.copy);
            if answer.is_ok() {
                self.edits.made(&job.original, &job.edit, job.size);
                self.edits.save();
            }
            if copied {
                copy_file(tx, &job.web);
            }
            if !self.tell_windows(&job, &answer) {
                self.tell(ready(&job, &answer, copied));
            }
        }
        self.update_tray();
        self.quit_when_done();
    }

    /// Shows the end of a job in the windows that wait for it. `false` when the user sees none.
    fn tell_windows(&mut self, job: &Job, answer: &Result<u64, String>) -> bool {
        let mut seen = false;
        if let Some(o) = self.library.opened.as_mut().filter(|o| job.asked && o.path == job.original) {
            o.saving = None;
            o.copied = answer.is_ok();
            o.error = answer.clone().err();
            seen = win::in_front();
        }
        let Some(original) = self.leave_panel(job) else { return seen };
        if !self.shown {
            return seen;
        }
        self.phase = match answer {
            Ok(bytes) => {
                let picture = self.picture(&job.web, original.seconds.min(1.0) / 2.0, 200);
                Phase::Done { original: original.path, web: job.web.clone(), bytes: [original.bytes, *bytes], picture }
            }
            Err(why) => Phase::Failed { why: why.clone(), original: Some(original.path) },
        };
        true
    }

    /// Makes the panel ready for a new recording if it shows this job. Gives the job's recording.
    fn leave_panel(&mut self, job: &Job) -> Option<Finished> {
        let Phase::Making { original: Some(original), progress } = &self.phase else { return None };
        if !Arc::ptr_eq(progress, &job.progress) {
            return None;
        }
        let original = original.clone();
        self.phase = Phase::Ready;
        Some(original)
    }

    fn tell(&mut self, notice: Notice) {
        // While the screen is recorded, a notice would be in the video.
        if matches!(self.phase, Phase::Starting | Phase::Live { .. }) {
            self.held_back.push(notice);
        } else {
            notices::show(&notice);
        }
    }

    // --- quitting --------------------------------------------------------------------------

    /// Whether quitting now would lose something.
    fn busy(&self) -> bool {
        !self.jobs.is_empty() || matches!(self.phase, Phase::Starting | Phase::Live { .. } | Phase::Making { original: None, .. })
    }

    /// Closes every window, and quits as soon as the web copies are ready. A second time quits
    /// at once.
    pub fn quit(&mut self, tx: &mut Tx) {
        self.stop();
        if self.quitting || !self.busy() {
            notices::remove(QUITTING);
            tx.quit();
            return;
        }
        self.quitting = true;
        self.hide_frame();
        if let Some(o) = &self.library.opened {
            o.player.pause();
        }
        if let Some(handles) = &self.handles {
            handles.app.close();
        }
        self.update_tray();
        notices::show(&Notice {
            name: QUITTING.into(),
            title: "Recordy is finishing the web copy",
            text: "Then it closes by itself.".into(),
            video: None,
        });
    }

    /// The user came back before Recordy quit.
    fn stay(&mut self) {
        if std::mem::take(&mut self.quitting) {
            notices::remove(QUITTING);
            self.update_tray();
        }
    }

    fn quit_when_done(&self) {
        if self.quitting && !self.busy() {
            // A moment for the clipboard and the notice to reach Windows.
            self.work(
                || std::thread::sleep(std::time::Duration::from_secs(1)),
                |m, (), tx| {
                    if m.quitting && !m.busy() {
                        notices::remove(QUITTING);
                        tx.quit();
                    }
                },
            );
        }
    }

    pub fn update_tray(&self) {
        let Some(tray) = &self.tray else { return };
        tray.set_menu(crate::tray_menu(&self.settings, self.quit_words()));
        tray.set_tooltip(if self.jobs.is_empty() { "Recordy" } else { "Recordy: making the web copy" });
    }

    fn quit_words(&self) -> &'static str {
        match (self.quitting, self.jobs.is_empty()) {
            (true, _) => "Quit now, without the web copy",
            (false, false) => "Quit when the web copy is ready",
            (false, true) => "Quit Recordy",
        }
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
        self.stay();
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
        let saving = self.jobs.iter().find(|j| j.asked && j.original == path && !j.progress.is_cancelled()).map(|j| j.progress.clone());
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
            saving,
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
        o.player.pause();
        o.marked = None;
        o.error = None;
        let (path, edit) = (o.path.clone(), o.edit.clone());
        // The first copy of a new recording may be on its way already.
        if let Some(job) = self.jobs.iter_mut().find(|j| j.original == path && j.edit == edit && j.size == size && !j.progress.is_cancelled()) {
            job.asked = true;
            o.saving = Some(job.progress.clone());
            return;
        }
        let progress = Arc::new(Progress::default());
        o.saving = Some(progress.clone());
        self.cancel_jobs(&path);
        self.start_job(path, edit, true, progress);
    }

    /// Stops making web copies of a video.
    fn cancel_jobs(&self, original: &Path) {
        self.jobs.iter().filter(|j| j.original == original).for_each(|j| j.progress.cancel());
    }

    /// Moves the open video and its web copy to the Recycle Bin.
    pub fn recycle(&mut self) {
        let Some(o) = self.library.opened.take_if(|o| o.saving.is_none()) else { return };
        let path = o.path.clone();
        // The player and the web copy that is being made hold the file open.
        drop(o);
        self.cancel_jobs(&path);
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
        self.wait_for_key(None);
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

    /// Waits for a new key for an action, or stops waiting.
    pub fn wait_for_key(&mut self, action: Option<Action>) {
        self.binding = action;
        self.key_error = None;
        self.listener = None;
        let (Some(handles), Some(action)) = (&self.handles, action) else { return };
        let app = handles.app.clone();
        self.listener = Hook::new(move |keys, down| {
            if down {
                return win::in_front();
            }
            // Only when the key is up again, or holding it would already use it.
            let keys = keys.to_string();
            app.update(move |ui, _| {
                let mut m = ui.0.borrow_mut();
                if m.binding == Some(action) {
                    m.bind(action, keys);
                }
                drop(m);
                ui.refresh();
            });
            true
        });
    }

    /// Whether an action can be used now. Other programs keep its key the rest of the time.
    fn needs_key(&self, action: Action) -> bool {
        match action {
            Action::Open => true,
            Action::Undo | Action::Redo => self.shown && self.ink.on,
            Action::Record | Action::Pause | Action::Draw | Action::Clear => self.shown,
        }
    }

    /// Takes the keys that are needed now, and gives back the others.
    pub fn bind_keys(&mut self) {
        let Some(handles) = &self.handles else { return };
        let app = &handles.app;
        let needed: Vec<_> = Action::ALL.into_iter().filter(|a| self.needs_key(*a)).map(|a| (a, self.settings.keys.get(a).to_string())).collect();
        self.keys.retain(|(action, keys, id)| {
            let keep = needed.iter().any(|n| n.0 == *action && n.1 == *keys);
            if !keep {
                app.unregister_shortcut(*id).ok();
            }
            keep
        });
        self.key_error = None;
        let mut taken = Vec::new();
        for (action, keys) in needed {
            if self.keys.iter().any(|k| k.0 == action) {
                continue;
            }
            let bound = keys.parse::<rune::Shortcut>().and_then(|keys| {
                app.register_shortcut(keys, move |ui, _| {
                    ui.0.borrow_mut().press(action);
                    ui.refresh();
                })
            });
            match bound {
                Ok(id) => self.keys.push((action, keys, id)),
                Err(_) if keys::can_hear(&keys) => taken.push((action, keys)),
                Err(e) => {
                    eprintln!("recordy: {keys}: {e}");
                    self.key_error = Some(format!("Windows did not give Recordy the key {}.", self.settings.keys.shown(action)));
                }
            }
        }
        let any = !taken.is_empty();
        *self.taken.lock().unwrap() = taken;
        if !any {
            self.taker = None;
        } else if self.taker.is_none() {
            let (app, taken) = (app.clone(), self.taken.clone());
            self.taker = Hook::new(move |keys, down| {
                let Some(action) = taken.lock().unwrap().iter().find(|t| t.1 == keys).map(|t| t.0) else { return false };
                if down {
                    app.update(move |ui, _| {
                        ui.0.borrow_mut().press(action);
                        ui.refresh();
                    });
                }
                true
            });
            if self.taker.is_none() {
                self.key_error = Some("Another program uses one of these keys, and Windows did not let Recordy have it.".into());
            }
        }
    }

    /// The keys, as people write them, that another program has asked for too.
    pub fn shared_keys(&self) -> Vec<String> {
        if self.taker.is_none() {
            return Vec::new();
        }
        self.taken.lock().unwrap().iter().map(|t| self.settings.keys.shown(t.0)).collect()
    }

    pub fn press(&mut self, action: Action) {
        match action {
            Action::Record => self.record_key(),
            Action::Pause => self.toggle_pause(),
            Action::Draw => self.toggle_ink(),
            Action::Undo => self.ink.undo(),
            Action::Redo => self.ink.redo(),
            Action::Clear => self.ink.clear(),
            Action::Open => self.show_frame(),
        }
        if matches!(action, Action::Undo | Action::Redo | Action::Clear) {
            self.place_ink();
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

/// What to say when a web copy ends and no window shows it.
fn ready(job: &Job, answer: &Result<u64, String>, copied: bool) -> Notice {
    let name = job.original.file_stem().unwrap_or_default().to_string_lossy();
    let (title, text, web) = match answer {
        Ok(bytes) => {
            let next = if copied { "\nCopied. Press Ctrl+V in the chat." } else { "" };
            ("The web copy is ready", format!("{name}, {}{next}", videos::megabytes(*bytes)), Some(job.web.clone()))
        }
        Err(why) => ("The web copy was not made", format!("{name}\n{why} The original is saved."), None),
    };
    Notice { name: format!("copy {name}"), title, text, video: Some((job.original.clone(), web)) }
}

fn copy_file(tx: &mut Tx, path: &Path) {
    tx.copy_rich(ClipboardContent::default().with_files([path.to_path_buf()]));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ink() -> Ink {
        Ink { on: true, tool: Tool::Pen, color: 0, steps: Vec::new(), undone: Vec::new(), drawing: false }
    }

    fn stroke(ink: &mut Ink, x: f32) {
        ink.start([x, 0.0]);
        ink.draw([x, 1.0]);
        ink.finish();
    }

    fn seen(ink: &Ink) -> Vec<f32> {
        ink.strokes().map(|s| s.points[0][0]).collect()
    }

    #[test]
    fn undo_and_redo_walk_through_strokes_and_clearing() {
        let mut ink = ink();
        stroke(&mut ink, 1.0);
        stroke(&mut ink, 2.0);
        ink.clear();
        ink.clear();
        assert!(ink.is_empty());
        stroke(&mut ink, 3.0);
        assert_eq!(seen(&ink), [3.0]);
        ink.undo();
        assert!(ink.is_empty());
        ink.undo();
        assert_eq!(seen(&ink), [1.0, 2.0]);
        ink.undo();
        assert_eq!(seen(&ink), [1.0]);
        for _ in 0..5 {
            ink.redo();
        }
        assert_eq!(seen(&ink), [3.0]);
        for _ in 0..9 {
            ink.undo();
        }
        assert!(ink.is_empty());
        stroke(&mut ink, 4.0);
        ink.redo();
        assert_eq!(seen(&ink), [4.0], "a new stroke leaves nothing to redo");
    }

    #[test]
    fn undo_under_a_moving_mouse_does_not_change_the_stroke_before() {
        let mut ink = ink();
        stroke(&mut ink, 1.0);
        ink.start([2.0, 0.0]);
        ink.undo();
        ink.draw([9.0, 9.0]);
        ink.finish();
        assert_eq!(seen(&ink), [1.0]);
        assert_eq!(ink.strokes().next().unwrap().points.len(), 2);
    }
}
