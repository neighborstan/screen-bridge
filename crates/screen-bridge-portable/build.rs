use std::env;

fn main() {
    println!("cargo:rerun-if-changed=portable.rc");
    println!("cargo:rerun-if-changed=../../installer/assets/screenbridge.ico");
    println!("cargo:rerun-if-env-changed=SCREENBRIDGE_PORTABLE_PAYLOAD");
    println!("cargo:rustc-check-cfg=cfg(bundled)");
    if let Some(path) = env::var_os("SCREENBRIDGE_PORTABLE_PAYLOAD") {
        println!("cargo:rerun-if-changed={}", path.to_string_lossy());
        println!("cargo:rustc-cfg=bundled");
    }

    // У Windows версия файла хранится как четыре числа. Строка также
    // сохраняет суффикс предварительной версии из Cargo.
    let version = [
        concat!("SB_MAJOR=", env!("CARGO_PKG_VERSION_MAJOR")),
        concat!("SB_MINOR=", env!("CARGO_PKG_VERSION_MINOR")),
        concat!("SB_PATCH=", env!("CARGO_PKG_VERSION_PATCH")),
        concat!("SB_VERSION=\"", env!("CARGO_PKG_VERSION"), "\""),
    ];
    embed_resource::compile("portable.rc", version)
        .manifest_required()
        .expect("не удалось собрать ресурсы ScreenBridge через Windows SDK");
}
