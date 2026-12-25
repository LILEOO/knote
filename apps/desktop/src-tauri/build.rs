#[cfg(target_os = "macos")]
fn newest_mtime(path: &std::path::Path) -> Option<std::time::SystemTime> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.is_file() {
        return meta.modified().ok();
    }
    let mut newest = meta.modified().ok();
    if let Ok(entries) = std::fs::read_dir(path) {
        for entry in entries.flatten() {
            if let Some(child_time) = newest_mtime(&entry.path()) {
                newest = Some(match newest {
                    Some(prev) => prev.max(child_time),
                    None => child_time,
                });
            }
        }
    }
    newest
}

#[cfg(target_os = "macos")]
fn ensure_audio_capture_sidecar() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::process::Command;

    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let package_dir = manifest_dir.join("../../../sidecars/audio-capture");
    let target = std::env::var("TARGET").unwrap_or_else(|_| "aarch64-apple-darwin".into());
    let dest_dir = manifest_dir.join("binaries");
    let dest_bin = dest_dir.join(format!("knote-audio-capture-{target}"));
    let built_bin = package_dir.join(".build/release/knote-audio-capture");

    let pkg_swift = package_dir.join("Package.swift");
    let sources_dir = package_dir.join("Sources");
    println!("cargo:rerun-if-changed={}", pkg_swift.display());
    println!("cargo:rerun-if-changed={}", sources_dir.display());

    let built_mtime = fs::metadata(&built_bin).and_then(|m| m.modified()).ok();
    let newest_src = newest_mtime(&pkg_swift).max(newest_mtime(&sources_dir));
    let needs_build = match (built_mtime, newest_src) {
        (None, _) => true,
        (Some(bin_t), Some(src_t)) => src_t > bin_t,
        (Some(_), None) => false,
    };

    if needs_build {
        let output = Command::new("swift")
            .args(["build", "-c", "release", "--package-path"])
            .arg(&package_dir)
            .output()
            .expect("failed to invoke swift to build knote-audio-capture sidecar");
        if !output.status.success() {
            panic!(
                "swift build failed for sidecars/audio-capture:\nstdout:\n{}\nstderr:\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }

    fs::create_dir_all(&dest_dir).expect("failed to create src-tauri/binaries directory");
    let dest_mtime = fs::metadata(&dest_bin).and_then(|m| m.modified()).ok();
    let src_mtime = fs::metadata(&built_bin).and_then(|m| m.modified()).ok();
    if dest_mtime.is_none() || src_mtime > dest_mtime {
        fs::copy(&built_bin, &dest_bin).expect("failed to copy knote-audio-capture sidecar");
        let mut perms = fs::metadata(&dest_bin)
            .expect("failed to stat copied sidecar")
            .permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&dest_bin, perms).expect("failed to chmod copied sidecar");
    }
}

#[cfg(not(target_os = "macos"))]
fn ensure_audio_capture_sidecar() {}

fn main() {
    ensure_audio_capture_sidecar();
    tauri_build::build();
}
