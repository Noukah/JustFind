use crate::icons::IconSet;
use crate::metadata::{format_size, MetadataCache};
use everything_core::ipc::{SortColumn, SortOrder};
use everything_ui::config::{parse_hex_rgba, AppConfig, LanguagePref, ThemePreset};
use everything_ui::i18n::Strings;
use everything_ui::state::{
    join_row_path, AppState, WindowMode, FLOATING_COMPACT_H, FLOATING_EXPANDED_H, FLOATING_W,
    MAIN_H, MAIN_W,
};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F,
    D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1DCRenderTarget, ID2D1Factory, ID2D1HwndRenderTarget,
    ID2D1RenderTarget, ID2D1SolidColorBrush, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_PROPERTIES, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_MEDIUM,
    DWRITE_FONT_WEIGHT_REGULAR, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_METRICS, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject,
    AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS,
    HBITMAP, HDC, HGDIOBJ,
};
use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, UpdateLayeredWindow, ULW_ALPHA};

pub const ROW_HEIGHT_MAIN: f32 = 32.0;
pub const ROW_HEIGHT_FLOAT: f32 = 42.0;

#[derive(Clone, Copy, Debug)]
pub struct RectF {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl RectF {
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }

    pub fn to_d2d(self) -> D2D_RECT_F {
        D2D_RECT_F {
            left: self.x,
            top: self.y,
            right: self.x + self.w,
            bottom: self.y + self.h,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HitTarget {
    None,
    MenuHeader(usize),
    MenuItem(usize, usize),
    BtnMore,
    BtnClear,
    SearchInput,
    ColHeader(SortColumn),
    ColDivider(usize), // 0 = Nombre|Ubicación, 1 = Ubicación|Fecha
    ResultRow(usize),
    ScrollbarTrack,
    ScrollbarThumb,
    ResizeGrip,
    OverlayBackdrop,
    OverlayPanel,
    SettingsTheme(ThemePreset),
    SettingsLang(LanguagePref),
    SettingsHotkey,
    SettingsToggleStartup,
    SettingsOpenFloating,
    SettingsClose,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ScrollbarMetrics {
    pub visible: bool,
    pub track_y: f32,
    pub track_h: f32,
    pub thumb_h: f32,
    pub max_offset: u64,
}

fn scroll_curve_exp(max_offset: u64) -> f64 {
    if max_offset <= 4_000 {
        return 1.0;
    }
    let t = ((max_offset as f64).ln() - 4_000.0_f64.ln())
        / (250_000.0_f64.ln() - 4_000.0_f64.ln());
    1.0 - 0.5 * t.clamp(0.0, 1.0)
}

impl ScrollbarMetrics {
    pub fn offset_to_frac(offset: u64, max_offset: u64) -> f32 {
        if max_offset == 0 {
            return 0.0;
        }
        let lin = (offset as f64 / max_offset as f64).clamp(0.0, 1.0);
        lin.powf(scroll_curve_exp(max_offset)) as f32
    }

    pub fn frac_to_offset(&self, frac: f32) -> u32 {
        if self.max_offset == 0 {
            return 0;
        }
        let f = (frac as f64).clamp(0.0, 1.0);
        let inv = 1.0 / scroll_curve_exp(self.max_offset);
        (f.powf(inv) * self.max_offset as f64)
            .round()
            .min(u32::MAX as f64) as u32
    }
}

struct LayeredSurface {
    mem_dc: HDC,
    dib: HBITMAP,
    old_bmp: HGDIOBJ,
    w_px: i32,
    max_h_px: i32,
}

impl Drop for LayeredSurface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.mem_dc, self.old_bmp);
            let _ = DeleteObject(self.dib);
            let _ = DeleteDC(self.mem_dc);
        }
    }
}

pub struct Renderer {
    d2d_factory: ID2D1Factory,
    dwrite: IDWriteFactory,
    pub target: ID2D1HwndRenderTarget,
    pub icons: IconSet,
    dc_target: Option<ID2D1DCRenderTarget>,
    dc_icons: Option<IconSet>,
    layered_surface: Option<LayeredSurface>,
    fmt_menu: IDWriteTextFormat,
    fmt_search_main: IDWriteTextFormat,
    fmt_search_float: IDWriteTextFormat,
    fmt_header: IDWriteTextFormat,
    fmt_row: IDWriteTextFormat,
    fmt_row_sub: IDWriteTextFormat,
    fmt_info: IDWriteTextFormat,
    pub hit_boxes: Vec<(RectF, HitTarget)>,
    pub scrollbar: ScrollbarMetrics,
    pub visible_rows: usize,
    pub table_x: f32,
    pub table_w: f32,
}

fn format_count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn color_f(hex: &str) -> D2D1_COLOR_F {
    let (r, g, b, a) = parse_hex_rgba(hex);
    D2D1_COLOR_F { r, g, b, a }
}

fn color_f_alpha(hex: &str, alpha_mul: f32) -> D2D1_COLOR_F {
    let (r, g, b, a) = parse_hex_rgba(hex);
    D2D1_COLOR_F {
        r,
        g,
        b,
        a: (a * alpha_mul).clamp(0.0, 1.0),
    }
}

fn make_format(
    dw: &IDWriteFactory,
    weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
    size: f32,
    vcenter: bool,
) -> windows::core::Result<IDWriteTextFormat> {
    unsafe {
        let fmt = dw.CreateTextFormat(
            w!("Segoe UI Variable Text"),
            None,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            PCWSTR(w!("es-MX").as_ptr()),
        )?;
        let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let trimming = DWRITE_TRIMMING {
            granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
            delimiter: 0,
            delimiterCount: 0,
        };
        let _ = fmt.SetTrimming(&trimming, None);
        if vcenter {
            let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }
        Ok(fmt)
    }
}

impl Renderer {
    pub fn new(hwnd: HWND, dpi: f32) -> windows::core::Result<Self> {
        unsafe {
            let d2d_factory: ID2D1Factory =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let mut rc = RECT::default();
            GetClientRect(hwnd, &mut rc)?;
            let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
                dpiX: dpi,
                dpiY: dpi,
                ..Default::default()
            };
            let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd,
                pixelSize: D2D_SIZE_U {
                    width: (rc.right - rc.left).max(1) as u32,
                    height: (rc.bottom - rc.top).max(1) as u32,
                },
                ..Default::default()
            };
            let target = d2d_factory.CreateHwndRenderTarget(&rt_props, &hwnd_props)?;
            let icons = IconSet::load(&target)?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;

            Ok(Self {
                d2d_factory,
                fmt_menu: make_format(&dwrite, DWRITE_FONT_WEIGHT_SEMI_BOLD, 14.0, true)?,
                fmt_search_main: make_format(&dwrite, DWRITE_FONT_WEIGHT_REGULAR, 19.0, true)?,
                fmt_search_float: make_format(&dwrite, DWRITE_FONT_WEIGHT_SEMI_BOLD, 18.0, true)?,
                fmt_header: make_format(&dwrite, DWRITE_FONT_WEIGHT_MEDIUM, 15.0, true)?,
                fmt_row: make_format(&dwrite, DWRITE_FONT_WEIGHT_REGULAR, 13.5, true)?,
                fmt_row_sub: make_format(&dwrite, DWRITE_FONT_WEIGHT_REGULAR, 12.0, true)?,
                fmt_info: make_format(&dwrite, DWRITE_FONT_WEIGHT_MEDIUM, 12.5, true)?,
                dwrite,
                target,
                icons,
                dc_target: None,
                dc_icons: None,
                layered_surface: None,
                hit_boxes: Vec::with_capacity(64),
                scrollbar: ScrollbarMetrics::default(),
                visible_rows: 14,
                table_x: 16.0,
                table_w: 785.0,
            })
        }
    }

    pub fn resize(&self, width_px: u32, height_px: u32, dpi: f32) {
        unsafe {
            self.target.SetDpi(dpi, dpi);
            let _ = self.target.Resize(&D2D_SIZE_U {
                width: width_px.max(1),
                height: height_px.max(1),
            });
        }
    }

    pub fn hit_test(&self, dip_x: f32, dip_y: f32) -> HitTarget {
        for (rect, target) in self.hit_boxes.iter().rev() {
            if rect.contains(dip_x, dip_y) {
                return *target;
            }
        }
        HitTarget::None
    }

    fn brush(&self, hex: &str) -> windows::core::Result<ID2D1SolidColorBrush> {
        unsafe { self.target.CreateSolidColorBrush(&color_f(hex), None) }
    }

    fn brush_alpha(&self, hex: &str, alpha: f32) -> windows::core::Result<ID2D1SolidColorBrush> {
        unsafe {
            self.target
                .CreateSolidColorBrush(&color_f_alpha(hex, alpha), None)
        }
    }

    fn measure_text_width(&self, text: &str, fmt: &IDWriteTextFormat, max_w: f32, h: f32) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            if let Ok(layout) = self.dwrite.CreateTextLayout(&wide, fmt, max_w, h) {
                let mut metrics = DWRITE_TEXT_METRICS::default();
                if layout.GetMetrics(&mut metrics).is_ok() {
                    return metrics.widthIncludingTrailingWhitespace.min(max_w);
                }
            }
        }
        0.0
    }

    fn draw_text(
        &self,
        text: &str,
        fmt: &IDWriteTextFormat,
        rect: RectF,
        brush: &ID2D1SolidColorBrush,
    ) {
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            self.target.DrawText(
                &wide,
                fmt,
                &rect.to_d2d(),
                brush,
                Default::default(),
                Default::default(),
            );
        }
    }

    fn draw_icon(&self, bmp: &ID2D1Bitmap, rect: RectF, opacity: f32) {
        unsafe {
            self.target.DrawBitmap(
                bmp,
                Some(&rect.to_d2d()),
                opacity,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );
        }
    }

    fn fill_rounded(&self, r: RectF, rad: f32, brush: &ID2D1SolidColorBrush) {
        unsafe {
            self.target.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: r.to_d2d(),
                    radiusX: rad,
                    radiusY: rad,
                },
                brush,
            );
        }
    }

    fn stroke_rounded(&self, r: RectF, rad: f32, brush: &ID2D1SolidColorBrush, width: f32) {
        unsafe {
            self.target.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: r.to_d2d(),
                    radiusX: rad,
                    radiusY: rad,
                },
                brush,
                width,
                None,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn paint(
        &mut self,
        state: &AppState,
        cfg: &AppConfig,
        strings: &Strings,
        meta: &MetadataCache,
        width_dip: f32,
        height_dip: f32,
        hover: HitTarget,
    ) {
        self.hit_boxes.clear();
        unsafe {
            self.target.BeginDraw();
            let bg_clear = color_f(&cfg.theme_tokens.bg_window);
            self.target.Clear(Some(&bg_clear));
        }

        match state.mode {
            WindowMode::MainWindow => {
                self.paint_main_window(state, cfg, strings, meta, width_dip, height_dip, hover);
            }
            WindowMode::FloatingBar | WindowMode::Hidden => {}
        }

        unsafe {
            let _ = self.target.EndDraw(None, None);
        }
    }

    pub fn release_floating_surface(&mut self) {
        self.layered_surface = None;
    }

    /// Renders `FloatingBar` onto a cached 32-bit premultiplied BGRA DIB with per-pixel 8-bit alpha
    /// antialiasing (`UpdateLayeredWindow`), eliminating both jagged edges and per-frame GDI churn.
    #[allow(clippy::too_many_arguments)]
    pub fn paint_floating_layered(
        &mut self,
        hwnd: HWND,
        x_px: i32,
        y_px: i32,
        dpi: f32,
        state: &AppState,
        cfg: &AppConfig,
        strings: &Strings,
        hover: HitTarget,
    ) {
        self.hit_boxes.clear();
        let scale = dpi / 96.0;
        let card_h = state.anim_height.max(FLOATING_COMPACT_H);
        let w_px = (FLOATING_W * scale).round().max(1.0) as i32;
        let h_px = (card_h * scale).round().max(1.0) as i32;
        let max_h_px = (FLOATING_EXPANDED_H * scale).round().max(h_px as f32) as i32;

        if self.dc_target.is_none() {
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: dpi,
                dpiY: dpi,
                ..Default::default()
            };
            if let Ok(dc_rt) = unsafe { self.d2d_factory.CreateDCRenderTarget(&props) } {
                if let Ok(ic) = IconSet::load(&dc_rt) {
                    self.dc_target = Some(dc_rt);
                    self.dc_icons = Some(ic);
                }
            }
        }
        let Some(dc_rt) = self.dc_target.clone() else {
            return;
        };

        unsafe {
            let screen_dc = GetDC(HWND::default());
            let need_realloc = match &self.layered_surface {
                Some(surf) => surf.w_px != w_px || surf.max_h_px < max_h_px,
                None => true,
            };
            if need_realloc {
                self.layered_surface = None;
                let mem_dc = CreateCompatibleDC(screen_dc);
                let bmi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: w_px,
                        biHeight: -max_h_px, // top-down DIB
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
                match CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
                    Ok(dib) => {
                        let old_bmp = SelectObject(mem_dc, dib);
                        self.layered_surface = Some(LayeredSurface {
                            mem_dc,
                            dib,
                            old_bmp,
                            w_px,
                            max_h_px,
                        });
                    }
                    Err(_) => {
                        let _ = DeleteDC(mem_dc);
                        ReleaseDC(HWND::default(), screen_dc);
                        return;
                    }
                }
            }

            let mem_dc = self.layered_surface.as_ref().unwrap().mem_dc;
            let bind_rc = RECT {
                left: 0,
                top: 0,
                right: w_px,
                bottom: h_px,
            };
            dc_rt.SetDpi(dpi, dpi);
            if dc_rt.BindDC(mem_dc, &bind_rc).is_ok() {
                dc_rt.BeginDraw();
                dc_rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                dc_rt.Clear(Some(&D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.0,
                }));

                self.draw_floating_contents(&dc_rt, state, cfg, strings, hover, card_h);

                let _ = dc_rt.EndDraw(None, None);

                let pt_dst = POINT { x: x_px, y: y_px };
                let sz = SIZE { cx: w_px, cy: h_px };
                let pt_src = POINT { x: 0, y: 0 };
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };
                let _ = UpdateLayeredWindow(
                    hwnd,
                    screen_dc,
                    Some(&pt_dst),
                    Some(&sz),
                    mem_dc,
                    Some(&pt_src),
                    COLORREF(0),
                    Some(&blend),
                    ULW_ALPHA,
                );
            }

            ReleaseDC(HWND::default(), screen_dc);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_main_window(
        &mut self,
        state: &AppState,
        cfg: &AppConfig,
        strings: &Strings,
        meta: &MetadataCache,
        w: f32,
        h: f32,
        hover: HitTarget,
    ) {
        let dark = cfg.theme_preset.is_dark();
        let t = &cfg.theme_tokens;
        let Ok(b_search) = self.brush(&t.bg_search_bar) else { return };
        let Ok(b_search_txt) = self.brush(&t.text_search_bar) else { return };
        let Ok(b_ph) = self.brush(&t.text_placeholder) else { return };
        let Ok(b_menu) = self.brush(&t.menu_text) else { return };
        let Ok(b_hdr) = self.brush(&t.bg_header) else { return };
        let Ok(b_info) = self.brush(&t.bg_info_bar) else { return };
        let Ok(b_sel) = self.brush(&t.bg_row_selected) else { return };
        let Ok(b_hov) = self.brush(&t.bg_row_hover) else { return };
        let Ok(b_div) = self.brush(&t.divider) else { return };
        let Ok(b_acc) = self.brush(&t.accent) else { return };
        let Ok(b_txt) = self.brush(&t.text_primary) else { return };
        let Ok(b_sub) = self.brush(&t.text_secondary) else { return };

        let w = w.max(460.0);
        let h = h.max(320.0);
        let pad = 16.0;

        // 1. Top nav bar menus (`Archivo`, `Ver`, `Filtros`, `Opciones` + `...`) — Figma 20:224
        let menus = [
            strings.menu_file,
            strings.menu_view,
            strings.menu_filters,
            strings.menu_options,
        ];
        let mut top_bar_hits: Vec<(RectF, HitTarget)> = Vec::with_capacity(5);
        let mut mx = pad + 12.0;
        for (idx, label) in menus.iter().enumerate() {
            let tw = self.measure_text_width(label, &self.fmt_menu, 120.0, 26.0);
            let r = RectF { x: mx, y: pad, w: tw + 16.0, h: 28.0 };
            let active = hover == HitTarget::MenuHeader(idx) || state.open_menu == Some(idx);
            if active {
                self.fill_rounded(r, 8.0, &b_hov);
            }
            self.draw_text(
                label,
                &self.fmt_menu,
                RectF { x: r.x + 8.0, y: r.y, w: tw + 4.0, h: r.h },
                if active { &b_txt } else { &b_menu },
            );
            self.hit_boxes.push((r, HitTarget::MenuHeader(idx)));
            top_bar_hits.push((r, HitTarget::MenuHeader(idx)));
            mx += r.w + 4.0;
        }

        let r_more = RectF { x: w - pad - 32.0, y: pad - 1.0, w: 30.0, h: 30.0 };
        if hover == HitTarget::BtnMore || state.settings_open {
            self.fill_rounded(r_more, 8.0, &b_hov);
        }
        self.draw_icon(
            self.icons.more(dark),
            RectF { x: r_more.x + 4.0, y: r_more.y + 4.0, w: 22.0, h: 22.0 },
            0.92,
        );
        self.hit_boxes.push((r_more, HitTarget::BtnMore));
        top_bar_hits.push((r_more, HitTarget::BtnMore));

        // 2. Search row: magnifying glass OUTSIDE pill on left + `#434343` pill — Figma 20:128
        let search_y = pad + 38.0;
        let search_h = 34.0;
        self.draw_icon(
            self.icons.search(dark),
            RectF { x: pad, y: search_y + 3.0, w: 28.0, h: 28.0 },
            0.95,
        );

        let pill_x = pad + 38.0;
        let pill_w = (w - pill_x - pad).max(160.0);
        let search_r = RectF { x: pill_x, y: search_y, w: pill_w, h: search_h };
        self.fill_rounded(search_r, 17.0, &b_search);
        if state.focused {
            self.stroke_rounded(search_r, 17.0, &b_acc, 1.4);
        }
        self.hit_boxes.push((search_r, HitTarget::SearchInput));

        let clear_reserve = if state.show_clear_button() { 34.0 } else { 14.0 };
        let txt_r = RectF {
            x: search_r.x + 14.0,
            y: search_r.y,
            w: (search_r.w - 14.0 - clear_reserve).max(40.0),
            h: search_r.h,
        };
        if state.query.is_empty() {
            self.draw_text(strings.search_placeholder, &self.fmt_search_main, txt_r, &b_ph);
            if state.focused && state.caret_visible {
                unsafe {
                    self.target.DrawLine(
                        D2D_POINT_2F { x: txt_r.x, y: search_r.y + 7.0 },
                        D2D_POINT_2F { x: txt_r.x, y: search_r.y + search_r.h - 7.0 },
                        &b_search_txt,
                        1.6,
                        None,
                    );
                }
            }
        } else {
            if let Some((a, b)) = state.selection_range() {
                if let Ok(b_sel_txt) = self.brush_alpha(&t.accent, 0.38) {
                    let x0 = txt_r.x
                        + self.measure_text_width(&state.query[..a], &self.fmt_search_main, txt_r.w, txt_r.h);
                    let x1 = txt_r.x
                        + self.measure_text_width(&state.query[..b], &self.fmt_search_main, txt_r.w, txt_r.h);
                    let sw = (x1 - x0).max(2.0).min(txt_r.x + txt_r.w - x0);
                    if sw > 0.0 {
                        self.fill_rounded(
                            RectF {
                                x: x0,
                                y: search_r.y + 5.0,
                                w: sw,
                                h: search_r.h - 10.0,
                            },
                            4.0,
                            &b_sel_txt,
                        );
                    }
                }
            }
            self.draw_text(&state.query, &self.fmt_search_main, txt_r, &b_search_txt);
            if state.focused && state.caret_visible {
                let cpos = state.cursor_pos.min(state.query.len());
                let tw = self.measure_text_width(
                    &state.query[..cpos],
                    &self.fmt_search_main,
                    txt_r.w,
                    txt_r.h,
                );
                let cx = (txt_r.x + tw + 1.0).min(txt_r.x + txt_r.w);
                unsafe {
                    self.target.DrawLine(
                        D2D_POINT_2F { x: cx, y: search_r.y + 7.0 },
                        D2D_POINT_2F { x: cx, y: search_r.y + search_r.h - 7.0 },
                        &b_search_txt,
                        1.6,
                        None,
                    );
                }
            }
        }

        // Clear `X` button inside right edge of pill when text is present
        if state.show_clear_button() {
            let r_clr = RectF {
                x: search_r.x + search_r.w - 30.0,
                y: search_r.y + 4.0,
                w: 26.0,
                h: 26.0,
            };
            if hover == HitTarget::BtnClear {
                self.fill_rounded(r_clr, 13.0, &b_hov);
            }
            self.draw_icon(
                self.icons.close(dark),
                RectF { x: r_clr.x + 4.0, y: r_clr.y + 4.0, w: 18.0, h: 18.0 },
                0.88,
            );
            self.hit_boxes.push((r_clr, HitTarget::BtnClear));
        }

        // 3. Division line (1 px) — Figma 20:155
        let div_y = search_y + search_h + 10.0;
        unsafe {
            self.target.DrawLine(
                D2D_POINT_2F { x: pad, y: div_y },
                D2D_POINT_2F { x: w - pad, y: div_y },
                &b_div,
                1.0,
                None,
            );
        }

        // 4. Transparent `section zone` (`Nombre | Ubicación | Fecha de modificación`) — Figma 20:139
        let hdr_y = div_y + 8.0;
        let hdr_h = 28.0;
        let table_x = pad;
        let table_w = (w - pad * 2.0 - 16.0).max(300.0);
        self.table_x = table_x;
        self.table_w = table_w;

        let col1_w = (table_w * state.col_name_ratio).clamp(110.0, table_w - 220.0);
        let col2_w = (table_w * state.col_loc_ratio).clamp(110.0, table_w - col1_w - 110.0);
        let col3_w = (table_w - col1_w - col2_w).max(90.0);

        let sort_suffix = |col: SortColumn| -> &'static str {
            if state.sort_col == col {
                match state.sort_order {
                    SortOrder::Asc => " ▲",
                    SortOrder::Desc => " ▼",
                }
            } else {
                ""
            }
        };

        let r_col1 = RectF { x: table_x + 8.0, y: hdr_y, w: col1_w - 14.0, h: hdr_h };
        let r_div0 = RectF { x: table_x + col1_w - 5.0, y: hdr_y, w: 10.0, h: hdr_h };
        let r_col2 = RectF { x: table_x + col1_w + 6.0, y: hdr_y, w: col2_w - 12.0, h: hdr_h };
        let r_div1 = RectF { x: table_x + col1_w + col2_w - 5.0, y: hdr_y, w: 10.0, h: hdr_h };
        let r_col3 = RectF { x: table_x + col1_w + col2_w + 6.0, y: hdr_y, w: col3_w - 8.0, h: hdr_h };

        for (rect, col, label) in [
            (r_col1, SortColumn::Name, strings.col_name),
            (r_col2, SortColumn::Location, strings.col_location),
            (r_col3, SortColumn::Modified, strings.col_modified),
        ] {
            if hover == HitTarget::ColHeader(col) {
                self.fill_rounded(rect, 6.0, &b_hov);
            }
            let txt = format!("{label}{}", sort_suffix(col));
            self.draw_text(
                &txt,
                &self.fmt_header,
                RectF { x: rect.x + 6.0, y: rect.y, w: rect.w - 8.0, h: rect.h },
                &b_txt,
            );
            self.hit_boxes.push((rect, HitTarget::ColHeader(col)));
        }

        // Draggable `|` separators
        for (div_idx, r_d) in [(0usize, r_div0), (1usize, r_div1)] {
            let cx = r_d.x + r_d.w * 0.5;
            let active = hover == HitTarget::ColDivider(div_idx);
            unsafe {
                self.target.DrawLine(
                    D2D_POINT_2F { x: cx, y: hdr_y + 5.0 },
                    D2D_POINT_2F { x: cx, y: hdr_y + hdr_h - 5.0 },
                    if active { &b_acc } else { &b_txt },
                    if active { 2.0 } else { 1.2 },
                    None,
                );
            }
            self.hit_boxes.push((r_d, HitTarget::ColDivider(div_idx)));
        }

        // 5. Results list (`Frame 13`) with native Windows icons & smooth sliding selection pill
        let list_top = hdr_y + hdr_h + 6.0;
        let bottom_h = 44.0;
        let list_h = (h - list_top - bottom_h).max(32.0);
        let visible_rows = (list_h / ROW_HEIGHT_MAIN).floor() as usize;
        self.visible_rows = visible_rows.max(1);

        // Smooth sliding selection highlight
        if !state.rows.is_empty() && state.selected_row < visible_rows {
            let sel_y = list_top + state.anim_sel_row * ROW_HEIGHT_MAIN;
            if sel_y >= list_top - 2.0 && sel_y + ROW_HEIGHT_MAIN <= list_top + list_h + 2.0 {
                self.fill_rounded(
                    RectF { x: table_x, y: sel_y, w: table_w, h: ROW_HEIGHT_MAIN - 2.0 },
                    8.0,
                    &b_sel,
                );
            }
        }

        for (i, row) in state.rows.iter().take(visible_rows).enumerate() {
            let ry = list_top + (i as f32) * ROW_HEIGHT_MAIN;
            let row_r = RectF { x: table_x, y: ry, w: table_w, h: ROW_HEIGHT_MAIN - 2.0 };
            if i != state.selected_row && hover == HitTarget::ResultRow(i) {
                self.fill_rounded(row_r, 8.0, &b_hov);
            }

            if let Some(sys_bmp) = self
                .icons
                .get_system_icon(&self.target, &row.name, row.is_dir)
            {
                self.draw_icon(
                    &sys_bmp,
                    RectF {
                        x: row_r.x + 8.0,
                        y: row_r.y + (row_r.h - 16.0) * 0.5,
                        w: 16.0,
                        h: 16.0,
                    },
                    1.0,
                );
            }

            let full_path = join_row_path(row);
            let mtime = meta.get(&full_path).unwrap_or_else(|| "—".to_string());

            self.draw_text(
                &row.name,
                &self.fmt_row,
                RectF { x: table_x + 30.0, y: row_r.y, w: col1_w - 36.0, h: row_r.h },
                &b_txt,
            );
            self.draw_text(
                &row.parent_path,
                &self.fmt_row,
                RectF { x: table_x + col1_w + 10.0, y: row_r.y, w: col2_w - 16.0, h: row_r.h },
                &b_sub,
            );
            self.draw_text(
                &mtime,
                &self.fmt_row,
                RectF { x: table_x + col1_w + col2_w + 10.0, y: row_r.y, w: col3_w - 12.0, h: row_r.h },
                &b_sub,
            );
            self.hit_boxes.push((row_r, HitTarget::ResultRow(i)));
        }

        // Interactive vertical scrollbar
        self.scrollbar = ScrollbarMetrics::default();
        if state.total_matches > visible_rows as u64 && visible_rows > 0 {
            let track_r = RectF { x: w - pad - 10.0, y: list_top + 2.0, w: 10.0, h: list_h - 4.0 };
            let ratio = (visible_rows as f32 / state.total_matches as f32).clamp(0.05, 1.0);
            let thumb_h = (track_r.h * ratio).max(28.0);
            let max_off = state.total_matches.saturating_sub(visible_rows as u64).max(1);
            let frac = ScrollbarMetrics::offset_to_frac(state.scroll_offset as u64, max_off);
            let thumb_r = RectF {
                x: track_r.x + 1.0,
                y: track_r.y + (track_r.h - thumb_h) * frac,
                w: 8.0,
                h: thumb_h,
            };
            self.scrollbar = ScrollbarMetrics {
                visible: true,
                track_y: track_r.y,
                track_h: track_r.h,
                thumb_h,
                max_offset: max_off,
            };
            let track_hover = matches!(hover, HitTarget::ScrollbarTrack | HitTarget::ScrollbarThumb);
            self.fill_rounded(track_r, 5.0, &b_hdr);
            self.fill_rounded(thumb_r, 4.0, if track_hover { &b_sub } else { &b_div });
            self.hit_boxes.push((track_r, HitTarget::ScrollbarTrack));
            self.hit_boxes.push((thumb_r, HitTarget::ScrollbarThumb));
        }

        // 6. Flexible `Info bar` pill (`#434343`, height 27 px, radius 50 px) — Figma 20:136
        let status_text = if let Some(err) = &state.status_error {
            err.clone()
        } else if !state.connected {
            strings.status_disconnected.to_string()
        } else if state.scanning {
            format!(
                "{}… {}% ({} {})",
                strings.status_scanning,
                state.scan_percent,
                format_count(state.total_entries),
                strings.status_ready
            )
        } else if state.has_user_selection {
            if let Some(row) = state.rows.get(state.selected_row) {
                let m = meta.get_meta(&join_row_path(row));
                let kind_or_size = if row.is_dir {
                    strings.info_folder.to_string()
                } else if let Some(sz) = m.as_ref().and_then(|fm| fm.size_bytes) {
                    format_size(sz)
                } else {
                    "—".to_string()
                };
                let mtime = m.map(|fm| fm.modified).unwrap_or_else(|| "—".to_string());
                format!(
                    "{}  •  {}  •  {}  •  {}",
                    row.name, kind_or_size, row.parent_path, mtime
                )
            } else {
                format!("{} {}", format_count(state.total_entries), strings.status_ready)
            }
        } else if state.query.is_empty() {
            let base = format!("{} {}", format_count(state.total_entries), strings.status_ready);
            if state.paused {
                format!("{base}  •  {}", strings.status_paused)
            } else {
                base
            }
        } else {
            let base = format!(
                "{} / {} {}",
                format_count(state.total_matches),
                format_count(state.total_entries),
                strings.status_ready
            );
            if state.paused {
                format!("{base}  •  {}", strings.status_paused)
            } else {
                base
            }
        };

        let max_pill_w = (w - pad * 2.0 - 32.0).max(120.0);
        let text_w = self.measure_text_width(&status_text, &self.fmt_info, max_pill_w - 28.0, 27.0);
        let info_w = (text_w + 28.0).clamp(110.0, max_pill_w);
        let info_r = RectF { x: pad, y: h - pad - 27.0, w: info_w, h: 27.0 };
        self.fill_rounded(info_r, 13.5, &b_info);
        if state.scanning {
            let prog_w = (info_r.w - 20.0) * (state.scan_percent as f32 / 100.0).clamp(0.08, 1.0);
            self.fill_rounded(
                RectF { x: info_r.x + 10.0, y: info_r.y + 1.0, w: prog_w, h: 2.0 },
                1.0,
                &b_acc,
            );
        }
        self.draw_text(
            &status_text,
            &self.fmt_info,
            RectF { x: info_r.x + 14.0, y: info_r.y, w: info_r.w - 28.0, h: info_r.h },
            &b_txt,
        );

        // Bottom-right diagonal resize grip (`///`)
        unsafe {
            for step in [6.0_f32, 11.0, 16.0] {
                self.target.DrawLine(
                    D2D_POINT_2F { x: w - step, y: h - 3.0 },
                    D2D_POINT_2F { x: w - 3.0, y: h - step },
                    &b_sub,
                    1.2,
                    None,
                );
            }
        }
        self.hit_boxes.push((
            RectF { x: w - 22.0, y: h - 22.0, w: 22.0, h: 22.0 },
            HitTarget::ResizeGrip,
        ));

        // 7. Dropdown menu (blocking backdrop below top nav bar so switching menus takes 1 click)
        if let Some(menu_idx) = state.open_menu {
            self.hit_boxes
                .push((RectF { x: 0.0, y: 0.0, w, h }, HitTarget::OverlayBackdrop));
            self.hit_boxes.extend_from_slice(&top_bar_hits);
            let alpha = state.anim_overlay_alpha.max(0.25);
            let slide = (1.0 - alpha) * 6.0;
            if let (Ok(bg_a), Ok(txt_a), Ok(hov_a), Ok(div_a)) = (
                self.brush_alpha(&t.bg_header, alpha),
                self.brush_alpha(&t.text_primary, alpha),
                self.brush_alpha(&t.bg_row_hover, alpha),
                self.brush_alpha(&t.divider, alpha),
            ) {
                self.paint_dropdown(
                    menu_idx, state, cfg, strings, hover, slide, &bg_a, &txt_a, &hov_a, &div_a,
                );
            }
        }

        // 8. Settings popover anchored below `...` (top nav bar stays clickable in 1 click)
        if state.settings_open {
            self.hit_boxes
                .push((RectF { x: 0.0, y: 0.0, w, h }, HitTarget::OverlayBackdrop));
            self.hit_boxes.extend_from_slice(&top_bar_hits);
            let alpha = state.anim_overlay_alpha.max(0.25);
            let slide = (1.0 - alpha) * 6.0;
            if let (Ok(bg_a), Ok(sel_a), Ok(hov_a), Ok(div_a), Ok(acc_a), Ok(txt_a), Ok(sub_a)) = (
                self.brush_alpha(&t.bg_header, alpha),
                self.brush_alpha(&t.bg_row_selected, alpha),
                self.brush_alpha(&t.bg_row_hover, alpha),
                self.brush_alpha(&t.divider, alpha),
                self.brush_alpha(&t.accent, alpha),
                self.brush_alpha(&t.text_primary, alpha),
                self.brush_alpha(&t.text_secondary, alpha),
            ) {
                self.paint_settings_popover(
                    state, cfg, strings, r_more, pad, hover, slide, &bg_a, &sel_a, &hov_a, &div_a,
                    &acc_a, &txt_a, &sub_a,
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_dropdown(
        &mut self,
        menu_idx: usize,
        state: &AppState,
        cfg: &AppConfig,
        s: &Strings,
        hover: HitTarget,
        slide_y: f32,
        b_bg: &ID2D1SolidColorBrush,
        b_txt: &ID2D1SolidColorBrush,
        b_hov: &ID2D1SolidColorBrush,
        b_border: &ID2D1SolidColorBrush,
    ) {
        let omit_label = format!(
            "[{}] {}",
            if cfg.omit_noisy_paths { "x" } else { " " },
            s.item_omit_noisy
        );
        let pause_label = if state.paused {
            s.item_resume_updates
        } else {
            s.item_pause_updates
        };
        let items: Vec<String> = match menu_idx {
            0 => vec![
                s.item_open_selected.into(),
                s.item_rescan.into(),
                s.item_hide_to_tray.into(),
                s.item_exit.into(),
            ],
            1 => vec![s.item_switch_floating.into(), s.item_toggle_fullscreen.into()],
            2 => vec![
                s.item_filter_all.into(),
                s.item_filter_folders.into(),
                s.item_filter_files.into(),
                omit_label,
            ],
            _ => vec![s.item_settings.into(), pause_label.into()],
        };
        let x = 28.0 + (menu_idx as f32) * 76.0;
        let y = 46.0 + slide_y;
        let w = 248.0;
        let item_h = 32.0;
        let h = items.len() as f32 * item_h + 12.0;
        let box_r = RectF { x, y, w, h };
        self.fill_rounded(box_r, 10.0, b_bg);
        self.stroke_rounded(box_r, 10.0, b_border, 1.0);
        self.hit_boxes.push((box_r, HitTarget::OverlayPanel));
        for (i, label) in items.iter().enumerate() {
            let r = RectF {
                x: x + 6.0,
                y: y + 6.0 + (i as f32) * item_h,
                w: w - 12.0,
                h: item_h,
            };
            if hover == HitTarget::MenuItem(menu_idx, i) {
                self.fill_rounded(r, 6.0, b_hov);
            }
            self.draw_text(
                label,
                &self.fmt_row,
                RectF { x: r.x + 10.0, y: r.y, w: r.w - 16.0, h: r.h },
                b_txt,
            );
            self.hit_boxes.push((r, HitTarget::MenuItem(menu_idx, i)));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_settings_popover(
        &mut self,
        state: &AppState,
        cfg: &AppConfig,
        s: &Strings,
        anchor: RectF,
        pad: f32,
        hover: HitTarget,
        slide_y: f32,
        b_bg: &ID2D1SolidColorBrush,
        b_sel: &ID2D1SolidColorBrush,
        b_hov: &ID2D1SolidColorBrush,
        b_border: &ID2D1SolidColorBrush,
        b_acc: &ID2D1SolidColorBrush,
        b_txt: &ID2D1SolidColorBrush,
        b_sub: &ID2D1SolidColorBrush,
    ) {
        let mw = 316.0;
        let mh = 336.0;
        let mx = (anchor.x + anchor.w - mw).max(pad);
        let my = anchor.y + anchor.h + 6.0 + slide_y;
        let panel_r = RectF { x: mx, y: my, w: mw, h: mh };
        self.fill_rounded(panel_r, 12.0, b_bg);
        self.stroke_rounded(panel_r, 12.0, b_border, 1.2);
        // Block any click/hover inside the popover from leaking to underlying rows
        self.hit_boxes.push((panel_r, HitTarget::OverlayPanel));

        self.draw_text(
            s.settings_title,
            &self.fmt_header,
            RectF { x: mx + 16.0, y: my + 12.0, w: mw - 32.0, h: 24.0 },
            b_txt,
        );

        // Theme section
        self.draw_text(
            s.settings_theme,
            &self.fmt_info,
            RectF { x: mx + 16.0, y: my + 42.0, w: mw - 32.0, h: 20.0 },
            b_sub,
        );
        let btn_w = (mw - 40.0) * 0.5;
        for (i, (preset, label)) in [
            (ThemePreset::DarkUnified, s.settings_theme_dark),
            (ThemePreset::LightUnified, s.settings_theme_light),
        ]
        .iter()
        .enumerate()
        {
            let rect = RectF {
                x: mx + 16.0 + (i as f32) * (btn_w + 8.0),
                y: my + 66.0,
                w: btn_w,
                h: 30.0,
            };
            if cfg.theme_preset == *preset {
                self.fill_rounded(rect, 8.0, b_sel);
            } else if hover == HitTarget::SettingsTheme(*preset) {
                self.fill_rounded(rect, 8.0, b_hov);
            }
            self.stroke_rounded(rect, 8.0, b_border, 1.0);
            self.draw_text(label, &self.fmt_row, RectF { x: rect.x + 10.0, ..rect }, b_txt);
            self.hit_boxes.push((rect, HitTarget::SettingsTheme(*preset)));
        }

        // Language section
        self.draw_text(
            s.settings_language,
            &self.fmt_info,
            RectF { x: mx + 16.0, y: my + 106.0, w: mw - 32.0, h: 20.0 },
            b_sub,
        );
        let lang_w = (mw - 48.0) / 3.0;
        for (i, (pref, lbl)) in [
            (LanguagePref::Auto, "Auto"),
            (LanguagePref::Es, "Español"),
            (LanguagePref::En, "English"),
        ]
        .iter()
        .enumerate()
        {
            let r = RectF {
                x: mx + 16.0 + (i as f32) * (lang_w + 8.0),
                y: my + 130.0,
                w: lang_w,
                h: 30.0,
            };
            if cfg.language == *pref {
                self.fill_rounded(r, 8.0, b_sel);
            } else if hover == HitTarget::SettingsLang(*pref) {
                self.fill_rounded(r, 8.0, b_hov);
            }
            self.stroke_rounded(r, 8.0, b_border, 1.0);
            self.draw_text(lbl, &self.fmt_row, RectF { x: r.x + 10.0, ..r }, b_txt);
            self.hit_boxes.push((r, HitTarget::SettingsLang(*pref)));
        }

        // Interactive Floating Bar Hotkey capture button
        self.draw_text(
            s.settings_hotkey,
            &self.fmt_info,
            RectF { x: mx + 16.0, y: my + 170.0, w: mw - 32.0, h: 20.0 },
            b_sub,
        );
        let r_hk = RectF { x: mx + 16.0, y: my + 194.0, w: mw - 32.0, h: 32.0 };
        if state.capturing_hotkey {
            self.fill_rounded(r_hk, 8.0, b_sel);
            self.stroke_rounded(r_hk, 8.0, b_acc, 1.5);
        } else {
            if hover == HitTarget::SettingsHotkey {
                self.fill_rounded(r_hk, 8.0, b_hov);
            }
            self.stroke_rounded(r_hk, 8.0, b_border, 1.0);
        }
        let hk_label = if state.capturing_hotkey {
            s.settings_hotkey_prompt.to_string()
        } else {
            cfg.hotkey.display_label()
        };
        self.draw_text(&hk_label, &self.fmt_row, RectF { x: r_hk.x + 12.0, ..r_hk }, b_txt);
        self.hit_boxes.push((r_hk, HitTarget::SettingsHotkey));

        // Startup toggle
        let r_start = RectF { x: mx + 16.0, y: my + 236.0, w: mw - 32.0, h: 30.0 };
        if hover == HitTarget::SettingsToggleStartup {
            self.fill_rounded(r_start, 6.0, b_hov);
        }
        let start_lbl = format!(
            "[{}] {}",
            if cfg.start_with_windows { "x" } else { " " },
            s.settings_start_windows
        );
        self.draw_text(&start_lbl, &self.fmt_row, RectF { x: r_start.x + 6.0, ..r_start }, b_txt);
        self.hit_boxes.push((r_start, HitTarget::SettingsToggleStartup));

        // Quick action: open floating bar + Close button
        let r_float = RectF { x: mx + 16.0, y: my + 280.0, w: mw - 122.0, h: 32.0 };
        if hover == HitTarget::SettingsOpenFloating {
            self.fill_rounded(r_float, 8.0, b_hov);
        }
        self.stroke_rounded(r_float, 8.0, b_border, 1.0);
        self.draw_text(
            s.item_switch_floating,
            &self.fmt_info,
            RectF { x: r_float.x + 10.0, ..r_float },
            b_txt,
        );
        self.hit_boxes.push((r_float, HitTarget::SettingsOpenFloating));

        let r_close = RectF { x: mx + mw - 98.0, y: my + 280.0, w: 82.0, h: 32.0 };
        self.fill_rounded(r_close, 8.0, b_sel);
        self.draw_text(
            s.settings_close,
            &self.fmt_row,
            RectF { x: r_close.x + 16.0, ..r_close },
            b_txt,
        );
        self.hit_boxes.push((r_close, HitTarget::SettingsClose));
    }

    fn draw_floating_contents(
        &mut self,
        rt: &ID2D1RenderTarget,
        state: &AppState,
        cfg: &AppConfig,
        strings: &Strings,
        hover: HitTarget,
        card_h: f32,
    ) {
        let dark = cfg.theme_preset.is_dark();
        let t = &cfg.theme_tokens;
        let Ok(b_win) = (unsafe { rt.CreateSolidColorBrush(&color_f(&t.bg_window), None) }) else {
            return;
        };
        let Ok(b_txt) = (unsafe { rt.CreateSolidColorBrush(&color_f(&t.text_primary), None) }) else {
            return;
        };
        let Ok(b_ph) = (unsafe { rt.CreateSolidColorBrush(&color_f(&t.text_placeholder), None) }) else {
            return;
        };
        let Ok(b_sub) = (unsafe { rt.CreateSolidColorBrush(&color_f(&t.text_secondary), None) }) else {
            return;
        };
        let Ok(b_div) = (unsafe { rt.CreateSolidColorBrush(&color_f(&t.divider), None) }) else {
            return;
        };
        let Ok(b_acc) = (unsafe { rt.CreateSolidColorBrush(&color_f(&t.accent), None) }) else {
            return;
        };
        let Ok(b_sel) = (unsafe { rt.CreateSolidColorBrush(&color_f(&t.bg_row_selected), None) }) else {
            return;
        };
        let Ok(b_hov) = (unsafe { rt.CreateSolidColorBrush(&color_f(&t.bg_row_hover), None) }) else {
            return;
        };

        let fill_rr = |r: RectF, rad: f32, br: &ID2D1SolidColorBrush| unsafe {
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: r.to_d2d(),
                    radiusX: rad,
                    radiusY: rad,
                },
                br,
            );
        };
        let stroke_rr = |r: RectF, rad: f32, br: &ID2D1SolidColorBrush, w: f32| unsafe {
            rt.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: r.to_d2d(),
                    radiusX: rad,
                    radiusY: rad,
                },
                br,
                w,
                None,
            );
        };
        let draw_txt = |text: &str, fmt: &IDWriteTextFormat, r: RectF, br: &ID2D1SolidColorBrush| {
            let wide: Vec<u16> = text.encode_utf16().collect();
            unsafe {
                rt.DrawText(
                    &wide,
                    fmt,
                    &r.to_d2d(),
                    br,
                    Default::default(),
                    Default::default(),
                );
            }
        };
        let draw_bmp = |bmp: &ID2D1Bitmap, r: RectF, opacity: f32| unsafe {
            rt.DrawBitmap(
                bmp,
                Some(&r.to_d2d()),
                opacity,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );
        };

        // Inset 0.75 DIP on all sides so the antialiased curve & stroke never clip at bitmap edges
        let card_r = RectF {
            x: 0.75,
            y: 0.75,
            w: FLOATING_W - 1.5,
            h: card_h - 1.5,
        };
        let rad = 22.25_f32.min(card_r.h * 0.5);
        fill_rr(card_r, rad, &b_win);
        stroke_rr(card_r, rad, if state.focused { &b_acc } else { &b_div }, 1.2);

        if let Some(ic) = self.dc_icons.as_ref() {
            let icon_r = RectF { x: 16.0, y: 11.0, w: 24.0, h: 24.0 };
            draw_bmp(ic.search(dark), icon_r, 0.95);
        }

        let text_r = RectF { x: 50.0, y: 6.0, w: FLOATING_W - 102.0, h: 34.0 };
        self.hit_boxes.push((text_r, HitTarget::SearchInput));
        if state.query.is_empty() {
            draw_txt(strings.search_placeholder, &self.fmt_search_float, text_r, &b_ph);
            if state.focused && state.caret_visible {
                unsafe {
                    rt.DrawLine(
                        D2D_POINT_2F { x: text_r.x, y: 12.0 },
                        D2D_POINT_2F { x: text_r.x, y: 34.0 },
                        &b_txt,
                        1.6,
                        None,
                    );
                }
            }
        } else {
            if let Some((a, b)) = state.selection_range() {
                if let Ok(b_sel_txt) =
                    unsafe { rt.CreateSolidColorBrush(&color_f_alpha(&t.accent, 0.38), None) }
                {
                    let x0 = text_r.x
                        + self.measure_text_width(
                            &state.query[..a],
                            &self.fmt_search_float,
                            text_r.w,
                            text_r.h,
                        );
                    let x1 = text_r.x
                        + self.measure_text_width(
                            &state.query[..b],
                            &self.fmt_search_float,
                            text_r.w,
                            text_r.h,
                        );
                    let sw = (x1 - x0).max(2.0).min(text_r.x + text_r.w - x0);
                    if sw > 0.0 {
                        fill_rr(
                            RectF {
                                x: x0,
                                y: 10.0,
                                w: sw,
                                h: 26.0,
                            },
                            4.0,
                            &b_sel_txt,
                        );
                    }
                }
            }
            draw_txt(&state.query, &self.fmt_search_float, text_r, &b_txt);
            if state.focused && state.caret_visible {
                let cpos = state.cursor_pos.min(state.query.len());
                let tw = self.measure_text_width(
                    &state.query[..cpos],
                    &self.fmt_search_float,
                    text_r.w,
                    text_r.h,
                );
                let cx = (text_r.x + tw + 1.0).min(text_r.x + text_r.w);
                unsafe {
                    rt.DrawLine(
                        D2D_POINT_2F { x: cx, y: 12.0 },
                        D2D_POINT_2F { x: cx, y: 34.0 },
                        &b_txt,
                        1.6,
                        None,
                    );
                }
            }
        }

        if state.show_clear_button() {
            let r_clear = RectF { x: FLOATING_W - 42.0, y: 9.0, w: 28.0, h: 28.0 };
            if hover == HitTarget::BtnClear {
                fill_rr(r_clear, 14.0, &b_hov);
            }
            if let Some(ic) = self.dc_icons.as_ref() {
                draw_bmp(
                    ic.close(dark),
                    RectF { x: r_clear.x + 4.0, y: r_clear.y + 4.0, w: 20.0, h: 20.0 },
                    0.9,
                );
            }
            self.hit_boxes.push((r_clear, HitTarget::BtnClear));
        }

        if card_h > FLOATING_COMPACT_H + 16.0 {
            unsafe {
                rt.DrawLine(
                    D2D_POINT_2F { x: 16.0, y: 48.0 },
                    D2D_POINT_2F { x: FLOATING_W - 16.0, y: 48.0 },
                    &b_div,
                    1.0,
                    None,
                );
            }
            let list_top = 56.0;
            let visible = ((card_h - list_top - 12.0).max(0.0) / ROW_HEIGHT_FLOAT).floor() as usize;
            if let Some(err) = &state.status_error {
                draw_txt(
                    err,
                    &self.fmt_row,
                    RectF { x: 18.0, y: list_top, w: FLOATING_W - 36.0, h: 28.0 },
                    &b_sub,
                );
            } else if !state.connected {
                draw_txt(
                    strings.status_disconnected,
                    &self.fmt_row,
                    RectF { x: 18.0, y: list_top, w: FLOATING_W - 36.0, h: 28.0 },
                    &b_sub,
                );
            } else {
                if !state.rows.is_empty() && state.selected_row < visible.min(9) {
                    let sel_y = list_top + state.anim_sel_row * ROW_HEIGHT_FLOAT;
                    fill_rr(
                        RectF { x: 12.0, y: sel_y, w: FLOATING_W - 24.0, h: ROW_HEIGHT_FLOAT - 2.0 },
                        10.0,
                        &b_sel,
                    );
                }
                for (i, row) in state.rows.iter().take(visible.min(9)).enumerate() {
                    let ry = list_top + (i as f32) * ROW_HEIGHT_FLOAT;
                    let rr = RectF {
                        x: 12.0,
                        y: ry,
                        w: FLOATING_W - 24.0,
                        h: ROW_HEIGHT_FLOAT - 2.0,
                    };
                    if i != state.selected_row && hover == HitTarget::ResultRow(i) {
                        fill_rr(rr, 10.0, &b_hov);
                    }
                    if let Some(ic) = self.dc_icons.as_mut() {
                        if let Some(sys_bmp) = ic.get_system_icon(rt, &row.name, row.is_dir) {
                            draw_bmp(
                                &sys_bmp,
                                RectF {
                                    x: rr.x + 10.0,
                                    y: rr.y + (rr.h - 16.0) * 0.5,
                                    w: 16.0,
                                    h: 16.0,
                                },
                                1.0,
                            );
                        }
                    }
                    draw_txt(
                        &row.name,
                        &self.fmt_row,
                        RectF { x: rr.x + 34.0, y: rr.y + 2.0, w: rr.w - 46.0, h: 20.0 },
                        &b_txt,
                    );
                    draw_txt(
                        &row.parent_path,
                        &self.fmt_row_sub,
                        RectF { x: rr.x + 34.0, y: rr.y + 21.0, w: rr.w - 46.0, h: 16.0 },
                        &b_sub,
                    );
                    self.hit_boxes.push((rr, HitTarget::ResultRow(i)));
                }
            }
        }
    }
}

pub fn default_main_size() -> (f32, f32) {
    (MAIN_W, MAIN_H)
}
