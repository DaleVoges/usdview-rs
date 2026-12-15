mod app;
mod camera;
mod inspector;
mod probe;
mod relaunch;
mod render_worker;
mod settings;
mod tree;
mod viewport;
mod window_watch;

use std::path::PathBuf;

use clap::Parser;
use eframe::egui;

/// A USD stage viewer with Hydra rendering.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// USD file to open (.usd, .usda, .usdc, .usdz). Give several to layer
    /// them into one scene, strongest first (e.g. camera, animation, set).
    files: Vec<PathBuf>,
    /// Open without loading payloads, like `usdview --unloaded`.
    #[arg(long)]
    unloaded: bool,
    /// Prim path to select after opening.
    #[arg(long)]
    select: Option<String>,
    /// Renderer to start with, by id or name (e.g. "Arnold", "Karma CPU").
    #[arg(long)]
    renderer: Option<String>,
    /// Camera prim to look through.
    #[arg(long)]
    camera: Option<String>,
    /// Just the image, for quick looks and embedding: no bars. Right-click
    /// the view for renderer, shading, camera and lights; F11 for the full layout.
    #[arg(long)]
    viewer: bool,
    /// Renderer config file (default: $USDVIEW_RS_RENDERERS, the one File >
    /// Settings saves, renderers.json next to the exe, or the repo's config).
    #[arg(long)]
    renderers: Option<PathBuf>,
    /// Internal: free camera to start with, "x,y,z,distance,yaw,pitch" (used
    /// when the viewer restarts on another USD build).
    #[arg(long, hide = true)]
    view: Option<String>,
    /// Window title, e.g. the asset name.
    #[arg(long)]
    title: Option<String>,
    /// Internal: try a renderer on a tiny stage and exit (see probe.rs).
    #[arg(long, hide = true)]
    probe_renderer: Option<String>,
    /// Internal: with --probe-renderer, light the test with the viewer's dome.
    #[arg(long, hide = true)]
    probe_dome: bool,
}

fn main() -> eframe::Result {
    let cli = Cli::parse();

    // Must happen before anything touches USD: it registers plugin folders.
    let mut renderer_notes = Vec::new();
    let renderer_config = cli.renderers.clone().or_else(usd_openusd::find_renderer_config);
    match renderer_config.clone() {
        Some(path) => match usd_openusd::apply_renderer_config(&path) {
            Ok(notes) => {
                renderer_notes.push(path.display().to_string());
                renderer_notes.extend(notes);
            }
            Err(e) => renderer_notes.push(format!("error: {e}")),
        },
        None => {
            usd_openusd::set_default_hdri();
            renderer_notes.push("no renderers.json found: Storm only".into());
        }
    }
    for note in &renderer_notes {
        eprintln!("renderers: {note}");
    }

    if let Some(id) = &cli.probe_renderer {
        std::process::exit(probe::run(id, cli.probe_dome));
    }

    let title = cli.title.clone().unwrap_or_else(|| match cli.files.first() {
        Some(_) if cli.files.len() > 1 => "Scene - usdview-rs".into(),
        Some(f) => format!("{} - usdview-rs", f.file_name().map_or_else(|| f.display().to_string(), |n| n.to_string_lossy().into())),
        None => "usdview-rs".into(),
    });
    // The full app opens maximized; viewer mode is a small window for quick looks.
    let mut window = egui::ViewportBuilder::default()
        .with_title(title)
        .with_inner_size(if cli.viewer { [960.0, 680.0] } else { [1280.0, 800.0] })
        .with_drag_and_drop(true);
    if !cli.viewer {
        window = window.with_maximized(true);
    }
    let options = eframe::NativeOptions { viewport: window, ..Default::default() };
    let start = app::StartOptions {
        files: cli.files,
        load_payloads: !cli.unloaded,
        select: cli.select,
        renderer: cli.renderer,
        camera: cli.camera,
        viewer_only: cli.viewer,
        renderer_notes,
        renderer_config,
        view: cli.view.as_deref().and_then(parse_view),
    };
    eframe::run_native("usdview-rs", options, Box::new(move |_cc| Ok(Box::new(app::App::new(start)))))
}

fn parse_view(s: &str) -> Option<[f64; 6]> {
    let v: Vec<f64> = s.split(',').map(|x| x.trim().parse().ok()).collect::<Option<_>>()?;
    v.try_into().ok()
}
