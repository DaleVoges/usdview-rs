//! Karma checks out its licence when its render delegate starts, and when none
//! is free it prints "No licenses could be found" and ends the whole process.
//! That can't be caught in-process, so before switching to a renderer that
//! may do this, the app starts itself with `--probe-renderer <id>` to try it
//! on a tiny stage first, and only switches if that worked.
//!
//! With Houdini Apprentice the licence is refused only once Karma reads an
//! image for a dome light, and only while Houdini itself holds the seat: so
//! the probe tries with the viewer's dome, and if that is refused, without.

use std::io::{BufRead, BufReader, Write};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use usd_core::{CameraView, OpenOptions, RenderSettings, StageBackend};

const OK: &str = "usdview-rs-probe-ok";
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Renderers that may end the process when they can't start (licensing).
pub fn needed(renderer_id: &str) -> bool {
    renderer_id.contains("Karma")
}

/// What the probe found.
pub enum Probe {
    Ok,
    /// Works, but not with the dome light's image (licence): the reason.
    NoDome(String),
}

/// Tries the renderer in a child process, with the dome and then without.
/// Err holds the reason to show.
pub fn check(renderer_id: &str) -> Result<Probe, String> {
    match check_once(renderer_id, true) {
        Ok(()) => Ok(Probe::Ok),
        Err(with_dome) => match check_once(renderer_id, false) {
            Ok(()) => Ok(Probe::NoDome(with_dome)),
            Err(e) => Err(e),
        },
    }
}

fn check_once(renderer_id: &str, dome: bool) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut args = vec!["--probe-renderer", renderer_id];
    if dome {
        args.push("--probe-dome");
    }
    let mut command = Command::new(exe);
    command.args(&args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
    let mut child = command
        .spawn()
        .map_err(|e| format!("could not start the renderer check: {e}"))?;

    let (tx, rx) = mpsc::channel();
    let stdout = child.stdout.take().expect("piped");
    let ok_tx = tx.clone();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if line.trim() == OK {
                let _ = ok_tx.send(true);
            }
        }
        let _ = ok_tx.send(false);
    });
    // Keep the interesting stderr lines (the licence message) for the error.
    let stderr = child.stderr.take().expect("piped");
    let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let log_w = log.clone();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            let l = line.trim();
            if l.is_empty() || l.starts_with("renderers:") || l.contains("ORT Version") || l.chars().take(2).all(|c| c.is_ascii_digit()) {
                continue; // blank, our config notes, Arnold's timestamped log
            }
            let mut v = log_w.lock().unwrap();
            v.push(l.to_string());
            if v.len() > 6 {
                v.remove(0);
            }
        }
    });

    let result = match rx.recv_timeout(Duration::from_secs(120)) {
        Ok(true) => Ok(()),
        Ok(false) => {
            let _ = child.wait();
            let lines = log.lock().unwrap().join("\n");
            Err(if lines.is_empty() { "it could not start (no licence free?)".into() } else { lines })
        }
        Err(_) => Err("it did not start within 2 minutes".into()),
    };
    // Some delegates hang on exit; the answer is in, so don't wait for it.
    let _ = child.kill();
    result
}

/// Runs in the child: renders one tiny frame of a cube with the renderer.
pub fn run(renderer_id: &str, dome: bool) -> i32 {
    let dir = std::env::temp_dir().join(format!("usdview-rs-probe-{}", std::process::id()));
    let file = dir.join("probe.usda");
    let made = std::fs::create_dir_all(&dir)
        .and_then(|_| std::fs::write(&file, "#usda 1.0\ndef Cube \"cube\" {}\n"));
    if let Err(e) = made {
        eprintln!("probe: {e}");
        return 2;
    }
    let attempt = || -> usd_core::Result<()> {
        let mut stage = usd_openusd::OpenUsdBackend.open(&file, &OpenOptions::default())?;
        if dome {
            let d = usd_core::ViewerDome { texture: String::new(), intensity: 1.0, rotation: 0.0, camera_visible: false };
            stage.set_viewer_dome(Some(&d))?;
        }
        let mut viewport = (stage.viewport_factory())()?;
        viewport.set_renderer(renderer_id)?;
        let camera = CameraView::Free {
            eye: [4.0, 3.0, 5.0],
            target: [0.0; 3],
            up: [0.0, 1.0, 0.0],
            fov_y_degrees: 45.0,
            near: 0.1,
            far: 100.0,
        };
        let settings = RenderSettings { width: 32, height: 32, show_render: true, ..Default::default() };
        // Karma renders on its own threads and only checks out its licence
        // once they start, after the first render() has returned: keep going
        // until it finishes the frame, so a refused licence ends us, not the
        // viewer.
        let start = std::time::Instant::now();
        let mut pixels = Vec::new();
        while !viewport.render(&camera, &settings, &mut pixels)?.converged {
            if start.elapsed() > std::time::Duration::from_secs(20) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        // The licence check may still be on its way (it took over a second
        // after the switch in tests): give it time to refuse here.
        std::thread::sleep(std::time::Duration::from_secs(3));
        viewport.render(&camera, &settings, &mut pixels)?;
        Ok(())
    };
    let code = match attempt() {
        Ok(()) => {
            println!("{OK}");
            let _ = std::io::stdout().flush();
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    };
    let _ = std::fs::remove_dir_all(&dir);
    code
}
