//! The 3D view: shows frames from the render worker, drives the free camera,
//! picks prims, and holds the display and lighting settings.

use std::path::Path;

use eframe::egui::{self, Color32, PointerButton, Rect, Sense, TextureHandle, TextureOptions};
use std::collections::{BTreeMap, HashMap};

use usd_core::{CameraView, ColorTransform, DrawMode, RenderSettings, RendererInfo, RendererSetting, ViewerDome};

use crate::app::{Action, Document};
use crate::camera::OrbitCamera;
use crate::render_worker::{Job, RenderWorker};

const COMPLEXITY: [(&str, f32); 4] = [("Low", 1.0), ("Medium", 1.1), ("High", 1.2), ("Very high", 1.3)];
const HDRI_EXTENSIONS: [&str; 5] = ["hdr", "exr", "tex", "tx", "png"];

pub struct ViewportState {
    worker: Option<RenderWorker>,
    renderers: Vec<RendererInfo>,
    /// Renderer the user wants; the worker switches to it.
    renderer: String,
    /// Renderer asked for on the command line (id or name), resolved once the
    /// list of renderers is known.
    pub requested_renderer: Option<String>,
    pub settings: RenderSettings,
    pub camera: OrbitCamera,
    pub scene_camera: Option<String>,
    cameras: Option<Vec<String>>,
    pub show_hud: bool,
    /// The renderer / draw mode / lights bar above the image.
    pub show_toolbar: bool,
    texture: Option<TextureHandle>,
    frame_seen: u64,
    pending_pick: Option<u64>,
    /// Prim to frame once the viewport knows its size.
    pub pending_frame: Option<String>,
    /// The whole scene's bounds, worked out once when it opened (slow on
    /// big sets): its size for the camera, and Frame all.
    pub scene_bounds: Option<usd_core::Bounds>,
    /// Renderer settings changed from their defaults, per renderer id.
    pub setting_overrides: HashMap<String, BTreeMap<String, String>>,
    /// The running renderer's settings list (with defaults), from the worker.
    renderer_settings: Option<(String, Vec<RendererSetting>)>,
    /// Renderer the worker is actually using.
    active_renderer: String,
    /// The dome light prim last written to the stage (None: never written).
    dome_authored: Option<Option<ViewerDome>>,
    /// Renderers that can't have the dome light's image, and why (Karma
    /// while Houdini holds the Apprentice licence).
    no_dome: HashMap<String, String>,
    /// When the "right-click for options" hint first showed.
    hint_shown: Option<std::time::Instant>,
    /// A renderer on the other USD build was picked: the app restarts on it.
    pub relaunch: Option<String>,
    /// Where the right-click menu sits when not at the pointer (USDV_TEST_MENU).
    menu_at: Option<egui::Pos2>,
    test_menu_done: bool,
}

impl Default for ViewportState {
    fn default() -> Self {
        Self {
            worker: None,
            renderers: Vec::new(),
            renderer: "HdStormRendererPlugin".into(),
            requested_renderer: None,
            settings: RenderSettings { color: default_color(), ..Default::default() },
            camera: OrbitCamera::default(),
            scene_camera: None,
            cameras: None,
            show_hud: true,
            show_toolbar: true,
            texture: None,
            frame_seen: 0,
            pending_pick: None,
            pending_frame: Some("/".into()),
            scene_bounds: None,
            setting_overrides: HashMap::new(),
            renderer_settings: None,
            active_renderer: "HdStormRendererPlugin".into(),
            dome_authored: None,
            no_dome: HashMap::new(),
            hint_shown: None,
            menu_at: None,
            relaunch: None,
            test_menu_done: false,
        }
    }
}

impl ViewportState {
    fn renderer_name(&self, id: &str) -> String {
        self.renderers.iter().find(|r| r.id == id).map_or(id.to_string(), |r| r.name.clone())
    }

    /// Accepts a renderer id ("HdArnoldRendererPlugin") or name ("Arnold"), any case.
    fn resolve_renderer(&self, wanted: &str) -> String {
        let wanted_lower = wanted.to_lowercase();
        self.renderers
            .iter()
            .find(|r| r.id.to_lowercase() == wanted_lower || r.name.to_lowercase() == wanted_lower)
            .map_or_else(|| wanted.to_string(), |r| r.id.clone())
    }

    /// Renderer id the user chose.
    pub fn renderer(&self) -> &str {
        &self.renderer
    }

    fn camera_view(&self) -> CameraView {
        match &self.scene_camera {
            Some(path) => CameraView::Scene(path.clone()),
            None => self.camera.view(),
        }
    }

    /// Hold while writing to the stage, so the write can't overlap a render.
    pub fn stage_lock(&self) -> Option<std::sync::RwLockWriteGuard<'_, ()>> {
        self.worker.as_ref().map(|w| w.stage_lock())
    }
}

fn frame(doc: &mut Document, path: &str) {
    let time = doc.time();
    if doc.viewport.scene_bounds.is_none() {
        doc.viewport.scene_bounds = doc.stage.bounds("/", time).ok().flatten();
    }
    if let Some(all) = &doc.viewport.scene_bounds {
        doc.viewport.camera.set_scene_radius(all.radius());
    }
    let bounds = if path == "/" { Ok(doc.viewport.scene_bounds.clone()) } else { doc.stage.bounds(path, time) };
    if let Ok(Some(b)) = bounds {
        doc.viewport.scene_camera = None;
        doc.viewport.camera.frame(&b);
    }
}

fn renderer_items(ui: &mut egui::Ui, vs: &mut ViewportState) {
    let mut chosen = None;
    for r in &vs.renderers {
        if ui.selectable_label(r.id == vs.renderer, &r.name).on_hover_text(&r.id).clicked() {
            chosen = Some(r.id.clone());
        }
    }
    if let Some(id) = chosen {
        vs.renderer = id;
    }
    // Renderers built for the other USD (Karma: Houdini's): picking one
    // restarts the viewer on that build, on the same view.
    let others: Vec<_> =
        usd_openusd::other_usd_renderers().into_iter().filter(|o| !vs.renderers.iter().any(|r| r.id == o.id)).collect();
    if others.is_empty() {
        return;
    }
    ui.separator();
    for o in others {
        let usd = if o.usd == "houdini" { "Houdini's USD" } else { "the bundled USD" };
        match crate::relaunch::target_for(&o) {
            Ok(_) => {
                let tip = format!("Restarts the viewer on {usd}, on the same files and view, with {}", o.name);
                if ui.selectable_label(false, format!("{}  (restarts)", o.name)).on_hover_text(tip).clicked() {
                    vs.relaunch = Some(o.id.clone());
                    ui.close();
                }
            }
            Err(why) => {
                ui.add_enabled(false, egui::Button::selectable(false, format!("{}  (restarts)", o.name)))
                    .on_disabled_hover_text(why);
            }
        }
    }
}

fn draw_mode_items(ui: &mut egui::Ui, vs: &mut ViewportState) {
    for mode in DrawMode::ALL {
        ui.selectable_value(&mut vs.settings.draw_mode, mode, mode.label());
    }
}

fn camera_label(vs: &ViewportState) -> String {
    vs.scene_camera.as_deref().map_or("Free camera".to_string(), |p| p.rsplit('/').next().unwrap_or(p).to_string())
}

fn camera_items(ui: &mut egui::Ui, vs: &mut ViewportState) {
    ui.selectable_value(&mut vs.scene_camera, None, "Free camera");
    for c in vs.cameras.clone().iter().flatten() {
        ui.selectable_value(&mut vs.scene_camera, Some(c.clone()), c);
    }
}

fn complexity_label(vs: &ViewportState) -> &'static str {
    COMPLEXITY.iter().find(|(_, v)| (*v - vs.settings.complexity).abs() < 1e-3).map_or("Custom", |(n, _)| n)
}

fn complexity_items(ui: &mut egui::Ui, vs: &mut ViewportState) {
    for (name, value) in COMPLEXITY {
        ui.selectable_value(&mut vs.settings.complexity, value, name);
    }
}

/// The OCIO config's default view when one is set up, else sRGB.
fn default_color() -> ColorTransform {
    match usd_openusd::active_color() {
        Some(c) if !c.view.is_empty() => {
            ColorTransform::Ocio { display: c.display, view: c.view, colorspace: c.colorspace }
        }
        _ => ColorTransform::Srgb,
    }
}

fn color_label(color: &ColorTransform) -> String {
    match color {
        ColorTransform::Raw => "Raw".into(),
        ColorTransform::Srgb => "sRGB".into(),
        ColorTransform::Ocio { view, .. } => view.clone(),
    }
}

fn color_items(ui: &mut egui::Ui, color: &mut ColorTransform) {
    if let Some(c) = usd_openusd::active_color() {
        ui.weak(c.ocio.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default())
            .on_hover_text(c.ocio.display().to_string());
        for (display, views) in &c.displays {
            ui.menu_button(display, |ui| {
                for view in views {
                    let item = ColorTransform::Ocio {
                        display: display.clone(),
                        view: view.clone(),
                        colorspace: c.colorspace.clone(),
                    };
                    ui.selectable_value(color, item, view);
                }
            });
        }
        ui.separator();
    } else {
        ui.weak("No OCIO config: set one in File > Settings");
    }
    ui.selectable_value(color, ColorTransform::Srgb, "sRGB (no OCIO)");
    ui.selectable_value(color, ColorTransform::Raw, "Raw (linear)");
}

fn display_items(ui: &mut egui::Ui, vs: &mut ViewportState) {
    let s = &mut vs.settings;
    ui.menu_button(format!("Colour: {}", color_label(&s.color)), |ui| color_items(ui, &mut s.color));
    ui.separator();
    ui.label("Purposes");
    ui.checkbox(&mut s.show_proxy, "Proxy");
    ui.checkbox(&mut s.show_render, "Render");
    ui.checkbox(&mut s.show_guides, "Guides");
    ui.separator();
    ui.checkbox(&mut s.scene_materials, "Scene materials");
    ui.separator();
    ui.checkbox(&mut vs.show_hud, "Heads-up display");
}

fn ensure_cameras(doc: &mut Document) {
    if doc.viewport.cameras.is_none() {
        doc.viewport.cameras = Some(doc.stage.cameras().unwrap_or_default());
    }
}

fn toolbar(ui: &mut egui::Ui, doc: &mut Document) {
    let mut frame_selection = false;
    let mut frame_all = false;
    ensure_cameras(doc);
    ui.horizontal_wrapped(|ui| {
        let vs = &mut doc.viewport;
        let current = vs.renderer_name(&vs.renderer);
        egui::ComboBox::from_id_salt("renderer").selected_text(current).show_ui(ui, |ui| renderer_items(ui, vs));
        egui::ComboBox::from_id_salt("draw_mode")
            .selected_text(vs.settings.draw_mode.label())
            .show_ui(ui, |ui| draw_mode_items(ui, vs));
        egui::ComboBox::from_id_salt("camera").selected_text(camera_label(vs)).show_ui(ui, |ui| camera_items(ui, vs));
        egui::ComboBox::from_id_salt("complexity")
            .selected_text(format!("Complexity: {}", complexity_label(vs)))
            .show_ui(ui, |ui| complexity_items(ui, vs));
        ui.menu_button("Lights", |ui| lights_menu(ui, &mut vs.settings, vs.no_dome.get(&vs.active_renderer)));
        ui.menu_button("Render settings", |ui| render_settings_menu(ui, vs));
        ui.menu_button("Display", |ui| display_items(ui, vs));
        frame_selection = ui.button("Frame").on_hover_text("Frame the selection (F)").clicked();
        frame_all = ui.button("Frame all").on_hover_text("Frame the whole stage (A)").clicked();
    });

    if frame_selection {
        let target = doc.selection.clone().unwrap_or_else(|| "/".into());
        frame(doc, &target);
    }
    if frame_all {
        frame(doc, "/");
    }
}

/// Right-click in the view: everything the toolbar has, so the viewer works
/// with every bar hidden (embedded / --viewer). `extra` adds the app's items.
fn context_menu(ui: &mut egui::Ui, doc: &mut Document, extra: &mut dyn FnMut(&mut egui::Ui)) {
    ensure_cameras(doc);
    let mut frame_target = None;
    {
        let vs = &mut doc.viewport;
        ui.menu_button(format!("Renderer: {}", vs.renderer_name(&vs.renderer)), |ui| renderer_items(ui, vs));
        ui.menu_button(format!("Shading: {}", vs.settings.draw_mode.label()), |ui| draw_mode_items(ui, vs));
        ui.menu_button(format!("Camera: {}", camera_label(vs)), |ui| camera_items(ui, vs));
        ui.menu_button(format!("Complexity: {}", complexity_label(vs)), |ui| complexity_items(ui, vs));
        ui.menu_button("Lights", |ui| lights_menu(ui, &mut vs.settings, vs.no_dome.get(&vs.active_renderer)));
        ui.menu_button("Render settings", |ui| render_settings_menu(ui, vs));
        ui.menu_button("Display", |ui| display_items(ui, vs));
        ui.separator();
        if ui.add(egui::Button::new("Frame selection").shortcut_text("F")).clicked() {
            frame_target = Some(doc.selection.clone().unwrap_or_else(|| "/".into()));
            ui.close();
        }
        if ui.add(egui::Button::new("Frame all").shortcut_text("A")).clicked() {
            frame_target = Some("/".into());
            ui.close();
        }
    }
    ui.separator();
    extra(ui);
    if let Some(t) = frame_target {
        frame(doc, &t);
    }
}

/// The running renderer's own settings (samples, denoise...), as its
/// render delegate lists them. Changes apply straight away and are kept per
/// renderer for the session.
fn render_settings_menu(ui: &mut egui::Ui, vs: &mut ViewportState) {
    let Some((id, list)) = vs.renderer_settings.clone() else {
        ui.weak("Starting the renderer...");
        return;
    };
    if id != vs.renderer {
        ui.weak(format!("Switching to {}...", vs.renderer_name(&vs.renderer)));
        return;
    }
    ui.strong(format!("{} settings", vs.renderer_name(&id)));
    let overrides = vs.setting_overrides.entry(id).or_default();
    if list.is_empty() {
        ui.weak("This renderer has no settings.");
        return;
    }
    egui::ScrollArea::vertical().max_height(520.0).show(ui, |ui| {
        egui::Grid::new("renderer_settings").num_columns(2).striped(true).show(ui, |ui| {
            for s in &list {
                let current = overrides.get(&s.key).cloned().unwrap_or_else(|| s.value.clone());
                let changed = overrides.contains_key(&s.key);
                let mut name = egui::RichText::new(&s.name);
                if changed {
                    name = name.strong();
                }
                ui.label(name).on_hover_text(format!("{}\ndefault: {}", s.key, s.default));
                let mut new = None;
                match s.kind.as_str() {
                    "bool" => {
                        let mut on = current == "1";
                        if ui.checkbox(&mut on, "").changed() {
                            new = Some(if on { "1" } else { "0" }.to_string());
                        }
                    }
                    "int" => {
                        let mut v: i64 = current.parse().unwrap_or(0);
                        if ui.add(egui::DragValue::new(&mut v).speed(0.1)).changed() {
                            new = Some(v.to_string());
                        }
                    }
                    "float" => {
                        let mut v: f64 = current.parse().unwrap_or(0.0);
                        if ui.add(egui::DragValue::new(&mut v).speed(0.01).max_decimals(4)).changed() {
                            new = Some(v.to_string());
                        }
                    }
                    _ => {
                        let mut t = current.clone();
                        if ui.add(egui::TextEdit::singleline(&mut t).desired_width(180.0)).lost_focus() && t != current {
                            new = Some(t);
                        }
                    }
                }
                ui.end_row();
                if let Some(v) = new {
                    if v == s.value {
                        overrides.remove(&s.key);
                    } else {
                        overrides.insert(s.key.clone(), v);
                    }
                }
            }
        });
    });
    ui.separator();
    if ui.add_enabled(!overrides.is_empty(), egui::Button::new("Reset to defaults")).clicked() {
        overrides.clear();
    }
}

fn lights_menu(ui: &mut egui::Ui, s: &mut RenderSettings, no_dome: Option<&String>) {
    ui.set_min_width(300.0);
    if let Some(why) = no_dome {
        ui.colored_label(ui.visuals().warn_fg_color, "No dome light with this renderer here")
            .on_hover_text(why);
    }
    ui.checkbox(&mut s.dome_light, "Dome light (image based)");
    ui.add_enabled_ui(s.dome_light, |ui| {
        ui.indent("dome", |ui| {
            let name = if s.dome_texture.is_empty() {
                "Review light rig (built in)".to_string()
            } else {
                Path::new(&s.dome_texture).file_name().map_or(s.dome_texture.clone(), |n| n.to_string_lossy().into())
            };
            ui.horizontal(|ui| {
                ui.label("HDRI");
                ui.label(egui::RichText::new(name).strong()).on_hover_text(&s.dome_texture);
            });
            ui.horizontal(|ui| {
                if ui.button("Choose HDRI...").clicked() {
                    let mut dialog = rfd::FileDialog::new().add_filter("HDR images", &HDRI_EXTENSIONS);
                    if let Some(dir) = Path::new(&s.dome_texture).parent().filter(|d| d.is_dir()) {
                        dialog = dialog.set_directory(dir);
                    }
                    if let Some(file) = dialog.pick_file() {
                        s.dome_texture = file.to_string_lossy().replace('\\', "/");
                    }
                }
                if ui.add_enabled(!s.dome_texture.is_empty(), egui::Button::new("Use studio")).clicked() {
                    s.dome_texture.clear();
                }
            });
            ui.add(egui::Slider::new(&mut s.dome_intensity, 0.0..=4.0).text("intensity"));
            ui.add(egui::Slider::new(&mut s.dome_rotation, -180.0..=180.0).text("rotation").suffix("Â°"));
            ui.checkbox(&mut s.dome_visible, "Show HDRI as background");
        });
    });
    ui.separator();
    ui.checkbox(&mut s.camera_light, "Camera light (at the eye)");
    ui.add_enabled_ui(s.camera_light, |ui| {
        ui.indent("camera_light", |ui| {
            ui.add(egui::Slider::new(&mut s.camera_light_intensity, 0.0..=4.0).text("intensity"));
        });
    });
    ui.separator();
    ui.checkbox(&mut s.scene_lights, "Scene lights (from the stage)");
}

/// `extra_menu` draws the app's own items at the end of the right-click menu.
pub fn show(ui: &mut egui::Ui, doc: &mut Document, actions: &mut Vec<Action>, extra_menu: &mut dyn FnMut(&mut egui::Ui)) {
    if doc.viewport.worker.is_none() {
        doc.viewport.camera.z_up = doc.info.up_axis == "Z";
        // A second viewport that loads Storm's textures in the background
        // while the first stays interactive. Opt-in for now: it needs room
        // for the scene twice on the GPU.
        let spare = std::env::var_os("USDVIEW_RS_BACKGROUND_TEXTURES")
            .filter(|v| v != "0")
            .map(|_| doc.stage.viewport_factory());
        doc.viewport.worker = Some(RenderWorker::new(doc.stage.viewport_factory(), spare, ui.ctx().clone()));
    }
    sync_from_worker(ui.ctx(), doc, actions);
    if doc.viewport.show_toolbar {
        toolbar(ui, doc);
    }

    let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
    handle_input(ui, &response, rect, doc);
    // A right click without dragging (a right drag dollies).
    // USDV_TEST_MENU opens it once at the centre, for testing without a mouse.
    let menu_id = response.id.with("viewport_menu");
    let test_open = vs_test_menu_once(&mut doc.viewport);
    if response.secondary_clicked() {
        doc.viewport.menu_at = None;
    } else if test_open {
        doc.viewport.menu_at = Some(rect.center());
    }
    let open = if response.secondary_clicked() || test_open {
        Some(egui::SetOpenCommand::Bool(true))
    } else if response.clicked() {
        Some(egui::SetOpenCommand::Bool(false))
    } else {
        None
    };
    let popup = egui::Popup::menu(&response).id(menu_id).open_memory(open);
    let popup = match doc.viewport.menu_at {
        Some(at) => popup.at_position(at),
        None => popup.at_pointer_fixed(),
    };
    if popup.show(|ui| context_menu(ui, doc, extra_menu)).is_none() {
        doc.viewport.menu_at = None;
    }

    let time = doc.time();
    let ppp = ui.ctx().pixels_per_point();
    let vs = &mut doc.viewport;
    vs.settings.width = ((rect.width() * ppp).round() as u32).max(1);
    vs.settings.height = ((rect.height() * ppp).round() as u32).max(1);
    vs.settings.time = time;
    vs.camera.aspect = vs.settings.width as f64 / vs.settings.height as f64;
    if let Some(path) = vs.pending_frame.take() {
        let scene_camera = vs.scene_camera.clone();
        frame(doc, &path);
        // Framing switches to the free camera; keep a camera asked for at startup.
        doc.viewport.scene_camera = scene_camera;
    }

    sync_dome(doc, actions);
    let job = current_job(doc);
    let vs = &mut doc.viewport;
    let Some(worker) = vs.worker.as_mut() else { return };
    worker.submit(job.clone());

    if response.clicked() {
        if let Some(pos) = response.interact_pointer_pos() {
            let local = (pos - rect.min) * ppp;
            vs.pending_pick = Some(worker.pick(job, local.x as f64, local.y as f64));
        }
    }

    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, Color32::from_gray(30));
    if let Some(t) = &vs.texture {
        painter.image(t.id(), rect, Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
    }

    let Some(worker) = vs.worker.as_ref() else { return };
    let st = worker.status();
    let busy = st.busy_since.map(|t| t.elapsed().as_secs_f32());
    if busy.is_some() || vs.texture.is_none() {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
    }
    if let Some(e) = &st.create_error {
        painter.text(rect.center(), egui::Align2::CENTER_CENTER, format!("Viewport unavailable:\n{e}"),
                     egui::FontId::proportional(14.0), ui.visuals().error_fg_color);
        return;
    }
    if vs.texture.is_none() {
        // First frame: Hydra is reading the whole scene.
        let label = match busy {
            Some(s) => format!("Loading the scene into {}...  {s:.0} s", vs.renderer_name(&st.renderer)),
            None => "Starting the renderer...".to_string(),
        };
        let spinner = Rect::from_center_size(rect.center() - egui::vec2(0.0, 24.0), egui::vec2(28.0, 28.0));
        ui.put(spinner, egui::Spinner::new().size(28.0));
        painter.text(rect.center() + egui::vec2(0.0, 12.0), egui::Align2::CENTER_CENTER, label,
                     egui::FontId::proportional(15.0), Color32::from_white_alpha(220));
    }

    if st.textures_pending {
        painter.text(rect.left_bottom() + egui::vec2(10.0, -8.0), egui::Align2::LEFT_BOTTOM, "Loading textures...",
                     egui::FontId::proportional(13.0), Color32::from_white_alpha(200));
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
    }
    if !vs.show_toolbar {
        // Bars hidden: say where the controls went, for the first seconds.
        let shown = vs.hint_shown.get_or_insert_with(std::time::Instant::now).elapsed().as_secs_f32();
        if shown < 6.0 {
            let alpha = ((6.0 - shown).min(1.0) * 160.0) as u8;
            painter.text(rect.right_bottom() + egui::vec2(-10.0, -8.0), egui::Align2::RIGHT_BOTTOM,
                         "Right-click for options  ·  F11 for the full app",
                         egui::FontId::proportional(12.0), Color32::from_white_alpha(alpha));
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
        }
    }
    if vs.show_hud {
        let mut lines = vec![vs.renderer_name(&st.renderer)];
        if vs.renderer != st.renderer {
            lines[0] = format!("{} (starting {})", lines[0], vs.renderer_name(&vs.renderer));
        }
        if let Some(r) = &st.last_result {
            let state = match busy {
                Some(s) if s > 0.5 => format!("  working {s:.0} s"),
                _ if !r.converged => "  refining".to_string(),
                _ => String::new(),
            };
            lines.push(format!("{}x{}  {:.0} ms{state}", vs.settings.width, vs.settings.height, r.milliseconds));
        }
        if let Some(p) = &vs.scene_camera {
            lines.push(format!("camera {p}"));
        }
        painter.text(rect.left_top() + egui::vec2(8.0, 6.0), egui::Align2::LEFT_TOP, lines.join("\n"),
                     egui::FontId::monospace(12.0), Color32::from_white_alpha(200));
    }
    for (i, e) in st.render_error.iter().chain(st.renderer_error.iter()).enumerate() {
        painter.text(rect.left_bottom() + egui::vec2(8.0, -8.0 - 18.0 * i as f32), egui::Align2::LEFT_BOTTOM,
                     e, egui::FontId::proportional(13.0), ui.visuals().error_fg_color);
    }
}

/// Renderers other than Storm ignore the HDRI of Hydra's built-in dome
/// light, so for them the Lights menu's dome becomes a light prim in the
/// session layer. Written only when it changes.
fn sync_dome(doc: &mut Document, _actions: &mut Vec<Action>) {
    let vs = &doc.viewport;
    let s = &vs.settings;
    let allowed = !vs.no_dome.contains_key(&vs.active_renderer) && !vs.no_dome.contains_key(&vs.renderer);
    let wanted = (vs.active_renderer != "HdStormRendererPlugin" && s.dome_light && allowed).then(|| ViewerDome {
        texture: s.dome_texture.clone(),
        intensity: s.dome_intensity,
        rotation: s.dome_rotation,
        camera_visible: s.dome_visible,
    });
    let stale = match &vs.dome_authored {
        None => wanted.is_some(),
        Some(last) => *last != wanted,
    };
    if stale {
        doc.viewport.dome_authored = Some(wanted.clone());
        if let Err(e) = doc.write_stage(|stage| stage.set_viewer_dome(wanted.as_ref())) {
            eprintln!("dome light: {e}");
        }
    }
}

fn current_job(doc: &Document) -> Job {
    let vs = &doc.viewport;
    Job {
        camera: vs.camera_view(),
        settings: vs.settings.clone(),
        selection: doc.selection.iter().cloned().collect(),
        renderer: vs.renderer.clone(),
        renderer_settings: vs
            .setting_overrides
            .get(&vs.renderer)
            .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
            .unwrap_or_default(),
        generation: doc.stage_generation,
    }
}

/// Takes the newest frame, renderer list and pick answer from the worker.
fn sync_from_worker(ctx: &egui::Context, doc: &mut Document, actions: &mut Vec<Action>) {
    let vs = &mut doc.viewport;
    let Some(worker) = vs.worker.as_ref() else { return };
    let mut st = worker.status();
    if let Some((id, why)) = st.dome_refused.take() {
        // Off before the switch: the worker waits for it.
        vs.settings.dome_light = false;
        vs.settings.camera_light = true;
        let name = vs.renderer_name(&id);
        let why = format!(
            "{name} can't read the dome light's image here: Houdini holds the licence it needs (close Houdini to get it back). Lit by the camera light instead. ({})",
            why.lines().next().unwrap_or("")
        );
        vs.no_dome.insert(id, why);
    }
    if let Some(refused) = st.renderer_refused.take() {
        if vs.renderer == refused {
            vs.renderer = st.renderer.clone();
        }
    }
    vs.active_renderer = st.renderer.clone();
    if st.renderer_settings.as_ref().map(|s| &s.0) != vs.renderer_settings.as_ref().map(|s| &s.0) {
        vs.renderer_settings = st.renderer_settings.clone();
    }
    if vs.renderers.is_empty() && !st.renderers.is_empty() {
        vs.renderers = st.renderers.clone();
    }
    if st.frame_id != vs.frame_seen {
        if let Some(f) = st.frame.take() {
            let image = egui::ColorImage::from_rgba_unmultiplied([f.width as usize, f.height as usize], &f.pixels);
            match &mut vs.texture {
                Some(t) => t.set(image, TextureOptions::LINEAR),
                None => vs.texture = Some(ctx.load_texture("viewport", image, TextureOptions::LINEAR)),
            }
        }
        vs.frame_seen = st.frame_id;
    }
    if let (Some(want), Some((id, _))) = (vs.pending_pick, &st.pick) {
        if *id == want {
            match st.pick.take().map(|(_, hit)| hit) {
                Some(Ok(Some(hit))) => actions.push(Action::Reveal(hit.path)),
                Some(Ok(None)) => actions.push(Action::ClearSelection),
                Some(Err(e)) => st.render_error = Some(format!("pick failed: {e}")),
                None => {}
            }
            vs.pending_pick = None;
        }
    }
    drop(st);
    if let Some(wanted) = vs.requested_renderer.take() {
        if vs.renderers.is_empty() {
            vs.requested_renderer = Some(wanted); // try again once the list is in
        } else {
            vs.renderer = vs.resolve_renderer(&wanted);
        }
    }
}

/// Test hooks, once the first frame is up: USDV_TEST_MENU opens the
/// right-click menu, USDV_TEST_RELAUNCH=<renderer id> picks that renderer
/// from the other USD build.
fn vs_test_menu_once(vs: &mut ViewportState) -> bool {
    if vs.texture.is_some() && !vs.test_menu_done {
        vs.test_menu_done = true;
        if let Ok(id) = std::env::var("USDV_TEST_RELAUNCH") {
            // SAFETY: the UI thread; nothing else reads it concurrently.
            unsafe { std::env::remove_var("USDV_TEST_RELAUNCH") };
            vs.relaunch = Some(id);
        }
        return std::env::var_os("USDV_TEST_MENU").is_some();
    }
    false
}

fn handle_input(ui: &egui::Ui, response: &egui::Response, rect: Rect, doc: &mut Document) {
    let delta = response.drag_delta();
    let moved = delta != egui::Vec2::ZERO;
    {
        let vs = &mut doc.viewport;
        let manipulating = moved
            && (response.dragged_by(PointerButton::Primary)
                || response.dragged_by(PointerButton::Middle)
                || response.dragged_by(PointerButton::Secondary));
        if manipulating && vs.scene_camera.is_some() {
            // Like usdview: moving the view leaves the scene camera.
            vs.scene_camera = None;
        }
        if moved && response.dragged_by(PointerButton::Primary) {
            vs.camera.tumble(delta.x, delta.y);
        } else if moved && response.dragged_by(PointerButton::Middle) {
            vs.camera.pan(delta.x, delta.y, rect.height());
        } else if moved && response.dragged_by(PointerButton::Secondary) {
            vs.camera.dolly((delta.y as f64 * 0.01).exp());
        }
        if response.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll != 0.0 {
                vs.scene_camera = None;
                vs.camera.dolly((-scroll as f64 * 0.002).exp());
            }
        }
    }

    if response.hovered() && !ui.ctx().egui_wants_keyboard_input() {
        if ui.input(|i| i.key_pressed(egui::Key::F)) {
            let target = doc.selection.clone().unwrap_or_else(|| "/".into());
            frame(doc, &target);
        }
        if ui.input(|i| i.key_pressed(egui::Key::A)) {
            frame(doc, "/");
        }
    }
}
