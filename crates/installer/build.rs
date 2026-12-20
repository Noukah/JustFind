use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let release_dir = manifest_dir.join("..").join("..").join("target").join("release");
    let svc = release_dir.join("ntfs-index-service.exe");
    let ui = release_dir.join("desktop-search-ui.exe");

    println!("cargo:rerun-if-changed={}", svc.display());
    println!("cargo:rerun-if-changed={}", ui.display());

    assert!(
        svc.exists(),
        "Falta {}. Compila primero: cargo build -p ntfs-index-service --release",
        svc.display()
    );
    assert!(
        ui.exists(),
        "Falta {}. Compila primero: cargo build -p desktop-search-ui --release",
        ui.display()
    );

    // Embed native UAC requireAdministrator manifest so double-clicking prompts UAC automatically
    println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg=/MANIFESTUAC:level='requireAdministrator' uiAccess='false'");
}
