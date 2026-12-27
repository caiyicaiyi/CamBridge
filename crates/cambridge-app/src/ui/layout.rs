//! Logical 96-DPI layout geometry and control IDs for the pure Win32 main window.

use windows_sys::Win32::Foundation::RECT;

use super::win32_helpers::scale;

pub const CLIENT_W: i32 = 920;
pub const CLIENT_H: i32 = 684;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RectI {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl RectI {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub fn to_rect(self, dpi: u32) -> RECT {
        let left = scale(self.x, dpi);
        let top = scale(self.y, dpi);
        RECT {
            left,
            top,
            right: left + scale(self.w, dpi),
            bottom: top + scale(self.h, dpi),
        }
    }
}

// Top navigation & global status bar
pub const ID_TAB: u16 = 100;
pub const ID_STATUS_BAR: u16 = 101;

// Tab 0 — 控制与预览
pub const ID_T0_TITLE: u16 = 200;
pub const ID_T0_SUBTITLE: u16 = 201;
pub const ID_BTN_START_STOP: u16 = 202;
pub const ID_BTN_RECONNECT: u16 = 203;

pub const ID_LBL_DEVICE: u16 = 210;
pub const ID_COMBO_DEVICE: u16 = 211;
pub const ID_BTN_REFRESH_DEV: u16 = 212;
pub const ID_LBL_WIRELESS: u16 = 213;
pub const ID_EDIT_WIRELESS: u16 = 214;
pub const ID_BTN_USB_TO_WIFI: u16 = 215;
pub const ID_BTN_WIFI_CONNECT: u16 = 216;
pub const ID_BTN_WIFI_DISCONNECT: u16 = 217;
pub const ID_LBL_WIFI_STATUS: u16 = 218;

pub const ID_LBL_CAMERA_HDR: u16 = 220;
pub const ID_LBL_CAMERA: u16 = 221;
pub const ID_COMBO_CAMERA: u16 = 222;
pub const ID_BTN_REFRESH_CAM: u16 = 223;
pub const ID_LBL_RES: u16 = 224;
pub const ID_COMBO_RES: u16 = 225;
pub const ID_LBL_FPS: u16 = 226;
pub const ID_COMBO_FPS: u16 = 227;
pub const ID_LBL_BITRATE: u16 = 228;
pub const ID_COMBO_BITRATE: u16 = 229;

pub const ID_LBL_ZOOM: u16 = 230;
pub const ID_COMBO_ZOOM: u16 = 231;
pub const ID_CHK_TORCH: u16 = 232;
pub const ID_CHK_HIGH_SPEED: u16 = 233;
pub const ID_BTN_APPLY_RECONNECT: u16 = 234;

pub const ID_LBL_TRANSFORM_HDR: u16 = 240;
pub const ID_CHK_MIRROR: u16 = 241;
pub const ID_LBL_ROTATE: u16 = 242;
pub const ID_COMBO_ROTATE: u16 = 243;
pub const ID_LBL_SCALE_MODE: u16 = 244;
pub const ID_COMBO_SCALE_MODE: u16 = 245;
pub const ID_BTN_ZOOM_OUT: u16 = 246;
pub const ID_BTN_ZOOM_IN: u16 = 247;
pub const ID_LBL_EXPOSURE: u16 = 248;
pub const ID_COMBO_EXPOSURE: u16 = 249;
pub const ID_LBL_CONTRAST: u16 = 260;
pub const ID_COMBO_CONTRAST: u16 = 261;

pub const ID_LBL_PREVIEW_HDR: u16 = 250;
pub const ID_CHK_PREVIEW: u16 = 251;
pub const ID_PREVIEW_CANVAS: u16 = 252;
pub const ID_LBL_PREVIEW_HINT: u16 = 253;

// Tab 0 — Phone Microphone (WASAPI) Card
pub const ID_LBL_AUDIO_HDR: u16 = 270;
pub const ID_LBL_AUDIO_HINT: u16 = 271;
pub const ID_CHK_AUDIO: u16 = 272;
pub const ID_LBL_AUDIO_OUT: u16 = 273;
pub const ID_COMBO_AUDIO_OUT: u16 = 274;
pub const ID_BTN_REFRESH_AUDIO: u16 = 275;
pub const ID_LBL_AUDIO_GAIN: u16 = 276;
pub const ID_COMBO_AUDIO_GAIN: u16 = 277;
pub const ID_CHK_AUDIO_MUTED: u16 = 278;

// Tab 1 — 诊断与日志
pub const ID_BTN_RUN_DIAG: u16 = 300;
pub const ID_BTN_CLEAR_LOGS: u16 = 301;
pub const ID_BTN_COPY_LOGS: u16 = 302;
pub const ID_LBL_LOG_STATUS: u16 = 303;
pub const ID_EDIT_LOGS: u16 = 304;

// Tab 2 — 设置
pub const ID_LBL_SET_HDR: u16 = 400;
pub const ID_LBL_DECODER: u16 = 401;
pub const ID_COMBO_DECODER: u16 = 402;
pub const ID_CHK_HW_DECODE: u16 = 403;
pub const ID_CHK_AUTO_START: u16 = 404;
pub const ID_CHK_AUTO_RECONNECT: u16 = 405;
pub const ID_CHK_MINIMIZE_TRAY: u16 = 406;
pub const ID_CHK_LAUNCH_STARTUP: u16 = 407;

pub const ID_LBL_PATHS_HDR: u16 = 410;
pub const ID_LBL_ADB_PATH: u16 = 411;
pub const ID_EDIT_ADB_PATH: u16 = 412;
pub const ID_LBL_SERVER_PATH: u16 = 413;
pub const ID_EDIT_SERVER_PATH: u16 = 414;
pub const ID_LBL_FFMPEG_PATH: u16 = 415;
pub const ID_EDIT_FFMPEG_PATH: u16 = 416;

pub const ID_BTN_SAVE_SETTINGS: u16 = 420;
pub const ID_BTN_RESET_SETTINGS: u16 = 421;
pub const ID_LBL_SETTINGS_STATUS: u16 = 422;

// Shared rects
pub const TAB_BAR: RectI = RectI::new(12, 8, CLIENT_W - 24, 30);
pub const STATUS_BAR: RectI = RectI::new(16, CLIENT_H - 26, CLIENT_W - 32, 20);

// Tab 0 cards
pub const CARD_STATUS: RectI = RectI::new(12, 46, CLIENT_W - 24, 72);
pub const CARD_DEVICE: RectI = RectI::new(12, 128, CLIENT_W - 24, 92);
pub const CARD_CAMERA: RectI = RectI::new(12, 230, 488, 316);
pub const CARD_PREVIEW: RectI = RectI::new(512, 230, 396, 316);
pub const CARD_AUDIO: RectI = RectI::new(12, 556, CLIENT_W - 24, 92);

// Tab 1 card
pub const CARD_LOGS: RectI = RectI::new(12, 46, CLIENT_W - 24, CLIENT_H - 84);

// Tab 2 card
pub const CARD_SETTINGS: RectI = RectI::new(12, 46, CLIENT_W - 24, CLIENT_H - 84);

/// Cards painted on the main window background for each tab.
pub fn cards_for_tab(tab: usize) -> &'static [RectI] {
    match tab {
        0 => &[
            CARD_STATUS,
            CARD_DEVICE,
            CARD_CAMERA,
            CARD_PREVIEW,
            CARD_AUDIO,
        ],
        1 => &[CARD_LOGS],
        2 => &[CARD_SETTINGS],
        _ => &[],
    }
}

/// Returns which tab owns a control ID (`None` for persistent chrome like tab bar / status bar).
pub fn tab_of_control(id: u16) -> Option<usize> {
    match id {
        200..=299 => Some(0),
        300..=399 => Some(1),
        400..=499 => Some(2),
        _ => None,
    }
}

/// Returns `true` if a static label sits directly on the light-gray canvas rather than a white card.
pub fn is_canvas_control(id: u16) -> bool {
    id == ID_STATUS_BAR
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab0_cards_do_not_overlap_and_fit_inside_client() {
        let cards = cards_for_tab(0);
        for c in cards {
            assert!(c.x >= 0 && c.y >= TAB_BAR.y + TAB_BAR.h);
            assert!(c.x + c.w <= CLIENT_W);
            assert!(c.y + c.h <= STATUS_BAR.y);
        }
        for i in 0..cards.len() {
            for j in (i + 1)..cards.len() {
                let a = cards[i];
                let b = cards[j];
                let overlap =
                    a.x < b.x + b.w && a.x + a.w > b.x && a.y < b.y + b.h && a.y + a.h > b.y;
                assert!(!overlap, "cards {i} and {j} overlap");
            }
        }
    }

    #[test]
    fn control_tabs_and_canvas_classification() {
        assert_eq!(tab_of_control(ID_TAB), None);
        assert_eq!(tab_of_control(ID_STATUS_BAR), None);
        assert_eq!(tab_of_control(ID_BTN_START_STOP), Some(0));
        assert_eq!(tab_of_control(ID_BTN_ZOOM_IN), Some(0));
        assert_eq!(tab_of_control(ID_COMBO_EXPOSURE), Some(0));
        assert_eq!(tab_of_control(ID_CHK_AUDIO), Some(0));
        assert_eq!(tab_of_control(ID_COMBO_AUDIO_OUT), Some(0));
        assert_eq!(tab_of_control(ID_EDIT_LOGS), Some(1));
        assert_eq!(tab_of_control(ID_BTN_SAVE_SETTINGS), Some(2));
        assert!(is_canvas_control(ID_STATUS_BAR));
        assert!(!is_canvas_control(ID_T0_TITLE));
    }
}
