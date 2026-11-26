fn main() {
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-changed=../../../Resources/AppIcon.ico");

    #[cfg(windows)]
    embed_windows_resources();
}

#[cfg(windows)]
fn embed_windows_resources() {
    use std::path::Path;

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let mut res = winresource::WindowsResource::new();
    res.set("ProductName", "MiniShot");
    res.set("FileDescription", "MiniShot");
    res.set("OriginalFilename", "MiniShot.exe");
    res.set("InternalName", "MiniShot");
    res.set_manifest_file("app.manifest");

    let icon_path = Path::new("../../../Resources/AppIcon.ico");
    if icon_path.exists() {
        res.set_icon(icon_path.to_string_lossy().as_ref());
    }

    if let Err(err) = res.compile() {
        panic!("failed to compile Windows resources: {err}");
    }
}
