#[path = "../../scripts/macos-link-runtime.rs"]
mod macos_link_runtime;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var_os("CARGO_FEATURE_SEMANTIC").is_some() {
        macos_link_runtime::link_compiler_rt_on_macos();
        if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos")
            && std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("x86_64")
        {
            // Tauri adds this search path to the GUI, but Core is a separate
            // executable. Intel packages ship ONNX Runtime in Frameworks.
            println!(
                "cargo:rustc-link-arg-bin=husk-core=-Wl,-rpath,@executable_path/../Frameworks"
            );
        }
    }
}
