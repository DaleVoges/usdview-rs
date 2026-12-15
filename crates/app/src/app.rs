use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Key, KeyboardShortcut, Modifiers};
use usd_core::{
    Layers, OpenOptions, PrimDetails, PrimFilter, Stage, StageBackend, StageInfo, TimeCode,
};

use crate::inspector::{self, InspectorState};
use crate::tree::{self, TreeState};
use crate::viewport::{self, ViewportState};

const OPEN: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::O);
const SETTINGS: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Comma);
const RELOAD: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::R);
const FIND: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::F);
const USD_EXTENSIONS: [&str; 4] = ["usd", "usda", "usdc", "usdz"];

/// Something a panel asked for, applied after the frame's UI is drawn.
pub enum Action {
    Select(String),
    /// Expand the tree down to a prim, select it and scroll to it.
    Reveal(String),
    Load(String),
    Unload(String),
    /// Show (true) or hide a prim; a session-only edit.
    SetVisible(String, bool),
    /// Activate (true) or deactivate a prim; a session-only edit.
    SetActive(String, bool),
    /// Undo every hide and deactivate.
    ClearViewEdits,
    ClearSelection,
}

/// How the app was started (command line).
#[derive(Default)]
pub struct StartOptions {
    /// One file, or several to layer into a scene (strongest first).
    pub files: Vec<PathBuf>,
    pub load_payloads: bool,
    pub select: Option<String>,
    pub renderer: Option<String>,
    pub camera: Option<String>,
    /// Just the viewport and time bar: for quick looks and embedding in other apps.
    pub viewer_only: bool,
    /// What the renderer config set up, for the Help menu.
    pub renderer_notes: Vec<String>,
    /// The renderer config the app started with, for Settings.
    pub renderer_config: Option<PathBuf>,
    /// Free camera to start with (see relaunch.rs).
    pub view: Option<[f64; 6]>,
}

/// Applied to a document once its stage has opened.
#[derive(Default)]
struct OpenRequest {
    select: Option<String>,
    renderer: Option<String>,
    camera: Option<String>,
    /// Keep the camera, frame and tree of the document being replaced: the
    /// same scene with its layers changed.
    keep_view: bool,
    view: Option<[f64; 6]>,
}

/// Which bars are showing. F11 hides them all for a clean view.
#[derive(Clone, Copy, PartialEq)]
struct Bars {
    menu: bool,
    toolbar: bool,
    hud: bool,
    timeline: bool,
    status: bool,
    tree: bool,
    inspector: bool,
    scene: bool,
}

impl Bars {
    const ALL: Bars =
        Bars { menu: true, toolbar: true, hud: true, timeline: true, status: true, tree: true, inspector: true, scene: false };
    const NONE: Bars =
        Bars { menu: false, toolbar: false, hud: false, timeline: false, status: false, tree: false, inspector: false, scene: false };
}

/// The camera a shot is meant to be seen through: the first with "cam" in
/// its name (shot cameras), else the first one.
fn shot_camera(cameras: Vec<String>) -> Option<String> {
    let named = |c: &String| c.rsplit('/').next().unwrap_or("").to_ascii_lowercase().contains("cam");
    cameras.iter().find(|c| named(c)).or(cameras.first()).cloned()
}

/// What to do with files dropped on an open scene.
enum DropChoice {
    OnTop,
    Underneath,
    Open,
    Cancel,
}

/// A file name for display, or the whole path if it has none.
fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into())
}

fn is_usd(path: &Path) -> bool {
    path.extension().is_some_and(|e| USD_EXTENSIONS.iter().any(|u| e.eq_ignore_ascii_case(u)))
}

/// What the open thread hands over.
struct Opened {
    stage: Box<dyn Stage>,
    /// The whole scene's, for framing.
    bounds: Option<usd_core::Bounds>,
    /// Whether anything has proxy geometry; if not, render is shown.
    has_proxy: bool,
    /// For an animated stage: the camera to look through (viewer mode).
    shot_camera: Option<String>,
}

/// A stage being opened on a background thread.
struct Opening {
    /// One file, or the layers of a scene (strongest first).
    paths: Vec<PathBuf>,
    load_payloads: bool,
    started: Instant,
    request: OpenRequest,
    result: mpsc::Receiver<usd_core::Result<Opened>>,
}

pub struct App {
    backend: Arc<dyn StageBackend>,
    backend_name: String,
    load_payloads: bool,
    filter: PrimFilter,
    doc: Option<Document>,
    opening: Option<Opening>,
    error: Option<String>,
    bars: Bars,
    /// Bars to bring back when F11 ends the clean view.
    bars_before_clean: Option<Bars>,
    /// The bars F11 goes back to: none, or the timeline for an animated
    /// stage opened in viewer mode.
    clean_bars: Bars,
    /// Files dropped on an open scene, waiting for "add or open?".
    dropped: Option<Vec<PathBuf>>,
    renderer_notes: Vec<String>,
    settings: crate::settings::SettingsWindow,
    /// A new viewer was started in this one's place.
    closing: bool,
    /// Started on the first frame: ends the process if the window is destroyed.
    window_watch: bool,
    /// Viewer mode's window is small: maximize it the first time F11 brings
    /// the full layout back.
    grow_on_restore: bool,
}

/// One open stage and everything the UI shows about it.
pub struct Document {
    /// The file opened; for a scene, its strongest layer.
    pub path: PathBuf,
    /// A scene's layers, strongest first; empty when one file was opened.
    pub scene: Vec<PathBuf>,
    pub stage: Box<dyn Stage>,
    pub info: StageInfo,
    pub layers: Result<Layers, String>,
    pub tree: TreeState,
    pub inspector: InspectorState,
    pub selection: Option<String>,
    pub details: Option<Result<PrimDetails, String>>,
    details_dirty: bool,
    /// Current frame; whole frames while playing or scrubbing.
    pub frame: f64,
    pub use_default_time: bool,
    /// Playback range, initially the stage's.
    pub play_start: f64,
    pub play_end: f64,
    pub playing: bool,
    /// Fraction of a frame carried between UI frames while playing.
    play_carry: f64,
    pub viewport: ViewportState,
    /// Bumped whenever the stage changes (reload, load/unload), so the
    /// viewport knows to re-render.
    pub stage_generation: u64,
}

impl Document {
    fn new(mut paths: Vec<PathBuf>, stage: Box<dyn Stage>) -> Self {
        let path = paths.first().cloned().unwrap_or_default();
        if paths.len() < 2 {
            paths.clear();
        }
        let info = stage.info();
        let layers = stage.layers().map_err(|e| e.to_string());
        let use_default_time = !info.has_animation_range();
        let frame = info.start_time;
        let mut tree = TreeState::default();
        if !info.default_prim.is_empty() {
            tree.expanded.insert(format!("/{}", info.default_prim));
        }
        Self {
            path,
            scene: paths,
            play_start: info.start_time,
            play_end: info.end_time.max(info.start_time),
            stage,
            info,
            layers,
            tree,
            inspector: InspectorState::default(),
            selection: None,
            details: None,
            details_dirty: false,
            frame,
            use_default_time,
            playing: false,
            play_carry: 0.0,
            viewport: ViewportState::default(),
            stage_generation: 0,
        }
    }

    /// The files making up the stage, strongest first.
    pub fn files(&self) -> Vec<PathBuf> {
        if self.scene.is_empty() { vec![self.path.clone()] } else { self.scene.clone() }
    }

    pub fn time(&self) -> TimeCode {
        if self.use_default_time {
            TimeCode::Default
        } else {
            TimeCode::Frame(self.frame)
        }
    }

    pub fn select(&mut self, path: Option<String>) {
        if self.selection != path {
            self.selection = path;
            self.inspector.selected_property = None;
            self.details_dirty = true;
        }
    }

    pub fn time_changed(&mut self) {
        self.details_dirty = true;
    }

    pub fn set_frame(&mut self, frame: f64) {
        let frame = frame.round();
        if self.use_default_time || frame != self.frame {
            self.use_default_time = false;
            self.frame = frame;
            self.time_changed();
        }
    }

    fn fps(&self) -> f64 {
        if self.info.frames_per_second > 0.0 { self.info.frames_per_second } else { 24.0 }
    }

    fn refresh_details(&mut self) {
        if !self.details_dirty {
            return;
        }
        self.details_dirty = false;
        self.details = self
            .selection
            .as_ref()
            .map(|p| self.stage.prim(p, self.time()).map_err(|e| e.to_string()));
    }

    /// Runs a stage write while no render is reading the stage.
    pub fn write_stage(&mut self, write: impl FnOnce(&mut dyn Stage) -> usd_core::Result<()>) -> Result<(), String> {
        let result = {
            let _no_render = self.viewport.stage_lock();
            write(self.stage.as_mut()).map_err(|e| e.to_string())
        };
        self.after_stage_change();
        result
    }

    /// Re-read everything derived from the stage, keeping selection and expansion.
    fn after_stage_change(&mut self) {
        self.info = self.stage.info();
        self.layers = self.stage.layers().map_err(|e| e.to_string());
        self.tree.invalidate();
        self.details_dirty = true;
        self.stage_generation += 1;
    }

    /// Steps whole frames at the stage's frame rate, looping over the
    /// playback range. Frames the renderer can't keep up with are skipped.
    fn advance_playback(&mut self, ctx: &egui::Context) {
        if !self.playing {
            return;
        }
        let (start, end) = (self.play_start, self.play_end.max(self.play_start));
        if end <= start {
            self.playing = false;
            return;
        }
        let dt = ctx.input(|i| i.unstable_dt).min(0.25) as f64;
        self.play_carry += dt * self.fps();
        let steps = self.play_carry.floor();
        if steps >= 1.0 {
            self.play_carry -= steps;
            let mut frame = if self.use_default_time { start } else { self.frame } + steps;
            if frame > end || frame < start {
                frame = start + (frame - start).rem_euclid(end - start + 1.0);
            }
            self.set_frame(frame);
        }
        let frame_time = Duration::from_secs_f64((1.0 - self.play_carry) / self.fps());
        ctx.request_repaint_after(frame_time.min(Duration::from_millis(40)));
    }
}

impl App {
    pub fn new(start: StartOptions) -> Self {
        let backend: Arc<dyn StageBackend> = Arc::new(usd_openusd::OpenUsdBackend);
        let mut app = Self {
            backend_name: backend.name(),
            backend,
            load_payloads: start.load_payloads,
            filter: PrimFilter::default(),
            doc: None,
            opening: None,
            error: None,
            // Viewer mode (embedding, quick looks): just the image; the
            // right-click menu has the controls and F11 brings the full app
            // (maximizing the small window to make room).
            bars: if start.viewer_only { Bars::NONE } else { Bars::ALL },
            bars_before_clean: start.viewer_only.then_some(Bars::ALL),
            clean_bars: Bars::NONE,
            grow_on_restore: start.viewer_only,
            dropped: None,
            closing: false,
            window_watch: false,
            settings: crate::settings::SettingsWindow::new(start.renderer_config, start.renderer_notes.clone()),
            renderer_notes: start.renderer_notes,
        };
        if !start.files.is_empty() {
            let request =
                OpenRequest { select: start.select, renderer: start.renderer, camera: start.camera, keep_view: false, view: start.view };
            app.open_files(start.files, app.load_payloads, request);
        }
        app
    }

    /// Starts opening a stage in the background; the current one stays up
    /// until it's ready.
    fn open(&mut self, path: &Path, load_payloads: bool, request: OpenRequest) {
        self.open_files(vec![path.to_path_buf()], load_payloads, request);
    }

    /// Opens one file, or several layered into a scene (strongest first).
    fn open_files(&mut self, paths: Vec<PathBuf>, load_payloads: bool, request: OpenRequest) {
        if paths.is_empty() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let backend = self.backend.clone();
        let files = paths.clone();
        std::thread::Builder::new()
            .name("usdview-rs open".into())
            .spawn(move || {
                let options = OpenOptions { load_payloads };
                let stage = if files.len() == 1 {
                    backend.open(&files[0], &options)
                } else {
                    backend.open_layers(&files, &options)
                };
                // The whole scene's bounds, for framing: seconds on a big set,
                // so here rather than on the UI thread. At the time the
                // document starts on (see Document::new).
                let stage = stage.map(|stage| {
                    let info = stage.info();
                    let time = if info.has_animation_range() {
                        usd_core::TimeCode::Frame(info.start_time)
                    } else {
                        usd_core::TimeCode::Default
                    };
                    let bounds = stage.bounds("/", time).ok().flatten();
                    // Proxy is the default; a file without any (many assets
                    // only have render geometry) would show nothing.
                    let has_proxy = stage.has_purpose("proxy").unwrap_or(true);
                    let shot_camera = if info.has_animation_range() {
                        shot_camera(stage.cameras().unwrap_or_default())
                    } else {
                        None
                    };
                    Opened { stage, bounds, has_proxy, shot_camera }
                });
                let _ = tx.send(stage);
            })
            .expect("spawn open thread");
        if paths.len() > 1 {
            self.bars.scene = true;
        }
        self.opening = Some(Opening {
            paths,
            load_payloads,
            started: Instant::now(),
            request,
            result: rx,
        });
    }

    fn poll_opening(&mut self, ctx: &egui::Context) {
        let Some(opening) = &self.opening else { return };
        match opening.result.try_recv() {
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.error = Some(format!("Opening {} failed: the loader stopped.", opening.paths[0].display()));
                self.opening = None;
            }
            Ok(result) => {
                let opening = self.opening.take().expect("checked above");
                match result {
                    Ok(Opened { stage, bounds, has_proxy, shot_camera }) => {
                        let mut doc = Document::new(opening.paths, stage);
                        doc.viewport.scene_bounds = bounds;
                        if !has_proxy {
                            doc.viewport.settings.show_proxy = false;
                            doc.viewport.settings.show_render = true;
                        }
                        if let Some(path) = opening.request.select {
                            doc.tree.reveal(&path);
                            doc.select(Some(path));
                        }
                        doc.viewport.requested_renderer = opening.request.renderer;
                        doc.viewport.scene_camera = opening.request.camera;
                        if let Some([x, y, z, distance, yaw, pitch]) = opening.request.view {
                            let c = &mut doc.viewport.camera;
                            c.target = [x, y, z];
                            c.distance = distance;
                            c.yaw = yaw;
                            c.pitch = pitch;
                            doc.viewport.pending_frame = None;
                        }
                        if let Some(old) = &self.doc {
                            // Keep the look the user set up.
                            doc.viewport.settings = old.viewport.settings.clone();
                            if doc.viewport.requested_renderer.is_none() {
                                doc.viewport.requested_renderer = Some(old.viewport.renderer().to_string());
                            }
                            if opening.request.keep_view {
                                // Same scene, layers changed: stay where we were.
                                doc.viewport.camera = old.viewport.camera.clone();
                                doc.viewport.scene_camera = old.viewport.scene_camera.clone();
                                doc.viewport.pending_frame = None;
                                doc.tree.expanded = old.tree.expanded.clone();
                                if !old.use_default_time && doc.info.has_animation_range() {
                                    doc.frame = old.frame;
                                    doc.use_default_time = false;
                                }
                            }
                        }
                        // Viewer mode, first file: a shot or animation opens
                        // ready to scrub, through its camera (review).
                        if self.doc.is_none() && self.bars == Bars::NONE && doc.info.has_animation_range() {
                            self.clean_bars = Bars { timeline: true, ..Bars::NONE };
                            self.bars = self.clean_bars;
                            if doc.viewport.scene_camera.is_none() {
                                doc.viewport.scene_camera = shot_camera;
                            }
                        }
                        self.doc = Some(doc);
                        self.error = None;
                    }
                    Err(e) => {
                        let what = opening.paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\n");
                        self.error = Some(format!("Could not open {what}:\n{e}"));
                    }
                }
            }
        }
    }

    fn opening_window(&mut self, ctx: &egui::Context) {
        let Some(opening) = &self.opening else { return };
        let name = match opening.paths.as_slice() {
            [one] => file_name(one),
            many => format!("a scene of {} layers", many.len()),
        };
        let elapsed = opening.started.elapsed().as_secs_f32();
        let mut open_unloaded = false;
        egui::Window::new("Opening")
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.set_min_width(380.0);
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(22.0));
                    ui.vertical(|ui| {
                        ui.strong(format!("Opening {name}"));
                        let payloads = if opening.load_payloads { "with payloads" } else { "without payloads" };
                        ui.weak(format!("{payloads}  ·  {elapsed:.1} s"));
                    });
                });
                if opening.load_payloads && elapsed > 3.0 {
                    ui.separator();
                    ui.label("Big shots load faster without payloads; load the parts you need from the tree.");
                    open_unloaded = ui.button("Open without payloads instead").clicked();
                }
            });
        if open_unloaded {
            // The first load can't be cancelled; it finishes and is dropped.
            let opening = self.opening.take().expect("checked above");
            self.open_files(opening.paths, false, opening.request);
        }
    }

    fn open_dialog(&mut self, load_payloads: bool) {
        let mut dialog = rfd::FileDialog::new()
            .add_filter("USD", &["usd", "usda", "usdc", "usdz"])
            .add_filter("All files", &["*"]);
        if let Some(dir) = self.doc.as_ref().and_then(|d| d.path.parent()) {
            dialog = dialog.set_directory(dir);
        }
        if let Some(path) = dialog.pick_file() {
            self.open(&path, load_payloads, OpenRequest::default());
        }
    }

    /// Layers files into the open scene (or opens them if nothing is open).
    fn add_layers(&mut self, new: Vec<PathBuf>, on_top: bool) {
        let Some(doc) = &self.doc else {
            self.open_files(new, self.load_payloads, OpenRequest::default());
            return;
        };
        let mut files = doc.files();
        files.retain(|f| !new.contains(f));
        if on_top {
            files.splice(0..0, new);
        } else {
            files.extend(new);
        }
        self.set_scene(files);
    }

    /// Rebuilds the scene from these layers, keeping the view.
    fn set_scene(&mut self, files: Vec<PathBuf>) {
        let Some(doc) = &self.doc else { return };
        if files.is_empty() || files == doc.files() {
            return;
        }
        let request = OpenRequest { select: doc.selection.clone(), keep_view: true, ..Default::default() };
        self.open_files(files, self.load_payloads, request);
        self.bars.scene = true;
    }

    fn add_layer_dialog(&mut self) {
        let mut dialog = rfd::FileDialog::new()
            .set_title("Add layers (on top)")
            .add_filter("USD", &USD_EXTENSIONS)
            .add_filter("All files", &["*"]);
        if let Some(dir) = self.doc.as_ref().and_then(|d| d.path.parent()) {
            dialog = dialog.set_directory(dir);
        }
        if let Some(paths) = dialog.pick_files() {
            self.add_layers(paths, true);
        }
    }

    fn save_scene_dialog(&mut self) {
        let Some(doc) = &self.doc else { return };
        let mut dialog = rfd::FileDialog::new().add_filter("USD (text)", &["usda"]).set_file_name("scene.usda");
        if let Some(dir) = doc.path.parent() {
            dialog = dialog.set_directory(dir);
        }
        if let Some(path) = dialog.save_file() {
            if let Err(e) = doc.stage.export_root(&path) {
                self.error = Some(format!("Could not save the scene:\n{e}"));
            }
        }
    }

    fn reload(&mut self) {
        if let Some(doc) = self.doc.as_mut() {
            if let Err(e) = doc.write_stage(|s| s.reload()) {
                self.error = Some(format!("Reload failed:\n{e}"));
            }
        }
    }

    fn apply(&mut self, actions: Vec<Action>) {
        let Some(doc) = self.doc.as_mut() else { return };
        for action in actions {
            match action {
                Action::Select(path) => doc.select(Some(path)),
                Action::ClearSelection => doc.select(None),
                Action::Reveal(path) => {
                    doc.tree.reveal(&path);
                    doc.select(Some(path));
                }
                Action::Load(path) | Action::Unload(path) if path.is_empty() => {}
                Action::Load(path) => {
                    if let Err(e) = doc.write_stage(|s| s.load(&path)) {
                        self.error = Some(format!("Load {path} failed:\n{e}"));
                    }
                }
                Action::Unload(path) => {
                    if let Err(e) = doc.write_stage(|s| s.unload(&path)) {
                        self.error = Some(format!("Unload {path} failed:\n{e}"));
                    }
                }
                Action::SetVisible(path, visible) => {
                    if let Err(e) = doc.write_stage(|s| s.set_visible(&path, visible)) {
                        self.error = Some(format!("Could not change the visibility of {path}:\n{e}"));
                    }
                }
                Action::SetActive(path, active) => {
                    if let Err(e) = doc.write_stage(|s| s.set_active(&path, active)) {
                        self.error = Some(format!("Could not {} {path}:\n{e}", if active { "load" } else { "unload" }));
                    }
                }
                Action::ClearViewEdits => {
                    if let Err(e) = doc.write_stage(|s| s.clear_view_edits()) {
                        self.error = Some(format!("Reset failed:\n{e}"));
                    }
                }
            }
        }
    }

    fn handle_input(&mut self, ctx: &egui::Context) {
        if ctx.input_mut(|i| i.consume_shortcut(&SETTINGS)) {
            self.settings.open = !self.settings.open;
        }
        if ctx.input_mut(|i| i.consume_shortcut(&OPEN)) {
            self.open_dialog(self.load_payloads);
        }
        if ctx.input_mut(|i| i.consume_shortcut(&RELOAD) || i.consume_key(Modifiers::NONE, Key::F5)) {
            self.reload();
        }
        if ctx.input_mut(|i| i.consume_shortcut(&FIND)) {
            if let Some(doc) = self.doc.as_mut() {
                doc.tree.focus_find = true;
            }
        }
        let mut dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
        if dropped.iter().any(|p| is_usd(p)) {
            dropped.retain(|p| is_usd(p));
        }
        if !dropped.is_empty() {
            if self.doc.is_some() {
                self.dropped = Some(dropped);
            } else {
                self.open_files(dropped, self.load_payloads, OpenRequest::default());
            }
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F11)) {
            self.toggle_clean_view(ctx);
        }
        // Timeline keys, when no text field has focus.
        if let Some(doc) = self.doc.as_mut() {
            if !ctx.egui_wants_keyboard_input() && doc.info.has_animation_range() {
                let (left, right, space) = ctx.input(|i| {
                    (i.key_pressed(Key::ArrowLeft), i.key_pressed(Key::ArrowRight), i.key_pressed(Key::Space))
                });
                if left {
                    doc.playing = false;
                    doc.set_frame(doc.frame - 1.0);
                }
                if right {
                    doc.playing = false;
                    doc.set_frame(doc.frame + 1.0);
                }
                if space {
                    doc.playing = !doc.playing;
                }
            }
        }
        // H hides or shows the selected prim.
        let mut toggle = None;
        if let Some(doc) = self.doc.as_ref() {
            if !ctx.egui_wants_keyboard_input() && ctx.input(|i| i.key_pressed(Key::H) && i.modifiers.is_none()) {
                if let Some(path) = &doc.selection {
                    let hidden = doc.tree.summary(path).is_some_and(|p| p.visibility == "invisible");
                    toggle = Some(Action::SetVisible(path.clone(), hidden));
                }
            }
        }
        if let Some(action) = toggle {
            self.apply(vec![action]);
        }
    }

    /// F11: hide every bar and panel, or bring back what was showing.
    /// Starts a new viewer on the same files, view and selection, and closes
    /// this one: on this build (`renderer` None, after Settings changes) or on
    /// the other USD build that `renderer` needs.
    fn restart(&mut self, renderer: Option<String>) {
        let mut launch = crate::relaunch::Launch { files: Vec::new(), renderer: None, select: None, camera: None, view: None };
        if let Some(doc) = &self.doc {
            let c = &doc.viewport.camera;
            launch.files = doc.files();
            launch.select = doc.selection.clone();
            launch.camera = doc.viewport.scene_camera.clone();
            launch.view = Some([c.target[0], c.target[1], c.target[2], c.distance, c.yaw, c.pitch]);
            launch.renderer = Some(doc.viewport.renderer().to_string());
        }
        let result = match &renderer {
            None => crate::relaunch::restart_same(&launch),
            Some(id) => {
                launch.renderer = Some(id.clone());
                usd_openusd::other_usd_renderers()
                    .into_iter()
                    .find(|o| &o.id == id)
                    .ok_or_else(|| format!("{id} is not set up in the renderer config"))
                    .and_then(|o| crate::relaunch::target_for(&o))
                    .and_then(|t| crate::relaunch::start_on(&t, &launch))
            }
        };
        match result {
            Ok(()) => self.closing = true,
            Err(e) => self.error = Some(e),
        }
    }

    fn toggle_clean_view(&mut self, ctx: &egui::Context) {
        match self.bars_before_clean.take() {
            Some(before) => {
                self.bars = before;
                if std::mem::take(&mut self.grow_on_restore) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
                }
            }
            None => {
                self.bars_before_clean = Some(self.bars);
                self.bars = self.clean_bars;
            }
        }
    }

    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        let mut reset = false;
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui.add(egui::Button::new("Open...").shortcut_text(ui.ctx().format_shortcut(&OPEN))).clicked() {
                    self.open_dialog(self.load_payloads);
                }
                if ui.button("Open without payloads...").on_hover_text("Fast for big shots: load parts from the tree").clicked() {
                    self.open_dialog(false);
                }
                ui.separator();
                if ui.add_enabled(self.doc.is_some(), egui::Button::new("Add layers..."))
                    .on_hover_text("Layer USD files into this scene, on top (or drop them on the window)")
                    .clicked()
                {
                    self.add_layer_dialog();
                }
                let is_scene = self.doc.as_ref().is_some_and(|d| !d.scene.is_empty());
                if ui.add_enabled(is_scene, egui::Button::new("Save scene as...")).on_hover_text("Write a .usda that sublayers these files").clicked() {
                    self.save_scene_dialog();
                }
                ui.separator();
                let reload = egui::Button::new("Reload").shortcut_text(ui.ctx().format_shortcut(&RELOAD));
                if ui.add_enabled(self.doc.is_some(), reload).clicked() {
                    self.reload();
                }
                ui.separator();
                ui.checkbox(&mut self.load_payloads, "Load payloads when opening");
                ui.separator();
                if ui.add(egui::Button::new("Settings...").shortcut_text(ui.ctx().format_shortcut(&SETTINGS))).on_hover_text("Where render engines are installed").clicked() {
                    self.settings.open = true;
                    ui.close();
                }
                ui.separator();
                if ui.button("Quit").clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button("Show", |ui| {
                let before = self.filter;
                ui.checkbox(&mut self.filter.inactive, "Inactive prims");
                ui.checkbox(&mut self.filter.undefined, "Undefined prims (overs)");
                ui.checkbox(&mut self.filter.abstract_prims, "Abstract prims (classes)");
                ui.checkbox(&mut self.filter.instance_proxies, "Instance proxies");
                if before != self.filter {
                    if let Some(doc) = self.doc.as_mut() {
                        doc.tree.invalidate();
                    }
                }
            });
            ui.menu_button("View", |ui| {
                ui.checkbox(&mut self.bars.tree, "Prim tree");
                ui.checkbox(&mut self.bars.inspector, "Inspector");
                ui.checkbox(&mut self.bars.scene, "Scene layers");
                ui.separator();
                ui.checkbox(&mut self.bars.toolbar, "Viewport toolbar");
                ui.checkbox(&mut self.bars.hud, "Heads-up display");
                ui.checkbox(&mut self.bars.timeline, "Timeline");
                ui.checkbox(&mut self.bars.status, "Status bar");
                ui.separator();
                if ui.add_enabled(self.doc.is_some(), egui::Button::new("Reset hidden and unloaded prims"))
                    .on_hover_text("Undo every hide and unload made in this session")
                    .clicked()
                {
                    reset = true;
                }
                ui.separator();
                if ui.add(egui::Button::new("Hide everything").shortcut_text("F11")).on_hover_text("Just the image; F11 brings it all back").clicked() {
                    self.toggle_clean_view(ui.ctx());
                }
            });
            ui.menu_button("Help", |ui| {
                ui.label(format!("USD backend: {}", self.backend_name));
                ui.separator();
                ui.label("Renderer config:");
                if self.renderer_notes.is_empty() {
                    ui.weak("none found");
                }
                for note in &self.renderer_notes {
                    ui.weak(note);
                }
                ui.separator();
                ui.weak("Viewport: drag to tumble, middle-drag to pan, right-drag or wheel to dolly,");
                ui.weak("click to select, F frames the selection, A frames everything.");
                ui.weak("Timeline: Space plays and stops, Left / Right step a frame.");
                ui.weak("F11 hides every bar and panel, and brings them back.");
                ui.weak("Drop USD files on the window to layer them into the scene.");
                ui.weak("H hides or shows the selected prim; right-click a prim to unload it.");
            });
        });
        if reset {
            self.apply(vec![Action::ClearViewEdits]);
        }
    }

    /// Playback controls and a full-width scrub bar, under the viewport.
    fn timeline(ui: &mut egui::Ui, doc: &mut Document) {
        let animated = doc.info.has_animation_range();
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.add_enabled_ui(animated, |ui| {
                if ui.button("|<").on_hover_text("First frame").clicked() {
                    doc.set_frame(doc.play_start);
                }
                if ui.button("<").on_hover_text("Previous frame (Left)").clicked() {
                    doc.playing = false;
                    doc.set_frame(doc.frame - 1.0);
                }
                let play = if doc.playing { "Stop" } else { "Play" };
                if ui.add(egui::Button::new(play).min_size(egui::vec2(48.0, 0.0))).on_hover_text("Space").clicked() {
                    doc.playing = !doc.playing;
                    doc.play_carry = 0.0;
                    if doc.playing && (doc.use_default_time || doc.frame >= doc.play_end) {
                        doc.set_frame(doc.play_start);
                    }
                }
                if ui.button(">").on_hover_text("Next frame (Right)").clicked() {
                    doc.playing = false;
                    doc.set_frame(doc.frame + 1.0);
                }
                if ui.button(">|").on_hover_text("Last frame").clicked() {
                    doc.set_frame(doc.play_end);
                }
                ui.separator();
                ui.add(egui::DragValue::new(&mut doc.play_start).speed(1.0).max_decimals(0))
                    .on_hover_text("Playback start");
            });

            // Everything right of the scrub bar, laid out from the right edge.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut default_time = doc.use_default_time;
                if ui.checkbox(&mut default_time, "Default").on_hover_text("Show default (unanimated) values").changed() {
                    doc.use_default_time = default_time;
                    doc.playing = false;
                    doc.time_changed();
                }
                ui.weak(format!("{} fps", doc.fps()));
                let mut frame = doc.frame;
                if ui.add(egui::DragValue::new(&mut frame).speed(0.25).max_decimals(0).prefix("frame ")).changed() {
                    doc.playing = false;
                    doc.set_frame(frame);
                }
                ui.separator();
                ui.add_enabled_ui(animated, |ui| {
                    ui.add(egui::DragValue::new(&mut doc.play_end).speed(1.0).max_decimals(0))
                        .on_hover_text("Playback end");
                });
                // The scrub bar takes whatever width is left.
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.spacing_mut().slider_width = ui.available_width().max(60.0);
                    let range = doc.play_start..=doc.play_end.max(doc.play_start + 1.0);
                    let mut frame = doc.frame;
                    let slider = egui::Slider::new(&mut frame, range).step_by(1.0).show_value(false);
                    let response = ui.add_enabled(animated, slider);
                    if response.changed() {
                        doc.playing = false;
                        doc.set_frame(frame);
                    }
                });
            });
        });
        doc.play_start = doc.play_start.round();
        doc.play_end = doc.play_end.round().max(doc.play_start);
        ui.add_space(2.0);
    }

    fn status_bar(&self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.weak(&self.backend_name);
            if let Some(doc) = &self.doc {
                ui.separator();
                if doc.scene.is_empty() {
                    ui.label(doc.path.display().to_string());
                } else {
                    let names: Vec<String> = doc.scene.iter().map(|p| file_name(p)).collect();
                    ui.label(format!("Scene: {}", names.join(" over ")));
                }
                ui.separator();
                let info = &doc.info;
                let range = match info.range_source.as_str() {
                    "none" => "no frame range".to_string(),
                    "layers" => format!("range {}-{} (from its layers)", info.start_time, info.end_time),
                    "samples" => format!("range {}-{} (from its keys)", info.start_time, info.end_time),
                    _ => format!("range {}-{}", info.start_time, info.end_time),
                };
                ui.weak(format!("{range}  ·  up {}  ·  {} m/unit", info.up_axis, info.meters_per_unit))
                    .on_hover_text("If the file sets no range, it comes from the layers it pulls in, or else their first and last keys");
                if !doc.info.composition_errors.is_empty() {
                    ui.separator();
                    let n = doc.info.composition_errors.len();
                    ui.colored_label(ui.visuals().warn_fg_color, format!("{n} composition errors"))
                        .on_hover_text(doc.info.composition_errors.join("\n"));
                }
            }
        });
    }

    /// Files dropped on an open scene: layer them in, or open them instead?
    fn drop_window(&mut self, ctx: &egui::Context) {
        let Some(paths) = self.dropped.clone() else { return };
        let mut choice = None;
        egui::Window::new("Add to scene")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                for p in &paths {
                    ui.strong(file_name(p)).on_hover_text(p.display().to_string());
                }
                ui.add_space(4.0);
                ui.label("Layer into the open scene, or open on its own?");
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui.button("Add on top").on_hover_text("Strongest layer: its opinions win").clicked() {
                        choice = Some(DropChoice::OnTop);
                    }
                    if ui.button("Add underneath").on_hover_text("Weakest layer: the rest win").clicked() {
                        choice = Some(DropChoice::Underneath);
                    }
                    if ui.button("Open instead").clicked() {
                        choice = Some(DropChoice::Open);
                    }
                    if ui.button("Cancel").clicked() {
                        choice = Some(DropChoice::Cancel);
                    }
                });
            });
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            choice = Some(DropChoice::Cancel);
        }
        let Some(choice) = choice else { return };
        self.dropped = None;
        match choice {
            DropChoice::OnTop => self.add_layers(paths, true),
            DropChoice::Underneath => self.add_layers(paths, false),
            DropChoice::Open => self.open_files(paths, self.load_payloads, OpenRequest::default()),
            DropChoice::Cancel => {}
        }
    }

    /// The scene's layers, strongest first, to reorder, remove or add to.
    fn scene_window(&mut self, ctx: &egui::Context) {
        let Some(doc) = &self.doc else { return };
        if !self.bars.scene {
            return;
        }
        let files = doc.files();
        let busy = self.opening.is_some();
        let mut open = true;
        let mut new_order: Option<Vec<PathBuf>> = None;
        let (mut add, mut save) = (false, false);
        egui::Window::new("Scene layers")
            .open(&mut open)
            .resizable(true)
            .default_width(380.0)
            .default_pos(ctx.content_rect().right_top() + egui::vec2(-440.0, 90.0))
            .show(ctx, |ui| {
                ui.weak("Strongest at the top: each layer wins over the ones below.");
                ui.add_space(4.0);
                ui.add_enabled_ui(!busy, |ui| {
                    for (i, f) in files.iter().enumerate() {
                        ui.horizontal(|ui| {
                            if ui.add_enabled(i > 0, egui::Button::new("Up").small()).clicked() {
                                let mut v = files.clone();
                                v.swap(i, i - 1);
                                new_order = Some(v);
                            }
                            if ui.add_enabled(i + 1 < files.len(), egui::Button::new("Down").small()).clicked() {
                                let mut v = files.clone();
                                v.swap(i, i + 1);
                                new_order = Some(v);
                            }
                            if ui.add_enabled(files.len() > 1, egui::Button::new("Remove").small()).clicked() {
                                let mut v = files.clone();
                                v.remove(i);
                                new_order = Some(v);
                            }
                            ui.label(file_name(f)).on_hover_text(f.display().to_string());
                        });
                    }
                    ui.separator();
                    ui.horizontal(|ui| {
                        add = ui.button("Add layers...").clicked();
                        save = ui.add_enabled(files.len() > 1, egui::Button::new("Save scene as...")).clicked();
                    });
                });
                if busy {
                    ui.weak("Rebuilding the scene...");
                } else {
                    ui.weak("Or drop USD files on the window.");
                }
            });
        self.bars.scene = open;
        if let Some(v) = new_order {
            self.set_scene(v);
        }
        if add {
            self.add_layer_dialog();
        }
        if save {
            self.save_scene_dialog();
        }
    }

    fn error_window(&mut self, ctx: &egui::Context) {
        let Some(message) = self.error.clone() else { return };
        let mut open = true;
        egui::Window::new("Error")
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(500.0)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                    ui.label(&message);
                });
                if ui.button("Copy").clicked() {
                    ui.ctx().copy_text(message.clone());
                }
            });
        if !open {
            self.error = None;
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if !self.window_watch {
            self.window_watch = true;
            crate::window_watch::start(frame);
        }
        self.poll_opening(&ctx);
        self.handle_input(&ctx);

        if self.bars.menu {
            egui::Panel::top("menu").show(ui, |ui| self.menu_bar(ui));
        }
        if self.bars.status {
            egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        }

        let mut actions = Vec::new();
        if let Some(doc) = self.doc.as_mut() {
            doc.advance_playback(&ctx);
            let filter = self.filter;
            if self.bars.tree {
                egui::Panel::left("tree")
                    .resizable(true)
                    .default_size(420.0)
                    .size_range(200.0..=1400.0)
                    .show(ui, |ui| tree::show(ui, doc, filter, &mut actions));
            }
            doc.refresh_details();
            if self.bars.inspector {
                egui::Panel::right("inspector")
                    .resizable(true)
                    .default_size(520.0)
                    .size_range(240.0..=1600.0)
                    .show(ui, |ui| {
                        // Panels size to last frame's content; keep the full width.
                        ui.set_min_width(ui.available_width());
                        inspector::show(ui, doc, &mut actions)
                    });
            }
            let bars = &mut self.bars;
            egui::CentralPanel::no_frame().show(ui, |ui| {
                if bars.timeline {
                    egui::Panel::bottom("timeline").show(ui, |ui| Self::timeline(ui, doc));
                }
                doc.viewport.show_toolbar = bars.toolbar;
                doc.viewport.show_hud = bars.hud;
                let mut show_bars = *bars;
                let mut bars_menu = |ui: &mut egui::Ui| {
                    ui.menu_button("Show", |ui| {
                        ui.checkbox(&mut show_bars.menu, "Menu bar");
                        ui.checkbox(&mut show_bars.toolbar, "Viewport toolbar");
                        ui.checkbox(&mut show_bars.timeline, "Timeline");
                        ui.checkbox(&mut show_bars.status, "Status bar");
                        ui.checkbox(&mut show_bars.tree, "Prim tree");
                        ui.checkbox(&mut show_bars.inspector, "Inspector");
                    });
                };
                viewport::show(ui, doc, &mut actions, &mut bars_menu);
                *bars = show_bars;
                bars.hud = doc.viewport.show_hud; // the Display menu can change it too
            });
        } else {
            egui::CentralPanel::default().show(ui, |ui| {
                if self.opening.is_none() {
                    ui.centered_and_justified(|ui| {
                        ui.heading("Open a USD file (Ctrl+O) or drop one here.\nDrop several to layer them into a scene.");
                    });
                }
            });
        }
        self.apply(actions);
        if let Some(doc) = self.doc.as_mut() {
            doc.refresh_details();
        }
        self.scene_window(&ctx);
        self.drop_window(&ctx);
        if self.settings.show(&ctx) {
            self.restart(None);
        }
        if let Some(id) = self.doc.as_mut().and_then(|d| d.viewport.relaunch.take()) {
            self.restart(Some(id));
        }
        self.opening_window(&ctx);
        self.error_window(&ctx);
        if self.closing {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}
