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

    embed_resource::compile("portable.rc", embed_resource::NONE)
        .manifest_required()
        .expect("не удалось собрать ресурсы ScreenBridge через Windows SDK");
}
