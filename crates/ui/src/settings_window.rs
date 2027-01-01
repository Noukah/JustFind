use crate::color_picker::ColorPickerCache;
use crate::icons::IconSet;
use desktop_search_ui::updater::{UpdateInfo, CURRENT_VERSION};
use desktop_search_ui::config::{
    contrast_text_for, hsv_to_hex, parse_hex_rgba, AppConfig, ColorTokenTarget, LanguagePref,
    ThemeMode,
};
use desktop_search_ui::i18n::Strings;
use desktop_search_ui::settings_cascade::{
    color_target_idx, has_unsaved_theme_changes, SettingsCascadeState, SettingsCategory,
};
use desktop_search_ui::state::{AppState, HotkeySlot};
use desktop_search_ui::themes::{filter_themes_for_polarity, ThemeEntry, ThemeSource};
use std::time::Instant;
use windows::core::{w, PCWSTR};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_OPEN,
    D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1DCRenderTarget, ID2D1Factory, ID2D1SolidColorBrush,
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_LARGE,
    D2D1_ARC_SIZE_SMALL, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_ROUNDED_RECT, D2D1_SWEEP_DIRECTION_CLOCKWISE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_REGULAR,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
    DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, GetMonitorInfoW,
    MonitorFromPoint, ReleaseDC, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ, MONITORINFO,
    MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetWindowRect, RegisterClassW, ShowWindow,
    UpdateLayeredWindow, CS_DBLCLKS, SW_HIDE, SW_SHOWNOACTIVATE, ULW_ALPHA, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};

const POPUP_CLASS_NAME: PCWSTR = w!("JustFindSettingsPopup");
const POPUP_GAP_DIP: f32 = 6.0;

pub const MAIN_CAT_W: f32 = 186.0;
pub const MAIN_CAT_ROW_STEP: f32 = 42.0;
pub const SUB_THEMES_W: f32 = 318.0;
pub const SUB_THEMES_H: f32 = 342.0;
pub const SUB_LANG_W: f32 = 166.0;
pub const SUB_LANG_H: f32 = 120.0;
pub const SUB_SHORTCUTS_W: f32 = 286.0;
pub const SUB_SHORTCUTS_H: f32 = 182.0;
pub const SUB_UPDATE_W: f32 = 284.0;
pub const SUB_UPDATE_H: f32 = 186.0;
pub const SUB_MORE_W: f32 = 272.0;
pub const SUB_MORE_H: f32 = 304.0;
pub const PRESETS_W: f32 = 200.0;
pub const PRESETS_ROW_H: f32 = 28.0;
pub const PRESETS_MAX_VISIBLE: usize = 8;

pub const PICKER_MARGIN: f32 = 9.0;
pub const PICKER_CARD_W: f32 = 244.0;
pub const PICKER_CARD_H: f32 = 192.0;
pub const PICKER_W: f32 = PICKER_CARD_W + PICKER_MARGIN * 2.0;
pub const PICKER_H: f32 = PICKER_CARD_H + PICKER_MARGIN * 2.0;
const PICKER_HUE_H: f32 = 20.0;

pub fn main_cat_height(update_available: bool) -> f32 {
    if update_available {
        178.0 + MAIN_CAT_ROW_STEP
    } else {
        178.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopupKind {
    Main,
    Sub,
    Presets,
    Picker,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CascadeHit {
    None,
    Category(SettingsCategory),
    ThemeModeBtn(ThemeMode),
    ResetThemeBtn,
    PresetsBtn,
    ColorSwatch(ColorTokenTarget),
    ColorHex(ColorTokenTarget),
    SaveThemeBtn,
    PresetEntry(usize),
    PresetCustomDelete(usize),
    PresetScrollMore,
    PresetScrollUp,
    PickerSvPad,
    PickerHueBar,
    LangItem(LanguagePref),
    ShortcutGlobal,
    ShortcutOpenMain,
    ShortcutPreview,
    ShortcutAppPrefix,
    UpdateNowBtn,
    UpdateLaterBtn,
    MoreEntrance(bool),
    MoreRelativeDates,
    MorePreviewFollow,
    MoreStartWindows,
    MoreCloseExits,
    MoreAutoUpdates,
    MoreCheckUpdatesBtn,
    MoreOpenFloating,
}

#[derive(Clone, Copy, Debug)]
struct RectF {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl RectF {
    fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }

    fn d2d(self) -> D2D_RECT_F {
        D2D_RECT_F {
            left: self.x,
            top: self.y,
            right: self.x + self.w,
            bottom: self.y + self.h,
        }
    }
}

fn color_f(hex: &str, alpha_mul: f32) -> D2D1_COLOR_F {
    let (r, g, b, a) = parse_hex_rgba(hex);
    D2D1_COLOR_F {
        r,
        g,
        b,
        a: (a * alpha_mul).clamp(0.0, 1.0),
    }
}

struct DibSurface {
    mem_dc: HDC,
    dib: HBITMAP,
    old_bmp: HGDIOBJ,
    w_px: i32,
    h_px: i32,
}

impl Drop for DibSurface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.mem_dc, self.old_bmp);
            let _ = DeleteObject(self.dib);
            let _ = DeleteDC(self.mem_dc);
        }
    }
}

struct LayeredPopup {
    hwnd: HWND,
    dc_rt: ID2D1DCRenderTarget,
    icons: IconSet,
    surface: Option<DibSurface>,
    visible: bool,
    x_px: i32,
    y_px: i32,
    w_dip: f32,
    h_dip: f32,
    hits: Vec<(RectF, CascadeHit)>,
}

type PopupWndProc = unsafe extern "system" fn(
    HWND,
    u32,
    windows::Win32::Foundation::WPARAM,
    windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT;

impl LayeredPopup {
    fn new(
        factory: &ID2D1Factory,
        wndproc: PopupWndProc,
        owner: HWND,
        dpi: f32,
    ) -> windows::core::Result<Self> {
        unsafe {
            let hinst = GetModuleHandleW(None)?;
            let wc = WNDCLASSW {
                style: CS_DBLCLKS,
                lpfnWndProc: Some(wndproc),
                hInstance: hinst.into(),
                lpszClassName: POPUP_CLASS_NAME,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                POPUP_CLASS_NAME,
                w!(""),
                WS_POPUP,
                0,
                0,
                1,
                1,
                owner,
                None,
                hinst,
                None,
            )?;

            let props = D2D1_RENDER_TARGET_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: dpi,
                dpiY: dpi,
                ..Default::default()
            };
            let dc_rt = factory.CreateDCRenderTarget(&props)?;
            let icons = IconSet::load(&dc_rt)?;
            Ok(Self {
                hwnd,
                dc_rt,
                icons,
                surface: None,
                visible: false,
                x_px: 0,
                y_px: 0,
                w_dip: 1.0,
                h_dip: 1.0,
                hits: Vec::new(),
            })
        }
    }

    fn hide(&mut self) {
        if self.visible {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            self.visible = false;
            self.hits.clear();
        }
    }

    fn screen_rect_px(&self, scale: f32) -> (f32, f32, f32, f32) {
        let l = self.x_px as f32;
        let t = self.y_px as f32;
        (l, t, l + self.w_dip * scale, t + self.h_dip * scale)
    }

    fn ensure_surface(&mut self, w_px: i32, h_px: i32) -> bool {
        unsafe {
            let need = match &self.surface {
                Some(s) => s.w_px < w_px || s.h_px < h_px,
                None => true,
            };
            if need {
                let alloc_w = w_px.max(1);
                let alloc_h = h_px.max(1);
                let screen_dc = GetDC(HWND::default());
                let mem_dc = CreateCompatibleDC(screen_dc);
                let bmi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: alloc_w,
                        biHeight: -alloc_h,
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
                let dib_res =
                    CreateDIBSection(screen_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0);
                ReleaseDC(HWND::default(), screen_dc);
                let Ok(dib) = dib_res else {
                    let _ = DeleteDC(mem_dc);
                    return false;
                };
                let old_bmp = SelectObject(mem_dc, dib);
                self.surface = Some(DibSurface {
                    mem_dc,
                    dib,
                    old_bmp,
                    w_px: alloc_w,
                    h_px: alloc_h,
                });
            }
            true
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn present(
        &mut self,
        x_px: i32,
        y_px: i32,
        w_px: i32,
        h_px: i32,
        pad_x_px: i32,
        pad_y_px: i32,
        alpha: f32,
    ) {
        self.x_px = x_px;
        self.y_px = y_px;
        let Some(surf) = &self.surface else { return };
        let const_alpha = (alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
        unsafe {
            if !self.visible {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                self.visible = true;
            }
            let screen_dc = GetDC(HWND::default());
            let pt_dst = POINT {
                x: x_px - pad_x_px,
                y: y_px - pad_y_px,
            };
            let sz = SIZE {
                cx: w_px,
                cy: h_px,
            };
            let pt_src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: const_alpha,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = UpdateLayeredWindow(
                self.hwnd,
                screen_dc,
                Some(&pt_dst),
                Some(&sz),
                surf.mem_dc,
                Some(&pt_src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            ReleaseDC(HWND::default(), screen_dc);
        }
    }

    fn hit_test(&self, dip_x: f32, dip_y: f32) -> CascadeHit {
        for (r, h) in self.hits.iter().rev() {
            if r.contains(dip_x, dip_y) {
                return h.clone();
            }
        }
        CascadeHit::None
    }
}

impl Drop for LayeredPopup {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

type RectTuple = (f32, f32, f32, f32);

pub struct UpdateView<'a> {
    pub info: Option<&'a UpdateInfo>,
    pub checking: bool,
    pub downloading: bool,
    pub download_pct: u8,
    pub error: Option<&'a str>,
}

pub struct SettingsWindowManager {
    d2d_factory: ID2D1Factory,
    fmt_item: IDWriteTextFormat,
    fmt_item_center: IDWriteTextFormat,
    fmt_small: IDWriteTextFormat,
    fmt_small_center: IDWriteTextFormat,
    fmt_notes: IDWriteTextFormat,
    main_popup: Option<LayeredPopup>,
    sub_popup: Option<LayeredPopup>,
    presets_popup: Option<LayeredPopup>,
    picker_popup: Option<LayeredPopup>,
    picker_cache: ColorPickerCache,
    pub picker_sv_rect: RectTuple,
    pub picker_hue_rect: RectTuple,
    pub hover_popup: Option<PopupKind>,
    pub hover_hit: CascadeHit,
    pub pressed_hit: CascadeHit,
    pub main_anchor_rect_px: RECT,
    last_swatch_rects: [RectF; 3],
    last_presets_rect: RectF,
    pub theme_catalog: Vec<ThemeEntry>,
    pub last_visible_presets: Vec<ThemeEntry>,
}

impl SettingsWindowManager {
    pub fn new(theme_catalog: Vec<ThemeEntry>) -> windows::core::Result<Self> {
        let d2d_factory: ID2D1Factory =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
        let dwrite: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        let make_fmt = |size: f32, center: bool, wrap: bool| -> windows::core::Result<IDWriteTextFormat> {
            unsafe {
                let fmt = dwrite.CreateTextFormat(
                    w!("Segoe UI"),
                    None,
                    DWRITE_FONT_WEIGHT_REGULAR,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("es-ES"),
                )?;
                let _ = fmt.SetWordWrapping(if wrap {
                    DWRITE_WORD_WRAPPING_WRAP
                } else {
                    DWRITE_WORD_WRAPPING_NO_WRAP
                });
                let _ = fmt.SetParagraphAlignment(if wrap {
                    DWRITE_PARAGRAPH_ALIGNMENT_NEAR
                } else {
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER
                });
                let _ = fmt.SetTextAlignment(if center {
                    DWRITE_TEXT_ALIGNMENT_CENTER
                } else {
                    DWRITE_TEXT_ALIGNMENT_LEADING
                });
                if !wrap {
                    let trimming = DWRITE_TRIMMING {
                        granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                        delimiter: 0,
                        delimiterCount: 0,
                    };
                    if let Ok(ellipsis) = dwrite.CreateEllipsisTrimmingSign(&fmt) {
                        let _ = fmt.SetTrimming(&trimming, &ellipsis);
                    }
                }
                Ok(fmt)
            }
        };
        Ok(Self {
            d2d_factory,
            fmt_item: make_fmt(12.5, false, false)?,
            fmt_item_center: make_fmt(12.5, true, false)?,
            fmt_small: make_fmt(12.0, false, false)?,
            fmt_small_center: make_fmt(12.0, true, false)?,
            fmt_notes: make_fmt(11.5, false, true)?,
            main_popup: None,
            sub_popup: None,
            presets_popup: None,
            picker_popup: None,
            picker_cache: ColorPickerCache::new(),
            picker_sv_rect: (PICKER_MARGIN, PICKER_MARGIN, PICKER_CARD_W, PICKER_CARD_H - PICKER_HUE_H),
            picker_hue_rect: (
                PICKER_MARGIN,
                PICKER_MARGIN + PICKER_CARD_H - PICKER_HUE_H,
                PICKER_CARD_W,
                PICKER_HUE_H,
            ),
            hover_popup: None,
            hover_hit: CascadeHit::None,
            pressed_hit: CascadeHit::None,
            main_anchor_rect_px: RECT::default(),
            last_swatch_rects: [RectF { x: 0.0, y: 0.0, w: 0.0, h: 0.0 }; 3],
            last_presets_rect: RectF { x: 0.0, y: 0.0, w: 0.0, h: 0.0 },
            theme_catalog,
            last_visible_presets: Vec::new(),
        })
    }

    pub fn kind_of_hwnd(&self, hwnd: HWND) -> Option<PopupKind> {
        if self.main_popup.as_ref().is_some_and(|p| p.hwnd == hwnd) {
            Some(PopupKind::Main)
        } else if self.sub_popup.as_ref().is_some_and(|p| p.hwnd == hwnd) {
            Some(PopupKind::Sub)
        } else if self.presets_popup.as_ref().is_some_and(|p| p.hwnd == hwnd) {
            Some(PopupKind::Presets)
        } else if self.picker_popup.as_ref().is_some_and(|p| p.hwnd == hwnd) {
            Some(PopupKind::Picker)
        } else {
            None
        }
    }

    pub fn is_any_hwnd(&self, hwnd: HWND) -> bool {
        self.kind_of_hwnd(hwnd).is_some()
    }

    pub fn is_point_inside_any(&self, pt: POINT) -> bool {
        for p in [
            &self.main_popup,
            &self.sub_popup,
            &self.presets_popup,
            &self.picker_popup,
        ]
        .into_iter()
        .flatten()
        {
            if p.visible {
                let mut r = RECT::default();
                if unsafe { GetWindowRect(p.hwnd, &mut r) }.is_ok()
                    && pt.x >= r.left
                    && pt.x <= r.right
                    && pt.y >= r.top
                    && pt.y <= r.bottom
                {
                    return true;
                }
            }
        }
        false
    }

    pub fn hit_test(&self, kind: PopupKind, dip_x: f32, dip_y: f32) -> CascadeHit {
        match kind {
            PopupKind::Main => self.main_popup.as_ref(),
            PopupKind::Sub => self.sub_popup.as_ref(),
            PopupKind::Presets => self.presets_popup.as_ref(),
            PopupKind::Picker => self.picker_popup.as_ref(),
        }
        .map(|p| p.hit_test(dip_x, dip_y))
        .unwrap_or(CascadeHit::None)
    }

    pub fn sub_screen_rect_px(&self, scale: f32) -> Option<RectTuple> {
        self.sub_popup
            .as_ref()
            .filter(|p| p.visible)
            .map(|p| p.screen_rect_px(scale))
    }

    pub fn hide_all(&mut self) {
        if let Some(p) = self.picker_popup.as_mut() {
            p.hide();
        }
        if let Some(p) = self.presets_popup.as_mut() {
            p.hide();
        }
        if let Some(p) = self.sub_popup.as_mut() {
            p.hide();
        }
        if let Some(p) = self.main_popup.as_mut() {
            p.hide();
        }
        self.hover_popup = None;
        self.hover_hit = CascadeHit::None;
        self.pressed_hit = CascadeHit::None;
    }

    fn work_area_for(pt: POINT) -> RECT {
        unsafe {
            let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(hmon, &mut mi).as_bool() {
                mi.rcWork
            } else {
                RECT {
                    left: 0,
                    top: 0,
                    right: 1920,
                    bottom: 1080,
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn sync_and_render(
        &mut self,
        owner: HWND,
        wndproc: PopupWndProc,
        dpi: f32,
        cascade: &mut SettingsCascadeState,
        app_state: &AppState,
        cfg: &AppConfig,
        strings: &Strings,
        update_view: UpdateView<'_>,
    ) {
        if !cascade.main_open {
            self.hide_all();
            return;
        }
        let scale = dpi / 96.0;
        let anchor = self.main_anchor_rect_px;
        let work = Self::work_area_for(POINT {
            x: anchor.left,
            y: anchor.bottom,
        });

        let main_h_dip = main_cat_height(cascade.update_available);

        // 0. Main category menu (SpringPop animation, dynamic 4 <-> 5 rows for `Update ●`)
        if self.main_popup.is_none() {
            self.main_popup = LayeredPopup::new(&self.d2d_factory, wndproc, owner, dpi).ok();
        }
        let main_w_px = (MAIN_CAT_W * scale).round() as i32;
        let main_h_px = (main_h_dip * scale).round() as i32;
        let mut main_x = (anchor.right - main_w_px).max(work.left + 6);
        if main_x + main_w_px > work.right - 6 {
            main_x = work.right - main_w_px - 6;
        }
        let mut main_y = anchor.bottom + (6.0 * scale).round() as i32;
        if main_y + main_h_px > work.bottom - 6 {
            main_y = (anchor.top - main_h_px - (6.0 * scale).round() as i32).max(work.top + 6);
        }

        let (m_scale, m_alpha) = cascade.main_frame();
        if let Some(p) = self.main_popup.as_mut() {
            p.w_dip = MAIN_CAT_W;
            p.h_dip = main_h_dip;
            let pad_x_dip = if (m_scale - 1.0).abs() > 0.001 { 8.0 } else { 0.0 };
            let pad_y_dip = if (m_scale - 1.0).abs() > 0.001 { 8.0 } else { 0.0 };
            let pad_x_px = (pad_x_dip * scale).round() as i32;
            let pad_y_px = (pad_y_dip * scale).round() as i32;
            let surf_w = main_w_px + pad_x_px * 2;
            let surf_h = main_h_px + pad_y_px * 2;
            if p.ensure_surface(surf_w, surf_h) {
                if let Some(surf) = &p.surface {
                    let rc = RECT { left: 0, top: 0, right: surf_w, bottom: surf_h };
                    unsafe {
                        p.dc_rt.SetDpi(dpi, dpi);
                        let _ = p.dc_rt.BindDC(surf.mem_dc, &rc);
                        p.dc_rt.BeginDraw();
                        let clear = D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };
                        p.dc_rt.Clear(Some(&clear));
                        let cx = MAIN_CAT_W * 0.5;
                        let cy = main_h_dip * 0.5;
                        p.dc_rt.SetTransform(&Matrix3x2 {
                            M11: m_scale,
                            M12: 0.0,
                            M21: 0.0,
                            M22: m_scale,
                            M31: cx - cx * m_scale + pad_x_dip,
                            M32: cy - cy * m_scale + pad_y_dip,
                        });
                    }
                    let hover = if self.hover_popup == Some(PopupKind::Main) {
                        &self.hover_hit
                    } else {
                        &CascadeHit::None
                    };
                    draw_main_categories(
                        p,
                        cfg,
                        strings,
                        main_h_dip,
                        cascade.update_available,
                        cascade.active_category,
                        hover,
                        &self.fmt_item,
                    );
                    unsafe {
                        p.dc_rt.SetTransform(&Matrix3x2::identity());
                        let _ = p.dc_rt.EndDraw(None, None);
                    }
                    p.present(main_x, main_y, surf_w, surf_h, pad_x_px, pad_y_px, m_alpha);
                }
            }
        }

        // 1. Level-1 submenu
        let Some(cat) = cascade.active_category else {
            if let Some(p) = self.sub_popup.as_mut() {
                p.hide();
            }
            if let Some(p) = self.presets_popup.as_mut() {
                p.hide();
            }
            if let Some(p) = self.picker_popup.as_mut() {
                p.hide();
            }
            return;
        };
        if self.sub_popup.is_none() {
            self.sub_popup = LayeredPopup::new(&self.d2d_factory, wndproc, owner, dpi).ok();
        }
        let (sub_w, sub_h) = match cat {
            SettingsCategory::Themes => (SUB_THEMES_W, SUB_THEMES_H),
            SettingsCategory::Language => (SUB_LANG_W, SUB_LANG_H),
            SettingsCategory::Shortcuts => (SUB_SHORTCUTS_W, SUB_SHORTCUTS_H),
            SettingsCategory::Update => (SUB_UPDATE_W, SUB_UPDATE_H),
            SettingsCategory::More => (SUB_MORE_W, SUB_MORE_H),
        };
        let sub_w_px = (sub_w * scale).round() as i32;
        let sub_h_px = (sub_h * scale).round() as i32;
        let gap_px = (POPUP_GAP_DIP * scale).round() as i32;
        let right_x = main_x + main_w_px + gap_px;
        let (sub_x, opened_right) = if right_x + sub_w_px <= work.right - 6 {
            (right_x, true)
        } else {
            ((main_x - gap_px - sub_w_px).max(work.left + 6), false)
        };
        cascade.sub_opened_right = opened_right;
        let mut sub_y = main_y;
        if sub_y + sub_h_px > work.bottom - 6 {
            sub_y = (work.bottom - sub_h_px - 6).max(work.top + 6);
        }

        let is_es = strings.info_folder == "Carpeta";
        let list_polarity = cascade
            .presets_polarity_dark
            .unwrap_or_else(|| cfg.is_dark());
        self.last_visible_presets = filter_themes_for_polarity(
            &self.theme_catalog,
            &cfg.custom_themes,
            list_polarity,
            is_es,
        );
        let save_dirty = has_unsaved_theme_changes(cfg, &self.theme_catalog);

        let mut swatch_rects = self.last_swatch_rects;
        let mut presets_rect = self.last_presets_rect;
        if let Some(p) = self.sub_popup.as_mut() {
            p.w_dip = sub_w;
            p.h_dip = sub_h;
            if p.ensure_surface(sub_w_px, sub_h_px) {
                if let Some(surf) = &p.surface {
                    let rc = RECT { left: 0, top: 0, right: sub_w_px, bottom: sub_h_px };
                    unsafe {
                        p.dc_rt.SetDpi(dpi, dpi);
                        let _ = p.dc_rt.BindDC(surf.mem_dc, &rc);
                        p.dc_rt.BeginDraw();
                        let clear = D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };
                        p.dc_rt.Clear(Some(&clear));
                    }
                    let hover = if self.hover_popup == Some(PopupKind::Sub) {
                        &self.hover_hit
                    } else {
                        &CascadeHit::None
                    };
                    match cat {
                        SettingsCategory::Themes => {
                            let (sr, pr) = draw_themes_panel(
                                p,
                                cfg,
                                strings,
                                cascade,
                                save_dirty,
                                hover,
                                &self.pressed_hit,
                                &self.fmt_item,
                                &self.fmt_item_center,
                                &self.fmt_small,
                            );
                            swatch_rects = sr;
                            presets_rect = pr;
                        }
                        SettingsCategory::Language => {
                            draw_language_panel(p, cfg, strings, hover, &self.fmt_item);
                        }
                        SettingsCategory::Shortcuts => {
                            draw_shortcuts_panel(
                                p,
                                app_state,
                                cfg,
                                strings,
                                cascade,
                                hover,
                                &self.fmt_item,
                                &self.fmt_small_center,
                            );
                        }
                        SettingsCategory::Update => {
                            draw_update_panel(
                                p,
                                cfg,
                                strings,
                                &update_view,
                                hover,
                                &self.pressed_hit,
                                &self.fmt_item,
                                &self.fmt_small_center,
                                &self.fmt_notes,
                            );
                        }
                        SettingsCategory::More => {
                            draw_more_panel(
                                p,
                                cfg,
                                strings,
                                &update_view,
                                hover,
                                &self.pressed_hit,
                                &self.fmt_item,
                                &self.fmt_small,
                                &self.fmt_small_center,
                            );
                        }
                    }
                    unsafe {
                        let _ = p.dc_rt.EndDraw(None, None);
                    }
                    p.present(sub_x, sub_y, sub_w_px, sub_h_px, 0, 0, cascade.sub_alpha);
                }
            }
        }
        self.last_swatch_rects = swatch_rects;
        self.last_presets_rect = presets_rect;

        // 2. Level-2 Presets dropdown anchored VERTICALLY BELOW the Presets pill (flips above if clipped)
        if cascade.presets_open && cat == SettingsCategory::Themes {
            if self.presets_popup.is_none() {
                self.presets_popup = LayeredPopup::new(&self.d2d_factory, wndproc, owner, dpi).ok();
            }
            let total_rows = self.last_visible_presets.len();
            let has_overflow = total_rows > PRESETS_MAX_VISIBLE;
            let vis_rows = total_rows.clamp(1, PRESETS_MAX_VISIBLE);
            let arrow_pad = if has_overflow { 18.0 } else { 0.0 };
            let list_h = 12.0 + vis_rows as f32 * PRESETS_ROW_H + arrow_pad;
            let lw_px = (PRESETS_W * scale).round() as i32;
            let lh_px = (list_h * scale).round() as i32;
            // Right-aligned directly under the Presets pill (never opens as a 3rd column!)
            let pill_right_px = sub_x + ((presets_rect.x + presets_rect.w) * scale).round() as i32;
            let lx = (pill_right_px - lw_px)
                .max(work.left + 6)
                .min(work.right - lw_px - 6);
            let below_y = sub_y + ((presets_rect.y + presets_rect.h + 4.0) * scale).round() as i32;
            let ly = if below_y + lh_px <= work.bottom - 6 {
                below_y
            } else {
                (sub_y + ((presets_rect.y - 4.0) * scale).round() as i32 - lh_px).max(work.top + 6)
            };
            if let Some(p) = self.presets_popup.as_mut() {
                p.w_dip = PRESETS_W;
                p.h_dip = list_h;
                if p.ensure_surface(lw_px, lh_px) {
                    if let Some(surf) = &p.surface {
                        let rc = RECT { left: 0, top: 0, right: lw_px, bottom: lh_px };
                        unsafe {
                            p.dc_rt.SetDpi(dpi, dpi);
                            let _ = p.dc_rt.BindDC(surf.mem_dc, &rc);
                            p.dc_rt.BeginDraw();
                            let clear = D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };
                            p.dc_rt.Clear(Some(&clear));
                        }
                        let hover = if self.hover_popup == Some(PopupKind::Presets) {
                            &self.hover_hit
                        } else {
                            &CascadeHit::None
                        };
                        draw_presets_panel(
                            p,
                            cfg,
                            is_es,
                            cascade,
                            &self.last_visible_presets,
                            list_h,
                            hover,
                            &self.fmt_item,
                            &self.fmt_small_center,
                        );
                        unsafe {
                            let _ = p.dc_rt.EndDraw(None, None);
                        }
                        p.present(lx, ly, lw_px, lh_px, 0, 0, cascade.presets_alpha);
                    }
                }
            }
        } else if let Some(p) = self.presets_popup.as_mut() {
            p.hide();
        }

        // 3. Level-2 Color Picker popup (smart placement: RIGHT of Temas -> BELOW row -> LEFT of main menu; NEVER over main menu!)
        if cascade.picker_open && cat == SettingsCategory::Themes {
            if self.picker_popup.is_none() {
                self.picker_popup = LayeredPopup::new(&self.d2d_factory, wndproc, owner, dpi).ok();
            }
            let pw_px = (PICKER_W * scale).round() as i32;
            let ph_px = (PICKER_H * scale).round() as i32;
            let card_w_px = (PICKER_CARD_W * scale).round() as i32;
            let card_h_px = (PICKER_CARD_H * scale).round() as i32;
            let margin_px = (PICKER_MARGIN * scale).round() as i32;
            let sw_idx = color_target_idx(cascade.picker_target);
            let row_rect = swatch_rects[sw_idx];

            let pref_right_x = sub_x + sub_w_px + gap_px;
            let (px, py) = if pref_right_x + card_w_px <= work.right - 6 {
                let mut y = sub_y + (row_rect.y * scale).round() as i32;
                if y + card_h_px > work.bottom - 6 {
                    y = (work.bottom - card_h_px - 6).max(work.top + 6);
                }
                (pref_right_x, y)
            } else {
                // Anchor directly BELOW (or above) the active color row inside Temas, avoiding main_popup completely!
                let pill_right = sub_x + ((row_rect.x + row_rect.w) * scale).round() as i32;
                let bx = (pill_right - card_w_px)
                    .max(work.left + 6)
                    .min(work.right - card_w_px - 6);
                let below = sub_y + ((row_rect.y + row_rect.h + 6.0) * scale).round() as i32;
                let by = if below + card_h_px <= work.bottom - 6 {
                    below
                } else {
                    (sub_y + ((row_rect.y - 6.0) * scale).round() as i32 - card_h_px)
                        .max(work.top + 6)
                };
                // Only fall back left of main menu if vertical anchor still hits nothing else cleanly
                if by + card_h_px <= work.bottom - 6 {
                    (bx, by)
                } else {
                    ((main_x - gap_px - card_w_px).max(work.left + 6), by)
                }
            };

            if let Some(p) = self.picker_popup.as_mut() {
                p.w_dip = PICKER_W;
                p.h_dip = PICKER_H;
                if p.ensure_surface(pw_px, ph_px) {
                    if let Some(surf) = &p.surface {
                        let rc = RECT { left: 0, top: 0, right: pw_px, bottom: ph_px };
                        unsafe {
                            p.dc_rt.SetDpi(dpi, dpi);
                            let _ = p.dc_rt.BindDC(surf.mem_dc, &rc);
                            p.dc_rt.BeginDraw();
                            let clear = D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };
                            p.dc_rt.Clear(Some(&clear));
                        }
                        let (sv, hue) = draw_picker_panel(
                            p,
                            cfg,
                            cascade,
                            cascade.picker_target,
                            &mut self.picker_cache,
                        );
                        self.picker_sv_rect = sv;
                        self.picker_hue_rect = hue;
                        unsafe {
                            let _ = p.dc_rt.EndDraw(None, None);
                        }
                        p.present(px, py, pw_px, ph_px, margin_px, margin_px, cascade.picker_alpha);
                    }
                }
            }
        } else if let Some(p) = self.picker_popup.as_mut() {
            p.hide();
        }
    }
}

fn fill_rr(rt: &ID2D1DCRenderTarget, r: RectF, rad: f32, br: &ID2D1SolidColorBrush) {
    unsafe {
        rt.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: r.d2d(),
                radiusX: rad,
                radiusY: rad,
            },
            br,
        );
    }
}

fn stroke_rr(rt: &ID2D1DCRenderTarget, r: RectF, rad: f32, br: &ID2D1SolidColorBrush, w: f32) {
    unsafe {
        rt.DrawRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: r.d2d(),
                radiusX: rad,
                radiusY: rad,
            },
            br,
            w,
            None,
        );
    }
}

fn draw_txt(
    rt: &ID2D1DCRenderTarget,
    text: &str,
    fmt: &IDWriteTextFormat,
    r: RectF,
    br: &ID2D1SolidColorBrush,
) {
    let wide: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        rt.DrawText(&wide, fmt, &r.d2d(), br, Default::default(), Default::default());
    }
}

fn draw_bmp(rt: &ID2D1DCRenderTarget, bmp: &ID2D1Bitmap, r: RectF, opacity: f32) {
    unsafe {
        rt.DrawBitmap(
            bmp,
            Some(&r.d2d()),
            opacity,
            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
            None,
        );
    }
}

fn draw_progress_arc(
    factory: &ID2D1Factory,
    rt: &ID2D1DCRenderTarget,
    cx: f32,
    cy: f32,
    radius: f32,
    frac: f32,
    br: &ID2D1SolidColorBrush,
) {
    let f = frac.clamp(0.0, 1.0);
    if f <= 0.01 {
        return;
    }
    if f >= 0.995 {
        stroke_rr(
            rt,
            RectF { x: cx - radius, y: cy - radius, w: radius * 2.0, h: radius * 2.0 },
            radius,
            br,
            2.0,
        );
        return;
    }
    let start_ang = -std::f32::consts::FRAC_PI_2;
    let end_ang = start_ang + f * std::f32::consts::TAU;
    let sx = cx + radius * start_ang.cos();
    let sy = cy + radius * start_ang.sin();
    let ex = cx + radius * end_ang.cos();
    let ey = cy + radius * end_ang.sin();
    unsafe {
        let Ok(geo) = factory.CreatePathGeometry() else { return };
        let Ok(sink) = geo.Open() else { return };
        sink.BeginFigure(D2D_POINT_2F { x: sx, y: sy }, D2D1_FIGURE_BEGIN_HOLLOW);
        sink.AddArc(&D2D1_ARC_SEGMENT {
            point: D2D_POINT_2F { x: ex, y: ey },
            size: D2D_SIZE_F { width: radius, height: radius },
            rotationAngle: 0.0,
            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
            arcSize: if f > 0.5 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
        });
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        if sink.Close().is_ok() {
            rt.DrawGeometry(&geo, br, 2.0, None);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_main_categories(
    p: &mut LayeredPopup,
    cfg: &AppConfig,
    s: &Strings,
    card_h: f32,
    update_available: bool,
    active: Option<SettingsCategory>,
    hover: &CascadeHit,
    fmt_item: &IDWriteTextFormat,
) {
    p.hits.clear();
    let dark = cfg.is_dark();
    let t = &cfg.theme_tokens;
    let Ok(b_bg) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&cfg.surface_popup(), 1.0), None) }) else { return };
    let Ok(b_div) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.divider, 1.0), None) }) else { return };
    let Ok(b_sel) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.bg_row_selected, 1.0), None) }) else { return };
    let Ok(b_txt) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.text_primary, 1.0), None) }) else { return };
    let Ok(b_red) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f("#EF4444", 1.0), None) }) else { return };

    let card = RectF { x: 0.75, y: 0.75, w: MAIN_CAT_W - 1.5, h: card_h - 1.5 };
    fill_rr(&p.dc_rt, card, 14.0, &b_bg);
    stroke_rr(&p.dc_rt, card, 14.0, &b_div, 1.0);

    let mut y = 8.0;
    for &cat in SettingsCategory::visible_categories(update_available) {
        let (label, icon) = match cat {
            SettingsCategory::Themes => (s.settings_cat_themes, p.icons.palette(dark)),
            SettingsCategory::Language => (s.settings_cat_language, p.icons.globe(dark)),
            SettingsCategory::Shortcuts => (s.settings_cat_shortcuts, p.icons.shortcuts(dark)),
            SettingsCategory::Update => (s.settings_cat_update, p.icons.news(dark)),
            SettingsCategory::More => (s.settings_cat_more, p.icons.plus(dark)),
        };
        let rr = RectF { x: 7.0, y, w: MAIN_CAT_W - 14.0, h: 36.0 };
        let is_active = active == Some(cat);
        let is_hov = *hover == CascadeHit::Category(cat);
        if is_active || is_hov {
            fill_rr(&p.dc_rt, rr, 9.0, &b_sel);
        }
        draw_bmp(&p.dc_rt, icon, RectF { x: rr.x + 12.0, y: rr.y + 9.5, w: 17.0, h: 17.0 }, 0.92);
        draw_txt(
            &p.dc_rt,
            label,
            fmt_item,
            RectF { x: rr.x + 39.0, y: rr.y, w: rr.w - 66.0, h: rr.h },
            &b_txt,
        );
        if cat == SettingsCategory::Update {
            // Red notification dot in place of `>` chevron (exact mockup)
            fill_rr(
                &p.dc_rt,
                RectF { x: rr.x + rr.w - 22.0, y: rr.y + 14.5, w: 7.0, h: 7.0 },
                3.5,
                &b_red,
            );
        } else {
            draw_bmp(
                &p.dc_rt,
                p.icons.arrow_right(dark),
                RectF { x: rr.x + rr.w - 26.0, y: rr.y + 10.0, w: 16.0, h: 16.0 },
                if is_active || is_hov { 0.95 } else { 0.65 },
            );
        }
        p.hits.push((rr, CascadeHit::Category(cat)));
        y += MAIN_CAT_ROW_STEP;
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_themes_panel(
    p: &mut LayeredPopup,
    cfg: &AppConfig,
    s: &Strings,
    cascade: &SettingsCascadeState,
    save_dirty: bool,
    hover: &CascadeHit,
    pressed: &CascadeHit,
    fmt_item: &IDWriteTextFormat,
    fmt_center: &IDWriteTextFormat,
    fmt_small: &IDWriteTextFormat,
) -> ([RectF; 3], RectF) {
    p.hits.clear();
    let dark = cfg.is_dark();
    let is_es = s.info_folder == "Carpeta";
    let t = &cfg.theme_tokens;
    let elev = cfg.surface_elevated();
    let zero_r = RectF { x: 0.0, y: 0.0, w: 0.0, h: 0.0 };
    let Ok(b_bg) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&cfg.surface_popup(), 1.0), None) }) else { return ([zero_r; 3], zero_r) };
    let Ok(b_elev) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&elev, 1.0), None) }) else { return ([zero_r; 3], zero_r) };
    let Ok(b_div) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.divider, 1.0), None) }) else { return ([zero_r; 3], zero_r) };
    let Ok(b_sel) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.bg_row_selected, 1.0), None) }) else { return ([zero_r; 3], zero_r) };
    let Ok(b_hov) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.bg_row_hover, 1.0), None) }) else { return ([zero_r; 3], zero_r) };
    let Ok(b_acc) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.accent, 1.0), None) }) else { return ([zero_r; 3], zero_r) };
    let Ok(b_txt) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.text_primary, 1.0), None) }) else { return ([zero_r; 3], zero_r) };
    let Ok(b_sub) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.text_secondary, 1.0), None) }) else { return ([zero_r; 3], zero_r) };

    let card = RectF { x: 0.75, y: 0.75, w: SUB_THEMES_W - 1.5, h: SUB_THEMES_H - 1.5 };
    fill_rr(&p.dc_rt, card, 14.0, &b_bg);
    stroke_rr(&p.dc_rt, card, 14.0, &b_div, 1.0);

    let pad = 18.0;
    let inner_w = SUB_THEMES_W - pad * 2.0;

    draw_txt(
        &p.dc_rt,
        s.settings_cat_themes,
        fmt_item,
        RectF { x: pad, y: 14.0, w: inner_w, h: 20.0 },
        &b_sub,
    );

    // Expanding Label theme mode segmented control
    let mode_y = 44.0;
    let modes = [
        (0usize, ThemeMode::Dark, s.settings_mode_dark, p.icons.moon(false, dark), p.icons.moon(true, dark)),
        (1usize, ThemeMode::Light, s.settings_mode_light, p.icons.sun(false, dark), p.icons.sun(true, dark)),
        (2usize, ThemeMode::System, s.settings_mode_system, p.icons.desktop(false, dark), p.icons.desktop(true, dark)),
    ];
    let active_w = 104.0;
    let idle_w = 40.0;
    let widths = [
        idle_w + (active_w - idle_w) * cascade.mode_weights[0].clamp(0.0, 1.0),
        idle_w + (active_w - idle_w) * cascade.mode_weights[1].clamp(0.0, 1.0),
        idle_w + (active_w - idle_w) * cascade.mode_weights[2].clamp(0.0, 1.0),
    ];
    let mode_gap = ((inner_w - (widths[0] + widths[1] + widths[2])) * 0.5).max(4.0);
    let mut mx = pad;
    for (i, mode, lbl, ic_outline, ic_fill) in modes {
        let w_frac = cascade.mode_weights[i].clamp(0.0, 1.0);
        let bw = widths[i];
        let br = RectF { x: mx, y: mode_y, w: bw, h: 34.0 };
        if w_frac > 0.01 {
            if let Ok(b_pill) = unsafe {
                p.dc_rt.CreateSolidColorBrush(&color_f(&t.bg_row_selected, w_frac), None)
            } {
                fill_rr(&p.dc_rt, br, 17.0, &b_pill);
            }
        } else if *hover == CascadeHit::ThemeModeBtn(mode) {
            fill_rr(&p.dc_rt, br, 17.0, &b_hov);
        }
        if w_frac > 0.12 {
            let lbl_alpha = ((w_frac - 0.12) / 0.88).clamp(0.0, 1.0);
            if let Ok(b_lbl) = unsafe {
                p.dc_rt.CreateSolidColorBrush(&color_f(&t.text_primary, lbl_alpha), None)
            } {
                unsafe {
                    p.dc_rt.PushAxisAlignedClip(&br.d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                }
                let text_slide = (1.0 - w_frac) * -6.0;
                draw_txt(
                    &p.dc_rt,
                    lbl,
                    fmt_item,
                    RectF { x: br.x + 14.0 + text_slide, y: br.y, w: (active_w - 40.0).max(20.0), h: br.h },
                    &b_lbl,
                );
                unsafe {
                    p.dc_rt.PopAxisAlignedClip();
                }
            }
        }
        let icon_x_idle = br.x + (bw - 17.0) * 0.5;
        let icon_x_act = br.x + bw - 29.0;
        let icon_x = icon_x_idle + (icon_x_act - icon_x_idle) * w_frac;
        let ic_r = RectF { x: icon_x, y: br.y + 8.5, w: 17.0, h: 17.0 };
        if w_frac < 0.99 {
            draw_bmp(&p.dc_rt, ic_outline, ic_r, 0.78 * (1.0 - w_frac));
        }
        if w_frac > 0.01 {
            draw_bmp(&p.dc_rt, ic_fill, ic_r, 0.96 * w_frac);
        }
        p.hits.push((br, CascadeHit::ThemeModeBtn(mode)));
        mx += bw + mode_gap;
    }

    // Presets row with disabled/active `return-down-back.svg` reset button
    let presets_y = 96.0;
    draw_txt(
        &p.dc_rt,
        s.settings_presets,
        fmt_item,
        RectF { x: pad, y: presets_y, w: 80.0, h: 34.0 },
        &b_txt,
    );
    let preset_btn = RectF { x: pad + inner_w - 166.0, y: presets_y, w: 166.0, h: 34.0 };
    let is_default = cfg.is_default_palette();
    let reset_r = RectF { x: preset_btn.x - 34.0, y: presets_y + 2.0, w: 30.0, h: 30.0 };
    if !is_default && *hover == CascadeHit::ResetThemeBtn {
        fill_rr(&p.dc_rt, reset_r, 8.0, &b_sel);
    }
    draw_bmp(
        &p.dc_rt,
        p.icons.return_back(dark),
        RectF { x: reset_r.x + 7.0, y: reset_r.y + 7.0, w: 16.0, h: 16.0 },
        if is_default {
            0.25
        } else if *hover == CascadeHit::ResetThemeBtn {
            0.98
        } else {
            0.78
        },
    );
    if !is_default {
        p.hits.push((reset_r, CascadeHit::ResetThemeBtn));
    }

    let presets_is_open = cascade.presets_open && cascade.presets_target_alpha > 0.5;
    let p_press_y = if *pressed == CascadeHit::PresetsBtn { 1.0 } else { 0.0 };
    let preset_draw_r = RectF { y: preset_btn.y + p_press_y, ..preset_btn };
    if presets_is_open || *hover == CascadeHit::PresetsBtn {
        fill_rr(&p.dc_rt, preset_draw_r, 17.0, &b_sel);
    } else {
        fill_rr(&p.dc_rt, preset_draw_r, 17.0, &b_elev);
    }
    let preset_lbl = cfg.active_preset_label(is_es);
    draw_txt(
        &p.dc_rt,
        &preset_lbl,
        fmt_item,
        RectF {
            x: preset_draw_r.x + 14.0,
            y: preset_draw_r.y,
            w: preset_draw_r.w - 38.0,
            h: preset_draw_r.h,
        },
        &b_txt,
    );
    draw_bmp(
        &p.dc_rt,
        if presets_is_open { p.icons.arrow_up(dark) } else { p.icons.arrow_down(dark) },
        RectF {
            x: preset_draw_r.x + preset_draw_r.w - 25.0,
            y: preset_draw_r.y + 9.5,
            w: 15.0,
            h: 15.0,
        },
        0.85,
    );
    p.hits.push((preset_btn, CascadeHit::PresetsBtn));

    // Accent / Foreground / Background rows
    let targets = [
        (ColorTokenTarget::Accent, "Accent"),
        (ColorTokenTarget::Foreground, "Foreground"),
        (ColorTokenTarget::Background, "Background"),
    ];
    let mut swatch_rects = [zero_r; 3];
    let mut cy = 152.0;
    for (idx, (tgt, lbl)) in targets.iter().enumerate() {
        draw_txt(
            &p.dc_rt,
            lbl,
            fmt_item,
            RectF { x: pad, y: cy, w: 100.0, h: 34.0 },
            &b_txt,
        );
        let pill = RectF { x: pad + inner_w - 166.0, y: cy, w: 166.0, h: 34.0 };
        let editing = cascade.editing_hex == Some(*tgt);
        let picker_active =
            cascade.picker_open && cascade.picker_target_alpha > 0.5 && cascade.picker_target == *tgt;
        let hov_sw = *hover == CascadeHit::ColorSwatch(*tgt);
        let hov_hex = *hover == CascadeHit::ColorHex(*tgt);
        if editing || picker_active {
            fill_rr(&p.dc_rt, pill, 17.0, &b_sel);
            stroke_rr(&p.dc_rt, pill, 17.0, &b_acc, 1.1);
        } else if hov_sw || hov_hex {
            fill_rr(&p.dc_rt, pill, 17.0, &b_sel);
        } else {
            fill_rr(&p.dc_rt, pill, 17.0, &b_elev);
        }

        let sw_r = RectF { x: pill.x + 10.0, y: pill.y + 7.0, w: 38.0, h: 20.0 };
        swatch_rects[idx] = pill;
        let hex_val = cfg.get_custom_color(*tgt);
        if let Ok(sw_br) = unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(hex_val, 1.0), None) } {
            fill_rr(&p.dc_rt, sw_r, 4.0, &sw_br);
        }
        stroke_rr(&p.dc_rt, sw_r, 4.0, &b_div, 0.8);
        p.hits.push((
            RectF { x: pill.x, y: pill.y, w: 54.0, h: pill.h },
            CascadeHit::ColorSwatch(*tgt),
        ));

        let hex_r = RectF { x: pill.x + 58.0, y: pill.y, w: pill.w - 66.0, h: pill.h };
        if editing && cascade.hex_select_all {
            let sel_pill = RectF { x: hex_r.x - 2.0, y: hex_r.y + 7.0, w: 68.0, h: hex_r.h - 14.0 };
            if let Ok(b_hsel) = unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.accent, 0.35), None) } {
                fill_rr(&p.dc_rt, sel_pill, 4.0, &b_hsel);
            }
        }
        let display_hex = if editing && !cascade.hex_select_all {
            format!("{}|", cascade.hex_buf)
        } else if editing {
            cascade.hex_buf.clone()
        } else {
            hex_val.to_ascii_uppercase()
        };
        draw_txt(&p.dc_rt, &display_hex, fmt_item, hex_r, &b_txt);
        p.hits.push((hex_r, CascadeHit::ColorHex(*tgt)));
        cy += 44.0;
    }

    // Responsive `Guardar tema` button:
    // - Disabled when `!save_dirty` (cannot save identical duplicates)
    // - Active idle: Accent 30% opacity; hover eases 30% -> 70%; press compresses + 85% opacity
    let save_r = RectF { x: pad, y: 290.0, w: inner_w, h: 36.0 };
    if cascade.saving_theme {
        fill_rr(&p.dc_rt, save_r, 18.0, &b_sel);
        stroke_rr(&p.dc_rt, save_r, 18.0, &b_acc, 1.1);
        let txt = if cascade.theme_name_buf.is_empty() {
            s.settings_theme_name_prompt.to_string()
        } else {
            format!("{}|", cascade.theme_name_buf)
        };
        draw_txt(
            &p.dc_rt,
            &txt,
            fmt_small,
            RectF { x: save_r.x + 16.0, y: save_r.y, w: save_r.w - 32.0, h: save_r.h },
            if cascade.theme_name_buf.is_empty() { &b_sub } else { &b_txt },
        );
        p.hits.push((save_r, CascadeHit::SaveThemeBtn));
    } else if !save_dirty {
        if let Ok(b_dis) = unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&elev, 0.50), None) } {
            fill_rr(&p.dc_rt, save_r, 18.0, &b_dis);
        }
        draw_bmp(
            &p.dc_rt,
            p.icons.bookmark(dark),
            RectF { x: save_r.x + (save_r.w - 116.0) * 0.5, y: save_r.y + 10.0, w: 16.0, h: 16.0 },
            0.35,
        );
        if let Ok(b_dis_txt) = unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.text_secondary, 0.45), None) } {
            draw_txt(
                &p.dc_rt,
                s.settings_save_theme,
                fmt_center,
                RectF { x: save_r.x + 18.0, y: save_r.y, w: save_r.w - 18.0, h: save_r.h },
                &b_dis_txt,
            );
        }
    } else {
        let is_pressed = *pressed == CascadeHit::SaveThemeBtn;
        let press_y = if is_pressed { 1.2 } else { 0.0 };
        let press_inset = if is_pressed { 1.5 } else { 0.0 };
        let draw_r = RectF {
            x: save_r.x + press_inset,
            y: save_r.y + press_y,
            w: save_r.w - press_inset * 2.0,
            h: save_r.h - press_inset,
        };
        let alpha = if is_pressed {
            0.85
        } else {
            0.30 + 0.40 * cascade.save_hover_frac.clamp(0.0, 1.0)
        };
        if let Ok(b_save_bg) = unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.accent, alpha), None) } {
            fill_rr(&p.dc_rt, draw_r, 18.0, &b_save_bg);
        }
        if let Ok(b_save_brd) = unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.accent, 0.55), None) } {
            stroke_rr(&p.dc_rt, draw_r, 18.0, &b_save_brd, 0.9);
        }
        let fg_hex = if alpha >= 0.50 {
            contrast_text_for(&t.accent)
        } else {
            &t.text_primary
        };
        let fg_is_light = fg_hex.eq_ignore_ascii_case("#FFFFFF") || dark;
        draw_bmp(
            &p.dc_rt,
            p.icons.bookmark(if alpha >= 0.50 { fg_hex == "#FFFFFF" } else { fg_is_light }),
            RectF { x: draw_r.x + (draw_r.w - 116.0) * 0.5, y: draw_r.y + 10.0, w: 16.0, h: 16.0 },
            0.96,
        );
        if let Ok(b_fg) = unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(fg_hex, 1.0), None) } {
            draw_txt(
                &p.dc_rt,
                s.settings_save_theme,
                fmt_center,
                RectF { x: draw_r.x + 18.0, y: draw_r.y, w: draw_r.w - 18.0, h: draw_r.h },
                &b_fg,
            );
        }
        p.hits.push((save_r, CascadeHit::SaveThemeBtn));
    }

    (swatch_rects, preset_btn)
}

#[allow(clippy::too_many_arguments)]
fn draw_presets_panel(
    p: &mut LayeredPopup,
    cfg: &AppConfig,
    is_es: bool,
    cascade: &SettingsCascadeState,
    entries: &[ThemeEntry],
    list_h: f32,
    hover: &CascadeHit,
    fmt_item: &IDWriteTextFormat,
    fmt_small_center: &IDWriteTextFormat,
) {
    p.hits.clear();
    let dark = cfg.is_dark();
    let t = &cfg.theme_tokens;
    let active_label = cascade
        .presets_snapshot
        .as_ref()
        .and_then(|s| s.active_custom_theme.as_deref().or(s.active_catalog_theme.as_deref()))
        .map(str::to_string)
        .unwrap_or_else(|| cfg.active_preset_label(is_es));
    let Ok(b_bg) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&cfg.surface_popup(), 1.0), None) }) else { return };
    let Ok(b_div) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.divider, 1.0), None) }) else { return };
    let Ok(b_sel) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.bg_row_selected, 1.0), None) }) else { return };
    let Ok(b_hov) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.bg_row_hover, 1.0), None) }) else { return };
    let Ok(b_txt) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.text_primary, 1.0), None) }) else { return };
    let Ok(b_sub) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.text_secondary, 1.0), None) }) else { return };
    let Ok(b_red) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f("#EF4444", 1.0), None) }) else { return };

    let card = RectF { x: 0.75, y: 0.75, w: PRESETS_W - 1.5, h: list_h - 1.5 };
    fill_rr(&p.dc_rt, card, 14.0, &b_bg);
    stroke_rr(&p.dc_rt, card, 14.0, &b_div, 1.0);

    let total = entries.len();
    let has_overflow = total > PRESETS_MAX_VISIBLE;
    let max_scroll = total.saturating_sub(PRESETS_MAX_VISIBLE);
    let skip = cascade.presets_scroll.min(max_scroll);
    let now = Instant::now();

    let list_w = if has_overflow { PRESETS_W - 18.0 } else { PRESETS_W - 12.0 };
    let mut y = 6.0;
    for (idx, entry) in entries.iter().enumerate().skip(skip).take(PRESETS_MAX_VISIBLE) {
        let rr = RectF { x: 6.0, y, w: list_w, h: PRESETS_ROW_H };
        let row_alpha = cascade.deleting_row_alpha(&entry.name);
        let is_deleting = row_alpha < 0.999;
        let is_active = entry.name.eq_ignore_ascii_case(&active_label)
            || (entry.source == ThemeSource::Builtin
                && active_label.eq_ignore_ascii_case("Oscuro")
                && entry.name.starts_with("Oscuro pred"));
        let is_hov = !is_deleting
            && (cascade.presets_highlight == Some(idx)
                || *hover == CascadeHit::PresetEntry(idx)
                || *hover == CascadeHit::PresetCustomDelete(idx));

        if is_deleting {
            // Subtle fading red backdrop during deletion fade-out
            if let Ok(b_del_bg) = unsafe {
                p.dc_rt
                    .CreateSolidColorBrush(&color_f("#EF4444", 0.22 * row_alpha), None)
            } {
                fill_rr(&p.dc_rt, rr, 8.0, &b_del_bg);
            }
        } else if is_active {
            fill_rr(&p.dc_rt, rr, 8.0, &b_sel);
        } else if is_hov {
            fill_rr(&p.dc_rt, rr, 8.0, &b_hov);
        }

        let right_pad = if is_active && entry.source == ThemeSource::UserSaved {
            48.0
        } else if is_active || entry.source == ThemeSource::UserSaved {
            28.0
        } else {
            10.0
        };
        if is_deleting {
            if let Ok(b_fade_txt) = unsafe {
                p.dc_rt
                    .CreateSolidColorBrush(&color_f(&t.text_primary, row_alpha), None)
            } {
                draw_txt(
                    &p.dc_rt,
                    &entry.name,
                    fmt_item,
                    RectF {
                        x: rr.x + 12.0 + (1.0 - row_alpha) * 6.0,
                        y: rr.y,
                        w: (rr.w - 12.0 - right_pad).max(30.0),
                        h: rr.h,
                    },
                    &b_fade_txt,
                );
            }
        } else {
            draw_txt(
                &p.dc_rt,
                &entry.name,
                fmt_item,
                RectF { x: rr.x + 12.0, y: rr.y, w: (rr.w - 12.0 - right_pad).max(30.0), h: rr.h },
                &b_txt,
            );
        }

        if is_active {
            draw_bmp(
                &p.dc_rt,
                p.icons.checkmark(dark),
                RectF { x: rr.x + rr.w - 22.0, y: rr.y + 6.5, w: 15.0, h: 15.0 },
                0.96 * row_alpha,
            );
        }
        if !is_deleting {
            p.hits.push((rr, CascadeHit::PresetEntry(idx)));
        }

        // Hold-to-delete trash icon with circular 1.6s progress ring for user-saved themes (mouse OR long-press Enter)
        let hold_prog = cascade.trash_hold_progress(idx, now);
        if entry.source == ThemeSource::UserSaved && (is_hov || hold_prog > 0.0 || is_deleting) {
            let del_x = if is_active { rr.x + rr.w - 46.0 } else { rr.x + rr.w - 26.0 };
            let del_r = RectF { x: del_x, y: rr.y + 3.0, w: 22.0, h: 22.0 };
            let dcx = del_r.x + del_r.w * 0.5;
            let dcy = del_r.y + del_r.h * 0.5;
            if hold_prog > 0.0 {
                if let Ok(b_trk) = unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.divider, 0.7), None) } {
                    stroke_rr(&p.dc_rt, RectF { x: dcx - 10.0, y: dcy - 10.0, w: 20.0, h: 20.0 }, 10.0, &b_trk, 1.8);
                }
                if let Some(factory) = unsafe { p.dc_rt.GetFactory().ok() } {
                    draw_progress_arc(&factory, &p.dc_rt, dcx, dcy, 10.0, hold_prog, &b_red);
                }
            } else if is_deleting {
                if let Ok(b_done) = unsafe { p.dc_rt.CreateSolidColorBrush(&color_f("#EF4444", row_alpha), None) } {
                    stroke_rr(&p.dc_rt, RectF { x: dcx - 10.0, y: dcy - 10.0, w: 20.0, h: 20.0 }, 10.0, &b_done, 1.8);
                }
            }
            let trash_op = if is_deleting {
                row_alpha
            } else if hold_prog > 0.0 || *hover == CascadeHit::PresetCustomDelete(idx) {
                1.0
            } else {
                0.68
            };
            draw_bmp(
                &p.dc_rt,
                p.icons.trash(dark),
                RectF { x: del_r.x + 4.5, y: del_r.y + 4.5, w: 13.0, h: 13.0 },
                trash_op,
            );
            if !is_deleting {
                p.hits.push((del_r, CascadeHit::PresetCustomDelete(idx)));
            }
        }
        y += PRESETS_ROW_H;
    }

    // Minimalist scrollbar + bottom arrow/pill indicator when more themes exist
    if has_overflow {
        let track_top = 8.0;
        let track_h = (vis_rows_h() - 4.0).max(24.0);
        let thumb_h = (track_h * (PRESETS_MAX_VISIBLE as f32 / total as f32)).clamp(20.0, track_h);
        let frac = if max_scroll > 0 { skip as f32 / max_scroll as f32 } else { 0.0 };
        let thumb_r = RectF {
            x: PRESETS_W - 8.0,
            y: track_top + (track_h - thumb_h) * frac,
            w: 3.0,
            h: thumb_h,
        };
        if let Ok(b_th) = unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.text_secondary, 0.50), None) } {
            fill_rr(&p.dc_rt, thumb_r, 1.5, &b_th);
        }

        let remaining = total.saturating_sub(skip + PRESETS_MAX_VISIBLE);
        let footer_r = RectF { x: 8.0, y: list_h - 20.0, w: PRESETS_W - 16.0, h: 16.0 };
        if remaining > 0 {
            draw_bmp(
                &p.dc_rt,
                p.icons.arrow_down(dark),
                RectF { x: footer_r.x + footer_r.w * 0.5 - 24.0, y: footer_r.y + 1.0, w: 13.0, h: 13.0 },
                0.78,
            );
            draw_txt(
                &p.dc_rt,
                &format!("+{remaining}"),
                fmt_small_center,
                RectF { x: footer_r.x + footer_r.w * 0.5 - 10.0, y: footer_r.y, w: 34.0, h: footer_r.h },
                &b_sub,
            );
            p.hits.push((footer_r, CascadeHit::PresetScrollMore));
        } else if skip > 0 {
            draw_bmp(
                &p.dc_rt,
                p.icons.arrow_up(dark),
                RectF { x: footer_r.x + footer_r.w * 0.5 - 6.5, y: footer_r.y + 1.0, w: 13.0, h: 13.0 },
                0.78,
            );
            p.hits.push((footer_r, CascadeHit::PresetScrollUp));
        }
    }
}

const fn vis_rows_h() -> f32 {
    PRESETS_MAX_VISIBLE as f32 * PRESETS_ROW_H
}

fn draw_picker_panel(
    p: &mut LayeredPopup,
    cfg: &AppConfig,
    cascade: &SettingsCascadeState,
    target: ColorTokenTarget,
    cache: &mut ColorPickerCache,
) -> (RectTuple, RectTuple) {
    p.hits.clear();
    let t = &cfg.theme_tokens;
    let Ok(b_bg) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&cfg.surface_popup(), 1.0), None) }) else {
        return ((0.0, 0.0, PICKER_CARD_W, PICKER_CARD_H), (0.0, 0.0, PICKER_CARD_W, PICKER_HUE_H));
    };
    let Ok(b_div) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.divider, 1.0), None) }) else {
        return ((0.0, 0.0, PICKER_CARD_W, PICKER_CARD_H), (0.0, 0.0, PICKER_CARD_W, PICKER_HUE_H));
    };
    let Ok(b_wht) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f("#FFFFFF", 1.0), None) }) else {
        return ((0.0, 0.0, PICKER_CARD_W, PICKER_CARD_H), (0.0, 0.0, PICKER_CARD_W, PICKER_HUE_H));
    };

    let card = RectF {
        x: PICKER_MARGIN + 0.5,
        y: PICKER_MARGIN + 0.5,
        w: PICKER_CARD_W - 1.0,
        h: PICKER_CARD_H - 1.0,
    };
    fill_rr(&p.dc_rt, card, 14.0, &b_bg);
    stroke_rr(&p.dc_rt, card, 14.0, &b_div, 1.0);

    // Use persistent per-channel HSV so dragging to white/black NEVER resets hue back to red!
    let (hue, sat, val) = cascade.picker_hsv[color_target_idx(target)];
    let active_hex = hsv_to_hex(hue, sat, val);
    let pure_hue_hex = hsv_to_hex(hue, 1.0, 1.0);

    let pad = 6.0;
    let sv_r = RectF {
        x: PICKER_MARGIN + pad,
        y: PICKER_MARGIN + pad,
        w: PICKER_CARD_W - pad * 2.0,
        h: PICKER_CARD_H - pad * 2.0 - PICKER_HUE_H - 4.0,
    };
    let rt_base: windows::Win32::Graphics::Direct2D::ID2D1RenderTarget = p.dc_rt.clone().into();
    if let Some(bmp) = cache.sv_bitmap_rounded(&rt_base, hue) {
        draw_bmp(&p.dc_rt, &bmp, sv_r, 1.0);
    }
    p.hits.push((sv_r, CascadeHit::PickerSvPad));

    let hue_r = RectF {
        x: PICKER_MARGIN + pad,
        y: sv_r.y + sv_r.h + 4.0,
        w: PICKER_CARD_W - pad * 2.0,
        h: PICKER_HUE_H,
    };
    if let Some(hbmp) = cache.hue_bitmap_rounded(&rt_base) {
        draw_bmp(&p.dc_rt, &hbmp, hue_r, 1.0);
    }
    p.hits.push((hue_r, CascadeHit::PickerHueBar));

    let hx = sv_r.x + sat.clamp(0.0, 1.0) * sv_r.w;
    let hy = sv_r.y + (1.0 - val.clamp(0.0, 1.0)) * sv_r.h;
    let sv_handle = RectF { x: hx - 8.0, y: hy - 8.0, w: 16.0, h: 16.0 };
    if let Ok(b_cur) = unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&active_hex, 1.0), None) } {
        fill_rr(&p.dc_rt, sv_handle, 8.0, &b_cur);
    }
    stroke_rr(&p.dc_rt, sv_handle, 8.0, &b_wht, 1.8);

    let hpx = hue_r.x + (hue / 360.0).clamp(0.0, 1.0) * hue_r.w;
    let hpy = hue_r.y + hue_r.h * 0.5;
    let hue_handle = RectF { x: hpx - 8.0, y: hpy - 8.0, w: 16.0, h: 16.0 };
    if let Ok(b_hue) = unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&pure_hue_hex, 1.0), None) } {
        fill_rr(&p.dc_rt, hue_handle, 8.0, &b_hue);
    }
    stroke_rr(&p.dc_rt, hue_handle, 8.0, &b_wht, 1.8);

    ((sv_r.x, sv_r.y, sv_r.w, sv_r.h), (hue_r.x, hue_r.y, hue_r.w, hue_r.h))
}

fn draw_language_panel(
    p: &mut LayeredPopup,
    cfg: &AppConfig,
    s: &Strings,
    hover: &CascadeHit,
    fmt_item: &IDWriteTextFormat,
) {
    p.hits.clear();
    let dark = cfg.is_dark();
    let t = &cfg.theme_tokens;
    let Ok(b_bg) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&cfg.surface_popup(), 1.0), None) }) else { return };
    let Ok(b_div) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.divider, 1.0), None) }) else { return };
    let Ok(b_sel) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.bg_row_selected, 1.0), None) }) else { return };
    let Ok(b_hov) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.bg_row_hover, 1.0), None) }) else { return };
    let Ok(b_txt) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.text_primary, 1.0), None) }) else { return };

    let card = RectF { x: 0.75, y: 0.75, w: SUB_LANG_W - 1.5, h: SUB_LANG_H - 1.5 };
    fill_rr(&p.dc_rt, card, 14.0, &b_bg);
    stroke_rr(&p.dc_rt, card, 14.0, &b_div, 1.0);

    let langs = [
        (LanguagePref::Auto, s.settings_lang_auto),
        (LanguagePref::Es, "Español"),
        (LanguagePref::En, "English"),
    ];
    let mut y = 8.0;
    for (pref, lbl) in langs {
        let rr = RectF { x: 7.0, y, w: SUB_LANG_W - 14.0, h: 32.0 };
        let is_act = cfg.language == pref;
        if is_act {
            fill_rr(&p.dc_rt, rr, 8.0, &b_sel);
        } else if *hover == CascadeHit::LangItem(pref) {
            fill_rr(&p.dc_rt, rr, 8.0, &b_hov);
        }
        draw_txt(
            &p.dc_rt,
            lbl,
            fmt_item,
            RectF { x: rr.x + 12.0, y: rr.y, w: rr.w - 34.0, h: rr.h },
            &b_txt,
        );
        if is_act {
            draw_bmp(
                &p.dc_rt,
                p.icons.checkmark(dark),
                RectF { x: rr.x + rr.w - 24.0, y: rr.y + 8.5, w: 15.0, h: 15.0 },
                0.96,
            );
        }
        p.hits.push((rr, CascadeHit::LangItem(pref)));
        y += 36.0;
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_shortcuts_panel(
    p: &mut LayeredPopup,
    app_state: &AppState,
    cfg: &AppConfig,
    s: &Strings,
    cascade: &SettingsCascadeState,
    hover: &CascadeHit,
    fmt_item: &IDWriteTextFormat,
    fmt_val: &IDWriteTextFormat,
) {
    p.hits.clear();
    let t = &cfg.theme_tokens;
    let Ok(b_bg) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&cfg.surface_popup(), 1.0), None) }) else { return };
    let Ok(b_div) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.divider, 1.0), None) }) else { return };
    let Ok(b_sel) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.bg_row_selected, 1.0), None) }) else { return };
    let Ok(b_hov) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.bg_row_hover, 1.0), None) }) else { return };
    let Ok(b_acc) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.accent, 1.0), None) }) else { return };
    let Ok(b_txt) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.text_primary, 1.0), None) }) else { return };
    let Ok(b_err) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f("#EF4444", 1.0), None) }) else { return };

    let card = RectF { x: 0.75, y: 0.75, w: SUB_SHORTCUTS_W - 1.5, h: SUB_SHORTCUTS_H - 1.5 };
    fill_rr(&p.dc_rt, card, 14.0, &b_bg);
    stroke_rr(&p.dc_rt, card, 14.0, &b_div, 1.0);

    let rows = [
        (
            CascadeHit::ShortcutGlobal,
            s.settings_hotkey,
            if app_state.capturing_hotkey == Some(HotkeySlot::GlobalFloating) {
                s.settings_hotkey_prompt.to_string()
            } else {
                cfg.hotkey.display_label()
            },
            app_state.capturing_hotkey == Some(HotkeySlot::GlobalFloating),
        ),
        (
            CascadeHit::ShortcutOpenMain,
            s.settings_open_main_hotkey,
            if app_state.capturing_hotkey == Some(HotkeySlot::OpenMain) {
                s.settings_hotkey_prompt.to_string()
            } else {
                cfg.open_main_hotkey.display_label()
            },
            app_state.capturing_hotkey == Some(HotkeySlot::OpenMain),
        ),
        (
            CascadeHit::ShortcutPreview,
            if s.info_folder == "Carpeta" { "Vista previa" } else { "Quick preview" },
            if app_state.capturing_hotkey == Some(HotkeySlot::Preview) {
                s.settings_hotkey_prompt.to_string()
            } else {
                cfg.preview_hotkey.display_label()
            },
            app_state.capturing_hotkey == Some(HotkeySlot::Preview),
        ),
        (
            CascadeHit::ShortcutAppPrefix,
            if s.info_folder == "Carpeta" { "Prefijo solo apps" } else { "Apps prefix" },
            if app_state.editing_app_prefix {
                format!("{}|", cfg.app_prefix)
            } else {
                cfg.app_prefix.clone()
            },
            app_state.editing_app_prefix,
        ),
    ];

    let mut y = 10.0;
    for (hit, label, value, active) in rows {
        let rr = RectF { x: 10.0, y, w: SUB_SHORTCUTS_W - 20.0, h: 32.0 };
        if active {
            fill_rr(&p.dc_rt, rr, 8.0, &b_sel);
        } else if *hover == hit {
            fill_rr(&p.dc_rt, rr, 8.0, &b_hov);
        }
        draw_txt(&p.dc_rt, label, fmt_item, RectF { x: rr.x + 8.0, y: rr.y, w: 142.0, h: rr.h }, &b_txt);
        let val_r = RectF { x: rr.x + rr.w - 114.0, y: rr.y, w: 106.0, h: rr.h - 4.0 };
        draw_txt(&p.dc_rt, &value, fmt_val, val_r, &b_txt);
        unsafe {
            p.dc_rt.DrawLine(
                D2D_POINT_2F { x: val_r.x + 4.0, y: rr.y + rr.h - 5.0 },
                D2D_POINT_2F { x: val_r.x + val_r.w - 4.0, y: rr.y + rr.h - 5.0 },
                if active { &b_acc } else { &b_div },
                if active { 1.4 } else { 1.0 },
                None,
            );
        }
        p.hits.push((rr, hit));
        y += 37.0;
    }

    if let Some((err_msg, until)) = &cascade.shortcut_error {
        if Instant::now() < *until {
            draw_txt(
                &p.dc_rt,
                err_msg,
                fmt_val,
                RectF { x: 14.0, y: 158.0, w: SUB_SHORTCUTS_W - 28.0, h: 18.0 },
                &b_err,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_update_panel(
    p: &mut LayeredPopup,
    cfg: &AppConfig,
    s: &Strings,
    upd: &UpdateView<'_>,
    hover: &CascadeHit,
    pressed: &CascadeHit,
    fmt_item: &IDWriteTextFormat,
    fmt_center: &IDWriteTextFormat,
    fmt_notes: &IDWriteTextFormat,
) {
    p.hits.clear();
    let t = &cfg.theme_tokens;
    let elev = cfg.surface_elevated();
    let Ok(b_bg) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&cfg.surface_popup(), 1.0), None) }) else { return };
    let Ok(b_elev) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&elev, 1.0), None) }) else { return };
    let Ok(b_div) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.divider, 1.0), None) }) else { return };
    let Ok(b_acc) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.accent, 1.0), None) }) else { return };
    let Ok(b_sel) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.bg_row_selected, 1.0), None) }) else { return };
    let Ok(b_txt) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.text_primary, 1.0), None) }) else { return };
    let Ok(b_sub) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.text_secondary, 1.0), None) }) else { return };
    let Ok(b_err) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f("#EF4444", 1.0), None) }) else { return };

    let card = RectF { x: 0.75, y: 0.75, w: SUB_UPDATE_W - 1.5, h: SUB_UPDATE_H - 1.5 };
    fill_rr(&p.dc_rt, card, 14.0, &b_bg);
    stroke_rr(&p.dc_rt, card, 14.0, &b_div, 1.0);

    let pad = 16.0;
    let iw = SUB_UPDATE_W - pad * 2.0;
    let header = if let Some(info) = upd.info {
        format!("JustFind v{CURRENT_VERSION} → v{}", info.version)
    } else {
        format!("JustFind v{CURRENT_VERSION}")
    };
    draw_txt(&p.dc_rt, &header, fmt_item, RectF { x: pad, y: 14.0, w: iw, h: 22.0 }, &b_txt);

    let notes = upd
        .info
        .map(|i| i.notes.as_str())
        .filter(|n| !n.is_empty())
        .unwrap_or("Mejoras de rendimiento y correcciones.");
    draw_txt(&p.dc_rt, notes, fmt_notes, RectF { x: pad, y: 40.0, w: iw, h: 66.0 }, &b_sub);

    if let Some(err) = upd.error {
        draw_txt(&p.dc_rt, err, fmt_center, RectF { x: pad, y: 108.0, w: iw, h: 18.0 }, &b_err);
    } else if upd.downloading {
        let lbl = format!("{} {}%", s.settings_update_downloading, upd.download_pct);
        draw_txt(&p.dc_rt, &lbl, fmt_center, RectF { x: pad, y: 108.0, w: iw, h: 16.0 }, &b_sub);
        let trk = RectF { x: pad, y: 128.0, w: iw, h: 6.0 };
        fill_rr(&p.dc_rt, trk, 3.0, &b_elev);
        let fill_w = (iw * (upd.download_pct as f32 / 100.0)).max(6.0);
        fill_rr(&p.dc_rt, RectF { w: fill_w, ..trk }, 3.0, &b_acc);
    }

    let btn_y = 140.0;
    let btn_now = RectF { x: pad, y: btn_y, w: iw - 92.0, h: 32.0 };
    if !upd.downloading {
        let press_y = if *pressed == CascadeHit::UpdateNowBtn { 1.0 } else { 0.0 };
        let draw_now = RectF { y: btn_now.y + press_y, ..btn_now };
        let alpha = if *hover == CascadeHit::UpdateNowBtn { 0.72 } else { 0.34 };
        if let Ok(b_bg_now) = unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.accent, alpha), None) } {
            fill_rr(&p.dc_rt, draw_now, 16.0, &b_bg_now);
        }
        let fg = if alpha >= 0.5 { contrast_text_for(&t.accent) } else { &t.text_primary };
        if let Ok(b_fg) = unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(fg, 1.0), None) } {
            draw_txt(&p.dc_rt, s.settings_update_now, fmt_center, draw_now, &b_fg);
        }
        p.hits.push((btn_now, CascadeHit::UpdateNowBtn));
    }

    let btn_later = RectF { x: pad + iw - 84.0, y: btn_y, w: 84.0, h: 32.0 };
    if *hover == CascadeHit::UpdateLaterBtn {
        fill_rr(&p.dc_rt, btn_later, 16.0, &b_sel);
    } else {
        fill_rr(&p.dc_rt, btn_later, 16.0, &b_elev);
    }
    draw_txt(&p.dc_rt, s.settings_update_later, fmt_center, btn_later, &b_sub);
    p.hits.push((btn_later, CascadeHit::UpdateLaterBtn));
}

#[allow(clippy::too_many_arguments)]
fn draw_more_panel(
    p: &mut LayeredPopup,
    cfg: &AppConfig,
    s: &Strings,
    upd: &UpdateView<'_>,
    hover: &CascadeHit,
    pressed: &CascadeHit,
    fmt_item: &IDWriteTextFormat,
    fmt_small: &IDWriteTextFormat,
    fmt_center: &IDWriteTextFormat,
) {
    p.hits.clear();
    let dark = cfg.is_dark();
    let t = &cfg.theme_tokens;
    let elev = cfg.surface_elevated();
    let Ok(b_bg) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&cfg.surface_popup(), 1.0), None) }) else { return };
    let Ok(b_elev) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&elev, 1.0), None) }) else { return };
    let Ok(b_div) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.divider, 1.0), None) }) else { return };
    let Ok(b_sel) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.bg_row_selected, 1.0), None) }) else { return };
    let Ok(b_hov) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.bg_row_hover, 1.0), None) }) else { return };
    let Ok(b_txt) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.text_primary, 1.0), None) }) else { return };
    let Ok(b_sub) = (unsafe { p.dc_rt.CreateSolidColorBrush(&color_f(&t.text_secondary, 1.0), None) }) else { return };

    let card = RectF { x: 0.75, y: 0.75, w: SUB_MORE_W - 1.5, h: SUB_MORE_H - 1.5 };
    fill_rr(&p.dc_rt, card, 14.0, &b_bg);
    stroke_rr(&p.dc_rt, card, 14.0, &b_div, 1.0);

    let pad = 14.0;
    let iw = SUB_MORE_W - pad * 2.0;

    draw_txt(&p.dc_rt, s.settings_more_entrance, fmt_item, RectF { x: pad, y: 12.0, w: iw, h: 18.0 }, &b_sub);
    let half_w = (iw - 8.0) * 0.5;
    for (i, (is_center, lbl)) in [
        (false, s.settings_entrance_spring),
        (true, s.settings_entrance_center),
    ]
    .iter()
    .enumerate()
    {
        let r = RectF { x: pad + i as f32 * (half_w + 8.0), y: 34.0, w: half_w, h: 28.0 };
        let active = cfg.floating_center_expand == *is_center;
        if active || *hover == CascadeHit::MoreEntrance(*is_center) {
            fill_rr(&p.dc_rt, r, 14.0, &b_sel);
        } else {
            fill_rr(&p.dc_rt, r, 14.0, &b_elev);
        }
        draw_txt(&p.dc_rt, lbl, fmt_center, r, &b_txt);
        p.hits.push((r, CascadeHit::MoreEntrance(*is_center)));
    }

    let toggles = [
        (CascadeHit::MoreRelativeDates, cfg.relative_dates, s.settings_relative_dates),
        (CascadeHit::MorePreviewFollow, cfg.preview_follow_selection, s.settings_preview_follow),
        (CascadeHit::MoreStartWindows, cfg.start_with_windows, s.settings_start_windows),
        (CascadeHit::MoreCloseExits, cfg.close_exits_app, s.settings_close_exits),
        (CascadeHit::MoreAutoUpdates, cfg.auto_check_updates, s.settings_update_auto),
    ];
    let mut y = 72.0;
    for (hit, checked, lbl) in toggles {
        let r = RectF { x: pad, y, w: iw, h: 28.0 };
        if *hover == hit {
            fill_rr(&p.dc_rt, r, 7.0, &b_hov);
        }
        let check_r = RectF { x: r.x + 6.0, y: r.y + 6.5, w: 15.0, h: 15.0 };
        if checked {
            fill_rr(&p.dc_rt, check_r, 4.0, &b_sel);
            stroke_rr(&p.dc_rt, check_r, 4.0, &b_txt, 0.9);
            draw_bmp(&p.dc_rt, p.icons.checkmark(dark), RectF { x: check_r.x + 2.0, y: check_r.y + 2.0, w: 11.0, h: 11.0 }, 0.96);
        } else {
            stroke_rr(&p.dc_rt, check_r, 4.0, &b_sub, 0.9);
        }
        draw_txt(&p.dc_rt, lbl, fmt_small, RectF { x: r.x + 28.0, y: r.y, w: r.w - 32.0, h: r.h }, &b_txt);
        p.hits.push((r, hit));
        y += 29.0;
    }

    let check_r = RectF { x: pad, y: 222.0, w: iw, h: 30.0 };
    let chk_press = if *pressed == CascadeHit::MoreCheckUpdatesBtn { 1.0 } else { 0.0 };
    let check_draw = RectF { y: check_r.y + chk_press, ..check_r };
    if *hover == CascadeHit::MoreCheckUpdatesBtn {
        fill_rr(&p.dc_rt, check_draw, 15.0, &b_sel);
    } else {
        fill_rr(&p.dc_rt, check_draw, 15.0, &b_elev);
    }
    let chk_lbl = if upd.checking {
        s.settings_update_checking
    } else {
        s.settings_update_check
    };
    draw_txt(&p.dc_rt, chk_lbl, fmt_center, check_draw, &b_txt);
    p.hits.push((check_r, CascadeHit::MoreCheckUpdatesBtn));

    let btn_r = RectF { x: pad, y: 260.0, w: iw, h: 32.0 };
    let fl_press = if *pressed == CascadeHit::MoreOpenFloating { 1.0 } else { 0.0 };
    let btn_draw = RectF { y: btn_r.y + fl_press, ..btn_r };
    if *hover == CascadeHit::MoreOpenFloating {
        fill_rr(&p.dc_rt, btn_draw, 16.0, &b_sel);
    } else {
        fill_rr(&p.dc_rt, btn_draw, 16.0, &b_elev);
    }
    draw_txt(&p.dc_rt, s.item_switch_floating, fmt_center, btn_draw, &b_txt);
    p.hits.push((btn_r, CascadeHit::MoreOpenFloating));
}
