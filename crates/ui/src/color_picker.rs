use desktop_search_ui::config::hsv_to_rgb;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap, ID2D1RenderTarget, D2D1_BITMAP_PROPERTIES,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

/// Cached Direct2D bitmaps for the Antigravity-style HSV color picker:
/// - 2D Saturation/Value square (`64x64`, 16 KB, regenerated only when hue changes)
/// - Horizontal Hue spectrum slider (`128x1`, 512 B, created once)
pub struct ColorPickerCache {
    sv_hue_key: u32,
    sv_bmp: Option<ID2D1Bitmap>,
    hue_bmp: Option<ID2D1Bitmap>,
    sv_round_key: u32,
    sv_round_bmp: Option<ID2D1Bitmap>,
    hue_round_bmp: Option<ID2D1Bitmap>,
}

impl Default for ColorPickerCache {
    fn default() -> Self {
        Self::new()
    }
}

impl ColorPickerCache {
    pub fn new() -> Self {
        Self {
            sv_hue_key: u32::MAX,
            sv_bmp: None,
            hue_bmp: None,
            sv_round_key: u32::MAX,
            sv_round_bmp: None,
            hue_round_bmp: None,
        }
    }

    pub fn hue_bitmap(&mut self, rt: &ID2D1RenderTarget) -> Option<ID2D1Bitmap> {
        if let Some(bmp) = &self.hue_bmp {
            return Some(bmp.clone());
        }
        const W: u32 = 128;
        let mut pixels = vec![0u8; (W * 4) as usize];
        for x in 0..W {
            let h = (x as f32 / (W - 1) as f32) * 360.0;
            let (r, g, b) = hsv_to_rgb(h, 1.0, 1.0);
            let i = (x * 4) as usize;
            pixels[i] = (b * 255.0).round() as u8;
            pixels[i + 1] = (g * 255.0).round() as u8;
            pixels[i + 2] = (r * 255.0).round() as u8;
            pixels[i + 3] = 255;
        }
        let bmp = create_bgra_bitmap(rt, W, 1, &pixels)?;
        self.hue_bmp = Some(bmp.clone());
        Some(bmp)
    }

    pub fn sv_bitmap(&mut self, rt: &ID2D1RenderTarget, hue: f32) -> Option<ID2D1Bitmap> {
        let key = (hue.rem_euclid(360.0) * 4.0).round() as u32;
        if self.sv_hue_key == key {
            if let Some(bmp) = &self.sv_bmp {
                return Some(bmp.clone());
            }
        }
        const W: u32 = 64;
        const H: u32 = 64;
        let mut pixels = vec![0u8; (W * H * 4) as usize];
        for y in 0..H {
            let v = 1.0 - (y as f32 / (H - 1) as f32);
            for x in 0..W {
                let s = x as f32 / (W - 1) as f32;
                let (r, g, b) = hsv_to_rgb(hue, s, v);
                let i = ((y * W + x) * 4) as usize;
                pixels[i] = (b * 255.0).round() as u8;
                pixels[i + 1] = (g * 255.0).round() as u8;
                pixels[i + 2] = (r * 255.0).round() as u8;
                pixels[i + 3] = 255;
            }
        }
        let bmp = create_bgra_bitmap(rt, W, H, &pixels)?;
        self.sv_hue_key = key;
        self.sv_bmp = Some(bmp.clone());
        Some(bmp)
    }

    pub fn hue_bitmap_rounded(&mut self, rt: &ID2D1RenderTarget) -> Option<ID2D1Bitmap> {
        if let Some(bmp) = &self.hue_round_bmp {
            return Some(bmp.clone());
        }
        const W: u32 = 232;
        const H: u32 = 20;
        const RAD: f32 = 7.0;
        let mut pixels = vec![0u8; (W * H * 4) as usize];
        for y in 0..H {
            for x in 0..W {
                let h = (x as f32 / (W - 1) as f32) * 360.0;
                let (r, g, b) = hsv_to_rgb(h, 1.0, 1.0);
                let a = corner_alpha(x as f32 + 0.5, y as f32 + 0.5, W as f32, H as f32, 0.0, RAD);
                let i = ((y * W + x) * 4) as usize;
                pixels[i] = (b * a * 255.0).round() as u8;
                pixels[i + 1] = (g * a * 255.0).round() as u8;
                pixels[i + 2] = (r * a * 255.0).round() as u8;
                pixels[i + 3] = (a * 255.0).round() as u8;
            }
        }
        let bmp = create_bgra_bitmap(rt, W, H, &pixels)?;
        self.hue_round_bmp = Some(bmp.clone());
        Some(bmp)
    }

    pub fn sv_bitmap_rounded(&mut self, rt: &ID2D1RenderTarget, hue: f32) -> Option<ID2D1Bitmap> {
        let key = (hue.rem_euclid(360.0) * 4.0).round() as u32;
        if self.sv_round_key == key {
            if let Some(bmp) = &self.sv_round_bmp {
                return Some(bmp.clone());
            }
        }
        const W: u32 = 128;
        const H: u32 = 96;
        const RAD: f32 = 6.0;
        let mut pixels = vec![0u8; (W * H * 4) as usize];
        for y in 0..H {
            let v = 1.0 - (y as f32 / (H - 1) as f32);
            for x in 0..W {
                let s = x as f32 / (W - 1) as f32;
                let (r, g, b) = hsv_to_rgb(hue, s, v);
                let a = corner_alpha(x as f32 + 0.5, y as f32 + 0.5, W as f32, H as f32, RAD, 0.0);
                let i = ((y * W + x) * 4) as usize;
                pixels[i] = (b * a * 255.0).round() as u8;
                pixels[i + 1] = (g * a * 255.0).round() as u8;
                pixels[i + 2] = (r * a * 255.0).round() as u8;
                pixels[i + 3] = (a * 255.0).round() as u8;
            }
        }
        let bmp = create_bgra_bitmap(rt, W, H, &pixels)?;
        self.sv_round_key = key;
        self.sv_round_bmp = Some(bmp.clone());
        Some(bmp)
    }
}

fn corner_alpha(px: f32, py: f32, w: f32, h: f32, r_top: f32, r_bot: f32) -> f32 {
    let dist_corner = |cx: f32, cy: f32, r: f32| -> f32 {
        let d = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt() - r;
        (0.5 - d).clamp(0.0, 1.0)
    };
    if r_top > 0.0 && px < r_top && py < r_top {
        return dist_corner(r_top, r_top, r_top);
    }
    if r_top > 0.0 && px > w - r_top && py < r_top {
        return dist_corner(w - r_top, r_top, r_top);
    }
    if r_bot > 0.0 && px < r_bot && py > h - r_bot {
        return dist_corner(r_bot, h - r_bot, r_bot);
    }
    if r_bot > 0.0 && px > w - r_bot && py > h - r_bot {
        return dist_corner(w - r_bot, h - r_bot, r_bot);
    }
    1.0
}

fn create_bgra_bitmap(
    rt: &ID2D1RenderTarget,
    w: u32,
    h: u32,
    pixels: &[u8],
) -> Option<ID2D1Bitmap> {
    let props = D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
    };
    unsafe {
        rt.CreateBitmap(
            D2D_SIZE_U {
                width: w,
                height: h,
            },
            Some(pixels.as_ptr() as *const _),
            w * 4,
            &props,
        )
        .ok()
    }
}
