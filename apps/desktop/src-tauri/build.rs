fn main() {
    tauri_build::build();

    #[cfg(target_os = "macos")]
    {
        // screencapturekit crate builds a Swift library that needs the Swift
        // runtime (swift_Concurrency, etc.) at load time. Add rpaths so dyld
        // can find them.
        let xcode_out = std::process::Command::new("xcode-select")
            .arg("-p")
            .output()
            .expect("xcode-select failed");
        let xcode_path = String::from_utf8(xcode_out.stdout)
            .expect("xcode-select output not utf8")
            .trim()
            .to_string();

        let toolchain_lib = format!(
            "{}/Toolchains/XcodeDefault.xctoolchain/usr/lib/swift/macosx",
            xcode_path
        );

        // Link search paths (compile time)
        println!("cargo:rustc-link-search=native={toolchain_lib}");
        println!("cargo:rustc-link-search=native=/usr/lib/swift");

        // Runtime rpaths so dyld can find Swift libraries
        println!("cargo:rustc-link-arg=-Wl,-rpath,{toolchain_lib}");
        println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");

        // Also add the CommandLineTools Swift path
        let clt_swift = format!("{}/usr/lib/swift/macosx", xcode_path);
        println!("cargo:rustc-link-search=native={clt_swift}");
        println!("cargo:rustc-link-arg=-Wl,-rpath,{clt_swift}");
    }
}
