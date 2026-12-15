//! Renderer plugin setup: tells OpenUSD where extra Hydra render delegates
//! (Arnold, Karma, ...) are installed. Must run before the first USD call,
//! because USD reads PXR_PLUGINPATH_NAME once when its plugin registry starts.
//!
//! Config format (JSON):
//! {
//!   "vars": { "HTOA_ROOT": "${USERPROFILE}/htoa/..." },   // defaults; real env vars win
//!   // ${APP_DIR} is the folder holding the exe.
//!   "renderers": [
//!     { "name": "Arnold", "enabled": true,
//!       "plugin_paths": ["${HTOA_ROOT}/dso/usd_plugins"],   // folders with plugInfo.json
//!       "library_paths": ["${HTOA_ROOT}/scripts/bin"],      // DLL dependencies (ai.dll)
//!       "env": { "ARNOLD_PLUGIN_PATH": "..." },
//!       // Viewport settings the renderer takes but doesn't list itself
//!       // (Karma's are in $HFS/houdini/soho/parameters/*_Viewport.ds):
//!       "viewport_settings": [
//!         { "renderers": ["BRAY_HdKarmaXPU"], "key": "karma:hydra:denoise",
//!           "name": "Denoise (OptiX)", "type": "bool", "default": false } ] }
//!   ],
//!   // Colour management: an OpenColorIO config (set as $OCIO, so renderers
//!   // like Arnold use it too) and the display/view the viewport opens with.
//!   "color": { "ocio": "D:/ocio/aces-1.3/config.ocio",   // "" = $OCIO
//!              "display": "sRGB - Display", "view": "ACES 1.0 - SDR Video",
//!              "colorspace": "" }   // the render's space; "" = scene_linear
//! }
//! A plugin only loads if it was built for the same USD as this app.

use std::collections::BTreeMap;
use std::env;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use usd_core::RendererSetting;

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct RendererConfig {
    #[serde(default)]
    pub vars: BTreeMap<String, String>,
    #[serde(default)]
    pub renderers: Vec<RendererEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<ColorConfig>,
}

/// OpenColorIO settings (see the module docs).
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
pub struct ColorConfig {
    /// The .ocio file; may use ${VARS}. Empty: use $OCIO from the environment.
    #[serde(default)]
    pub ocio: String,
    #[serde(default)]
    pub display: String,
    #[serde(default)]
    pub view: String,
    #[serde(default)]
    pub colorspace: String,
}

/// The colour config in use: its file and the default display/view.
#[derive(Debug, Clone)]
pub struct ActiveColor {
    pub ocio: PathBuf,
    pub display: String,
    pub view: String,
    pub colorspace: String,
    /// The config's displays and their views, in order.
    pub displays: Vec<(String, Vec<String>)>,
}

static COLOR: OnceLock<Option<ActiveColor>> = OnceLock::new();

/// The OpenColorIO config set up at startup, if any.
pub fn active_color() -> Option<ActiveColor> {
    COLOR.get().cloned().flatten()
}

/// Sets $OCIO from the config (or keeps one from the environment) and
/// reads its displays. Call before USD starts.
fn apply_color(config: &RendererConfig, vars: &BTreeMap<String, String>, notes: &mut Vec<String>) {
    let c = config.color.clone().unwrap_or_default();
    let path = if c.ocio.trim().is_empty() { env::var("OCIO").unwrap_or_default() } else { expand(&c.ocio, vars) };
    let active = if path.is_empty() {
        None
    } else if !Path::new(&path).is_file() {
        notes.push(format!("colour: OCIO config not found: {path}"));
        None
    } else {
        crate::set_env("OCIO", &path);
        let displays = std::fs::read_to_string(&path).map(|t| ocio_displays(&t)).unwrap_or_default();
        let display = Some(c.display.clone())
            .filter(|d| displays.iter().any(|(n, _)| n == d))
            .or_else(|| displays.first().map(|(n, _)| n.clone()))
            .unwrap_or_default();
        let views = displays.iter().find(|(n, _)| *n == display).map(|(_, v)| v.clone()).unwrap_or_default();
        let view = Some(c.view.clone())
            .filter(|v| views.contains(v))
            .or_else(|| views.iter().find(|v| v.as_str() != "Raw").cloned())
            .unwrap_or_default();
        notes.push(format!("colour: OCIO {path} ({display} / {view})"));
        Some(ActiveColor { ocio: PathBuf::from(&path), display, view, colorspace: c.colorspace.clone(), displays })
    };
    let _ = COLOR.set(active);
}

/// The displays and views of an OCIO config (YAML), keeping only the
/// active ones when the config lists them.
pub fn ocio_displays(text: &str) -> Vec<(String, Vec<String>)> {
    fn list(line: &str) -> Vec<String> {
        let inner = line.split_once('[').and_then(|(_, r)| r.rsplit_once(']')).map_or("", |(l, _)| l);
        inner.split(',').map(|s| s.trim().trim_matches('"').to_string()).filter(|s| !s.is_empty()).collect()
    }
    let mut displays: Vec<(String, Vec<String>)> = Vec::new();
    let (mut active_displays, mut active_views) = (Vec::new(), Vec::new());
    let mut in_displays = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if !line.starts_with(' ') && !trimmed.is_empty() {
            in_displays = trimmed == "displays:";
            if let Some(rest) = trimmed.strip_prefix("active_displays:") {
                active_displays = list(rest);
            } else if let Some(rest) = trimmed.strip_prefix("active_views:") {
                active_views = list(rest);
            }
            continue;
        }
        if !in_displays || trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with("- ") {
            let Some((_, views)) = displays.last_mut() else { continue };
            if trimmed.contains("!<Views>") {
                views.extend(list(trimmed));
            } else if let Some(name) = trimmed.split("name:").nth(1) {
                let name = name.split([',', '}']).next().unwrap_or("").trim().trim_matches('"');
                if !name.is_empty() {
                    views.push(name.to_string());
                }
            }
        } else if let Some(name) = trimmed.strip_suffix(':') {
            displays.push((name.trim_matches('"').to_string(), Vec::new()));
        }
    }
    if !active_displays.is_empty() {
        displays.retain(|(n, _)| active_displays.contains(n));
        displays.sort_by_key(|(n, _)| active_displays.iter().position(|a| a == n));
    }
    if !active_views.is_empty() {
        for (_, views) in &mut displays {
            views.retain(|v| active_views.contains(v));
            views.sort_by_key(|v| active_views.iter().position(|a| a == v));
        }
    }
    displays
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct RendererEntry {
    pub name: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub plugin_paths: Vec<String>,
    #[serde(default)]
    pub library_paths: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub viewport_settings: Vec<ExtraSetting>,
    /// The USD the plugin was built for: "houdini" or "bundled" (none: any).
    /// In a viewer on the other USD it is offered as a renderer that
    /// restarts the viewer on the right one (see `other_usd_renderers`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usd: Option<String>,
    /// Renderer plugin ids it provides and their names, e.g.
    /// "BRAY_HdKarma": "Karma CPU". Needed for `usd` entries.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub renderer_ids: BTreeMap<String, String>,
    /// Renderer ids it provides that the viewer can't run, and why, e.g.
    /// "BRAY_HdKarma": "needs Houdini's VEX shader libraries". Left out of
    /// the renderer menus.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub hide: BTreeMap<String, String>,
}

static HIDDEN: OnceLock<Vec<String>> = OnceLock::new();

/// Renderer ids the config hides.
pub fn hidden_renderers() -> Vec<String> {
    HIDDEN.get().cloned().unwrap_or_default()
}

/// Which USD this build runs on: "houdini" or "bundled".
pub fn usd_runtime() -> &'static str {
    if env!("USDV_USD_INSTALL") == "houdini" { "houdini" } else { "bundled" }
}

/// A renderer that needs the other USD build.
#[derive(Debug, Clone)]
pub struct OtherUsdRenderer {
    pub id: String,
    pub name: String,
    /// "houdini" or "bundled".
    pub usd: String,
    /// For "houdini": the Houdini install (${HFS}), if it was found.
    pub houdini: Option<PathBuf>,
}

static OTHER_USD: OnceLock<Vec<OtherUsdRenderer>> = OnceLock::new();

pub fn other_usd_renderers() -> Vec<OtherUsdRenderer> {
    OTHER_USD.get().cloned().unwrap_or_default()
}

/// A renderer setting from the config, for renderers that take settings
/// they don't advertise.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ExtraSetting {
    /// Renderer plugin ids it applies to, e.g. "BRAY_HdKarmaXPU".
    pub renderers: Vec<String>,
    pub key: String,
    pub name: String,
    /// "bool", "int", "float" or "string".
    #[serde(rename = "type")]
    pub kind: String,
    pub default: serde_json::Value,
}

static EXTRA_SETTINGS: OnceLock<Vec<(Vec<String>, RendererSetting)>> = OnceLock::new();

/// Config settings for a renderer plugin id, as `RendererSetting`s at their defaults.
pub fn extra_settings(renderer_id: &str) -> Vec<RendererSetting> {
    EXTRA_SETTINGS
        .get()
        .map(|all| all.iter().filter(|(ids, _)| ids.iter().any(|i| i == renderer_id)).map(|(_, s)| s.clone()).collect())
        .unwrap_or_default()
}

fn setting_text(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::Bool(b) => if *b { "1" } else { "0" }.to_string(),
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn yes() -> bool {
    true
}

/// The per-user settings folder: %APPDATA% on Windows, else
/// $XDG_CONFIG_HOME or ~/.config.
fn config_home() -> Option<PathBuf> {
    if cfg!(windows) {
        return env::var_os("APPDATA").map(PathBuf::from);
    }
    env::var_os("XDG_CONFIG_HOME")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
}

/// The per-user config the Settings window saves: %APPDATA%\usdview-rs\renderers.json
/// (Windows) or ~/.config/usdview-rs/renderers.json.
pub fn user_renderer_config() -> Option<PathBuf> {
    config_home().map(|a| a.join("usdview-rs").join("renderers.json"))
}

/// Where the config is looked for, first match wins: $USDVIEW_RS_RENDERERS,
/// the user's own (see `user_renderer_config`), renderers.json next to the
/// exe (a studio-wide one), then the repo's config/renderers.local.json and
/// config/renderers.json.
pub fn find_renderer_config() -> Option<PathBuf> {
    if let Some(p) = env::var_os("USDVIEW_RS_RENDERERS") {
        return Some(PathBuf::from(p));
    }
    let exe_dir = env::current_exe().ok()?.parent()?.to_path_buf();
    let mut candidates: Vec<PathBuf> = user_renderer_config().into_iter().collect();
    candidates.push(exe_dir.join("renderers.json"));
    // target/<profile>/usdview-rs.exe -> repo root
    if let Some(root) = exe_dir.parent().and_then(Path::parent) {
        // A site's own config (untracked) wins over the repo's generic one.
        candidates.push(root.join("config").join("renderers.local.json"));
        candidates.push(root.join("config").join("renderers.json"));
    }
    candidates.into_iter().find(|p| p.exists())
}

pub fn load_renderer_config(path: &Path) -> Result<RendererConfig, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn save_renderer_config(path: &Path, config: &RendererConfig) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let text = serde_json::to_string_pretty(config).map_err(|e| e.to_string())?;
    std::fs::write(path, text + "\n").map_err(|e| format!("{}: {e}", path.display()))
}

impl RendererConfig {
    /// `vars` with each resolved against env vars and the ones before it.
    pub fn resolved_vars(&self) -> BTreeMap<String, String> {
        let mut vars = BTreeMap::new();
        for (k, v) in &self.vars {
            let value = expand(v, &vars);
            vars.insert(k.clone(), value);
        }
        vars
    }

    /// A path from the config with its ${VARS} filled in.
    pub fn expand(&self, value: &str) -> String {
        expand(value, &self.resolved_vars())
    }
}

/// The folder holding the exe, as ${APP_DIR}: for configs shipped with it.
fn app_dir() -> Option<String> {
    let exe = env::current_exe().ok()?;
    Some(exe.parent()?.display().to_string().replace('\\', "/"))
}

/// Replaces ${NAME} and %NAME% with env vars, then with `vars`, then ${APP_DIR}.
fn expand(value: &str, vars: &BTreeMap<String, String>) -> String {
    let lookup = |name: &str| {
        env::var(name).ok().or_else(|| vars.get(name).cloned()).or_else(|| (name == "APP_DIR").then(app_dir).flatten())
    };
    let mut out = String::new();
    let mut rest = value;
    loop {
        let dollar = rest.find("${");
        let percent = rest.find('%');
        let (start, open, close) = match (dollar, percent) {
            (Some(d), Some(p)) if p < d => (p, 1, '%'),
            (Some(d), _) => (d, 2, '}'),
            (None, Some(p)) => (p, 1, '%'),
            (None, None) => break,
        };
        let after = &rest[start + open..];
        match after.find(close) {
            Some(end) => {
                let name = &after[..end];
                out.push_str(&rest[..start]);
                match lookup(name) {
                    Some(v) => out.push_str(&v),
                    None => out.push_str(&rest[start..start + open + end + 1]),
                }
                rest = &after[end + 1..];
            }
            None => break,
        }
    }
    out.push_str(rest);
    out
}

/// One line per renderer: what was set up or why it was skipped.
/// Points the default dome light at the HDRI shipped in `resources/` next
/// to the exe (or in the source tree, for builds run from target/).
pub fn set_default_hdri() {
    const NAME: &str = "windowHDRI_desat.hdr";
    let exe_dir = env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
    let candidates = exe_dir
        .iter()
        .map(|d| d.join("resources").join(NAME))
        .chain(std::iter::once(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources").join(NAME)));
    for c in candidates {
        if c.is_file() {
            crate::set_env("USDVIEW_RS_DEFAULT_HDRI", &c.to_string_lossy());
            return;
        }
    }
}

pub fn apply_renderer_config(path: &Path) -> Result<Vec<String>, String> {
    set_default_hdri();
    let config = load_renderer_config(path)?;
    // Resolve vars against each other in order, so one may use another.
    let vars = config.resolved_vars();

    let mut notes = Vec::new();
    let mut extras = Vec::new();
    let mut other = Vec::new();
    let mut plugin_paths: Vec<String> = Vec::new();
    let mut library_paths: Vec<String> = Vec::new();
    let hidden: Vec<String> = config.renderers.iter().flat_map(|r| r.hide.keys().cloned()).collect();
    for r in &config.renderers {
        for (id, why) in &r.hide {
            notes.push(format!("{}: {id} hidden: {why}", r.name));
        }
        if !r.enabled {
            notes.push(format!("{}: disabled", r.name));
            continue;
        }
        if let Some(usd) = r.usd.as_deref().filter(|u| *u != usd_runtime()) {
            let houdini = (usd == "houdini")
                .then(|| PathBuf::from(expand("${HFS}", &vars)))
                .filter(|h| {
                    if cfg!(windows) {
                        h.join("bin").join("libpxr_usd.dll").exists()
                    } else {
                        h.join("dsolib").join("libpxr_usd.so").exists()
                    }
                });
            for (id, name) in r.renderer_ids.iter().filter(|(id, _)| !r.hide.contains_key(*id)) {
                other.push(OtherUsdRenderer { id: id.clone(), name: name.clone(), usd: usd.to_string(), houdini: houdini.clone() });
            }
            notes.push(format!("{}: needs the {usd} USD build; choosing it restarts the viewer", r.name));
            continue;
        }
        let plugins: Vec<String> = r.plugin_paths.iter().map(|p| expand(p, &vars)).collect();
        let libs: Vec<String> = r.library_paths.iter().map(|p| expand(p, &vars)).collect();
        let missing: Vec<&String> = plugins.iter().chain(&libs).filter(|p| !Path::new(p).exists()).collect();
        if !missing.is_empty() {
            notes.push(format!("{}: skipped, not found: {}", r.name, missing.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")));
            continue;
        }
        for (k, v) in &r.env {
            crate::set_env(k, &expand(v, &vars));
        }
        for s in &r.viewport_settings {
            let default = setting_text(&s.default);
            let setting = RendererSetting {
                key: s.key.clone(),
                name: s.name.clone(),
                kind: s.kind.clone(),
                value: default.clone(),
                default,
            };
            extras.push((s.renderers.clone(), setting));
        }
        plugin_paths.extend(plugins);
        library_paths.extend(libs);
        notes.push(format!("{}: configured", r.name));
    }

    let _ = EXTRA_SETTINGS.set(extras);
    let _ = OTHER_USD.set(other);
    let _ = HIDDEN.set(hidden);
    apply_color(&config, &vars, &mut notes);
    if !library_paths.is_empty() {
        // Plugin DLLs are loaded lazily with LoadLibrary, whose search includes
        // PATH as it is at load time, so their dependencies (ai.dll) are found.
        // (On Linux the loader reads LD_LIBRARY_PATH only at start, so this
        // reaches child processes; plugins there find theirs by rpath.)
        let var = if cfg!(windows) { "PATH" } else { "LD_LIBRARY_PATH" };
        let mut all: Vec<PathBuf> = library_paths.iter().map(PathBuf::from).collect();
        if let Some(existing) = env::var_os(var) {
            all.extend(env::split_paths(&existing));
        }
        if let Ok(joined) = env::join_paths(all) {
            crate::set_env(var, &joined.to_string_lossy());
        }
    }
    if !plugin_paths.is_empty() {
        // Registered directly: some USD builds (Houdini's) read
        // PXR_PLUGINPATH_NAME while their DLLs load, before main() runs.
        match crate::register_plugins(&plugin_paths) {
            Ok(names) => notes.push(format!("registered plugins: {}", names.join(", "))),
            Err(e) => notes.push(format!("plugin registration failed: {e}")),
        }
    }
    Ok(notes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_ocio_displays() {
        let text = "ocio_profile_version: 2.1\nactive_displays: [sRGB - Display, P3-D65 - Display]\nactive_views: [ACES 1.0 - SDR Video, Un-tone-mapped, Raw]\ndisplays:\n  sRGB - Display:\n    - !<View> {name: Raw, colorspace: Raw}\n    - !<Views> [ACES 1.0 - SDR Video, Un-tone-mapped]\n  Rec.2100-PQ - Display:\n    - !<View> {name: Raw, colorspace: Raw}\n  P3-D65 - Display:\n    - !<View> {name: Raw, colorspace: Raw}\n    - !<View> {name: Hidden, colorspace: x}\n\nview_transforms:\n  - !<ViewTransform>\n";
        let d = ocio_displays(text);
        assert_eq!(d.len(), 2);
        assert_eq!(d[0], ("sRGB - Display".into(), vec!["ACES 1.0 - SDR Video".into(), "Un-tone-mapped".into(), "Raw".into()]));
        assert_eq!(d[1], ("P3-D65 - Display".into(), vec!["Raw".into()]));
    }

    #[test]
    fn expands_vars_and_env() {
        let mut vars = BTreeMap::new();
        vars.insert("ROOT".to_string(), "C:/x".to_string());
        assert_eq!(expand("${ROOT}/bin", &vars), "C:/x/bin");
        assert_eq!(expand("%ROOT%/bin", &vars), "C:/x/bin");
        assert_eq!(expand("${NOPE_NOT_SET}/a", &vars), "${NOPE_NOT_SET}/a");
        assert_eq!(expand("100%", &vars), "100%");
    }
}
