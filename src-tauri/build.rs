fn main() {
    // tauri-build 2.8 embeds the app manifest into every target, test binaries included
    // (compile_for_everything), so tests that link Tauri get the common-controls v6
    // dependency without any extra link args from this build script.
    tauri_build::build();
}
