#[path = "../../scripts/macos-link-runtime.rs"]
mod macos_link_runtime;
mod officecli;

fn main() {
    // The webview assets are embedded from `frontend/dist`. Cargo does not
    // watch that directory, so `npm run build` alone left the PREVIOUS binary
    // in place and the app kept serving the old UI until an unrelated edit
    // forced a recompile.
    println!("cargo:rerun-if-changed=frontend/dist");
    // tauri_build only watches the Tauri config and resources, so a change to
    // the sibling Info.plist alone would leave its embedded copy stale.
    println!("cargo:rerun-if-changed=Info.plist");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        pkg_config::Config::new()
            .atleast_version("0.6")
            .probe("gtk-layer-shell-0")
            .expect("Wayland overlays require gtk-layer-shell development files");
    }
    macos_link_runtime::link_compiler_rt_on_macos();
    officecli::prepare().expect("prepare the bundled OfficeCLI executable");
    // Tauri CLI bundles the executables staged by its pre-build hook. Cargo
    // builds the same binaries in the output directory. Do not let tauri-build
    // replace a newly built daemon with an older bundle, or make cargo check
    // and tests require generated executables in a clean checkout.
    let config = std::env::var("TAURI_CONFIG").ok();
    let mut overlay: serde_json::Value = config
        .as_ref()
        .map(|s| serde_json::from_str(s).expect("TAURI_CONFIG"))
        .unwrap_or_else(|| serde_json::json!({}));
    overlay["bundle"]["externalBin"] =
        if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
            serde_json::json!([])
        } else {
            serde_json::json!(["binaries/husk-officecli"])
        };
    std::env::set_var("TAURI_CONFIG", overlay.to_string());
    tauri_build::build();
    match config {
        Some(original) => std::env::set_var("TAURI_CONFIG", original),
        None => std::env::remove_var("TAURI_CONFIG"),
    }
}
