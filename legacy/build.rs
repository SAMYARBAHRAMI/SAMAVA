fn main() {
    // Embed the app icon + version metadata into Samava.exe on Windows.
    // NOTE: check the *target* OS at runtime, not #[cfg(windows)] — build
    // scripts run on the host, so cfg(windows) is false when cross-compiling
    // from Linux/macOS and the exe would ship with no icon/version resource.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/samava.ico");
        res.set("ProductName", "Samava");
        res.set(
            "FileDescription",
            "Samava — offline music player. Your music. Your sound. Offline.",
        );
        res.set("CompanyName", "SAMYARBAHRAMI");
        res.set("LegalCopyright", "Copyright (c) SAMYARBAHRAMI");
        if let Err(e) = res.compile() {
            // Icon/metadata are polish, not a reason to fail the build.
            println!("cargo:warning=winresource failed: {e}");
        }
    }
    println!("cargo:rerun-if-changed=assets/samava.ico");
}
