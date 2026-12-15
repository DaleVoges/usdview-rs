//! Right-hand panel: properties, metadata, composition and layers of the selection.

use eframe::egui::{self, Color32, RichText, Sense};
use egui_extras::{Column, TableBuilder};
use usd_core::{LayerInfo, PrimDetails, PropertyKind};

use crate::app::{Action, Document};

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Tab {
    #[default]
    Properties,
    Metadata,
    Composition,
    Layers,
}

#[derive(Default)]
pub struct InspectorState {
    tab: Tab,
    filter: String,
    pub selected_property: Option<String>,
    /// Full value of the selected property, keyed by prim|property|time.
    full_value: Option<(String, Result<String, String>)>,
}

/// "/a/b.attr" or "/a/b.rel[/c]" -> "/a/b"; prim paths are returned unchanged.
fn prim_part(path: &str) -> String {
    let last_slash = path.rfind('/').unwrap_or(0);
    match path[last_slash..].find('.') {
        Some(dot) => path[..last_slash + dot].to_string(),
        None => path.to_string(),
    }
}

/// Last path component of a layer identifier, for compact display.
fn short_layer(identifier: &str) -> &str {
    identifier.rsplit(['/', '\\']).next().unwrap_or(identifier)
}

fn row_height(ui: &egui::Ui) -> f32 {
    ui.text_style_height(&egui::TextStyle::Body) + 4.0
}

pub fn show(ui: &mut egui::Ui, doc: &mut Document, actions: &mut Vec<Action>) {
    ui.horizontal_wrapped(|ui| {
        let tab = &mut doc.inspector.tab;
        ui.selectable_value(tab, Tab::Properties, "Properties");
        ui.selectable_value(tab, Tab::Metadata, "Metadata");
        ui.selectable_value(tab, Tab::Composition, "Composition");
        ui.selectable_value(tab, Tab::Layers, "Layers");
    });
    ui.separator();

    if doc.inspector.tab == Tab::Layers {
        layers_tab(ui, doc);
        return;
    }

    let details = match &doc.details {
        None => {
            ui.weak("Select a prim in the tree.");
            return;
        }
        Some(Err(e)) => {
            ui.colored_label(ui.visuals().error_fg_color, e);
            return;
        }
        Some(Ok(d)) => d.clone(),
    };

    prim_header(ui, &details, actions);
    ui.separator();
    match doc.inspector.tab {
        Tab::Properties => properties_tab(ui, doc, &details, actions),
        Tab::Metadata => metadata_tab(ui, &details),
        Tab::Composition => composition_tab(ui, &details),
        Tab::Layers => unreachable!(),
    }
}

fn prim_header(ui: &mut egui::Ui, d: &PrimDetails, actions: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(&d.path).monospace().strong());
        if ui.small_button("Copy").clicked() {
            ui.ctx().copy_text(d.path.clone());
        }
    });
    egui::Grid::new("prim_header").num_columns(2).spacing([16.0, 2.0]).show(ui, |ui| {
        let field = |ui: &mut egui::Ui, name: &str, value: &str| {
            if !value.is_empty() {
                ui.weak(name);
                ui.label(value);
                ui.end_row();
            }
        };
        let type_name = if d.type_name.is_empty() { "(typeless)" } else { &d.type_name };
        field(ui, "Type", &format!("{} {}", d.specifier, type_name));
        field(ui, "Kind", &d.kind);
        if !d.active {
            field(ui, "Active", "no");
        }
        if !d.applied_schemas.is_empty() {
            field(ui, "API schemas", &d.applied_schemas.join(", "));
        }
        if d.instanceable {
            field(ui, "Instanceable", "yes");
        }
        if d.has_payload {
            field(ui, "Payload", if d.loaded { "loaded" } else { "unloaded" });
        }
        if d.is_instance {
            ui.weak("Prototype");
            if ui.link(&d.prototype).clicked() {
                actions.push(Action::Reveal(d.prototype.clone()));
            }
            ui.end_row();
        }
        for vs in &d.variant_sets {
            ui.weak(format!("Variant {}", vs.name));
            ui.label(format!("{}   [{}]", vs.selection, vs.variants.join(", ")))
                .on_hover_text("Switching variants comes in a later phase");
            ui.end_row();
        }
    });
    if !d.computed.is_empty() {
        egui::CollapsingHeader::new("Computed").id_salt("computed").show(ui, |ui| {
            egui::Grid::new("computed_grid").num_columns(2).spacing([16.0, 2.0]).show(ui, |ui| {
                for c in &d.computed {
                    ui.weak(&c.name);
                    ui.label(RichText::new(&c.value).monospace());
                    ui.end_row();
                }
            });
        });
    }
}

fn properties_tab(ui: &mut egui::Ui, doc: &mut Document, d: &PrimDetails, actions: &mut Vec<Action>) {
    let time = doc.time();
    let state = &mut doc.inspector;
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(&mut state.filter).hint_text("Filter properties").desired_width(180.0));
        ui.weak(format!("{} properties", d.properties.len()));
    });

    // Value pane for the selected property, docked at the bottom.
    if let Some(name) = state.selected_property.clone() {
        let key = format!("{}|{}|{:?}", d.path, name, time);
        if state.full_value.as_ref().map(|(k, _)| k) != Some(&key) {
            let value = doc.stage.property_value(&d.path, &name, time).map_err(|e| e.to_string());
            state.full_value = Some((key, value));
        }
        let prop = d.properties.iter().find(|p| p.name == name);
        egui::Panel::bottom("value_pane")
            .resizable(true)
            .default_size(200.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.strong(&name);
                    if let Some(p) = prop {
                        ui.weak(format!("{}  ·  {}", p.type_name, p.source));
                        if p.num_time_samples > 0 {
                            ui.weak(format!("· {} time samples", p.num_time_samples));
                        }
                    }
                    if let Some((_, Ok(v))) = &state.full_value {
                        if ui.small_button("Copy value").clicked() {
                            ui.ctx().copy_text(v.clone());
                        }
                    }
                });
                if let Some(p) = prop.filter(|p| !p.targets.is_empty()) {
                    ui.horizontal_wrapped(|ui| {
                        ui.weak(if p.kind == PropertyKind::Relationship { "Targets:" } else { "Connections:" });
                        for t in &p.targets {
                            if ui.link(t).clicked() {
                                actions.push(Action::Reveal(prim_part(t)));
                            }
                        }
                    });
                }
                egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| match &state.full_value {
                    Some((_, Ok(v))) => {
                        let mut text = v.as_str();
                        ui.add(egui::TextEdit::multiline(&mut text).code_editor().desired_width(f32::INFINITY));
                    }
                    Some((_, Err(e))) => {
                        ui.colored_label(ui.visuals().error_fg_color, e);
                    }
                    None => {}
                });
            });
    }

    let needle = state.filter.to_lowercase();
    let props: Vec<_> = d
        .properties
        .iter()
        .filter(|p| needle.is_empty() || p.name.to_lowercase().contains(&needle))
        .collect();
    let h = row_height(ui);
    let weak = ui.visuals().weak_text_color();
    let rel_color = Color32::from_rgb(220, 180, 110);
    let mut clicked = None;

    TableBuilder::new(ui)
        .id_salt("properties")
        .striped(true)
        .resizable(true)
        .sense(Sense::click())
        .auto_shrink(false)
        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
        .column(Column::initial(170.0).at_least(60.0).clip(true))
        .column(Column::initial(80.0).at_least(30.0).clip(true))
        .column(Column::initial(70.0).at_least(30.0).clip(true))
        .column(Column::remainder().at_least(60.0).clip(true))
        .header(h, |mut header| {
            for title in ["Name", "Type", "Source", "Value"] {
                header.col(|ui| {
                    ui.strong(title);
                });
            }
        })
        .body(|body| {
            body.rows(h, props.len(), |mut row| {
                let p = props[row.index()];
                row.set_selected(state.selected_property.as_deref() == Some(p.name.as_str()));
                row.col(|ui| {
                    let mut name = RichText::new(&p.name);
                    if p.kind == PropertyKind::Relationship {
                        name = name.color(rel_color);
                    } else if !p.authored {
                        name = name.color(weak);
                    }
                    if p.custom {
                        name = name.italics();
                    }
                    ui.label(name);
                });
                row.col(|ui| {
                    ui.weak(&p.type_name);
                });
                row.col(|ui| {
                    if p.num_time_samples > 0 {
                        ui.label(format!("{} samples", p.num_time_samples));
                    } else {
                        ui.weak(&p.source);
                    }
                });
                row.col(|ui| {
                    ui.label(RichText::new(p.value.replace('\n', " ")).monospace());
                });
                if row.response().clicked() {
                    clicked = Some(p.name.clone());
                }
            });
        });
    if let Some(name) = clicked {
        state.selected_property = Some(name);
    }
}

fn metadata_tab(ui: &mut egui::Ui, d: &PrimDetails) {
    let h = row_height(ui);
    TableBuilder::new(ui)
        .id_salt("metadata")
        .striped(true)
        .resizable(true)
        .auto_shrink(false)
        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
        .column(Column::initial(200.0).at_least(80.0).clip(true))
        .column(Column::remainder().clip(true))
        .header(h, |mut header| {
            header.col(|ui| {
                ui.strong("Field");
            });
            header.col(|ui| {
                ui.strong("Value");
            });
        })
        .body(|body| {
            body.rows(h, d.metadata.len(), |mut row| {
                let m = &d.metadata[row.index()];
                row.col(|ui| {
                    ui.label(&m.name);
                });
                row.col(|ui| {
                    ui.label(RichText::new(m.value.replace('\n', " ")).monospace())
                        .on_hover_text(&m.value);
                });
            });
        });
}

fn composition_tab(ui: &mut egui::Ui, d: &PrimDetails) {
    let h = row_height(ui);
    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        ui.strong(format!("Prim stack ({} specs, strongest first)", d.prim_stack.len()));
        egui::Grid::new("prim_stack").striped(true).num_columns(3).spacing([16.0, 2.0]).show(ui, |ui| {
            ui.weak("Layer");
            ui.weak("Path");
            ui.weak("Specifier");
            ui.end_row();
            for s in &d.prim_stack {
                ui.label(short_layer(&s.layer)).on_hover_text(&s.layer);
                ui.monospace(&s.path);
                ui.label(&s.specifier);
                ui.end_row();
            }
        });
        ui.add_space(h);
        ui.strong(format!("Composition arcs ({})", d.arcs.len()));
        egui::Grid::new("arcs").striped(true).num_columns(5).spacing([16.0, 2.0]).show(ui, |ui| {
            ui.weak("Arc");
            ui.weak("Target layer");
            ui.weak("Target path");
            ui.weak("Introduced in");
            ui.weak("Flags");
            ui.end_row();
            for a in &d.arcs {
                ui.label(&a.arc_type);
                ui.label(short_layer(&a.target_layer)).on_hover_text(&a.target_layer);
                ui.monospace(&a.target_path);
                let intro = if a.introducing_layer.is_empty() {
                    String::new()
                } else {
                    format!("{} {}", short_layer(&a.introducing_layer), a.introducing_path)
                };
                ui.label(intro).on_hover_text(&a.introducing_layer);
                let mut flags = Vec::new();
                if !a.has_specs {
                    flags.push("no specs");
                }
                if a.is_implicit {
                    flags.push("implicit");
                }
                if a.is_ancestral {
                    flags.push("ancestral");
                }
                ui.weak(flags.join(", "));
                ui.end_row();
            }
        });
    });
}

fn layer_grid(ui: &mut egui::Ui, id: &str, layers: &[LayerInfo]) {
    egui::Grid::new(id).striped(true).num_columns(3).spacing([16.0, 2.0]).show(ui, |ui| {
        for l in layers {
            let mut flags = Vec::new();
            if l.session {
                flags.push("session");
            }
            if l.anonymous {
                flags.push("anonymous");
            }
            if l.dirty {
                flags.push("dirty");
            }
            if l.muted {
                flags.push("muted");
            }
            ui.label(short_layer(&l.identifier)).on_hover_text(&l.identifier);
            let shown = if l.real_path.is_empty() { &l.identifier } else { &l.real_path };
            ui.horizontal(|ui| {
                if ui.small_button("Copy").clicked() {
                    ui.ctx().copy_text(shown.clone());
                }
                ui.monospace(shown);
            });
            ui.weak(flags.join(", "));
            ui.end_row();
        }
    });
}

fn layers_tab(ui: &mut egui::Ui, doc: &Document) {
    let layers = match &doc.layers {
        Ok(l) => l,
        Err(e) => {
            ui.colored_label(ui.visuals().error_fg_color, e);
            return;
        }
    };
    egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
        ui.strong(format!("Root layer stack ({}, strongest first)", layers.stack.len()));
        layer_grid(ui, "layer_stack", &layers.stack);
        ui.add_space(12.0);
        ui.strong(format!("All layers used by the stage ({})", layers.used.len()));
        layer_grid(ui, "used_layers", &layers.used);
        if !doc.info.composition_errors.is_empty() {
            ui.add_space(12.0);
            ui.colored_label(ui.visuals().warn_fg_color, "Composition errors");
            for e in &doc.info.composition_errors {
                ui.monospace(e);
            }
        }
    });
}
