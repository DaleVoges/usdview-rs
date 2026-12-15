//! Runs a usd_core::Viewport on its own thread so that a slow scene load, a
//! heavy frame or a stuck renderer never freezes the window.
//!
//! The UI posts the state it wants drawn (latest wins: frames nobody will see
//! are skipped) and picks up whatever frame is ready. While a progressive
//! renderer refines, the worker re-renders on its own every POLL_INTERVAL.
//!
//! Stage writes (reload, load, unload) take `stage_lock` so they never run
//! while Hydra reads the stage.
//!
//! Storm reads every texture of the scene inside one frame (tens of seconds
//! on a big set off the network). So the scene is first drawn without
//! materials, which is quick and stays interactive, while a second Storm
//! viewport loads the textures on a helper thread; once it has, it takes
//! over.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use eframe::egui;

use crate::probe;
use usd_core::{CameraView, PickHit, RenderResult, RenderSettings, RendererInfo, RendererSetting, Viewport, ViewportFactory};

const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// What the UI wants on screen.
#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    pub camera: CameraView,
    pub settings: RenderSettings,
    pub selection: Vec<String>,
    pub renderer: String,
    /// Settings changed from the renderer's defaults, for `renderer` (key, value).
    pub renderer_settings: Vec<(String, String)>,
    /// Bumped when the stage changed, to force a fresh render.
    pub generation: u64,
}

pub struct Frame {
    pub pixels: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// What the worker reports back.
#[derive(Default)]
pub struct Status {
    /// Set once the viewport exists.
    pub renderers: Vec<RendererInfo>,
    /// Renderer actually in use.
    pub renderer: String,
    pub frame: Option<Frame>,
    /// Counts frames, so the UI knows when to upload a new one.
    pub frame_id: u64,
    pub last_result: Option<RenderResult>,
    /// When the current render call started, while one runs.
    pub busy_since: Option<Instant>,
    /// The frame shown was drawn without materials; textures are loading.
    pub textures_pending: bool,
    pub create_error: Option<String>,
    pub render_error: Option<String>,
    pub renderer_error: Option<String>,
    /// A renderer that failed its licence check; the UI goes back to the current one.
    pub renderer_refused: Option<String>,
    /// A renderer that only works without the dome light's image, and why.
    pub dome_refused: Option<(String, String)>,
    pub pick: Option<(u64, Result<Option<PickHit>, String>)>,
    /// The current renderer's settings as it started (values are defaults).
    pub renderer_settings: Option<(String, Vec<RendererSetting>)>,
}

struct Request {
    job: Option<Job>,
    pick: Option<(u64, Job, f64, f64)>,
    quit: bool,
    /// The viewport that loaded the textures, back from the loader, and
    /// whether its render worked (then it can take over).
    textured: Option<(Box<dyn Viewport>, bool)>,
}

struct Shared {
    request: Mutex<Request>,
    wake: Condvar,
    status: Mutex<Status>,
    /// Renders read the stage (two may at once: the view and the texture
    /// loader); writes wait for them.
    stage_lock: RwLock<()>,
}

pub struct RenderWorker {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    next_pick: u64,
}

impl RenderWorker {
    /// `spare` makes the second viewport that loads textures in the background.
    pub fn new(factory: ViewportFactory, spare: Option<ViewportFactory>, ctx: egui::Context) -> Self {
        let shared = Arc::new(Shared {
            request: Mutex::new(Request { job: None, pick: None, quit: false, textured: None }),
            wake: Condvar::new(),
            status: Mutex::new(Status::default()),
            stage_lock: RwLock::new(()),
        });
        let worker = shared.clone();
        let thread = std::thread::Builder::new()
            .name("usdview-rs render".into())
            .spawn(move || run(factory, spare, worker, ctx))
            .expect("spawn render thread");
        Self { shared, thread: Some(thread), next_pick: 0 }
    }

    /// Asks for this state to be drawn. Cheap; call every UI frame.
    pub fn submit(&self, job: Job) {
        let mut r = lock(&self.shared.request);
        if r.job.as_ref() != Some(&job) {
            r.job = Some(job);
            self.shared.wake.notify_one();
        }
    }

    /// Starts a pick; the answer appears in `status().pick` with the returned id.
    pub fn pick(&mut self, job: Job, x: f64, y: f64) -> u64 {
        self.next_pick += 1;
        lock(&self.shared.request).pick = Some((self.next_pick, job, x, y));
        self.shared.wake.notify_one();
        self.next_pick
    }

    pub fn status(&self) -> MutexGuard<'_, Status> {
        lock(&self.shared.status)
    }

    /// Hold while writing to the stage. Waits for the frame in progress.
    pub fn stage_lock(&self) -> RwLockWriteGuard<'_, ()> {
        self.shared.stage_lock.write().unwrap_or_else(|p| p.into_inner())
    }
}

impl Drop for RenderWorker {
    fn drop(&mut self) {
        lock(&self.shared.request).quit = true;
        self.shared.wake.notify_one();
        if let Some(thread) = self.thread.take() {
            // A renderer stuck inside its render call would hang the UI here;
            // give it a moment, then leave it to end with the process.
            let deadline = Instant::now() + Duration::from_secs(3);
            while !thread.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            if thread.is_finished() {
                let _ = thread.join();
            }
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn read_stage(shared: &Shared) -> RwLockReadGuard<'_, ()> {
    shared.stage_lock.read().unwrap_or_else(|p| p.into_inner())
}

/// Renders one frame with materials on a helper thread, which makes Storm
/// load every texture, then hands the viewport to the render thread.
fn load_textures(mut viewport: Box<dyn Viewport>, job: Job, shared: Arc<Shared>, ctx: egui::Context) {
    let spawned = std::thread::Builder::new().name("usdview-rs textures".into()).spawn(move || {
        let started = Instant::now();
        let ok = {
            let _stage = read_stage(&shared);
            let mut pixels = Vec::new();
            match viewport.render(&job.camera, &job.settings, &mut pixels) {
                Ok(_) => true,
                Err(e) => {
                    eprintln!("texture loader: {e}");
                    false
                }
            }
        };
        eprintln!("textures loaded in the background in {:.1} s", started.elapsed().as_secs_f64());
        // Always handed back: its hidden window belongs to the render
        // thread, which waits for it before ending.
        lock(&shared.request).textured = Some((viewport, ok));
        shared.wake.notify_one();
        ctx.request_repaint();
    });
    if let Err(e) = spawned {
        eprintln!("texture loader: {e}");
    }
}

/// Sets what changed between two sets of overrides; dropped ones go back to
/// the renderer's default.
fn apply_settings(
    viewport: &mut dyn Viewport,
    old: &[(String, String)],
    new: &[(String, String)],
    defaults: &[RendererSetting],
) -> Result<(), String> {
    let mut errors = Vec::new();
    for (key, value) in new {
        if !old.iter().any(|(k, v)| k == key && v == value) {
            if let Err(e) = viewport.set_renderer_setting(key, value) {
                errors.push(format!("{key}: {e}"));
            }
        }
    }
    for (key, _) in old {
        if !new.iter().any(|(k, _)| k == key) {
            if let Some(d) = defaults.iter().find(|d| &d.key == key) {
                if let Err(e) = viewport.set_renderer_setting(key, &d.default) {
                    errors.push(format!("{key}: {e}"));
                }
            }
        }
    }
    if errors.is_empty() { Ok(()) } else { Err(errors.join("\n")) }
}

fn run(factory: ViewportFactory, mut spare: Option<ViewportFactory>, shared: Arc<Shared>, ctx: egui::Context) {
    let mut viewport = match factory() {
        Ok(v) => v,
        Err(e) => {
            lock(&shared.status).create_error = Some(e.to_string());
            ctx.request_repaint();
            return;
        }
    };
    {
        let mut st = lock(&shared.status);
        st.renderers = viewport.renderers();
        st.renderer = "HdStormRendererPlugin".into();
        st.renderer_settings = viewport.renderer_settings().ok().map(|s| ("HdStormRendererPlugin".into(), s));
    }
    ctx.request_repaint();

    let mut renderer = "HdStormRendererPlugin".to_string();
    let mut selection: Vec<String> = Vec::new();
    let mut drawn: Option<Job> = None;
    let mut converged = true;
    let mut populated = false;
    // Storm loads every texture before its first frame (9 of 10 s on a
    // textured shot), so that frame is drawn without materials and the
    // textured one follows.
    let mut textures_shown = false;
    let mut loading_textures = false;
    let mut probed = std::collections::HashSet::new();
    let mut probe_failed: Option<String> = None;
    // Renderers that only start without the dome light's image (licence).
    let mut no_dome = std::collections::HashSet::new();
    const NO_DOME: &str = "dome light off: Houdini holds the licence Karma needs to read its image (close Houdini to get it back); lit by the camera light";
    // Settings applied to the current renderer, and its defaults to go back to.
    let mut applied: Vec<(String, String)> = Vec::new();
    let mut defaults: Vec<RendererSetting> = lock(&shared.status).renderer_settings.clone().map(|s| s.1).unwrap_or_default();
    let mut pixels = Vec::new();

    loop {
        // Wait for something to do.
        let (job, pick, textured) = {
            let mut r = lock(&shared.request);
            loop {
                if r.quit {
                    if loading_textures && r.textured.is_none() {
                        // The loader still uses a viewport whose window
                        // belongs to this thread: wait for it.
                        r = shared.wake.wait(r).unwrap_or_else(|p| p.into_inner());
                        continue;
                    }
                    return;
                }
                if r.pick.is_some() || r.textured.is_some() || (r.job.is_some() && r.job != drawn) {
                    break;
                }
                if !converged && r.job.is_some() {
                    let (guard, timeout) = shared
                        .wake
                        .wait_timeout(r, POLL_INTERVAL)
                        .unwrap_or_else(|p| p.into_inner());
                    r = guard;
                    if timeout.timed_out() {
                        break;
                    }
                } else {
                    r = shared.wake.wait(r).unwrap_or_else(|p| p.into_inner());
                }
            }
            (r.job.clone(), r.pick.take(), r.textured.take())
        };
        let (job, pick, textured) = (job, pick, textured);
        let mut _stage = read_stage(&shared);

        if let Some((mut textured, ok)) = textured {
            loading_textures = false;
            if ok && renderer == "HdStormRendererPlugin" {
                // Same renderer, scene and lights, textures loaded: take over.
                if !applied.is_empty() {
                    let _ = apply_settings(textured.as_mut(), &[], &applied, &defaults);
                }
                let _ = textured.set_selection(&selection);
                viewport = textured;
                textures_shown = true;
                populated = false;
                drawn = None;
            }
        }

        if let Some(job) = &job {
            if job.renderer == renderer {
                probe_failed = None; // picking it again later tries again
            }
            // Switch only once the UI has taken the dome light away for a
            // renderer that can't have it (it shows that as dome_refused).
            let dome_in_way = no_dome.contains(&job.renderer) && job.settings.dome_light;
            if job.renderer != renderer && probe_failed.as_deref() != Some(job.renderer.as_str()) && !dome_in_way {
                // Karma may end the whole process when it has no licence:
                // try it in a child first (once per session per renderer).
                let probe = if probe::needed(&job.renderer) && !probed.contains(&job.renderer) {
                    lock(&shared.status).renderer_error = None;
                    drop(_stage);
                    let r = probe::check(&job.renderer);
                    _stage = read_stage(&shared);
                    r
                } else {
                    Ok(probe::Probe::Ok)
                };
                let probe = match probe {
                    Ok(probe::Probe::NoDome(why)) => {
                        no_dome.insert(job.renderer.clone());
                        lock(&shared.status).dome_refused = Some((job.renderer.clone(), why));
                        if job.settings.dome_light {
                            // Not yet: the UI turns the dome off, then asks again.
                            probed.insert(job.renderer.clone());
                            Err(None)
                        } else {
                            Ok(())
                        }
                    }
                    Ok(probe::Probe::Ok) => Ok(()),
                    Err(e) => Err(Some(e)),
                };
                let result = match probe {
                    Err(None) => continue,
                    Ok(()) => {
                        probed.insert(job.renderer.clone());
                        probe_failed = None;
                        viewport.set_renderer(&job.renderer).map_err(|e| e.to_string())
                    }
                    Err(Some(e)) => {
                        probe_failed = Some(job.renderer.clone());
                        lock(&shared.status).renderer_refused = Some(job.renderer.clone());
                        Err(format!("not switched, {e}"))
                    }
                };
                let mut st = lock(&shared.status);
                match result {
                    Ok(()) => {
                        renderer = job.renderer.clone();
                        st.renderer = renderer.clone();
                        st.renderer_error = no_dome.contains(&renderer).then(|| NO_DOME.to_string());
                        populated = false;
                        // A fresh delegate: its own settings, all at defaults.
                        defaults = viewport.renderer_settings().unwrap_or_default();
                        st.renderer_settings = Some((renderer.clone(), defaults.clone()));
                        applied.clear();
                    }
                    Err(e) => st.renderer_error = Some(format!("{}: {e}", job.renderer)),
                }
            }
            if job.renderer == renderer && job.renderer_settings != applied {
                if let Err(e) = apply_settings(viewport.as_mut(), &applied, &job.renderer_settings, &defaults) {
                    lock(&shared.status).renderer_error = Some(e);
                }
                applied = job.renderer_settings.clone();
            }
            if job.selection != selection {
                let _ = viewport.set_selection(&job.selection);
                selection = job.selection.clone();
            }
        }

        if let Some((id, pick_job, x, y)) = pick {
            let hit = viewport.pick(&pick_job.camera, &pick_job.settings, x, y).map_err(|e| e.to_string());
            lock(&shared.status).pick = Some((id, hit));
            ctx.request_repaint();
        }

        let Some(job) = job else { continue };
        lock(&shared.status).busy_since = Some(Instant::now());
        ctx.request_repaint();
        let quick = !textures_shown && renderer == "HdStormRendererPlugin" && job.settings.scene_materials;
        if quick && !loading_textures {
            if let Some(make) = spare.take() {
                // Made here: its hidden GL window belongs to this thread.
                match make() {
                    Ok(v) => {
                        loading_textures = true;
                        load_textures(v, job.clone(), shared.clone(), ctx.clone());
                    }
                    Err(e) => eprintln!("texture loader: {e}"),
                }
            }
        }
        let result = if quick {
            let mut settings = job.settings.clone();
            settings.scene_materials = false;
            viewport.render(&job.camera, &settings, &mut pixels)
        } else {
            viewport.render(&job.camera, &job.settings, &mut pixels)
        };
        {
            let mut st = lock(&shared.status);
            st.busy_since = None;
            match result {
                Ok(result) => {
                    // After the quick frame, go straight on to the textured
                    // one, unless the loader is doing that.
                    converged = result.converged && !(quick && !loading_textures);
                    st.textures_pending = quick;
                    st.last_result = Some(result);
                    st.render_error = None;
                    st.frame = Some(Frame {
                        pixels: pixels.clone(),
                        width: job.settings.width.max(1),
                        height: job.settings.height.max(1),
                    });
                    st.frame_id += 1;
                }
                Err(e) => {
                    converged = true; // don't spin on a failing renderer
                    st.render_error = Some(e.to_string());
                }
            }
        }
        if quick && !loading_textures {
            textures_shown = true;
        }
        if !populated {
            // Hydra ignores a selection set before the first render fills
            // its scene: send it again.
            populated = true;
            let _ = viewport.set_selection(&selection);
            converged = false;
        }
        drawn = Some(job);
        ctx.request_repaint();
    }
}
