// src-tauri/build.rs
fn main() {
    tauri_build::build();

    // A test that starts Tauri's mock app pulls in Windows dialog code that only exists in Common Controls v6.
    // The app gets that from its manifest; the unit-test program needs the same, or it cannot even start.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rustc-link-arg=/MANIFEST");
        println!(
            "cargo:rustc-link-arg=/MANIFESTDEPENDENCY:type='win32' name='Microsoft.Windows.Common-Controls' version='6.0.0.0' processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'"
        );
    }
}
