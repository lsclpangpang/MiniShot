use std::path::Path;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-changed=../../../Resources/AppIcon.ico");
    println!("cargo:rerun-if-changed=../../../VERSION");
    println!("cargo:rerun-if-env-changed=MINISHOT_VERSION");
    println!("cargo:rerun-if-env-changed=MINISHOT_BUILD_COMMIT");
    if Path::new("../../../.git/HEAD").exists() {
        println!("cargo:rerun-if-changed=../../../.git/HEAD");
    }

    let version = resolve_version();
    let commit = resolve_commit();
    println!("cargo:rustc-env=MINISHOT_APP_VERSION={version}");
    println!("cargo:rustc-env=MINISHOT_APP_COMMIT={commit}");

    #[cfg(windows)]
    embed_windows_resources(&version, &commit);
}

fn resolve_version() -> String {
    if let Ok(v) = std::env::var("MINISHOT_VERSION") {
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            return trimmed.trim_start_matches('v').to_string();
        }
    }
    if let Ok(raw) = std::fs::read_to_string("../../../VERSION") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return trimmed.trim_start_matches('v').to_string();
        }
    }
    env!("CARGO_PKG_VERSION").to_string()
}

fn resolve_commit() -> String {
    match std::env::var("MINISHOT_BUILD_COMMIT") {
        Ok(val) => val.trim().to_string(),
        Err(_) => Command::new("git")
            .args(["rev-parse", "--short=7", "HEAD"])
            .output()
            .ok()
            .filter(|out| out.status.success())
            .and_then(|out| String::from_utf8(out.stdout).ok())
            .map(|s| s.trim().to_string())
            .unwrap_or_default(),
    }
}

#[cfg(windows)]
fn embed_windows_resources(version: &str, commit: &str) {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let display_version = if commit.is_empty() {
        version.to_string()
    } else {
        format!("{version}+{commit}")
    };

    let mut res = winresource::WindowsResource::new();
    res.set("ProductName", "MiniShot");
    res.set("FileDescription", "MiniShot");
    res.set("OriginalFilename", "MiniShot.exe");
    res.set("InternalName", "MiniShot");
    res.set("FileVersion", version);
    res.set("ProductVersion", &display_version);
    res.set_manifest_file("app.manifest");

    let icon_path = Path::new("../../../Resources/AppIcon.ico");
    if icon_path.exists() {
        res.set_icon(icon_path.to_string_lossy().as_ref());
    }

    if let Err(err) = res.compile() {
        panic!("failed to compile Windows resources: {err}");
    }
}
