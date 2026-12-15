//! Compiles the C++ shim against an OpenUSD install.
//!
//! Two kinds of install are supported:
//! - USD_ROOT: a stock Pixar OpenUSD build (build_usd.py layout: include/,
//!   lib/usd_*.lib or lib/libusd_*.so). Set PYTHON_ROOT too if it was built
//!   with Python.
//! - HFS: the OpenUSD inside a Houdini install (libpxr_*). This is the
//!   default when USD_ROOT is not set.
//! Windows: the same install must be on PATH at runtime (see run.ps1).
//! Linux: the app finds it through its rpath (usd/lib next to the app, then
//! the install it was built against) or LD_LIBRARY_PATH.

use std::env;
use std::path::{Path, PathBuf};

const DEFAULT_HFS_WINDOWS: &str = r"C:\Program Files\Side Effects Software\Houdini 22.0.508";
const DEFAULT_HFS_LINUX: &str = "/opt/hfs22.0.508";
const DEFAULT_PYTHON: &str = "3.13";

/// OpenUSD libraries the shim calls into, without prefix.
const PXR_LIBS: &[&str] = &[
    "arch", "tf", "gf", "js", "trace", "work", "plug", "vt", "ar", "kind", "sdf", "pcp", "usd",
    "usdGeom", "usdShade", "usdLux", "usdRender", "usdImaging", "usdImagingGL", "hd", "hdx", "hf",
    "hgi", "hgiGL", "hgiInterop", "hio", "glf", "garch", "cameraUtil", "pxOsd", "sdr",
];

struct Install {
    name: &'static str,
    include: Vec<PathBuf>,
    lib_dirs: Vec<PathBuf>,
    lib_prefix: &'static str,
    extra_libs: Vec<String>,
    houdini: bool,
}

fn houdini(hfs: &Path, python: &str, windows: bool) -> Install {
    let include = hfs.join("toolkit").join("include");
    let py_nodot = python.replace('.', "");
    if windows {
        Install {
            name: "houdini",
            include: vec![include.clone(), include.join(format!("python{python}"))],
            lib_dirs: vec![
                hfs.join("custom").join("houdini").join("dsolib"),
                hfs.join(format!("python{py_nodot}")).join("libs"),
            ],
            lib_prefix: "libpxr_",
            extra_libs: vec!["python".into(), "tbb".into(), format!("python{py_nodot}")],
            houdini: true,
        }
    } else {
        // Linux: the libraries are $HFS/dsolib/libpxr_*.so (the "lib" prefix
        // is the linker's, so the name to link is pxr_*).
        Install {
            name: "houdini",
            include: vec![include.clone(), include.join(format!("python{python}"))],
            lib_dirs: vec![hfs.join("dsolib"), hfs.join(format!("python/lib"))],
            lib_prefix: "pxr_",
            extra_libs: vec!["python".into(), "tbb".into(), format!("python{python}")],
            houdini: true,
        }
    }
}

fn pixar(root: &Path, python_root: Option<PathBuf>) -> Install {
    let mut include = vec![root.join("include")];
    let mut lib_dirs = vec![root.join("lib")];
    // build_usd.py builds TBB 2020 (tbb.lib) by default, oneTBB (tbb12.lib) with --onetbb.
    // (On Linux both are libtbb.so.)
    let tbb = if root.join("lib").join("tbb12.lib").exists() { "tbb12" } else { "tbb" };
    let mut extra_libs = vec![tbb.to_string()];
    if let Some(py) = python_root {
        include.push(py.join("include"));
        lib_dirs.push(py.join("libs"));
        lib_dirs.push(py.join("lib"));
        extra_libs.insert(0, "python".into()); // usd_python
    }
    Install { name: "pixar", include, lib_dirs, lib_prefix: "usd_", extra_libs, houdini: false }
}

fn main() {
    for var in ["HFS", "USD_ROOT", "PYTHON_ROOT", "USD_PYTHON_VERSION"] {
        println!("cargo:rerun-if-env-changed={var}");
    }
    for file in ["cpp/shim.cpp", "cpp/viewport.cpp", "cpp/shim.h", "cpp/internal.h", "cpp/util.h"] {
        println!("cargo:rerun-if-changed={file}");
    }

    let windows = env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    let python = env::var("USD_PYTHON_VERSION").unwrap_or_else(|_| DEFAULT_PYTHON.to_string());
    let default_hfs = if windows { DEFAULT_HFS_WINDOWS } else { DEFAULT_HFS_LINUX };
    let install = match env::var_os("USD_ROOT") {
        Some(root) => pixar(Path::new(&root), env::var_os("PYTHON_ROOT").map(PathBuf::from)),
        None => houdini(&PathBuf::from(env::var("HFS").unwrap_or_else(|_| default_hfs.into())), &python, windows),
    };
    let pxr_h = install.include[0].join("pxr").join("pxr.h");
    if !pxr_h.exists() {
        panic!("OpenUSD headers not found at {}. Set USD_ROOT or HFS.", pxr_h.display());
    }

    let mut build = cc::Build::new();
    build
        .cpp(true)
        .files(["cpp/shim.cpp", "cpp/viewport.cpp"])
        .includes(&install.include)
        .static_crt(false)
        .warnings(false)
        // OpenUSD installs ship release libs only: never ask for the debug
        // CRT, TBB or Python, even in a Rust debug build. (Houdini's pxr.h
        // turns on _DEBUG unless NDEBUG is set.)
        .debug(false)
        .opt_level(2)
        .define("NDEBUG", None)
        .define("TBB_USE_DEBUG", "0")
        .define("__TBB_NO_IMPLICIT_LINKAGE", "1");

    if windows {
        build.flag("/MD");
        for flag in [
            "/std:c++17", "/bigobj", "/GR", "/EHsc", "/wd4355", "/Zc:forScope", "/Zc:rvalueCast",
            "/Zc:strictStrings", "/Zc:referenceBinding", "/Zc:ternary", "/Zc:throwingNew",
            "/Zc:__cplusplus", "/permissive-", "/Zc:externC-",
        ] {
            build.flag(flag);
        }
        for def in ["NOMINMAX", "WIN32_LEAN_AND_MEAN", "_USE_MATH_DEFINES", "_CRT_SECURE_NO_WARNINGS"] {
            build.define(def, None);
        }
    } else {
        build.flag("-std=c++17").flag("-fPIC").flag("-Wno-deprecated");
        if install.houdini {
            // From $HFS/toolkit/cmake/HoudiniConfig.cmake (Linux).
            for def in ["AMD64", "LINUX", "USE_PTHREADS", "SESI_LITTLE_ENDIAN", "HBOOST_ALL_NO_LIB",
                        "HBOOST_BIND_GLOBAL_PLACEHOLDERS", "_GNU_SOURCE"] {
                build.define(def, None);
            }
            build.define("SIZEOF_VOID_P", "8");
            build.define("H_PYTHON_VERSION", python.as_str());
            build.define("UT_ASSERT_LEVEL", "0");
            build.define("_GLIBCXX_USE_CXX11_ABI", "1");
        }
    }
    if windows && install.houdini {
        // From $HFS/toolkit/cmake/HoudiniConfig.cmake.
        for def in [
            "AMD64", "SESI_LITTLE_ENDIAN", "I386", "WIN32", "SWAP_BITFIELDS", "STRICT",
            "_CRT_SECURE_NO_DEPRECATE", "_CRT_NONSTDC_NO_DEPRECATE", "_SCL_SECURE_NO_WARNINGS",
            "HBOOST_ALL_NO_LIB", "_SILENCE_ALL_CXX17_DEPRECATION_WARNINGS",
            "HBOOST_BIND_GLOBAL_PLACEHOLDERS",
        ] {
            build.define(def, None);
        }
        build.define("SIZEOF_VOID_P", "8");
        build.define("_WIN32_WINNT", "0x0600");
        build.define("H_PYTHON_VERSION", python.as_str());
        build.define("UT_ASSERT_LEVEL", "0");
    }
    build.compile("usdv_shim");

    for dir in &install.lib_dirs {
        println!("cargo:rustc-link-search=native={}", dir.display());
    }
    for lib in PXR_LIBS {
        println!("cargo:rustc-link-lib=dylib={}{lib}", install.lib_prefix);
    }
    for lib in &install.extra_libs {
        // "python" means the USD python lib (libpxr_python / usd_python).
        if lib == "python" {
            println!("cargo:rustc-link-lib=dylib={}python", install.lib_prefix);
        } else {
            println!("cargo:rustc-link-lib=dylib={lib}");
        }
    }
    if windows {
        for lib in ["opengl32", "user32", "gdi32"] {
            println!("cargo:rustc-link-lib=dylib={lib}");
        }
    } else {
        println!("cargo:rustc-link-lib=dylib=EGL");
        // For this crate's examples and tests; the app sets its own (its build.rs).
        println!("cargo:rustc-link-arg=-Wl,-rpath,$ORIGIN/usd/lib");
        for dir in &install.lib_dirs {
            println!("cargo:rustc-link-arg=-Wl,-rpath,{}", dir.display());
        }
    }
    println!("cargo:rustc-env=USDV_USD_INSTALL={}", install.name);
}
