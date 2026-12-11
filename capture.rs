use crate::automation::WindowRect;
use anyhow::{bail, Context, Result};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::Instant;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CaptureRequest {
    #[serde(default)]
    pub target_window_title: String,
    #[serde(default)]
    pub target_window_exe: String,
    /// When true, falls back to primary monitor capture if target window is not found.
    #[serde(default)]
    pub fallback_primary_screen: bool,
    /// Downscales captured frame proportionally when wider than `max_width` (0 = native size).
    #[serde(default = "default_max_width")]
    pub max_width: u32,
    #[serde(default = "default_jpeg_quality")]
    pub jpeg_quality: u8,
    /// When true (used by Local OCR mode), skips downscale, JPEG compression, and Base64 encoding (~6ms capture).
    #[serde(default)]
    pub skip_jpeg: bool,
}

fn default_max_width() -> u32 {
    1280
}
fn default_jpeg_quality() -> u8 {
    82
}

impl Default for CaptureRequest {
    fn default() -> Self {
        Self {
            target_window_title: "TFT".to_string(),
            target_window_exe: "TFTClient-Win64-Shipping.exe".to_string(),
            fallback_primary_screen: false,
            max_width: default_max_width(),
            jpeg_quality: default_jpeg_quality(),
            skip_jpeg: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapturedFrame {
    pub width: u32,
    pub height: u32,
    pub source_rect: WindowRect,
    pub window_title: Option<String>,
    pub window_exe: Option<String>,
    pub is_focused: bool,
    pub frame_hash: String,
    pub jpeg_bytes_len: usize,
    pub capture_ms: u64,
    pub image_data_url: String,
    /// Uncompressed native-resolution RGB24 pixels (`raw_width * raw_height * 3`) for zero-loss Local OCR / CV.
    #[serde(skip)]
    pub raw_rgb24: Vec<u8>,
    #[serde(skip)]
    pub raw_width: u32,
    #[serde(skip)]
    pub raw_height: u32,
}

impl CapturedFrame {
    pub fn save_jpeg(&self, path: impl AsRef<Path>) -> Result<()> {
        let (_, b64) = self
            .image_data_url
            .split_once(',')
            .context("Invalid JPEG data URL")?;
        let raw = base64::engine::general_purpose::STANDARD
            .decode(b64)
            .context("Base64 decode failed")?;
        if let Some(parent) = path.as_ref().parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        std::fs::write(path, raw)?;
        Ok(())
    }
}

/// Fast FNV-1a 64-bit perceptual/sampled hash over RGB pixels (16x16 stride quantized to 4-bit channels)
/// so tiny cursor/animation noise doesn't trigger spurious hash changes while board/shop changes do.
pub fn compute_frame_state_hash(rgb: &[u8], width: u32, height: u32) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let step_x = (width / 32).max(1) as usize;
    let step_y = (height / 18).max(1) as usize;
    let w = width as usize;
    let h = height as usize;

    let mut y = 0;
    while y < h {
        let mut x = 0;
        while x < w {
            let idx = (y * w + x) * 3;
            if idx + 2 < rgb.len() {
                // Quantize top 5 bits per channel to suppress minor compression/particle noise
                let r = rgb[idx] & 0xF8;
                let g = rgb[idx + 1] & 0xF8;
                let b = rgb[idx + 2] & 0xF8;
                for byte in [r, g, b] {
                    hash ^= u64::from(byte);
                    hash = hash.wrapping_mul(0x0100_0000_01b3);
                }
            }
            x += step_x;
        }
        y += step_y;
    }
    format!("{hash:016x}")
}

/// Box-filter downscale for RGB24 buffer. Pure function, unit-testable off Windows.
pub fn downscale_rgb24(rgb: &[u8], src_w: u32, src_h: u32, max_width: u32) -> (Vec<u8>, u32, u32) {
    if max_width == 0 || src_w <= max_width || src_w == 0 || src_h == 0 {
        return (rgb.to_vec(), src_w, src_h);
    }
    let dst_w = max_width.max(1);
    let dst_h = ((u64::from(src_h) * u64::from(dst_w)) / u64::from(src_w)).max(1) as u32;
    let mut out = vec![0_u8; (dst_w as usize) * (dst_h as usize) * 3];

    for dy in 0..dst_h {
        let sy = ((u64::from(dy) * u64::from(src_h)) / u64::from(dst_h)) as usize;
        for dx in 0..dst_w {
            let sx = ((u64::from(dx) * u64::from(src_w)) / u64::from(dst_w)) as usize;
            let s_idx = (sy * (src_w as usize) + sx) * 3;
            let d_idx = ((dy as usize) * (dst_w as usize) + (dx as usize)) * 3;
            if s_idx + 2 < rgb.len() && d_idx + 2 < out.len() {
                out[d_idx] = rgb[s_idx];
                out[d_idx + 1] = rgb[s_idx + 1];
                out[d_idx + 2] = rgb[s_idx + 2];
            }
        }
    }
    (out, dst_w, dst_h)
}

pub fn encode_rgb24_to_jpeg(rgb: &[u8], width: u32, height: u32, quality: u8) -> Result<Vec<u8>> {
    if width == 0 || height == 0 || width > u32::from(u16::MAX) || height > u32::from(u16::MAX) {
        bail!("Invalid JPEG dimensions {width}x{height}");
    }
    let mut buf = Vec::with_capacity((width as usize * height as usize) / 8);
    let encoder = jpeg_encoder::Encoder::new(&mut buf, quality.clamp(30, 98));
    encoder
        .encode(rgb, width as u16, height as u16, jpeg_encoder::ColorType::Rgb)
        .context("JPEG encoding failed")?;
    Ok(buf)
}

pub fn capture_window_jpeg(req: &CaptureRequest) -> Result<CapturedFrame> {
    win32_capture::capture_window_jpeg(req)
}

#[cfg(windows)]
mod win32_capture {
    use super::*;
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    type HWND = isize;
    type HDC = isize;
    type HBITMAP = isize;
    type HGDIOBJ = isize;
    type HANDLE = isize;
    type BOOL = i32;

    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const SRCCOPY: u32 = 0x00CC_0020;
    const CAPTUREBLT: u32 = 0x4000_0000;
    const BI_RGB: u32 = 0;
    const DIB_RGB_COLORS: u32 = 0;
    const SM_CXSCREEN: i32 = 0;
    const SM_CYSCREEN: i32 = 1;
    const PW_CLIENTONLY: u32 = 1;
    const PW_RENDERFULLCONTENT: u32 = 2;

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
    #[derive(Clone, Copy)]
    struct BITMAPINFOHEADER {
        bi_size: u32,
        bi_width: i32,
        bi_height: i32,
        bi_planes: u16,
        bi_bit_count: u16,
        bi_compression: u32,
        bi_size_image: u32,
        bi_x_pels_per_meter: i32,
        bi_y_pels_per_meter: i32,
        bi_clr_used: u32,
        bi_clr_important: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct BITMAPINFO {
        bmi_header: BITMAPINFOHEADER,
        bmi_colors: [u32; 1],
    }

    #[link(name = "user32")]
    extern "system" {
        fn GetForegroundWindow() -> HWND;
        fn IsWindowVisible(hwnd: HWND) -> BOOL;
        fn GetWindowTextW(hwnd: HWND, lp_string: *mut u16, n_max_count: i32) -> i32;
        fn GetWindowThreadProcessId(hwnd: HWND, lpdw_process_id: *mut u32) -> u32;
        fn GetClientRect(hwnd: HWND, lp_rect: *mut RECT) -> BOOL;
        fn ClientToScreen(hwnd: HWND, lp_point: *mut POINT) -> BOOL;
        fn EnumWindows(
            lp_enum_func: extern "system" fn(HWND, isize) -> BOOL,
            l_param: isize,
        ) -> BOOL;
        fn GetSystemMetrics(n_index: i32) -> i32;
        fn GetDC(hwnd: HWND) -> HDC;
        fn ReleaseDC(hwnd: HWND, hdc: HDC) -> i32;
        fn PrintWindow(hwnd: HWND, hdc_blt: HDC, n_flags: u32) -> BOOL;
    }

    #[link(name = "gdi32")]
    extern "system" {
        fn CreateCompatibleDC(hdc: HDC) -> HDC;
        fn DeleteDC(hdc: HDC) -> BOOL;
        fn CreateCompatibleBitmap(hdc: HDC, cx: i32, cy: i32) -> HBITMAP;
        fn SelectObject(hdc: HDC, h: HGDIOBJ) -> HGDIOBJ;
        fn DeleteObject(ho: HGDIOBJ) -> BOOL;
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
        fn GetDIBits(
            hdc: HDC,
            hbm: HBITMAP,
            start: u32,
            c_lines: u32,
            lpv_bits: *mut u8,
            lpbmi: *mut BITMAPINFO,
            usage: u32,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(dw_desired_access: u32, b_inherit_handle: BOOL, dw_process_id: u32)
            -> HANDLE;
        fn QueryFullProcessImageNameW(
            h_process: HANDLE,
            dw_flags: u32,
            lp_exe_name: *mut u16,
            lpdw_size: *mut u32,
        ) -> BOOL;
        fn CloseHandle(h_object: HANDLE) -> BOOL;
    }

    struct HandleGuard(HANDLE);
    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if self.0 != 0 {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    struct DcReleaseGuard(HWND, HDC);
    impl Drop for DcReleaseGuard {
        fn drop(&mut self) {
            if self.1 != 0 {
                unsafe {
                    ReleaseDC(self.0, self.1);
                }
            }
        }
    }

    struct MemDcGuard(HDC);
    impl Drop for MemDcGuard {
        fn drop(&mut self) {
            if self.0 != 0 {
                unsafe {
                    DeleteDC(self.0);
                }
            }
        }
    }

    struct GdiObjGuard(HGDIOBJ);
    impl Drop for GdiObjGuard {
        fn drop(&mut self) {
            if self.0 != 0 {
                unsafe {
                    DeleteObject(self.0);
                }
            }
        }
    }

    struct TargetWin {
        hwnd: HWND,
        title: String,
        exe: String,
        rect: WindowRect,
    }

    fn inspect_win(hwnd: HWND) -> Option<TargetWin> {
        let mut title_buf = [0_u16; 512];
        let len = unsafe { GetWindowTextW(hwnd, title_buf.as_mut_ptr(), title_buf.len() as i32) };
        let title = if len > 0 {
            OsString::from_wide(&title_buf[..len as usize])
                .to_string_lossy()
                .trim()
                .to_string()
        } else {
            String::new()
        };

        let mut pid = 0_u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut pid);
        }
        let exe = if pid != 0 {
            let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
            let _g = HandleGuard(h);
            if h != 0 {
                let mut buf = [0_u16; 512];
                let mut sz = buf.len() as u32;
                if unsafe { QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut sz) } != 0
                    && sz > 0
                {
                    let full = OsString::from_wide(&buf[..sz as usize])
                        .to_string_lossy()
                        .to_string();
                    Path::new(&full)
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_string()
                } else {
                    String::new()
                }
            } else {
                String::new()
            }
        } else {
            String::new()
        };

        let mut rc = RECT::default();
        let mut origin = POINT::default();
        if unsafe { GetClientRect(hwnd, &mut rc) } == 0
            || unsafe { ClientToScreen(hwnd, &mut origin) } == 0
        {
            return None;
        }
        let w = rc.right - rc.left;
        let h = rc.bottom - rc.top;
        if w <= 0 || h <= 0 {
            return None;
        }
        Some(TargetWin {
            hwnd,
            title,
            exe,
            rect: WindowRect {
                x: origin.x,
                y: origin.y,
                width: w,
                height: h,
                tolerance_px: 4,
            },
        })
    }

    fn matches(win: &TargetWin, title_filter: &str, exe_filter: &str) -> bool {
        let t_ok = title_filter.is_empty()
            || win
                .title
                .to_ascii_lowercase()
                .contains(&title_filter.to_ascii_lowercase());
        let e_ok = exe_filter.is_empty() || win.exe.eq_ignore_ascii_case(exe_filter);
        t_ok && e_ok
    }

    fn find_window(title_filter: &str, exe_filter: &str) -> Option<TargetWin> {
        let fg = unsafe { GetForegroundWindow() };
        if fg != 0 {
            if let Some(w) = inspect_win(fg) {
                if matches(&w, title_filter, exe_filter) {
                    return Some(w);
                }
            }
        }
        struct Ctx<'a> {
            t: &'a str,
            e: &'a str,
            found: Option<TargetWin>,
        }
        extern "system" fn cb(hwnd: HWND, lp: isize) -> BOOL {
            if unsafe { IsWindowVisible(hwnd) } == 0 {
                return 1;
            }
            let ctx = unsafe { &mut *(lp as *mut Ctx<'_>) };
            if let Some(w) = inspect_win(hwnd) {
                if matches(&w, ctx.t, ctx.e) {
                    ctx.found = Some(w);
                    return 0;
                }
            }
            1
        }
        let mut ctx = Ctx {
            t: title_filter,
            e: exe_filter,
            found: None,
        };
        unsafe {
            EnumWindows(cb, (&mut ctx as *mut Ctx<'_>) as isize);
        }
        ctx.found
    }

    fn read_dib_rgb24(mem_dc: HDC, hbmp: HBITMAP, width: i32, height: i32) -> Result<Vec<u8>> {
        let mut bmi = BITMAPINFO {
            bmi_header: BITMAPINFOHEADER {
                bi_size: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                bi_width: width,
                // Negative height requests top-down DIB directly (no vertical flip needed)
                bi_height: -height,
                bi_planes: 1,
                bi_bit_count: 32,
                bi_compression: BI_RGB,
                bi_size_image: 0,
                bi_x_pels_per_meter: 0,
                bi_y_pels_per_meter: 0,
                bi_clr_used: 0,
                bi_clr_important: 0,
            },
            bmi_colors: [0],
        };
        let pixel_count = (width as usize) * (height as usize);
        let mut bgra = vec![0_u8; pixel_count * 4];
        let lines = unsafe {
            GetDIBits(
                mem_dc,
                hbmp,
                0,
                height as u32,
                bgra.as_mut_ptr(),
                &mut bmi,
                DIB_RGB_COLORS,
            )
        };
        if lines == 0 {
            bail!("Win32 GetDIBits failed");
        }
        let mut rgb = Vec::with_capacity(pixel_count * 3);
        for chunk in bgra.chunks_exact(4) {
            rgb.push(chunk[2]); // R
            rgb.push(chunk[1]); // G
            rgb.push(chunk[0]); // B
        }
        Ok(rgb)
    }

    fn is_all_black(rgb: &[u8]) -> bool {
        let step = (rgb.len() / 256).max(3);
        let mut i = 0;
        while i < rgb.len() {
            if rgb[i] != 0 {
                return false;
            }
            i += step;
        }
        true
    }

    pub fn capture_window_jpeg(req: &CaptureRequest) -> Result<CapturedFrame> {
        let started = Instant::now();
        let title_f = req.target_window_title.trim();
        let exe_f = req.target_window_exe.trim();
        let fg = unsafe { GetForegroundWindow() };

        let target = if !title_f.is_empty() || !exe_f.is_empty() {
            find_window(title_f, exe_f)
        } else if fg != 0 {
            inspect_win(fg)
        } else {
            None
        };

        let (hwnd_opt, window_title, window_exe, is_focused, rect) = if let Some(w) = target {
            let focused = fg != 0 && fg == w.hwnd;
            (
                Some(w.hwnd),
                Some(w.title),
                Some(w.exe),
                focused,
                w.rect,
            )
        } else if req.fallback_primary_screen {
            let sw = unsafe { GetSystemMetrics(SM_CXSCREEN) };
            let sh = unsafe { GetSystemMetrics(SM_CYSCREEN) };
            if sw <= 0 || sh <= 0 {
                bail!("Win32 GetSystemMetrics returned invalid screen size {sw}x{sh}");
            }
            (
                None,
                None,
                None,
                false,
                WindowRect {
                    x: 0,
                    y: 0,
                    width: sw,
                    height: sh,
                    tolerance_px: 4,
                },
            )
        } else {
            bail!(
                "Target capture window not found: '{}' ({})",
                title_f,
                exe_f
            );
        };

        let screen_dc = unsafe { GetDC(0) };
        if screen_dc == 0 {
            bail!("Win32 GetDC(0) failed");
        }
        let _screen_guard = DcReleaseGuard(0, screen_dc);

        let mem_dc = unsafe { CreateCompatibleDC(screen_dc) };
        if mem_dc == 0 {
            bail!("Win32 CreateCompatibleDC failed");
        }
        let _mem_guard = MemDcGuard(mem_dc);

        let hbmp = unsafe { CreateCompatibleBitmap(screen_dc, rect.width, rect.height) };
        if hbmp == 0 {
            bail!(
                "Win32 CreateCompatibleBitmap({}x{}) failed",
                rect.width,
                rect.height
            );
        }
        let _bmp_guard = GdiObjGuard(hbmp);
        let old_obj = unsafe { SelectObject(mem_dc, hbmp) };

        // Prefer PrintWindow(PW_CLIENTONLY | PW_RENDERFULLCONTENT) when targeting a specific HWND so overlapping
        // windows (e.g. terminal/chat/browser over part of TFT) never blind OCR; fall back to BitBlt if needed.
        let mut rgb = Vec::new();
        let mut captured_clean = false;
        if let Some(hwnd) = hwnd_opt {
            let pw_ok = unsafe { PrintWindow(hwnd, mem_dc, PW_CLIENTONLY | PW_RENDERFULLCONTENT) }
                != 0;
            if pw_ok {
                if let Ok(pw_rgb) = read_dib_rgb24(mem_dc, hbmp, rect.width, rect.height) {
                    if !is_all_black(&pw_rgb) {
                        rgb = pw_rgb;
                        captured_clean = true;
                    }
                }
            }
        }
        if !captured_clean {
            let blt_ok = unsafe {
                BitBlt(
                    mem_dc,
                    0,
                    0,
                    rect.width,
                    rect.height,
                    screen_dc,
                    rect.x,
                    rect.y,
                    SRCCOPY | CAPTUREBLT,
                )
            } != 0;
            rgb = if blt_ok {
                read_dib_rgb24(mem_dc, hbmp, rect.width, rect.height)?
            } else {
                vec![0_u8; (rect.width as usize) * (rect.height as usize) * 3]
            };
        }

        unsafe {
            SelectObject(mem_dc, old_obj);
        }

        let raw_width = rect.width as u32;
        let raw_height = rect.height as u32;
        if req.skip_jpeg {
            let frame_hash = compute_frame_state_hash(&rgb, raw_width, raw_height);
            return Ok(CapturedFrame {
                width: raw_width,
                height: raw_height,
                source_rect: rect,
                window_title,
                window_exe,
                is_focused,
                frame_hash,
                jpeg_bytes_len: 0,
                capture_ms: started.elapsed().as_millis() as u64,
                image_data_url: String::new(),
                raw_width,
                raw_height,
                raw_rgb24: rgb,
            });
        }

        let (scaled_rgb, out_w, out_h) = downscale_rgb24(
            &rgb,
            raw_width,
            raw_height,
            req.max_width,
        );
        let frame_hash = compute_frame_state_hash(&scaled_rgb, out_w, out_h);
        let jpeg = encode_rgb24_to_jpeg(&scaled_rgb, out_w, out_h, req.jpeg_quality)?;
        let b64 = base64::engine::general_purpose::STANDARD.encode(&jpeg);

        Ok(CapturedFrame {
            width: out_w,
            height: out_h,
            source_rect: rect,
            window_title,
            window_exe,
            is_focused,
            frame_hash,
            jpeg_bytes_len: jpeg.len(),
            capture_ms: started.elapsed().as_millis() as u64,
            image_data_url: format!("data:image/jpeg;base64,{b64}"),
            raw_width,
            raw_height,
            raw_rgb24: rgb,
        })
    }
}

#[cfg(not(windows))]
mod win32_capture {
    use super::*;

    pub fn capture_window_jpeg(_req: &CaptureRequest) -> Result<CapturedFrame> {
        bail!("Native Win32 screen capture is only supported on Windows")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downscale_hash_and_jpeg_encode_roundtrip_work() {
        let w = 64_u32;
        let h = 36_u32;
        let mut rgb = vec![0_u8; (w * h * 3) as usize];
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 3) as usize;
                rgb[idx] = (x * 4) as u8;
                rgb[idx + 1] = (y * 6) as u8;
                rgb[idx + 2] = 128;
            }
        }
        let (scaled, sw, sh) = downscale_rgb24(&rgb, w, h, 32);
        assert_eq!((sw, sh), (32, 18));

        let h1 = compute_frame_state_hash(&scaled, sw, sh);
        let h2 = compute_frame_state_hash(&scaled, sw, sh);
        assert_eq!(h1, h2);
        assert_eq!(h1.len(), 16);

        let mut modified = scaled.clone();
        for b in modified.iter_mut().take(300) {
            *b = b.wrapping_add(80);
        }
        assert_ne!(h1, compute_frame_state_hash(&modified, sw, sh));

        let jpeg = encode_rgb24_to_jpeg(&scaled, sw, sh, 80).unwrap();
        assert!(jpeg.len() > 100);
        assert_eq!(&jpeg[..2], &[0xFF, 0xD8]); // JPEG SOI marker
    }
}
