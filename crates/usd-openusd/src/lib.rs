//! usd-core backend over the OpenUSD C++ library, through the C shim in
//! `cpp/`. Queries come back as JSON and are decoded into usd-core types.

pub mod plugins;

pub use plugins::{
    apply_renderer_config, find_renderer_config, load_renderer_config, save_renderer_config, user_renderer_config,
    other_usd_renderers, usd_runtime, OtherUsdRenderer, RendererConfig, RendererEntry,
    active_color, ocio_displays, set_default_hdri, ActiveColor, ColorConfig,
};

use std::ffi::{c_char, c_int, CStr, CString};
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use usd_core::{
    Bounds, CameraView, ColorTransform, DrawMode, Layers, OpenOptions, PickHit, PrimDetails, PrimFilter,
    PrimSummary, RenderResult, RenderSettings, RendererInfo, Result, Stage, StageBackend,
    RendererSetting, StageInfo, TimeCode, UsdError, Viewport, ViewerDome, ViewportFactory,
};

#[repr(C)]
struct RawStage {
    _private: [u8; 0],
}

const SHOW_INACTIVE: u32 = 1 << 0;
const SHOW_UNDEFINED: u32 = 1 << 1;
const SHOW_ABSTRACT: u32 = 1 << 2;
const SHOW_INSTANCE_PROXIES: u32 = 1 << 3;

extern "C" {
    fn usdv_version() -> *mut c_char;
    fn usdv_string_free(s: *mut c_char);
    fn usdv_setenv(name: *const c_char, value: *const c_char) -> c_int;
    fn usdv_register_plugins(paths: *const c_char) -> *mut c_char;
    fn usdv_stage_open(path: *const c_char, load: c_int, error: *mut *mut c_char) -> *mut RawStage;
    fn usdv_stage_open_layers(paths: *const *const c_char, count: c_int, load: c_int, error: *mut *mut c_char) -> *mut RawStage;
    fn usdv_stage_export_root(stage: *mut RawStage, path: *const c_char) -> *mut c_char;
    fn usdv_stage_free(stage: *mut RawStage);
    fn usdv_stage_share(stage: *mut RawStage) -> *mut RawStage;
    fn usdv_stage_info(stage: *mut RawStage) -> *mut c_char;
    fn usdv_stage_reload(stage: *mut RawStage) -> *mut c_char;
    fn usdv_children(stage: *mut RawStage, path: *const c_char, flags: u32) -> *mut c_char;
    fn usdv_prim(stage: *mut RawStage, path: *const c_char, use_default: c_int, time: f64) -> *mut c_char;
    fn usdv_property_value(
        stage: *mut RawStage,
        prim: *const c_char,
        property: *const c_char,
        use_default: c_int,
        time: f64,
    ) -> *mut c_char;
    fn usdv_find(stage: *mut RawStage, pattern: *const c_char, flags: u32, limit: u32) -> *mut c_char;
    fn usdv_layers(stage: *mut RawStage) -> *mut c_char;
    fn usdv_load(stage: *mut RawStage, path: *const c_char, load: c_int) -> *mut c_char;
    fn usdv_set_visibility(stage: *mut RawStage, path: *const c_char, visible: c_int) -> *mut c_char;
    fn usdv_set_active(stage: *mut RawStage, path: *const c_char, active: c_int) -> *mut c_char;
    fn usdv_clear_session(stage: *mut RawStage) -> *mut c_char;
    fn usdv_set_viewer_dome(
        stage: *mut RawStage,
        enabled: c_int,
        texture: *const c_char,
        intensity: f32,
        rotation: f32,
        camera_visible: c_int,
    ) -> *mut c_char;
    fn usdv_bounds(stage: *mut RawStage, path: *const c_char, use_default: c_int, time: f64) -> *mut c_char;
    fn usdv_has_purpose(stage: *mut RawStage, purpose: *const c_char) -> *mut c_char;
    fn usdv_cameras(stage: *mut RawStage) -> *mut c_char;

    fn usdv_renderers() -> *mut c_char;
    fn usdv_viewport_new(stage: *mut RawStage, error: *mut *mut c_char) -> *mut RawViewport;
    fn usdv_viewport_free(viewport: *mut RawViewport);
    fn usdv_viewport_set_renderer(viewport: *mut RawViewport, id: *const c_char) -> *mut c_char;
    fn usdv_viewport_renderer_settings(viewport: *mut RawViewport) -> *mut c_char;
    fn usdv_viewport_set_renderer_setting(
        viewport: *mut RawViewport,
        key: *const c_char,
        kind: *const c_char,
        value: *const c_char,
    ) -> *mut c_char;
    fn usdv_viewport_set_selection(viewport: *mut RawViewport, paths: *const c_char) -> *mut c_char;
    fn usdv_viewport_render(
        viewport: *mut RawViewport,
        camera: *const RawCamera,
        settings: *const RawRenderSettings,
        out: *mut u8,
        out_len: usize,
    ) -> *mut c_char;
    fn usdv_viewport_pick(
        viewport: *mut RawViewport,
        camera: *const RawCamera,
        settings: *const RawRenderSettings,
        x: f64,
        y: f64,
    ) -> *mut c_char;
}

#[repr(C)]
struct RawViewport {
    _private: [u8; 0],
}

/// Mirrors UsdvCamera in shim.h.
#[repr(C)]
struct RawCamera {
    eye: [f64; 3],
    target: [f64; 3],
    up: [f64; 3],
    fov_y_degrees: f64,
    near_clip: f64,
    far_clip: f64,
    camera_path: *const c_char,
}

/// Mirrors UsdvRenderSettings in shim.h.
#[repr(C)]
struct RawRenderSettings {
    width: i32,
    height: i32,
    use_default_time: i32,
    time: f64,
    draw_mode: i32,
    complexity: f32,
    show_guides: i32,
    show_proxy: i32,
    show_render: i32,
    enable_camera_light: i32,
    enable_scene_lights: i32,
    enable_scene_materials: i32,
    clear_color: [f32; 4],
    camera_light_intensity: f32,
    dome_light: i32,
    dome_texture: *const c_char,
    dome_intensity: f32,
    dome_rotation: f32,
    dome_visible: i32,
    color_mode: i32,
    ocio_display: *const c_char,
    ocio_view: *const c_char,
    ocio_colorspace: *const c_char,
}

/// Takes ownership of a string from the shim.
unsafe fn take_string(ptr: *mut c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let s = CStr::from_ptr(ptr).to_string_lossy().into_owned();
    usdv_string_free(ptr);
    s
}

fn cstring(s: &str) -> Result<CString> {
    CString::new(s).map_err(|_| UsdError::Query(format!("string contains a NUL byte: {s:?}")))
}

fn decode<T: DeserializeOwned>(json: String) -> Result<T> {
    #[derive(serde::Deserialize)]
    struct ErrorReply {
        error: String,
    }
    if json.starts_with("{\"error\":") {
        if let Ok(e) = serde_json::from_str::<ErrorReply>(&json) {
            return Err(UsdError::Query(e.error));
        }
    }
    serde_json::from_str(&json).map_err(|e| UsdError::Query(format!("bad reply from USD shim: {e}")))
}

fn time_args(time: TimeCode) -> (c_int, f64) {
    match time {
        TimeCode::Default => (1, 0.0),
        TimeCode::Frame(f) => (0, f),
    }
}

fn filter_flags(f: PrimFilter) -> u32 {
    let mut flags = 0;
    if f.inactive {
        flags |= SHOW_INACTIVE;
    }
    if f.undefined {
        flags |= SHOW_UNDEFINED;
    }
    if f.abstract_prims {
        flags |= SHOW_ABSTRACT;
    }
    if f.instance_proxies {
        flags |= SHOW_INSTANCE_PROXIES;
    }
    flags
}

/// Sets an environment variable for both Windows (LoadLibrary's PATH) and the
/// C runtime that USD reads with getenv.
pub fn set_env(name: &str, value: &str) {
    std::env::set_var(name, value);
    if let (Ok(n), Ok(v)) = (CString::new(name), CString::new(value)) {
        unsafe { usdv_setenv(n.as_ptr(), v.as_ptr()) };
    }
}

/// Registers USD plugin folders (each holding a plugInfo.json) with the plugin
/// registry. Returns the names of plugins newly registered.
pub fn register_plugins(paths: &[String]) -> Result<Vec<String>> {
    let joined = cstring(&paths.join(";"))?;
    decode(unsafe { take_string(usdv_register_plugins(joined.as_ptr())) })
}

/// OpenUSD version this backend was built against, e.g. "0.25.5".
pub fn usd_version() -> String {
    unsafe { take_string(usdv_version()) }
}

pub struct OpenUsdBackend;

impl StageBackend for OpenUsdBackend {
    fn name(&self) -> String {
        format!("OpenUSD {}", usd_version())
    }

    fn open(&self, path: &Path, options: &OpenOptions) -> Result<Box<dyn Stage>> {
        let c_path = cstring(&path.to_string_lossy())?;
        let mut error: *mut c_char = std::ptr::null_mut();
        let raw = unsafe { usdv_stage_open(c_path.as_ptr(), options.load_payloads as c_int, &mut error) };
        if raw.is_null() {
            let message = unsafe { take_string(error) };
            return Err(UsdError::Open(message));
        }
        Ok(Box::new(OpenUsdStage { raw }))
    }

    fn open_layers(&self, paths: &[PathBuf], options: &OpenOptions) -> Result<Box<dyn Stage>> {
        let c_paths = paths.iter().map(|p| cstring(&p.to_string_lossy())).collect::<Result<Vec<_>>>()?;
        let ptrs: Vec<*const c_char> = c_paths.iter().map(|c| c.as_ptr()).collect();
        let mut error: *mut c_char = std::ptr::null_mut();
        let raw = unsafe {
            usdv_stage_open_layers(ptrs.as_ptr(), ptrs.len() as c_int, options.load_payloads as c_int, &mut error)
        };
        if raw.is_null() {
            let message = unsafe { take_string(error) };
            return Err(UsdError::Open(message));
        }
        Ok(Box::new(OpenUsdStage { raw }))
    }
}

pub struct OpenUsdStage {
    raw: *mut RawStage,
}

// A UsdStageRefPtr may move between threads; usd-core's Stage contract keeps
// writes from overlapping renders.
unsafe impl Send for OpenUsdStage {}

/// A second handle to a stage, carried to the render thread.
struct SharedStage(*mut RawStage);
unsafe impl Send for SharedStage {}
impl Drop for SharedStage {
    fn drop(&mut self) {
        unsafe { usdv_stage_free(self.0) }
    }
}

impl Drop for OpenUsdStage {
    fn drop(&mut self) {
        unsafe { usdv_stage_free(self.raw) }
    }
}

impl OpenUsdStage {
    fn call<T: DeserializeOwned>(&self, f: impl FnOnce(*mut RawStage) -> *mut c_char) -> Result<T> {
        decode(unsafe { take_string(f(self.raw)) })
    }
}

#[derive(serde::Deserialize)]
struct Empty {}

#[derive(serde::Deserialize)]
struct ValueReply {
    value: String,
}

impl Stage for OpenUsdStage {
    fn info(&self) -> StageInfo {
        self.call(|s| unsafe { usdv_stage_info(s) }).unwrap_or_default()
    }

    fn reload(&mut self) -> Result<()> {
        self.call::<Empty>(|s| unsafe { usdv_stage_reload(s) }).map(|_| ())
    }

    fn children(&self, path: &str, filter: PrimFilter) -> Result<Vec<PrimSummary>> {
        let path = cstring(path)?;
        self.call(|s| unsafe { usdv_children(s, path.as_ptr(), filter_flags(filter)) })
    }

    fn prim(&self, path: &str, time: TimeCode) -> Result<PrimDetails> {
        let path = cstring(path)?;
        let (use_default, t) = time_args(time);
        self.call(|s| unsafe { usdv_prim(s, path.as_ptr(), use_default, t) })
    }

    fn property_value(&self, prim: &str, property: &str, time: TimeCode) -> Result<String> {
        let prim = cstring(prim)?;
        let property = cstring(property)?;
        let (use_default, t) = time_args(time);
        self.call::<ValueReply>(|s| unsafe {
            usdv_property_value(s, prim.as_ptr(), property.as_ptr(), use_default, t)
        })
        .map(|r| r.value)
    }

    fn find(&self, pattern: &str, filter: PrimFilter, limit: usize) -> Result<Vec<String>> {
        let pattern = cstring(pattern)?;
        let limit = u32::try_from(limit).unwrap_or(u32::MAX);
        self.call(|s| unsafe { usdv_find(s, pattern.as_ptr(), filter_flags(filter), limit) })
    }

    fn layers(&self) -> Result<Layers> {
        self.call(|s| unsafe { usdv_layers(s) })
    }

    fn export_root(&self, path: &Path) -> Result<()> {
        let path = cstring(&path.to_string_lossy())?;
        self.call::<Empty>(|s| unsafe { usdv_stage_export_root(s, path.as_ptr()) }).map(|_| ())
    }

    fn load(&mut self, path: &str) -> Result<()> {
        let path = cstring(path)?;
        self.call::<Empty>(|s| unsafe { usdv_load(s, path.as_ptr(), 1) }).map(|_| ())
    }

    fn unload(&mut self, path: &str) -> Result<()> {
        let path = cstring(path)?;
        self.call::<Empty>(|s| unsafe { usdv_load(s, path.as_ptr(), 0) }).map(|_| ())
    }

    fn set_visible(&mut self, path: &str, visible: bool) -> Result<()> {
        let path = cstring(path)?;
        self.call::<Empty>(|s| unsafe { usdv_set_visibility(s, path.as_ptr(), visible as c_int) }).map(|_| ())
    }

    fn set_active(&mut self, path: &str, active: bool) -> Result<()> {
        let path = cstring(path)?;
        self.call::<Empty>(|s| unsafe { usdv_set_active(s, path.as_ptr(), active as c_int) }).map(|_| ())
    }

    fn clear_view_edits(&mut self) -> Result<()> {
        self.call::<Empty>(|s| unsafe { usdv_clear_session(s) }).map(|_| ())
    }

    fn set_viewer_dome(&mut self, dome: Option<&ViewerDome>) -> Result<()> {
        let texture = cstring(dome.map_or("", |d| d.texture.as_str()))?;
        let (intensity, rotation, visible) = dome.map_or((0.0, 0.0, false), |d| (d.intensity, d.rotation, d.camera_visible));
        self.call::<Empty>(|s| unsafe {
            usdv_set_viewer_dome(s, dome.is_some() as c_int, texture.as_ptr(), intensity, rotation, visible as c_int)
        })
        .map(|_| ())
    }

    fn has_purpose(&self, purpose: &str) -> Result<bool> {
        #[derive(serde::Deserialize)]
        struct Reply {
            found: bool,
        }
        let purpose = cstring(purpose)?;
        let r: Reply = self.call(|s| unsafe { usdv_has_purpose(s, purpose.as_ptr()) })?;
        Ok(r.found)
    }

    fn bounds(&self, path: &str, time: TimeCode) -> Result<Option<Bounds>> {
        #[derive(serde::Deserialize)]
        struct Reply {
            empty: bool,
            #[serde(default)]
            min: [f64; 3],
            #[serde(default)]
            max: [f64; 3],
        }
        let path = cstring(path)?;
        let (use_default, t) = time_args(time);
        let r: Reply = self.call(|s| unsafe { usdv_bounds(s, path.as_ptr(), use_default, t) })?;
        Ok((!r.empty).then_some(Bounds { min: r.min, max: r.max }))
    }

    fn cameras(&self) -> Result<Vec<String>> {
        self.call(|s| unsafe { usdv_cameras(s) })
    }

    fn viewport_factory(&self) -> ViewportFactory {
        let shared = SharedStage(unsafe { usdv_stage_share(self.raw) });
        Box::new(move || {
            let mut error: *mut c_char = std::ptr::null_mut();
            let raw = unsafe { usdv_viewport_new(shared.0, &mut error) };
            drop(shared); // the viewport holds its own reference
            if raw.is_null() {
                return Err(UsdError::Query(unsafe { take_string(error) }));
            }
            Ok(Box::new(OpenUsdViewport { raw, renderer: "HdStormRendererPlugin".into() }) as Box<dyn Viewport>)
        })
    }
}

/// Hydra renderer over UsdImagingGLEngine. Keeps its own reference to the
/// stage, so it may outlive the `OpenUsdStage` it came from.
pub struct OpenUsdViewport {
    raw: *mut RawViewport,
    /// Renderer plugin id in use, for the config's extra settings.
    renderer: String,
}

// It owns its GL context and makes it current around each call, so it can
// live on any one thread.
unsafe impl Send for OpenUsdViewport {}

impl Drop for OpenUsdViewport {
    fn drop(&mut self) {
        unsafe { usdv_viewport_free(self.raw) }
    }
}

/// Every Hydra renderer plugin USD can see (Storm, plus whatever
/// PXR_PLUGINPATH_NAME adds). Doesn't need a stage.
pub fn renderer_plugins() -> Vec<RendererInfo> {
    let hidden = plugins::hidden_renderers();
    let all: Vec<RendererInfo> = decode(unsafe { take_string(usdv_renderers()) }).unwrap_or_default();
    all.into_iter().filter(|r| !hidden.contains(&r.id)).collect()
}

/// Builds the C settings; the returned strings must outlive them.
fn raw_settings(s: &RenderSettings) -> Result<(RawRenderSettings, [CString; 4])> {
    let (use_default, time) = time_args(s.time);
    let texture = cstring(&s.dome_texture)?;
    let (color_mode, display, view, space) = match &s.color {
        ColorTransform::Raw => (0, "", "", ""),
        ColorTransform::Srgb => (1, "", "", ""),
        ColorTransform::Ocio { display, view, colorspace } => (2, display.as_str(), view.as_str(), colorspace.as_str()),
    };
    let (display, view, space) = (cstring(display)?, cstring(view)?, cstring(space)?);
    let raw = RawRenderSettings {
        width: s.width.max(1) as i32,
        height: s.height.max(1) as i32,
        use_default_time: use_default,
        time,
        draw_mode: match s.draw_mode {
            DrawMode::ShadedSmooth => 0,
            DrawMode::ShadedFlat => 1,
            DrawMode::WireframeOnSurface => 2,
            DrawMode::Wireframe => 3,
            DrawMode::Points => 4,
            DrawMode::GeomOnly => 5,
        },
        complexity: s.complexity,
        show_guides: s.show_guides as i32,
        show_proxy: s.show_proxy as i32,
        show_render: s.show_render as i32,
        enable_camera_light: s.camera_light as i32,
        enable_scene_lights: s.scene_lights as i32,
        enable_scene_materials: s.scene_materials as i32,
        clear_color: s.clear_color,
        camera_light_intensity: s.camera_light_intensity,
        dome_light: s.dome_light as i32,
        dome_texture: texture.as_ptr(),
        dome_intensity: s.dome_intensity,
        dome_rotation: s.dome_rotation,
        dome_visible: s.dome_visible as i32,
        color_mode,
        ocio_display: display.as_ptr(),
        ocio_view: view.as_ptr(),
        ocio_colorspace: space.as_ptr(),
    };
    Ok((raw, [texture, display, view, space]))
}

/// Builds the C camera; the returned CString must outlive the RawCamera.
fn raw_camera(camera: &CameraView) -> Result<(RawCamera, Option<CString>)> {
    Ok(match camera {
        CameraView::Free { eye, target, up, fov_y_degrees, near, far } => (
            RawCamera {
                eye: *eye,
                target: *target,
                up: *up,
                fov_y_degrees: *fov_y_degrees,
                near_clip: *near,
                far_clip: *far,
                camera_path: std::ptr::null(),
            },
            None,
        ),
        CameraView::Scene(path) => {
            let c = cstring(path)?;
            let raw = RawCamera {
                eye: [0.0; 3],
                target: [0.0; 3],
                up: [0.0; 3],
                fov_y_degrees: 0.0,
                near_clip: 0.0,
                far_clip: 0.0,
                camera_path: c.as_ptr(),
            };
            (raw, Some(c))
        }
    })
}

impl Viewport for OpenUsdViewport {
    fn renderers(&self) -> Vec<RendererInfo> {
        renderer_plugins()
    }

    fn set_renderer(&mut self, id: &str) -> Result<()> {
        let c_id = cstring(id)?;
        decode::<Empty>(unsafe { take_string(usdv_viewport_set_renderer(self.raw, c_id.as_ptr())) })?;
        self.renderer = id.to_string();
        Ok(())
    }

    /// The renderer's own list, then settings from renderers.json it lacks.
    fn renderer_settings(&mut self) -> Result<Vec<RendererSetting>> {
        let mut list: Vec<RendererSetting> = decode(unsafe { take_string(usdv_viewport_renderer_settings(self.raw)) })?;
        for extra in plugins::extra_settings(&self.renderer) {
            if !list.iter().any(|s| s.key == extra.key) {
                list.push(extra);
            }
        }
        Ok(list)
    }

    fn set_renderer_setting(&mut self, key: &str, value: &str) -> Result<()> {
        let kind = plugins::extra_settings(&self.renderer).into_iter().find(|s| s.key == key).map(|s| s.kind).unwrap_or_default();
        let (key, kind, value) = (cstring(key)?, cstring(&kind)?, cstring(value)?);
        decode::<Empty>(unsafe {
            take_string(usdv_viewport_set_renderer_setting(self.raw, key.as_ptr(), kind.as_ptr(), value.as_ptr()))
        })
        .map(|_| ())
    }

    fn set_selection(&mut self, paths: &[String]) -> Result<()> {
        let joined = cstring(&paths.join("\n"))?;
        decode::<Empty>(unsafe { take_string(usdv_viewport_set_selection(self.raw, joined.as_ptr())) })
            .map(|_| ())
    }

    fn render(&mut self, camera: &CameraView, settings: &RenderSettings, pixels: &mut Vec<u8>) -> Result<RenderResult> {
        let (cam, _keep) = raw_camera(camera)?;
        let (rs, _texture) = raw_settings(settings)?;
        pixels.resize(rs.width as usize * rs.height as usize * 4, 0);
        decode(unsafe {
            take_string(usdv_viewport_render(self.raw, &cam, &rs, pixels.as_mut_ptr(), pixels.len()))
        })
    }

    fn pick(&mut self, camera: &CameraView, settings: &RenderSettings, x: f64, y: f64) -> Result<Option<PickHit>> {
        #[derive(serde::Deserialize)]
        struct Reply {
            hit: bool,
            #[serde(default)]
            path: String,
            #[serde(default)]
            instancer: String,
            #[serde(default)]
            point: [f64; 3],
        }
        let (cam, _keep) = raw_camera(camera)?;
        let (rs, _texture) = raw_settings(settings)?;
        let r: Reply = decode(unsafe { take_string(usdv_viewport_pick(self.raw, &cam, &rs, x, y)) })?;
        Ok(r.hit.then_some(PickHit { path: r.path, instancer: r.instancer, point: r.point }))
    }
}
