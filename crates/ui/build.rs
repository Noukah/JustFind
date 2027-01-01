use std::env;
use std::fs;
use std::path::PathBuf;

const ICONS: &[(&str, &str)] = &[
    ("close", "close-fill.svg"),
    ("search", "magnifying-glass-bold.svg"),
    ("more", "more-2-line.svg"),
    ("arrow_up", "arrow-up-s-line.svg"),
    ("arrow_down", "arrow-down-s-line.svg"),
    ("arrow_right", "arrow-right-s-line.svg"),
    ("palette", "palette-bold.svg"),
    ("globe", "globe-simple-bold.svg"),
    ("shortcuts", "scissors-2-fill.svg"),
    ("plus", "plus-bold.svg"),
    ("moon_outline", "moon-bold.svg"),
    ("moon_fill", "moon-fill.svg"),
    ("sun_outline", "sun-bold.svg"),
    ("sun_fill", "sun-fill.svg"),
    ("desktop_outline", "ic_fluent_desktop_24_regular.svg"),
    ("desktop_fill", "ic_fluent_desktop_24_filled.svg"),
    ("bookmark", "bookmark.svg"),
    ("trash", "trash.svg"),
    ("checkmark", "checkmark.svg"),
    ("return_back", "return-down-back.svg"),
    ("news", "ic_fluent_news_24_filled.svg"),
];

fn sanitize_svg(raw: &str) -> String {
    // Strip DarkReader inline style/data attributes and normalize fills/strokes to white
    let mut s = raw.replace("data-darkreader-inline-fill=\"\"", "");
    while let Some(start) = s.find("style=\"--darkreader") {
        if let Some(end) = s[start + 7..].find('"') {
            s.replace_range(start..start + 7 + end + 1, "");
        } else {
            break;
        }
    }
    s = s
        .replace("fill=\"#000000\"", "fill=\"#FFFFFF\"")
        .replace("fill=\"currentColor\"", "fill=\"#FFFFFF\"")
        .replace("stroke=\"currentColor\"", "stroke=\"#FFFFFF\"");
    s
}

fn rasterize_svg(svg_str: &str, size: u32) -> tiny_skia::Pixmap {
    let opt = resvg::usvg::Options::default();
    let tree = resvg::usvg::Tree::from_str(svg_str, &opt).expect("valid svg");
    let mut pixmap = tiny_skia::Pixmap::new(size, size).expect("pixmap");
    let vb = tree.size();
    let sx = size as f32 / vb.width().max(1.0);
    let sy = size as f32 / vb.height().max(1.0);
    let scale = sx.min(sy);
    let tx = (size as f32 - vb.width() * scale) * 0.5;
    let ty = (size as f32 - vb.height() * scale) * 0.5;
    let transform = tiny_skia::Transform::from_scale(scale, scale).post_translate(tx, ty);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    pixmap
}

/// Converts a pixmap into premultiplied BGRA (tinted to `rgb` with alpha) for Direct2D.
fn to_tinted_bgra_premul(pixmap: &tiny_skia::Pixmap, r: u8, g: u8, b: u8) -> Vec<u8> {
    let mut out = Vec::with_capacity(pixmap.data().len());
    for px in pixmap.data().as_chunks::<4>().0 {
        let a = px[3] as u16;
        out.extend_from_slice(&[
            ((b as u16 * a) / 255) as u8,
            ((g as u16 * a) / 255) as u8,
            ((r as u16 * a) / 255) as u8,
            a as u8,
        ]);
    }
    out
}

/// Converts a premultiplied `tiny_skia::Pixmap` into straight RGBA preserving full original colors.
fn to_color_rgba_straight(pixmap: &tiny_skia::Pixmap) -> Vec<u8> {
    let mut out = Vec::with_capacity(pixmap.data().len());
    for px in pixmap.data().as_chunks::<4>().0 {
        let a = px[3];
        if a == 0 {
            out.extend_from_slice(&[0, 0, 0, 0]);
        } else if a == 255 {
            out.extend_from_slice(&[px[0], px[1], px[2], 255]);
        } else {
            let af = a as f32 / 255.0;
            let r = (px[0] as f32 / af).round().clamp(0.0, 255.0) as u8;
            let g = (px[1] as f32 / af).round().clamp(0.0, 255.0) as u8;
            let b = (px[2] as f32 / af).round().clamp(0.0, 255.0) as u8;
            out.extend_from_slice(&[r, g, b, a]);
        }
    }
    out
}

fn push_res_entry(buf: &mut Vec<u8>, res_type: u16, res_id: u16, data: &[u8]) {
    buf.extend_from_slice(&(data.len() as u32).to_le_bytes());
    buf.extend_from_slice(&32u32.to_le_bytes()); // HeaderSize
    buf.extend_from_slice(&0xFFFFu16.to_le_bytes());
    buf.extend_from_slice(&res_type.to_le_bytes());
    buf.extend_from_slice(&0xFFFFu16.to_le_bytes());
    buf.extend_from_slice(&res_id.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    buf.extend_from_slice(&0x1030u16.to_le_bytes()); // MOVEABLE | PURE | DISCARDABLE
    buf.extend_from_slice(&0x0409u16.to_le_bytes()); // LanguageId (en-US)
    buf.extend_from_slice(&0u32.to_le_bytes()); // Version
    buf.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    buf.extend_from_slice(data);
    while !buf.len().is_multiple_of(4) {
        buf.push(0);
    }
}

/// Builds a standard 32-bit Win32 `.res` file containing `RT_ICON` (3) and `RT_GROUP_ICON` (14)
/// for resource ordinal `1`, using PNG-compressed frames (16..256 px).
fn build_win32_icon_res(frames: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut res = Vec::new();
    // Empty 32-byte header identifying a 32-bit .res file
    push_res_entry(&mut res, 0, 0, &[]);

    let mut group = Vec::with_capacity(6 + frames.len() * 14);
    group.extend_from_slice(&0u16.to_le_bytes()); // idReserved
    group.extend_from_slice(&1u16.to_le_bytes()); // idType = ICON
    group.extend_from_slice(&(frames.len() as u16).to_le_bytes());

    for (idx, (sz, png)) in frames.iter().enumerate() {
        let icon_id = (idx + 1) as u16;
        push_res_entry(&mut res, 3 /* RT_ICON */, icon_id, png);
        let dim = if *sz >= 256 { 0u8 } else { *sz as u8 };
        group.push(dim); // bWidth
        group.push(dim); // bHeight
        group.push(0); // bColorCount
        group.push(0); // bReserved
        group.extend_from_slice(&1u16.to_le_bytes()); // wPlanes
        group.extend_from_slice(&32u16.to_le_bytes()); // wBitCount
        group.extend_from_slice(&(png.len() as u32).to_le_bytes());
        group.extend_from_slice(&icon_id.to_le_bytes());
    }
    push_res_entry(&mut res, 14 /* RT_GROUP_ICON */, 1, &group);
    res
}

fn build_ico(frames: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut ico = Vec::new();
    ico.extend_from_slice(&0u16.to_le_bytes()); // idReserved
    ico.extend_from_slice(&1u16.to_le_bytes()); // idType = ICON
    ico.extend_from_slice(&(frames.len() as u16).to_le_bytes());
    let mut offset = (6 + frames.len() * 16) as u32;
    for (sz, png) in frames {
        let dim = if *sz >= 256 { 0u8 } else { *sz as u8 };
        ico.push(dim);
        ico.push(dim);
        ico.push(0);
        ico.push(0);
        ico.extend_from_slice(&1u16.to_le_bytes());
        ico.extend_from_slice(&32u16.to_le_bytes());
        ico.extend_from_slice(&(png.len() as u32).to_le_bytes());
        ico.extend_from_slice(&offset.to_le_bytes());
        offset += png.len() as u32;
    }
    for (_, png) in frames {
        ico.extend_from_slice(png);
    }
    ico
}

fn write_if_changed(path: &std::path::Path, data: &[u8]) {
    if fs::read(path).ok().as_deref() == Some(data) {
        return;
    }
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(path, data);
}

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let repo_root = manifest_dir.join("..").join("..");
    let icons_dir = repo_root.join("assets").join("ui-icons");
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());

    for (name, file) in ICONS {
        let path = icons_dir.join(file);
        println!("cargo:rerun-if-changed={}", path.display());
        let raw = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
        let clean = sanitize_svg(&raw);

        for (suffix, sz) in [("1x", 30u32), ("2x", 60u32)] {
            let pm = rasterize_svg(&clean, sz);
            let bgra_w = to_tinted_bgra_premul(&pm, 255, 255, 255);
            fs::write(out_dir.join(format!("{name}_{suffix}.bgra")), bgra_w).unwrap();
            let bgra_d = to_tinted_bgra_premul(&pm, 28, 28, 30);
            fs::write(out_dir.join(format!("{name}_{suffix}_dark.bgra")), bgra_d).unwrap();
        }
    }

    // Official full-color JustFind app logo: tray icon (32x32 RGBA) + Win32 multi-size PE icon resource
    let logo_path = icons_dir.join("logojustfind.svg");
    println!("cargo:rerun-if-changed={}", logo_path.display());
    let logo_svg = fs::read_to_string(&logo_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", logo_path.display()));

    let tray_pm = rasterize_svg(&logo_svg, 32);
    fs::write(out_dir.join("tray_32.rgba"), to_color_rgba_straight(&tray_pm)).unwrap();

    let mut frames = Vec::new();
    for &sz in &[16u32, 24, 32, 48, 64, 256] {
        let pm = rasterize_svg(&logo_svg, sz);
        let png = pm.encode_png().expect("encode icon png");
        frames.push((sz, png));
    }

    // Sync canonical Windows .ico + Linux/macOS 512px PNG in assets/app-icons/
    let app_icons_dir = repo_root.join("assets").join("app-icons");
    write_if_changed(&app_icons_dir.join("justfind.ico"), &build_ico(&frames));
    let png_512 = rasterize_svg(&logo_svg, 512).encode_png().expect("encode 512 png");
    write_if_changed(&app_icons_dir.join("justfind-512.png"), &png_512);

    let res_bytes = build_win32_icon_res(&frames);
    let res_path = out_dir.join("justfind_app_icon.res");
    fs::write(&res_path, &res_bytes).unwrap();
    println!("cargo:rustc-link-arg-bin=desktop-search-ui={}", res_path.display());
}
