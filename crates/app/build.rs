//! Linux: lets the app find USD's shared libraries without LD_LIBRARY_PATH:
//! usd/lib next to the app (a package), then the install it was built
//! against (USD_ROOT, else HFS; the same rules as usd-openusd's build.rs).

fn main() {
    println!("cargo:rerun-if-env-changed=USD_ROOT");
    println!("cargo:rerun-if-env-changed=HFS");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("linux") {
        return;
    }
    println!("cargo:rustc-link-arg-bins=-Wl,-rpath,$ORIGIN/usd/lib");
    let built_against = match std::env::var("USD_ROOT") {
        Ok(root) => format!("{root}/lib"),
        Err(_) => format!("{}/dsolib", std::env::var("HFS").unwrap_or_else(|_| "/opt/hfs22.0.508".into())),
    };
    println!("cargo:rustc-link-arg-bins=-Wl,-rpath,{built_against}");
}
