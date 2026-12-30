fn main() {
    let config = slint_build::CompilerConfiguration::new().with_style("fluent-dark".into());
    slint_build::compile_with_config("ui/app.slint", config).expect("the UI compiles");
    #[cfg(windows)]
    describe();
}

/// Gives the program its icon and version.
#[cfg(windows)]
fn describe() {
    let macros = [
        concat!("VERSION_MAJOR=", env!("CARGO_PKG_VERSION_MAJOR")),
        concat!("VERSION_MINOR=", env!("CARGO_PKG_VERSION_MINOR")),
        concat!("VERSION_PATCH=", env!("CARGO_PKG_VERSION_PATCH")),
        concat!("VERSION_TEXT=\"", env!("CARGO_PKG_VERSION"), "\""),
    ];
    println!("cargo::rerun-if-changed=../../packaging/windows/kokum.ico");
    embed_resource::compile("../../packaging/windows/kokum.rc", macros)
        .manifest_required()
        .expect("the icon and version compile");
}
