use crate::domain::{
    BoardObservation, ChampionCatalogEntry, CoachingLanguage, CompGuide, ItemMeta, ItemRecipe,
    ObservedUnit, TempoEvaluation, TraitCatalogEntry,
};
use crate::memory::parse_stage_ordinal;
use crate::recipes::normalize_key;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PoolBucket {
    pub cost: u8,
    pub copies_per_champion: u32,
    pub distinct_champions: u32,
}

/// Authoritative Set mechanics tables (synced live from TFTAcademy `/api/tables/*`,
/// with verified Set 19 baseline defaults when offline).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SetMechanicsTables {
    pub set_number: i64,
    pub provenance: String,
    /// Level (1..=11) -> [1-cost%, 2-cost%, 3-cost%, 4-cost%, 5-cost%]
    pub shop_odds_by_level: BTreeMap<u8, [u8; 5]>,
    /// Target Level (2..=10) -> XP required from `level - 1` to reach `level`
    pub xp_to_reach_level: BTreeMap<u8, i32>,
    /// Cost tier (`1, 2, 3, 4, 5, 7`) -> bag copies & distinct champion count
    pub pool_by_cost: BTreeMap<u8, PoolBucket>,
}

impl Default for SetMechanicsTables {
    fn default() -> Self {
        Self::verified_set19_baseline()
    }
}

impl SetMechanicsTables {
    pub fn verified_set19_baseline() -> Self {
        let mut shop_odds_by_level = BTreeMap::new();
        shop_odds_by_level.insert(1, [100, 0, 0, 0, 0]);
        shop_odds_by_level.insert(2, [100, 0, 0, 0, 0]);
        shop_odds_by_level.insert(3, [75, 25, 0, 0, 0]);
        shop_odds_by_level.insert(4, [55, 30, 15, 0, 0]);
        shop_odds_by_level.insert(5, [45, 33, 20, 2, 0]);
        shop_odds_by_level.insert(6, [30, 40, 25, 5, 0]);
        shop_odds_by_level.insert(7, [16, 30, 43, 10, 1]);
        shop_odds_by_level.insert(8, [15, 20, 32, 30, 3]);
        shop_odds_by_level.insert(9, [10, 17, 25, 33, 15]);
        shop_odds_by_level.insert(10, [5, 10, 20, 40, 25]);
        shop_odds_by_level.insert(11, [1, 2, 12, 50, 35]);

        let mut xp_to_reach_level = BTreeMap::new();
        xp_to_reach_level.insert(2, 2);
        xp_to_reach_level.insert(3, 2);
        xp_to_reach_level.insert(4, 6);
        xp_to_reach_level.insert(5, 10);
        xp_to_reach_level.insert(6, 20);
        xp_to_reach_level.insert(7, 36);
        xp_to_reach_level.insert(8, 60);
        xp_to_reach_level.insert(9, 68);
        xp_to_reach_level.insert(10, 68);

        let mut pool_by_cost = BTreeMap::new();
        pool_by_cost.insert(
            1,
            PoolBucket {
                cost: 1,
                copies_per_champion: 30,
                distinct_champions: 15,
            },
        );
        pool_by_cost.insert(
            2,
            PoolBucket {
                cost: 2,
                copies_per_champion: 25,
                distinct_champions: 18,
            },
        );
        pool_by_cost.insert(
            3,
            PoolBucket {
                cost: 3,
                copies_per_champion: 18,
                distinct_champions: 16,
            },
        );
        pool_by_cost.insert(
            4,
            PoolBucket {
                cost: 4,
                copies_per_champion: 10,
                distinct_champions: 22,
            },
        );
        pool_by_cost.insert(
            5,
            PoolBucket {
                cost: 5,
                copies_per_champion: 9,
                distinct_champions: 19,
            },
        );
        pool_by_cost.insert(
            7,
            PoolBucket {
                cost: 7,
                copies_per_champion: 9,
                distinct_champions: 4,
            },
        );

        Self {
            set_number: 19,
            provenance: "TFTAcademy-VerifiedTables (Set 19 Baseline)".to_string(),
            shop_odds_by_level,
            xp_to_reach_level,
            pool_by_cost,
        }
    }

    pub fn odds_for_level(&self, level: u8) -> [u8; 5] {
        let clamped = level.clamp(1, 11);
        self.shop_odds_by_level
            .get(&clamped)
            .copied()
            .unwrap_or([15, 20, 32, 30, 3])
    }

    pub fn xp_needed_from_current_level(&self, current_level: u8) -> Option<i32> {
        let next_level = current_level.checked_add(1)?;
        self.xp_to_reach_level.get(&next_level).copied()
    }

    pub fn bag_size_for_cost(&self, cost: u8) -> u32 {
        if cost == 0 {
            return 0;
        }
        self.pool_by_cost
            .get(&cost)
            .map(|b| b.copies_per_champion)
            .unwrap_or(match cost {
                1 => 30,
                2 => 25,
                3 => 18,
                4 => 10,
                _ => 9,
            })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct EconMechanicsReport {
    pub current_level_odds: [u8; 5],
    pub next_level_odds: Option<[u8; 5]>,
    pub xp_remaining: Option<i32>,
    pub gold_to_next_level: Option<i32>,
    pub can_level_this_turn: bool,
    pub gold_after_level: Option<i32>,
    pub interest_now: i32,
    pub gold_to_next_interest_breakpoint: i32,
    pub bench_sellable_for_interest: Vec<String>,
    pub carry_hit_prob_per_roll_now_pct: Option<f32>,
    pub carry_hit_prob_per_roll_next_lvl_pct: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SynergyBreakpoint {
    pub trait_name: String,
    pub trait_api_name: String,
    pub current: u8,
    pub next_breakpoint: u8,
    pub suggested_unit: Option<String>,
    pub suggested_unit_api_name: Option<String>,
    pub available_now: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ActiveTraitCount {
    pub trait_name: String,
    pub trait_api_name: String,
    pub count: u8,
    pub active_breakpoint: Option<u8>,
    pub next_breakpoint: Option<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SynergyReport {
    pub used_team_slots: u8,
    pub max_team_slots: u8,
    pub open_team_slots: i32,
    pub active_traits: Vec<ActiveTraitCount>,
    pub one_off_breakpoints: Vec<SynergyBreakpoint>,
    pub recommended_board_in: Vec<String>,
    pub recommended_board_out: Vec<String>,
    pub recommended_sell_bench: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SurvivalMode {
    WinOutCap,
    StandardTempo,
    StabilizeBleed,
    Top4EmergencyAllIn,
}

impl Default for SurvivalMode {
    fn default() -> Self {
        Self::StandardTempo
    }
}

impl SurvivalMode {
    pub fn wire_code(&self) -> &'static str {
        match self {
            Self::Top4EmergencyAllIn => "TOP4_EMERGENCY_ALL_IN",
            Self::StabilizeBleed => "STABILIZE_BLEED",
            Self::StandardTempo => "STANDARD_TEMPO",
            Self::WinOutCap => "WIN_OUT_CAP",
        }
    }

    pub fn localized_badge(&self, lang: CoachingLanguage) -> &'static str {
        match (self, lang) {
            (Self::Top4EmergencyAllIn, CoachingLanguage::Vi) => "SINH TỒN · XẢ VÀNG",
            (Self::Top4EmergencyAllIn, CoachingLanguage::En) => "SURVIVAL · ALL-IN",
            (Self::StabilizeBleed, CoachingLanguage::Vi) => "CẦM MÁU · ỔN ĐỊNH SÀN",
            (Self::StabilizeBleed, CoachingLanguage::En) => "BLEEDING · STABILIZE",
            (Self::StandardTempo, CoachingLanguage::Vi) => "ĐÚNG NHỊP · TỐI ƯU LỢI TỨC",
            (Self::StandardTempo, CoachingLanguage::En) => "ON PACE · STANDARD TEMPO",
            (Self::WinOutCap, CoachingLanguage::Vi) => "DẪN NHỊP · ĐẨY CAP TOP 1",
            (Self::WinOutCap, CoachingLanguage::En) => "WINSTREAK · CAP OUT",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SurvivalReport {
    pub mode: SurvivalMode,
    pub hp: i32,
    pub estimated_lives_left: f32,
    pub recommended_gold_floor: i32,
    pub slam_urgency: String,
    pub idle_component_penalty: i32,
    pub has_upgraded_frontline: bool,
    pub has_upgraded_carry: bool,
    pub directive_summary: String,
}

pub fn unit_copies_for_stars(stars: u8) -> u32 {
    match stars {
        1 => 1,
        2 => 3,
        3 => 9,
        4 => 27,
        _ => 1,
    }
}

pub fn unit_sell_gold(stars: u8, cost: u8) -> i32 {
    let c = i32::from(cost.max(1));
    match stars {
        0 | 1 => c,
        2 => {
            if c == 1 {
                3
            } else {
                3 * c - 1
            }
        }
        _ => {
            if c == 1 {
                9
            } else {
                9 * c - 2
            }
        }
    }
}

pub fn compute_carry_roll_probability_pct(
    tables: &SetMechanicsTables,
    level: u8,
    carry_cost: u8,
    owned_carry_copies: u32,
    observed_same_cost_copies: u32,
) -> Option<f32> {
    if carry_cost == 0 || carry_cost > 10 {
        return None;
    }
    let odds = tables.odds_for_level(level);
    let bag_size = tables.bag_size_for_cost(carry_cost);
    if bag_size == 0 || owned_carry_copies >= bag_size {
        return Some(0.0);
    }
    let remaining_carry = (bag_size - owned_carry_copies) as f32;

    let (tier_prob, total_tier_pool) = if (1..=5).contains(&carry_cost) {
        let tier_pct = odds[(carry_cost - 1) as usize] as f32 / 100.0;
        if tier_pct <= 0.0 {
            return Some(0.0);
        }
        let distinct = tables
            .pool_by_cost
            .get(&carry_cost)
            .map(|b| b.distinct_champions)
            .unwrap_or(16)
            .max(1);
        let full_pool = distinct * bag_size;
        let rem_pool = full_pool
            .saturating_sub(observed_same_cost_copies)
            .max(bag_size - owned_carry_copies)
            .max(1) as f32;
        (tier_pct, rem_pool)
    } else {
        // Playable high-cost units (6-cost / 7-cost+) share the top-tier shop roll bucket.
        if carry_cost >= 7 && level < 8 {
            return Some(0.0);
        }
        let tier_pct = odds[4] as f32 / 100.0;
        if tier_pct <= 0.0 {
            return Some(0.0);
        }
        let pool_5 = tables
            .pool_by_cost
            .get(&5)
            .map(|b| b.distinct_champions * b.copies_per_champion)
            .unwrap_or(171);
        let pool_high: u32 = {
            let explicit_high: u32 = tables
                .pool_by_cost
                .iter()
                .filter(|(&c, _)| c >= 6 && (c == carry_cost || !tables.pool_by_cost.contains_key(&carry_cost)))
                .map(|(_, b)| b.distinct_champions * b.copies_per_champion)
                .sum();
            if explicit_high > 0 {
                explicit_high
            } else {
                3 * bag_size
            }
        };
        let rem_pool = (pool_5 + pool_high)
            .saturating_sub(observed_same_cost_copies)
            .max(bag_size - owned_carry_copies)
            .max(1) as f32;
        (tier_pct, rem_pool)
    };

    let p_single_slot = (tier_prob * (remaining_carry / total_tier_pool)).clamp(0.0, 1.0);
    let p_five_slots = 1.0 - (1.0 - p_single_slot).powi(5);
    Some(((p_five_slots * 1000.0).round()) / 10.0)
}

pub fn solve_bench_sellable_for_interest(
    obs: &BoardObservation,
    champions_by_key: &HashMap<String, ChampionCatalogEntry>,
    best_comp: Option<&CompGuide>,
    excluded_board_in: &[String],
) -> Vec<String> {
    let gold_non_neg = obs.gold.max(0);
    let gold_to_next_interest_breakpoint = if gold_non_neg >= 50 {
        0
    } else {
        ((gold_non_neg / 10) + 1) * 10 - gold_non_neg
    };
    if gold_to_next_interest_breakpoint <= 0 {
        return Vec::new();
    }

    let core_keys: HashSet<String> = best_comp
        .map(|c| {
            c.core_units
                .iter()
                .chain(&c.early_units)
                .map(|u| normalize_key(&u.name))
                .collect()
        })
        .unwrap_or_default();

    let mut total_copies: HashMap<String, usize> = HashMap::new();
    for u in obs.board.iter().chain(&obs.bench) {
        let k = normalize_key(&u.name);
        if !k.is_empty() {
            *total_copies.entry(k).or_default() += match u.stars {
                2 => 3,
                3 => 9,
                _ => 1,
            };
        }
    }

    let mut excluded_in_counts: HashMap<String, usize> = HashMap::new();
    let mut board_keys: HashSet<String> = obs.board.iter().map(|u| normalize_key(&u.name)).collect();
    for in_name in excluded_board_in {
        let ik = normalize_key(in_name);
        if !ik.is_empty() {
            *excluded_in_counts.entry(ik.clone()).or_default() += 1;
            board_keys.insert(ik);
        }
    }

    let mut sell_candidates: Vec<(i32, String)> = Vec::new();
    for u in &obs.bench {
        // Never sell anonymous/unidentified units (`Unit_bench:*`) before their real name is verified
        if u.name.starts_with("Unit_") {
            continue;
        }
        // Never sell upgraded 2★/3★ units for mere interest breakpoints
        if u.stars >= 2 {
            continue;
        }
        let key = normalize_key(&u.name);
        if let Some(rem) = excluded_in_counts.get_mut(&key) {
            if *rem > 0 {
                *rem -= 1;
                continue;
            }
        }
        if core_keys.contains(&key) || !u.items.is_empty() {
            continue;
        }
        let cat = champions_by_key.get(&key);
        if u.cost == Some(0) || cat.is_some_and(|c| !c.is_playable || c.cost == 0) {
            continue;
        }
        // Protect pairs (any unit with >=2 copies across board+bench) so we hit 2★ upgrades instead of selling pairs
        if board_keys.contains(&key) || total_copies.get(&key).copied().unwrap_or(0) >= 2 {
            continue;
        }
        let cost = u.cost.or_else(|| cat.map(|c| c.cost)).unwrap_or(1);
        sell_candidates.push((unit_sell_gold(u.stars, cost), u.name.clone()));
    }
    sell_candidates.sort_by(|a, b| b.0.cmp(&a.0));

    let mut bench_sellable_for_interest = Vec::new();
    let total_possible: i32 = sell_candidates.iter().map(|(g, _)| *g).sum();
    if total_possible >= gold_to_next_interest_breakpoint {
        let mut acc = 0;
        for (val, name) in sell_candidates {
            if acc >= gold_to_next_interest_breakpoint {
                break;
            }
            acc += val;
            bench_sellable_for_interest.push(name);
        }
    }
    bench_sellable_for_interest
}

pub fn evaluate_econ_mechanics(
    obs: &BoardObservation,
    tables: &SetMechanicsTables,
    champions_by_key: &HashMap<String, ChampionCatalogEntry>,
    best_comp: Option<&CompGuide>,
    primary_carry_name: Option<&str>,
) -> EconMechanicsReport {
    let lvl = obs.level.clamp(1, 11) as u8;
    let current_level_odds = tables.odds_for_level(lvl);
    let next_level_odds = if lvl < 10 {
        Some(tables.odds_for_level(lvl + 1))
    } else {
        None
    };

    let xp_remaining = match (obs.xp_current, obs.xp_needed) {
        (Some(cur), Some(need)) if need > 0 => Some((need - cur).max(0)),
        _ if lvl < 10 => tables
            .xp_needed_from_current_level(lvl)
            .map(|need| (need - obs.xp_current.unwrap_or(0)).max(0)),
        _ => None,
    };

    let gold_to_next_level = xp_remaining.map(|rem| {
        if rem <= 0 {
            0
        } else {
            ((rem + 3) / 4) * 4
        }
    });
    let can_level_this_turn = gold_to_next_level.is_some_and(|g| obs.gold >= g);
    let gold_after_level = if can_level_this_turn {
        gold_to_next_level.map(|g| obs.gold - g)
    } else {
        None
    };

    let gold_non_neg = obs.gold.max(0);
    let interest_now = (gold_non_neg / 10).min(5);
    let gold_to_next_interest_breakpoint = if gold_non_neg >= 50 {
        0
    } else {
        ((gold_non_neg / 10) + 1) * 10 - gold_non_neg
    };
    let bench_sellable_for_interest =
        solve_bench_sellable_for_interest(obs, champions_by_key, best_comp, &[]);

    let resolved_carry = primary_carry_name
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            best_comp
                .and_then(|c| c.item_priority.first().map(|p| p.holder.as_str()))
                .or_else(|| {
                    best_comp.and_then(|c| c.core_units.first().map(|u| u.name.as_str()))
                })
        });

    let (carry_hit_prob_per_roll_now_pct, carry_hit_prob_per_roll_next_lvl_pct) =
        if let Some(carry_name) = resolved_carry {
            let carry_key = normalize_key(carry_name);
            let carry_cat = champions_by_key.get(&carry_key);
            if carry_cat.is_some_and(|c| !c.is_playable || c.cost == 0) {
                (None, None)
            } else {
                let carry_cost = carry_cat
                    .map(|c| c.cost)
                    .or_else(|| {
                        best_comp.and_then(|c| {
                            c.core_units
                                .iter()
                                .find(|u| normalize_key(&u.name) == carry_key)
                                .and_then(|u| u.cost)
                        })
                    })
                    .or_else(|| {
                        obs.board
                            .iter()
                            .chain(&obs.bench)
                            .find(|u| normalize_key(&u.name) == carry_key)
                            .and_then(|u| u.cost)
                    });

                if let Some(cost) = carry_cost.filter(|c| *c >= 1) {
                    let mut owned_carry_copies = 0_u32;
                    let mut same_cost_copies = 0_u32;
                    for u in obs.board.iter().chain(&obs.bench) {
                        let uk = normalize_key(&u.name);
                        let u_cat = champions_by_key.get(&uk);
                        if u.cost == Some(0) || u_cat.is_some_and(|c| !c.is_playable || c.cost == 0)
                        {
                            continue;
                        }
                        let Some(u_cost) = u
                            .cost
                            .or_else(|| u_cat.map(|c| c.cost))
                            .filter(|c| *c >= 1)
                        else {
                            continue;
                        };
                        let copies = unit_copies_for_stars(u.stars);
                        if uk == carry_key {
                            owned_carry_copies += copies;
                        }
                        if u_cost == cost || (cost >= 6 && u_cost == 5) {
                            same_cost_copies += copies;
                        }
                    }
                    let now_pct = compute_carry_roll_probability_pct(
                        tables,
                        lvl,
                        cost,
                        owned_carry_copies,
                        same_cost_copies,
                    );
                    let next_pct = if lvl < 10 {
                        compute_carry_roll_probability_pct(
                            tables,
                            lvl + 1,
                            cost,
                            owned_carry_copies,
                            same_cost_copies,
                        )
                    } else {
                        None
                    };
                    (now_pct, next_pct)
                } else {
                    (None, None)
                }
            }
        } else {
            (None, None)
        };

    EconMechanicsReport {
        current_level_odds,
        next_level_odds,
        xp_remaining,
        gold_to_next_level,
        can_level_this_turn,
        gold_after_level,
        interest_now,
        gold_to_next_interest_breakpoint,
        bench_sellable_for_interest,
        carry_hit_prob_per_roll_now_pct,
        carry_hit_prob_per_roll_next_lvl_pct,
    }
}

pub fn evaluate_survival(
    obs: &BoardObservation,
    tempo: Option<&TempoEvaluation>,
    champions_by_key: &HashMap<String, ChampionCatalogEntry>,
    best_comp: Option<&CompGuide>,
) -> SurvivalReport {
    let stage_major = parse_stage_ordinal(&obs.stage).map(|(m, _)| m).unwrap_or(3);
    let expected_loss_damage = match stage_major {
        1 | 2 => 6.0_f32,
        3 => 10.0_f32,
        4 => 14.0_f32,
        5 => 17.0_f32,
        _ => 21.0_f32,
    };
    let estimated_lives_left = if obs.hp <= 0 {
        0.0
    } else {
        ((obs.hp as f32 / expected_loss_damage) * 10.0).round() / 10.0
    };

    let frontline_keys: HashSet<String> = best_comp
        .map(|c| {
            c.positioning
                .iter()
                .filter(|u| u.board_index.is_some_and(|idx| idx < 14))
                .map(|u| normalize_key(&u.name))
                .collect()
        })
        .unwrap_or_default();
    let carry_key: Option<String> = best_comp
        .and_then(|c| c.item_priority.first().map(|p| normalize_key(&p.holder)))
        .or_else(|| {
            best_comp.and_then(|c| c.core_units.first().map(|u| normalize_key(&u.name)))
        });

    let mut has_upgraded_frontline = false;
    let mut has_upgraded_carry = false;

    for u in &obs.board {
        let uk = normalize_key(&u.name);
        let champ = champions_by_key.get(&uk);
        if u.cost == Some(0) || champ.is_some_and(|c| !c.is_playable || c.cost == 0 || c.team_size == 0) {
            continue;
        }
        let role_lower = champ
            .map(|c| c.role.to_ascii_lowercase())
            .unwrap_or_default();
        let cost = u.cost.or_else(|| champ.map(|c| c.cost)).unwrap_or(1);

        let is_tank = frontline_keys.contains(&uk)
            || role_lower.contains("tank")
            || role_lower.contains("fighter");
        if is_tank && (u.stars >= 2 || (cost >= 5 && u.items.len() >= 2)) {
            has_upgraded_frontline = true;
        }

        let is_carry = carry_key.as_deref() == Some(uk.as_str())
            || role_lower.contains("carry")
            || role_lower.contains("caster")
            || role_lower.contains("marksman")
            || role_lower.contains("specialist")
            || u.items.len() >= 2;
        if is_carry && (u.stars >= 2 || (cost >= 5 && u.items.len() >= 2)) {
            has_upgraded_carry = true;
        }
    }

    let comp_count = obs.components.len() as i32;
    let idle_component_penalty = if stage_major >= 4 && comp_count >= 2 {
        comp_count * 5
    } else if stage_major >= 3 && comp_count >= 3 {
        (comp_count - 1) * 4
    } else {
        0
    };

    let hp_delta = tempo.map(|t| t.hp_delta_vs_top4).unwrap_or(0.0);
    let lvl_delta = tempo.map(|t| t.level_delta_vs_top4).unwrap_or(0.0);
    let losing_streak = obs
        .streak
        .as_deref()
        .map(|s| {
            let l = s.to_ascii_lowercase();
            if l.contains("lose") || l.contains("loss") || l.contains("thua") {
                s.chars()
                    .filter(|c| c.is_ascii_digit())
                    .collect::<String>()
                    .parse::<i32>()
                    .unwrap_or(0)
            } else {
                0
            }
        })
        .unwrap_or(0);

    let mode = if obs.hp > 0
        && (obs.hp <= 28 || estimated_lives_left <= 2.0 || hp_delta <= -20.0)
    {
        SurvivalMode::Top4EmergencyAllIn
    } else if (obs.hp > 0 && obs.hp <= 45)
        || hp_delta <= -9.0
        || (stage_major >= 4 && (!has_upgraded_frontline || !has_upgraded_carry) && obs.hp <= 58)
        || (stage_major >= 3 && losing_streak >= 3 && obs.hp <= 68)
    {
        SurvivalMode::StabilizeBleed
    } else if obs.hp >= 72 && hp_delta >= 6.0 && lvl_delta >= -0.3 && has_upgraded_frontline {
        SurvivalMode::WinOutCap
    } else {
        SurvivalMode::StandardTempo
    };

    let (recommended_gold_floor, slam_urgency, directive_summary) = match mode {
        SurvivalMode::Top4EmergencyAllIn => (
            0,
            "IMMEDIATE_ALL_SLAM".to_string(),
            format!(
                "Emergency Top-4 survival ({} HP, ~{:.1} lives left): roll to 0g floor and slam every playable item now.",
                obs.hp, estimated_lives_left
            ),
        ),
        SurvivalMode::StabilizeBleed => {
            let floor = if obs.hp <= 36 { 10 } else { 20 };
            (
                floor,
                "HIGH_TEMPO_SLAM".to_string(),
                format!(
                    "Bleeding HP ({} HP, ~{:.1} lives): roll down to {}g floor to hit 2★ frontline/carry upgrades and slam tempo items.",
                    obs.hp, estimated_lives_left, floor
                ),
            )
        }
        SurvivalMode::WinOutCap => (
            50,
            "GREED_BIS_ALLOWED".to_string(),
            format!(
                "Ahead of lobby tempo ({} HP): protect 50g interest bank and push Lv 9/10 high-cost cap.",
                obs.hp
            ),
        ),
        SurvivalMode::StandardTempo => {
            let floor = if stage_major >= 4 { 30 } else { 50 };
            let urgency = if comp_count >= 4 {
                "SLAM_FLEX_PAIR"
            } else {
                "BALANCED"
            };
            (
                floor,
                urgency.to_string(),
                format!(
                    "Standard Top-4 pace ({} HP, ~{:.1} lives): hold {}g+ interest floor and transition cleanly on spike stages.",
                    obs.hp, estimated_lives_left, floor
                ),
            )
        }
    };

    SurvivalReport {
        mode,
        hp: obs.hp,
        estimated_lives_left,
        recommended_gold_floor,
        slam_urgency,
        idle_component_penalty,
        has_upgraded_frontline,
        has_upgraded_carry,
        directive_summary,
    }
}

fn resolve_emblem_trait(
    item_name: &str,
    items_by_key: &HashMap<String, ItemMeta>,
    recipes_by_key: &HashMap<String, ItemRecipe>,
    traits_by_key: &HashMap<String, TraitCatalogEntry>,
) -> Option<String> {
    let ik = normalize_key(item_name);
    if let Some(meta) = items_by_key.get(&ik) {
        if let Some(gt) = &meta.granted_trait {
            if !gt.trim().is_empty() {
                return Some(gt.clone());
            }
        }
    }
    if let Some(rec) = recipes_by_key.get(&ik) {
        if let Some(gt) = &rec.granted_trait {
            if !gt.trim().is_empty() {
                return Some(gt.clone());
            }
        }
    }
    let trimmed = item_name.trim();
    if let Some(prefix) = trimmed.strip_suffix(" Emblem").or_else(|| trimmed.strip_suffix(" emblem")) {
        let tk = normalize_key(prefix);
        if let Some(t) = traits_by_key.get(&tk) {
            return Some(t.name.clone());
        }
        if !prefix.trim().is_empty() {
            return Some(prefix.trim().to_string());
        }
    }
    None
}

/// Groups playable catalog entries by normalized display name (`Vec<ChampionCatalogEntry>`)
/// and disambiguates multi-form champions (e.g. Set 19 `"Akali"`: `DA_AkaliKDA19` vs `DA_Akali_TrueDamage19`)
/// using:
/// (1) `best_comp.core_units` / `optional_units` `api_name` when a specific variant is in the active comp, OR
/// (2) whichever variant's traits have higher active count / overlap with the OTHER units on `obs.board` + `obs.active_traits`.
pub fn build_disambiguated_champion_map(
    champions: &[ChampionCatalogEntry],
    traits: &[TraitCatalogEntry],
    items: &[ItemMeta],
    craftable_recipes: &[ItemRecipe],
    obs: &BoardObservation,
    best_comp: Option<&CompGuide>,
) -> HashMap<String, ChampionCatalogEntry> {
    let mut resolved: HashMap<String, ChampionCatalogEntry> = HashMap::new();
    let mut playable_by_name: BTreeMap<String, Vec<ChampionCatalogEntry>> = BTreeMap::new();
    let mut non_playable_by_name: BTreeMap<String, Vec<ChampionCatalogEntry>> = BTreeMap::new();

    for c in champions {
        let ak = normalize_key(&c.api_name);
        if !ak.is_empty() {
            resolved.insert(ak, c.clone());
        }
        if c.api_name.starts_with("TFT_Flex_") {
            continue;
        }
        let nk = normalize_key(&c.name);
        let vk = normalize_key(&c.name_vi);
        if c.is_playable {
            if !nk.is_empty() {
                playable_by_name.entry(nk.clone()).or_default().push(c.clone());
            }
            if !vk.is_empty() && vk != nk {
                playable_by_name.entry(vk).or_default().push(c.clone());
            }
        } else {
            if !nk.is_empty() {
                non_playable_by_name
                    .entry(nk.clone())
                    .or_default()
                    .push(c.clone());
            }
            if !vk.is_empty() && vk != nk {
                non_playable_by_name.entry(vk).or_default().push(c.clone());
            }
        }
    }

    for (k, list) in &non_playable_by_name {
        if !playable_by_name.contains_key(k) {
            if let Some(first) = list.first() {
                resolved.insert(k.clone(), first.clone());
            }
        }
    }

    let has_ambiguous = playable_by_name.values().any(|v| v.len() > 1);
    if !has_ambiguous {
        for (k, mut list) in playable_by_name {
            if let Some(only) = list.pop() {
                resolved.insert(k, only);
            }
        }
        return resolved;
    }

    let traits_by_key: HashMap<String, TraitCatalogEntry> = traits
        .iter()
        .flat_map(|t| {
            let mut pairs = vec![
                (normalize_key(&t.name), t.clone()),
                (normalize_key(&t.api_name), t.clone()),
            ];
            if !t.name_vi.is_empty() {
                pairs.push((normalize_key(&t.name_vi), t.clone()));
            }
            pairs
        })
        .collect();
    let items_by_key: HashMap<String, ItemMeta> = items
        .iter()
        .map(|i| (normalize_key(&i.name), i.clone()))
        .collect();
    let recipes_by_key: HashMap<String, ItemRecipe> = craftable_recipes
        .iter()
        .map(|r| (normalize_key(&r.result_name), r.clone()))
        .collect();

    let comp_core_apis: HashSet<String> = best_comp
        .map(|c| {
            c.core_units
                .iter()
                .map(|u| normalize_key(&u.api_name))
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let comp_opt_apis: HashSet<String> = best_comp
        .map(|c| {
            c.optional_units
                .iter()
                .chain(&c.early_units)
                .map(|u| normalize_key(&u.api_name))
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();

    // Pass 1: Insert all unambiguous single-form champions into `resolved` FIRST so Pass 2
    // sees every single-form teammate deterministically regardless of key order.
    let mut ambiguous_by_name: Vec<(String, Vec<ChampionCatalogEntry>)> = Vec::new();
    for (name_key, mut variants) in playable_by_name {
        if variants.len() == 1 {
            resolved.insert(name_key, variants.remove(0));
        } else if variants.len() > 1 {
            variants.sort_by(|a, b| a.api_name.cmp(&b.api_name));
            ambiguous_by_name.push((name_key, variants));
        }
    }

    // Pass 2: Disambiguate multi-form champions (e.g. dual-form Akali) against the complete `resolved` map.
    for (name_key, variants) in ambiguous_by_name {

        // (1) Disambiguate by `best_comp.core_units` / `optional_units` `api_name` if uniquely present
        let core_matches: Vec<&ChampionCatalogEntry> = variants
            .iter()
            .filter(|v| comp_core_apis.contains(&normalize_key(&v.api_name)))
            .collect();
        if core_matches.len() == 1 {
            resolved.insert(name_key, core_matches[0].clone());
            continue;
        }
        if core_matches.is_empty() {
            let opt_matches: Vec<&ChampionCatalogEntry> = variants
                .iter()
                .filter(|v| comp_opt_apis.contains(&normalize_key(&v.api_name)))
                .collect();
            if opt_matches.len() == 1 {
                resolved.insert(name_key, opt_matches[0].clone());
                continue;
            }
        }

        // (2) Disambiguate by trait overlap / active count on OTHER units on `obs.board` + `obs.active_traits`
        let mut other_board_unique: HashMap<String, (u8, Vec<String>)> = HashMap::new();
        for u in &obs.board {
            let uk = normalize_key(&u.name);
            if uk == name_key {
                continue;
            }
            let entry = other_board_unique
                .entry(uk)
                .or_insert_with(|| (u.stars, Vec::new()));
            if u.stars > entry.0 {
                entry.0 = u.stars;
            }
            entry.1.extend(u.items.iter().cloned());
        }

        let mut trait_scores: HashMap<String, i32> = HashMap::new();
        for (other_uk, (max_stars, equipped_items)) in &other_board_unique {
            if let Some(other_champ) = resolved.get(other_uk) {
                for (idx, t_name) in other_champ.traits.iter().enumerate() {
                    let tk = normalize_key(t_name);
                    let counts_stars = traits_by_key
                        .get(&tk)
                        .map(|t| t.counts_star_levels)
                        .unwrap_or_else(|| tk == "kda");
                    let contrib = if counts_stars {
                        i32::from(*max_stars)
                    } else {
                        1
                    };
                    *trait_scores.entry(tk).or_default() += 10 * contrib;
                    if let Some(t_api) = other_champ.trait_api_names.get(idx) {
                        let tak = normalize_key(t_api);
                        if !tak.is_empty() {
                            *trait_scores.entry(tak).or_default() += 10 * contrib;
                        }
                    }
                }
            }
            for it in equipped_items {
                if let Some(granted) =
                    resolve_emblem_trait(it, &items_by_key, &recipes_by_key, &traits_by_key)
                {
                    *trait_scores.entry(normalize_key(&granted)).or_default() += 10;
                }
            }
        }

        // Also check emblems equipped directly on the dual-form unit itself + `obs.active_traits`
        for u in obs.board.iter().filter(|u| normalize_key(&u.name) == name_key) {
            for it in &u.items {
                if let Some(granted) =
                    resolve_emblem_trait(it, &items_by_key, &recipes_by_key, &traits_by_key)
                {
                    *trait_scores.entry(normalize_key(&granted)).or_default() += 10;
                }
            }
        }

        for raw_t in &obs.active_traits {
            let trimmed = raw_t.trim();
            if let Some((name_part, num_part)) = trimmed.rsplit_once(' ') {
                if let Ok(cnt) = num_part.parse::<i32>() {
                    *trait_scores.entry(normalize_key(name_part)).or_default() += 5 * cnt.max(1);
                    continue;
                }
            }
            if !trimmed.is_empty() {
                *trait_scores.entry(normalize_key(trimmed)).or_default() += 5;
            }
        }

        let chosen = variants
            .into_iter()
            .max_by(|a, b| {
                let score_of = |cand: &ChampionCatalogEntry| -> i32 {
                    cand.traits
                        .iter()
                        .map(|t| trait_scores.get(&normalize_key(t)).copied().unwrap_or(0))
                        .sum()
                };
                score_of(a)
                    .cmp(&score_of(b))
                    .then_with(|| b.api_name.cmp(&a.api_name))
            })
            .expect("variants non-empty");
        resolved.insert(name_key, chosen);
    }

    resolved
}

pub fn evaluate_synergies(
    obs: &BoardObservation,
    champions: &[ChampionCatalogEntry],
    traits: &[TraitCatalogEntry],
    items: &[ItemMeta],
    craftable_recipes: &[ItemRecipe],
    best_comp: Option<&CompGuide>,
    econ_sellable: &[String],
) -> SynergyReport {
    let champions_by_key = build_disambiguated_champion_map(
        champions,
        traits,
        items,
        craftable_recipes,
        obs,
        best_comp,
    );

    let traits_by_key: HashMap<String, TraitCatalogEntry> = traits
        .iter()
        .flat_map(|t| {
            let mut pairs = vec![
                (normalize_key(&t.name), t.clone()),
                (normalize_key(&t.api_name), t.clone()),
            ];
            if !t.name_vi.is_empty() {
                pairs.push((normalize_key(&t.name_vi), t.clone()));
            }
            pairs
        })
        .collect();

    let items_by_key: HashMap<String, ItemMeta> = items
        .iter()
        .map(|i| (normalize_key(&i.name), i.clone()))
        .collect();
    let recipes_by_key: HashMap<String, ItemRecipe> = craftable_recipes
        .iter()
        .map(|r| (normalize_key(&r.result_name), r.clone()))
        .collect();

    // 1) Team slot accounting (0 for summons, 2 for multi-slot colossi, 1 standard)
    let mut used_team_slots: u8 = 0;
    let mut tactician_bonus: i32 = 0;
    for u in &obs.board {
        let uk = normalize_key(&u.name);
        let unit_slots = champions_by_key
            .get(&uk)
            .map(|c| c.team_size)
            .unwrap_or_else(|| {
                if u.cost == Some(0) {
                    0
                } else if uk == "baronnashor" {
                    2
                } else {
                    1
                }
            });
        used_team_slots = used_team_slots.saturating_add(unit_slots);
        for it in &u.items {
            let ik = normalize_key(it);
            if matches!(
                ik.as_str(),
                "tacticianscrown" | "tacticianscape" | "tacticiansshield"
            ) {
                tactician_bonus += 1;
            }
        }
    }
    let max_team_slots = obs
        .max_team_size
        .unwrap_or(obs.level + tactician_bonus)
        .clamp(1, 14) as u8;
    let open_team_slots = i32::from(max_team_slots) - i32::from(used_team_slots);

    // 2) Deduplicate board units by champion (keeping highest star level on board for star-counting traits like K/DA)
    let mut unique_board: HashMap<String, (u8, Vec<String>)> = HashMap::new();
    for u in &obs.board {
        let uk = normalize_key(&u.name);
        let entry = unique_board
            .entry(uk)
            .or_insert_with(|| (u.stars, Vec::new()));
        if u.stars > entry.0 {
            entry.0 = u.stars;
        }
        entry.1.extend(u.items.iter().cloned());
    }

    // Map trait_norm_key -> (display_name, api_name, count)
    let mut trait_counts: HashMap<String, (String, String, u8)> = HashMap::new();

    for (champ_key, (max_stars, equipped_items)) in &unique_board {
        let mut unit_trait_keys = HashSet::new();
        if let Some(champ) = champions_by_key.get(champ_key) {
            for (idx, t_name) in champ.traits.iter().enumerate() {
                let t_key = normalize_key(t_name);
                let t_api = champ
                    .trait_api_names
                    .get(idx)
                    .cloned()
                    .or_else(|| traits_by_key.get(&t_key).map(|t| t.api_name.clone()))
                    .unwrap_or_else(|| t_name.clone());
                let counts_stars = traits_by_key
                    .get(&t_key)
                    .map(|t| t.counts_star_levels)
                    .unwrap_or_else(|| t_key == "kda");
                let add = if counts_stars {
                    *max_stars
                } else {
                    champ
                        .trait_contributions
                        .get(&t_api)
                        .or_else(|| champ.trait_contributions.get(t_name))
                        .copied()
                        .unwrap_or(1)
                };
                let counter = trait_counts
                    .entry(t_key.clone())
                    .or_insert_with(|| (t_name.clone(), t_api, 0));
                counter.2 = counter.2.saturating_add(add);
                unit_trait_keys.insert(t_key);
            }
        }

        // Equipped Emblems on this board unit
        for it in equipped_items {
            if let Some(granted) =
                resolve_emblem_trait(it, &items_by_key, &recipes_by_key, &traits_by_key)
            {
                let t_key = normalize_key(&granted);
                if unit_trait_keys.contains(&t_key) {
                    continue;
                }
                let (disp, api, counts_stars) = traits_by_key
                    .get(&t_key)
                    .map(|t| (t.name.clone(), t.api_name.clone(), t.counts_star_levels))
                    .unwrap_or_else(|| (granted.clone(), granted.clone(), t_key == "kda"));
                let add = if counts_stars { *max_stars } else { 1 };
                let counter = trait_counts
                    .entry(t_key.clone())
                    .or_insert_with(|| (disp, api, 0));
                counter.2 = counter.2.saturating_add(add);
                unit_trait_keys.insert(t_key);
            }
        }
    }

    // Fallback: if ChampionCatalog hasn't been synced yet, parse `obs.active_traits` (e.g. "K/DA 3")
    if trait_counts.is_empty() {
        for raw_t in &obs.active_traits {
            let trimmed = raw_t.trim();
            if let Some((name_part, num_part)) = trimmed.rsplit_once(' ') {
                if let Ok(cnt) = num_part.parse::<u8>() {
                    let tk = normalize_key(name_part);
                    let api = traits_by_key
                        .get(&tk)
                        .map(|t| t.api_name.clone())
                        .unwrap_or_else(|| name_part.trim().to_string());
                    trait_counts.insert(tk, (name_part.trim().to_string(), api, cnt));
                }
            }
        }
    }

    // Unassigned / craftable emblems available right now on bench
    let mut bench_emblem_traits: HashSet<String> = HashSet::new();
    for it in &obs.completed_items {
        if let Some(gt) = resolve_emblem_trait(it, &items_by_key, &recipes_by_key, &traits_by_key) {
            bench_emblem_traits.insert(normalize_key(&gt));
        }
    }
    for rec in craftable_recipes {
        if rec.is_emblem {
            if let Some(gt) =
                resolve_emblem_trait(&rec.result_name, &items_by_key, &recipes_by_key, &traits_by_key)
            {
                bench_emblem_traits.insert(normalize_key(&gt));
            }
        }
    }

    let comp_core_keys: HashSet<String> = best_comp
        .map(|c| c.core_units.iter().map(|u| normalize_key(&u.name)).collect())
        .unwrap_or_default();

    let mut active_traits = Vec::new();
    let mut one_off_breakpoints = Vec::new();

    for (t_key, (t_name, t_api, count)) in &trait_counts {
        if *count == 0 {
            continue;
        }
        let breakpoints = traits_by_key
            .get(t_key)
            .map(|t| t.breakpoints.clone())
            .filter(|b| !b.is_empty())
            .unwrap_or_else(|| {
                if t_key == "kda" || t_key == "beachpop" || t_key.contains("oceansong") {
                    vec![3, 5, 7, 10]
                } else {
                    vec![2, 4, 6]
                }
            });

        let active_bp = breakpoints.iter().copied().filter(|bp| *bp <= *count).max();
        let next_bp = breakpoints.iter().copied().find(|bp| *bp > *count);

        active_traits.push(ActiveTraitCount {
            trait_name: t_name.clone(),
            trait_api_name: t_api.clone(),
            count: *count,
            active_breakpoint: active_bp,
            next_breakpoint: next_bp,
        });

        let counts_stars = traits_by_key
            .get(t_key)
            .map(|t| t.counts_star_levels)
            .unwrap_or_else(|| t_key == "kda");

        if let Some(nbp) = next_bp {
            let delta = nbp - *count;
            if delta == 1 || (counts_stars && delta <= 2) {
                let (suggested_unit, suggested_unit_api_name, available_now) =
                    find_breakpoint_unit_candidate(
                        t_key,
                        delta,
                        counts_stars,
                        obs,
                        champions,
                        &champions_by_key,
                        &unique_board,
                        &bench_emblem_traits,
                        &comp_core_keys,
                    );
                one_off_breakpoints.push(SynergyBreakpoint {
                    trait_name: t_name.clone(),
                    trait_api_name: t_api.clone(),
                    current: *count,
                    next_breakpoint: nbp,
                    suggested_unit,
                    suggested_unit_api_name,
                    available_now,
                });
            }
        }
    }

    active_traits.sort_by(|a, b| {
        b.active_breakpoint
            .is_some()
            .cmp(&a.active_breakpoint.is_some())
            .then_with(|| b.count.cmp(&a.count))
            .then_with(|| a.trait_name.cmp(&b.trait_name))
    });

    let avail_rank = |av: &Option<String>| match av.as_deref() {
        Some("BENCH") => 0,
        Some("EMBLEM") => 1,
        Some("SHOP") => 2,
        _ => 3,
    };
    one_off_breakpoints.sort_by(|a, b| {
        (a.next_breakpoint - a.current)
            .cmp(&(b.next_breakpoint - b.current))
            .then_with(|| avail_rank(&a.available_now).cmp(&avail_rank(&b.available_now)))
            .then_with(|| b.next_breakpoint.cmp(&a.next_breakpoint))
    });

    // 3) Deterministic Board In / Board Out / Sell Bench utility solver
    let one_off_bench_units: HashSet<String> = one_off_breakpoints
        .iter()
        .filter(|bp| bp.available_now.as_deref() == Some("BENCH"))
        .filter_map(|bp| bp.suggested_unit.as_ref().map(|u| normalize_key(u)))
        .collect();

    let comp_early_keys: HashSet<String> = best_comp
        .map(|c| c.early_units.iter().map(|u| normalize_key(&u.name)).collect())
        .unwrap_or_default();

    let unit_utility = |u: &ObservedUnit, is_on_bench: bool| -> (i32, u8) {
        let uk = normalize_key(&u.name);
        let champ = champions_by_key.get(&uk);
        let team_size = champ
            .map(|c| c.team_size)
            .unwrap_or_else(|| {
                if u.cost == Some(0) {
                    0
                } else if uk == "baronnashor" {
                    2
                } else {
                    1
                }
            });
        let cost = u.cost.or_else(|| champ.map(|c| c.cost)).unwrap_or(1) as i32;
        let star_score = match u.stars {
            1 => cost * 3 + 4,
            2 => cost * 8 + 26,
            3 => cost * 12 + 52,
            _ => cost * 14 + 64,
        };
        let item_score = (u.items.len() as i32) * 24;
        let comp_score = if comp_core_keys.contains(&uk) {
            18
        } else if comp_early_keys.contains(&uk) {
            7
        } else {
            0
        };
        let bp_score = if is_on_bench && one_off_bench_units.contains(&uk) {
            11
        } else {
            0
        };
        (star_score + item_score + comp_score + bp_score, team_size)
    };

    let mut recommended_board_in = Vec::new();
    let mut recommended_board_out = Vec::new();

    let mut scored_bench: Vec<(i32, u8, u8, bool, bool, String)> = obs
        .bench
        .iter()
        .filter_map(|u| {
            let uk = normalize_key(&u.name);
            if uk.starts_with("tftflex") {
                return None;
            }
            let (score, slots) = unit_utility(u, true);
            if slots == 0 {
                return None;
            }
            Some((
                score,
                slots,
                u.stars,
                !u.items.is_empty(),
                comp_core_keys.contains(&uk),
                u.name.clone(),
            ))
        })
        .collect();
    scored_bench.sort_by(|a, b| b.0.cmp(&a.0));

    let mut remaining_open = open_team_slots;
    let mut chosen_in_keys = HashSet::new();

    // Fill open board slots first
    if remaining_open > 0 {
        for (_, slots, _, _, _, name) in &scored_bench {
            let nk = normalize_key(name);
            if i32::from(*slots) <= remaining_open && !chosen_in_keys.contains(&nk) {
                remaining_open -= i32::from(*slots);
                chosen_in_keys.insert(nk);
                recommended_board_in.push(name.clone());
            }
        }
    }

    // Check 1-for-1 (or 2-for-1 Baron Nashor) high-confidence upgrade swap
    if recommended_board_in.is_empty() && !scored_bench.is_empty() && !obs.board.is_empty() {
        let mut scored_board: Vec<(i32, u8, u8, bool, bool, String)> = obs
            .board
            .iter()
            .filter_map(|u| {
                let (score, slots) = unit_utility(u, false);
                // Never recommend pulling out 0-slot summons
                if slots == 0 {
                    return None;
                }
                let uk = normalize_key(&u.name);
                Some((
                    score,
                    slots,
                    u.stars,
                    !u.items.is_empty(),
                    comp_core_keys.contains(&uk),
                    u.name.clone(),
                ))
            })
            .collect();
        scored_board.sort_by(|a, b| a.0.cmp(&b.0));

        for (b_score, b_slots, b_stars, b_has_items, b_is_core, b_name) in &scored_bench {
            let bk = normalize_key(b_name);
            if unique_board.contains_key(&bk) && !comp_core_keys.contains(&bk) {
                continue;
            }
            if *b_slots == 1 {
                if let Some((w_score, _, _, _, _, w_name)) = scored_board.iter().find(
                    |(_, s, w_stars, w_has_items, w_is_core, w_nm)| {
                        if *s != 1 || normalize_key(w_nm) == bk {
                            return false;
                        }
                        let w_cost = champions_by_key
                            .get(&normalize_key(w_nm))
                            .map(|c| c.cost)
                            .unwrap_or(1);
                        let b_cost = champions_by_key
                            .get(&bk)
                            .map(|c| c.cost)
                            .unwrap_or(1);
                        // Allow late-game 4/5-cost CORE units to replace unitemized off-comp 1/2-cost fillers even if 1★ vs 2★!
                        let is_core_high_cost_upgrade =
                            *b_is_core && !*w_is_core && b_cost >= 4 && w_cost <= 2 && !*w_has_items;
                        // HARD CHALLENGER GUARD: never bench higher-star, itemized, or core comp units for weaker 1★ fillers!
                        if *w_stars > *b_stars && !is_core_high_cost_upgrade {
                            return false;
                        }
                        if *w_has_items && !*b_has_items && *b_stars <= *w_stars {
                            return false;
                        }
                        if *w_is_core && !*b_is_core && *b_stars <= *w_stars {
                            return false;
                        }
                        if w_cost >= 3 && b_cost < w_cost && *b_stars <= *w_stars && !*b_is_core {
                            return false;
                        }
                        true
                    },
                ) {
                    let min_delta = if *b_is_core { 8 } else { 18 };
                    if *b_score >= *w_score + min_delta {
                        recommended_board_in.push(b_name.clone());
                        recommended_board_out.push(w_name.clone());
                        chosen_in_keys.insert(bk);
                        break;
                    }
                }
            } else if *b_slots == 2 {
                let one_slot_weakest: Vec<&(i32, u8, u8, bool, bool, String)> = scored_board
                    .iter()
                    .filter(|(_, s, w_stars, w_has_items, _, _)| {
                        *s == 1 && *w_stars <= *b_stars && (!*w_has_items || *b_has_items)
                    })
                    .take(2)
                    .collect();
                if one_slot_weakest.len() == 2 {
                    let combined_weak = one_slot_weakest[0].0 + one_slot_weakest[1].0;
                    if *b_score >= combined_weak + 12 {
                        recommended_board_in.push(b_name.clone());
                        recommended_board_out.push(one_slot_weakest[0].5.clone());
                        recommended_board_out.push(one_slot_weakest[1].5.clone());
                        chosen_in_keys.insert(bk);
                        break;
                    }
                }
            }
        }
    }

    // Re-solve `recommended_sell_bench` AFTER `recommended_board_in` so bench units moving
    // onto the board do not consume the `gold_to_next_interest_breakpoint` sell candidate slot!
    let mut recommended_sell_bench = solve_bench_sellable_for_interest(
        obs,
        &champions_by_key,
        best_comp,
        &recommended_board_in,
    );

    // Full-bench anti-lock guard: if bench has >= 7 units and no interest sell was emitted,
    // free 1 slot by selling the weakest off-comp 1★ 0-item unit so we NEVER miss buying our 4/5-cost carry!
    if obs.bench.len() >= 7 && recommended_sell_bench.is_empty() {
        let board_in_keys: HashSet<String> = recommended_board_in
            .iter()
            .map(|n| normalize_key(n))
            .collect();
        let mut copy_counts: HashMap<String, usize> = HashMap::new();
        for u in obs.board.iter().chain(&obs.bench) {
            *copy_counts.entry(normalize_key(&u.name)).or_default() += 1;
        }
        let weakest_offcomp = obs
            .bench
            .iter()
            .filter(|u| {
                let uk = normalize_key(&u.name);
                !u.name.starts_with("Unit_")
                    && u.stars == 1
                    && u.items.is_empty()
                    && !board_in_keys.contains(&uk)
                    && !comp_core_keys.contains(&uk)
                    && (obs.bench.len() >= 8 || copy_counts.get(&uk).copied().unwrap_or(1) < 2)
            })
            .min_by_key(|u| {
                let uk = normalize_key(&u.name);
                let is_early = usize::from(comp_early_keys.contains(&uk));
                let cost = u
                    .cost
                    .or_else(|| champions_by_key.get(&uk).map(|c| c.cost))
                    .unwrap_or(1);
                (is_early, cost)
            });
        if let Some(u) = weakest_offcomp {
            recommended_sell_bench.push(u.name.clone());
        }
    }
    if recommended_sell_bench.is_empty() && !econ_sellable.is_empty() && obs.gold == 0 {
        recommended_sell_bench = econ_sellable
            .iter()
            .filter(|name| !chosen_in_keys.contains(&normalize_key(name)))
            .cloned()
            .collect();
    }

    SynergyReport {
        used_team_slots,
        max_team_slots,
        open_team_slots,
        active_traits,
        one_off_breakpoints,
        recommended_board_in,
        recommended_board_out,
        recommended_sell_bench,
    }
}

#[allow(clippy::too_many_arguments)]
fn find_breakpoint_unit_candidate(
    trait_key: &str,
    delta_needed: u8,
    counts_stars: bool,
    obs: &BoardObservation,
    all_champions: &[ChampionCatalogEntry],
    champions_by_key: &HashMap<String, ChampionCatalogEntry>,
    unique_board: &HashMap<String, (u8, Vec<String>)>,
    bench_emblem_traits: &HashSet<String>,
    comp_core_keys: &HashSet<String>,
) -> (Option<String>, Option<String>, Option<String>) {
    let has_trait = |c: &ChampionCatalogEntry| -> bool {
        c.traits.iter().any(|t| normalize_key(t) == trait_key)
            || c.trait_api_names
                .iter()
                .any(|a| normalize_key(a) == trait_key)
    };

    // 1) Check BENCH
    let mut best_bench: Option<(i32, &ChampionCatalogEntry)> = None;
    for u in &obs.bench {
        let uk = normalize_key(&u.name);
        let Some(champ) = champions_by_key.get(&uk) else {
            continue;
        };
        if !champ.is_playable || !has_trait(champ) || unique_board.contains_key(&uk) {
            continue;
        }
        let added = if counts_stars { u.stars } else { 1 };
        if added < delta_needed {
            continue;
        }
        let prio = (if comp_core_keys.contains(&uk) { 100 } else { 0 })
            + i32::from(u.stars) * 10
            + i32::from(champ.cost);
        if best_bench.as_ref().is_none_or(|(p, _)| prio > *p) {
            best_bench = Some((prio, champ));
        }
    }
    if let Some((_, champ)) = best_bench {
        return (
            Some(champ.name.clone()),
            Some(champ.api_name.clone()),
            Some("BENCH".to_string()),
        );
    }

    // 2) Check EMBLEM on bench / craftable
    if delta_needed == 1 && bench_emblem_traits.contains(trait_key) {
        let holder = obs
            .board
            .iter()
            .find(|u| {
                let uk = normalize_key(&u.name);
                u.items.len() < 3
                    && champions_by_key
                        .get(&uk)
                        .is_none_or(|c| !has_trait(c))
            })
            .map(|u| {
                let api = champions_by_key
                    .get(&normalize_key(&u.name))
                    .map(|c| c.api_name.clone());
                (u.name.clone(), api)
            });
        return (
            holder.as_ref().map(|h| h.0.clone()),
            holder.and_then(|h| h.1),
            Some("EMBLEM".to_string()),
        );
    }

    // 3) Check SHOP (skipping TFT_Flex_* placeholders)
    let mut best_shop: Option<(i32, &ChampionCatalogEntry)> = None;
    for card in &obs.shop {
        if card.name.starts_with("TFT_Flex_") {
            continue;
        }
        let ck = normalize_key(&card.name);
        let Some(champ) = champions_by_key.get(&ck) else {
            continue;
        };
        if !champ.is_playable || champ.api_name.starts_with("TFT_Flex_") || !has_trait(champ) {
            continue;
        }
        // Star-up on an existing board unit for counts_stars traits (e.g. K/DA) or new unique unit
        if unique_board.contains_key(&ck) && !counts_stars {
            continue;
        }
        if !counts_stars && delta_needed > 1 {
            continue;
        }
        if counts_stars && unique_board.contains_key(&ck) {
            // Buying 1 copy only upgrades stars if player already has 2 copies (pair)
            let total_copies: u32 = obs
                .board
                .iter()
                .chain(&obs.bench)
                .filter(|u| normalize_key(&u.name) == ck)
                .map(|u| unit_copies_for_stars(u.stars))
                .sum();
            if total_copies != 2 && total_copies != 8 {
                continue;
            }
        } else if counts_stars && delta_needed > 1 {
            continue;
        }

        let prio = (if comp_core_keys.contains(&ck) { 100 } else { 0 }) + i32::from(champ.cost);
        if best_shop.as_ref().is_none_or(|(p, _)| prio > *p) {
            best_shop = Some((prio, champ));
        }
    }
    if let Some((_, champ)) = best_shop {
        return (
            Some(champ.name.clone()),
            Some(champ.api_name.clone()),
            Some("SHOP".to_string()),
        );
    }

    // 4) Best unowned playable catalog champion with that trait
    let fallback = all_champions
        .iter()
        .filter(|c| {
            c.is_playable
                && !c.api_name.starts_with("TFT_Flex_")
                && has_trait(c)
                && !unique_board.contains_key(&normalize_key(&c.name))
        })
        .max_by_key(|c| {
            let ck = normalize_key(&c.name);
            (comp_core_keys.contains(&ck), -(c.cost as i32))
        });

    (
        fallback.map(|c| c.name.clone()),
        fallback.map(|c| c.api_name.clone()),
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::ShopCard;

    fn sample_champions() -> Vec<ChampionCatalogEntry> {
        vec![
            ChampionCatalogEntry {
                api_name: "DA_Evelynn19".into(),
                name: "Evelynn".into(),
                cost: 1,
                is_playable: true,
                team_size: 1,
                role: "Magic Assassin".into(),
                traits: vec!["K/DA".into(), "Renegade".into()],
                trait_api_names: vec!["DA_KDA19".into(), "DA_Renegade19".into()],
                ..Default::default()
            },
            ChampionCatalogEntry {
                api_name: "DA_Neeko19".into(),
                name: "Neeko".into(),
                cost: 1,
                is_playable: true,
                team_size: 1,
                role: "Magic Tank".into(),
                traits: vec!["K/DA".into(), "Protector".into()],
                trait_api_names: vec!["DA_KDA19".into(), "DA_Protector19".into()],
                ..Default::default()
            },
            ChampionCatalogEntry {
                api_name: "DA_Seraphine19".into(),
                name: "Seraphine".into(),
                cost: 2,
                is_playable: true,
                team_size: 1,
                role: "Magic Caster".into(),
                traits: vec!["K/DA".into(), "Arcanist".into()],
                trait_api_names: vec!["DA_KDA19".into(), "DA_Arcanist19".into()],
                ..Default::default()
            },
            ChampionCatalogEntry {
                api_name: "DA_Ekko19".into(),
                name: "Ekko".into(),
                cost: 3,
                is_playable: true,
                team_size: 1,
                role: "Magic Tank".into(),
                traits: vec!["True Damage".into(), "Renegade".into()],
                trait_api_names: vec!["DA_TrueDamage19".into(), "DA_Renegade19".into()],
                ..Default::default()
            },
            ChampionCatalogEntry {
                api_name: "DA_BaronNashor19".into(),
                name: "Baron Nashor".into(),
                cost: 7,
                is_playable: true,
                team_size: 2,
                role: "Attack Fighter".into(),
                traits: vec!["Voidspawn".into()],
                trait_api_names: vec!["DA_Voidspawn19".into()],
                ..Default::default()
            },
            ChampionCatalogEntry {
                api_name: "DA_Tibbers19".into(),
                name: "Tibbers".into(),
                cost: 0,
                is_playable: false,
                team_size: 0,
                role: "Summon".into(),
                traits: Vec::new(),
                ..Default::default()
            },
        ]
    }

    fn sample_traits() -> Vec<TraitCatalogEntry> {
        vec![
            TraitCatalogEntry {
                api_name: "DA_KDA19".into(),
                name: "K/DA".into(),
                trait_type: "origin".into(),
                breakpoints: vec![3, 5, 7, 10, 13, 15, 21],
                counts_star_levels: true,
                description: "K/DA champions release new songs based on their total star level.".into(),
                ..Default::default()
            },
            TraitCatalogEntry {
                api_name: "DA_Renegade19".into(),
                name: "Renegade".into(),
                trait_type: "class".into(),
                breakpoints: vec![2, 3, 4, 5],
                counts_star_levels: false,
                ..Default::default()
            },
        ]
    }

    #[test]
    fn kda_star_level_counting_and_plus_one_synergy_with_emblem_and_baron_two_slots() {
        let champs = sample_champions();
        let traits = sample_traits();
        let obs = BoardObservation {
            stage: "4-5".into(),
            hp: 54,
            gold: 32,
            level: 7,
            max_team_size: Some(7),
            board: vec![
                // Evelynn 3★ contributes 3 K/DA star levels
                ObservedUnit {
                    name: "Evelynn".into(),
                    stars: 3,
                    cost: Some(1),
                    items: vec![],
                },
                // Neeko 1★ contributes 1 K/DA star level
                ObservedUnit {
                    name: "Neeko".into(),
                    stars: 1,
                    cost: Some(1),
                    items: vec![],
                },
                // Ekko 2★ with K/DA Emblem contributes +2 K/DA star levels => total 6/7 K/DA!
                ObservedUnit {
                    name: "Ekko".into(),
                    stars: 2,
                    cost: Some(3),
                    items: vec!["K/DA Emblem".into()],
                },
                // Baron Nashor (7-cost) takes 2 team slots!
                ObservedUnit {
                    name: "Baron Nashor".into(),
                    stars: 1,
                    cost: Some(7),
                    items: vec![],
                },
                // Summon takes 0 team slots!
                ObservedUnit {
                    name: "Tibbers".into(),
                    stars: 1,
                    cost: Some(0),
                    items: vec![],
                },
            ],
            bench: vec![ObservedUnit {
                name: "Seraphine".into(),
                stars: 1,
                cost: Some(2),
                items: vec![],
            }],
            shop: vec![ShopCard {
                slot: 1,
                name: "Baron Nashor".into(),
                cost: Some(7),
            }],
            ..Default::default()
        }
        .sanitized();

        assert_eq!(obs.board[3].cost, Some(7));
        assert_eq!(obs.shop[0].cost, Some(7));

        let syn = evaluate_synergies(&obs, &champs, &traits, &[], &[], None, &[]);
        // 1 (Evelynn) + 1 (Neeko) + 1 (Ekko) + 2 (Baron Nashor) + 0 (Tibbers) = 5 used slots out of 7!
        assert_eq!(syn.used_team_slots, 5);
        assert_eq!(syn.open_team_slots, 2);

        let kda = syn
            .active_traits
            .iter()
            .find(|t| t.trait_name == "K/DA")
            .expect("K/DA active");
        assert_eq!(kda.count, 6);
        assert_eq!(kda.active_breakpoint, Some(5));
        assert_eq!(kda.next_breakpoint, Some(7));

        let kda_bp = syn
            .one_off_breakpoints
            .iter()
            .find(|bp| bp.trait_name == "K/DA")
            .expect("+1 K/DA breakpoint detected");
        assert_eq!(kda_bp.current, 6);
        assert_eq!(kda_bp.next_breakpoint, 7);
        assert_eq!(kda_bp.suggested_unit.as_deref(), Some("Seraphine"));
        assert_eq!(kda_bp.available_now.as_deref(), Some("BENCH"));
        // Open team slots == 2 -> Seraphine on bench is automatically recommended for board_in!
        assert!(syn.recommended_board_in.contains(&"Seraphine".to_string()));
    }

    #[test]
    fn top4_emergency_all_in_classification_and_econ_math() {
        let champs = sample_champions();
        let by_key: HashMap<String, ChampionCatalogEntry> = champs
            .into_iter()
            .map(|c| (normalize_key(&c.name), c))
            .collect();
        let tables = SetMechanicsTables::default();

        let obs = BoardObservation {
            stage: "4-3".into(),
            hp: 21,
            gold: 27,
            level: 7,
            xp_current: Some(44),
            xp_needed: Some(60),
            components: vec![
                "B.F. Sword".into(),
                "Recurve Bow".into(),
                "Chain Vest".into(),
            ],
            bench: vec![ObservedUnit {
                name: "Ekko".into(),
                stars: 1,
                cost: Some(3),
                items: vec![],
            }],
            ..Default::default()
        };

        let survival = evaluate_survival(&obs, None, &by_key, None);
        assert_eq!(survival.mode, SurvivalMode::Top4EmergencyAllIn);
        assert_eq!(survival.recommended_gold_floor, 0);
        assert_eq!(survival.slam_urgency, "IMMEDIATE_ALL_SLAM");

        let econ = evaluate_econ_mechanics(&obs, &tables, &by_key, None, Some("Ekko"));
        // 60 - 44 = 16 XP remaining -> 16g to level 8; player has 27g -> can level with 11g left
        assert_eq!(econ.xp_remaining, Some(16));
        assert_eq!(econ.gold_to_next_level, Some(16));
        assert!(econ.can_level_this_turn);
        assert_eq!(econ.gold_after_level, Some(11));
        assert_eq!(econ.interest_now, 2);
        assert_eq!(econ.gold_to_next_interest_breakpoint, 3);
        assert_eq!(econ.bench_sellable_for_interest, vec!["Ekko".to_string()]);
        assert!(econ.carry_hit_prob_per_roll_now_pct.unwrap() > 10.0);
    }

    #[test]
    fn dual_form_akali_disambiguates_kda_vs_true_damage_by_board_and_comp() {
        let champs = vec![
            ChampionCatalogEntry {
                api_name: "DA_19_Ahri".into(),
                name: "Ahri".into(),
                cost: 4,
                is_playable: true,
                team_size: 1,
                traits: vec!["K/DA".into(), "Choreographer".into()],
                trait_api_names: vec!["DA_KDA19".into(), "DA_Choreographer19".into()],
                ..Default::default()
            },
            ChampionCatalogEntry {
                api_name: "DA_Leona19".into(),
                name: "Leona".into(),
                cost: 4,
                is_playable: true,
                team_size: 1,
                traits: vec!["K/DA".into(), "Bodyguard".into(), "Manager".into()],
                trait_api_names: vec![
                    "DA_KDA19".into(),
                    "DA_Bodyguard19".into(),
                    "DA_Manager19".into(),
                ],
                ..Default::default()
            },
            ChampionCatalogEntry {
                api_name: "DA_Ekko19".into(),
                name: "Ekko".into(),
                cost: 3,
                is_playable: true,
                team_size: 1,
                traits: vec!["True Damage".into(), "Juggernaut".into()],
                trait_api_names: vec!["DA_TrueDamage19".into(), "DA_Juggernaut19".into()],
                ..Default::default()
            },
            ChampionCatalogEntry {
                api_name: "DA_Yasuo19".into(),
                name: "Yasuo".into(),
                cost: 4,
                is_playable: true,
                team_size: 1,
                traits: vec!["True Damage".into(), "Slayer".into()],
                trait_api_names: vec!["DA_TrueDamage19".into(), "DA_Slayer19".into()],
                ..Default::default()
            },
            ChampionCatalogEntry {
                api_name: "DA_AkaliKDA19".into(),
                name: "Akali".into(),
                cost: 5,
                is_playable: true,
                team_size: 1,
                traits: vec!["K/DA".into()],
                trait_api_names: vec!["DA_KDA19".into()],
                ..Default::default()
            },
            ChampionCatalogEntry {
                api_name: "DA_Akali_TrueDamage19".into(),
                name: "Akali".into(),
                cost: 5,
                is_playable: true,
                team_size: 1,
                traits: vec!["True Damage".into(), "Freestyle".into()],
                trait_api_names: vec![
                    "DA_TrueDamage19".into(),
                    "DA_Akali_TrueDamage19_UniqueTrait".into(),
                ],
                ..Default::default()
            },
        ];
        let traits = vec![
            TraitCatalogEntry {
                api_name: "DA_KDA19".into(),
                name: "K/DA".into(),
                breakpoints: vec![3, 5, 7, 10],
                counts_star_levels: true,
                ..Default::default()
            },
            TraitCatalogEntry {
                api_name: "DA_TrueDamage19".into(),
                name: "True Damage".into(),
                breakpoints: vec![3, 5],
                counts_star_levels: false,
                ..Default::default()
            },
            TraitCatalogEntry {
                api_name: "DA_Akali_TrueDamage19_UniqueTrait".into(),
                name: "Freestyle".into(),
                breakpoints: vec![1],
                counts_star_levels: false,
                ..Default::default()
            },
        ];

        // 1) K/DA board: [Ahri 2★, Leona 2★, Akali 1★] -> selects DA_AkaliKDA19 -> K/DA 5!
        let kda_obs = BoardObservation {
            stage: "4-5".into(),
            hp: 60,
            gold: 30,
            level: 8,
            board: vec![
                ObservedUnit {
                    name: "Ahri".into(),
                    stars: 2,
                    cost: Some(4),
                    items: vec![],
                },
                ObservedUnit {
                    name: "Leona".into(),
                    stars: 2,
                    cost: Some(4),
                    items: vec![],
                },
                ObservedUnit {
                    name: "Akali".into(),
                    stars: 1,
                    cost: Some(5),
                    items: vec![],
                },
            ],
            ..Default::default()
        };
        let kda_map = build_disambiguated_champion_map(&champs, &traits, &[], &[], &kda_obs, None);
        assert_eq!(kda_map.get("akali").unwrap().api_name, "DA_AkaliKDA19");
        let kda_syn = evaluate_synergies(&kda_obs, &champs, &traits, &[], &[], None, &[]);
        let kda_trait = kda_syn
            .active_traits
            .iter()
            .find(|t| t.trait_name == "K/DA")
            .expect("K/DA active");
        assert_eq!(kda_trait.count, 5);
        assert_eq!(kda_trait.active_breakpoint, Some(5));
        assert!(!kda_syn
            .active_traits
            .iter()
            .any(|t| t.trait_name == "True Damage"));

        // 2) True Damage board: [Ekko 2★, Yasuo 2★, Akali 1★] -> selects DA_Akali_TrueDamage19 -> True Damage 3 + Freestyle 1!
        let td_obs = BoardObservation {
            stage: "4-5".into(),
            hp: 60,
            gold: 30,
            level: 8,
            board: vec![
                ObservedUnit {
                    name: "Ekko".into(),
                    stars: 2,
                    cost: Some(3),
                    items: vec![],
                },
                ObservedUnit {
                    name: "Yasuo".into(),
                    stars: 2,
                    cost: Some(4),
                    items: vec![],
                },
                ObservedUnit {
                    name: "Akali".into(),
                    stars: 1,
                    cost: Some(5),
                    items: vec![],
                },
            ],
            ..Default::default()
        };
        let td_map = build_disambiguated_champion_map(&champs, &traits, &[], &[], &td_obs, None);
        assert_eq!(
            td_map.get("akali").unwrap().api_name,
            "DA_Akali_TrueDamage19"
        );
        let td_syn = evaluate_synergies(&td_obs, &champs, &traits, &[], &[], None, &[]);
        let td_trait = td_syn
            .active_traits
            .iter()
            .find(|t| t.trait_name == "True Damage")
            .expect("True Damage active");
        assert_eq!(td_trait.count, 3);
        assert_eq!(td_trait.active_breakpoint, Some(3));
        assert!(td_syn
            .active_traits
            .iter()
            .any(|t| t.trait_name == "Freestyle" && t.active_breakpoint == Some(1)));
    }

    #[test]
    fn sell_bench_resolves_remaining_trash_units_after_board_in_and_6cost_roll_odds_work() {
        let mut tables = SetMechanicsTables::default();
        tables.pool_by_cost.insert(
            6,
            PoolBucket {
                cost: 6,
                copies_per_champion: 9,
                distinct_champions: 3,
            },
        );
        let prob_6 = compute_carry_roll_probability_pct(&tables, 8, 6, 0, 0);
        assert!(prob_6.is_some_and(|p| p > 0.0));

        let champs = sample_champions();
        let traits = sample_traits();
        // 27g -> needs 3g for 30g interest. Open board slot filled by Ekko (3g) via board_in;
        // remaining bench units Seraphine (2g) + Neeko (1g) = 3g must still be recommended in sell_bench!
        let obs = BoardObservation {
            stage: "3-5".into(),
            hp: 72,
            gold: 27,
            level: 4,
            max_team_size: Some(2),
            board: vec![
                ObservedUnit {
                    name: "Evelynn".into(),
                    stars: 2,
                    cost: Some(1),
                    items: vec![],
                },
                ObservedUnit {
                    name: "Tibbers".into(),
                    stars: 2,
                    cost: Some(0),
                    items: vec![],
                },
            ],
            bench: vec![
                ObservedUnit {
                    name: "Ekko".into(),
                    stars: 2,
                    cost: Some(3),
                    items: vec![],
                },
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
            ..Default::default()
        }
        .sanitized();

        assert_eq!(obs.board[1].cost, Some(0));
        let syn = evaluate_synergies(&obs, &champs, &traits, &[], &[], None, &[]);
        assert_eq!(syn.recommended_board_in, vec!["Ekko".to_string()]);
        assert_eq!(
            syn.recommended_sell_bench,
            vec!["Seraphine".to_string(), "Neeko".to_string()]
        );
    }

    #[test]
    fn sell_bench_protects_unknown_pairs_two_star_and_early_units() {
        let champs = sample_champions();
        let comp = CompGuide {
            slug: "test-early".into(),
            name: "Test Early".into(),
            early_units: vec![crate::domain::UnitSpec {
                name: "Neeko".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let obs = BoardObservation {
            stage: "2-3".into(),
            hp: 90,
            gold: 18, // 2g short of 20g breakpoint
            level: 4,
            board: vec![ObservedUnit {
                name: "Seraphine".into(),
                stars: 1,
                cost: Some(2),
                items: vec![],
            }],
            bench: vec![
                // Must NEVER sell unknown Unit_* placeholder
                ObservedUnit {
                    name: "Unit_bench:1".into(),
                    stars: 1,
                    cost: Some(1),
                    items: vec![],
                },
                // Must NEVER sell a pair (Seraphine already on board!)
                ObservedUnit {
                    name: "Seraphine".into(),
                    stars: 1,
                    cost: Some(2),
                    items: vec![],
                },
                // Must NEVER sell an early_unit of the active comp
                ObservedUnit {
                    name: "Neeko".into(),
                    stars: 1,
                    cost: Some(1),
                    items: vec![],
                },
                // Must NEVER sell a 2-star unit
                ObservedUnit {
                    name: "Ekko".into(),
                    stars: 2,
                    cost: Some(3),
                    items: vec![],
                },
            ],
            ..Default::default()
        };
        let champs_map: HashMap<String, ChampionCatalogEntry> = champs
            .into_iter()
            .map(|c| (normalize_key(&c.name), c))
            .collect();
        let sellable = solve_bench_sellable_for_interest(&obs, &champs_map, Some(&comp), &[]);
        assert!(
            sellable.is_empty(),
            "Expected zero protected bench units sold, got: {sellable:?}"
        );
    }

    #[test]
    fn board_swap_never_benches_two_star_or_itemized_core_for_one_star_filler() {
        let champs = sample_champions();
        let traits = sample_traits();
        let comp = CompGuide {
            slug: "test-core".into(),
            name: "Test Core".into(),
            core_units: vec![crate::domain::UnitSpec {
                name: "Evelynn".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let obs = BoardObservation {
            stage: "1-5".into(),
            hp: 100,
            gold: 10,
            level: 1,
            max_team_size: Some(1),
            board: vec![ObservedUnit {
                name: "Evelynn".into(),
                stars: 2,
                cost: Some(1),
                items: vec!["Infinity Edge".into()],
            }],
            bench: vec![ObservedUnit {
                name: "Ekko".into(),
                stars: 1,
                cost: Some(3),
                items: vec![],
            }],
            ..Default::default()
        };
        let syn = evaluate_synergies(&obs, &champs, &traits, &[], &[], Some(&comp), &[]);
        assert!(
            syn.recommended_board_out.is_empty(),
            "1-star bench unit must NEVER bench a 2-star itemized core unit! got: {:?}",
            syn.recommended_board_out
        );
    }

    #[test]
    fn full_bench_clears_weakest_offcomp_unit_so_carry_buys_never_lock() {
        let champs = sample_champions();
        let traits = sample_traits();
        let comp = CompGuide {
            slug: "test-viego".into(),
            name: "Slayer Viego".into(),
            core_units: vec![crate::domain::UnitSpec {
                name: "Ekko".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let obs = BoardObservation {
            stage: "2-1".into(),
            hp: 100,
            gold: 30, // Exact 30g interest breakpoint -> interest solver returns empty
            level: 5,
            max_team_size: Some(1),
            board: vec![ObservedUnit {
                name: "Ekko".into(),
                stars: 2,
                cost: Some(3),
                items: vec![],
            }],
            bench: vec![
                ObservedUnit { name: "Ekko".into(), stars: 1, cost: Some(3), items: vec![] },
                ObservedUnit { name: "Evelynn".into(), stars: 1, cost: Some(1), items: vec![] },
                ObservedUnit { name: "Seraphine".into(), stars: 1, cost: Some(2), items: vec![] },
                ObservedUnit { name: "Neeko".into(), stars: 1, cost: Some(1), items: vec![] },
                ObservedUnit { name: "Neeko".into(), stars: 1, cost: Some(1), items: vec![] },
                ObservedUnit { name: "Seraphine".into(), stars: 1, cost: Some(2), items: vec![] },
                ObservedUnit { name: "Akali".into(), stars: 1, cost: Some(4), items: vec![] },
            ],
            ..Default::default()
        };
        let syn = evaluate_synergies(&obs, &champs, &traits, &[], &[], Some(&comp), &[]);
        assert_eq!(
            syn.recommended_sell_bench,
            vec!["Evelynn".to_string()],
            "Expected weakest unpaired off-comp 1-cost Evelynn cleared when bench has 7 units"
        );
    }
}
