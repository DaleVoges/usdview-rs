//! Bakes in where the USD libraries the app was built against live, using
//! the same rules as crates/usd-openusd/build.rs (USD_ROOT, else HFS).

const DEFAULT_HFS: &str = r"C:\Program Files\Side Effects Software\Houdini 22.0.508";

fn main() {
    for var in ["HFS", "USD_ROOT", "PYTHON_ROOT"] {
        println!("cargo:rerun-if-env-changed={var}");
    }
    let dirs: Vec<String> = match std::env::var("USD_ROOT") {
        Ok(root) => {
            let mut d = vec![format!(r"{root}\bin"), format!(r"{root}\lib")];
            if let Ok(py) = std::env::var("PYTHON_ROOT") {
                d.push(py);
            }
            d
        }
        Err(_) => {
            let hfs = std::env::var("HFS").unwrap_or_else(|_| DEFAULT_HFS.to_string());
            vec![format!(r"{hfs}\bin")]
        }
    };
    println!("cargo:rustc-env=USDV_RUNTIME_PATH={}", dirs.join(";"));
}
