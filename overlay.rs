use crate::automation::WindowRect;
use crate::autoplay::{AutoPlayConfig, AutoPlayStatus};
use crate::config::ProviderKind;
use crate::domain::{BoardObservation, CoachDecision};
use crate::pipeline::{HarnessCoordinator, OverlaySettingsUpdate};
use crate::providers::ConnectionProbeRequest;
use anyhow::Result;
use std::sync::Arc;

#[derive(Debug, Clone, Default)]
pub struct OverlayTelemetry {
    pub tft_found: bool,
    pub tft_focused: bool,
    pub live_execute: bool,
    pub active_provider: String,
    pub active_model: String,
    pub autoplay: Option<AutoPlayStatus>,
    pub observation: Option<BoardObservation>,
    pub decision: Option<CoachDecision>,
    pub custom_notice: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HudDisplayLines {
    pub status_badge: String,
    pub mode_badge: String,
    pub is_running: bool,
    pub is_error: bool,
    pub board_line: String,
    pub strategy_line: String,
    pub metrics_line: String,
    pub comm_lines: Vec<String>,
}

/// Computes the clean top-left HUD position anchored inside the live TFT client area
/// (below the top-left emote button and above item_grid slot 1), or a safe fallback corner.
pub fn compute_hud_anchor(
    tft_client: Option<&WindowRect>,
    offset_x: i32,
    offset_y: i32,
) -> (i32, i32) {
    if let Some(rc) = tft_client {
        (rc.x + offset_x, rc.y + offset_y)
    } else {
        (16, 48)
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim().replace(['\r', '\n'], " ");
    let count = trimmed.chars().count();
    if count <= max_chars {
        trimmed
    } else {
        let mut out: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

/// Pure telemetry formatter for the minimalist top-left HUD (zero fluff, high signal).
pub fn format_hud_lines(t: &OverlayTelemetry) -> HudDisplayLines {
    let ap = t.autoplay.as_ref();
    let is_running = ap.map(|a| a.running).unwrap_or(false);
    let state_str = ap.map(|a| a.state.as_str()).unwrap_or("idle");
    let is_error = ap
        .and_then(|a| a.last_error.as_deref())
        .map(|s| !s.is_empty())
        .unwrap_or(false)
        || state_str.contains("error")
        || state_str.contains("stopped_f9");

    let mode_badge = if t.live_execute {
        "LIVE".to_string()
    } else {
        "DRY".to_string()
    };

    let status_badge = match state_str {
        "running" => "CHẠY".to_string(),
        "paused_combat" => "GIAO TRANH".to_string(),
        "paused_carousel" => "ĐI CHỢ".to_string(),
        "waiting_focus" | "waiting_for_focus" => "CHỜ FOCUS".to_string(),
        "stopped_f9" => "DỪNG F9".to_string(),
        "stopping" => "ĐANG DỪNG".to_string(),
        _ if is_running => "CHẠY".to_string(),
        _ if !t.tft_found => "CHỜ TFT".to_string(),
        _ => "SẴN SÀNG".to_string(),
    };

    let board_line = if let Some(obs) = &t.observation {
        let stage = if obs.stage.trim().is_empty() {
            "-"
        } else {
            obs.stage.trim()
        };
        let phase = ap
            .and_then(|a| a.last_screen_phase.as_deref())
            .filter(|s| !s.is_empty())
            .or_else(|| obs.screen_phase.as_deref().filter(|s| !s.is_empty()))
            .unwrap_or("-");
        format!(
            "{stage} ({phase})  ·  Lv{}  ·  {}g  ·  {}HP",
            obs.level, obs.gold, obs.hp
        )
    } else if let Some(stage) = ap.and_then(|a| a.last_stage.as_deref()) {
        let phase = ap
            .and_then(|a| a.last_screen_phase.as_deref())
            .unwrap_or("-");
        format!("Vòng {stage} ({phase})")
    } else if t.tft_found {
        "Đã nhận cửa sổ TFT  ·  Chưa đọc lượt".to_string()
    } else {
        "Chưa thấy cửa sổ TFTClient".to_string()
    };

    let strategy_line = if let Some(dec) = &t.decision {
        let comp = if dec.target_comp.trim().is_empty() {
            "-"
        } else {
            dec.target_comp.trim()
        };
        let econ = if dec.econ_action.trim().is_empty() {
            "HOLD"
        } else {
            dec.econ_action.trim()
        };
        truncate_chars(&format!("Bài: {comp}  |  {econ}"), 42)
    } else if let Some(last_log) = ap.and_then(|a| a.recent_logs.last()) {
        truncate_chars(
            &format!("Bài: {}  |  {}", last_log.target_comp, last_log.econ_action),
            42,
        )
    } else {
        "Bài: —  |  Bấm ⚙ cài API hoặc ▶ chạy".to_string()
    };

    let turns = ap.map(|a| a.turns_completed).unwrap_or(0);
    let frames = ap.map(|a| a.frames_captured).unwrap_or(0);
    let last_ms = ap
        .and_then(|a| a.recent_logs.last())
        .map(|l| format!("{}ms", l.latency_ms))
        .unwrap_or_else(|| "-".to_string());
    let model_short = t
        .active_model
        .rsplit('/')
        .next()
        .unwrap_or(&t.active_model);
    let metrics_line = truncate_chars(
        &format!("Lượt:{turns} · F:{frames} · {last_ms} · {model_short}"),
        42,
    );

    let mut comm_lines: Vec<String> = Vec::new();
    let has_turn_logs = ap.map(|a| !a.recent_logs.is_empty()).unwrap_or(false);
    if let Some(err) = ap.and_then(|a| a.last_error.as_deref()).filter(|s| !s.is_empty()) {
        comm_lines.push(truncate_chars(&format!("! {err}"), 42));
    }
    if !has_turn_logs {
        if let Some(notice) = t.custom_notice.as_deref().filter(|s| !s.trim().is_empty()) {
            comm_lines.push(truncate_chars(&format!("• {notice}"), 42));
        }
    }
    if let Some(last) = ap.and_then(|a| a.recent_logs.last()) {
        if !last.planned_actions.is_empty() {
            let joined = last.planned_actions.join(", ");
            comm_lines.push(truncate_chars(&format!("› {joined}"), 42));
        }
        let exec = format!(
            "↳ {} ({} bước) {}",
            last.execution_status, last.executed_steps, last.note
        );
        comm_lines.push(truncate_chars(&exec, 42));
    } else if let Some(dec) = &t.decision {
        if !dec.econ_details.trim().is_empty() {
            comm_lines.push(truncate_chars(&format!("› {}", dec.econ_details), 42));
        }
    }
    if comm_lines.is_empty() {
        comm_lines.push(truncate_chars(
            &format!("Provider: {}", t.active_provider),
            42,
        ));
        comm_lines.push(truncate_chars(&format!("Model: {}", t.active_model), 42));
    }
    comm_lines.truncate(3);

    HudDisplayLines {
        status_badge,
        mode_badge,
        is_running,
        is_error,
        board_line,
        strategy_line,
        metrics_line,
        comm_lines,
    }
}

pub fn run_native_overlay(
    coord: Arc<HarnessCoordinator>,
    rt_handle: tokio::runtime::Handle,
) -> Result<()> {
    win32_overlay::run_overlay_loop(coord, rt_handle)
}

#[cfg(not(windows))]
mod win32_overlay {
    use super::*;
    use anyhow::bail;

    pub fn run_overlay_loop(
        _coord: Arc<HarnessCoordinator>,
        _rt_handle: tokio::runtime::Handle,
    ) -> Result<()> {
        bail!("Native TFT Overlay is only supported on Windows.")
    }
}

#[cfg(windows)]
mod win32_overlay {
    use super::*;
    use anyhow::bail;
    use std::ffi::OsStr;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Mutex, OnceLock};

    type HWND = isize;
    type HDC = isize;
    type HBITMAP = isize;
    type HBRUSH = isize;
    type HPEN = isize;
    type HFONT = isize;
    type HGDIOBJ = isize;
    type HINSTANCE = isize;
    type HMENU = isize;
    type HICON = isize;
    type HCURSOR = isize;
    type HANDLE = isize;
    type BOOL = i32;
    type UINT = u32;
    type WPARAM = usize;
    type LPARAM = isize;
    type LRESULT = isize;

    const WS_POPUP: u32 = 0x8000_0000;
    const WS_VISIBLE: u32 = 0x1000_0000;
    const WS_CHILD: u32 = 0x4000_0000;
    const WS_CAPTION: u32 = 0x00C0_0000;
    const WS_SYSMENU: u32 = 0x0008_0000;
    const WS_TABSTOP: u32 = 0x0001_0000;
    const WS_VSCROLL: u32 = 0x0020_0000;

    const WS_EX_TOPMOST: u32 = 0x0000_0008;
    const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
    const WS_EX_CLIENTEDGE: u32 = 0x0000_0200;
    const WS_EX_LAYERED: u32 = 0x0008_0000;
    const WS_EX_NOACTIVATE: u32 = 0x0800_0000;

    const ES_AUTOHSCROLL: u32 = 0x0080;
    const ES_PASSWORD: u32 = 0x0020;
    const BS_PUSHBUTTON: u32 = 0x0000;
    const BS_AUTOCHECKBOX: u32 = 0x0003;
    const CBS_DROPDOWNLIST: u32 = 0x0003;
    const SS_LEFT: u32 = 0x0000;

    const LWA_ALPHA: u32 = 0x0000_0002;
    const WDA_EXCLUDEFROMCAPTURE: u32 = 0x0000_0011;

    const SW_HIDE: i32 = 0;
    const SW_SHOWNOACTIVATE: i32 = 4;

    const HWND_TOPMOST: HWND = -1;
    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOACTIVATE: u32 = 0x0010;
    const SWP_SHOWWINDOW: u32 = 0x0040;

    const WM_DESTROY: u32 = 0x0002;
    const WM_PAINT: u32 = 0x000F;
    const WM_CLOSE: u32 = 0x0010;
    const WM_ERASEBKGND: u32 = 0x0014;
    const WM_MOUSEACTIVATE: u32 = 0x0021;
    const WM_SETFONT: u32 = 0x0030;
    const WM_COMMAND: u32 = 0x0111;
    const WM_TIMER: u32 = 0x0113;
    const WM_CTLCOLORSTATIC: u32 = 0x0138;
    const WM_CTLCOLORBTN: u32 = 0x0135;
    const WM_CTLCOLOREDIT: u32 = 0x0133;
    const WM_MOUSEMOVE: u32 = 0x0200;
    const WM_LBUTTONDOWN: u32 = 0x0201;
    const WM_LBUTTONUP: u32 = 0x0202;
    const WM_APP_REFRESH: u32 = 0x8001;

    const MA_NOACTIVATE: isize = 3;
    const EM_SETPASSWORDCHAR: u32 = 0x00CC;
    const BM_GETCHECK: u32 = 0x00F0;
    const BM_SETCHECK: u32 = 0x00F1;
    const BST_CHECKED: usize = 1;
    const BST_UNCHECKED: usize = 0;

    const CB_ADDSTRING: u32 = 0x0143;
    const CB_SETCURSEL: u32 = 0x014E;
    const CB_GETCURSEL: u32 = 0x0147;
    const CB_RESETCONTENT: u32 = 0x014B;
    const CBN_SELCHANGE: u16 = 1;

    const TRANSPARENT: i32 = 1;
    const SRCCOPY: u32 = 0x00CC_0020;
    const DT_LEFT: u32 = 0x0000;
    const DT_CENTER: u32 = 0x0001;
    const DT_VCENTER: u32 = 0x0004;
    const DT_SINGLELINE: u32 = 0x0020;
    const DT_NOPREFIX: u32 = 0x0800;
    const DT_END_ELLIPSIS: u32 = 0x8000;

    const VK_INSERT: i32 = 0x2D;
    const VK_F9: i32 = 0x78;
    const IDC_ARROW: usize = 32512;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

    const HUD_W: i32 = 282;
    const HUD_H: i32 = 160;
    const HEADER_H: i32 = 26;
    const FOOTER_H: i32 = 18;
    const TIMER_ID: usize = 1;

    const ACTIVE_CUSTOM_PROFILE_ID: &str = "custom-provider";

    // Compact single-provider settings control IDs
    const ID_PROVIDER: isize = 101;
    const ID_BASE_URL: isize = 102;
    const ID_API_KEY: isize = 103;
    const ID_SHOW_KEY: isize = 104;
    const ID_MODEL: isize = 105;
    const ID_LIVE_EXEC: isize = 106;
    const ID_POLL_MS: isize = 107;
    const ID_LOCAL_OCR: isize = 112;
    const ID_HYBRID_RT: isize = 113;
    const ID_STATUS_LBL: isize = 108;
    const ID_BTN_TEST: isize = 109;
    const ID_BTN_SAVE: isize = 110;
    const ID_BTN_CLOSE: isize = 111;

    // Clean, universal provider choices (OpenAI-compatible first; no hardcoded Gemini preset)
    const PROVIDERS: &[&str] = &[
        "openai_compatible",
        "openai",
        "openrouter",
        "anthropic",
        "ollama",
    ];

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct POINT {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct RECT {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct MSG {
        hwnd: HWND,
        message: UINT,
        w_param: WPARAM,
        l_param: LPARAM,
        time: u32,
        pt: POINT,
    }

    #[repr(C)]
    struct PAINTSTRUCT {
        hdc: HDC,
        f_erase: BOOL,
        rc_paint: RECT,
        f_restore: BOOL,
        f_inc_update: BOOL,
        rgb_reserved: [u8; 32],
    }

    #[repr(C)]
    struct WNDCLASSEXW {
        cb_size: u32,
        style: u32,
        lpfn_wnd_proc: extern "system" fn(HWND, UINT, WPARAM, LPARAM) -> LRESULT,
        cb_cls_extra: i32,
        cb_wnd_extra: i32,
        h_instance: HINSTANCE,
        h_icon: HICON,
        h_cursor: HCURSOR,
        hbr_background: HBRUSH,
        lpsz_menu_name: *const u16,
        lpsz_class_name: *const u16,
        h_icon_sm: HICON,
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterClassExW(lpwcx: *const WNDCLASSEXW) -> u16;
        fn CreateWindowExW(
            dw_ex_style: u32,
            lp_class_name: *const u16,
            lp_window_name: *const u16,
            dw_style: u32,
            x: i32,
            y: i32,
            n_width: i32,
            n_height: i32,
            h_wnd_parent: HWND,
            h_menu: HMENU,
            h_instance: HINSTANCE,
            lp_param: isize,
        ) -> HWND;
        fn DefWindowProcW(hwnd: HWND, msg: UINT, w_param: WPARAM, l_param: LPARAM) -> LRESULT;
        fn DestroyWindow(hwnd: HWND) -> BOOL;
        fn PostQuitMessage(n_exit_code: i32);
        fn PostMessageW(hwnd: HWND, msg: UINT, w_param: WPARAM, l_param: LPARAM) -> BOOL;
        fn SendMessageW(hwnd: HWND, msg: UINT, w_param: WPARAM, l_param: LPARAM) -> LRESULT;
        fn GetMessageW(lp_msg: *mut MSG, hwnd: HWND, w_msg_filter_min: UINT, w_msg_filter_max: UINT) -> BOOL;
        fn TranslateMessage(lp_msg: *const MSG) -> BOOL;
        fn DispatchMessageW(lp_msg: *const MSG) -> LRESULT;
        fn ShowWindow(hwnd: HWND, n_cmd_show: i32) -> BOOL;
        fn IsWindowVisible(hwnd: HWND) -> BOOL;
        fn IsIconic(hwnd: HWND) -> BOOL;
        fn SetWindowPos(
            hwnd: HWND,
            hwnd_insert_after: HWND,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            u_flags: u32,
        ) -> BOOL;
        fn SetLayeredWindowAttributes(hwnd: HWND, cr_key: u32, b_alpha: u8, dw_flags: u32) -> BOOL;
        fn SetWindowDisplayAffinity(hwnd: HWND, dw_affinity: u32) -> BOOL;
        fn InvalidateRect(hwnd: HWND, lp_rect: *const RECT, b_erase: BOOL) -> BOOL;
        fn BeginPaint(hwnd: HWND, lp_paint: *mut PAINTSTRUCT) -> HDC;
        fn EndPaint(hwnd: HWND, lp_paint: *const PAINTSTRUCT) -> BOOL;
        fn FillRect(hdc: HDC, lprc: *const RECT, hbr: HBRUSH) -> i32;
        fn DrawTextW(hdc: HDC, lpch_text: *const u16, cch_text: i32, lprc: *mut RECT, format: u32) -> i32;
        fn SetTimer(hwnd: HWND, n_id_event: usize, u_elapse: u32, lp_timer_func: isize) -> usize;
        fn KillTimer(hwnd: HWND, u_id_event: usize) -> BOOL;
        fn LoadCursorW(h_instance: HINSTANCE, lp_cursor_name: *const u16) -> HCURSOR;
        fn GetAsyncKeyState(v_key: i32) -> i16;
        fn GetForegroundWindow() -> HWND;
        fn SetForegroundWindow(hwnd: HWND) -> BOOL;
        fn GetWindowTextW(hwnd: HWND, lp_string: *mut u16, n_max_count: i32) -> i32;
        fn SetWindowTextW(hwnd: HWND, lp_string: *const u16) -> BOOL;
        fn GetWindowThreadProcessId(hwnd: HWND, lpdw_process_id: *mut u32) -> u32;
        fn GetClientRect(hwnd: HWND, lp_rect: *mut RECT) -> BOOL;
        fn ClientToScreen(hwnd: HWND, lp_point: *mut POINT) -> BOOL;
        fn EnumWindows(lp_enum_func: extern "system" fn(HWND, isize) -> BOOL, l_param: isize) -> BOOL;
        fn GetDlgItem(h_dlg: HWND, n_id_dlg_item: i32) -> HWND;
        fn SetCapture(hwnd: HWND) -> HWND;
        fn ReleaseCapture() -> BOOL;
        fn GetCursorPos(lp_point: *mut POINT) -> BOOL;
    }

    #[link(name = "gdi32")]
    extern "system" {
        fn CreateCompatibleDC(hdc: HDC) -> HDC;
        fn CreateCompatibleBitmap(hdc: HDC, cx: i32, cy: i32) -> HBITMAP;
        fn SelectObject(hdc: HDC, h: HGDIOBJ) -> HGDIOBJ;
        fn BitBlt(
            hdc: HDC,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            hdc_src: HDC,
            x1: i32,
            y1: i32,
            rop: u32,
        ) -> BOOL;
        fn DeleteDC(hdc: HDC) -> BOOL;
        fn DeleteObject(ho: HGDIOBJ) -> BOOL;
        fn CreateSolidBrush(color: u32) -> HBRUSH;
        fn CreatePen(i_style: i32, c_width: i32, color: u32) -> HPEN;
        fn Ellipse(hdc: HDC, left: i32, top: i32, right: i32, bottom: i32) -> BOOL;
        fn MoveToEx(hdc: HDC, x: i32, y: i32, lppt: *mut POINT) -> BOOL;
        fn LineTo(hdc: HDC, x: i32, y: i32) -> BOOL;
        fn SetBkMode(hdc: HDC, mode: i32) -> i32;
        fn SetBkColor(hdc: HDC, color: u32) -> u32;
        fn SetTextColor(hdc: HDC, color: u32) -> u32;
        fn CreateFontW(
            c_height: i32,
            c_width: i32,
            c_escapement: i32,
            c_orientation: i32,
            c_weight: i32,
            b_italic: u32,
            b_underline: u32,
            b_strike_out: u32,
            i_char_set: u32,
            i_out_precision: u32,
            i_clip_precision: u32,
            i_quality: u32,
            i_pitch_and_family: u32,
            psz_face_name: *const u16,
        ) -> HFONT;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(lp_module_name: *const u16) -> HINSTANCE;
        fn OpenProcess(dw_desired_access: u32, b_inherit_handle: BOOL, dw_process_id: u32) -> HANDLE;
        fn QueryFullProcessImageNameW(
            h_process: HANDLE,
            dw_flags: u32,
            lp_exe_name: *mut u16,
            lpdw_size: *mut u32,
        ) -> BOOL;
        fn CloseHandle(h_object: HANDLE) -> BOOL;
    }

    const fn rgb(r: u8, g: u8, b: u8) -> u32 {
        (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
    }

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    fn read_window_text(hwnd: HWND) -> String {
        let mut buf = [0_u16; 1024];
        let n = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
        if n <= 0 {
            return String::new();
        }
        std::ffi::OsString::from_wide(&buf[..n as usize])
            .to_string_lossy()
            .to_string()
    }

    fn set_window_text(hwnd: HWND, text: &str) {
        let w = to_wide(text);
        unsafe {
            SetWindowTextW(hwnd, w.as_ptr());
        }
    }

    fn create_ui_font(height: i32, bold: bool) -> HFONT {
        let face = to_wide("Segoe UI");
        unsafe {
            CreateFontW(
                height,
                0,
                0,
                0,
                if bold { 600 } else { 400 },
                0,
                0,
                0,
                1, // DEFAULT_CHARSET
                0,
                0,
                5, // CLEARTYPE_QUALITY
                0,
                face.as_ptr(),
            )
        }
    }

    #[derive(Clone)]
    struct TargetWindowProbe {
        hwnd: HWND,
        rect: WindowRect,
        is_iconic: bool,
        is_focused: bool,
    }

    fn probe_tft_window(title_sub: &str, exe_name: &str) -> Option<TargetWindowProbe> {
        struct Ctx<'a> {
            title_sub: &'a str,
            exe_name: &'a str,
            found: Option<TargetWindowProbe>,
        }
        extern "system" fn cb(hwnd: HWND, lparam: isize) -> BOOL {
            if unsafe { IsWindowVisible(hwnd) } == 0 {
                return 1;
            }
            let ctx = unsafe { &mut *(lparam as *mut Ctx<'_>) };
            let title = read_window_text(hwnd);
            if !ctx.title_sub.is_empty()
                && !title
                    .to_ascii_lowercase()
                    .contains(&ctx.title_sub.to_ascii_lowercase())
            {
                return 1;
            }
            let mut pid = 0_u32;
            unsafe {
                GetWindowThreadProcessId(hwnd, &mut pid);
            }
            if !ctx.exe_name.is_empty() {
                if pid == 0 {
                    return 1;
                }
                let hp = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
                if hp == 0 {
                    return 1;
                }
                let mut pbuf = [0_u16; 512];
                let mut sz = pbuf.len() as u32;
                let ok = unsafe { QueryFullProcessImageNameW(hp, 0, pbuf.as_mut_ptr(), &mut sz) };
                unsafe {
                    CloseHandle(hp);
                }
                if ok == 0 || sz == 0 {
                    return 1;
                }
                let full = std::ffi::OsString::from_wide(&pbuf[..sz as usize])
                    .to_string_lossy()
                    .to_string();
                let fname = std::path::Path::new(&full)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("");
                if !fname.eq_ignore_ascii_case(ctx.exe_name) {
                    return 1;
                }
            }

            let is_iconic = unsafe { IsIconic(hwnd) } != 0;
            let mut rc = RECT::default();
            let mut origin = POINT::default();
            if unsafe { GetClientRect(hwnd, &mut rc) } == 0
                || unsafe { ClientToScreen(hwnd, &mut origin) } == 0
            {
                return 1;
            }
            let is_focused = unsafe { GetForegroundWindow() } == hwnd;
            ctx.found = Some(TargetWindowProbe {
                hwnd,
                rect: WindowRect {
                    x: origin.x,
                    y: origin.y,
                    width: (rc.right - rc.left).max(0),
                    height: (rc.bottom - rc.top).max(0),
                    tolerance_px: 4,
                },
                is_iconic,
                is_focused,
            });
            0
        }
        let mut ctx = Ctx {
            title_sub,
            exe_name,
            found: None,
        };
        unsafe {
            EnumWindows(cb, (&mut ctx as *mut Ctx<'_>) as isize);
        }
        ctx.found
    }

    struct OverlayState {
        coord: Arc<HarnessCoordinator>,
        rt: tokio::runtime::Handle,
        hud_hwnd: Mutex<HWND>,
        cfg_hwnd: Mutex<HWND>,
        last_tft_hwnd: Mutex<HWND>,
        offset_x: Mutex<i32>,
        offset_y: Mutex<i32>,
        last_hud_pos: Mutex<Option<(i32, i32)>>,
        dragging: AtomicBool,
        drag_start_cursor: Mutex<POINT>,
        drag_start_offset: Mutex<(i32, i32)>,
        hover_btn: Mutex<u8>, // 0=none, 1=play/stop, 2=settings, 3=close
        poll_interval_ms: Mutex<u64>,
        hybrid_realtime: AtomicBool,
        notice: Mutex<Option<String>>,
        settings_status: Mutex<String>,
        insert_was_down: AtomicBool,
        f9_was_down: AtomicBool,
        dark_bg_brush: HBRUSH,
        edit_bg_brush: HBRUSH,
        font_title: HFONT,
        font_body: HFONT,
        font_small: HFONT,
        font_ui: HFONT,
    }

    unsafe impl Send for OverlayState {}
    unsafe impl Sync for OverlayState {}

    static OVERLAY_STATE: OnceLock<Arc<OverlayState>> = OnceLock::new();

    fn state() -> Option<&'static Arc<OverlayState>> {
        OVERLAY_STATE.get()
    }

    fn btn_rects() -> (RECT, RECT, RECT) {
        let close = RECT {
            left: HUD_W - 24,
            top: 4,
            right: HUD_W - 5,
            bottom: 22,
        };
        let gear = RECT {
            left: HUD_W - 47,
            top: 4,
            right: HUD_W - 28,
            bottom: 22,
        };
        let play = RECT {
            left: HUD_W - 70,
            top: 4,
            right: HUD_W - 51,
            bottom: 22,
        };
        (play, gear, close)
    }

    fn pt_in_rect(x: i32, y: i32, r: &RECT) -> bool {
        x >= r.left && x < r.right && y >= r.top && y < r.bottom
    }

    fn hit_test_header_btn(x: i32, y: i32) -> u8 {
        let (play, gear, close) = btn_rects();
        if pt_in_rect(x, y, &play) {
            1
        } else if pt_in_rect(x, y, &gear) {
            2
        } else if pt_in_rect(x, y, &close) {
            3
        } else {
            0
        }
    }

    fn build_telemetry(st: &OverlayState) -> (OverlayTelemetry, Option<TargetWindowProbe>) {
        let cb = st.coord.clickbotz().config_snapshot();
        let probe = probe_tft_window(&cb.target_window_title, &cb.target_window_exe);
        let cfg = st.coord.config_snapshot();
        let (active_provider, active_model) = cfg
            .reasoning_profiles
            .get(&cfg.active_reasoning_profile)
            .map(|p| (p.provider.as_str().to_string(), p.model.clone()))
            .unwrap_or_else(|| ("openai_compatible".to_string(), "chưa cài".to_string()));

        let tele = OverlayTelemetry {
            tft_found: probe.is_some(),
            tft_focused: probe.as_ref().map(|p| p.is_focused).unwrap_or(false),
            live_execute: cb.enabled && !cb.dry_run,
            active_provider,
            active_model,
            autoplay: Some(st.coord.autoplay().status()),
            observation: st.coord.last_observation_snapshot(),
            decision: st.coord.last_decision_snapshot(),
            custom_notice: st.notice.lock().unwrap().clone(),
        };
        (tele, probe)
    }

    fn set_notice(st: &OverlayState, msg: impl Into<String>) {
        *st.notice.lock().unwrap() = Some(msg.into());
        let hud = *st.hud_hwnd.lock().unwrap();
        if hud != 0 {
            unsafe {
                PostMessageW(hud, WM_APP_REFRESH, 0, 0);
            }
        }
    }

    fn toggle_autoplay(st: &OverlayState) {
        let ap_status = st.coord.autoplay().status();
        if ap_status.running {
            st.coord.autoplay().stop();
            st.coord.clickbotz().stop_active();
            set_notice(st, "Đã dừng Auto-Player.");
            return;
        }
        let cb = st.coord.clickbotz().config_snapshot();
        let live = cb.enabled && !cb.dry_run;
        let poll_ms = *st.poll_interval_ms.lock().unwrap();
        let hybrid_rt = st.hybrid_realtime.load(Ordering::SeqCst);
        let ap_cfg = AutoPlayConfig {
            dry_run: !live,
            force_enable: live,
            poll_interval_ms: poll_ms.clamp(120, 5000),
            hybrid_realtime: hybrid_rt,
            ..Default::default()
        };
        match st
            .coord
            .autoplay()
            .start_background(Arc::clone(&st.coord), ap_cfg)
        {
            Ok(_) => {
                set_notice(
                    st,
                    if live {
                        "Auto-Player đang chạy (LIVE)."
                    } else {
                        "Auto-Player đang chạy (DRY-RUN)."
                    },
                );
                let tft = *st.last_tft_hwnd.lock().unwrap();
                if tft != 0 {
                    unsafe {
                        SetForegroundWindow(tft);
                    }
                }
            }
            Err(err) => set_notice(st, format!("Không chạy được: {err}")),
        }
    }

    fn toggle_settings_window(st: &OverlayState) {
        let cfg_w = *st.cfg_hwnd.lock().unwrap();
        if cfg_w == 0 {
            return;
        }
        let visible = unsafe { IsWindowVisible(cfg_w) } != 0;
        if visible {
            unsafe {
                ShowWindow(cfg_w, SW_HIDE);
            }
            let tft = *st.last_tft_hwnd.lock().unwrap();
            if tft != 0 {
                unsafe {
                    SetForegroundWindow(tft);
                }
            }
        } else {
            populate_settings_controls(st, cfg_w);
            let hud_w = *st.hud_hwnd.lock().unwrap();
            let mut pt = POINT { x: 24, y: 214 };
            if hud_w != 0 {
                unsafe {
                    ClientToScreen(hud_w, &mut pt);
                }
                pt.y += HUD_H + 6;
            }
            unsafe {
                SetWindowPos(
                    cfg_w,
                    HWND_TOPMOST,
                    pt.x.max(8),
                    pt.y.max(8),
                    0,
                    0,
                    SWP_NOSIZE | SWP_SHOWWINDOW,
                );
                SetForegroundWindow(cfg_w);
            }
        }
    }

    fn combo_fill_and_select(hwnd: HWND, items: &[&str], active: &str) {
        unsafe {
            SendMessageW(hwnd, CB_RESETCONTENT, 0, 0);
        }
        let mut sel = 0usize;
        for (i, &item) in items.iter().enumerate() {
            let w = to_wide(item);
            unsafe {
                SendMessageW(hwnd, CB_ADDSTRING, 0, w.as_ptr() as isize);
            }
            if item.eq_ignore_ascii_case(active) {
                sel = i;
            }
        }
        unsafe {
            SendMessageW(hwnd, CB_SETCURSEL, sel, 0);
        }
    }

    fn combo_selected_text(hwnd: HWND, items: &[&str]) -> String {
        let idx = unsafe { SendMessageW(hwnd, CB_GETCURSEL, 0, 0) };
        if idx >= 0 && (idx as usize) < items.len() {
            items[idx as usize].to_string()
        } else {
            items.first().copied().unwrap_or("openai_compatible").to_string()
        }
    }

    fn populate_settings_controls(st: &OverlayState, dlg: HWND) {
        let cfg = st.coord.config_snapshot();
        let cb = st.coord.clickbotz().config_snapshot();

        // Prefer saved `custom-provider` profile; if currently on legacy gemini default, show clean openai_compatible
        let current = cfg
            .reasoning_profiles
            .get(ACTIVE_CUSTOM_PROFILE_ID)
            .or_else(|| cfg.reasoning_profiles.get(&cfg.active_reasoning_profile));

        let (prov_str, url_str, model_str, key_str) = match current {
            Some(p) if !matches!(p.provider, ProviderKind::Gemini) => (
                p.provider.as_str().to_string(),
                p.resolved_base_url(),
                p.model.clone(),
                p.api_key.clone().unwrap_or_default(),
            ),
            _ => (
                "openai_compatible".to_string(),
                String::new(),
                String::new(),
                String::new(),
            ),
        };

        let live = cb.enabled && !cb.dry_run;
        let use_local_ocr = st.coord.uses_local_ocr(None);
        let hybrid_rt = st.hybrid_realtime.load(Ordering::SeqCst);
        let poll = *st.poll_interval_ms.lock().unwrap();
        unsafe {
            combo_fill_and_select(GetDlgItem(dlg, ID_PROVIDER as i32), PROVIDERS, &prov_str);
            set_window_text(GetDlgItem(dlg, ID_BASE_URL as i32), &url_str);
            set_window_text(GetDlgItem(dlg, ID_API_KEY as i32), &key_str);
            set_window_text(GetDlgItem(dlg, ID_MODEL as i32), &model_str);
            SendMessageW(
                GetDlgItem(dlg, ID_LOCAL_OCR as i32),
                BM_SETCHECK,
                if use_local_ocr { BST_CHECKED } else { BST_UNCHECKED },
                0,
            );
            SendMessageW(
                GetDlgItem(dlg, ID_HYBRID_RT as i32),
                BM_SETCHECK,
                if hybrid_rt { BST_CHECKED } else { BST_UNCHECKED },
                0,
            );
            SendMessageW(
                GetDlgItem(dlg, ID_LIVE_EXEC as i32),
                BM_SETCHECK,
                if live { BST_CHECKED } else { BST_UNCHECKED },
                0,
            );
            set_window_text(GetDlgItem(dlg, ID_POLL_MS as i32), &poll.to_string());
            let status_txt = st.settings_status.lock().unwrap().clone();
            set_window_text(GetDlgItem(dlg, ID_STATUS_LBL as i32), &status_txt);
        }
    }

    fn read_settings_form(dlg: HWND) -> OverlaySettingsUpdate {
        unsafe {
            let provider = combo_selected_text(GetDlgItem(dlg, ID_PROVIDER as i32), PROVIDERS);
            let base_url = read_window_text(GetDlgItem(dlg, ID_BASE_URL as i32))
                .trim()
                .to_string();
            let api_key_raw = read_window_text(GetDlgItem(dlg, ID_API_KEY as i32));
            let api_key = (!api_key_raw.trim().is_empty()).then_some(api_key_raw.trim().to_string());
            let model = read_window_text(GetDlgItem(dlg, ID_MODEL as i32))
                .trim()
                .to_string();
            let use_local_ocr =
                SendMessageW(GetDlgItem(dlg, ID_LOCAL_OCR as i32), BM_GETCHECK, 0, 0) as usize
                    == BST_CHECKED;
            let live_execute =
                SendMessageW(GetDlgItem(dlg, ID_LIVE_EXEC as i32), BM_GETCHECK, 0, 0) as usize
                    == BST_CHECKED;
            let poll_interval_ms = read_window_text(GetDlgItem(dlg, ID_POLL_MS as i32))
                .trim()
                .parse::<u64>()
                .unwrap_or(280)
                .clamp(120, 5000);

            OverlaySettingsUpdate {
                perception_profile_id: ACTIVE_CUSTOM_PROFILE_ID.to_string(),
                perception_provider: provider.clone(),
                perception_base_url: base_url.clone(),
                perception_model: model.clone(),
                perception_api_key: api_key.clone(),
                reasoning_profile_id: ACTIVE_CUSTOM_PROFILE_ID.to_string(),
                reasoning_provider: provider,
                reasoning_base_url: base_url,
                reasoning_model: model,
                reasoning_api_key: api_key,
                live_execute,
                poll_interval_ms,
                use_local_ocr,
            }
        }
    }

    fn handle_save_settings(st: &OverlayState, dlg: HWND) {
        let upd = read_settings_form(dlg);
        let hybrid_rt = unsafe {
            SendMessageW(GetDlgItem(dlg, ID_HYBRID_RT as i32), BM_GETCHECK, 0, 0) as usize
                == BST_CHECKED
        };
        st.hybrid_realtime.store(hybrid_rt, Ordering::SeqCst);
        let poll = upd.poll_interval_ms;
        match st.coord.apply_and_save_overlay_settings(upd) {
            Ok(()) => {
                *st.poll_interval_ms.lock().unwrap() = poll;
                let msg = "Đã lưu cấu hình.".to_string();
                *st.settings_status.lock().unwrap() = msg.clone();
                unsafe {
                    set_window_text(GetDlgItem(dlg, ID_STATUS_LBL as i32), &msg);
                }
                set_notice(st, "Đã lưu Provider / URL / Model.");
            }
            Err(err) => {
                let msg = format!("Lỗi lưu: {err}");
                *st.settings_status.lock().unwrap() = msg.clone();
                unsafe {
                    set_window_text(GetDlgItem(dlg, ID_STATUS_LBL as i32), &msg);
                }
            }
        }
    }

    fn handle_test_connection(st: &OverlayState, dlg: HWND) {
        let upd = read_settings_form(dlg);
        let msg = "Đang kiểm tra kết nối...".to_string();
        *st.settings_status.lock().unwrap() = msg.clone();
        unsafe {
            set_window_text(GetDlgItem(dlg, ID_STATUS_LBL as i32), &msg);
        }
        let st_arc = Arc::clone(state().unwrap());
        st.rt.spawn(async move {
            let rep = st_arc
                .coord
                .test_connection(ConnectionProbeRequest {
                    profile_id: None,
                    provider: Some(upd.reasoning_provider.clone()),
                    base_url: Some(upd.reasoning_base_url.clone()),
                    model: Some(upd.reasoning_model.clone()),
                    api_key: upd.reasoning_api_key.clone(),
                })
                .await;

            let summary = if rep.ok {
                format!("Kết nối OK ({}ms)", rep.latency_ms)
            } else {
                format!("Lỗi: {}", truncate_chars(&rep.message, 46))
            };
            *st_arc.settings_status.lock().unwrap() = summary.clone();
            set_notice(&st_arc, summary);
            let cfg_w = *st_arc.cfg_hwnd.lock().unwrap();
            if cfg_w != 0 {
                unsafe {
                    PostMessageW(cfg_w, WM_APP_REFRESH, 0, 0);
                }
            }
        });
    }

    fn paint_hud(hwnd: HWND, st: &OverlayState) {
        let mut ps = PAINTSTRUCT {
            hdc: 0,
            f_erase: 0,
            rc_paint: RECT::default(),
            f_restore: 0,
            f_inc_update: 0,
            rgb_reserved: [0; 32],
        };
        let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
        if hdc == 0 {
            return;
        }

        let (tele, _) = build_telemetry(st);
        let lines = format_hud_lines(&tele);
        let hover = *st.hover_btn.lock().unwrap();

        unsafe {
            let mem_dc = CreateCompatibleDC(hdc);
            let bmp = CreateCompatibleBitmap(hdc, HUD_W, HUD_H);
            let old_bmp = SelectObject(mem_dc, bmp);

            let br_bg = CreateSolidBrush(rgb(16, 19, 25));
            let br_hdr = CreateSolidBrush(rgb(23, 27, 36));
            let br_ftr = CreateSolidBrush(rgb(20, 24, 32));
            let br_hover = CreateSolidBrush(rgb(42, 50, 65));
            let br_border = CreateSolidBrush(rgb(44, 52, 66));

            let full_rc = RECT { left: 0, top: 0, right: HUD_W, bottom: HUD_H };
            let hdr_rc = RECT { left: 1, top: 1, right: HUD_W - 1, bottom: HEADER_H };
            let ftr_rc = RECT {
                left: 1,
                top: HUD_H - FOOTER_H,
                right: HUD_W - 1,
                bottom: HUD_H - 1,
            };

            FillRect(mem_dc, &full_rc, br_border);
            let inner_rc = RECT { left: 1, top: 1, right: HUD_W - 1, bottom: HUD_H - 1 };
            FillRect(mem_dc, &inner_rc, br_bg);
            FillRect(mem_dc, &hdr_rc, br_hdr);
            FillRect(mem_dc, &ftr_rc, br_ftr);

            let dot_color = if lines.is_error {
                rgb(248, 81, 73)
            } else if lines.is_running && tele.live_execute {
                rgb(63, 185, 80)
            } else if lines.is_running {
                rgb(210, 153, 34)
            } else {
                rgb(110, 118, 129)
            };
            let br_dot = CreateSolidBrush(dot_color);
            let pen_dot = CreatePen(0, 1, dot_color);
            let old_br = SelectObject(mem_dc, br_dot);
            let old_pen = SelectObject(mem_dc, pen_dot);
            Ellipse(mem_dc, 9, 9, 17, 17);
            SelectObject(mem_dc, old_br);
            SelectObject(mem_dc, old_pen);
            DeleteObject(br_dot);
            DeleteObject(pen_dot);

            SetBkMode(mem_dc, TRANSPARENT);

            let old_font = SelectObject(mem_dc, st.font_title);
            SetTextColor(mem_dc, rgb(230, 237, 243));
            let hdr_text = to_wide(&format!(
                "TFT AI · {} · {}",
                lines.status_badge, lines.mode_badge
            ));
            let mut r_hdr_txt = RECT {
                left: 22,
                top: 1,
                right: HUD_W - 74,
                bottom: HEADER_H,
            };
            DrawTextW(
                mem_dc,
                hdr_text.as_ptr(),
                -1,
                &mut r_hdr_txt,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
            );

            let (r_play, r_gear, r_close) = btn_rects();
            let btns = [
                (1_u8, r_play, if lines.is_running { "■" } else { "▶" }),
                (2_u8, r_gear, "⚙"),
                (3_u8, r_close, "×"),
            ];
            for (id, mut rc, glyph) in btns {
                if hover == id {
                    FillRect(mem_dc, &rc, br_hover);
                }
                SetTextColor(
                    mem_dc,
                    if id == 1 && lines.is_running {
                        rgb(248, 81, 73)
                    } else if id == 1 {
                        rgb(63, 185, 80)
                    } else {
                        rgb(201, 209, 217)
                    },
                );
                let g = to_wide(glyph);
                DrawTextW(
                    mem_dc,
                    g.as_ptr(),
                    -1,
                    &mut rc,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
            }

            SelectObject(mem_dc, st.font_body);
            let draw_line = |y: i32, text: &str, color: u32| {
                SetTextColor(mem_dc, color);
                let w = to_wide(text);
                let mut rc = RECT {
                    left: 9,
                    top: y,
                    right: HUD_W - 9,
                    bottom: y + 16,
                };
                DrawTextW(
                    mem_dc,
                    w.as_ptr(),
                    -1,
                    &mut rc,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
                );
            };

            draw_line(30, &lines.board_line, rgb(230, 237, 243));
            draw_line(47, &lines.strategy_line, rgb(180, 212, 245));
            draw_line(64, &lines.metrics_line, rgb(139, 148, 158));

            let pen_div = CreatePen(0, 1, rgb(34, 41, 54));
            let prev_pen = SelectObject(mem_dc, pen_div);
            let mut dummy = POINT::default();
            MoveToEx(mem_dc, 8, 84, &mut dummy);
            LineTo(mem_dc, HUD_W - 8, 84);
            SelectObject(mem_dc, prev_pen);
            DeleteObject(pen_div);

            for (idx, line) in lines.comm_lines.iter().enumerate() {
                let col = if line.starts_with('!') {
                    rgb(248, 128, 120)
                } else if line.starts_with('›') {
                    rgb(220, 228, 236)
                } else {
                    rgb(148, 158, 170)
                };
                draw_line(88 + (idx as i32) * 16, line, col);
            }

            SelectObject(mem_dc, st.font_small);
            SetTextColor(mem_dc, rgb(118, 128, 140));
            let ftr_txt = to_wide("F9 Dừng khẩn  ·  Insert Cài đặt");
            let mut r_ftr = RECT {
                left: 9,
                top: HUD_H - FOOTER_H,
                right: HUD_W - 9,
                bottom: HUD_H - 1,
            };
            DrawTextW(
                mem_dc,
                ftr_txt.as_ptr(),
                -1,
                &mut r_ftr,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );

            SelectObject(mem_dc, old_font);
            BitBlt(hdc, 0, 0, HUD_W, HUD_H, mem_dc, 0, 0, SRCCOPY);

            SelectObject(mem_dc, old_bmp);
            DeleteObject(bmp);
            DeleteDC(mem_dc);
            DeleteObject(br_bg);
            DeleteObject(br_hdr);
            DeleteObject(br_ftr);
            DeleteObject(br_hover);
            DeleteObject(br_border);
            EndPaint(hwnd, &ps);
        }
    }

    fn tick_overlay(hwnd: HWND, st: &OverlayState) {
        let ins_down = (unsafe { GetAsyncKeyState(VK_INSERT) } as u16 & 0x8000) != 0;
        let ins_prev = st.insert_was_down.swap(ins_down, Ordering::SeqCst);
        if ins_down && !ins_prev {
            toggle_settings_window(st);
        }

        let f9_down = (unsafe { GetAsyncKeyState(VK_F9) } as u16 & 0x8000) != 0;
        let f9_prev = st.f9_was_down.swap(f9_down, Ordering::SeqCst);
        if f9_down && !f9_prev {
            st.coord.autoplay().stop();
            st.coord.clickbotz().stop_active();
            set_notice(st, "F9: Đã ngắt khẩn cấp.");
        }

        let cfg_open = {
            let cw = *st.cfg_hwnd.lock().unwrap();
            cw != 0 && unsafe { IsWindowVisible(cw) } != 0
        };

        // Never call SetWindowPos(HWND_TOPMOST) on HUD while Settings is open —
        // Z-order churn immediately cancels open ComboBox dropdown popups in Win32!
        if !cfg_open {
            let cb = st.coord.clickbotz().config_snapshot();
            let probe = probe_tft_window(&cb.target_window_title, &cb.target_window_exe);

            if let Some(p) = &probe {
                *st.last_tft_hwnd.lock().unwrap() = p.hwnd;
                if p.is_iconic {
                    if unsafe { IsWindowVisible(hwnd) } != 0 {
                        unsafe {
                            ShowWindow(hwnd, SW_HIDE);
                        }
                        *st.last_hud_pos.lock().unwrap() = None;
                    }
                    return;
                }
                if !st.dragging.load(Ordering::SeqCst) {
                    let ox = *st.offset_x.lock().unwrap();
                    let oy = *st.offset_y.lock().unwrap();
                    let (hx, hy) = compute_hud_anchor(Some(&p.rect), ox, oy);
                    let mut prev = st.last_hud_pos.lock().unwrap();
                    let hidden = unsafe { IsWindowVisible(hwnd) } == 0;
                    if hidden || *prev != Some((hx, hy)) {
                        *prev = Some((hx, hy));
                        drop(prev);
                        unsafe {
                            SetWindowPos(
                                hwnd,
                                HWND_TOPMOST,
                                hx,
                                hy,
                                0,
                                0,
                                SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                            );
                        }
                    }
                }
            } else {
                *st.last_tft_hwnd.lock().unwrap() = 0;
                if unsafe { IsWindowVisible(hwnd) } == 0 {
                    unsafe {
                        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                    }
                }
            }
        }

        unsafe {
            InvalidateRect(hwnd, std::ptr::null(), 0);
        }
    }

    extern "system" fn hud_wnd_proc(
        hwnd: HWND,
        msg: UINT,
        w_param: WPARAM,
        l_param: LPARAM,
    ) -> LRESULT {
        let Some(st) = state() else {
            return unsafe { DefWindowProcW(hwnd, msg, w_param, l_param) };
        };

        match msg {
            WM_ERASEBKGND => 1,
            WM_MOUSEACTIVATE => MA_NOACTIVATE,
            WM_PAINT => {
                paint_hud(hwnd, st);
                0
            }
            WM_APP_REFRESH => {
                unsafe {
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
                0
            }
            WM_TIMER => {
                tick_overlay(hwnd, st);
                0
            }
            WM_MOUSEMOVE => {
                let x = (l_param & 0xFFFF) as i16 as i32;
                let y = ((l_param >> 16) & 0xFFFF) as i16 as i32;
                if st.dragging.load(Ordering::SeqCst) {
                    let mut cur = POINT::default();
                    unsafe {
                        GetCursorPos(&mut cur);
                    }
                    let start = *st.drag_start_cursor.lock().unwrap();
                    let (sox, soy) = *st.drag_start_offset.lock().unwrap();
                    let next_ox = (sox + (cur.x - start.x)).clamp(0, 1200);
                    let next_oy = (soy + (cur.y - start.y)).clamp(0, 600);
                    *st.offset_x.lock().unwrap() = next_ox;
                    *st.offset_y.lock().unwrap() = next_oy;
                    let cb = st.coord.clickbotz().config_snapshot();
                    let probe = probe_tft_window(&cb.target_window_title, &cb.target_window_exe);
                    let (hx, hy) =
                        compute_hud_anchor(probe.as_ref().map(|p| &p.rect), next_ox, next_oy);
                    *st.last_hud_pos.lock().unwrap() = Some((hx, hy));
                    unsafe {
                        SetWindowPos(
                            hwnd,
                            HWND_TOPMOST,
                            hx,
                            hy,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOACTIVATE,
                        );
                    }
                    return 0;
                }
                let hit = hit_test_header_btn(x, y);
                let mut prev = st.hover_btn.lock().unwrap();
                if *prev != hit {
                    *prev = hit;
                    drop(prev);
                    unsafe {
                        InvalidateRect(hwnd, std::ptr::null(), 0);
                    }
                }
                0
            }
            WM_LBUTTONDOWN => {
                let x = (l_param & 0xFFFF) as i16 as i32;
                let y = ((l_param >> 16) & 0xFFFF) as i16 as i32;
                match hit_test_header_btn(x, y) {
                    1 => toggle_autoplay(st),
                    2 => toggle_settings_window(st),
                    3 => {
                        st.coord.autoplay().stop();
                        st.coord.clickbotz().stop_active();
                        unsafe {
                            DestroyWindow(hwnd);
                        }
                    }
                    _ if y <= HEADER_H => {
                        let mut cur = POINT::default();
                        unsafe {
                            GetCursorPos(&mut cur);
                            SetCapture(hwnd);
                        }
                        *st.drag_start_cursor.lock().unwrap() = cur;
                        *st.drag_start_offset.lock().unwrap() =
                            (*st.offset_x.lock().unwrap(), *st.offset_y.lock().unwrap());
                        st.dragging.store(true, Ordering::SeqCst);
                    }
                    _ => {}
                }
                0
            }
            WM_LBUTTONUP => {
                if st.dragging.swap(false, Ordering::SeqCst) {
                    unsafe {
                        ReleaseCapture();
                    }
                }
                0
            }
            WM_DESTROY => {
                st.coord.autoplay().stop();
                st.coord.clickbotz().stop_active();
                unsafe {
                    KillTimer(hwnd, TIMER_ID);
                    let cfg_w = *st.cfg_hwnd.lock().unwrap();
                    if cfg_w != 0 {
                        DestroyWindow(cfg_w);
                    }
                    PostQuitMessage(0);
                }
                0
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, w_param, l_param) },
        }
    }

    extern "system" fn settings_wnd_proc(
        hwnd: HWND,
        msg: UINT,
        w_param: WPARAM,
        l_param: LPARAM,
    ) -> LRESULT {
        let Some(st) = state() else {
            return unsafe { DefWindowProcW(hwnd, msg, w_param, l_param) };
        };

        match msg {
            WM_CLOSE => {
                unsafe {
                    ShowWindow(hwnd, SW_HIDE);
                }
                let tft = *st.last_tft_hwnd.lock().unwrap();
                if tft != 0 {
                    unsafe {
                        SetForegroundWindow(tft);
                    }
                }
                0
            }
            WM_APP_REFRESH => {
                let txt = st.settings_status.lock().unwrap().clone();
                unsafe {
                    set_window_text(GetDlgItem(hwnd, ID_STATUS_LBL as i32), &txt);
                }
                0
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
                let hdc = w_param as HDC;
                unsafe {
                    SetTextColor(hdc, rgb(225, 232, 240));
                    SetBkColor(hdc, rgb(22, 26, 34));
                }
                st.dark_bg_brush
            }
            WM_CTLCOLOREDIT => {
                let hdc = w_param as HDC;
                unsafe {
                    SetTextColor(hdc, rgb(235, 240, 245));
                    SetBkColor(hdc, rgb(32, 38, 49));
                }
                st.edit_bg_brush
            }
            WM_COMMAND => {
                let ctrl_id = (w_param & 0xFFFF) as isize;
                let code = ((w_param >> 16) & 0xFFFF) as u16;
                match ctrl_id {
                    ID_PROVIDER if code == CBN_SELCHANGE => {
                        let sel = unsafe {
                            combo_selected_text(GetDlgItem(hwnd, ID_PROVIDER as i32), PROVIDERS)
                        };
                        let cur_url = unsafe {
                            read_window_text(GetDlgItem(hwnd, ID_BASE_URL as i32))
                        };
                        // Auto-fill default URL only when URL box is empty or matches another provider default
                        let is_known_default = cur_url.trim().is_empty()
                            || PROVIDERS.iter().any(|p| {
                                ProviderKind::from_loose(p)
                                    .default_base_url()
                                    .eq_ignore_ascii_case(cur_url.trim())
                            });
                        if is_known_default {
                            let def_url = ProviderKind::from_loose(&sel).default_base_url();
                            if !def_url.is_empty() && sel != "openai_compatible" {
                                unsafe {
                                    set_window_text(
                                        GetDlgItem(hwnd, ID_BASE_URL as i32),
                                        def_url,
                                    );
                                }
                            }
                        }
                    }
                    ID_SHOW_KEY => unsafe {
                        let show = SendMessageW(
                            GetDlgItem(hwnd, ID_SHOW_KEY as i32),
                            BM_GETCHECK,
                            0,
                            0,
                        ) as usize
                            == BST_CHECKED;
                        let ch: usize = if show { 0 } else { '*' as usize };
                        let ak = GetDlgItem(hwnd, ID_API_KEY as i32);
                        SendMessageW(ak, EM_SETPASSWORDCHAR, ch, 0);
                        InvalidateRect(ak, std::ptr::null(), 1);
                    },
                    ID_BTN_TEST => handle_test_connection(st, hwnd),
                    ID_BTN_SAVE => handle_save_settings(st, hwnd),
                    ID_BTN_CLOSE => {
                        unsafe {
                            ShowWindow(hwnd, SW_HIDE);
                        }
                        let tft = *st.last_tft_hwnd.lock().unwrap();
                        if tft != 0 {
                            unsafe {
                                SetForegroundWindow(tft);
                            }
                        }
                    }
                    _ => {}
                }
                0
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, w_param, l_param) },
        }
    }

    fn build_settings_window(hinst: HINSTANCE, owner: HWND, st: &OverlayState) -> Result<HWND> {
        let cls = to_wide("TFT_SYNAPSE_CFG_CLS");
        let wc = WNDCLASSEXW {
            cb_size: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfn_wnd_proc: settings_wnd_proc,
            cb_cls_extra: 0,
            cb_wnd_extra: 0,
            h_instance: hinst,
            h_icon: 0,
            h_cursor: unsafe { LoadCursorW(0, IDC_ARROW as *const u16) },
            hbr_background: st.dark_bg_brush,
            lpsz_menu_name: std::ptr::null(),
            lpsz_class_name: cls.as_ptr(),
            h_icon_sm: 0,
        };
        unsafe {
            RegisterClassExW(&wc);
        }

        let title = to_wide("Cài đặt TFT AI");
        let dlg = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                cls.as_ptr(),
                title.as_ptr(),
                WS_POPUP | WS_CAPTION | WS_SYSMENU,
                40,
                220,
                366,
                310,
                owner,
                0,
                hinst,
                0,
            )
        };
        if dlg == 0 {
            bail!("Failed to create Settings overlay window");
        }
        unsafe {
            let _ = SetWindowDisplayAffinity(dlg, WDA_EXCLUDEFROMCAPTURE);
        }

        let add_ctrl = |class: &str,
                        text: &str,
                        ex: u32,
                        style: u32,
                        x: i32,
                        y: i32,
                        w: i32,
                        h: i32,
                        id: isize| {
            let c = to_wide(class);
            let t = to_wide(text);
            let hw = unsafe {
                CreateWindowExW(
                    ex,
                    c.as_ptr(),
                    t.as_ptr(),
                    WS_CHILD | WS_VISIBLE | style,
                    x,
                    y,
                    w,
                    h,
                    dlg,
                    id,
                    hinst,
                    0,
                )
            };
            unsafe {
                SendMessageW(hw, WM_SETFONT, st.font_ui as usize, 1);
            }
            hw
        };

        let mut y = 12;
        let lbl_x = 12;
        let inp_x = 84;
        let inp_w = 262;

        add_ctrl("STATIC", "Provider", 0, SS_LEFT, lbl_x, y + 3, 68, 18, 0);
        add_ctrl(
            "COMBOBOX",
            "",
            0,
            CBS_DROPDOWNLIST | WS_VSCROLL | WS_TABSTOP,
            inp_x,
            y,
            inp_w,
            180,
            ID_PROVIDER,
        );
        y += 28;

        add_ctrl("STATIC", "Base URL", 0, SS_LEFT, lbl_x, y + 3, 68, 18, 0);
        add_ctrl(
            "EDIT",
            "",
            WS_EX_CLIENTEDGE,
            ES_AUTOHSCROLL | WS_TABSTOP,
            inp_x,
            y,
            inp_w,
            22,
            ID_BASE_URL,
        );
        y += 28;

        add_ctrl("STATIC", "API Key", 0, SS_LEFT, lbl_x, y + 3, 68, 18, 0);
        add_ctrl(
            "EDIT",
            "",
            WS_EX_CLIENTEDGE,
            ES_AUTOHSCROLL | ES_PASSWORD | WS_TABSTOP,
            inp_x,
            y,
            inp_w - 56,
            22,
            ID_API_KEY,
        );
        add_ctrl(
            "BUTTON",
            "Hiện",
            0,
            BS_AUTOCHECKBOX | WS_TABSTOP,
            inp_x + inp_w - 50,
            y + 2,
            50,
            18,
            ID_SHOW_KEY,
        );
        y += 28;

        add_ctrl("STATIC", "Model", 0, SS_LEFT, lbl_x, y + 3, 68, 18, 0);
        add_ctrl(
            "EDIT",
            "",
            WS_EX_CLIENTEDGE,
            ES_AUTOHSCROLL | WS_TABSTOP,
            inp_x,
            y,
            inp_w,
            22,
            ID_MODEL,
        );
        y += 28;

        add_ctrl(
            "BUTTON",
            "Local OCR (không cần Vision — dùng được model text-only)",
            0,
            BS_AUTOCHECKBOX | WS_TABSTOP,
            lbl_x,
            y + 2,
            338,
            18,
            ID_LOCAL_OCR,
        );
        y += 24;

        add_ctrl(
            "BUTTON",
            "Hybrid Realtime (~200ms mua/roll/xếp trong vòng)",
            0,
            BS_AUTOCHECKBOX | WS_TABSTOP,
            lbl_x,
            y + 2,
            338,
            18,
            ID_HYBRID_RT,
        );
        y += 24;

        add_ctrl(
            "BUTTON",
            "Đánh thật (Live)",
            0,
            BS_AUTOCHECKBOX | WS_TABSTOP,
            lbl_x,
            y + 2,
            150,
            18,
            ID_LIVE_EXEC,
        );
        add_ctrl("STATIC", "Chu kỳ (ms)", 0, SS_LEFT, 178, y + 3, 74, 18, 0);
        add_ctrl(
            "EDIT",
            "280",
            WS_EX_CLIENTEDGE,
            ES_AUTOHSCROLL | WS_TABSTOP,
            256,
            y,
            90,
            22,
            ID_POLL_MS,
        );
        y += 28;

        add_ctrl(
            "STATIC",
            "Nhập URL, API Key, Model rồi bấm Lưu.",
            0,
            SS_LEFT,
            lbl_x,
            y,
            334,
            18,
            ID_STATUS_LBL,
        );
        y += 24;

        add_ctrl(
            "BUTTON",
            "Test Kết Nối",
            0,
            BS_PUSHBUTTON | WS_TABSTOP,
            lbl_x,
            y,
            106,
            26,
            ID_BTN_TEST,
        );
        add_ctrl(
            "BUTTON",
            "Lưu",
            0,
            BS_PUSHBUTTON | WS_TABSTOP,
            126,
            y,
            106,
            26,
            ID_BTN_SAVE,
        );
        add_ctrl(
            "BUTTON",
            "Đóng",
            0,
            BS_PUSHBUTTON | WS_TABSTOP,
            240,
            y,
            106,
            26,
            ID_BTN_CLOSE,
        );

        Ok(dlg)
    }

    pub fn run_overlay_loop(
        coord: Arc<HarnessCoordinator>,
        rt_handle: tokio::runtime::Handle,
    ) -> Result<()> {
        let hinst = unsafe { GetModuleHandleW(std::ptr::null()) };
        let st = Arc::new(OverlayState {
            coord,
            rt: rt_handle,
            hud_hwnd: Mutex::new(0),
            cfg_hwnd: Mutex::new(0),
            last_tft_hwnd: Mutex::new(0),
            offset_x: Mutex::new(8),
            offset_y: Mutex::new(42),
            last_hud_pos: Mutex::new(None),
            dragging: AtomicBool::new(false),
            drag_start_cursor: Mutex::new(POINT::default()),
            drag_start_offset: Mutex::new((8, 42)),
            hover_btn: Mutex::new(0),
            poll_interval_ms: Mutex::new(280),
            hybrid_realtime: AtomicBool::new(true),
            notice: Mutex::new(None),
            settings_status: Mutex::new("Nhập URL, API Key, Model rồi bấm Lưu.".to_string()),
            insert_was_down: AtomicBool::new(false),
            f9_was_down: AtomicBool::new(false),
            dark_bg_brush: unsafe { CreateSolidBrush(rgb(22, 26, 34)) },
            edit_bg_brush: unsafe { CreateSolidBrush(rgb(32, 38, 49)) },
            font_title: create_ui_font(-12, true),
            font_body: create_ui_font(-12, false),
            font_small: create_ui_font(-11, false),
            font_ui: create_ui_font(-13, false),
        });
        let _ = OVERLAY_STATE.set(Arc::clone(&st));

        let cls = to_wide("TFT_SYNAPSE_HUD_CLS");
        let wc = WNDCLASSEXW {
            cb_size: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfn_wnd_proc: hud_wnd_proc,
            cb_cls_extra: 0,
            cb_wnd_extra: 0,
            h_instance: hinst,
            h_icon: 0,
            h_cursor: unsafe { LoadCursorW(0, IDC_ARROW as *const u16) },
            hbr_background: 0,
            lpsz_menu_name: std::ptr::null(),
            lpsz_class_name: cls.as_ptr(),
            h_icon_sm: 0,
        };
        unsafe {
            RegisterClassExW(&wc);
        }

        let cb = st.coord.clickbotz().config_snapshot();
        let init_probe = probe_tft_window(&cb.target_window_title, &cb.target_window_exe);
        let (init_x, init_y) = compute_hud_anchor(init_probe.as_ref().map(|p| &p.rect), 8, 42);
        *st.last_hud_pos.lock().unwrap() = Some((init_x, init_y));

        let hud_title = to_wide("TFT AI Overlay");
        let hud = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_NOACTIVATE,
                cls.as_ptr(),
                hud_title.as_ptr(),
                WS_POPUP | WS_VISIBLE,
                init_x,
                init_y,
                HUD_W,
                HUD_H,
                0,
                0,
                hinst,
                0,
            )
        };
        if hud == 0 {
            bail!("Failed to create TFT AI HUD overlay window");
        }
        *st.hud_hwnd.lock().unwrap() = hud;

        unsafe {
            SetLayeredWindowAttributes(hud, 0, 234, LWA_ALPHA);
            let _ = SetWindowDisplayAffinity(hud, WDA_EXCLUDEFROMCAPTURE);
            ShowWindow(hud, SW_SHOWNOACTIVATE);
            SetTimer(hud, TIMER_ID, 120, 0);
        }

        let cfg_w = build_settings_window(hinst, hud, &st)?;
        *st.cfg_hwnd.lock().unwrap() = cfg_w;
        populate_settings_controls(&st, cfg_w);

        // Pre-warm persistent Win11 OCR worker + 127-item icon cache in background (zero Turn-1 cold start)
        let prewarm_coord = Arc::clone(&st.coord);
        std::thread::spawn(move || {
            prewarm_coord.prewarm_local_ocr();
        });

        let mut msg = MSG::default();
        unsafe {
            while GetMessageW(&mut msg, 0, 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            DeleteObject(st.dark_bg_brush);
            DeleteObject(st.edit_bg_brush);
            DeleteObject(st.font_title);
            DeleteObject(st.font_body);
            DeleteObject(st.font_small);
            DeleteObject(st.font_ui);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::autoplay::AutoPlayTurnLog;

    #[test]
    fn hud_anchor_tracks_tft_top_left_and_falls_back_cleanly() {
        let rc = WindowRect {
            x: 277,
            y: 132,
            width: 1366,
            height: 768,
            tolerance_px: 4,
        };
        assert_eq!(compute_hud_anchor(Some(&rc), 8, 42), (285, 174));
        assert_eq!(compute_hud_anchor(None, 8, 42), (16, 48));
    }

    #[test]
    fn hud_lines_format_running_telemetry_and_comm_concisely() {
        let tele = OverlayTelemetry {
            tft_found: true,
            tft_focused: true,
            live_execute: true,
            active_provider: "openai_compatible".into(),
            active_model: "gpt-4.1-mini".into(),
            autoplay: Some(AutoPlayStatus {
                state: "running".into(),
                running: true,
                dry_run: false,
                turns_completed: 4,
                frames_captured: 11,
                frames_skipped_unchanged: 3,
                consecutive_errors: 0,
                last_frame_hash: Some("abcd".into()),
                last_stage: Some("3-2".into()),
                last_screen_phase: Some("prep".into()),
                last_error: None,
                recent_logs: vec![AutoPlayTurnLog {
                    timestamp: "2026-12-11T09:00:00Z".into(),
                    turn_number: 4,
                    stage: "3-2".into(),
                    screen_phase: "prep".into(),
                    frame_hash: "abcd".into(),
                    target_comp: "K/DA Ahri".into(),
                    econ_action: "LEVEL".into(),
                    planned_actions: vec!["Buy Ahri".into(), "Slam Blue Buff".into()],
                    execution_status: "completed".into(),
                    executed_steps: 3,
                    latency_ms: 412,
                    note: "ok".into(),
                }],
            }),
            observation: Some(BoardObservation {
                stage: "3-2".into(),
                hp: 84,
                gold: 32,
                level: 6,
                screen_phase: Some("prep".into()),
                ..Default::default()
            }),
            decision: Some(CoachDecision {
                target_comp: "K/DA Ahri".into(),
                econ_action: "LEVEL".into(),
                ..Default::default()
            }),
            custom_notice: None,
        };
        let hud = format_hud_lines(&tele);
        assert_eq!(hud.status_badge, "CHẠY");
        assert_eq!(hud.mode_badge, "LIVE");
        assert!(hud.is_running && !hud.is_error);
        assert!(hud.board_line.contains("3-2") && hud.board_line.contains("Lv6"));
        assert!(hud.strategy_line.contains("K/DA Ahri") && hud.strategy_line.contains("LEVEL"));
        assert!(hud.metrics_line.contains("412ms") && hud.metrics_line.contains("gpt-4.1-mini"));
        assert_eq!(hud.comm_lines.len(), 2);
        assert!(hud.comm_lines[0].contains("Buy Ahri"));
    }
}
