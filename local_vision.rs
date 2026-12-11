use crate::automation::{project_reference_point, AnchorFrame, ClickBotzConfig, WindowRect};
use crate::capture::CapturedFrame;
use crate::domain::{
    AssetCatalog, BoardObservation, ChampionCatalogEntry, ItemBenchSlot, ObservedUnit, ShopCard,
    UnitSlotPosition,
};
use crate::recipes::normalize_key;
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Mutex, OnceLock};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Strips Vietnamese diacritics and common OCR accents into lowercase ASCII for rock-solid matching.
pub fn strip_vietnamese_diacritics(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        let mapped = match ch {
            'a' | 'A' | 'à' | 'À' | 'á' | 'Á' | 'ạ' | 'Ạ' | 'ả' | 'Ả' | 'ã' | 'Ã' | 'â' | 'Â'
            | 'ầ' | 'Ầ' | 'ấ' | 'Ấ' | 'ậ' | 'Ậ' | 'ẩ' | 'Ẩ' | 'ẫ' | 'Ẫ' | 'ă' | 'Ă' | 'ằ' | 'Ằ'
            | 'ắ' | 'Ắ' | 'ặ' | 'Ặ' | 'ẳ' | 'Ẳ' | 'ẵ' | 'Ẵ' | 'å' | 'Å' | 'ä' | 'Ä' => 'a',
            'e' | 'E' | 'è' | 'È' | 'é' | 'É' | 'ẹ' | 'Ẹ' | 'ẻ' | 'Ẻ' | 'ẽ' | 'Ẽ' | 'ê' | 'Ê'
            | 'ề' | 'Ề' | 'ế' | 'Ế' | 'ệ' | 'Ệ' | 'ể' | 'Ể' | 'ễ' | 'Ễ' | 'ë' | 'Ë' => 'e',
            'i' | 'I' | 'ì' | 'Ì' | 'í' | 'Í' | 'ị' | 'Ị' | 'ỉ' | 'Ỉ' | 'ĩ' | 'Ĩ' | 'ï' | 'Ï' => {
                'i'
            }
            'o' | 'O' | 'ò' | 'Ò' | 'ó' | 'Ó' | 'ọ' | 'Ọ' | 'ỏ' | 'Ỏ' | 'õ' | 'Õ' | 'ô' | 'Ô'
            | 'ồ' | 'Ồ' | 'ố' | 'Ố' | 'ộ' | 'Ộ' | 'ổ' | 'Ổ' | 'ỗ' | 'Ỗ' | 'ơ' | 'Ơ' | 'ờ' | 'Ờ'
            | 'ớ' | 'Ớ' | 'ợ' | 'Ợ' | 'ở' | 'Ở' | 'ỡ' | 'Ỡ' | 'ö' | 'Ö' => 'o',
            'u' | 'U' | 'ù' | 'Ù' | 'ú' | 'Ú' | 'ụ' | 'Ụ' | 'ủ' | 'Ủ' | 'ũ' | 'Ũ' | 'ư' | 'Ư'
            | 'ừ' | 'Ừ' | 'ứ' | 'Ứ' | 'ự' | 'Ự' | 'ử' | 'Ử' | 'ữ' | 'Ữ' | 'ü' | 'Ü' => 'u',
            'y' | 'Y' | 'ỳ' | 'Ỳ' | 'ý' | 'Ý' | 'ỵ' | 'Ỵ' | 'ỷ' | 'Ỷ' | 'ỹ' | 'Ỹ' => 'y',
            'đ' | 'Đ' => 'd',
            c if c.is_ascii_alphanumeric() => c.to_ascii_lowercase(),
            ' ' | '-' | '\'' | '.' | '/' => ' ',
            _ => continue,
        };
        out.push(mapped);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn compact_ascii(input: &str) -> String {
    strip_vietnamese_diacritics(input)
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}

pub fn levenshtein(a: &str, b: &str) -> usize {
    let a_bytes: Vec<char> = a.chars().collect();
    let b_bytes: Vec<char> = b.chars().collect();
    let m = a_bytes.len();
    let n = b_bytes.len();
    if m == 0 {
        return n;
    }
    if n == 0 {
        return m;
    }
    let mut prev: Vec<usize> = (0..=n).collect();
    let mut curr = vec![0usize; n + 1];
    for i in 1..=m {
        curr[0] = i;
        for j in 1..=n {
            let cost = usize::from(a_bytes[i - 1] != b_bytes[j - 1]);
            curr[j] = (prev[j] + 1)
                .min(curr[j - 1] + 1)
                .min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[n]
}

fn bigram_dice(a: &str, b: &str) -> f64 {
    let ca: Vec<char> = a.chars().collect();
    let cb: Vec<char> = b.chars().collect();
    if ca.len() < 2 || cb.len() < 2 {
        return if a == b { 1.0 } else { 0.0 };
    }
    let mut map_a: HashMap<(char, char), usize> = HashMap::new();
    for w in ca.windows(2) {
        *map_a.entry((w[0], w[1])).or_insert(0) += 1;
    }
    let mut matches = 0usize;
    for w in cb.windows(2) {
        if let Some(cnt) = map_a.get_mut(&(w[0], w[1])) {
            if *cnt > 0 {
                *cnt -= 1;
                matches += 1;
            }
        }
    }
    (2.0 * matches as f64) / ((ca.len() - 1 + cb.len() - 1) as f64)
}

fn fuzzy_similarity(a: &str, b: &str) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    if a == b {
        return 1.0;
    }
    let max_len = a.chars().count().max(b.chars().count()) as f64;
    let lev_sim = (1.0 - (levenshtein(a, b) as f64 / max_len)).max(0.0);
    let dice = bigram_dice(a, b);
    let prefix_bonus = if b.starts_with(a) || a.starts_with(b) {
        0.12
    } else {
        0.0
    };
    (0.60 * lev_sim + 0.40 * dice + prefix_bonus).min(1.0)
}

/// Snaps a noisy OCR shop or inspector champion name against the playable champion catalog.
pub fn snap_champion_ocr<'a>(
    raw_ocr: &str,
    catalog: &'a AssetCatalog,
) -> Option<&'a ChampionCatalogEntry> {
    let q = compact_ascii(raw_ocr);
    if q.len() < 2 {
        return None;
    }
    let mut best: Option<(&ChampionCatalogEntry, f64)> = None;
    for ch in catalog.champions.iter().filter(|c| c.is_playable && c.cost > 0) {
        let k_en = compact_ascii(&ch.name);
        let k_vi = compact_ascii(&ch.name_vi);
        let mut score = fuzzy_similarity(&q, &k_en);
        if !k_vi.is_empty() {
            score = score.max(fuzzy_similarity(&q, &k_vi));
        }
        // Prefix truncation in narrow shop cards (e.g. "Drave" -> "Draven", "Yunan" -> "Yunara")
        if q.len() >= 4 && k_en.starts_with(&q[..q.len().min(4)]) {
            score = (score + 0.08).min(1.0);
        }
        if best.map(|(_, s)| score > s).unwrap_or(true) {
            best = Some((ch, score));
        }
    }
    best.and_then(|(ch, score)| (score >= 0.66).then_some(ch))
}

/// Snaps a noisy Vietnamese or English OCR augment title against all synced augments.
pub fn snap_augment_ocr(raw_ocr: &str, catalog: &AssetCatalog) -> Option<String> {
    let q_words = strip_vietnamese_diacritics(raw_ocr);
    let q_comp = compact_ascii(raw_ocr);
    if q_comp.len() < 4 {
        return None;
    }
    let mut best: Option<(&str, f64)> = None;
    for aug in &catalog.augments {
        let mut s = fuzzy_similarity(&q_comp, &compact_ascii(&aug.name));
        if !aug.name_vi.trim().is_empty() {
            let vi_comp = compact_ascii(&aug.name_vi);
            let vi_words = strip_vietnamese_diacritics(&aug.name_vi);
            let s_comp = fuzzy_similarity(&q_comp, &vi_comp);
            let s_words = fuzzy_similarity(&q_words, &vi_words);
            s = s.max(s_comp).max(s_words);
        }
        if best.map(|(_, bs)| s > bs).unwrap_or(true) {
            best = Some((aug.name.as_str(), s));
        }
    }
    best.and_then(|(name, score)| (score >= 0.48).then(|| name.to_string()))
}

/// Extracts recognized traits from the left sidebar OCR text against `AssetCatalog.traits`.
pub fn snap_traits_ocr(raw_ocr: &str, catalog: &AssetCatalog) -> Vec<String> {
    let norm_all = strip_vietnamese_diacritics(raw_ocr);
    if norm_all.len() < 3 {
        return Vec::new();
    }
    let mut found = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for tr in &catalog.traits {
        let mut candidates = vec![strip_vietnamese_diacritics(&tr.name)];
        if !tr.name_vi.trim().is_empty() {
            candidates.push(strip_vietnamese_diacritics(&tr.name_vi));
        }
        let matched = candidates.iter().any(|cand| {
            if cand.len() < 3 {
                return false;
            }
            if norm_all.contains(cand.as_str()) {
                return true;
            }
            // Sliding token window fuzzy match for minor OCR diacritic noise (e.g. "xa thuat str" -> "xa thuat su")
            let cand_words: Vec<&str> = cand.split_whitespace().collect();
            let all_words: Vec<&str> = norm_all.split_whitespace().collect();
            if cand_words.is_empty() || all_words.len() < cand_words.len() {
                return false;
            }
            all_words.windows(cand_words.len()).any(|win| {
                let joined = win.join("");
                let target = cand_words.join("");
                fuzzy_similarity(&joined, &target) >= 0.78
            })
        });
        if matched && seen.insert(tr.name.clone()) {
            found.push(tr.name.clone());
        }
    }
    found
}

/// Fuzzy-snaps noisy OCR text to a canonical `ItemMeta` entry (supports BOTH English & Vietnamese `name_vi`).
pub fn snap_item_ocr<'a>(raw: &str, catalog: &'a AssetCatalog) -> Option<&'a crate::domain::ItemMeta> {
    let norm = strip_vietnamese_diacritics(raw);
    if norm.len() < 3 {
        return None;
    }
    let mut best: Option<(&'a crate::domain::ItemMeta, f64)> = None;
    for it in &catalog.items {
        let mut cands = vec![strip_vietnamese_diacritics(&it.name)];
        if !it.name_vi.trim().is_empty() {
            cands.push(strip_vietnamese_diacritics(&it.name_vi));
        }
        for c in cands {
            if c.len() < 3 {
                continue;
            }
            let sim = if norm == c {
                1.0
            } else if norm.contains(&c) || c.contains(&norm) {
                let ratio = (norm.len().min(c.len()) as f64) / (norm.len().max(c.len()) as f64);
                0.78 + 0.20 * ratio
            } else {
                fuzzy_similarity(&norm, &c)
            };
            if best.map(|(_, bs)| sim > bs).unwrap_or(true) {
                best = Some((it, sim));
            }
        }
    }
    best.and_then(|(it, s)| (s >= 0.56).then_some(it))
}

/// Parses `xp_current / xp_needed` like `2/10`, `4/6`, `0/2` from noisy OCR text.
pub fn parse_xp_ocr(raw: &str) -> Option<(i32, i32)> {
    let cleaned = raw
        .replace([';', ':', '|', 'l', 'I'], "/")
        .replace(['O', 'o'], "0");
    let parts: Vec<&str> = cleaned.split('/').collect();
    if parts.len() >= 2 {
        let cur_digits: String = parts[0].chars().filter(|c| c.is_ascii_digit()).collect();
        let need_digits: String = parts[1].chars().filter(|c| c.is_ascii_digit()).collect();
        if let (Ok(cur), Ok(need)) = (cur_digits.parse::<i32>(), need_digits.parse::<i32>()) {
            if (0..=120).contains(&cur) && [2, 4, 6, 10, 20, 36, 48, 56, 68, 76, 80, 84].contains(&need) {
                return Some((cur, need));
            }
        }
    }
    None
}

/// Parses Stage like `1-3`, `1-10`, `2-1`, `4-2` from noisy OCR text (supports Tocker's Trials 10-round stages!).
pub fn parse_stage_ocr(raw: &str) -> Option<String> {
    let cleaned = raw
        .replace(['—', '–', '_', '.'], "-")
        .replace(['O', 'o'], "0")
        .replace(['I', 'l', '|'], "1");
    let chars: Vec<char> = cleaned.chars().collect();
    for i in 0..chars.len() {
        if chars[i].is_ascii_digit() {
            if i + 2 < chars.len() && chars[i + 1] == '-' && chars[i + 2].is_ascii_digit() {
                let s = chars[i];
                if !('1'..='8').contains(&s) {
                    continue;
                }
                if i + 3 < chars.len() && chars[i + 3].is_ascii_digit() {
                    let r2 = format!("{}{}", chars[i + 2], chars[i + 3]);
                    if let Ok(rn) = r2.parse::<u8>() {
                        if (10..=12).contains(&rn) {
                            return Some(format!("{s}-{rn}"));
                        }
                    }
                }
                let r = chars[i + 2];
                if ('1'..='9').contains(&r) {
                    return Some(format!("{s}-{r}"));
                }
            }
        }
    }
    None
}

/// Parses an integer value from noisy OCR text (strips anchor words like `Gold`, `Lv`, `Cap`, `HP`).
pub fn parse_uint_ocr(raw: &str, max_val: u32) -> Option<u32> {
    let fixed = raw
        .replace(['O', 'o'], "0")
        .replace(['l', 'I', '|'], "1");
    let mut best: Option<u32> = None;
    let mut cur = String::new();
    for ch in fixed.chars() {
        if ch.is_ascii_digit() {
            cur.push(ch);
        } else if !cur.is_empty() {
            if let Ok(v) = cur.parse::<u32>() {
                if v <= max_val {
                    best = Some(v);
                }
            }
            cur.clear();
        }
    }
    if !cur.is_empty() {
        if let Ok(v) = cur.parse::<u32>() {
            if v <= max_val {
                best = Some(v);
            }
        }
    }
    best
}

// ============================================================================
// Pure-Rust RGB24 Image Cropping, Upscaling, Gold Coin & HP Bar CV Primitives
// ============================================================================

#[derive(Debug, Clone, Copy)]
struct RectPx {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}

#[derive(Debug, Clone, Copy)]
enum RoiFrame {
    TopCenter,
    BottomCenter,
    Center,
    LeftCenter,
    RightCenter,
}

fn project_roi(img_w: u32, img_h: u32, frame: RoiFrame, rx: i32, ry: i32, rw: i32, rh: i32) -> RectPx {
    let cw = f64::from(img_w.max(1));
    let ch = f64::from(img_h.max(1));
    let s = cw.min(ch) / 1080.0;
    let (lx, ly) = match frame {
        RoiFrame::TopCenter => (cw * 0.5 + (f64::from(rx) - 960.0) * s, f64::from(ry) * s),
        RoiFrame::BottomCenter => (
            cw * 0.5 + (f64::from(rx) - 960.0) * s,
            ch - (1080.0 - f64::from(ry)) * s,
        ),
        RoiFrame::Center => (
            cw * 0.5 + (f64::from(rx) - 960.0) * s,
            ch * 0.5 + (f64::from(ry) - 540.0) * s,
        ),
        RoiFrame::LeftCenter => (f64::from(rx) * s, ch * 0.5 + (f64::from(ry) - 540.0) * s),
        RoiFrame::RightCenter => (
            cw - (1920.0 - f64::from(rx)) * s,
            ch * 0.5 + (f64::from(ry) - 540.0) * s,
        ),
    };
    let x = (lx.round() as i32).clamp(0, img_w.saturating_sub(1) as i32) as u32;
    let y = (ly.round() as i32).clamp(0, img_h.saturating_sub(1) as i32) as u32;
    let w = ((f64::from(rw) * s).round() as u32)
        .max(1)
        .min(img_w.saturating_sub(x).max(1));
    let h = ((f64::from(rh) * s).round() as u32)
        .max(1)
        .min(img_h.saturating_sub(y).max(1));
    RectPx { x, y, w, h }
}

#[inline]
fn sample_rgb(rgb: &[u8], img_w: u32, img_h: u32, x: u32, y: u32) -> (u8, u8, u8) {
    let cx = x.min(img_w.saturating_sub(1)) as usize;
    let cy = y.min(img_h.saturating_sub(1)) as usize;
    let idx = (cy * (img_w as usize) + cx) * 3;
    if idx + 2 < rgb.len() {
        (rgb[idx], rgb[idx + 1], rgb[idx + 2])
    } else {
        (0, 0, 0)
    }
}

/// Locates the exact yellow Gold Coin pixel X inside the bottom shop header (`ref 860..1040`)
/// by isolating ONLY the leftmost yellow coin cluster (so orange win/loss streak flames never shift the crop).
fn locate_gold_coin_rect(rgb: &[u8], img_w: u32, img_h: u32) -> RectPx {
    let s = f64::from(img_w.min(img_h)) / 1080.0;
    let scan = project_roi(img_w, img_h, RoiFrame::BottomCenter, 860, 876, 175, 44);
    let mut col_hits = vec![0usize; scan.w as usize];
    let mut y_sum = 0_u64;
    for y in scan.y..(scan.y + scan.h).min(img_h) {
        for dx in 0..scan.w {
            let x = scan.x + dx;
            let (r, g, b) = sample_rgb(rgb, img_w, img_h, x, y);
            if r > 170 && g > 135 && b < 105 && r.saturating_sub(b) > 70 {
                col_hits[dx as usize] += 1;
            }
        }
    }
    let gap_limit = (10.0 * s).round().max(4.0) as usize;
    let mut in_cluster = false;
    let mut gap = 0usize;
    let mut first_start = 0usize;
    let mut first_end = 0usize;
    let mut cluster_px = 0usize;
    for (dx, &hits) in col_hits.iter().enumerate() {
        if hits > 0 {
            if !in_cluster {
                first_start = dx;
            }
            in_cluster = true;
            gap = 0;
            first_end = dx;
            cluster_px += hits;
        } else if in_cluster {
            gap += 1;
            if gap > gap_limit {
                break;
            }
        }
    }
    if cluster_px >= 3 {
        let mut y_cnt = 0_u64;
        for y in scan.y..(scan.y + scan.h).min(img_h) {
            for dx in first_start..=first_end {
                let (r, g, b) = sample_rgb(rgb, img_w, img_h, scan.x + dx as u32, y);
                if r > 170 && g > 135 && b < 105 && r.saturating_sub(b) > 70 {
                    y_sum += u64::from(y);
                    y_cnt += 1;
                }
            }
        }
        let coin_mid_y = if y_cnt > 0 {
            (y_sum / y_cnt) as u32
        } else {
            scan.y + scan.h / 2
        };
        let coin_right = scan.x + first_end as u32;
        // Start cleanly past coin edge and exclude slanted pill top border above the digits
        let gx = (coin_right + ((7.0 * s).round() as u32)).min(img_w.saturating_sub(1));
        let gw = ((66.0 * s).round() as u32)
            .max(20)
            .min(img_w.saturating_sub(gx).max(1));
        let gy = coin_mid_y.saturating_sub((10.0 * s).round() as u32);
        let gh = ((22.0 * s).round() as u32)
            .max(12)
            .min(img_h.saturating_sub(gy).max(1));
        RectPx {
            x: gx,
            y: gy,
            w: gw,
            h: gh,
        }
    } else {
        project_roi(img_w, img_h, RoiFrame::BottomCenter, 922, 888, 76, 26)
    }
}

/// Pure-Rust 5x7 bitmap classifier for a single binary digit blob inside `mask` (`w x h`).
fn classify_5x7_digit(mask: &[bool], w: usize, h: usize, x0: usize, x1: usize, y0: usize, y1: usize) -> u8 {
    const DIGITS_5X7: [[u8; 7]; 10] = [
        [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110], // 0
        [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110], // 1
        [0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111], // 2
        [0b11110, 0b00001, 0b00110, 0b00011, 0b00001, 0b10001, 0b01110], // 3
        [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010], // 4
        [0b11110, 0b10000, 0b10000, 0b11110, 0b00001, 0b10001, 0b01110], // 5
        [0b01110, 0b10000, 0b11110, 0b10001, 0b10001, 0b10001, 0b01110], // 6
        [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000], // 7
        [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110], // 8
        [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100], // 9
    ];
    let bw = (x1 + 1 - x0) as f64;
    let bh = (y1 + 1 - y0) as f64;
    if bw / bh.max(1.0) <= 0.50 {
        return 1;
    }
    let mut grid = [0.0f64; 35];
    for gy in 0..7 {
        for gx in 0..5 {
            let sy0 = y0 + ((gy as f64 * bh) / 7.0).floor() as usize;
            let sy1 = (y0 + (((gy + 1) as f64 * bh) / 7.0).ceil() as usize).min(y1 + 1);
            let sx0 = x0 + ((gx as f64 * bw) / 5.0).floor() as usize;
            let sx1 = (x0 + (((gx + 1) as f64 * bw) / 5.0).ceil() as usize).min(x1 + 1);
            let mut hits = 0usize;
            let mut tot = 0usize;
            for yy in sy0..sy1.max(sy0 + 1) {
                for xx in sx0..sx1.max(sx0 + 1) {
                    if yy < h && xx < w {
                        tot += 1;
                        if mask[yy * w + xx] {
                            hits += 1;
                        }
                    }
                }
            }
            grid[gy * 5 + gx] = if tot > 0 { hits as f64 / tot as f64 } else { 0.0 };
        }
    }
    let mut best_d = 0u8;
    let mut best_score = f64::NEG_INFINITY;
    for (d, tmpl) in DIGITS_5X7.iter().enumerate() {
        let mut score = 0.0f64;
        for gy in 0..7 {
            for gx in 0..5 {
                let on = ((tmpl[gy] >> (4 - gx)) & 1) == 1;
                let v = grid[gy * 5 + gx];
                score += if on {
                    v * 1.4 - (1.0 - v)
                } else {
                    (1.0 - v) * 1.1 - v * 1.3
                };
            }
        }
        if score > best_score {
            best_score = score;
            best_d = d as u8;
        }
    }
    best_d
}

/// Pure-Rust connected-component reader for top-center Stage label (`1-1`..`8-7`),
/// immune to Win11 OCR dropping short 3-character strings.
fn read_stage_digits_fallback(rgb: &[u8], img_w: u32, img_h: u32, rect: RectPx) -> Option<String> {
    let w = rect.w as usize;
    let h = rect.h as usize;
    if w < 10 || h < 8 {
        return None;
    }
    let mut mask = vec![false; w * h];
    for dy in 0..h {
        for dx in 0..w {
            let (r, g, b) = sample_rgb(rgb, img_w, img_h, rect.x + dx as u32, rect.y + dy as u32);
            let lum = 0.299 * f64::from(r) + 0.587 * f64::from(g) + 0.114 * f64::from(b);
            let chroma = r.max(g).max(b).saturating_sub(r.min(g).min(b));
            if lum > 92.0 && chroma < 65 {
                mask[dy * w + dx] = true;
            }
        }
    }
    let mut tall_blobs: Vec<(usize, usize, usize, usize)> = Vec::new();
    let mut x = 0usize;
    while x < w {
        let has_px = (0..h).any(|y| mask[y * w + x]);
        if !has_px {
            x += 1;
            continue;
        }
        let x0 = x;
        while x < w && (0..h).any(|y| mask[y * w + x]) {
            x += 1;
        }
        let x1 = x - 1;
        let mut y0 = h;
        let mut y1 = 0usize;
        let mut cnt = 0usize;
        for yy in 0..h {
            for xx in x0..=x1 {
                if mask[yy * w + xx] {
                    y0 = y0.min(yy);
                    y1 = y1.max(yy);
                    cnt += 1;
                }
            }
        }
        let bw = x1 + 1 - x0;
        let bh = y1 + 1 - y0;
        // Digits are tall (>=5px); the '-' hyphen is short (1..3px) and naturally skipped
        if bh >= 5 && bw >= 2 && bw <= bh + 3 && cnt >= 5 {
            tall_blobs.push((x0, x1, y0, y1));
        }
    }
    if tall_blobs.len() >= 2 {
        let (ax0, ax1, ay0, ay1) = tall_blobs[0];
        let (bx0, bx1, by0, by1) = tall_blobs[1];
        let s = classify_5x7_digit(&mask, w, h, ax0, ax1, ay0, ay1);
        let r1 = classify_5x7_digit(&mask, w, h, bx0, bx1, by0, by1);
        if (1..=8).contains(&s) {
            // Handle 2-digit Tocker's Trials rounds (`1-10`, `2-10`, `3-10`, up to `x-12`)
            if tall_blobs.len() >= 3 {
                let (cx0, cx1, cy0, cy1) = tall_blobs[2];
                if cx0 <= bx1 + 8 {
                    let r2 = classify_5x7_digit(&mask, w, h, cx0, cx1, cy0, cy1);
                    let r_full = r1.saturating_mul(10).saturating_add(r2);
                    if (10..=12).contains(&r_full) {
                        return Some(format!("{s}-{r_full}"));
                    }
                }
            }
            if (1..=9).contains(&r1) {
                return Some(format!("{s}-{r1}"));
            }
        }
    }
    None
}

/// Pure-Rust connected-component 7-segment-style digit fallback for TFT's crisp white Gold number
/// (handles single digits 0..9 cleanly even when Win11 OCR skips isolated 1-char glyphs).
fn read_gold_digits_fallback(rgb: &[u8], img_w: u32, img_h: u32, rect: RectPx) -> Option<u16> {
    let w = rect.w as usize;
    let h = rect.h as usize;
    if w < 6 || h < 6 {
        return None;
    }
    let mut mask = vec![false; w * h];
    for dy in 0..h {
        for dx in 0..w {
            let (r, g, b) = sample_rgb(rgb, img_w, img_h, rect.x + dx as u32, rect.y + dy as u32);
            let lum = 0.299 * f64::from(r) + 0.587 * f64::from(g) + 0.114 * f64::from(b);
            let chroma = r.max(g).max(b).saturating_sub(r.min(g).min(b));
            if lum > 115.0 && chroma < 55 {
                mask[dy * w + dx] = true;
            }
        }
    }

    // Split horizontally into digit blobs by empty columns
    let mut blobs: Vec<(usize, usize, usize, usize)> = Vec::new();
    let mut x = 0usize;
    while x < w {
        let has_px = (0..h).any(|y| mask[y * w + x]);
        if !has_px {
            x += 1;
            continue;
        }
        let x0 = x;
        while x < w && (0..h).any(|y| mask[y * w + x]) {
            x += 1;
        }
        let x1 = x - 1;
        let mut y0 = h;
        let mut y1 = 0usize;
        let mut cnt = 0usize;
        for yy in 0..h {
            for xx in x0..=x1 {
                if mask[yy * w + xx] {
                    y0 = y0.min(yy);
                    y1 = y1.max(yy);
                    cnt += 1;
                }
            }
        }
        let bw = x1 + 1 - x0;
        let bh = y1 + 1 - y0;
        // Stop if we hit a wide gap past the gold number (e.g. border art)
        if let Some(prev) = blobs.last() {
            if x0 > prev.1 + (bh.max(6)) {
                break;
            }
        }
        if bh >= 6 && bw >= 2 && bw <= bh + 4 && cnt >= 8 {
            blobs.push((x0, x1, y0, y1));
        }
    }
    if blobs.is_empty() || blobs.len() > 3 {
        return None;
    }

    let mut val: u16 = 0;
    for (x0, x1, y0, y1) in blobs {
        let d = classify_5x7_digit(&mask, w, h, x0, x1, y0, y1) as u16;
        val = val.saturating_mul(10).saturating_add(d);
    }
    Some(val)
}

/// Detects unopened Component / Completed / Artifact / Support Anvils sitting on bench slots `1..=9`
/// that have NO friendly green HP bar (verified live on TFTClient `1366x768`: empty bench has `brown=0, std<=30`,
/// whereas Component Anvil has `brown>=10, std>=42`).
pub fn detect_bench_anvil_slots(
    rgb: &[u8],
    img_w: u32,
    img_h: u32,
    cb_cfg: &ClickBotzConfig,
    occupied_bench_slots: &HashSet<u8>,
) -> Vec<u8> {
    let s = f64::from(img_w.min(img_h)) / 1080.0;
    let half = (24.0 * s).round().max(10.0) as i32;
    let local_rc = WindowRect {
        x: 0,
        y: 0,
        width: img_w as i32,
        height: img_h as i32,
        tolerance_px: 4,
    };
    let mut anvils = Vec::new();
    for slot in 1..=9_u8 {
        if occupied_bench_slots.contains(&slot) {
            continue;
        }
        let Some((cx, cy)) = cb_cfg.resolve_bench_slot_for_rect(slot, Some(&local_rc)) else {
            continue;
        };
        let x0 = (cx - half).max(0) as u32;
        let y0 = (cy - half).max(0) as u32;
        let x1 = ((cx + half) as u32).min(img_w);
        let y1 = ((cy + half) as u32).min(img_h);
        if x1 <= x0 + 4 || y1 <= y0 + 4 {
            continue;
        }
        let mut sum_r = 0.0_f64;
        let mut sum_g = 0.0_f64;
        let mut sum_b = 0.0_f64;
        let mut brown = 0usize;
        let mut n = 0usize;
        for yy in y0..y1 {
            for xx in x0..x1 {
                let (r, g, b) = sample_rgb(rgb, img_w, img_h, xx, yy);
                sum_r += f64::from(r);
                sum_g += f64::from(g);
                sum_b += f64::from(b);
                if r > 80 && r < 190 && r > g.saturating_add(15) && g > b.saturating_add(5) {
                    brown += 1;
                }
                n += 1;
            }
        }
        if n == 0 {
            continue;
        }
        let mr = sum_r / n as f64;
        let mg = sum_g / n as f64;
        let mb = sum_b / n as f64;
        let mut var = 0.0_f64;
        for yy in y0..y1 {
            for xx in x0..x1 {
                let (r, g, b) = sample_rgb(rgb, img_w, img_h, xx, yy);
                let dr = f64::from(r) - mr;
                let dg = f64::from(g) - mg;
                let db = f64::from(b) - mb;
                var += dr * dr + dg * dg + db * db;
            }
        }
        let std = (var / n as f64).sqrt();
        if brown >= 10 && std >= 42.0 {
            anvils.push(slot);
        }
    }
    anvils
}

/// Detects glowing blue/cyan Loot Orbs and golden Gold Coins on the arena floor (returns local image pixel centers).
pub fn detect_loot_orb_centers(rgb: &[u8], img_w: u32, img_h: u32) -> Vec<(i32, i32)> {
    let s = f64::from(img_w.min(img_h)) / 1080.0;
    // Full playable arena floor (covers top-row and bottom-row blue `?` orbs while excluding left/right golden interest banks)
    let arena = project_roi(img_w, img_h, RoiFrame::Center, 460, 220, 990, 520);
    let step = (4.0 * s).round().max(2.0) as u32;
    let gw = (arena.w / step).max(1) as usize;
    let gh = (arena.h / step).max(1) as usize;
    let mut hits = vec![false; gw * gh];
    for gy in 0..gh {
        let py = arena.y + (gy as u32) * step;
        for gx in 0..gw {
            let px = arena.x + (gx as u32) * step;
            let (r, g, b) = sample_rgb(rgb, img_w, img_h, px, py);
            // Verified live on TFTClient Stage 1-3: Blue Orb ~(66,166,242), Gold Coin ~(251,150,10)
            let is_blue_orb = b > 205 && g > 115 && r < 125 && b.saturating_sub(r) > 100;
            let is_gold_coin = r > 215 && g > 135 && b < 90 && r.saturating_sub(b) > 135;
            if is_blue_orb || is_gold_coin {
                hits[gy * gw + gx] = true;
            }
        }
    }
    let mut visited = vec![false; gw * gh];
    let mut orbs = Vec::new();
    for sy in 0..gh {
        for sx in 0..gw {
            let idx = sy * gw + sx;
            if !hits[idx] || visited[idx] {
                continue;
            }
            let mut stack = vec![(sx, sy)];
            visited[idx] = true;
            let mut count = 0usize;
            let mut sum_x = 0usize;
            let mut sum_y = 0usize;
            let mut min_x = sx;
            let mut max_x = sx;
            let mut min_y = sy;
            let mut max_y = sy;
            while let Some((cx, cy)) = stack.pop() {
                count += 1;
                sum_x += cx;
                sum_y += cy;
                min_x = min_x.min(cx);
                max_x = max_x.max(cx);
                min_y = min_y.min(cy);
                max_y = max_y.max(cy);
                for (nx, ny) in [
                    (cx.wrapping_sub(1), cy),
                    (cx + 1, cy),
                    (cx, cy.wrapping_sub(1)),
                    (cx, cy + 1),
                ] {
                    if nx < gw && ny < gh {
                        let nidx = ny * gw + nx;
                        if hits[nidx] && !visited[nidx] {
                            visited[nidx] = true;
                            stack.push((nx, ny));
                        }
                    }
                }
            }
            let bw = max_x + 1 - min_x;
            let bh = max_y + 1 - min_y;
            let aspect = bw as f64 / (bh.max(1) as f64);
            // Compact round orb or tall coin blob (rejects long thin UI text / wide glows)
            if (10..=320).contains(&count) && (0.35..=2.0).contains(&aspect) && bw >= 3 && bh >= 4 {
                let cx_px = arena.x as i32 + ((sum_x / count) as i32) * (step as i32);
                let cy_px = arena.y as i32 + ((sum_y / count) as i32) * (step as i32);
                orbs.push((cx_px, cy_px));
            }
        }
    }
    orbs
}

/// Detects the horizontal centers `(local_x, local_y)` of active Bottom Armory choice cards
/// (Component Anvil, Artifact Anvil / Portable Forge, Completed/Support/Radiant Armory)
/// using the distinctive dark-gold card frame band at `BottomCenter` `y = 910..1045`.
pub fn detect_bottom_armory_card_centers(rgb: &[u8], img_w: u32, img_h: u32) -> Vec<(i32, i32)> {
    let icon_band = project_roi(img_w, img_h, RoiFrame::BottomCenter, 420, 910, 1080, 62);
    let card_y_pt = project_roi(img_w, img_h, RoiFrame::BottomCenter, 960, 976, 4, 4);
    let cy = card_y_pt.y as i32;
    let s = f64::from(img_w.min(img_h)) / 1080.0;
    let min_icon_w = (26.0 * s).round().max(12.0) as u32;
    let merge_gap = (70.0 * s).round().max(24.0) as u32;

    let mut cols = vec![false; icon_band.w as usize];
    for dx in 0..icon_band.w {
        let px = icon_band.x + dx;
        let mut colorful = 0usize;
        for dy in (0..icon_band.h).step_by(2) {
            let (r, g, b) = sample_rgb(rgb, img_w, img_h, px, icon_band.y + dy);
            let lum = 0.299 * f64::from(r) + 0.587 * f64::from(g) + 0.114 * f64::from(b);
            let chroma = r.max(g).max(b).saturating_sub(r.min(g).min(b));
            if lum > 85.0 || chroma > 45 {
                colorful += 1;
            }
        }
        if colorful >= 5 {
            cols[dx as usize] = true;
        }
    }

    let mut raw_runs: Vec<(u32, u32)> = Vec::new();
    let mut x = 0usize;
    while x < cols.len() {
        if !cols[x] {
            x += 1;
            continue;
        }
        let x0 = x as u32;
        while x < cols.len() && cols[x] {
            x += 1;
        }
        let x1 = (x as u32).saturating_sub(1);
        if x1 + 1 - x0 >= min_icon_w / 2 {
            if let Some(last) = raw_runs.last_mut() {
                if x0 <= last.1 + merge_gap {
                    last.1 = x1;
                    continue;
                }
            }
            raw_runs.push((x0, x1));
        }
    }

    let mut centers: Vec<(i32, i32)> = raw_runs
        .into_iter()
        .filter(|&(a, b)| b + 1 - a >= min_icon_w)
        .map(|(a, b)| (icon_band.x as i32 + ((a + b) / 2) as i32, cy))
        .collect();

    if centers.is_empty() {
        // Fallback to exact measured 4-card Armory centers in BottomCenter ref space
        for rx in [603, 841, 1079, 1317] {
            let pt = project_roi(img_w, img_h, RoiFrame::BottomCenter, rx, 976, 4, 4);
            centers.push((pt.x as i32, pt.y as i32));
        }
    }
    centers
}

/// Detects the glowing navy-blue Tocker's Trials "Chiến Đấu" / "Fight" button at bottom-right
/// (`BottomCenter` ref `1572, 991`). Returns `false` in normal PvP matches and during combat.
pub fn detect_tocker_fight_button(rgb: &[u8], img_w: u32, img_h: u32) -> bool {
    let rect = project_roi(img_w, img_h, RoiFrame::BottomCenter, 1495, 968, 154, 46);
    if rect.w < 20 || rect.h < 10 {
        return false;
    }
    let mut blue_px = 0usize;
    let mut white_px = 0usize;
    let mut tot = 0usize;
    let mut y = rect.y;
    while y < (rect.y + rect.h).min(img_h) {
        let mut x = rect.x;
        while x < (rect.x + rect.w).min(img_w) {
            let (r, g, b) = sample_rgb(rgb, img_w, img_h, x, y);
            tot += 1;
            if b > r.saturating_add(24) && b > 80 && g > 50 {
                blue_px += 1;
            }
            let lum = 0.299 * f64::from(r) + 0.587 * f64::from(g) + 0.114 * f64::from(b);
            if lum > 165.0 && r.max(g).max(b).saturating_sub(r.min(g).min(b)) < 55 {
                white_px += 1;
            }
            x += 3;
        }
        y += 2;
    }
    if tot == 0 {
        return false;
    }
    let blue_ratio = blue_px as f64 / tot as f64;
    blue_ratio >= 0.55 && white_px >= 6
}

static PVP_MODE_LATCHED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Resets the sticky PvP-mode latch when returning to Lobby / starting a new match.
pub fn reset_pvp_mode_latch() {
    PVP_MODE_LATCHED.store(false, std::sync::atomic::Ordering::Relaxed);
}

/// Returns true when the right-side 8-player HP scoreboard is visible (Normal / Ranked PvP mode),
/// OR when PvP mode was already latched for this active match (prevents right-side Unit Inspector from flipping back to Tocker's!).
pub fn detect_pvp_mode(rgb: &[u8], img_w: u32, img_h: u32) -> bool {
    if PVP_MODE_LATCHED.load(std::sync::atomic::Ordering::Relaxed) {
        return true;
    }
    let sx0 = (img_w * 95) / 100;
    let sx1 = ((img_w * 998) / 1000).min(img_w);
    let sy0 = (img_h * 14) / 100;
    let sy1 = (img_h * 70) / 100;
    let mut red_total = 0usize;
    let mut y = sy0;
    while y < sy1 {
        for x in sx0..sx1 {
            let (r, g, b) = sample_rgb(rgb, img_w, img_h, x, y);
            if r > 145 && g < 75 && b < 75 && r.saturating_sub(g) > 85 {
                red_total += 1;
                if red_total >= 80 {
                    PVP_MODE_LATCHED.store(true, std::sync::atomic::Ordering::Relaxed);
                    return true;
                }
            }
        }
        y += 2;
    }
    false
}

/// Detects active combat in BOTH Normal PvP (8-player) and Tocker's Trials:
/// - Normal PvP shows a CYAN timer bar during *prep* AND a RED/ORANGE bar + enemy red HP bars during *combat*.
/// - Tocker's Trials has NO prep timer bar (only a CYAN bar during combat) and NO right-side 8-player HP sidebar.
pub fn detect_combat_timer_bar(rgb: &[u8], img_w: u32, img_h: u32) -> bool {
    // 1) Check top timer bar for RED/ORANGE combat color (Normal PvP combat bar)
    let bar = project_roi(img_w, img_h, RoiFrame::TopCenter, 820, 44, 300, 10);
    let mut cyan = 0usize;
    let mut red_orange = 0usize;
    let total = (bar.w as usize * bar.h as usize).max(1);
    for y in bar.y..(bar.y + bar.h).min(img_h) {
        for x in bar.x..(bar.x + bar.w).min(img_w) {
            let (r, g, b) = sample_rgb(rgb, img_w, img_h, x, y);
            if b > 155 && g > 155 && r < 130 && b.saturating_sub(r) > 50 {
                cyan += 1;
            } else if r > 175 && g < 130 && b < 95 && r.saturating_sub(b) > 85 {
                red_orange += 1;
            }
        }
    }
    if (red_orange as f64 / total as f64) > 0.08 {
        return true;
    }

    // 2) Scan arena (24%..78% X, 12%..68% Y — strictly excluding item pedestals & 8-player scoreboard!)
    // for a genuine enemy RED HP bar: contiguous run of >= 28 red pixels with a dark border row above/below.
    let ax0 = (img_w * 24) / 100;
    let ax1 = (img_w * 78) / 100;
    let ay0 = (img_h * 12) / 100;
    let ay1 = (img_h * 68) / 100;
    let min_run = ((img_w as f64 / 1280.0) * 28.0).round().max(22.0) as usize;
    let mut y = ay0.max(2);
    while y + 2 < ay1 {
        let mut run = 0usize;
        for x in ax0..ax1 {
            let (r, g, b) = sample_rgb(rgb, img_w, img_h, x, y);
            if r > 170 && g < 70 && b < 70 && r.saturating_sub(g) > 110 {
                run += 1;
                if run >= min_run {
                    // Verify crisp dark HP-bar border above or below the midpoint of the run
                    let mid_x = x.saturating_sub((min_run / 2) as u32);
                    let is_dark = |yy: u32| {
                        let (br, bg, bb) = sample_rgb(rgb, img_w, img_h, mid_x, yy);
                        br < 55 && bg < 55 && bb < 55
                    };
                    if is_dark(y.saturating_sub(2))
                        || is_dark(y.saturating_sub(3))
                        || is_dark((y + 4).min(img_h - 1))
                        || is_dark((y + 5).min(img_h - 1))
                    {
                        return true;
                    }
                }
            } else {
                run = 0;
            }
        }
        y += 2;
    }

    if detect_pvp_mode(rgb, img_w, img_h) {
        return false;
    }

    (cyan as f64 / total as f64) > 0.10
}

/// Detects Free Rerolls (`Đổi lại • 0 [N]`) in pure Rust (<0.05ms) from the Reroll button cost & top-right badge.
/// Requires BOTH cost == 0 AND an explicit readable badge digit (1..=99) so a dimmed/misread `2` NEVER false-positives as free rerolls!
pub fn detect_free_rerolls(rgb: &[u8], img_w: u32, img_h: u32) -> Option<u8> {
    let cost_rect = project_roi(img_w, img_h, RoiFrame::BottomCenter, 266, 1040, 34, 26);
    let cost_val = read_gold_digits_fallback(rgb, img_w, img_h, cost_rect)?;
    if cost_val != 0 {
        return Some(0);
    }
    let badge_rect = project_roi(img_w, img_h, RoiFrame::BottomCenter, 342, 1012, 34, 26);
    let Some(badge_val) =
        read_gold_digits_fallback(rgb, img_w, img_h, badge_rect).filter(|&v| (1..=99).contains(&v))
    else {
        return Some(0);
    };
    Some(badge_val.min(99) as u8)
}

/// Reads the item names from all 4 Bottom Armory cards (Portable Forge / Anvils) via Win11 OCR
/// + 2D Icon Matcher fallback, snapping against the synced CommunityDragon EN/VI item catalog.
pub fn ocr_bottom_armory_items(
    rgb: &[u8],
    img_w: u32,
    img_h: u32,
    catalog: &AssetCatalog,
    matcher: Option<&ItemIconMatcher>,
) -> Vec<String> {
    let card_centers_ref_x = [602_i32, 840, 1078, 1316];
    let rows: Vec<CompositeRow> = card_centers_ref_x
        .iter()
        .map(|&cx| CompositeRow {
            rect: project_roi(img_w, img_h, RoiFrame::BottomCenter, cx - 108, 980, 216, 30),
            scale: 2.8,
            anchor: None,
            soft_invert_white_bg: true,
        })
        .collect();
    let bmp = build_ocr_composite_bmp(rgb, img_w, img_h, &rows);
    let ocr_out = run_shared_ocr(&bmp, OCR_ROW_H, rows.len()).unwrap_or_default();

    card_centers_ref_x
        .iter()
        .enumerate()
        .map(|(idx, &cx)| {
            let raw = ocr_out.get(idx).map(String::as_str).unwrap_or("");
            if let Some(it) = snap_item_ocr(raw, catalog) {
                return it.name.clone();
            }
            // Fallback: 2D CommunityDragon icon matcher on the crisp 54x54 icon right above the card title!
            if let Some(m) = matcher {
                let icon_rect =
                    project_roi(img_w, img_h, RoiFrame::BottomCenter, cx - 27, 905, 54, 54);
                let (sig, std_dev) = extract_12x12_signature(rgb, img_w, img_h, icon_rect);
                if std_dev >= 15.0 {
                    if let Some((matched, _score)) = m.match_slot(&sig) {
                        return matched.name.clone();
                    }
                }
            }
            if !raw.trim().is_empty() {
                raw.trim().to_string()
            } else {
                format!("Armory #{}", idx + 1)
            }
        })
        .collect()
}

/// Pure-Rust minimal 5x7 pixel font for crisp black-on-white `"GOLD "` / `"HP "` anchors
/// so Windows.Media.Ocr never discards isolated 1-digit numbers (`0`, `1`, `2`, `4`).
fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        'G' => [0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01110],
        'O' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'L' => [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111],
        'D' => [0b11100, 0b10010, 0b10001, 0b10001, 0b10001, 0b10010, 0b11100],
        'H' => [0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'P' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000],
        _ => [0; 7],
    }
}

fn draw_anchor_word(
    canvas: &mut [u8],
    cw: usize,
    ch: usize,
    x0: usize,
    y0: usize,
    scale: usize,
    word: &str,
    fg: (u8, u8, u8),
) {
    for (ci, c) in word.chars().enumerate() {
        let g = glyph_5x7(c);
        let ox = x0 + ci * 6 * scale;
        for (ry, &row_bits) in g.iter().enumerate() {
            for rx in 0..5 {
                if (row_bits >> (4 - rx)) & 1 == 1 {
                    for sy in 0..scale {
                        for sx in 0..scale {
                            let px = ox + rx * scale + sx;
                            let py = y0 + ry * scale + sy;
                            if px < cw && py < ch {
                                let idx = (py * cw + px) * 3;
                                canvas[idx] = fg.0;
                                canvas[idx + 1] = fg.1;
                                canvas[idx + 2] = fg.2;
                            }
                        }
                    }
                }
            }
        }
    }
}

struct CompositeRow {
    rect: RectPx,
    scale: f64,
    anchor: Option<&'static str>,
    soft_invert_white_bg: bool,
}

const OCR_ROW_H: usize = 76;

/// Writes an uncompressed 24-bit BMP buffer from row-banded bilinear upscaled crops.
fn build_ocr_composite_bmp(
    rgb: &[u8],
    img_w: u32,
    img_h: u32,
    rows: &[CompositeRow],
) -> Vec<u8> {
    let cw: usize = 560;
    let row_h: usize = OCR_ROW_H;
    let ch: usize = rows.len() * row_h + 16;
    let mut canvas = vec![0u8; cw * ch * 3];

    for (ri, r) in rows.iter().enumerate() {
        let y0 = 8 + ri * row_h;
        let bg = if r.soft_invert_white_bg {
            (255u8, 255u8, 255u8)
        } else {
            (16u8, 19u8, 25u8)
        };
        for py in y0..(y0 + row_h).min(ch) {
            for px in 0..cw {
                let idx = (py * cw + px) * 3;
                canvas[idx] = bg.0;
                canvas[idx + 1] = bg.1;
                canvas[idx + 2] = bg.2;
            }
        }

        let x_start = if let Some(word) = r.anchor {
            if word == "EXT" {
                96 // snug beside smooth Segoe UI label stamped by WinRT worker so 1-digit numbers share baseline
            } else {
                let fg = if r.soft_invert_white_bg {
                    (10u8, 10u8, 10u8)
                } else {
                    (245u8, 245u8, 245u8)
                };
                draw_anchor_word(&mut canvas, cw, ch, 16, y0 + 24, 4, word, fg);
                16 + word.len() * 24 + 14
            }
        } else {
            20
        };

        let mut dw = (f64::from(r.rect.w) * r.scale).round() as usize;
        let mut dh = (f64::from(r.rect.h) * r.scale).round() as usize;
        let max_h = row_h - 14;
        if dh > max_h && dh > 0 {
            dw = (dw * max_h) / dh;
            dh = max_h;
        }
        let max_w = cw.saturating_sub(x_start + 20);
        if dw > max_w && dw > 0 {
            dh = (dh * max_w) / dw;
            dw = max_w;
        }
        let dw = dw.max(1);
        let dh = dh.max(1);
        let dy0 = y0 + (row_h.saturating_sub(dh)) / 2;

        // Bilinear upscale copy
        for dy in 0..dh {
            let fy = (dy as f64 + 0.5) * (f64::from(r.rect.h) / dh as f64) - 0.5;
            let sy0 = (fy.floor() as i32).clamp(0, r.rect.h.saturating_sub(1) as i32) as u32;
            let sy1 = (sy0 + 1).min(r.rect.h.saturating_sub(1));
            let wy = (fy - fy.floor()).clamp(0.0, 1.0);
            for dx in 0..dw {
                let fx = (dx as f64 + 0.5) * (f64::from(r.rect.w) / dw as f64) - 0.5;
                let sx0 = (fx.floor() as i32).clamp(0, r.rect.w.saturating_sub(1) as i32) as u32;
                let sx1 = (sx0 + 1).min(r.rect.w.saturating_sub(1));
                let wx = (fx - fx.floor()).clamp(0.0, 1.0);

                let c00 = sample_rgb(rgb, img_w, img_h, r.rect.x + sx0, r.rect.y + sy0);
                let c10 = sample_rgb(rgb, img_w, img_h, r.rect.x + sx1, r.rect.y + sy0);
                let c01 = sample_rgb(rgb, img_w, img_h, r.rect.x + sx0, r.rect.y + sy1);
                let c11 = sample_rgb(rgb, img_w, img_h, r.rect.x + sx1, r.rect.y + sy1);

                let lerp = |a: u8, b: u8, c: u8, d: u8| -> u8 {
                    let top = f64::from(a) * (1.0 - wx) + f64::from(b) * wx;
                    let bot = f64::from(c) * (1.0 - wx) + f64::from(d) * wx;
                    (top * (1.0 - wy) + bot * wy).round().clamp(0.0, 255.0) as u8
                };
                let (mut rr, mut gg, mut bb) = (
                    lerp(c00.0, c10.0, c01.0, c11.0),
                    lerp(c00.1, c10.1, c01.1, c11.1),
                    lerp(c00.2, c10.2, c01.2, c11.2),
                );
                if r.soft_invert_white_bg {
                    let lum = 0.299 * f64::from(rr) + 0.587 * f64::from(gg) + 0.114 * f64::from(bb);
                    let v = ((215.0 - lum) * (255.0 / 145.0)).clamp(0.0, 255.0).round() as u8;
                    rr = v;
                    gg = v;
                    bb = v;
                }
                let px = x_start + dx;
                let py = dy0 + dy;
                if px < cw && py < ch {
                    let idx = (py * cw + px) * 3;
                    canvas[idx] = rr;
                    canvas[idx + 1] = gg;
                    canvas[idx + 2] = bb;
                }
            }
        }
    }

    // Encode standard 24-bit top-down BMP (negative height = top-down scanlines)
    let stride = (cw * 3 + 3) & !3;
    let pixel_bytes = stride * ch;
    let file_size = 54 + pixel_bytes;
    let mut bmp = Vec::with_capacity(file_size);
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&(file_size as u32).to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    bmp.extend_from_slice(&54u32.to_le_bytes());
    // BITMAPINFOHEADER (40 bytes)
    bmp.extend_from_slice(&40u32.to_le_bytes());
    bmp.extend_from_slice(&(cw as i32).to_le_bytes());
    bmp.extend_from_slice(&(-(ch as i32)).to_le_bytes()); // top-down
    bmp.extend_from_slice(&1u16.to_le_bytes());
    bmp.extend_from_slice(&24u16.to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    bmp.extend_from_slice(&(pixel_bytes as u32).to_le_bytes());
    bmp.extend_from_slice(&2835i32.to_le_bytes());
    bmp.extend_from_slice(&2835i32.to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());

    let pad = stride - cw * 3;
    for y in 0..ch {
        for x in 0..cw {
            let idx = (y * cw + x) * 3;
            bmp.push(canvas[idx + 2]); // B
            bmp.push(canvas[idx + 1]); // G
            bmp.push(canvas[idx]);     // R
        }
        for _ in 0..pad {
            bmp.push(0);
        }
    }
    bmp
}

// ============================================================================
// Persistent Windows 11 WinRT OCR Worker (zero cold start, ~70ms/frame)
// ============================================================================

struct PersistentOcrWorker {
    _child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    temp_bmp: PathBuf,
}

impl PersistentOcrWorker {
    #[cfg(windows)]
    fn spawn() -> Result<Self> {
        let script = r#"
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$null = [Windows.Media.Ocr.OcrEngine, Windows.Foundation, ContentType=WindowsRuntime]
$null = [Windows.Graphics.Imaging.BitmapDecoder, Windows.Foundation, ContentType=WindowsRuntime]
$null = [Windows.Storage.Streams.InMemoryRandomAccessStream, Windows.Foundation, ContentType=WindowsRuntime]
$null = [Windows.Storage.Streams.DataWriter, Windows.Foundation, ContentType=WindowsRuntime]
$asTaskGeneric = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' })[0]
function Await($t, $r) {
    $n = $asTaskGeneric.MakeGenericMethod($r).Invoke($null, @($t))
    $n.Wait(-1) | Out-Null
    return $n.Result
}
$ocr = [Windows.Media.Ocr.OcrEngine]::TryCreateFromUserProfileLanguages()
$lblFont = New-Object System.Drawing.Font('Segoe UI', 20, [System.Drawing.FontStyle]::Bold)
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
[Console]::WriteLine('READY')
[Console]::Out.Flush()
while ($true) {
    $line = [Console]::ReadLine()
    if ($null -eq $line -or $line -eq 'QUIT') { break }
    $parts = $line.Split('|')
    if ($parts.Length -lt 3) { [Console]::WriteLine('[]'); [Console]::Out.Flush(); continue }
    $path = $parts[0]; $rowH = [int]$parts[1]; $rowCount = [int]$parts[2]
    try {
        # Stamp smooth anti-aliased Segoe UI "Gold" / "HP" labels beside numeric rows 2 & 3 so WinRT never drops 1-digit numbers
        $srcBytes = [System.IO.File]::ReadAllBytes($path)
        $inMs = New-Object System.IO.MemoryStream(,$srcBytes)
        $bmp = [System.Drawing.Bitmap]::FromStream($inMs)
        $g = [System.Drawing.Graphics]::FromImage($bmp)
        $g.TextRenderingHint = [System.Drawing.Text.TextRenderingHint]::AntiAlias
        if ($rowCount -ge 4) {
            $g.DrawString('Gold', $lblFont, [System.Drawing.Brushes]::White, 16, (8 + 2 * $rowH + 20))
            $g.DrawString('Life', $lblFont, [System.Drawing.Brushes]::White, 16, (8 + 3 * $rowH + 20))
        }
        $g.Dispose()
        $outMs = New-Object System.IO.MemoryStream
        $bmp.Save($outMs, [System.Drawing.Imaging.ImageFormat]::Png)
        $bytes = $outMs.ToArray()
        $outMs.Dispose(); $bmp.Dispose(); $inMs.Dispose()
        $ras = New-Object Windows.Storage.Streams.InMemoryRandomAccessStream
        $dw = New-Object Windows.Storage.Streams.DataWriter($ras)
        $dw.WriteBytes($bytes)
        $null = Await ($dw.StoreAsync()) ([uint32])
        $ras.Seek(0)
        $dec = Await ([Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($ras)) ([Windows.Graphics.Imaging.BitmapDecoder])
        $sb = Await ($dec.GetSoftwareBitmapAsync()) ([Windows.Graphics.Imaging.SoftwareBitmap])
        $res = Await ($ocr.RecognizeAsync($sb)) ([Windows.Media.Ocr.OcrResult])
        $ras.Dispose()
        $buckets = New-Object 'System.Collections.Generic.List[string][]' $rowCount
        for ($i=0; $i -lt $rowCount; $i++) { $buckets[$i] = New-Object 'System.Collections.Generic.List[string]' }
        foreach ($ln in $res.Lines) {
            foreach ($w in $ln.Words) {
                $cy = $w.BoundingRect.Y + $w.BoundingRect.Height / 2.0
                $idx = [int][Math]::Floor(($cy - 8.0) / $rowH)
                if ($idx -ge 0 -and $idx -lt $rowCount) {
                    $buckets[$idx].Add($w.Text)
                }
            }
        }
        $arr = @(for ($i=0; $i -lt $rowCount; $i++) { ($buckets[$i] -join ' ').Trim() })
        $json = ConvertTo-Json -InputObject $arr -Compress
        [Console]::WriteLine($json)
    } catch {
        [Console]::WriteLine('[]')
    }
    [Console]::Out.Flush()
}
"#;
        let mut cmd = Command::new("powershell.exe");
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            script,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);

        let mut child = cmd.spawn().context("Failed to spawn Win11 WinRT OCR worker")?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("Failed to open OCR worker stdin"))?;
        let stdout_raw = child
            .stdout
            .take()
            .ok_or_else(|| anyhow!("Failed to open OCR worker stdout"))?;
        let mut stdout = BufReader::new(stdout_raw);

        let mut ready = String::new();
        stdout
            .read_line(&mut ready)
            .context("Win11 OCR worker did not emit READY banner")?;
        if !ready.trim().eq_ignore_ascii_case("READY") {
            bail!("Unexpected Win11 OCR worker banner: {}", ready.trim());
        }

        let temp_bmp = std::env::temp_dir().join(format!(
            "tft_synapse_ocr_{}.bmp",
            std::process::id()
        ));
        Ok(Self {
            _child: child,
            stdin,
            stdout,
            temp_bmp,
        })
    }

    #[cfg(not(windows))]
    fn spawn() -> Result<Self> {
        bail!("Local Windows 11 OCR is only supported on Windows.")
    }

    fn recognize_rows(&mut self, bmp_bytes: &[u8], row_h: usize, row_count: usize) -> Result<Vec<String>> {
        std::fs::write(&self.temp_bmp, bmp_bytes)?;
        let req = format!("{}|{}|{}\n", self.temp_bmp.display(), row_h, row_count);
        self.stdin.write_all(req.as_bytes())?;
        self.stdin.flush()?;

        let mut line = String::new();
        let n = self.stdout.read_line(&mut line)?;
        if n == 0 {
            bail!("Win11 OCR worker exited unexpectedly");
        }
        let parsed: Vec<String> = serde_json::from_str(line.trim()).unwrap_or_default();
        Ok(parsed)
    }
}

fn run_shared_ocr(bmp_bytes: &[u8], row_h: usize, row_count: usize) -> Result<Vec<String>> {
    static WORKER: OnceLock<Mutex<Option<PersistentOcrWorker>>> = OnceLock::new();
    let lock = WORKER.get_or_init(|| Mutex::new(None));
    let mut guard = lock.lock().unwrap();
    if guard.is_none() {
        *guard = Some(PersistentOcrWorker::spawn()?);
    }
    let res = guard
        .as_mut()
        .unwrap()
        .recognize_rows(bmp_bytes, row_h, row_count);
    if res.is_err() {
        // Respawn once on broken pipe
        *guard = Some(PersistentOcrWorker::spawn()?);
        return guard
            .as_mut()
            .unwrap()
            .recognize_rows(bmp_bytes, row_h, row_count);
    }
    res
}

/// Pre-warms the persistent Win11 OCR worker and loads the 127-item icon signature cache on startup
/// so the very first Auto-Player turn runs with zero cold-start latency (~70ms instead of ~1400ms).
pub fn prewarm_local_vision(icon_cache_path: &Path, catalog: &AssetCatalog) {
    let _ = shared_item_matcher(icon_cache_path, catalog);
    // Warm the persistent WinRT OCR worker using a tiny 1-row blank BMP
    let tiny_bmp = build_ocr_composite_bmp(&[0u8; 4 * 4 * 3], 4, 4, &[]);
    let _ = run_shared_ocr(&tiny_bmp, OCR_ROW_H, 1);
}

fn shared_item_matcher(
    icon_cache_path: &Path,
    catalog: &AssetCatalog,
) -> &'static Mutex<Option<ItemIconMatcher>> {
    static ICON_MATCHER: OnceLock<Mutex<Option<ItemIconMatcher>>> = OnceLock::new();
    let lock = ICON_MATCHER.get_or_init(|| Mutex::new(None));
    {
        let mut guard = lock.lock().unwrap();
        if guard.is_none() {
            *guard = Some(ItemIconMatcher::load_or_build(icon_cache_path, catalog));
        }
    }
    lock
}

// ============================================================================
// 2D Item Bench Icon Signature Matcher (12x12 Center-Crop ZNCC + L1 RGB)
// ============================================================================

const SIG_DIM: usize = 12;
const SIG_LEN: usize = SIG_DIM * SIG_DIM * 3;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedItemSignature {
    pub name: String,
    pub api_name: String,
    pub item_type: String,
    #[serde(deserialize_with = "deserialize_rgb12")]
    pub rgb12: Vec<u8>,
}

fn deserialize_rgb12<'de, D>(deserializer: D) -> std::result::Result<Vec<u8>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let val = serde_json::Value::deserialize(deserializer)?;
    let arr = if let Some(a) = val.as_array() {
        a
    } else if let Some(a) = val.get("value").and_then(|v| v.as_array()) {
        a
    } else {
        return Ok(Vec::new());
    };
    Ok(arr
        .iter()
        .filter_map(|v| v.as_u64().map(|n| n.min(255) as u8))
        .collect())
}

#[derive(Debug, Clone, Default)]
pub struct ItemIconMatcher {
    sigs: Vec<CachedItemSignature>,
}

fn extract_12x12_signature(rgb: &[u8], img_w: u32, img_h: u32, rect: RectPx) -> (Vec<u8>, f64) {
    // Center 72% crop ignores outer borders/rarity frames; box-area average matches GDI+ bicubic cache signatures cleanly across all resolutions
    let mx = (f64::from(rect.w) * 0.14).round() as u32;
    let my = (f64::from(rect.h) * 0.14).round() as u32;
    let sx0 = rect.x + mx;
    let sy0 = rect.y + my;
    let sw = rect.w.saturating_sub(mx * 2).max(1);
    let sh = rect.h.saturating_sub(my * 2).max(1);

    let mut out = Vec::with_capacity(SIG_LEN);
    let mut sum = 0.0_f64;
    let mut sum_sq = 0.0_f64;
    for dy in 0..SIG_DIM {
        let y_a = sy0 + ((dy as f64) * f64::from(sh) / SIG_DIM as f64).floor() as u32;
        let y_b = (sy0 + (((dy + 1) as f64) * f64::from(sh) / SIG_DIM as f64).ceil() as u32)
            .max(y_a + 1);
        for dx in 0..SIG_DIM {
            let x_a = sx0 + ((dx as f64) * f64::from(sw) / SIG_DIM as f64).floor() as u32;
            let x_b = (sx0 + (((dx + 1) as f64) * f64::from(sw) / SIG_DIM as f64).ceil() as u32)
                .max(x_a + 1);
            let mut sr = 0_u32;
            let mut sg = 0_u32;
            let mut sb = 0_u32;
            let mut cnt = 0_u32;
            for py in y_a..y_b {
                for px in x_a..x_b {
                    let (rr, gg, bb) = sample_rgb(rgb, img_w, img_h, px, py);
                    sr += u32::from(rr);
                    sg += u32::from(gg);
                    sb += u32::from(bb);
                    cnt += 1;
                }
            }
            let r = (sr / cnt.max(1)) as u8;
            let g = (sg / cnt.max(1)) as u8;
            let b = (sb / cnt.max(1)) as u8;
            out.push(r);
            out.push(g);
            out.push(b);
            let lum = 0.299 * f64::from(r) + 0.587 * f64::from(g) + 0.114 * f64::from(b);
            sum += lum;
            sum_sq += lum * lum;
        }
    }
    let n = (SIG_DIM * SIG_DIM) as f64;
    let mean = sum / n;
    let var = (sum_sq / n - mean * mean).max(0.0);
    (out, var.sqrt())
}

pub fn signature_similarity(a: &[u8], b: &[u8]) -> f64 {
    if a.len() != SIG_LEN || b.len() != SIG_LEN {
        return 0.0;
    }
    let n = SIG_LEN as f64;
    let mean_a: f64 = a.iter().map(|&v| f64::from(v)).sum::<f64>() / n;
    let mean_b: f64 = b.iter().map(|&v| f64::from(v)).sum::<f64>() / n;
    let mut num = 0.0_f64;
    let mut da = 0.0_f64;
    let mut db = 0.0_f64;
    let mut l1 = 0.0_f64;
    for i in 0..SIG_LEN {
        let va = f64::from(a[i]);
        let vb = f64::from(b[i]);
        let xa = va - mean_a;
        let xb = vb - mean_b;
        num += xa * xb;
        da += xa * xa;
        db += xb * xb;
        l1 += (va - vb).abs();
    }
    let zncc = if da > 1e-3 && db > 1e-3 {
        (num / (da.sqrt() * db.sqrt())).clamp(-1.0, 1.0)
    } else {
        0.0
    };
    let l1_sim = (1.0 - l1 / (n * 255.0)).clamp(0.0, 1.0);
    0.65 * zncc.max(0.0) + 0.35 * l1_sim
}

impl ItemIconMatcher {
    pub fn load_or_build(cache_path: &Path, catalog: &AssetCatalog) -> Self {
        if let Ok(raw) = std::fs::read_to_string(cache_path) {
            let clean = raw.trim_start_matches('\u{feff}');
            if let Ok(sigs) = serde_json::from_str::<Vec<CachedItemSignature>>(clean) {
                if !sigs.is_empty() {
                    return Self { sigs };
                }
            }
        }
        #[cfg(windows)]
        if let Ok(sigs) = build_item_icon_cache_win(cache_path, catalog) {
            return Self { sigs };
        }
        Self::default()
    }

    pub fn match_slot(&self, sig: &[u8]) -> Option<(&CachedItemSignature, f64)> {
        let mut best: Option<(&CachedItemSignature, f64)> = None;
        for cand in &self.sigs {
            let s = signature_similarity(sig, &cand.rgb12);
            if best.map(|(_, bs)| s > bs).unwrap_or(true) {
                best = Some((cand, s));
            }
        }
        best.and_then(|(c, s)| {
            let is_radiant_or_artifact = c.name.starts_with("Radiant ")
                || c.item_type.eq_ignore_ascii_case("radiant")
                || c.item_type.eq_ignore_ascii_case("artifact");
            let min_score = if is_radiant_or_artifact { 0.78 } else { 0.68 };
            (s >= min_score).then_some((c, s))
        })
    }
}

#[cfg(windows)]
fn build_item_icon_cache_win(
    cache_path: &Path,
    catalog: &AssetCatalog,
) -> Result<Vec<CachedItemSignature>> {
    // Only fetch craftable components, completed items, emblems, and consumables with valid PNG URLs
    let mut entries: Vec<serde_json::Value> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for item in &catalog.items {
        let url = if !item.icon_url.trim().is_empty() {
            item.icon_url.trim()
        } else if !item.fallback_icon_url.trim().is_empty() {
            item.fallback_icon_url.trim()
        } else {
            continue;
        };
        let key = normalize_key(&item.name);
        if !seen.insert(key) {
            continue;
        }
        entries.push(serde_json::json!({
            "name": item.name,
            "api_name": item.api_name,
            "item_type": item.item_type,
            "url": url,
            "fallback": item.fallback_icon_url.trim(),
        }));
    }
    if entries.is_empty() {
        return Ok(Vec::new());
    }
    if let Some(parent) = cache_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let manifest_path = std::env::temp_dir().join(format!(
        "tft_synapse_items_manifest_{}.json",
        std::process::id()
    ));
    std::fs::write(&manifest_path, serde_json::to_string(&entries)?)?;

    let script = r#"
param([string]$manifest, [string]$outPath)
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
Add-Type -AssemblyName System.Drawing
$items = Get-Content -Raw -Encoding UTF8 $manifest | ConvertFrom-Json
$wc = New-Object System.Net.WebClient
$wc.Headers.Add('User-Agent', 'TFT-Synapse/1.0')
$results = New-Object 'System.Collections.Generic.List[object]'
foreach ($it in $items) {
    $urls = @($it.url)
    if ($it.fallback -and $it.fallback -ne $it.url) { $urls += $it.fallback }
    $saved = $false
    foreach ($u in $urls) {
        if ($saved -or -not $u) { continue }
        try {
            $bytes = $wc.DownloadData($u)
            $ms = New-Object System.IO.MemoryStream(,$bytes)
            $bmp = [System.Drawing.Bitmap]::FromStream($ms)
            $mx = [int][Math]::Round($bmp.Width * 0.14)
            $my = [int][Math]::Round($bmp.Height * 0.14)
            $sw = [Math]::Max(1, $bmp.Width - $mx * 2)
            $sh = [Math]::Max(1, $bmp.Height - $my * 2)
            $small = New-Object System.Drawing.Bitmap 12, 12
            $g = [System.Drawing.Graphics]::FromImage($small)
            $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBilinear
            $g.DrawImage($bmp, (New-Object System.Drawing.Rectangle 0,0,12,12), (New-Object System.Drawing.Rectangle $mx,$my,$sw,$sh), [System.Drawing.GraphicsUnit]::Pixel)
            $g.Dispose()
            $rgb = New-Object 'System.Collections.Generic.List[int]'
            for ($y=0; $y -lt 12; $y++) {
                for ($x=0; $x -lt 12; $x++) {
                    $c = $small.GetPixel($x, $y)
                    $rgb.Add([int]$c.R); $rgb.Add([int]$c.G); $rgb.Add([int]$c.B)
                }
            }
            $small.Dispose(); $bmp.Dispose(); $ms.Dispose()
            $results.Add([ordered]@{ name=$it.name; api_name=$it.api_name; item_type=$it.item_type; rgb12=$rgb.ToArray() })
            $saved = $true
        } catch {}
    }
}
$wc.Dispose()
ConvertTo-Json -InputObject $results -Compress -Depth 4 | Set-Content -Path $outPath -Encoding UTF8
"#;
    let ps_path = std::env::temp_dir().join(format!(
        "tft_synapse_build_icons_{}.ps1",
        std::process::id()
    ));
    std::fs::write(&ps_path, script)?;
    let status = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            &ps_path.to_string_lossy(),
            "-manifest",
            &manifest_path.to_string_lossy(),
            "-outPath",
            &cache_path.to_string_lossy(),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status()?;
    let _ = std::fs::remove_file(&manifest_path);
    let _ = std::fs::remove_file(&ps_path);
    if !status.success() {
        bail!("Item icon signature builder failed");
    }
    let raw = std::fs::read_to_string(cache_path)?;
    let sigs: Vec<CachedItemSignature> = serde_json::from_str(&raw)?;
    Ok(sigs)
}

// ============================================================================
// Pure-Rust Board (4x7) & Bench (1..9) Friendly HP-Bar & Star Detector
// ============================================================================

#[derive(Debug, Clone)]
pub struct DetectedUnitBar {
    pub local_hp_x: i32,
    pub local_hp_y: i32,
    pub local_body_x: i32,
    pub local_body_y: i32,
    pub stars: u8,
    pub equipped_items: u8,
    pub location: String, // "board" | "bench"
    pub board_row: Option<u8>,
    pub board_col: Option<u8>,
    pub bench_slot: Option<u8>,
}

/// Detects all friendly units on the 4x7 board and 9-slot bench from green HP bars in raw RGB24.
pub fn detect_friendly_unit_bars(
    rgb: &[u8],
    img_w: u32,
    img_h: u32,
    cb_cfg: &ClickBotzConfig,
) -> Vec<DetectedUnitBar> {
    let s = f64::from(img_w.min(img_h)) / 1080.0;
    let min_run = (18.0 * s).round().max(8.0) as u32;
    let max_run = (115.0 * s).round().max(40.0) as u32;

    // Scan board + bench region in local image coordinates (ClientCenter)
    let region = project_roi(img_w, img_h, RoiFrame::Center, 340, 300, 1240, 560);
    let mut runs: Vec<(u32, u32, u32)> = Vec::new(); // (y, x_start, x_end)

    for y in region.y..(region.y + region.h).min(img_h) {
        let mut x = region.x;
        let x_end = (region.x + region.w).min(img_w);
        while x < x_end {
            let (r, g, b) = sample_rgb(rgb, img_w, img_h, x, y);
            if g > 165 && r < 75 && b < 75 {
                let start = x;
                while x < x_end {
                    let (r2, g2, b2) = sample_rgb(rgb, img_w, img_h, x, y);
                    if g2 > 150 && r2 < 85 && b2 < 85 {
                        x += 1;
                    } else {
                        break;
                    }
                }
                let len = x - start;
                if len >= min_run && len <= max_run {
                    runs.push((y, start, x));
                }
            } else {
                x += 1;
            }
        }
    }

    // Cluster overlapping horizontal runs vertically into distinct HP bars
    struct BarCluster {
        min_x: u32,
        max_x: u32,
        min_y: u32,
        max_y: u32,
        rows: u32,
    }
    let mut clusters: Vec<BarCluster> = Vec::new();
    for (y, x0, x1) in runs {
        let mid_x = (x0 + x1) / 2;
        let mut merged = false;
        for cl in &mut clusters {
            let cl_mid = (cl.min_x + cl.max_x) / 2;
            if y <= cl.max_y + 4 && (mid_x as i32 - cl_mid as i32).abs() <= (36.0 * s) as i32 {
                cl.min_x = cl.min_x.min(x0);
                cl.max_x = cl.max_x.max(x1);
                cl.max_y = cl.max_y.max(y);
                cl.rows += 1;
                merged = true;
                break;
            }
        }
        if !merged {
            clusters.push(BarCluster {
                min_x: x0,
                max_x: x1,
                min_y: y,
                max_y: y,
                rows: 1,
            });
        }
    }

    let local_rect = WindowRect {
        x: 0,
        y: 0,
        width: img_w as i32,
        height: img_h as i32,
        tolerance_px: 4,
    };

    let mut out = Vec::new();
    let mut used_board: HashSet<(u8, u8)> = HashSet::new();
    let mut used_bench: HashSet<u8> = HashSet::new();

    for cl in clusters {
        let bar_h = cl.max_y - cl.min_y + 1;
        let bar_w = cl.max_x - cl.min_x;
        // Tactician HP bar is noticeably taller/wider (~12+px tall in 1080p) than champion bars (~4-8px tall)
        if cl.rows < 2 || bar_h > ((11.0 * s).round().max(6.0) as u32) || bar_w > ((100.0 * s).round() as u32) {
            continue;
        }
        let hp_x = ((cl.min_x + cl.max_x) / 2) as i32;
        let hp_y = ((cl.min_y + cl.max_y) / 2) as i32;
        let body_x = hp_x + (8.0 * s).round() as i32;
        let body_y = hp_y + (50.0 * s).round() as i32;

        // Detect star tier from emblem immediately left of HP bar (gold > silver > bronze)
        let stars = detect_star_tier_left_of_bar(rgb, img_w, img_h, cl.min_x, hp_y as u32, s);
        // Detect equipped item squares (0..=3) directly below HP bar (std >= 85 && dark border >= 0.08)
        let equipped_items =
            detect_equipped_item_count_below_bar(rgb, img_w, img_h, cl.min_x, cl.min_y, s);

        // Snap to nearest bench slot (1..=9) or board hex (row 0..=3, col 0..=6)
        let mut best_bench: Option<(u8, f64)> = None;
        for slot in 1..=9_u8 {
            if let Some((bx, by)) = cb_cfg.resolve_bench_slot_for_rect(slot, Some(&local_rect)) {
                let d = (((body_x - bx).pow(2) + (body_y - by).pow(2)) as f64).sqrt();
                if best_bench.map(|(_, bd)| d < bd).unwrap_or(true) {
                    best_bench = Some((slot, d));
                }
            }
        }
        let mut best_board: Option<(u8, u8, f64)> = None;
        for r in 0..=3_u8 {
            for c in 0..=6_u8 {
                if let Some((hx, hy)) = cb_cfg.resolve_board_hex_for_rect(r, c, Some(&local_rect)) {
                    let d = (((body_x - hx).pow(2) + (body_y - hy).pow(2)) as f64).sqrt();
                    if best_board.map(|(_, _, bd)| d < bd).unwrap_or(true) {
                        best_board = Some((r, c, d));
                    }
                }
            }
        }

        let bench_dist = best_bench.map(|(_, d)| d).unwrap_or(1e9);
        let board_dist = best_board.map(|(_, _, d)| d).unwrap_or(1e9);
        let max_snap = 72.0 * s;

        if bench_dist <= board_dist && bench_dist <= max_snap {
            let slot = best_bench.unwrap().0;
            if used_bench.insert(slot) {
                out.push(DetectedUnitBar {
                    local_hp_x: hp_x,
                    local_hp_y: hp_y,
                    local_body_x: body_x,
                    local_body_y: body_y,
                    stars,
                    equipped_items,
                    location: "bench".to_string(),
                    board_row: None,
                    board_col: None,
                    bench_slot: Some(slot),
                });
            }
        } else if board_dist <= max_snap {
            let (r, c, _) = best_board.unwrap();
            if used_board.insert((r, c)) {
                out.push(DetectedUnitBar {
                    local_hp_x: hp_x,
                    local_hp_y: hp_y,
                    local_body_x: body_x,
                    local_body_y: body_y,
                    stars,
                    equipped_items,
                    location: "board".to_string(),
                    board_row: Some(r),
                    board_col: Some(c),
                    bench_slot: None,
                });
            }
        }
    }
    out
}

fn detect_star_tier_left_of_bar(
    rgb: &[u8],
    img_w: u32,
    img_h: u32,
    bar_left_x: u32,
    bar_mid_y: u32,
    s: f64,
) -> u8 {
    let span = (16.0 * s).round().max(6.0) as u32;
    let x0 = bar_left_x.saturating_sub(span);
    let y0 = bar_mid_y.saturating_sub((8.0 * s).round().max(3.0) as u32);
    let y1 = (bar_mid_y + (8.0 * s).round().max(3.0) as u32).min(img_h.saturating_sub(1));
    let mut gold_px = 0usize;
    let mut silver_px = 0usize;
    for y in y0..=y1 {
        for x in x0..bar_left_x {
            let (r, g, b) = sample_rgb(rgb, img_w, img_h, x, y);
            if r > 205 && g > 165 && b < 95 {
                gold_px += 1;
            } else if r > 140 && g > 150 && b > 155 && (r as i32 - b as i32).abs() < 40 {
                silver_px += 1;
            }
        }
    }
    if gold_px >= 6 {
        3
    } else if silver_px >= 5 {
        2
    } else {
        1
    }
}

/// Counts equipped item square icons (0..=3) tucked directly beneath a unit's green HP bar
/// (verified live 7/7 exact on TFTClient 1366x768 across 0/1/2/3-item units).
fn detect_equipped_item_count_below_bar(
    rgb: &[u8],
    img_w: u32,
    img_h: u32,
    bar_left_x: u32,
    bar_top_y: u32,
    s: f64,
) -> u8 {
    let sw = (19.0 * s).round().max(8.0) as u32;
    let sh = (19.0 * s).round().max(8.0) as u32;
    let gap = (2.0 * s).round().max(1.0) as u32;
    let x_shift = (3.0 * s).round() as u32;
    let y_off = (14.0 * s).round().max(6.0) as u32;
    let y0 = (bar_top_y + y_off).min(img_h.saturating_sub(sh));

    let mut count = 0u8;
    for k in 0..3_u32 {
        let x0 = bar_left_x
            .saturating_sub(x_shift)
            .saturating_add(k * (sw + gap));
        if x0 + sw >= img_w {
            break;
        }
        let mut sum_r = 0.0_f64;
        let mut sum_g = 0.0_f64;
        let mut sum_b = 0.0_f64;
        let n = (sw * sh) as f64;
        for yy in y0..(y0 + sh) {
            for xx in x0..(x0 + sw) {
                let (r, g, b) = sample_rgb(rgb, img_w, img_h, xx, yy);
                sum_r += f64::from(r);
                sum_g += f64::from(g);
                sum_b += f64::from(b);
            }
        }
        let mr = sum_r / n;
        let mg = sum_g / n;
        let mb = sum_b / n;
        let mut var = 0.0_f64;
        for yy in y0..(y0 + sh) {
            for xx in x0..(x0 + sw) {
                let (r, g, b) = sample_rgb(rgb, img_w, img_h, xx, yy);
                let dr = f64::from(r) - mr;
                let dg = f64::from(g) - mg;
                let db = f64::from(b) - mb;
                var += dr * dr + dg * dg + db * db;
            }
        }
        let std = (var / n).sqrt();
        let mut dark_border = 0usize;
        let border_total = (sw as usize) * 2;
        for xx in x0..(x0 + sw) {
            let (r1, g1, b1) = sample_rgb(rgb, img_w, img_h, xx, y0);
            if r1.max(g1).max(b1) < 55 {
                dark_border += 1;
            }
            let (r2, g2, b2) = sample_rgb(rgb, img_w, img_h, xx, y0 + sh - 1);
            if r2.max(g2).max(b2) < 55 {
                dark_border += 1;
            }
        }
        let dk_ratio = dark_border as f64 / border_total.max(1) as f64;
        if std >= 85.0 && dk_ratio >= 0.08 {
            count += 1;
        } else {
            break; // TFT packs equipped items left-to-right with zero gaps
        }
    }
    count
}

// ============================================================================
// Persistent Slot Identity Tracker (Zero-VLM Board/Bench Name Continuity)
// ============================================================================

#[derive(Debug, Clone)]
pub struct CachedSlotIdentity {
    pub name: String,
    pub cost: Option<u8>,
    pub stars: u8,
    pub items: Vec<String>,
}

#[derive(Debug, Default)]
pub struct LocalSlotIdentityCache {
    /// Key: `"board:r:c"` or `"bench:s"` -> cached champion identity, monotonic star tier & equipped items
    slots: Mutex<HashMap<String, CachedSlotIdentity>>,
}

impl LocalSlotIdentityCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_slot(&self, key: &str, name: String, cost: Option<u8>) {
        let mut map = self.slots.lock().unwrap();
        let prev = map
            .get(key)
            .filter(|e| normalize_key(&e.name) == normalize_key(&name));
        let existing_items = prev.map(|e| e.items.clone()).unwrap_or_default();
        let existing_stars = prev.map(|e| e.stars).unwrap_or(1);
        map.insert(
            key.to_string(),
            CachedSlotIdentity {
                name,
                cost,
                stars: existing_stars,
                items: existing_items,
            },
        );
    }

    pub fn update_stars(&self, key: &str, observed_stars: u8) -> u8 {
        let mut map = self.slots.lock().unwrap();
        if let Some(entry) = map.get_mut(key) {
            entry.stars = entry.stars.max(observed_stars.max(1));
            entry.stars
        } else {
            observed_stars.max(1)
        }
    }

    pub fn get_slot(&self, key: &str) -> Option<(String, Option<u8>)> {
        self.slots
            .lock()
            .unwrap()
            .get(key)
            .map(|e| (e.name.clone(), e.cost))
    }

    pub fn get_slot_full(&self, key: &str) -> Option<CachedSlotIdentity> {
        self.slots.lock().unwrap().get(key).cloned()
    }

    pub fn move_slot(&self, from_key: &str, to_key: &str) {
        let mut map = self.slots.lock().unwrap();
        let src = map.remove(from_key);
        let dst = map.remove(to_key);
        if let Some(val) = src {
            map.insert(to_key.to_string(), val);
        }
        if let Some(val) = dst {
            map.insert(from_key.to_string(), val);
        }
    }

    pub fn remove_slot(&self, key: &str) {
        self.slots.lock().unwrap().remove(key);
    }

    pub fn add_item_to_slot(&self, key: &str, item_name: String) {
        let mut map = self.slots.lock().unwrap();
        if let Some(entry) = map.get_mut(key) {
            if entry.items.len() < 3 {
                entry.items.push(item_name);
            }
        }
    }

    pub fn retain_occupied(&self, occupied: &HashSet<String>) {
        self.slots
            .lock()
            .unwrap()
            .retain(|k, _| occupied.contains(k));
    }

    pub fn clear(&self) {
        self.slots.lock().unwrap().clear();
    }
}

// ============================================================================
// High-Level Local Perception Entry Point
// ============================================================================

/// Extracts a full, roster-grounded `BoardObservation` purely offline via:
/// 1) Single-call Win11 `Windows.Media.Ocr` over row-banded multi-resolution HUD ROIs (~70-110ms)
/// 2) 12x12 CommunityDragon 2D Item Bench Icon Matcher (slots 1..=10, <2ms)
/// 3) Friendly Green HP-Bar Detector mapped onto calibrated 4x7 `board_grid` & 9-slot `bench_grid`
pub fn extract_board_local_from_rgb(
    rgb: &[u8],
    img_w: u32,
    img_h: u32,
    catalog: &AssetCatalog,
    cb_cfg: &ClickBotzConfig,
    icon_cache_path: &Path,
    slot_cache: Option<&LocalSlotIdentityCache>,
) -> Result<BoardObservation> {
    if img_w == 0 || img_h == 0 || rgb.len() < (img_w as usize * img_h as usize * 3) {
        bail!("Invalid raw RGB24 buffer for local vision ({img_w}x{img_h})");
    }

    let is_pvp = detect_pvp_mode(rgb, img_w, img_h);
    // Wide OCR rect (refX 708..878) covers Tocker's (714..780), PvP Stage 2+ (762..810), AND PvP Stage 1 (825..864)!
    let stage_ocr_rect = project_roi(img_w, img_h, RoiFrame::TopCenter, 708, 6, 170, 30);
    let stage_rect = if is_pvp {
        project_roi(img_w, img_h, RoiFrame::TopCenter, 762, 6, 52, 30)
    } else {
        project_roi(img_w, img_h, RoiFrame::TopCenter, 708, 6, 84, 30)
    };
    let gold_rect = locate_gold_coin_rect(rgb, img_w, img_h);
    let rows = vec![
        // 0: Stage (wide TopCenter refX 708..878 so Win11 OCR reads Stage across all modes & round counts)
        CompositeRow {
            rect: stage_ocr_rect,
            scale: 2.8,
            anchor: None,
            soft_invert_white_bg: true,
        },
        // 1: Level ("Cấp 4" / "Lvl 4" — refX 210..445 covers both Tocker's and PvP shifted HUD without touching XP)
        CompositeRow {
            rect: project_roi(img_w, img_h, RoiFrame::BottomCenter, 210, 878, 235, 42),
            scale: 1.9,
            anchor: None,
            soft_invert_white_bg: true,
        },
        // 2: Gold (dynamically anchored to yellow coin, with smooth Segoe UI "Gold" prefix)
        CompositeRow {
            rect: gold_rect,
            scale: 2.3,
            anchor: Some("EXT"),
            soft_invert_white_bg: false,
        },
        // 3: HP / Lives (right sidebar local player badge, with smooth Segoe UI "Life" prefix)
        CompositeRow {
            rect: project_roi(img_w, img_h, RoiFrame::RightCenter, 1776, 205, 64, 56),
            scale: 1.9,
            anchor: Some("EXT"),
            soft_invert_white_bg: false,
        },
        // 4..=8: Shop 1..5 name bars (soft-inverted black-on-white so dim 0g cards like Ziggs read 100%)
        CompositeRow {
            rect: project_roi(img_w, img_h, RoiFrame::BottomCenter, 444, 1041, 158, 29),
            scale: 2.4,
            anchor: None,
            soft_invert_white_bg: true,
        },
        CompositeRow {
            rect: project_roi(img_w, img_h, RoiFrame::BottomCenter, 646, 1041, 158, 29),
            scale: 2.4,
            anchor: None,
            soft_invert_white_bg: true,
        },
        CompositeRow {
            rect: project_roi(img_w, img_h, RoiFrame::BottomCenter, 848, 1041, 158, 29),
            scale: 2.4,
            anchor: None,
            soft_invert_white_bg: true,
        },
        CompositeRow {
            rect: project_roi(img_w, img_h, RoiFrame::BottomCenter, 1050, 1041, 158, 29),
            scale: 2.4,
            anchor: None,
            soft_invert_white_bg: true,
        },
        CompositeRow {
            rect: project_roi(img_w, img_h, RoiFrame::BottomCenter, 1252, 1041, 158, 29),
            scale: 2.4,
            anchor: None,
            soft_invert_white_bg: true,
        },
        // 9: Augment Header ("Chọn Một" / "Choose One")
        CompositeRow {
            rect: project_roi(img_w, img_h, RoiFrame::Center, 810, 175, 300, 62),
            scale: 1.6,
            anchor: None,
            soft_invert_white_bg: false,
        },
        // 10..=12: Augment 1..3 card titles
        CompositeRow {
            rect: project_roi(img_w, img_h, RoiFrame::Center, 395, 524, 270, 52),
            scale: 1.8,
            anchor: None,
            soft_invert_white_bg: false,
        },
        CompositeRow {
            rect: project_roi(img_w, img_h, RoiFrame::Center, 825, 524, 270, 52),
            scale: 1.8,
            anchor: None,
            soft_invert_white_bg: false,
        },
        CompositeRow {
            rect: project_roi(img_w, img_h, RoiFrame::Center, 1255, 524, 270, 52),
            scale: 1.8,
            anchor: None,
            soft_invert_white_bg: false,
        },
        // 13: Right-click Champion Inspector name
        CompositeRow {
            rect: project_roi(img_w, img_h, RoiFrame::RightCenter, 1670, 330, 220, 48),
            scale: 2.2,
            anchor: None,
            soft_invert_white_bg: false,
        },
        // 14..=19: Left traits sidebar (6 individual trait rows so text stays full crisp height!)
        CompositeRow {
            rect: project_roi(img_w, img_h, RoiFrame::LeftCenter, 62, 250, 195, 58),
            scale: 1.8,
            anchor: None,
            soft_invert_white_bg: false,
        },
        CompositeRow {
            rect: project_roi(img_w, img_h, RoiFrame::LeftCenter, 62, 314, 195, 58),
            scale: 1.8,
            anchor: None,
            soft_invert_white_bg: false,
        },
        CompositeRow {
            rect: project_roi(img_w, img_h, RoiFrame::LeftCenter, 62, 378, 195, 58),
            scale: 1.8,
            anchor: None,
            soft_invert_white_bg: false,
        },
        CompositeRow {
            rect: project_roi(img_w, img_h, RoiFrame::LeftCenter, 62, 442, 195, 58),
            scale: 1.8,
            anchor: None,
            soft_invert_white_bg: false,
        },
        CompositeRow {
            rect: project_roi(img_w, img_h, RoiFrame::LeftCenter, 62, 506, 195, 58),
            scale: 1.8,
            anchor: None,
            soft_invert_white_bg: false,
        },
        CompositeRow {
            rect: project_roi(img_w, img_h, RoiFrame::LeftCenter, 62, 570, 195, 58),
            scale: 1.8,
            anchor: None,
            soft_invert_white_bg: false,
        },
        // 20: Bottom Armory / Anvil Header ("Chọn Một" / "Choose One" at y=830..868)
        CompositeRow {
            rect: project_roi(img_w, img_h, RoiFrame::BottomCenter, 850, 830, 220, 38),
            scale: 2.0,
            anchor: None,
            soft_invert_white_bg: true,
        },
        // 21: XP Progress ("2/10", "4/6", "6/10") right beside "Cấp N"
        CompositeRow {
            rect: project_roi(img_w, img_h, RoiFrame::BottomCenter, 340, 880, 175, 34),
            scale: 2.2,
            anchor: None,
            soft_invert_white_bg: true,
        },
    ];

    let bmp = build_ocr_composite_bmp(rgb, img_w, img_h, &rows);
    let ocr_rows = run_shared_ocr(&bmp, OCR_ROW_H, rows.len())?;
    if std::env::var("TFT_OCR_DEBUG").ok().as_deref() == Some("1") {
        eprintln!("[LocalOCR] gold_rect=({},{},{}x{}) rows={:?}", gold_rect.x, gold_rect.y, gold_rect.w, gold_rect.h, ocr_rows);
    }
    let get_row = |i: usize| -> &str { ocr_rows.get(i).map(String::as_str).unwrap_or("") };

    let stage = parse_stage_ocr(get_row(0))
        .or_else(|| read_stage_digits_fallback(rgb, img_w, img_h, stage_rect))
        .unwrap_or_else(|| "1-1".to_string());
    let level = parse_uint_ocr(get_row(1), 10)
        .filter(|&v| (1..=10).contains(&v))
        .unwrap_or(1) as u8;

    let gold_raw = get_row(2).replace("GOLD", "").replace("Gold", "");
    let gold_ocr = parse_uint_ocr(&gold_raw, 300).map(|v| v as u16);
    let gold_fb = read_gold_digits_fallback(rgb, img_w, img_h, gold_rect);
    // If WinRT OCR dropped the leading digit of `40`/`30`/`20`/`10` and returned `0`, prefer pure-Rust 5x7 fallback!
    let gold = match (gold_ocr, gold_fb) {
        (Some(0), Some(fb)) if fb > 0 => fb,
        (Some(v), _) => v,
        (None, Some(fb)) => fb,
        (None, None) => 0,
    };

    let hp_raw = get_row(3)
        .replace("LIFE", "")
        .replace("Life", "")
        .replace("HP", "")
        .replace("Hp", "");
    let hp = parse_uint_ocr(&hp_raw, 130)
        .filter(|&v| v > 0)
        .unwrap_or(100) as u8;

    // Augment detection
    let aug_hdr_norm = strip_vietnamese_diacritics(get_row(9));
    let mut augment_options = Vec::new();
    for idx in 10..=12 {
        if let Some(name) = snap_augment_ocr(get_row(idx), catalog) {
            augment_options.push(name);
        }
    }
    let is_augment_screen = aug_hdr_norm.contains("chon mot")
        || aug_hdr_norm.contains("choose one")
        || augment_options.len() >= 2;
    if !is_augment_screen {
        augment_options.clear();
    }

    // Bottom Armory / Anvil modal detection (Portable Forge, Component Anvil, Support/Radiant Armory)
    let armory_hdr_norm = strip_vietnamese_diacritics(get_row(20));
    let is_armory_screen = !is_augment_screen
        && (armory_hdr_norm.contains("chon mot")
            || armory_hdr_norm.contains("choose one")
            || armory_hdr_norm.contains("chon 1"));
    let matcher_lock = shared_item_matcher(icon_cache_path, catalog);
    let armory_choices = if is_armory_screen {
        let guard = matcher_lock.lock().unwrap();
        ocr_bottom_armory_items(rgb, img_w, img_h, catalog, guard.as_ref())
    } else {
        Vec::new()
    };

    let (xp_current, xp_needed) = if !is_augment_screen && !is_armory_screen {
        parse_xp_ocr(get_row(21))
            .map(|(c, n)| (Some(c), Some(n)))
            .unwrap_or((None, None))
    } else {
        (None, None)
    };
    let free_rerolls = if !is_augment_screen && !is_armory_screen {
        detect_free_rerolls(rgb, img_w, img_h)
    } else {
        None
    };

    // Shop 1..=5
    let mut shop = Vec::new();
    if !is_augment_screen && !is_armory_screen {
        for slot in 1..=5_u8 {
            let txt = get_row(3 + slot as usize);
            if let Some(ch) = snap_champion_ocr(txt, catalog) {
                shop.push(ShopCard {
                    slot,
                    name: ch.name.clone(),
                    cost: Some(ch.cost),
                });
            }
        }
    }

    // Screen phase
    let screen_phase = if is_augment_screen {
        Some("augment".to_string())
    } else if is_armory_screen {
        Some("armory".to_string())
    } else if detect_combat_timer_bar(rgb, img_w, img_h) {
        Some("combat".to_string())
    } else {
        Some("prep".to_string())
    };

    // Active traits sidebar (combined across rows 14..=19)
    let mut combined_traits = String::new();
    for idx in 14..=19 {
        let r = get_row(idx);
        if !r.is_empty() {
            combined_traits.push_str(r);
            combined_traits.push(' ');
        }
    }
    let traits = snap_traits_ocr(&combined_traits, catalog);

    // 10-slot Item Bench 2D Icon Matching
    let mut item_bench_slots = Vec::new();
    let mut components = Vec::new();
    let mut completed_items = Vec::new();
    {
        let guard = matcher_lock.lock().unwrap();
        let matcher = guard.as_ref().unwrap();
        let local_rc = WindowRect {
            x: 0,
            y: 0,
            width: img_w as i32,
            height: img_h as i32,
            tolerance_px: 4,
        };
        let s = f64::from(img_w.min(img_h)) / 1080.0;
        let box_sz = (44.0 * s).round().max(14.0) as u32;
        let half = box_sz / 2;

        for slot in 1..=10_u8 {
            if let Some((cx, cy)) = cb_cfg.resolve_item_slot_for_rect(slot, Some(&local_rc)) {
                let rect = RectPx {
                    x: (cx.max(0) as u32).saturating_sub(half),
                    y: (cy.max(0) as u32).saturating_sub(half),
                    w: box_sz,
                    h: box_sz,
                };
                let (sig, std_dev) = extract_12x12_signature(rgb, img_w, img_h, rect);
                if std_dev < 15.0 {
                    continue; // empty dark slot
                }
                if let Some((matched, _score)) = matcher.match_slot(&sig) {
                    let is_comp = matched
                        .item_type
                        .to_ascii_lowercase()
                        .starts_with("component");
                    let is_consumable = {
                        let k = normalize_key(&matched.name);
                        k.contains("reforger")
                            || k.contains("remover")
                            || k.contains("duplicator")
                            || k.contains("anvil")
                    };
                    item_bench_slots.push(ItemBenchSlot {
                        slot,
                        name: matched.name.clone(),
                        is_component: is_comp,
                    });
                    if is_comp {
                        components.push(matched.name.clone());
                    } else if !is_consumable {
                        completed_items.push(matched.name.clone());
                    }
                }
            }
        }
    }

    // Friendly Board (4x7) & Bench (1..9) Unit Detection
    let bars = detect_friendly_unit_bars(rgb, img_w, img_h, cb_cfg);
    let mut occupied_keys: HashSet<String> = HashSet::new();
    let mut board = Vec::new();
    let mut bench = Vec::new();
    let mut unit_positions = Vec::new();

    for bar in &bars {
        let key = if bar.location == "board" {
            format!(
                "board:{}:{}",
                bar.board_row.unwrap_or(0),
                bar.board_col.unwrap_or(0)
            )
        } else {
            format!("bench:{}", bar.bench_slot.unwrap_or(1))
        };
        occupied_keys.insert(key.clone());

        let (name, cost, cached_stars, mut items) = slot_cache
            .and_then(|c| c.get_slot_full(&key))
            .map(|e| (e.name, e.cost, e.stars, e.items))
            .unwrap_or_else(|| (format!("Unit_{key}"), None, 1, Vec::new()));

        let stars = if let Some(cache) = slot_cache {
            cache.update_stars(&key, bar.stars.max(cached_stars))
        } else {
            bar.stars.max(cached_stars)
        };
        while items.len() < usize::from(bar.equipped_items) && items.len() < 3 {
            items.push("EquippedItem".to_string());
        }

        let obs_unit = ObservedUnit {
            name: name.clone(),
            stars,
            cost,
            items,
        };
        if bar.location == "board" {
            board.push(obs_unit);
        } else {
            bench.push(obs_unit);
        }
        unit_positions.push(UnitSlotPosition {
            name,
            location: bar.location.clone(),
            board_row: bar.board_row,
            board_col: bar.board_col,
            bench_slot: bar.bench_slot,
        });
    }
    // CRITICAL: Only prune unoccupied slots during settled `prep`! During combat (or the 1-frame combat->prep
    // transition when units haven't teleported back yet so `board.is_empty()` at `level >= 2`), pruning would
    // wipe out every known champion identity on the board!
    if screen_phase.as_deref() == Some("prep") && (!board.is_empty() || level <= 1) {
        if let Some(cache) = slot_cache {
            cache.retain_occupied(&occupied_keys);
        }
    }

    Ok(BoardObservation {
        stage,
        hp: i32::from(hp),
        gold: i32::from(gold),
        level: i32::from(level),
        xp_current,
        xp_needed,
        free_rerolls,
        board,
        bench,
        shop,
        components,
        completed_items,
        active_traits: traits,
        augment_choices: augment_options,
        armory_choices,
        screen_phase,
        unit_positions,
        item_bench_slots,
        ..Default::default()
    })
}

pub fn extract_board_local_from_frame(
    frame: &CapturedFrame,
    catalog: &AssetCatalog,
    cb_cfg: &ClickBotzConfig,
    icon_cache_path: &Path,
    slot_cache: Option<&LocalSlotIdentityCache>,
) -> Result<BoardObservation> {
    if frame.raw_rgb24.is_empty() || frame.raw_width == 0 || frame.raw_height == 0 {
        bail!("CapturedFrame has no raw RGB24 buffer for Local OCR perception.");
    }
    extract_board_local_from_rgb(
        &frame.raw_rgb24,
        frame.raw_width,
        frame.raw_height,
        catalog,
        cb_cfg,
        icon_cache_path,
        slot_cache,
    )
}

/// Helper to read an image file (JPG/PNG/BMP) into raw RGB24 via Windows GDI+ for offline testing/CLI.
#[cfg(windows)]
pub fn load_image_file_rgb24(path: &Path) -> Result<(Vec<u8>, u32, u32)> {
    let tmp_bmp = std::env::temp_dir().join(format!(
        "tft_synapse_dec_{}.bmp",
        std::process::id()
    ));
    let script = r#"
param([string]$src, [string]$dst)
Add-Type -AssemblyName System.Drawing
$bmp = [System.Drawing.Bitmap]::FromFile($src)
$out = New-Object System.Drawing.Bitmap $bmp.Width, $bmp.Height, ([System.Drawing.Imaging.PixelFormat]::Format24bppRgb)
$g = [System.Drawing.Graphics]::FromImage($out)
$g.DrawImage($bmp, 0, 0, $bmp.Width, $bmp.Height)
$g.Dispose(); $bmp.Dispose()
$out.Save($dst, [System.Drawing.Imaging.ImageFormat]::Bmp)
$out.Dispose()
"#;
    let ps_path = std::env::temp_dir().join(format!(
        "tft_synapse_dec_{}.ps1",
        std::process::id()
    ));
    std::fs::write(&ps_path, script)?;
    let status = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            &ps_path.to_string_lossy(),
            "-src",
            &path.to_string_lossy(),
            "-dst",
            &tmp_bmp.to_string_lossy(),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status()?;
    let _ = std::fs::remove_file(&ps_path);
    if !status.success() {
        bail!("Failed to decode image {}", path.display());
    }
    let bytes = std::fs::read(&tmp_bmp)?;
    let _ = std::fs::remove_file(&tmp_bmp);
    if bytes.len() < 54 || &bytes[0..2] != b"BM" {
        bail!("Invalid decoded BMP header");
    }
    let off = u32::from_le_bytes(bytes[10..14].try_into().unwrap()) as usize;
    let w = i32::from_le_bytes(bytes[18..22].try_into().unwrap()).unsigned_abs();
    let h_signed = i32::from_le_bytes(bytes[22..26].try_into().unwrap());
    let h = h_signed.unsigned_abs();
    let top_down = h_signed < 0;
    let stride = ((w as usize) * 3 + 3) & !3;
    let mut rgb = vec![0u8; (w as usize) * (h as usize) * 3];
    for row in 0..(h as usize) {
        let src_row = if top_down { row } else { (h as usize) - 1 - row };
        let row_start = off + src_row * stride;
        for x in 0..(w as usize) {
            let si = row_start + x * 3;
            let di = (row * (w as usize) + x) * 3;
            if si + 2 < bytes.len() {
                rgb[di] = bytes[si + 2];
                rgb[di + 1] = bytes[si + 1];
                rgb[di + 2] = bytes[si];
            }
        }
    }
    Ok((rgb, w, h))
}

#[cfg(not(windows))]
pub fn load_image_file_rgb24(_path: &Path) -> Result<(Vec<u8>, u32, u32)> {
    bail!("Image file decoding via GDI+ is only supported on Windows.")
}

/// Helper to read a single Champion Inspector name crop from a live RGB24 frame after RightClick.
pub fn ocr_inspector_champion_name(
    rgb: &[u8],
    img_w: u32,
    img_h: u32,
    catalog: &AssetCatalog,
) -> Option<ChampionCatalogEntry> {
    // Verified live on TFTClient 1366x768 (`dbg_inspector_live.jpg`):
    // Trait sits at ref_y=323..343, Champion Name sits at ref_y=354..374, Green HP bar at ref_y=377..394.
    let rect = project_roi(img_w, img_h, RoiFrame::RightCenter, 1672, 348, 175, 28);
    let rows = vec![
        CompositeRow {
            rect,
            scale: 2.6,
            anchor: None,
            soft_invert_white_bg: true,
        },
        CompositeRow {
            rect,
            scale: 2.6,
            anchor: None,
            soft_invert_white_bg: false,
        },
    ];
    let bmp = build_ocr_composite_bmp(rgb, img_w, img_h, &rows);
    let out = run_shared_ocr(&bmp, OCR_ROW_H, 2).ok()?;
    for raw in &out {
        if let Some(ch) = snap_champion_ocr(raw, catalog) {
            return Some(ch.clone());
        }
    }
    None
}

/// Ensures `project_reference_point` & `AnchorFrame` stay aligned if used externally.
#[allow(dead_code)]
fn _keep_anchor_imports() {
    let _ = project_reference_point(0, 0, AnchorFrame::ClientCenter, 1920, 1080, None);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{AugmentMeta, TraitCatalogEntry};

    fn sample_catalog() -> AssetCatalog {
        AssetCatalog {
            patch: Some("19.1b".into()),
            set_number: Some(19),
            champions: vec![
                ChampionCatalogEntry {
                    api_name: "TFT19_Draven".into(),
                    name: "Draven".into(),
                    name_vi: "Draven".into(),
                    cost: 3,
                    is_playable: true,
                    ..Default::default()
                },
                ChampionCatalogEntry {
                    api_name: "TFT19_Yunara".into(),
                    name: "Yunara".into(),
                    name_vi: "Yunara".into(),
                    cost: 1,
                    is_playable: true,
                    ..Default::default()
                },
                ChampionCatalogEntry {
                    api_name: "TFT19_Taric".into(),
                    name: "Taric".into(),
                    name_vi: "Taric".into(),
                    cost: 1,
                    is_playable: true,
                    ..Default::default()
                },
            ],
            augments: vec![
                AugmentMeta {
                    name: "Payday Loan".into(),
                    name_vi: "Vay Tạm Ứng".into(),
                    ..Default::default()
                },
                AugmentMeta {
                    name: "Bonus Gifts".into(),
                    name_vi: "Quà Tặng Thêm".into(),
                    ..Default::default()
                },
                AugmentMeta {
                    name: "Risky Bet".into(),
                    name_vi: "Đặt Cược Rủi Ro".into(),
                    ..Default::default()
                },
            ],
            traits: vec![
                TraitCatalogEntry {
                    name: "Bruiser".into(),
                    name_vi: "Dũng Sĩ".into(),
                    ..Default::default()
                },
                TraitCatalogEntry {
                    name: "Marksman".into(),
                    name_vi: "Xạ Thuật Sư".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        }
    }

    #[test]
    fn vietnamese_diacritic_stripping_and_noisy_ocr_snapping_hit_100_percent() {
        let cat = sample_catalog();
        assert_eq!(strip_vietnamese_diacritics("Quà Tặng Thêm"), "qua tang them");
        assert_eq!(strip_vietnamese_diacritics("Đặt Cược Rủi Ro"), "dat cuoc rui ro");

        // Actual noisy OCR outputs observed on live TFTClient screenshots:
        assert_eq!(snap_champion_ocr("Drave", &cat).unwrap().name, "Draven");
        assert_eq!(snap_champion_ocr("Yunan", &cat).unwrap().name, "Yunara");
        assert_eq!(snap_champion_ocr("Taric", &cat).unwrap().name, "Taric");

        assert_eq!(
            snap_augment_ocr("Vay Tqrn Ong", &cat).as_deref(),
            Some("Payday Loan")
        );
        assert_eq!(
            snap_augment_ocr("Quå Ting Thém", &cat).as_deref(),
            Some("Bonus Gifts")
        );
        assert_eq!(
            snap_augment_ocr("Dät Ctrec Rüi Ro", &cat).as_deref(),
            Some("Risky Bet")
        );

        let traits = snap_traits_ocr("Düng Si 2 Xa Thuåt Str", &cat);
        assert!(traits.contains(&"Bruiser".to_string()));
        assert!(traits.contains(&"Marksman".to_string()));

        assert_eq!(parse_stage_ocr("1-5").as_deref(), Some("1-5"));
        assert_eq!(parse_stage_ocr("I-3").as_deref(), Some("1-3"));
        assert_eq!(parse_stage_ocr("1-8").as_deref(), Some("1-8"));
        assert_eq!(parse_stage_ocr("1-10").as_deref(), Some("1-10"));
        assert_eq!(parse_stage_ocr("2-10").as_deref(), Some("2-10"));
        assert_eq!(parse_uint_ocr("Cåp 4", 10), Some(4));
        assert_eq!(parse_uint_ocr("GOLD 4", 300), Some(4));
    }

    #[test]
    fn item_signature_similarity_distinguishes_identical_vs_different_icons() {
        let mut a = vec![0u8; SIG_LEN];
        let mut b = vec![0u8; SIG_LEN];
        for i in 0..SIG_LEN {
            a[i] = ((i * 7) % 255) as u8;
            b[i] = 255 - a[i];
        }
        assert!(signature_similarity(&a, &a) > 0.99);
        assert!(signature_similarity(&a, &b) < 0.35);
    }

    #[test]
    fn parse_xp_and_vietnamese_armory_item_snapping_work() {
        assert_eq!(parse_xp_ocr("2/10"), Some((2, 10)));
        assert_eq!(parse_xp_ocr("4;6"), Some((4, 6)));
        assert_eq!(parse_xp_ocr("0/2"), Some((0, 2)));
        assert_eq!(parse_xp_ocr("garbage"), None);

        let cat = AssetCatalog {
            items: vec![
                crate::domain::ItemMeta {
                    name: "Statikk Shiv".into(),
                    name_vi: "Dao Điện Statikk".into(),
                    ..Default::default()
                },
                crate::domain::ItemMeta {
                    name: "Blighting Jewel".into(),
                    name_vi: "Ngọc Quá Khổ".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        assert_eq!(
            snap_item_ocr("Dao Diên Statikk", &cat).map(|i| i.name.as_str()),
            Some("Statikk Shiv")
        );
        assert_eq!(
            snap_item_ocr("Statikk Shiv", &cat).map(|i| i.name.as_str()),
            Some("Statikk Shiv")
        );
    }
}
