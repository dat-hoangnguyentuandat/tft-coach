use crate::domain::{
    AugmentEvaluation, BoardObservation, ChampionCatalogEntry, ChampionGlossaryEntry,
    CompCandidate, CompGuide, CraftableSlam, GroundedPacket, ItemGlossaryEntry, ItemMeta,
    ItemRecipe, MatchMemorySnapshot, ShopEvaluation, TempoBenchmark, TempoEvaluation,
};
use crate::mechanics::{
    build_disambiguated_champion_map, evaluate_econ_mechanics, evaluate_survival,
    evaluate_synergies, EconMechanicsReport, SurvivalMode, SurvivalReport,
};
use crate::memory::{parse_stage_ordinal, MatchMemory};
use crate::recipes::normalize_key;
use crate::store::KnowledgeStore;
use anyhow::Result;
use std::collections::{HashMap, HashSet};

/// Named stage-by-stage Top-4 average level & HP reference curve.
/// Provenance tagged per RULE §2 so downstream prompts distinguish reference curve from live lobby reads.
pub fn lookup_tempo_benchmark(stage: &str) -> Option<TempoBenchmark> {
    let (maj, min) = parse_stage_ordinal(stage)?;
    let (lvl, top4_hp, bot4_hp) = match (maj, min) {
        (2, 1) => (4.1, 98.0, 94.0),
        (2, 2) => (4.3, 95.0, 90.0),
        (2, 3) => (4.5, 92.0, 88.0),
        (2, 5) => (4.8, 90.0, 84.0),
        (2, 6) => (5.0, 87.0, 80.0),
        (3, 1) => (5.6, 83.0, 75.0),
        (3, 2) => (6.1, 79.0, 70.0),
        (3, 3) => (6.3, 75.0, 65.0),
        (3, 5) => (6.7, 70.0, 58.0),
        (3, 6) => (6.9, 66.0, 53.0),
        (4, 1) => (7.2, 62.0, 48.0),
        (4, 2) => (7.6, 58.0, 43.0),
        (4, 3) => (7.7, 55.0, 39.0),
        (4, 5) => (7.9, 49.0, 31.0),
        (4, 6) => (8.0, 46.0, 27.0),
        (5, 1) => (8.2, 42.0, 22.0),
        (5, 2) => (8.4, 38.0, 18.0),
        (5, 3) => (8.5, 34.0, 14.0),
        (5, 5) => (8.7, 28.0, 10.0),
        (6, _) => (9.0, 20.0, 6.0),
        (2, _) => (4.6, 91.0, 86.0),
        (3, _) => (6.4, 73.0, 62.0),
        (4, _) => (7.8, 52.0, 35.0),
        (5, _) => (8.5, 33.0, 13.0),
        _ => return None,
    };
    Some(TempoBenchmark {
        stage: stage.to_string(),
        top4_avg_level: lvl,
        top4_avg_hp: top4_hp,
        bot4_avg_hp: Some(bot4_hp),
        provenance: "Ranked-Top4-TempoCurve (Set 19 Baseline)".to_string(),
    })
}

pub fn evaluate_tempo(obs: &BoardObservation) -> Option<TempoEvaluation> {
    if obs.hp <= 0 {
        return None;
    }
    let benchmark = lookup_tempo_benchmark(&obs.stage)?;
    let hp_delta = obs.hp as f32 - benchmark.top4_avg_hp;
    let level_delta = obs.level as f32 - benchmark.top4_avg_level;
    let status = if obs.hp <= 28 || hp_delta <= -18.0 {
        "CRITICAL_ALL_IN"
    } else if hp_delta < -7.0 {
        "BELOW_TEMPO_STABILIZE"
    } else if hp_delta >= 6.0 && level_delta >= -0.2 {
        "AHEAD_OF_TEMPO"
    } else {
        "ON_PACE"
    };
    Some(TempoEvaluation {
        benchmark,
        hp_delta_vs_top4: (hp_delta * 10.0).round() / 10.0,
        level_delta_vs_top4: (level_delta * 10.0).round() / 10.0,
        status: status.to_string(),
    })
}

pub struct HarnessEngine;

impl HarnessEngine {
    pub fn build_grounded_packet(
        store: &KnowledgeStore,
        memory: &MatchMemory,
        raw_obs: BoardObservation,
        top_k: usize,
    ) -> Result<GroundedPacket> {
        let obs = raw_obs.sanitized();
        let mut mem_snap = memory.observe_round(&obs);
        let status = store.status()?;
        let comps = store.list_comps()?;
        let item_metas = store.list_items()?;
        let champions = store.list_champions()?;
        let traits = store.list_traits()?;
        let mechanics_tables = store.load_mechanics_tables()?;
        let recipe_book = store.recipe_book();
        let tempo = evaluate_tempo(&obs);
        let mut warnings = Vec::new();

        if status.patch.is_none() || comps.is_empty() {
            warnings.push(
                "KnowledgeStore has no synced TFTAcademy compositions yet; run `refresh` / `sync` to load live Set comps."
                    .to_string(),
            );
        } else if status.stale {
            warnings.push(
                "Cached TFTAcademy dataset is older than 12h; consider refreshing after hotfixes."
                    .to_string(),
            );
        }

        let craftable_recipes = recipe_book.legal_crafts_from_components(&obs.components);
        let prelim_champions_by_key = build_disambiguated_champion_map(
            &champions,
            &traits,
            &item_metas,
            &craftable_recipes,
            &obs,
            None,
        );
        let prelim_survival =
            evaluate_survival(&obs, tempo.as_ref(), &prelim_champions_by_key, None);

        let mut candidates = rank_compositions(
            &comps,
            &obs,
            &mem_snap,
            &craftable_recipes,
            &item_metas,
            &prelim_champions_by_key,
            prelim_survival.mode,
            top_k.max(1),
        );

        memory.commit_after_ranking(&obs, &candidates);
        mem_snap = memory.snapshot();
        if let Some(locked) = &mem_snap.locked_comp_slug {
            let lk = normalize_key(locked);
            for cand in &mut candidates {
                cand.is_locked_line = cand.slug == *locked || normalize_key(&cand.name) == lk;
            }
        }

        let best_cand = candidates.first();
        let best_comp = best_cand.and_then(|cand| comps.iter().find(|c| c.slug == cand.slug));
        let best_carry = best_cand.map(|c| c.primary_carry.as_str());

        let champions_by_key = build_disambiguated_champion_map(
            &champions,
            &traits,
            &item_metas,
            &craftable_recipes,
            &obs,
            best_comp,
        );

        let survival = evaluate_survival(&obs, tempo.as_ref(), &champions_by_key, best_comp);
        let mut econ_mechanics = evaluate_econ_mechanics(
            &obs,
            &mechanics_tables,
            &champions_by_key,
            best_comp,
            best_carry,
        );
        let synergy = evaluate_synergies(
            &obs,
            &champions,
            &traits,
            &item_metas,
            &craftable_recipes,
            best_comp,
            &econ_mechanics.bench_sellable_for_interest,
        );
        econ_mechanics.bench_sellable_for_interest = synergy.recommended_sell_bench.clone();

        let legal_crafts = solve_legal_crafts(
            &obs,
            best_comp,
            &item_metas,
            &craftable_recipes,
            &champions_by_key,
            &survival,
        );
        let shop_evaluations = evaluate_shop(
            &obs,
            best_comp,
            candidates.get(1),
            &comps,
            &survival,
            &synergy,
        );
        let augment_evaluations = evaluate_augments(store, &obs, best_comp)?;
        let (deterministic_econ_action, deterministic_econ_reason) =
            solve_economy(&obs, best_comp, tempo.as_ref(), &survival, &econ_mechanics);

        let (relevant_champions, relevant_items) = build_pruned_micro_glossary(
            &obs,
            &candidates,
            &legal_crafts,
            &synergy,
            &champions_by_key,
            &item_metas,
        );

        Ok(GroundedPacket {
            patch: status.patch,
            set_number: status.set_number,
            observation: obs,
            tempo,
            survival,
            econ_mechanics,
            synergy,
            memory: mem_snap,
            top_candidates: candidates,
            legal_crafts,
            shop_evaluations,
            augment_evaluations,
            relevant_champions,
            relevant_items,
            deterministic_econ_action,
            deterministic_econ_reason,
            warnings,
        })
    }
}

fn tier_points(tier: &str) -> i32 {
    match tier.trim().to_ascii_uppercase().as_str() {
        "S" => 10,
        "A" => 7,
        "B" => 4,
        "C" => 2,
        _ => 1,
    }
}

fn fit_label(score: i32) -> &'static str {
    match score {
        28.. => "Locked / Excellent Fit",
        19..=27 => "Strong Fit",
        11..=18 => "Flexible / Possible",
        _ => "Low Fit",
    }
}

fn collect_owned_or_craftable_emblem_traits(
    obs: &BoardObservation,
    craftable: &[ItemRecipe],
    item_metas: &[ItemMeta],
) -> HashSet<String> {
    let meta_by_key: HashMap<String, &ItemMeta> = item_metas
        .iter()
        .map(|m| (normalize_key(&m.name), m))
        .collect();
    let mut traits = HashSet::new();

    let extract_trait = |raw: &str| -> Option<String> {
        let ik = normalize_key(raw);
        if let Some(m) = meta_by_key.get(&ik) {
            if let Some(gt) = &m.granted_trait {
                if !gt.trim().is_empty() {
                    return Some(normalize_key(gt));
                }
            }
        }
        if let Some(prefix) = raw
            .trim()
            .strip_suffix(" Emblem")
            .or_else(|| raw.trim().strip_suffix(" Crest"))
            .or_else(|| raw.trim().strip_suffix(" Crown"))
        {
            if !prefix.trim().is_empty() {
                return Some(normalize_key(prefix));
            }
        }
        None
    };

    for u in obs.board.iter().chain(&obs.bench) {
        for it in &u.items {
            if let Some(t) = extract_trait(it) {
                traits.insert(t);
            }
        }
    }
    for it in &obs.completed_items {
        if let Some(t) = extract_trait(it) {
            traits.insert(t);
        }
    }
    for aug in &obs.selected_augments {
        if let Some(t) = extract_trait(aug) {
            traits.insert(t);
        }
    }
    for rec in craftable {
        if rec.is_emblem {
            if let Some(gt) = &rec.granted_trait {
                if !gt.trim().is_empty() {
                    traits.insert(normalize_key(gt));
                    continue;
                }
            }
            if let Some(t) = extract_trait(&rec.result_name) {
                traits.insert(t);
            }
        }
    }
    traits
}

#[allow(clippy::too_many_arguments)]
pub fn rank_compositions(
    comps: &[CompGuide],
    obs: &BoardObservation,
    mem: &MatchMemorySnapshot,
    craftable: &[ItemRecipe],
    item_metas: &[ItemMeta],
    champions_by_key: &HashMap<String, ChampionCatalogEntry>,
    survival_mode: SurvivalMode,
    top_k: usize,
) -> Vec<CompCandidate> {
    let owned_units: Vec<_> = obs.board.iter().chain(&obs.bench).collect();
    let mut owned_max_stars: HashMap<String, u8> = HashMap::new();
    let mut owned_items: HashSet<String> = obs
        .completed_items
        .iter()
        .map(|s| normalize_key(s))
        .collect();

    for u in &owned_units {
        let uk = normalize_key(&u.name);
        let entry = owned_max_stars.entry(uk).or_insert(0);
        if u.stars > *entry {
            *entry = u.stars;
        }
        for it in &u.items {
            owned_items.insert(normalize_key(it));
        }
    }

    let craftable_keys: HashSet<String> = craftable
        .iter()
        .map(|r| normalize_key(&r.result_name))
        .collect();
    let owned_augments: HashSet<String> = obs
        .selected_augments
        .iter()
        .map(|a| normalize_key(a))
        .collect();
    let emblem_trait_keys = collect_owned_or_craftable_emblem_traits(obs, craftable, item_metas);
    let is_early_stage = parse_stage_ordinal(&obs.stage).is_some_and(|(m, _)| m <= 3);

    let contested_set: HashSet<String> = mem
        .contested_comps
        .iter()
        .map(|s| normalize_key(s))
        .collect();
    let lobby_contested_units: HashSet<String> = obs
        .lobby_signals
        .as_ref()
        .map(|ls| ls.contested_units.iter().map(|u| normalize_key(u)).collect())
        .unwrap_or_default();

    let user_lock_key = mem
        .user_locked_comp_slug
        .as_ref()
        .map(|s| normalize_key(s));

    let mut ranked: Vec<CompCandidate> = comps
        .iter()
        .map(|comp| {
            let mut score = tier_points(&comp.tier);
            let mut reasons = Vec::new();

            // Exclude 0-cost summons / non-playable props from playable core expectations
            let lookup_spec_champ = |u: &crate::domain::UnitSpec| -> Option<&ChampionCatalogEntry> {
                let ak = normalize_key(&u.api_name);
                if !ak.is_empty() {
                    if let Some(hit) = champions_by_key.get(&ak) {
                        return Some(hit);
                    }
                }
                champions_by_key.get(&normalize_key(&u.name))
            };

            let playable_core_units: Vec<&crate::domain::UnitSpec> = comp
                .core_units
                .iter()
                .filter(|u| {
                    if u.cost == Some(0) {
                        return false;
                    }
                    if let Some(cat) = lookup_spec_champ(u) {
                        cat.cost > 0 && cat.team_size > 0 && cat.is_playable
                    } else {
                        true
                    }
                })
                .collect();

            let core_keys: HashSet<String> = playable_core_units
                .iter()
                .map(|u| normalize_key(&u.name))
                .collect();
            let early_keys: HashSet<String> = comp
                .early_units
                .iter()
                .map(|u| normalize_key(&u.name))
                .collect();

            let mut unit_pts = 0;
            for u in &owned_units {
                let k = normalize_key(&u.name);
                if core_keys.contains(&k) {
                    unit_pts += 3 + i32::from(u.stars.saturating_sub(1)) * 3;
                } else if is_early_stage && early_keys.contains(&k) {
                    unit_pts += 2 + i32::from(u.stars.saturating_sub(1)) * 2;
                }
            }
            if unit_pts > 0 {
                score += unit_pts.min(20);
                reasons.push(format!("Board/bench overlap (+{} pts)", unit_pts.min(20)));
            }

            // Missing high-cost playable units penalty at low levels (0-cost summons strictly excluded!)
            if obs.level <= 7 && !is_early_stage {
                let missing_legendaries = playable_core_units
                    .iter()
                    .filter(|u| {
                        let uk = normalize_key(&u.name);
                        let cost = u
                            .cost
                            .or_else(|| lookup_spec_champ(u).map(|c| c.cost))
                            .unwrap_or(1);
                        cost >= 5 && !owned_max_stars.contains_key(&uk)
                    })
                    .count() as i32;
                if missing_legendaries >= 2 {
                    let pen = (missing_legendaries - 1) * 3;
                    score -= pen;
                    reasons.push(format!(
                        "Missing {missing_legendaries} unowned 5+-cost units at Lv {} (-{pen})",
                        obs.level
                    ));
                }
            }

            let (primary_carry, carry_bis_items) = comp
                .item_priority
                .first()
                .map(|p| (p.holder.clone(), p.items.clone()))
                .or_else(|| {
                    playable_core_units
                        .first()
                        .map(|u| (u.name.clone(), u.items.clone()))
                })
                .unwrap_or_default();

            let carry_key = normalize_key(&primary_carry);
            if !carry_key.is_empty() {
                if let Some(&stars) = owned_max_stars.get(&carry_key) {
                    if stars >= 2 {
                        score += 11;
                        reasons.push(format!("Owns {stars}★ primary carry {primary_carry} (+11)"));
                    } else if stars == 1 {
                        score += 5;
                        reasons.push(format!("Owns 1★ primary carry {primary_carry} (+5)"));
                    }
                }
            }

            // Owned or craftable Emblem trait match (+12)
            if !emblem_trait_keys.is_empty() {
                let mut trait_member_counts: HashMap<String, usize> = HashMap::new();
                for u in &playable_core_units {
                    let unit_traits: Vec<String> = if !u.traits.is_empty() {
                        u.traits.clone()
                    } else {
                        lookup_spec_champ(u)
                            .map(|c| c.traits.clone())
                            .unwrap_or_default()
                    };
                    for t in unit_traits {
                        *trait_member_counts.entry(normalize_key(&t)).or_default() += 1;
                    }
                }
                let comp_name_norm = normalize_key(&comp.name);
                let matched_emblem = emblem_trait_keys.iter().any(|et| {
                    trait_member_counts.get(et).copied().unwrap_or(0) >= 2
                        || (!et.is_empty() && comp_name_norm.contains(et))
                });
                if matched_emblem {
                    score += 12;
                    reasons.push("Owned/craftable Emblem unlocks vertical line (+12)".to_string());
                }
            }

            let wanted_items: HashSet<String> = comp
                .item_priority
                .iter()
                .flat_map(|p| &p.items)
                .map(|i| normalize_key(i))
                .collect();
            let completed_hits = owned_items.intersection(&wanted_items).count() as i32;
            if completed_hits > 0 {
                score += completed_hits * 5;
                reasons.push(format!("{completed_hits} completed BIS item(s) matched"));
            }
            let craftable_hits = craftable_keys.intersection(&wanted_items).count() as i32;
            if craftable_hits > 0 {
                score += (craftable_hits * 2).min(6);
                reasons.push(format!("{craftable_hits} BIS item(s) craftable from bench"));
            }

            let comp_augs: HashSet<String> =
                comp.augments.iter().map(|a| normalize_key(a)).collect();
            let aug_hits = owned_augments.intersection(&comp_augs).count() as i32;
            if aug_hits > 0 {
                score += aug_hits * 7;
                reasons.push(format!("{aug_hits} comp-specific augment(s) active"));
            }

            let style = comp.playstyle.to_ascii_lowercase();
            let econ_pts = if style.contains("reroll") {
                if obs.level <= 7 && obs.gold >= 30 {
                    4
                } else if obs.level >= 8 {
                    -4
                } else {
                    1
                }
            } else if style.contains("fast 8") || style.contains("fast 9") {
                if obs.gold >= 35 || obs.level >= 8 {
                    4
                } else if obs.hp < 35 && obs.level <= 6 {
                    -4
                } else {
                    1
                }
            } else {
                2
            };
            score += econ_pts;

            // Survival-aware Fast-9 penalty (-12 at Top4EmergencyAllIn when level <= 7)
            if survival_mode == SurvivalMode::Top4EmergencyAllIn
                && obs.level <= 7
                && style.contains("fast 9")
            {
                score -= 12;
                reasons.push(
                    "Top-4 Emergency All-In at Lv <= 7 penalizes unreachable Fast-9 cap (-12)"
                        .to_string(),
                );
            }

            // Pool-size contention penalty
            let comp_slug_norm = normalize_key(&comp.slug);
            let comp_name_norm = normalize_key(&comp.name);
            let is_contested = contested_set.contains(&comp_slug_norm)
                || contested_set.contains(&comp_name_norm)
                || (!carry_key.is_empty() && lobby_contested_units.contains(&carry_key));

            if is_contested {
                let carry_cost = champions_by_key
                    .get(&carry_key)
                    .map(|c| c.cost)
                    .or_else(|| {
                        playable_core_units
                            .iter()
                            .find(|u| normalize_key(&u.name) == carry_key)
                            .and_then(|u| u.cost)
                    })
                    .unwrap_or(4);

                let pen = if style.contains("reroll") {
                    if style.contains("3") || carry_cost == 3 {
                        18
                    } else {
                        14
                    }
                } else if style.contains("fast 9") || carry_cost >= 5 {
                    5
                } else {
                    8
                };
                score -= pen;
                reasons.push(format!(
                    "Contested in lobby: pool-size contention penalty (-{pen})"
                ));
            }

            // Explicit User Lock (+60) vs MatchMemory hysteresis (+8)
            let is_user_locked = user_lock_key
                .as_ref()
                .is_some_and(|uk| *uk == comp_slug_norm || *uk == comp_name_norm);
            let is_auto_locked = !is_user_locked
                && mem.locked_comp_slug.as_deref() == Some(comp.slug.as_str())
                && survival_mode != SurvivalMode::Top4EmergencyAllIn;

            if is_user_locked {
                score += 60;
                reasons.push("Explicit user-locked line (+60)".to_string());
            } else if is_auto_locked {
                score += 8;
                reasons.push("Committed line in MatchMemory (+8 hysteresis)".to_string());
            } else if mem.last_top_comp_slug.as_deref() == Some(comp.slug.as_str()) {
                score += 6;
                reasons.push("Active line continuity (+6 hysteresis)".to_string());
            }

            let mut unit_hexes = std::collections::BTreeMap::new();
            for u in comp.positioning.iter().chain(&comp.core_units) {
                if let Some(idx) = u.board_index {
                    if (0..28).contains(&idx) {
                        let row = (idx / 7) as u8;
                        let col = (idx % 7) as u8;
                        unit_hexes
                            .entry(normalize_key(&u.name))
                            .or_insert((row, col));
                    }
                }
            }

            let frontline_units: Vec<String> = comp
                .positioning
                .iter()
                .filter(|u| u.board_index.is_some_and(|idx| idx < 14))
                .map(|u| u.name.clone())
                .collect();

            let stage_tip = match parse_stage_ordinal(&obs.stage).map(|(m, _)| m) {
                Some(1 | 2) if !comp.stage_2.is_empty() => comp.stage_2.clone(),
                Some(3) if !comp.stage_3.is_empty() => comp.stage_3.clone(),
                _ if !comp.stage_4.is_empty() => comp.stage_4.clone(),
                _ => comp.tips.first().cloned().unwrap_or_default(),
            };

            CompCandidate {
                rank: 0,
                name: comp.name.clone(),
                slug: comp.slug.clone(),
                tier: comp.tier.clone(),
                playstyle: comp.playstyle.clone(),
                fit_label: fit_label(score).to_string(),
                score,
                is_locked_line: is_user_locked || is_auto_locked,
                is_contested,
                core_units: comp.core_units.iter().map(|u| u.name.clone()).collect(),
                early_units: comp.early_units.iter().map(|u| u.name.clone()).collect(),
                primary_carry,
                carry_bis_items,
                frontline_units,
                unit_hexes,
                stage_tip,
                reasons,
                source_url: comp.source_url.clone(),
            }
        })
        .collect();

    ranked.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.name.cmp(&b.name)));
    ranked.truncate(top_k);
    for (idx, cand) in ranked.iter_mut().enumerate() {
        cand.rank = idx + 1;
    }
    ranked
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemRoleAffinity {
    Tank,
    Magic,
    Attack,
    Flex,
}

/// Classifies an item's role affinity strictly from synced 3rd-party `ItemMeta` stats & description.
pub fn infer_item_affinity(item_name: &str, item_meta: Option<&ItemMeta>) -> ItemRoleAffinity {
    let text = if let Some(m) = item_meta {
        format!(
            "{} {} {}",
            m.name.to_ascii_lowercase(),
            m.stats_summary.to_ascii_lowercase(),
            m.description.to_ascii_lowercase()
        )
    } else {
        item_name.to_ascii_lowercase()
    };
    let has_tank = text.contains("armor")
        || text.contains("magic resist")
        || text.contains("max health")
        || text.contains("shield")
        || text.contains("sunfire")
        || text.contains("warmog")
        || text.contains("gargoyle")
        || text.contains("dragon's claw")
        || text.contains("bramble")
        || text.contains("steadfast")
        || text.contains("evenshroud")
        || text.contains("protector's vow")
        || text.contains("spirit visage");
    let has_ap = text.contains("ability power")
        || text.contains("mana")
        || text.contains("blue buff")
        || text.contains("jeweled gauntlet")
        || text.contains("rabadon")
        || text.contains("archangel")
        || text.contains("spear of shojin")
        || text.contains("nashor")
        || text.contains("morellonomicon")
        || text.contains("statikk")
        || text.contains("void staff")
        || text.contains("blighting");
    let has_ad = text.contains("attack damage")
        || text.contains("attack speed")
        || text.contains("infinity edge")
        || text.contains("last whisper")
        || text.contains("deathblade")
        || text.contains("giant slayer")
        || text.contains("kraken")
        || text.contains("guinsoo")
        || text.contains("sterak")
        || text.contains("bloodthirster")
        || text.contains("titan's resolve")
        || text.contains("runaan")
        || text.contains("sniper's focus");

    if has_tank && !has_ap && !has_ad {
        ItemRoleAffinity::Tank
    } else if has_ap && !has_ad {
        ItemRoleAffinity::Magic
    } else if has_ad && !has_ap {
        ItemRoleAffinity::Attack
    } else if has_tank {
        ItemRoleAffinity::Tank
    } else {
        ItemRoleAffinity::Flex
    }
}

/// Scores how well a live board champion fits a given item using 3rd-party `ChampionCatalogEntry`
/// (`recommended_items` + `role`) and `CompGuide` (`item_priority` + `early_units[].items`).
pub fn pick_best_live_holder_for_item(
    item_name: &str,
    item_meta: Option<&ItemMeta>,
    obs: &BoardObservation,
    best_comp: Option<&CompGuide>,
    champions_by_key: &HashMap<String, ChampionCatalogEntry>,
) -> Option<String> {
    let ik = normalize_key(item_name);
    let affinity = infer_item_affinity(item_name, item_meta);

    let comp_intended: HashSet<String> = best_comp
        .map(|c| {
            c.item_priority
                .iter()
                .filter(|p| p.items.iter().any(|it| normalize_key(it) == ik))
                .map(|p| normalize_key(&p.holder))
                .chain(
                    c.early_units
                        .iter()
                        .filter(|u| u.items.iter().any(|it| normalize_key(it) == ik))
                        .map(|u| normalize_key(&u.name)),
                )
                .collect()
        })
        .unwrap_or_default();

    let mut best_choice: Option<(i32, String)> = None;
    for u in obs.board.iter().filter(|u| u.items.len() < 3) {
        let is_anon = u.name.starts_with("Unit_");
        let uk = normalize_key(&u.name);
        let cat = champions_by_key.get(&uk);
        let role_l = cat.map(|c| c.role.to_ascii_lowercase()).unwrap_or_default();

        let mut score: i32 = if is_anon { -40 } else { 10 };
        score += i32::from(u.stars) * 12 + i32::from(u.cost.or_else(|| cat.map(|c| c.cost)).unwrap_or(1)) * 4;

        if comp_intended.contains(&uk) {
            score += 120;
        }
        if cat.is_some_and(|c| c.recommended_items.iter().any(|it| normalize_key(it) == ik)) {
            score += 80;
        }
        match affinity {
            ItemRoleAffinity::Tank => {
                if role_l.contains("tank") {
                    score += 55;
                } else if role_l.contains("fighter") {
                    score += 30;
                } else if role_l.contains("carry") || role_l.contains("caster") || role_l.contains("marksman") {
                    score -= 60;
                }
            }
            ItemRoleAffinity::Magic => {
                if role_l.contains("magic") && (role_l.contains("carry") || role_l.contains("caster") || role_l.contains("fighter")) {
                    score += 55;
                } else if role_l.contains("magic") {
                    score += 20;
                } else if role_l.contains("tank") {
                    score -= 55;
                }
            }
            ItemRoleAffinity::Attack => {
                if role_l.contains("attack") && (role_l.contains("carry") || role_l.contains("fighter") || role_l.contains("specialist") || role_l.contains("marksman")) {
                    score += 55;
                } else if role_l.contains("attack") || role_l.contains("fighter") {
                    score += 25;
                } else if role_l.contains("tank") {
                    score -= 55;
                }
            }
            ItemRoleAffinity::Flex => {
                score += 10;
            }
        }
        if best_choice.as_ref().map(|(bs, _)| score > *bs).unwrap_or(true) {
            best_choice = Some((score, u.name.clone()));
        }
    }
    // Reject strongly mismatched holders (e.g. AP item on pure Tank) unless no better option exists and score >= 0
    best_choice.and_then(|(sc, nm)| (sc >= 0).then_some(nm))
}

/// Ranks Bottom Armory / Anvil choices strictly from 3rd-party TFTAcademy `item_priority`,
/// `ChampionCatalogEntry.recommended_items`, and TFTAcademy `ItemMeta.tier` (`S > A > B > C`).
pub fn pick_best_armory_choice(
    choices: &[String],
    obs: &BoardObservation,
    best_comp: Option<&CompGuide>,
    item_metas: &[ItemMeta],
    champions_by_key: &HashMap<String, ChampionCatalogEntry>,
) -> (usize, String) {
    if choices.is_empty() {
        return (0, "Armory #1".to_string());
    }
    let meta_by_key: HashMap<String, &ItemMeta> = item_metas
        .iter()
        .map(|m| (normalize_key(&m.name), m))
        .collect();
    let comp_items: HashSet<String> = best_comp
        .map(|c| {
            c.item_priority
                .iter()
                .flat_map(|p| p.items.iter())
                .chain(c.early_units.iter().flat_map(|u| u.items.iter()))
                .map(|it| normalize_key(it))
                .collect()
        })
        .unwrap_or_default();
    let board_rec_items: HashSet<String> = obs
        .board
        .iter()
        .filter_map(|u| champions_by_key.get(&normalize_key(&u.name)))
        .flat_map(|c| c.recommended_items.iter())
        .map(|it| normalize_key(it))
        .collect();

    let mut best_idx = 0usize;
    let mut best_score = i32::MIN;
    let mut best_reason = String::new();
    for (idx, name) in choices.iter().enumerate() {
        let ik = normalize_key(name);
        let meta = meta_by_key.get(&ik).copied();
        let mut score = meta.map(|m| tier_points(&m.tier) * 3).unwrap_or(0);
        let mut tag = meta
            .map(|m| format!("tier {}", m.tier))
            .unwrap_or_else(|| "unranked".to_string());
        if comp_items.contains(&ik) {
            score += 100;
            tag = format!("Comp BIS ({tag})");
        } else if board_rec_items.contains(&ik) {
            score += 50;
            tag = format!("Board rec ({tag})");
        }
        if pick_best_live_holder_for_item(name, meta, obs, best_comp, champions_by_key).is_some() {
            score += 15;
        }
        if score > best_score {
            best_score = score;
            best_idx = idx;
            best_reason = format!("{name} [{tag}, score={score}]");
        }
    }
    (best_idx, best_reason)
}

fn solve_legal_crafts(
    obs: &BoardObservation,
    best_comp: Option<&CompGuide>,
    item_metas: &[ItemMeta],
    craftable_recipes: &[ItemRecipe],
    champions_by_key: &HashMap<String, ChampionCatalogEntry>,
    survival: &SurvivalReport,
) -> Vec<CraftableSlam> {
    let meta_map: HashMap<String, &ItemMeta> = item_metas
        .iter()
        .map(|m| (normalize_key(&m.name), m))
        .collect();

    let board_names: HashMap<String, String> = obs
        .board
        .iter()
        .filter(|u| u.items.len() < 3)
        .map(|u| (normalize_key(&u.name), u.name.clone()))
        .collect();

    let emergency_slam = matches!(
        survival.mode,
        SurvivalMode::Top4EmergencyAllIn | SurvivalMode::StabilizeBleed
    );

    let mut slams = Vec::new();

    for rec in craftable_recipes {
        let item_key = normalize_key(&rec.result_name);
        let item_meta = meta_map.get(&item_key).copied();
        let tier = item_meta
            .map(|m| m.tier.clone())
            .filter(|t| t != "Unranked")
            .unwrap_or_else(|| "B".to_string());

        let mut matched_holder: Option<(usize, String)> = None;
        if let Some(comp) = best_comp {
            for (p_idx, prio) in comp.item_priority.iter().enumerate() {
                if prio.items.iter().any(|it| normalize_key(it) == item_key) {
                    matched_holder = Some((p_idx + 1, prio.holder.clone()));
                    break;
                }
            }
            if matched_holder.is_none() {
                for eu in &comp.early_units {
                    if eu.items.iter().any(|it| normalize_key(it) == item_key) {
                        matched_holder = Some((4, eu.name.clone()));
                        break;
                    }
                }
            }
        }

        let role_holder =
            pick_best_live_holder_for_item(&rec.result_name, item_meta, obs, best_comp, champions_by_key);

        let (verdict, holder, rank, why) = if let Some((p_rank, intended)) = matched_holder {
            let live_holder = board_names
                .get(&normalize_key(&intended))
                .cloned()
                .or_else(|| role_holder.clone())
                .unwrap_or_else(|| intended.clone());
            (
                "SLAM_BIS".to_string(),
                live_holder,
                Some(p_rank),
                format!(
                    "Legal craft ({} + {}) matching #{} TFTAcademy BIS priority for {}.",
                    rec.component_a, rec.component_b, p_rank, intended
                ),
            )
        } else if (tier == "S" || tier == "A" || (emergency_slam && tier == "B"))
            && role_holder.is_some()
        {
            (
                "SLAM_TEMPO".to_string(),
                role_holder.unwrap(),
                None,
                format!(
                    "Legal {}-tier role-matched tempo slam ({} + {}) to preserve HP ({}).",
                    tier, rec.component_a, rec.component_b, survival.slam_urgency
                ),
            )
        } else {
            (
                "HOLD_OR_FLEX".to_string(),
                role_holder.unwrap_or_else(|| "Wait for role holder".to_string()),
                None,
                format!(
                    "Legal craft ({} + {}), lower meta/role fit ({}-tier); hold components.",
                    rec.component_a, rec.component_b, tier
                ),
            )
        };

        slams.push(CraftableSlam {
            item_name: rec.result_name.clone(),
            component_a: rec.component_a.clone(),
            component_b: rec.component_b.clone(),
            tier,
            recommended_holder: holder,
            priority_rank: rank,
            verdict,
            why,
            provenance: rec.provenance.clone(),
        });
    }

    slams.sort_by(|a, b| {
        let rank_verdict = |v: &str| match v {
            "SLAM_BIS" => 0,
            "SLAM_TEMPO" => 1,
            _ => 2,
        };
        rank_verdict(&a.verdict)
            .cmp(&rank_verdict(&b.verdict))
            .then_with(|| a.priority_rank.unwrap_or(99).cmp(&b.priority_rank.unwrap_or(99)))
            .then_with(|| a.tier.cmp(&b.tier))
    });
    slams.truncate(32);
    slams
}

fn evaluate_shop(
    obs: &BoardObservation,
    best_comp: Option<&CompGuide>,
    second_cand: Option<&CompCandidate>,
    all_comps: &[CompGuide],
    survival: &SurvivalReport,
    synergy: &crate::mechanics::SynergyReport,
) -> Vec<ShopEvaluation> {
    let mut owned_counts: HashMap<String, usize> = HashMap::new();
    for u in obs.board.iter().chain(&obs.bench) {
        let copies = match u.stars {
            1 => 1,
            2 => 3,
            3 => 9,
            _ => 1,
        };
        *owned_counts.entry(normalize_key(&u.name)).or_default() += copies;
    }

    let core_keys: HashSet<String> = best_comp
        .map(|c| c.core_units.iter().map(|u| normalize_key(&u.name)).collect())
        .unwrap_or_default();
    let early_keys: HashSet<String> = best_comp
        .map(|c| c.early_units.iter().map(|u| normalize_key(&u.name)).collect())
        .unwrap_or_default();
    let second_core: HashSet<String> = second_cand
        .and_then(|cand| all_comps.iter().find(|c| c.slug == cand.slug))
        .map(|c| c.core_units.iter().map(|u| normalize_key(&u.name)).collect())
        .unwrap_or_default();
    let shop_synergy_hits: HashMap<String, String> = synergy
        .one_off_breakpoints
        .iter()
        .filter(|bp| bp.available_now.as_deref() == Some("SHOP"))
        .filter_map(|bp| {
            bp.suggested_unit.as_ref().map(|u| {
                (
                    normalize_key(u),
                    format!("{} {}/{}", bp.trait_name, bp.next_breakpoint, bp.next_breakpoint),
                )
            })
        })
        .collect();

    let mut remaining_gold = obs.gold;

    obs.shop
        .iter()
        .filter(|card| !card.name.starts_with("TFT_Flex_"))
        .map(|card| {
            let key = normalize_key(&card.name);
            let owned = owned_counts.get(&key).copied().unwrap_or(0);
            let cost = card.cost.unwrap_or(1) as i32;
            let affordable = remaining_gold >= cost;
            let upgrades_star = owned == 2 || owned == 5 || owned == 8;

            let is_reroll_comp = best_comp
                .is_some_and(|c| c.playstyle.to_ascii_lowercase().contains("reroll"));
            let already_maxed = owned >= 9 || (!is_reroll_comp && owned >= 3 && cost <= 3);

            let (verdict, reason) = if !affordable {
                (
                    "SKIP",
                    format!(
                        "Insufficient remaining gold ({}g < {}g cost).",
                        remaining_gold, cost
                    ),
                )
            } else if already_maxed {
                (
                    "SKIP",
                    "Already upgraded (2★/3★ cap reached for this comp); save gold & bench slots for core carries.".to_string(),
                )
            } else if upgrades_star
                && (core_keys.contains(&key)
                    || early_keys.contains(&key)
                    || best_comp.is_none()
                    || survival.mode == SurvivalMode::Top4EmergencyAllIn)
            {
                remaining_gold -= cost;
                (
                    "BUY",
                    "Immediate star upgrade (2★/3★ breakpoint) for active board/plan.".to_string(),
                )
            } else if core_keys.contains(&key) {
                remaining_gold -= cost;
                (
                    "BUY",
                    "Core champion in #1 target composition.".to_string(),
                )
            } else if let Some(bp_label) = shop_synergy_hits.get(&key) {
                if synergy.open_team_slots > 0 || survival.mode == SurvivalMode::Top4EmergencyAllIn
                {
                    remaining_gold -= cost;
                    (
                        "BUY",
                        format!("Activates +1 trait breakpoint ({bp_label}) immediately."),
                    )
                } else {
                    (
                        "HOLD",
                        format!("Optional +1 trait breakpoint unit ({bp_label})."),
                    )
                }
            } else if owned >= 1 && (early_keys.contains(&key) || best_comp.is_none()) {
                (
                    "HOLD",
                    "Builds a pair on early/transition holder without hard-committing.".to_string(),
                )
            } else if early_keys.contains(&key) || second_core.contains(&key) {
                let breaks_interest = (remaining_gold / 10) > ((remaining_gold - cost) / 10);
                if breaks_interest && remaining_gold <= 50 {
                    (
                        "SKIP",
                        "Transition/pivot unit, but buying breaks 10g interest threshold."
                            .to_string(),
                    )
                } else {
                    (
                        "HOLD",
                        "Optional transition or #2 flex-line unit if bench space permits."
                            .to_string(),
                    )
                }
            } else {
                (
                    "SKIP",
                    "Outside target compositions; save gold for interest breakpoints.".to_string(),
                )
            };

            ShopEvaluation {
                slot: card.slot,
                name: card.name.clone(),
                cost: card.cost,
                owned_copies: owned,
                verdict: verdict.to_string(),
                reason,
            }
        })
        .collect()
}

fn evaluate_augments(
    store: &KnowledgeStore,
    obs: &BoardObservation,
    best_comp: Option<&CompGuide>,
) -> Result<Vec<AugmentEvaluation>> {
    if obs.augment_choices.is_empty() {
        return Ok(Vec::new());
    }
    let stage_filter = if ["2-1", "3-2", "4-2"].contains(&obs.stage.as_str()) {
        obs.stage.as_str()
    } else {
        "All"
    };
    let stage_list = store.list_augments(Some(stage_filter))?;
    let all_list = if stage_filter != "All" {
        store.list_augments(Some("All"))?
    } else {
        Vec::new()
    };

    let mut global_map: HashMap<String, crate::domain::AugmentMeta> = HashMap::new();
    for a in all_list.into_iter().chain(stage_list) {
        global_map.insert(normalize_key(&a.name), a.clone());
        if !a.name_vi.is_empty() {
            global_map.insert(normalize_key(&a.name_vi), a);
        }
    }

    let comp_augs: HashSet<String> = best_comp
        .map(|c| c.augments.iter().map(|a| normalize_key(a)).collect())
        .unwrap_or_default();

    let mut evals: Vec<(i32, AugmentEvaluation)> = obs
        .augment_choices
        .iter()
        .enumerate()
        .map(|(idx, choice)| {
            let key = normalize_key(choice);
            let is_comp = comp_augs.contains(&key);
            let generic = global_map.get(&key);
            let tier_opt = generic
                .map(|g| g.tier.clone())
                .filter(|t| t != "Unranked");
            let description = generic.map(|g| g.description.clone()).unwrap_or_default();
            let score = (if is_comp { 100 } else { 0 })
                + tier_opt.as_deref().map(tier_points).unwrap_or(0);
            let verdict = if is_comp || tier_opt.as_deref() == Some("S") {
                "BEST"
            } else if score >= 4 {
                "ALTERNATIVE"
            } else {
                "AVOID"
            };
            let reason = if is_comp {
                format!(
                    "Comp-specific TFTAcademy augment for {} (global tier: {}).",
                    best_comp
                        .map(|c| c.name.as_str())
                        .unwrap_or("target line"),
                    tier_opt.as_deref().unwrap_or("unlisted")
                )
            } else if let Some(g) = generic {
                format!("Global {}-tier augment at stage {}.", g.tier, g.stage)
            } else {
                "Unlisted in current TFTAcademy cache; evaluate combat/econ value directly."
                    .to_string()
            };
            (
                score,
                AugmentEvaluation {
                    index: idx + 1,
                    name: generic
                        .map(|g| g.name.clone())
                        .unwrap_or_else(|| choice.clone()),
                    verdict: verdict.to_string(),
                    tier: tier_opt,
                    is_comp_specific: is_comp,
                    description,
                    reason,
                },
            )
        })
        .collect();

    evals.sort_by(|a, b| b.0.cmp(&a.0));
    Ok(evals.into_iter().map(|(_, e)| e).collect())
}

fn solve_economy(
    obs: &BoardObservation,
    best_comp: Option<&CompGuide>,
    tempo: Option<&TempoEvaluation>,
    survival: &SurvivalReport,
    econ: &EconMechanicsReport,
) -> (String, String) {
    if survival.mode == SurvivalMode::Top4EmergencyAllIn {
        if let Some(gold_to_lvl) = econ.gold_to_next_level {
            if gold_to_lvl <= 12 && obs.gold >= gold_to_lvl + 12 {
                return (
                    "LEVEL".to_string(),
                    format!(
                        "Emergency survival ({} HP): spend {}g to hit Lv {} immediately, then roll remaining {}g to 0g!",
                        obs.hp,
                        gold_to_lvl,
                        obs.level + 1,
                        obs.gold - gold_to_lvl
                    ),
                );
            }
        }
        return (
            "HARD_ROLL".to_string(),
            format!(
                "Critical Top-4 emergency ({} HP, ~{:.1} lives): roll down to 0g floor right now to 2★ frontline & carry.",
                obs.hp, survival.estimated_lives_left
            ),
        );
    }

    // Free rerolls (`Đổi lại • 0`) cost 0g — always spend them FIRST in prep before any reroll/save branch!
    if obs.free_rerolls.unwrap_or(0) > 0 && obs.screen_phase.as_deref() != Some("combat") {
        return (
            "SLOW_ROLL".to_string(),
            format!(
                "Spend free reroll ({} free left, 0g cost) to hit 2★ upgrades & core units without touching interest.",
                obs.free_rerolls.unwrap_or(1)
            ),
        );
    }

    let style = best_comp
        .map(|c| c.playstyle.to_ascii_lowercase())
        .unwrap_or_default();

    if style.contains("reroll") {
        let target_lvl = if style.contains("1-cost") || style.contains("1 cost") {
            5
        } else if style.contains("2-cost") || style.contains("2 cost") {
            6
        } else {
            7
        };
        if survival.mode == SurvivalMode::StabilizeBleed
            && obs.level == target_lvl
            && obs.gold >= 24
        {
            return (
                "HARD_ROLL".to_string(),
                format!(
                    "Bleeding HP ({}) on Lv {target_lvl} reroll line; roll down to {}g floor to stabilize 2★/3★ upgrades.",
                    obs.hp, survival.recommended_gold_floor
                ),
            );
        }
        if obs.level == target_lvl && obs.gold >= 50 {
            return (
                "SLOW_ROLL".to_string(),
                format!(
                    "At optimal reroll level {target_lvl} with {}g; slow-roll excess gold above 50g for 3★ core.",
                    obs.gold
                ),
            );
        } else if obs.level < target_lvl && obs.gold >= 50 {
            return (
                "LEVEL".to_string(),
                format!(
                    "Push excess interest gold toward reroll level {target_lvl} while holding 50g bank."
                ),
            );
        }
        return (
            "SAVE / ECO".to_string(),
            format!(
                "Rebuild economy to 50g interest cap for level {target_lvl} reroll window (currently {}g).",
                obs.gold
            ),
        );
    }

    let behind_level = tempo.is_some_and(|t| t.level_delta_vs_top4 <= -0.7);
    let gold_to_lvl = econ.gold_to_next_level.unwrap_or(99);
    let stage_ord = parse_stage_ordinal(&obs.stage).unwrap_or((1, 1));
    let board_two_star_count = obs.board.iter().filter(|u| u.stars >= 2).count();

    // Early 1-click level spike (e.g. Stage 1-5..1-7 at Lv3 4/6 XP with 14g+ -> hit Lv4 keeping 10g+ interest)
    if obs.level == 3 && gold_to_lvl <= 4 && obs.gold >= 14 && stage_ord >= (1, 5) {
        return (
            "LEVEL".to_string(),
            format!(
                "1-click Level 4 spike ({}g -> {}g bank, preserves 10g+ interest & adds 4th board unit).",
                obs.gold,
                obs.gold - 4
            ),
        );
    }
    if obs.stage == "2-1" && obs.level < 4 && obs.gold >= 4 {
        return (
            "LEVEL".to_string(),
            "Standard Stage 2-1 tempo: level to 4 for win streak / stronger board.".to_string(),
        );
    }
    // Progressive Challenger PvP tempo leveling (2-1 Lv4, 2-5 Lv5, 3-2 Lv6, 4-1 Lv7, 4-2 Lv8, 5-1+ Lv9)
    // plus Tocker's Trials 10-round stage support (1-7..1-10 -> Lv5/6, 2-8..2-10 -> Lv7/8).
    if (obs.stage == "2-1" && obs.level < 4 && obs.gold >= 4)
        || (obs.stage == "2-5" && obs.level < 5 && obs.gold >= 8)
        || (stage_ord >= (2, 5) && obs.level < 5 && obs.gold >= 24)
        || (obs.stage == "3-2" && obs.level < 6 && obs.gold >= 16)
        || (stage_ord >= (3, 2) && obs.level < 6 && obs.gold >= 30)
        || (stage_ord >= (3, 5) && obs.level < 7 && obs.gold >= 36)
        || (obs.stage == "4-1" && obs.level < 7 && obs.gold >= 24)
        || (stage_ord >= (4, 1) && obs.level < 7 && obs.gold >= 32)
        || (obs.stage == "4-2" && obs.level < 8 && obs.gold >= 32)
        || (stage_ord >= (4, 2) && obs.level < 8 && obs.gold >= 40)
        || (stage_ord >= (5, 1) && obs.level < 9 && obs.gold >= 50)
        || (stage_ord.0 == 1 && stage_ord.1 >= 7 && obs.level < 5 && obs.gold >= 24)
        || (stage_ord.0 == 1 && stage_ord.1 >= 10 && obs.level < 6 && obs.gold >= 34)
        || (stage_ord.0 == 2 && stage_ord.1 >= 8 && obs.level < 7 && obs.gold >= 40)
        || (stage_ord.0 == 2 && stage_ord.1 >= 10 && obs.level < 8 && obs.gold >= 44)
        || (behind_level && obs.gold >= 50 && obs.level < 8)
        || (obs.gold >= 54 && obs.level < 8)
    {
        return (
            "LEVEL".to_string(),
            format!(
                "Standard Challenger leveling window at {} (Lv {}, {}g) to push power-spike level while protecting interest.",
                obs.stage, obs.level, obs.gold
            ),
        );
    }
    // PvP Stage 4-2+ Lv8 roll-down & Boss/mid-game stabilization roll:
    // Hit 2★ 4-cost carries & frontline at Lv8 (or stabilize at Lv6/7 when bleeding HP) to lock Top 4!
    if (obs.level >= 8 && obs.gold >= 24 && board_two_star_count < 4)
        || (stage_ord >= (4, 2) && obs.level >= 7 && obs.gold >= 30 && board_two_star_count < 3)
        || (stage_ord.1 == 10 && obs.level >= 6 && obs.gold >= 20)
        || (stage_ord.1 == 10 && obs.level >= 5 && obs.gold >= 30 && board_two_star_count < 3)
        || (obs.level >= 7 && obs.gold >= 52 && board_two_star_count < 4)
    {
        return (
            "SLOW_ROLL".to_string(),
            format!(
                "Stabilize board upgrades at {} (Lv {}, {}g, {}x 2★) to hit 2★ frontline & carry for Top 4.",
                obs.stage, obs.level, obs.gold, board_two_star_count
            ),
        );
    }
    if survival.mode == SurvivalMode::StabilizeBleed && obs.level >= 7 && obs.gold >= 24 {
        return (
            "HARD_ROLL".to_string(),
            format!(
                "HP ({}) is bleeding; roll down to {}g floor at Lv {} to hit 2★ frontline/carry upgrades.",
                obs.hp, survival.recommended_gold_floor, obs.level
            ),
        );
    }
    (
        "SAVE / ECO".to_string(),
        format!(
            "Hold 10g interest thresholds ({}g bank) toward next power-spike level.",
            obs.gold
        ),
    )
}

fn truncate_clean(s: &str, max_chars: usize) -> String {
    let one_line = s.replace('\n', " ");
    let trimmed = one_line.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let prefix: String = trimmed.chars().take(max_chars).collect();
    format!("{prefix}...")
}

fn build_pruned_micro_glossary(
    obs: &BoardObservation,
    candidates: &[CompCandidate],
    legal_crafts: &[CraftableSlam],
    synergy: &crate::mechanics::SynergyReport,
    champions_by_key: &HashMap<String, ChampionCatalogEntry>,
    item_metas: &[ItemMeta],
) -> (Vec<ChampionGlossaryEntry>, Vec<ItemGlossaryEntry>) {
    let mut champ_keys: Vec<String> = Vec::new();
    let mut push_champ = |name: &str| {
        let k = normalize_key(name);
        if !k.is_empty() && !champ_keys.contains(&k) {
            champ_keys.push(k);
        }
    };

    for u in obs.board.iter().chain(&obs.bench) {
        push_champ(&u.name);
    }
    for card in &obs.shop {
        push_champ(&card.name);
    }
    for c in &obs.carousel_choices {
        push_champ(&c.champion);
    }
    for bp in &synergy.one_off_breakpoints {
        if let Some(u) = &bp.suggested_unit {
            push_champ(u);
        }
    }
    for cand in candidates.iter().take(2) {
        for u in &cand.core_units {
            push_champ(u);
        }
    }

    let mut relevant_champions = Vec::new();
    for ck in champ_keys.into_iter().take(24) {
        if let Some(cat) = champions_by_key.get(&ck) {
            let summary = if cat.ability_name.is_empty() {
                truncate_clean(&cat.ability_desc, 160)
            } else {
                format!(
                    "{}: {}",
                    cat.ability_name,
                    truncate_clean(&cat.ability_desc, 145)
                )
            };
            relevant_champions.push(ChampionGlossaryEntry {
                name: cat.name.clone(),
                cost: cat.cost,
                team_size: cat.team_size,
                role: cat.role.clone(),
                traits: cat.traits.clone(),
                ability_summary: summary,
                unlock_condition: cat.unlock_condition.clone(),
                recommended_items: cat.recommended_items.clone(),
            });
        }
    }

    let items_by_key: HashMap<String, &ItemMeta> = item_metas
        .iter()
        .map(|m| (normalize_key(&m.name), m))
        .collect();

    let mut item_keys: Vec<String> = Vec::new();
    let mut push_item = |name: &str| {
        let k = normalize_key(name);
        if !k.is_empty() && !item_keys.contains(&k) {
            item_keys.push(k);
        }
    };

    for sl in legal_crafts.iter().take(10) {
        push_item(&sl.item_name);
    }
    for it in obs.completed_items.iter().chain(&obs.armory_choices) {
        push_item(it);
    }
    for u in obs.board.iter().chain(&obs.bench) {
        for it in &u.items {
            push_item(it);
        }
    }
    for cand in candidates.iter().take(2) {
        for it in &cand.carry_bis_items {
            push_item(it);
        }
    }

    let mut relevant_items = Vec::new();
    for ik in item_keys.into_iter().take(20) {
        if let Some(meta) = items_by_key.get(&ik) {
            relevant_items.push(ItemGlossaryEntry {
                name: meta.name.clone(),
                item_type: meta.item_type.clone(),
                tier: meta.tier.clone(),
                components: meta.components.clone(),
                stats_summary: meta.stats_summary.clone(),
                description: truncate_clean(&meta.description, 160),
                granted_trait: meta.granted_trait.clone(),
            });
        }
    }

    (relevant_champions, relevant_items)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{CoachingLanguage, ItemHolderPlan, ObservedUnit, UnitSpec};

    #[test]
    fn contention_penalty_pivots_away_from_contested_3cost_reroll_and_user_lock_overrides() {
        let ekko_reroll = CompGuide {
            name: "True Damage Ekko Reroll".into(),
            slug: "true-damage-ekko".into(),
            tier: "S".into(),
            playstyle: "3-Cost Reroll".into(),
            core_units: vec![
                UnitSpec {
                    api_name: "DA_Ekko19".into(),
                    name: "Ekko".into(),
                    stars: 3,
                    cost: Some(3),
                    traits: vec!["True Damage".into(), "Renegade".into()],
                    ..Default::default()
                },
                // 0-cost summon should never incur missing-unit penalty
                UnitSpec {
                    api_name: "DA_Tibbers19".into(),
                    name: "Tibbers".into(),
                    stars: 1,
                    cost: Some(0),
                    ..Default::default()
                },
            ],
            item_priority: vec![ItemHolderPlan {
                holder: "Ekko".into(),
                holder_api_name: "DA_Ekko19".into(),
                items: vec!["Spirit Visage".into()],
            }],
            ..Default::default()
        };

        let kda_fast8 = CompGuide {
            name: "K/DA Ahri Fast 8".into(),
            slug: "kda-ahri".into(),
            tier: "S".into(),
            playstyle: "Fast 8".into(),
            core_units: vec![
                UnitSpec {
                    api_name: "DA_19_Ahri".into(),
                    name: "Ahri".into(),
                    stars: 2,
                    cost: Some(4),
                    traits: vec!["K/DA".into(), "Arcanist".into()],
                    ..Default::default()
                },
                UnitSpec {
                    api_name: "DA_Seraphine19".into(),
                    name: "Seraphine".into(),
                    stars: 2,
                    cost: Some(2),
                    traits: vec!["K/DA".into(), "Arcanist".into()],
                    ..Default::default()
                },
            ],
            item_priority: vec![ItemHolderPlan {
                holder: "Ahri".into(),
                holder_api_name: "DA_19_Ahri".into(),
                items: vec!["Blue Buff".into()],
            }],
            ..Default::default()
        };

        let comps = vec![ekko_reroll, kda_fast8];
        let obs = BoardObservation {
            stage: "3-5".into(),
            hp: 70,
            gold: 40,
            level: 7,
            board: vec![ObservedUnit {
                name: "Ekko".into(),
                stars: 1,
                cost: Some(3),
                items: vec![],
            }],
            ..Default::default()
        };

        // 1) Uncontested: owning 1★ primary carry Ekko (+5 +3 overlap) puts Ekko Reroll #1
        let base_mem = MatchMemorySnapshot::default();
        let ranked_uncontested = rank_compositions(
            &comps,
            &obs,
            &base_mem,
            &[],
            &[],
            &HashMap::new(),
            SurvivalMode::StandardTempo,
            2,
        );
        assert_eq!(ranked_uncontested[0].slug, "true-damage-ekko");

        // 2) Mark Ekko 3-cost reroll contested (-18 penalty) -> pivots cleanly to K/DA Ahri!
        let contested_mem = MatchMemorySnapshot {
            contested_comps: vec!["true-damage-ekko".into()],
            coaching_language: CoachingLanguage::Vi,
            ..Default::default()
        };
        let ranked_contested = rank_compositions(
            &comps,
            &obs,
            &contested_mem,
            &[],
            &[],
            &HashMap::new(),
            SurvivalMode::StandardTempo,
            2,
        );
        assert_eq!(ranked_contested[0].slug, "kda-ahri");
        assert!(ranked_contested[1].is_contested);

        // 3) Explicit user lock (+60) forces locked line to #1 with `is_locked_line = true`
        let locked_mem = MatchMemorySnapshot {
            user_locked_comp_slug: Some("true-damage-ekko".into()),
            ..Default::default()
        };
        let ranked_locked = rank_compositions(
            &comps,
            &obs,
            &locked_mem,
            &[],
            &[],
            &HashMap::new(),
            SurvivalMode::StandardTempo,
            2,
        );
        assert_eq!(ranked_locked[0].slug, "true-damage-ekko");
        assert!(ranked_locked[0].is_locked_line);
        assert!(ranked_locked[0].score >= 70);
    }

    #[test]
    fn grounded_packet_retains_all_15_legal_crafts_on_6_component_bench_and_syncs_sell_bench() {
        let dir = tempfile::tempdir().unwrap();
        let store = KnowledgeStore::open(dir.path().join("engine_test.db")).unwrap();
        let mem = MatchMemory::new("3-2");

        let obs = BoardObservation {
            stage: "4-1".into(),
            hp: 64,
            gold: 27,
            level: 5,
            max_team_size: Some(2),
            board: vec![ObservedUnit {
                name: "Evelynn".into(),
                stars: 2,
                cost: Some(1),
                items: vec![],
            }],
            bench: vec![
                // Highest utility bench unit fills open team slot via `recommended_board_in`
                ObservedUnit {
                    name: "Ekko".into(),
                    stars: 2,
                    cost: Some(3),
                    items: vec![],
                },
                // Remaining bench units (2g + 1g = 3g) hit 30g interest breakpoint
                ObservedUnit {
                    name: "Seraphine".into(),
                    stars: 1,
                    cost: Some(2),
                    items: vec![],
                },
                ObservedUnit {
                    name: "Neeko".into(),
                    stars: 1,
                    cost: Some(1),
                    items: vec![],
                },
            ],
            // 6 distinct components -> C(6, 2) = 15 distinct legal 2-component crafts including Giant Slayer!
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
        assert!(packet
            .legal_crafts
            .iter()
            .any(|c| c.item_name == "Giant Slayer"));

        assert_eq!(packet.synergy.recommended_board_in, vec!["Ekko".to_string()]);
        assert_eq!(
            packet.synergy.recommended_sell_bench,
            vec!["Seraphine".to_string(), "Neeko".to_string()]
        );
        assert_eq!(
            packet.econ_mechanics.bench_sellable_for_interest,
            packet.synergy.recommended_sell_bench
        );
    }

    #[test]
    fn third_party_item_holder_armory_and_free_reroll_econ_work() {
        let mut champs: HashMap<String, ChampionCatalogEntry> = HashMap::new();
        champs.insert(
            "elise".into(),
            ChampionCatalogEntry {
                name: "Elise".into(),
                cost: 1,
                role: "Magic Tank".into(),
                recommended_items: vec!["Sunfire Cape".into(), "Warmog's Armor".into()],
                ..Default::default()
            },
        );
        champs.insert(
            "ahri".into(),
            ChampionCatalogEntry {
                name: "Ahri".into(),
                cost: 4,
                role: "Magic Carry".into(),
                recommended_items: vec!["Jeweled Gauntlet".into(), "Blue Buff".into()],
                ..Default::default()
            },
        );

        let sunfire_meta = ItemMeta {
            name: "Sunfire Cape".into(),
            tier: "A".into(),
            stats_summary: "+20 Armor +150 Max Health".into(),
            ..Default::default()
        };
        let jg_meta = ItemMeta {
            name: "Jeweled Gauntlet".into(),
            tier: "S".into(),
            stats_summary: "+35 Ability Power +35% Crit".into(),
            ..Default::default()
        };
        let weak_meta = ItemMeta {
            name: "Locket".into(),
            tier: "C".into(),
            stats_summary: "+10 Armor".into(),
            ..Default::default()
        };

        let obs = BoardObservation {
            stage: "2-5".into(),
            hp: 94,
            gold: 16,
            level: 4,
            free_rerolls: Some(3),
            board: vec![
                ObservedUnit {
                    name: "Elise".into(),
                    stars: 2,
                    cost: Some(1),
                    items: vec![],
                },
                ObservedUnit {
                    name: "Ahri".into(),
                    stars: 1,
                    cost: Some(4),
                    items: vec![],
                },
            ],
            ..Default::default()
        };

        // Tank item MUST go on Elise (Magic Tank), AP item MUST go on Ahri (Magic Carry)!
        assert_eq!(
            pick_best_live_holder_for_item("Sunfire Cape", Some(&sunfire_meta), &obs, None, &champs)
                .as_deref(),
            Some("Elise")
        );
        assert_eq!(
            pick_best_live_holder_for_item("Jeweled Gauntlet", Some(&jg_meta), &obs, None, &champs)
                .as_deref(),
            Some("Ahri")
        );

        // Armory MUST pick S-tier / Board-recommended Jeweled Gauntlet over C-tier Locket!
        let (idx, reason) = pick_best_armory_choice(
            &["Locket".into(), "Jeweled Gauntlet".into()],
            &obs,
            None,
            &[sunfire_meta, jg_meta, weak_meta],
            &champs,
        );
        assert_eq!(idx, 1, "Expected Jeweled Gauntlet (#2), got: {reason}");

        // Free rerolls > 0 MUST trigger 0g SLOW_ROLL before spending gold on leveling!
        let (econ_action, _) = solve_economy(
            &obs,
            None,
            None,
            &crate::mechanics::SurvivalReport::default(),
            &crate::mechanics::EconMechanicsReport {
                gold_to_next_level: Some(4),
                ..Default::default()
            },
        );
        assert_eq!(econ_action, "SLOW_ROLL");
    }
}
