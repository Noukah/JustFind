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

/// Converts a pixmap into straight RGBA (white with alpha) for `tray_icon::Icon::from_rgba`.
fn to_white_rgba_straight(pixmap: &tiny_skia::Pixmap) -> Vec<u8> {
    let mut out = Vec::with_capacity(pixmap.data().len());
    for px in pixmap.data().as_chunks::<4>().0 {
        let a = px[3];
        if a == 0 {
            out.extend_from_slice(&[0, 0, 0, 0]);
        } else {
            out.extend_from_slice(&[255, 255, 255, a]);
        }
    }
    out
}

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let icons_dir = manifest_dir.join("..").join("..").join("assets").join("ui-icons");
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

        if *name == "search" {
            let pm32 = rasterize_svg(&clean, 32);
            let rgba = to_white_rgba_straight(&pm32);
            fs::write(out_dir.join("tray_32.rgba"), rgba).unwrap();
        }
    }
}
