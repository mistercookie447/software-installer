fn main() {
    println!("cargo:rerun-if-changed=programs.json");
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-changed=icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut r = winresource::WindowsResource::new();
        r.set_icon("icon.ico").set_manifest_file("app.manifest").set_language(0x0409);
        r.set("FileDescription", "Software Installer").set("ProductName", "Software Installer");
        r.compile().unwrap();
    }
}
