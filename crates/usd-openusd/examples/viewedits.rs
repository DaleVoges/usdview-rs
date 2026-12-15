//! Checks hide / show / unload (deactivate) / load / reset on a stage:
//!   viewedits <file.usd> <parent path> <child path>
use std::path::Path;
use usd_core::{OpenOptions, PrimFilter, StageBackend};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let (file, parent, child) = (&a[0], &a[1], &a[2]);
    let mut stage = usd_openusd::OpenUsdBackend.open(Path::new(file), &OpenOptions::default()).expect("open");
    let show = |stage: &dyn usd_core::Stage, what: &str| {
        let kids = stage.children(parent, PrimFilter::default()).expect("children");
        let c = kids.iter().find(|k| &k.path == child).expect("child listed");
        println!("{what:<22} visibility={:<10} active={}", c.visibility, c.active);
    };
    show(stage.as_ref(), "start");
    stage.set_visible(child, false).unwrap();
    show(stage.as_ref(), "hide");
    stage.set_visible(child, true).unwrap();
    show(stage.as_ref(), "show");
    stage.set_active(child, false).unwrap();
    show(stage.as_ref(), "unload (deactivate)");
    stage.set_active(child, true).unwrap();
    show(stage.as_ref(), "load (activate)");
    stage.set_visible(child, false).unwrap();
    stage.set_active(child, false).unwrap();
    stage.clear_view_edits().unwrap();
    show(stage.as_ref(), "hide+unload, reset");
    let grand = stage.children(child, PrimFilter::default()).map(|k| k.len()).unwrap_or(0);
    println!("children of child after reset: {grand}");
}
