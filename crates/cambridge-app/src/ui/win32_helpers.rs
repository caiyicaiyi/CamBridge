//! Pure Win32 UI helpers: DPI scaling, ComCtl32 v6 activation context, ClearType fonts,
//! light Windows 11 theme brushes, RGBA->BGRA/HICON conversion, and clipboard helpers.

use std::{
    ffi::c_void,
    fs,
    mem::size_of,
    ptr::{null, null_mut},
};

use cambridge_core::{LogEntry, LogLevel};
use windows_sys::Win32::{
    Foundation::{COLORREF, GlobalFree, HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM, RECT, WPARAM},
    Graphics::{
        Dwm::{
            DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
            DwmSetWindowAttribute,
        },
        Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS,
            CreateBitmap, CreateCompatibleDC, CreateDIBSection, CreateFontW, CreatePen,
            CreateSolidBrush, DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DeleteDC,
            DeleteObject, FF_SWISS, FW_NORMAL, FW_SEMIBOLD, GDI_ERROR, HBRUSH, HFONT, HPEN,
            OUT_DEFAULT_PRECIS, PS_SOLID, RGBQUAD, RoundRect, SelectObject,
        },
    },
    System::{
        ApplicationInstallationAndServicing::{
            ACTCTXW, ActivateActCtx, CreateActCtxW, DeactivateActCtx, ReleaseActCtx,
        },
        DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
        Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
    },
    UI::{
        Controls::{
            ICC_BAR_CLASSES, ICC_STANDARD_CLASSES, ICC_TAB_CLASSES, INITCOMMONCONTROLSEX,
            InitCommonControlsEx,
        },
        HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext},
        WindowsAndMessaging::{
            BM_GETCHECK, BM_SETCHECK, CB_ADDSTRING, CB_GETCURSEL, CB_RESETCONTENT, CB_SETCURSEL,
            CreateIconIndirect, DestroyIcon, GetWindowTextLengthW, GetWindowTextW, HICON, ICONINFO,
            SW_HIDE, SW_SHOW, SendMessageW, SetWindowTextW, ShowWindow, WM_SETFONT,
        },
    },
};

/// Standard `CF_UNICODETEXT` clipboard format ID.
const CF_UNICODETEXT: u32 = 13;
const BST_UNCHECKED: usize = 0;
const BST_CHECKED: usize = 1;

pub const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

pub const COLOR_CANVAS_BG: COLORREF = rgb(243, 243, 243);
pub const COLOR_CARD_BG: COLORREF = rgb(255, 255, 255);
pub const COLOR_CARD_BORDER: COLORREF = rgb(224, 224, 224);
pub const COLOR_PREVIEW_DARK: COLORREF = rgb(24, 26, 30);
pub const COLOR_PREVIEW_OFF: COLORREF = rgb(246, 247, 249);
pub const COLOR_TEXT_PRIMARY: COLORREF = rgb(24, 24, 27);
pub const COLOR_TEXT_MUTED: COLORREF = rgb(96, 102, 112);
pub const COLOR_ACCENT: COLORREF = rgb(0, 103, 192);
pub const COLOR_SUCCESS: COLORREF = rgb(16, 124, 16);
pub const COLOR_WARNING: COLORREF = rgb(157, 93, 0);
pub const COLOR_DANGER: COLORREF = rgb(196, 43, 28);

const COMCTL_MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <dependency>
    <dependentAssembly>
      <assemblyIdentity
        type="win32"
        name="Microsoft.Windows.Common-Controls"
        version="6.0.0.0"
        processorArchitecture="*"
        publicKeyToken="6595b64144ccf1df"
        language="*"/>
    </dependentAssembly>
  </dependency>
</assembly>
"#;

pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Scale a 96-DPI logical pixel dimension to the target DPI with symmetric rounding.
pub fn scale(px: i32, dpi: u32) -> i32 {
    let dpi = dpi.max(48) as i64;
    let v = px as i64 * dpi;
    if v >= 0 {
        ((v + 48) / 96) as i32
    } else {
        ((v - 48) / 96) as i32
    }
}

/// Enable Per-Monitor DPI Awareness v2 before creating any windows.
pub fn init_dpi_awareness() {
    // SAFETY: Process-wide DPI setting called once before creating windows.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

/// Enable Windows 11 light theme and rounded window corners on the top-level frame.
pub fn apply_window_dwm_style(hwnd: HWND) {
    let dark: i32 = 0;
    let corner: u32 = DWMWCP_ROUND as u32;
    // SAFETY: Valid hwnd and pointers to stack scalars matching attribute sizes.
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            (&dark as *const i32).cast(),
            size_of::<i32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            (&corner as *const u32).cast(),
            size_of::<u32>() as u32,
        );
    }
}

/// Converts packed RGBA pixels into packed BGRA pixels (reusing `out`).
pub fn rgba_to_bgra(rgba: &[u8], out: &mut Vec<u8>) {
    let len = rgba.len() & !3;
    out.resize(len, 0);
    for (src, dst) in rgba[..len]
        .as_chunks::<4>()
        .0
        .iter()
        .zip(out.as_chunks_mut::<4>().0.iter_mut())
    {
        dst[0] = src[2];
        dst[1] = src[1];
        dst[2] = src[0];
        dst[3] = src[3];
    }
}

/// Converts packed RGBA pixels into opaque top-down BGRX pixels for `StretchDIBits`.
pub fn rgba_to_bgrx(rgba: &[u8], out: &mut Vec<u8>) {
    let len = rgba.len() & !3;
    out.resize(len, 0);
    for (src, dst) in rgba[..len]
        .as_chunks::<4>()
        .0
        .iter()
        .zip(out.as_chunks_mut::<4>().0.iter_mut())
    {
        dst[0] = src[2];
        dst[1] = src[1];
        dst[2] = src[0];
        dst[3] = 255;
    }
}

/// RAII guard for ComCtl32 v6 activation context + common control initialization.
pub struct ActivationContext {
    handle: HANDLE,
    cookie: usize,
    active: bool,
}

impl ActivationContext {
    pub fn activate() -> Self {
        let mut ctx = Self {
            handle: INVALID_HANDLE_VALUE,
            cookie: 0,
            active: false,
        };
        let manifest_path =
            std::env::temp_dir().join(format!("cambridge-comctl-{}.manifest", std::process::id()));
        if fs::write(&manifest_path, COMCTL_MANIFEST).is_ok() {
            let source = wide(&manifest_path.to_string_lossy());
            let actctx = ACTCTXW {
                cbSize: size_of::<ACTCTXW>() as u32,
                dwFlags: 0,
                lpSource: source.as_ptr(),
                wProcessorArchitecture: 0,
                wLangId: 0,
                lpAssemblyDirectory: null(),
                lpResourceName: null(),
                lpApplicationName: null(),
                hModule: null_mut(),
            };
            // SAFETY: `actctx` has valid `cbSize` and NUL-terminated `lpSource`.
            let handle = unsafe { CreateActCtxW(&actctx) };
            let _ = fs::remove_file(&manifest_path);
            if handle != INVALID_HANDLE_VALUE && !handle.is_null() {
                let mut cookie = 0usize;
                // SAFETY: `handle` is a valid activation context handle.
                if unsafe { ActivateActCtx(handle, &mut cookie) } != 0 {
                    ctx.handle = handle;
                    ctx.cookie = cookie;
                    ctx.active = true;
                } else {
                    // SAFETY: Release unused activation context handle.
                    unsafe {
                        ReleaseActCtx(handle);
                    }
                }
            }
        }
        let icc = INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_TAB_CLASSES | ICC_STANDARD_CLASSES | ICC_BAR_CLASSES,
        };
        // SAFETY: Valid struct initialized with exact size.
        unsafe {
            let _ = InitCommonControlsEx(&icc);
        }
        ctx
    }
}

impl Drop for ActivationContext {
    fn drop(&mut self) {
        if self.active {
            // SAFETY: Matches the successful ActivateActCtx call on this thread.
            unsafe {
                DeactivateActCtx(0, self.cookie);
            }
        }
        if self.handle != INVALID_HANDLE_VALUE && !self.handle.is_null() {
            // SAFETY: Owned activation context handle.
            unsafe {
                ReleaseActCtx(self.handle);
            }
        }
    }
}

fn create_font(family: &str, px: i32, weight: i32, dpi: u32) -> HFONT {
    let face = wide(family);
    // SAFETY: Standard GDI font creation with NUL-terminated family name.
    unsafe {
        CreateFontW(
            -scale(px, dpi),
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            (DEFAULT_PITCH | FF_SWISS) as u32,
            face.as_ptr(),
        )
    }
}

pub struct FontSet {
    pub regular: HFONT,
    pub bold: HFONT,
    pub small: HFONT,
    pub title: HFONT,
    pub mono: HFONT,
}

impl FontSet {
    pub fn for_dpi(dpi: u32) -> Self {
        Self {
            regular: create_font("Microsoft YaHei UI", 14, FW_NORMAL as i32, dpi),
            bold: create_font("Microsoft YaHei UI", 14, FW_SEMIBOLD as i32, dpi),
            small: create_font("Microsoft YaHei UI", 12, FW_NORMAL as i32, dpi),
            title: create_font("Microsoft YaHei UI", 16, FW_SEMIBOLD as i32, dpi),
            mono: create_font("Consolas", 12, FW_NORMAL as i32, dpi),
        }
    }
}

impl Drop for FontSet {
    fn drop(&mut self) {
        for font in [self.regular, self.bold, self.small, self.title, self.mono] {
            if !font.is_null() {
                // SAFETY: Each font handle is uniquely owned by this FontSet.
                unsafe {
                    DeleteObject(font.cast());
                }
            }
        }
    }
}

pub struct Theme {
    pub canvas_bg: HBRUSH,
    pub card_bg: HBRUSH,
    pub border_pen: HPEN,
    pub preview_dark: HBRUSH,
    pub preview_off: HBRUSH,
}

impl Theme {
    pub fn new() -> Self {
        // SAFETY: Solid brush / pen creation with plain COLORREF values.
        unsafe {
            Self {
                canvas_bg: CreateSolidBrush(COLOR_CANVAS_BG),
                card_bg: CreateSolidBrush(COLOR_CARD_BG),
                border_pen: CreatePen(PS_SOLID, 1, COLOR_CARD_BORDER),
                preview_dark: CreateSolidBrush(COLOR_PREVIEW_DARK),
                preview_off: CreateSolidBrush(COLOR_PREVIEW_OFF),
            }
        }
    }
}

impl Drop for Theme {
    fn drop(&mut self) {
        for obj in [
            self.canvas_bg.cast::<c_void>(),
            self.card_bg.cast::<c_void>(),
            self.border_pen.cast::<c_void>(),
            self.preview_dark.cast::<c_void>(),
            self.preview_off.cast::<c_void>(),
        ] {
            if !obj.is_null() {
                // SAFETY: Each GDI handle is uniquely owned by Theme.
                unsafe {
                    DeleteObject(obj);
                }
            }
        }
    }
}

pub fn draw_card(
    hdc: windows_sys::Win32::Graphics::Gdi::HDC,
    rect: &RECT,
    theme: &Theme,
    dpi: u32,
) {
    let radius = scale(8, dpi).max(4);
    // SAFETY: Valid HDC, brush, and pen; restore previous objects before returning.
    unsafe {
        let old_brush = SelectObject(hdc, theme.card_bg.cast());
        let old_pen = SelectObject(hdc, theme.border_pen.cast());
        RoundRect(
            hdc,
            rect.left,
            rect.top,
            rect.right,
            rect.bottom,
            radius,
            radius,
        );
        if !old_brush.is_null() && old_brush != GDI_ERROR as *mut c_void {
            SelectObject(hdc, old_brush);
        }
        if !old_pen.is_null() && old_pen != GDI_ERROR as *mut c_void {
            SelectObject(hdc, old_pen);
        }
    }
}

pub struct OwnedIcon(pub HICON);

impl Drop for OwnedIcon {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: Uniquely owned icon handle returned by CreateIconIndirect.
            unsafe {
                DestroyIcon(self.0);
            }
        }
    }
}

/// Build a 32-bit alpha-blended Win32 `HICON` from packed RGBA pixels.
pub fn create_hicon_from_rgba(rgba: &[u8], width: u32, height: u32) -> Option<OwnedIcon> {
    if width == 0 || height == 0 || rgba.len() != (width as usize) * (height as usize) * 4 {
        return None;
    }
    let mut bgra = Vec::new();
    rgba_to_bgra(rgba, &mut bgra);

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32), // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        },
        bmiColors: [RGBQUAD {
            rgbBlue: 0,
            rgbGreen: 0,
            rgbRed: 0,
            rgbReserved: 0,
        }],
    };

    // SAFETY: Creates temporary DIB + mask bitmaps, copies pixels, creates HICON, cleans up temps.
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return None;
        }
        let mut bits: *mut c_void = null_mut();
        let color = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        DeleteDC(dc);
        if color.is_null() || bits.is_null() {
            if !color.is_null() {
                DeleteObject(color.cast());
            }
            return None;
        }
        std::ptr::copy_nonoverlapping(bgra.as_ptr(), bits.cast::<u8>(), bgra.len());
        let stride = width.div_ceil(16) * 2;
        let mask_bytes = vec![0u8; (stride * height) as usize];
        let mask = CreateBitmap(
            width as i32,
            height as i32,
            1,
            1,
            mask_bytes.as_ptr().cast(),
        );
        if mask.is_null() {
            DeleteObject(color.cast());
            return None;
        }
        let info = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        };
        let icon = CreateIconIndirect(&info);
        DeleteObject(mask.cast());
        DeleteObject(color.cast());
        (!icon.is_null()).then_some(OwnedIcon(icon))
    }
}

pub fn set_window_text(hwnd: HWND, text: &str) {
    if hwnd.is_null() {
        return;
    }
    let w = wide(text);
    // SAFETY: `w` is NUL-terminated.
    unsafe {
        SetWindowTextW(hwnd, w.as_ptr());
    }
}

pub fn get_window_text(hwnd: HWND) -> String {
    if hwnd.is_null() {
        return String::new();
    }
    // SAFETY: Valid hwnd queried for text length and copied into an appropriately sized buffer.
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; len as usize + 1];
        let copied = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        if copied <= 0 {
            return String::new();
        }
        String::from_utf16_lossy(&buf[..copied as usize])
    }
}

pub fn set_window_font(hwnd: HWND, font: HFONT) {
    if hwnd.is_null() || font.is_null() {
        return;
    }
    // SAFETY: Standard WM_SETFONT message with redraw=1.
    unsafe {
        SendMessageW(hwnd, WM_SETFONT, font as WPARAM, 1 as LPARAM);
    }
}

pub fn set_checkbox(hwnd: HWND, checked: bool) {
    if hwnd.is_null() {
        return;
    }
    let state = if checked { BST_CHECKED } else { BST_UNCHECKED };
    // SAFETY: Standard checkbox BM_SETCHECK message.
    unsafe {
        SendMessageW(hwnd, BM_SETCHECK, state as WPARAM, 0);
    }
}

pub fn is_checkbox_checked(hwnd: HWND) -> bool {
    if hwnd.is_null() {
        return false;
    }
    // SAFETY: Standard checkbox BM_GETCHECK message.
    unsafe { SendMessageW(hwnd, BM_GETCHECK, 0, 0) as usize == BST_CHECKED }
}

pub fn combo_reset(hwnd: HWND) {
    if hwnd.is_null() {
        return;
    }
    // SAFETY: Standard combobox reset message.
    unsafe {
        SendMessageW(hwnd, CB_RESETCONTENT, 0, 0);
    }
}

pub fn combo_add(hwnd: HWND, text: &str) {
    if hwnd.is_null() {
        return;
    }
    let w = wide(text);
    // SAFETY: `w` is NUL-terminated and valid for the duration of SendMessageW.
    unsafe {
        SendMessageW(hwnd, CB_ADDSTRING, 0, w.as_ptr() as LPARAM);
    }
}

pub fn combo_selected_index(hwnd: HWND) -> Option<usize> {
    if hwnd.is_null() {
        return None;
    }
    // SAFETY: Standard combobox selection query.
    let idx = unsafe { SendMessageW(hwnd, CB_GETCURSEL, 0, 0) };
    (idx >= 0).then_some(idx as usize)
}

pub fn combo_set_selected_index(hwnd: HWND, index: usize) {
    if hwnd.is_null() {
        return;
    }
    // SAFETY: Standard combobox selection set.
    unsafe {
        SendMessageW(hwnd, CB_SETCURSEL, index as WPARAM, 0);
    }
}

pub fn set_visible(hwnd: HWND, visible: bool) {
    if hwnd.is_null() {
        return;
    }
    // SAFETY: Standard show/hide call.
    unsafe {
        ShowWindow(hwnd, if visible { SW_SHOW } else { SW_HIDE });
    }
}

pub fn set_clipboard_text(owner: HWND, text: &str) -> Result<(), String> {
    // Normalize bare `\n` to `\r\n` for Windows clipboard friendliness.
    let mut normalized = String::with_capacity(text.len() + 32);
    let mut prev = '\0';
    for ch in text.chars() {
        if ch == '\n' && prev != '\r' {
            normalized.push('\r');
        }
        normalized.push(ch);
        prev = ch;
    }
    let w = wide(&normalized);
    let bytes = w.len() * size_of::<u16>();
    // SAFETY: Standard Win32 clipboard ownership transfer using GMEM_MOVEABLE global memory.
    unsafe {
        if OpenClipboard(owner) == 0 {
            return Err("无法打开剪贴板".into());
        }
        EmptyClipboard();
        let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes);
        if hmem.is_null() {
            CloseClipboard();
            return Err("剪贴板内存分配失败".into());
        }
        let ptr = GlobalLock(hmem);
        if ptr.is_null() {
            GlobalFree(hmem);
            CloseClipboard();
            return Err("剪贴板内存锁定失败".into());
        }
        std::ptr::copy_nonoverlapping(w.as_ptr(), ptr.cast::<u16>(), w.len());
        GlobalUnlock(hmem);
        if SetClipboardData(CF_UNICODETEXT, hmem).is_null() {
            GlobalFree(hmem);
            CloseClipboard();
            return Err("写入剪贴板失败".into());
        }
        CloseClipboard();
    }
    Ok(())
}

pub fn format_log_entry(entry: &LogEntry) -> String {
    let level = match entry.level {
        LogLevel::Info => "信息",
        LogLevel::Warn => "警告",
        LogLevel::Error => "错误",
    };
    let secs = (entry.timestamp_ms / 1000) % 86_400;
    let ms = entry.timestamp_ms % 1000;
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    format!("[{h:02}:{m:02}:{s:02}.{ms:03}] [{level}] {}", entry.message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_handles_common_dpis_and_rounding() {
        assert_eq!(scale(100, 96), 100);
        assert_eq!(scale(100, 120), 125);
        assert_eq!(scale(100, 144), 150);
        assert_eq!(scale(100, 192), 200);
        assert_eq!(scale(14, 120), 18);
        assert_eq!(scale(-14, 120), -18);
        assert_eq!(scale(0, 192), 0);
    }

    #[test]
    fn rgba_conversions_swap_red_and_blue() {
        let rgba = [10u8, 20, 30, 128, 200, 150, 100, 0];
        let mut bgra = Vec::new();
        rgba_to_bgra(&rgba, &mut bgra);
        assert_eq!(bgra, [30, 20, 10, 128, 100, 150, 200, 0]);

        let mut bgrx = Vec::new();
        rgba_to_bgrx(&rgba, &mut bgrx);
        assert_eq!(bgrx, [30, 20, 10, 255, 100, 150, 200, 255]);
    }

    #[test]
    fn create_hicon_builds_valid_icon_from_app_rgba() {
        let (rgba, w, h) = crate::icon::rgba();
        let icon = create_hicon_from_rgba(&rgba, w, h);
        assert!(icon.is_some());
        assert!(create_hicon_from_rgba(&[], 0, 0).is_none());
        assert!(create_hicon_from_rgba(&[0; 4], 2, 2).is_none());
    }

    #[test]
    fn log_entry_formatting_uses_chinese_level_tags() {
        let entry = LogEntry {
            timestamp_ms: (3600 + 2 * 60 + 3) * 1000 + 45,
            level: LogLevel::Warn,
            message: "测试警告".into(),
        };
        assert_eq!(format_log_entry(&entry), "[01:02:03.045] [警告] 测试警告");
    }
}
