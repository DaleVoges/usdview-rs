//! The prim tree: lazily fetched, flattened into rows, drawn as a virtual table.

use std::collections::{HashMap, HashSet};

use eframe::egui::{self, Align, Color32, RichText, Sense};
use egui_extras::{Column, TableBuilder};
use usd_core::{PrimFilter, PrimSummary, Stage};

use crate::app::{Action, Document};

/// Stop expanding "all below" past this many rows, so a huge stage stays usable.
const EXPAND_ALL_LIMIT: usize = 20_000;
const FIND_LIMIT: usize = 1_000;

#[derive(Default)]
pub struct TreeState {
    children: HashMap<String, Result<Vec<PrimSummary>, String>>,
    pub expanded: HashSet<String>,
    rows: Vec<Row>,
    rows_dirty: bool,
    built_for: Option<PrimFilter>,
    scroll_to: Option<String>,
    find_text: String,
    find_results: Vec<String>,
    find_index: usize,
    find_error: Option<String>,
    pub focus_find: bool,
}

struct Row {
    depth: usize,
    prim: PrimSummary,
}

enum TreeEdit {
    Toggle(String),
    ExpandAll(String),
    CollapseAll(String),
}

impl TreeState {
    /// The summary of a prim if it's in the drawn tree.
    pub fn summary(&self, path: &str) -> Option<&PrimSummary> {
        self.rows.iter().map(|r| &r.prim).find(|p| p.path == path)
    }

    /// Forget cached children (the stage changed). Expansion is kept.
    pub fn invalidate(&mut self) {
        self.children.clear();
        self.rows_dirty = true;
    }

    /// Expand every ancestor of `path` and scroll to it on the next frame.
    pub fn reveal(&mut self, path: &str) {
        let mut prefix = String::new();
        let parts: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        for part in parts.iter().take(parts.len().saturating_sub(1)) {
            prefix.push('/');
            prefix.push_str(part);
            self.expanded.insert(prefix.clone());
        }
        self.scroll_to = Some(path.to_string());
        self.rows_dirty = true;
    }

    fn children_of(&mut self, stage: &dyn Stage, path: &str, filter: PrimFilter) -> &[PrimSummary] {
        let entry = self
            .children
            .entry(path.to_string())
            .or_insert_with(|| stage.children(path, filter).map_err(|e| e.to_string()));
        match entry {
            Ok(v) => v,
            Err(_) => &[],
        }
    }

    fn rebuild(&mut self, stage: &dyn Stage, filter: PrimFilter) {
        if self.built_for != Some(filter) {
            self.children.clear();
            self.built_for = Some(filter);
        }
        let mut rows = Vec::new();
        self.walk(stage, filter, "/", 0, &mut rows);
        self.rows = rows;
        self.rows_dirty = false;
    }

    fn walk(&mut self, stage: &dyn Stage, filter: PrimFilter, path: &str, depth: usize, rows: &mut Vec<Row>) {
        let kids = self.children_of(stage, path, filter).to_vec();
        for prim in kids {
            let open = prim.has_children && self.expanded.contains(&prim.path);
            let child_path = prim.path.clone();
            rows.push(Row { depth, prim });
            if open {
                self.walk(stage, filter, &child_path, depth + 1, rows);
            }
        }
    }

    fn expand_all(&mut self, stage: &dyn Stage, filter: PrimFilter, path: &str) {
        let mut stack = vec![path.to_string()];
        let mut count = 0;
        while let Some(p) = stack.pop() {
            self.expanded.insert(p.clone());
            for c in self.children_of(stage, &p, filter).to_vec() {
                count += 1;
                if c.has_children && count < EXPAND_ALL_LIMIT {
                    stack.push(c.path);
                }
            }
        }
    }

    fn collapse_all(&mut self, path: &str) {
        let prefix = format!("{path}/");
        self.expanded.retain(|p| p != path && !p.starts_with(&prefix));
    }

    fn run_find(&mut self, stage: &dyn Stage, filter: PrimFilter) -> Option<String> {
        self.find_results.clear();
        self.find_index = 0;
        self.find_error = None;
        if self.find_text.trim().is_empty() {
            return None;
        }
        match stage.find(self.find_text.trim(), filter, FIND_LIMIT) {
            Ok(r) => self.find_results = r,
            Err(e) => self.find_error = Some(e.to_string()),
        }
        self.find_results.first().cloned()
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Eye {
    Visible,
    Hidden,
    ByParent,
}

/// A clickable eye: open when visible, struck through when hidden, dim when
/// a parent hides it.
fn eye(ui: &mut egui::Ui, look: Eye, enabled: bool) -> egui::Response {
    let size = egui::vec2(18.0, ui.spacing().interact_size.y.min(18.0));
    let (rect, response) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let v = ui.visuals();
    let color = match look {
        Eye::Visible if response.hovered() && enabled => v.strong_text_color(),
        Eye::Visible => v.text_color(),
        Eye::Hidden => v.warn_fg_color,
        Eye::ByParent => v.weak_text_color(),
    };
    let stroke = egui::Stroke::new(1.3, color);
    let c = rect.center();
    let (w, h) = (rect.width() * 0.42, rect.height() * 0.26);
    // Almond outline: an upper and a lower arc between the two corners.
    let n = 14;
    let mut points = Vec::with_capacity(n * 2);
    for i in 0..=n {
        let t = i as f32 / n as f32;
        points.push(egui::pos2(c.x - w + 2.0 * w * t, c.y - h * (std::f32::consts::PI * t).sin()));
    }
    for i in (1..n).rev() {
        let t = i as f32 / n as f32;
        points.push(egui::pos2(c.x - w + 2.0 * w * t, c.y + h * (std::f32::consts::PI * t).sin()));
    }
    let painter = ui.painter();
    painter.add(egui::Shape::closed_line(points, stroke));
    if look == Eye::Hidden {
        painter.circle_stroke(c, h * 0.55, stroke);
        painter.line_segment([c + egui::vec2(-w, h * 1.6), c + egui::vec2(w, -h * 1.6)], egui::Stroke::new(1.6, color));
    } else {
        painter.circle_filled(c, h * 0.6, color);
    }
    response
}

fn prim_color(ui: &egui::Ui, p: &PrimSummary) -> Color32 {
    let v = ui.visuals();
    if !p.active {
        v.weak_text_color()
    } else if p.is_abstract {
        Color32::from_rgb(190, 140, 230)
    } else if !p.defined {
        v.weak_text_color()
    } else if p.is_instance {
        Color32::from_rgb(120, 170, 255)
    } else if p.is_instance_proxy {
        Color32::from_rgb(130, 200, 220)
    } else {
        v.text_color()
    }
}

/// Expand/collapse triangle, painted so it doesn't depend on font glyphs.
fn disclosure(ui: &mut egui::Ui, open: bool, size: f32) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(size, size), Sense::click());
    let color = if response.hovered() {
        ui.visuals().strong_text_color()
    } else {
        ui.visuals().text_color()
    };
    let c = rect.center();
    let r = size * 0.28;
    let points = if open {
        vec![c + egui::vec2(-r, -r * 0.6), c + egui::vec2(r, -r * 0.6), c + egui::vec2(0.0, r * 0.8)]
    } else {
        vec![c + egui::vec2(-r * 0.6, -r), c + egui::vec2(r * 0.8, 0.0), c + egui::vec2(-r * 0.6, r)]
    };
    ui.painter().add(egui::Shape::convex_polygon(points, color, egui::Stroke::NONE));
    response
}

fn find_bar(ui: &mut egui::Ui, doc: &mut Document, filter: PrimFilter, actions: &mut Vec<Action>) {
    let tree = &mut doc.tree;
    ui.horizontal(|ui| {
        let edit = egui::TextEdit::singleline(&mut tree.find_text)
            .hint_text("Find prims by name (Ctrl+F)")
            .desired_width(ui.available_width() - 110.0);
        let response = ui.add(edit);
        if tree.focus_find {
            response.request_focus();
            tree.focus_find = false;
        }
        if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            if let Some(first) = tree.run_find(doc.stage.as_ref(), filter) {
                actions.push(Action::Reveal(first));
            }
        }
        let n = tree.find_results.len();
        let mut step = |delta: isize| {
            if n > 0 {
                tree.find_index = (tree.find_index as isize + delta).rem_euclid(n as isize) as usize;
                actions.push(Action::Reveal(tree.find_results[tree.find_index].clone()));
            }
        };
        if ui.small_button("<").on_hover_text("Previous match").clicked() {
            step(-1);
        }
        if ui.small_button(">").on_hover_text("Next match").clicked() {
            step(1);
        }
        if n > 0 {
            let more = if n >= FIND_LIMIT { "+" } else { "" };
            ui.weak(format!("{}/{n}{more}", tree.find_index + 1));
        }
    });
    if let Some(e) = &doc.tree.find_error {
        ui.colored_label(ui.visuals().error_fg_color, e);
    }
}

pub fn show(ui: &mut egui::Ui, doc: &mut Document, filter: PrimFilter, actions: &mut Vec<Action>) {
    find_bar(ui, doc, filter, actions);
    ui.separator();

    if doc.tree.rows_dirty || doc.tree.built_for != Some(filter) {
        doc.tree.rebuild(doc.stage.as_ref(), filter);
    }
    if let Some(Err(e)) = doc.tree.children.get("/") {
        ui.colored_label(ui.visuals().error_fg_color, e);
    }

    let scroll_index = doc
        .tree
        .scroll_to
        .take()
        .and_then(|target| doc.tree.rows.iter().position(|r| r.prim.path == target));

    let row_height = ui.text_style_height(&egui::TextStyle::Body) + 4.0;
    let indent = 16.0;
    let mut edits = Vec::new();
    let selection = doc.selection.clone();

    let mut table = TableBuilder::new(ui)
        .id_salt("prim_tree")
        .striped(true)
        .resizable(true)
        .sense(Sense::click())
        .auto_shrink(false)
        .cell_layout(egui::Layout::left_to_right(Align::Center))
        .column(Column::remainder().at_least(180.0).clip(true))
        .column(Column::initial(120.0).at_least(40.0).clip(true))
        .column(Column::initial(80.0).at_least(30.0).clip(true))
        .column(Column::exact(30.0));
    if let Some(i) = scroll_index {
        table = table.scroll_to_row(i, Some(Align::Center));
    }

    let rows = &doc.tree.rows;
    let expanded = &doc.tree.expanded;
    table
        .header(row_height, |mut header| {
            header.col(|ui| {
                ui.strong("Prim");
            });
            header.col(|ui| {
                ui.strong("Type");
            });
            header.col(|ui| {
                ui.strong("Kind");
            });
            header.col(|ui| {
                ui.strong("Vis").on_hover_text("Click the eye to hide or show a prim (H with a prim selected). A dim eye: hidden by a parent.");
            });
        })
        .body(|body| {
            body.rows(row_height, rows.len(), |mut row| {
                let r = &rows[row.index()];
                let p = &r.prim;
                row.set_selected(selection.as_deref() == Some(p.path.as_str()));

                row.col(|ui| {
                    ui.add_space(r.depth as f32 * indent);
                    if p.has_children {
                        let open = expanded.contains(&p.path);
                        let resp = disclosure(ui, open, indent);
                        if resp.clicked() {
                            if ui.input(|i| i.modifiers.shift) {
                                edits.push(if open {
                                    TreeEdit::CollapseAll(p.path.clone())
                                } else {
                                    TreeEdit::ExpandAll(p.path.clone())
                                });
                            } else {
                                edits.push(TreeEdit::Toggle(p.path.clone()));
                            }
                        }
                    } else {
                        ui.add_space(indent);
                    }
                    let mut name = RichText::new(&p.name).color(prim_color(ui, p));
                    if !p.defined || p.is_instance_proxy {
                        name = name.italics();
                    }
                    ui.label(name);
                    if !p.active {
                        ui.weak("unloaded");
                    } else if p.has_payload {
                        let tag = if p.loaded { "payload" } else { "unloaded" };
                        ui.weak(tag);
                    }
                });
                row.col(|ui| {
                    ui.label(&p.type_name);
                });
                row.col(|ui| {
                    ui.label(&p.kind);
                });
                row.col(|ui| {
                    let hidden = p.visibility == "invisible";
                    let (look, tip) = match (p.visibility.as_str(), p.hidden_by_parent) {
                        ("", _) => return,
                        ("invisible", _) => (Eye::Hidden, "Hidden: click to show (H)"),
                        (_, true) => (Eye::ByParent, "Hidden by a parent: click to hide this one too"),
                        _ => (Eye::Visible, "Visible: click to hide (H)"),
                    };
                    // Inside an instance: shared, can't be edited one by one.
                    let editable = !p.is_instance_proxy;
                    let tip = if editable { tip } else { "Part of an instance: hide the instance instead" };
                    if eye(ui, look, editable).on_hover_text(tip).clicked() && editable {
                        actions.push(Action::SetVisible(p.path.clone(), hidden));
                    }
                });

                let response = row.response();
                if response.clicked() {
                    actions.push(Action::Select(p.path.clone()));
                }
                if response.double_clicked() && p.has_children {
                    edits.push(TreeEdit::Toggle(p.path.clone()));
                }
                response.context_menu(|ui| {
                    if ui.button("Copy path").clicked() {
                        ui.ctx().copy_text(p.path.clone());
                        ui.close();
                    }
                    if p.has_children {
                        if ui.button("Expand all below").clicked() {
                            edits.push(TreeEdit::ExpandAll(p.path.clone()));
                            ui.close();
                        }
                        if ui.button("Collapse all below").clicked() {
                            edits.push(TreeEdit::CollapseAll(p.path.clone()));
                            ui.close();
                        }
                    }
                    ui.separator();
                    let editable = !p.is_instance_proxy;
                    if !p.visibility.is_empty() {
                        let hidden = p.visibility == "invisible";
                        let label = if hidden { "Show" } else { "Hide" };
                        if ui.add_enabled(editable, egui::Button::new(label).shortcut_text("H")).clicked() {
                            actions.push(Action::SetVisible(p.path.clone(), hidden));
                            ui.close();
                        }
                    }
                    // Unload: payloads are unloaded; anything else is
                    // deactivated, which drops it from the scene and frees it.
                    if !p.active {
                        if ui.button("Load").on_hover_text("Activate it again").clicked() {
                            actions.push(Action::SetActive(p.path.clone(), true));
                            ui.close();
                        }
                    } else {
                        if p.has_payload && !p.loaded {
                            if ui.button("Load").on_hover_text("Load payloads at and below this prim").clicked() {
                                actions.push(Action::Load(p.path.clone()));
                                ui.close();
                            }
                        }
                        let unload = ui
                            .add_enabled(editable && p.path != "/", egui::Button::new("Unload"))
                            .on_hover_text(if p.has_payload && p.loaded {
                                "Unload its payload"
                            } else {
                                "Deactivate it: drops it and everything below from the scene, freeing memory. Load brings it back."
                            });
                        if unload.clicked() {
                            if p.has_payload && p.loaded {
                                actions.push(Action::Unload(p.path.clone()));
                            } else {
                                actions.push(Action::SetActive(p.path.clone(), false));
                            }
                            ui.close();
                        }
                        if p.has_payload && p.loaded && ui.button("Load payloads below").on_hover_text("Load any unloaded payloads under it").clicked() {
                            actions.push(Action::Load(p.path.clone()));
                            ui.close();
                        }
                    }
                    ui.separator();
                    if ui.button("Reset hidden and unloaded").on_hover_text("Undo every hide and deactivate in this session").clicked() {
                        actions.push(Action::ClearViewEdits);
                        ui.close();
                    }
                });
            });
        });

    let stage = doc.stage.as_ref();
    for edit in edits {
        match edit {
            TreeEdit::Toggle(path) => {
                if !doc.tree.expanded.remove(&path) {
                    doc.tree.expanded.insert(path);
                }
            }
            TreeEdit::ExpandAll(path) => doc.tree.expand_all(stage, filter, &path),
            TreeEdit::CollapseAll(path) => doc.tree.collapse_all(&path),
        }
        doc.tree.rows_dirty = true;
    }
}
