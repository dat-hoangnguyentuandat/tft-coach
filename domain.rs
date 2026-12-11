use crate::mechanics::{
    EconMechanicsReport, SetMechanicsTables, SurvivalReport, SynergyBreakpoint, SynergyReport,
};
use crate::recipes::normalize_key;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub fn flex_string<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    match value {
        serde_json::Value::String(s) => Ok(s),
        serde_json::Value::Number(n) => Ok(n.to_string()),
        serde_json::Value::Bool(b) => Ok(b.to_string()),
        serde_json::Value::Null => Ok(String::new()),
        other => Ok(other.to_string()),
    }
}

pub fn flex_i32<'de, D>(deserializer: D) -> Result<i32, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    match value {
        serde_json::Value::Number(n) => Ok(n.as_i64().unwrap_or(0) as i32),
        serde_json::Value::String(s) => {
            let digits: String = s
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '-')
                .collect();
            Ok(digits.parse::<i32>().unwrap_or(0))
        }
        _ => Ok(0),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CoachingLanguage {
    Vi,
    En,
}

impl Default for CoachingLanguage {
    fn default() -> Self {
        Self::Vi
    }
}

impl CoachingLanguage {
    pub fn from_loose(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "en" | "eng" | "english" | "en-us" | "en_us" => Self::En,
            _ => Self::Vi,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Vi => "vi",
            Self::En => "en",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UnitSpec {
    pub api_name: String,
    pub name: String,
    pub stars: u8,
    pub board_index: Option<i32>,
    #[serde(default)]
    pub items: Vec<String>,
    #[serde(default)]
    pub cost: Option<u8>,
    #[serde(default)]
    pub traits: Vec<String>,
    #[serde(default)]
    pub item_api_names: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ItemHolderPlan {
    pub holder: String,
    pub holder_api_name: String,
    #[serde(default)]
    pub items: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CompGuide {
    pub name: String,
    pub slug: String,
    pub patch: String,
    pub set_number: i64,
    pub tier: String,
    pub playstyle: String,
    pub difficulty: String,
    #[serde(default)]
    pub core_units: Vec<UnitSpec>,
    #[serde(default)]
    pub optional_units: Vec<UnitSpec>,
    #[serde(default)]
    pub augments: Vec<String>,
    #[serde(default)]
    pub augment_api_names: Vec<String>,
    #[serde(default)]
    pub augment_priority: Vec<String>,
    #[serde(default)]
    pub early_units: Vec<UnitSpec>,
    #[serde(default)]
    pub item_priority: Vec<ItemHolderPlan>,
    #[serde(default)]
    pub positioning: Vec<UnitSpec>,
    #[serde(default)]
    pub stage_2: String,
    #[serde(default)]
    pub stage_3: String,
    #[serde(default)]
    pub stage_4: String,
    #[serde(default)]
    pub tips: Vec<String>,
    #[serde(default)]
    pub source_url: String,
    #[serde(default)]
    pub fetched_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ItemMeta {
    pub name: String,
    #[serde(default)]
    pub name_vi: String,
    pub api_name: String,
    pub tier: String,
    pub item_type: String,
    #[serde(default)]
    pub components: Vec<String>,
    #[serde(default)]
    pub component_api_names: Vec<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub stats_summary: String,
    #[serde(default)]
    pub granted_trait: Option<String>,
    #[serde(default)]
    pub is_unique: bool,
    #[serde(default)]
    pub icon_url: String,
    #[serde(default)]
    pub fallback_icon_url: String,
    pub patch: String,
    pub set_number: i64,
    pub source_url: String,
    pub fetched_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AugmentMeta {
    pub name: String,
    #[serde(default)]
    pub name_vi: String,
    pub api_name: String,
    pub tier: String,
    pub augment_tier: i64,
    pub stage: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub icon_url: String,
    #[serde(default)]
    pub fallback_icon_url: String,
    pub patch: String,
    pub set_number: i64,
    pub source_url: String,
    pub fetched_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ChampionCatalogEntry {
    pub api_name: String,
    pub name: String,
    #[serde(default)]
    pub name_vi: String,
    pub cost: u8,
    #[serde(default)]
    pub is_playable: bool,
    #[serde(default)]
    pub team_size: u8,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub traits: Vec<String>,
    #[serde(default)]
    pub trait_api_names: Vec<String>,
    #[serde(default)]
    pub trait_contributions: BTreeMap<String, u8>,
    #[serde(default)]
    pub ability_name: String,
    #[serde(default)]
    pub ability_desc: String,
    #[serde(default)]
    pub unlock_condition: Option<String>,
    #[serde(default)]
    pub recommended_items: Vec<String>,
    #[serde(default)]
    pub icon_url: String,
    #[serde(default)]
    pub fallback_icon_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TraitCatalogEntry {
    pub api_name: String,
    pub name: String,
    #[serde(default)]
    pub name_vi: String,
    #[serde(default)]
    pub trait_type: String,
    #[serde(default)]
    pub breakpoints: Vec<u8>,
    #[serde(default)]
    pub counts_star_levels: bool,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub effects: Vec<String>,
    #[serde(default)]
    pub icon_url: String,
    #[serde(default)]
    pub fallback_icon_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AssetCatalog {
    pub set_number: Option<i64>,
    pub patch: Option<String>,
    #[serde(default)]
    pub champions: Vec<ChampionCatalogEntry>,
    #[serde(default)]
    pub traits: Vec<TraitCatalogEntry>,
    #[serde(default)]
    pub items: Vec<ItemMeta>,
    #[serde(default)]
    pub augments: Vec<AugmentMeta>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ItemRecipe {
    pub result_name: String,
    pub result_api_name: String,
    pub component_a: String,
    pub component_b: String,
    pub is_emblem: bool,
    #[serde(default)]
    pub granted_trait: Option<String>,
    pub provenance: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SyncedDataset {
    pub patch: String,
    pub set_number: i64,
    pub fetched_at: String,
    pub source_updated_at: String,
    pub comps: Vec<CompGuide>,
    pub items: Vec<ItemMeta>,
    pub augments: Vec<AugmentMeta>,
    pub recipes: Vec<ItemRecipe>,
    #[serde(default)]
    pub champions: Vec<ChampionCatalogEntry>,
    #[serde(default)]
    pub traits: Vec<TraitCatalogEntry>,
    #[serde(default)]
    pub mechanics_tables: Option<SetMechanicsTables>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct StoreStatus {
    pub patch: Option<String>,
    pub set_number: Option<i64>,
    pub updated_at: Option<String>,
    pub stale: bool,
    pub comp_count: usize,
    pub item_count: usize,
    pub augment_count: usize,
    pub recipe_count: usize,
    #[serde(default)]
    pub champion_count: usize,
    #[serde(default)]
    pub trait_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ObservedUnit {
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_stars")]
    pub stars: u8,
    #[serde(default)]
    pub cost: Option<u8>,
    #[serde(default)]
    pub items: Vec<String>,
}

fn default_stars() -> u8 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ShopCard {
    #[serde(default)]
    pub slot: u8,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub cost: Option<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CarouselEntry {
    #[serde(default, alias = "unit", alias = "name")]
    pub champion: String,
    #[serde(default)]
    pub item: String,
    #[serde(default)]
    pub cost: Option<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UnitSlotPosition {
    #[serde(default)]
    pub name: String,
    /// `"board"` or `"bench"`
    #[serde(default)]
    pub location: String,
    /// 0..=3 (0 = frontline row, 3 = backline row)
    #[serde(default)]
    pub board_row: Option<u8>,
    /// 0..=6 (left to right)
    #[serde(default)]
    pub board_col: Option<u8>,
    /// 1..=9 (left to right)
    #[serde(default)]
    pub bench_slot: Option<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ItemBenchSlot {
    /// 1..=10 (item bench index)
    #[serde(default)]
    pub slot: u8,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub is_component: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LobbySignals {
    #[serde(default)]
    pub alive_players: Option<u8>,
    #[serde(default)]
    pub current_placement: Option<u8>,
    #[serde(default)]
    pub contested_traits: Vec<String>,
    #[serde(default)]
    pub contested_units: Vec<String>,
    #[serde(default)]
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct BoardObservation {
    #[serde(default, deserialize_with = "flex_string")]
    pub stage: String,
    #[serde(default, deserialize_with = "flex_i32")]
    pub hp: i32,
    #[serde(default, deserialize_with = "flex_i32")]
    pub gold: i32,
    #[serde(default, deserialize_with = "flex_i32")]
    pub level: i32,
    #[serde(default)]
    pub xp_current: Option<i32>,
    #[serde(default)]
    pub xp_needed: Option<i32>,
    #[serde(default)]
    pub max_team_size: Option<i32>,
    #[serde(default)]
    pub free_rerolls: Option<u8>,
    #[serde(default)]
    pub streak: Option<String>,
    #[serde(default)]
    pub screen_phase: Option<String>,
    #[serde(default)]
    pub board: Vec<ObservedUnit>,
    #[serde(default)]
    pub bench: Vec<ObservedUnit>,
    #[serde(default)]
    pub shop: Vec<ShopCard>,
    #[serde(default)]
    pub components: Vec<String>,
    #[serde(default)]
    pub completed_items: Vec<String>,
    #[serde(default)]
    pub active_traits: Vec<String>,
    #[serde(default)]
    pub selected_augments: Vec<String>,
    #[serde(default)]
    pub augment_choices: Vec<String>,
    #[serde(default)]
    pub carousel_choices: Vec<CarouselEntry>,
    #[serde(default)]
    pub armory_choices: Vec<String>,
    #[serde(default)]
    pub unit_positions: Vec<UnitSlotPosition>,
    #[serde(default)]
    pub item_bench_slots: Vec<ItemBenchSlot>,
    #[serde(default)]
    pub lobby_signals: Option<LobbySignals>,
}

impl BoardObservation {
    pub fn sanitized(mut self) -> Self {
        self.stage = self.stage.trim().to_string();
        if self.stage.is_empty() {
            self.stage = "unknown".to_string();
        }
        self.hp = self.hp.clamp(0, 150);
        self.gold = self.gold.clamp(0, 300);
        self.level = self.level.clamp(1, 11);
        self.screen_phase = self
            .screen_phase
            .take()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        for unit in &mut self.board {
            unit.name = unit.name.trim().to_string();
            unit.stars = unit.stars.clamp(1, 4);
            if let Some(cost) = unit.cost {
                unit.cost = Some(cost.clamp(0, 10));
            }
            unit.items.retain(|it| !it.trim().is_empty());
            unit.items.truncate(3);
        }
        self.board.retain(|u| !u.name.is_empty());
        self.board.truncate(14);

        for unit in &mut self.bench {
            unit.name = unit.name.trim().to_string();
            unit.stars = unit.stars.clamp(1, 4);
            if let Some(cost) = unit.cost {
                unit.cost = Some(cost.clamp(0, 10));
            }
            unit.items.retain(|it| !it.trim().is_empty());
            unit.items.truncate(3);
        }
        self.bench.retain(|u| !u.name.is_empty());
        self.bench.truncate(10);

        self.shop.retain(|card| !card.name.trim().is_empty());
        self.shop.truncate(5);
        for (idx, card) in self.shop.iter_mut().enumerate() {
            card.name = card.name.trim().to_string();
            if card.slot == 0 {
                card.slot = (idx + 1) as u8;
            }
            if let Some(cost) = card.cost {
                card.cost = Some(cost.clamp(1, 10));
            }
        }

        self.components.retain(|c| !c.trim().is_empty());
        self.components.truncate(20);
        self.completed_items.retain(|c| !c.trim().is_empty());
        self.completed_items.truncate(20);
        self.augment_choices.retain(|c| !c.trim().is_empty());
        self.augment_choices.truncate(4);
        self.armory_choices.retain(|c| !c.trim().is_empty());
        self.armory_choices.truncate(6);

        self.carousel_choices
            .retain(|c| !c.champion.trim().is_empty() || !c.item.trim().is_empty());
        self.carousel_choices.truncate(10);
        for entry in &mut self.carousel_choices {
            entry.champion = entry.champion.trim().to_string();
            entry.item = entry.item.trim().to_string();
            if let Some(cost) = entry.cost {
                entry.cost = Some(cost.clamp(1, 10));
            }
        }

        self.unit_positions.retain(|p| !p.name.trim().is_empty());
        self.unit_positions.truncate(24);
        for pos in &mut self.unit_positions {
            pos.name = pos.name.trim().to_string();
            pos.location = pos.location.trim().to_ascii_lowercase();
            if let Some(r) = pos.board_row {
                pos.board_row = Some(r.min(3));
            }
            if let Some(c) = pos.board_col {
                pos.board_col = Some(c.min(6));
            }
            if let Some(s) = pos.bench_slot {
                pos.bench_slot = Some(s.clamp(1, 9));
            }
        }

        self.item_bench_slots.retain(|it| !it.name.trim().is_empty());
        self.item_bench_slots.truncate(12);
        for (idx, it) in self.item_bench_slots.iter_mut().enumerate() {
            it.name = it.name.trim().to_string();
            if it.slot == 0 {
                it.slot = ((idx + 1) as u8).min(10);
            } else {
                it.slot = it.slot.clamp(1, 10);
            }
        }

        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TempoBenchmark {
    pub stage: String,
    pub top4_avg_level: f32,
    pub top4_avg_hp: f32,
    pub bot4_avg_hp: Option<f32>,
    pub provenance: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TempoEvaluation {
    pub benchmark: TempoBenchmark,
    pub hp_delta_vs_top4: f32,
    pub level_delta_vs_top4: f32,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MatchMemorySnapshot {
    pub match_round_count: usize,
    pub locked_comp_slug: Option<String>,
    pub locked_comp_name: Option<String>,
    pub locked_carry: Option<String>,
    pub hp_delta_last_round: Option<i32>,
    pub recent_stages: Vec<String>,
    #[serde(default)]
    pub user_locked_comp_slug: Option<String>,
    #[serde(default)]
    pub contested_comps: Vec<String>,
    #[serde(default)]
    pub coaching_language: CoachingLanguage,
    #[serde(default)]
    pub last_top_comp_slug: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompCandidate {
    pub rank: usize,
    pub name: String,
    pub slug: String,
    pub tier: String,
    pub playstyle: String,
    pub fit_label: String,
    pub score: i32,
    pub is_locked_line: bool,
    #[serde(default)]
    pub is_contested: bool,
    pub core_units: Vec<String>,
    pub early_units: Vec<String>,
    pub primary_carry: String,
    pub carry_bis_items: Vec<String>,
    pub frontline_units: Vec<String>,
    /// Exact TFTAcademy 3rd-party hex placement map (`normalize_key(unit_name)` -> `(row 0..=3, col 0..=6)`).
    #[serde(default)]
    pub unit_hexes: BTreeMap<String, (u8, u8)>,
    pub stage_tip: String,
    pub reasons: Vec<String>,
    pub source_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct HudCandidateSummary {
    #[serde(default)]
    pub rank: usize,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub slug: String,
    #[serde(default)]
    pub tier: String,
    #[serde(default)]
    pub playstyle: String,
    #[serde(default)]
    pub fit_label: String,
    #[serde(default)]
    pub score: i32,
    #[serde(default)]
    pub is_locked_line: bool,
    #[serde(default)]
    pub is_contested: bool,
    #[serde(default)]
    pub primary_carry: String,
    #[serde(default)]
    pub core_units: Vec<String>,
}

impl HudCandidateSummary {
    pub fn from_candidate(cand: &CompCandidate) -> Self {
        Self {
            rank: cand.rank,
            name: cand.name.clone(),
            slug: cand.slug.clone(),
            tier: cand.tier.clone(),
            playstyle: cand.playstyle.clone(),
            fit_label: cand.fit_label.clone(),
            score: cand.score,
            is_locked_line: cand.is_locked_line,
            is_contested: cand.is_contested,
            primary_carry: cand.primary_carry.clone(),
            core_units: cand.core_units.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CraftableSlam {
    pub item_name: String,
    pub component_a: String,
    pub component_b: String,
    pub tier: String,
    pub recommended_holder: String,
    pub priority_rank: Option<usize>,
    pub verdict: String,
    pub why: String,
    pub provenance: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShopEvaluation {
    pub slot: u8,
    pub name: String,
    pub cost: Option<u8>,
    pub owned_copies: usize,
    pub verdict: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AugmentEvaluation {
    pub index: usize,
    pub name: String,
    pub verdict: String,
    pub tier: Option<String>,
    pub is_comp_specific: bool,
    #[serde(default)]
    pub description: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ChampionGlossaryEntry {
    pub name: String,
    pub cost: u8,
    pub team_size: u8,
    pub role: String,
    pub traits: Vec<String>,
    pub ability_summary: String,
    #[serde(default)]
    pub unlock_condition: Option<String>,
    #[serde(default)]
    pub recommended_items: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ItemGlossaryEntry {
    pub name: String,
    pub item_type: String,
    pub tier: String,
    pub components: Vec<String>,
    pub stats_summary: String,
    pub description: String,
    #[serde(default)]
    pub granted_trait: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroundedPacket {
    pub patch: Option<String>,
    pub set_number: Option<i64>,
    pub observation: BoardObservation,
    pub tempo: Option<TempoEvaluation>,
    pub survival: SurvivalReport,
    pub econ_mechanics: EconMechanicsReport,
    pub synergy: SynergyReport,
    pub memory: MatchMemorySnapshot,
    pub top_candidates: Vec<CompCandidate>,
    pub legal_crafts: Vec<CraftableSlam>,
    pub shop_evaluations: Vec<ShopEvaluation>,
    pub augment_evaluations: Vec<AugmentEvaluation>,
    #[serde(default)]
    pub relevant_champions: Vec<ChampionGlossaryEntry>,
    #[serde(default)]
    pub relevant_items: Vec<ItemGlossaryEntry>,
    pub deterministic_econ_action: String,
    pub deterministic_econ_reason: String,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct HudShopAction {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub cost: Option<u8>,
    #[serde(default)]
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct HudItemSlam {
    #[serde(default)]
    pub item: String,
    #[serde(default)]
    pub target_unit: String,
    #[serde(default)]
    pub consumes: Vec<String>,
    #[serde(default)]
    pub why: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CoachDecision {
    #[serde(default)]
    pub target_comp: String,
    #[serde(default)]
    pub comp_confidence: String,
    #[serde(default)]
    pub econ_action: String,
    #[serde(default)]
    pub econ_details: String,
    #[serde(default)]
    pub shop_actions: Vec<HudShopAction>,
    #[serde(default)]
    pub sell_bench: Vec<String>,
    #[serde(default)]
    pub board_in: Vec<String>,
    #[serde(default)]
    pub board_out: Vec<String>,
    #[serde(default)]
    pub carry: Option<String>,
    #[serde(default)]
    pub frontline: Vec<String>,
    #[serde(default)]
    pub item_slams: Vec<HudItemSlam>,
    #[serde(default)]
    pub augment_pick: Option<String>,
    #[serde(default)]
    pub positioning_tips: Vec<String>,
    #[serde(default)]
    pub reasoning_trace: Option<String>,
    #[serde(default)]
    pub raw_advice: String,
    #[serde(default)]
    pub guard_repairs: Vec<String>,
    #[serde(default)]
    pub active_reasoning_model: String,
    #[serde(default)]
    pub active_perception_model: Option<String>,
    #[serde(default)]
    pub latency_ms: u64,
}

/// Exact JSON wire format expected by `tft-ai-coach` React HUD (`LiveCoachAdvice`).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LiveHudAdvice {
    #[serde(default)]
    pub timestamp: String,
    #[serde(default, deserialize_with = "flex_string")]
    pub stage: String,
    #[serde(default, deserialize_with = "flex_string")]
    pub hp: String,
    #[serde(default, deserialize_with = "flex_string")]
    pub gold: String,
    #[serde(default, deserialize_with = "flex_string")]
    pub level: String,
    #[serde(default)]
    pub target_comp: String,
    #[serde(default, deserialize_with = "flex_string")]
    pub target_comp_slug: String,
    #[serde(default)]
    pub comp_confidence: String,
    #[serde(default)]
    pub econ_action: String,
    #[serde(default)]
    pub econ_details: String,
    #[serde(default)]
    pub shop_actions: Vec<HudShopAction>,
    #[serde(default)]
    pub item_slams: Vec<HudItemSlam>,
    #[serde(default)]
    pub positioning_tips: Vec<String>,
    #[serde(default)]
    pub raw_advice: String,
    #[serde(default)]
    pub tempo_mode: String,
    #[serde(default)]
    pub tempo_label: String,
    #[serde(default)]
    pub lives_left: u8,
    #[serde(default)]
    pub hp_delta_vs_top4: Option<f32>,
    #[serde(default)]
    pub level_delta_vs_top4: Option<f32>,
    #[serde(default)]
    pub gold_to_next_level: Option<i32>,
    #[serde(default)]
    pub carry_hit_odds_pct: Option<f32>,
    #[serde(default)]
    pub synergy_breakpoints: Vec<SynergyBreakpoint>,
    #[serde(default)]
    pub board_in: Vec<String>,
    #[serde(default)]
    pub board_out: Vec<String>,
    #[serde(default)]
    pub sell_bench: Vec<String>,
    #[serde(default)]
    pub carry: Option<String>,
    #[serde(default)]
    pub augment_pick: Option<String>,
    #[serde(default)]
    pub candidates: Vec<HudCandidateSummary>,
    #[serde(default)]
    pub locked_comp_slug: Option<String>,
    #[serde(default)]
    pub contested_comp_slugs: Vec<String>,
    #[serde(default)]
    pub model_used: String,
    #[serde(default)]
    pub latency_ms: u64,
}

impl CoachDecision {
    pub fn to_live_hud_advice(&self, packet: &GroundedPacket, lang: CoachingLanguage) -> LiveHudAdvice {
        let obs = &packet.observation;
        let mut tips = self.positioning_tips.clone();
        let is_vi = matches!(lang, CoachingLanguage::Vi);

        if !self.board_in.is_empty() || !self.board_out.is_empty() {
            let mut swap_parts = Vec::new();
            if !self.board_in.is_empty() {
                swap_parts.push(if is_vi {
                    format!("Vào sân: {}", self.board_in.join(", "))
                } else {
                    format!("In: {}", self.board_in.join(", "))
                });
            }
            if !self.board_out.is_empty() {
                swap_parts.push(if is_vi {
                    format!("Ra chờ: {}", self.board_out.join(", "))
                } else {
                    format!("Out: {}", self.board_out.join(", "))
                });
            }
            let prefix = if is_vi { "Đổi sân" } else { "Board swap" };
            tips.insert(0, format!("{prefix} — {}", swap_parts.join(" | ")));
        }
        if !self.sell_bench.is_empty() {
            let label = if is_vi { "Bán chốt lợi tức" } else { "Sell bench" };
            tips.push(format!("{label}: {}", self.sell_bench.join(", ")));
        }
        if let Some(carry) = &self.carry {
            if !carry.trim().is_empty() && !tips.iter().any(|t| t.contains(carry)) {
                let label = if is_vi { "Carry chủ lực" } else { "Primary carry" };
                tips.push(format!("{label}: {carry}"));
            }
        }
        if !self.frontline.is_empty()
            && !tips
                .iter()
                .any(|t| t.contains("Frontline") || t.contains("Hàng trước"))
        {
            let label = if is_vi { "Hàng trước" } else { "Frontline" };
            tips.push(format!("{label}: {}", self.frontline.join(", ")));
        }
        if let Some(pick) = &self.augment_pick {
            if !pick.trim().is_empty() {
                let label = if is_vi { "Chọn lõi" } else { "Augment pick" };
                tips.insert(0, format!("{label}: {pick}"));
            }
        }

        let model_used = match &self.active_perception_model {
            Some(vis) if !vis.is_empty() && vis != &self.active_reasoning_model => {
                format!("{vis} -> {}", self.active_reasoning_model)
            }
            _ => self.active_reasoning_model.clone(),
        };
        let model_tag = format!("[{} · {}ms]", model_used, self.latency_ms);
        let raw_advice = if self.raw_advice.trim().is_empty() {
            model_tag
        } else {
            format!("{} {}", self.raw_advice.trim(), model_tag)
        };

        let target_key = normalize_key(&self.target_comp);
        let target_comp_slug = packet
            .top_candidates
            .iter()
            .find(|c| normalize_key(&c.name) == target_key || c.slug == self.target_comp)
            .or_else(|| packet.top_candidates.first())
            .map(|c| c.slug.clone())
            .unwrap_or_default();

        let lives_left = if obs.hp <= 0 {
            0
        } else {
            (packet.survival.estimated_lives_left.ceil() as i32).clamp(1, 25) as u8
        };

        LiveHudAdvice {
            timestamp: chrono::Local::now().format("%H:%M:%S").to_string(),
            stage: obs.stage.clone(),
            hp: obs.hp.to_string(),
            gold: obs.gold.to_string(),
            level: obs.level.to_string(),
            target_comp: self.target_comp.clone(),
            target_comp_slug,
            comp_confidence: self.comp_confidence.clone(),
            econ_action: self.econ_action.clone(),
            econ_details: self.econ_details.clone(),
            shop_actions: self.shop_actions.clone(),
            item_slams: self.item_slams.clone(),
            positioning_tips: tips,
            raw_advice,
            tempo_mode: packet.survival.mode.wire_code().to_string(),
            tempo_label: packet.survival.mode.localized_badge(lang).to_string(),
            lives_left,
            hp_delta_vs_top4: packet.tempo.as_ref().map(|t| t.hp_delta_vs_top4),
            level_delta_vs_top4: packet.tempo.as_ref().map(|t| t.level_delta_vs_top4),
            gold_to_next_level: packet.econ_mechanics.gold_to_next_level,
            carry_hit_odds_pct: packet.econ_mechanics.carry_hit_prob_per_roll_now_pct,
            synergy_breakpoints: packet.synergy.one_off_breakpoints.clone(),
            board_in: self.board_in.clone(),
            board_out: self.board_out.clone(),
            sell_bench: self.sell_bench.clone(),
            carry: self.carry.clone(),
            augment_pick: self.augment_pick.clone(),
            candidates: packet
                .top_candidates
                .iter()
                .map(HudCandidateSummary::from_candidate)
                .collect(),
            locked_comp_slug: packet.memory.user_locked_comp_slug.clone(),
            contested_comp_slugs: packet.memory.contested_comps.clone(),
            model_used,
            latency_ms: self.latency_ms,
        }
    }
}
