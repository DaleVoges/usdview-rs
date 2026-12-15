//! Headless check of the backend: prints stage info, the top of the prim
//! tree, and one prim's details.
//!   cargo run -p usd-openusd --example inspect -- file.usd [/prim/path]

use usd_core::{OpenOptions, PrimFilter, Stage, StageBackend, TimeCode};
use usd_openusd::OpenUsdBackend;

fn print_tree(stage: &dyn Stage, path: &str, depth: usize, max_depth: usize) {
    let Ok(children) = stage.children(path, PrimFilter::default()) else { return };
    for c in children.iter().take(25) {
        println!(
            "{}{} [{}{}{}]",
            "  ".repeat(depth),
            c.name,
            c.type_name,
            if c.kind.is_empty() { String::new() } else { format!(" kind={}", c.kind) },
            if c.has_payload { if c.loaded { " payload" } else { " unloaded" } } else { "" },
        );
        if depth + 1 < max_depth {
            print_tree(stage, &c.path, depth + 1, max_depth);
        }
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let file = args.next().expect("usage: inspect <file.usd> [/prim/path]");
    let prim = args.next();

    let backend = OpenUsdBackend;
    println!("backend: {}", backend.name());
    let stage = backend.open(file.as_ref(), &OpenOptions::default()).unwrap_or_else(|e| {
        eprintln!("open failed: {e}");
        std::process::exit(1);
    });
    println!("{:#?}", stage.info());
    let layers = stage.layers().expect("layers");
    println!("layer stack: {}  used layers: {}", layers.stack.len(), layers.used.len());
    print_tree(stage.as_ref(), "/", 0, 4);

    if let Some(prim) = prim {
        // USDV_TIME=frame inspects at a frame instead of default time; also
        // prints bounds of each child there.
        let time = std::env::var("USDV_TIME").ok().and_then(|t| t.parse().ok()).map_or(TimeCode::Default, TimeCode::Frame);
        if time != TimeCode::Default {
            for child in stage.children(&prim, PrimFilter::default()).unwrap_or_default() {
                println!("bounds {} at {time:?}: {:?}", child.path, stage.bounds(&child.path, time));
            }
        }
        match stage.prim(&prim, time) {
            Ok(d) => {
                println!("\n{} {} {} kind={}", d.specifier, d.type_name, d.path, d.kind);
                for p in &d.properties {
                    println!("  {:<40} {:<14} {:<10} {}", p.name, p.type_name, p.source, p.value);
                }
                println!("  variant sets: {:?}", d.variant_sets);
                println!("  prim stack: {}  arcs: {}", d.prim_stack.len(), d.arcs.len());
                for a in &d.arcs {
                    println!("    {:<10} {} {}", a.arc_type, a.target_layer, a.target_path);
                }
                for c in &d.computed {
                    println!("  {}: {}", c.name, c.value);
                }
            }
            Err(e) => println!("prim error: {e}"),
        }
        let found = stage.find("geo", PrimFilter::default(), 5).unwrap_or_default();
        println!("find 'geo': {found:?}");
    }
}
