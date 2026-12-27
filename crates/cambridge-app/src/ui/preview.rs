//! Pure GDI `StretchDIBits` preview widget with zero GPU driver dependencies.

use std::{
    mem::size_of,
    ptr::{null, null_mut},
    sync::Once,
};

use cambridge_core::RgbaFrame;
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, COLORONCOLOR, CreatePen,
        CreateSolidBrush, DIB_RGB_COLORS, DT_CALCRECT, DT_CENTER, DT_WORDBREAK, DeleteObject,
        DrawTextW, EndPaint, FillRect, HBRUSH, HFONT, HPEN, InvalidateRect, PAINTSTRUCT, PS_SOLID,
        RGBQUAD, Rectangle, SelectObject, SetBkMode, SetStretchBltMode, SetTextColor,
        StretchDIBits, TRANSPARENT,
    },
    System::LibraryLoader::GetModuleHandleW,
    UI::WindowsAndMessaging::{
        CREATESTRUCTW, CreateWindowExW, DefWindowProcW, GWLP_USERDATA, GetClientRect,
        GetWindowLongPtrW, RegisterClassW, SetWindowLongPtrW, WM_ERASEBKGND, WM_NCCREATE,
        WM_NCDESTROY, WM_PAINT, WNDCLASSW, WS_CHILD, WS_VISIBLE,
    },
};

use super::win32_helpers::{
    COLOR_CARD_BORDER, COLOR_PREVIEW_DARK, COLOR_PREVIEW_OFF, COLOR_TEXT_MUTED, rgb, rgba_to_bgrx,
    scale, wide,
};

const PREVIEW_CLASS: &str = "CamBridgePreviewClass";
static REGISTER: Once = Once::new();

pub fn ensure_registered() {
    REGISTER.call_once(|| {
        let name = wide(PREVIEW_CLASS);
        // SAFETY: Registers a simple child window class for the lifetime of the process.
        unsafe {
            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(preview_wndproc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: GetModuleHandleW(null()),
                hIcon: null_mut(),
                hCursor: null_mut(),
                hbrBackground: null_mut(),
                lpszMenuName: null(),
                lpszClassName: name.as_ptr(),
            };
            RegisterClassW(&wc);
        }
    });
}

/// Compute aspect-ratio-preserving destination rectangle centered inside `(dst_w, dst_h)`.
pub fn fit_rect(src_w: u32, src_h: u32, dst_w: i32, dst_h: i32) -> (i32, i32, i32, i32) {
    if src_w == 0 || src_h == 0 || dst_w <= 0 || dst_h <= 0 {
        return (0, 0, dst_w.max(0), dst_h.max(0));
    }
    let lhs = dst_w as i64 * src_h as i64;
    let rhs = dst_h as i64 * src_w as i64;
    let (w, h) = if lhs > rhs {
        let h = dst_h;
        let w = ((rhs + src_h as i64 / 2) / src_h as i64).clamp(1, dst_w as i64) as i32;
        (w, h)
    } else {
        let w = dst_w;
        let h = ((lhs + src_w as i64 / 2) / src_w as i64).clamp(1, dst_h as i64) as i32;
        (w, h)
    };
    let x = (dst_w - w) / 2;
    let y = (dst_h - h) / 2;
    (x, y, w, h)
}

struct PreviewData {
    enabled: bool,
    has_frame: bool,
    width: u32,
    height: u32,
    bgrx: Vec<u8>,
    font: HFONT,
    dpi: u32,
    dark_brush: HBRUSH,
    off_brush: HBRUSH,
    border_pen: HPEN,
}

impl PreviewData {
    fn new(font: HFONT, dpi: u32) -> Self {
        // SAFETY: Standard GDI brush and pen creation.
        unsafe {
            Self {
                enabled: false,
                has_frame: false,
                width: 0,
                height: 0,
                bgrx: Vec::new(),
                font,
                dpi,
                dark_brush: CreateSolidBrush(COLOR_PREVIEW_DARK),
                off_brush: CreateSolidBrush(COLOR_PREVIEW_OFF),
                border_pen: CreatePen(PS_SOLID, 1, COLOR_CARD_BORDER),
            }
        }
    }
}

impl Drop for PreviewData {
    fn drop(&mut self) {
        // SAFETY: Uniquely owned GDI objects.
        unsafe {
            if !self.dark_brush.is_null() {
                DeleteObject(self.dark_brush.cast());
            }
            if !self.off_brush.is_null() {
                DeleteObject(self.off_brush.cast());
            }
            if !self.border_pen.is_null() {
                DeleteObject(self.border_pen.cast());
            }
        }
    }
}

pub struct PreviewWidget {
    pub hwnd: HWND,
}

impl PreviewWidget {
    pub fn create(parent: HWND, id: u16, font: HFONT, dpi: u32) -> Self {
        ensure_registered();
        let data = Box::into_raw(Box::new(PreviewData::new(font, dpi)));
        let class = wide(PREVIEW_CLASS);
        // SAFETY: Valid parent handle; `data` ownership transfers to WM_NCCREATE/WM_NCDESTROY.
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                null(),
                WS_CHILD | WS_VISIBLE,
                0,
                0,
                10,
                10,
                parent,
                id as usize as _,
                GetModuleHandleW(null()),
                data.cast(),
            )
        };
        if hwnd.is_null() {
            // SAFETY: Reclaim if window creation failed before WM_NCCREATE.
            unsafe {
                drop(Box::from_raw(data));
            }
        }
        Self { hwnd }
    }

    fn data_mut(&mut self) -> Option<&mut PreviewData> {
        if self.hwnd.is_null() {
            return None;
        }
        // SAFETY: Stored by WM_NCCREATE for the lifetime of this child window.
        let ptr = unsafe { GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *mut PreviewData };
        (!ptr.is_null()).then(|| unsafe { &mut *ptr })
    }

    pub fn set_font(&mut self, font: HFONT, dpi: u32) {
        if let Some(d) = self.data_mut() {
            d.font = font;
            d.dpi = dpi;
        }
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        if let Some(d) = self.data_mut()
            && d.enabled != enabled
        {
            d.enabled = enabled;
            if !enabled {
                d.has_frame = false;
                d.bgrx.clear();
                d.bgrx.shrink_to_fit();
            }
            // SAFETY: Request repaint without erasing background (WM_PAINT covers whole area).
            unsafe {
                InvalidateRect(self.hwnd, null(), 0);
            }
        }
    }

    pub fn update_frame(&mut self, frame: &RgbaFrame) {
        let Some(d) = self.data_mut() else {
            return;
        };
        if !d.enabled || frame.width == 0 || frame.height == 0 {
            return;
        }
        let expected = (frame.width as usize)
            .saturating_mul(frame.height as usize)
            .saturating_mul(4);
        if frame.data.len() != expected {
            return;
        }
        rgba_to_bgrx(&frame.data, &mut d.bgrx);
        d.width = frame.width;
        d.height = frame.height;
        d.has_frame = true;
        // SAFETY: Schedule repaint of the preview canvas only.
        unsafe {
            InvalidateRect(self.hwnd, null(), 0);
        }
    }
}

unsafe extern "system" fn preview_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_NCCREATE => {
            // SAFETY: `lparam` points to CREATESTRUCTW during WM_NCCREATE.
            let cs = unsafe { &*(lparam as *const CREATESTRUCTW) };
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            }
            1
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            // SAFETY: Standard BeginPaint/EndPaint pair.
            let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const PreviewData };
            if !ptr.is_null() {
                let d = unsafe { &*ptr };
                let mut rc = RECT {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                };
                unsafe {
                    GetClientRect(hwnd, &mut rc);
                }
                let dst_w = rc.right - rc.left;
                let dst_h = rc.bottom - rc.top;
                if d.enabled && d.has_frame && d.width > 0 && d.height > 0 && !d.bgrx.is_empty() {
                    unsafe {
                        FillRect(hdc, &rc, d.dark_brush);
                    }
                    let (dx, dy, dw, dh) = fit_rect(d.width, d.height, dst_w, dst_h);
                    let bmi = BITMAPINFO {
                        bmiHeader: BITMAPINFOHEADER {
                            biSize: size_of::<BITMAPINFOHEADER>() as u32,
                            biWidth: d.width as i32,
                            biHeight: -(d.height as i32), // top-down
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
                    // SAFETY: `d.bgrx` holds exact `width * height * 4` bytes.
                    unsafe {
                        SetStretchBltMode(hdc, COLORONCOLOR);
                        StretchDIBits(
                            hdc,
                            dx,
                            dy,
                            dw,
                            dh,
                            0,
                            0,
                            d.width as i32,
                            d.height as i32,
                            d.bgrx.as_ptr().cast(),
                            &bmi,
                            DIB_RGB_COLORS,
                            0x00CC_0020, // SRCCOPY
                        );
                    }
                } else {
                    let (brush, text_color, text) = if d.enabled {
                        (
                            d.dark_brush,
                            rgb(185, 192, 204),
                            "等待视频帧…\n请先启动摄像头",
                        )
                    } else {
                        (
                            d.off_brush,
                            COLOR_TEXT_MUTED,
                            "预览已关闭\n（不影响 OBS 虚拟摄像头后台输出）",
                        )
                    };
                    unsafe {
                        let old_brush = SelectObject(hdc, brush.cast());
                        let old_pen = SelectObject(hdc, d.border_pen.cast());
                        if d.enabled {
                            FillRect(hdc, &rc, brush);
                        } else {
                            Rectangle(hdc, rc.left, rc.top, rc.right, rc.bottom);
                        }
                        SelectObject(hdc, old_brush);
                        SelectObject(hdc, old_pen);
                        SetBkMode(hdc, TRANSPARENT as i32);
                        SetTextColor(hdc, text_color);
                        let old_font = if !d.font.is_null() {
                            SelectObject(hdc, d.font.cast())
                        } else {
                            null_mut()
                        };
                        let pad = scale(16, d.dpi);
                        let mut text_rc = RECT {
                            left: rc.left + pad,
                            top: rc.top + pad,
                            right: rc.right - pad,
                            bottom: rc.bottom - pad,
                        };
                        let mut w = wide(text);
                        w.pop(); // DrawTextW with explicit length excludes trailing NUL.
                        let mut calc_rc = text_rc;
                        let height = DrawTextW(
                            hdc,
                            w.as_ptr(),
                            w.len() as i32,
                            &mut calc_rc,
                            DT_CENTER | DT_WORDBREAK | DT_CALCRECT,
                        );
                        let avail = text_rc.bottom - text_rc.top;
                        if height > 0 && height < avail {
                            text_rc.top += (avail - height) / 2;
                        }
                        DrawTextW(
                            hdc,
                            w.as_ptr(),
                            w.len() as i32,
                            &mut text_rc,
                            DT_CENTER | DT_WORDBREAK,
                        );
                        if !old_font.is_null() {
                            SelectObject(hdc, old_font);
                        }
                    }
                }
            }
            unsafe {
                EndPaint(hwnd, &ps);
            }
            0
        }
        WM_NCDESTROY => {
            // SAFETY: Drop owned PreviewData exactly once.
            unsafe {
                let ptr = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) as *mut PreviewData;
                if !ptr.is_null() {
                    drop(Box::from_raw(ptr));
                }
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_rect_preserves_aspect_ratio_and_centers() {
        assert_eq!(fit_rect(640, 360, 320, 180), (0, 0, 320, 180));
        // Wide source in tall box -> letterbox top/bottom
        assert_eq!(fit_rect(640, 360, 320, 240), (0, 30, 320, 180));
        // Tall source in wide box -> pillarbox left/right
        assert_eq!(fit_rect(360, 640, 320, 160), (115, 0, 90, 160));
        assert_eq!(fit_rect(0, 0, 100, 100), (0, 0, 100, 100));
    }
}
