fn main() {
    let config = slint_build::CompilerConfiguration::new().with_style("fluent-dark".into());
    slint_build::compile_with_config("ui/app-window.slint", config).expect("Slint UI must compile");

    embed_windows_resources();
}

/// Embeds the app icon and version info into `devnotes.exe`.
#[cfg(windows)]
fn embed_windows_resources() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    println!("cargo:rerun-if-changed=assets/icons/app.ico");
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/icons/app.ico")
        .set("ProductName", "DevNotes")
        .set("FileDescription", "DevNotes")
        .set("InternalName", "devnotes");
    res.compile().expect("Windows resources must compile");
}

#[cfg(not(windows))]
fn embed_windows_resources() {}
