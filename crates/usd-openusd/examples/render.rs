//! Renders a stage to a PNG without any UI: lists renderers, frames the
//! whole stage with the free camera and writes the image.
//!   cargo run -p usd-openusd --example render -- file.usd out.png [renderer-id] [frames]
//! Progressive renderers are rendered `frames` times (default 1, or until converged).

use std::time::Instant;

use usd_core::{CameraView, OpenOptions, RenderSettings, StageBackend, TimeCode};
use usd_openusd::{renderer_plugins, OpenUsdBackend};

fn main() {
    let mut args = std::env::args().skip(1);
    let file = args.next().expect("usage: render <file.usd> <out.png> [renderer] [max-passes]");
    let out = args.next().expect("missing output png");
    let renderer = args.next();
    let max_passes: usize = args.next().and_then(|s| s.parse().ok()).unwrap_or(400);

    let config = std::env::var_os("USDVIEW_RS_RENDERERS").map(std::path::PathBuf::from).unwrap_or_else(|| {
        {
            let config = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config");
            let local = config.join("renderers.local.json");
            if local.exists() { local } else { config.join("renderers.json") }
        }
    });
    match usd_openusd::apply_renderer_config(&config) {
        Ok(notes) => notes.iter().for_each(|n| println!("config: {n}")),
        Err(e) => println!("config: {e}"),
    }

    println!("renderers:");
    for r in renderer_plugins() {
        println!("  {:<24} {}", r.id, r.name);
    }

    let mut stage = OpenUsdBackend.open(file.as_ref(), &OpenOptions::default()).expect("open");
    let info = stage.info();
    let bounds = stage.bounds("/", TimeCode::Default).expect("bounds").expect("empty stage");
    let c = bounds.center();
    let r = bounds.radius().max(1e-3);
    let z_up = info.up_axis == "Z";
    let up = if z_up { [0.0, 0.0, 1.0] } else { [0.0, 1.0, 0.0] };
    let dir = if z_up { [0.6, -0.8, 0.45] } else { [0.6, 0.45, 0.8] };
    let dist = r / (30f64.to_radians()).tan() * 1.1;
    let eye = [c[0] + dir[0] * dist, c[1] + dir[1] * dist, c[2] + dir[2] * dist];
    let camera = CameraView::Free { eye, target: c, up, fov_y_degrees: 60.0, near: dist * 0.01, far: dist * 10.0 };
    // USDV_PURPOSE=proxy|render|both picks which purposes are drawn.
    let purpose = std::env::var("USDV_PURPOSE").unwrap_or_else(|_| "render".into());
    // USDV_OCIO_VIEW="ACES 1.0 - SDR Video" applies that view of the
    // "sRGB - Display" from the config in $OCIO ("raw": none).
    let color = match std::env::var("USDV_OCIO_VIEW") {
        Ok(view) if view == "raw" => usd_core::ColorTransform::Raw,
        Ok(view) => usd_core::ColorTransform::Ocio { display: "sRGB - Display".into(), view, colorspace: String::new() },
        Err(_) => usd_core::ColorTransform::Srgb,
    };
    let settings = RenderSettings {
        width: 960,
        height: 540,
        color,
        show_render: purpose != "proxy",
        show_proxy: purpose != "render",
        // USDV_NOMAT turns scene materials off.
        scene_materials: std::env::var_os("USDV_NOMAT").is_none(),
        // USDV_LIGHT=camera|dome|both, USDV_HDRI=file for the dome image.
        camera_light: matches!(std::env::var("USDV_LIGHT").as_deref(), Ok("camera") | Ok("both")),
        dome_light: !matches!(std::env::var("USDV_LIGHT").as_deref(), Ok("camera")),
        dome_texture: std::env::var("USDV_HDRI").unwrap_or_default(),
        dome_visible: std::env::var_os("USDV_DOME_VISIBLE").is_some(),
        ..Default::default()
    };

    let t = Instant::now();
    let mut viewport = (stage.viewport_factory())().expect("viewport");
    println!("viewport created in {:?}", t.elapsed());
    // USDV_SWITCH_FROM=id renders a few passes with another renderer first,
    // like switching renderers in the app.
    if let Ok(first) = std::env::var("USDV_SWITCH_FROM") {
        viewport.set_renderer(&first).expect("set first renderer");
        let mut scratch = Vec::new();
        for _ in 0..5 {
            let r = viewport.render(&camera, &settings, &mut scratch).expect("first render");
            eprintln!("first renderer {}: converged={}", r.renderer, r.converged);
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
    if let Some(id) = &renderer {
        eprintln!("switching to {id}");
        viewport.set_renderer(id).expect("set renderer");
        // As the app does: other renderers get the dome as a light prim.
        if id != "HdStormRendererPlugin" && settings.dome_light {
            let dome = usd_core::ViewerDome {
                texture: settings.dome_texture.clone(),
                intensity: settings.dome_intensity,
                rotation: settings.dome_rotation,
                camera_visible: settings.dome_visible,
            };
            stage.set_viewer_dome(Some(&dome)).expect("dome light");
        }
    }
    // USDV_SETTINGS prints the renderer's settings; USDV_SET="key=value;..." sets some.
    if std::env::var_os("USDV_SETTINGS").is_some() {
        for s in viewport.renderer_settings().expect("settings") {
            println!("setting {:<45} {:<7} {:<12} {}", s.key, s.kind, s.value, s.name);
        }
    }
    if let Ok(list) = std::env::var("USDV_SET") {
        for pair in list.split(';').filter(|p| !p.is_empty()) {
            let (k, v) = pair.split_once('=').expect("key=value");
            viewport.set_renderer_setting(k, v).expect("set setting");
            eprintln!("set {k} = {v}");
        }
    }
    let mut pixels = Vec::new();
    let t = Instant::now();
    let mut passes = 0;
    // USDV_WARMUP=WxH renders one frame at another size first, to test resizing.
    if let Some((w, h)) = std::env::var("USDV_WARMUP").ok().and_then(|v| {
        let (w, h) = v.split_once('x')?;
        Some((w.parse().ok()?, h.parse().ok()?))
    }) {
        let warm = RenderSettings { width: w, height: h, ..settings.clone() };
        viewport.render(&camera, &warm, &mut pixels).expect("warm-up render");
    }
    let result = loop {
        let result = viewport.render(&camera, &settings, &mut pixels).expect("render");
        passes += 1;
        eprintln!("pass {passes} converged={} {:.0} ms", result.converged, result.milliseconds);
        // USDV_SELECT=/path sets the selection after the first pass, as the app does.
        if passes == 1 {
            if let Ok(sel) = std::env::var("USDV_SELECT") {
                viewport.set_selection(&[sel]).expect("set selection");
            }
        }
        if result.converged || passes >= max_passes {
            break result;
        }
        // USDV_PAUSE_MS sets the pause between passes (the app's frame rate).
        let pause = std::env::var("USDV_PAUSE_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(50);
        std::thread::sleep(std::time::Duration::from_millis(pause));
    };
    println!(
        "rendered with {} in {:?} ({passes} passes, converged={})",
        result.renderer,
        t.elapsed(),
        result.converged
    );

    let file = std::fs::File::create(&out).expect("create png");
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), settings.width, settings.height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(&pixels).unwrap();
    println!("wrote {out}");

    // USDV_PICK=x,y picks at a pixel and prints the hit.
    if let Some((x, y)) = std::env::var("USDV_PICK").ok().and_then(|v| {
        let (x, y) = v.split_once(',')?;
        Some((x.parse::<f64>().ok()?, y.parse::<f64>().ok()?))
    }) {
        match viewport.pick(&camera, &settings, x, y) {
            Ok(Some(hit)) => println!("pick {x},{y}: {} at {:?}", hit.path, hit.point),
            Ok(None) => println!("pick {x},{y}: nothing"),
            Err(e) => println!("pick {x},{y}: error {e}"),
        }
    }
}
