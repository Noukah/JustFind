use std::env;
use std::fs;
use std::path::PathBuf;

fn push_res_entry(buf: &mut Vec<u8>, res_type: u16, res_id: u16, data: &[u8]) {
    buf.extend_from_slice(&(data.len() as u32).to_le_bytes());
    buf.extend_from_slice(&32u32.to_le_bytes());
    buf.extend_from_slice(&0xFFFFu16.to_le_bytes());
    buf.extend_from_slice(&res_type.to_le_bytes());
    buf.extend_from_slice(&0xFFFFu16.to_le_bytes());
    buf.extend_from_slice(&res_id.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.extend_from_slice(&0x1030u16.to_le_bytes());
    buf.extend_from_slice(&0x0409u16.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.extend_from_slice(data);
    while !buf.len().is_multiple_of(4) {
        buf.push(0);
    }
}

/// Converts a standard `.ico` file into a 32-bit Win32 `.res` file for resource ordinal `1`.
fn ico_to_win32_res(ico: &[u8]) -> Option<Vec<u8>> {
    if ico.len() < 6 {
        return None;
    }
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    if count == 0 || ico.len() < 6 + count * 16 {
        return None;
    }
    let mut res = Vec::new();
    push_res_entry(&mut res, 0, 0, &[]);

    let mut group = Vec::with_capacity(6 + count * 14);
    group.extend_from_slice(&ico[0..6]);

    for i in 0..count {
        let off = 6 + i * 16;
        let bytes_in_res = u32::from_le_bytes([
            ico[off + 8],
            ico[off + 9],
            ico[off + 10],
            ico[off + 11],
        ]) as usize;
        let img_offset = u32::from_le_bytes([
            ico[off + 12],
            ico[off + 13],
            ico[off + 14],
            ico[off + 15],
        ]) as usize;
        if img_offset + bytes_in_res > ico.len() {
            return None;
        }
        let icon_id = (i + 1) as u16;
        push_res_entry(&mut res, 3 /* RT_ICON */, icon_id, &ico[img_offset..img_offset + bytes_in_res]);
        group.extend_from_slice(&ico[off..off + 12]);
        group.extend_from_slice(&icon_id.to_le_bytes());
    }
    push_res_entry(&mut res, 14 /* RT_GROUP_ICON */, 1, &group);
    Some(res)
}

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let repo_root = manifest_dir.join("..").join("..");
    let release_dir = repo_root.join("target").join("release");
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

    let ico_path = repo_root.join("assets").join("app-icons").join("justfind.ico");
    println!("cargo:rerun-if-changed={}", ico_path.display());
    if let Ok(ico_bytes) = fs::read(&ico_path) {
        if let Some(res_bytes) = ico_to_win32_res(&ico_bytes) {
            let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
            let res_path = out_dir.join("justfind_setup_icon.res");
            fs::write(&res_path, res_bytes).unwrap();
            println!("cargo:rustc-link-arg={}", res_path.display());
        }
    }

    // Embed native UAC requireAdministrator manifest so double-clicking prompts UAC automatically
    println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg=/MANIFESTUAC:level='requireAdministrator' uiAccess='false'");
}
