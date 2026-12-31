use std::env::var_os;

fn main() {
    // The one place that decides it; everything else asks for `phone`.
    println!("cargo::rustc-check-cfg=cfg(phone)");
    let phone = var_os("CARGO_FEATURE_PHONE").is_some()
        || var_os("CARGO_CFG_TARGET_OS").is_some_and(|system| system == "android");
    if phone {
        println!("cargo::rustc-cfg=phone");
    }
    let config = slint_build::CompilerConfiguration::new().with_style("fluent-dark".into());
    let ui = if phone { "ui/phone.slint" } else { "ui/app.slint" };
    slint_build::compile_with_config(ui, config).expect("the UI compiles");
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
