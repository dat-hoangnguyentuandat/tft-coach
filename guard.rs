use crate::domain::{CoachDecision, GroundedPacket, HudItemSlam, HudShopAction};
use crate::mechanics::SurvivalMode;
use crate::perception::legacy_item_alias;
use crate::providers::synthesize_deterministic_decision;
use crate::recipes::{canonical_component, normalize_key};
use anyhow::{anyhow, Context, Result};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// Splits optional `<think>...</think>` reasoning trace and extracts the first balanced JSON `{ ... }` object.
pub fn extract_first_json_object(raw: &str) -> Result<(Option<String>, String)> {
    let mut trace: Option<String> = None;
    let remainder = if let Some(start_think) = raw.find("<think>") {
        let after_open = &raw[start_think + "<think>".len()..];
        if let Some(end_think) = after_open.find("</think>") {
            let thought = after_open[..end_think].trim();
            if !thought.is_empty() {
                trace = Some(thought.to_string());
            }
            &after_open[end_think + "</think>".len()..]
        } else {
            after_open
        }
    } else if let Some(end_think) = raw.find("</think>") {
        let thought = raw[..end_think].trim();
        if !thought.is_empty() {
            trace = Some(thought.to_string());
        }
        &raw[end_think + "</think>".len()..]
    } else {
        raw
    };

    let start = remainder
        .find('{')
        .ok_or_else(|| anyhow!("No JSON object '{{' found in model output"))?;
    let mut depth = 0_i32;
    let mut in_string = false;
    let mut escaped = false;

    for (offset, ch) in remainder[start..].char_indices() {
        if in_string {
            if escaped {
                escaped = false;
                continue;
            }
            if ch == '\\' {
                escaped = true;
                continue;
            }
            if ch == '"' {
                in_string = false;
            }
            continue;
        }
        if ch == '"' {
            in_string = true;
            continue;
        }
        if ch == '{' {
            depth += 1;
        } else if ch == '}' {
            depth -= 1;
            if depth == 0 {
                return Ok((trace, remainder[start..=start + offset].to_string()));
            }
        }
    }
    Err(anyhow!("Unterminated JSON object in model output"))
}

pub fn canonicalize_econ_action(raw: &str, packet: &GroundedPacket) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.contains("level") || lower == "up" {
        "LEVEL".to_string()
    } else if lower.contains("slow") {
        "SLOW_ROLL".to_string()
    } else if lower.contains("hard") || lower == "all_in" || lower == "all-in" || lower == "rolldown"
    {
        "HARD_ROLL".to_string()
    } else if lower == "roll" {
        if packet.observation.hp <= 35
            || packet.survival.mode == SurvivalMode::Top4EmergencyAllIn
            || packet.deterministic_econ_action == "HARD_ROLL"
        {
            "HARD_ROLL".to_string()
        } else {
            "SLOW_ROLL".to_string()
        }
    } else if lower.contains("save") || lower.contains("eco") || lower.contains("hold") {
        "SAVE / ECO".to_string()
    } else {
        packet.deterministic_econ_action.clone()
    }
}

/// Parses ANY supported model response format (`UniversalGrounded`, `TFT-Qwen3-0.6B` round plan,
/// `TFT-Qwen3-0.6B` augment pick, or `tft-ai-coach` legacy JSON) and enforces deterministic game-rule guards.
pub fn parse_and_guard_decision(
    raw_model_text: &str,
    packet: &GroundedPacket,
) -> Result<CoachDecision> {
    let (trace, json_str) = extract_first_json_object(raw_model_text)?;
    let val: Value = serde_json::from_str(&json_str)
        .with_context(|| format!("Model JSON failed serde_json parse: {json_str}"))?;

    let mut decision = if val.get("pick").is_some() && val.get("econ_action").is_none() {
        parse_qwen_augment_pick(&val, packet)
    } else if val.get("action").is_some() && val.get("econ_action").is_none() {
        parse_qwen_round_plan(&val, trace.as_deref(), packet)
    } else {
        serde_json::from_value::<CoachDecision>(val)
            .context("Failed to deserialize CoachDecision JSON")?
    };

    if decision.reasoning_trace.is_none() {
        decision.reasoning_trace = trace;
    }

    apply_deterministic_guards(&mut decision, packet);
    Ok(decision)
}

fn parse_qwen_augment_pick(val: &Value, packet: &GroundedPacket) -> CoachDecision {
    let mut base = synthesize_deterministic_decision(packet);
    let pick_idx = val
        .get("pick")
        .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
        .unwrap_or(1) as usize;
    if let Some(chosen) = packet
        .observation
        .augment_choices
        .get(pick_idx.saturating_sub(1))
    {
        base.augment_pick = Some(chosen.clone());
        base.raw_advice = format!("Chọn lõi #{pick_idx}: {chosen}. {}", base.econ_details);
    }
    base
}

fn parse_qwen_round_plan(
    val: &Value,
    trace: Option<&str>,
    packet: &GroundedPacket,
) -> CoachDecision {
    let str_vec = |key: &str| -> Vec<String> {
        val.get(key)
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default()
    };

    let raw_action = val.get("action").and_then(Value::as_str).unwrap_or("save");
    let econ_action = canonicalize_econ_action(raw_action, packet);
    let buys = str_vec("buy");
    let buy_keys: HashSet<String> = buys.iter().map(|b| normalize_key(b)).collect();

    let shop_actions: Vec<HudShopAction> = packet
        .shop_evaluations
        .iter()
        .map(|slot| {
            let key = normalize_key(&slot.name);
            if buy_keys.contains(&key) {
                HudShopAction {
                    name: slot.name.clone(),
                    action: "BUY".to_string(),
                    cost: slot.cost,
                    reason: "TFT-Qwen3 round plan buy target.".to_string(),
                }
            } else {
                HudShopAction {
                    name: slot.name.clone(),
                    action: if slot.verdict == "BUY" {
                        "HOLD".to_string()
                    } else {
                        "SKIP".to_string()
                    },
                    cost: slot.cost,
                    reason: slot.reason.clone(),
                }
            }
        })
        .collect();

    let mut slams = Vec::new();
    let mut bis_notes = Vec::new();
    if let Some(items_map) = val.get("items").and_then(Value::as_object) {
        for (unit, arr_val) in items_map {
            if let Some(arr) = arr_val.as_array() {
                let list: Vec<String> = arr
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|s| s.trim().to_string())
                    .collect();
                if !list.is_empty() {
                    bis_notes.push(format!("{unit} BIS: {}", list.join(", ")));
                }
                for item_name in list {
                    slams.push(HudItemSlam {
                        item: item_name,
                        target_unit: unit.clone(),
                        consumes: Vec::new(),
                        why: format!("Target build on {unit}"),
                    });
                }
            }
        }
    }

    let best_comp = packet.top_candidates.first();
    let target_comp = best_comp
        .map(|c| c.name.clone())
        .unwrap_or_else(|| format!("Set {} Flex Line", packet.set_number.unwrap_or(19)));
    let comp_confidence = best_comp
        .map(|c| c.fit_label.clone())
        .unwrap_or_else(|| "Model Plan".to_string());
    let carry = val
        .get("carry")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let econ_details = trace
        .map(|t| t.replace('\n', " "))
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| packet.deterministic_econ_reason.clone());

    CoachDecision {
        target_comp: target_comp.clone(),
        comp_confidence,
        econ_action: econ_action.clone(),
        econ_details: econ_details.clone(),
        shop_actions,
        sell_bench: str_vec("sell"),
        board_in: str_vec("in"),
        board_out: str_vec("out"),
        carry: carry.clone(),
        frontline: str_vec("front"),
        item_slams: slams,
        augment_pick: None,
        positioning_tips: bis_notes,
        reasoning_trace: trace.map(str::to_string),
        raw_advice: format!(
            "{} — Theo {}, carry {}.",
            econ_action,
            target_comp,
            carry.as_deref().unwrap_or("chính")
        ),
        guard_repairs: Vec::new(),
        active_reasoning_model: String::new(),
        active_perception_model: None,
        latency_ms: 0,
    }
}

/// Deterministic post-generation Challenger RuleGuard enforcing:
/// - Top4EmergencyAllIn survival anti-greed override
/// - Gold affordability & sequential shop `BUY` gold budget decrement
/// - Multiset 2-component item recipe budget (zero double-spending)
/// - Augment pick legality against `obs.augment_choices`
/// - Synergy swap backfill (`board_in`, `board_out`, `sell_bench`) & MatchMemory commitment.
pub fn apply_deterministic_guards(decision: &mut CoachDecision, packet: &GroundedPacket) {
    decision.econ_action = canonicalize_econ_action(&decision.econ_action, packet);

    // 1) Emergency Survival anti-greed override
    if packet.survival.mode == SurvivalMode::Top4EmergencyAllIn
        && packet.observation.gold >= 16
        && decision.econ_action == "SAVE / ECO"
    {
        let override_action = if packet.deterministic_econ_action == "SAVE / ECO" {
            "HARD_ROLL".to_string()
        } else {
            packet.deterministic_econ_action.clone()
        };
        decision.guard_repairs.push(format!(
            "Overrode greedy 'SAVE / ECO' -> '{}' under Top4EmergencyAllIn ({} HP, {}g).",
            override_action, packet.observation.hp, packet.observation.gold
        ));
        decision.econ_action = override_action;
        decision.econ_details = packet.deterministic_econ_reason.clone();
    }

    // 2) Gold affordability guard (free rerolls cost 0g so allow SLOW_ROLL/HARD_ROLL when free_rerolls > 0!)
    let has_free_reroll = packet.observation.free_rerolls.unwrap_or(0) > 0;
    if (decision.econ_action == "LEVEL" && packet.observation.gold < 4)
        || ((decision.econ_action == "SLOW_ROLL" || decision.econ_action == "HARD_ROLL")
            && packet.observation.gold < 2
            && !has_free_reroll)
    {
        decision.guard_repairs.push(format!(
            "Clamped econ_action '{}' -> 'SAVE / ECO' (only {}g available).",
            decision.econ_action, packet.observation.gold
        ));
        decision.econ_action = "SAVE / ECO".to_string();
    }

    // 3) Target comp & MatchMemory / User-Lock commitment guard
    if decision.target_comp.trim().is_empty() {
        decision.target_comp = packet
            .top_candidates
            .first()
            .map(|c| c.name.clone())
            .unwrap_or_else(|| "Strongest Board".to_string());
    } else if let Some(locked_name) = &packet.memory.locked_comp_name {
        let is_user_locked = packet.memory.user_locked_comp_slug.is_some();
        if (is_user_locked || packet.observation.hp >= 30)
            && normalize_key(&decision.target_comp) != normalize_key(locked_name)
        {
            decision.guard_repairs.push(format!(
                "Preserved locked comp '{}' over sudden pivot '{}'.",
                locked_name, decision.target_comp
            ));
            decision.target_comp = locked_name.clone();
            decision.comp_confidence = if is_user_locked {
                "User Locked".to_string()
            } else {
                "Locked (MatchMemory)".to_string()
            };
        }
    }
    if decision.carry.as_deref().unwrap_or("").trim().is_empty() {
        decision.carry = packet
            .memory
            .locked_carry
            .clone()
            .or_else(|| {
                packet
                    .top_candidates
                    .first()
                    .map(|c| c.primary_carry.clone())
            })
            .filter(|s| !s.is_empty());
    }

    // 4) Shop legality & sequential remaining-gold budget guard
    if !packet.observation.shop.is_empty() {
        let mut remaining_gold = packet.observation.gold.max(0);
        let mut matched_slot_indices: HashSet<usize> = HashSet::new();
        let mut validated_shop = Vec::new();

        for mut act in decision.shop_actions.drain(..) {
            let key = normalize_key(&act.name);
            let slot_idx_opt = packet
                .shop_evaluations
                .iter()
                .enumerate()
                .find(|(idx, s)| !matched_slot_indices.contains(idx) && normalize_key(&s.name) == key)
                .map(|(idx, _)| idx);

            if let Some(slot_idx) = slot_idx_opt {
                matched_slot_indices.insert(slot_idx);
                let slot_eval = &packet.shop_evaluations[slot_idx];
                act.name = slot_eval.name.clone();
                if act.cost.is_none() {
                    act.cost = slot_eval.cost;
                }
                let unit_cost = i32::from(act.cost.or(slot_eval.cost).unwrap_or(1));
                let upper = act.action.trim().to_ascii_uppercase();
                act.action = match upper.as_str() {
                    "BUY" => {
                        if remaining_gold >= unit_cost {
                            remaining_gold -= unit_cost;
                            "BUY".to_string()
                        } else {
                            decision.guard_repairs.push(format!(
                                "Downgraded BUY {} -> HOLD (remaining gold budget {}g < {}g cost).",
                                act.name, remaining_gold, unit_cost
                            ));
                            "HOLD".to_string()
                        }
                    }
                    "HOLD" | "SKIP" => upper,
                    _ => {
                        if slot_eval.verdict == "BUY" && remaining_gold >= unit_cost {
                            remaining_gold -= unit_cost;
                            "BUY".to_string()
                        } else if slot_eval.verdict == "BUY" {
                            "HOLD".to_string()
                        } else {
                            slot_eval.verdict.clone()
                        }
                    }
                };
                validated_shop.push(act);
            } else if act.action.eq_ignore_ascii_case("BUY") {
                decision.guard_repairs.push(format!(
                    "Removed hallucinated shop BUY '{}' (not in visible shop).",
                    act.name
                ));
            }
        }

        for (idx, slot_eval) in packet.shop_evaluations.iter().enumerate() {
            if !matched_slot_indices.contains(&idx) {
                let unit_cost = i32::from(slot_eval.cost.unwrap_or(1));
                let action = if slot_eval.verdict == "BUY" {
                    if remaining_gold >= unit_cost {
                        remaining_gold -= unit_cost;
                        "BUY".to_string()
                    } else {
                        "HOLD".to_string()
                    }
                } else {
                    slot_eval.verdict.clone()
                };
                validated_shop.push(HudShopAction {
                    name: slot_eval.name.clone(),
                    action,
                    cost: slot_eval.cost,
                    reason: slot_eval.reason.clone(),
                });
            }
        }
        decision.shop_actions = validated_shop;
    }

    // 5) Multiset component & unassigned completed-item budget guard (zero double-spending!)
    let legal_by_key: HashMap<String, &crate::domain::CraftableSlam> = packet
        .legal_crafts
        .iter()
        .map(|c| (normalize_key(&c.item_name), c))
        .collect();

    let mut comp_budget: HashMap<String, usize> = HashMap::new();
    for raw_c in &packet.observation.components {
        if let Some(canon) = canonical_component(raw_c) {
            *comp_budget.entry(canon.to_string()).or_default() += 1;
        }
    }

    let mut completed_budget: HashMap<String, (String, usize)> = HashMap::new();
    for raw_it in &packet.observation.completed_items {
        let canonical_name = legacy_item_alias(raw_it)
            .map(str::to_string)
            .unwrap_or_else(|| raw_it.trim().to_string());
        let ik = normalize_key(&canonical_name);
        if !ik.is_empty() {
            let entry = completed_budget
                .entry(ik)
                .or_insert_with(|| (canonical_name, 0));
            entry.1 += 1;
        }
    }

    let already_equipped: HashSet<(String, String)> = packet
        .observation
        .board
        .iter()
        .chain(&packet.observation.bench)
        .flat_map(|u| {
            let uk = normalize_key(&u.name);
            u.items
                .iter()
                .map(move |it| (uk.clone(), normalize_key(it)))
        })
        .collect();

    let mut verified_slams = Vec::new();
    for mut slam in decision.item_slams.drain(..) {
        if let Some(modern) = legacy_item_alias(&slam.item) {
            slam.item = modern.to_string();
        }
        let item_key = normalize_key(&slam.item);
        let unit_key = normalize_key(&slam.target_unit);
        if item_key.is_empty() {
            continue;
        }

        // Equipping an unassigned completed item from bench consumes 0 raw components
        if let Some((canon_done, avail)) = completed_budget.get_mut(&item_key) {
            if *avail >= 1 {
                *avail -= 1;
                slam.item = canon_done.clone();
                if slam.target_unit.trim().is_empty() {
                    slam.target_unit = decision
                        .carry
                        .clone()
                        .unwrap_or_else(|| "Primary Carry".to_string());
                }
                verified_slams.push(slam);
                continue;
            }
        }

        if let Some(legal) = legal_by_key.get(&item_key) {
            let ca = &legal.component_a;
            let cb = &legal.component_b;
            let budget_ok = if ca == cb {
                comp_budget.get(ca).copied().unwrap_or(0) >= 2
            } else {
                comp_budget.get(ca).copied().unwrap_or(0) >= 1
                    && comp_budget.get(cb).copied().unwrap_or(0) >= 1
            };

            if !budget_ok {
                if already_equipped.contains(&(unit_key, item_key)) {
                    continue;
                }
                decision.guard_repairs.push(format!(
                    "Filtered item slam '{}' ({} + {} multiset budget exhausted; prevented double-spend).",
                    legal.item_name, ca, cb
                ));
                continue;
            }

            *comp_budget.entry(ca.clone()).or_default() -= 1;
            *comp_budget.entry(cb.clone()).or_default() -= 1;

            slam.item = legal.item_name.clone();
            slam.consumes = vec![ca.clone(), cb.clone()];
            if slam.target_unit.trim().is_empty() {
                slam.target_unit = legal.recommended_holder.clone();
            }
            if slam.why.trim().is_empty() {
                slam.why = legal.why.clone();
            } else if !slam.why.contains(ca) {
                slam.why = format!("{} ({} + {})", slam.why, ca, cb);
            }
            verified_slams.push(slam);
        } else if already_equipped.contains(&(unit_key, item_key)) {
            continue;
        } else {
            decision.guard_repairs.push(format!(
                "Filtered uncraftable item slam '{}' (components not on bench).",
                slam.item
            ));
        }
    }

    // Backfill SLAM_BIS (and SLAM_TEMPO under Top4EmergencyAllIn) while obeying remaining comp_budget!
    if verified_slams.is_empty() {
        let allow_tempo = packet.survival.mode == SurvivalMode::Top4EmergencyAllIn;
        for legal in &packet.legal_crafts {
            if legal.verdict != "SLAM_BIS" && !(allow_tempo && legal.verdict == "SLAM_TEMPO") {
                continue;
            }
            let ca = &legal.component_a;
            let cb = &legal.component_b;
            let budget_ok = if ca == cb {
                comp_budget.get(ca).copied().unwrap_or(0) >= 2
            } else {
                comp_budget.get(ca).copied().unwrap_or(0) >= 1
                    && comp_budget.get(cb).copied().unwrap_or(0) >= 1
            };
            if budget_ok {
                *comp_budget.entry(ca.clone()).or_default() -= 1;
                *comp_budget.entry(cb.clone()).or_default() -= 1;
                verified_slams.push(HudItemSlam {
                    item: legal.item_name.clone(),
                    target_unit: legal.recommended_holder.clone(),
                    consumes: vec![ca.clone(), cb.clone()],
                    why: legal.why.clone(),
                });
                if verified_slams.len() >= 2 {
                    break;
                }
            }
        }
    }
    decision.item_slams = verified_slams;

    // 6) Backfill `board_in`, `board_out`, `sell_bench` from deterministic `packet.synergy` solver when empty,
    // and guard `sell_bench` against colliding with `board_in` on the same single bench copy.
    if decision.board_in.is_empty() && !packet.synergy.recommended_board_in.is_empty() {
        decision.board_in = packet.synergy.recommended_board_in.clone();
    }
    if decision.board_out.is_empty() && !packet.synergy.recommended_board_out.is_empty() {
        decision.board_out = packet.synergy.recommended_board_out.clone();
    }
    if !packet.observation.bench.is_empty() && !decision.sell_bench.is_empty() {
        let mut bench_budget: HashMap<String, i32> = HashMap::new();
        for u in &packet.observation.bench {
            *bench_budget.entry(normalize_key(&u.name)).or_default() += 1;
        }
        for in_name in &decision.board_in {
            if let Some(cnt) = bench_budget.get_mut(&normalize_key(in_name)) {
                *cnt -= 1;
            }
        }
        let mut clean_sell = Vec::new();
        for sell_name in decision.sell_bench.drain(..) {
            let sk = normalize_key(&sell_name);
            let avail = bench_budget.get(&sk).copied().unwrap_or(0);
            if avail > 0 {
                *bench_budget.entry(sk).or_default() -= 1;
                clean_sell.push(sell_name);
            } else {
                decision.guard_repairs.push(format!(
                    "Removed conflicting sell_bench '{sell_name}' (already moving into board_in or absent from bench)."
                ));
            }
        }
        decision.sell_bench = clean_sell;
    }
    if decision.sell_bench.is_empty() && !packet.synergy.recommended_sell_bench.is_empty() {
        let in_keys: HashSet<String> = decision.board_in.iter().map(|s| normalize_key(s)).collect();
        decision.sell_bench = packet
            .synergy
            .recommended_sell_bench
            .iter()
            .filter(|s| !in_keys.contains(&normalize_key(s)))
            .cloned()
            .collect();
    }

    // 7) Validate `augment_pick` strictly against `obs.augment_choices`
    if packet.observation.augment_choices.is_empty() {
        decision.augment_pick = None;
    } else {
        let matched_choice = decision
            .augment_pick
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|raw_pick| {
                let raw_norm = normalize_key(raw_pick);
                if raw_norm.is_empty() {
                    return None;
                }
                // Pass 1: exact normalized match (so "Swordsmith II" matches "Swordsmith II" even when "Swordsmith" is at index 0)
                if let Some(exact) = packet
                    .observation
                    .augment_choices
                    .iter()
                    .find(|choice| normalize_key(choice) == raw_norm)
                {
                    return Some(exact.clone());
                }
                // Pass 2: longest normalized substring match
                packet
                    .observation
                    .augment_choices
                    .iter()
                    .filter(|choice| {
                        let ck = normalize_key(choice);
                        !ck.is_empty() && raw_norm.contains(&ck)
                    })
                    .max_by_key(|choice| normalize_key(choice).len())
                    .or_else(|| {
                        if raw_norm.len() < 5 {
                            return None;
                        }
                        packet
                            .observation
                            .augment_choices
                            .iter()
                            .filter(|choice| normalize_key(choice).contains(&raw_norm))
                            .max_by_key(|choice| normalize_key(choice).len())
                    })
                    .cloned()
            });

        match matched_choice {
            Some(valid) => {
                decision.augment_pick = Some(valid);
            }
            None => {
                let fallback = packet
                    .augment_evaluations
                    .first()
                    .map(|a| a.name.clone())
                    .or_else(|| packet.observation.augment_choices.first().cloned());
                if let Some(fb) = fallback {
                    if decision
                        .augment_pick
                        .as_deref()
                        .is_some_and(|p| !p.trim().is_empty())
                    {
                        decision.guard_repairs.push(format!(
                            "Replaced invalid augment_pick '{:?}' with visible choice '{}'.",
                            decision.augment_pick, fb
                        ));
                    }
                    decision.augment_pick = Some(fb);
                }
            }
        }
    }

    if decision.econ_details.trim().is_empty() {
        decision.econ_details = packet.deterministic_econ_reason.clone();
    }
    if decision.raw_advice.trim().is_empty() {
        decision.raw_advice = format!(
            "[{}] {} — Target: {}",
            decision.econ_action, decision.econ_details, decision.target_comp
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{BoardObservation, ObservedUnit, ShopCard};
    use crate::engine::HarnessEngine;
    use crate::memory::MatchMemory;
    use crate::store::KnowledgeStore;
    use tempfile::tempdir;

    #[test]
    fn parses_tft_qwen3_think_block_and_filters_illegal_slams_and_buys() {
        let dir = tempdir().unwrap();
        let store = KnowledgeStore::open(dir.path().join("test.db")).unwrap();
        let mem = MatchMemory::new("3-2");
        let obs = BoardObservation {
            stage: "4-3".into(),
            hp: 57,
            gold: 44,
            level: 7,
            components: vec!["Tear of the Goddess".into(), "Giant's Belt".into()],
            shop: vec![
                ShopCard {
                    slot: 1,
                    name: "Neeko".into(),
                    cost: Some(1),
                },
                ShopCard {
                    slot: 2,
                    name: "Braum".into(),
                    cost: Some(3),
                },
            ],
            ..Default::default()
        };
        let packet = HarnessEngine::build_grounded_packet(&store, &mem, obs, 3).unwrap();

        let qwen_output = r#"<think>
Máu 57 ổn so với mốc 55, level 7 đúng nhịp, 44 vàng → save.
</think>
{"action": "save", "buy": ["Neeko", "GhostUnitNotInShop"], "sell": ["Swain"], "in": ["Qiyana"], "out": ["Viego"], "carry": "Ekko", "items": {"Ekko": ["Spirit Visage", "Gargoyle Stoneplate"]}, "front": ["Ekko", "K'Sante"]}"#;

        let decision = parse_and_guard_decision(qwen_output, &packet).unwrap();
        assert_eq!(decision.econ_action, "SAVE / ECO");
        assert!(decision.reasoning_trace.as_deref().unwrap().contains("Máu 57"));
        assert!(decision
            .shop_actions
            .iter()
            .any(|s| s.name == "Neeko" && s.action == "BUY"));
        assert!(!decision
            .shop_actions
            .iter()
            .any(|s| s.name == "GhostUnitNotInShop"));
        assert_eq!(decision.item_slams.len(), 1);
        assert_eq!(decision.item_slams[0].item, "Spirit Visage");
        assert_eq!(
            decision.item_slams[0].consumes,
            vec!["Giant's Belt".to_string(), "Tear of the Goddess".to_string()]
        );
        assert!(!decision.guard_repairs.is_empty());
    }

    #[test]
    fn multiset_component_budget_prevents_double_spending_same_tear_and_gold_budget_clamps_buys() {
        let dir = tempdir().unwrap();
        let store = KnowledgeStore::open(dir.path().join("test.db")).unwrap();
        let mem = MatchMemory::new("3-2");
        let obs = BoardObservation {
            stage: "4-5".into(),
            hp: 18, // Top4EmergencyAllIn!
            gold: 5, // Wait: let's test 5g for shop buys first!
            level: 7,
            // Only ONE Tear on bench, plus Belt and Gloves -> both Spirit Visage AND Hand Of Justice are individually craftable,
            // but CANNOT both be crafted simultaneously!
            components: vec![
                "Tear of the Goddess".into(),
                "Giant's Belt".into(),
                "Sparring Gloves".into(),
            ],
            shop: vec![
                ShopCard {
                    slot: 1,
                    name: "Ekko".into(),
                    cost: Some(3),
                },
                ShopCard {
                    slot: 2,
                    name: "Braum".into(),
                    cost: Some(3),
                },
            ],
            augment_choices: vec!["Pandora's Items II+".into(), "Cheat Code II".into()],
            ..Default::default()
        };
        let packet = HarnessEngine::build_grounded_packet(&store, &mem, obs, 3).unwrap();

        let llm_json = r#"{
            "target_comp": "True Damage Ekko",
            "econ_action": "HARD_ROLL",
            "shop_actions": [
                { "name": "Ekko", "action": "BUY", "cost": 3, "reason": "Core" },
                { "name": "Braum", "action": "BUY", "cost": 3, "reason": "Frontline" }
            ],
            "item_slams": [
                { "item": "Spirit Visage", "target_unit": "Ekko", "why": "Tank" },
                { "item": "Hand Of Justice", "target_unit": "Qiyana", "why": "Double spends Tear!" }
            ],
            "augment_pick": "Hallucinated Augment Not Offered"
        }"#;

        let decision = parse_and_guard_decision(llm_json, &packet).unwrap();
        // Only 1 item slam survives because Spirit Visage consumed the single Tear!
        assert_eq!(decision.item_slams.len(), 1);
        assert_eq!(decision.item_slams[0].item, "Spirit Visage");

        // Only the first 3g BUY survives out of 5g budget; second 3g BUY downgraded to HOLD!
        assert_eq!(decision.shop_actions[0].action, "BUY");
        assert_eq!(decision.shop_actions[1].action, "HOLD");

        // Hallucinated augment_pick repaired to a real visible choice!
        assert!(packet
            .observation
            .augment_choices
            .contains(decision.augment_pick.as_ref().unwrap()));
    }

    #[test]
    fn emergency_survival_overrides_greedy_save_eco_and_backfills_synergy_board_in() {
        let dir = tempdir().unwrap();
        let store = KnowledgeStore::open(dir.path().join("test.db")).unwrap();
        let mem = MatchMemory::new("3-2");
        let obs = BoardObservation {
            stage: "4-3".into(),
            hp: 19,
            gold: 34,
            level: 7,
            max_team_size: Some(7),
            board: vec![ObservedUnit {
                name: "Ekko".into(),
                stars: 2,
                cost: Some(3),
                items: vec![],
            }],
            bench: vec![ObservedUnit {
                name: "K'Sante".into(),
                stars: 2,
                cost: Some(3),
                items: vec![],
            }],
            ..Default::default()
        };
        let packet = HarnessEngine::build_grounded_packet(&store, &mem, obs, 3).unwrap();
        assert_eq!(packet.survival.mode, SurvivalMode::Top4EmergencyAllIn);

        let greedy_llm = r#"{"target_comp": "Flex", "econ_action": "SAVE / ECO", "econ_details": "Greed 50g"}"#;
        let decision = parse_and_guard_decision(greedy_llm, &packet).unwrap();
        assert_ne!(decision.econ_action, "SAVE / ECO");
        // Open board slots (1/7 used) -> K'Sante backfilled into board_in!
        assert_eq!(decision.board_in, vec!["K'Sante".to_string()]);
    }

    #[test]
    fn two_pass_augment_matching_and_large_component_bench_giant_slayer_craft_work() {
        let dir = tempdir().unwrap();
        let store = KnowledgeStore::open(dir.path().join("guard_qa.db")).unwrap();
        let mem = MatchMemory::new("3-2");
        let obs = BoardObservation {
            stage: "3-2".into(),
            hp: 76,
            gold: 30,
            level: 6,
            components: vec![
                "B.F. Sword".into(),
                "Recurve Bow".into(),
                "Needlessly Large Rod".into(),
                "Tear of the Goddess".into(),
                "Chain Vest".into(),
                "Giant's Belt".into(),
            ],
            augment_choices: vec![
                "Swordsmith".into(),
                "Swordsmith II".into(),
                "Silver Spoon".into(),
            ],
            ..Default::default()
        };
        let mut packet = HarnessEngine::build_grounded_packet(&store, &mem, obs, 3).unwrap();
        packet.set_number = Some(20);

        // 1) Exact Pass 1: "Swordsmith II" MUST NOT match index-0 "Swordsmith", and Giant Slayer MUST be accepted!
        let llm_exact = r#"{
            "target_comp": "Flex",
            "econ_action": "SAVE / ECO",
            "item_slams": [
                { "item": "Giant Slayer", "target_unit": "Carry", "why": "Anti-tank" }
            ],
            "augment_pick": "Swordsmith II"
        }"#;
        let dec1 = parse_and_guard_decision(llm_exact, &packet).unwrap();
        assert_eq!(dec1.augment_pick.as_deref(), Some("Swordsmith II"));
        assert_eq!(dec1.item_slams.len(), 1);
        assert_eq!(dec1.item_slams[0].item, "Giant Slayer");

        // 2) Pass 2 longest normalized substring: "Choice #2: Swordsmith II" -> "Swordsmith II"
        let llm_sub = r#"{"target_comp": "Flex", "econ_action": "SAVE / ECO", "augment_pick": "Choice #2: Swordsmith II"}"#;
        let dec2 = parse_and_guard_decision(llm_sub, &packet).unwrap();
        assert_eq!(dec2.augment_pick.as_deref(), Some("Swordsmith II"));

        // 3) Qwen round plan with Set 20 and empty top_candidates uses dynamic "Set 20 Flex Line"
        let qwen_plan = r#"{"action": "save", "buy": [], "sell": [], "in": [], "out": [], "carry": "Zilean", "items": {}, "front": []}"#;
        let dec3 = parse_and_guard_decision(qwen_plan, &packet).unwrap();
        assert_eq!(dec3.target_comp, "Set 20 Flex Line");
    }
}
