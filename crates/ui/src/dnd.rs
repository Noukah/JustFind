use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::sync::Once;
use windows::core::{implement, w, Interface, HRESULT, PCWSTR};
use windows::Win32::Foundation::{
    BOOL, COLORREF, DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, HWND,
    LPARAM, LRESULT, POINT, RECT, SIZE, S_OK, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    AlphaBlend, CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject,
    DrawTextW, GetDC, GetObjectW, PtInRect, ReleaseDC, SelectObject, SetBkMode, SetTextColor,
    AC_SRC_ALPHA, AC_SRC_OVER, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION,
    CLEARTYPE_QUALITY, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CENTER, DT_SINGLELINE, DT_VCENTER,
    FW_BOLD, HBITMAP, HDC, HGDIOBJ, TRANSPARENT,
};
use windows::Win32::System::Com::{CoCreateInstance, IDataObject, CLSCTX_INPROC_SERVER};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::{
    DoDragDrop, IDropSource, IDropSource_Impl, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK,
};
use windows::Win32::System::SystemServices::{MK_LBUTTON, MK_RBUTTON, MODIFIERKEYS_FLAGS};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BHID_DataObject, CLSID_DragDropHelper, IDragSourceHelper, IDragSourceHelper2,
    ILCreateFromPathW, ILFree, IShellItemArray, IShellItemImageFactory,
    SHCreateShellItemArrayFromIDLists, DSH_ALLOWDROPDESCRIPTIONTEXT, SHDRAGIMAGE,
    SIIGBF_RESIZETOFIT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetWindowRect, IsWindowVisible,
    LoadCursorW, RegisterClassW, SetCursor, SetWindowPos, ShowWindow, UpdateLayeredWindow,
    HWND_TOPMOST, IDC_ARROW, SWP_NOACTIVATE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE, SW_SHOWNOACTIVATE,
    ULW_ALPHA, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

static REGISTER_PREVIEW_CLASS: Once = Once::new();

unsafe extern "system" fn preview_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

/// Returns `true` if the screen-space `pt` lies inside either visible JustFind window.
pub fn is_point_inside_windows(pt: POINT, main_hwnd: HWND, floating_hwnd: HWND) -> bool {
    unsafe {
        for h in [floating_hwnd, main_hwnd] {
            if h.0.is_null() || !IsWindowVisible(h).as_bool() {
                continue;
            }
            let mut rc = RECT::default();
            if GetWindowRect(h, &mut rc).is_ok() && PtInRect(&rc, pt).as_bool() {
                return true;
            }
        }
    }
    false
}

/// Click-through layered preview HWND showing the stacked Explorer-style thumbnail card
/// while the user drags INSIDE JustFind (before entering OLE `DoDragDrop`).
/// Guarantees zero `no-drop` (`🚫`) cursor inside JustFind; destroyed on drop or handoff.
pub struct DragPreviewWindow {
    hwnd: HWND,
    size: SIZE,
    mem_dc: HDC,
    hbmp: HBITMAP,
    old_bmp: HGDIOBJ,
}

impl DragPreviewWindow {
    pub fn create(paths: &[String], screen_pt: POINT) -> Option<Self> {
        if paths.is_empty() {
            return None;
        }
        unsafe {
            let class_name = w!("JustFindDragPreviewClass");
            let hinst = GetModuleHandleW(None).ok()?;
            REGISTER_PREVIEW_CLASS.call_once(|| {
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(preview_wndproc),
                    hInstance: hinst.into(),
                    lpszClassName: class_name,
                    ..Default::default()
                };
                let _ = RegisterClassW(&wc);
            });

            let mut pidls = PidlListGuard(Vec::with_capacity(paths.len().min(3)));
            for path in paths.iter().take(3) {
                let wide: Vec<u16> = OsStr::new(path)
                    .encode_wide()
                    .chain(std::iter::once(0))
                    .collect();
                let pidl = ILCreateFromPathW(PCWSTR(wide.as_ptr()));
                if !pidl.is_null() {
                    pidls.0.push(pidl as *const ITEMIDLIST);
                }
            }
            if pidls.0.is_empty() {
                return None;
            }
            let array: IShellItemArray = SHCreateShellItemArrayFromIDLists(&pidls.0).ok()?;
            let (hbmp, size) = build_stacked_drag_bitmap(&array, paths.len() as u32)?;

            let x = screen_pt.x - size.cx / 2;
            let y = screen_pt.y - size.cy / 2;
            let Ok(hwnd) = CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TOOLWINDOW
                    | WS_EX_TOPMOST
                    | WS_EX_TRANSPARENT
                    | WS_EX_NOACTIVATE,
                class_name,
                w!(""),
                WS_POPUP,
                x,
                y,
                size.cx,
                size.cy,
                None,
                None,
                hinst,
                None,
            ) else {
                let _ = DeleteObject(HGDIOBJ(hbmp.0));
                return None;
            };

            let screen_dc = GetDC(None);
            let mem_dc = CreateCompatibleDC(screen_dc);
            if mem_dc.0.is_null() {
                let _ = ReleaseDC(None, screen_dc);
                let _ = DestroyWindow(hwnd);
                let _ = DeleteObject(HGDIOBJ(hbmp.0));
                return None;
            }
            let old_bmp = SelectObject(mem_dc, HGDIOBJ(hbmp.0));
            let dst_pt = POINT { x, y };
            let src_pt = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 220,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = UpdateLayeredWindow(
                hwnd,
                screen_dc,
                Some(&dst_pt),
                Some(&size),
                mem_dc,
                Some(&src_pt),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            let _ = ReleaseDC(None, screen_dc);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);

            Some(Self {
                hwnd,
                size,
                mem_dc,
                hbmp,
                old_bmp,
            })
        }
    }

    pub fn move_to(&self, screen_pt: POINT) {
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                screen_pt.x - self.size.cx / 2,
                screen_pt.y - self.size.cy / 2,
                0,
                0,
                SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    pub fn set_visible(&self, visible: bool) {
        unsafe {
            let _ = ShowWindow(
                self.hwnd,
                if visible { SW_SHOWNOACTIVATE } else { SW_HIDE },
            );
        }
    }
}

impl Drop for DragPreviewWindow {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
            if !self.mem_dc.0.is_null() {
                SelectObject(self.mem_dc, self.old_bmp);
                let _ = DeleteDC(self.mem_dc);
            }
            if !self.hbmp.0.is_null() {
                let _ = DeleteObject(HGDIOBJ(self.hbmp.0));
            }
        }
    }
}

#[implement(IDropSource)]
struct SimpleDropSource {
    main_hwnd: usize,
    floating_hwnd: usize,
    preview_hwnd: usize,
    preview_w: i32,
    preview_h: i32,
}

impl SimpleDropSource {
    unsafe fn cursor_pos_if_inside(&self) -> Option<POINT> {
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_err() {
            return None;
        }
        is_point_inside_windows(
            pt,
            HWND(self.main_hwnd as *mut _),
            HWND(self.floating_hwnd as *mut _),
        )
        .then_some(pt)
    }

    unsafe fn sync_preview_to_cursor(&self, inside_hint: Option<POINT>) {
        if self.preview_hwnd == 0 {
            return;
        }
        if let Some(pt) = inside_hint {
            let _ = SetWindowPos(
                HWND(self.preview_hwnd as *mut _),
                HWND_TOPMOST,
                pt.x - self.preview_w / 2,
                pt.y - self.preview_h / 2,
                0,
                0,
                SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        } else {
            let _ = ShowWindow(HWND(self.preview_hwnd as *mut _), SW_HIDE);
        }
    }
}

impl IDropSource_Impl for SimpleDropSource_Impl {
    fn QueryContinueDrag(&self, fescapepressed: BOOL, grfkeystate: MODIFIERKEYS_FLAGS) -> HRESULT {
        if fescapepressed.as_bool() || (grfkeystate & MK_RBUTTON).0 != 0 {
            unsafe { self.sync_preview_to_cursor(None) };
            return DRAGDROP_S_CANCEL;
        }
        if (grfkeystate & MK_LBUTTON).0 == 0 {
            unsafe { self.sync_preview_to_cursor(None) };
            return DRAGDROP_S_DROP;
        }
        // OLE calls `QueryContinueDrag` on every mouse move (unlike `GiveFeedback`, which
        // stops firing once `dweffect` stays 0 inside a window with no `IDropTarget`).
        // Update our stacked preview position continuously so it never freezes at the border.
        unsafe {
            let inside = self.cursor_pos_if_inside();
            self.sync_preview_to_cursor(inside);
            if inside.is_some() {
                if let Ok(c) = LoadCursorW(None, IDC_ARROW) {
                    SetCursor(c);
                }
            }
        }
        S_OK
    }

    fn GiveFeedback(&self, dweffect: DROPEFFECT) -> HRESULT {
        if dweffect.0 == 0 {
            if let Some(pt) = unsafe { self.cursor_pos_if_inside() } {
                unsafe {
                    self.sync_preview_to_cursor(Some(pt));
                    if let Ok(c) = LoadCursorW(None, IDC_ARROW) {
                        SetCursor(c);
                    }
                }
                return S_OK;
            }
        }
        unsafe { self.sync_preview_to_cursor(None) };
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

struct PidlListGuard(Vec<*const ITEMIDLIST>);

impl Drop for PidlListGuard {
    fn drop(&mut self) {
        unsafe {
            for pidl in self.0.drain(..) {
                if !pidl.is_null() {
                    ILFree(Some(pidl));
                }
            }
        }
    }
}

#[inline]
fn fill_rect_bgra(buf: &mut [u32], stride: i32, x: i32, y: i32, w: i32, h: i32, color: u32) {
    let max_h = (buf.len() as i32) / stride;
    let x0 = x.max(0);
    let y0 = y.max(0);
    let x1 = (x + w).min(stride);
    let y1 = (y + h).min(max_h);
    for py in y0..y1 {
        let row = (py * stride) as usize;
        for px in x0..x1 {
            buf[row + px as usize] = color;
        }
    }
}

#[inline]
fn stroke_rect_bgra(buf: &mut [u32], stride: i32, x: i32, y: i32, w: i32, h: i32, color: u32) {
    fill_rect_bgra(buf, stride, x, y, w, 1, color);
    fill_rect_bgra(buf, stride, x, y + h - 1, w, 1, color);
    fill_rect_bgra(buf, stride, x, y, 1, h, color);
    fill_rect_bgra(buf, stride, x + w - 1, y, 1, h, color);
}

#[inline]
fn force_opaque_rect(buf: &mut [u32], stride: i32, x: i32, y: i32, w: i32, h: i32) {
    let max_h = (buf.len() as i32) / stride;
    let x0 = x.max(0);
    let y0 = y.max(0);
    let x1 = (x + w).min(stride);
    let y1 = (y + h).min(max_h);
    for py in y0..y1 {
        let row = (py * stride) as usize;
        for px in x0..x1 {
            buf[row + px as usize] |= 0xFF00_0000;
        }
    }
}

/// Builds an Explorer-style 116x116 premultiplied-alpha DIB containing up to 3 cascaded
/// item thumbnails plus a centered blue square count badge when `count > 1`.
unsafe fn build_stacked_drag_bitmap(array: &IShellItemArray, count: u32) -> Option<(HBITMAP, SIZE)> {
    const CANVAS: i32 = 116;
    const CARD_SZ: i32 = 84;
    const THUMB_PAD: i32 = 4;
    const THUMB_SZ: i32 = CARD_SZ - THUMB_PAD * 2;

    let screen_dc = GetDC(None);
    if screen_dc.0.is_null() {
        return None;
    }
    let mem_dc = CreateCompatibleDC(screen_dc);
    let _ = ReleaseDC(None, screen_dc);
    if mem_dc.0.is_null() {
        return None;
    }

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: CANVAS,
            biHeight: -CANVAS, // top-down DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut bits_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
    let Ok(hbmp) = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0) else {
        let _ = DeleteDC(mem_dc);
        return None;
    };
    if bits_ptr.is_null() {
        let _ = DeleteObject(HGDIOBJ(hbmp.0));
        let _ = DeleteDC(mem_dc);
        return None;
    }

    let pixels = std::slice::from_raw_parts_mut(bits_ptr as *mut u32, (CANVAS * CANVAS) as usize);
    pixels.fill(0);

    let old_bmp = SelectObject(mem_dc, HGDIOBJ(hbmp.0));
    let stack_n = count.clamp(1, 3);
    let offsets: &[(i32, i32)] = match stack_n {
        1 => &[(16, 16)],
        2 => &[(8, 8), (22, 22)],
        _ => &[(4, 4), (15, 15), (26, 26)],
    };

    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };

    let src_dc = CreateCompatibleDC(mem_dc);
    // Draw back-to-front so item 0 sits on top of the stack.
    for (layer, &(ox, oy)) in offsets.iter().enumerate() {
        let item_idx = (stack_n as usize - 1) - layer;
        // Clean premultiplied white card backdrop + subtle border matching Explorer stack
        fill_rect_bgra(pixels, CANVAS, ox, oy, CARD_SZ, CARD_SZ, 0xF5FF_FFFF);
        stroke_rect_bgra(pixels, CANVAS, ox, oy, CARD_SZ, CARD_SZ, 0xD0C8_C8C8);

        if let Ok(item) = array.GetItemAt(item_idx as u32) {
            if let Ok(factory) = item.cast::<IShellItemImageFactory>() {
                if let Ok(thumb) = factory.GetImage(SIZE { cx: THUMB_SZ, cy: THUMB_SZ }, SIIGBF_RESIZETOFIT) {
                    let mut bm = BITMAP::default();
                    let got = GetObjectW(
                        HGDIOBJ(thumb.0),
                        std::mem::size_of::<BITMAP>() as i32,
                        Some(&mut bm as *mut _ as *mut _),
                    );
                    let (tw, th) = if got > 0 && bm.bmWidth > 0 && bm.bmHeight > 0 {
                        (bm.bmWidth, bm.bmHeight)
                    } else {
                        (THUMB_SZ, THUMB_SZ)
                    };
                    let dx = ox + (CARD_SZ - tw) / 2;
                    let dy = oy + (CARD_SZ - th) / 2;
                    if !src_dc.0.is_null() {
                        let prev = SelectObject(src_dc, HGDIOBJ(thumb.0));
                        let _ = AlphaBlend(mem_dc, dx, dy, tw, th, src_dc, 0, 0, tw, th, blend);
                        SelectObject(src_dc, prev);
                    }
                    let _ = DeleteObject(HGDIOBJ(thumb.0));
                }
            }
        }
    }
    if !src_dc.0.is_null() {
        let _ = DeleteDC(src_dc);
    }

    // Centered Explorer-style blue square count badge with crisp white border when dragging > 1 item.
    if count > 1 {
        let label = count.to_string();
        let badge_w = match label.len() {
            1 => 34,
            2 => 40,
            _ => 48,
        };
        let badge_h = 34;
        let bx = (CANVAS - badge_w) / 2;
        let by = (CANVAS - badge_h) / 2;
        // White outer frame + Windows accent blue inner square (#0078D4)
        fill_rect_bgra(pixels, CANVAS, bx, by, badge_w, badge_h, 0xFFFF_FFFF);
        fill_rect_bgra(
            pixels,
            CANVAS,
            bx + 2,
            by + 2,
            badge_w - 4,
            badge_h - 4,
            0xFF00_78D4,
        );

        let font = CreateFontW(
            -19,
            0,
            0,
            0,
            FW_BOLD.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            0,
            0,
            CLEARTYPE_QUALITY.0 as u32,
            0,
            w!("Segoe UI"),
        );
        let old_font = if !font.0.is_null() {
            SelectObject(mem_dc, HGDIOBJ(font.0))
        } else {
            HGDIOBJ::default()
        };
        SetBkMode(mem_dc, TRANSPARENT);
        SetTextColor(mem_dc, COLORREF(0x00FF_FFFF));
        let mut wide: Vec<u16> = label.encode_utf16().collect();
        let mut tr = RECT {
            left: bx + 2,
            top: by + 1,
            right: bx + badge_w - 2,
            bottom: by + badge_h - 1,
        };
        let _ = DrawTextW(
            mem_dc,
            &mut wide,
            &mut tr,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        if !font.0.is_null() {
            SelectObject(mem_dc, old_font);
            let _ = DeleteObject(HGDIOBJ(font.0));
        }
        // GDI DrawTextW zeroes alpha on touched pixels; restore full opacity across the badge.
        force_opaque_rect(pixels, CANVAS, bx, by, badge_w, badge_h);
    }

    SelectObject(mem_dc, old_bmp);
    let _ = DeleteDC(mem_dc);
    Some((hbmp, SIZE { cx: CANVAS, cy: CANVAS }))
}

/// Attaches the stacked Explorer-style translucent drag image and Shell drop description tooltip.
unsafe fn attach_native_drag_image(array: &IShellItemArray, count: u32, data_obj: &IDataObject) {
    let Ok(helper) =
        CoCreateInstance::<_, IDragSourceHelper>(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER)
    else {
        return;
    };
    if let Ok(helper2) = helper.cast::<IDragSourceHelper2>() {
        let _ = helper2.SetFlags(DSH_ALLOWDROPDESCRIPTIONTEXT.0 as u32);
    }
    let Some((hbmp, sz)) = build_stacked_drag_bitmap(array, count) else {
        return;
    };
    let sdi = SHDRAGIMAGE {
        sizeDragImage: sz,
        ptOffset: POINT {
            x: sz.cx / 2,
            y: sz.cy / 2,
        },
        hbmpDragImage: hbmp,
        // `CLR_NONE` (0xFFFFFFFF) preserves the premultiplied per-pixel alpha channel.
        crColorKey: COLORREF(0xFFFF_FFFF),
    };
    if helper.InitializeFromBitmap(&sdi, data_obj).is_err() {
        // Ownership transfers to `IDragSourceHelper` only on success.
        let _ = DeleteObject(HGDIOBJ(hbmp.0));
    }
}

/// Starts a native Win32 outbound OLE Drag & Drop session (`CF_HDROP` + `CFSTR_SHELLIDLIST`)
/// with a stacked thumbnail preview, item count badge, and neutral arrow cursor over JustFind.
/// Caller MUST ensure OLE is initialized (`OleInitialize(None)`) and NO `RefCell` borrow on
/// `RUNTIME` is held while this modal loop runs.
pub fn start_file_drag(
    paths: &[String],
    main_hwnd: HWND,
    floating_hwnd: HWND,
    preview: Option<DragPreviewWindow>,
) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    // Keep preview hidden while outside JustFind so Windows Shell's native drag image takes over;
    // `GiveFeedback` re-shows it seamlessly if the user drags back over JustFind.
    if let Some(p) = &preview {
        p.set_visible(false);
    }
    let (preview_hwnd, preview_w, preview_h) = preview
        .as_ref()
        .map(|p| (p.hwnd.0 as usize, p.size.cx, p.size.cy))
        .unwrap_or((0, 0, 0));
    let mut pidls = PidlListGuard(Vec::with_capacity(paths.len()));
    unsafe {
        for path in paths {
            let wide: Vec<u16> = OsStr::new(path)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            let pidl = ILCreateFromPathW(PCWSTR(wide.as_ptr()));
            if !pidl.is_null() {
                pidls.0.push(pidl as *const ITEMIDLIST);
            }
        }
        if pidls.0.is_empty() {
            return Err("No valid files to drag".to_string());
        }
        let count = pidls.0.len() as u32;
        let array: IShellItemArray = SHCreateShellItemArrayFromIDLists(&pidls.0)
            .map_err(|e| format!("SHCreateShellItemArrayFromIDLists: {e}"))?;
        let data_obj: IDataObject = array
            .BindToHandler(None, &BHID_DataObject)
            .map_err(|e| format!("BindToHandler(BHID_DataObject): {e}"))?;
        attach_native_drag_image(&array, count, &data_obj);
        let drop_source: IDropSource = SimpleDropSource {
            main_hwnd: main_hwnd.0 as usize,
            floating_hwnd: floating_hwnd.0 as usize,
            preview_hwnd,
            preview_w,
            preview_h,
        }
        .into();
        let mut effect = DROPEFFECT(0);
        let _hr = DoDragDrop(
            &data_obj,
            &drop_source,
            DROPEFFECT_COPY | DROPEFFECT_LINK,
            &mut effect,
        );
    }
    drop(preview);
    Ok(())
}
