//! Single-process pure Win32 native UI + integrated system tray + IPC.
//! Pure Win32 GDI controls and software preview with zero GPU runtime load.

mod layout;
mod preview;
mod win32_helpers;

use std::{
    path::PathBuf,
    ptr::{null, null_mut},
    sync::{
        Arc,
        atomic::{
            AtomicBool,
            Ordering::{Acquire, Release},
        },
    },
    thread,
    time::Duration,
};

use anyhow::{Result, bail};
use cambridge_app::{
    BridgeEngine,
    autostart::{is_autostart_enabled, set_autostart_enabled},
    diagnostics::{format_diagnostics_report, run_diagnostics_cancellable},
    ipc::IpcServer,
};
use cambridge_core::{
    AndroidDevice, AppConfig, AudioOutputDevice, CameraInfo, DecoderBackend, DiagnosticsReport,
    IpcCommand, IpcResponse, PipelineState, Rotation, ScaleMode, TransformConfig,
};
use crossbeam_channel::{Sender, bounded, select, unbounded};
use tray_icon::{MouseButton, TrayIconEvent, menu::MenuEvent};
use windows_sys::Win32::{
    Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::{
        BeginPaint, EndPaint, FillRect, HDC, InvalidateRect, PAINTSTRUCT, SetBkColor, SetBkMode,
        SetTextColor, TRANSPARENT,
    },
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Controls::{
            NMHDR, TCIF_TEXT, TCITEMW, TCM_GETCURSEL, TCM_INSERTITEMW, TCM_SETCURSEL, TCN_SELCHANGE,
        },
        HiDpi::GetDpiForWindow,
        WindowsAndMessaging::{
            AdjustWindowRectEx, CBN_SELCHANGE, CBS_DROPDOWNLIST, CBS_HASSTRINGS, CreateWindowExW,
            DefWindowProcW, DestroyWindow, DispatchMessageW, ES_AUTOHSCROLL, ES_AUTOVSCROLL,
            ES_MULTILINE, ES_READONLY, GWLP_USERDATA, GetClientRect, GetMessageW, GetSystemMetrics,
            GetWindowLongPtrW, ICON_BIG, ICON_SMALL, IDC_ARROW, KillTimer, LoadCursorW, MoveWindow,
            PostMessageW, PostQuitMessage, RegisterClassW, SM_CXSCREEN, SM_CYSCREEN, SW_HIDE,
            SW_RESTORE, SW_SHOW, SWP_NOACTIVATE, SWP_NOZORDER, SendMessageW, SetForegroundWindow,
            SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, WM_APP,
            WM_CLOSE, WM_COMMAND, WM_CTLCOLORBTN, WM_CTLCOLOREDIT, WM_CTLCOLORSTATIC, WM_DESTROY,
            WM_DPICHANGED, WM_ERASEBKGND, WM_NCDESTROY, WM_NOTIFY, WM_PAINT, WM_SETICON, WM_SIZE,
            WM_TIMER, WNDCLASSW, WS_BORDER, WS_CAPTION, WS_CHILD, WS_CLIPCHILDREN, WS_MINIMIZEBOX,
            WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
        },
    },
};

use crate::tray::{TITLE, create_tray, menu_command, should_poll_usb};

use self::{
    layout::*,
    preview::PreviewWidget,
    win32_helpers::{
        ActivationContext, COLOR_ACCENT, COLOR_CANVAS_BG, COLOR_CARD_BG, COLOR_DANGER,
        COLOR_SUCCESS, COLOR_TEXT_MUTED, COLOR_TEXT_PRIMARY, COLOR_WARNING, FontSet, OwnedIcon,
        Theme, apply_window_dwm_style, combo_add, combo_reset, combo_selected_index,
        combo_set_selected_index, create_hicon_from_rgba, draw_card, format_log_entry,
        get_window_text, init_dpi_awareness, is_checkbox_checked, scale, set_checkbox,
        set_clipboard_text, set_visible, set_window_font, set_window_text, wide,
    },
};

const MAIN_CLASS: &str = "CamBridgeMainWindowClass";
const WM_APP_EVENT: u32 = WM_APP + 1;
const TIMER_STATUS: usize = 1;
const TIMER_PREVIEW: usize = 2;
const STATUS_INTERVAL_MS: u32 = 500;
const PREVIEW_INTERVAL_MS: u32 = 66;
const USB_POLL_INTERVAL: Duration = Duration::from_secs(5);
const EM_SETCUEBANNER: u32 = 0x1501;
const SIZE_MINIMIZED: usize = 1;
const MAIN_STYLE: u32 = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;

const DEFAULT_RESOLUTIONS: &[(u32, u32)] = &[(1920, 1080), (1280, 720), (2560, 1440), (3840, 2160)];
const DEFAULT_FPS: &[u32] = &[15, 24, 30, 60, 120];
const DEFAULT_BITRATES: &[(u32, &str)] = &[
    (8_000_000, "8 Mbps"),
    (12_000_000, "12 Mbps"),
    (16_000_000, "16 Mbps"),
    (24_000_000, "24 Mbps"),
];
const DEFAULT_ZOOMS: &[f32] = &[0.65, 1.0, 1.5, 2.0, 3.0, 5.0];
const EXPOSURE_OPTIONS: &[(f32, &str)] = &[
    (-1.5, "-1.5 EV"),
    (-1.0, "-1.0 EV"),
    (-0.5, "-0.5 EV"),
    (0.0, "0.0 EV"),
    (0.5, "+0.5 EV"),
    (1.0, "+1.0 EV"),
    (1.5, "+1.5 EV"),
];
const CONTRAST_OPTIONS: &[(f32, &str)] = &[
    (0.8, "0.8x"),
    (0.9, "0.9x"),
    (1.0, "1.0x"),
    (1.1, "1.1x"),
    (1.2, "1.2x"),
    (1.4, "1.4x"),
];
const AUDIO_GAIN_OPTIONS: &[(f32, &str)] =
    &[(0.5, "50%"), (1.0, "100%"), (1.5, "150%"), (2.0, "200%")];

// Button styles
const BS_PUSHBUTTON: u32 = 0x0000;
const BS_DEFPUSHBUTTON: u32 = 0x0001;
const BS_AUTOCHECKBOX: u32 = 0x0003;
const SS_LEFT: u32 = 0x0000;
const SS_ENDELLIPSIS: u32 = 0x4000;
const SS_NOPREFIX: u32 = 0x0080;
const COMBO_STYLE: u32 = (CBS_DROPDOWNLIST | CBS_HASSTRINGS) as u32 | WS_VSCROLL | WS_TABSTOP;
const EDIT_LINE_STYLE: u32 = ES_AUTOHSCROLL as u32 | WS_BORDER | WS_TABSTOP;
const EDIT_LOG_STYLE: u32 =
    (ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32 | WS_VSCROLL | WS_BORDER;

#[derive(Debug, Clone, Copy)]
enum WirelessAction {
    EnableFromUsb,
    Connect,
    Disconnect,
}

enum UiEvent {
    Command(IpcCommand),
    ConfigApplied,
    DevicesReady(std::result::Result<Vec<AndroidDevice>, String>),
    CamerasReady(std::result::Result<Vec<CameraInfo>, String>),
    AudioOutputsReady(std::result::Result<Vec<AudioOutputDevice>, String>),
    DiagnosticsReady(DiagnosticsReport),
    WirelessReady {
        action: WirelessAction,
        target: String,
        result: std::result::Result<String, String>,
    },
}

#[derive(Default)]
struct Controls {
    tab: HWND,
    status_bar: HWND,

    // Tab 0
    t0_title: HWND,
    t0_subtitle: HWND,
    btn_start_stop: HWND,
    btn_reconnect: HWND,

    lbl_device: HWND,
    combo_device: HWND,
    btn_refresh_dev: HWND,
    lbl_wireless: HWND,
    edit_wireless: HWND,
    btn_usb_to_wifi: HWND,
    btn_wifi_connect: HWND,
    btn_wifi_disconnect: HWND,
    lbl_wifi_status: HWND,

    lbl_camera_hdr: HWND,
    lbl_camera: HWND,
    combo_camera: HWND,
    btn_refresh_cam: HWND,
    lbl_res: HWND,
    combo_res: HWND,
    lbl_fps: HWND,
    combo_fps: HWND,
    lbl_bitrate: HWND,
    combo_bitrate: HWND,

    lbl_zoom: HWND,
    combo_zoom: HWND,
    chk_torch: HWND,
    chk_high_speed: HWND,
    btn_apply_reconnect: HWND,

    lbl_transform_hdr: HWND,
    btn_zoom_out: HWND,
    btn_zoom_in: HWND,
    chk_mirror: HWND,
    lbl_rotate: HWND,
    combo_rotate: HWND,
    lbl_scale_mode: HWND,
    combo_scale_mode: HWND,
    lbl_exposure: HWND,
    combo_exposure: HWND,
    lbl_contrast: HWND,
    combo_contrast: HWND,

    lbl_preview_hdr: HWND,
    chk_preview: HWND,
    preview: Option<PreviewWidget>,
    lbl_preview_hint: HWND,

    lbl_audio_hdr: HWND,
    lbl_audio_hint: HWND,
    chk_audio: HWND,
    lbl_audio_out: HWND,
    combo_audio_out: HWND,
    btn_refresh_audio: HWND,
    lbl_audio_gain: HWND,
    combo_audio_gain: HWND,
    chk_audio_muted: HWND,

    // Tab 1
    btn_run_diag: HWND,
    btn_clear_logs: HWND,
    btn_copy_logs: HWND,
    lbl_log_status: HWND,
    edit_logs: HWND,

    // Tab 2
    lbl_set_hdr: HWND,
    lbl_decoder: HWND,
    combo_decoder: HWND,
    chk_hw_decode: HWND,
    chk_auto_start: HWND,
    chk_auto_reconnect: HWND,
    chk_minimize_tray: HWND,
    chk_launch_startup: HWND,
    lbl_paths_hdr: HWND,
    lbl_adb_path: HWND,
    edit_adb_path: HWND,
    lbl_server_path: HWND,
    edit_server_path: HWND,
    lbl_ffmpeg_path: HWND,
    edit_ffmpeg_path: HWND,
    btn_save_settings: HWND,
    btn_reset_settings: HWND,
    lbl_settings_status: HWND,
}

impl Controls {
    fn all_by_id(&self) -> Vec<(u16, HWND)> {
        vec![
            (ID_T0_TITLE, self.t0_title),
            (ID_T0_SUBTITLE, self.t0_subtitle),
            (ID_BTN_START_STOP, self.btn_start_stop),
            (ID_BTN_RECONNECT, self.btn_reconnect),
            (ID_LBL_DEVICE, self.lbl_device),
            (ID_COMBO_DEVICE, self.combo_device),
            (ID_BTN_REFRESH_DEV, self.btn_refresh_dev),
            (ID_LBL_WIRELESS, self.lbl_wireless),
            (ID_EDIT_WIRELESS, self.edit_wireless),
            (ID_BTN_USB_TO_WIFI, self.btn_usb_to_wifi),
            (ID_BTN_WIFI_CONNECT, self.btn_wifi_connect),
            (ID_BTN_WIFI_DISCONNECT, self.btn_wifi_disconnect),
            (ID_LBL_WIFI_STATUS, self.lbl_wifi_status),
            (ID_LBL_CAMERA_HDR, self.lbl_camera_hdr),
            (ID_LBL_CAMERA, self.lbl_camera),
            (ID_COMBO_CAMERA, self.combo_camera),
            (ID_BTN_REFRESH_CAM, self.btn_refresh_cam),
            (ID_LBL_RES, self.lbl_res),
            (ID_COMBO_RES, self.combo_res),
            (ID_LBL_FPS, self.lbl_fps),
            (ID_COMBO_FPS, self.combo_fps),
            (ID_LBL_BITRATE, self.lbl_bitrate),
            (ID_COMBO_BITRATE, self.combo_bitrate),
            (ID_LBL_ZOOM, self.lbl_zoom),
            (ID_COMBO_ZOOM, self.combo_zoom),
            (ID_CHK_TORCH, self.chk_torch),
            (ID_CHK_HIGH_SPEED, self.chk_high_speed),
            (ID_BTN_APPLY_RECONNECT, self.btn_apply_reconnect),
            (ID_LBL_TRANSFORM_HDR, self.lbl_transform_hdr),
            (ID_BTN_ZOOM_OUT, self.btn_zoom_out),
            (ID_BTN_ZOOM_IN, self.btn_zoom_in),
            (ID_CHK_MIRROR, self.chk_mirror),
            (ID_LBL_ROTATE, self.lbl_rotate),
            (ID_COMBO_ROTATE, self.combo_rotate),
            (ID_LBL_SCALE_MODE, self.lbl_scale_mode),
            (ID_COMBO_SCALE_MODE, self.combo_scale_mode),
            (ID_LBL_EXPOSURE, self.lbl_exposure),
            (ID_COMBO_EXPOSURE, self.combo_exposure),
            (ID_LBL_CONTRAST, self.lbl_contrast),
            (ID_COMBO_CONTRAST, self.combo_contrast),
            (ID_LBL_PREVIEW_HDR, self.lbl_preview_hdr),
            (ID_CHK_PREVIEW, self.chk_preview),
            (
                ID_PREVIEW_CANVAS,
                self.preview.as_ref().map_or(null_mut(), |p| p.hwnd),
            ),
            (ID_LBL_PREVIEW_HINT, self.lbl_preview_hint),
            (ID_LBL_AUDIO_HDR, self.lbl_audio_hdr),
            (ID_LBL_AUDIO_HINT, self.lbl_audio_hint),
            (ID_CHK_AUDIO, self.chk_audio),
            (ID_LBL_AUDIO_OUT, self.lbl_audio_out),
            (ID_COMBO_AUDIO_OUT, self.combo_audio_out),
            (ID_BTN_REFRESH_AUDIO, self.btn_refresh_audio),
            (ID_LBL_AUDIO_GAIN, self.lbl_audio_gain),
            (ID_COMBO_AUDIO_GAIN, self.combo_audio_gain),
            (ID_CHK_AUDIO_MUTED, self.chk_audio_muted),
            (ID_BTN_RUN_DIAG, self.btn_run_diag),
            (ID_BTN_CLEAR_LOGS, self.btn_clear_logs),
            (ID_BTN_COPY_LOGS, self.btn_copy_logs),
            (ID_LBL_LOG_STATUS, self.lbl_log_status),
            (ID_EDIT_LOGS, self.edit_logs),
            (ID_LBL_SET_HDR, self.lbl_set_hdr),
            (ID_LBL_DECODER, self.lbl_decoder),
            (ID_COMBO_DECODER, self.combo_decoder),
            (ID_CHK_HW_DECODE, self.chk_hw_decode),
            (ID_CHK_AUTO_START, self.chk_auto_start),
            (ID_CHK_AUTO_RECONNECT, self.chk_auto_reconnect),
            (ID_CHK_MINIMIZE_TRAY, self.chk_minimize_tray),
            (ID_CHK_LAUNCH_STARTUP, self.chk_launch_startup),
            (ID_LBL_PATHS_HDR, self.lbl_paths_hdr),
            (ID_LBL_ADB_PATH, self.lbl_adb_path),
            (ID_EDIT_ADB_PATH, self.edit_adb_path),
            (ID_LBL_SERVER_PATH, self.lbl_server_path),
            (ID_EDIT_SERVER_PATH, self.edit_server_path),
            (ID_LBL_FFMPEG_PATH, self.lbl_ffmpeg_path),
            (ID_EDIT_FFMPEG_PATH, self.edit_ffmpeg_path),
            (ID_BTN_SAVE_SETTINGS, self.btn_save_settings),
            (ID_BTN_RESET_SETTINGS, self.btn_reset_settings),
            (ID_LBL_SETTINGS_STATUS, self.lbl_settings_status),
        ]
    }
}

struct AppState {
    hwnd: HWND,
    engine: Arc<BridgeEngine>,
    quitting: Arc<AtomicBool>,
    wanted: Arc<AtomicBool>,
    event_tx: Sender<UiEvent>,
    event_rx: crossbeam_channel::Receiver<UiEvent>,
    usb_refresh_tx: Sender<()>,

    dpi: u32,
    fonts: FontSet,
    theme: Theme,
    controls: Controls,
    active_tab: usize,
    visible: bool,
    minimized: bool,
    syncing: bool,
    is_quitting: bool,

    devices: Vec<AndroidDevice>,
    cameras: Vec<CameraInfo>,
    audio_outputs: Vec<AudioOutputDevice>,
    resolutions: Vec<(u32, u32)>,
    fps_options: Vec<u32>,
    last_diag_text: Option<String>,
    last_log_text: String,
    status_color: COLORREF,
    wifi_status_color: COLORREF,
    settings_status_color: COLORREF,
}

fn post_event(hwnd_raw: isize, tx: &Sender<UiEvent>, event: UiEvent) {
    let _ = tx.send(event);
    // SAFETY: Posting WM_APP_EVENT wakes the main message loop on the window thread.
    unsafe {
        PostMessageW(hwnd_raw as HWND, WM_APP_EVENT, 0, 0);
    }
}

fn create_child(parent: HWND, class: &str, text: &str, style: u32, ex_style: u32, id: u16) -> HWND {
    let c = wide(class);
    let t = wide(text);
    // SAFETY: Valid parent window and NUL-terminated class/caption strings.
    unsafe {
        CreateWindowExW(
            ex_style,
            c.as_ptr(),
            t.as_ptr(),
            WS_CHILD | WS_VISIBLE | style,
            0,
            0,
            10,
            10,
            parent,
            id as usize as _,
            GetModuleHandleW(null()),
            null(),
        )
    }
}

fn place(hwnd: HWND, x: i32, y: i32, w: i32, h: i32, dpi: u32) {
    if hwnd.is_null() {
        return;
    }
    // SAFETY: Moves/resizes an owned child control.
    unsafe {
        MoveWindow(
            hwnd,
            scale(x, dpi),
            scale(y, dpi),
            scale(w, dpi),
            scale(h, dpi),
            1,
        );
    }
}

fn place_combo(hwnd: HWND, x: i32, y: i32, w: i32, drop_h: i32, dpi: u32) {
    place(hwnd, x, y, w, drop_h, dpi);
}

fn set_cue_banner(hwnd: HWND, text: &str) {
    let w = wide(text);
    // SAFETY: Standard EM_SETCUEBANNER message (wparam=1 shows even when focused if empty).
    unsafe {
        SendMessageW(hwnd, EM_SETCUEBANNER, 1, w.as_ptr() as LPARAM);
    }
}

fn parse_optional_path(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| PathBuf::from(trimmed))
}

fn format_status_bar(state: &PipelineState, engine: &BridgeEngine) -> String {
    let stats = engine.stats();
    let decoder =
        engine
            .status()
            .active_decoder
            .unwrap_or_else(|| match engine.config().decoder_backend {
                DecoderBackend::Auto => "自动(MF)".into(),
                DecoderBackend::MediaFoundation => "MediaFoundation".into(),
                DecoderBackend::Ffmpeg => "FFmpeg".into(),
            });
    let state_short = match state {
        PipelineState::Stopped => "已停止",
        PipelineState::Starting => "启动中",
        PipelineState::Running { .. } => "运行中",
        PipelineState::Reconnecting { .. } => "重连中",
        PipelineState::Error { .. } => "错误",
    };
    format!(
        "状态: {state_short}  |  输入: {:.1} fps  |  输出: {:.1} fps  |  已输出帧: {}  |  丢帧: {}  |  延迟: {:.1} ms  |  重连: {}  |  解码器: {decoder}",
        stats.input_fps,
        stats.output_fps,
        stats.frames_written,
        stats.frames_dropped,
        stats.last_latency_ms,
        stats.reconnect_count,
    )
}

fn rotation_from_index(idx: usize) -> Rotation {
    match idx {
        1 => Rotation::Deg90,
        2 => Rotation::Deg180,
        3 => Rotation::Deg270,
        _ => Rotation::Deg0,
    }
}

fn rotation_to_index(rot: Rotation) -> usize {
    match rot {
        Rotation::Deg0 => 0,
        Rotation::Deg90 => 1,
        Rotation::Deg180 => 2,
        Rotation::Deg270 => 3,
    }
}

fn scale_mode_from_index(idx: usize) -> ScaleMode {
    match idx {
        1 => ScaleMode::Fill,
        2 => ScaleMode::Stretch,
        _ => ScaleMode::Fit,
    }
}

fn scale_mode_to_index(mode: ScaleMode) -> usize {
    match mode {
        ScaleMode::Fit => 0,
        ScaleMode::Fill => 1,
        ScaleMode::Stretch => 2,
    }
}

fn decoder_from_index(idx: usize) -> DecoderBackend {
    match idx {
        1 => DecoderBackend::MediaFoundation,
        2 => DecoderBackend::Ffmpeg,
        _ => DecoderBackend::Auto,
    }
}

fn decoder_to_index(backend: DecoderBackend) -> usize {
    match backend {
        DecoderBackend::Auto => 0,
        DecoderBackend::MediaFoundation => 1,
        DecoderBackend::Ffmpeg => 2,
    }
}

fn nearest_option_index(options: &[(f32, &str)], target: f32, default: usize) -> usize {
    options
        .iter()
        .enumerate()
        .min_by(|(_, (a, _)), (_, (b, _))| (a - target).abs().total_cmp(&(b - target).abs()))
        .map_or(default, |(i, _)| i)
}

impl AppState {
    fn build_controls(&mut self) {
        let h = self.hwnd;
        let c = &mut self.controls;

        c.tab = create_child(h, "SysTabControl32", "", WS_TABSTOP, 0, ID_TAB);
        for (idx, label) in ["控制与预览", "诊断与日志", "设置"].iter().enumerate() {
            let mut text = wide(label);
            let item = TCITEMW {
                mask: TCIF_TEXT,
                dwState: 0,
                dwStateMask: 0,
                pszText: text.as_mut_ptr(),
                cchTextMax: 0,
                iImage: -1,
                lParam: 0,
            };
            // SAFETY: Valid tab control handle and NUL-terminated caption buffer.
            unsafe {
                SendMessageW(
                    c.tab,
                    TCM_INSERTITEMW,
                    idx as WPARAM,
                    &item as *const _ as LPARAM,
                );
            }
        }

        c.status_bar = create_child(
            h,
            "STATIC",
            "就绪",
            SS_LEFT | SS_ENDELLIPSIS | SS_NOPREFIX,
            0,
            ID_STATUS_BAR,
        );

        // ---- Tab 0: Status Card ----
        c.t0_title = create_child(
            h,
            "STATIC",
            "已停止",
            SS_LEFT | SS_ENDELLIPSIS | SS_NOPREFIX,
            0,
            ID_T0_TITLE,
        );
        c.t0_subtitle = create_child(
            h,
            "STATIC",
            "正在检查状态…",
            SS_LEFT | SS_ENDELLIPSIS | SS_NOPREFIX,
            0,
            ID_T0_SUBTITLE,
        );
        c.btn_start_stop = create_child(
            h,
            "BUTTON",
            "启动摄像头",
            BS_DEFPUSHBUTTON | WS_TABSTOP,
            0,
            ID_BTN_START_STOP,
        );
        c.btn_reconnect = create_child(
            h,
            "BUTTON",
            "重新连接",
            BS_PUSHBUTTON | WS_TABSTOP,
            0,
            ID_BTN_RECONNECT,
        );

        // ---- Tab 0: Device & Wireless ADB Card ----
        c.lbl_device = create_child(h, "STATIC", "设备：", SS_LEFT, 0, ID_LBL_DEVICE);
        c.combo_device = create_child(h, "COMBOBOX", "", COMBO_STYLE, 0, ID_COMBO_DEVICE);
        c.btn_refresh_dev = create_child(
            h,
            "BUTTON",
            "刷新设备",
            BS_PUSHBUTTON | WS_TABSTOP,
            0,
            ID_BTN_REFRESH_DEV,
        );

        c.lbl_wireless = create_child(h, "STATIC", "无线 ADB：", SS_LEFT, 0, ID_LBL_WIRELESS);
        c.edit_wireless = create_child(h, "EDIT", "", EDIT_LINE_STYLE, 0, ID_EDIT_WIRELESS);
        set_cue_banner(c.edit_wireless, "192.168.x.x:5555");
        c.btn_usb_to_wifi = create_child(
            h,
            "BUTTON",
            "USB转无线",
            BS_PUSHBUTTON | WS_TABSTOP,
            0,
            ID_BTN_USB_TO_WIFI,
        );
        c.btn_wifi_connect = create_child(
            h,
            "BUTTON",
            "连接无线",
            BS_PUSHBUTTON | WS_TABSTOP,
            0,
            ID_BTN_WIFI_CONNECT,
        );
        c.btn_wifi_disconnect = create_child(
            h,
            "BUTTON",
            "断开无线",
            BS_PUSHBUTTON | WS_TABSTOP,
            0,
            ID_BTN_WIFI_DISCONNECT,
        );
        c.lbl_wifi_status = create_child(
            h,
            "STATIC",
            "提示：插上 USB 后点击「USB转无线」可自动获取 IP 并开启 5555 无线调试",
            SS_LEFT | SS_ENDELLIPSIS | SS_NOPREFIX,
            0,
            ID_LBL_WIFI_STATUS,
        );

        // ---- Tab 0: Camera & Parameters Card ----
        c.lbl_camera_hdr = create_child(
            h,
            "STATIC",
            "摄像头与画面参数",
            SS_LEFT,
            0,
            ID_LBL_CAMERA_HDR,
        );
        c.lbl_camera = create_child(h, "STATIC", "摄像头：", SS_LEFT, 0, ID_LBL_CAMERA);
        c.combo_camera = create_child(h, "COMBOBOX", "", COMBO_STYLE, 0, ID_COMBO_CAMERA);
        c.btn_refresh_cam = create_child(
            h,
            "BUTTON",
            "刷新摄像头",
            BS_PUSHBUTTON | WS_TABSTOP,
            0,
            ID_BTN_REFRESH_CAM,
        );

        c.lbl_res = create_child(h, "STATIC", "分辨率：", SS_LEFT, 0, ID_LBL_RES);
        c.combo_res = create_child(h, "COMBOBOX", "", COMBO_STYLE, 0, ID_COMBO_RES);
        c.lbl_fps = create_child(h, "STATIC", "帧率：", SS_LEFT, 0, ID_LBL_FPS);
        c.combo_fps = create_child(h, "COMBOBOX", "", COMBO_STYLE, 0, ID_COMBO_FPS);
        c.lbl_bitrate = create_child(h, "STATIC", "码率：", SS_LEFT, 0, ID_LBL_BITRATE);
        c.combo_bitrate = create_child(h, "COMBOBOX", "", COMBO_STYLE, 0, ID_COMBO_BITRATE);

        c.lbl_zoom = create_child(h, "STATIC", "变焦：", SS_LEFT, 0, ID_LBL_ZOOM);
        c.combo_zoom = create_child(h, "COMBOBOX", "", COMBO_STYLE, 0, ID_COMBO_ZOOM);
        c.chk_torch = create_child(
            h,
            "BUTTON",
            "补光灯",
            BS_AUTOCHECKBOX | WS_TABSTOP,
            0,
            ID_CHK_TORCH,
        );
        c.chk_high_speed = create_child(
            h,
            "BUTTON",
            "高速模式",
            BS_AUTOCHECKBOX | WS_TABSTOP,
            0,
            ID_CHK_HIGH_SPEED,
        );
        c.btn_apply_reconnect = create_child(
            h,
            "BUTTON",
            "应用并重连",
            BS_PUSHBUTTON | WS_TABSTOP,
            0,
            ID_BTN_APPLY_RECONNECT,
        );

        c.lbl_transform_hdr = create_child(
            h,
            "STATIC",
            "实时控制与变换（即时生效，自动保存）",
            SS_LEFT,
            0,
            ID_LBL_TRANSFORM_HDR,
        );
        c.btn_zoom_out = create_child(
            h,
            "BUTTON",
            "变焦 -",
            BS_PUSHBUTTON | WS_TABSTOP,
            0,
            ID_BTN_ZOOM_OUT,
        );
        c.btn_zoom_in = create_child(
            h,
            "BUTTON",
            "变焦 +",
            BS_PUSHBUTTON | WS_TABSTOP,
            0,
            ID_BTN_ZOOM_IN,
        );
        c.chk_mirror = create_child(
            h,
            "BUTTON",
            "水平镜像",
            BS_AUTOCHECKBOX | WS_TABSTOP,
            0,
            ID_CHK_MIRROR,
        );
        c.lbl_rotate = create_child(h, "STATIC", "旋转：", SS_LEFT, 0, ID_LBL_ROTATE);
        c.combo_rotate = create_child(h, "COMBOBOX", "", COMBO_STYLE, 0, ID_COMBO_ROTATE);
        c.lbl_scale_mode = create_child(h, "STATIC", "缩放模式：", SS_LEFT, 0, ID_LBL_SCALE_MODE);
        c.combo_scale_mode = create_child(h, "COMBOBOX", "", COMBO_STYLE, 0, ID_COMBO_SCALE_MODE);
        c.lbl_exposure = create_child(h, "STATIC", "曝光：", SS_LEFT, 0, ID_LBL_EXPOSURE);
        c.combo_exposure = create_child(h, "COMBOBOX", "", COMBO_STYLE, 0, ID_COMBO_EXPOSURE);
        c.lbl_contrast = create_child(h, "STATIC", "对比度：", SS_LEFT, 0, ID_LBL_CONTRAST);
        c.combo_contrast = create_child(h, "COMBOBOX", "", COMBO_STYLE, 0, ID_COMBO_CONTRAST);

        // ---- Tab 0: Preview Card ----
        c.lbl_preview_hdr = create_child(
            h,
            "STATIC",
            "实时预览（纯 GDI）",
            SS_LEFT,
            0,
            ID_LBL_PREVIEW_HDR,
        );
        c.chk_preview = create_child(
            h,
            "BUTTON",
            "开启实时预览（640×360 @ 15fps，关闭省资源）",
            BS_AUTOCHECKBOX | WS_TABSTOP,
            0,
            ID_CHK_PREVIEW,
        );
        c.preview = Some(PreviewWidget::create(
            h,
            ID_PREVIEW_CANVAS,
            self.fonts.regular,
            self.dpi,
        ));
        c.lbl_preview_hint = create_child(
            h,
            "STATIC",
            "最小化或隐藏到托盘时自动暂停预览渲染；OBS 虚拟摄像头保持后台无中断输出。",
            SS_LEFT,
            0,
            ID_LBL_PREVIEW_HINT,
        );

        // ---- Tab 0: Phone Microphone (WASAPI) Card ----
        c.lbl_audio_hdr = create_child(
            h,
            "STATIC",
            "手机麦克风（WASAPI）",
            SS_LEFT,
            0,
            ID_LBL_AUDIO_HDR,
        );
        c.lbl_audio_hint = create_child(
            h,
            "STATIC",
            "选 VB-CABLE Input 可在腾讯会议作为麦克风；启用/切换输出设备需重连后生效，增益与静音即时生效",
            SS_LEFT | SS_ENDELLIPSIS | SS_NOPREFIX,
            0,
            ID_LBL_AUDIO_HINT,
        );
        c.chk_audio = create_child(
            h,
            "BUTTON",
            "手机麦克风",
            BS_AUTOCHECKBOX | WS_TABSTOP,
            0,
            ID_CHK_AUDIO,
        );
        c.lbl_audio_out = create_child(h, "STATIC", "音频输出：", SS_LEFT, 0, ID_LBL_AUDIO_OUT);
        c.combo_audio_out = create_child(h, "COMBOBOX", "", COMBO_STYLE, 0, ID_COMBO_AUDIO_OUT);
        c.btn_refresh_audio = create_child(
            h,
            "BUTTON",
            "刷新",
            BS_PUSHBUTTON | WS_TABSTOP,
            0,
            ID_BTN_REFRESH_AUDIO,
        );
        c.lbl_audio_gain = create_child(h, "STATIC", "增益：", SS_LEFT, 0, ID_LBL_AUDIO_GAIN);
        c.combo_audio_gain = create_child(h, "COMBOBOX", "", COMBO_STYLE, 0, ID_COMBO_AUDIO_GAIN);
        c.chk_audio_muted = create_child(
            h,
            "BUTTON",
            "静音",
            BS_AUTOCHECKBOX | WS_TABSTOP,
            0,
            ID_CHK_AUDIO_MUTED,
        );

        // ---- Tab 1: Diagnostics & Logs ----
        c.btn_run_diag = create_child(
            h,
            "BUTTON",
            "运行环境诊断",
            BS_PUSHBUTTON | WS_TABSTOP,
            0,
            ID_BTN_RUN_DIAG,
        );
        c.btn_clear_logs = create_child(
            h,
            "BUTTON",
            "清空日志",
            BS_PUSHBUTTON | WS_TABSTOP,
            0,
            ID_BTN_CLEAR_LOGS,
        );
        c.btn_copy_logs = create_child(
            h,
            "BUTTON",
            "复制日志",
            BS_PUSHBUTTON | WS_TABSTOP,
            0,
            ID_BTN_COPY_LOGS,
        );
        c.lbl_log_status = create_child(
            h,
            "STATIC",
            "实时显示引擎事件日志；点击「运行环境诊断」检查驱动与工具。",
            SS_LEFT | SS_ENDELLIPSIS,
            0,
            ID_LBL_LOG_STATUS,
        );
        c.edit_logs = create_child(h, "EDIT", "", EDIT_LOG_STYLE, 0, ID_EDIT_LOGS);

        // ---- Tab 2: Settings ----
        c.lbl_set_hdr = create_child(h, "STATIC", "解码与运行设置", SS_LEFT, 0, ID_LBL_SET_HDR);
        c.lbl_decoder = create_child(h, "STATIC", "解码引擎：", SS_LEFT, 0, ID_LBL_DECODER);
        c.combo_decoder = create_child(h, "COMBOBOX", "", COMBO_STYLE, 0, ID_COMBO_DECODER);
        c.chk_hw_decode = create_child(
            h,
            "BUTTON",
            "FFmpeg 启用 D3D11VA 硬解（仅 FFmpeg 模式，默认关闭防独显耗电）",
            BS_AUTOCHECKBOX | WS_TABSTOP,
            0,
            ID_CHK_HW_DECODE,
        );
        c.chk_auto_start = create_child(
            h,
            "BUTTON",
            "启动时自动连接并输出",
            BS_AUTOCHECKBOX | WS_TABSTOP,
            0,
            ID_CHK_AUTO_START,
        );
        c.chk_auto_reconnect = create_child(
            h,
            "BUTTON",
            "USB 断开自动重连",
            BS_AUTOCHECKBOX | WS_TABSTOP,
            0,
            ID_CHK_AUTO_RECONNECT,
        );
        c.chk_minimize_tray = create_child(
            h,
            "BUTTON",
            "关闭窗口时隐藏到系统托盘（保持后台输出）",
            BS_AUTOCHECKBOX | WS_TABSTOP,
            0,
            ID_CHK_MINIMIZE_TRAY,
        );
        c.chk_launch_startup = create_child(
            h,
            "BUTTON",
            "开机自启动（托盘后台模式）",
            BS_AUTOCHECKBOX | WS_TABSTOP,
            0,
            ID_CHK_LAUNCH_STARTUP,
        );

        c.lbl_paths_hdr = create_child(
            h,
            "STATIC",
            "外部工具路径（留空则自动发现）",
            SS_LEFT,
            0,
            ID_LBL_PATHS_HDR,
        );
        c.lbl_adb_path = create_child(h, "STATIC", "ADB 路径：", SS_LEFT, 0, ID_LBL_ADB_PATH);
        c.edit_adb_path = create_child(h, "EDIT", "", EDIT_LINE_STYLE, 0, ID_EDIT_ADB_PATH);
        c.lbl_server_path = create_child(
            h,
            "STATIC",
            "scrcpy-server 路径：",
            SS_LEFT,
            0,
            ID_LBL_SERVER_PATH,
        );
        c.edit_server_path = create_child(h, "EDIT", "", EDIT_LINE_STYLE, 0, ID_EDIT_SERVER_PATH);
        c.lbl_ffmpeg_path = create_child(
            h,
            "STATIC",
            "FFmpeg 路径（可选回退）：",
            SS_LEFT,
            0,
            ID_LBL_FFMPEG_PATH,
        );
        c.edit_ffmpeg_path = create_child(h, "EDIT", "", EDIT_LINE_STYLE, 0, ID_EDIT_FFMPEG_PATH);
        c.btn_save_settings = create_child(
            h,
            "BUTTON",
            "保存设置",
            BS_PUSHBUTTON | WS_TABSTOP,
            0,
            ID_BTN_SAVE_SETTINGS,
        );
        c.btn_reset_settings = create_child(
            h,
            "BUTTON",
            "恢复默认",
            BS_PUSHBUTTON | WS_TABSTOP,
            0,
            ID_BTN_RESET_SETTINGS,
        );
        c.lbl_settings_status = create_child(
            h,
            "STATIC",
            "",
            SS_LEFT | SS_ENDELLIPSIS,
            0,
            ID_LBL_SETTINGS_STATUS,
        );

        // Populate static combos
        for (_, label) in DEFAULT_BITRATES {
            combo_add(c.combo_bitrate, label);
        }
        for zoom in DEFAULT_ZOOMS {
            combo_add(c.combo_zoom, &format!("{zoom:.2}x"));
        }
        for label in ["0°", "90°", "180°", "270°"] {
            combo_add(c.combo_rotate, label);
        }
        for label in ["等比例适应", "裁剪填充", "拉伸"] {
            combo_add(c.combo_scale_mode, label);
        }
        for (_, label) in EXPOSURE_OPTIONS {
            combo_add(c.combo_exposure, label);
        }
        for (_, label) in CONTRAST_OPTIONS {
            combo_add(c.combo_contrast, label);
        }
        for (_, label) in AUDIO_GAIN_OPTIONS {
            combo_add(c.combo_audio_gain, label);
        }
        for label in [
            "自动（优先 Windows 原生 Media Foundation）",
            "仅 Windows 原生 Media Foundation",
            "仅 FFmpeg 管道",
        ] {
            combo_add(c.combo_decoder, label);
        }

        self.apply_fonts();
        self.apply_layout();
        self.sync_controls_from_config(&self.engine.config());
        self.switch_tab(self.active_tab);
    }

    fn apply_fonts(&mut self) {
        let f = &self.fonts;
        let c = &mut self.controls;
        set_window_font(c.tab, f.regular);
        set_window_font(c.status_bar, f.small);
        for (id, hwnd) in c.all_by_id() {
            let font = match id {
                ID_T0_TITLE => f.title,
                ID_LBL_CAMERA_HDR | ID_LBL_TRANSFORM_HDR | ID_LBL_PREVIEW_HDR
                | ID_LBL_AUDIO_HDR | ID_LBL_SET_HDR | ID_LBL_PATHS_HDR | ID_BTN_START_STOP => {
                    f.bold
                }
                ID_T0_SUBTITLE
                | ID_LBL_WIFI_STATUS
                | ID_LBL_PREVIEW_HINT
                | ID_LBL_AUDIO_HINT
                | ID_LBL_LOG_STATUS
                | ID_LBL_SETTINGS_STATUS => f.small,
                ID_EDIT_LOGS => f.mono,
                _ => f.regular,
            };
            set_window_font(hwnd, font);
        }
        if let Some(p) = &mut c.preview {
            p.set_font(f.regular, self.dpi);
        }
    }

    fn apply_layout(&self) {
        let d = self.dpi;
        let c = &self.controls;
        place(c.tab, TAB_BAR.x, TAB_BAR.y, TAB_BAR.w, TAB_BAR.h, d);
        place(
            c.status_bar,
            STATUS_BAR.x,
            STATUS_BAR.y,
            STATUS_BAR.w,
            STATUS_BAR.h,
            d,
        );

        // Tab 0 — Status Card (12, 46, 896, 72)
        place(c.t0_title, 28, 56, 620, 26, d);
        place(c.t0_subtitle, 28, 86, 620, 22, d);
        place(c.btn_start_stop, 668, 66, 120, 34, d);
        place(c.btn_reconnect, 796, 66, 96, 34, d);

        // Tab 0 — Device & Wireless Card (12, 128, 896, 92)
        place(c.lbl_device, 28, 144, 56, 22, d);
        place_combo(c.combo_device, 88, 140, 280, 220, d);
        place(c.btn_refresh_dev, 378, 139, 96, 28, d);

        place(c.lbl_wireless, 28, 180, 74, 22, d);
        place(c.edit_wireless, 106, 177, 196, 25, d);
        place(c.btn_usb_to_wifi, 312, 176, 96, 28, d);
        place(c.btn_wifi_connect, 416, 176, 88, 28, d);
        place(c.btn_wifi_disconnect, 512, 176, 88, 28, d);
        place(c.lbl_wifi_status, 610, 178, 284, 26, d);

        // Tab 0 — Camera & Parameters Card (12, 230, 488, 316)
        place(c.lbl_camera_hdr, 28, 244, 260, 22, d);
        place(c.lbl_camera, 28, 274, 64, 22, d);
        place_combo(c.combo_camera, 96, 270, 274, 220, d);
        place(c.btn_refresh_cam, 380, 269, 104, 28, d);

        place(c.lbl_res, 28, 310, 64, 22, d);
        place_combo(c.combo_res, 96, 306, 132, 220, d);
        place(c.lbl_fps, 236, 310, 46, 22, d);
        place_combo(c.combo_fps, 284, 306, 70, 200, d);
        place(c.lbl_bitrate, 362, 310, 44, 22, d);
        place_combo(c.combo_bitrate, 408, 306, 76, 200, d);

        place(c.lbl_zoom, 28, 346, 64, 22, d);
        place_combo(c.combo_zoom, 96, 342, 86, 200, d);
        place(c.chk_high_speed, 196, 344, 96, 24, d);
        place(c.btn_apply_reconnect, 378, 341, 106, 30, d);

        place(c.lbl_transform_hdr, 28, 386, 380, 22, d);
        place(c.btn_zoom_out, 28, 414, 72, 26, d);
        place(c.btn_zoom_in, 108, 414, 72, 26, d);
        place(c.chk_torch, 198, 415, 84, 24, d);
        place(c.chk_mirror, 292, 415, 96, 24, d);

        place(c.lbl_rotate, 28, 456, 48, 22, d);
        place_combo(c.combo_rotate, 80, 452, 96, 180, d);
        place(c.lbl_scale_mode, 196, 456, 74, 22, d);
        place_combo(c.combo_scale_mode, 274, 452, 136, 180, d);

        place(c.lbl_exposure, 28, 496, 48, 22, d);
        place_combo(c.combo_exposure, 80, 492, 116, 200, d);
        place(c.lbl_contrast, 212, 496, 60, 22, d);
        place_combo(c.combo_contrast, 274, 492, 116, 200, d);

        // Tab 0 — Preview Card (512, 230, 396, 316)
        place(c.lbl_preview_hdr, 528, 244, 260, 22, d);
        place(c.chk_preview, 528, 270, 364, 24, d);
        if let Some(p) = &c.preview {
            place(p.hwnd, 528, 298, 364, 205, d); // exact 16:9!
        }
        place(c.lbl_preview_hint, 528, 508, 364, 32, d);

        // Tab 0 — Phone Microphone Card (12, 556, 896, 92)
        place(c.lbl_audio_hdr, 28, 566, 210, 22, d);
        place(c.lbl_audio_hint, 246, 568, 644, 20, d);
        place(c.chk_audio, 28, 600, 110, 24, d);
        place(c.lbl_audio_out, 144, 602, 74, 22, d);
        place_combo(c.combo_audio_out, 220, 598, 290, 220, d);
        place(c.btn_refresh_audio, 518, 597, 72, 28, d);
        place(c.lbl_audio_gain, 606, 602, 46, 22, d);
        place_combo(c.combo_audio_gain, 654, 598, 88, 180, d);
        place(c.chk_audio_muted, 758, 600, 68, 24, d);

        // Tab 1 — Diagnostics & Logs Card (12, 46, 896, 600)
        place(c.btn_run_diag, 28, 62, 124, 30, d);
        place(c.btn_clear_logs, 162, 62, 92, 30, d);
        place(c.btn_copy_logs, 264, 62, 92, 30, d);
        place(c.lbl_log_status, 370, 68, 520, 22, d);
        place(c.edit_logs, 28, 102, 864, CLIENT_H - 156, d);

        // Tab 2 — Settings Card (12, 46, 896, 536)
        place(c.lbl_set_hdr, 28, 64, 260, 24, d);
        place(c.lbl_decoder, 28, 102, 86, 22, d);
        place_combo(c.combo_decoder, 120, 98, 360, 180, d);
        place(c.chk_hw_decode, 28, 138, 620, 24, d);
        place(c.chk_auto_start, 28, 170, 380, 24, d);
        place(c.chk_auto_reconnect, 28, 202, 380, 24, d);
        place(c.chk_minimize_tray, 28, 234, 440, 24, d);
        place(c.chk_launch_startup, 28, 266, 380, 24, d);

        place(c.lbl_paths_hdr, 28, 322, 380, 24, d);
        place(c.lbl_adb_path, 28, 360, 176, 22, d);
        place(c.edit_adb_path, 210, 357, 670, 25, d);
        place(c.lbl_server_path, 28, 398, 176, 22, d);
        place(c.edit_server_path, 210, 395, 670, 25, d);
        place(c.lbl_ffmpeg_path, 28, 436, 176, 22, d);
        place(c.edit_ffmpeg_path, 210, 433, 670, 25, d);

        place(c.btn_save_settings, 28, 492, 116, 34, d);
        place(c.btn_reset_settings, 156, 492, 116, 34, d);
        place(c.lbl_settings_status, 288, 499, 590, 24, d);
    }

    fn sync_controls_from_config(&mut self, cfg: &AppConfig) {
        self.syncing = true;

        // Devices combo
        self.populate_devices_combo(cfg.device_serial.as_deref());

        // Wireless address
        set_window_text(
            self.controls.edit_wireless,
            cfg.wireless_address.as_deref().unwrap_or(""),
        );

        // Cameras combo
        self.populate_cameras_combo(&cfg.camera_id);

        // Audio outputs combo
        self.populate_audio_outputs_combo(cfg.audio_output_device.as_deref());

        // Resolutions & FPS
        self.populate_res_and_fps(cfg);

        let c = &mut self.controls;
        // Bitrate
        let br_idx = DEFAULT_BITRATES
            .iter()
            .position(|(v, _)| *v == cfg.bitrate)
            .unwrap_or(2);
        combo_set_selected_index(c.combo_bitrate, br_idx);

        // P2 Camera2 hardware controls
        let zoom_idx = DEFAULT_ZOOMS
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                ((**a) - cfg.camera_zoom)
                    .abs()
                    .total_cmp(&((**b) - cfg.camera_zoom).abs())
            })
            .map_or(1, |(i, _)| i);
        combo_set_selected_index(c.combo_zoom, zoom_idx);
        set_checkbox(c.chk_torch, cfg.camera_torch);
        set_checkbox(c.chk_high_speed, cfg.camera_high_speed);

        // Transform controls
        set_checkbox(c.chk_mirror, cfg.transform.mirror_horizontal);
        combo_set_selected_index(c.combo_rotate, rotation_to_index(cfg.transform.rotation));
        combo_set_selected_index(
            c.combo_scale_mode,
            scale_mode_to_index(cfg.transform.scale_mode),
        );
        combo_set_selected_index(
            c.combo_exposure,
            nearest_option_index(EXPOSURE_OPTIONS, cfg.transform.exposure_ev, 3),
        );
        combo_set_selected_index(
            c.combo_contrast,
            nearest_option_index(CONTRAST_OPTIONS, cfg.transform.contrast, 2),
        );

        // Phone microphone controls
        set_checkbox(c.chk_audio, cfg.audio);
        combo_set_selected_index(
            c.combo_audio_gain,
            nearest_option_index(AUDIO_GAIN_OPTIONS, cfg.audio_gain, 1),
        );
        set_checkbox(c.chk_audio_muted, cfg.audio_muted);

        // Preview checkbox
        set_checkbox(c.chk_preview, cfg.preview);
        if let Some(p) = &mut c.preview {
            p.set_enabled(cfg.preview);
        }

        // Settings tab
        combo_set_selected_index(c.combo_decoder, decoder_to_index(cfg.decoder_backend));
        set_checkbox(c.chk_hw_decode, cfg.hardware_decode);
        set_checkbox(c.chk_auto_start, cfg.auto_start_on_launch);
        set_checkbox(c.chk_auto_reconnect, cfg.auto_reconnect);
        set_checkbox(c.chk_minimize_tray, cfg.minimize_to_tray);
        let autostart = is_autostart_enabled().unwrap_or(cfg.launch_on_startup);
        set_checkbox(c.chk_launch_startup, autostart);
        set_window_text(
            c.edit_adb_path,
            cfg.adb_path
                .as_ref()
                .map_or("", |p| p.to_str().unwrap_or("")),
        );
        set_window_text(
            c.edit_server_path,
            cfg.scrcpy_server_path
                .as_ref()
                .map_or("", |p| p.to_str().unwrap_or("")),
        );
        set_window_text(
            c.edit_ffmpeg_path,
            cfg.ffmpeg_path
                .as_ref()
                .map_or("", |p| p.to_str().unwrap_or("")),
        );

        self.syncing = false;
    }

    fn populate_devices_combo(&self, preferred: Option<&str>) {
        let cb = self.controls.combo_device;
        combo_reset(cb);
        combo_add(cb, "自动选择首个在线设备");
        let mut selected = 0usize;
        for (i, d) in self.devices.iter().enumerate() {
            let tag = if d.state.is_ready() {
                "在线"
            } else {
                "未就绪"
            };
            combo_add(cb, &format!("{} · {tag}", d.display_label()));
            if preferred == Some(d.serial.as_str()) {
                selected = i + 1;
            }
        }
        if let Some(serial) = preferred
            && selected == 0
        {
            combo_add(cb, &format!("{serial} (已保存，离线)"));
            selected = self.devices.len() + 1;
        }
        combo_set_selected_index(cb, selected);
    }

    fn populate_cameras_combo(&self, current_id: &str) {
        let cb = self.controls.combo_camera;
        combo_reset(cb);
        let mut selected = None;
        for (i, cam) in self.cameras.iter().enumerate() {
            combo_add(cb, &cam.display_label());
            if cam.id == current_id {
                selected = Some(i);
            }
        }
        if self.cameras.is_empty() {
            combo_add(cb, &format!("摄像头 {current_id} (点击刷新获取列表)"));
            selected = Some(0);
        } else if selected.is_none() {
            combo_add(cb, &format!("摄像头 {current_id} (当前配置)"));
            selected = Some(self.cameras.len());
        }
        if let Some(idx) = selected {
            combo_set_selected_index(cb, idx);
        }
    }

    fn populate_audio_outputs_combo(&self, preferred: Option<&str>) {
        let cb = self.controls.combo_audio_out;
        combo_reset(cb);
        combo_add(cb, "系统默认输出");
        let mut selected = 0usize;
        for (i, dev) in self.audio_outputs.iter().enumerate() {
            combo_add(cb, &dev.display_label());
            if preferred == Some(dev.id.as_str()) {
                selected = i + 1;
            }
        }
        if let Some(id) = preferred
            && selected == 0
        {
            combo_add(cb, &format!("{id} (已保存，离线)"));
            selected = self.audio_outputs.len() + 1;
        }
        combo_set_selected_index(cb, selected);
    }

    fn selected_audio_output_id(&self) -> Option<String> {
        let idx = combo_selected_index(self.controls.combo_audio_out)?;
        if idx == 0 {
            return None;
        }
        self.audio_outputs
            .get(idx - 1)
            .map(|d| d.id.clone())
            .or_else(|| self.engine.config().audio_output_device)
    }

    fn populate_res_and_fps(&mut self, cfg: &AppConfig) {
        let mut res_list: Vec<(u32, u32)> = DEFAULT_RESOLUTIONS.to_vec();
        if let Some(cam) = self.cameras.iter().find(|c| c.id == cfg.camera_id) {
            for s in &cam.supported_sizes {
                if !res_list.contains(&(s.width, s.height)) && s.width >= 320 && s.height >= 240 {
                    res_list.push((s.width, s.height));
                }
            }
        }
        if !res_list.contains(&(cfg.width, cfg.height)) {
            res_list.insert(0, (cfg.width, cfg.height));
        }
        self.resolutions = res_list;
        combo_reset(self.controls.combo_res);
        let mut res_sel = 0;
        for (i, (w, h)) in self.resolutions.iter().enumerate() {
            combo_add(self.controls.combo_res, &format!("{w}x{h}"));
            if *w == cfg.width && *h == cfg.height {
                res_sel = i;
            }
        }
        combo_set_selected_index(self.controls.combo_res, res_sel);

        let mut fps_list: Vec<u32> = DEFAULT_FPS.to_vec();
        if let Some(cam) = self.cameras.iter().find(|c| c.id == cfg.camera_id) {
            for &f in &cam.supported_fps {
                if !fps_list.contains(&f) && f > 0 && f <= 240 {
                    fps_list.push(f);
                }
            }
            fps_list.sort_unstable();
        }
        if !fps_list.contains(&cfg.fps) {
            fps_list.push(cfg.fps);
            fps_list.sort_unstable();
        }
        self.fps_options = fps_list;
        combo_reset(self.controls.combo_fps);
        let fps_sel = self
            .fps_options
            .iter()
            .position(|&f| f == cfg.fps)
            .unwrap_or(0);
        for &f in &self.fps_options {
            combo_add(self.controls.combo_fps, &format!("{f}"));
        }
        combo_set_selected_index(self.controls.combo_fps, fps_sel);
    }

    fn selected_device_serial(&self) -> Option<String> {
        let idx = combo_selected_index(self.controls.combo_device)?;
        if idx == 0 {
            return None;
        }
        self.devices
            .get(idx - 1)
            .map(|d| d.serial.clone())
            .or_else(|| self.engine.config().device_serial)
    }

    fn selected_camera_id(&self) -> String {
        if let Some(idx) = combo_selected_index(self.controls.combo_camera)
            && let Some(cam) = self.cameras.get(idx)
        {
            return cam.id.clone();
        }
        self.engine.config().camera_id
    }

    fn read_capture_config(&self) -> AppConfig {
        let mut cfg = self.engine.config();
        cfg.device_serial = self.selected_device_serial();
        cfg.camera_id = self.selected_camera_id();
        if let Some(idx) = combo_selected_index(self.controls.combo_res)
            && let Some(&(w, h)) = self.resolutions.get(idx)
        {
            cfg.width = w;
            cfg.height = h;
        }
        if let Some(idx) = combo_selected_index(self.controls.combo_fps)
            && let Some(&fps) = self.fps_options.get(idx)
        {
            cfg.fps = fps;
        }
        if let Some(idx) = combo_selected_index(self.controls.combo_bitrate)
            && let Some(&(br, _)) = DEFAULT_BITRATES.get(idx)
        {
            cfg.bitrate = br;
        }
        if let Some(idx) = combo_selected_index(self.controls.combo_zoom)
            && let Some(&zoom) = DEFAULT_ZOOMS.get(idx)
        {
            cfg.camera_zoom = zoom;
        }
        cfg.camera_torch = is_checkbox_checked(self.controls.chk_torch);
        cfg.camera_high_speed = is_checkbox_checked(self.controls.chk_high_speed);
        cfg.audio = is_checkbox_checked(self.controls.chk_audio);
        cfg.audio_output_device = self.selected_audio_output_id();
        if let Some(idx) = combo_selected_index(self.controls.combo_audio_gain)
            && let Some(&(gain, _)) = AUDIO_GAIN_OPTIONS.get(idx)
        {
            cfg.audio_gain = gain;
        }
        cfg.audio_muted = is_checkbox_checked(self.controls.chk_audio_muted);
        cfg.transform = self.read_transform();
        cfg.preview = is_checkbox_checked(self.controls.chk_preview);
        cfg
    }

    fn read_transform(&self) -> TransformConfig {
        let current = self.engine.config().transform;
        TransformConfig {
            mirror_horizontal: is_checkbox_checked(self.controls.chk_mirror),
            rotation: combo_selected_index(self.controls.combo_rotate)
                .map_or(Rotation::Deg0, rotation_from_index),
            scale_mode: combo_selected_index(self.controls.combo_scale_mode)
                .map_or(ScaleMode::Fit, scale_mode_from_index),
            exposure_ev: combo_selected_index(self.controls.combo_exposure)
                .and_then(|idx| EXPOSURE_OPTIONS.get(idx))
                .map_or(current.exposure_ev, |&(ev, _)| ev),
            contrast: combo_selected_index(self.controls.combo_contrast)
                .and_then(|idx| CONTRAST_OPTIONS.get(idx))
                .map_or(current.contrast, |&(c, _)| c),
        }
    }

    fn switch_tab(&mut self, tab: usize) {
        self.active_tab = tab.min(2);
        // SAFETY: Select tab index programmatically.
        unsafe {
            SendMessageW(
                self.controls.tab,
                TCM_SETCURSEL,
                self.active_tab as WPARAM,
                0,
            );
        }
        for (id, hwnd) in self.controls.all_by_id() {
            if let Some(owner) = tab_of_control(id) {
                set_visible(hwnd, owner == self.active_tab);
            }
        }
        if self.active_tab == 1 {
            self.refresh_logs_view();
        }
        self.sync_timers();
        // SAFETY: Repaint card backgrounds for the newly active tab.
        unsafe {
            InvalidateRect(self.hwnd, null(), 0);
        }
    }

    fn sync_timers(&mut self) {
        let show_active = self.visible && !self.minimized && !self.is_quitting;
        let preview_on = show_active
            && self.active_tab == 0
            && is_checkbox_checked(self.controls.chk_preview)
            && self.engine.config().preview;

        self.engine.set_preview_active(preview_on);
        let preview_checked = is_checkbox_checked(self.controls.chk_preview);
        if let Some(p) = &mut self.controls.preview {
            p.set_enabled(preview_checked);
        }

        // SAFETY: Standard Win32 timer management owned by self.hwnd.
        unsafe {
            if show_active {
                SetTimer(self.hwnd, TIMER_STATUS, STATUS_INTERVAL_MS, None);
            } else {
                KillTimer(self.hwnd, TIMER_STATUS);
            }
            if preview_on {
                SetTimer(self.hwnd, TIMER_PREVIEW, PREVIEW_INTERVAL_MS, None);
            } else {
                KillTimer(self.hwnd, TIMER_PREVIEW);
            }
        }
    }

    fn show_window(&mut self, open_settings: bool) {
        self.visible = true;
        self.minimized = false;
        if open_settings {
            self.switch_tab(2);
        }
        // SAFETY: Restore and bring main window to foreground.
        unsafe {
            ShowWindow(self.hwnd, SW_RESTORE);
            ShowWindow(self.hwnd, SW_SHOW);
            SetForegroundWindow(self.hwnd);
        }
        self.refresh_status();
        self.sync_timers();
    }

    fn hide_to_tray(&mut self) {
        self.visible = false;
        self.sync_timers();
        // SAFETY: Hide main window while keeping process & BridgeEngine active.
        unsafe {
            ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    fn refresh_status(&mut self) {
        let status = self.engine.status();
        let label = status.state.zh_label();
        self.status_color = match status.state {
            PipelineState::Running { .. } => COLOR_SUCCESS,
            PipelineState::Starting | PipelineState::Reconnecting { .. } => COLOR_WARNING,
            PipelineState::Error { .. } => COLOR_DANGER,
            PipelineState::Stopped => COLOR_TEXT_PRIMARY,
        };
        set_window_text(self.controls.t0_title, &label);
        // SAFETY: Repaint title text color.
        unsafe {
            InvalidateRect(self.controls.t0_title, null(), 0);
        }

        let decoder_label =
            status
                .active_decoder
                .clone()
                .unwrap_or_else(|| match status.config.decoder_backend {
                    DecoderBackend::Auto => "自动（优先 Media Foundation）".into(),
                    DecoderBackend::MediaFoundation => "Windows Media Foundation".into(),
                    DecoderBackend::Ffmpeg => "FFmpeg 管道".into(),
                });
        let vcam_label = if status.vcam_installed {
            "OBS 虚拟摄像头：已注册"
        } else {
            "OBS 虚拟摄像头：未注册！"
        };
        set_window_text(
            self.controls.t0_subtitle,
            &format!("解码器：{decoder_label}  ·  {vcam_label}"),
        );

        let btn_label = if status.state.is_active() {
            "停止摄像头"
        } else {
            "启动摄像头"
        };
        set_window_text(self.controls.btn_start_stop, btn_label);

        set_window_text(
            self.controls.status_bar,
            &format_status_bar(&status.state, &self.engine),
        );

        if self.active_tab == 1 {
            self.refresh_logs_view();
        }
    }

    fn refresh_logs_view(&mut self) {
        let mut text = String::new();
        if let Some(diag) = &self.last_diag_text {
            text.push_str(diag);
            text.push_str("\r\n\r\n──────── 运行日志 ────────\r\n");
        }
        let entries = self.engine.logs().snapshot();
        if entries.is_empty() {
            text.push_str("（暂无日志）");
        } else {
            for (i, entry) in entries.iter().enumerate() {
                if i > 0 {
                    text.push_str("\r\n");
                }
                text.push_str(&format_log_entry(entry));
            }
        }
        if text != self.last_log_text {
            self.last_log_text = text;
            set_window_text(self.controls.edit_logs, &self.last_log_text);
        }
    }

    fn save_config_silent(&self, cfg: &AppConfig) {
        if let Err(e) = cfg.save_to_path(&AppConfig::default_config_path()) {
            self.engine.logs().warn(format!("保存配置失败：{e}"));
        }
    }

    fn set_wifi_status(&mut self, text: &str, color: COLORREF) {
        self.wifi_status_color = color;
        set_window_text(self.controls.lbl_wifi_status, text);
        // SAFETY: Repaint label with new status color.
        unsafe {
            InvalidateRect(self.controls.lbl_wifi_status, null(), 0);
        }
    }

    fn set_settings_status(&mut self, text: &str, color: COLORREF) {
        self.settings_status_color = color;
        set_window_text(self.controls.lbl_settings_status, text);
        // SAFETY: Repaint label with new status color.
        unsafe {
            InvalidateRect(self.controls.lbl_settings_status, null(), 0);
        }
    }

    fn trigger_refresh_devices(&mut self) {
        let engine = self.engine.clone();
        let tx = self.event_tx.clone();
        let hwnd_raw = self.hwnd as isize;
        let quitting = self.quitting.clone();
        set_window_text(self.controls.btn_refresh_dev, "刷新中…");
        let _ = thread::Builder::new()
            .name("cambridge-dev-list".into())
            .spawn(move || {
                let result = engine
                    .list_devices_cancellable(Some(&quitting))
                    .map_err(|e| e.to_string());
                post_event(hwnd_raw, &tx, UiEvent::DevicesReady(result));
            });
    }

    fn trigger_refresh_cameras(&mut self) {
        let engine = self.engine.clone();
        let tx = self.event_tx.clone();
        let hwnd_raw = self.hwnd as isize;
        let serial = self.selected_device_serial();
        let quitting = self.quitting.clone();
        set_window_text(self.controls.btn_refresh_cam, "刷新中…");
        let _ = thread::Builder::new()
            .name("cambridge-cam-list".into())
            .spawn(move || {
                let result = engine
                    .list_cameras_cancellable(serial.as_deref(), Some(&quitting))
                    .map_err(|e| e.to_string());
                post_event(hwnd_raw, &tx, UiEvent::CamerasReady(result));
            });
    }

    fn trigger_refresh_audio_outputs(&mut self) {
        let engine = self.engine.clone();
        let tx = self.event_tx.clone();
        let hwnd_raw = self.hwnd as isize;
        set_window_text(self.controls.btn_refresh_audio, "刷新中");
        let _ = thread::Builder::new()
            .name("cambridge-audio-list".into())
            .spawn(move || {
                let result = engine.list_audio_outputs().map_err(|e| e.to_string());
                post_event(hwnd_raw, &tx, UiEvent::AudioOutputsReady(result));
            });
    }

    fn trigger_run_diagnostics(&mut self) {
        let cfg = self.engine.config();
        let tx = self.event_tx.clone();
        let hwnd_raw = self.hwnd as isize;
        let quitting = self.quitting.clone();
        set_window_text(self.controls.lbl_log_status, "正在运行环境诊断…");
        let _ = thread::Builder::new()
            .name("cambridge-diag".into())
            .spawn(move || {
                let report = run_diagnostics_cancellable(&cfg, Some(&quitting));
                post_event(hwnd_raw, &tx, UiEvent::DiagnosticsReady(report));
            });
    }

    fn trigger_wireless(&mut self, action: WirelessAction) {
        let target = get_window_text(self.controls.edit_wireless)
            .trim()
            .to_string();
        let serial = self.selected_device_serial();
        if matches!(action, WirelessAction::Connect | WirelessAction::Disconnect)
            && target.is_empty()
        {
            self.set_wifi_status("请输入无线 ADB 地址（如 192.168.1.50:5555）", COLOR_WARNING);
            return;
        }
        let msg = match action {
            WirelessAction::EnableFromUsb => "正在通过 USB 开启无线调试…",
            WirelessAction::Connect => "正在连接无线 ADB…",
            WirelessAction::Disconnect => "正在断开无线 ADB…",
        };
        self.set_wifi_status(msg, COLOR_WARNING);
        let engine = self.engine.clone();
        let tx = self.event_tx.clone();
        let hwnd_raw = self.hwnd as isize;
        let _ = thread::Builder::new()
            .name("cambridge-wifi".into())
            .spawn(move || {
                let result = match action {
                    WirelessAction::EnableFromUsb => engine
                        .enable_wireless_from_usb(serial.as_deref(), 5555)
                        .map_err(|e| e.to_string()),
                    WirelessAction::Connect => {
                        engine.connect_wireless(&target).map_err(|e| e.to_string())
                    }
                    WirelessAction::Disconnect => engine
                        .disconnect_wireless(&target)
                        .map(|()| target.clone())
                        .map_err(|e| e.to_string()),
                };
                post_event(
                    hwnd_raw,
                    &tx,
                    UiEvent::WirelessReady {
                        action,
                        target,
                        result,
                    },
                );
            });
    }

    fn handle_command(&mut self, id: u16, notify: u16) {
        if self.syncing {
            return;
        }
        match id {
            ID_BTN_START_STOP => {
                if self.engine.state().is_active() {
                    self.wanted.store(false, Release);
                    self.engine.stop();
                } else {
                    let cfg = self.read_capture_config();
                    if let Err(e) = self.engine.set_config(cfg.clone()) {
                        self.engine.logs().error(e.to_string());
                    } else {
                        self.save_config_silent(&cfg);
                        self.wanted.store(true, Release);
                        if let Err(e) = self.engine.start() {
                            self.engine.logs().error(e.to_string());
                        }
                    }
                }
                self.refresh_status();
            }
            ID_BTN_RECONNECT => {
                self.wanted.store(true, Release);
                if let Err(e) = self.engine.reconnect() {
                    self.engine.logs().error(e.to_string());
                }
                self.refresh_status();
            }
            ID_BTN_REFRESH_DEV => {
                self.trigger_refresh_devices();
                self.trigger_refresh_audio_outputs();
            }
            ID_BTN_REFRESH_CAM => self.trigger_refresh_cameras(),
            ID_BTN_REFRESH_AUDIO => self.trigger_refresh_audio_outputs(),
            ID_BTN_USB_TO_WIFI => self.trigger_wireless(WirelessAction::EnableFromUsb),
            ID_BTN_WIFI_CONNECT => self.trigger_wireless(WirelessAction::Connect),
            ID_BTN_WIFI_DISCONNECT => self.trigger_wireless(WirelessAction::Disconnect),
            ID_COMBO_DEVICE if notify == CBN_SELCHANGE as u16 => {
                let mut cfg = self.engine.config();
                cfg.device_serial = self.selected_device_serial();
                if self.engine.set_config(cfg.clone()).is_ok() {
                    self.save_config_silent(&cfg);
                }
            }
            ID_COMBO_CAMERA if notify == CBN_SELCHANGE as u16 => {
                let mut cfg = self.engine.config();
                cfg.camera_id = self.selected_camera_id();
                self.populate_res_and_fps(&cfg);
            }
            ID_BTN_APPLY_RECONNECT => {
                let cfg = self.read_capture_config();
                if let Err(e) = self.engine.set_config(cfg.clone()) {
                    self.engine.logs().error(format!("应用参数失败：{e}"));
                } else {
                    self.save_config_silent(&cfg);
                    self.engine.logs().info("已应用摄像头参数");
                    if self.engine.state().is_active() || self.wanted.load(Acquire) {
                        self.wanted.store(true, Release);
                        if let Err(e) = self.engine.reconnect() {
                            self.engine.logs().error(e.to_string());
                        }
                    }
                }
                self.refresh_status();
            }
            ID_BTN_ZOOM_OUT => {
                if self.engine.state().is_active() {
                    self.engine.zoom_out_live();
                } else {
                    self.engine
                        .logs()
                        .info("当前未推流，启动摄像头后可使用实时变焦");
                }
            }
            ID_BTN_ZOOM_IN => {
                if self.engine.state().is_active() {
                    self.engine.zoom_in_live();
                } else {
                    self.engine
                        .logs()
                        .info("当前未推流，启动摄像头后可使用实时变焦");
                }
            }
            ID_CHK_TORCH => {
                let enabled = is_checkbox_checked(self.controls.chk_torch);
                self.engine.set_torch_live(enabled);
                self.save_config_silent(&self.engine.config());
            }
            ID_CHK_MIRROR => self.apply_live_transform(),
            ID_COMBO_ROTATE | ID_COMBO_SCALE_MODE | ID_COMBO_EXPOSURE | ID_COMBO_CONTRAST
                if notify == CBN_SELCHANGE as u16 =>
            {
                self.apply_live_transform();
            }
            ID_CHK_AUDIO => {
                let enabled = is_checkbox_checked(self.controls.chk_audio);
                let mut cfg = self.engine.config();
                cfg.audio = enabled;
                if self.engine.set_config(cfg.clone()).is_ok() {
                    self.save_config_silent(&cfg);
                    if self.engine.state().is_active() {
                        self.engine
                            .logs()
                            .info("已切换手机麦克风开关，点击「重新连接」或「应用并重连」后生效");
                    }
                }
            }
            ID_COMBO_AUDIO_OUT if notify == CBN_SELCHANGE as u16 => {
                let mut cfg = self.engine.config();
                cfg.audio_output_device = self.selected_audio_output_id();
                if self.engine.set_config(cfg.clone()).is_ok() {
                    self.save_config_silent(&cfg);
                    if self.engine.state().is_active() {
                        self.engine
                            .logs()
                            .info("已更新音频输出设备，点击「重新连接」或「应用并重连」后生效");
                    }
                }
            }
            ID_COMBO_AUDIO_GAIN if notify == CBN_SELCHANGE as u16 => {
                if let Some(idx) = combo_selected_index(self.controls.combo_audio_gain)
                    && let Some(&(gain, _)) = AUDIO_GAIN_OPTIONS.get(idx)
                {
                    self.engine.set_audio_gain_live(gain);
                    self.save_config_silent(&self.engine.config());
                }
            }
            ID_CHK_AUDIO_MUTED => {
                let muted = is_checkbox_checked(self.controls.chk_audio_muted);
                self.engine.set_audio_muted_live(muted);
                self.save_config_silent(&self.engine.config());
            }
            ID_CHK_PREVIEW => {
                let enabled = is_checkbox_checked(self.controls.chk_preview);
                let mut cfg = self.engine.config();
                cfg.preview = enabled;
                if self.engine.set_config(cfg.clone()).is_ok() {
                    self.save_config_silent(&cfg);
                }
                if let Some(p) = &mut self.controls.preview {
                    p.set_enabled(enabled);
                }
                self.sync_timers();
            }
            ID_BTN_RUN_DIAG => self.trigger_run_diagnostics(),
            ID_BTN_CLEAR_LOGS => {
                self.last_diag_text = None;
                self.engine.logs().clear();
                self.refresh_logs_view();
                set_window_text(self.controls.lbl_log_status, "日志已清空");
            }
            ID_BTN_COPY_LOGS => match set_clipboard_text(self.hwnd, &self.last_log_text) {
                Ok(()) => set_window_text(self.controls.lbl_log_status, "已复制到剪贴板"),
                Err(e) => set_window_text(self.controls.lbl_log_status, &format!("复制失败：{e}")),
            },
            ID_BTN_SAVE_SETTINGS => self.save_settings_tab(),
            ID_BTN_RESET_SETTINGS => {
                let defaults = AppConfig::default();
                self.sync_controls_from_config(&defaults);
                self.set_settings_status("已恢复为默认值，点击「保存设置」生效", COLOR_WARNING);
            }
            _ => {}
        }
    }

    fn apply_live_transform(&self) {
        let transform = self.read_transform();
        self.engine.update_transform(transform);
        self.save_config_silent(&self.engine.config());
    }

    fn save_settings_tab(&mut self) {
        let mut cfg = self.engine.config();
        let c = &self.controls;
        cfg.decoder_backend =
            combo_selected_index(c.combo_decoder).map_or(DecoderBackend::Auto, decoder_from_index);
        cfg.hardware_decode = is_checkbox_checked(c.chk_hw_decode);
        cfg.auto_start_on_launch = is_checkbox_checked(c.chk_auto_start);
        cfg.auto_reconnect = is_checkbox_checked(c.chk_auto_reconnect);
        cfg.minimize_to_tray = is_checkbox_checked(c.chk_minimize_tray);
        cfg.launch_on_startup = is_checkbox_checked(c.chk_launch_startup);
        cfg.adb_path = parse_optional_path(&get_window_text(c.edit_adb_path));
        cfg.scrcpy_server_path = parse_optional_path(&get_window_text(c.edit_server_path));
        cfg.ffmpeg_path = parse_optional_path(&get_window_text(c.edit_ffmpeg_path));

        if let Err(e) = self.engine.set_config(cfg.clone()) {
            self.set_settings_status(&format!("配置无效：{e}"), COLOR_DANGER);
            return;
        }
        if let Err(e) = cfg.save_to_path(&AppConfig::default_config_path()) {
            self.set_settings_status(&format!("保存失败：{e}"), COLOR_DANGER);
            return;
        }
        if let Err(e) = set_autostart_enabled(cfg.launch_on_startup) {
            self.set_settings_status(
                &format!("设置已保存，但更新开机自启动失败：{e}"),
                COLOR_WARNING,
            );
            return;
        }
        let _ = self.usb_refresh_tx.try_send(());
        self.set_settings_status(
            "设置已保存（解码引擎更改将在下次连接或点击「重新连接」后生效）",
            COLOR_SUCCESS,
        );
        self.refresh_status();
    }

    fn drain_events(&mut self) {
        while let Ok(event) = self.event_rx.try_recv() {
            match event {
                UiEvent::Command(cmd) => match cmd {
                    IpcCommand::ShowWindow => self.show_window(false),
                    IpcCommand::OpenSettings => self.show_window(true),
                    IpcCommand::Start => {
                        self.wanted.store(true, Release);
                        if let Err(e) = self.engine.start() {
                            self.engine.logs().error(e.to_string());
                        }
                        self.refresh_status();
                    }
                    IpcCommand::Reconnect => {
                        self.wanted.store(true, Release);
                        if let Err(e) = self.engine.reconnect() {
                            self.engine.logs().error(e.to_string());
                        }
                        self.refresh_status();
                    }
                    IpcCommand::Stop => {
                        self.wanted.store(false, Release);
                        self.engine.stop();
                        self.refresh_status();
                    }
                    IpcCommand::Quit => {
                        self.is_quitting = true;
                        self.quitting.store(true, Release);
                        // SAFETY: Trigger clean shutdown via WM_DESTROY.
                        unsafe {
                            DestroyWindow(self.hwnd);
                        }
                        return;
                    }
                    _ => {}
                },
                UiEvent::ConfigApplied => {
                    self.sync_controls_from_config(&self.engine.config());
                    self.refresh_status();
                    self.sync_timers();
                }
                UiEvent::DevicesReady(res) => {
                    set_window_text(self.controls.btn_refresh_dev, "刷新设备");
                    match res {
                        Ok(list) => {
                            let count = list.len();
                            self.devices = list;
                            let saved = self.engine.config().device_serial;
                            self.populate_devices_combo(saved.as_deref());
                            self.engine
                                .logs()
                                .info(format!("已发现 {count} 台安卓设备"));
                        }
                        Err(e) => {
                            self.engine.logs().warn(format!("刷新设备失败：{e}"));
                        }
                    }
                }
                UiEvent::CamerasReady(res) => {
                    set_window_text(self.controls.btn_refresh_cam, "刷新摄像头");
                    match res {
                        Ok(list) => {
                            let count = list.len();
                            self.cameras = list;
                            let cfg = self.engine.config();
                            self.populate_cameras_combo(&cfg.camera_id);
                            self.populate_res_and_fps(&cfg);
                            self.engine.logs().info(format!("已发现 {count} 个摄像头"));
                        }
                        Err(e) => {
                            self.engine.logs().warn(format!("刷新摄像头失败：{e}"));
                        }
                    }
                }
                UiEvent::AudioOutputsReady(res) => {
                    set_window_text(self.controls.btn_refresh_audio, "刷新");
                    match res {
                        Ok(list) => {
                            let count = list.len();
                            self.audio_outputs = list;
                            let saved = self.engine.config().audio_output_device;
                            self.populate_audio_outputs_combo(saved.as_deref());
                            self.engine
                                .logs()
                                .info(format!("已发现 {count} 个音频输出设备"));
                        }
                        Err(e) => {
                            self.engine
                                .logs()
                                .warn(format!("刷新音频输出设备失败：{e}"));
                        }
                    }
                }
                UiEvent::DiagnosticsReady(report) => {
                    let has_err = report.has_errors();
                    self.last_diag_text = Some(format_diagnostics_report(&report));
                    set_window_text(
                        self.controls.lbl_log_status,
                        if has_err {
                            "诊断完成：发现需要处理的错误项"
                        } else {
                            "诊断完成：环境正常"
                        },
                    );
                    self.refresh_logs_view();
                }
                UiEvent::WirelessReady {
                    action,
                    target,
                    result,
                } => match result {
                    Ok(addr) => match action {
                        WirelessAction::EnableFromUsb | WirelessAction::Connect => {
                            set_window_text(self.controls.edit_wireless, &addr);
                            let mut cfg = self.engine.config();
                            cfg.wireless_address = Some(addr.clone());
                            if self.engine.set_config(cfg.clone()).is_ok() {
                                self.save_config_silent(&cfg);
                            }
                            self.set_wifi_status(
                                &format!("已连接：{addr}，正在刷新设备…"),
                                COLOR_SUCCESS,
                            );
                            self.trigger_refresh_devices();
                        }
                        WirelessAction::Disconnect => {
                            self.set_wifi_status(&format!("已断开：{target}"), COLOR_TEXT_MUTED);
                            self.trigger_refresh_devices();
                        }
                    },
                    Err(e) => {
                        self.set_wifi_status(&format!("失败：{e}"), COLOR_DANGER);
                        self.engine.logs().warn(format!("无线 ADB 操作失败：{e}"));
                    }
                },
            }
        }
    }
}

unsafe extern "system" fn main_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppState };
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let state = unsafe { &mut *ptr };

    match msg {
        WM_APP_EVENT => {
            state.drain_events();
            0
        }
        WM_TIMER => {
            match wparam {
                TIMER_STATUS => {
                    if state.visible && !state.minimized {
                        state.refresh_status();
                    }
                }
                TIMER_PREVIEW => {
                    if state.visible
                        && !state.minimized
                        && state.active_tab == 0
                        && let Some(frame) = state.engine.take_preview_frame()
                        && let Some(preview) = &mut state.controls.preview
                    {
                        preview.update_frame(&frame);
                    }
                }
                _ => {}
            }
            0
        }
        WM_COMMAND => {
            let id = (wparam & 0xFFFF) as u16;
            let notify = ((wparam >> 16) & 0xFFFF) as u16;
            state.handle_command(id, notify);
            0
        }
        WM_NOTIFY => {
            // SAFETY: `lparam` points to NMHDR for WM_NOTIFY.
            let hdr = unsafe { &*(lparam as *const NMHDR) };
            if hdr.idFrom == ID_TAB as usize && hdr.code == TCN_SELCHANGE {
                let idx = unsafe { SendMessageW(state.controls.tab, TCM_GETCURSEL, 0, 0) };
                if idx >= 0 {
                    state.switch_tab(idx as usize);
                }
            }
            0
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
            let hdc: HDC = unsafe { BeginPaint(hwnd, &mut ps) };
            let mut rc = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            unsafe {
                GetClientRect(hwnd, &mut rc);
                FillRect(hdc, &rc, state.theme.canvas_bg);
            }
            for card in cards_for_tab(state.active_tab) {
                let rect = card.to_rect(state.dpi);
                draw_card(hdc, &rect, &state.theme, state.dpi);
            }
            unsafe {
                EndPaint(hwnd, &ps);
            }
            0
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
            let hdc = wparam as HDC;
            let ctrl = lparam as HWND;
            let id =
                unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetDlgCtrlID(ctrl) } as u16;
            let (bg_color, brush) = if is_canvas_control(id) {
                (COLOR_CANVAS_BG, state.theme.canvas_bg)
            } else {
                (COLOR_CARD_BG, state.theme.card_bg)
            };
            let text_color = match id {
                ID_T0_TITLE => state.status_color,
                ID_LBL_CAMERA_HDR | ID_LBL_TRANSFORM_HDR | ID_LBL_PREVIEW_HDR
                | ID_LBL_AUDIO_HDR | ID_LBL_SET_HDR | ID_LBL_PATHS_HDR => COLOR_ACCENT,
                ID_LBL_WIFI_STATUS => state.wifi_status_color,
                ID_LBL_SETTINGS_STATUS => state.settings_status_color,
                ID_T0_SUBTITLE | ID_LBL_PREVIEW_HINT | ID_LBL_AUDIO_HINT | ID_LBL_LOG_STATUS
                | ID_STATUS_BAR => COLOR_TEXT_MUTED,
                _ => COLOR_TEXT_PRIMARY,
            };
            unsafe {
                SetBkMode(hdc, TRANSPARENT as i32);
                SetBkColor(hdc, bg_color);
                SetTextColor(hdc, text_color);
            }
            brush as LRESULT
        }
        WM_CTLCOLOREDIT => {
            let hdc = wparam as HDC;
            unsafe {
                SetBkColor(hdc, COLOR_CARD_BG);
                SetTextColor(hdc, COLOR_TEXT_PRIMARY);
            }
            state.theme.card_bg as LRESULT
        }
        WM_SIZE => {
            if wparam == SIZE_MINIMIZED {
                state.minimized = true;
                state.sync_timers();
            } else if wparam == 0 {
                // SIZE_RESTORED
                state.minimized = false;
                state.sync_timers();
            }
            0
        }
        WM_DPICHANGED => {
            let new_dpi = (wparam & 0xFFFF) as u32;
            if new_dpi >= 48 {
                state.dpi = new_dpi;
                state.fonts = FontSet::for_dpi(new_dpi);
                state.apply_fonts();
                state.apply_layout();
                let suggested = unsafe { &*(lparam as *const RECT) };
                unsafe {
                    SetWindowPos(
                        hwnd,
                        null_mut(),
                        suggested.left,
                        suggested.top,
                        suggested.right - suggested.left,
                        suggested.bottom - suggested.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                    InvalidateRect(hwnd, null(), 0);
                }
            }
            0
        }
        WM_CLOSE => {
            if !state.is_quitting && state.engine.config().minimize_to_tray {
                state.hide_to_tray();
                0
            } else {
                state.is_quitting = true;
                state.quitting.store(true, Release);
                unsafe {
                    DestroyWindow(hwnd);
                }
                0
            }
        }
        WM_DESTROY => {
            state.is_quitting = true;
            state.quitting.store(true, Release);
            state.engine.set_preview_active(false);
            state.engine.request_stop();
            unsafe {
                KillTimer(hwnd, TIMER_STATUS);
                KillTimer(hwnd, TIMER_PREVIEW);
                PostQuitMessage(0);
            }
            0
        }
        WM_NCDESTROY => {
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn create_main_window(title: &str) -> Result<HWND> {
    let class = wide(MAIN_CLASS);
    let caption = wide(title);
    // SAFETY: Registers main window class and creates centered window scaled to system DPI.
    unsafe {
        let hinst = GetModuleHandleW(null());
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(main_wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: null_mut(),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: class.as_ptr(),
        };
        RegisterClassW(&wc);

        let initial_dpi = GetDpiForWindow(null_mut());
        let dpi = if initial_dpi >= 48 { initial_dpi } else { 96 };
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: scale(CLIENT_W, dpi),
            bottom: scale(CLIENT_H, dpi),
        };
        AdjustWindowRectEx(&mut rect, MAIN_STYLE, 0, 0);
        let win_w = rect.right - rect.left;
        let win_h = rect.bottom - rect.top;
        let screen_w = GetSystemMetrics(SM_CXSCREEN);
        let screen_h = GetSystemMetrics(SM_CYSCREEN);
        let x = ((screen_w - win_w) / 2).max(0);
        let y = ((screen_h - win_h) / 2).max(0);

        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            caption.as_ptr(),
            MAIN_STYLE,
            x,
            y,
            win_w,
            win_h,
            null_mut(),
            null_mut(),
            hinst,
            null(),
        );
        if hwnd.is_null() {
            bail!("无法创建 Win32 主窗口");
        }
        // Re-adjust for the exact monitor DPI the window landed on.
        let win_dpi = GetDpiForWindow(hwnd);
        if win_dpi >= 48 && win_dpi != dpi {
            let mut r = RECT {
                left: 0,
                top: 0,
                right: scale(CLIENT_W, win_dpi),
                bottom: scale(CLIENT_H, win_dpi),
            };
            AdjustWindowRectEx(&mut r, MAIN_STYLE, 0, 0);
            let nw = r.right - r.left;
            let nh = r.bottom - r.top;
            SetWindowPos(
                hwnd,
                null_mut(),
                ((screen_w - nw) / 2).max(0),
                ((screen_h - nh) / 2).max(0),
                nw,
                nh,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        Ok(hwnd)
    }
}

/// Runs the single-process pure Win32 desktop application + integrated system tray.
pub fn run_app(engine: Arc<BridgeEngine>, start: bool, show_ui: bool) -> Result<()> {
    init_dpi_awareness();
    let _actctx = ActivationContext::activate();

    let hwnd = create_main_window(TITLE)?;
    apply_window_dwm_style(hwnd);

    let (rgba, icon_w, icon_h) = crate::icon::rgba();
    let _owned_icon: Option<OwnedIcon> = create_hicon_from_rgba(&rgba, icon_w, icon_h);
    if let Some(icon) = &_owned_icon {
        // SAFETY: ICON_BIG and ICON_SMALL receive our owned HICON kept alive for the loop.
        unsafe {
            SendMessageW(hwnd, WM_SETICON, ICON_BIG as WPARAM, icon.0 as LPARAM);
            SendMessageW(hwnd, WM_SETICON, ICON_SMALL as WPARAM, icon.0 as LPARAM);
        }
    }

    let tray = create_tray()?;
    let dpi = {
        let d = unsafe { GetDpiForWindow(hwnd) };
        if d >= 48 { d } else { 96 }
    };

    let (event_tx, event_rx) = unbounded();
    let (usb_refresh_tx, usb_refresh_rx) = bounded(1);
    let quitting = Arc::new(AtomicBool::new(false));
    let wanted = Arc::new(AtomicBool::new(start));

    let mut app_state = Box::new(AppState {
        hwnd,
        engine: engine.clone(),
        quitting: quitting.clone(),
        wanted: wanted.clone(),
        event_tx: event_tx.clone(),
        event_rx,
        usb_refresh_tx: usb_refresh_tx.clone(),
        dpi,
        fonts: FontSet::for_dpi(dpi),
        theme: Theme::new(),
        controls: Controls::default(),
        active_tab: 0,
        visible: show_ui,
        minimized: false,
        syncing: false,
        is_quitting: false,
        devices: Vec::new(),
        cameras: Vec::new(),
        audio_outputs: Vec::new(),
        resolutions: DEFAULT_RESOLUTIONS.to_vec(),
        fps_options: DEFAULT_FPS.to_vec(),
        last_diag_text: None,
        last_log_text: String::new(),
        status_color: COLOR_TEXT_PRIMARY,
        wifi_status_color: COLOR_TEXT_MUTED,
        settings_status_color: COLOR_TEXT_MUTED,
    });
    app_state.build_controls();
    app_state.refresh_status();

    let state_ptr = (&mut *app_state) as *mut AppState;
    // SAFETY: `app_state` lives on this stack frame until after the message loop exits and
    // WM_NCDESTROY clears GWLP_USERDATA.
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
    }

    let hwnd_raw = hwnd as isize;

    // IPC server directly wired to BridgeEngine + main HWND events.
    let ipc_engine = engine.clone();
    let ipc_tx = event_tx.clone();
    let ipc_refresh = usb_refresh_tx.clone();
    let ipc_quitting = quitting.clone();
    let mut server = IpcServer::start(move |cmd| match cmd {
        IpcCommand::Status => {
            let status = ipc_engine.status();
            IpcResponse::with_status(status.state.zh_label(), status)
        }
        IpcCommand::GetLogs => {
            let mut resp = IpcResponse::ok("已获取日志");
            resp.logs = Some(ipc_engine.logs().snapshot());
            resp
        }
        IpcCommand::ClearLogs => {
            ipc_engine.logs().clear();
            IpcResponse::ok("日志已清空")
        }
        IpcCommand::UpdateTransform { transform } => {
            ipc_engine.update_transform(transform);
            post_event(hwnd_raw, &ipc_tx, UiEvent::ConfigApplied);
            IpcResponse::ok("画面变换已更新")
        }
        IpcCommand::SetPreview { enabled } => {
            ipc_engine.set_preview_active(enabled);
            IpcResponse::ok(if enabled {
                "已启用预览"
            } else {
                "已暂停预览"
            })
        }
        IpcCommand::ApplyConfig { config, reconnect } => {
            if let Err(e) = ipc_engine.set_config(*config) {
                return IpcResponse::err(e.to_string());
            }
            post_event(hwnd_raw, &ipc_tx, UiEvent::ConfigApplied);
            if reconnect {
                post_event(hwnd_raw, &ipc_tx, UiEvent::Command(IpcCommand::Reconnect));
            }
            let _ = ipc_refresh.try_send(());
            IpcResponse::with_status("配置已应用", ipc_engine.status())
        }
        IpcCommand::ListDevices => match ipc_engine.list_devices_cancellable(Some(&ipc_quitting)) {
            Ok(devices) => {
                let mut resp = IpcResponse::ok(format!("已发现 {} 台设备", devices.len()));
                resp.devices = Some(devices);
                resp
            }
            Err(e) => IpcResponse::err(e.to_string()),
        },
        IpcCommand::ListCameras { serial } => {
            match ipc_engine.list_cameras_cancellable(serial.as_deref(), Some(&ipc_quitting)) {
                Ok(cameras) => {
                    let mut resp = IpcResponse::ok(format!("已发现 {} 个摄像头", cameras.len()));
                    resp.cameras = Some(cameras);
                    resp
                }
                Err(e) => IpcResponse::err(e.to_string()),
            }
        }
        IpcCommand::RunDiagnostics => {
            let report = run_diagnostics_cancellable(&ipc_engine.config(), Some(&ipc_quitting));
            let mut resp = IpcResponse::ok("诊断完成");
            resp.diagnostics = Some(report);
            resp
        }
        other => {
            post_event(hwnd_raw, &ipc_tx, UiEvent::Command(other));
            IpcResponse::ok("已提交控制命令")
        }
    })?;

    // Background watcher for tray menu & double-click events.
    let (stop_watch_tx, stop_watch_rx) = bounded::<()>(1);
    let tray_tx = event_tx.clone();
    let tray_done = quitting.clone();
    let tray_worker = thread::Builder::new()
        .name("cambridge-tray-watch".into())
        .spawn(move || {
            while !tray_done.load(Acquire) {
                select! {
                    recv(stop_watch_rx) -> _ => break,
                    recv(MenuEvent::receiver()) -> event => {
                        if let Some(cmd) = event.ok().and_then(|e| menu_command(&e.id.0)) {
                            post_event(hwnd_raw, &tray_tx, UiEvent::Command(cmd));
                        }
                    }
                    recv(TrayIconEvent::receiver()) -> event => {
                        if let Ok(TrayIconEvent::DoubleClick {
                            button: MouseButton::Left,
                            ..
                        }) = event
                        {
                            post_event(
                                hwnd_raw,
                                &tray_tx,
                                UiEvent::Command(IpcCommand::ShowWindow),
                            );
                        }
                    }
                }
            }
        })?;

    // Smart low-overhead USB hotplug watcher: NEVER polls ADB while actively streaming.
    let usb_engine = engine.clone();
    let usb_done = quitting.clone();
    let usb_wanted = wanted.clone();
    let usb_tx = event_tx.clone();
    let usb_worker = thread::Builder::new()
        .name("cambridge-usb".into())
        .spawn(move || {
            let mut online: Vec<String> = Vec::new();
            while !usb_done.load(Acquire) {
                let cfg = usb_engine.config();
                if should_poll_usb(
                    &usb_engine.state(),
                    usb_wanted.load(Acquire),
                    cfg.auto_reconnect,
                ) {
                    if let Ok(list) = usb_engine.list_devices_cancellable(Some(&usb_done)) {
                        let next: Vec<String> = list
                            .into_iter()
                            .filter(|d| d.state.is_ready())
                            .map(|d| d.serial)
                            .collect();
                        let arrived = next.iter().any(|id| {
                            !online.contains(id)
                                && cfg.device_serial.as_ref().is_none_or(|s| s == id)
                        });
                        online = next;
                        if arrived && !usb_done.load(Acquire) {
                            post_event(hwnd_raw, &usb_tx, UiEvent::Command(IpcCommand::Start));
                        }
                    }
                } else {
                    online.clear();
                }
                let _ = usb_refresh_rx.recv_timeout(USB_POLL_INTERVAL);
            }
        })?;

    if show_ui {
        app_state.show_window(false);
        app_state.trigger_refresh_devices();
        app_state.trigger_refresh_audio_outputs();
    } else {
        app_state.hide_to_tray();
    }
    if start {
        post_event(hwnd_raw, &event_tx, UiEvent::Command(IpcCommand::Start));
    }

    // Single-process Win32 message loop drives main UI + system tray with zero GPU load.
    let mut msg = unsafe { std::mem::zeroed() };
    loop {
        let ret = unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) };
        if ret <= 0 {
            break;
        }
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    quitting.store(true, Release);
    engine.request_stop();
    engine.set_preview_active(false);
    let _ = stop_watch_tx.try_send(());
    let _ = usb_refresh_tx.try_send(());
    server.stop();
    let _ = tray_worker.join();
    let _ = usb_worker.join();
    engine.stop();
    drop(tray);
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
    }
    drop(app_state);
    Ok(())
}
