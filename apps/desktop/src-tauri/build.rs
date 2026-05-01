fn main() {
    build_swift_audio_helper();
    tauri_build::build();
}

/// Compile the ScreenCaptureKit Swift helper on macOS hosts and stage it in
/// `src-tauri/binaries/` so Tauri's `externalBin` bundler can pick it up.
///
/// Always emits a universal fat binary (arm64 + x86_64) so the same staged
/// file works whether cargo is invoked for a single arch (`tauri dev` on
/// Apple Silicon) or for both archs of a `tauri build --target
/// universal-apple-darwin` release. Otherwise an Intel Mac running a
/// universal DMG would crash at `Bad CPU type in executable` when Tauri
/// tried to launch a Swift helper that was arm64-only.
///
/// Skipped silently on Windows and Linux. If `swift` is not installed,
/// emits a warning and continues — the app falls back to mic-only mono +
/// diarization.
fn build_swift_audio_helper() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "macos" {
        return;
    }

    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set");
    let manifest_dir = std::path::Path::new(&manifest_dir);
    let helper_dir = manifest_dir.join("helpers/audio-capture");

    println!(
        "cargo:rerun-if-changed={}",
        helper_dir.join("Sources/main.swift").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        helper_dir.join("Package.swift").display()
    );

    // SPM's `--arch arm64 --arch x86_64` produces a single fat binary in
    // one pass (output under .build/apple/Products/Release/). Available
    // since Swift 5.3; every macOS toolchain we support ships ≥ that.
    let result = std::process::Command::new("swift")
        .args([
            "build",
            "-c",
            "release",
            "--arch",
            "arm64",
            "--arch",
            "x86_64",
        ])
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
            "cargo:warning=swift universal build failed — system audio capture will be disabled:\n{stderr}"
        );
        return;
    }

    // Universal-binary output path. SPM puts fat binaries under
    // .build/apple/Products/Release/<name> (vs. single-arch builds at
    // .build/release/<name>). We never fall back to the single-arch
    // path here — if --arch failed, system audio is already disabled
    // by the !status.success() branch above.
    let built = helper_dir.join(".build/apple/Products/Release/nugget-audio-capture");
    if !built.exists() {
        println!(
            "cargo:warning=swift build succeeded but {} is missing — system audio capture will be disabled",
            built.display()
        );
        return;
    }

    // Tauri externalBin expects binaries/<name>-<target-triple> relative to src-tauri/.
    // The TARGET cargo passes is the rustc triple — for universal mac builds Tauri
    // invokes cargo twice (once per arch); we stage the same fat binary under whichever
    // triple is current, since it's universal in both cases. We also stage it under
    // `universal-apple-darwin` because Tauri's universal-darwin bundler resolves
    // externalBin against the universal triple, not the per-arch ones it used during
    // cargo invocations.
    let target = std::env::var("TARGET").unwrap_or_else(|_| "aarch64-apple-darwin".into());
    let dest_dir = manifest_dir.join("binaries");
    if let Err(e) = std::fs::create_dir_all(&dest_dir) {
        println!("cargo:warning=Could not create binaries/ dir: {e}");
        return;
    }
    for triple in [target.as_str(), "universal-apple-darwin"] {
        let dest = dest_dir.join(format!("nugget-audio-capture-{triple}"));
        if let Err(e) = std::fs::copy(&built, &dest) {
            println!(
                "cargo:warning=Failed to stage Swift helper binary at {}: {e}",
                dest.display()
            );
        }
    }
}
