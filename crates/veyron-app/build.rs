//! Compiles `res/veyron.rc` (icon, version information, manifest) with the
//! Windows SDK's rc.exe and links it into veyron.exe. Without the SDK the
//! build still succeeds, only without the embedded icon and manifest.

use std::path::{Path, PathBuf};

fn find_rc() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("RC").map(PathBuf::from).filter(|p| p.exists()) {
        return Some(p);
    }
    let root = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut versions: Vec<PathBuf> = std::fs::read_dir(root).ok()?.flatten().map(|e| e.path()).filter(|p| p.join(r"x64\rc.exe").exists()).collect();
    versions.sort();
    versions.pop().map(|v| v.join(r"x64\rc.exe"))
}

fn main() {
    println!("cargo:rerun-if-changed=res/veyron.rc");
    println!("cargo:rerun-if-changed=res/veyron.manifest");
    println!("cargo:rerun-if-changed=../../assets/veyron.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let Some(rc) = find_rc() else {
        println!("cargo:warning=rc.exe not found: veyron.exe is built without its icon and manifest");
        return;
    };
    // The version shown in Explorer and Settings > Apps, from Cargo.toml, so a
    // release only bumps one place.
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap_or_default());
    let v = |k: &str| std::env::var(k).ok().and_then(|s| s.parse::<u16>().ok()).unwrap_or(0);
    let header = format!(
        "#define VEYRON_VER_NUM {},{},{},0\n#define VEYRON_VER_STR \"{}\"\n",
        v("CARGO_PKG_VERSION_MAJOR"),
        v("CARGO_PKG_VERSION_MINOR"),
        v("CARGO_PKG_VERSION_PATCH"),
        std::env::var("CARGO_PKG_VERSION").unwrap_or_default()
    );
    if std::fs::write(out_dir.join("version.h"), header).is_err() {
        println!("cargo:warning=could not write version.h");
        return;
    }
    let out = out_dir.join("veyron.res");
    let status = std::process::Command::new(rc).args(["/nologo", "/i"]).arg(&out_dir).arg("/fo").arg(&out).arg("veyron.rc").current_dir("res").status();
    match status {
        Ok(s) if s.success() => println!("cargo:rustc-link-arg-bins={}", out.display()),
        _ => println!("cargo:warning=rc.exe failed: veyron.exe is built without its icon and manifest"),
    }
}
