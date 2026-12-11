use crate::domain::{CoachDecision, GroundedPacket};
use crate::recipes::normalize_key;
use anyhow::{anyhow, bail, Context, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Mirrors `StepKinds` from ClickBotz v2 (1..=6) plus native Rust auto-player extensions (7=DragDrop, 8=HoverKey).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MacroStepKind {
    LeftClick,
    RightClick,
    KeyPress,
    Wait,
    WaitColor,
    WaitColorClick,
    DragDrop,
    HoverKey,
}

impl MacroStepKind {
    pub fn to_clickbotz_id(self) -> u8 {
        match self {
            Self::LeftClick => 1,
            Self::RightClick => 2,
            Self::KeyPress => 3,
            Self::Wait => 4,
            Self::WaitColor => 5,
            Self::WaitColorClick => 6,
            Self::DragDrop => 7,
            Self::HoverKey => 8,
        }
    }

    pub fn from_clickbotz_id(id: u8) -> Result<Self> {
        match id {
            1 => Ok(Self::LeftClick),
            2 => Ok(Self::RightClick),
            3 => Ok(Self::KeyPress),
            4 => Ok(Self::Wait),
            5 => Ok(Self::WaitColor),
            6 => Ok(Self::WaitColorClick),
            7 => Ok(Self::DragDrop),
            8 => Ok(Self::HoverKey),
            _ => bail!("Invalid ClickBotz step kind '{id}'; expected 1..=8"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MacroStep {
    pub kind: MacroStepKind,
    #[serde(default)]
    pub x: i32,
    #[serde(default)]
    pub y: i32,
    #[serde(default)]
    pub to_x: i32,
    #[serde(default)]
    pub to_y: i32,
    #[serde(default = "default_drag_duration_ms")]
    pub drag_duration_ms: u32,
    #[serde(default = "default_hex_color")]
    pub color: String,
    #[serde(default = "default_key")]
    pub key: String,
    #[serde(default = "default_delay_ms")]
    pub delay_ms: u32,
    #[serde(default = "default_tolerance")]
    pub tolerance: u8,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

fn default_drag_duration_ms() -> u32 {
    220
}

fn default_hex_color() -> String {
    "FFFFFF".to_string()
}
fn default_key() -> String {
    "Enter".to_string()
}
fn default_delay_ms() -> u32 {
    140
}
fn default_tolerance() -> u8 {
    10
}
fn default_timeout_ms() -> u32 {
    4000
}

impl MacroStep {
    pub fn left_click(x: i32, y: i32, delay_ms: u32, label: Option<String>) -> Self {
        Self {
            kind: MacroStepKind::LeftClick,
            x,
            y,
            to_x: 0,
            to_y: 0,
            drag_duration_ms: default_drag_duration_ms(),
            color: default_hex_color(),
            key: default_key(),
            delay_ms,
            tolerance: default_tolerance(),
            timeout_ms: default_timeout_ms(),
            label,
        }
    }

    pub fn right_click(x: i32, y: i32, delay_ms: u32, label: Option<String>) -> Self {
        Self {
            kind: MacroStepKind::RightClick,
            x,
            y,
            to_x: 0,
            to_y: 0,
            drag_duration_ms: default_drag_duration_ms(),
            color: default_hex_color(),
            key: default_key(),
            delay_ms,
            tolerance: default_tolerance(),
            timeout_ms: default_timeout_ms(),
            label,
        }
    }

    pub fn wait(delay_ms: u32, label: Option<String>) -> Self {
        Self {
            kind: MacroStepKind::Wait,
            x: 0,
            y: 0,
            to_x: 0,
            to_y: 0,
            drag_duration_ms: default_drag_duration_ms(),
            color: default_hex_color(),
            key: default_key(),
            delay_ms,
            tolerance: default_tolerance(),
            timeout_ms: default_timeout_ms(),
            label,
        }
    }

    pub fn wait_color_click(
        x: i32,
        y: i32,
        color: String,
        tolerance: u8,
        delay_ms: u32,
        timeout_ms: u32,
        label: Option<String>,
    ) -> Self {
        Self {
            kind: MacroStepKind::WaitColorClick,
            x,
            y,
            to_x: 0,
            to_y: 0,
            drag_duration_ms: default_drag_duration_ms(),
            color,
            key: default_key(),
            delay_ms,
            tolerance,
            timeout_ms,
            label,
        }
    }

    pub fn key_press(key: impl Into<String>, delay_ms: u32, label: Option<String>) -> Self {
        Self {
            kind: MacroStepKind::KeyPress,
            x: 0,
            y: 0,
            to_x: 0,
            to_y: 0,
            drag_duration_ms: default_drag_duration_ms(),
            color: default_hex_color(),
            key: key.into(),
            delay_ms,
            tolerance: default_tolerance(),
            timeout_ms: default_timeout_ms(),
            label,
        }
    }

    pub fn drag_drop(
        from_x: i32,
        from_y: i32,
        to_x: i32,
        to_y: i32,
        drag_duration_ms: u32,
        delay_ms: u32,
        label: Option<String>,
    ) -> Self {
        Self {
            kind: MacroStepKind::DragDrop,
            x: from_x,
            y: from_y,
            to_x,
            to_y,
            drag_duration_ms,
            color: default_hex_color(),
            key: default_key(),
            delay_ms,
            tolerance: default_tolerance(),
            timeout_ms: default_timeout_ms(),
            label,
        }
    }

    pub fn hover_key(
        x: i32,
        y: i32,
        key: impl Into<String>,
        delay_ms: u32,
        label: Option<String>,
    ) -> Self {
        Self {
            kind: MacroStepKind::HoverKey,
            x,
            y,
            to_x: 0,
            to_y: 0,
            drag_duration_ms: default_drag_duration_ms(),
            color: default_hex_color(),
            key: key.into(),
            delay_ms,
            tolerance: default_tolerance(),
            timeout_ms: default_timeout_ms(),
            label,
        }
    }

    pub fn validate(&mut self) -> Result<()> {
        if !(-100_000..=100_000).contains(&self.x) {
            bail!(
                "X coordinate {} out of ClickBotz range (-100000..=100000)",
                self.x
            );
        }
        if !(-100_000..=100_000).contains(&self.y) {
            bail!(
                "Y coordinate {} out of ClickBotz range (-100000..=100000)",
                self.y
            );
        }
        if self.kind == MacroStepKind::DragDrop {
            if !(-100_000..=100_000).contains(&self.to_x)
                || !(-100_000..=100_000).contains(&self.to_y)
            {
                bail!(
                    "DragDrop target ({}, {}) out of range (-100000..=100000)",
                    self.to_x,
                    self.to_y
                );
            }
            if !(30..=5_000).contains(&self.drag_duration_ms) {
                bail!(
                    "drag_duration_ms {} out of range (30..=5000)",
                    self.drag_duration_ms
                );
            }
        }
        if self.delay_ms > 3_600_000 {
            bail!("delay_ms {} exceeds 3600000 ms", self.delay_ms);
        }
        if !(100..=3_600_000).contains(&self.timeout_ms) {
            bail!("timeout_ms {} out of range (100..=3600000)", self.timeout_ms);
        }
        self.color = normalize_hex_color(&self.color)?;
        if matches!(self.kind, MacroStepKind::KeyPress | MacroStepKind::HoverKey) {
            parse_key_chord(&self.key)?;
            self.key = self.key.trim().to_string();
        }
        Ok(())
    }
}

pub fn normalize_hex_color(raw: &str) -> Result<String> {
    let trimmed = raw
        .trim()
        .trim_start_matches('#')
        .trim_start_matches("0x")
        .trim_start_matches("0X");
    if trimmed.len() != 6 || !trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
        bail!("Invalid hex color '{raw}'; expected 6 hex digits (e.g. FFCC00)");
    }
    Ok(trimmed.to_ascii_uppercase())
}

pub fn parse_hex_rgb(raw: &str) -> Result<u32> {
    let clean = normalize_hex_color(raw)?;
    u32::from_str_radix(&clean, 16).context("Invalid hex RGB value")
}

/// Exact per-channel RGB matcher ported from ClickBotz `ColorMatches(actual, expected, tolerance)`.
pub fn color_matches_rgb(actual_rgb: u32, expected_rgb: u32, tolerance: u8) -> bool {
    let tol = i32::from(tolerance);
    for shift in [0_u32, 8, 16] {
        let a = ((actual_rgb >> shift) & 0xFF) as i32;
        let e = ((expected_rgb >> shift) & 0xFF) as i32;
        if (a - e).abs() > tol {
            return false;
        }
    }
    true
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedKeyChord {
    pub modifiers: Vec<u16>,
    pub key_vk: u16,
}

/// Parses ClickBotz key syntax (`Enter`, `Space`, `d`, `f`, `^a`, `!F4`, `+1`) into Win32 Virtual-Key codes.
/// Rejects reserved control keys (`F9`, `F10`) and mouse buttons identically to ClickBotz `KeySequence()`.
pub fn parse_key_chord(raw: &str) -> Result<ParsedKeyChord> {
    static KEY_RE: OnceLock<Regex> = OnceLock::new();
    static FORBIDDEN_RE: OnceLock<Regex> = OnceLock::new();
    let key_re =
        KEY_RE.get_or_init(|| Regex::new(r"^([\^!+#]*)([A-Za-z0-9_]+)$").expect("valid key regex"));
    let forbidden_re = FORBIDDEN_RE.get_or_init(|| {
        Regex::new(r"(?i)^(F9|F10|LButton|RButton|MButton|Wheel.*)$").expect("valid forbidden regex")
    });

    let trimmed = raw.trim();
    let caps = key_re.captures(trimmed).ok_or_else(|| {
        anyhow!("Invalid key sequence '{raw}'; use Enter, Space, F1, d, f, or ^a")
    })?;
    let mod_str = caps.get(1).map(|m| m.as_str()).unwrap_or("");
    let key_name = caps.get(2).map(|m| m.as_str()).unwrap_or("");
    if forbidden_re.is_match(key_name) {
        bail!(
            "Key '{key_name}' is reserved (F9/F10 control ClickBotz; mouse buttons use Click steps)"
        );
    }

    let mut modifiers = Vec::new();
    for ch in mod_str.chars() {
        let vk = match ch {
            '^' => 0x11_u16, // VK_CONTROL
            '!' => 0x12_u16, // VK_MENU (Alt)
            '+' => 0x10_u16, // VK_SHIFT
            '#' => 0x5B_u16, // VK_LWIN
            _ => continue,
        };
        if !modifiers.contains(&vk) {
            modifiers.push(vk);
        }
    }

    let key_vk = key_name_to_vk(key_name)
        .ok_or_else(|| anyhow!("Unsupported or invalid Win32 key name '{key_name}'"))?;

    Ok(ParsedKeyChord { modifiers, key_vk })
}

pub fn validate_key_sequence(raw: &str) -> Result<()> {
    parse_key_chord(raw).map(|_| ())
}

fn key_name_to_vk(name: &str) -> Option<u16> {
    if name.len() == 1 {
        let b = name.as_bytes()[0].to_ascii_uppercase();
        if b.is_ascii_alphanumeric() {
            return Some(u16::from(b));
        }
    }
    match name.to_ascii_lowercase().as_str() {
        "enter" | "return" => Some(0x0D),
        "space" => Some(0x20),
        "tab" => Some(0x09),
        "esc" | "escape" => Some(0x1B),
        "bs" | "backspace" => Some(0x08),
        "del" | "delete" => Some(0x2E),
        "ins" | "insert" => Some(0x2D),
        "home" => Some(0x24),
        "end" => Some(0x23),
        "pgup" | "pageup" => Some(0x21),
        "pgdn" | "pagedown" => Some(0x22),
        "left" => Some(0x25),
        "up" => Some(0x26),
        "right" => Some(0x27),
        "down" => Some(0x28),
        "capslock" => Some(0x14),
        "lshift" => Some(0xA0),
        "rshift" => Some(0xA1),
        "shift" => Some(0x10),
        "lcontrol" | "lctrl" => Some(0xA2),
        "rcontrol" | "rctrl" => Some(0xA3),
        "control" | "ctrl" => Some(0x11),
        "lalt" => Some(0xA4),
        "ralt" => Some(0xA5),
        "alt" => Some(0x12),
        "f1" => Some(0x70),
        "f2" => Some(0x71),
        "f3" => Some(0x72),
        "f4" => Some(0x73),
        "f5" => Some(0x74),
        "f6" => Some(0x75),
        "f7" => Some(0x76),
        "f8" => Some(0x77),
        "f11" => Some(0x7A),
        "f12" => Some(0x7B),
        "numpad0" => Some(0x60),
        "numpad1" => Some(0x61),
        "numpad2" => Some(0x62),
        "numpad3" => Some(0x63),
        "numpad4" => Some(0x64),
        "numpad5" => Some(0x65),
        "numpad6" => Some(0x66),
        "numpad7" => Some(0x67),
        "numpad8" => Some(0x68),
        "numpad9" => Some(0x69),
        _ => None,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MacroScript {
    #[serde(default = "default_duration_secs")]
    pub duration_secs: f64,
    #[serde(default = "default_gap_ms")]
    pub gap_ms: u32,
    #[serde(default)]
    pub steps: Vec<MacroStep>,
}

fn default_duration_secs() -> f64 {
    10.0
}
fn default_gap_ms() -> u32 {
    200
}

impl Default for MacroScript {
    fn default() -> Self {
        Self {
            duration_secs: default_duration_secs(),
            gap_ms: default_gap_ms(),
            steps: Vec::new(),
        }
    }
}

impl MacroScript {
    pub fn validate(&mut self) -> Result<()> {
        if !self.duration_secs.is_finite() || !(0.1..=86_400.0).contains(&self.duration_secs) {
            bail!(
                "duration_secs {} out of ClickBotz range (0.1..=86400)",
                self.duration_secs
            );
        }
        if !(20..=3_600_000).contains(&self.gap_ms) {
            bail!(
                "gap_ms {} out of ClickBotz range (20..=3600000)",
                self.gap_ms
            );
        }
        if self.steps.len() > 500 {
            bail!(
                "Macro exceeds ClickBotz 500-step limit ({} steps)",
                self.steps.len()
            );
        }
        for (idx, step) in self.steps.iter_mut().enumerate() {
            step.validate()
                .with_context(|| format!("Invalid MacroStep #{}", idx + 1))?;
        }
        Ok(())
    }

    /// Serializes to exact ClickBotz `macro.ini` format.
    pub fn to_ini(&self) -> Result<String> {
        let mut copy = self.clone();
        copy.validate()?;
        let mut out = String::new();
        out.push_str("[Macro]\r\n");
        let dur_str = if (copy.duration_secs - copy.duration_secs.round()).abs() < 1e-6 {
            format!("{}", copy.duration_secs.round() as i64)
        } else {
            format!("{:.2}", copy.duration_secs)
        };
        out.push_str(&format!("Duration={dur_str}\r\n"));
        out.push_str(&format!("Gap={}\r\n", copy.gap_ms));
        out.push_str(&format!("Count={}\r\n", copy.steps.len()));
        for (idx, step) in copy.steps.iter().enumerate() {
            out.push_str(&format!("\r\n[Step{}]\r\n", idx + 1));
            out.push_str(&format!("kind={}\r\n", step.kind.to_clickbotz_id()));
            out.push_str(&format!("x={}\r\n", step.x));
            out.push_str(&format!("y={}\r\n", step.y));
            if step.kind == MacroStepKind::DragDrop {
                out.push_str(&format!("to_x={}\r\n", step.to_x));
                out.push_str(&format!("to_y={}\r\n", step.to_y));
                out.push_str(&format!("drag_duration_ms={}\r\n", step.drag_duration_ms));
            }
            out.push_str(&format!("color={}\r\n", step.color));
            out.push_str(&format!("key={}\r\n", step.key));
            out.push_str(&format!("delay={}\r\n", step.delay_ms));
            out.push_str(&format!("tolerance={}\r\n", step.tolerance));
            out.push_str(&format!("timeout={}\r\n", step.timeout_ms));
        }
        Ok(out)
    }

    /// Parses ClickBotz `macro.ini` with strict validation matching ClickBotz v2.
    pub fn from_ini(raw: &str) -> Result<Self> {
        let sections = parse_ini_sections(raw);
        let header = sections
            .get("macro")
            .ok_or_else(|| anyhow!("Missing [Macro] section in macro.ini"))?;
        let count: usize = header
            .get("count")
            .ok_or_else(|| anyhow!("Missing Count in [Macro]"))?
            .parse()
            .context("Invalid Count in [Macro]")?;
        if count > 500 {
            bail!("Count {count} exceeds ClickBotz 500-step limit");
        }
        let duration_secs: f64 = header
            .get("duration")
            .ok_or_else(|| anyhow!("Missing Duration in [Macro]"))?
            .parse()
            .context("Invalid Duration in [Macro]")?;
        let gap_ms: u32 = header
            .get("gap")
            .ok_or_else(|| anyhow!("Missing Gap in [Macro]"))?
            .parse()
            .context("Invalid Gap in [Macro]")?;

        let mut steps = Vec::with_capacity(count);
        for i in 1..=count {
            let sec_name = format!("step{i}");
            let sec = sections
                .get(&sec_name)
                .ok_or_else(|| anyhow!("Missing [Step{i}] section in macro.ini"))?;
            let get = |k: &str| -> Result<&str> {
                sec.get(k)
                    .map(String::as_str)
                    .ok_or_else(|| anyhow!("Missing key '{k}' in [Step{i}]"))
            };
            let kind_id: u8 = get("kind")?.parse().context("Invalid step kind")?;
            let mut step = MacroStep {
                kind: MacroStepKind::from_clickbotz_id(kind_id)?,
                x: get("x")?.parse().context("Invalid step x")?,
                y: get("y")?.parse().context("Invalid step y")?,
                to_x: sec
                    .get("to_x")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0),
                to_y: sec
                    .get("to_y")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0),
                drag_duration_ms: sec
                    .get("drag_duration_ms")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or_else(default_drag_duration_ms),
                color: get("color")?.to_string(),
                key: get("key")?.to_string(),
                delay_ms: get("delay")?.parse().context("Invalid step delay")?,
                tolerance: get("tolerance")?.parse().context("Invalid step tolerance")?,
                timeout_ms: get("timeout")?.parse().context("Invalid step timeout")?,
                label: sec.get("label").cloned(),
            };
            step.validate()
                .with_context(|| format!("Validation failed for [Step{i}]"))?;
            steps.push(step);
        }

        let mut script = Self {
            duration_secs,
            gap_ms,
            steps,
        };
        script.validate()?;
        Ok(script)
    }
}

fn parse_ini_sections(raw: &str) -> BTreeMap<String, BTreeMap<String, String>> {
    let mut sections: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let mut current = String::new();
    for line in raw.lines() {
        let trimmed = line.trim().trim_start_matches('\u{feff}');
        if trimmed.is_empty() || trimmed.starts_with(';') || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') && trimmed.len() >= 2 {
            current = trimmed[1..trimmed.len() - 1].trim().to_ascii_lowercase();
            sections.entry(current.clone()).or_default();
        } else if let Some((k, v)) = trimmed.split_once('=') {
            if !current.is_empty() {
                sections
                    .entry(current.clone())
                    .or_default()
                    .insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
            }
        }
    }
    sections
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WindowRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    #[serde(default = "default_rect_tolerance")]
    pub tolerance_px: i32,
}

fn default_rect_tolerance() -> i32 {
    4
}

impl WindowRect {
    pub fn matches(&self, observed: &WindowRect) -> bool {
        let tol = self.tolerance_px.max(0);
        (self.x - observed.x).abs() <= tol
            && (self.y - observed.y).abs() <= tol
            && (self.width - observed.width).abs() <= tol
            && (self.height - observed.height).abs() <= tol
    }

    pub fn format_compact(&self) -> String {
        format!("{},{},{}x{}", self.x, self.y, self.width, self.height)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AnchorFrame {
    /// Fixed absolute desktop pixel coordinates.
    ScreenAbsolute,
    /// Center-anchored reference point (3D board hexes, 3D bench slots, center modals/augments).
    /// Projects as `cx + W/2 + (rx - ref_w/2) * s`, `cy + H/2 + (ry - ref_h/2) * s`.
    ClientCenter,
    /// Bottom-center-anchored HUD element (Shop cards, Buy XP, Reroll).
    /// Projects as `cx + W/2 + (rx - ref_w/2) * s`, `cy + H - (ref_h - ry) * s`.
    ClientBottomCenter,
    /// Left-center-anchored HUD element (vertical 10-slot item bench).
    /// Projects as `cx + rx * s`, `cy + H/2 + (ry - ref_h/2) * s`.
    ClientLeftCenter,
    /// Top-right-anchored HUD element (Settings gear, etc.).
    ClientTopRight,
}

impl Default for AnchorFrame {
    fn default() -> Self {
        Self::ScreenAbsolute
    }
}

/// Projects a reference coordinate `(rx, ry)` measured at `(ref_w, ref_h)` into live desktop screen pixels
/// for any client window rect `(cx, cy, w, h)` across 16:9, 16:10, ultrawide, windowed, and fullscreen.
/// Uses Unreal Engine's `ShortestSide` scale law (`s = min(W, H) / min(ref_w, ref_h)`) empirically verified
/// on `TFTClient-Win64-Shipping.exe` across `1366x768`, `1280x800` (16:10), and `1920x1080` Fullscreen.
pub fn project_reference_point(
    rx: i32,
    ry: i32,
    frame: AnchorFrame,
    ref_w: i32,
    ref_h: i32,
    client: Option<&WindowRect>,
) -> (i32, i32) {
    if frame == AnchorFrame::ScreenAbsolute {
        return (rx, ry);
    }
    let Some(rc) = client else {
        return (rx, ry);
    };
    let rw = f64::from(ref_w.max(1));
    let rh = f64::from(ref_h.max(1));
    let cw = f64::from(rc.width.max(1));
    let ch = f64::from(rc.height.max(1));
    let s = cw.min(ch) / rw.min(rh);

    let (lx, ly) = match frame {
        AnchorFrame::ScreenAbsolute => return (rx, ry),
        AnchorFrame::ClientCenter => (
            cw * 0.5 + (f64::from(rx) - rw * 0.5) * s,
            ch * 0.5 + (f64::from(ry) - rh * 0.5) * s,
        ),
        AnchorFrame::ClientBottomCenter => (
            cw * 0.5 + (f64::from(rx) - rw * 0.5) * s,
            ch - (rh - f64::from(ry)) * s,
        ),
        AnchorFrame::ClientLeftCenter => (
            f64::from(rx) * s,
            ch * 0.5 + (f64::from(ry) - rh * 0.5) * s,
        ),
        AnchorFrame::ClientTopRight => (cw - (rw - f64::from(rx)) * s, f64::from(ry) * s),
    };
    (rc.x + lx.round() as i32, rc.y + ly.round() as i32)
}

/// Inverse projection: converts a live F8 screen capture `(sx, sy)` inside `client` into `(ref_w, ref_h)` reference space.
pub fn unproject_to_reference_point(
    sx: i32,
    sy: i32,
    frame: AnchorFrame,
    ref_w: i32,
    ref_h: i32,
    client: Option<&WindowRect>,
) -> (i32, i32) {
    if frame == AnchorFrame::ScreenAbsolute {
        return (sx, sy);
    }
    let Some(rc) = client else {
        return (sx, sy);
    };
    let rw = f64::from(ref_w.max(1));
    let rh = f64::from(ref_h.max(1));
    let cw = f64::from(rc.width.max(1));
    let ch = f64::from(rc.height.max(1));
    let s = (cw.min(ch) / rw.min(rh)).max(1e-4);
    let lx = f64::from(sx - rc.x);
    let ly = f64::from(sy - rc.y);

    let (rx, ry) = match frame {
        AnchorFrame::ScreenAbsolute => return (sx, sy),
        AnchorFrame::ClientCenter => (
            rw * 0.5 + (lx - cw * 0.5) / s,
            rh * 0.5 + (ly - ch * 0.5) / s,
        ),
        AnchorFrame::ClientBottomCenter => (
            rw * 0.5 + (lx - cw * 0.5) / s,
            rh - (ch - ly) / s,
        ),
        AnchorFrame::ClientLeftCenter => (
            lx / s,
            rh * 0.5 + (ly - ch * 0.5) / s,
        ),
        AnchorFrame::ClientTopRight => (rw - (cw - lx) / s, ly / s),
    };
    (rx.round() as i32, ry.round() as i32)
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScreenPoint {
    pub x: i32,
    pub y: i32,
}

/// 2-endpoint linear slot grid (e.g. 9 bench slots or 10 item bench slots).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LinearSlotGrid {
    pub start: ScreenPoint,
    pub end: ScreenPoint,
    pub slots: u8,
    #[serde(default)]
    pub frame: AnchorFrame,
    #[serde(default = "default_provenance")]
    pub provenance: String,
}

impl LinearSlotGrid {
    pub fn resolve_slot(&self, slot_1_based: u8) -> Option<(i32, i32)> {
        let count = self.slots.max(1);
        if slot_1_based == 0 || slot_1_based > count {
            return None;
        }
        if count == 1 {
            return Some((self.start.x, self.start.y));
        }
        let t = f64::from(slot_1_based - 1) / f64::from(count - 1);
        let x = (f64::from(self.start.x) + (f64::from(self.end.x - self.start.x) * t)).round() as i32;
        let y = (f64::from(self.start.y) + (f64::from(self.end.y - self.start.y) * t)).round() as i32;
        Some((x, y))
    }
}

/// 4-corner perspective trapezoid bilinear grid for TFT's 4 rows x 7 columns board hexes.
/// `row = 0` is frontline (top), `row = 3` is backline (bottom); `col = 0..=6` left to right.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BoardGridCalibration {
    pub top_left: ScreenPoint,
    pub top_right: ScreenPoint,
    pub bottom_left: ScreenPoint,
    pub bottom_right: ScreenPoint,
    /// Optional horizontal stagger offset in pixels (in reference space) applied to odd rows (row 1 & row 3).
    #[serde(default)]
    pub odd_row_offset_x: i32,
    #[serde(default)]
    pub frame: AnchorFrame,
    #[serde(default = "default_provenance")]
    pub provenance: String,
}

impl BoardGridCalibration {
    pub fn resolve_hex(&self, row: u8, col: u8) -> Option<(i32, i32)> {
        if row > 3 || col > 6 {
            return None;
        }
        let v = f64::from(row) / 3.0;
        let u = f64::from(col) / 6.0;

        let left_x = f64::from(self.top_left.x) + f64::from(self.bottom_left.x - self.top_left.x) * v;
        let left_y = f64::from(self.top_left.y) + f64::from(self.bottom_left.y - self.top_left.y) * v;
        let right_x =
            f64::from(self.top_right.x) + f64::from(self.bottom_right.x - self.top_right.x) * v;
        let right_y =
            f64::from(self.top_right.y) + f64::from(self.bottom_right.y - self.top_right.y) * v;

        let mut x = (left_x + (right_x - left_x) * u).round() as i32;
        let y = (left_y + (right_y - left_y) * u).round() as i32;
        if row % 2 == 1 {
            x += self.odd_row_offset_x;
        }
        Some((x, y))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CalibratedAnchor {
    pub x: i32,
    pub y: i32,
    #[serde(default)]
    pub frame: AnchorFrame,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tolerance: Option<u8>,
    /// When true and `color` is set, emits `WaitColorClick` instead of plain `LeftClick`.
    #[serde(default)]
    pub match_color: bool,
    #[serde(default = "default_provenance")]
    pub provenance: String,
}

fn default_provenance() -> String {
    "uncalibrated".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClickBotzConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub dry_run: bool,
    #[serde(default = "default_macro_ini_path")]
    pub macro_ini_path: String,
    #[serde(default = "default_target_title")]
    pub target_window_title: String,
    #[serde(default = "default_target_exe")]
    pub target_window_exe: String,
    #[serde(default = "default_true")]
    pub require_window_focus: bool,
    /// Reference resolution width/height for `Client*` dynamic coordinate projection (default 1920x1080).
    #[serde(default = "default_ref_width")]
    pub reference_width: i32,
    #[serde(default = "default_ref_height")]
    pub reference_height: i32,
    #[serde(default = "default_delay_ms")]
    pub action_delay_ms: u32,
    #[serde(default = "default_jitter_ms")]
    pub delay_jitter_ms: u32,
    #[serde(default = "default_timeout_ms")]
    pub step_timeout_ms: u32,
    #[serde(default = "default_run_timeout_secs")]
    pub run_timeout_secs: u64,
    #[serde(default = "default_drag_duration_ms")]
    pub drag_duration_ms: u32,
    #[serde(default)]
    pub buy_xp_key: Option<String>,
    #[serde(default)]
    pub reroll_key: Option<String>,
    #[serde(default)]
    pub sell_key: Option<String>,
    #[serde(default)]
    pub deploy_key: Option<String>,
    #[serde(default = "default_one")]
    pub max_econ_key_presses: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_client_rect: Option<WindowRect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board_grid: Option<BoardGridCalibration>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bench_grid: Option<LinearSlotGrid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_grid: Option<LinearSlotGrid>,
    #[serde(default)]
    pub anchors: BTreeMap<String, CalibratedAnchor>,
}

fn default_true() -> bool {
    true
}
fn default_macro_ini_path() -> String {
    "data/macro.ini".to_string()
}
fn default_target_title() -> String {
    "TFT".to_string()
}
fn default_target_exe() -> String {
    "TFTClient-Win64-Shipping.exe".to_string()
}
fn default_jitter_ms() -> u32 {
    35
}
fn default_run_timeout_secs() -> u64 {
    20
}
fn default_one() -> u8 {
    1
}
fn default_ref_width() -> i32 {
    1920
}
fn default_ref_height() -> i32 {
    1080
}

impl Default for ClickBotzConfig {
    fn default() -> Self {
        toml::from_str(include_str!("config/clickbotz.toml"))
            .expect("Embedded config/clickbotz.toml must be valid TOML")
    }
}

impl ClickBotzConfig {
    pub fn load_from_file(path: impl AsRef<Path>) -> Result<Self> {
        let p = path.as_ref();
        let raw = std::fs::read_to_string(p)
            .with_context(|| format!("Failed to read ClickBotz config at {}", p.display()))?;
        let parsed: Self =
            toml::from_str(&raw).with_context(|| format!("Invalid TOML in {}", p.display()))?;
        Ok(parsed)
    }

    pub fn load_or_default(
        explicit_path: Option<&Path>,
        project_root: Option<&Path>,
    ) -> Result<(Self, Option<PathBuf>)> {
        if let Some(p) = explicit_path {
            if p.is_file() {
                return Ok((Self::load_from_file(p)?, Some(p.to_path_buf())));
            }
            return Ok((Self::default(), Some(p.to_path_buf())));
        }
        let mut candidates = Vec::new();
        if let Some(root) = project_root {
            candidates.push(root.join("config").join("clickbotz.toml"));
        }
        candidates.push(PathBuf::from("config/clickbotz.toml"));
        candidates.push(PathBuf::from("../config/clickbotz.toml"));
        if let Ok(exe) = std::env::current_exe() {
            for anc in exe.ancestors().skip(1).take(6) {
                candidates.push(anc.join("config").join("clickbotz.toml"));
            }
        }
        for c in candidates {
            if c.is_file() {
                if let Ok(cfg) = Self::load_from_file(&c) {
                    return Ok((cfg, Some(c)));
                }
            }
        }
        let fallback_save_path = project_root
            .map(|r| r.join("config").join("clickbotz.toml"))
            .or_else(|| Some(PathBuf::from("config/clickbotz.toml")));
        Ok((Self::default(), fallback_save_path))
    }

    pub fn save_to_file(&self, path: impl AsRef<Path>) -> Result<()> {
        let p = path.as_ref();
        if let Some(parent) = p.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let rendered = toml::to_string_pretty(self)
            .context("Failed to serialize ClickBotzConfig to TOML")?;
        let tmp = p.with_extension("toml.tmp");
        std::fs::write(&tmp, rendered)?;
        std::fs::rename(&tmp, p)?;
        Ok(())
    }

    pub fn resolve_anchor_for_rect(
        &self,
        key: &str,
        client: Option<&WindowRect>,
    ) -> Option<(i32, i32, &CalibratedAnchor)> {
        let a = self.anchors.get(key)?;
        let (x, y) = project_reference_point(
            a.x,
            a.y,
            a.frame,
            self.reference_width,
            self.reference_height,
            client,
        );
        Some((x, y, a))
    }

    pub fn resolve_bench_slot(&self, slot: u8) -> Option<(i32, i32)> {
        self.resolve_bench_slot_for_rect(slot, self.expected_client_rect.as_ref())
    }

    pub fn resolve_bench_slot_for_rect(
        &self,
        slot: u8,
        client: Option<&WindowRect>,
    ) -> Option<(i32, i32)> {
        let key = format!("bench_{slot}");
        if let Some((x, y, _)) = self.resolve_anchor_for_rect(&key, client) {
            return Some((x, y));
        }
        let g = self.bench_grid.as_ref()?;
        let (rx, ry) = g.resolve_slot(slot)?;
        Some(project_reference_point(
            rx,
            ry,
            g.frame,
            self.reference_width,
            self.reference_height,
            client,
        ))
    }

    pub fn resolve_item_slot(&self, slot: u8) -> Option<(i32, i32)> {
        self.resolve_item_slot_for_rect(slot, self.expected_client_rect.as_ref())
    }

    pub fn resolve_item_slot_for_rect(
        &self,
        slot: u8,
        client: Option<&WindowRect>,
    ) -> Option<(i32, i32)> {
        let key = format!("item_{slot}");
        if let Some((x, y, _)) = self.resolve_anchor_for_rect(&key, client) {
            return Some((x, y));
        }
        let g = self.item_grid.as_ref()?;
        let (rx, ry) = g.resolve_slot(slot)?;
        Some(project_reference_point(
            rx,
            ry,
            g.frame,
            self.reference_width,
            self.reference_height,
            client,
        ))
    }

    pub fn resolve_board_hex(&self, row: u8, col: u8) -> Option<(i32, i32)> {
        self.resolve_board_hex_for_rect(row, col, self.expected_client_rect.as_ref())
    }

    pub fn resolve_board_hex_for_rect(
        &self,
        row: u8,
        col: u8,
        client: Option<&WindowRect>,
    ) -> Option<(i32, i32)> {
        let key = format!("board_{row}_{col}");
        if let Some((x, y, _)) = self.resolve_anchor_for_rect(&key, client) {
            return Some((x, y));
        }
        let g = self.board_grid.as_ref()?;
        let (rx, ry) = g.resolve_hex(row, col)?;
        Some(project_reference_point(
            rx,
            ry,
            g.frame,
            self.reference_width,
            self.reference_height,
            client,
        ))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompiledAutomationPlan {
    pub stage: String,
    pub target_comp: String,
    pub econ_action: String,
    pub script: MacroScript,
    pub planned_actions: Vec<String>,
    pub uncalibrated_missing: Vec<String>,
    pub warnings: Vec<String>,
    pub ready_to_execute: bool,
}

/// Pure function compiling a `CoachDecision` + `GroundedPacket` into a declarative `MacroScript`.
/// Strictly refuses to invent coordinates: any missing anchor is recorded in `uncalibrated_missing`.
pub fn is_f9_emergency_pressed() -> bool {
    win32_native::is_f9_emergency_pressed()
}

/// Pure function compiling a `CoachDecision` + `GroundedPacket` into a declarative `MacroScript`.
/// Uses `cfg.expected_client_rect` when no live window rect is supplied.
pub fn compile_decision_to_macro(
    decision: &CoachDecision,
    packet: &GroundedPacket,
    cfg: &ClickBotzConfig,
) -> CompiledAutomationPlan {
    compile_decision_to_macro_for_rect(decision, packet, cfg, cfg.expected_client_rect.as_ref())
}

/// Resolution-independent compiler projecting reference anchors & grids into `live_client_rect`.
/// Strictly refuses to invent coordinates: any missing anchor is recorded in `uncalibrated_missing`.
pub fn compile_decision_to_macro_for_rect(
    decision: &CoachDecision,
    packet: &GroundedPacket,
    cfg: &ClickBotzConfig,
    live_client_rect: Option<&WindowRect>,
) -> CompiledAutomationPlan {
    let mut steps = Vec::new();
    let mut planned_actions = Vec::new();
    let mut uncalibrated_missing = Vec::new();
    let mut warnings = Vec::new();
    let delay = cfg.action_delay_ms;

    let emit_anchor_click = |anchor_key: &str,
                             label: String,
                             steps: &mut Vec<MacroStep>,
                             planned: &mut Vec<String>,
                             missing: &mut Vec<String>| {
        if let Some((ax, ay, anchor)) = cfg.resolve_anchor_for_rect(anchor_key, live_client_rect) {
            let step = if anchor.match_color {
                if let Some(hex) = &anchor.color {
                    if let Ok(clean) = normalize_hex_color(hex) {
                        MacroStep::wait_color_click(
                            ax,
                            ay,
                            clean,
                            anchor.tolerance.unwrap_or(15),
                            delay,
                            cfg.step_timeout_ms.max(100),
                            Some(label.clone()),
                        )
                    } else {
                        MacroStep::left_click(ax, ay, delay, Some(label.clone()))
                    }
                } else {
                    MacroStep::left_click(ax, ay, delay, Some(label.clone()))
                }
            } else {
                MacroStep::left_click(ax, ay, delay, Some(label.clone()))
            };
            planned.push(format!("{label} -> click ({ax}, {ay}) [{anchor_key}]"));
            steps.push(step);
        } else {
            missing.push(format!("{anchor_key} (needed for {label})"));
        }
    };

    // 1) Augment pick (when augment choices are currently visible on screen -> pick augment and stop turn)
    if let Some(pick) = decision
        .augment_pick
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some((idx, choice)) = packet
            .observation
            .augment_choices
            .iter()
            .enumerate()
            .find(|(_, c)| normalize_key(c) == normalize_key(pick))
        {
            let anchor_key = format!("augment_{}", idx + 1);
            emit_anchor_click(
                &anchor_key,
                format!("Pick augment #{}: {choice}", idx + 1),
                &mut steps,
                &mut planned_actions,
                &mut uncalibrated_missing,
            );
        }
    }

    // Helper: track occupied bench slots & board hexes from `obs.unit_positions`
    let mut occupied_bench_slots: HashSet<u8> = HashSet::new();
    let mut occupied_board_hexes: HashSet<(u8, u8)> = HashSet::new();
    for pos in &packet.observation.unit_positions {
        if pos.location == "bench" {
            if let Some(s) = pos.bench_slot {
                occupied_bench_slots.insert(s);
            }
        } else if pos.location == "board" {
            if let (Some(r), Some(c)) = (pos.board_row, pos.board_col) {
                occupied_board_hexes.insert((r, c));
            }
        }
    }

    let find_bench_slot_for = |unit_name: &str, used_bench: &HashSet<u8>| -> Option<u8> {
        let uk = normalize_key(unit_name);
        if let Some(pos) = packet.observation.unit_positions.iter().find(|p| {
            p.location == "bench"
                && normalize_key(&p.name) == uk
                && p.bench_slot.is_some_and(|s| !used_bench.contains(&s))
        }) {
            return pos.bench_slot;
        }
        // Fallback: 1-based index in `obs.bench` if unit_positions was omitted
        packet
            .observation
            .bench
            .iter()
            .enumerate()
            .find(|(idx, u)| {
                let s = ((idx + 1) as u8).min(9);
                normalize_key(&u.name) == uk && !used_bench.contains(&s)
            })
            .map(|(idx, _)| ((idx + 1) as u8).min(9))
    };

    let find_board_hex_for = |unit_name: &str, used_hexes: &HashSet<(u8, u8)>| -> Option<(u8, u8)> {
        let uk = normalize_key(unit_name);
        packet
            .observation
            .unit_positions
            .iter()
            .find(|p| {
                p.location == "board"
                    && normalize_key(&p.name) == uk
                    && p.board_row
                        .zip(p.board_col)
                        .is_some_and(|rc| !used_hexes.contains(&rc))
            })
            .and_then(|p| p.board_row.zip(p.board_col))
    };

    let drag_ms = cfg.drag_duration_ms.clamp(60, 1500);
    let mut consumed_bench_slots: HashSet<u8> = HashSet::new();
    let mut consumed_board_hexes: HashSet<(u8, u8)> = HashSet::new();

    // 2) Sell non-core bench units FIRST (frees gold for shop buys & opens bench space)
    for sell_name in &decision.sell_bench {
        let Some(slot) = find_bench_slot_for(sell_name, &consumed_bench_slots) else {
            warnings.push(format!(
                "sell_bench '{sell_name}' skipped: bench slot not found in observation."
            ));
            continue;
        };
        let Some((bx, by)) = cfg.resolve_bench_slot_for_rect(slot, live_client_rect) else {
            uncalibrated_missing.push(format!(
                "bench_grid / bench_{slot} (needed to sell {sell_name})"
            ));
            continue;
        };
        if let Some(sell_key) = cfg
            .sell_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && validate_key_sequence(s).is_ok())
        {
            consumed_bench_slots.insert(slot);
            occupied_bench_slots.remove(&slot);
            let lbl = format!("Sell {sell_name} (bench #{slot}) via hover+'{sell_key}'");
            planned_actions.push(format!("{lbl} @ ({bx}, {by})"));
            steps.push(MacroStep::hover_key(bx, by, sell_key, delay, Some(lbl)));
        } else if let Some((sx, sy, _)) = cfg.resolve_anchor_for_rect("sell_zone", live_client_rect) {
            consumed_bench_slots.insert(slot);
            occupied_bench_slots.remove(&slot);
            let lbl = format!("Sell {sell_name} (bench #{slot}) via drag to sell_zone");
            planned_actions.push(format!("{lbl}: ({bx},{by}) -> ({sx},{sy})"));
            steps.push(MacroStep::drag_drop(
                bx,
                by,
                sx,
                sy,
                drag_ms,
                delay,
                Some(lbl),
            ));
        } else {
            uncalibrated_missing.push(format!(
                "sell_key or sell_zone (needed to sell {sell_name})"
            ));
        }
    }

    // 3) Shop BUY actions mapped to exact visible shop slots (1..=5)
    let mut used_slots: HashSet<usize> = HashSet::new();
    for shop_act in decision
        .shop_actions
        .iter()
        .filter(|a| a.action.eq_ignore_ascii_case("BUY"))
    {
        let target_key = normalize_key(&shop_act.name);
        let matched = packet.observation.shop.iter().enumerate().find(|(idx, card)| {
            !used_slots.contains(idx) && normalize_key(&card.name) == target_key
        });
        if let Some((idx, card)) = matched {
            used_slots.insert(idx);
            let slot_num = if (1..=5).contains(&card.slot) {
                card.slot
            } else {
                (idx + 1) as u8
            };
            let anchor_key = format!("shop_{slot_num}");
            emit_anchor_click(
                &anchor_key,
                format!("Buy {} (shop slot {slot_num})", card.name),
                &mut steps,
                &mut planned_actions,
                &mut uncalibrated_missing,
            );
        }
    }

    // 4) Board OUT (pull unit off board to bench)
    for out_name in &decision.board_out {
        let Some((row, col)) = find_board_hex_for(out_name, &consumed_board_hexes) else {
            warnings.push(format!(
                "board_out '{out_name}' skipped: board_row/board_col not observed for this unit."
            ));
            continue;
        };
        let Some((hx, hy)) = cfg.resolve_board_hex_for_rect(row, col, live_client_rect) else {
            uncalibrated_missing.push(format!(
                "board_grid / board_{row}_{col} (needed for board_out {out_name})"
            ));
            continue;
        };
        // Prefer reliable DragDrop from board hex -> rightmost open bench slot (`9..=1`, avoiding left-spawned
        // Component/Artifact Anvils at slots #1-#3 which lack green HP bars!), falling back to deploy_key if uncalibrated.
        if let Some(open_bench) = (1..=9_u8).rev().find(|s| !occupied_bench_slots.contains(s)) {
            if let Some((bx, by)) = cfg.resolve_bench_slot_for_rect(open_bench, live_client_rect) {
                consumed_board_hexes.insert((row, col));
                occupied_board_hexes.remove(&(row, col));
                occupied_bench_slots.insert(open_bench);
                let lbl = format!("Bench {out_name}: hex ({row},{col}) -> bench #{open_bench}");
                planned_actions.push(format!("{lbl} ({hx},{hy}) -> ({bx},{by})"));
                steps.push(MacroStep::drag_drop(
                    hx,
                    hy,
                    bx,
                    by,
                    drag_ms,
                    delay,
                    Some(lbl),
                ));
            } else if let Some(deploy_key) = cfg
                .deploy_key
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty() && validate_key_sequence(s).is_ok())
            {
                consumed_board_hexes.insert((row, col));
                occupied_board_hexes.remove(&(row, col));
                let lbl =
                    format!("Bench {out_name} from hex ({row},{col}) via hover+'{deploy_key}'");
                planned_actions.push(format!("{lbl} @ ({hx}, {hy})"));
                steps.push(MacroStep::hover_key(hx, hy, deploy_key, delay, Some(lbl)));
            } else {
                uncalibrated_missing.push(format!(
                    "bench_grid / deploy_key (needed for board_out {out_name})"
                ));
            }
        } else {
            warnings.push(format!(
                "board_out '{out_name}' skipped: no open bench slot."
            ));
        }
    }

    // 5) Board IN (deploy unit from bench onto exact 3rd-party TFTAcademy `unit_hexes` or role-appropriate row!)
    let frontline_keys: HashSet<String> = decision
        .frontline
        .iter()
        .map(|u| normalize_key(u))
        .collect();
    let carry_key = decision.carry.as_deref().map(normalize_key);
    let comp_hex_map = packet
        .top_candidates
        .first()
        .map(|c| &c.unit_hexes);
    let role_by_key: std::collections::HashMap<String, String> = packet
        .relevant_champions
        .iter()
        .map(|c| (normalize_key(&c.name), c.role.to_ascii_lowercase()))
        .collect();
    let is_role_tank_or_melee = |uk: &str| -> bool {
        frontline_keys.contains(uk)
            || role_by_key.get(uk).is_some_and(|r| {
                r.contains("tank")
                    || r.contains("fighter")
                    || r.contains("assassin")
                    || r.contains("bruiser")
                    || r.contains("juggernaut")
            })
    };
    let is_role_ranged_carry = |uk: &str| -> bool {
        if is_role_tank_or_melee(uk) {
            return false;
        }
        carry_key.as_deref() == Some(uk)
            || role_by_key.get(uk).is_some_and(|r| {
                r.contains("carry") || r.contains("caster") || r.contains("marksman")
            })
    };
    let mut newly_deployed_hexes: std::collections::HashMap<String, (u8, u8)> =
        std::collections::HashMap::new();

    for in_name in &decision.board_in {
        let Some(slot) = find_bench_slot_for(in_name, &consumed_bench_slots) else {
            warnings.push(format!(
                "board_in '{in_name}' skipped: bench slot not found in observation."
            ));
            continue;
        };
        let Some((bx, by)) = cfg.resolve_bench_slot_for_rect(slot, live_client_rect) else {
            uncalibrated_missing.push(format!(
                "bench_grid / bench_{slot} (needed for board_in {in_name})"
            ));
            continue;
        };

        let uk = normalize_key(in_name);
        // Priority 1: exact TFTAcademy 3rd-party `board_index` hex `(row, col)` if unoccupied!
        let mut target_hex: Option<(u8, u8)> = comp_hex_map
            .and_then(|m| m.get(&uk).copied())
            .filter(|rc| !occupied_board_hexes.contains(rc));

        // Priority 2: role-matched row & column from synced CommunityDragon/TFTAcademy champion role
        if target_hex.is_none() {
            let preferred_rows: [u8; 4] = if is_role_tank_or_melee(&uk) {
                [0, 1, 2, 3]
            } else if is_role_ranged_carry(&uk) {
                [3, 2, 1, 0]
            } else {
                [1, 2, 0, 3]
            };
            let preferred_cols: [u8; 7] = if is_role_ranged_carry(&uk) {
                [0, 6, 1, 5, 2, 4, 3]
            } else {
                [3, 2, 4, 1, 5, 0, 6]
            };

            'outer: for r in preferred_rows {
                for c in preferred_cols {
                    if !occupied_board_hexes.contains(&(r, c)) {
                        target_hex = Some((r, c));
                        break 'outer;
                    }
                }
            }
        }

        if let Some((tr, tc)) = target_hex {
            if let Some((hx, hy)) = cfg.resolve_board_hex_for_rect(tr, tc, live_client_rect) {
                consumed_bench_slots.insert(slot);
                occupied_bench_slots.remove(&slot);
                occupied_board_hexes.insert((tr, tc));
                newly_deployed_hexes.insert(uk.clone(), (tr, tc));
                let lbl = format!("Deploy {in_name}: bench #{slot} -> hex ({tr},{tc})");
                planned_actions.push(format!("{lbl} ({bx},{by}) -> ({hx},{hy})"));
                steps.push(MacroStep::drag_drop(
                    bx,
                    by,
                    hx,
                    hy,
                    drag_ms,
                    delay,
                    Some(lbl),
                ));
                continue;
            }
        }

        if let Some(deploy_key) = cfg
            .deploy_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && validate_key_sequence(s).is_ok())
        {
            consumed_bench_slots.insert(slot);
            occupied_bench_slots.remove(&slot);
            let lbl = format!("Deploy {in_name} (bench #{slot}) via hover+'{deploy_key}'");
            planned_actions.push(format!("{lbl} @ ({bx}, {by})"));
            steps.push(MacroStep::hover_key(bx, by, deploy_key, delay, Some(lbl)));
        } else {
            uncalibrated_missing.push(format!(
                "board_grid or deploy_key (needed for board_in {in_name})"
            ));
        }
    }

    // 5b) Active Role/TFTAcademy Board Repositioning (max 1 corrective move per prep turn):
    // Pull misplaced ranged carries off frontline (row <= 1 -> row 3 corner) and tanks off backline (row >= 2 -> row 0)!
    if decision.board_in.is_empty()
        && decision.board_out.is_empty()
        && packet.observation.screen_phase.as_deref() != Some("combat")
        && cfg.board_grid.is_some()
    {
        for pos in &packet.observation.unit_positions {
            if pos.location != "board" || pos.name.starts_with("Unit_") {
                continue;
            }
            let Some((cur_r, cur_c)) = pos.board_row.zip(pos.board_col) else {
                continue;
            };
            let uk = normalize_key(&pos.name);
            let desired: Option<(u8, u8)> = if let Some(&(tr, tc)) = comp_hex_map.and_then(|m| m.get(&uk)) {
                // Only reposition if unit is in the wrong zone (frontline vs backline)
                // AND never move a melee tank/fighter to backline or ranged carry to frontline!
                let cur_front = cur_r <= 1;
                let tgt_front = tr <= 1;
                let zone_valid = !(is_role_tank_or_melee(&uk) && !tgt_front)
                    && !(is_role_ranged_carry(&uk) && tgt_front);
                if zone_valid && cur_front != tgt_front && !occupied_board_hexes.contains(&(tr, tc)) {
                    Some((tr, tc))
                } else {
                    None
                }
            } else if is_role_tank_or_melee(&uk) && cur_r >= 2 {
                [0u8, 1].into_iter().find_map(|r| {
                    [3u8, 2, 4, 1, 5, 0, 6]
                        .into_iter()
                        .find(|&c| !occupied_board_hexes.contains(&(r, c)))
                        .map(|c| (r, c))
                })
            } else if is_role_ranged_carry(&uk) && cur_r <= 1 {
                [3u8, 2].into_iter().find_map(|r| {
                    [0u8, 6, 1, 5, 2, 4, 3]
                        .into_iter()
                        .find(|&c| !occupied_board_hexes.contains(&(r, c)))
                        .map(|c| (r, c))
                })
            } else {
                None
            };

            if let Some((tr, tc)) = desired {
                if let (Some((fx, fy)), Some((tx, ty))) = (
                    cfg.resolve_board_hex_for_rect(cur_r, cur_c, live_client_rect),
                    cfg.resolve_board_hex_for_rect(tr, tc, live_client_rect),
                ) {
                    occupied_board_hexes.remove(&(cur_r, cur_c));
                    occupied_board_hexes.insert((tr, tc));
                    newly_deployed_hexes.insert(uk.clone(), (tr, tc));
                    let lbl = format!(
                        "Reposition {}: hex ({cur_r},{cur_c}) -> hex ({tr},{tc})",
                        pos.name
                    );
                    planned_actions.push(format!("{lbl} ({fx},{fy}) -> ({tx},{ty})"));
                    steps.push(MacroStep::drag_drop(
                        fx,
                        fy,
                        tx,
                        ty,
                        drag_ms,
                        delay,
                        Some(lbl),
                    ));
                    break; // 1 clean reposition per micro-turn
                }
            }
        }
    }

    // 6) Item slams (drag component(s) or unassigned completed item from item_bench_slots -> target unit)
    // Note: in standalone TFT, removing item slot k compacts all slots > k upward by 1 immediately.
    let mut used_item_slots: HashSet<u8> = HashSet::new();
    let mut slams_per_hex: std::collections::HashMap<(u8, u8), usize> =
        std::collections::HashMap::new();
    for slam in &decision.item_slams {
        // Resolve target unit screen coordinate (newly deployed hex first, then observed board hex, then bench,
        // finally spreading across observed board units so no single unit overflows the 3-item cap)
        let target_key = normalize_key(&slam.target_unit);
        let mut chosen_hex: Option<(u8, u8)> = None;
        let target_unit_pos: Option<(i32, i32, String)> =
            if let Some(&(r, c)) = newly_deployed_hexes.get(&target_key) {
                chosen_hex = Some((r, c));
                cfg.resolve_board_hex_for_rect(r, c, live_client_rect)
                    .map(|(x, y)| (x, y, format!("hex ({r},{c})")))
            } else if let Some((r, c)) = find_board_hex_for(&slam.target_unit, &consumed_board_hexes)
                .filter(|rc| slams_per_hex.get(rc).copied().unwrap_or(0) < 2)
            {
                chosen_hex = Some((r, c));
                cfg.resolve_board_hex_for_rect(r, c, live_client_rect)
                    .map(|(x, y)| (x, y, format!("hex ({r},{c})")))
            } else if let Some(fallback_board) = packet
                .observation
                .unit_positions
                .iter()
                .filter(|p| p.location == "board" && p.board_row.is_some() && p.board_col.is_some())
                .min_by_key(|p| {
                    let rc = (p.board_row.unwrap(), p.board_col.unwrap());
                    slams_per_hex.get(&rc).copied().unwrap_or(0)
                })
            {
                let (r, c) = (
                    fallback_board.board_row.unwrap(),
                    fallback_board.board_col.unwrap(),
                );
                chosen_hex = Some((r, c));
                cfg.resolve_board_hex_for_rect(r, c, live_client_rect)
                    .map(|(x, y)| (x, y, format!("hex ({r},{c}) [holder]")))
            } else if let Some(bs) = find_bench_slot_for(&slam.target_unit, &consumed_bench_slots) {
                cfg.resolve_bench_slot_for_rect(bs, live_client_rect)
                    .map(|(x, y)| (x, y, format!("bench #{bs}")))
            } else {
                None
            };
        if let Some(rc) = chosen_hex {
            *slams_per_hex.entry(rc).or_default() += 1;
        }

        let Some((tx, ty, target_loc)) = target_unit_pos else {
            if cfg.board_grid.is_none() {
                uncalibrated_missing.push(format!(
                    "board_grid (needed to slam {} onto {})",
                    slam.item, slam.target_unit
                ));
            } else {
                warnings.push(format!(
                    "Item slam '{}' -> '{}' skipped: target unit coordinates not observed in unit_positions.",
                    slam.item, slam.target_unit
                ));
            }
            continue;
        };

        let needed_items: Vec<String> = if slam.consumes.len() == 2 {
            slam.consumes.clone()
        } else {
            vec![slam.item.clone()]
        };

        let mut matched_slots: Vec<(u8, String)> = Vec::new();
        let mut temp_used = used_item_slots.clone();
        for need in &needed_items {
            let nk = normalize_key(need);
            if let Some(slot_entry) = packet.observation.item_bench_slots.iter().find(|it| {
                !temp_used.contains(&it.slot) && normalize_key(&it.name) == nk
            }) {
                temp_used.insert(slot_entry.slot);
                matched_slots.push((slot_entry.slot, slot_entry.name.clone()));
            }
        }

        if matched_slots.len() != needed_items.len() {
            warnings.push(format!(
                "Item slam '{}' -> '{}' skipped: required item slot(s) {:?} not located in item_bench_slots.",
                slam.item, slam.target_unit, needed_items
            ));
            continue;
        }

        let mut resolved_drags = Vec::new();
        let mut missing_item_cal = false;
        let mut sim_used = used_item_slots.clone();
        for (orig_slot, item_label) in &matched_slots {
            let shifted_above = sim_used.iter().filter(|&&prev| prev < *orig_slot).count() as u8;
            let live_slot = orig_slot.saturating_sub(shifted_above).max(1);
            if let Some((ix, iy)) = cfg.resolve_item_slot_for_rect(live_slot, live_client_rect) {
                sim_used.insert(*orig_slot);
                resolved_drags.push((*orig_slot, live_slot, ix, iy, item_label.clone()));
            } else {
                uncalibrated_missing.push(format!(
                    "item_grid / item_{live_slot} (needed to drag {item_label} for {})",
                    slam.item
                ));
                missing_item_cal = true;
            }
        }
        if missing_item_cal {
            continue;
        }

        for (orig_slot, live_slot, ix, iy, item_label) in resolved_drags {
            used_item_slots.insert(orig_slot);
            let lbl = if live_slot == orig_slot {
                format!(
                    "Slam {} ({item_label} slot #{live_slot} -> {} @ {target_loc})",
                    slam.item, slam.target_unit
                )
            } else {
                format!(
                    "Slam {} ({item_label} slot #{orig_slot}->live #{live_slot} -> {} @ {target_loc})",
                    slam.item, slam.target_unit
                )
            };
            planned_actions.push(format!("{lbl}: ({ix},{iy}) -> ({tx},{ty})"));
            steps.push(MacroStep::drag_drop(
                ix,
                iy,
                tx,
                ty,
                drag_ms,
                delay,
                Some(lbl),
            ));
        }
    }

    // 7) Economy action (1 controlled step per round snapshot so harness re-observes before repeating).
    // Prefer background-safe keyboard hotkeys (`f` for Buy XP, `d` for Reroll) which work 100% via PostMessageW
    // with ZERO physical mouse movement and ZERO focus stealing!
    let presses = usize::from(cfg.max_econ_key_presses.clamp(1, 5));
    match decision.econ_action.as_str() {
        "LEVEL" => {
            if let Some(key) = cfg
                .buy_xp_key
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty() && validate_key_sequence(s).is_ok())
            {
                for n in 0..presses {
                    let lbl = format!("Buy XP via key '{key}' ({}/{presses})", n + 1);
                    planned_actions.push(lbl.clone());
                    steps.push(MacroStep::key_press(key, delay, Some(lbl)));
                }
            } else if cfg.anchors.contains_key("buy_xp") {
                for n in 0..presses {
                    emit_anchor_click(
                        "buy_xp",
                        format!("Buy XP ({}/{presses})", n + 1),
                        &mut steps,
                        &mut planned_actions,
                        &mut uncalibrated_missing,
                    );
                }
            } else {
                uncalibrated_missing.push("buy_xp (or buy_xp_key) for LEVEL".to_string());
            }
        }
        "SLOW_ROLL" | "HARD_ROLL" => {
            // Single reroll per observation snapshot so vision reads the new shop before buying.
            if let Some(key) = cfg
                .reroll_key
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty() && validate_key_sequence(s).is_ok())
            {
                let lbl = format!("Refresh shop via key '{key}' ({})", decision.econ_action);
                planned_actions.push(lbl.clone());
                steps.push(MacroStep::key_press(key, delay, Some(lbl)));
            } else if cfg.anchors.contains_key("reroll") {
                emit_anchor_click(
                    "reroll",
                    format!("Refresh shop ({})", decision.econ_action),
                    &mut steps,
                    &mut planned_actions,
                    &mut uncalibrated_missing,
                );
            } else {
                uncalibrated_missing
                    .push(format!("reroll (or reroll_key) for {}", decision.econ_action));
            }
        }
        _ => {}
    }

    if !cfg.enabled {
        warnings.push(
            "ClickBotz execution is currently disabled (`enabled = false` in config/clickbotz.toml); dry-run only."
                .to_string(),
        );
    }
    if live_client_rect.is_none() && cfg.expected_client_rect.is_none() {
        warnings.push(
            "Live TFT window rect not detected at plan compile time; coordinates shown are in 1920x1080 reference space."
                .to_string(),
        );
    }

    let est_duration = ((steps.len() as f64) * ((delay as f64 + 150.0) / 1000.0)).max(2.0);
    let ready_to_execute = !steps.is_empty();
    CompiledAutomationPlan {
        stage: packet.observation.stage.clone(),
        target_comp: decision.target_comp.clone(),
        econ_action: decision.econ_action.clone(),
        script: MacroScript {
            duration_secs: est_duration,
            gap_ms: 200,
            steps,
        },
        planned_actions,
        uncalibrated_missing,
        warnings,
        ready_to_execute,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ExecuteOptions {
    /// Overrides `config.dry_run` when supplied. Defaults to `config.dry_run` (`true`).
    #[serde(default)]
    pub dry_run: Option<bool>,
    /// Allows running live even when `config.enabled` is false (explicit per-call arming).
    #[serde(default)]
    pub force_enable: bool,
    /// When true, loops the `MacroScript` for `script.duration_secs` with `script.gap_ms` between cycles (ClickBotz loop mode).
    #[serde(default)]
    pub loop_mode: bool,
    #[serde(default)]
    pub target_window_title: Option<String>,
    #[serde(default)]
    pub target_window_exe: Option<String>,
    #[serde(default)]
    pub require_window_focus: Option<bool>,
    #[serde(default)]
    pub delay_jitter_ms: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepExecutionLog {
    pub index: usize,
    pub action: String,
    pub status: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecutionReport {
    pub ok: bool,
    pub dry_run: bool,
    pub backend: String,
    pub status: String,
    pub executed_steps: usize,
    pub cycles_completed: usize,
    pub total_steps: usize,
    pub target_window: Option<String>,
    pub observed_window_rect: Option<String>,
    pub elapsed_ms: u64,
    pub message: String,
    pub step_logs: Vec<StepExecutionLog>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapturedPoint {
    pub x: i32,
    pub y: i32,
    pub color: String,
    pub foreground_window_title: Option<String>,
    pub foreground_window_exe: Option<String>,
    pub foreground_client_rect: Option<WindowRect>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClickBotzStatus {
    pub backend: String,
    pub native_ready: bool,
    pub enabled: bool,
    pub dry_run: bool,
    pub require_window_focus: bool,
    pub target_window_title: String,
    pub target_window_exe: String,
    pub config_path: Option<String>,
    pub macro_ini_exists: bool,
    pub macro_ini_path: String,
    pub calibrated_anchors: Vec<String>,
    pub board_grid_calibrated: bool,
    pub bench_grid_calibrated: bool,
    pub item_grid_calibrated: bool,
    pub expected_client_rect: Option<WindowRect>,
    pub running: bool,
}

/// Deterministic fast jitter PRNG (xorshift64) avoiding metronomic fixed intervals without external RNG crates.
fn jittered_delay_ms(base_delay_ms: u32, jitter_ms: u32, step_idx: usize) -> u32 {
    if base_delay_ms == 0 || jitter_ms == 0 {
        return base_delay_ms;
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9E37_79B9_7F4A_7C15);
    let mut x = nanos ^ ((step_idx as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9));
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    let span = i64::from(jitter_ms) * 2 + 1;
    let delta = ((x as i64).rem_euclid(span)) - i64::from(jitter_ms);
    (i64::from(base_delay_ms) + delta).clamp(0, 3_600_000) as u32
}

pub struct ClickBotzBridge {
    project_root: PathBuf,
    config_path: Option<PathBuf>,
    config: RwLock<ClickBotzConfig>,
    running: Arc<AtomicBool>,
    cancel_flag: Arc<AtomicBool>,
}

fn infer_anchor_frame_for_name(name: &str) -> AnchorFrame {
    let lower = name.trim().to_ascii_lowercase();
    if lower.starts_with("shop_") || lower == "buy_xp" || lower == "reroll" {
        AnchorFrame::ClientBottomCenter
    } else if lower.starts_with("item_") {
        AnchorFrame::ClientLeftCenter
    } else if lower.starts_with("augment_")
        || lower.starts_with("board_")
        || lower.starts_with("bench_")
    {
        AnchorFrame::ClientCenter
    } else {
        AnchorFrame::ClientCenter
    }
}

impl ClickBotzBridge {
    pub fn open(explicit_config: Option<&Path>, project_root: Option<&Path>) -> Result<Self> {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let root = match project_root {
            Some(p) if !p.as_os_str().is_empty() => {
                if p.is_absolute() {
                    p.to_path_buf()
                } else {
                    cwd.join(p)
                }
            }
            _ => cwd,
        };
        let (cfg, cfg_path) = ClickBotzConfig::load_or_default(explicit_config, Some(&root))?;
        Ok(Self {
            project_root: root,
            config_path: cfg_path,
            config: RwLock::new(cfg),
            running: Arc::new(AtomicBool::new(false)),
            cancel_flag: Arc::new(AtomicBool::new(false)),
        })
    }

    pub fn config_snapshot(&self) -> ClickBotzConfig {
        self.config.read().unwrap().clone()
    }

    pub fn update_config(&self, next: ClickBotzConfig, persist: bool) -> Result<()> {
        if persist {
            if let Some(p) = &self.config_path {
                next.save_to_file(p)?;
            }
        }
        *self.config.write().unwrap() = next;
        Ok(())
    }

    pub fn macro_ini_path(&self) -> PathBuf {
        let cfg = self.config.read().unwrap();
        let p = PathBuf::from(cfg.macro_ini_path.trim());
        if p.is_absolute() {
            p
        } else {
            self.project_root.join(p)
        }
    }

    pub fn status(&self) -> ClickBotzStatus {
        let cfg = self.config.read().unwrap();
        let macro_ini = self.macro_ini_path();
        let calibrated_anchors: Vec<String> = cfg.anchors.keys().cloned().collect();

        ClickBotzStatus {
            backend: if cfg!(windows) {
                "rust-native-win32".to_string()
            } else {
                "unsupported-non-windows".to_string()
            },
            native_ready: cfg!(windows),
            enabled: cfg.enabled,
            dry_run: cfg.dry_run,
            require_window_focus: cfg.require_window_focus,
            target_window_title: cfg.target_window_title.clone(),
            target_window_exe: cfg.target_window_exe.clone(),
            config_path: self.config_path.as_ref().map(|p| p.display().to_string()),
            macro_ini_exists: macro_ini.is_file(),
            macro_ini_path: macro_ini.display().to_string(),
            calibrated_anchors,
            board_grid_calibrated: cfg.board_grid.is_some(),
            bench_grid_calibrated: cfg.bench_grid.is_some(),
            item_grid_calibrated: cfg.item_grid.is_some(),
            expected_client_rect: cfg.expected_client_rect.clone(),
            running: self.running.load(Ordering::SeqCst),
        }
    }

    pub fn load_macro_ini(&self, custom_path: Option<&Path>) -> Result<MacroScript> {
        let path = custom_path
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.macro_ini_path());
        let raw = std::fs::read_to_string(&path)
            .with_context(|| format!("Could not read ClickBotz macro INI at {}", path.display()))?;
        MacroScript::from_ini(&raw)
    }

    pub fn save_macro_ini(
        &self,
        script: &MacroScript,
        custom_path: Option<&Path>,
    ) -> Result<PathBuf> {
        let path = custom_path
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.macro_ini_path());
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let ini = script.to_ini()?;
        let tmp = path.with_extension("ini.tmp");
        std::fs::write(&tmp, ini)?;
        std::fs::rename(&tmp, &path)?;
        Ok(path)
    }

    /// Reads the current cursor coordinates, RGB pixel color, and foreground window rect in pure Rust Win32.
    pub fn probe_cursor_now(&self) -> Result<CapturedPoint> {
        win32_native::probe_cursor_now()
    }

    /// Waits for `F8` to capture a screen anchor (or `Esc` to cancel), mirroring ClickBotz's F8 setup picker in pure Rust.
    pub fn capture_anchors_interactive(
        &self,
        anchor_names: &[String],
        save_client_rect: bool,
        provenance: Option<&str>,
        persist: bool,
    ) -> Result<BTreeMap<String, CalibratedAnchor>> {
        if anchor_names.is_empty() {
            bail!("anchor_names cannot be empty (e.g. shop_1,shop_2,shop_3,shop_4,shop_5)");
        }
        let prov = provenance
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("rust-f8-capture")
            .to_string();

        let mut captured_map = BTreeMap::new();
        let mut last_rect: Option<WindowRect> = None;

        for (idx, name) in anchor_names.iter().enumerate() {
            let trimmed = name.trim();
            if trimmed.is_empty() {
                continue;
            }
            eprintln!(
                "[{}/{}] Hover cursor over '{}' and press F8 to capture (Esc to cancel)...",
                idx + 1,
                anchor_names.len(),
                trimmed
            );
            let pt = win32_native::wait_for_f8_capture()?;
            eprintln!(
                "  Captured '{}' -> ({}, {}) #{} [window: {}]",
                trimmed,
                pt.x,
                pt.y,
                pt.color,
                pt.foreground_window_title.as_deref().unwrap_or("-")
            );
            if save_client_rect && pt.foreground_client_rect.is_some() {
                last_rect = pt.foreground_client_rect.clone();
            }
            let frame = infer_anchor_frame_for_name(trimmed);
            let (ref_w, ref_h) = {
                let c = self.config.read().unwrap();
                (c.reference_width, c.reference_height)
            };
            let (rx, ry) = unproject_to_reference_point(
                pt.x,
                pt.y,
                frame,
                ref_w,
                ref_h,
                pt.foreground_client_rect.as_ref(),
            );
            let stored_frame = if pt.foreground_client_rect.is_some() {
                frame
            } else {
                AnchorFrame::ScreenAbsolute
            };
            captured_map.insert(
                trimmed.to_string(),
                CalibratedAnchor {
                    x: rx,
                    y: ry,
                    frame: stored_frame,
                    color: Some(pt.color),
                    tolerance: Some(15),
                    match_color: false,
                    provenance: prov.clone(),
                },
            );
        }

        let mut cfg = self.config.write().unwrap();
        for (k, v) in &captured_map {
            cfg.anchors.insert(k.clone(), v.clone());
        }
        if save_client_rect {
            if let Some(rect) = last_rect {
                cfg.expected_client_rect = Some(rect);
            }
        }
        if persist {
            if let Some(p) = &self.config_path {
                cfg.save_to_file(p)?;
            }
        }
        Ok(captured_map)
    }

    /// Guided 4-corner F8 calibration for the 4x7 TFT board hex grid.
    pub fn capture_board_grid_interactive(
        &self,
        odd_row_offset_x: i32,
        save_client_rect: bool,
        persist: bool,
    ) -> Result<BoardGridCalibration> {
        let prompts = [
            "Board TOP-LEFT hex (row 0, col 0 — frontline left)",
            "Board TOP-RIGHT hex (row 0, col 6 — frontline right)",
            "Board BOTTOM-LEFT hex (row 3, col 0 — backline left)",
            "Board BOTTOM-RIGHT hex (row 3, col 6 — backline right)",
        ];
        let mut pts = Vec::with_capacity(4);
        let mut last_rect: Option<WindowRect> = None;
        for (idx, desc) in prompts.iter().enumerate() {
            eprintln!("[{}/4] Hover cursor over {desc} and press F8 (Esc cancels)...", idx + 1);
            let p = win32_native::wait_for_f8_capture()?;
            eprintln!("  Captured ({}, {})", p.x, p.y);
            if save_client_rect && p.foreground_client_rect.is_some() {
                last_rect = p.foreground_client_rect;
            }
            pts.push(ScreenPoint { x: p.x, y: p.y });
        }
        let (ref_w, ref_h) = {
            let c = self.config.read().unwrap();
            (c.reference_width, c.reference_height)
        };
        let to_ref = |p: ScreenPoint| -> ScreenPoint {
            let (rx, ry) = unproject_to_reference_point(
                p.x,
                p.y,
                AnchorFrame::ClientCenter,
                ref_w,
                ref_h,
                last_rect.as_ref(),
            );
            ScreenPoint { x: rx, y: ry }
        };
        let grid = BoardGridCalibration {
            top_left: to_ref(pts[0]),
            top_right: to_ref(pts[1]),
            bottom_left: to_ref(pts[2]),
            bottom_right: to_ref(pts[3]),
            odd_row_offset_x,
            frame: if last_rect.is_some() {
                AnchorFrame::ClientCenter
            } else {
                AnchorFrame::ScreenAbsolute
            },
            provenance: "rust-f8-board-grid".to_string(),
        };
        let mut cfg = self.config.write().unwrap();
        cfg.board_grid = Some(grid.clone());
        if save_client_rect {
            if let Some(r) = last_rect {
                cfg.expected_client_rect = Some(r);
            }
        }
        if persist {
            if let Some(p) = &self.config_path {
                cfg.save_to_file(p)?;
            }
        }
        Ok(grid)
    }

    /// Guided 2-endpoint F8 calibration for bench (9 slots) or item bench (10 slots).
    pub fn capture_linear_grid_interactive(
        &self,
        target: &str,
        slots: u8,
        save_client_rect: bool,
        persist: bool,
    ) -> Result<LinearSlotGrid> {
        let count = slots.clamp(2, 12);
        eprintln!(
            "[1/2] Hover cursor over {target} slot #1 (start) and press F8 (Esc cancels)..."
        );
        let p1 = win32_native::wait_for_f8_capture()?;
        eprintln!("  Captured start ({}, {})", p1.x, p1.y);
        eprintln!(
            "[2/2] Hover cursor over {target} slot #{count} (end) and press F8 (Esc cancels)..."
        );
        let p2 = win32_native::wait_for_f8_capture()?;
        eprintln!("  Captured end ({}, {})", p2.x, p2.y);

        let target_frame = match target {
            "item" => AnchorFrame::ClientLeftCenter,
            _ => AnchorFrame::ClientCenter,
        };
        let ref_rect = p2.foreground_client_rect.clone().or(p1.foreground_client_rect.clone());
        let (ref_w, ref_h) = {
            let c = self.config.read().unwrap();
            (c.reference_width, c.reference_height)
        };
        let (rx1, ry1) =
            unproject_to_reference_point(p1.x, p1.y, target_frame, ref_w, ref_h, ref_rect.as_ref());
        let (rx2, ry2) =
            unproject_to_reference_point(p2.x, p2.y, target_frame, ref_w, ref_h, ref_rect.as_ref());

        let grid = LinearSlotGrid {
            start: ScreenPoint { x: rx1, y: ry1 },
            end: ScreenPoint { x: rx2, y: ry2 },
            slots: count,
            frame: if ref_rect.is_some() {
                target_frame
            } else {
                AnchorFrame::ScreenAbsolute
            },
            provenance: format!("rust-f8-{target}-grid"),
        };
        let mut cfg = self.config.write().unwrap();
        match target {
            "bench" => cfg.bench_grid = Some(grid.clone()),
            "item" => cfg.item_grid = Some(grid.clone()),
            other => bail!("Unknown linear grid target '{other}'; expected 'bench' or 'item'"),
        }
        if save_client_rect {
            if let Some(r) = p2.foreground_client_rect.or(p1.foreground_client_rect) {
                cfg.expected_client_rect = Some(r);
            }
        }
        if persist {
            if let Some(p) = &self.config_path {
                cfg.save_to_file(p)?;
            }
        }
        Ok(grid)
    }

    /// Imports points from an existing ClickBotz `macro.ini` into `config/clickbotz.toml` anchors.
    pub fn import_calibration_from_macro_ini(
        &self,
        anchor_names: &[String],
        source_ini: Option<&Path>,
        expected_client_rect: Option<WindowRect>,
        provenance: Option<&str>,
        persist: bool,
    ) -> Result<BTreeMap<String, CalibratedAnchor>> {
        if anchor_names.is_empty() {
            bail!("anchor_names cannot be empty (e.g. shop_1,shop_2,shop_3,shop_4,shop_5)");
        }
        let macro_script = self.load_macro_ini(source_ini)?;
        let point_steps: Vec<&MacroStep> = macro_script
            .steps
            .iter()
            .filter(|s| {
                matches!(
                    s.kind,
                    MacroStepKind::LeftClick
                        | MacroStepKind::RightClick
                        | MacroStepKind::WaitColor
                        | MacroStepKind::WaitColorClick
                )
            })
            .collect();
        if point_steps.len() < anchor_names.len() {
            bail!(
                "macro.ini contains only {} coordinate step(s), but {} anchor name(s) were requested",
                point_steps.len(),
                anchor_names.len()
            );
        }

        let prov = provenance
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("clickbotz-ini-import")
            .to_string();

        let mut cfg = self.config.write().unwrap();
        let mut imported = BTreeMap::new();
        for (name, step) in anchor_names.iter().zip(point_steps.iter()) {
            let key = name.trim().to_string();
            if key.is_empty() {
                continue;
            }
            let anchor = CalibratedAnchor {
                x: step.x,
                y: step.y,
                frame: AnchorFrame::ScreenAbsolute,
                color: Some(step.color.clone()),
                tolerance: Some(step.tolerance),
                match_color: matches!(
                    step.kind,
                    MacroStepKind::WaitColor | MacroStepKind::WaitColorClick
                ),
                provenance: prov.clone(),
            };
            cfg.anchors.insert(key.clone(), anchor.clone());
            imported.insert(key, anchor);
        }
        if let Some(rect) = expected_client_rect {
            cfg.expected_client_rect = Some(rect);
        }
        if persist {
            if let Some(p) = &self.config_path {
                cfg.save_to_file(p)?;
            }
        }
        Ok(imported)
    }

    pub fn compile_plan(
        &self,
        decision: &CoachDecision,
        packet: &GroundedPacket,
    ) -> CompiledAutomationPlan {
        let cfg = self.config.read().unwrap();
        let live_rect = win32_native::find_live_target_client_rect(
            &cfg.target_window_title,
            &cfg.target_window_exe,
        )
        .or_else(|| cfg.expected_client_rect.clone());
        compile_decision_to_macro_for_rect(decision, packet, &cfg, live_rect.as_ref())
    }

    pub fn stop_active(&self) -> bool {
        let was_running = self.running.load(Ordering::SeqCst);
        self.cancel_flag.store(true, Ordering::SeqCst);
        was_running
    }

    pub async fn execute_script(
        &self,
        script: &MacroScript,
        options: ExecuteOptions,
    ) -> Result<ExecutionReport> {
        let started = Instant::now();
        let mut validated = script.clone();
        validated.validate()?;
        let cfg = self.config_snapshot();
        let total = validated.steps.len();

        let effective_dry_run = options.dry_run.unwrap_or(cfg.dry_run);
        let target_title = options
            .target_window_title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&cfg.target_window_title)
            .to_string();
        let target_exe = options
            .target_window_exe
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&cfg.target_window_exe)
            .to_string();
        let require_focus = options
            .require_window_focus
            .unwrap_or(cfg.require_window_focus);
        let jitter_ms = options.delay_jitter_ms.unwrap_or(cfg.delay_jitter_ms);

        if total == 0 {
            return Ok(ExecutionReport {
                ok: true,
                dry_run: effective_dry_run,
                backend: "rust-native-win32".to_string(),
                status: "noop_empty".to_string(),
                executed_steps: 0,
                cycles_completed: 0,
                total_steps: 0,
                target_window: Some(format!("{target_title} ({target_exe})")),
                observed_window_rect: None,
                elapsed_ms: started.elapsed().as_millis() as u64,
                message: "No executable macro steps in plan.".to_string(),
                step_logs: Vec::new(),
            });
        }

        if effective_dry_run {
            let step_logs = validated
                .steps
                .iter()
                .enumerate()
                .map(|(i, s)| StepExecutionLog {
                    index: i + 1,
                    action: s.label.clone().unwrap_or_else(|| format!("{:?}", s.kind)),
                    status: "dry_run".to_string(),
                    detail: format!(
                        "kind={:?} pos=({},{}) key={} delay={}ms (+/-{}ms jitter)",
                        s.kind, s.x, s.y, s.key, s.delay_ms, jitter_ms
                    ),
                })
                .collect();
            return Ok(ExecutionReport {
                ok: true,
                dry_run: true,
                backend: "rust-native-win32".to_string(),
                status: "dry_run".to_string(),
                executed_steps: 0,
                cycles_completed: 0,
                total_steps: total,
                target_window: Some(format!("{target_title} ({target_exe})")),
                observed_window_rect: None,
                elapsed_ms: started.elapsed().as_millis() as u64,
                message: format!(
                    "Dry-run validated {total} step(s); pass dry_run=false (or --execute) with ClickBotz enabled to send real Win32 input."
                ),
                step_logs,
            });
        }

        if !cfg.enabled && !options.force_enable {
            return Ok(ExecutionReport {
                ok: false,
                dry_run: false,
                backend: "rust-native-win32".to_string(),
                status: "blocked_disabled".to_string(),
                executed_steps: 0,
                cycles_completed: 0,
                total_steps: total,
                target_window: Some(format!("{target_title} ({target_exe})")),
                observed_window_rect: None,
                elapsed_ms: started.elapsed().as_millis() as u64,
                message: "Live ClickBotz execution blocked: set `enabled = true` in config/clickbotz.toml or pass force_enable=true."
                    .to_string(),
                step_logs: Vec::new(),
            });
        }

        if self
            .running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Ok(ExecutionReport {
                ok: false,
                dry_run: false,
                backend: "rust-native-win32".to_string(),
                status: "busy_already_running".to_string(),
                executed_steps: 0,
                cycles_completed: 0,
                total_steps: total,
                target_window: Some(format!("{target_title} ({target_exe})")),
                observed_window_rect: None,
                elapsed_ms: started.elapsed().as_millis() as u64,
                message: "Another ClickBotz execution is already active; stop it before starting a new one."
                    .to_string(),
                step_logs: Vec::new(),
            });
        }

        self.cancel_flag.store(false, Ordering::SeqCst);
        let running_flag = Arc::clone(&self.running);
        let cancel_flag = Arc::clone(&self.cancel_flag);
        let run_spec = NativeRunSpec {
            script: validated,
            target_title,
            target_exe,
            require_focus,
            jitter_ms,
            expected_rect: cfg.expected_client_rect,
            loop_mode: options.loop_mode,
            run_timeout: Duration::from_secs(cfg.run_timeout_secs.max(3)),
        };

        let join_res = tokio::task::spawn_blocking(move || {
            struct RunningReset(Arc<AtomicBool>);
            impl Drop for RunningReset {
                fn drop(&mut self) {
                    self.0.store(false, Ordering::SeqCst);
                }
            }
            let _reset = RunningReset(running_flag);
            win32_native::execute_native_run(&run_spec, &cancel_flag)
        })
        .await;

        match join_res {
            Ok(report) => report,
            Err(err) => bail!("Native ClickBotz worker panicked: {err}"),
        }
    }
}

struct NativeRunSpec {
    script: MacroScript,
    target_title: String,
    target_exe: String,
    require_focus: bool,
    jitter_ms: u32,
    expected_rect: Option<WindowRect>,
    loop_mode: bool,
    run_timeout: Duration,
}

#[cfg(windows)]
mod win32_native {
    use super::*;
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    type HWND = isize;
    type HDC = isize;
    type HANDLE = isize;
    type BOOL = i32;

    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const CLR_INVALID: u32 = 0xFFFF_FFFF;
    const VK_ESCAPE: i32 = 0x1B;
    const VK_F8: i32 = 0x77;
    const VK_F9: i32 = 0x78;

    const INPUT_MOUSE: u32 = 0;
    const INPUT_KEYBOARD: u32 = 1;
    const MOUSEEVENTF_MOVE: u32 = 0x0001;
    const MOUSEEVENTF_LEFTDOWN: u32 = 0x0002;
    const MOUSEEVENTF_LEFTUP: u32 = 0x0004;
    const MOUSEEVENTF_RIGHTDOWN: u32 = 0x0008;
    const MOUSEEVENTF_RIGHTUP: u32 = 0x0010;
    const MOUSEEVENTF_VIRTUALDESK: u32 = 0x4000;
    const MOUSEEVENTF_ABSOLUTE: u32 = 0x8000;
    const SM_XVIRTUALSCREEN: i32 = 76;
    const SM_YVIRTUALSCREEN: i32 = 77;
    const SM_CXVIRTUALSCREEN: i32 = 78;
    const SM_CYVIRTUALSCREEN: i32 = 79;
    const KEYEVENTF_EXTENDEDKEY: u32 = 0x0001;
    const KEYEVENTF_KEYUP: u32 = 0x0002;
    const MAPVK_VK_TO_VSC: u32 = 0;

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
    struct MOUSEINPUT {
        dx: i32,
        dy: i32,
        mouse_data: u32,
        dw_flags: u32,
        time: u32,
        dw_extra_info: usize,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct KEYBDINPUT {
        w_vk: u16,
        w_scan: u16,
        dw_flags: u32,
        time: u32,
        dw_extra_info: usize,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    union INPUT_UNION {
        mi: MOUSEINPUT,
        ki: KEYBDINPUT,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub(super) struct WinInput {
        type_: u32,
        u: INPUT_UNION,
    }

    #[link(name = "user32")]
    extern "system" {
        fn GetForegroundWindow() -> HWND;
        fn SetForegroundWindow(hwnd: HWND) -> BOOL;
        fn AttachThreadInput(id_attach: u32, id_attach_to: u32, f_attach: BOOL) -> BOOL;
        fn IsWindowVisible(hwnd: HWND) -> BOOL;
        fn GetWindowTextW(hwnd: HWND, lp_string: *mut u16, n_max_count: i32) -> i32;
        fn GetWindowThreadProcessId(hwnd: HWND, lpdw_process_id: *mut u32) -> u32;
        fn GetClientRect(hwnd: HWND, lp_rect: *mut RECT) -> BOOL;
        fn ClientToScreen(hwnd: HWND, lp_point: *mut POINT) -> BOOL;
        fn ScreenToClient(hwnd: HWND, lp_point: *mut POINT) -> BOOL;
        fn PostMessageW(hwnd: HWND, msg: u32, w_param: usize, l_param: isize) -> BOOL;
        fn EnumWindows(
            lp_enum_func: extern "system" fn(HWND, isize) -> BOOL,
            l_param: isize,
        ) -> BOOL;
        fn GetCursorPos(lp_point: *mut POINT) -> BOOL;
        fn SetCursorPos(x: i32, y: i32) -> BOOL;
        fn GetSystemMetrics(n_index: i32) -> i32;
        fn SendInput(c_inputs: u32, p_inputs: *const WinInput, cb_size: i32) -> u32;
        fn MapVirtualKeyW(u_code: u32, u_map_type: u32) -> u32;
        fn GetAsyncKeyState(v_key: i32) -> i16;
        fn GetDC(hwnd: HWND) -> HDC;
        fn ReleaseDC(hwnd: HWND, hdc: HDC) -> i32;
    }

    #[link(name = "gdi32")]
    extern "system" {
        fn GetPixel(hdc: HDC, x: i32, y: i32) -> u32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(
            dw_desired_access: u32,
            b_inherit_handle: BOOL,
            dw_process_id: u32,
        ) -> HANDLE;
        fn QueryFullProcessImageNameW(
            h_process: HANDLE,
            dw_flags: u32,
            lp_exe_name: *mut u16,
            lpdw_size: *mut u32,
        ) -> BOOL;
        fn CloseHandle(h_object: HANDLE) -> BOOL;
        fn GetCurrentThreadId() -> u32;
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

    struct ScreenDcGuard(HDC);
    impl Drop for ScreenDcGuard {
        fn drop(&mut self) {
            if self.0 != 0 {
                unsafe {
                    ReleaseDC(0, self.0);
                }
            }
        }
    }

    struct CursorRestoreGuard {
        saved: Option<POINT>,
    }
    impl CursorRestoreGuard {
        fn capture() -> Self {
            let mut pt = POINT::default();
            let ok = unsafe { GetCursorPos(&mut pt) } != 0;
            Self {
                saved: ok.then_some(pt),
            }
        }
    }
    impl Drop for CursorRestoreGuard {
        fn drop(&mut self) {
            if let Some(pt) = self.saved {
                unsafe {
                    SetCursorPos(pt.x, pt.y);
                }
            }
        }
    }

    /// Temporarily brings TFT to foreground when executing actions while user is on another monitor/tab,
    /// waits briefly if user is actively moving the mouse, and restores previous foreground window on drop.
    struct FocusRestoreGuard {
        prev_fg: HWND,
        switched: bool,
    }
    impl FocusRestoreGuard {
        fn activate_temporarily(target_hwnd: HWND) -> Self {
            let prev_fg = unsafe { GetForegroundWindow() };
            if target_hwnd == 0 || prev_fg == target_hwnd {
                return Self {
                    prev_fg: 0,
                    switched: false,
                };
            }
            unsafe {
                let cur_tid = GetCurrentThreadId();
                let mut fg_pid = 0u32;
                let fg_tid = if prev_fg != 0 {
                    GetWindowThreadProcessId(prev_fg, &mut fg_pid)
                } else {
                    0
                };
                if fg_tid != 0 && fg_tid != cur_tid {
                    let _ = AttachThreadInput(fg_tid, cur_tid, 1);
                    let _ = SetForegroundWindow(target_hwnd);
                    let _ = AttachThreadInput(fg_tid, cur_tid, 0);
                } else {
                    let _ = SetForegroundWindow(target_hwnd);
                }
            }
            std::thread::sleep(Duration::from_millis(35));
            Self {
                prev_fg,
                switched: true,
            }
        }
    }
    impl Drop for FocusRestoreGuard {
        fn drop(&mut self) {
            if self.switched && self.prev_fg != 0 {
                unsafe {
                    let cur_tid = GetCurrentThreadId();
                    let mut tgt_pid = 0u32;
                    let tgt_tid = GetWindowThreadProcessId(self.prev_fg, &mut tgt_pid);
                    if tgt_tid != 0 && tgt_tid != cur_tid {
                        let _ = AttachThreadInput(cur_tid, tgt_tid, 1);
                        let _ = SetForegroundWindow(self.prev_fg);
                        let _ = AttachThreadInput(cur_tid, tgt_tid, 0);
                    } else {
                        let _ = SetForegroundWindow(self.prev_fg);
                    }
                }
            }
        }
    }

    /// Guarantees every pressed key/modifier is released even on early abort or focus loss.
    struct HeldKeysGuard {
        vks: Vec<u16>,
    }
    impl HeldKeysGuard {
        fn new() -> Self {
            Self { vks: Vec::new() }
        }
        fn press(&mut self, vk: u16) -> Result<()> {
            send_vk_event(vk, false)?;
            self.vks.push(vk);
            Ok(())
        }
        fn release_all(&mut self) {
            while let Some(vk) = self.vks.pop() {
                let _ = send_vk_event(vk, true);
            }
        }
    }
    impl Drop for HeldKeysGuard {
        fn drop(&mut self) {
            self.release_all();
        }
    }

    fn is_key_down(vk: i32) -> bool {
        (unsafe { GetAsyncKeyState(vk) } as u16 & 0x8000) != 0
    }

    fn is_extended_vk(vk: u16) -> bool {
        matches!(
            vk,
            0x21..=0x28 | 0x2D | 0x2E | 0x5B | 0x5C | 0xA3 | 0xA5
        )
    }

    fn send_vk_event(vk: u16, key_up: bool) -> Result<()> {
        let scan = unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC) } as u16;
        let mut flags = 0_u32;
        if is_extended_vk(vk) {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        if key_up {
            flags |= KEYEVENTF_KEYUP;
        }
        let inp = WinInput {
            type_: INPUT_KEYBOARD,
            u: INPUT_UNION {
                ki: KEYBDINPUT {
                    w_vk: vk,
                    w_scan: scan,
                    dw_flags: flags,
                    time: 0,
                    dw_extra_info: 0,
                },
            },
        };
        let sent = unsafe { SendInput(1, &inp, std::mem::size_of::<WinInput>() as i32) };
        if sent != 1 {
            bail!("Win32 SendInput keyboard event failed for VK 0x{vk:02X}");
        }
        Ok(())
    }

    fn send_mouse_move_abs(x: i32, y: i32) -> Result<()> {
        let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
        let vy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
        let vw = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) }.max(1);
        let vh = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) }.max(1);
        let nx = (((i64::from(x - vx) * 65535) + (i64::from(vw - 1) / 2)) / i64::from((vw - 1).max(1)))
            .clamp(0, 65535) as i32;
        let ny = (((i64::from(y - vy) * 65535) + (i64::from(vh - 1) / 2)) / i64::from((vh - 1).max(1)))
            .clamp(0, 65535) as i32;
        let inp = WinInput {
            type_: INPUT_MOUSE,
            u: INPUT_UNION {
                mi: MOUSEINPUT {
                    dx: nx,
                    dy: ny,
                    mouse_data: 0,
                    dw_flags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                    time: 0,
                    dw_extra_info: 0,
                },
            },
        };
        let sent = unsafe { SendInput(1, &inp, std::mem::size_of::<WinInput>() as i32) };
        if sent != 1 {
            // Fallback to SetCursorPos if SendInput move rejected
            if unsafe { SetCursorPos(x, y) } == 0 {
                bail!("Win32 SendInput mouse move to ({x}, {y}) failed");
            }
        }
        Ok(())
    }

    fn send_mouse_button(right: bool, up: bool) -> Result<()> {
        let flags = match (right, up) {
            (false, false) => MOUSEEVENTF_LEFTDOWN,
            (false, true) => MOUSEEVENTF_LEFTUP,
            (true, false) => MOUSEEVENTF_RIGHTDOWN,
            (true, true) => MOUSEEVENTF_RIGHTUP,
        };
        let inp = WinInput {
            type_: INPUT_MOUSE,
            u: INPUT_UNION {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouse_data: 0,
                    dw_flags: flags,
                    time: 0,
                    dw_extra_info: 0,
                },
            },
        };
        let sent = unsafe { SendInput(1, &inp, std::mem::size_of::<WinInput>() as i32) };
        if sent != 1 {
            bail!("Win32 SendInput mouse event failed");
        }
        Ok(())
    }

    fn read_screen_pixel_rgb(x: i32, y: i32) -> Result<u32> {
        let hdc = unsafe { GetDC(0) };
        if hdc == 0 {
            bail!("Win32 GetDC(0) failed");
        }
        let _dc_guard = ScreenDcGuard(hdc);
        let colorref = unsafe { GetPixel(hdc, x, y) };
        if colorref == CLR_INVALID {
            bail!("Win32 GetPixel({x}, {y}) returned CLR_INVALID");
        }
        // Convert Win32 COLORREF (0x00BBGGRR) to standard 0x00RRGGBB
        let r = colorref & 0xFF;
        let g = (colorref >> 8) & 0xFF;
        let b = (colorref >> 16) & 0xFF;
        Ok((r << 16) | (g << 8) | b)
    }

    #[derive(Debug, Clone)]
    struct WindowInfo {
        hwnd: HWND,
        title: String,
        exe_name: String,
        client_rect: Option<WindowRect>,
    }

    fn inspect_window(hwnd: HWND) -> WindowInfo {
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
        let exe_name = if pid != 0 {
            let hproc = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
            let _hg = HandleGuard(hproc);
            if hproc != 0 {
                let mut path_buf = [0_u16; 512];
                let mut sz = path_buf.len() as u32;
                let ok = unsafe {
                    QueryFullProcessImageNameW(hproc, 0, path_buf.as_mut_ptr(), &mut sz)
                };
                if ok != 0 && sz > 0 {
                    let full = OsString::from_wide(&path_buf[..sz as usize])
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
        let client_rect = if unsafe { GetClientRect(hwnd, &mut rc) } != 0
            && unsafe { ClientToScreen(hwnd, &mut origin) } != 0
        {
            Some(WindowRect {
                x: origin.x,
                y: origin.y,
                width: (rc.right - rc.left).max(0),
                height: (rc.bottom - rc.top).max(0),
                tolerance_px: 4,
            })
        } else {
            None
        };

        WindowInfo {
            hwnd,
            title,
            exe_name,
            client_rect,
        }
    }

    fn matches_target(info: &WindowInfo, target_title: &str, target_exe: &str) -> bool {
        let title_ok = if target_title.is_empty() {
            true
        } else {
            info.title
                .to_ascii_lowercase()
                .contains(&target_title.to_ascii_lowercase())
        };
        let exe_ok = if target_exe.is_empty() {
            true
        } else {
            info.exe_name.eq_ignore_ascii_case(target_exe)
        };
        title_ok && exe_ok
    }

    fn find_target_window(target_title: &str, target_exe: &str) -> Option<WindowInfo> {
        let fg = unsafe { GetForegroundWindow() };
        if fg != 0 {
            let fg_info = inspect_window(fg);
            if matches_target(&fg_info, target_title, target_exe) {
                return Some(fg_info);
            }
        }

        struct EnumCtx<'a> {
            target_title: &'a str,
            target_exe: &'a str,
            found: Option<WindowInfo>,
        }
        extern "system" fn enum_cb(hwnd: HWND, lparam: isize) -> BOOL {
            if unsafe { IsWindowVisible(hwnd) } == 0 {
                return 1;
            }
            let ctx = unsafe { &mut *(lparam as *mut EnumCtx<'_>) };
            let info = inspect_window(hwnd);
            if matches_target(&info, ctx.target_title, ctx.target_exe) {
                ctx.found = Some(info);
                return 0;
            }
            1
        }
        let mut ctx = EnumCtx {
            target_title,
            target_exe,
            found: None,
        };
        unsafe {
            EnumWindows(enum_cb, (&mut ctx as *mut EnumCtx<'_>) as isize);
        }
        ctx.found
    }

    pub fn find_live_target_client_rect(
        target_title: &str,
        target_exe: &str,
    ) -> Option<WindowRect> {
        if target_title.trim().is_empty() && target_exe.trim().is_empty() {
            return None;
        }
        find_target_window(target_title.trim(), target_exe.trim()).and_then(|w| w.client_rect)
    }

    pub fn probe_cursor_now() -> Result<CapturedPoint> {
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) } == 0 {
            bail!("Win32 GetCursorPos failed");
        }
        let rgb = read_screen_pixel_rgb(pt.x, pt.y)?;
        let fg = unsafe { GetForegroundWindow() };
        let (title, exe, rect) = if fg != 0 {
            let info = inspect_window(fg);
            (
                (!info.title.is_empty()).then_some(info.title),
                (!info.exe_name.is_empty()).then_some(info.exe_name),
                info.client_rect,
            )
        } else {
            (None, None, None)
        };
        Ok(CapturedPoint {
            x: pt.x,
            y: pt.y,
            color: format!("{rgb:06X}"),
            foreground_window_title: title,
            foreground_window_exe: exe,
            foreground_client_rect: rect,
        })
    }

    pub fn is_f9_emergency_pressed() -> bool {
        is_key_down(VK_F9)
    }

    pub fn wait_for_f8_capture() -> Result<CapturedPoint> {
        // Wait for any previously held F8/Esc to be released first
        while is_key_down(VK_F8) || is_key_down(VK_ESCAPE) {
            std::thread::sleep(Duration::from_millis(20));
        }
        loop {
            if is_key_down(VK_ESCAPE) {
                bail!("Capture cancelled by Esc");
            }
            if is_key_down(VK_F8) {
                let pt = probe_cursor_now()?;
                while is_key_down(VK_F8) {
                    std::thread::sleep(Duration::from_millis(20));
                }
                return Ok(pt);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    enum GuardVerdict {
        Ok(Option<WindowInfo>),
        Abort {
            status: &'static str,
            message: String,
            info: Option<WindowInfo>,
        },
    }

    fn check_guards(
        spec: &NativeRunSpec,
        cancel_flag: &AtomicBool,
        deadline: Instant,
    ) -> GuardVerdict {
        if cancel_flag.load(Ordering::SeqCst) {
            return GuardVerdict::Abort {
                status: "aborted_stopped",
                message: "Stopped via harness stop request.".to_string(),
                info: None,
            };
        }
        if is_key_down(VK_F9) {
            return GuardVerdict::Abort {
                status: "aborted_f9",
                message: "Stopped by F9 emergency hotkey.".to_string(),
                info: None,
            };
        }
        if Instant::now() >= deadline {
            return GuardVerdict::Abort {
                status: "timeout",
                message: format!(
                    "Run duration/timeout exceeded ({}s).",
                    spec.run_timeout.as_secs()
                ),
                info: None,
            };
        }

        let has_target_filter = !spec.target_title.is_empty() || !spec.target_exe.is_empty();
        if !has_target_filter {
            if spec.require_focus {
                return GuardVerdict::Abort {
                    status: "aborted_no_target",
                    message: "require_window_focus=true but target_window_title and target_window_exe are both empty.".to_string(),
                    info: None,
                };
            }
            return GuardVerdict::Ok(None);
        }

        let Some(info) = find_target_window(&spec.target_title, &spec.target_exe) else {
            return GuardVerdict::Abort {
                status: "aborted_window_missing",
                message: format!(
                    "Target window not found: '{}' ({})",
                    spec.target_title, spec.target_exe
                ),
                info: None,
            };
        };

        if let (Some(expected), Some(observed)) = (&spec.expected_rect, &info.client_rect) {
            if !expected.matches(observed) {
                return GuardVerdict::Abort {
                    status: "aborted_layout_mismatch",
                    message: format!(
                        "Window client rect moved/resized: observed {} vs expected {} (tol {}px)",
                        observed.format_compact(),
                        expected.format_compact(),
                        expected.tolerance_px.max(0)
                    ),
                    info: Some(info),
                };
            }
        }

        if spec.require_focus {
            let fg = unsafe { GetForegroundWindow() };
            if fg != info.hwnd {
                return GuardVerdict::Abort {
                    status: "aborted_focus_lost",
                    message: format!("Target window is not focused: '{}'", info.title),
                    info: Some(info),
                };
            }
        }

        GuardVerdict::Ok(Some(info))
    }

    fn sleep_with_guards(
        ms: u32,
        spec: &NativeRunSpec,
        cancel_flag: &AtomicBool,
        deadline: Instant,
    ) -> GuardVerdict {
        if ms == 0 {
            return GuardVerdict::Ok(None);
        }
        let wake_at = Instant::now() + Duration::from_millis(u64::from(ms));
        while Instant::now() < wake_at {
            match check_guards(spec, cancel_flag, deadline) {
                GuardVerdict::Ok(_) => {}
                abort => return abort,
            }
            let rem = wake_at.saturating_duration_since(Instant::now());
            std::thread::sleep(rem.min(Duration::from_millis(20)));
        }
        GuardVerdict::Ok(None)
    }

    const WM_KEYDOWN: u32 = 0x0100;
    const WM_KEYUP: u32 = 0x0101;
    const WM_MOUSEMOVE: u32 = 0x0200;
    const WM_LBUTTONDOWN: u32 = 0x0201;
    const WM_LBUTTONUP: u32 = 0x0202;
    const MK_LBUTTON: usize = 0x0001;
    const VK_LBUTTON: i32 = 0x01;
    const VK_RBUTTON: i32 = 0x02;

    /// Sends a pure background Win32 KeyPress directly to `hwnd` via `PostMessageW`
    /// with ZERO physical cursor movement and ZERO window focus stealing.
    /// Empirically verified on `TFTClient-Win64-Shipping.exe` for `D` (Reroll) and `F` (Buy XP).
    fn send_background_key_press(hwnd: HWND, vk: u16) -> bool {
        if hwnd == 0 {
            return false;
        }
        let scan = unsafe { MapVirtualKeyW(u32::from(vk), 0) } & 0xFF;
        let lparam_down = ((scan << 16) | 1) as isize;
        let lparam_up = ((scan << 16) | 0xC000_0001_u32) as isize;
        let ok_down = unsafe { PostMessageW(hwnd, WM_KEYDOWN, usize::from(vk), lparam_down) } != 0;
        std::thread::sleep(Duration::from_millis(38));
        let ok_up = unsafe { PostMessageW(hwnd, WM_KEYUP, usize::from(vk), lparam_up) } != 0;
        std::thread::sleep(Duration::from_millis(30));
        ok_down && ok_up
    }

    /// Sends a pure background Win32 LeftClick directly to `hwnd` via `PostMessageW`
    /// with ZERO physical cursor movement and ZERO window focus stealing.
    /// Empirically verified on `TFTClient-Win64-Shipping.exe` for all 2D Slate/UMG UI
    /// (Shop 1..5, Buy XP, Reroll, Augment 1..3, Armory 1..4, Chiến Đấu, Dismiss Inspector).
    fn send_background_left_click(hwnd: HWND, screen_x: i32, screen_y: i32) -> bool {
        if hwnd == 0 {
            return false;
        }
        let mut pt = POINT {
            x: screen_x,
            y: screen_y,
        };
        if unsafe { ScreenToClient(hwnd, &mut pt) } == 0 {
            return false;
        }
        if pt.x < 0 || pt.y < 0 {
            return false;
        }
        let lparam = ((((pt.y as u32) & 0xFFFF) << 16) | ((pt.x as u32) & 0xFFFF)) as isize;
        unsafe {
            let _ = PostMessageW(hwnd, WM_MOUSEMOVE, 0, lparam);
        }
        std::thread::sleep(Duration::from_millis(35));
        let ok_down = unsafe { PostMessageW(hwnd, WM_LBUTTONDOWN, MK_LBUTTON, lparam) } != 0;
        std::thread::sleep(Duration::from_millis(42));
        let ok_up = unsafe { PostMessageW(hwnd, WM_LBUTTONUP, 0, lparam) } != 0;
        std::thread::sleep(Duration::from_millis(35));
        ok_down && ok_up
    }

    /// Politely yields to the user whenever they are actively moving their mouse or holding a button
    /// in another window, waiting up to 2.2s for a 280ms idle pause before touching the pointer for a 3D action.
    fn wait_for_user_mouse_idle(
        spec: &NativeRunSpec,
        target_hwnd: HWND,
        cancel_flag: &AtomicBool,
        deadline: Instant,
    ) -> GuardVerdict {
        if spec.require_focus {
            return GuardVerdict::Ok(None);
        }
        let fg = unsafe { GetForegroundWindow() };
        if target_hwnd != 0 && fg == target_hwnd {
            return GuardVerdict::Ok(None);
        }
        let yield_deadline = (Instant::now() + Duration::from_millis(2200)).min(deadline);
        let mut quiet_streak = 0u8;
        let mut prev = POINT::default();
        let _ = unsafe { GetCursorPos(&mut prev) };
        while Instant::now() < yield_deadline {
            if cancel_flag.load(Ordering::SeqCst) {
                return GuardVerdict::Abort {
                    status: "aborted_stopped",
                    message: "Stopped by user cancellation.".to_string(),
                    info: None,
                };
            }
            if is_key_down(VK_F9) {
                return GuardVerdict::Abort {
                    status: "aborted_f9",
                    message: "Stopped by F9 emergency hotkey.".to_string(),
                    info: None,
                };
            }
            std::thread::sleep(Duration::from_millis(70));
            let mut cur = POINT::default();
            let _ = unsafe { GetCursorPos(&mut cur) };
            let dist = (cur.x - prev.x).abs() + (cur.y - prev.y).abs();
            let btn_down = is_key_down(VK_LBUTTON) || is_key_down(VK_RBUTTON);
            prev = cur;
            if dist <= 5 && !btn_down {
                quiet_streak += 1;
                if quiet_streak >= 3 {
                    return GuardVerdict::Ok(None);
                }
            } else {
                quiet_streak = 0;
            }
        }
        GuardVerdict::Abort {
            status: "yielded_user_mouse",
            message: "Yielded 3D pointer action because user is actively using the mouse.".to_string(),
            info: None,
        }
    }

    fn perform_safe_click(
        step: &MacroStep,
        spec: &NativeRunSpec,
        target_hwnd: HWND,
        cancel_flag: &AtomicBool,
        deadline: Instant,
    ) -> Result<std::result::Result<(), (&'static str, String)>> {
        if let GuardVerdict::Abort { status, message, .. } =
            check_guards(spec, cancel_flag, deadline)
        {
            return Ok(Err((status, message)));
        }
        // Pure background PostMessageW for Shop Buys ONLY when TFT is unfocused (0px cursor move, 0 focus steal!).
        // When TFT IS focused, UE5 Slate validates against the real OS cursor position and drops PostMessageW clicks,
        // so we use the instant <60ms SendInput + CursorRestoreGuard path (also for Dismiss Inspector).
        let bg_click_ok = step
            .label
            .as_deref()
            .is_some_and(|l| l.starts_with("Buy ") && l.contains("(shop slot"));
        let tft_is_unfocused = target_hwnd != 0 && unsafe { GetForegroundWindow() } != target_hwnd;
        if step.kind == MacroStepKind::LeftClick
            && bg_click_ok
            && tft_is_unfocused
            && !spec.require_focus
        {
            if send_background_left_click(target_hwnd, step.x, step.y) {
                return Ok(Ok(()));
            }
        }
        if let GuardVerdict::Abort { status, message, .. } =
            wait_for_user_mouse_idle(spec, target_hwnd, cancel_flag, deadline)
        {
            return Ok(Err((status, message)));
        }
        let _focus = if !spec.require_focus && target_hwnd != 0 {
            Some(FocusRestoreGuard::activate_temporarily(target_hwnd))
        } else {
            None
        };
        let _cursor_restore = CursorRestoreGuard::capture();
        send_mouse_move_abs(step.x, step.y)?;
        std::thread::sleep(Duration::from_millis(28));
        let right = step.kind == MacroStepKind::RightClick;
        send_mouse_button(right, false)?;
        std::thread::sleep(Duration::from_millis(26));
        send_mouse_button(right, true)?;
        // Allow 2 game frames before restoring cursor.
        std::thread::sleep(Duration::from_millis(38));
        Ok(Ok(()))
    }

    fn perform_safe_keypress(
        step: &MacroStep,
        spec: &NativeRunSpec,
        target_hwnd: HWND,
        cancel_flag: &AtomicBool,
        deadline: Instant,
    ) -> Result<std::result::Result<(), (&'static str, String)>> {
        let chord = parse_key_chord(&step.key)?;
        if let GuardVerdict::Abort { status, message, .. } =
            check_guards(spec, cancel_flag, deadline)
        {
            return Ok(Err((status, message)));
        }
        // Pure background PostMessageW for single-key hotkeys ('d' Reroll, 'f' Buy XP):
        // 0px cursor movement, 0 focus stealing!
        if !spec.require_focus && target_hwnd != 0 && chord.modifiers.is_empty() {
            if send_background_key_press(target_hwnd, chord.key_vk) {
                return Ok(Ok(()));
            }
        }
        let mut held = HeldKeysGuard::new();
        for &m in &chord.modifiers {
            held.press(m)?;
            std::thread::sleep(Duration::from_millis(12));
        }
        held.press(chord.key_vk)?;
        std::thread::sleep(Duration::from_millis(55));
        held.release_all();
        std::thread::sleep(Duration::from_millis(35));
        Ok(Ok(()))
    }

    /// RAII guard guaranteeing LEFTUP is always sent if a drag-drop aborts mid-flight.
    struct MouseDragGuard {
        left_down: bool,
    }
    impl MouseDragGuard {
        fn new() -> Self {
            Self { left_down: false }
        }
        fn press_left(&mut self) -> Result<()> {
            send_mouse_button(false, false)?;
            self.left_down = true;
            Ok(())
        }
        fn release_left(&mut self) -> Result<()> {
            if self.left_down {
                self.left_down = false;
                send_mouse_button(false, true)?;
            }
            Ok(())
        }
    }
    impl Drop for MouseDragGuard {
        fn drop(&mut self) {
            if self.left_down {
                let _ = send_mouse_button(false, true);
                self.left_down = false;
            }
        }
    }

    fn perform_safe_drag_drop(
        step: &MacroStep,
        spec: &NativeRunSpec,
        target_hwnd: HWND,
        cancel_flag: &AtomicBool,
        deadline: Instant,
    ) -> Result<std::result::Result<(), (&'static str, String)>> {
        if let GuardVerdict::Abort { status, message, .. } =
            check_guards(spec, cancel_flag, deadline)
        {
            return Ok(Err((status, message)));
        }
        if let GuardVerdict::Abort { status, message, .. } =
            wait_for_user_mouse_idle(spec, target_hwnd, cancel_flag, deadline)
        {
            return Ok(Err((status, message)));
        }
        let _focus = if !spec.require_focus && target_hwnd != 0 {
            Some(FocusRestoreGuard::activate_temporarily(target_hwnd))
        } else {
            None
        };
        let _cursor_restore = CursorRestoreGuard::capture();
        send_mouse_move_abs(step.x, step.y)?;
        std::thread::sleep(Duration::from_millis(45));

        let mut drag = MouseDragGuard::new();
        drag.press_left()?;
        std::thread::sleep(Duration::from_millis(55));

        let travel_ms = step.drag_duration_ms.clamp(220, 320);
        let waypoints = (travel_ms / 16).clamp(12, 20);
        let slice_ms = u64::from(travel_ms) / u64::from(waypoints);

        for i in 1..=waypoints {
            if let GuardVerdict::Abort { status, message, .. } =
                check_guards(spec, cancel_flag, deadline)
            {
                let _ = drag.release_left();
                return Ok(Err((status, message)));
            }
            let t = f64::from(i) / f64::from(waypoints);
            // Smoothstep easing so cursor velocity ramps naturally
            let ease = t * t * (3.0 - 2.0 * t);
            let cx = (f64::from(step.x) + f64::from(step.to_x - step.x) * ease).round() as i32;
            let cy = (f64::from(step.y) + f64::from(step.to_y - step.y) * ease).round() as i32;
            let _ = send_mouse_move_abs(cx, cy);
            std::thread::sleep(Duration::from_millis(slice_ms.max(10)));
        }

        let _ = send_mouse_move_abs(step.to_x, step.to_y);
        std::thread::sleep(Duration::from_millis(55));
        drag.release_left()?;
        // Hold cursor briefly so Unreal drop raycast completes before instant restore.
        std::thread::sleep(Duration::from_millis(65));
        Ok(Ok(()))
    }

    fn perform_safe_hover_key(
        step: &MacroStep,
        spec: &NativeRunSpec,
        target_hwnd: HWND,
        cancel_flag: &AtomicBool,
        deadline: Instant,
    ) -> Result<std::result::Result<(), (&'static str, String)>> {
        let chord = parse_key_chord(&step.key)?;
        if let GuardVerdict::Abort { status, message, .. } =
            check_guards(spec, cancel_flag, deadline)
        {
            return Ok(Err((status, message)));
        }
        if let GuardVerdict::Abort { status, message, .. } =
            wait_for_user_mouse_idle(spec, target_hwnd, cancel_flag, deadline)
        {
            return Ok(Err((status, message)));
        }
        let _focus = if !spec.require_focus && target_hwnd != 0 {
            Some(FocusRestoreGuard::activate_temporarily(target_hwnd))
        } else {
            None
        };
        let _cursor_restore = CursorRestoreGuard::capture();
        send_mouse_move_abs(step.x, step.y)?;
        std::thread::sleep(Duration::from_millis(45));
        if let GuardVerdict::Abort { status, message, .. } =
            check_guards(spec, cancel_flag, deadline)
        {
            return Ok(Err((status, message)));
        }
        let mut held = HeldKeysGuard::new();
        for &m in &chord.modifiers {
            held.press(m)?;
            std::thread::sleep(Duration::from_millis(10));
        }
        held.press(chord.key_vk)?;
        std::thread::sleep(Duration::from_millis(40));
        held.release_all();
        // Keep cursor on target briefly while Unreal processes the hover-bound action.
        std::thread::sleep(Duration::from_millis(45));
        Ok(Ok(()))
    }

    pub(super) fn execute_native_run(
        spec: &NativeRunSpec,
        cancel_flag: &AtomicBool,
    ) -> Result<ExecutionReport> {
        let started = Instant::now();
        let total = spec.script.steps.len();
        let loop_end = if spec.loop_mode {
            started + Duration::from_secs_f64(spec.script.duration_secs)
        } else {
            started + spec.run_timeout
        };
        let hard_deadline = (started + spec.run_timeout).min(loop_end);

        let mut logs = Vec::new();
        let mut executed_steps = 0_usize;
        let mut cycles_completed = 0_usize;
        let mut last_title: Option<String> = None;
        let mut last_rect: Option<String> = None;

        // Resolve target HWND once for pure background PostMessageW (2D LeftClick) and per-step 3D focus guards.
        // NEVER capture an outer multi-second CursorRestoreGuard that would yank the user's mouse back to an old spot!
        let target_hwnd = if !spec.target_title.is_empty() || !spec.target_exe.is_empty() {
            find_target_window(&spec.target_title, &spec.target_exe)
                .map(|info| info.hwnd)
                .unwrap_or(0)
        } else {
            0
        };

        let make_report = |ok: bool,
                           status: &str,
                           message: String,
                           executed: usize,
                           cycles: usize,
                           title: Option<String>,
                           rect: Option<String>,
                           step_logs: Vec<StepExecutionLog>|
         -> ExecutionReport {
            ExecutionReport {
                ok,
                dry_run: false,
                backend: "rust-native-win32".to_string(),
                status: status.to_string(),
                executed_steps: executed,
                cycles_completed: cycles,
                total_steps: total,
                target_window: title,
                observed_window_rect: rect,
                elapsed_ms: started.elapsed().as_millis() as u64,
                message,
                step_logs,
            }
        };

        loop {
            for (idx, step) in spec.script.steps.iter().enumerate() {
                let step_num = idx + 1;
                let action_label = step
                    .label
                    .clone()
                    .unwrap_or_else(|| format!("{:?}", step.kind));

                match check_guards(spec, cancel_flag, hard_deadline) {
                    GuardVerdict::Ok(info_opt) => {
                        if let Some(info) = info_opt {
                            last_title = Some(info.title);
                            last_rect = info.client_rect.map(|r| r.format_compact());
                        }
                    }
                    GuardVerdict::Abort {
                        status,
                        message,
                        info,
                    } => {
                        if let Some(i) = info {
                            last_title = Some(i.title);
                            last_rect = i.client_rect.map(|r| r.format_compact());
                        }
                        if spec.loop_mode && status == "timeout" && Instant::now() >= loop_end {
                            return Ok(make_report(
                                true,
                                "completed",
                                format!(
                                    "Loop duration complete ({cycles_completed} cycle(s), {executed_steps} step(s))."
                                ),
                                executed_steps,
                                cycles_completed,
                                last_title,
                                last_rect,
                                logs,
                            ));
                        }
                        logs.push(StepExecutionLog {
                            index: step_num,
                            action: action_label,
                            status: status.to_string(),
                            detail: message.clone(),
                        });
                        return Ok(make_report(
                            false,
                            status,
                            message,
                            executed_steps,
                            cycles_completed,
                            last_title,
                            last_rect,
                            logs,
                        ));
                    }
                }

                match step.kind {
                    MacroStepKind::LeftClick | MacroStepKind::RightClick => {
                        match perform_safe_click(step, spec, target_hwnd, cancel_flag, hard_deadline)? {
                            Ok(()) => {
                                executed_steps += 1;
                                logs.push(StepExecutionLog {
                                    index: step_num,
                                    action: action_label,
                                    status: "ok".to_string(),
                                    detail: format!(
                                        "{} ({},{})",
                                        if step.kind == MacroStepKind::RightClick {
                                            "right_click"
                                        } else {
                                            "left_click"
                                        },
                                        step.x,
                                        step.y
                                    ),
                                });
                            }
                            Err((status, msg)) => {
                                logs.push(StepExecutionLog {
                                    index: step_num,
                                    action: action_label,
                                    status: status.to_string(),
                                    detail: msg.clone(),
                                });
                                return Ok(make_report(
                                    false,
                                    status,
                                    msg,
                                    executed_steps,
                                    cycles_completed,
                                    last_title,
                                    last_rect,
                                    logs,
                                ));
                            }
                        }
                    }
                    MacroStepKind::KeyPress => {
                        match perform_safe_keypress(step, spec, target_hwnd, cancel_flag, hard_deadline)? {
                            Ok(()) => {
                                executed_steps += 1;
                                logs.push(StepExecutionLog {
                                    index: step_num,
                                    action: action_label,
                                    status: "ok".to_string(),
                                    detail: format!("key={}", step.key),
                                });
                            }
                            Err((status, msg)) => {
                                logs.push(StepExecutionLog {
                                    index: step_num,
                                    action: action_label,
                                    status: status.to_string(),
                                    detail: msg.clone(),
                                });
                                return Ok(make_report(
                                    false,
                                    status,
                                    msg,
                                    executed_steps,
                                    cycles_completed,
                                    last_title,
                                    last_rect,
                                    logs,
                                ));
                            }
                        }
                    }
                    MacroStepKind::Wait => {
                        executed_steps += 1;
                        logs.push(StepExecutionLog {
                            index: step_num,
                            action: action_label,
                            status: "ok".to_string(),
                            detail: format!("wait={}ms", step.delay_ms),
                        });
                    }
                    MacroStepKind::DragDrop => {
                        match perform_safe_drag_drop(step, spec, target_hwnd, cancel_flag, hard_deadline)? {
                            Ok(()) => {
                                executed_steps += 1;
                                logs.push(StepExecutionLog {
                                    index: step_num,
                                    action: action_label,
                                    status: "ok".to_string(),
                                    detail: format!(
                                        "drag ({},{}) -> ({},{}) [{}ms]",
                                        step.x, step.y, step.to_x, step.to_y, step.drag_duration_ms
                                    ),
                                });
                            }
                            Err((status, msg)) => {
                                logs.push(StepExecutionLog {
                                    index: step_num,
                                    action: action_label,
                                    status: status.to_string(),
                                    detail: msg.clone(),
                                });
                                return Ok(make_report(
                                    false,
                                    status,
                                    msg,
                                    executed_steps,
                                    cycles_completed,
                                    last_title,
                                    last_rect,
                                    logs,
                                ));
                            }
                        }
                    }
                    MacroStepKind::HoverKey => {
                        match perform_safe_hover_key(step, spec, target_hwnd, cancel_flag, hard_deadline)? {
                            Ok(()) => {
                                executed_steps += 1;
                                logs.push(StepExecutionLog {
                                    index: step_num,
                                    action: action_label,
                                    status: "ok".to_string(),
                                    detail: format!(
                                        "hover ({},{}) + key={}",
                                        step.x, step.y, step.key
                                    ),
                                });
                            }
                            Err((status, msg)) => {
                                logs.push(StepExecutionLog {
                                    index: step_num,
                                    action: action_label,
                                    status: status.to_string(),
                                    detail: msg.clone(),
                                });
                                return Ok(make_report(
                                    false,
                                    status,
                                    msg,
                                    executed_steps,
                                    cycles_completed,
                                    last_title,
                                    last_rect,
                                    logs,
                                ));
                            }
                        }
                    }
                    MacroStepKind::WaitColor | MacroStepKind::WaitColorClick => {
                        let expected_rgb = parse_hex_rgb(&step.color)?;
                        let color_deadline =
                            (Instant::now() + Duration::from_millis(u64::from(step.timeout_ms)))
                                .min(hard_deadline);
                        let mut matched_rgb: Option<u32> = None;
                        let mut last_rgb: Option<u32> = None;

                        while Instant::now() < color_deadline {
                            if let GuardVerdict::Abort { status, message, .. } =
                                check_guards(spec, cancel_flag, hard_deadline)
                            {
                                logs.push(StepExecutionLog {
                                    index: step_num,
                                    action: action_label,
                                    status: status.to_string(),
                                    detail: message.clone(),
                                });
                                return Ok(make_report(
                                    false,
                                    status,
                                    message,
                                    executed_steps,
                                    cycles_completed,
                                    last_title,
                                    last_rect,
                                    logs,
                                ));
                            }
                            let actual = read_screen_pixel_rgb(step.x, step.y)?;
                            last_rgb = Some(actual);
                            if color_matches_rgb(actual, expected_rgb, step.tolerance) {
                                matched_rgb = Some(actual);
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(20));
                        }

                        let Some(hit_rgb) = matched_rgb else {
                            let last_hex = last_rgb
                                .map(|c| format!("{c:06X}"))
                                .unwrap_or_else(|| "NONE".to_string());
                            let msg = format!(
                                "Color wait timed out at step {step_num}: expected #{} tol={}, last #{last_hex}",
                                step.color, step.tolerance
                            );
                            logs.push(StepExecutionLog {
                                index: step_num,
                                action: action_label,
                                status: "timeout_color".to_string(),
                                detail: msg.clone(),
                            });
                            return Ok(make_report(
                                false,
                                "timeout_color",
                                msg,
                                executed_steps,
                                cycles_completed,
                                last_title,
                                last_rect,
                                logs,
                            ));
                        };

                        if step.kind == MacroStepKind::WaitColorClick {
                            if let Err((status, msg)) =
                                perform_safe_click(step, spec, target_hwnd, cancel_flag, hard_deadline)?
                            {
                                logs.push(StepExecutionLog {
                                    index: step_num,
                                    action: action_label,
                                    status: status.to_string(),
                                    detail: msg.clone(),
                                });
                                return Ok(make_report(
                                    false,
                                    status,
                                    msg,
                                    executed_steps,
                                    cycles_completed,
                                    last_title,
                                    last_rect,
                                    logs,
                                ));
                            }
                        }

                        executed_steps += 1;
                        logs.push(StepExecutionLog {
                            index: step_num,
                            action: action_label,
                            status: "ok".to_string(),
                            detail: format!(
                                "color=#{hit_rgb:06X}{}",
                                if step.kind == MacroStepKind::WaitColorClick {
                                    format!(" clicked ({},{})", step.x, step.y)
                                } else {
                                    " matched".to_string()
                                }
                            ),
                        });
                    }
                }

                if step.delay_ms > 0 {
                    let actual_delay = jittered_delay_ms(step.delay_ms, spec.jitter_ms, step_num);
                    if let GuardVerdict::Abort { status, message, .. } =
                        sleep_with_guards(actual_delay, spec, cancel_flag, hard_deadline)
                    {
                        if spec.loop_mode && status == "timeout" && Instant::now() >= loop_end {
                            return Ok(make_report(
                                true,
                                "completed",
                                format!(
                                    "Loop duration complete ({cycles_completed} cycle(s), {executed_steps} step(s))."
                                ),
                                executed_steps,
                                cycles_completed,
                                last_title,
                                last_rect,
                                logs,
                            ));
                        }
                        return Ok(make_report(
                            false,
                            status,
                            format!("Interrupted during delay after step {step_num}: {message}"),
                            executed_steps,
                            cycles_completed,
                            last_title,
                            last_rect,
                            logs,
                        ));
                    }
                }
            }

            cycles_completed += 1;
            if !spec.loop_mode || Instant::now() >= loop_end {
                break;
            }
            let gap = jittered_delay_ms(spec.script.gap_ms, spec.jitter_ms, cycles_completed);
            if let GuardVerdict::Abort { status, message, .. } =
                sleep_with_guards(gap, spec, cancel_flag, hard_deadline)
            {
                if status == "timeout" && Instant::now() >= loop_end {
                    break;
                }
                return Ok(make_report(
                    false,
                    status,
                    format!("Interrupted during inter-cycle gap: {message}"),
                    executed_steps,
                    cycles_completed,
                    last_title,
                    last_rect,
                    logs,
                ));
            }
        }

        Ok(make_report(
            true,
            "completed",
            format!(
                "Executed {executed_steps} step(s) across {cycles_completed} cycle(s) via native Rust Win32."
            ),
            executed_steps,
            cycles_completed,
            last_title,
            last_rect,
            logs,
        ))
    }
}

#[cfg(not(windows))]
mod win32_native {
    use super::*;

    pub fn find_live_target_client_rect(
        _target_title: &str,
        _target_exe: &str,
    ) -> Option<WindowRect> {
        None
    }

    pub fn probe_cursor_now() -> Result<CapturedPoint> {
        bail!("Native ClickBotz Win32 cursor probe is only supported on Windows")
    }

    pub fn is_f9_emergency_pressed() -> bool {
        false
    }

    pub fn wait_for_f8_capture() -> Result<CapturedPoint> {
        bail!("Native ClickBotz Win32 F8 capture is only supported on Windows")
    }

    pub(super) fn execute_native_run(
        _spec: &NativeRunSpec,
        _cancel_flag: &AtomicBool,
    ) -> Result<ExecutionReport> {
        bail!("Native ClickBotz Win32 execution is only supported on Windows")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{BoardObservation, HudShopAction, ShopCard};
    use crate::engine::HarnessEngine;
    use crate::memory::MatchMemory;
    use crate::store::KnowledgeStore;
    use tempfile::tempdir;

    #[cfg(all(windows, target_pointer_width = "64"))]
    #[test]
    fn win32_input_struct_matches_x64_abi_size() {
        assert_eq!(std::mem::size_of::<win32_native::WinInput>(), 40);
    }

    #[test]
    fn macro_ini_roundtrip_and_color_and_key_validation_match_clickbotz_rules() {
        let mut script = MacroScript {
            duration_secs: 15.0,
            gap_ms: 250,
            steps: vec![
                MacroStep::left_click(500, 960, 120, None),
                MacroStep::key_press("^d", 140, None),
                MacroStep::wait_color_click(700, 960, "0x1a2b3c".into(), 12, 150, 2000, None),
            ],
        };
        let ini = script.to_ini().expect("valid ini");
        let parsed = MacroScript::from_ini(&ini).expect("round-trip parse");
        assert_eq!(parsed.steps.len(), 3);
        assert_eq!(parsed.steps[0].kind, MacroStepKind::LeftClick);
        assert_eq!(parsed.steps[1].key, "^d");
        assert_eq!(parsed.steps[2].color, "1A2B3C");

        let chord = parse_key_chord("^d").unwrap();
        assert_eq!(chord.modifiers, vec![0x11]);
        assert_eq!(chord.key_vk, u16::from(b'D'));

        assert!(color_matches_rgb(0x102030, 0x151B35, 5));
        assert!(!color_matches_rgb(0x102030, 0x162030, 5));

        // Forbidden control key F9 must be rejected just like ClickBotz `macro-model.ahk`
        script.steps.push(MacroStep::key_press("F9", 100, None));
        assert!(script.validate().is_err());
    }

    #[test]
    fn compile_decision_gates_uncalibrated_anchors_and_emits_calibrated_shop_augment_econ() {
        let dir = tempdir().unwrap();
        let store = KnowledgeStore::open(dir.path().join("cb_test.db")).unwrap();
        let mem = MatchMemory::new("3-2");
        let obs = BoardObservation {
            stage: "3-2".into(),
            hp: 75,
            gold: 40,
            level: 6,
            shop: vec![
                ShopCard {
                    slot: 1,
                    name: "Ekko".into(),
                    cost: Some(3),
                },
                ShopCard {
                    slot: 2,
                    name: "Neeko".into(),
                    cost: Some(1),
                },
            ],
            augment_choices: vec!["Silver Spoon".into(), "Pandora's Items".into()],
            ..Default::default()
        };
        let packet = HarnessEngine::build_grounded_packet(&store, &mem, obs, 3).unwrap();
        let decision = CoachDecision {
            target_comp: "True Damage Ekko".into(),
            econ_action: "SLOW_ROLL".into(),
            shop_actions: vec![
                HudShopAction {
                    name: "Ekko".into(),
                    action: "BUY".into(),
                    cost: Some(3),
                    reason: "Core".into(),
                },
                HudShopAction {
                    name: "Neeko".into(),
                    action: "BUY".into(),
                    cost: Some(1),
                    reason: "Pair".into(),
                },
            ],
            augment_pick: Some("Pandora's Items".into()),
            ..Default::default()
        };

        let mut cfg = ClickBotzConfig::default();
        cfg.anchors.clear();
        cfg.board_grid = None;
        cfg.bench_grid = None;
        cfg.item_grid = None;
        let plan_uncal = compile_decision_to_macro(&decision, &packet, &cfg);
        assert_eq!(plan_uncal.uncalibrated_missing.len(), 3);
        assert_eq!(plan_uncal.script.steps.len(), 1);
        assert_eq!(plan_uncal.script.steps[0].kind, MacroStepKind::KeyPress);
        assert_eq!(plan_uncal.script.steps[0].key, "d");

        cfg.anchors.insert(
            "shop_1".into(),
            CalibratedAnchor {
                x: 520,
                y: 980,
                frame: AnchorFrame::ScreenAbsolute,
                color: None,
                tolerance: None,
                match_color: false,
                provenance: "test-cal".into(),
            },
        );
        cfg.anchors.insert(
            "augment_2".into(),
            CalibratedAnchor {
                x: 960,
                y: 540,
                frame: AnchorFrame::ScreenAbsolute,
                color: None,
                tolerance: None,
                match_color: false,
                provenance: "test-cal".into(),
            },
        );
        let plan_cal = compile_decision_to_macro(&decision, &packet, &cfg);
        assert_eq!(plan_cal.uncalibrated_missing.len(), 1);
        assert!(plan_cal.uncalibrated_missing[0].contains("shop_2"));
        assert_eq!(plan_cal.script.steps.len(), 3);
        assert_eq!(plan_cal.script.steps[0].x, 960);
        assert_eq!(plan_cal.script.steps[1].x, 520);
        assert_eq!(plan_cal.script.steps[2].key, "d");
    }

    #[tokio::test]
    async fn dry_run_disabled_live_guards_and_native_window_missing_abort_work() {
        let dir = tempdir().unwrap();
        let cfg_path = dir.path().join("config").join("clickbotz.toml");
        let bridge = ClickBotzBridge::open(Some(&cfg_path), Some(dir.path())).unwrap();
        let mut isolated = bridge.config_snapshot();
        isolated.enabled = false;
        isolated.dry_run = true;
        bridge.update_config(isolated, false).unwrap();

        let script = MacroScript {
            duration_secs: 5.0,
            gap_ms: 200,
            steps: vec![
                MacroStep::left_click(111, 222, 100, None),
                MacroStep::left_click(333, 444, 100, None),
            ],
        };

        // 1) Dry-run succeeds with 0 executed steps
        let dry = bridge
            .execute_script(
                &script,
                ExecuteOptions {
                    dry_run: Some(true),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert!(dry.ok && dry.dry_run && dry.executed_steps == 0 && dry.step_logs.len() == 2);

        // 2) Live run while enabled=false is cleanly blocked
        let blocked = bridge
            .execute_script(
                &script,
                ExecuteOptions {
                    dry_run: Some(false),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert!(!blocked.ok && blocked.status == "blocked_disabled");

        // 3) Native Win32 live guard aborts immediately with `aborted_window_missing` for nonexistent target (<5ms, zero OS input)
        #[cfg(windows)]
        {
            let missing = bridge
                .execute_script(
                    &script,
                    ExecuteOptions {
                        dry_run: Some(false),
                        force_enable: true,
                        target_window_title: Some("NonExistent_Synapse_Window_99182".into()),
                        target_window_exe: Some("nonexistent_synapse_99182.exe".into()),
                        require_window_focus: Some(true),
                        ..Default::default()
                    },
                )
                .await
                .unwrap();
            assert!(!missing.ok);
            assert_eq!(missing.backend, "rust-native-win32");
            assert_eq!(missing.status, "aborted_window_missing");
            assert_eq!(missing.executed_steps, 0);
        }

        // 4) Save macro.ini -> import calibration -> persists to clickbotz.toml
        let ini_path = dir.path().join("macro.ini");
        bridge.save_macro_ini(&script, Some(&ini_path)).unwrap();
        let imported = bridge
            .import_calibration_from_macro_ini(
                &["shop_1".into(), "shop_2".into()],
                Some(&ini_path),
                Some(WindowRect {
                    x: 0,
                    y: 0,
                    width: 1920,
                    height: 1080,
                    tolerance_px: 4,
                }),
                Some("unit-test"),
                true,
            )
            .unwrap();
        assert_eq!(imported["shop_1"].x, 111);
        assert_eq!(imported["shop_2"].y, 444);

        let reloaded = ClickBotzConfig::load_from_file(&cfg_path).unwrap();
        assert_eq!(reloaded.anchors["shop_1"].x, 111);
        assert_eq!(reloaded.expected_client_rect.unwrap().width, 1920);
    }

    #[test]
    fn grid_interpolation_and_full_autoplayer_compiler_emit_sell_buy_swap_and_item_drag_steps() {
        use crate::domain::{HudItemSlam, ItemBenchSlot, ObservedUnit, UnitSlotPosition};

        let board_grid = BoardGridCalibration {
            top_left: ScreenPoint { x: 500, y: 400 },
            top_right: ScreenPoint { x: 1400, y: 400 },
            bottom_left: ScreenPoint { x: 440, y: 700 },
            bottom_right: ScreenPoint { x: 1460, y: 700 },
            odd_row_offset_x: 30,
            frame: AnchorFrame::ScreenAbsolute,
            provenance: "test".into(),
        };
        assert_eq!(board_grid.resolve_hex(0, 0), Some((500, 400)));
        assert_eq!(board_grid.resolve_hex(0, 6), Some((1400, 400)));
        assert_eq!(board_grid.resolve_hex(3, 0), Some((470, 700))); // 440 + 30 odd_row_offset
        assert_eq!(board_grid.resolve_hex(0, 3), Some((950, 400)));

        let bench_grid = LinearSlotGrid {
            start: ScreenPoint { x: 400, y: 800 },
            end: ScreenPoint { x: 1200, y: 800 },
            slots: 9,
            frame: AnchorFrame::ScreenAbsolute,
            provenance: "test".into(),
        };
        assert_eq!(bench_grid.resolve_slot(1), Some((400, 800)));
        assert_eq!(bench_grid.resolve_slot(5), Some((800, 800)));
        assert_eq!(bench_grid.resolve_slot(9), Some((1200, 800)));

        let item_grid = LinearSlotGrid {
            start: ScreenPoint { x: 300, y: 760 },
            end: ScreenPoint { x: 300, y: 490 },
            slots: 10,
            frame: AnchorFrame::ScreenAbsolute,
            provenance: "test".into(),
        };

        let mut cfg = ClickBotzConfig::default();
        cfg.anchors.clear();
        cfg.board_grid = Some(board_grid);
        cfg.bench_grid = Some(bench_grid);
        cfg.item_grid = Some(item_grid);
        cfg.sell_key = Some("e".into());
        cfg.deploy_key = Some("w".into());
        cfg.anchors.insert(
            "shop_1".into(),
            CalibratedAnchor {
                x: 520,
                y: 980,
                frame: AnchorFrame::ScreenAbsolute,
                color: None,
                tolerance: None,
                match_color: false,
                provenance: "test".into(),
            },
        );

        let dir = tempdir().unwrap();
        let store = KnowledgeStore::open(dir.path().join("ap_test.db")).unwrap();
        let mem = MatchMemory::new("3-2");
        let obs = BoardObservation {
            stage: "4-2".into(),
            hp: 68,
            gold: 34,
            level: 7,
            board: vec![ObservedUnit {
                name: "Ekko".into(),
                stars: 2,
                cost: Some(3),
                items: vec![],
            }],
            bench: vec![
                ObservedUnit {
                    name: "Swain".into(),
                    stars: 1,
                    cost: Some(3),
                    items: vec![],
                },
                ObservedUnit {
                    name: "Qiyana".into(),
                    stars: 2,
                    cost: Some(2),
                    items: vec![],
                },
            ],
            shop: vec![ShopCard {
                slot: 1,
                name: "Ekko".into(),
                cost: Some(3),
            }],
            components: vec!["Tear of the Goddess".into(), "Giant's Belt".into()],
            unit_positions: vec![
                UnitSlotPosition {
                    name: "Ekko".into(),
                    location: "board".into(),
                    board_row: Some(0),
                    board_col: Some(3),
                    bench_slot: None,
                },
                UnitSlotPosition {
                    name: "Swain".into(),
                    location: "bench".into(),
                    board_row: None,
                    board_col: None,
                    bench_slot: Some(1),
                },
                UnitSlotPosition {
                    name: "Qiyana".into(),
                    location: "bench".into(),
                    board_row: None,
                    board_col: None,
                    bench_slot: Some(2),
                },
            ],
            item_bench_slots: vec![
                ItemBenchSlot {
                    slot: 1,
                    name: "Tear of the Goddess".into(),
                    is_component: true,
                },
                ItemBenchSlot {
                    slot: 2,
                    name: "Giant's Belt".into(),
                    is_component: true,
                },
            ],
            ..Default::default()
        };
        let packet = HarnessEngine::build_grounded_packet(&store, &mem, obs, 3).unwrap();
        let decision = CoachDecision {
            target_comp: "True Damage Ekko".into(),
            econ_action: "SLOW_ROLL".into(),
            sell_bench: vec!["Swain".into()],
            shop_actions: vec![HudShopAction {
                name: "Ekko".into(),
                action: "BUY".into(),
                cost: Some(3),
                reason: "Core".into(),
            }],
            board_in: vec!["Qiyana".into()],
            carry: Some("Qiyana".into()),
            frontline: vec!["Ekko".into()],
            item_slams: vec![HudItemSlam {
                item: "Spirit Visage".into(),
                target_unit: "Ekko".into(),
                consumes: vec!["Giant's Belt".into(), "Tear of the Goddess".into()],
                why: "Frontline sustain".into(),
            }],
            ..Default::default()
        };

        let plan = compile_decision_to_macro(&decision, &packet, &cfg);
        assert!(plan.uncalibrated_missing.is_empty());
        // Expected sequence:
        // 1) Sell Swain (HoverKey 'e')
        // 2) Buy Ekko (LeftClick shop_1)
        // 3) Deploy Qiyana (DragDrop bench #2 -> open backline hex)
        // 4) Drag Giant's Belt (item slot #2 -> Ekko hex (0,3))
        // 5) Drag Tear (item slot #1 -> Ekko hex (0,3))
        // 6) Reroll (KeyPress 'd')
        assert_eq!(plan.script.steps.len(), 6);
        assert_eq!(plan.script.steps[0].kind, MacroStepKind::HoverKey);
        assert_eq!(plan.script.steps[0].key, "e");
        assert_eq!(plan.script.steps[1].kind, MacroStepKind::LeftClick);
        assert_eq!(plan.script.steps[2].kind, MacroStepKind::DragDrop);
        assert_eq!(plan.script.steps[3].kind, MacroStepKind::DragDrop);
        assert_eq!((plan.script.steps[3].to_x, plan.script.steps[3].to_y), (950, 400));
        assert_eq!(plan.script.steps[4].kind, MacroStepKind::DragDrop);
        assert_eq!((plan.script.steps[4].to_x, plan.script.steps[4].to_y), (950, 400));
        assert_eq!(plan.script.steps[5].kind, MacroStepKind::KeyPress);
        assert_eq!(plan.script.steps[5].key, "d");
    }

    #[test]
    fn dynamic_shortest_side_projection_matches_observed_1366x768_1280x800_and_1920x1080() {
        let cfg = ClickBotzConfig::default();

        // 1) 1920x1080 Fullscreen at (0,0): Item slot 1 = (28, 283), slot 10 = (28, 769)
        let fs_1080 = WindowRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            tolerance_px: 4,
        };
        assert_eq!(cfg.resolve_item_slot_for_rect(1, Some(&fs_1080)), Some((28, 283)));
        assert_eq!(cfg.resolve_item_slot_for_rect(10, Some(&fs_1080)), Some((28, 769)));

        // 2) 1366x768 Windowed at (277,132): local item 1 = (20, 201) -> screen (297, 333)
        let win_1366 = WindowRect {
            x: 277,
            y: 132,
            width: 1366,
            height: 768,
            tolerance_px: 4,
        };
        let (ix1, iy1) = cfg.resolve_item_slot_for_rect(1, Some(&win_1366)).unwrap();
        assert!((ix1 - 297).abs() <= 1 && (iy1 - 333).abs() <= 1);
        let (sx3, sy3, _) = cfg.resolve_anchor_for_rect("shop_3", Some(&win_1366)).unwrap();
        assert!((sx3 - 949).abs() <= 2 && (sy3 - 842).abs() <= 2);

        // 3) 1280x800 (16:10) Windowed at (320,116): observed local item 1 Y = 209, item 10 Y = 569!
        let win_1280x800 = WindowRect {
            x: 320,
            y: 116,
            width: 1280,
            height: 800,
            tolerance_px: 4,
        };
        let (_, iy1_1610) = cfg.resolve_item_slot_for_rect(1, Some(&win_1280x800)).unwrap();
        let (_, iy10_1610) = cfg.resolve_item_slot_for_rect(10, Some(&win_1280x800)).unwrap();
        assert!((iy1_1610 - (116 + 209)).abs() <= 1);
        assert!((iy10_1610 - (116 + 569)).abs() <= 1);

        // 4) Round-trip unproject -> project preserves pixel within +-1px across all 8 TFT resolutions
        for (w, h) in [
            (1280, 720),
            (1280, 800),
            (1360, 768),
            (1366, 768),
            (1440, 900),
            (1600, 900),
            (1680, 1050),
            (1920, 1080),
        ] {
            let rc = WindowRect { x: 100, y: 50, width: w, height: h, tolerance_px: 4 };
            let (px, py) = project_reference_point(945, 998, AnchorFrame::ClientBottomCenter, 1920, 1080, Some(&rc));
            let (rx, ry) = unproject_to_reference_point(px, py, AnchorFrame::ClientBottomCenter, 1920, 1080, Some(&rc));
            assert!((rx - 945).abs() <= 1 && (ry - 998).abs() <= 1);
        }

        // 5) Calibrated Augment 1..3 anchors project symmetrically across 1366x768 & 1920x1080
        let (a1x, a1y, _) = cfg.resolve_anchor_for_rect("augment_1", Some(&win_1366)).unwrap();
        let (a2x, a2y, _) = cfg.resolve_anchor_for_rect("augment_2", Some(&win_1366)).unwrap();
        let (a3x, a3y, _) = cfg.resolve_anchor_for_rect("augment_3", Some(&win_1366)).unwrap();
        assert!((a1x - (277 + 377)).abs() <= 1 && (a1y - (132 + 384)).abs() <= 1);
        assert!((a2x - (277 + 683)).abs() <= 1 && (a2y - (132 + 384)).abs() <= 1);
        assert!((a3x - (277 + 989)).abs() <= 1 && (a3y - (132 + 384)).abs() <= 1);
    }

    #[test]
    fn item_bench_compacting_and_newly_deployed_unit_slam_targeting() {
        use crate::domain::{HudItemSlam, ItemBenchSlot, ObservedUnit, UnitSlotPosition};
        let cfg = ClickBotzConfig::default();
        let dir = tempdir().unwrap();
        let store = KnowledgeStore::open(dir.path().join("compact_test.db")).unwrap();
        let mem = MatchMemory::new("1-3");
        let obs = BoardObservation {
            stage: "1-3".into(),
            hp: 100,
            gold: 4,
            level: 3,
            bench: vec![ObservedUnit {
                name: "Taric".into(),
                stars: 2,
                cost: Some(1),
                items: vec![],
            }],
            components: vec![
                "Tear of the Goddess".into(),
                "Giant's Belt".into(),
                "B.F. Sword".into(),
            ],
            unit_positions: vec![UnitSlotPosition {
                name: "Taric".into(),
                location: "bench".into(),
                board_row: None,
                board_col: None,
                bench_slot: Some(1),
            }],
            item_bench_slots: vec![
                ItemBenchSlot {
                    slot: 3,
                    name: "Tear of the Goddess".into(),
                    is_component: true,
                },
                ItemBenchSlot {
                    slot: 4,
                    name: "Giant's Belt".into(),
                    is_component: true,
                },
                ItemBenchSlot {
                    slot: 5,
                    name: "B.F. Sword".into(),
                    is_component: true,
                },
            ],
            ..Default::default()
        };
        let packet = HarnessEngine::build_grounded_packet(&store, &mem, obs, 3).unwrap();
        let decision = CoachDecision {
            target_comp: "Beach Pop".into(),
            econ_action: "HOLD".into(),
            board_in: vec!["Taric".into()],
            frontline: vec!["Taric".into()],
            item_slams: vec![
                HudItemSlam {
                    item: "Spirit Visage".into(),
                    target_unit: "Taric".into(),
                    consumes: vec!["Tear of the Goddess".into(), "Giant's Belt".into()],
                    why: "Tank".into(),
                },
                HudItemSlam {
                    item: "B.F. Sword".into(),
                    target_unit: "Taric".into(),
                    consumes: vec![],
                    why: "Extra AD".into(),
                },
            ],
            ..Default::default()
        };

        let fs_1080 = WindowRect { x: 0, y: 0, width: 1920, height: 1080, tolerance_px: 4 };
        let plan = compile_decision_to_macro_for_rect(&decision, &packet, &cfg, Some(&fs_1080));
        assert!(plan.uncalibrated_missing.is_empty());
        // Step 0: deploy Taric bench #1 -> frontline hex (0, 3)
        // Steps 1, 2, 3: drag slot 3 -> live #3, slot 4 -> live #3 (compacted!), slot 5 -> live #3 (compacted!)
        assert_eq!(plan.script.steps.len(), 4);
        let deployed_hex = (plan.script.steps[0].to_x, plan.script.steps[0].to_y);
        let slot3_pos = cfg.resolve_item_slot_for_rect(3, Some(&fs_1080)).unwrap();
        for idx in 1..=3 {
            let s = &plan.script.steps[idx];
            assert_eq!(s.kind, MacroStepKind::DragDrop);
            assert_eq!((s.x, s.y), slot3_pos, "item bench should compact upward to slot #3");
            assert_eq!((s.to_x, s.to_y), deployed_hex, "item slam should target Taric's newly deployed board hex");
        }
    }

    #[test]
    fn third_party_unit_hexes_and_active_board_repositioning_move_carry_to_backline() {
        let dir = tempdir().unwrap();
        let store = KnowledgeStore::open(dir.path().join("reposition_test.db")).unwrap();
        let mem = MatchMemory::new("3-2");
        let cfg = ClickBotzConfig::default();
        let fs_1080 = WindowRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            tolerance_px: 4,
        };

        let obs = BoardObservation {
            stage: "2-1".into(),
            level: 4,
            gold: 10,
            screen_phase: Some("prep".into()),
            board: vec![crate::domain::ObservedUnit {
                name: "Ahri".into(),
                stars: 1,
                cost: Some(4),
                items: vec![],
            }],
            unit_positions: vec![crate::domain::UnitSlotPosition {
                name: "Ahri".into(),
                location: "board".into(),
                board_row: Some(0),
                board_col: Some(3),
                bench_slot: None,
            }],
            ..Default::default()
        };

        let mut packet = HarnessEngine::build_grounded_packet(&store, &mem, obs, 3).unwrap();
        let mut unit_hexes = BTreeMap::new();
        unit_hexes.insert("ahri".to_string(), (3_u8, 0_u8));
        unit_hexes.insert("elise".to_string(), (0_u8, 3_u8));
        packet.top_candidates = vec![crate::domain::CompCandidate {
            rank: 1,
            slug: "kda-ahri".into(),
            name: "K/DA Ahri".into(),
            tier: "S".into(),
            playstyle: "Fast 8".into(),
            score: 40,
            fit_label: "Strong".into(),
            is_locked_line: false,
            is_contested: false,
            primary_carry: "Ahri".into(),
            core_units: vec!["Ahri".into(), "Elise".into()],
            early_units: vec![],
            carry_bis_items: vec![],
            frontline_units: vec!["Elise".into()],
            unit_hexes,
            reasons: vec![],
            stage_tip: String::new(),
            source_url: String::new(),
        }];
        packet.relevant_champions = vec![crate::domain::ChampionGlossaryEntry {
            name: "Ahri".into(),
            cost: 4,
            team_size: 1,
            role: "Magic Carry".into(),
            traits: vec![],
            recommended_items: vec![],
            unlock_condition: None,
            ability_summary: String::new(),
        }];

        let decision = CoachDecision {
            target_comp: "K/DA Ahri".into(),
            econ_action: "HOLD".into(),
            carry: Some("Ahri".into()),
            ..Default::default()
        };

        let plan = compile_decision_to_macro_for_rect(&decision, &packet, &cfg, Some(&fs_1080));
        assert_eq!(plan.script.steps.len(), 1);
        let step = &plan.script.steps[0];
        assert_eq!(step.kind, MacroStepKind::DragDrop);
        assert!(
            step.label
                .as_deref()
                .unwrap_or("")
                .contains("Reposition Ahri: hex (0,3) -> hex (3,0)"),
            "Unexpected step label: {:?}",
            step.label
        );
        let expected_dst = cfg.resolve_board_hex_for_rect(3, 0, Some(&fs_1080)).unwrap();
        assert_eq!((step.to_x, step.to_y), expected_dst);

        // Once Ahri is already on backline (3, 0), zero extra reposition drags should fire!
        packet.observation.unit_positions[0].board_row = Some(3);
        packet.observation.unit_positions[0].board_col = Some(0);
        let plan2 = compile_decision_to_macro_for_rect(&decision, &packet, &cfg, Some(&fs_1080));
        assert!(plan2.script.steps.is_empty());
    }
}
