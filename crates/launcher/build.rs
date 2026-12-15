//! Bakes in where the USD libraries the app was built against live, using
//! the same rules as crates/usd-openusd/build.rs (USD_ROOT, else HFS).

const DEFAULT_HFS_WINDOWS: &str = r"C:\Program Files\Side Effects Software\Houdini 22.0.508";
const DEFAULT_HFS_LINUX: &str = "/opt/hfs22.0.508";

fn main() {
    for var in ["HFS", "USD_ROOT", "PYTHON_ROOT"] {
        println!("cargo:rerun-if-env-changed={var}");
    }
    let windows = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    let dirs: Vec<String> = match std::env::var("USD_ROOT") {
        Ok(root) if windows => {
            let mut d = vec![format!(r"{root}\bin"), format!(r"{root}\lib")];
            if let Ok(py) = std::env::var("PYTHON_ROOT") {
                d.push(py);
            }
            d
        }
        Ok(root) => vec![format!("{root}/lib")],
        Err(_) if windows => {
            let hfs = std::env::var("HFS").unwrap_or_else(|_| DEFAULT_HFS_WINDOWS.to_string());
            vec![format!(r"{hfs}\bin")]
        }
        Err(_) => {
            let hfs = std::env::var("HFS").unwrap_or_else(|_| DEFAULT_HFS_LINUX.to_string());
            vec![format!("{hfs}/dsolib")]
        }
    };
    // The same separator std::env::split_paths uses on the target.
    println!("cargo:rustc-env=USDV_RUNTIME_PATH={}", dirs.join(if windows { ";" } else { ":" }));
}
