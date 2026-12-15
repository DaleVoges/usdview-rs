//! Backend-neutral view of a USD stage.
//!
//! The app only talks to [`StageBackend`] and [`Stage`]. A backend (today the
//! OpenUSD C++ one in `usd-openusd`) turns a file into a `Stage` and answers
//! queries with the plain data types below, so a backend can be swapped
//! without touching the UI.

use std::path::{Path, PathBuf};

use serde::Deserialize;

#[derive(Debug, thiserror::Error)]
pub enum UsdError {
    #[error("{0}")]
    Open(String),
    #[error("{0}")]
    Query(String),
}

pub type Result<T> = std::result::Result<T, UsdError>;

/// A time to read values at: the default (non-animated) value, or a frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TimeCode {
    Default,
    Frame(f64),
}

#[derive(Debug, Clone)]
pub struct OpenOptions {
    /// Load payloads when opening. `false` matches `usdview --unloaded`.
    pub load_payloads: bool,
}

impl Default for OpenOptions {
    fn default() -> Self {
        Self { load_payloads: true }
    }
}

/// Which prims the tree shows, like usdview's Show menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrimFilter {
    pub inactive: bool,
    pub undefined: bool,
    pub abstract_prims: bool,
    pub instance_proxies: bool,
}

impl Default for PrimFilter {
    fn default() -> Self {
        Self { inactive: true, undefined: false, abstract_prims: false, instance_proxies: true }
    }
}

/// Opens stages. One per USD implementation. Shared with loader threads.
pub trait StageBackend: Send + Sync {
    /// Short name shown in the UI, e.g. "OpenUSD 25.05 (Houdini)".
    fn name(&self) -> String;
    fn open(&self, path: &Path, options: &OpenOptions) -> Result<Box<dyn Stage>>;
    /// A scene: an in-memory root layer with these files as sublayers,
    /// strongest first (like a shot built from camera, animation and set).
    fn open_layers(&self, paths: &[PathBuf], options: &OpenOptions) -> Result<Box<dyn Stage>>;
}

/// An open stage. Paths are USD prim paths as strings ("/World/geo").
///
/// A stage may be moved between threads (it is opened on a loader thread),
/// and its viewports render on their own thread. Reads may overlap a render;
/// writes (`reload`, `load`, `unload`) must not, which hosts arrange.
pub trait Stage: Send {
    fn info(&self) -> StageInfo;
    fn reload(&mut self) -> Result<()>;
    /// Children of `path` ("/" for the pseudo-root) that pass `filter`.
    fn children(&self, path: &str, filter: PrimFilter) -> Result<Vec<PrimSummary>>;
    fn prim(&self, path: &str, time: TimeCode) -> Result<PrimDetails>;
    /// The full, untruncated value of one attribute or relationship.
    fn property_value(&self, prim: &str, property: &str, time: TimeCode) -> Result<String>;
    /// Prims whose name contains `pattern` (case-insensitive), up to `limit`.
    fn find(&self, pattern: &str, filter: PrimFilter, limit: usize) -> Result<Vec<String>>;
    fn layers(&self) -> Result<Layers>;
    /// Writes the root layer to a file (for a scene: a .usda of its sublayers).
    fn export_root(&self, path: &Path) -> Result<()>;
    fn load(&mut self, path: &str) -> Result<()>;
    fn unload(&mut self, path: &str) -> Result<()>;
    /// Hides or shows a prim. Like `set_active` and `clear_view_edits`, this is
    /// a viewing edit: it goes in the session layer and never into the files.
    fn set_visible(&mut self, path: &str, visible: bool) -> Result<()>;
    /// Deactivates a prim (drops it and everything under it from the scene,
    /// freeing its memory) or activates it again.
    fn set_active(&mut self, path: &str, active: bool) -> Result<()>;
    /// Undoes every hide, show, activate and deactivate.
    fn clear_view_edits(&mut self) -> Result<()>;
    /// The viewer's dome light as a real light prim in the session layer,
    /// for renderers that ignore Hydra's built-in one (Arnold, Karma).
    /// None hides it.
    fn set_viewer_dome(&mut self, dome: Option<&ViewerDome>) -> Result<()>;
    /// Whether any prim has this purpose ("proxy", "render", "guide").
    fn has_purpose(&self, purpose: &str) -> Result<bool>;
    /// World-space bounds of a prim ("/" for the whole stage); None when empty.
    fn bounds(&self, path: &str, time: TimeCode) -> Result<Option<Bounds>>;
    /// Paths of every camera prim on the stage.
    fn cameras(&self) -> Result<Vec<String>>;
    /// Makes a renderer for this stage. The factory is called on the thread
    /// that will render, which may not be this one. Each viewport is independent.
    fn viewport_factory(&self) -> ViewportFactory;
}

pub type ViewportFactory = Box<dyn FnOnce() -> Result<Box<dyn Viewport>> + Send>;

// ---------------------------------------------------------------- viewport

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DrawMode {
    #[default]
    ShadedSmooth,
    ShadedFlat,
    WireframeOnSurface,
    Wireframe,
    Points,
    GeomOnly,
}

impl DrawMode {
    pub const ALL: [DrawMode; 6] = [
        DrawMode::ShadedSmooth,
        DrawMode::ShadedFlat,
        DrawMode::WireframeOnSurface,
        DrawMode::Wireframe,
        DrawMode::Points,
        DrawMode::GeomOnly,
    ];

    pub fn label(self) -> &'static str {
        match self {
            DrawMode::ShadedSmooth => "Smooth shaded",
            DrawMode::ShadedFlat => "Flat shaded",
            DrawMode::WireframeOnSurface => "Wireframe on surface",
            DrawMode::Wireframe => "Wireframe",
            DrawMode::Points => "Points",
            DrawMode::GeomOnly => "Geometry only",
        }
    }
}

/// What the viewport looks through.
#[derive(Debug, Clone, PartialEq)]
pub enum CameraView {
    Free {
        eye: [f64; 3],
        target: [f64; 3],
        up: [f64; 3],
        fov_y_degrees: f64,
        near: f64,
        far: f64,
    },
    /// A camera prim on the stage.
    Scene(String),
}

/// How the rendered image is turned into display colours.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum ColorTransform {
    /// The image as rendered (linear).
    Raw,
    /// Linear to sRGB, Hydra's default.
    #[default]
    Srgb,
    /// An OpenColorIO display and view from the config in $OCIO, e.g.
    /// "sRGB - Display" / "ACES 1.0 - SDR Video". `colorspace` is what the
    /// render is in; empty means the config's scene_linear role.
    Ocio { display: String, view: String, colorspace: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct RenderSettings {
    pub width: u32,
    pub height: u32,
    pub time: TimeCode,
    pub draw_mode: DrawMode,
    /// 1.0 low ... 1.3 very high (subdivision refinement).
    pub complexity: f32,
    pub show_guides: bool,
    pub show_proxy: bool,
    pub show_render: bool,
    /// Light at the eye, like usdview's.
    pub camera_light: bool,
    pub camera_light_intensity: f32,
    /// Image-based light around the scene.
    pub dome_light: bool,
    /// .hdr / .exr / .tex latlong image; empty for the built-in studio HDRI.
    pub dome_texture: String,
    pub dome_intensity: f32,
    /// Degrees around the up axis.
    pub dome_rotation: f32,
    /// Show the dome's image behind the scene instead of the clear color.
    pub dome_visible: bool,
    pub scene_lights: bool,
    pub scene_materials: bool,
    pub clear_color: [f32; 4],
    pub color: ColorTransform,
}

impl Default for RenderSettings {
    fn default() -> Self {
        Self {
            width: 640,
            height: 480,
            time: TimeCode::Default,
            draw_mode: DrawMode::default(),
            complexity: 1.0,
            // Proxy by default, like usdview: light and quick on big sets.
            // Render (the full geometry) is a tick away in Display.
            show_guides: false,
            show_proxy: true,
            show_render: false,
            // A dome lights everything evenly in every renderer; the camera
            // light alone gives path tracers a harsh spot.
            camera_light: false,
            camera_light_intensity: 1.0,
            dome_light: true,
            dome_texture: String::new(),
            dome_intensity: 1.0,
            dome_rotation: 0.0,
            dome_visible: false,
            scene_lights: true,
            scene_materials: true,
            clear_color: [0.18, 0.18, 0.2, 1.0],
            color: ColorTransform::Srgb,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct RendererInfo {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RenderResult {
    /// False while a progressive renderer is still refining: render again.
    pub converged: bool,
    pub renderer: String,
    pub milliseconds: f64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PickHit {
    pub path: String,
    pub instancer: String,
    pub point: [f64; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct Bounds {
    pub min: [f64; 3],
    pub max: [f64; 3],
}

impl Bounds {
    pub fn center(&self) -> [f64; 3] {
        std::array::from_fn(|i| (self.min[i] + self.max[i]) * 0.5)
    }
    pub fn radius(&self) -> f64 {
        let d: f64 = (0..3).map(|i| (self.max[i] - self.min[i]).powi(2)).sum();
        d.sqrt() * 0.5
    }
}

/// Renders a stage to RGBA8 pixels. UI-agnostic: the host shows the pixels.
/// Lives on one render thread at a time.
/// The viewer's dome light, authored as a light prim (see `Stage::set_viewer_dome`).
#[derive(Debug, Clone, PartialEq)]
pub struct ViewerDome {
    /// Latlong image; empty for the studio HDRI.
    pub texture: String,
    pub intensity: f32,
    /// Degrees around the up axis.
    pub rotation: f32,
    /// Show the HDRI as the background.
    pub camera_visible: bool,
}

/// One of the current renderer's own settings (samples, denoise...).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct RendererSetting {
    pub key: String,
    pub name: String,
    /// "bool", "int", "float" or "string".
    #[serde(rename = "type")]
    pub kind: String,
    /// Values as text: bools are "1" / "0".
    pub value: String,
    pub default: String,
}

pub trait Viewport: Send {
    fn renderers(&self) -> Vec<RendererInfo>;
    fn set_renderer(&mut self, id: &str) -> Result<()>;
    /// The current renderer's settings, with their current values.
    fn renderer_settings(&mut self) -> Result<Vec<RendererSetting>>;
    /// Sets one, value as text as in `RendererSetting::value`.
    fn set_renderer_setting(&mut self, key: &str, value: &str) -> Result<()>;
    fn set_selection(&mut self, paths: &[String]) -> Result<()>;
    /// Renders into `pixels` (resized to width*height*4, top row first).
    fn render(&mut self, camera: &CameraView, settings: &RenderSettings, pixels: &mut Vec<u8>) -> Result<RenderResult>;
    /// Prim under pixel (x, y) from the top-left.
    fn pick(&mut self, camera: &CameraView, settings: &RenderSettings, x: f64, y: f64) -> Result<Option<PickHit>>;
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct StageInfo {
    pub root_layer: String,
    pub default_prim: String,
    pub start_time: f64,
    pub end_time: f64,
    /// Where the range came from: "stage" (the opened file), "layers" (the
    /// widest range on the layers it pulls in), "samples" (first and last
    /// time samples) or "none".
    #[serde(default)]
    pub range_source: String,
    pub time_codes_per_second: f64,
    pub frames_per_second: f64,
    pub up_axis: String,
    pub meters_per_unit: f64,
    pub documentation: String,
    pub composition_errors: Vec<String>,
}

impl StageInfo {
    pub fn has_animation_range(&self) -> bool {
        self.end_time > self.start_time
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PrimSummary {
    pub path: String,
    pub name: String,
    pub type_name: String,
    pub kind: String,
    pub active: bool,
    pub defined: bool,
    pub is_abstract: bool,
    pub is_instance: bool,
    pub is_instance_proxy: bool,
    pub has_payload: bool,
    pub loaded: bool,
    pub has_children: bool,
    /// Authored visibility: "inherited", "invisible", or "" when not imageable.
    pub visibility: String,
    /// Not hidden itself, but an ancestor is.
    #[serde(default)]
    pub hidden_by_parent: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PrimDetails {
    pub path: String,
    pub type_name: String,
    pub specifier: String,
    pub kind: String,
    pub active: bool,
    pub instanceable: bool,
    pub is_instance: bool,
    pub prototype: String,
    pub has_payload: bool,
    pub loaded: bool,
    pub applied_schemas: Vec<String>,
    pub properties: Vec<Property>,
    pub metadata: Vec<NameValue>,
    pub variant_sets: Vec<VariantSet>,
    pub prim_stack: Vec<SpecInfo>,
    pub arcs: Vec<CompositionArc>,
    /// Computed values such as the world transform and bounding box.
    pub computed: Vec<NameValue>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PropertyKind {
    Attribute,
    Relationship,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Property {
    pub name: String,
    pub kind: PropertyKind,
    pub type_name: String,
    /// Display value, truncated for large arrays.
    pub value: String,
    /// Where the value came from: none, fallback, default, timeSamples, valueClips, spline.
    pub source: String,
    pub num_time_samples: usize,
    pub custom: bool,
    pub authored: bool,
    /// Relationship targets or attribute connections.
    pub targets: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct NameValue {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct VariantSet {
    pub name: String,
    pub selection: String,
    pub variants: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SpecInfo {
    pub layer: String,
    pub path: String,
    pub specifier: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CompositionArc {
    pub arc_type: String,
    pub target_layer: String,
    pub target_path: String,
    pub introducing_layer: String,
    pub introducing_path: String,
    pub has_specs: bool,
    pub is_implicit: bool,
    pub is_ancestral: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Layers {
    /// The root layer stack, strongest first, session layers included.
    pub stack: Vec<LayerInfo>,
    /// Every layer the stage uses, including referenced ones.
    pub used: Vec<LayerInfo>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LayerInfo {
    pub identifier: String,
    pub real_path: String,
    pub anonymous: bool,
    pub dirty: bool,
    pub session: bool,
    pub muted: bool,
}
