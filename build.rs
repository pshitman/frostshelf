// Embeds app.manifest: a layered child window (needed behind the icons on Windows 11)
// is only allowed for programs that declare Windows 8 or later.
fn main() {
    println!("cargo:rerun-if-changed=app.manifest");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu") {
        let out = std::env::var("OUT_DIR").unwrap();
        let (rc, object) = (format!("{out}/app.rc"), format!("{out}/app.o"));
        let manifest = format!("{}/app.manifest", std::env::var("CARGO_MANIFEST_DIR").unwrap());
        std::fs::write(&rc, format!("1 24 \"{manifest}\"\n")).unwrap();
        let ok = std::process::Command::new("x86_64-w64-mingw32-windres").args([&rc, &object]).status();
        assert!(ok.is_ok_and(|s| s.success()), "windres failed");
        println!("cargo:rustc-link-arg-bins={object}");
    }
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let manifest = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("app.manifest");
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}", manifest.display());
    }
}
