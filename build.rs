use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").unwrap() != "windows" {
        return;
    }
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap();
    let manifest_dir = env::var("CARGO_MANIFEST_DIR").unwrap();

    if target_env == "gnu" {
        // winres archives the resource object into a static lib on GNU targets.
        // GNU ld only pulls archive members that resolve an undefined symbol, and
        // nothing references the resource object, so it gets silently dropped and
        // the exe ends up with no .rsrc section. Compile with windres and link the
        // object directly instead, so it's always included.
        let icon_path = PathBuf::from(&manifest_dir).join("icon.ico");
        let out_dir = env::var("OUT_DIR").unwrap();
        let rc_path = PathBuf::from(&out_dir).join("resource.rc");
        fs::write(
            &rc_path,
            format!("1 ICON \"{}\"\n", icon_path.display().to_string().replace('\\', "\\\\")),
        )
        .unwrap();
        let obj_path = PathBuf::from(&out_dir).join("resource.o");
        let status = Command::new("windres")
            .arg(&rc_path)
            .arg(&obj_path)
            .status()
            .expect("failed to run windres (must be on PATH for GNU builds)");
        assert!(status.success(), "windres failed to compile icon resource");
        println!("cargo:rustc-link-arg-bins={}", obj_path.display());
    } else {
        let mut res = winres::WindowsResource::new();
        res.set_icon("icon.ico");
        res.compile().unwrap();
    }
}
