use crate::color_picker::ColorPickerCache;
use crate::icons::{should_fetch_real_file_icon, IconSet, RealIconCache};
use desktop_search_ui::apps::find_app_match_ranges;
use desktop_search_ui::folder_tree::{project_rows, DisplayRow, DEFAULT_INLINE_VISIBLE};
use desktop_search_ui::metadata::{format_attributes, format_size, MetadataCache};
use file_index_core::ipc::FilterKind;
use file_index_core::query::Query;
use desktop_search_ui::config::{
    hex_to_hsv, parse_hex_rgba, AppConfig, ColorTokenTarget, LanguagePref, TableColumn,
    ThemePreset,
};
use desktop_search_ui::format_helpers::{
    file_type_badge, find_path_match_ranges, find_query_match_ranges, format_relative_time,
    short_parent_path,
};
use desktop_search_ui::i18n::Strings;
use desktop_search_ui::state::{
    join_row_path, AppState, HotkeySlot, RowActionFocus, WindowMode, FLOATING_COMPACT_H,
    FLOATING_EXPANDED_H, FLOATING_FOOTER_H, FLOATING_HEADER_H, FLOATING_LIST_PAD_Y,
    FLOATING_MAX_ROWS, FLOATING_ROW_H, FLOATING_W, HISTORY_ROW_H, HISTORY_VISIBLE_ROWS, MAIN_H,
    MAIN_W,
};
use std::time::{SystemTime, UNIX_EPOCH};
use windows::core::{w, PCWSTR};
use windows::Foundation::Numerics::Matrix3x2;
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
pub const ROW_HEIGHT_FLOAT: f32 = FLOATING_ROW_H;
pub const SETTINGS_CONTENT_H: f32 = 658.0;

pub fn format_folder_count(files: u64, dirs: u64, s: &Strings) -> String {
    match (files, dirs) {
        (0, 0) => s.folder_empty.to_string(),
        (f, 0) => format!(
            "{} {}",
            format_count(f),
            if f == 1 {
                s.folder_file_singular
            } else {
                s.folder_files_plural
            }
        ),
        (0, d) => format!(
            "{} {}",
            format_count(d),
            if d == 1 {
                s.folder_sub_singular
            } else {
                s.folder_subs_plural
            }
        ),
        (f, d) => format!(
            "{} {} · {} {}",
            format_count(f),
            if f == 1 {
                s.folder_file_singular
            } else {
                s.folder_files_plural
            },
            format_count(d),
            if d == 1 {
                s.folder_sub_singular
            } else {
                s.folder_subs_plural
            }
        ),
    }
}

fn intersect_rect(a: RectF, b: RectF) -> Option<RectF> {
    let x1 = a.x.max(b.x);
    let y1 = a.y.max(b.y);
    let x2 = (a.x + a.w).min(b.x + b.w);
    let y2 = (a.y + a.h).min(b.y + b.h);
    if x2 > x1 && y2 > y1 {
        Some(RectF {
            x: x1,
            y: y1,
            w: x2 - x1,
            h: y2 - y1,
        })
    } else {
        None
    }
}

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
    ColHeader(TableColumn),
    ColDivider(usize), // index between visible col[i] and col[i + 1]
    ResultRow(usize),
    AppRow(usize),
    RowSelectMargin(usize),
    FolderExpandToggle(usize),
    InlineBackRow,
    InlineChildRow(usize),
    InlineOverflowRow,
    InlineScrollbarTrack,
    InlineScrollbarThumb,
    HistoryItem(usize),
    HistoryDelete(usize),
    HistoryClear,
    RowActionReveal(usize),
    RowActionCopy(usize),
    ScrollbarTrack,
    ScrollbarThumb,
    HScrollbarTrack,
    HScrollbarThumb,
    ResizeGrip,
    OverlayBackdrop,
    OverlayPanel,
    SettingsTheme(ThemePreset),
    SettingsColorTarget(ColorTokenTarget),
    SettingsColorSvPad,
    SettingsColorHueBar,
    SettingsColorReset,
    SettingsToggleRelativeDates,
    SettingsToggleDimWeak,
    SettingsEntrance(bool),
    SettingsLang(LanguagePref),
    SettingsHotkey,
    SettingsOpenMainHotkey,
    SettingsPreviewHotkey,
    SettingsTogglePreviewFollow,
    SettingsToggleStartup,
    SettingsToggleCloseExits,
    SettingsAppPrefix,
    SettingsOpenFloating,
    SettingsClose,
    InfoBarName,
    InfoBarLocation,
    InfoBarArea,
    InfoTagToggle(usize),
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

#[derive(Clone, Copy, Debug, Default)]
pub struct HScrollbarMetrics {
    pub visible: bool,
    pub track_x: f32,
    pub track_w: f32,
    pub thumb_w: f32,
    pub max_offset: f32,
}

impl HScrollbarMetrics {
    pub fn frac_to_offset(&self, frac: f32) -> f32 {
        if self.max_offset <= 0.0 {
            return 0.0;
        }
        frac.clamp(0.0, 1.0) * self.max_offset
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
    fmt_badge: IDWriteTextFormat,
    fmt_footer: IDWriteTextFormat,
    pub hit_boxes: Vec<(RectF, HitTarget)>,
    pub scrollbar: ScrollbarMetrics,
    pub inline_scrollbar: ScrollbarMetrics,
    pub h_scrollbar: HScrollbarMetrics,
    pub visible_rows: usize,
    pub last_max_inline_visible: usize,
    pub inline_list_rect: Option<RectF>,
    pub row_hit_bounds: Vec<(usize, f32, f32)>,
    pub table_x: f32,
    pub table_w: f32,
    pub col_layout: Vec<(TableColumn, f32, f32)>,
    pub drag_col_drop_slot: Option<usize>,
    pub color_picker: ColorPickerCache,
    pub active_color_target: ColorTokenTarget,
    pub sv_rect: RectF,
    pub hue_rect: RectF,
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
                fmt_badge: make_format(&dwrite, DWRITE_FONT_WEIGHT_SEMI_BOLD, 10.5, true)?,
                fmt_footer: make_format(&dwrite, DWRITE_FONT_WEIGHT_REGULAR, 11.5, true)?,
                dwrite,
                target,
                icons,
                dc_target: None,
                dc_icons: None,
                layered_surface: None,
                hit_boxes: Vec::with_capacity(64),
                scrollbar: ScrollbarMetrics::default(),
                inline_scrollbar: ScrollbarMetrics::default(),
                h_scrollbar: HScrollbarMetrics::default(),
                visible_rows: 14,
                last_max_inline_visible: DEFAULT_INLINE_VISIBLE,
                inline_list_rect: None,
                row_hit_bounds: Vec::with_capacity(64),
                table_x: 16.0,
                table_w: 785.0,
                col_layout: Vec::with_capacity(5),
                drag_col_drop_slot: None,
                color_picker: ColorPickerCache::new(),
                active_color_target: ColorTokenTarget::Accent,
                sv_rect: RectF { x: 0.0, y: 0.0, w: 0.0, h: 0.0 },
                hue_rect: RectF { x: 0.0, y: 0.0, w: 0.0, h: 0.0 },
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

    fn push_clipped_hit(&mut self, clip: RectF, rect: RectF, target: HitTarget) {
        if let Some(inter) = intersect_rect(clip, rect) {
            self.hit_boxes.push((inter, target));
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn paint(
        &mut self,
        state: &AppState,
        cfg: &AppConfig,
        strings: &Strings,
        meta: &MetadataCache,
        real_icons: &RealIconCache,
        width_dip: f32,
        height_dip: f32,
        hover: HitTarget,
        toast_text: Option<&str>,
        settings_scroll: f32,
    ) {
        self.hit_boxes.clear();
        unsafe {
            self.target.BeginDraw();
            let bg_clear = color_f(&cfg.theme_tokens.bg_window);
            self.target.Clear(Some(&bg_clear));
        }

        match state.mode {
            WindowMode::MainWindow => {
                self.paint_main_window(
                    state,
                    cfg,
                    strings,
                    meta,
                    real_icons,
                    width_dip,
                    height_dip,
                    hover,
                    toast_text,
                    settings_scroll,
                );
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
        meta: &MetadataCache,
        real_icons: &RealIconCache,
        toast_text: Option<&str>,
        hover: HitTarget,
    ) {
        self.hit_boxes.clear();
        let scale = dpi / 96.0;
        let card_h = state.anim_height.max(FLOATING_COMPACT_H);
        let entrance = state.floating_entrance_frame();
        let pad_x_dip = if (entrance.scale - 1.0).abs() > 0.0005 {
            12.0_f32
        } else {
            0.0_f32
        };
        let pad_y_dip = if (entrance.scale - 1.0).abs() > 0.0005 {
            8.0_f32
        } else {
            0.0_f32
        };
        let w_px = ((FLOATING_W + pad_x_dip * 2.0) * scale).round().max(1.0) as i32;
        let h_px = ((card_h + pad_y_dip * 2.0) * scale).round().max(1.0) as i32;
        let max_w_px = ((FLOATING_W + 24.0) * scale).round().max(w_px as f32) as i32;
        let max_h_px = ((FLOATING_EXPANDED_H + 16.0) * scale).round().max(h_px as f32) as i32;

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
                Some(surf) => surf.w_px < max_w_px || surf.max_h_px < max_h_px,
                None => true,
            };
            if need_realloc {
                self.layered_surface = None;
                let mem_dc = CreateCompatibleDC(screen_dc);
                let bmi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: max_w_px,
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
                            w_px: max_w_px,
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

                let cx = FLOATING_W * 0.5;
                let cy = card_h * 0.5;
                let s = entrance.scale;
                let mat = Matrix3x2 {
                    M11: s,
                    M12: 0.0,
                    M21: 0.0,
                    M22: s,
                    M31: cx - cx * s + pad_x_dip,
                    M32: cy - cy * s + pad_y_dip,
                };
                dc_rt.SetTransform(&mat);

                self.draw_floating_contents(
                    &dc_rt,
                    state,
                    cfg,
                    strings,
                    meta,
                    real_icons,
                    toast_text,
                    hover,
                    card_h,
                    entrance.width_frac,
                );

                dc_rt.SetTransform(&Matrix3x2::identity());
                let _ = dc_rt.EndDraw(None, None);

                let pt_dst = POINT {
                    x: x_px - (pad_x_dip * scale).round() as i32,
                    y: y_px - (pad_y_dip * scale).round() as i32,
                };
                let sz = SIZE { cx: w_px, cy: h_px };
                let pt_src = POINT { x: 0, y: 0 };
                let const_alpha = (entrance.alpha * 255.0).round().clamp(0.0, 255.0) as u8;
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: const_alpha,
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
        real_icons: &RealIconCache,
        w: f32,
        h: f32,
        hover: HitTarget,
        toast_text: Option<&str>,
        settings_scroll: f32,
    ) {
        let dark = cfg.is_dark();
        let t = &cfg.theme_tokens;
        let Ok(b_search) = self.brush(&t.bg_search_bar) else { return };
        let Ok(b_search_txt) = self.brush(&t.text_search_bar) else { return };
        let Ok(b_ph) = self.brush(&t.text_placeholder) else { return };
        let Ok(b_menu) = self.brush(&t.menu_text) else { return };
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

        // 1. Top nav bar menus (`Archivo`, `Ver`, `Filtros`, `Opciones` + `...`)
        let menus = [
            strings.menu_file,
            strings.menu_view,
            strings.menu_filters,
            strings.menu_options,
        ];
        let mut top_bar_hits: Vec<(RectF, HitTarget)> = Vec::with_capacity(5);
        // Align first menu text visually with the main left rail (`pad + 0`)
        let mut mx = pad - 8.0;
        for (idx, label) in menus.iter().enumerate() {
            let tw = self.measure_text_width(label, &self.fmt_menu, 120.0, 26.0);
            let r = RectF { x: mx, y: pad, w: tw + 16.0, h: 28.0 };
            let active = hover == HitTarget::MenuHeader(idx) || state.open_menu == Some(idx);
            if active {
                self.fill_rounded(r, 6.0, &b_hov);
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

        // 4. Minimalist flat table header snapped directly under the divider line (exact T-junctions)
        let hdr_y = div_y;
        let hdr_h = 30.0;
        let hdr_bottom = hdr_y + hdr_h;
        let table_x = pad;
        let table_w = (w - pad * 2.0 - 14.0).max(300.0);
        self.table_x = table_x;
        self.table_w = table_w;

        let vis_cols = cfg.visible_columns();
        // Fixed column widths in DIPs: resizing the window never scales or squishes user columns.
        let widths: Vec<f32> = vis_cols
            .iter()
            .map(|&c| (cfg.col_widths.get(c) as f32).max(c.min_width()))
            .collect();

        self.col_layout.clear();
        let content_w: f32 = widths.iter().sum();
        let max_h_scroll = (content_w - table_w).max(0.0);
        let h_scroll_needed = max_h_scroll > 0.5;
        let h_scroll = state.h_scroll_offset.clamp(0.0, max_h_scroll);
        let mut cx_col = table_x - h_scroll;
        for (&col, &cw) in vis_cols.iter().zip(widths.iter()) {
            self.col_layout.push((col, cx_col, cw));
            cx_col += cw;
        }
        let table_right = table_x + table_w;

        // Clip headers to table bounds so fixed-width columns never bleed into the scrollbar area
        unsafe {
            self.target.PushAxisAlignedClip(
                &RectF { x: table_x, y: hdr_y, w: table_w, h: hdr_h }.to_d2d(),
                D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            );
        }
        // Draw every visible column header uniformly (NO dimmed hover box; text lifts to full primary contrast)
        for &(col, col_x, col_w) in &self.col_layout {
            if col_x + col_w <= table_x || col_x >= table_right {
                continue;
            }
            let vis_left = col_x.max(table_x);
            let vis_right = (col_x + col_w).min(table_right);
            let vis_w = (vis_right - vis_left).max(0.0);
            let rect = RectF { x: vis_left + 2.0, y: hdr_y + 1.0, w: (vis_w - 4.0).max(0.0), h: hdr_h - 2.0 };
            let label = match col {
                TableColumn::Name => strings.col_name,
                TableColumn::Location => strings.col_location,
                TableColumn::Type => strings.col_type,
                TableColumn::Size => strings.col_size,
                TableColumn::Modified => strings.col_modified,
            };
            let is_sorted = state.sort_col == col.sort_column();
            let is_hov = hover == HitTarget::ColHeader(col);
            let txt_x = if col == TableColumn::Name { col_x + 8.0 } else { col_x + 10.0 };
            let arrow_reserve = if is_sorted { 20.0 } else { 0.0 };
            let text_max_w = (col_w - 14.0 - arrow_reserve).max(16.0);
            self.draw_text(
                label,
                &self.fmt_header,
                RectF { x: txt_x, y: hdr_y, w: text_max_w, h: hdr_h },
                if is_hov || is_sorted { &b_txt } else { &b_sub },
            );
            if is_sorted {
                let lw = self.measure_text_width(label, &self.fmt_header, text_max_w, hdr_h);
                let arrow_sz = 14.0;
                let arrow_x = (txt_x + lw + 4.0).min(col_x + col_w - arrow_sz - 4.0);
                if arrow_x >= col_x + 4.0 {
                    let arrow_y = hdr_y + (hdr_h - arrow_sz) * 0.5;
                    self.draw_icon(
                        self.icons.sort_arrow(state.sort_order, dark),
                        RectF { x: arrow_x, y: arrow_y, w: arrow_sz, h: arrow_sz },
                        0.92,
                    );
                }
            }
            if vis_w >= 20.0 {
                self.hit_boxes.push((rect, HitTarget::ColHeader(col)));
            }
        }
        unsafe {
            self.target.PopAxisAlignedClip();
        }

        // Bottom hairline rule closing the flat table header
        unsafe {
            self.target.DrawLine(
                D2D_POINT_2F { x: pad, y: hdr_bottom },
                D2D_POINT_2F { x: w - pad, y: hdr_bottom },
                &b_div,
                1.0,
                None,
            );
        }

        // Draggable vertical hairline T-junction dividers STRICTLY inside the header (`div_y..hdr_bottom`)
        for div_idx in 0..self.col_layout.len().saturating_sub(1) {
            let (_, col_x, col_w) = self.col_layout[div_idx];
            let dx = col_x + col_w;
            if dx <= table_x + 1.0 || dx >= table_right - 1.0 {
                continue;
            }
            let r_d = RectF { x: dx - 5.0, y: hdr_y, w: 10.0, h: hdr_h };
            let active = hover == HitTarget::ColDivider(div_idx);
            unsafe {
                self.target.DrawLine(
                    D2D_POINT_2F { x: dx, y: div_y },
                    D2D_POINT_2F { x: dx, y: hdr_bottom },
                    if active { &b_acc } else { &b_div },
                    if active { 2.0 } else { 1.0 },
                    None,
                );
            }
            self.hit_boxes.push((r_d, HitTarget::ColDivider(div_idx)));
        }

        // Insertion indicator line while drag-reordering a column header
        if let Some(slot) = self.drag_col_drop_slot {
            let ix = if slot < self.col_layout.len() {
                self.col_layout[slot].1
            } else {
                table_x + table_w
            };
            unsafe {
                self.target.DrawLine(
                    D2D_POINT_2F { x: ix, y: div_y + 2.0 },
                    D2D_POINT_2F { x: ix, y: hdr_bottom - 2.0 },
                    &b_acc,
                    2.5,
                    None,
                );
            }
        }

        // 5. Results list with native icons, multi-word highlights, weak dimming, and hover quick actions
        let list_top = hdr_bottom + 4.0;
        let info_h = 27.0;
        let h_bar_h = 10.0;
        let h_bar_bottom_pad = 4.0;
        let h_bar_gap = 6.0;
        let info_y = if h_scroll_needed {
            h - h_bar_bottom_pad - h_bar_h - h_bar_gap - info_h
        } else {
            h - pad - info_h
        };
        let bottom_h = (h - info_y) + 6.0;
        let list_h = (h - list_top - bottom_h).max(32.0);
        let visible_rows = (list_h / ROW_HEIGHT_MAIN).floor() as usize;
        let draw_rows = (list_h / ROW_HEIGHT_MAIN).ceil() as usize;
        self.visible_rows = visible_rows.max(1);

        let is_es = strings.info_folder == "Carpeta";
        let now_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let b_match_bg = self.brush_alpha(&t.accent, 0.25).ok();
        let b_match_sel_bg = self.brush_alpha(&t.accent, 0.56).ok();
        let b_badge_bg = self.brush_alpha(&t.bg_row_hover, 0.95).ok();

        // Compute accordion projection before rendering rows
        self.inline_list_rect = None;
        self.inline_scrollbar = ScrollbarMetrics::default();
        self.row_hit_bounds.clear();
        let max_inline_visible = if let Some(exp) = &state.expanded_folder {
            let parent_vis = state
                .rows
                .iter()
                .position(|r| r.is_dir && join_row_path(r).eq_ignore_ascii_case(&exp.origin_full_path))
                .unwrap_or(0);
            visible_rows
                .saturating_sub(parent_vis + 1)
                .clamp(1, DEFAULT_INLINE_VISIBLE)
        } else {
            0
        };
        self.last_max_inline_visible = max_inline_visible;
        let projected = project_rows(&state.rows, state.expanded_folder.as_ref(), max_inline_visible);
        let use_static_sel =
            state.expanded_folder.is_some() || state.selected_paths.len() > 1 || !state.app_rows.is_empty();

        let app_vis = state.app_rows.len().min(draw_rows);
        let file_list_top = list_top + (app_vis as f32) * ROW_HEIGHT_MAIN;
        let file_draw_rows = draw_rows.saturating_sub(app_vis);

        unsafe {
            self.target.PushAxisAlignedClip(
                &RectF { x: table_x, y: list_top, w: table_w, h: list_h }.to_d2d(),
                D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            );
        }

        // Draw matched Windows / Store / game apps at the top (hybrid mode or `>` app-only mode).
        for (ai, app) in state.app_rows.iter().take(app_vis).enumerate() {
            let ry = list_top + (ai as f32) * ROW_HEIGHT_MAIN;
            if ry >= list_top + list_h {
                break;
            }
            let row_r = RectF { x: table_x, y: ry, w: table_w, h: ROW_HEIGHT_MAIN - 2.0 };
            let is_sel = state.selected_app == Some(ai);
            let is_hov = hover == HitTarget::AppRow(ai);
            if is_sel {
                self.fill_rounded(row_r, 6.0, &b_sel);
            } else if is_hov {
                self.fill_rounded(row_r, 6.0, &b_hov);
            }
            let app_key = format!("app:{}", app.aumid.to_ascii_lowercase());
            let app_parse = format!(r"shell:AppsFolder\{}", app.aumid);
            let app_bmp = self
                .icons
                .get_real_icon(&self.target, real_icons, &app_key, &app_parse)
                .or_else(|| {
                    self.icons.get_system_icon(
                        &self.target,
                        if app.is_store_app { "app.msix" } else { "app.exe" },
                        false,
                    )
                });
            if let Some(sys_bmp) = app_bmp {
                self.draw_icon(
                    &sys_bmp,
                    RectF {
                        x: table_x + 20.0,
                        y: row_r.y + (row_r.h - 16.0) * 0.5,
                        w: 16.0,
                        h: 16.0,
                    },
                    1.0,
                );
            }
            let badge = if app.is_store_app {
                strings.app_store_badge
            } else {
                strings.app_badge
            };
            let bw = (self.measure_text_width(badge, &self.fmt_badge, 60.0, 16.0) + 12.0).clamp(32.0, 58.0);
            let br = RectF {
                x: table_right - bw - 8.0,
                y: row_r.y + (row_r.h - 17.0) * 0.5,
                w: bw,
                h: 17.0,
            };
            if let Some(bg) = b_match_bg.as_ref() {
                self.fill_rounded(br, 4.0, bg);
            }
            self.draw_text(
                badge,
                &self.fmt_badge,
                RectF { x: br.x + 6.0, y: br.y, w: br.w - 8.0, h: br.h },
                &b_acc,
            );
            let name_x = table_x + 42.0;
            let name_w = (br.x - name_x - 12.0).max(40.0);
            let match_br = if is_sel { b_match_sel_bg.as_ref() } else { b_match_bg.as_ref() };
            if let Some(b_m) = match_br {
                for (m0, m1) in find_app_match_ranges(&app.name, &state.query, &cfg.app_prefix) {
                    let x0 = name_x + self.measure_text_width(&app.name[..m0], &self.fmt_row, name_w, row_r.h);
                    let x1 = name_x + self.measure_text_width(&app.name[..m1], &self.fmt_row, name_w, row_r.h);
                    let hw = (x1 - x0).max(2.0).min((name_x + name_w) - x0);
                    if hw > 0.0 {
                        self.fill_rounded(
                            RectF { x: x0 - 1.0, y: row_r.y + 6.0, w: hw + 2.0, h: row_r.h - 12.0 },
                            3.0,
                            b_m,
                        );
                    }
                }
            }
            self.draw_text(
                &app.name,
                &self.fmt_row,
                RectF { x: name_x, y: row_r.y, w: name_w, h: row_r.h },
                &b_txt,
            );
            self.hit_boxes.push((row_r, HitTarget::AppRow(ai)));
        }

        if state.app_mode && state.app_rows.is_empty() {
            self.draw_text(
                strings.app_no_results,
                &self.fmt_row,
                RectF { x: table_x + 20.0, y: list_top, w: table_w - 40.0, h: ROW_HEIGHT_MAIN },
                &b_sub,
            );
        }

        // Smooth sliding selection highlight (suppressed when folder_tree is expanded, multi-selecting, or apps are shown)
        if !state.app_mode
            && !use_static_sel
            && !state.rows.is_empty()
            && state.selected_app.is_none()
            && state.selected_row < file_draw_rows
        {
            let sel_y = file_list_top + state.anim_sel_row * ROW_HEIGHT_MAIN;
            if sel_y < list_top + list_h && sel_y + ROW_HEIGHT_MAIN > list_top {
                self.fill_rounded(
                    RectF { x: table_x, y: sel_y, w: table_w, h: ROW_HEIGHT_MAIN - 2.0 },
                    6.0,
                    &b_sel,
                );
            }
        }
        let mut inline_top_y: Option<f32> = None;
        let mut inline_bot_y: f32 = 0.0;
        let mut hovered_margin_ry: Option<f32> = None;
        let name_col_x = self
            .col_layout
            .iter()
            .find(|(c, _, _)| *c == TableColumn::Name)
            .map(|(_, x, _)| *x)
            .unwrap_or(table_x);

        let proj_iter = if state.app_mode { 0 } else { file_draw_rows };
        for (disp_i, drow) in projected.iter().take(proj_iter).enumerate() {
            let ry = file_list_top + (disp_i as f32) * ROW_HEIGHT_MAIN;
            if ry >= list_top + list_h {
                break;
            }
            let row_r = RectF { x: table_x, y: ry, w: table_w, h: ROW_HEIGHT_MAIN - 2.0 };
            match *drow {
                DisplayRow::Result { row_idx, row } => {
                    let full_path = join_row_path(row);
                    let is_multi_sel = state.is_path_selected(&full_path);
                    let child_active = state
                        .expanded_folder
                        .as_ref()
                        .and_then(|e| e.selected_child)
                        .is_some();
                    let row_selected = if state.selected_app.is_some() {
                        false
                    } else if state.selected_paths.len() > 1 {
                        is_multi_sel
                    } else {
                        is_multi_sel || (row_idx == state.selected_row && !child_active)
                    };
                    let row_hovered = matches!(
                        hover,
                        HitTarget::ResultRow(idx) | HitTarget::RowSelectMargin(idx) if idx == row_idx
                    );
                    if hover == HitTarget::RowSelectMargin(row_idx) {
                        hovered_margin_ry = Some(ry);
                    }
                    if use_static_sel && row_selected {
                        self.fill_rounded(row_r, 6.0, &b_sel);
                    } else if !row_selected && row_hovered {
                        self.fill_rounded(row_r, 6.0, &b_hov);
                    }

                    let fm = meta.get_meta(&full_path);
                    let is_expanded = state.expanded_folder.as_ref().is_some_and(|e| {
                        row.is_dir && full_path.eq_ignore_ascii_case(&e.origin_full_path)
                    });
                    self.row_hit_bounds.push((row_idx, ry, ry + ROW_HEIGHT_MAIN));

                    for &(col, col_x, col_w) in &self.col_layout {
                        if col_w < 18.0 || col_x + col_w <= table_x || col_x >= table_right {
                            continue;
                        }
                        match col {
                            TableColumn::Name => {
                                // Uniform 16px chevron gutter on all rows keeps icons aligned
                                if row.is_dir {
                                    let chev_r = RectF {
                                        x: col_x + 2.0,
                                        y: row_r.y + (row_r.h - 16.0) * 0.5,
                                        w: 16.0,
                                        h: 16.0,
                                    };
                                    let ch_br = if hover == HitTarget::FolderExpandToggle(row_idx) {
                                        &b_acc
                                    } else {
                                        &b_sub
                                    };
                                    let cx = chev_r.x + 8.0;
                                    let cy = chev_r.y + 8.0;
                                    unsafe {
                                        if is_expanded {
                                            self.target.DrawLine(
                                                D2D_POINT_2F { x: cx - 3.5, y: cy - 1.5 },
                                                D2D_POINT_2F { x: cx, y: cy + 2.5 },
                                                ch_br,
                                                1.5,
                                                None,
                                            );
                                            self.target.DrawLine(
                                                D2D_POINT_2F { x: cx, y: cy + 2.5 },
                                                D2D_POINT_2F { x: cx + 3.5, y: cy - 1.5 },
                                                ch_br,
                                                1.5,
                                                None,
                                            );
                                        } else {
                                            self.target.DrawLine(
                                                D2D_POINT_2F { x: cx - 1.5, y: cy - 3.5 },
                                                D2D_POINT_2F { x: cx + 2.5, y: cy },
                                                ch_br,
                                                1.5,
                                                None,
                                            );
                                            self.target.DrawLine(
                                                D2D_POINT_2F { x: cx + 2.5, y: cy },
                                                D2D_POINT_2F { x: cx - 1.5, y: cy + 3.5 },
                                                ch_br,
                                                1.5,
                                                None,
                                            );
                                        }
                                    }
                                }
                                let row_bmp = if should_fetch_real_file_icon(&row.name, row.is_dir) {
                                    let f_key = format!("file:{}", full_path.to_ascii_lowercase());
                                    self.icons
                                        .get_real_icon(&self.target, real_icons, &f_key, &full_path)
                                        .or_else(|| {
                                            self.icons.get_system_icon(
                                                &self.target,
                                                &row.name,
                                                row.is_dir,
                                            )
                                        })
                                } else {
                                    self.icons
                                        .get_system_icon(&self.target, &row.name, row.is_dir)
                                };
                                if let Some(sys_bmp) = row_bmp {
                                    self.draw_icon(
                                        &sys_bmp,
                                        RectF {
                                            x: col_x + 20.0,
                                            y: row_r.y + (row_r.h - 16.0) * 0.5,
                                            w: 16.0,
                                            h: 16.0,
                                        },
                                        1.0,
                                    );
                                }
                                let name_x = col_x + 42.0;
                                let name_w = (col_w - 48.0).max(20.0);
                                let match_br = if row_selected {
                                    b_match_sel_bg.as_ref()
                                } else {
                                    b_match_bg.as_ref()
                                };
                                if let Some(b_m) = match_br {
                                    for (m0, m1) in find_query_match_ranges(&row.name, &state.query)
                                    {
                                        let x0 = name_x
                                            + self.measure_text_width(
                                                &row.name[..m0],
                                                &self.fmt_row,
                                                name_w,
                                                row_r.h,
                                            );
                                        let x1 = name_x
                                            + self.measure_text_width(
                                                &row.name[..m1],
                                                &self.fmt_row,
                                                name_w,
                                                row_r.h,
                                            );
                                        let hw = (x1 - x0).max(2.0).min((name_x + name_w) - x0);
                                        if hw > 0.0 {
                                            let pill_r = RectF {
                                                x: x0 - 1.0,
                                                y: row_r.y + 6.0,
                                                w: hw + 2.0,
                                                h: row_r.h - 12.0,
                                            };
                                            self.fill_rounded(pill_r, 3.0, b_m);
                                            if row_selected {
                                                unsafe {
                                                    self.target.DrawLine(
                                                        D2D_POINT_2F {
                                                            x: pill_r.x + 1.0,
                                                            y: pill_r.y + pill_r.h,
                                                        },
                                                        D2D_POINT_2F {
                                                            x: pill_r.x + pill_r.w - 1.0,
                                                            y: pill_r.y + pill_r.h,
                                                        },
                                                        &b_acc,
                                                        1.5,
                                                        None,
                                                    );
                                                }
                                            }
                                        }
                                    }
                                }
                                self.draw_text(
                                    &row.name,
                                    &self.fmt_row,
                                    RectF { x: name_x, y: row_r.y, w: name_w, h: row_r.h },
                                    &b_txt,
                                );
                            }
                            TableColumn::Location => {
                                let loc_x = col_x + 10.0;
                                let loc_w = (col_w - 16.0).max(20.0);
                                let loc_text = if self.measure_text_width(
                                    &row.parent_path,
                                    &self.fmt_row,
                                    loc_w + 60.0,
                                    row_r.h,
                                ) > loc_w
                                {
                                    short_parent_path(&row.parent_path, 3)
                                } else {
                                    row.parent_path.clone()
                                };
                                let match_br = if row_selected {
                                    b_match_sel_bg.as_ref()
                                } else {
                                    b_match_bg.as_ref()
                                };
                                if let Some(b_m) = match_br {
                                    for (m0, m1) in find_path_match_ranges(&loc_text, &state.query)
                                    {
                                        let x0 = loc_x
                                            + self.measure_text_width(
                                                &loc_text[..m0],
                                                &self.fmt_row,
                                                loc_w,
                                                row_r.h,
                                            );
                                        let x1 = loc_x
                                            + self.measure_text_width(
                                                &loc_text[..m1],
                                                &self.fmt_row,
                                                loc_w,
                                                row_r.h,
                                            );
                                        let hw = (x1 - x0).max(2.0).min((loc_x + loc_w) - x0);
                                        if hw > 0.0 {
                                            self.fill_rounded(
                                                RectF {
                                                    x: x0 - 1.0,
                                                    y: row_r.y + 6.0,
                                                    w: hw + 2.0,
                                                    h: row_r.h - 12.0,
                                                },
                                                3.0,
                                                b_m,
                                            );
                                        }
                                    }
                                }
                                self.draw_text(
                                    &loc_text,
                                    &self.fmt_row,
                                    RectF { x: loc_x, y: row_r.y, w: loc_w, h: row_r.h },
                                    &b_sub,
                                );
                            }
                            TableColumn::Type => {
                                let badge = file_type_badge(&row.name, row.is_dir);
                                let bw = (self.measure_text_width(&badge, &self.fmt_badge, 46.0, 16.0) + 10.0)
                                    .clamp(28.0, (col_w - 12.0).max(28.0));
                                let br = RectF {
                                    x: col_x + 10.0,
                                    y: row_r.y + (row_r.h - 16.0) * 0.5,
                                    w: bw,
                                    h: 16.0,
                                };
                                if let Some(bg) = b_badge_bg.as_ref() {
                                    self.fill_rounded(br, 4.0, bg);
                                }
                                self.draw_text(
                                    &badge,
                                    &self.fmt_badge,
                                    RectF { x: br.x + 5.0, y: br.y, w: br.w - 8.0, h: br.h },
                                    &b_sub,
                                );
                            }
                            TableColumn::Size => {
                                let sz_txt = if row.is_dir {
                                    "—".to_string()
                                } else {
                                    fm.as_ref()
                                        .and_then(|m| m.size_bytes)
                                        .map(format_size)
                                        .unwrap_or_else(|| "—".to_string())
                                };
                                self.draw_text(
                                    &sz_txt,
                                    &self.fmt_row,
                                    RectF { x: col_x + 10.0, y: row_r.y, w: (col_w - 14.0).max(16.0), h: row_r.h },
                                    &b_sub,
                                );
                            }
                            TableColumn::Modified => {
                                let mtime = if let Some(m) = fm.as_ref() {
                                    if cfg.relative_dates {
                                        format_relative_time(m.modified_unix, now_unix, &m.modified, is_es)
                                    } else {
                                        m.modified.clone()
                                    }
                                } else {
                                    "—".to_string()
                                };
                                self.draw_text(
                                    &mtime,
                                    &self.fmt_row,
                                    RectF { x: col_x + 10.0, y: row_r.y, w: (col_w - 14.0).max(16.0), h: row_r.h },
                                    &b_sub,
                                );
                            }
                        }
                    }

                    self.hit_boxes.push((row_r, HitTarget::ResultRow(row_idx)));
                    // Lateral drag-selection margins (left & right edges; always range-select in either direction)
                    self.hit_boxes.push((
                        RectF { x: 0.0, y: ry, w: table_x + 4.0, h: ROW_HEIGHT_MAIN },
                        HitTarget::RowSelectMargin(row_idx),
                    ));
                    self.hit_boxes.push((
                        RectF {
                            x: table_right - 6.0,
                            y: ry,
                            w: (w - (table_right - 6.0)).max(22.0),
                            h: ROW_HEIGHT_MAIN,
                        },
                        HitTarget::RowSelectMargin(row_idx),
                    ));
                    // Push chevron toggle AFTER ResultRow/RowSelectMargin so hit_test picks chevron first
                    if row.is_dir && name_col_x + 20.0 > table_x {
                        self.hit_boxes.push((
                            RectF {
                                x: name_col_x,
                                y: row_r.y,
                                w: 20.0,
                                h: row_r.h,
                            },
                            HitTarget::FolderExpandToggle(row_idx),
                        ));
                    }
                }
                DisplayRow::InlineBack { label } => {
                    inline_top_y.get_or_insert(ry);
                    inline_bot_y = ry + ROW_HEIGHT_MAIN;
                    if hover == HitTarget::InlineBackRow {
                        self.fill_rounded(row_r, 6.0, &b_hov);
                    }
                    unsafe {
                        self.target.DrawLine(
                            D2D_POINT_2F { x: name_col_x + 10.0, y: ry },
                            D2D_POINT_2F { x: name_col_x + 10.0, y: ry + ROW_HEIGHT_MAIN },
                            &b_div,
                            1.0,
                            None,
                        );
                    }
                    self.draw_text(
                        &format!("↩  {label}"),
                        &self.fmt_info,
                        RectF { x: name_col_x + 28.0, y: row_r.y, w: (table_w - 48.0).max(40.0), h: row_r.h },
                        &b_acc,
                    );
                    self.hit_boxes.push((row_r, HitTarget::InlineBackRow));
                }
                DisplayRow::InlineChild { child_idx, child } => {
                    inline_top_y.get_or_insert(ry);
                    inline_bot_y = ry + ROW_HEIGHT_MAIN;
                    let is_sel = state
                        .expanded_folder
                        .as_ref()
                        .and_then(|e| e.selected_child)
                        == Some(child_idx)
                        || state.is_path_selected(&child.full_path);
                    let is_hov = hover == HitTarget::InlineChildRow(child_idx);
                    if is_sel {
                        self.fill_rounded(row_r, 6.0, &b_sel);
                    } else if is_hov {
                        self.fill_rounded(row_r, 6.0, &b_hov);
                    }
                    // Vertical guide line under parent chevron
                    unsafe {
                        self.target.DrawLine(
                            D2D_POINT_2F { x: name_col_x + 10.0, y: ry },
                            D2D_POINT_2F { x: name_col_x + 10.0, y: ry + ROW_HEIGHT_MAIN },
                            &b_div,
                            1.0,
                            None,
                        );
                    }
                    for &(col, col_x, col_w) in &self.col_layout {
                        if col_w < 18.0 || col_x + col_w <= table_x || col_x >= table_right {
                            continue;
                        }
                        match col {
                            TableColumn::Name => {
                                if child.is_dir {
                                    let cx = col_x + 32.0;
                                    let cy = row_r.y + row_r.h * 0.5;
                                    let ch_br = if is_hov { &b_acc } else { &b_sub };
                                    unsafe {
                                        self.target.DrawLine(
                                            D2D_POINT_2F { x: cx - 1.5, y: cy - 3.0 },
                                            D2D_POINT_2F { x: cx + 2.0, y: cy },
                                            ch_br,
                                            1.4,
                                            None,
                                        );
                                        self.target.DrawLine(
                                            D2D_POINT_2F { x: cx + 2.0, y: cy },
                                            D2D_POINT_2F { x: cx - 1.5, y: cy + 3.0 },
                                            ch_br,
                                            1.4,
                                            None,
                                        );
                                    }
                                }
                                if let Some(sys_bmp) = self
                                    .icons
                                    .get_system_icon(&self.target, &child.name, child.is_dir)
                                {
                                    self.draw_icon(
                                        &sys_bmp,
                                        RectF {
                                            x: col_x + 42.0,
                                            y: row_r.y + (row_r.h - 16.0) * 0.5,
                                            w: 16.0,
                                            h: 16.0,
                                        },
                                        1.0,
                                    );
                                }
                                let name_x = col_x + 64.0;
                                let name_w = (col_w - 70.0).max(20.0);
                                self.draw_text(
                                    &child.name,
                                    &self.fmt_row,
                                    RectF { x: name_x, y: row_r.y, w: name_w, h: row_r.h },
                                    &b_txt,
                                );
                            }
                            TableColumn::Type => {
                                let badge = file_type_badge(&child.name, child.is_dir);
                                let bw = (self.measure_text_width(&badge, &self.fmt_badge, 46.0, 16.0) + 10.0)
                                    .clamp(28.0, (col_w - 12.0).max(28.0));
                                let br = RectF {
                                    x: col_x + 10.0,
                                    y: row_r.y + (row_r.h - 16.0) * 0.5,
                                    w: bw,
                                    h: 16.0,
                                };
                                if let Some(bg) = b_badge_bg.as_ref() {
                                    self.fill_rounded(br, 4.0, bg);
                                }
                                self.draw_text(
                                    &badge,
                                    &self.fmt_badge,
                                    RectF { x: br.x + 5.0, y: br.y, w: br.w - 8.0, h: br.h },
                                    &b_sub,
                                );
                            }
                            TableColumn::Size => {
                                let sz_txt = if child.is_dir {
                                    "—".to_string()
                                } else {
                                    child
                                        .meta
                                        .size_bytes
                                        .map(format_size)
                                        .unwrap_or_else(|| "—".to_string())
                                };
                                self.draw_text(
                                    &sz_txt,
                                    &self.fmt_row,
                                    RectF { x: col_x + 10.0, y: row_r.y, w: (col_w - 14.0).max(16.0), h: row_r.h },
                                    &b_sub,
                                );
                            }
                            TableColumn::Modified => {
                                let mtime = if cfg.relative_dates {
                                    format_relative_time(
                                        child.meta.modified_unix,
                                        now_unix,
                                        &child.meta.modified,
                                        is_es,
                                    )
                                } else {
                                    child.meta.modified.clone()
                                };
                                self.draw_text(
                                    &mtime,
                                    &self.fmt_row,
                                    RectF { x: col_x + 10.0, y: row_r.y, w: (col_w - 14.0).max(16.0), h: row_r.h },
                                    &b_sub,
                                );
                            }
                            TableColumn::Location => {}
                        }
                    }
                    self.hit_boxes.push((row_r, HitTarget::InlineChildRow(child_idx)));
                }
                DisplayRow::InlineOverflow { .. } => {
                    inline_top_y.get_or_insert(ry);
                    inline_bot_y = ry + ROW_HEIGHT_MAIN;
                    if hover == HitTarget::InlineOverflowRow {
                        self.fill_rounded(row_r, 6.0, &b_hov);
                    }
                    unsafe {
                        self.target.DrawLine(
                            D2D_POINT_2F { x: name_col_x + 10.0, y: ry },
                            D2D_POINT_2F { x: name_col_x + 10.0, y: ry + ROW_HEIGHT_MAIN * 0.65 },
                            &b_div,
                            1.0,
                            None,
                        );
                    }
                    self.draw_text(
                        strings.folder_more_in_explorer,
                        &self.fmt_info,
                        RectF { x: name_col_x + 42.0, y: row_r.y, w: (table_w - 50.0).max(40.0), h: row_r.h },
                        &b_acc,
                    );
                    self.hit_boxes.push((row_r, HitTarget::InlineOverflowRow));
                }
                DisplayRow::InlineInfo { message } => {
                    inline_top_y.get_or_insert(ry);
                    inline_bot_y = ry + ROW_HEIGHT_MAIN;
                    unsafe {
                        self.target.DrawLine(
                            D2D_POINT_2F { x: name_col_x + 10.0, y: ry },
                            D2D_POINT_2F { x: name_col_x + 10.0, y: ry + ROW_HEIGHT_MAIN * 0.65 },
                            &b_div,
                            1.0,
                            None,
                        );
                    }
                    self.draw_text(
                        message,
                        &self.fmt_info,
                        RectF { x: name_col_x + 42.0, y: row_r.y, w: (table_w - 50.0).max(40.0), h: row_r.h },
                        &b_sub,
                    );
                }
            }
        }
        if let Some(top_y) = inline_top_y {
            let in_h = (inline_bot_y - top_y).max(1.0);
            self.inline_list_rect = Some(RectF {
                x: table_x,
                y: top_y,
                w: table_w,
                h: in_h,
            });
            // Minimalist proportional vertical scrollbar inside the expanded folder list
            if let Some(exp) = &state.expanded_folder {
                let total_in = exp.total_inline_entries();
                if total_in > max_inline_visible && in_h > 30.0 {
                    let track_r = RectF {
                        x: table_x + table_w - 14.0,
                        y: top_y + 2.0,
                        w: 10.0,
                        h: (in_h - 4.0).max(24.0),
                    };
                    let ratio = (max_inline_visible as f32 / total_in as f32).clamp(0.08, 1.0);
                    let thumb_h = (track_r.h * ratio).clamp(20.0, track_r.h);
                    let max_off = exp.max_inline_scroll(max_inline_visible).max(1) as u64;
                    let frac = ScrollbarMetrics::offset_to_frac(exp.inline_scroll as u64, max_off);
                    let sb_hover = matches!(
                        hover,
                        HitTarget::InlineScrollbarTrack | HitTarget::InlineScrollbarThumb
                    );
                    let thumb_w = if sb_hover { 6.0 } else { 4.0 };
                    let slim_track = RectF {
                        x: track_r.x + (track_r.w - thumb_w) * 0.5,
                        y: track_r.y,
                        w: thumb_w,
                        h: track_r.h,
                    };
                    let thumb_r = RectF {
                        x: slim_track.x,
                        y: track_r.y + (track_r.h - thumb_h) * frac,
                        w: thumb_w,
                        h: thumb_h,
                    };
                    self.inline_scrollbar = ScrollbarMetrics {
                        visible: true,
                        track_y: track_r.y,
                        track_h: track_r.h,
                        thumb_h,
                        max_offset: max_off,
                    };
                    if let Ok(b_trk) = self.brush_alpha(&t.divider, 0.35) {
                        self.fill_rounded(slim_track, thumb_w * 0.5, &b_trk);
                    }
                    if let Ok(b_th) =
                        self.brush_alpha(&t.text_secondary, if sb_hover { 0.85 } else { 0.55 })
                    {
                        self.fill_rounded(thumb_r, thumb_w * 0.5, &b_th);
                    }
                    self.hit_boxes.push((track_r, HitTarget::InlineScrollbarTrack));
                    self.hit_boxes.push((thumb_r, HitTarget::InlineScrollbarThumb));
                }
            }
        }
        unsafe {
            self.target.PopAxisAlignedClip();
        }
        // Subtle left lateral grip affordance when hovering a row's drag-select margin
        if let Some(mry) = hovered_margin_ry {
            let grip_h = (ROW_HEIGHT_MAIN - 14.0).max(12.0);
            let grip_y = mry + (ROW_HEIGHT_MAIN - grip_h) * 0.5;
            if let Ok(b_grip) = self.brush_alpha(&t.accent, 0.85) {
                self.fill_rounded(
                    RectF { x: (table_x - 6.0).max(2.0), y: grip_y, w: 2.5, h: grip_h },
                    1.25,
                    &b_grip,
                );
            }
        }

        // Minimalist variable vertical scrollbar (same style as FloatingBar: slim 4px -> 6px on hover,
        // proportional thumb with min contraction limit 24px and NO expansion cap, hidden when all fit)
        self.scrollbar = ScrollbarMetrics::default();
        if state.total_matches > visible_rows as u64 && visible_rows > 0 {
            let track_r = RectF { x: w - pad - 10.0, y: list_top + 2.0, w: 10.0, h: (list_h - 4.0).max(24.0) };
            let ratio = (visible_rows as f32 / state.total_matches as f32).clamp(0.0, 1.0);
            let thumb_h = (track_r.h * ratio).clamp(24.0, track_r.h);
            let max_off = state.total_matches.saturating_sub(visible_rows as u64).max(1);
            let frac = ScrollbarMetrics::offset_to_frac(state.scroll_offset as u64, max_off);
            let track_hover = matches!(hover, HitTarget::ScrollbarTrack | HitTarget::ScrollbarThumb);
            let thumb_w = if track_hover { 6.0 } else { 4.0 };
            let slim_track = RectF {
                x: track_r.x + (track_r.w - thumb_w) * 0.5,
                y: track_r.y,
                w: thumb_w,
                h: track_r.h,
            };
            let thumb_r = RectF {
                x: slim_track.x,
                y: track_r.y + (track_r.h - thumb_h) * frac,
                w: thumb_w,
                h: thumb_h,
            };
            self.scrollbar = ScrollbarMetrics {
                visible: true,
                track_y: track_r.y,
                track_h: track_r.h,
                thumb_h,
                max_offset: max_off,
            };
            if let Ok(b_trk) = self.brush_alpha(&t.divider, 0.35) {
                self.fill_rounded(slim_track, thumb_w * 0.5, &b_trk);
            }
            if let Ok(b_th) = self.brush_alpha(&t.text_secondary, if track_hover { 0.85 } else { 0.52 }) {
                self.fill_rounded(thumb_r, thumb_w * 0.5, &b_th);
            }
            self.hit_boxes.push((track_r, HitTarget::ScrollbarTrack));
            self.hit_boxes.push((thumb_r, HitTarget::ScrollbarThumb));
        }

        // 6. Modular, interactive, customizable `Info bar` (flat segmented layout + status dot)
        let max_pill_w = (w - pad * 2.0 - 30.0).max(140.0);
        let dot_hex = if state.status_error.is_some() || !state.connected {
            "#EF4444"
        } else if state.scanning {
            &t.accent
        } else if state.paused {
            "#F59E0B"
        } else {
            "#22C55E"
        };

        let selected_child_opt = if toast_text.is_none()
            && state.status_error.is_none()
            && state.connected
            && !state.scanning
            && state.selected_paths.len() <= 1
        {
            state
                .expanded_folder
                .as_ref()
                .and_then(|e| e.selected_child.and_then(|ci| e.children.get(ci).map(|c| (e.parent_full_path.as_str(), c))))
        } else {
            None
        };

        let selected_row_opt = if state.has_user_selection
            && toast_text.is_none()
            && state.status_error.is_none()
            && state.connected
            && !state.scanning
            && state.selected_paths.len() <= 1
            && selected_child_opt.is_none()
        {
            state.rows.get(state.selected_row)
        } else {
            None
        };

        let active_drive = Query::parse(&state.query, state.filter).required_drive();
        let active_filter_label: Option<&str> = match state.filter {
            FilterKind::All => None,
            FilterKind::FoldersOnly => Some(strings.item_filter_folders),
            FilterKind::FilesOnly => Some(strings.item_filter_files),
            FilterKind::Images => Some(strings.item_filter_images),
            FilterKind::Documents => Some(strings.item_filter_docs),
            FilterKind::Media => Some(strings.item_filter_media),
            FilterKind::Archives => Some(strings.item_filter_archives),
            FilterKind::Code => Some(strings.item_filter_code),
            FilterKind::Executables => Some(strings.item_filter_exe),
        };

        if let Some((parent_dir, child)) = selected_child_opt {
            let mut segs: Vec<(String, HitTarget, bool)> = Vec::with_capacity(6);
            segs.push((child.name.clone(), HitTarget::InfoBarName, true));
            if cfg.info_tags.file_type {
                let tag = if child.is_dir {
                    strings.info_folder.to_string()
                } else {
                    file_type_badge(&child.name, false)
                };
                segs.push((tag, HitTarget::InfoBarArea, false));
            }
            if cfg.info_tags.size && !child.is_dir {
                if let Some(sz) = child.meta.size_bytes {
                    segs.push((format_size(sz), HitTarget::InfoBarArea, false));
                }
            }
            if cfg.info_tags.location {
                segs.push((
                    short_parent_path(parent_dir, 3),
                    HitTarget::InfoBarLocation,
                    false,
                ));
            }
            if cfg.info_tags.modified {
                let lbl = if cfg.relative_dates {
                    format_relative_time(child.meta.modified_unix, now_unix, &child.meta.modified, is_es)
                } else {
                    child.meta.modified.clone()
                };
                segs.push((lbl, HitTarget::InfoBarArea, false));
            }
            let pill_rad = info_h * 0.5;
            let dot_left = 12.0_f32;
            let text_left = 24.0_f32;
            let right_pad = 13.0_f32;
            let sep_gap = 16.0_f32;
            let max_text_total = (max_pill_w - text_left - right_pad).max(60.0);
            let mut fitted_count = 0usize;
            let mut content_used = 0.0_f32;
            let mut widths: Vec<f32> = Vec::with_capacity(segs.len());
            for (idx, (txt, _, _)) in segs.iter().enumerate() {
                let sw = self.measure_text_width(txt, &self.fmt_info, 320.0, info_h);
                let needed = sw + if idx > 0 { sep_gap } else { 0.0 };
                if idx == 0 {
                    let clamped = sw.min(max_text_total);
                    widths.push(clamped);
                    content_used = clamped;
                    fitted_count = 1;
                } else if content_used + needed <= max_text_total {
                    widths.push(sw);
                    content_used += needed;
                    fitted_count += 1;
                } else {
                    break;
                }
            }
            let info_w = (text_left + content_used + right_pad).min(max_pill_w);
            let info_r = RectF { x: pad, y: info_y, w: info_w, h: info_h };
            self.fill_rounded(info_r, pill_rad, &b_info);
            self.stroke_rounded(info_r, pill_rad, &b_div, 0.8);
            self.hit_boxes.push((info_r, HitTarget::InfoBarArea));
            if let Ok(b_dot) = self.brush(dot_hex) {
                self.fill_rounded(
                    RectF { x: info_r.x + dot_left, y: info_r.y + (info_h - 6.0) * 0.5, w: 6.0, h: 6.0 },
                    3.0,
                    &b_dot,
                );
            }
            let mut cx = info_r.x + text_left;
            for (idx, ((txt, target, is_primary), seg_w)) in segs
                .into_iter()
                .take(fitted_count)
                .zip(widths)
                .enumerate()
            {
                if idx > 0 {
                    unsafe {
                        self.target.DrawLine(
                            D2D_POINT_2F { x: cx, y: info_r.y + 7.0 },
                            D2D_POINT_2F { x: cx, y: info_r.y + info_h - 7.0 },
                            &b_div,
                            1.0,
                            None,
                        );
                    }
                    cx += 8.0;
                }
                let seg_r = RectF { x: cx, y: info_r.y, w: seg_w, h: info_h };
                let is_link_hov = matches!(target, HitTarget::InfoBarName | HitTarget::InfoBarLocation)
                    && hover == target;
                let br = if is_link_hov {
                    &b_acc
                } else if is_primary {
                    &b_txt
                } else {
                    &b_sub
                };
                self.draw_text(&txt, &self.fmt_info, seg_r, br);
                if matches!(target, HitTarget::InfoBarName | HitTarget::InfoBarLocation) {
                    self.hit_boxes.push((seg_r, target));
                }
                cx += seg_w + 8.0;
            }
        } else if let Some(row) = selected_row_opt {
            let fm = meta.get_meta(&join_row_path(row));
            let mut segs: Vec<(String, HitTarget, bool)> = Vec::with_capacity(9);
            segs.push((row.name.clone(), HitTarget::InfoBarName, true));
            if cfg.info_tags.file_type {
                let tag = if row.is_dir {
                    strings.info_folder.to_string()
                } else {
                    file_type_badge(&row.name, false)
                };
                segs.push((tag, HitTarget::InfoBarArea, false));
            }
            if row.is_dir {
                if let Some((files, dirs)) = state.get_folder_count(row) {
                    segs.push((
                        format_folder_count(files, dirs, strings),
                        HitTarget::InfoBarArea,
                        false,
                    ));
                }
            }
            if cfg.info_tags.size && !row.is_dir {
                if let Some(sz) = fm.as_ref().and_then(|m| m.size_bytes) {
                    segs.push((format_size(sz), HitTarget::InfoBarArea, false));
                }
            }
            if cfg.info_tags.location {
                segs.push((
                    short_parent_path(&row.parent_path, 3),
                    HitTarget::InfoBarLocation,
                    false,
                ));
            }
            if cfg.info_tags.modified {
                if let Some(m) = fm.as_ref() {
                    let lbl = if cfg.relative_dates {
                        format_relative_time(m.modified_unix, now_unix, &m.modified, is_es)
                    } else {
                        m.modified.clone()
                    };
                    segs.push((lbl, HitTarget::InfoBarArea, false));
                }
            }
            if cfg.info_tags.created {
                if let Some(m) = fm.as_ref() {
                    if m.created != "—" {
                        segs.push((
                            format!("{}: {}", strings.info_tag_created, m.created),
                            HitTarget::InfoBarArea,
                            false,
                        ));
                    }
                }
            }
            if cfg.info_tags.attrs {
                if let Some(m) = fm.as_ref() {
                    let a = format_attributes(m.attrs, is_es);
                    if !a.is_empty() {
                        segs.push((a, HitTarget::InfoBarArea, false));
                    }
                }
            }
            if cfg.info_tags.drive {
                segs.push((format!("{}:", row.drive as char), HitTarget::InfoBarArea, false));
            } else if let Some(d) = active_drive {
                segs.push((format!("{}:", d as char), HitTarget::InfoBarArea, false));
            }
            if let Some(lbl) = active_filter_label {
                segs.push((lbl.to_string(), HitTarget::InfoBarArea, false));
            }

            let pill_rad = info_h * 0.5;
            let dot_left = 12.0_f32;
            let text_left = 24.0_f32;
            let right_pad = 13.0_f32;
            let sep_gap = 16.0_f32;
            let max_text_total = (max_pill_w - text_left - right_pad).max(60.0);

            let mut fitted_count = 0usize;
            let mut content_used = 0.0_f32;
            let mut widths: Vec<f32> = Vec::with_capacity(segs.len());
            for (idx, (txt, _, _)) in segs.iter().enumerate() {
                let sw = self.measure_text_width(txt, &self.fmt_info, 320.0, info_h);
                let needed = sw + if idx > 0 { sep_gap } else { 0.0 };
                if idx == 0 {
                    let clamped = sw.min(max_text_total);
                    widths.push(clamped);
                    content_used = clamped;
                    fitted_count = 1;
                } else if content_used + needed <= max_text_total {
                    widths.push(sw);
                    content_used += needed;
                    fitted_count += 1;
                } else {
                    break;
                }
            }
            let info_w = (text_left + content_used + right_pad).min(max_pill_w);
            let info_r = RectF { x: pad, y: info_y, w: info_w, h: info_h };
            self.fill_rounded(info_r, pill_rad, &b_info);
            self.stroke_rounded(info_r, pill_rad, &b_div, 0.8);
            self.hit_boxes.push((info_r, HitTarget::InfoBarArea));

            if let Ok(b_dot) = self.brush(dot_hex) {
                self.fill_rounded(
                    RectF { x: info_r.x + dot_left, y: info_r.y + (info_h - 6.0) * 0.5, w: 6.0, h: 6.0 },
                    3.0,
                    &b_dot,
                );
            }

            let mut cx = info_r.x + text_left;
            for (idx, ((txt, target, is_primary), seg_w)) in segs
                .into_iter()
                .take(fitted_count)
                .zip(widths)
                .enumerate()
            {
                if idx > 0 {
                    unsafe {
                        self.target.DrawLine(
                            D2D_POINT_2F { x: cx, y: info_r.y + 7.0 },
                            D2D_POINT_2F { x: cx, y: info_r.y + info_h - 7.0 },
                            &b_div,
                            1.0,
                            None,
                        );
                    }
                    cx += 8.0;
                }
                let seg_r = RectF { x: cx, y: info_r.y, w: seg_w, h: info_h };
                let is_link_hov = matches!(target, HitTarget::InfoBarName | HitTarget::InfoBarLocation)
                    && hover == target;
                let br = if is_link_hov {
                    &b_acc
                } else if is_primary {
                    &b_txt
                } else {
                    &b_sub
                };
                self.draw_text(&txt, &self.fmt_info, seg_r, br);
                if matches!(target, HitTarget::InfoBarName | HitTarget::InfoBarLocation) {
                    self.hit_boxes.push((seg_r, target));
                }
                cx += seg_w + 8.0;
            }
        } else {
            let status_text = if let Some(toast) = toast_text {
                toast.to_string()
            } else if let Some(err) = &state.status_error {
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
            } else if state.selected_paths.len() > 1 {
                format!(
                    "{} {}",
                    format_count(state.selected_paths.len() as u64),
                    strings.info_multi_selected_suffix
                )
            } else {
                let mut base = if state.query.is_empty() {
                    format!("{} {}", format_count(state.total_entries), strings.status_ready)
                } else {
                    format!(
                        "{} {} / {}",
                        format_count(state.total_matches),
                        strings.info_matches,
                        format_count(state.total_entries)
                    )
                };
                if let Some(d) = active_drive {
                    base.push_str(&format!(" · {}:", d as char));
                }
                if let Some(lbl) = active_filter_label {
                    base.push_str(&format!(" · {lbl}"));
                }
                if state.paused {
                    base.push_str(&format!(" · {}", strings.status_paused));
                }
                base
            };

            let pill_rad = info_h * 0.5;
            let text_left = 24.0_f32;
            let right_pad = 13.0_f32;
            let text_w = self.measure_text_width(
                &status_text,
                &self.fmt_info,
                (max_pill_w - text_left - right_pad).max(40.0),
                info_h,
            );
            let info_w = (text_left + text_w + right_pad).min(max_pill_w);
            let info_r = RectF { x: pad, y: info_y, w: info_w, h: info_h };
            self.fill_rounded(info_r, pill_rad, &b_info);
            self.stroke_rounded(info_r, pill_rad, &b_div, 0.8);
            if state.scanning {
                let inner_w = (info_r.w - 22.0).max(8.0);
                let prog_w = inner_w * (state.scan_percent as f32 / 100.0).clamp(0.04, 1.0);
                self.fill_rounded(
                    RectF { x: info_r.x + 11.0, y: info_r.y + info_h - 3.0, w: prog_w, h: 2.0 },
                    1.0,
                    &b_acc,
                );
            }
            if let Ok(b_dot) = self.brush(dot_hex) {
                self.fill_rounded(
                    RectF { x: info_r.x + 12.0, y: info_r.y + (info_h - 6.0) * 0.5, w: 6.0, h: 6.0 },
                    3.0,
                    &b_dot,
                );
            }
            self.draw_text(
                &status_text,
                &self.fmt_info,
                RectF {
                    x: info_r.x + text_left,
                    y: info_r.y,
                    w: (info_r.w - text_left - right_pad).max(20.0),
                    h: info_r.h,
                },
                if toast_text.is_some() { &b_acc } else { &b_txt },
            );
            self.hit_boxes.push((info_r, HitTarget::InfoBarArea));
        }

        // 6b. Minimalist horizontal scrollbar BELOW the info bar (shown only when fixed columns overflow viewport)
        self.h_scrollbar = HScrollbarMetrics::default();
        if h_scroll_needed {
            let track_x = pad;
            let track_w = (w - pad - 24.0 - track_x).max(48.0);
            let track_y = h - h_bar_bottom_pad - h_bar_h;
            let track_r = RectF {
                x: track_x,
                y: track_y,
                w: track_w,
                h: h_bar_h,
            };
            let ratio = (table_w / content_w).clamp(0.0, 1.0);
            let thumb_w = (track_w * ratio).clamp(32.0, track_w);
            let frac = if max_h_scroll > 0.0 {
                (h_scroll / max_h_scroll).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let h_hover = matches!(hover, HitTarget::HScrollbarTrack | HitTarget::HScrollbarThumb);
            let bar_h = if h_hover { 6.0 } else { 4.0 };
            let slim_track = RectF {
                x: track_r.x,
                y: track_r.y + (track_r.h - bar_h) * 0.5,
                w: track_r.w,
                h: bar_h,
            };
            let thumb_r = RectF {
                x: track_r.x + (track_r.w - thumb_w) * frac,
                y: slim_track.y,
                w: thumb_w,
                h: bar_h,
            };
            self.h_scrollbar = HScrollbarMetrics {
                visible: true,
                track_x: track_r.x,
                track_w: track_r.w,
                thumb_w,
                max_offset: max_h_scroll,
            };
            if let Ok(b_trk) = self.brush_alpha(&t.divider, 0.35) {
                self.fill_rounded(slim_track, bar_h * 0.5, &b_trk);
            }
            if let Ok(b_th) =
                self.brush_alpha(&t.text_secondary, if h_hover { 0.85 } else { 0.52 })
            {
                self.fill_rounded(thumb_r, bar_h * 0.5, &b_th);
            }
            self.hit_boxes.push((track_r, HitTarget::HScrollbarTrack));
            self.hit_boxes.push((thumb_r, HitTarget::HScrollbarThumb));
        }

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
                    state, cfg, strings, r_more, pad, h, settings_scroll, hover, slide, &bg_a,
                    &sel_a, &hov_a, &div_a, &acc_a, &txt_a, &sub_a,
                );
            }
        }

        // 9. Info bar tag selector popup (anchored upward above the Info bar on right-click)
        if state.info_menu_open {
            self.hit_boxes
                .push((RectF { x: 0.0, y: 0.0, w, h }, HitTarget::OverlayBackdrop));
            let alpha = state.anim_overlay_alpha.max(0.25);
            if let (Ok(bg_a), Ok(txt_a), Ok(hov_a), Ok(div_a)) = (
                self.brush_alpha(&t.bg_header, alpha),
                self.brush_alpha(&t.text_primary, alpha),
                self.brush_alpha(&t.bg_row_hover, alpha),
                self.brush_alpha(&t.divider, alpha),
            ) {
                let tags = [
                    (0usize, cfg.info_tags.file_type, strings.info_tag_type),
                    (1, cfg.info_tags.size, strings.info_tag_size),
                    (2, cfg.info_tags.location, strings.info_tag_location),
                    (3, cfg.info_tags.modified, strings.info_tag_modified),
                    (4, cfg.info_tags.created, strings.info_tag_created),
                    (5, cfg.info_tags.attrs, strings.info_tag_attrs),
                    (6, cfg.info_tags.drive, strings.info_tag_drive),
                ];
                let pw = 210.0;
                let item_h = 28.0;
                let ph = tags.len() as f32 * item_h + 12.0;
                let px = pad;
                let py = (h - pad - 34.0 - ph).max(pad);
                let box_r = RectF { x: px, y: py, w: pw, h: ph };
                self.fill_rounded(box_r, 8.0, &bg_a);
                self.stroke_rounded(box_r, 8.0, &div_a, 1.0);
                self.hit_boxes.push((box_r, HitTarget::OverlayPanel));
                for (row_i, (idx, on, lbl)) in tags.iter().enumerate() {
                    let rr = RectF {
                        x: px + 6.0,
                        y: py + 6.0 + row_i as f32 * item_h,
                        w: pw - 12.0,
                        h: item_h,
                    };
                    if hover == HitTarget::InfoTagToggle(*idx) {
                        self.fill_rounded(rr, 5.0, &hov_a);
                    }
                    let txt = format!("[{}] {}", if *on { "x" } else { " " }, lbl);
                    self.draw_text(
                        &txt,
                        &self.fmt_row,
                        RectF { x: rr.x + 8.0, w: rr.w - 12.0, ..rr },
                        &txt_a,
                    );
                    self.hit_boxes.push((rr, HitTarget::InfoTagToggle(*idx)));
                }
            }
        }

        // 10. Recent search history dropdown in MainWindow (`Alt+↓`)
        if state.history_open && !state.history.entries.is_empty() {
            self.hit_boxes
                .push((RectF { x: 0.0, y: 0.0, w, h }, HitTarget::OverlayBackdrop));
            self.hit_boxes.extend_from_slice(&top_bar_hits);
            let vis_n = state.history.entries.len().min(HISTORY_VISIBLE_ROWS);
            let start = state.history_scroll.min(state.history.entries.len().saturating_sub(vis_n));
            let header_h = 24.0;
            let foot_h = 28.0;
            let pw = search_r.w.clamp(240.0, 460.0);
            let ph = header_h + vis_n as f32 * HISTORY_ROW_H + foot_h + 6.0;
            let px = search_r.x;
            let py = (search_r.y + search_r.h + 4.0).min((h - ph - pad).max(pad));
            let box_r = RectF { x: px, y: py, w: pw, h: ph };
            if let (Ok(bg_a), Ok(sel_a), Ok(hov_a), Ok(div_a)) = (
                self.brush_alpha(&t.bg_header, 0.98),
                self.brush_alpha(&t.bg_row_selected, 0.98),
                self.brush_alpha(&t.bg_row_hover, 0.98),
                self.brush_alpha(&t.divider, 0.95),
            ) {
                self.fill_rounded(box_r, 8.0, &bg_a);
                self.stroke_rounded(box_r, 8.0, &div_a, 1.0);
                self.hit_boxes.push((box_r, HitTarget::OverlayPanel));
                self.draw_text(
                    strings.history_header,
                    &self.fmt_badge,
                    RectF { x: px + 12.0, y: py + 4.0, w: pw - 24.0, h: header_h - 4.0 },
                    &b_sub,
                );
                for (i, q_str) in state.history.entries[start..start + vis_n].iter().enumerate() {
                    let h_idx = start + i;
                    let rr = RectF {
                        x: px + 6.0,
                        y: py + header_h + i as f32 * HISTORY_ROW_H,
                        w: pw - 12.0,
                        h: HISTORY_ROW_H,
                    };
                    if h_idx == state.history_index {
                        self.fill_rounded(rr, 5.0, &sel_a);
                    } else if hover == HitTarget::HistoryItem(h_idx)
                        || hover == HitTarget::HistoryDelete(h_idx)
                    {
                        self.fill_rounded(rr, 5.0, &hov_a);
                    }
                    self.draw_text(
                        q_str,
                        &self.fmt_row,
                        RectF { x: rr.x + 8.0, y: rr.y, w: (rr.w - 34.0).max(20.0), h: rr.h },
                        &b_txt,
                    );
                    let del_r = RectF { x: rr.x + rr.w - 24.0, y: rr.y + 4.0, w: 20.0, h: rr.h - 8.0 };
                    self.draw_text(
                        "×",
                        &self.fmt_info,
                        RectF { x: del_r.x + 6.0, ..del_r },
                        if hover == HitTarget::HistoryDelete(h_idx) { &b_acc } else { &b_sub },
                    );
                    self.hit_boxes.push((rr, HitTarget::HistoryItem(h_idx)));
                    self.hit_boxes.push((del_r, HitTarget::HistoryDelete(h_idx)));
                }
                let fy = py + header_h + vis_n as f32 * HISTORY_ROW_H + 2.0;
                unsafe {
                    self.target.DrawLine(
                        D2D_POINT_2F { x: px + 8.0, y: fy },
                        D2D_POINT_2F { x: px + pw - 8.0, y: fy },
                        &div_a,
                        0.8,
                        None,
                    );
                }
                let clr_r = RectF { x: px + 6.0, y: fy + 2.0, w: pw - 12.0, h: foot_h - 4.0 };
                if hover == HitTarget::HistoryClear {
                    self.fill_rounded(clr_r, 5.0, &hov_a);
                }
                self.draw_text(
                    strings.history_clear,
                    &self.fmt_badge,
                    RectF { x: clr_r.x + 8.0, ..clr_r },
                    &b_sub,
                );
                self.hit_boxes.push((clr_r, HitTarget::HistoryClear));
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
                s.item_export_csv.into(),
                s.item_export_txt.into(),
                s.item_hide_to_tray.into(),
                s.item_exit.into(),
            ],
            1 => vec![
                s.item_switch_floating.into(),
                s.item_toggle_fullscreen.into(),
                format!("[{}] {}", if cfg.show_col_size { "x" } else { " " }, s.item_col_size),
                format!("[{}] {}", if cfg.show_col_type { "x" } else { " " }, s.item_col_type),
            ],
            2 => vec![
                s.item_filter_all.into(),
                s.item_filter_folders.into(),
                s.item_filter_files.into(),
                s.item_filter_images.into(),
                s.item_filter_docs.into(),
                s.item_filter_media.into(),
                s.item_filter_archives.into(),
                s.item_filter_code.into(),
                s.item_filter_exe.into(),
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
        h: f32,
        settings_scroll: f32,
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
        let mw = 356.0;
        let content_h = SETTINGS_CONTENT_H;
        let panel_h = content_h.min((h - pad * 2.0).max(160.0));
        let max_scroll = (content_h - panel_h).max(0.0);
        let scroll = settings_scroll.clamp(0.0, max_scroll);
        let mx = (anchor.x + anchor.w - mw).max(pad);
        let my_panel = (anchor.y + anchor.h + 6.0 + slide_y).min((h - panel_h - pad).max(pad));
        let panel_r = RectF { x: mx, y: my_panel, w: mw, h: panel_h };
        self.fill_rounded(panel_r, 10.0, b_bg);
        self.stroke_rounded(panel_r, 10.0, b_border, 1.0);
        self.hit_boxes.push((panel_r, HitTarget::OverlayPanel));

        unsafe {
            self.target
                .PushAxisAlignedClip(&panel_r.to_d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }
        let my = my_panel - scroll;

        let is_es = s.info_folder == "Carpeta";
        self.draw_text(
            s.settings_title,
            &self.fmt_header,
            RectF { x: mx + 14.0, y: my + 8.0, w: mw - 28.0, h: 24.0 },
            b_txt,
        );

        // 1. Curated preset grid (4 dark + 3 light)
        self.draw_text(
            s.settings_theme,
            &self.fmt_info,
            RectF { x: mx + 14.0, y: my + 34.0, w: mw - 28.0, h: 18.0 },
            b_sub,
        );
        let dark_presets = [
            ThemePreset::DarkUnified,
            ThemePreset::Obsidian,
            ThemePreset::Midnight,
            ThemePreset::Forest,
        ];
        let light_presets = [
            ThemePreset::LightUnified,
            ThemePreset::NordLight,
            ThemePreset::WarmSand,
        ];
        let pw4 = (mw - 28.0 - 18.0) / 4.0;
        for (i, preset) in dark_presets.iter().enumerate() {
            let rect = RectF {
                x: mx + 14.0 + i as f32 * (pw4 + 6.0),
                y: my + 54.0,
                w: pw4,
                h: 24.0,
            };
            if cfg.theme_preset == *preset {
                self.fill_rounded(rect, 5.0, b_sel);
                self.stroke_rounded(rect, 5.0, b_acc, 1.0);
            } else {
                if hover == HitTarget::SettingsTheme(*preset) {
                    self.fill_rounded(rect, 5.0, b_hov);
                }
                self.stroke_rounded(rect, 5.0, b_border, 0.9);
            }
            let (_, _, acc_hex) = preset.palette_rgb();
            if let Ok(sw) = self.brush(acc_hex) {
                self.fill_rounded(
                    RectF { x: rect.x + 6.0, y: rect.y + 8.0, w: 8.0, h: 8.0 },
                    4.0,
                    &sw,
                );
            }
            let lbl = if is_es { preset.label_es() } else { preset.label_en() };
            self.draw_text(
                lbl,
                &self.fmt_badge,
                RectF { x: rect.x + 18.0, w: rect.w - 22.0, ..rect },
                b_txt,
            );
            self.push_clipped_hit(panel_r, rect, HitTarget::SettingsTheme(*preset));
        }
        let pw3 = (mw - 28.0 - 12.0) / 3.0;
        for (i, preset) in light_presets.iter().enumerate() {
            let rect = RectF {
                x: mx + 14.0 + i as f32 * (pw3 + 6.0),
                y: my + 84.0,
                w: pw3,
                h: 24.0,
            };
            if cfg.theme_preset == *preset {
                self.fill_rounded(rect, 5.0, b_sel);
                self.stroke_rounded(rect, 5.0, b_acc, 1.0);
            } else {
                if hover == HitTarget::SettingsTheme(*preset) {
                    self.fill_rounded(rect, 5.0, b_hov);
                }
                self.stroke_rounded(rect, 5.0, b_border, 0.9);
            }
            let (_, _, acc_hex) = preset.palette_rgb();
            if let Ok(sw) = self.brush(acc_hex) {
                self.fill_rounded(
                    RectF { x: rect.x + 8.0, y: rect.y + 8.0, w: 8.0, h: 8.0 },
                    4.0,
                    &sw,
                );
            }
            let lbl = if is_es { preset.label_es() } else { preset.label_en() };
            self.draw_text(
                lbl,
                &self.fmt_badge,
                RectF { x: rect.x + 20.0, w: rect.w - 24.0, ..rect },
                b_txt,
            );
            self.push_clipped_hit(panel_r, rect, HitTarget::SettingsTheme(*preset));
        }

        // 2. Antigravity-style custom HSV Color Picker (`Background`, `Foreground`, `Accent`)
        let div_cp = my + 116.0;
        unsafe {
            self.target.DrawLine(
                D2D_POINT_2F { x: mx + 14.0, y: div_cp },
                D2D_POINT_2F { x: mx + mw - 14.0, y: div_cp },
                b_border,
                1.0,
                None,
            );
        }
        let tab_y = my + 124.0;
        let tab_w = (mw - 28.0 - 12.0) / 3.0;
        for (i, (tgt, lbl)) in [
            (ColorTokenTarget::Background, "Background"),
            (ColorTokenTarget::Foreground, "Foreground"),
            (ColorTokenTarget::Accent, "Accent"),
        ]
        .iter()
        .enumerate()
        {
            let tr = RectF {
                x: mx + 14.0 + i as f32 * (tab_w + 6.0),
                y: tab_y,
                w: tab_w,
                h: 24.0,
            };
            let active = self.active_color_target == *tgt;
            if active {
                self.fill_rounded(tr, 5.0, b_sel);
                self.stroke_rounded(tr, 5.0, b_acc, 1.0);
            } else {
                if hover == HitTarget::SettingsColorTarget(*tgt) {
                    self.fill_rounded(tr, 5.0, b_hov);
                }
                self.stroke_rounded(tr, 5.0, b_border, 0.9);
            }
            if let Ok(sw) = self.brush(cfg.get_custom_color(*tgt)) {
                self.fill_rounded(
                    RectF { x: tr.x + 6.0, y: tr.y + 6.0, w: 12.0, h: 12.0 },
                    3.0,
                    &sw,
                );
                self.stroke_rounded(
                    RectF { x: tr.x + 6.0, y: tr.y + 6.0, w: 12.0, h: 12.0 },
                    3.0,
                    b_border,
                    0.8,
                );
            }
            self.draw_text(
                lbl,
                &self.fmt_badge,
                RectF { x: tr.x + 22.0, w: tr.w - 26.0, ..tr },
                if active { b_txt } else { b_sub },
            );
            self.push_clipped_hit(panel_r, tr, HitTarget::SettingsColorTarget(*tgt));
        }

        let active_hex = cfg.get_custom_color(self.active_color_target);
        let (hue, sat, val) = hex_to_hsv(active_hex);

        // 2D Saturation / Value square (white top-left, hue top-right, black bottom)
        let sv_r = RectF {
            x: mx + 14.0,
            y: my + 154.0,
            w: mw - 28.0,
            h: 88.0,
        };
        self.sv_rect = sv_r;
        if let Some(bmp) = self.color_picker.sv_bitmap(&self.target, hue) {
            self.draw_icon(&bmp, sv_r, 1.0);
        }
        self.stroke_rounded(sv_r, 2.0, b_border, 1.0);
        // Handle circle inside SV square
        let hx = sv_r.x + sat.clamp(0.0, 1.0) * sv_r.w;
        let hy = sv_r.y + (1.0 - val.clamp(0.0, 1.0)) * sv_r.h;
        if let Ok(b_wht) = self.brush("#FFFFFF") {
            self.stroke_rounded(
                RectF { x: hx - 6.0, y: hy - 6.0, w: 12.0, h: 12.0 },
                6.0,
                &b_wht,
                1.8,
            );
        }
        if let Ok(b_blk) = self.brush("#000000") {
            self.stroke_rounded(
                RectF { x: hx - 4.5, y: hy - 4.5, w: 9.0, h: 9.0 },
                4.5,
                &b_blk,
                1.0,
            );
        }
        self.push_clipped_hit(panel_r, sv_r, HitTarget::SettingsColorSvPad);

        // Horizontal Hue spectrum slider
        let hue_r = RectF {
            x: mx + 14.0,
            y: my + 248.0,
            w: mw - 28.0,
            h: 14.0,
        };
        self.hue_rect = hue_r;
        if let Some(hbmp) = self.color_picker.hue_bitmap(&self.target) {
            self.draw_icon(&hbmp, hue_r, 1.0);
        }
        self.stroke_rounded(hue_r, 2.0, b_border, 1.0);
        let hpx = hue_r.x + (hue / 360.0).clamp(0.0, 1.0) * hue_r.w;
        if let Ok(b_wht) = self.brush("#FFFFFF") {
            self.fill_rounded(
                RectF { x: hpx - 3.0, y: hue_r.y - 2.0, w: 6.0, h: hue_r.h + 4.0 },
                2.0,
                &b_wht,
            );
            self.stroke_rounded(
                RectF { x: hpx - 3.0, y: hue_r.y - 2.0, w: 6.0, h: hue_r.h + 4.0 },
                2.0,
                b_border,
                1.0,
            );
        }
        self.push_clipped_hit(panel_r, hue_r, HitTarget::SettingsColorHueBar);

        // Hex readout + Reset button
        let hex_y = my + 268.0;
        let hex_box = RectF { x: mx + 14.0, y: hex_y, w: 120.0, h: 24.0 };
        self.fill_rounded(hex_box, 5.0, b_hov);
        self.stroke_rounded(hex_box, 5.0, b_border, 0.9);
        if let Ok(sw) = self.brush(active_hex) {
            self.fill_rounded(
                RectF { x: hex_box.x + 6.0, y: hex_box.y + 6.0, w: 12.0, h: 12.0 },
                3.0,
                &sw,
            );
        }
        self.draw_text(
            active_hex,
            &self.fmt_info,
            RectF { x: hex_box.x + 24.0, w: hex_box.w - 28.0, ..hex_box },
            b_txt,
        );
        let r_reset = RectF { x: mx + mw - 110.0, y: hex_y, w: 96.0, h: 24.0 };
        if hover == HitTarget::SettingsColorReset {
            self.fill_rounded(r_reset, 5.0, b_hov);
        }
        self.stroke_rounded(r_reset, 5.0, b_border, 0.9);
        self.draw_text(
            s.settings_reset_colors,
            &self.fmt_badge,
            RectF { x: r_reset.x + 12.0, w: r_reset.w - 16.0, ..r_reset },
            b_sub,
        );
        self.push_clipped_hit(panel_r, r_reset, HitTarget::SettingsColorReset);

        let div_mid = my + 300.0;
        unsafe {
            self.target.DrawLine(
                D2D_POINT_2F { x: mx + 14.0, y: div_mid },
                D2D_POINT_2F { x: mx + mw - 14.0, y: div_mid },
                b_border,
                1.0,
                None,
            );
        }

        // 3. Language + Compact Preferences
        let lang_w = (mw - 28.0 - 12.0) / 3.0;
        for (i, (pref, lbl)) in [
            (LanguagePref::Auto, "Auto"),
            (LanguagePref::Es, "Español"),
            (LanguagePref::En, "English"),
        ]
        .iter()
        .enumerate()
        {
            let r = RectF {
                x: mx + 14.0 + (i as f32) * (lang_w + 6.0),
                y: my + 310.0,
                w: lang_w,
                h: 26.0,
            };
            if cfg.language == *pref {
                self.fill_rounded(r, 6.0, b_sel);
                self.stroke_rounded(r, 6.0, b_acc, 1.0);
            } else {
                if hover == HitTarget::SettingsLang(*pref) {
                    self.fill_rounded(r, 6.0, b_hov);
                }
                self.stroke_rounded(r, 6.0, b_border, 0.9);
            }
            self.draw_text(lbl, &self.fmt_info, RectF { x: r.x + 10.0, ..r }, b_txt);
            self.push_clipped_hit(panel_r, r, HitTarget::SettingsLang(*pref));
        }

        // Preferences row 1: relative dates & dim weak
        let half_w = (mw - 28.0 - 8.0) * 0.5;
        let r_rel = RectF { x: mx + 14.0, y: my + 344.0, w: half_w, h: 24.0 };
        if hover == HitTarget::SettingsToggleRelativeDates {
            self.fill_rounded(r_rel, 5.0, b_hov);
        }
        self.draw_text(
            &format!("[{}] {}", if cfg.relative_dates { "x" } else { " " }, s.settings_relative_dates),
            &self.fmt_info,
            RectF { x: r_rel.x + 4.0, ..r_rel },
            b_txt,
        );
        self.push_clipped_hit(panel_r, r_rel, HitTarget::SettingsToggleRelativeDates);

        let r_dim = RectF { x: mx + 14.0 + half_w + 8.0, y: my + 344.0, w: half_w, h: 24.0 };
        if hover == HitTarget::SettingsToggleDimWeak {
            self.fill_rounded(r_dim, 5.0, b_hov);
        }
        self.draw_text(
            &format!("[{}] {}", if cfg.dim_weak_results { "x" } else { " " }, s.settings_dim_weak),
            &self.fmt_info,
            RectF { x: r_dim.x + 4.0, ..r_dim },
            b_txt,
        );
        self.push_clipped_hit(panel_r, r_dim, HitTarget::SettingsToggleDimWeak);

        // Floating bar entrance animation selector (SpringPop vs CenterExpand)
        let ent_y = my + 372.0;
        for (i, (is_center, lbl)) in [
            (false, s.settings_entrance_spring),
            (true, s.settings_entrance_center),
        ]
        .iter()
        .enumerate()
        {
            let r = RectF {
                x: mx + 14.0 + i as f32 * (half_w + 8.0),
                y: ent_y,
                w: half_w,
                h: 24.0,
            };
            let active = cfg.floating_center_expand == *is_center;
            if active {
                self.fill_rounded(r, 5.0, b_sel);
                self.stroke_rounded(r, 5.0, b_acc, 1.0);
            } else {
                if hover == HitTarget::SettingsEntrance(*is_center) {
                    self.fill_rounded(r, 5.0, b_hov);
                }
                self.stroke_rounded(r, 5.0, b_border, 0.9);
            }
            self.draw_text(lbl, &self.fmt_badge, RectF { x: r.x + 12.0, ..r }, b_txt);
            self.push_clipped_hit(panel_r, r, HitTarget::SettingsEntrance(*is_center));
        }

        // Side-by-side interactive Hotkey capture buttons (Floating bar + Return to main)
        let hk_col_w = (mw - 36.0) * 0.5;
        let hk_x_left = mx + 14.0;
        let hk_x_right = hk_x_left + hk_col_w + 8.0;

        self.draw_text(
            s.settings_hotkey,
            &self.fmt_badge,
            RectF { x: hk_x_left, y: my + 402.0, w: hk_col_w, h: 16.0 },
            b_sub,
        );
        let r_hk = RectF { x: hk_x_left, y: my + 420.0, w: hk_col_w, h: 28.0 };
        let cap_global = state.capturing_hotkey == Some(HotkeySlot::GlobalFloating);
        if cap_global {
            self.fill_rounded(r_hk, 6.0, b_sel);
            self.stroke_rounded(r_hk, 6.0, b_acc, 1.3);
        } else {
            if hover == HitTarget::SettingsHotkey {
                self.fill_rounded(r_hk, 6.0, b_hov);
            }
            self.stroke_rounded(r_hk, 6.0, b_border, 0.9);
        }
        let hk_label = if cap_global {
            s.settings_hotkey_prompt.to_string()
        } else {
            cfg.hotkey.display_label()
        };
        self.draw_text(
            &hk_label,
            &self.fmt_info,
            RectF { x: r_hk.x + 8.0, w: (r_hk.w - 16.0).max(20.0), ..r_hk },
            b_txt,
        );
        self.push_clipped_hit(panel_r, r_hk, HitTarget::SettingsHotkey);

        self.draw_text(
            s.settings_open_main_hotkey,
            &self.fmt_badge,
            RectF { x: hk_x_right, y: my + 402.0, w: hk_col_w, h: 16.0 },
            b_sub,
        );
        let r_main_hk = RectF { x: hk_x_right, y: my + 420.0, w: hk_col_w, h: 28.0 };
        let cap_main = state.capturing_hotkey == Some(HotkeySlot::OpenMain);
        if cap_main {
            self.fill_rounded(r_main_hk, 6.0, b_sel);
            self.stroke_rounded(r_main_hk, 6.0, b_acc, 1.3);
        } else {
            if hover == HitTarget::SettingsOpenMainHotkey {
                self.fill_rounded(r_main_hk, 6.0, b_hov);
            }
            self.stroke_rounded(r_main_hk, 6.0, b_border, 0.9);
        }
        let main_hk_label = if cap_main {
            s.settings_hotkey_prompt.to_string()
        } else {
            cfg.open_main_hotkey.display_label()
        };
        self.draw_text(
            &main_hk_label,
            &self.fmt_info,
            RectF { x: r_main_hk.x + 8.0, w: (r_main_hk.w - 16.0).max(20.0), ..r_main_hk },
            b_txt,
        );
        self.push_clipped_hit(panel_r, r_main_hk, HitTarget::SettingsOpenMainHotkey);

        // QuickLook preview hotkey capture button + follow-selection toggle
        self.draw_text(
            s.settings_preview_hotkey,
            &self.fmt_badge,
            RectF { x: mx + 14.0, y: my + 454.0, w: mw - 28.0, h: 16.0 },
            b_sub,
        );
        let r_prev_hk = RectF { x: mx + 14.0, y: my + 470.0, w: mw - 28.0, h: 28.0 };
        let cap_prev = state.capturing_hotkey == Some(HotkeySlot::Preview);
        if cap_prev {
            self.fill_rounded(r_prev_hk, 6.0, b_sel);
            self.stroke_rounded(r_prev_hk, 6.0, b_acc, 1.3);
        } else {
            if hover == HitTarget::SettingsPreviewHotkey {
                self.fill_rounded(r_prev_hk, 6.0, b_hov);
            }
            self.stroke_rounded(r_prev_hk, 6.0, b_border, 0.9);
        }
        let prev_hk_label = if cap_prev {
            s.settings_hotkey_prompt.to_string()
        } else {
            cfg.preview_hotkey.display_label()
        };
        self.draw_text(
            &prev_hk_label,
            &self.fmt_info,
            RectF { x: r_prev_hk.x + 8.0, w: (r_prev_hk.w - 16.0).max(20.0), ..r_prev_hk },
            b_txt,
        );
        self.push_clipped_hit(panel_r, r_prev_hk, HitTarget::SettingsPreviewHotkey);

        let r_prev_follow = RectF { x: mx + 14.0, y: my + 502.0, w: mw - 28.0, h: 22.0 };
        if hover == HitTarget::SettingsTogglePreviewFollow {
            self.fill_rounded(r_prev_follow, 5.0, b_hov);
        }
        let follow_lbl = format!(
            "[{}] {}",
            if cfg.preview_follow_selection { "x" } else { " " },
            s.settings_preview_follow
        );
        self.draw_text(
            &follow_lbl,
            &self.fmt_info,
            RectF { x: r_prev_follow.x + 4.0, ..r_prev_follow },
            b_txt,
        );
        self.push_clipped_hit(panel_r, r_prev_follow, HitTarget::SettingsTogglePreviewFollow);

        // Startup toggle
        let r_start = RectF { x: mx + 14.0, y: my + 524.0, w: mw - 28.0, h: 22.0 };
        if hover == HitTarget::SettingsToggleStartup {
            self.fill_rounded(r_start, 5.0, b_hov);
        }
        let start_lbl = format!(
            "[{}] {}",
            if cfg.start_with_windows { "x" } else { " " },
            s.settings_start_windows
        );
        self.draw_text(&start_lbl, &self.fmt_info, RectF { x: r_start.x + 4.0, ..r_start }, b_txt);
        self.push_clipped_hit(panel_r, r_start, HitTarget::SettingsToggleStartup);

        // Close button behavior toggle (tray vs full exit)
        let r_close_mode = RectF { x: mx + 14.0, y: my + 546.0, w: mw - 28.0, h: 22.0 };
        if hover == HitTarget::SettingsToggleCloseExits {
            self.fill_rounded(r_close_mode, 5.0, b_hov);
        }
        let close_mode_lbl = format!(
            "[{}] {}",
            if cfg.close_exits_app { "x" } else { " " },
            s.settings_close_exits
        );
        self.draw_text(
            &close_mode_lbl,
            &self.fmt_info,
            RectF { x: r_close_mode.x + 4.0, ..r_close_mode },
            b_txt,
        );
        self.push_clipped_hit(panel_r, r_close_mode, HitTarget::SettingsToggleCloseExits);

        // App-only prefix setting (default `>`)
        self.draw_text(
            s.settings_app_prefix,
            &self.fmt_badge,
            RectF { x: mx + 14.0, y: my + 572.0, w: mw - 28.0, h: 16.0 },
            b_sub,
        );
        let r_app_pfx = RectF { x: mx + 14.0, y: my + 590.0, w: mw - 28.0, h: 26.0 };
        if state.editing_app_prefix {
            self.fill_rounded(r_app_pfx, 6.0, b_sel);
            self.stroke_rounded(r_app_pfx, 6.0, b_acc, 1.3);
        } else {
            if hover == HitTarget::SettingsAppPrefix {
                self.fill_rounded(r_app_pfx, 6.0, b_hov);
            }
            self.stroke_rounded(r_app_pfx, 6.0, b_border, 0.9);
        }
        let pfx_label = if state.editing_app_prefix && cfg.app_prefix.is_empty() {
            s.settings_app_prefix_prompt.to_string()
        } else if state.editing_app_prefix {
            format!("{}|", cfg.app_prefix)
        } else {
            cfg.app_prefix.clone()
        };
        self.draw_text(
            &pfx_label,
            &self.fmt_info,
            RectF { x: r_app_pfx.x + 8.0, w: (r_app_pfx.w - 16.0).max(20.0), ..r_app_pfx },
            b_txt,
        );
        self.push_clipped_hit(panel_r, r_app_pfx, HitTarget::SettingsAppPrefix);

        // Quick action: open floating bar + Close button
        let r_float = RectF { x: mx + 14.0, y: my + 622.0, w: mw - 114.0, h: 28.0 };
        if hover == HitTarget::SettingsOpenFloating {
            self.fill_rounded(r_float, 6.0, b_hov);
        }
        self.stroke_rounded(r_float, 6.0, b_border, 0.9);
        self.draw_text(
            s.item_switch_floating,
            &self.fmt_info,
            RectF { x: r_float.x + 10.0, ..r_float },
            b_txt,
        );
        self.push_clipped_hit(panel_r, r_float, HitTarget::SettingsOpenFloating);

        let r_close = RectF { x: mx + mw - 92.0, y: my + 622.0, w: 78.0, h: 28.0 };
        self.fill_rounded(r_close, 6.0, b_sel);
        self.draw_text(
            s.settings_close,
            &self.fmt_info,
            RectF { x: r_close.x + 16.0, ..r_close },
            b_txt,
        );
        self.push_clipped_hit(panel_r, r_close, HitTarget::SettingsClose);

        unsafe {
            self.target.PopAxisAlignedClip();
        }

        if max_scroll > 0.5 {
            let track_h = (panel_h - 16.0).max(24.0);
            let thumb_h = (track_h * (panel_h / content_h)).clamp(24.0, track_h);
            let frac = (scroll / max_scroll).clamp(0.0, 1.0);
            let thumb_r = RectF {
                x: mx + mw - 6.0,
                y: my_panel + 8.0 + (track_h - thumb_h) * frac,
                w: 3.5,
                h: thumb_h,
            };
            self.fill_rounded(thumb_r, 1.75, b_sub);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_floating_contents(
        &mut self,
        rt: &ID2D1RenderTarget,
        state: &AppState,
        cfg: &AppConfig,
        strings: &Strings,
        meta: &MetadataCache,
        real_icons: &RealIconCache,
        toast_text: Option<&str>,
        hover: HitTarget,
        card_h: f32,
        width_frac: f32,
    ) {
        self.scrollbar = ScrollbarMetrics::default();
        self.row_hit_bounds.clear();
        let dark = cfg.is_dark();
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

        // Inset 0.75 DIP on all sides so the antialiased curve & stroke never clip at bitmap edges.
        // When `CenterExpand` is active (`width_frac < 1.0`), the pill expands symmetrically from center.
        let eff_w = (FLOATING_W * width_frac).clamp(48.0, FLOATING_W);
        let card_x = (FLOATING_W - eff_w) * 0.5;
        let card_r = RectF {
            x: card_x + 0.75,
            y: 0.75,
            w: eff_w - 1.5,
            h: card_h - 1.5,
        };
        let rad = 22.25_f32.min(card_r.h * 0.5).min(card_r.w * 0.5);
        fill_rr(card_r, rad, &b_win);
        stroke_rr(card_r, rad, if state.focused { &b_acc } else { &b_div }, 1.2);
        let clip_center = width_frac < 0.999;
        if clip_center {
            unsafe {
                rt.PushAxisAlignedClip(
                    &D2D_RECT_F {
                        left: card_r.x + 2.0,
                        top: card_r.y,
                        right: (card_r.x + card_r.w - 2.0).max(card_r.x + 2.0),
                        bottom: card_r.y + card_r.h,
                    },
                    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                );
            }
        }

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

        if card_h > FLOATING_COMPACT_H + 10.0 {
            let is_es = strings.info_folder == "Carpeta";
            let now_unix = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let Ok(b_badge_bg) = (unsafe {
                rt.CreateSolidColorBrush(&color_f_alpha(&t.bg_row_hover, 0.95), None)
            }) else {
                return;
            };
            let Ok(b_match_bg) = (unsafe {
                rt.CreateSolidColorBrush(&color_f_alpha(&t.accent, 0.28), None)
            }) else {
                return;
            };
            let Ok(b_action_bg) = (unsafe {
                rt.CreateSolidColorBrush(&color_f_alpha(&t.bg_header, 0.95), None)
            }) else {
                return;
            };
            let Ok(b_action_hov) = (unsafe {
                rt.CreateSolidColorBrush(&color_f_alpha(&t.accent, 0.30), None)
            }) else {
                return;
            };

            unsafe {
                rt.DrawLine(
                    D2D_POINT_2F { x: 16.0, y: FLOATING_HEADER_H },
                    D2D_POINT_2F { x: FLOATING_W - 16.0, y: FLOATING_HEADER_H },
                    &b_div,
                    1.0,
                    None,
                );
            }

            let list_top = FLOATING_HEADER_H + FLOATING_LIST_PAD_Y;
            let footer_y = card_h - FLOATING_FOOTER_H;
            let list_clip_bottom = (footer_y - 2.0).max(list_top);
            let list_h = (list_clip_bottom - list_top).max(0.0);

            unsafe {
                rt.PushAxisAlignedClip(
                    &D2D_RECT_F {
                        left: 4.0,
                        top: FLOATING_HEADER_H + 1.0,
                        right: FLOATING_W - 4.0,
                        bottom: list_clip_bottom,
                    },
                    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                );
            }

            if state.history_open && !state.history.entries.is_empty() {
                let vis_n = state.history.entries.len().min(HISTORY_VISIBLE_ROWS);
                let start = state
                    .history_scroll
                    .min(state.history.entries.len().saturating_sub(vis_n));
                draw_txt(
                    strings.history_header,
                    &self.fmt_badge,
                    RectF {
                        x: 20.0,
                        y: FLOATING_HEADER_H + 4.0,
                        w: FLOATING_W - 40.0,
                        h: 18.0,
                    },
                    &b_sub,
                );
                let h_top = FLOATING_HEADER_H + 24.0;
                for (i, q_str) in state.history.entries[start..start + vis_n].iter().enumerate() {
                    let h_idx = start + i;
                    let rr = RectF {
                        x: 10.0,
                        y: h_top + i as f32 * HISTORY_ROW_H,
                        w: FLOATING_W - 20.0,
                        h: HISTORY_ROW_H,
                    };
                    if h_idx == state.history_index {
                        fill_rr(rr, 6.0, &b_sel);
                    } else if hover == HitTarget::HistoryItem(h_idx)
                        || hover == HitTarget::HistoryDelete(h_idx)
                    {
                        fill_rr(rr, 6.0, &b_hov);
                    }
                    draw_txt(
                        q_str,
                        &self.fmt_row,
                        RectF { x: rr.x + 10.0, y: rr.y, w: (rr.w - 38.0).max(20.0), h: rr.h },
                        &b_txt,
                    );
                    let del_r = RectF {
                        x: rr.x + rr.w - 26.0,
                        y: rr.y + 4.0,
                        w: 22.0,
                        h: rr.h - 8.0,
                    };
                    draw_txt(
                        "×",
                        &self.fmt_info,
                        RectF { x: del_r.x + 6.0, ..del_r },
                        if hover == HitTarget::HistoryDelete(h_idx) {
                            &b_acc
                        } else {
                            &b_sub
                        },
                    );
                    self.hit_boxes.push((rr, HitTarget::HistoryItem(h_idx)));
                    self.hit_boxes.push((del_r, HitTarget::HistoryDelete(h_idx)));
                }
                let clr_r = RectF {
                    x: 14.0,
                    y: (card_h - 26.0).max(h_top + 10.0),
                    w: 140.0,
                    h: 22.0,
                };
                if hover == HitTarget::HistoryClear {
                    fill_rr(clr_r, 5.0, &b_hov);
                }
                draw_txt(
                    strings.history_clear,
                    &self.fmt_badge,
                    RectF { x: clr_r.x + 6.0, ..clr_r },
                    &b_sub,
                );
                self.hit_boxes.push((clr_r, HitTarget::HistoryClear));
                unsafe {
                    rt.PopAxisAlignedClip();
                }
                if clip_center {
                    unsafe {
                        rt.PopAxisAlignedClip();
                    }
                }
                return;
            }

            if let Some(err) = &state.status_error {
                draw_txt(
                    err,
                    &self.fmt_row,
                    RectF {
                        x: 20.0,
                        y: list_top,
                        w: FLOATING_W - 40.0,
                        h: ROW_HEIGHT_FLOAT - 4.0,
                    },
                    &b_sub,
                );
            } else if !state.connected {
                draw_txt(
                    strings.status_disconnected,
                    &self.fmt_row,
                    RectF {
                        x: 20.0,
                        y: list_top,
                        w: FLOATING_W - 40.0,
                        h: ROW_HEIGHT_FLOAT - 4.0,
                    },
                    &b_sub,
                );
            } else if state.app_mode && state.app_rows.is_empty() {
                draw_txt(
                    strings.app_no_results,
                    &self.fmt_row,
                    RectF {
                        x: 20.0,
                        y: list_top,
                        w: FLOATING_W - 40.0,
                        h: ROW_HEIGHT_FLOAT - 4.0,
                    },
                    &b_sub,
                );
            } else if !state.app_mode && state.app_rows.is_empty() && state.rows.is_empty() {
                draw_txt(
                    strings.float_no_results,
                    &self.fmt_row,
                    RectF {
                        x: 20.0,
                        y: list_top,
                        w: FLOATING_W - 40.0,
                        h: ROW_HEIGHT_FLOAT - 4.0,
                    },
                    &b_sub,
                );
            } else {
                let max_slots = ((list_h / ROW_HEIGHT_FLOAT).ceil() as usize).min(FLOATING_MAX_ROWS);
                let app_vis = state.app_rows.len().min(max_slots);
                let visible = if state.app_mode {
                    0
                } else {
                    max_slots.saturating_sub(app_vis).min(state.rows.len())
                };
                let show_sb = !state.app_mode && state.total_matches > FLOATING_MAX_ROWS as u64;
                let row_w = if show_sb {
                    FLOATING_W - 30.0
                } else {
                    FLOATING_W - 20.0
                };
                self.visible_rows = FLOATING_MAX_ROWS.saturating_sub(app_vis).max(1);

                for (ai, app) in state.app_rows.iter().take(app_vis).enumerate() {
                    let ry = list_top + (ai as f32) * ROW_HEIGHT_FLOAT;
                    let rr = RectF {
                        x: 10.0,
                        y: ry,
                        w: row_w,
                        h: ROW_HEIGHT_FLOAT - 4.0,
                    };
                    let is_sel = state.selected_app == Some(ai);
                    let is_hov = hover == HitTarget::AppRow(ai);
                    if is_sel {
                        fill_rr(rr, 10.0, &b_sel);
                    } else if is_hov {
                        fill_rr(rr, 10.0, &b_hov);
                    }
                    if let Some(ic) = self.dc_icons.as_mut() {
                        let app_key = format!("app:{}", app.aumid.to_ascii_lowercase());
                        let app_parse = format!(r"shell:AppsFolder\{}", app.aumid);
                        let app_bmp = ic
                            .get_real_icon(rt, real_icons, &app_key, &app_parse)
                            .or_else(|| {
                                ic.get_system_icon(
                                    rt,
                                    if app.is_store_app { "app.msix" } else { "app.exe" },
                                    false,
                                )
                            });
                        if let Some(sys_bmp) = app_bmp {
                            draw_bmp(
                                &sys_bmp,
                                RectF {
                                    x: rr.x + 12.0,
                                    y: rr.y + (rr.h - 18.0) * 0.5,
                                    w: 18.0,
                                    h: 18.0,
                                },
                                1.0,
                            );
                        }
                    }
                    let badge = if app.is_store_app {
                        strings.app_store_badge
                    } else {
                        strings.app_badge
                    };
                    let bw = (self.measure_text_width(badge, &self.fmt_badge, 60.0, 16.0) + 12.0)
                        .clamp(34.0, 62.0);
                    let right_edge = rr.x + rr.w - 12.0;
                    let br = RectF {
                        x: right_edge - bw,
                        y: rr.y + 5.0,
                        w: bw,
                        h: 16.0,
                    };
                    fill_rr(br, 4.0, &b_match_bg);
                    draw_txt(
                        badge,
                        &self.fmt_badge,
                        RectF { x: br.x + 6.0, y: br.y, w: br.w - 8.0, h: br.h },
                        &b_acc,
                    );
                    let left_x = rr.x + 38.0;
                    let name_max_w = (br.x - left_x - 10.0).max(60.0);
                    for (m0, m1) in find_app_match_ranges(&app.name, &state.query, &cfg.app_prefix) {
                        let x0 = left_x
                            + self.measure_text_width(&app.name[..m0], &self.fmt_row, name_max_w, 20.0);
                        let x1 = left_x
                            + self.measure_text_width(&app.name[..m1], &self.fmt_row, name_max_w, 20.0);
                        let hw = (x1 - x0).max(2.0).min((left_x + name_max_w) - x0);
                        if hw > 0.0 {
                            fill_rr(
                                RectF { x: x0 - 1.0, y: rr.y + 5.0, w: hw + 2.0, h: 17.0 },
                                4.0,
                                &b_match_bg,
                            );
                        }
                    }
                    draw_txt(
                        &app.name,
                        &self.fmt_row,
                        RectF { x: left_x, y: rr.y + 3.0, w: name_max_w, h: 20.0 },
                        &b_txt,
                    );
                    let sub_lbl = if app.is_store_app {
                        "Microsoft Store"
                    } else if strings.info_folder == "Carpeta" {
                        "Aplicación de Windows"
                    } else {
                        "Windows Application"
                    };
                    draw_txt(
                        sub_lbl,
                        &self.fmt_row_sub,
                        RectF { x: left_x, y: rr.y + 23.0, w: (right_edge - left_x).max(60.0), h: 16.0 },
                        &b_sub,
                    );
                    self.hit_boxes.push((rr, HitTarget::AppRow(ai)));
                }

                let file_list_top = list_top + (app_vis as f32) * ROW_HEIGHT_FLOAT;
                let multi_active = state.selected_paths.len() > 1;
                if !state.app_mode
                    && state.selected_app.is_none()
                    && app_vis == 0
                    && !multi_active
                    && state.selected_row < FLOATING_MAX_ROWS
                    && state.selected_row < state.rows.len()
                {
                    let sel_y = file_list_top + state.anim_sel_row * ROW_HEIGHT_FLOAT;
                    fill_rr(
                        RectF {
                            x: 10.0,
                            y: sel_y,
                            w: row_w,
                            h: ROW_HEIGHT_FLOAT - 4.0,
                        },
                        10.0,
                        &b_sel,
                    );
                }

                for (i, row) in state.rows.iter().take(visible).enumerate() {
                    let ry = file_list_top + (i as f32) * ROW_HEIGHT_FLOAT;
                    self.row_hit_bounds.push((i, ry, ry + ROW_HEIGHT_FLOAT));
                    let rr = RectF {
                        x: 10.0,
                        y: ry,
                        w: row_w,
                        h: ROW_HEIGHT_FLOAT - 4.0,
                    };
                    let row_hovered = matches!(
                        hover,
                        HitTarget::ResultRow(idx)
                            | HitTarget::RowSelectMargin(idx)
                            | HitTarget::RowActionReveal(idx)
                            | HitTarget::RowActionCopy(idx)
                            if idx == i
                    );
                    let full_path_chk = join_row_path(row);
                    let is_multi_sel = state.is_path_selected(&full_path_chk);
                    let row_selected = if state.selected_app.is_some() {
                        false
                    } else if multi_active {
                        is_multi_sel
                    } else {
                        is_multi_sel || i == state.selected_row
                    };
                    if (multi_active || app_vis > 0) && row_selected {
                        fill_rr(rr, 10.0, &b_sel);
                    } else if !row_selected && row_hovered {
                        fill_rr(rr, 10.0, &b_hov);
                    }

                    let row_txt_br = &b_txt;
                    let row_sub_br = &b_sub;

                    // Native system icon (18x18 centered left); real extracted logo for apps/exes/shortcuts
                    if let Some(ic) = self.dc_icons.as_mut() {
                        let row_bmp = if should_fetch_real_file_icon(&row.name, row.is_dir) {
                            let f_key = format!("file:{}", full_path_chk.to_ascii_lowercase());
                            ic.get_real_icon(rt, real_icons, &f_key, &full_path_chk)
                                .or_else(|| ic.get_system_icon(rt, &row.name, row.is_dir))
                        } else {
                            ic.get_system_icon(rt, &row.name, row.is_dir)
                        };
                        if let Some(sys_bmp) = row_bmp {
                            draw_bmp(
                                &sys_bmp,
                                RectF {
                                    x: rr.x + 12.0,
                                    y: rr.y + (rr.h - 18.0) * 0.5,
                                    w: 18.0,
                                    h: 18.0,
                                },
                                1.0,
                            );
                        }
                    }

                    let full_path = join_row_path(row);
                    let file_meta = meta.get_meta(&full_path);

                    // Right column Line 1: type badge pill + size (files only)
                    let badge = file_type_badge(&row.name, row.is_dir);
                    let size_str = if row.is_dir {
                        String::new()
                    } else {
                        file_meta
                            .as_ref()
                            .and_then(|fm| fm.size_bytes)
                            .map(format_size)
                            .unwrap_or_default()
                    };

                    let right_edge = rr.x + rr.w - 12.0;
                    let size_w = if size_str.is_empty() {
                        0.0
                    } else {
                        self.measure_text_width(&size_str, &self.fmt_row_sub, 80.0, 18.0) + 6.0
                    };
                    let badge_text_w =
                        self.measure_text_width(&badge, &self.fmt_badge, 56.0, 16.0);
                    let badge_w = (badge_text_w + 12.0).clamp(32.0, 56.0);
                    let badge_x = right_edge - size_w - badge_w - if size_w > 0.0 { 6.0 } else { 0.0 };
                    let badge_r = RectF {
                        x: badge_x,
                        y: rr.y + 5.0,
                        w: badge_w,
                        h: 16.0,
                    };
                    fill_rr(badge_r, 5.0, &b_badge_bg);
                    draw_txt(
                        &badge,
                        &self.fmt_badge,
                        RectF {
                            x: badge_r.x + 6.0,
                            y: badge_r.y,
                            w: badge_r.w - 10.0,
                            h: badge_r.h,
                        },
                        row_sub_br,
                    );
                    if size_w > 0.0 {
                        draw_txt(
                            &size_str,
                            &self.fmt_row_sub,
                            RectF {
                                x: right_edge - size_w + 2.0,
                                y: rr.y + 4.0,
                                w: size_w,
                                h: 18.0,
                            },
                            row_sub_br,
                        );
                    }

                    // Left column Line 1: filename + all matched query highlights
                    let left_x = rr.x + 38.0;
                    let name_max_w = (badge_x - left_x - 10.0).max(80.0);
                    for (m0, m1) in find_query_match_ranges(&row.name, &state.query) {
                        let x0 = left_x
                            + self.measure_text_width(
                                &row.name[..m0],
                                &self.fmt_row,
                                name_max_w,
                                20.0,
                            );
                        let x1 = left_x
                            + self.measure_text_width(
                                &row.name[..m1],
                                &self.fmt_row,
                                name_max_w,
                                20.0,
                            );
                        let hw = (x1 - x0).max(2.0).min((left_x + name_max_w) - x0);
                        if hw > 0.0 {
                            let pill_r = RectF {
                                x: x0 - 1.0,
                                y: rr.y + 5.0,
                                w: hw + 2.0,
                                h: 17.0,
                            };
                            fill_rr(pill_r, 4.0, &b_match_bg);
                            if row_selected {
                                if let Ok(b_msel) = unsafe {
                                    rt.CreateSolidColorBrush(&color_f_alpha(&t.accent, 0.42), None)
                                } {
                                    fill_rr(pill_r, 4.0, &b_msel);
                                }
                                unsafe {
                                    rt.DrawLine(
                                        D2D_POINT_2F {
                                            x: pill_r.x + 1.0,
                                            y: pill_r.y + pill_r.h,
                                        },
                                        D2D_POINT_2F {
                                            x: pill_r.x + pill_r.w - 1.0,
                                            y: pill_r.y + pill_r.h,
                                        },
                                        &b_acc,
                                        1.5,
                                        None,
                                    );
                                }
                            }
                        }
                    }
                    draw_txt(
                        &row.name,
                        &self.fmt_row,
                        RectF {
                            x: left_x,
                            y: rr.y + 3.0,
                            w: name_max_w,
                            h: 20.0,
                        },
                        row_txt_br,
                    );

                    // Register base row hit box + lateral drag-select margins BEFORE action buttons/scrollbar
                    self.hit_boxes.push((rr, HitTarget::ResultRow(i)));
                    self.hit_boxes.push((
                        RectF { x: 0.0, y: ry, w: 22.0, h: ROW_HEIGHT_FLOAT },
                        HitTarget::RowSelectMargin(i),
                    ));
                    self.hit_boxes.push((
                        RectF { x: FLOATING_W - 22.0, y: ry, w: 22.0, h: ROW_HEIGHT_FLOAT },
                        HitTarget::RowSelectMargin(i),
                    ));
                    if hover == HitTarget::RowSelectMargin(i) {
                        let grip_h = (ROW_HEIGHT_FLOAT - 20.0).max(14.0);
                        let grip_y = ry + (ROW_HEIGHT_FLOAT - 4.0 - grip_h) * 0.5;
                        if let Ok(b_grip) =
                            unsafe { rt.CreateSolidColorBrush(&color_f_alpha(&t.accent, 0.85), None) }
                        {
                            fill_rr(RectF { x: 5.0, y: grip_y, w: 2.5, h: grip_h }, 1.25, &b_grip);
                        }
                    }

                    // Right column Line 2: quick action pills on selected or hovered row
                    let mut sub_max_w = (rr.x + rr.w - 12.0 - left_x).max(80.0);
                    if row_selected || row_hovered {
                        let copy_lbl = strings.float_action_copy;
                        let reveal_lbl = strings.float_action_reveal;
                        let copy_w = (self.measure_text_width(copy_lbl, &self.fmt_badge, 72.0, 16.0)
                            + 14.0)
                            .clamp(46.0, 74.0);
                        let reveal_w =
                            (self.measure_text_width(reveal_lbl, &self.fmt_badge, 72.0, 16.0)
                                + 14.0)
                                .clamp(50.0, 78.0);
                        let copy_r = RectF {
                            x: right_edge - copy_w,
                            y: rr.y + 23.0,
                            w: copy_w,
                            h: 16.0,
                        };
                        let reveal_r = RectF {
                            x: copy_r.x - reveal_w - 6.0,
                            y: rr.y + 23.0,
                            w: reveal_w,
                            h: 16.0,
                        };
                        let reveal_hov = hover == HitTarget::RowActionReveal(i)
                            || (row_selected && state.action_focus == RowActionFocus::Reveal);
                        let copy_hov = hover == HitTarget::RowActionCopy(i)
                            || (row_selected && state.action_focus == RowActionFocus::Copy);

                        fill_rr(
                            reveal_r,
                            5.0,
                            if reveal_hov { &b_action_hov } else { &b_action_bg },
                        );
                        stroke_rr(
                            reveal_r,
                            5.0,
                            if reveal_hov { &b_acc } else { &b_div },
                            if reveal_hov { 1.1 } else { 0.8 },
                        );
                        draw_txt(
                            reveal_lbl,
                            &self.fmt_badge,
                            RectF {
                                x: reveal_r.x + 7.0,
                                y: reveal_r.y,
                                w: reveal_r.w - 10.0,
                                h: reveal_r.h,
                            },
                            if reveal_hov { &b_txt } else { &b_sub },
                        );

                        fill_rr(
                            copy_r,
                            5.0,
                            if copy_hov { &b_action_hov } else { &b_action_bg },
                        );
                        stroke_rr(
                            copy_r,
                            5.0,
                            if copy_hov { &b_acc } else { &b_div },
                            if copy_hov { 1.1 } else { 0.8 },
                        );
                        draw_txt(
                            copy_lbl,
                            &self.fmt_badge,
                            RectF {
                                x: copy_r.x + 7.0,
                                y: copy_r.y,
                                w: copy_r.w - 10.0,
                                h: copy_r.h,
                            },
                            if copy_hov { &b_txt } else { &b_sub },
                        );

                        self.hit_boxes.push((reveal_r, HitTarget::RowActionReveal(i)));
                        self.hit_boxes.push((copy_r, HitTarget::RowActionCopy(i)));
                        sub_max_w = (reveal_r.x - left_x - 10.0).max(60.0);
                    }

                    // Left column Line 2: smart shortened parent path + relative modified date
                    let short_dir = short_parent_path(&row.parent_path, 3);
                    let sub_line = if let Some(fm) = file_meta.as_ref() {
                        let rel = format_relative_time(
                            fm.modified_unix,
                            now_unix,
                            &fm.modified,
                            is_es,
                        );
                        if rel.is_empty() || rel == "—" {
                            short_dir
                        } else {
                            format!("{short_dir} · {rel}")
                        }
                    } else {
                        short_dir
                    };
                    draw_txt(
                        &sub_line,
                        &self.fmt_row_sub,
                        RectF {
                            x: left_x,
                            y: rr.y + 23.0,
                            w: sub_max_w,
                            h: 16.0,
                        },
                        row_sub_br,
                    );
                }
            }

            unsafe {
                rt.PopAxisAlignedClip();
            }

            // Minimalist proportional vertical scrollbar (visible only when total_matches > 9 and not in app-only mode)
            if !state.app_mode && state.total_matches > FLOATING_MAX_ROWS as u64 && list_h > 36.0 {
                let vis_u64 = FLOATING_MAX_ROWS as u64;
                let track_r = RectF {
                    x: FLOATING_W - 14.0,
                    y: list_top + 2.0,
                    w: 10.0,
                    h: (list_h - 4.0).max(28.0),
                };
                let ratio = (vis_u64 as f32 / state.total_matches as f32).clamp(0.04, 1.0);
                let thumb_h = (track_r.h * ratio).clamp(22.0, track_r.h);
                let max_off = state.total_matches.saturating_sub(vis_u64).max(1);
                let frac = ScrollbarMetrics::offset_to_frac(state.scroll_offset as u64, max_off);
                let sb_hover =
                    matches!(hover, HitTarget::ScrollbarTrack | HitTarget::ScrollbarThumb);
                let thumb_w = if sb_hover { 6.0 } else { 4.0 };
                let thumb_r = RectF {
                    x: track_r.x + (track_r.w - thumb_w) * 0.5,
                    y: track_r.y + (track_r.h - thumb_h) * frac,
                    w: thumb_w,
                    h: thumb_h,
                };
                self.scrollbar = ScrollbarMetrics {
                    visible: true,
                    track_y: track_r.y,
                    track_h: track_r.h,
                    thumb_h,
                    max_offset: max_off,
                };
                if let Ok(b_track) =
                    unsafe { rt.CreateSolidColorBrush(&color_f_alpha(&t.divider, 0.25), None) }
                {
                    let slim_track = RectF {
                        x: track_r.x + (track_r.w - thumb_w) * 0.5,
                        y: track_r.y,
                        w: thumb_w,
                        h: track_r.h,
                    };
                    fill_rr(slim_track, thumb_w * 0.5, &b_track);
                }
                let thumb_alpha = if sb_hover { 0.85 } else { 0.52 };
                if let Ok(b_thumb) = unsafe {
                    rt.CreateSolidColorBrush(&color_f_alpha(&t.text_secondary, thumb_alpha), None)
                } {
                    fill_rr(thumb_r, thumb_w * 0.5, &b_thumb);
                }
                self.hit_boxes.push((track_r, HitTarget::ScrollbarTrack));
                self.hit_boxes.push((thumb_r, HitTarget::ScrollbarThumb));
            }

            // Mini help footer (fixed 26 px at bottom of card)
            if footer_y > FLOATING_HEADER_H + 12.0 {
                unsafe {
                    rt.DrawLine(
                        D2D_POINT_2F { x: 16.0, y: footer_y },
                        D2D_POINT_2F { x: FLOATING_W - 16.0, y: footer_y },
                        &b_div,
                        0.8,
                        None,
                    );
                }
                let footer_r = RectF {
                    x: 18.0,
                    y: footer_y + 1.0,
                    w: FLOATING_W - 36.0,
                    h: FLOATING_FOOTER_H - 3.0,
                };
                let folder_count_lbl = if toast_text.is_none() && state.has_user_selection {
                    state
                        .rows
                        .get(state.selected_row)
                        .and_then(|r| state.get_folder_count(r))
                        .map(|(f, d)| format_folder_count(f, d, strings))
                } else {
                    None
                };
                let left_text = if let Some(toast) = toast_text {
                    toast.to_string()
                } else if state.app_mode {
                    let n = state.app_rows.len();
                    if n == 1 {
                        format!("1 {}", strings.float_results_singular)
                    } else {
                        format!("{} {}", format_count(n as u64), strings.float_results_plural)
                    }
                } else if state.selected_paths.len() > 1 {
                    format!(
                        "{} {}",
                        format_count(state.selected_paths.len() as u64),
                        strings.info_multi_selected_suffix
                    )
                } else if let Some(lbl) = folder_count_lbl {
                    lbl
                } else if state.total_matches == 1 {
                    format!("1 {}", strings.float_results_singular)
                } else {
                    format!(
                        "{} {}",
                        format_count(state.total_matches),
                        strings.float_results_plural
                    )
                };
                let hint_w =
                    self.measure_text_width(strings.float_footer_hints, &self.fmt_footer, 310.0, 20.0);
                draw_txt(
                    &left_text,
                    &self.fmt_footer,
                    RectF {
                        w: (footer_r.w - hint_w - 12.0).max(80.0),
                        ..footer_r
                    },
                    if toast_text.is_some() { &b_acc } else { &b_sub },
                );
                draw_txt(
                    strings.float_footer_hints,
                    &self.fmt_footer,
                    RectF {
                        x: footer_r.x + footer_r.w - hint_w,
                        w: hint_w + 4.0,
                        ..footer_r
                    },
                    &b_sub,
                );
            }
        }
        if clip_center {
            unsafe {
                rt.PopAxisAlignedClip();
            }
        }
    }
}

pub fn default_main_size() -> (f32, f32) {
    (MAIN_W, MAIN_H)
}
