use crate::config::{DialectKind, ReasoningProfile};
use crate::domain::{CoachingLanguage, GroundedPacket, ObservedUnit};
use serde_json::json;

#[derive(Debug, Clone)]
pub struct RenderedPrompt {
    pub system: String,
    pub user: String,
}

pub fn render_reasoning_prompt(
    profile: &ReasoningProfile,
    packet: &GroundedPacket,
    language: CoachingLanguage,
) -> RenderedPrompt {
    match profile.dialect {
        DialectKind::TftQwen3Vi => render_tft_qwen3_vi(packet),
        DialectKind::UniversalGrounded => render_universal_grounded(packet, language),
        DialectKind::CustomTemplate => render_custom_template(profile, packet, language),
    }
}

/// Exact Vietnamese prompt dialect trained into `TFT-Qwen3-0.6B`,
/// enriched with live `TFTAcademy` top comp (`Đội meta`) and `Mốc top 4` benchmark from `HarnessEngine`.
pub fn render_tft_qwen3_vi(packet: &GroundedPacket) -> RenderedPrompt {
    let set_num = packet.set_number.unwrap_or(19);
    let system = format!(
        "Bạn là huấn luyện viên TFT Set {set_num} cấp Thách Đấu, điều khiển tool tự chơi. Đọc trạng thái và chỉ trả lời đúng một object JSON theo yêu cầu."
    );
    let obs = &packet.observation;

    // Augment pick task format when augment choices are active on screen
    if obs.augment_choices.len() >= 2 && obs.shop.is_empty() {
        let comp_line = packet
            .top_candidates
            .first()
            .map(|c| format!("{} ({})", c.name, c.core_units.join(", ")))
            .unwrap_or_else(|| "chưa chốt".to_string());
        let mut lines = vec![
            format!("Vòng {}. Đội hình đang theo: {}.", obs.stage, comp_line),
            "Lõi được chọn:".to_string(),
        ];
        for (idx, choice) in obs.augment_choices.iter().enumerate() {
            let tag = packet
                .augment_evaluations
                .iter()
                .find(|e| e.name.eq_ignore_ascii_case(choice))
                .map(|e| {
                    let tier = e.tier.as_deref().unwrap_or("?");
                    if e.is_comp_specific {
                        format!(" [TFTAcademy: chung {tier}, hợp đội]")
                    } else {
                        format!(" [TFTAcademy: chung {tier}]")
                    }
                })
                .unwrap_or_default();
            lines.push(format!("{}) {}{}", idx + 1, choice, tag));
        }
        lines.push("Chọn 1 lõi. Nghĩ ngắn rồi trả JSON: {\"pick\": 1|2|3}".to_string());
        return RenderedPrompt {
            system,
            user: lines.join("\n"),
        };
    }

    let xp_part = match (obs.xp_current, obs.xp_needed) {
        (Some(cur), Some(need)) if need > 0 => format!(" (XP {cur}/{need})"),
        _ => String::new(),
    };
    let max_team = obs.max_team_size.unwrap_or(obs.level);
    let streak_part = obs
        .streak
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(|s| format!(" Chuỗi: {}.", s.trim()))
        .unwrap_or_default();
    let tempo_part = packet
        .tempo
        .as_ref()
        .map(|t| {
            format!(
                " Mốc top 4: level {:.1}, máu {:.0}.",
                t.benchmark.top4_avg_level, t.benchmark.top4_avg_hp
            )
        })
        .unwrap_or_default();

    let comp_line = packet
        .top_candidates
        .first()
        .map(|c| format!("{} ({}).", c.name, c.core_units.join(", ")))
        .unwrap_or_else(|| "chưa rõ.".to_string());

    let format_unit = |u: &ObservedUnit| -> String {
        if u.items.is_empty() {
            format!("{} {}★", u.name, u.stars)
        } else {
            format!("{} {}★ [{}]", u.name, u.stars, u.items.join(", "))
        }
    };

    let board_str = if obs.board.is_empty() {
        "trống".to_string()
    } else {
        obs.board
            .iter()
            .map(format_unit)
            .collect::<Vec<_>>()
            .join(", ")
    };
    let bench_str = if obs.bench.is_empty() {
        "trống".to_string()
    } else {
        obs.bench
            .iter()
            .map(format_unit)
            .collect::<Vec<_>>()
            .join(", ")
    };

    let mut waiting_items = obs.components.clone();
    waiting_items.extend(obs.completed_items.clone());
    let items_str = if waiting_items.is_empty() {
        "không có".to_string()
    } else {
        waiting_items.join(", ")
    };

    let shop_str = if obs.shop.is_empty() {
        "không rõ".to_string()
    } else {
        obs.shop
            .iter()
            .map(|s| match s.cost {
                Some(c) => format!("{} {}v", s.name, c),
                None => s.name.clone(),
            })
            .collect::<Vec<_>>()
            .join(", ")
    };

    let traits_str = if !obs.active_traits.is_empty() {
        obs.active_traits.join(", ")
    } else if !packet.synergy.active_traits.is_empty() {
        let activated: Vec<String> = packet
            .synergy
            .active_traits
            .iter()
            .filter(|t| t.active_breakpoint.is_some())
            .map(|t| format!("{} {}", t.trait_name, t.count))
            .collect();
        if !activated.is_empty() {
            activated.join(", ")
        } else {
            packet
                .synergy
                .active_traits
                .iter()
                .map(|t| match t.next_breakpoint {
                    Some(nbp) => format!("{} {}/{}", t.trait_name, t.count, nbp),
                    None => format!("{} {}", t.trait_name, t.count),
                })
                .collect::<Vec<_>>()
                .join(", ")
        }
    } else {
        "chưa kích hoạt".to_string()
    };

    let user = format!(
        "Kế hoạch vòng chuẩn bị: tiết kiệm/lên cấp/roll, mua tướng nào trong shop, bán tướng nào ở hàng chờ, tướng nào vào sân (in), tướng nào ra hàng chờ (out), ai là carry, ghép đồ gì cho ai (items), ai đứng hàng trước (front). Nghĩ ngắn rồi trả JSON {{\"action\": \"save|level|roll\", \"buy\": [], \"sell\": [], \"in\": [], \"out\": [], \"carry\": \"\", \"items\": {{}}, \"front\": []}}.\n\
         Vòng {stage}. Level {level}{xp_part}, vàng {gold}, máu {hp}, ra sân tối đa {max_team}.{streak_part}{tempo_part}\n\
         Đội meta: {comp_line}\n\
         Trên sàn: {board_str}.\n\
         Hàng chờ: {bench_str}.\n\
         Đồ chờ: {items_str}.\n\
         Shop: {shop_str}.\n\
         Tộc/hệ: {traits_str}.",
        stage = obs.stage,
        level = obs.level,
        gold = obs.gold,
        hp = obs.hp,
    );

    RenderedPrompt { system, user }
}

/// Model-agnostic Challenger Top-4 Grounded Dialect for ANY cloud or local instruct LLM/VLM
/// (Gemini 2.5/3.1, OpenRouter, GPT-4.1/o3, Claude 3.7/4, DeepSeek V3/R1, Llama-3.3, Qwen3).
pub fn render_universal_grounded(
    packet: &GroundedPacket,
    language: CoachingLanguage,
) -> RenderedPrompt {
    let lang_instruction = match language {
        CoachingLanguage::Vi => {
            "LANGUAGE REQUIREMENT (VIETNAMESE): Write ALL tactical explanation text (`comp_confidence`, `econ_details`, `shop_actions[*].reason`, `item_slams[*].why`, `positioning_tips`, `raw_advice`) in concise, natural Vietnamese TFT Challenger terminology (e.g. xả vàng, giữ lợi tức 50v, ghép đồ giữ máu, kích mốc tộc hệ, đổi sân). Keep `target_comp`, `econ_action`, champion names, item names, component names, and `augment_pick` strictly as exact canonical names from `VERIFIED_CONTEXT`."
        }
        CoachingLanguage::En => {
            "LANGUAGE REQUIREMENT (ENGLISH): Write ALL tactical explanation text (`comp_confidence`, `econ_details`, `shop_actions[*].reason`, `item_slams[*].why`, `positioning_tips`, `raw_advice`) in crisp, authoritative Challenger TFT English. Keep `target_comp`, `econ_action`, champion names, item names, component names, and `augment_pick` strictly as exact canonical names from `VERIFIED_CONTEXT`."
        }
    };

    let system = format!(
        r#"You are a Challenger Teamfight Tactics (TFT) Top-4 Winrate Maximizer running inside the TFT Synapse Grounded Harness.
STRICT CHALLENGER & LEGALITY RULES:
1. GROUND TRUTH: `VERIFIED_CONTEXT` contains live active-set compositions, exact 2-component `legal_crafts` (including Spatula & Frying Pan Emblems), `micro_glossary` (champion roles/traits/unlocks/team_size & item/augment effects), `econ_mechanics` (shop roll odds, exact gold to next level, carry roll hit %), `synergy` (`+1` trait breakpoints, team slots, deterministic swap baselines), and `survival` diagnostics. NEVER rely on outdated TFT seasons or retired item recipes.
2. SURVIVAL & TEMPO DISCIPLINE (`VERIFIED_CONTEXT.survival`):
   - `Top4EmergencyAllIn`: Lives left <= 2 or HP <= 28. NEVER greed 50g interest (`SAVE / ECO` is forbidden when gold >= 16)! Spend down to `0g` floor (`HARD_ROLL` or `LEVEL`+roll) and slam playable items immediately to survive this round.
   - `StabilizeBleed`: Roll down to `recommended_gold_floor` (10-20g) to hit 2-star frontline & carry upgrades and slam tempo items (`HIGH_TEMPO_SLAM`).
   - `StandardTempo` / `WinOutCap`: Protect interest breakpoints, use `econ_mechanics.bench_sellable_for_interest` when selling non-core bench units crosses a 10g threshold, and compare `carry_hit_prob_per_roll_now_pct` vs `carry_hit_prob_per_roll_next_lvl_pct` before rolling vs leveling.
3. MULTISET ITEM SLAM LEGALITY:
   - NEVER recommend an item in `item_slams` unless it appears in `VERIFIED_CONTEXT.legal_crafts` or `VERIFIED_CONTEXT.observation.completed_items`.
   - NEVER double-spend the same bench component across multiple `item_slams`! Check `VERIFIED_CONTEXT.observation.components` multiset counts and populate `consumes: ["CompA", "CompB"]`.
4. SHOP & GOLD LEGALITY:
   - NEVER recommend `BUY` for a champion absent from `VERIFIED_CONTEXT.observation.shop`. Tag every visible shop card (`BUY`, `HOLD`, or `SKIP`) without exceeding `VERIFIED_CONTEXT.observation.gold`.
5. SYNERGY, SLOTS & LOBBY LOCKS:
   - Exploit `VERIFIED_CONTEXT.synergy.one_off_breakpoints` (`BENCH` / `EMBLEM` / `SHOP`) and fill open board slots (`board_in` / `board_out`). Remember `team_size: 2` colossi consume 2 board slots, `0`-slot summons consume 0, and star-counting traits (`counts_star_levels: true`) count total star levels.
   - Respect `is_locked_line` commitment and pivot away from `is_contested` compositions when unowned.
   - When `observation.augment_choices` is non-empty, `augment_pick` MUST be one of the exact offered choices.
6. {lang_instruction}
7. CONCISENESS: Keep every string field (`econ_details`, `reason`, `why`, `positioning_tips`, `raw_advice`) ultra-concise (max 10 words each) so the entire JSON completes fast in under 320 tokens.
8. Output ONLY a single valid JSON object matching this exact schema:
{{
  "target_comp": "Exact comp name from top_candidates",
  "comp_confidence": "e.g. Đã chốt (90%) / Locked (90%)",
  "econ_action": "SAVE / ECO" | "LEVEL" | "SLOW_ROLL" | "HARD_ROLL",
  "econ_details": "Concrete 1-sentence gold floor, XP/level cost, and roll instruction",
  "shop_actions": [
    {{ "name": "ChampionName", "action": "BUY" | "HOLD" | "SKIP", "cost": 3, "reason": "Short reason" }}
  ],
  "sell_bench": ["Non-core bench units to sell for interest breakpoint"],
  "board_in": ["Bench units to place on board now"],
  "board_out": ["Board units to pull to bench"],
  "carry": "Primary carry unit name",
  "frontline": ["Frontline tank unit names"],
  "item_slams": [
    {{ "item": "CraftableItemName", "target_unit": "HolderUnitName", "consumes": ["CompA", "CompB"], "why": "Short reason" }}
  ],
  "augment_pick": "Exact augment name from observation.augment_choices if non-empty, else null",
  "positioning_tips": ["1-2 concrete frontline/backline & synergy placement directives"],
  "raw_advice": "Two punchy sentences stating the #1 immediate Top-4 winning play for this turn."
}}"#
    );

    let compact_context = json!({
        "patch": packet.patch,
        "set_number": packet.set_number,
        "coaching_language": language.as_str(),
        "observation": packet.observation,
        "survival": packet.survival,
        "econ_mechanics": packet.econ_mechanics,
        "synergy": packet.synergy,
        "tempo": packet.tempo,
        "memory": packet.memory,
        "deterministic_baseline": {
            "econ_action": packet.deterministic_econ_action,
            "econ_reason": packet.deterministic_econ_reason,
        },
        "top_candidates": packet.top_candidates,
        "legal_crafts": &packet.legal_crafts[..packet.legal_crafts.len().min(10)],
        "shop_evaluations": packet.shop_evaluations,
        "augment_evaluations": packet.augment_evaluations,
        "micro_glossary": {
            "champions": packet.relevant_champions,
            "items": packet.relevant_items,
        }
    });

    let user = format!(
        "VERIFIED_CONTEXT:\n{}\n\nProduce the immediate Challenger Top-4 JSON decision for this round.",
        serde_json::to_string(&compact_context).unwrap_or_default()
    );

    RenderedPrompt { system, user }
}

pub fn render_custom_template(
    profile: &ReasoningProfile,
    packet: &GroundedPacket,
    language: CoachingLanguage,
) -> RenderedPrompt {
    let default_rendered = render_universal_grounded(packet, language);
    let vi_rendered = render_tft_qwen3_vi(packet);
    let grounded_json = serde_json::to_string(packet).unwrap_or_default();
    let top_comps = packet
        .top_candidates
        .iter()
        .map(|c| {
            format!(
                "#{} {} [{} · score {}]: {}",
                c.rank,
                c.name,
                c.tier,
                c.score,
                c.core_units.join(", ")
            )
        })
        .collect::<Vec<_>>()
        .join(" | ");
    let legal_slams = packet.legal_crafts[..packet.legal_crafts.len().min(10)]
        .iter()
        .map(|s| {
            format!(
                "{} ({} + {} -> {})",
                s.item_name, s.component_a, s.component_b, s.recommended_holder
            )
        })
        .collect::<Vec<_>>()
        .join(" | ");
    let shop_tags = packet
        .shop_evaluations
        .iter()
        .map(|s| format!("{}:{}", s.name, s.verdict))
        .collect::<Vec<_>>()
        .join(", ");

    let expand = |tpl: &str| -> String {
        tpl.replace("{{stage}}", &packet.observation.stage)
            .replace("{{hp}}", &packet.observation.hp.to_string())
            .replace("{{gold}}", &packet.observation.gold.to_string())
            .replace("{{level}}", &packet.observation.level.to_string())
            .replace("{{language}}", language.as_str())
            .replace("{{tempo_mode}}", packet.survival.mode.wire_code())
            .replace("{{top_comps}}", &top_comps)
            .replace("{{legal_slams}}", &legal_slams)
            .replace("{{shop_tags}}", &shop_tags)
            .replace("{{prompt_tft_qwen3_vi}}", &vi_rendered.user)
            .replace("{{grounded_json}}", &grounded_json)
    };

    RenderedPrompt {
        system: profile
            .system_template
            .as_deref()
            .map(expand)
            .unwrap_or(default_rendered.system),
        user: profile
            .user_template
            .as_deref()
            .map(expand)
            .unwrap_or(default_rendered.user),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{
        BoardObservation, ChampionCatalogEntry, CompGuide, SyncedDataset, TraitCatalogEntry,
    };
    use crate::engine::HarnessEngine;
    use crate::memory::MatchMemory;
    use crate::store::KnowledgeStore;
    use tempfile::tempdir;

    #[test]
    fn qwen_dialect_falls_back_to_synergy_active_traits_and_universal_dialect_has_zero_set19_examples()
    {
        let dir = tempdir().unwrap();
        let store = KnowledgeStore::open(dir.path().join("dialect_test.db")).unwrap();
        let fid = store.begin_fetch().unwrap();
        let ds = SyncedDataset {
            patch: "20.1".into(),
            set_number: 20,
            fetched_at: "2027-01-15T00:00:00Z".into(),
            source_updated_at: "2027-01-15T00:00:00Z".into(),
            comps: vec![CompGuide {
                name: "Chrono Vanguard".into(),
                slug: "chrono-vanguard".into(),
                patch: "20.1".into(),
                set_number: 20,
                ..Default::default()
            }],
            champions: vec![
                ChampionCatalogEntry {
                    api_name: "TFT20_Zilean".into(),
                    name: "Zilean".into(),
                    cost: 2,
                    is_playable: true,
                    team_size: 1,
                    traits: vec!["Chrono".into()],
                    trait_api_names: vec!["TFT20_Chrono".into()],
                    ..Default::default()
                },
                ChampionCatalogEntry {
                    api_name: "TFT20_Camille".into(),
                    name: "Camille".into(),
                    cost: 4,
                    is_playable: true,
                    team_size: 1,
                    traits: vec!["Chrono".into()],
                    trait_api_names: vec!["TFT20_Chrono".into()],
                    ..Default::default()
                },
            ],
            traits: vec![TraitCatalogEntry {
                api_name: "TFT20_Chrono".into(),
                name: "Chrono".into(),
                trait_type: "origin".into(),
                breakpoints: vec![2, 4, 6],
                ..Default::default()
            }],
            ..Default::default()
        };
        store.replace_active_dataset(&ds, fid).unwrap();

        let mem = MatchMemory::new("3-2");
        let obs = BoardObservation {
            stage: "4-1".into(),
            hp: 72,
            gold: 40,
            level: 7,
            board: vec![
                ObservedUnit {
                    name: "Zilean".into(),
                    stars: 2,
                    cost: Some(2),
                    items: vec![],
                },
                ObservedUnit {
                    name: "Camille".into(),
                    stars: 1,
                    cost: Some(4),
                    items: vec![],
                },
            ],
            // `active_traits` intentionally omitted so `render_tft_qwen3_vi` falls back to `packet.synergy.active_traits`
            active_traits: Vec::new(),
            components: vec![
                "B.F. Sword".into(),
                "Recurve Bow".into(),
                "Needlessly Large Rod".into(),
                "Tear of the Goddess".into(),
                "Chain Vest".into(),
                "Giant's Belt".into(),
            ],
            ..Default::default()
        };

        let packet = HarnessEngine::build_grounded_packet(&store, &mem, obs, 3).unwrap();
        assert_eq!(packet.legal_crafts.len(), 15);

        let vi = render_tft_qwen3_vi(&packet);
        assert!(vi.system.contains("TFT Set 20"));
        assert!(vi.user.contains("Tộc/hệ: Chrono 2."));

        let univ = render_universal_grounded(&packet, CoachingLanguage::En);
        assert!(!univ.system.contains("Baron Nashor"));
        assert!(!univ.system.contains("K/DA"));
    }
}
