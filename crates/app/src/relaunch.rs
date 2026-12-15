//! Starting the viewer again: after Settings change (same build), or on the
//! other USD build when a renderer needs it (Karma needs Houdini's USD).
//!
//! A packaged viewer has both builds side by side:
//!   usdview-rs-app.exe          on the bundled OpenUSD (usd\ next to it)
//!   usdview-rs-app-houdini.exe  on Houdini's USD (from the Houdini install)

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use usd_openusd::OtherUsdRenderer;

const BUNDLED_EXE: &str = if cfg!(windows) { "usdview-rs-app.exe" } else { "usdview-rs-app" };
const HOUDINI_EXE: &str = if cfg!(windows) { "usdview-rs-app-houdini.exe" } else { "usdview-rs-app-houdini" };
/// Where the dynamic loader looks for the USD libraries.
const LIB_PATH_VAR: &str = if cfg!(windows) { "PATH" } else { "LD_LIBRARY_PATH" };

/// Where a Houdini install keeps its USD libraries.
fn houdini_lib_dir(hfs: &Path) -> PathBuf {
    if cfg!(windows) { hfs.join("bin") } else { hfs.join("dsolib") }
}

/// What the new viewer should open and show.
pub struct Launch {
    pub files: Vec<PathBuf>,
    pub renderer: Option<String>,
    pub select: Option<String>,
    pub camera: Option<String>,
    /// Free camera: target x, y, z, distance, yaw, pitch.
    pub view: Option<[f64; 6]>,
}

fn exe_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_default()
}

/// The exe and the DLL folders for running on another USD build, or why not.
pub struct Target {
    exe: PathBuf,
    dll_dirs: Vec<PathBuf>,
    env: Vec<(String, String)>,
}

pub fn target_for(other: &OtherUsdRenderer) -> Result<Target, String> {
    let dir = exe_dir();
    match other.usd.as_str() {
        "houdini" => {
            let hfs = other.houdini.clone().ok_or(
                "Needs Houdini installed: set the HFS folder in File > Settings to a Houdini 21.0 install.",
            )?;
            let exe = dir.join(HOUDINI_EXE);
            if !exe.is_file() {
                return Err(format!("This viewer was packaged without its Houdini build ({HOUDINI_EXE})."));
            }
            let hfs_s = hfs.display().to_string();
            Ok(Target {
                exe,
                dll_dirs: vec![houdini_lib_dir(&hfs)],
                env: vec![("HFS".into(), hfs_s), ("HH".into(), hfs.join("houdini").display().to_string())],
            })
        }
        _ => {
            let usd = dir.join("usd");
            let exe = dir.join(BUNDLED_EXE);
            if !usd.join("lib").is_dir() || !exe.is_file() || std::env::current_exe().ok().as_deref() == Some(exe.as_path()) {
                return Err("This viewer was packaged without the bundled USD build.".into());
            }
            let dll_dirs = if cfg!(windows) { vec![usd.join("bin"), usd.join("lib")] } else { vec![usd.join("lib")] };
            Ok(Target { exe, dll_dirs, env: Vec::new() })
        }
    }
}

/// Starts the same build again (after Settings changed).
pub fn restart_same(launch: &Launch) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    spawn(&exe, &[], &[], launch)
}

pub fn start_on(target: &Target, launch: &Launch) -> Result<(), String> {
    spawn(&target.exe, &target.dll_dirs, &target.env, launch)
}

fn spawn(exe: &Path, dll_dirs: &[PathBuf], env: &[(String, String)], launch: &Launch) -> Result<(), String> {
    let mut command = Command::new(exe);
    command.args(args(launch));
    if !dll_dirs.is_empty() {
        // The new build's DLL folders first; drop this build's, whose DLLs
        // (tbb.dll...) could otherwise be picked up.
        let here = exe_dir().join("usd");
        let hfs_lib = std::env::var_os("HFS").map(|h| houdini_lib_dir(Path::new(&h)));
        let mut path: Vec<PathBuf> = dll_dirs.to_vec();
        if let Some(old) = std::env::var_os(LIB_PATH_VAR) {
            for p in std::env::split_paths(&old) {
                if p.starts_with(&here) || hfs_lib.as_ref().is_some_and(|h| &p == h) {
                    continue;
                }
                path.push(p);
            }
        }
        command.env(LIB_PATH_VAR, std::env::join_paths(path).unwrap_or_default());
    }
    for (k, v) in env {
        command.env(k, v);
    }
    let log = std::env::temp_dir().join("usdview-rs.log");
    if let Ok(file) = std::fs::File::create(&log) {
        if let Ok(copy) = file.try_clone() {
            command.stdout(Stdio::from(copy));
        }
        command.stderr(Stdio::from(file));
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // no console window
    }
    command.spawn().map(|_| ()).map_err(|e| format!("Could not start {}: {e}", exe.display()))
}

/// This process's options, minus the ones `launch` replaces, plus `launch`'s.
fn args(launch: &Launch) -> Vec<OsString> {
    const REPLACED: [&str; 5] = ["--renderer", "--select", "--camera", "--view", "--renderers"];
    const TAKE_VALUE: [&str; 6] = ["--select", "--renderer", "--camera", "--title", "--renderers", "--view"];
    let mut out: Vec<OsString> = Vec::new();
    let mut it = std::env::args_os().skip(1);
    while let Some(a) = it.next() {
        let s = a.to_string_lossy().to_string();
        if !s.starts_with("--") {
            continue; // a file: the open ones are given below
        }
        let name = s.split('=').next().unwrap_or(&s).to_string();
        let value = if TAKE_VALUE.contains(&name.as_str()) && !s.contains('=') { it.next() } else { None };
        if REPLACED.contains(&name.as_str()) {
            continue;
        }
        out.push(a);
        out.extend(value);
    }
    let mut add = |k: &str, v: String| {
        out.push(k.into());
        out.push(v.into());
    };
    if let Some(r) = &launch.renderer {
        add("--renderer", r.clone());
    }
    if let Some(p) = &launch.select {
        add("--select", p.clone());
    }
    if let Some(c) = &launch.camera {
        add("--camera", c.clone());
    } else if let Some(v) = launch.view {
        // One argument: a value starting with "-" would read as a flag.
        out.push(format!("--view={}", v.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(",")).into());
    }
    out.extend(launch.files.iter().map(|f| f.clone().into_os_string()));
    out
}
