//! File > Settings: where the render engines are installed (the renderer
//! config). Renderer plugins register before USD starts, so changes take
//! effect on restart; "Save and restart" does that.

use std::path::{Path, PathBuf};

use eframe::egui::{self, RichText};
use usd_openusd::{ColorConfig, RendererConfig, RendererEntry};

pub struct SettingsWindow {
    pub open: bool,
    /// The config the app started with (shown, and the starting point).
    active: Option<PathBuf>,
    /// Being edited. Vars as a list so they can be renamed and reordered.
    config: RendererConfig,
    vars: Vec<(String, String)>,
    loaded: bool,
    message: Option<(bool, String)>,
    /// What the renderer config said at startup (Help shows it too).
    notes: Vec<String>,
}

impl SettingsWindow {
    pub fn new(active: Option<PathBuf>, notes: Vec<String>) -> Self {
        Self { open: false, active, config: RendererConfig::default(), vars: Vec::new(), loaded: false, message: None, notes }
    }

    fn load(&mut self) {
        self.config = self
            .active
            .as_deref()
            .and_then(|p| usd_openusd::load_renderer_config(p).ok())
            .unwrap_or_default();
        self.vars = self.config.vars.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        self.loaded = true;
        self.message = None;
    }

    fn current(&self) -> RendererConfig {
        let mut c = self.config.clone();
        c.vars = self.vars.iter().filter(|(k, _)| !k.trim().is_empty()).map(|(k, v)| (k.trim().to_string(), v.clone())).collect();
        c
    }

    /// Saves to the user's config. Returns true when saved.
    fn save(&mut self) -> bool {
        let Some(path) = usd_openusd::user_renderer_config() else {
            self.message = Some((false, "No per-user settings folder (%APPDATA% / ~/.config) to save into.".into()));
            return false;
        };
        match usd_openusd::save_renderer_config(&path, &self.current()) {
            Ok(()) => {
                self.message = Some((true, format!("Saved to {}. Restart to use it.", path.display())));
                true
            }
            Err(e) => {
                self.message = Some((false, e));
                false
            }
        }
    }

    /// Returns true when "Save and restart" was pressed and saving worked.
    pub fn show(&mut self, ctx: &egui::Context) -> bool {
        if !self.open {
            self.loaded = false;
            return false;
        }
        if !self.loaded {
            self.load();
        }
        let mut open = true;
        let mut restart = false;
        egui::Window::new("Settings")
            .open(&mut open)
            .default_size([760.0, 640.0])
            .resizable(true)
            .show(ctx, |ui| {
                ui.heading("Render engines");
                ui.label("Where each render engine's Hydra plugin is installed. Plugins only load if they were built for the same USD as this viewer.");
                let usd = if usd_openusd::usd_runtime() == "houdini" { "Houdini's USD" } else { "the bundled OpenUSD" };
                ui.weak(format!(
                    "This viewer runs on {usd}. Renderers marked for the other USD (Karma needs Houdini's) show in the renderer menu and restart the viewer on it; that needs Houdini installed (HFS below)."
                ));
                match &self.active {
                    Some(p) => ui.weak(format!("Started with {}", p.display())),
                    None => ui.weak("Started without a renderer config: Storm only"),
                };
                if let Some(user) = usd_openusd::user_renderer_config() {
                    ui.weak(format!("Saves to {} (yours; it wins over the shared one)", user.display()));
                }
                ui.separator();

                egui::ScrollArea::vertical().auto_shrink([false, false]).max_height(ui.available_height() - 70.0).show(ui, |ui| {
                    let resolved = self.current();
                    color_ui(ui, &mut self.config.color, &resolved);
                    ui.add_space(8.0);
                    ui.separator();
                    self.vars_ui(ui, &resolved);
                    ui.add_space(8.0);
                    let mut remove = None;
                    for (i, r) in self.config.renderers.iter_mut().enumerate() {
                        if renderer_ui(ui, i, r, &resolved, &self.notes) {
                            remove = Some(i);
                        }
                    }
                    if let Some(i) = remove {
                        self.config.renderers.remove(i);
                    }
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label("Add:");
                        for (label, entry) in templates() {
                            if ui.button(label).clicked() {
                                for (k, v) in template_vars(label) {
                                    if !self.vars.iter().any(|(n, _)| n == k) {
                                        self.vars.push((k.to_string(), v.to_string()));
                                    }
                                }
                                self.config.renderers.push(entry);
                            }
                        }
                    });
                });

                ui.separator();
                if let Some((ok, msg)) = &self.message {
                    let color = if *ok { ui.visuals().text_color() } else { ui.visuals().error_fg_color };
                    ui.colored_label(color, msg);
                }
                ui.horizontal(|ui| {
                    if ui.button("Save").clicked() {
                        self.save();
                    }
                    if ui.button("Save and restart").clicked() && self.save() {
                        restart = true;
                    }
                    if ui.button("Revert").on_hover_text("Back to the config the viewer started with").clicked() {
                        self.load();
                    }
                });
            });
        self.open = open;
        restart
    }

    fn vars_ui(&mut self, ui: &mut egui::Ui, resolved: &RendererConfig) {
        ui.strong("Folders").on_hover_text("Named folders the renderers below use as ${NAME}. Environment variables of the same name win.");
        let mut remove = None;
        ui.vertical(|ui| {
            for (i, (name, value)) in self.vars.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(name).desired_width(140.0).hint_text("NAME"));
                ui.add(egui::TextEdit::singleline(value).desired_width(460.0));
                ui.horizontal(|ui| {
                    if ui.small_button("Browse...").clicked() {
                        if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                            *value = dir.display().to_string().replace('\\', "/");
                        }
                    }
                    if ui.small_button("Remove").clicked() {
                        remove = Some(i);
                    }
                });
                exists_mark(ui, &resolved.expand(value));
                });
            }
        });
        if let Some(i) = remove {
            self.vars.remove(i);
        }
        if ui.small_button("Add folder").clicked() {
            self.vars.push((String::new(), String::new()));
        }
    }
}

/// One renderer entry. Returns true when it should be removed.
fn color_ui(ui: &mut egui::Ui, color: &mut Option<ColorConfig>, resolved: &RendererConfig) {
    ui.heading("Colour");
    ui.label("An OpenColorIO config for the viewport's display transform (ACES). It is also set as OCIO for the render engines, so Arnold reads textures in its colour spaces.");
    let c = color.get_or_insert_with(ColorConfig::default);
    ui.horizontal(|ui| {
        ui.label("OCIO config");
        ui.add(egui::TextEdit::singleline(&mut c.ocio).desired_width(460.0).hint_text("empty: $OCIO from the environment"));
        if ui.small_button("Browse").clicked() {
            if let Some(f) = rfd::FileDialog::new().add_filter("OCIO config", &["ocio"]).pick_file() {
                c.ocio = f.display().to_string().replace('\\', "/");
            }
        }
        if !c.ocio.is_empty() {
            exists_mark(ui, &resolved.expand(&c.ocio));
        }
    });
    let path = if c.ocio.is_empty() { std::env::var("OCIO").unwrap_or_default() } else { resolved.expand(&c.ocio) };
    thread_local! {
        static READ: std::cell::RefCell<(String, Vec<(String, Vec<String>)>)> = Default::default();
    }
    let displays = READ.with_borrow_mut(|(read, displays)| {
        if *read != path {
            *displays = std::fs::read_to_string(&path).map(|t| usd_openusd::ocio_displays(&t)).unwrap_or_default();
            *read = path.clone();
        }
        displays.clone()
    });
    if displays.is_empty() {
        ui.weak("No displays read from the config: the viewport uses plain sRGB.");
    } else {
        ui.horizontal(|ui| {
            ui.label("Opens with");
            let shown = if c.display.is_empty() { displays[0].0.clone() } else { c.display.clone() };
            egui::ComboBox::from_id_salt("ocio_display").selected_text(&shown).show_ui(ui, |ui| {
                for (d, _) in &displays {
                    ui.selectable_value(&mut c.display, d.clone(), d);
                }
            });
            let views = displays.iter().find(|(d, _)| *d == shown).map(|(_, v)| v.clone()).unwrap_or_default();
            let view = if c.view.is_empty() { "(first)".to_string() } else { c.view.clone() };
            egui::ComboBox::from_id_salt("ocio_view").selected_text(view).show_ui(ui, |ui| {
                for v in &views {
                    ui.selectable_value(&mut c.view, v.clone(), v);
                }
            });
        });
    }
    ui.horizontal(|ui| {
        ui.label("Render colour space");
        ui.add(egui::TextEdit::singleline(&mut c.colorspace).desired_width(220.0).hint_text("scene_linear (ACEScg)"));
    })
    .response
    .on_hover_text("The space the renderer's image is in. Empty uses the config's scene_linear role; \"Linear Rec.709 (sRGB)\" matches Storm's sRGB-texture workflow more closely.");
    if *c == ColorConfig::default() {
        *color = None;
    }
}

fn renderer_ui(ui: &mut egui::Ui, i: usize, r: &mut RendererEntry, resolved: &RendererConfig, notes: &[String]) -> bool {
    let mut remove = false;
    let status = notes.iter().find(|n| n.starts_with(&format!("{}:", r.name))).map(|n| n[r.name.len() + 1..].trim().to_string());
    let mut title = RichText::new(if r.name.is_empty() { "(unnamed)" } else { &r.name }).strong();
    if !r.enabled {
        title = title.weak();
    }
    egui::CollapsingHeader::new(title).id_salt(("renderer", i)).default_open(true).show(ui, |ui| {
        if let Some(status) = status {
            ui.weak(format!("At startup: {status}"));
        }
        ui.horizontal(|ui| {
            ui.label("Name");
            ui.add(egui::TextEdit::singleline(&mut r.name).desired_width(240.0));
            ui.checkbox(&mut r.enabled, "Enabled");
            if ui.small_button("Remove renderer").clicked() {
                remove = true;
            }
        });
        path_list(ui, "Plugin folders (hold plugInfo.json)", &mut r.plugin_paths, resolved);
        path_list(ui, "Library folders (DLLs the plugin needs, e.g. Arnold's bin)", &mut r.library_paths, resolved);
        ui.label("Environment");
        let mut env: Vec<(String, String)> = r.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        let mut changed = false;
        let mut drop_at = None;
        ui.vertical(|ui| {
            for (j, (k, v)) in env.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                changed |= ui.add(egui::TextEdit::singleline(k).desired_width(140.0)).changed();
                changed |= ui.add(egui::TextEdit::singleline(v).desired_width(460.0)).changed();
                if ui.small_button("Remove").clicked() {
                    drop_at = Some(j);
                }
                });
            }
        });
        if ui.small_button("Add variable").clicked() {
            env.push((format!("VAR{}", env.len() + 1), String::new()));
            changed = true;
        }
        if let Some(j) = drop_at {
            env.remove(j);
            changed = true;
        }
        if changed {
            r.env = env.into_iter().collect();
        }
        if !r.viewport_settings.is_empty() {
            ui.weak(format!("{} extra viewport settings (edit renderers.json to change)", r.viewport_settings.len()));
        }
    });
    remove
}

fn path_list(ui: &mut egui::Ui, label: &str, paths: &mut Vec<String>, resolved: &RendererConfig) {
    ui.label(label);
    let mut remove = None;
    ui.vertical(|ui| {
        for (j, p) in paths.iter_mut().enumerate() {
            ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(p).desired_width(520.0));
            ui.horizontal(|ui| {
                if ui.small_button("Browse...").clicked() {
                    if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                        *p = dir.display().to_string().replace('\\', "/");
                    }
                }
                if ui.small_button("Remove").clicked() {
                    remove = Some(j);
                }
            });
            exists_mark(ui, &resolved.expand(p));
            });
        }
    });
    if let Some(j) = remove {
        paths.remove(j);
    }
    if ui.small_button("Add folder").clicked() {
        paths.push(String::new());
    }
}

/// "found" or "missing", with the expanded path on hover.
fn exists_mark(ui: &mut egui::Ui, path: &str) {
    if path.is_empty() {
        ui.label("");
    } else if Path::new(path).exists() {
        ui.weak("found").on_hover_text(path);
    } else {
        ui.colored_label(ui.visuals().error_fg_color, "missing").on_hover_text(path);
    }
}

/// Starting points for the Add buttons.
fn templates() -> Vec<(&'static str, RendererEntry)> {
    vec![
        (
            "Arnold (arnold-usd)",
            RendererEntry {
                name: "Arnold".into(),
                enabled: true,
                plugin_paths: vec!["${ARNOLD_USD_ROOT}/plugin".into()],
                library_paths: vec!["${ARNOLD_SDK}/bin".into()],
                usd: Some("bundled".into()),
                renderer_ids: [("HdArnoldRendererPlugin".to_string(), "Arnold".to_string())].into(),
                ..Default::default()
            },
        ),
        (
            "Arnold (HtoA)",
            RendererEntry {
                name: "Arnold (HtoA)".into(),
                enabled: true,
                plugin_paths: vec!["${HTOA_ROOT}/dso/usd_plugins".into()],
                library_paths: vec!["${HTOA_ROOT}/scripts/bin".into()],
                usd: Some("houdini".into()),
                renderer_ids: [("HdArnoldRendererPlugin".to_string(), "Arnold".to_string())].into(),
                ..Default::default()
            },
        ),
        (
            "Karma (Houdini)",
            RendererEntry {
                name: "Karma (Houdini)".into(),
                enabled: true,
                plugin_paths: vec!["${HFS}/houdini/dso/usd_plugins".into()],
                env: [("HFS".to_string(), "${HFS}".to_string()), ("HH".to_string(), "${HFS}/houdini".to_string())].into(),
                usd: Some("houdini".into()),
                renderer_ids: [
                    ("BRAY_HdKarma".to_string(), "Karma CPU".to_string()),
                    ("BRAY_HdKarmaXPU".to_string(), "Karma XPU".to_string()),
                ]
                .into(),
                hide: [(
                    "BRAY_HdKarma".to_string(),
                    "Karma CPU needs Houdini's VEX shader libraries (opdef:), which only Houdini and husk load; use Karma XPU"
                        .to_string(),
                )]
                .into(),
                ..Default::default()
            },
        ),
        ("Other", RendererEntry { name: "New renderer".into(), enabled: true, ..Default::default() }),
    ]
}

fn template_vars(label: &str) -> Vec<(&'static str, &'static str)> {
    match label {
        "Arnold (arnold-usd)" => vec![
            ("ARNOLD_SDK", ""),
            ("ARNOLD_USD_ROOT", ""),
        ],
        "Arnold (HtoA)" => vec![("HTOA_ROOT", "")],
        "Karma (Houdini)" => vec![(
            "HFS",
            if cfg!(windows) { "C:/Program Files/Side Effects Software/Houdini 22.0.508" } else { "/opt/hfs22.0.508" },
        )],
        _ => vec![],
    }
}
