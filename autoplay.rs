use crate::automation::{is_f9_emergency_pressed, ExecuteOptions, MacroScript, MacroStep};
use crate::capture::{capture_window_jpeg, CaptureRequest};
use crate::engine::pick_best_armory_choice;
use crate::local_vision::{
    detect_bench_anvil_slots, detect_bottom_armory_card_centers, detect_friendly_unit_bars,
    detect_loot_orb_centers, detect_tocker_fight_button, ocr_inspector_champion_name,
    LocalSlotIdentityCache,
};
use crate::mechanics::build_disambiguated_champion_map;
use crate::pipeline::{AnalyzeInput, HarnessCoordinator};
use crate::recipes::normalize_key;
use anyhow::{bail, Result};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn append_autoplay_log(line: &str) {
    use std::io::Write;
    let path = std::path::Path::new("data/overlay.log");
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(meta) = std::fs::metadata(path) {
        if meta.len() > 2_097_152 {
            let _ = std::fs::write(path, b"");
        }
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{} {line}", Utc::now().format("%H:%M:%S"));
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutoPlayConfig {
    /// Safety default: dry-run (`true`). Pass `dry_run: false` (or CLI `--execute`) for live play.
    #[serde(default = "default_true")]
    pub dry_run: bool,
    #[serde(default)]
    pub force_enable: bool,
    #[serde(default)]
    pub reasoning_profile: Option<String>,
    #[serde(default)]
    pub perception_profile: Option<String>,
    #[serde(default)]
    pub override_api_key: Option<String>,
    #[serde(default = "default_poll_ms")]
    pub poll_interval_ms: u64,
    #[serde(default = "default_settle_ms")]
    pub post_action_settle_ms: u64,
    #[serde(default)]
    pub max_turns: Option<usize>,
    #[serde(default = "default_max_errors")]
    pub max_consecutive_errors: usize,
    #[serde(default = "default_true")]
    pub skip_unchanged_frames: bool,
    #[serde(default = "default_true")]
    pub pause_on_combat: bool,
    #[serde(default = "default_true")]
    pub stop_on_layout_mismatch: bool,
    #[serde(default = "default_frame_width")]
    pub frame_max_width: u32,
    #[serde(default = "default_jpeg_quality")]
    pub jpeg_quality: u8,
    #[serde(default)]
    pub fallback_primary_screen: bool,
    /// When true, calls LLM on new stage / augment turns and uses <1ms deterministic Challenger solver
    /// for subsequent rapid buy/roll/deploy micro-turns within the same stage (~150-250ms realtime loop).
    #[serde(default = "default_true")]
    pub hybrid_realtime: bool,
}

fn default_true() -> bool {
    true
}
fn default_poll_ms() -> u64 {
    280
}
fn default_settle_ms() -> u64 {
    180
}
fn default_max_errors() -> usize {
    4
}
fn default_frame_width() -> u32 {
    1280
}
fn default_jpeg_quality() -> u8 {
    82
}

impl Default for AutoPlayConfig {
    fn default() -> Self {
        Self {
            dry_run: true,
            force_enable: false,
            reasoning_profile: None,
            perception_profile: None,
            override_api_key: None,
            poll_interval_ms: default_poll_ms(),
            post_action_settle_ms: default_settle_ms(),
            max_turns: None,
            max_consecutive_errors: default_max_errors(),
            skip_unchanged_frames: true,
            pause_on_combat: true,
            stop_on_layout_mismatch: true,
            frame_max_width: default_frame_width(),
            jpeg_quality: default_jpeg_quality(),
            fallback_primary_screen: false,
            hybrid_realtime: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutoPlayTurnLog {
    pub timestamp: String,
    pub turn_number: usize,
    pub stage: String,
    pub screen_phase: String,
    pub frame_hash: String,
    pub target_comp: String,
    pub econ_action: String,
    pub planned_actions: Vec<String>,
    pub execution_status: String,
    pub executed_steps: usize,
    pub latency_ms: u64,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutoPlayStatus {
    pub state: String,
    pub running: bool,
    pub dry_run: bool,
    pub turns_completed: usize,
    pub frames_captured: usize,
    pub frames_skipped_unchanged: usize,
    pub consecutive_errors: usize,
    pub last_frame_hash: Option<String>,
    pub last_stage: Option<String>,
    pub last_screen_phase: Option<String>,
    pub last_error: Option<String>,
    pub recent_logs: Vec<AutoPlayTurnLog>,
}

#[derive(Debug, Default)]
struct AutoPlayInner {
    state: String,
    dry_run: bool,
    turns_completed: usize,
    frames_captured: usize,
    frames_skipped_unchanged: usize,
    consecutive_errors: usize,
    last_frame_hash: Option<String>,
    last_stage: Option<String>,
    last_screen_phase: Option<String>,
    last_error: Option<String>,
    recent_logs: VecDeque<AutoPlayTurnLog>,
}

impl AutoPlayInner {
    fn new_idle() -> Self {
        Self {
            state: "idle".to_string(),
            dry_run: true,
            ..Default::default()
        }
    }

    fn push_log(&mut self, log: AutoPlayTurnLog) {
        self.recent_logs.push_back(log);
        while self.recent_logs.len() > 30 {
            self.recent_logs.pop_front();
        }
    }

    fn snapshot(&self, running: bool) -> AutoPlayStatus {
        AutoPlayStatus {
            state: self.state.clone(),
            running,
            dry_run: self.dry_run,
            turns_completed: self.turns_completed,
            frames_captured: self.frames_captured,
            frames_skipped_unchanged: self.frames_skipped_unchanged,
            consecutive_errors: self.consecutive_errors,
            last_frame_hash: self.last_frame_hash.clone(),
            last_stage: self.last_stage.clone(),
            last_screen_phase: self.last_screen_phase.clone(),
            last_error: self.last_error.clone(),
            recent_logs: self.recent_logs.iter().cloned().collect(),
        }
    }
}

pub struct AutoPlayController {
    running: Arc<AtomicBool>,
    cancel_flag: Arc<AtomicBool>,
    inner: Arc<Mutex<AutoPlayInner>>,
}

impl Default for AutoPlayController {
    fn default() -> Self {
        Self::new()
    }
}

impl AutoPlayController {
    pub fn new() -> Self {
        Self {
            running: Arc::new(AtomicBool::new(false)),
            cancel_flag: Arc::new(AtomicBool::new(false)),
            inner: Arc::new(Mutex::new(AutoPlayInner::new_idle())),
        }
    }

    pub fn status(&self) -> AutoPlayStatus {
        let running = self.running.load(Ordering::SeqCst);
        self.inner.lock().unwrap().snapshot(running)
    }

    pub fn stop(&self) -> bool {
        let was_running = self.running.load(Ordering::SeqCst);
        self.cancel_flag.store(true, Ordering::SeqCst);
        was_running
    }

    pub fn start_background(
        self: &Arc<Self>,
        coord: Arc<HarnessCoordinator>,
        cfg: AutoPlayConfig,
    ) -> Result<AutoPlayStatus> {
        if self
            .running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            bail!("Auto-player is already running; call stop before starting a new session.");
        }
        self.cancel_flag.store(false, Ordering::SeqCst);
        {
            let mut st = self.inner.lock().unwrap();
            *st = AutoPlayInner {
                state: "running".to_string(),
                dry_run: cfg.dry_run,
                ..Default::default()
            };
        }

        let ctrl = Arc::clone(self);
        tokio::spawn(async move {
            ctrl.run_loop_body(coord, cfg, false).await;
        });

        Ok(self.status())
    }

    pub async fn run_foreground(
        self: &Arc<Self>,
        coord: Arc<HarnessCoordinator>,
        cfg: AutoPlayConfig,
    ) -> Result<AutoPlayStatus> {
        if self
            .running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            bail!("Auto-player is already running.");
        }
        self.cancel_flag.store(false, Ordering::SeqCst);
        {
            let mut st = self.inner.lock().unwrap();
            *st = AutoPlayInner {
                state: "running".to_string(),
                dry_run: cfg.dry_run,
                ..Default::default()
            };
        }

        self.run_loop_body(coord, cfg, true).await;
        Ok(self.status())
    }

    async fn run_loop_body(
        &self,
        coord: Arc<HarnessCoordinator>,
        cfg: AutoPlayConfig,
        verbose_console: bool,
    ) {
        struct RunningReset(Arc<AtomicBool>);
        impl Drop for RunningReset {
            fn drop(&mut self) {
                self.0.store(false, Ordering::SeqCst);
            }
        }
        let _reset = RunningReset(Arc::clone(&self.running));

        let poll_dur = Duration::from_millis(cfg.poll_interval_ms.clamp(120, 30_000));
        let settle_dur = Duration::from_millis(cfg.post_action_settle_ms.clamp(80, 10_000));
        let mut last_llm_stage: Option<String> = None;
        let mut probed_slots_this_stage: std::collections::HashSet<String> =
            std::collections::HashSet::new();
        let mut last_orb_stage: Option<String> = None;
        let mut orb_attempts_this_stage: usize = 0;
        let mut orb_spot_hits: Vec<(i32, i32, usize)> = Vec::new();
        let mut consecutive_idle_prep: usize = 0;
        let mut last_tocker_fight_stage: Option<String> = None;
        let mut consecutive_combat_turns: usize = 0;
        let mut opened_anvils_this_round: std::collections::HashSet<u8> =
            std::collections::HashSet::new();
        let mut failed_plan_counts: std::collections::HashMap<String, usize> =
            std::collections::HashMap::new();

        if verbose_console {
            eprintln!(
                "TFT Auto-Player started (mode: {}, poll: {}ms, press F9 to emergency-stop).",
                if cfg.dry_run { "DRY-RUN" } else { "LIVE-EXECUTE" },
                poll_dur.as_millis()
            );
        }

        loop {
            if self.cancel_flag.load(Ordering::SeqCst) {
                self.inner.lock().unwrap().state = "stopped".to_string();
                break;
            }
            if is_f9_emergency_pressed() {
                coord.clickbotz().stop_active();
                let mut st = self.inner.lock().unwrap();
                st.state = "stopped_f9".to_string();
                st.last_error = Some("Stopped by F9 emergency hotkey.".to_string());
                if verbose_console {
                    eprintln!("Auto-Player stopped by F9 emergency hotkey.");
                }
                break;
            }

            if let Some(limit) = cfg.max_turns {
                let done = self.inner.lock().unwrap().turns_completed;
                if done >= limit {
                    self.inner.lock().unwrap().state = "completed_max_turns".to_string();
                    break;
                }
            }

            let cb_cfg = coord.clickbotz().config_snapshot();
            let use_local_ocr = coord.uses_local_ocr(cfg.perception_profile.as_deref());
            let cap_req = CaptureRequest {
                target_window_title: cb_cfg.target_window_title.clone(),
                target_window_exe: cb_cfg.target_window_exe.clone(),
                fallback_primary_screen: cfg.fallback_primary_screen,
                max_width: if use_local_ocr { 0 } else { cfg.frame_max_width },
                jpeg_quality: cfg.jpeg_quality,
                skip_jpeg: use_local_ocr,
            };

            let turn_started = Instant::now();
            let cap_res = tokio::task::spawn_blocking(move || capture_window_jpeg(&cap_req)).await;
            let frame = match cap_res {
                Ok(Ok(f)) => f,
                Ok(Err(err)) => {
                    let msg = format!("Capture skipped/failed: {err:#}");
                    append_autoplay_log(&format!("[ERROR] {msg}"));
                    let should_stop = {
                        let mut st = self.inner.lock().unwrap();
                        st.consecutive_errors += 1;
                        st.last_error = Some(msg.clone());
                        st.state = "waiting_for_window".to_string();
                        st.consecutive_errors >= cfg.max_consecutive_errors.max(1)
                    };
                    if verbose_console {
                        eprintln!("[AutoPlay] {msg}");
                    }
                    if should_stop {
                        self.inner.lock().unwrap().state = "stopped_errors".to_string();
                        break;
                    }
                    tokio::time::sleep(poll_dur).await;
                    continue;
                }
                Err(err) => {
                    let mut st = self.inner.lock().unwrap();
                    st.state = "failed".to_string();
                    st.last_error = Some(format!("Capture worker panicked: {err}"));
                    break;
                }
            };

            // If live mode requires window focus and target window is unfocused, wait cleanly without burning VLM calls
            if !cfg.dry_run && cb_cfg.require_window_focus && !frame.is_focused {
                self.inner.lock().unwrap().state = "waiting_for_focus".to_string();
                tokio::time::sleep(poll_dur).await;
                continue;
            }

            let can_act = frame.is_focused || !cb_cfg.require_window_focus;

            // Skip unchanged frames when configured
            let frame_changed = {
                let mut st = self.inner.lock().unwrap();
                st.frames_captured += 1;
                let unchanged = cfg.skip_unchanged_frames
                    && st.last_frame_hash.as_deref() == Some(frame.frame_hash.as_str());
                if unchanged {
                    st.frames_skipped_unchanged += 1;
                    false
                } else {
                    st.last_frame_hash = Some(frame.frame_hash.clone());
                    st.state = "running".to_string();
                    true
                }
            };
            if !frame_changed {
                tokio::time::sleep(poll_dur).await;
                continue;
            }

            // Run full Perception (Local Win11 OCR or VLM) -> Grounded Engine -> Reasoning -> Guard -> ClickBotz Plan
            let analyze_input = if use_local_ocr {
                let coord_obs = Arc::clone(&coord);
                let frame_obs = frame.clone();
                let obs_res = tokio::task::spawn_blocking(move || {
                    coord_obs.observe_frame_local(&frame_obs)
                })
                .await;
                let mut obs = match obs_res {
                    Ok(Ok(o)) => o,
                    Ok(Err(err)) => {
                        let msg = format!("Local OCR perception failed: {err:#}");
                        append_autoplay_log(&format!("[ERROR] {msg}"));
                        let should_stop = {
                            let mut st = self.inner.lock().unwrap();
                            st.consecutive_errors += 1;
                            st.last_error = Some(msg.clone());
                            st.consecutive_errors >= cfg.max_consecutive_errors.max(1)
                        };
                        if verbose_console {
                            eprintln!("[AutoPlay] {msg}");
                        }
                        if should_stop {
                            self.inner.lock().unwrap().state = "stopped_errors".to_string();
                            break;
                        }
                        tokio::time::sleep(poll_dur).await;
                        continue;
                    }
                    Err(err) => {
                        let mut st = self.inner.lock().unwrap();
                        st.state = "failed".to_string();
                        st.last_error = Some(format!("Local OCR worker panicked: {err}"));
                        break;
                    }
                };

                let in_active_match = obs.level > 1
                    || obs.gold > 0
                    || !obs.shop.is_empty()
                    || !obs.board.is_empty()
                    || !obs.bench.is_empty()
                    || !obs.augment_choices.is_empty()
                    || !obs.armory_choices.is_empty()
                    || obs.stage != "1-1";
                if !in_active_match {
                    obs.screen_phase = Some("lobby".to_string());
                    crate::local_vision::reset_pvp_mode_latch();
                }

                // Track real combat->prep round transitions!
                // Even if Stage OCR flickers, >=2 combat turns followed by prep guarantees a brand-new round:
                // wait 2.2s so all units teleport back to their board hexes & loot orbs finish landing before acting!
                if obs.screen_phase.as_deref() == Some("combat") {
                    consecutive_combat_turns += 1;
                } else if consecutive_combat_turns >= 2
                    && obs.screen_phase.as_deref() == Some("prep")
                {
                    consecutive_combat_turns = 0;
                    probed_slots_this_stage.clear();
                    orb_attempts_this_stage = 0;
                    orb_spot_hits.clear();
                    consecutive_idle_prep = 0;
                    last_tocker_fight_stage = None;
                    opened_anvils_this_round.clear();
                    failed_plan_counts.clear();
                    last_orb_stage = Some(obs.stage.clone());
                    self.inner.lock().unwrap().last_frame_hash = None;
                    tokio::time::sleep(Duration::from_millis(2200)).await;
                    continue;
                } else {
                    consecutive_combat_turns = 0;
                }

                // Reset per-stage probe/orb/idle/anti-loop budgets when entering a new stage
                if last_orb_stage.as_deref() != Some(obs.stage.as_str()) {
                    probed_slots_this_stage.clear();
                    orb_attempts_this_stage = 0;
                    orb_spot_hits.clear();
                    consecutive_idle_prep = 0;
                    last_tocker_fight_stage = None;
                    opened_anvils_this_round.clear();
                    failed_plan_counts.clear();
                    last_orb_stage = Some(obs.stage.clone());
                }

                // Bottom Armory / Anvil modal (Portable Forge, Component/Artifact/Support Anvil):
                // rank OCR'd Armory item names strictly via 3rd-party TFTAcademy + CommunityDragon data!
                if !cfg.dry_run
                    && can_act
                    && obs.screen_phase.as_deref() == Some("armory")
                {
                    let cards = detect_bottom_armory_card_centers(
                        &frame.raw_rgb24,
                        frame.raw_width,
                        frame.raw_height,
                    );
                    if !cards.is_empty() {
                        let (best_idx, reason) = if !obs.armory_choices.is_empty() {
                            let comps = coord.store().list_comps().unwrap_or_default();
                            let items = coord.store().list_items().unwrap_or_default();
                            let cat = coord.store().load_asset_catalog().unwrap_or_default();
                            let mem_snap = coord.memory().snapshot();
                            let best_comp = mem_snap
                                .locked_comp_slug
                                .as_deref()
                                .and_then(|slug| {
                                    let sk = normalize_key(slug);
                                    comps.iter().find(|c| normalize_key(&c.slug) == sk)
                                })
                                .or_else(|| comps.first());
                            let champs_by_key = build_disambiguated_champion_map(
                                &cat.champions,
                                &cat.traits,
                                &items,
                                &[],
                                &obs,
                                best_comp,
                            );
                            pick_best_armory_choice(
                                &obs.armory_choices,
                                &obs,
                                best_comp,
                                &items,
                                &champs_by_key,
                            )
                        } else {
                            (0, "Armory #1 (no OCR labels)".to_string())
                        };
                        let clamped_idx = best_idx.min(cards.len() - 1);
                        let (cx, cy) = cards[clamped_idx];
                        let sx = frame.source_rect.x + cx;
                        let sy = frame.source_rect.y + cy;
                        let armory_script = MacroScript {
                            duration_secs: 1.5,
                            gap_ms: 50,
                            steps: vec![MacroStep::left_click(
                                sx,
                                sy,
                                200,
                                Some(format!("Pick Armory #{}: {reason}", clamped_idx + 1)),
                            )],
                        };
                        if let Ok(rep) = coord
                            .clickbotz()
                            .execute_script(
                                &armory_script,
                                ExecuteOptions {
                                    dry_run: Some(false),
                                    force_enable: cfg.force_enable,
                                    ..Default::default()
                                },
                            )
                            .await
                        {
                            if rep.ok && rep.executed_steps > 0 {
                                append_autoplay_log(&format!(
                                    "[Armory] Stage {} picked #{}/{} ({reason}) from {:?} @ ({sx},{sy})",
                                    obs.stage,
                                    clamped_idx + 1,
                                    cards.len(),
                                    obs.armory_choices
                                ));
                                self.inner.lock().unwrap().last_frame_hash = None;
                                tokio::time::sleep(settle_dur).await;
                                continue;
                            }
                        }
                    }
                }

                // Auto-open unopened Component / Completed / Artifact Anvils sitting on bench (`bench #1..#9`)
                // ONLY in Tocker's Trials (never in Normal PvP where Anvils are left-side orbs, preventing accidental bench sells!).
                if !cfg.dry_run
                    && can_act
                    && obs.screen_phase.as_deref() == Some("prep")
                    && !crate::local_vision::detect_pvp_mode(
                        &frame.raw_rgb24,
                        frame.raw_width,
                        frame.raw_height,
                    )
                    && last_tocker_fight_stage.as_deref() != Some(obs.stage.as_str())
                    && opened_anvils_this_round.len() < 2
                {
                    let mut occ_bench: std::collections::HashSet<u8> = obs
                        .unit_positions
                        .iter()
                        .filter(|p| p.location == "bench")
                        .filter_map(|p| p.bench_slot)
                        .collect();
                    let cache = coord.local_slot_cache();
                    for slot in 1..=9u8 {
                        if cache.get_slot(&format!("bench:{slot}")).is_some() {
                            occ_bench.insert(slot);
                        }
                    }
                    let anvils = detect_bench_anvil_slots(
                        &frame.raw_rgb24,
                        frame.raw_width,
                        frame.raw_height,
                        &cb_cfg,
                        &occ_bench,
                    );
                    if let Some(&anvil_slot) = anvils
                        .iter()
                        .find(|s| !opened_anvils_this_round.contains(s))
                    {
                        if let Some((bx, by)) =
                            cb_cfg.resolve_bench_slot_for_rect(anvil_slot, Some(&frame.source_rect))
                        {
                            opened_anvils_this_round.insert(anvil_slot);
                            let s_scale = (f64::from(frame.source_rect.width.min(frame.source_rect.height)) / 1080.0).max(0.5);
                            let anvil_y = by - (28.0 * s_scale).round() as i32;
                            let sell_key = cb_cfg
                                .sell_key
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .unwrap_or("e");
                            let anvil_script = MacroScript {
                                duration_secs: 1.5,
                                gap_ms: 60,
                                steps: vec![MacroStep::hover_key(
                                    bx,
                                    anvil_y,
                                    sell_key,
                                    260,
                                    Some(format!("Open bench Anvil #{anvil_slot} via hover+'{sell_key}'")),
                                )],
                            };
                            if let Ok(rep) = coord
                                .clickbotz()
                                .execute_script(
                                    &anvil_script,
                                    ExecuteOptions {
                                        dry_run: Some(false),
                                        force_enable: cfg.force_enable,
                                        ..Default::default()
                                    },
                                )
                                .await
                            {
                                if rep.ok && rep.executed_steps > 0 {
                                    append_autoplay_log(&format!(
                                        "[Anvil] Stage {} opened bench #{anvil_slot} via hover+'{sell_key}' @ ({bx},{anvil_y})",
                                        obs.stage
                                    ));
                                    self.inner.lock().unwrap().last_frame_hash = None;
                                    tokio::time::sleep(Duration::from_millis(450)).await;
                                    continue;
                                }
                            }
                        }
                    }
                }

                // In live prep phase, collect glowing Loot Orbs & Gold Coins (capped at 4/stage to minimize 3D pointer touches),
                // skipping any spot already walked over >= 2 times this stage (e.g. unreachable enemy-side orbs).
                if !cfg.dry_run
                    && can_act
                    && obs.screen_phase.as_deref() == Some("prep")
                    && orb_attempts_this_stage < 4
                {
                    let all_orbs =
                        detect_loot_orb_centers(&frame.raw_rgb24, frame.raw_width, frame.raw_height);
                    let orbs: Vec<(i32, i32)> = all_orbs
                        .into_iter()
                        .filter(|&(ox, oy)| {
                            !orb_spot_hits.iter().any(|&(px, py, cnt)| {
                                cnt >= 2 && (ox - px).abs() <= 34 && (oy - py).abs() <= 34
                            })
                        })
                        .collect();
                    if !orbs.is_empty() {
                        let take_n = orbs.len().min(3).min(10 - orb_attempts_this_stage);
                        let mut steps = Vec::with_capacity(take_n);
                        for &(ox, oy) in orbs.iter().take(take_n) {
                            if let Some(entry) = orb_spot_hits
                                .iter_mut()
                                .find(|(px, py, _)| (ox - *px).abs() <= 34 && (oy - *py).abs() <= 34)
                            {
                                entry.2 += 1;
                            } else {
                                orb_spot_hits.push((ox, oy, 1));
                            }
                            let sx = frame.source_rect.x + ox;
                            let sy = frame.source_rect.y + oy;
                            steps.push(MacroStep::right_click(
                                sx,
                                sy,
                                700,
                                Some("Collect loot orb/coin on arena".into()),
                            ));
                        }
                        let orb_script = MacroScript {
                            duration_secs: 6.0,
                            gap_ms: 80,
                            steps,
                        };
                        let _ = coord
                            .clickbotz()
                            .execute_script(
                                &orb_script,
                                ExecuteOptions {
                                    dry_run: Some(false),
                                    force_enable: cfg.force_enable,
                                    ..Default::default()
                                },
                            )
                            .await;
                        orb_attempts_this_stage += take_n;
                        consecutive_idle_prep = 0;
                        append_autoplay_log(&format!(
                            "[Orb] Stage {} walked over {take_n} loot orb/coin(s) (total {orb_attempts_this_stage}/10)",
                            obs.stage
                        ));
                        // Re-capture & re-observe immediately so newly collected Gold/Items/Champs are usable this turn
                        let cap_req_orb = CaptureRequest {
                            target_window_title: cb_cfg.target_window_title.clone(),
                            target_window_exe: cb_cfg.target_window_exe.clone(),
                            fallback_primary_screen: false,
                            max_width: 0,
                            jpeg_quality: 70,
                            skip_jpeg: true,
                        };
                        if let Ok(Ok(f_orb)) =
                            tokio::task::spawn_blocking(move || capture_window_jpeg(&cap_req_orb))
                                .await
                        {
                            let coord_orb = Arc::clone(&coord);
                            if let Ok(Ok(obs_orb)) = tokio::task::spawn_blocking(move || {
                                coord_orb.observe_frame_local(&f_orb)
                            })
                            .await
                            {
                                obs = obs_orb;
                            }
                        }
                    }
                }

                // In live prep phase, verify up to 3 newly appeared unknown units via body-accurate RightClick inspector
                if !cfg.dry_run
                    && can_act
                    && obs.screen_phase.as_deref() == Some("prep")
                {
                    if let Ok(catalog) = coord.store().load_asset_catalog() {
                        let has_unknown = obs.unit_positions.iter().any(|u| u.name.starts_with("Unit_"));
                        let body_bars = if has_unknown {
                            detect_friendly_unit_bars(
                                &frame.raw_rgb24,
                                frame.raw_width,
                                frame.raw_height,
                                &cb_cfg,
                            )
                        } else {
                            Vec::new()
                        };
                        let mut probed = 0usize;
                        let mut resolved_any = false;
                        for up in &obs.unit_positions {
                            if probed >= 3 || !up.name.starts_with("Unit_") {
                                continue;
                            }
                            let slot_key = if up.location == "board" {
                                format!(
                                    "board:{}:{}",
                                    up.board_row.unwrap_or(0),
                                    up.board_col.unwrap_or(0)
                                )
                            } else {
                                format!("bench:{}", up.bench_slot.unwrap_or(1))
                            };
                            if !probed_slots_this_stage.insert(slot_key.clone()) {
                                continue;
                            }
                            // Prefer exact detected 3D body anchor (`local_body_x/y`) over generic hex/bench center!
                            let bar_pt = body_bars.iter().find(|b| {
                                if up.location == "board" {
                                    b.location == "board"
                                        && b.board_row == up.board_row
                                        && b.board_col == up.board_col
                                } else {
                                    b.location == "bench" && b.bench_slot == up.bench_slot
                                }
                            }).map(|b| (
                                frame.source_rect.x + b.local_body_x,
                                frame.source_rect.y + b.local_body_y,
                            ));
                            let screen_pt = bar_pt.or_else(|| {
                                if up.location == "board" {
                                    up.board_row.zip(up.board_col).and_then(|(r, c)| {
                                        cb_cfg.resolve_board_hex_for_rect(
                                            r,
                                            c,
                                            Some(&frame.source_rect),
                                        )
                                    })
                                } else {
                                    up.bench_slot.and_then(|s| {
                                        cb_cfg.resolve_bench_slot_for_rect(
                                            s,
                                            Some(&frame.source_rect),
                                        )
                                    })
                                }
                            });
                            let Some((sx, sy)) = screen_pt else {
                                continue;
                            };
                            let probe_script = MacroScript {
                                duration_secs: 2.0,
                                gap_ms: 50,
                                steps: vec![MacroStep::right_click(
                                    sx,
                                    sy,
                                    180,
                                    Some(format!("Probe unknown unit {slot_key}")),
                                )],
                            };
                            let rc_ok = coord
                                .clickbotz()
                                .execute_script(
                                    &probe_script,
                                    ExecuteOptions {
                                        dry_run: Some(false),
                                        force_enable: cfg.force_enable,
                                        ..Default::default()
                                    },
                                )
                                .await
                                .map(|r| r.ok)
                                .unwrap_or(false);
                            if rc_ok {
                                probed += 1;
                                let cap_req2 = CaptureRequest {
                                    target_window_title: cb_cfg.target_window_title.clone(),
                                    target_window_exe: cb_cfg.target_window_exe.clone(),
                                    fallback_primary_screen: false,
                                    max_width: 0,
                                    jpeg_quality: 70,
                                    skip_jpeg: true,
                                };
                                if let Ok(Ok(f2)) = tokio::task::spawn_blocking(move || {
                                    capture_window_jpeg(&cap_req2)
                                })
                                .await
                                {
                                    let cat2 = catalog.clone();
                                    if let Ok(Some(ch)) = tokio::task::spawn_blocking(move || {
                                        ocr_inspector_champion_name(
                                            &f2.raw_rgb24,
                                            f2.raw_width,
                                            f2.raw_height,
                                            &cat2,
                                        )
                                    })
                                    .await
                                    {
                                        append_autoplay_log(&format!(
                                            "[Probe] Identified {slot_key} -> {} ({}g)",
                                            ch.name, ch.cost
                                        ));
                                        coord
                                            .local_slot_cache()
                                            .set_slot(&slot_key, ch.name.clone(), Some(ch.cost));
                                        resolved_any = true;
                                    }
                                }
                            }
                        }
                        if probed > 0 {
                            // Dismiss Champion Inspector panel cleanly via safe neutral margin click
                            let dismiss_x = frame.source_rect.x + 14;
                            let dismiss_y = frame.source_rect.y + (frame.source_rect.height / 6).max(60);
                            let dismiss_script = MacroScript {
                                duration_secs: 1.0,
                                gap_ms: 40,
                                steps: vec![MacroStep::left_click(
                                    dismiss_x,
                                    dismiss_y,
                                    70,
                                    Some("Dismiss champion inspector".into()),
                                )],
                            };
                            let _ = coord
                                .clickbotz()
                                .execute_script(
                                    &dismiss_script,
                                    ExecuteOptions {
                                        dry_run: Some(false),
                                        force_enable: cfg.force_enable,
                                        ..Default::default()
                                    },
                                )
                                .await;
                        }
                        if resolved_any {
                            // Refresh observation names from updated slot cache while preserving visual star tiers & items
                            let old_meta: std::collections::HashMap<String, (u8, Vec<String>)> = obs
                                .unit_positions
                                .iter()
                                .filter_map(|u| {
                                    let k = if u.location == "board" {
                                        format!(
                                            "board:{}:{}",
                                            u.board_row.unwrap_or(0),
                                            u.board_col.unwrap_or(0)
                                        )
                                    } else {
                                        format!("bench:{}", u.bench_slot.unwrap_or(1))
                                    };
                                    let found = if u.location == "board" {
                                        obs.board.iter().find(|b| b.name == u.name)
                                    } else {
                                        obs.bench.iter().find(|b| b.name == u.name)
                                    };
                                    found.map(|f| (k, (f.stars, f.items.clone())))
                                })
                                .collect();
                            for up in &mut obs.unit_positions {
                                let key = if up.location == "board" {
                                    format!(
                                        "board:{}:{}",
                                        up.board_row.unwrap_or(0),
                                        up.board_col.unwrap_or(0)
                                    )
                                } else {
                                    format!("bench:{}", up.bench_slot.unwrap_or(1))
                                };
                                if let Some((nm, _)) = coord.local_slot_cache().get_slot(&key) {
                                    up.name = nm;
                                }
                                if let Some((st, _)) = old_meta.get(&key) {
                                    coord.local_slot_cache().update_stars(&key, *st);
                                }
                            }
                            let rebuild_unit = |key: String, name: String| -> crate::domain::ObservedUnit {
                                let cached = coord.local_slot_cache().get_slot_full(&key);
                                let (old_st, old_its) = old_meta
                                    .get(&key)
                                    .cloned()
                                    .unwrap_or((1, Vec::new()));
                                let stars = cached
                                    .as_ref()
                                    .map(|c| c.stars.max(old_st))
                                    .unwrap_or(old_st);
                                let mut items = cached
                                    .as_ref()
                                    .map(|c| c.items.clone())
                                    .unwrap_or_default();
                                if items.len() < old_its.len() {
                                    items = old_its;
                                }
                                crate::domain::ObservedUnit {
                                    name,
                                    stars,
                                    cost: cached.and_then(|c| c.cost),
                                    items,
                                }
                            };
                            obs.board = obs
                                .unit_positions
                                .iter()
                                .filter(|u| u.location == "board")
                                .map(|u| {
                                    let key = format!(
                                        "board:{}:{}",
                                        u.board_row.unwrap_or(0),
                                        u.board_col.unwrap_or(0)
                                    );
                                    rebuild_unit(key, u.name.clone())
                                })
                                .collect();
                            obs.bench = obs
                                .unit_positions
                                .iter()
                                .filter(|u| u.location == "bench")
                                .map(|u| {
                                    let key = format!("bench:{}", u.bench_slot.unwrap_or(1));
                                    rebuild_unit(key, u.name.clone())
                                })
                                .collect();
                        }
                    }
                }

                // Non-blocking Hybrid Realtime:
                // - On Augment screens: query LLM with a strict 7s cap (instant fallback to deterministic tier-list if slow).
                // - On Prep/Combat turns: execute immediately via <1ms deterministic Challenger solver (ZERO 30s remote hangs!),
                //   while firing a background async LLM strategy refresh once per new stage so HUD & comp selection stay smart.
                let is_augment = obs.screen_phase.as_deref() == Some("augment")
                    || !obs.augment_choices.is_empty();
                let is_new_stage = last_llm_stage.as_deref() != Some(obs.stage.as_str());
                if cfg.hybrid_realtime && !is_augment && is_new_stage {
                    last_llm_stage = Some(obs.stage.clone());
                    let bg_coord = Arc::clone(&coord);
                    let bg_obs = obs.clone();
                    let bg_prof = cfg.reasoning_profile.clone();
                    let bg_perc = cfg.perception_profile.clone();
                    let bg_key = cfg.override_api_key.clone();
                    tokio::spawn(async move {
                        let bg_input = AnalyzeInput {
                            observation: Some(bg_obs),
                            image_data_url: None,
                            reasoning_profile: bg_prof,
                            perception_profile: bg_perc,
                            override_api_key: bg_key,
                            compile_clickbotz_plan: false,
                            ..Default::default()
                        };
                        if let Ok(Ok(bg_out)) = tokio::time::timeout(
                            Duration::from_secs(18),
                            bg_coord.analyze(bg_input),
                        )
                        .await
                        {
                            // Feed valid 3rd-party comp selection from LLM back into MatchMemory on Stage >= 2-1
                            if let Ok(comps) = bg_coord.store().list_comps() {
                                let tk = normalize_key(&bg_out.decision.target_comp);
                                if let Some(matched) = comps.iter().find(|c| {
                                    normalize_key(&c.slug) == tk || normalize_key(&c.name) == tk
                                }) {
                                    bg_coord.memory().hint_comp_from_llm(
                                        &matched.slug,
                                        &matched.name,
                                        bg_out.decision.carry.as_deref(),
                                        &bg_out.packet.observation.stage,
                                    );
                                }
                            }
                            append_autoplay_log(&format!(
                                "[LLM-Async] Stage {} | {} -> Comp: {} | Econ: {} ({}ms)",
                                bg_out.packet.observation.stage,
                                bg_out.decision.active_reasoning_model,
                                bg_out.decision.target_comp,
                                bg_out.decision.econ_action,
                                bg_out.decision.latency_ms
                            ));
                        }
                    });
                }
                let effective_reasoning = if cfg.hybrid_realtime && !is_augment {
                    Some("deterministic-rule-only".to_string())
                } else {
                    if is_augment {
                        last_llm_stage = Some(obs.stage.clone());
                    }
                    cfg.reasoning_profile.clone()
                };

                AnalyzeInput {
                    observation: Some(obs),
                    image_data_url: None,
                    reasoning_profile: effective_reasoning,
                    perception_profile: cfg.perception_profile.clone(),
                    override_api_key: cfg.override_api_key.clone(),
                    compile_clickbotz_plan: true,
                    ..Default::default()
                }
            } else {
                AnalyzeInput {
                    observation: None,
                    image_data_url: Some(frame.image_data_url),
                    reasoning_profile: cfg.reasoning_profile.clone(),
                    perception_profile: cfg.perception_profile.clone(),
                    override_api_key: cfg.override_api_key.clone(),
                    compile_clickbotz_plan: true,
                    ..Default::default()
                }
            };

            let analyze_res = if cfg.hybrid_realtime
                && analyze_input.reasoning_profile.as_deref() != Some("deterministic-rule-only")
            {
                let fallback_obs = analyze_input.observation.clone();
                match tokio::time::timeout(Duration::from_secs(7), coord.analyze(analyze_input))
                    .await
                {
                    Ok(res) => res,
                    Err(_) => {
                        append_autoplay_log("[LLM-Timeout] Augment LLM >7s; instant fallback to deterministic tier-list.");
                        coord
                            .analyze(AnalyzeInput {
                                observation: fallback_obs,
                                reasoning_profile: Some("deterministic-rule-only".to_string()),
                                compile_clickbotz_plan: true,
                                ..Default::default()
                            })
                            .await
                    }
                }
            } else {
                coord.analyze(analyze_input).await
            };

            let output = match analyze_res {
                Ok(o) => o,
                Err(err) => {
                    let msg = format!("Analyze failed: {err:#}");
                    append_autoplay_log(&format!("[ERROR] {msg}"));
                    let should_stop = {
                        let mut st = self.inner.lock().unwrap();
                        st.consecutive_errors += 1;
                        st.last_error = Some(msg.clone());
                        st.consecutive_errors >= cfg.max_consecutive_errors.max(1)
                    };
                    if verbose_console {
                        eprintln!("[AutoPlay] {msg}");
                    }
                    if should_stop {
                        self.inner.lock().unwrap().state = "stopped_errors".to_string();
                        break;
                    }
                    tokio::time::sleep(poll_dur).await;
                    continue;
                }
            };

            let stage = output.packet.observation.stage.clone();
            let phase = output
                .packet
                .observation
                .screen_phase
                .clone()
                .unwrap_or_else(|| "planning".to_string());
            let plan = output
                .automation_plan
                .unwrap_or_else(|| coord.clickbotz().compile_plan(&output.decision, &output.packet));

            let plan_sig = plan.planned_actions.join(" || ");
            let is_stuck_repeat = if !plan_sig.is_empty() && !plan.script.steps.is_empty() {
                // Allow reroll/leveling actions to repeat, but stop ANY repeated drag/swap/slam plan (including A<->B ping-pong!)
                // after it has already been attempted twice in this round!
                let is_pure_econ = plan.planned_actions.iter().all(|a| {
                    a.starts_with("Refresh shop") || a.starts_with("Buy XP")
                });
                if is_pure_econ {
                    false
                } else {
                    let count = failed_plan_counts.entry(plan_sig).or_insert(0);
                    *count += 1;
                    *count > 2
                }
            } else {
                false
            };

            let mut stop_loop_after_turn = false;
            let (exec_status, exec_steps, note) = if cfg.pause_on_combat
                && phase.eq_ignore_ascii_case("combat")
            {
                self.inner.lock().unwrap().state = "paused_combat".to_string();
                (
                    "paused_combat".to_string(),
                    0,
                    "Combat phase active — skipping board/item automation until next planning phase."
                        .to_string(),
                )
            } else if phase.eq_ignore_ascii_case("lobby") {
                self.inner.lock().unwrap().state = "paused_lobby".to_string();
                (
                    "paused_lobby".to_string(),
                    0,
                    "Lobby / post-game screen detected — idling safely until an active match starts."
                        .to_string(),
                )
            } else if phase.eq_ignore_ascii_case("carousel") {
                (
                    "paused_carousel".to_string(),
                    0,
                    "Carousel phase detected — manual movement recommended.".to_string(),
                )
            } else if is_stuck_repeat {
                (
                    "skipped_repeat_loop".to_string(),
                    0,
                    "Skipped identical repeated drag/swap plan (blocked slot or full item cap).".to_string(),
                )
            } else {
                let exec_opts = ExecuteOptions {
                    dry_run: Some(cfg.dry_run),
                    force_enable: cfg.force_enable,
                    loop_mode: false,
                    ..Default::default()
                };
                match coord.clickbotz().execute_script(&plan.script, exec_opts).await {
                    Ok(rep) => {
                        if !cfg.dry_run && rep.executed_steps > 0 && use_local_ocr {
                            sync_slot_cache_after_execution(
                                coord.local_slot_cache(),
                                &output.packet.observation,
                                &plan.script.steps[..rep.executed_steps.min(plan.script.steps.len())],
                            );
                        }
                        if rep.status == "aborted_f9"
                            || rep.status == "aborted_stopped"
                            || (cfg.stop_on_layout_mismatch
                                && rep.status == "aborted_layout_mismatch")
                        {
                            stop_loop_after_turn = true;
                        }
                        (rep.status, rep.executed_steps, rep.message)
                    }
                    Err(err) => ("error".to_string(), 0, format!("{err:#}")),
                }
            };

            let turn_ms = turn_started.elapsed().as_millis() as u64;
            let exec_aborted = exec_status.starts_with("aborted_") || exec_status == "error";
            let turn_num = {
                let mut st = self.inner.lock().unwrap();
                st.turns_completed += 1;
                st.consecutive_errors = 0;
                st.last_stage = Some(stage.clone());
                st.last_screen_phase = Some(phase.clone());
                if exec_aborted {
                    st.last_error = Some(format!("{exec_status}: {note}"));
                } else {
                    st.last_error = None;
                }
                let turn_no = st.turns_completed;
                st.push_log(AutoPlayTurnLog {
                    timestamp: Utc::now().to_rfc3339(),
                    turn_number: turn_no,
                    stage: stage.clone(),
                    screen_phase: phase.clone(),
                    frame_hash: frame.frame_hash.clone(),
                    target_comp: output.decision.target_comp.clone(),
                    econ_action: output.decision.econ_action.clone(),
                    planned_actions: plan.planned_actions.clone(),
                    execution_status: exec_status.clone(),
                    executed_steps: exec_steps,
                    latency_ms: turn_ms,
                    note: note.clone(),
                });
                turn_no
            };

            let summary_line = format!(
                "[Turn #{turn_num}] Stage {stage} ({phase}) Lv{} {}g | Model: {} | Comp: {} | Econ: {} | Plan: [{}] | Exec: {exec_status} ({exec_steps}/{} steps, {turn_ms}ms) | {note}",
                output.packet.observation.level,
                output.packet.observation.gold,
                output.decision.active_reasoning_model,
                output.decision.target_comp,
                output.decision.econ_action,
                plan.planned_actions.join("; "),
                plan.script.steps.len()
            );
            append_autoplay_log(&summary_line);
            if verbose_console {
                eprintln!("{summary_line}");
            }

            if stop_loop_after_turn {
                let mut st = self.inner.lock().unwrap();
                st.state = format!("stopped_{exec_status}");
                st.last_error = Some(note);
                break;
            }

            // Track idle prep turns; in Tocker's Trials (when glowing blue "Chiến Đấu" button is visible and no actions/orbs/free rerolls remain),
            // auto-click `tocker_fight` so the Auto-Player progresses hands-free across every stage!
            let has_free_rerolls = output.packet.observation.free_rerolls.unwrap_or(0) > 0;
            if phase.eq_ignore_ascii_case("prep") && exec_steps == 0 && !exec_aborted && !has_free_rerolls {
                consecutive_idle_prep += 1;
                if !cfg.dry_run
                    && can_act
                    && use_local_ocr
                    && consecutive_idle_prep >= 3
                    && (last_tocker_fight_stage.as_deref() != Some(stage.as_str())
                        || consecutive_idle_prep >= 8)
                    && detect_tocker_fight_button(
                        &frame.raw_rgb24,
                        frame.raw_width,
                        frame.raw_height,
                    )
                {
                    if let Some((fx, fy, _)) =
                        cb_cfg.resolve_anchor_for_rect("tocker_fight", Some(&frame.source_rect))
                    {
                        let fight_script = MacroScript {
                            duration_secs: 1.5,
                            gap_ms: 60,
                            steps: vec![MacroStep::left_click(
                                fx,
                                fy,
                                150,
                                Some("Start Tocker's Trials combat (Chiến Đấu)".into()),
                            )],
                        };
                        if let Ok(rep) = coord
                            .clickbotz()
                            .execute_script(
                                &fight_script,
                                ExecuteOptions {
                                    dry_run: Some(false),
                                    force_enable: cfg.force_enable,
                                    ..Default::default()
                                },
                            )
                            .await
                        {
                            if rep.ok && rep.executed_steps > 0 {
                                last_tocker_fight_stage = Some(stage.clone());
                                consecutive_idle_prep = 0;
                                append_autoplay_log(&format!(
                                    "[TockerFight] Stage {stage} prep complete -> clicked Chiến Đấu @ ({fx},{fy})"
                                ));
                                self.inner.lock().unwrap().last_frame_hash = None;
                            }
                        }
                    }
                }
            } else {
                consecutive_idle_prep = 0;
            }

            // Force re-capture after live actions OR transient aborts (e.g. brief focus loss) so we never freeze on unchanged hash
            if exec_steps > 0 || exec_aborted {
                self.inner.lock().unwrap().last_frame_hash = None;
                tokio::time::sleep(settle_dur).await;
            } else {
                tokio::time::sleep(poll_dur).await;
            }
        }
    }
}

/// Parses a `hex (r,c)` token out of a compiled macro step label.
fn parse_hex_pair(text: &str) -> Option<(u8, u8)> {
    let idx = text.find("hex (")?;
    let rest = &text[idx + 5..];
    let end = rest.find(')')?;
    let (r_str, c_str) = rest[..end].split_once(',')?;
    Some((r_str.trim().parse().ok()?, c_str.trim().parse().ok()?))
}

/// Parses a `bench #s` token out of a compiled macro step label.
fn parse_bench_slot(text: &str) -> Option<u8> {
    let idx = text.find("bench #")?;
    let rest = &text[idx + 7..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<u8>().ok().filter(|s| (1..=9).contains(s))
}

/// Event-sourced `LocalSlotIdentityCache` updater run immediately after live macro steps execute,
/// keeping exact champion names & equipped items across Shop Buys, Deploys, Repositions, Benches, Sells, and Item Slams!
fn sync_slot_cache_after_execution(
    cache: &LocalSlotIdentityCache,
    obs: &crate::domain::BoardObservation,
    executed_steps: &[MacroStep],
) {
    let mut occupied_bench: std::collections::HashSet<u8> = obs
        .unit_positions
        .iter()
        .filter(|p| p.location == "bench")
        .filter_map(|p| p.bench_slot)
        .collect();
    let mut slammed_this_turn: std::collections::HashSet<(String, String)> =
        std::collections::HashSet::new();

    for step in executed_steps {
        let Some(lbl) = step.label.as_deref() else {
            continue;
        };

        // 1) "Sell <Name> (bench #s) ..."
        if lbl.starts_with("Sell ") {
            if let Some(s) = parse_bench_slot(lbl) {
                cache.remove_slot(&format!("bench:{s}"));
                occupied_bench.remove(&s);
            }
            continue;
        }

        // 2) "Buy <ChampName> (shop slot k)" — strictly ignore "Buy XP via key 'f'"!
        if lbl.contains("(shop slot") {
            if let Some(rest) = lbl.strip_prefix("Buy ") {
                let champ_name = rest
                    .split(" (shop slot")
                    .next()
                    .map(str::trim)
                    .unwrap_or("");
                if !champ_name.is_empty() {
                    let ck = normalize_key(champ_name);
                    let cost = obs
                        .shop
                        .iter()
                        .find(|c| normalize_key(&c.name) == ck)
                        .and_then(|c| c.cost);
                    if let Some(open_s) = (1..=9_u8).find(|s| !occupied_bench.contains(s)) {
                        occupied_bench.insert(open_s);
                        cache.set_slot(&format!("bench:{open_s}"), champ_name.to_string(), cost);
                    }
                }
                continue;
            }
        }

        // 3) "Bench <Name>: hex (r,c) -> bench #s" or "Bench <Name> from hex (r,c) ..."
        if lbl.starts_with("Bench ") {
            if let Some((r, c)) = parse_hex_pair(lbl) {
                let dest_s = parse_bench_slot(lbl)
                    .or_else(|| (1..=9_u8).find(|s| !occupied_bench.contains(s)));
                if let Some(s) = dest_s {
                    occupied_bench.insert(s);
                    cache.move_slot(&format!("board:{r}:{c}"), &format!("bench:{s}"));
                }
            }
            continue;
        }

        // 4) "Deploy <Name>: bench #s -> hex (tr,tc)"
        if lbl.starts_with("Deploy ") {
            if let (Some(s), Some((tr, tc))) = (parse_bench_slot(lbl), parse_hex_pair(lbl)) {
                occupied_bench.remove(&s);
                cache.move_slot(&format!("bench:{s}"), &format!("board:{tr}:{tc}"));
            }
            continue;
        }

        // 5) "Reposition <Name>: hex (r1,c1) -> hex (r2,c2)"
        if lbl.starts_with("Reposition ") {
            if let Some((left, right)) = lbl.split_once("->") {
                if let (Some((r1, c1)), Some((r2, c2))) =
                    (parse_hex_pair(left), parse_hex_pair(right))
                {
                    cache.move_slot(&format!("board:{r1}:{c1}"), &format!("board:{r2}:{c2}"));
                }
            }
            continue;
        }

        // 6) "Slam <ItemName> (... -> <Target> @ hex (r,c))"
        if let Some(rest) = lbl.strip_prefix("Slam ") {
            let item_name = rest.split(" (").next().map(str::trim).unwrap_or("");
            if !item_name.is_empty() {
                let slot_key = if let Some((r, c)) = parse_hex_pair(lbl) {
                    Some(format!("board:{r}:{c}"))
                } else {
                    parse_bench_slot(lbl).map(|s| format!("bench:{s}"))
                };
                if let Some(key) = slot_key {
                    // Deduplicate 2-component craft drags so completed item is recorded once
                    if slammed_this_turn.insert((key.clone(), normalize_key(item_name))) {
                        cache.add_item_to_slot(&key, item_name.to_string());
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autoplay_controller_defaults_safe_dry_run_and_stops_cleanly() {
        let ctrl = AutoPlayController::new();
        let st = ctrl.status();
        assert_eq!(st.state, "idle");
        assert!(!st.running);
        assert!(st.dry_run);
        assert!(!ctrl.stop());
    }

    #[test]
    fn event_sourced_slot_cache_tracks_buy_deploy_reposition_slam_and_sell() {
        let cache = LocalSlotIdentityCache::new();
        let obs = crate::domain::BoardObservation {
            shop: vec![crate::domain::ShopCard {
                slot: 1,
                name: "Ahri".into(),
                cost: Some(4),
            }],
            ..Default::default()
        };

        let steps = vec![
            MacroStep::left_click(100, 100, 50, Some("Buy Ahri (shop slot 1)".into())),
            MacroStep::drag_drop(
                100,
                100,
                200,
                200,
                100,
                50,
                Some("Deploy Ahri: bench #1 -> hex (0,3)".into()),
            ),
            MacroStep::drag_drop(
                200,
                200,
                300,
                300,
                100,
                50,
                Some("Reposition Ahri: hex (0,3) -> hex (3,0)".into()),
            ),
            // Two components crafting 1 completed item must only record Jeweled Gauntlet ONCE!
            MacroStep::drag_drop(
                10,
                10,
                300,
                300,
                100,
                50,
                Some("Slam Jeweled Gauntlet (Rod slot #1 -> Ahri @ hex (3,0))".into()),
            ),
            MacroStep::drag_drop(
                10,
                10,
                300,
                300,
                100,
                50,
                Some("Slam Jeweled Gauntlet (Gloves slot #2->live #1 -> Ahri @ hex (3,0))".into()),
            ),
        ];

        sync_slot_cache_after_execution(&cache, &obs, &steps);
        assert!(cache.get_slot("bench:1").is_none());
        assert!(cache.get_slot("board:0:3").is_none());
        let slot = cache.get_slot_full("board:3:0").expect("Ahri at hex (3,0)");
        assert_eq!(slot.name, "Ahri");
        assert_eq!(slot.cost, Some(4));
        assert_eq!(slot.items, vec!["Jeweled Gauntlet".to_string()]);

        // Bench + Sell removes it cleanly
        let cleanup = vec![
            MacroStep::drag_drop(
                300,
                300,
                100,
                100,
                100,
                50,
                Some("Bench Ahri: hex (3,0) -> bench #2".into()),
            ),
            MacroStep::hover_key(100, 100, "e", 50, Some("Sell Ahri (bench #2) via hover+'e'".into())),
        ];
        sync_slot_cache_after_execution(&cache, &obs, &cleanup);
        assert!(cache.get_slot("board:3:0").is_none());
        assert!(cache.get_slot("bench:2").is_none());
    }
}
