fn main() {
    tauri_build::build();

    #[cfg(target_os = "macos")]
    {
        // screencapturekit crate uses Swift — link the Swift standard libraries
        // so the runtime can find swift_Concurrency at load time
        let xcode_path = std::process::Command::new("xcode-select")
            .arg("-p")
            .output()
            .expect("xcode-select failed")
            .stdout;
        let xcode_path = String::from_utf8(xcode_path)
            .expect("xcode-select output not utf8")
            .trim()
            .to_string();

        let swift_lib = format!(
            "{}/Toolchains/XcodeDefault.xctoolchain/usr/lib/swift/macosx",
            xcode_path
        );
        println!("cargo:rustc-link-search=native={swift_lib}");

        // Also check /usr/lib/swift for system Swift runtime
        println!("cargo:rustc-link-search=native=/usr/lib/swift");
    }
}
