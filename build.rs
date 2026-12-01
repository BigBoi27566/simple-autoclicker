use std::env;
use std::path::PathBuf;
use std::process::Command;

fn find_rc() -> Option<PathBuf> {
    if let Ok(p) = env::var("RC") {
        let pb = PathBuf::from(p);
        if pb.exists() {
            return Some(pb);
        }
    }
    let kits = PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut dirs: Vec<_> = std::fs::read_dir(kits)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path().join("x64").join("rc.exe"))
        .filter(|p| p.exists())
        .collect();
    dirs.sort();
    dirs.pop()
}

fn main() {
    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=icon.ico");
    let Some(rc) = find_rc() else {
        println!("cargo:warning=rc.exe not found; building without embedded icon resource");
        return;
    };
    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("app.res");
    let status = Command::new(rc)
        .args(["/nologo", "/fo"])
        .arg(&out)
        .arg("app.rc")
        .status()
        .expect("failed to run rc.exe");
    assert!(status.success(), "rc.exe failed");
    println!("cargo:rustc-link-arg-bins={}", out.display());
}
