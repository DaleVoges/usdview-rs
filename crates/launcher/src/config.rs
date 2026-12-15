//! `usdview-rs config ...`: shows and sets where the render engines are
//! installed, from a console. It edits the same per-user file as File >
//! Settings (%APPDATA%\usdview-rs\renderers.json), starting it from the
//! shared renderers.json the first time.
//!
//!   usdview-rs config                          list the folders and whether they exist
//!   usdview-rs config set HFS="C:/Program Files/Side Effects Software/Houdini 22.0.508"
//!   usdview-rs config set ARNOLD_SDK=D:/Arnold-7.5.3.0 HTOA_ROOT=C:/htoa/...
//!   usdview-rs config unset HTOA_ROOT
//!   usdview-rs config path                     where the file is
//!
//! An environment variable of the same name still wins over the file.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

/// The folders the shipped config uses, and what for.
const KNOWN: [(&str, &str); 5] = [
    ("HFS", "Houdini install: Karma, and the viewer's Houdini build"),
    ("USD", "Which USD to run on: houdini (default when HFS is found) or bundled"),
    ("HTOA_ROOT", "HtoA install: Arnold on Houdini's USD"),
    ("ARNOLD_SDK", "Arnold SDK (ai.dll, licensing): Arnold on the bundled USD"),
    ("ARNOLD_USD_ROOT", "arnold-usd plugin built for the bundled USD"),
];

/// The per-user settings folder: %APPDATA% on Windows, else
/// $XDG_CONFIG_HOME or ~/.config.
fn config_home() -> Option<PathBuf> {
    if cfg!(windows) {
        return std::env::var_os("APPDATA").map(PathBuf::from);
    }
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
}

fn user_file() -> Result<PathBuf, String> {
    config_home()
        .map(|a| a.join("usdview-rs").join("renderers.json"))
        .ok_or_else(|| "no per-user settings folder (%APPDATA% / ~/.config)".to_string())
}

/// The config the viewer would start from if there is no user file yet.
fn shared_file() -> Option<PathBuf> {
    let exe_dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let mut candidates = vec![exe_dir.join("renderers.json")];
    if let Some(root) = exe_dir.parent().and_then(Path::parent) {
        // A site's own config (untracked) wins over the repo's generic one.
        candidates.push(root.join("config").join("renderers.local.json"));
        candidates.push(root.join("config").join("renderers.json"));
    }
    candidates.into_iter().find(|p| p.exists())
}

fn read(path: &Path) -> Result<Value, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// The user's config, or a copy of the shared one to start it from.
fn load() -> Result<(PathBuf, Value), String> {
    let user = user_file()?;
    if user.exists() {
        return Ok((user.clone(), read(&user)?));
    }
    let start = match shared_file() {
        Some(p) => read(&p)?,
        None => serde_json::json!({ "vars": {}, "renderers": [] }),
    };
    Ok((user, start))
}

fn vars_mut(config: &mut Value) -> Result<&mut Map<String, Value>, String> {
    let obj = config.as_object_mut().ok_or("the config is not a JSON object")?;
    obj.entry("vars").or_insert_with(|| Value::Object(Map::new())).as_object_mut().ok_or("\"vars\" is not an object".into())
}

fn save(path: &Path, config: &Value) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let text = serde_json::to_string_pretty(config).map_err(|e| e.to_string())? + "\n";
    std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}

/// ${NAME} and %NAME% from the environment, then from `vars` (enough to
/// check a folder exists; the viewer does the same).
fn expand(value: &str, vars: &Map<String, Value>, depth: u32) -> String {
    let mut out = value.to_string();
    for (open, close) in [("${", "}"), ("%", "%")] {
        while let Some(start) = out.find(open) {
            let Some(len) = out[start + open.len()..].find(close) else { break };
            let name = out[start + open.len()..start + open.len() + len].to_string();
            let replacement = std::env::var(&name).ok().or_else(|| {
                if name == "APP_DIR" {
                    std::env::current_exe().ok()?.parent().map(|p| p.display().to_string())
                } else {
                    vars.get(&name).and_then(Value::as_str).map(|v| if depth < 4 { expand(v, vars, depth + 1) } else { v.to_string() })
                }
            });
            match replacement {
                Some(r) => out.replace_range(start..start + open.len() + len + close.len(), &r),
                None => break,
            }
        }
    }
    out
}

/// A config variable, expanded (an environment variable of the same name wins).
pub fn var(name: &str) -> Option<String> {
    if let Ok(v) = std::env::var(name) {
        return Some(v);
    }
    let (_, config) = load().ok()?;
    let vars = config.get("vars")?.as_object()?;
    vars.get(name).and_then(Value::as_str).map(|v| expand(v, vars, 0))
}

fn show(path: &Path, config: &Value) {
    println!("usdview-rs install folders ({})", if path.exists() { path.display().to_string() } else { "not saved yet".into() });
    let empty = Map::new();
    let vars = config.get("vars").and_then(Value::as_object).unwrap_or(&empty);
    let mut names: Vec<String> = KNOWN.iter().map(|(n, _)| n.to_string()).collect();
    names.extend(vars.keys().filter(|k| !KNOWN.iter().any(|(n, _)| n == k)).cloned());
    for name in names {
        let about = KNOWN.iter().find(|(n, _)| *n == name).map_or("", |(_, a)| a);
        let (value, source) = match (std::env::var(&name).ok(), vars.get(&name).and_then(Value::as_str)) {
            (Some(env), _) => (env, " (environment variable)"),
            (None, Some(v)) => (v.to_string(), ""),
            (None, None) => (String::new(), ""),
        };
        let state = if value.is_empty() {
            "not set".to_string()
        } else if Path::new(&expand(&value, vars, 0)).exists() {
            "found".to_string()
        } else {
            "MISSING".to_string()
        };
        println!();
        println!("  {name:<16}{state}{source}");
        if !value.is_empty() {
            println!("  {:<16}{value}", "");
        }
        if !about.is_empty() {
            println!("  {:<16}{about}", "");
        }
    }
    println!();
    println!("Set one with:  usdview-rs config set NAME=\"C:/path\"   (unset NAME to remove)");
}

const HELP: &str = "usdview-rs config            list install folders and whether they exist
usdview-rs config set NAME=PATH [NAME=PATH...]
usdview-rs config unset NAME [NAME...]
usdview-rs config path       print the config file's path

Names the shipped config uses: HFS (Houdini), HTOA_ROOT, ARNOLD_SDK, ARNOLD_USD_ROOT.
Saved per user; an environment variable of the same name wins over it.
The viewer reads it when it starts.";

/// Runs `config ...`; returns the exit code.
pub fn run(args: &[String]) -> i32 {
    match command(args) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("usdview-rs config: {e}");
            1
        }
    }
}

fn command(args: &[String]) -> Result<(), String> {
    let (path, mut config) = load()?;
    match args.first().map(String::as_str) {
        None | Some("show") | Some("list") => show(&path, &config),
        Some("path") => println!("{}", path.display()),
        Some("set") => {
            if args.len() < 2 {
                return Err("usage: usdview-rs config set NAME=PATH".into());
            }
            let vars = vars_mut(&mut config)?;
            for a in &args[1..] {
                let (name, value) = a.split_once('=').ok_or_else(|| format!("{a}: expected NAME=PATH"))?;
                let (name, value) = (name.trim(), value.trim().trim_matches('"').replace('\\', "/"));
                if name.is_empty() {
                    return Err(format!("{a}: no name"));
                }
                vars.insert(name.to_string(), Value::String(value.clone()));
                let note = if Path::new(&expand(&value, vars, 0)).exists() { "" } else { "  (that folder doesn't exist)" };
                println!("{name} = {value}{note}");
            }
            save(&path, &config)?;
            println!("Saved to {}. Restart the viewer to use it.", path.display());
        }
        Some("unset") => {
            let vars = vars_mut(&mut config)?;
            for name in &args[1..] {
                if vars.remove(name).is_some() {
                    println!("{name} removed");
                } else {
                    println!("{name} wasn't set");
                }
            }
            save(&path, &config)?;
        }
        Some("help") | Some("-h") | Some("--help") => println!("{HELP}"),
        Some(other) => return Err(format!("unknown command {other}\n\n{HELP}")),
    }
    Ok(())
}
