// Embeds the app icon, version info and manifest (DPI awareness, modern controls).
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=assets/app.manifest");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico")
            .set_manifest_file("assets/app.manifest")
            .set("ProductName", "Rusty Taskbar")
            .set("FileDescription", "Rusty Taskbar")
            .set("LegalCopyright", "MIT");
        res.compile().expect("failed to embed Windows resources");
    }
}
