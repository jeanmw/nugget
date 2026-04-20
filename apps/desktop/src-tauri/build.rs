fn main() {
    tauri_build::build();
    build_swift_audio_helper();
}

/// Compile the ScreenCaptureKit Swift helper on macOS hosts and stage it in
/// `src-tauri/binaries/` so Tauri's `externalBin` bundler can pick it up.
///
/// Runs during `cargo build` / `tauri dev` / `tauri build`. Skipped silently
/// on Windows and Linux. If `swift` is not installed, emits a warning and
/// continues — the app falls back to mic-only mono + diarization.
fn build_swift_audio_helper() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "macos" {
        return;
    }

    // CARGO_MANIFEST_DIR is always the absolute path to src-tauri/ — correct
    // regardless of where on disk the repo is cloned.
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set");
    let manifest_dir = std::path::Path::new(&manifest_dir);
    let helper_dir = manifest_dir.join("helpers/audio-capture");

    // Re-run only when the Swift source or package manifest changes.
    println!(
        "cargo:rerun-if-changed={}",
        helper_dir.join("Sources/main.swift").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        helper_dir.join("Package.swift").display()
    );

    let result = std::process::Command::new("swift")
        .args(["build", "-c", "release"])
        .current_dir(&helper_dir)
        .output();

    let out = match result {
        Ok(o) => o,
        Err(e) => {
            println!(
                "cargo:warning=swift not found — system audio capture will be disabled: {e}"
            );
            return;
        }
    };

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        println!(
            "cargo:warning=swift build failed — system audio capture will be disabled:\n{stderr}"
        );
        return;
    }

    // Swift Package Manager always puts the release binary at
    // <helper_dir>/.build/release/<target-name> when built from helper_dir.
    let built = helper_dir.join(".build/release/discovery-audio-capture");

    // Tauri externalBin expects binaries/<name>-<target-triple> relative to src-tauri/.
    let target = std::env::var("TARGET").unwrap_or_else(|_| "aarch64-apple-darwin".into());
    let dest_dir = manifest_dir.join("binaries");
    if let Err(e) = std::fs::create_dir_all(&dest_dir) {
        println!("cargo:warning=Could not create binaries/ dir: {e}");
        return;
    }
    let dest = dest_dir.join(format!("discovery-audio-capture-{target}"));
    if let Err(e) = std::fs::copy(&built, &dest) {
        println!("cargo:warning=Failed to stage Swift helper binary: {e}");
    }
}
