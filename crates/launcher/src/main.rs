//! usdview-rs.exe: the app needs USD's DLLs (Houdini's bin folder today) on
//! PATH before it can even start, which a double-click doesn't give it. This
//! small exe has no USD dependency: it puts those folders on PATH and runs
//! usdview-rs-app.exe next to it with the same arguments.
//!
//! Where USD's DLLs are looked for, first match wins: USDVIEW_RS_USD_PATH
//! (";"-separated), a `usd` folder next to this exe (a packaged copy, see
//! package.ps1: it then runs on any machine), then the install it was built
//! against.
//! A package holds two builds of the app: usdview-rs-app.exe on the bundled
//! OpenUSD and usdview-rs-app-houdini.exe on Houdini's. When Houdini is found
//! (HFS) and is the version that build was made for, it runs on Houdini's:
//! Karma then works in place, with HtoA for Arnold. `--usd bundled|houdini`,
//! or the USD config variable / environment variable, picks one.
//! The app's console output goes to %TEMP%\usdview-rs.log.
//!
//! `usdview-rs config ...` sets install folders from a console (config.rs).

#![cfg_attr(windows, windows_subsystem = "windows")]

use std::ffi::OsString;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const APP_EXE: &str = if cfg!(windows) { "usdview-rs-app.exe" } else { "usdview-rs-app" };
const HOUDINI_APP_EXE: &str = if cfg!(windows) { "usdview-rs-app-houdini.exe" } else { "usdview-rs-app-houdini" };
/// Where the dynamic loader looks for the USD libraries.
const LIB_PATH_VAR: &str = if cfg!(windows) { "PATH" } else { "LD_LIBRARY_PATH" };

/// Where a Houdini install keeps its USD libraries.
fn houdini_lib_dir(hfs: &std::path::Path) -> PathBuf {
    if cfg!(windows) { hfs.join("bin") } else { hfs.join("dsolib") }
}
/// Written by package.ps1: the PXR_VERSION the Houdini build was made with.
const HOUDINI_USD_STAMP: &str = "usdview-rs-app-houdini.usd-version";

/// PXR_VERSION from a Houdini install's headers.
fn houdini_pxr_version(hfs: &std::path::Path) -> Option<String> {
    let header = std::fs::read_to_string(hfs.join("toolkit/include/pxr/pxr.h")).ok()?;
    header.lines().find_map(|l| l.trim().strip_prefix("#define PXR_VERSION ").map(|v| v.trim().to_string()))
}

/// The Houdini to run on, if this package has a Houdini build and a
/// matching Houdini is installed; otherwise why not.
fn houdini_target(exe_dir: &std::path::Path) -> Result<PathBuf, String> {
    if !exe_dir.join(HOUDINI_APP_EXE).is_file() {
        return Err(format!("no {HOUDINI_APP_EXE} in this package"));
    }
    let hfs = PathBuf::from(config::var("HFS").ok_or("HFS is not set")?);
    let usd_lib = if cfg!(windows) { "libpxr_usd.dll" } else { "libpxr_usd.so" };
    if !houdini_lib_dir(&hfs).join(usd_lib).is_file() {
        return Err(format!("no Houdini USD in {}", hfs.display()));
    }
    if let Ok(built) = std::fs::read_to_string(exe_dir.join(HOUDINI_USD_STAMP)) {
        let found = houdini_pxr_version(&hfs);
        if found.as_deref() != Some(built.trim()) {
            return Err(format!(
                "{} has USD {} but the Houdini build needs {}",
                hfs.display(),
                found.unwrap_or_else(|| "?".into()),
                built.trim()
            ));
        }
    }
    Ok(hfs)
}

mod config;

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn AttachConsole(process_id: u32) -> i32;
}

#[cfg(windows)]
#[link(name = "user32")]
extern "system" {
    fn MessageBoxW(hwnd: *mut core::ffi::c_void, text: *const u16, caption: *const u16, kind: u32) -> i32;
}

#[cfg(windows)]
fn error_box(text: &str) {
    let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (text, caption) = (wide(text), wide("usdview-rs"));
    const MB_ICONERROR: u32 = 0x10;
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), caption.as_ptr(), MB_ICONERROR) };
}

/// Linux: to the terminal, and as a dialog when zenity or kdialog is there.
#[cfg(not(windows))]
fn error_box(text: &str) {
    eprintln!("usdview-rs: {text}");
    let shown = Command::new("zenity").args(["--error", "--title=usdview-rs", "--no-markup", "--text", text]).status();
    if !matches!(shown, Ok(s) if s.success()) {
        let _ = Command::new("kdialog").args(["--title", "usdview-rs", "--error", text]).status();
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("config") {
        // A windowless exe: write to the console it was started from.
        #[cfg(windows)]
        {
            const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
            unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
        }
        println!();
        let code = config::run(&args[1..]);
        return ExitCode::from(code as u8);
    }
    let exe_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(PathBuf::from)).unwrap_or_default();

    // --usd houdini|bundled (ours, not passed on), else the USD setting.
    let mut app_args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let mut usd_choice = config::var("USD");
    if let Some(i) = app_args.iter().position(|a| a == "--usd") {
        usd_choice = app_args.get(i + 1).map(|v| v.to_string_lossy().into_owned());
        app_args.drain(i..(i + 2).min(app_args.len()));
    }
    let want_houdini = !matches!(usd_choice.as_deref().map(str::to_ascii_lowercase).as_deref(), Some("bundled"));
    let houdini = if want_houdini { houdini_target(&exe_dir) } else { Err("USD=bundled".into()) };
    if let (Some("houdini"), Err(why)) = (usd_choice.as_deref(), &houdini) {
        error_box(&format!("Can't run on Houdini's USD ({why}); using the bundled one."));
    }
    let mut extra_env: Vec<(&str, String)> = Vec::new();
    let (app_name, houdini_dirs) = match &houdini {
        Ok(hfs) => {
            extra_env.push(("HFS", hfs.display().to_string()));
            extra_env.push(("HH", hfs.join("houdini").display().to_string()));
            (HOUDINI_APP_EXE, Some(houdini_lib_dir(hfs).into_os_string()))
        }
        Err(_) => (APP_EXE, None),
    };

    let bundled = exe_dir.join("usd");
    let runtime: OsString = std::env::var_os("USDVIEW_RS_USD_PATH").or(houdini_dirs).unwrap_or_else(|| {
        if bundled.join("lib").is_dir() {
            let dirs = if cfg!(windows) { vec![bundled.join("bin"), bundled.join("lib")] } else { vec![bundled.join("lib")] };
            std::env::join_paths(dirs).unwrap_or_default()
        } else {
            env!("USDV_RUNTIME_PATH").into()
        }
    });
    let dirs: Vec<PathBuf> = std::env::split_paths(&runtime).filter(|d| !d.as_os_str().is_empty()).collect();
    if let Some(missing) = dirs.iter().find(|d| !d.is_dir()) {
        error_box(&format!(
            "The USD libraries usdview-rs was built with aren't on this machine:\n\n{}\n\n\
             Install it, put a packaged `usd` folder next to usdview-rs.exe, or set\n\
             USDVIEW_RS_USD_PATH to the folder holding its USD DLLs.",
            missing.display()
        ));
        return ExitCode::FAILURE;
    }

    let app = exe_dir.join(app_name);
    if !app.is_file() {
        error_box(&format!("{} is missing; it should sit next to usdview-rs.exe.", app.display()));
        return ExitCode::FAILURE;
    }

    let mut all = dirs.clone();
    all.extend(std::env::var_os(LIB_PATH_VAR).map(|p| std::env::split_paths(&p).collect::<Vec<_>>()).unwrap_or_default());
    let path = std::env::join_paths(all).unwrap_or_default();

    let mut command = Command::new(&app);
    command.args(&app_args).env(LIB_PATH_VAR, path).envs(extra_env);
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
    let log = std::env::temp_dir().join("usdview-rs.log");
    if let Ok(file) = std::fs::File::create(&log) {
        if let Ok(copy) = file.try_clone() {
            command.stdout(Stdio::from(copy));
        }
        command.stderr(Stdio::from(file));
    }

    match command.status() {
        Ok(status) if status.success() => ExitCode::SUCCESS,
        Ok(status) => {
            // A crash (not a normal quit with an error code) deserves a word.
            if let Some(how) = crash(&status) {
                error_box(&format!("usdview-rs stopped unexpectedly ({how}).\n\nThe log is at {}", log.display()));
            }
            ExitCode::FAILURE
        }
        Err(e) => {
            error_box(&format!("Could not start {}:\n{e}", app.display()));
            ExitCode::FAILURE
        }
    }
}

/// How the app crashed, if it did (rather than quitting with an error code).
#[cfg(windows)]
fn crash(status: &std::process::ExitStatus) -> Option<String> {
    let code = status.code().unwrap_or(-1) as u32;
    (0xC000_0000..0xD000_0000).contains(&code).then(|| format!("0x{code:08X}"))
}

#[cfg(unix)]
fn crash(status: &std::process::ExitStatus) -> Option<String> {
    use std::os::unix::process::ExitStatusExt;
    status.signal().map(|s| format!("signal {s}"))
}
