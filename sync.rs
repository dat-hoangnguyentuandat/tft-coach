use crate::domain::{
    AugmentMeta, ChampionCatalogEntry, CompGuide, ItemHolderPlan, ItemMeta, ItemRecipe,
    SyncedDataset, TraitCatalogEntry, UnitSpec,
};
use crate::mechanics::{PoolBucket, SetMechanicsTables};
use crate::recipes::{
    canonical_component, normalize_key, ordered_pair, verified_set19_base_recipes, RecipeBook,
};
use anyhow::{anyhow, bail, Context, Result};
use chrono::Utc;
use regex::Regex;
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::OnceLock;

pub const TFTACADEMY_COMPS_URL: &str = "https://tftacademy.com/tierlist/comps";
pub const TFTACADEMY_COMPS_API_URL: &str = "https://tftacademy.com/api/tierlist/comps";
pub const TFTACADEMY_ITEMS_URL: &str = "https://tftacademy.com/tierlist/items";
pub const TFTACADEMY_AUGMENTS_URL: &str = "https://tftacademy.com/tierlist/augments";
pub const CDRAGON_TFT_EN_URL: &str =
    "https://raw.communitydragon.org/latest/cdragon/tft/en_us.json";
pub const CDRAGON_TFT_VI_URL: &str =
    "https://raw.communitydragon.org/latest/cdragon/tft/vi_vn.json";
pub const CDRAGON_GAME_ASSET_BASE: &str = "https://raw.communitydragon.org/latest/game";
pub const CDRAGON_TFT_PBE_EN_URL: &str =
    "https://raw.communitydragon.org/pbe/cdragon/tft/en_us.json";
pub const CDRAGON_TFT_PBE_VI_URL: &str =
    "https://raw.communitydragon.org/pbe/cdragon/tft/vi_vn.json";
pub const CDRAGON_PBE_GAME_ASSET_BASE: &str = "https://raw.communitydragon.org/pbe/game";

fn null_safe<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: DeserializeOwned + Default,
{
    let opt = Option::<T>::deserialize(deserializer)?;
    Ok(opt.unwrap_or_default())
}

#[derive(Debug, Deserialize)]
struct CompsApiResponse {
    #[serde(default, deserialize_with = "null_safe")]
    guides: Vec<RawGuide>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RawUnit {
    #[serde(default, deserialize_with = "null_safe")]
    api_name: String,
    #[serde(default, deserialize_with = "null_safe")]
    stars: u8,
    #[serde(default)]
    board_index: Option<i32>,
    #[serde(default, deserialize_with = "null_safe")]
    items: Vec<String>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RawAugment {
    #[serde(default, deserialize_with = "null_safe")]
    api_name: String,
}

#[derive(Debug, Deserialize, Default)]
struct RawTip {
    #[serde(default, deserialize_with = "null_safe")]
    stage: String,
    #[serde(default, deserialize_with = "null_safe")]
    tip: String,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RawGuide {
    #[serde(default, deserialize_with = "null_safe")]
    comp_slug: String,
    #[serde(default, deserialize_with = "null_safe")]
    title: String,
    #[serde(default, deserialize_with = "null_safe")]
    tier: String,
    #[serde(default, deserialize_with = "null_safe")]
    style: String,
    #[serde(default, deserialize_with = "null_safe")]
    difficulty: String,
    #[serde(default, deserialize_with = "null_safe")]
    set: i64,
    #[serde(default, deserialize_with = "null_safe")]
    final_comp: Vec<RawUnit>,
    #[serde(default, deserialize_with = "null_safe")]
    early_comp: Vec<RawUnit>,
    #[serde(default, deserialize_with = "null_safe")]
    max_cap: Vec<RawUnit>,
    #[serde(default, deserialize_with = "null_safe")]
    alt_builds: Vec<RawUnit>,
    #[serde(default, deserialize_with = "null_safe")]
    augments: Vec<RawAugment>,
    #[serde(default, deserialize_with = "null_safe")]
    augment_types: Vec<String>,
    #[serde(default, deserialize_with = "null_safe")]
    augments_tip: String,
    #[serde(default, deserialize_with = "null_safe")]
    tips: Vec<RawTip>,
    #[serde(default, deserialize_with = "null_safe")]
    updated: String,
}

#[derive(Debug, Deserialize, Default)]
struct ItemApiResponse {
    #[serde(default, deserialize_with = "null_safe")]
    items_tierlists: Vec<RawItemTierList>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RawItemTierList {
    #[serde(default, deserialize_with = "null_safe")]
    set: i64,
    #[serde(default, rename = "type", deserialize_with = "null_safe")]
    item_type: String,
    #[serde(default, deserialize_with = "null_safe")]
    tier: BTreeMap<String, Vec<String>>,
    #[serde(default, deserialize_with = "null_safe")]
    updated: String,
}

#[derive(Debug, Deserialize, Default)]
struct AugmentApiResponse {
    #[serde(default, deserialize_with = "null_safe")]
    augments_tierlists: Vec<RawAugmentTierList>,
}

#[derive(Debug, Deserialize, Default)]
struct RawAugmentTierList {
    #[serde(default, deserialize_with = "null_safe")]
    set: i64,
    #[serde(default, deserialize_with = "null_safe")]
    augmenttier: i64,
    #[serde(default, deserialize_with = "null_safe")]
    stage: String,
    #[serde(default, deserialize_with = "null_safe")]
    tier: BTreeMap<String, Vec<String>>,
    #[serde(default, deserialize_with = "null_safe")]
    updated: String,
}

#[derive(Debug, Deserialize, Default)]
struct AssetTraitsResponse {
    #[serde(default, deserialize_with = "null_safe")]
    traits: Vec<RawAssetTrait>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RawAssetTrait {
    #[serde(default, deserialize_with = "null_safe")]
    id: String,
    #[serde(default, deserialize_with = "null_safe")]
    api_name: String,
    #[serde(default, deserialize_with = "null_safe")]
    name: String,
    #[serde(default, rename = "type", deserialize_with = "null_safe")]
    trait_type: String,
    #[serde(default, deserialize_with = "null_safe")]
    breakpoints: Vec<i64>,
    #[serde(default, deserialize_with = "null_safe")]
    description: String,
    #[serde(default, deserialize_with = "null_safe")]
    effects: Vec<String>,
    #[serde(default, deserialize_with = "null_safe")]
    set: i64,
}

#[derive(Debug, Deserialize, Default)]
struct AssetChampionsResponse {
    #[serde(default, deserialize_with = "null_safe")]
    champions: Vec<RawAssetChampion>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RawAssetChampion {
    #[serde(default, deserialize_with = "null_safe")]
    id: String,
    #[serde(default, deserialize_with = "null_safe")]
    api_name: String,
    #[serde(default, deserialize_with = "null_safe")]
    name: String,
    #[serde(default, deserialize_with = "null_safe")]
    cost: i64,
    #[serde(default, deserialize_with = "null_safe")]
    team_size_contribution: i64,
    #[serde(default, deserialize_with = "null_safe")]
    role: String,
    #[serde(default, deserialize_with = "null_safe")]
    traits: Vec<String>,
    #[serde(default, deserialize_with = "null_safe")]
    trait_contributions: BTreeMap<String, i64>,
    #[serde(default, deserialize_with = "null_safe")]
    ability_name: String,
    #[serde(default, deserialize_with = "null_safe")]
    ability: String,
    #[serde(default, deserialize_with = "null_safe")]
    recommended_items: Vec<String>,
    #[serde(default, deserialize_with = "null_safe")]
    set: i64,
}

#[derive(Debug, Deserialize, Default)]
struct AssetItemsResponse {
    #[serde(default, deserialize_with = "null_safe")]
    items: Vec<RawAssetItem>,
}

#[derive(Debug, Deserialize, Default, Clone)]
#[serde(rename_all = "camelCase")]
struct RawTargetRules {
    #[serde(default, deserialize_with = "null_safe")]
    grants_trait: String,
}

#[derive(Debug, Deserialize, Default, Clone)]
#[serde(rename_all = "camelCase")]
struct RawAssetItem {
    #[serde(default, deserialize_with = "null_safe")]
    api_name: String,
    #[serde(default, deserialize_with = "null_safe")]
    name: String,
    #[serde(default, rename = "type", deserialize_with = "null_safe")]
    item_type: String,
    #[serde(default, deserialize_with = "null_safe")]
    composition: Vec<String>,
    #[serde(default, deserialize_with = "null_safe")]
    description: String,
    #[serde(default, deserialize_with = "null_safe")]
    rules: Vec<String>,
    #[serde(default)]
    stats: Option<BTreeMap<String, Value>>,
    #[serde(default, rename = "trait", deserialize_with = "null_safe")]
    granted_trait_api: String,
    #[serde(default)]
    target_rules: Option<RawTargetRules>,
    #[serde(default, deserialize_with = "null_safe")]
    unique: bool,
    #[serde(default, deserialize_with = "null_safe")]
    set: i64,
}

#[derive(Debug, Deserialize, Default)]
struct AssetAugmentsResponse {
    #[serde(default, deserialize_with = "null_safe")]
    augments: Vec<RawAssetAugment>,
}

#[derive(Debug, Deserialize, Default, Clone)]
#[serde(rename_all = "camelCase")]
struct RawAssetAugment {
    #[serde(default, deserialize_with = "null_safe")]
    api_name: String,
    #[serde(default, deserialize_with = "null_safe")]
    name: String,
    #[serde(default, deserialize_with = "null_safe")]
    description: String,
    #[serde(default, deserialize_with = "null_safe")]
    tier: i64,
    #[serde(default, deserialize_with = "null_safe")]
    stages: Vec<String>,
    #[serde(default, deserialize_with = "null_safe")]
    disabled: bool,
    #[serde(default, deserialize_with = "null_safe")]
    set: i64,
}

#[derive(Debug, Deserialize, Default)]
struct AssetUnlocksResponse {
    #[serde(default, deserialize_with = "null_safe")]
    unlocks: Vec<RawAssetUnlock>,
}

#[derive(Debug, Deserialize, Default)]
struct RawAssetUnlock {
    #[serde(default, deserialize_with = "null_safe")]
    champion: String,
    #[serde(default, deserialize_with = "null_safe")]
    description: String,
}

#[derive(Debug, Deserialize, Default)]
struct RawTableEnvelope {
    #[serde(default, deserialize_with = "null_safe")]
    data: Vec<Value>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct CDragonRoot {
    #[serde(default, deserialize_with = "null_safe")]
    items: Vec<CDragonItem>,
    #[serde(default, deserialize_with = "null_safe")]
    set_data: Vec<CDragonSetData>,
    #[serde(default, deserialize_with = "null_safe")]
    sets: BTreeMap<String, CDragonSetBucket>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct CDragonSetBucket {
    #[serde(default, deserialize_with = "null_safe")]
    champions: Vec<CDragonChampion>,
    #[serde(default, deserialize_with = "null_safe")]
    traits: Vec<CDragonTrait>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct CDragonItem {
    #[serde(default)]
    api_name: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    icon: Option<String>,
    #[serde(default)]
    square_icon: Option<String>,
    #[serde(default)]
    tile_icon: Option<String>,
    #[serde(default, deserialize_with = "null_safe")]
    composition: Vec<String>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct CDragonSetData {
    #[serde(default, deserialize_with = "null_safe")]
    number: i64,
    #[serde(default, deserialize_with = "null_safe")]
    champions: Vec<CDragonChampion>,
    #[serde(default, deserialize_with = "null_safe")]
    traits: Vec<CDragonTrait>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct CDragonChampion {
    #[serde(default)]
    api_name: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    icon: Option<String>,
    #[serde(default)]
    tile_icon: Option<String>,
    #[serde(default)]
    square_icon: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct CDragonTrait {
    #[serde(default)]
    api_name: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    icon: Option<String>,
}

#[derive(Debug, Default, Clone)]
struct CDragonLocalizedMeta {
    name_vi: String,
    fallback_icon_url: String,
}

#[derive(Debug, Default)]
struct CDragonLookup {
    by_api_key: HashMap<String, CDragonLocalizedMeta>,
    by_en_name_key: HashMap<String, CDragonLocalizedMeta>,
    live_recipes: Vec<ItemRecipe>,
}

impl CDragonLookup {
    fn resolve(&self, api_name: &str, en_name: &str) -> (String, String) {
        let ak = normalize_key(api_name);
        let nk = normalize_key(en_name);
        let api_hit = self.by_api_key.get(&ak);
        let name_hit = self.by_en_name_key.get(&nk);

        let name_vi = api_hit
            .map(|m| m.name_vi.as_str())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                name_hit
                    .map(|m| m.name_vi.as_str())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or("")
            .to_string();

        let fallback_icon_url = api_hit
            .map(|m| m.fallback_icon_url.as_str())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                name_hit
                    .map(|m| m.fallback_icon_url.as_str())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or("")
            .to_string();

        (name_vi, fallback_icon_url)
    }
}

pub fn strip_html_tags(raw: &str) -> String {
    static TAG_RE: OnceLock<Regex> = OnceLock::new();
    static MULTI_SPACE_RE: OnceLock<Regex> = OnceLock::new();
    let tag_re = TAG_RE.get_or_init(|| Regex::new(r"<[^>]+>").expect("valid html tag regex"));
    let space_re = MULTI_SPACE_RE.get_or_init(|| Regex::new(r"[ \t]+").expect("valid space regex"));

    let without_tags = tag_re.replace_all(raw, "");
    let decoded = without_tags
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">");

    decoded
        .lines()
        .map(|line| space_re.replace_all(line.trim(), " ").to_string())
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

pub fn cdragon_asset_to_png_url(raw_path: &str) -> Option<String> {
    cdragon_asset_to_png_url_with_base(raw_path, CDRAGON_GAME_ASSET_BASE)
}

fn cdragon_asset_to_png_url_with_base(raw_path: &str, game_asset_base: &str) -> Option<String> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() || trimmed.starts_with('{') {
        return None;
    }
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return Some(trimmed.to_string());
    }
    let normalized = trimmed
        .replace('\\', "/")
        .trim_start_matches('/')
        .to_ascii_lowercase();
    if normalized.is_empty() || normalized.starts_with('{') {
        return None;
    }
    let png_rel = if let Some(stem) = normalized.strip_suffix(".tex") {
        format!("{stem}.png")
    } else if let Some(stem) = normalized.strip_suffix(".dds") {
        format!("{stem}.png")
    } else {
        normalized
    };
    Some(format!(
        "{}/{png_rel}",
        game_asset_base.trim_end_matches('/')
    ))
}

fn pick_preferred_cdragon_icon_with_base(
    tile_icon: Option<&str>,
    square_icon: Option<&str>,
    icon: Option<&str>,
    game_asset_base: &str,
) -> String {
    tile_icon
        .and_then(|p| cdragon_asset_to_png_url_with_base(p, game_asset_base))
        .or_else(|| square_icon.and_then(|p| cdragon_asset_to_png_url_with_base(p, game_asset_base)))
        .or_else(|| icon.and_then(|p| cdragon_asset_to_png_url_with_base(p, game_asset_base)))
        .unwrap_or_default()
}

#[cfg(test)]
fn pick_preferred_cdragon_icon(
    tile_icon: Option<&str>,
    square_icon: Option<&str>,
    icon: Option<&str>,
) -> String {
    pick_preferred_cdragon_icon_with_base(tile_icon, square_icon, icon, CDRAGON_GAME_ASSET_BASE)
}

fn format_item_stats_summary(stats: Option<&BTreeMap<String, Value>>) -> String {
    let Some(map) = stats else {
        return String::new();
    };
    let mut parts = Vec::new();
    for (k, val) in map {
        let Some(num) = val.as_f64() else {
            continue;
        };
        if num == 0.0 {
            continue;
        }
        let num_str = if (num - num.round()).abs() < 1e-6 {
            format!("{}", num.round() as i64)
        } else if num > 0.0 && num < 1.0 {
            format!("{}", (num * 100.0).round() as i64)
        } else {
            format!("{num:.1}")
        };
        let label = match k.to_ascii_lowercase().as_str() {
            "ad" => format!("+{num_str}% AD"),
            "ap" => format!("+{num_str} AP"),
            "as" => format!("+{num_str}% AS"),
            "ar" | "armor" => format!("+{num_str} Armor"),
            "mr" | "magicresist" => format!("+{num_str} MR"),
            "hp" | "health" => format!("+{num_str} HP"),
            "mana" => format!("+{num_str} Mana"),
            "manaregen" => format!("+{num_str} Mana Regen"),
            "crit" | "critchance" => format!("+{num_str}% Crit"),
            "omnivamp" => format!("+{num_str}% Omnivamp"),
            "da" | "dmgamp" | "damageamp" => format!("+{num_str}% Dmg Amp"),
            "dr" | "durability" => format!("+{num_str}% Durability"),
            other => format!("+{num_str} {other}"),
        };
        parts.push(label);
    }
    parts.join(", ")
}

pub struct MetaSyncClient {
    client: reqwest::Client,
}

impl MetaSyncClient {
    pub fn new() -> Result<Self> {
        let client = reqwest::Client::builder()
            .user_agent("TFT-Synapse-Harness/0.2 (+multi-season encyclopedia sync)")
            .connect_timeout(std::time::Duration::from_secs(15))
            .timeout(std::time::Duration::from_secs(90))
            .build()?;
        Ok(Self { client })
    }

    async fn get_optional_json<T: DeserializeOwned>(&self, url: &str, label: &str) -> Option<T> {
        match self.client.get(url).send().await {
            Ok(resp) => match resp.error_for_status() {
                Ok(ok_resp) => match ok_resp.json::<T>().await {
                    Ok(parsed) => Some(parsed),
                    Err(err) => {
                        log::warn!("Optional endpoint {label} ({url}) JSON parse warning: {err:#}");
                        None
                    }
                },
                Err(err) => {
                    log::warn!("Optional endpoint {label} ({url}) HTTP warning: {err:#}");
                    None
                }
            },
            Err(err) => {
                log::warn!("Optional endpoint {label} ({url}) unreachable: {err:#}");
                None
            }
        }
    }

    pub async fn fetch_full_dataset(&self) -> Result<SyncedDataset> {
        let fetch_comps_api = async {
            self.client
                .get(TFTACADEMY_COMPS_API_URL)
                .send()
                .await?
                .error_for_status()?
                .json::<CompsApiResponse>()
                .await
                .context("Invalid TFTAcademy /api/tierlist/comps JSON")
        };
        let (comps_api_res, comps_html) =
            tokio::join!(fetch_comps_api, self.get_text(TFTACADEMY_COMPS_URL));

        let (patch, set_number, source_updated_at, mut comps) = match comps_api_res {
            Ok(api_payload) if !api_payload.guides.is_empty() => {
                let html_patch = comps_html
                    .as_deref()
                    .ok()
                    .and_then(|h| extract_patch(h).ok());
                normalize_guides_from_api(api_payload.guides, html_patch)?
            }
            _ => {
                let html = comps_html.context("Failed to fetch TFTAcademy comps API and HTML")?;
                parse_comp_page(&html)?
            }
        };

        let item_tier_url = format!("https://tftacademy.com/api/tierlist/items?set={set_number}");
        let augment_tier_url =
            format!("https://tftacademy.com/api/tierlist/augments?set={set_number}");
        let asset_traits_url = format!("https://tftacademy.com/api/assets/traits?set={set_number}");
        let asset_champs_url =
            format!("https://tftacademy.com/api/assets/champions?set={set_number}");
        let asset_items_url = format!("https://tftacademy.com/api/assets/items?set={set_number}");
        let asset_augments_url =
            format!("https://tftacademy.com/api/assets/augments?set={set_number}");
        let asset_unlocks_url =
            format!("https://tftacademy.com/api/assets/unlocks?set={set_number}");
        let table_odds_url =
            format!("https://tftacademy.com/api/tables/shop-odds?set={set_number}");
        let table_xp_url =
            format!("https://tftacademy.com/api/tables/experience?set={set_number}");
        let table_pool_url =
            format!("https://tftacademy.com/api/tables/champion-pool-size?set={set_number}");

        let fetch_item_tiers = async {
            self.client
                .get(&item_tier_url)
                .send()
                .await?
                .error_for_status()?
                .json::<ItemApiResponse>()
                .await
                .context("Invalid TFTAcademy item tierlist JSON")
        };
        let fetch_aug_tiers = async {
            self.client
                .get(&augment_tier_url)
                .send()
                .await?
                .error_for_status()?
                .json::<AugmentApiResponse>()
                .await
                .context("Invalid TFTAcademy augment tierlist JSON")
        };

        let (
            item_tier_res,
            aug_tier_res,
            asset_traits_opt,
            asset_champs_opt,
            asset_items_opt,
            asset_augs_opt,
            asset_unlocks_opt,
            table_odds_opt,
            table_xp_opt,
            table_pool_opt,
            cdragon_en_opt,
            cdragon_vi_opt,
        ) = tokio::join!(
            fetch_item_tiers,
            fetch_aug_tiers,
            self.get_optional_json::<AssetTraitsResponse>(&asset_traits_url, "assets/traits"),
            self.get_optional_json::<AssetChampionsResponse>(&asset_champs_url, "assets/champions"),
            self.get_optional_json::<AssetItemsResponse>(&asset_items_url, "assets/items"),
            self.get_optional_json::<AssetAugmentsResponse>(&asset_augments_url, "assets/augments"),
            self.get_optional_json::<AssetUnlocksResponse>(&asset_unlocks_url, "assets/unlocks"),
            self.get_optional_json::<RawTableEnvelope>(&table_odds_url, "tables/shop-odds"),
            self.get_optional_json::<RawTableEnvelope>(&table_xp_url, "tables/experience"),
            self.get_optional_json::<RawTableEnvelope>(&table_pool_url, "tables/champion-pool-size"),
            self.get_optional_json::<CDragonRoot>(CDRAGON_TFT_EN_URL, "cdragon/en_us"),
            self.get_optional_json::<CDragonRoot>(CDRAGON_TFT_VI_URL, "cdragon/vi_vn"),
        );

        let item_data = item_tier_res?;
        let augment_data = aug_tier_res?;

        // 1) Build CommunityDragon EN/VI cross-lookup + CDragon base recipes
        //    If `set_number` exceeds the max `setData.number` in `latest`, probe `pbe` as an overlay.
        let latest_max_set = cdragon_en_opt
            .as_ref()
            .map(max_cdragon_set_number)
            .unwrap_or(0);
        let (pbe_en_opt, pbe_vi_opt) = if set_number > latest_max_set {
            tokio::join!(
                self.get_optional_json::<CDragonRoot>(
                    CDRAGON_TFT_PBE_EN_URL,
                    "cdragon/pbe/en_us"
                ),
                self.get_optional_json::<CDragonRoot>(
                    CDRAGON_TFT_PBE_VI_URL,
                    "cdragon/pbe/vi_vn"
                ),
            )
        } else {
            (None, None)
        };
        let cdragon = build_cdragon_lookup_with_overlay(
            set_number,
            cdragon_en_opt,
            cdragon_vi_opt,
            pbe_en_opt,
            pbe_vi_opt,
        );

        // 2) Build TraitCatalog (keyed by 15-char PocketBase `id` AND `apiName`)
        let (traits, traits_by_id, traits_by_api) =
            build_trait_catalog(set_number, asset_traits_opt, &cdragon);

        // 3) Index Unlocks by 15-char PocketBase `champion` FK
        let unlocks_by_champ_id: HashMap<String, String> = asset_unlocks_opt
            .map(|u| {
                u.unlocks
                    .into_iter()
                    .filter(|row| !row.champion.trim().is_empty())
                    .map(|row| (row.champion, strip_html_tags(&row.description)))
                    .filter(|(_, desc)| !desc.is_empty())
                    .collect()
            })
            .unwrap_or_default();

        // 4) Index `/api/assets/items?set={set_number}` & extract all 55 2-component recipes
        let raw_asset_items: Vec<RawAssetItem> = asset_items_opt
            .map(|r| {
                r.items
                    .into_iter()
                    .filter(|it| (it.set == 0 || it.set == set_number) && !it.api_name.is_empty())
                    .collect()
            })
            .unwrap_or_default();

        let mut item_assets_by_api: HashMap<String, RawAssetItem> = HashMap::new();
        for it in &raw_asset_items {
            item_assets_by_api.insert(it.api_name.clone(), it.clone());
        }

        let recipes = build_merged_recipes(
            set_number,
            &cdragon.live_recipes,
            &raw_asset_items,
            &item_assets_by_api,
            &traits_by_api,
        );
        let recipe_book = RecipeBook::from_recipes(recipes.clone());

        // 5) Build ChampionCatalog joining 15-char `trait.id` FKs, unlocks, and authoritative item names
        let (champions, champions_by_api) = build_champion_catalog(
            set_number,
            asset_champs_opt,
            &traits_by_id,
            &traits_by_api,
            &unlocks_by_champ_id,
            &item_assets_by_api,
            &cdragon,
        );

        // 6) Index `/api/assets/augments?set={set_number}`
        let aug_assets_by_api: HashMap<String, RawAssetAugment> = asset_augs_opt
            .map(|r| {
                r.augments
                    .into_iter()
                    .filter(|a| (a.set == 0 || a.set == set_number) && !a.api_name.is_empty())
                    .map(|a| (a.api_name.clone(), a))
                    .collect()
            })
            .unwrap_or_default();

        let fetched_at = Utc::now().to_rfc3339();

        // 7) Enrich Compositions (`UnitSpec` + `ItemHolderPlan` + `augments`) with authoritative asset names FIRST
        for comp in &mut comps {
            comp.patch = patch.clone();
            comp.fetched_at = fetched_at.clone();
            enrich_comp_with_catalog(
                comp,
                &champions_by_api,
                &item_assets_by_api,
                &aug_assets_by_api,
            );
        }

        // 8) Build full ItemMeta catalog (including all 10 `type == "components"` items)
        let items = normalize_items(
            item_data,
            &raw_asset_items,
            &item_assets_by_api,
            &traits_by_api,
            &recipe_book,
            &cdragon,
            &patch,
            set_number,
            &fetched_at,
            &item_tier_url,
        )?;

        // 9) Build full AugmentMeta catalog with official descriptions
        let augments = normalize_augments(
            augment_data,
            &aug_assets_by_api,
            &cdragon,
            &patch,
            set_number,
            &fetched_at,
            &augment_tier_url,
        )?;

        // 10) Build live SetMechanicsTables (`shop-odds`, `experience`, `champion-pool-size`)
        let mechanics_tables = Some(build_mechanics_tables(
            set_number,
            table_odds_opt,
            table_xp_opt,
            table_pool_opt,
        ));

        if comps.len() < 3 || items.is_empty() || augments.is_empty() {
            bail!("Dataset validation failed: incomplete TFTAcademy records");
        }

        Ok(SyncedDataset {
            patch,
            set_number,
            fetched_at,
            source_updated_at,
            comps,
            items,
            augments,
            recipes,
            champions,
            traits,
            mechanics_tables,
        })
    }

    pub async fn fetch_cdragon_recipes(&self, set_number: i64) -> Result<Vec<ItemRecipe>> {
        let root = self
            .client
            .get(CDRAGON_TFT_EN_URL)
            .send()
            .await?
            .error_for_status()?
            .json::<CDragonRoot>()
            .await
            .context("Failed to parse CommunityDragon TFT JSON")?;
        let max_set = max_cdragon_set_number(&root);
        let pbe_root = if set_number > max_set {
            self.get_optional_json::<CDragonRoot>(CDRAGON_TFT_PBE_EN_URL, "cdragon/pbe/en_us")
                .await
        } else {
            None
        };
        let lookup =
            build_cdragon_lookup_with_overlay(set_number, Some(root), None, pbe_root, None);
        Ok(lookup.live_recipes)
    }

    async fn get_text(&self, url: &str) -> Result<String> {
        self.client
            .get(url)
            .send()
            .await?
            .error_for_status()?
            .text()
            .await
            .with_context(|| format!("HTTP GET failed for {url}"))
    }
}

fn max_cdragon_set_number(root: &CDragonRoot) -> i64 {
    let max_sd = root.set_data.iter().map(|s| s.number).max().unwrap_or(0);
    let max_map = root
        .sets
        .keys()
        .filter_map(|k| k.parse::<i64>().ok())
        .max()
        .unwrap_or(0);
    max_sd.max(max_map)
}

fn build_cdragon_lookup_with_overlay(
    set_number: i64,
    en_opt: Option<CDragonRoot>,
    vi_opt: Option<CDragonRoot>,
    pbe_en_opt: Option<CDragonRoot>,
    pbe_vi_opt: Option<CDragonRoot>,
) -> CDragonLookup {
    let mut lookup = CDragonLookup {
        by_api_key: HashMap::new(),
        by_en_name_key: HashMap::new(),
        live_recipes: verified_set19_base_recipes(),
    };

    ingest_cdragon_branch(
        &mut lookup,
        set_number,
        en_opt,
        vi_opt,
        CDRAGON_GAME_ASSET_BASE,
        false,
    );

    if pbe_en_opt.is_some() {
        ingest_cdragon_branch(
            &mut lookup,
            set_number,
            pbe_en_opt,
            pbe_vi_opt,
            CDRAGON_PBE_GAME_ASSET_BASE,
            true,
        );
    }

    lookup
}

fn ingest_cdragon_branch(
    lookup: &mut CDragonLookup,
    set_number: i64,
    en_opt: Option<CDragonRoot>,
    vi_opt: Option<CDragonRoot>,
    game_asset_base: &str,
    is_pbe_overlay: bool,
) {
    let Some(en) = en_opt else {
        return;
    };

    let mut vi_by_api: HashMap<String, String> = HashMap::new();
    if let Some(vi) = vi_opt {
        for item in &vi.items {
            if let (Some(api), Some(name)) = (&item.api_name, &item.name) {
                let trimmed = name.trim();
                if !api.is_empty() && !trimmed.is_empty() && !trimmed.contains('@') {
                    vi_by_api.insert(normalize_key(api), trimmed.to_string());
                }
            }
        }
        for (_, bucket) in &vi.sets {
            for c in &bucket.champions {
                if let (Some(api), Some(name)) = (&c.api_name, &c.name) {
                    let trimmed = name.trim();
                    if !api.is_empty() && !trimmed.is_empty() {
                        vi_by_api.insert(normalize_key(api), trimmed.to_string());
                    }
                }
            }
            for t in &bucket.traits {
                if let (Some(api), Some(name)) = (&t.api_name, &t.name) {
                    let trimmed = name.trim();
                    if !api.is_empty() && !trimmed.is_empty() {
                        vi_by_api.insert(normalize_key(api), trimmed.to_string());
                    }
                }
            }
        }
        let mut vi_sets = vi.set_data;
        vi_sets.sort_by_key(|s| s.number);
        for sd in &vi_sets {
            for c in &sd.champions {
                if let (Some(api), Some(name)) = (&c.api_name, &c.name) {
                    let trimmed = name.trim();
                    if !api.is_empty() && !trimmed.is_empty() {
                        vi_by_api.insert(normalize_key(api), trimmed.to_string());
                    }
                }
            }
            for t in &sd.traits {
                if let (Some(api), Some(name)) = (&t.api_name, &t.name) {
                    let trimmed = name.trim();
                    if !api.is_empty() && !trimmed.is_empty() {
                        vi_by_api.insert(normalize_key(api), trimmed.to_string());
                    }
                }
            }
        }
    }

    let upsert_meta = |map: &mut HashMap<String, CDragonLocalizedMeta>,
                       key: String,
                       en_name: &str,
                       vi: &str,
                       icon: &str,
                       force_overwrite_icon: bool| {
        if key.is_empty() {
            return;
        }
        let entry = map.entry(key).or_default();
        if !vi.is_empty() {
            let existing_is_translated =
                !entry.name_vi.is_empty() && !entry.name_vi.eq_ignore_ascii_case(en_name);
            let incoming_is_translated = !vi.eq_ignore_ascii_case(en_name);
            if entry.name_vi.is_empty()
                || (incoming_is_translated && (!is_pbe_overlay || force_overwrite_icon || !existing_is_translated))
            {
                entry.name_vi = vi.to_string();
            }
        }
        if !icon.is_empty() && (entry.fallback_icon_url.is_empty() || !is_pbe_overlay || force_overwrite_icon) {
            entry.fallback_icon_url = icon.to_string();
        }
    };

    let mut en_name_by_api: HashMap<String, String> = HashMap::new();
    for item in &en.items {
        let Some(api) = item.api_name.as_deref().filter(|s| !s.is_empty()) else {
            continue;
        };
        let en_name = item.name.as_deref().unwrap_or("").trim();
        if !en_name.is_empty() {
            en_name_by_api.insert(api.to_string(), en_name.to_string());
        }
        let ak = normalize_key(api);
        let vi = vi_by_api.get(&ak).map(String::as_str).unwrap_or("");
        let icon = pick_preferred_cdragon_icon_with_base(
            item.tile_icon.as_deref(),
            item.square_icon.as_deref(),
            item.icon.as_deref(),
            game_asset_base,
        );
        let is_target_set_item = api.contains(&set_number.to_string());
        upsert_meta(
            &mut lookup.by_api_key,
            ak,
            en_name,
            vi,
            &icon,
            is_target_set_item,
        );
        if !en_name.is_empty() && !en_name.contains('@') {
            upsert_meta(
                &mut lookup.by_en_name_key,
                normalize_key(en_name),
                en_name,
                vi,
                &icon,
                is_target_set_item,
            );
            // Also index Radiant item variant keys (`"Radiant <BaseItem>"` <-> `apiName` ending in `Radiant`)
            if let Some(base_api_stem) = api
                .strip_prefix("TFT5_Item_")
                .or_else(|| api.strip_prefix("TFT_Item_"))
                .and_then(|s| s.strip_suffix("Radiant"))
            {
                let da_radiant_key = normalize_key(&format!("DA_{base_api_stem}Radiant"));
                upsert_meta(
                    &mut lookup.by_api_key,
                    da_radiant_key,
                    en_name,
                    vi,
                    &icon,
                    is_target_set_item,
                );
            }
        }
    }

    // Extract CDragon 2-component recipes
    let set_prefix = format!("TFT{set_number}_Item_");
    let da_prefix = "DA_";
    for item in &en.items {
        if item.composition.len() != 2 {
            continue;
        }
        let Some(api) = item.api_name.as_deref() else {
            continue;
        };
        let Some(name) = item.name.as_deref() else {
            continue;
        };
        if name.trim().is_empty() || name.contains('@') {
            continue;
        }
        let is_global_craft = api.starts_with("TFT_Item_");
        let is_active_set_emblem = (api.starts_with(&set_prefix) && api.contains("Emblem"))
            || (api.starts_with(da_prefix)
                && api.contains(&set_number.to_string())
                && api.contains("Emblem"));
        if !is_global_craft && !is_active_set_emblem {
            continue;
        }
        if is_pbe_overlay && !is_active_set_emblem {
            continue;
        }
        let raw_a = en_name_by_api
            .get(&item.composition[0])
            .map(String::as_str)
            .unwrap_or(&item.composition[0]);
        let raw_b = en_name_by_api
            .get(&item.composition[1])
            .map(String::as_str)
            .unwrap_or(&item.composition[1]);
        let (Some(ca), Some(cb)) = (canonical_component(raw_a), canonical_component(raw_b)) else {
            continue;
        };
        let is_emblem = (ca == "Spatula" || cb == "Spatula" || ca == "Frying Pan" || cb == "Frying Pan")
            && ca != cb
            && !((ca == "Spatula" && cb == "Frying Pan") || (ca == "Frying Pan" && cb == "Spatula"));
        let (oa, ob) = ordered_pair(ca, cb);
        lookup
            .live_recipes
            .retain(|r| !(r.component_a == oa && r.component_b == ob));
        let granted_trait = if is_emblem {
            name.trim()
                .strip_suffix(" Emblem")
                .map(|s| s.trim().to_string())
        } else {
            None
        };
        lookup.live_recipes.push(ItemRecipe {
            result_name: name.trim().to_string(),
            result_api_name: api.to_string(),
            component_a: oa,
            component_b: ob,
            is_emblem,
            granted_trait,
            provenance: if is_pbe_overlay {
                "CommunityDragon (pbe)".to_string()
            } else {
                "CommunityDragon (live)".to_string()
            },
        });
    }

    let mut ordered_buckets: Vec<(i64, Vec<CDragonChampion>, Vec<CDragonTrait>)> = en
        .sets
        .into_iter()
        .map(|(k, b)| (k.parse::<i64>().unwrap_or(0), b.champions, b.traits))
        .collect();
    for sd in en.set_data {
        ordered_buckets.push((sd.number, sd.champions, sd.traits));
    }
    ordered_buckets.sort_by_key(|(num, _, _)| *num);

    for (num, champions, traits) in &ordered_buckets {
        let is_active_set = *num == set_number;
        for c in champions {
            let Some(api) = c.api_name.as_deref().filter(|s| !s.is_empty()) else {
                continue;
            };
            let en_name = c.name.as_deref().unwrap_or("").trim();
            let ak = normalize_key(api);
            let vi = vi_by_api.get(&ak).map(String::as_str).unwrap_or("");
            let icon = pick_preferred_cdragon_icon_with_base(
                c.tile_icon.as_deref(),
                c.square_icon.as_deref(),
                c.icon.as_deref(),
                game_asset_base,
            );
            upsert_meta(&mut lookup.by_api_key, ak, en_name, vi, &icon, is_active_set);
            if !en_name.is_empty() {
                upsert_meta(
                    &mut lookup.by_en_name_key,
                    normalize_key(en_name),
                    en_name,
                    vi,
                    &icon,
                    is_active_set,
                );
            }
        }
        for t in traits {
            let Some(api) = t.api_name.as_deref().filter(|s| !s.is_empty()) else {
                continue;
            };
            let en_name = t.name.as_deref().unwrap_or("").trim();
            let ak = normalize_key(api);
            let vi = vi_by_api.get(&ak).map(String::as_str).unwrap_or("");
            let icon =
                pick_preferred_cdragon_icon_with_base(None, None, t.icon.as_deref(), game_asset_base);
            upsert_meta(&mut lookup.by_api_key, ak, en_name, vi, &icon, is_active_set);
            if !en_name.is_empty() {
                upsert_meta(
                    &mut lookup.by_en_name_key,
                    normalize_key(en_name),
                    en_name,
                    vi,
                    &icon,
                    is_active_set,
                );
            }
        }
    }
}

fn build_trait_catalog(
    set_number: i64,
    traits_opt: Option<AssetTraitsResponse>,
    cdragon: &CDragonLookup,
) -> (
    Vec<TraitCatalogEntry>,
    HashMap<String, TraitCatalogEntry>,
    HashMap<String, TraitCatalogEntry>,
) {
    let mut list = Vec::new();
    let mut by_id = HashMap::new();
    let mut by_api = HashMap::new();

    let Some(resp) = traits_opt else {
        return (list, by_id, by_api);
    };

    for raw in resp.traits {
        if (raw.set != 0 && raw.set != set_number) || raw.api_name.trim().is_empty() {
            continue;
        }
        let name = if !raw.name.trim().is_empty() {
            raw.name.trim().to_string()
        } else {
            humanize_api_name(&raw.api_name)
        };
        let description = strip_html_tags(&raw.description);
        let counts_star_levels = description.to_ascii_lowercase().contains("total star level");

        let mut breakpoints: Vec<u8> = raw
            .breakpoints
            .into_iter()
            .filter(|b| *b > 0 && *b <= 99)
            .map(|b| b as u8)
            .collect();
        if breakpoints.is_empty()
            && (raw.api_name.to_ascii_lowercase().contains("oceansong")
                || name.eq_ignore_ascii_case("Beach Pop"))
        {
            breakpoints = vec![3, 5, 7, 10];
        }
        breakpoints.sort_unstable();
        breakpoints.dedup();

        let effects: Vec<String> = raw
            .effects
            .iter()
            .map(|e| strip_html_tags(e))
            .filter(|e| {
                !e.is_empty()
                    && !e
                        .to_ascii_lowercase()
                        .contains("placeholder so validation")
            })
            .collect();

        let (mut name_vi, fallback_icon_url) = cdragon.resolve(&raw.api_name, &name);
        if name_vi.is_empty() {
            name_vi = name.clone();
        }
        let icon_url = format!("https://assets.tftacademy.com/traits/{}.webp", raw.api_name);

        let entry = TraitCatalogEntry {
            api_name: raw.api_name.clone(),
            name,
            name_vi,
            trait_type: raw.trait_type,
            breakpoints,
            counts_star_levels,
            description,
            effects,
            icon_url,
            fallback_icon_url,
        };
        if !raw.id.trim().is_empty() {
            by_id.insert(raw.id, entry.clone());
        }
        by_api.insert(raw.api_name, entry.clone());
        list.push(entry);
    }

    list.sort_by(|a, b| a.name.cmp(&b.name));
    (list, by_id, by_api)
}

fn resolve_item_granted_trait(
    raw: &RawAssetItem,
    traits_by_api: &HashMap<String, TraitCatalogEntry>,
) -> Option<String> {
    let trait_api = if !raw.granted_trait_api.trim().is_empty() {
        Some(raw.granted_trait_api.trim())
    } else {
        raw.target_rules
            .as_ref()
            .map(|tr| tr.grants_trait.trim())
            .filter(|s| !s.is_empty())
    };
    if let Some(api) = trait_api {
        if let Some(t) = traits_by_api.get(api) {
            return Some(t.name.clone());
        }
        return Some(humanize_api_name(api));
    }
    if raw.item_type == "emblems" {
        if let Some(prefix) = raw.name.trim().strip_suffix(" Emblem") {
            if !prefix.trim().is_empty() {
                return Some(prefix.trim().to_string());
            }
        }
    }
    None
}

fn build_merged_recipes(
    set_number: i64,
    cdragon_recipes: &[ItemRecipe],
    raw_asset_items: &[RawAssetItem],
    item_assets_by_api: &HashMap<String, RawAssetItem>,
    traits_by_api: &HashMap<String, TraitCatalogEntry>,
) -> Vec<ItemRecipe> {
    let mut by_pair: BTreeMap<(String, String), ItemRecipe> = BTreeMap::new();

    for base in verified_set19_base_recipes() {
        let pair = ordered_pair(&base.component_a, &base.component_b);
        by_pair.insert(pair, base);
    }

    for cd in cdragon_recipes {
        let pair = ordered_pair(&cd.component_a, &cd.component_b);
        by_pair.insert(pair, cd.clone());
    }

    let provenance = format!("TFTAcademy Assets API (Set {set_number})");
    for raw in raw_asset_items {
        if raw.composition.len() != 2 {
            continue;
        }
        let resolve_comp = |comp_api: &str| -> Option<&'static str> {
            item_assets_by_api
                .get(comp_api)
                .and_then(|c| canonical_component(&c.name))
                .or_else(|| canonical_component(comp_api))
        };
        let (Some(ca), Some(cb)) = (
            resolve_comp(&raw.composition[0]),
            resolve_comp(&raw.composition[1]),
        ) else {
            continue;
        };
        let (oa, ob) = ordered_pair(ca, cb);
        let result_name = if !raw.name.trim().is_empty() {
            raw.name.trim().to_string()
        } else {
            humanize_api_name(&raw.api_name)
        };
        let granted_trait = resolve_item_granted_trait(raw, traits_by_api);
        let is_emblem = raw.item_type == "emblems" || granted_trait.is_some();

        by_pair.insert(
            (oa.clone(), ob.clone()),
            ItemRecipe {
                result_name,
                result_api_name: raw.api_name.clone(),
                component_a: oa,
                component_b: ob,
                is_emblem,
                granted_trait,
                provenance: provenance.clone(),
            },
        );
    }

    by_pair.into_values().collect()
}

fn build_champion_catalog(
    set_number: i64,
    champs_opt: Option<AssetChampionsResponse>,
    traits_by_id: &HashMap<String, TraitCatalogEntry>,
    traits_by_api: &HashMap<String, TraitCatalogEntry>,
    unlocks_by_champ_id: &HashMap<String, String>,
    item_assets_by_api: &HashMap<String, RawAssetItem>,
    cdragon: &CDragonLookup,
) -> (
    Vec<ChampionCatalogEntry>,
    HashMap<String, ChampionCatalogEntry>,
) {
    let mut list = Vec::new();
    let mut by_api = HashMap::new();

    let Some(resp) = champs_opt else {
        return (list, by_api);
    };

    for raw in resp.champions {
        if (raw.set != 0 && raw.set != set_number) || raw.api_name.trim().is_empty() {
            continue;
        }
        let name = if !raw.name.trim().is_empty() {
            raw.name.trim().to_string()
        } else {
            humanize_api_name(&raw.api_name)
        };

        let mut traits = Vec::new();
        let mut trait_api_names = Vec::new();
        for fk in &raw.traits {
            if let Some(t) = traits_by_id.get(fk).or_else(|| traits_by_api.get(fk)) {
                traits.push(t.name.clone());
                trait_api_names.push(t.api_name.clone());
            }
        }

        let is_playable = (1..=10).contains(&raw.cost)
            && !traits.is_empty()
            && raw.team_size_contribution >= 1
            && !raw.api_name.starts_with("TFT_Flex_");

        let cost = raw.cost.clamp(0, 20) as u8;
        let team_size = raw.team_size_contribution.clamp(0, 10) as u8;
        let trait_contributions: BTreeMap<String, u8> = raw
            .trait_contributions
            .into_iter()
            .filter(|(_, v)| *v > 0)
            .map(|(k, v)| (k, v.clamp(0, 10) as u8))
            .collect();

        let recommended_items: Vec<String> = raw
            .recommended_items
            .iter()
            .map(|item_api| {
                item_assets_by_api
                    .get(item_api)
                    .map(|it| it.name.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| humanize_api_name(item_api))
            })
            .collect();

        let (mut name_vi, fallback_icon_url) = cdragon.resolve(&raw.api_name, &name);
        if name_vi.is_empty() {
            name_vi = name.clone();
        }
        let icon_url = format!(
            "https://assets.tftacademy.com/champions/champion_icons/{}.webp",
            raw.api_name
        );

        let entry = ChampionCatalogEntry {
            api_name: raw.api_name.clone(),
            name,
            name_vi,
            cost,
            is_playable,
            team_size,
            role: raw.role.trim().to_string(),
            traits,
            trait_api_names,
            trait_contributions,
            ability_name: raw.ability_name.trim().to_string(),
            ability_desc: strip_html_tags(&raw.ability),
            unlock_condition: unlocks_by_champ_id.get(&raw.id).cloned(),
            recommended_items,
            icon_url,
            fallback_icon_url,
        };
        by_api.insert(raw.api_name, entry.clone());
        list.push(entry);
    }

    list.sort_by(|a, b| a.cost.cmp(&b.cost).then_with(|| a.name.cmp(&b.name)));
    (list, by_api)
}

fn enrich_comp_with_catalog(
    comp: &mut CompGuide,
    champions_by_api: &HashMap<String, ChampionCatalogEntry>,
    item_assets_by_api: &HashMap<String, RawAssetItem>,
    aug_assets_by_api: &HashMap<String, RawAssetAugment>,
) {
    let enrich_unit = |u: &mut UnitSpec| {
        if let Some(c) = champions_by_api.get(&u.api_name) {
            if !c.name.is_empty() {
                u.name = c.name.clone();
            }
            u.cost = Some(c.cost);
            u.traits = c.traits.clone();
        }
        if !u.item_api_names.is_empty() {
            u.items = u
                .item_api_names
                .iter()
                .map(|api| {
                    item_assets_by_api
                        .get(api)
                        .map(|it| it.name.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| humanize_api_name(api))
                })
                .collect();
        }
    };

    for u in &mut comp.core_units {
        enrich_unit(u);
    }
    for u in &mut comp.early_units {
        enrich_unit(u);
    }
    for u in &mut comp.optional_units {
        enrich_unit(u);
    }
    for u in &mut comp.positioning {
        enrich_unit(u);
    }

    comp.item_priority = comp
        .core_units
        .iter()
        .filter(|u| !u.items.is_empty())
        .map(|u| ItemHolderPlan {
            holder: u.name.clone(),
            holder_api_name: u.api_name.clone(),
            items: u.items.clone(),
        })
        .collect();

    if !comp.augment_api_names.is_empty() {
        comp.augments = comp
            .augment_api_names
            .iter()
            .map(|api| {
                aug_assets_by_api
                    .get(api)
                    .map(|a| a.name.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| humanize_api_name(api))
            })
            .collect();
    }
}

fn build_mechanics_tables(
    set_number: i64,
    odds_opt: Option<RawTableEnvelope>,
    xp_opt: Option<RawTableEnvelope>,
    pool_opt: Option<RawTableEnvelope>,
) -> SetMechanicsTables {
    let mut tables = SetMechanicsTables::verified_set19_baseline();
    tables.set_number = set_number;
    let mut synced_any = false;

    if let Some(odds_env) = odds_opt {
        for row in odds_env.data {
            let Some(level) = row.get("level").and_then(Value::as_u64) else {
                continue;
            };
            let Some(odds_obj) = row.get("odds").and_then(Value::as_object) else {
                continue;
            };
            let mut arr = [0_u8; 5];
            for idx in 0..5 {
                let key = (idx + 1).to_string();
                arr[idx] = odds_obj
                    .get(&key)
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
                    .clamp(0, 100) as u8;
            }
            if (1..=11).contains(&level) {
                tables.shop_odds_by_level.insert(level as u8, arr);
                synced_any = true;
            }
        }
    }

    if let Some(xp_env) = xp_opt {
        for row in xp_env.data {
            let Some(level) = row.get("level").and_then(Value::as_u64) else {
                continue;
            };
            if let Some(xp_to_next) = row.get("xpToNext").and_then(Value::as_i64) {
                let target_level = (level + 1) as u8;
                if (2..=11).contains(&target_level) && xp_to_next > 0 {
                    tables
                        .xp_to_reach_level
                        .insert(target_level, xp_to_next as i32);
                    synced_any = true;
                }
            }
        }
    }

    if let Some(pool_env) = pool_opt {
        for row in pool_env.data {
            let Some(cost) = row.get("cost").and_then(Value::as_u64) else {
                continue;
            };
            let Some(copies) = row.get("copies").and_then(Value::as_u64) else {
                continue;
            };
            let champs = row.get("champions").and_then(Value::as_u64).unwrap_or(16);
            if (1..=10).contains(&cost) && copies > 0 {
                tables.pool_by_cost.insert(
                    cost as u8,
                    PoolBucket {
                        cost: cost as u8,
                        copies_per_champion: copies as u32,
                        distinct_champions: champs as u32,
                    },
                );
                synced_any = true;
            }
        }
    }

    if synced_any {
        tables.provenance = format!("TFTAcademy Live Tables API (Set {set_number})");
    }
    tables
}

pub fn parse_comp_page(html: &str) -> Result<(String, i64, String, Vec<CompGuide>)> {
    let patch = extract_patch(html)?;
    let mut source_updated_at = Regex::new(r#"lastUpdated:\"([^\"]+)\""#)?
        .captures(html)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())
        .unwrap_or_default();
    let guides_literal = extract_balanced_array(html, "guides:")?;
    let raw_guides: Vec<RawGuide> =
        json5::from_str(guides_literal).context("TFTAcademy guide payload format changed")?;
    if source_updated_at.is_empty() {
        source_updated_at = raw_guides
            .iter()
            .map(|g| g.updated.as_str())
            .max()
            .unwrap_or_default()
            .to_string();
    }
    let set_number = raw_guides
        .first()
        .map(|g| g.set)
        .filter(|s| *s > 0)
        .ok_or_else(|| anyhow!("No active set number found on TFTAcademy"))?;
    let fetched_at = Utc::now().to_rfc3339();
    let comps: Vec<CompGuide> = raw_guides
        .into_iter()
        .filter(|g| g.set == set_number && !g.comp_slug.is_empty())
        .map(|g| normalize_comp(g, &patch, &fetched_at))
        .collect();
    if comps.is_empty() {
        bail!("No compositions parsed for active set");
    }
    Ok((patch, set_number, source_updated_at, comps))
}

fn normalize_guides_from_api(
    raw_guides: Vec<RawGuide>,
    detected_patch: Option<String>,
) -> Result<(String, i64, String, Vec<CompGuide>)> {
    let set_number = raw_guides
        .iter()
        .map(|g| g.set)
        .filter(|s| *s > 0)
        .max()
        .ok_or_else(|| anyhow!("No active set number found in TFTAcademy API"))?;
    let source_updated_at = raw_guides
        .iter()
        .filter(|g| g.set == set_number)
        .map(|g| g.updated.as_str())
        .max()
        .unwrap_or_default()
        .to_string();
    let patch = detected_patch
        .filter(|p| !p.trim().is_empty())
        .unwrap_or_else(|| format!("{set_number}.1"));
    let fetched_at = Utc::now().to_rfc3339();
    let comps: Vec<CompGuide> = raw_guides
        .into_iter()
        .filter(|g| g.set == set_number && !g.comp_slug.is_empty())
        .map(|g| normalize_comp(g, &patch, &fetched_at))
        .collect();
    if comps.is_empty() {
        bail!("No compositions found in TFTAcademy API for set {set_number}");
    }
    Ok((patch, set_number, source_updated_at, comps))
}

pub fn extract_patch(html: &str) -> Result<String> {
    for pattern in [
        r#"Patch\s+([0-9]+\.[0-9]+[a-zA-Z]?)"#,
        r#"patch:\\?\"([^\"]+?)\\?\""#,
    ] {
        if let Some(m) = Regex::new(pattern)?
            .captures(html)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().trim().to_string())
            .filter(|s| !s.is_empty())
        {
            return Ok(m);
        }
    }
    Err(anyhow!("TFTAcademy patch marker not found"))
}

fn extract_balanced_array<'a>(input: &'a str, marker: &str) -> Result<&'a str> {
    let marker_start = input
        .find(marker)
        .ok_or_else(|| anyhow!("Missing {marker} payload"))?;
    let start = input[marker_start + marker.len()..]
        .find('[')
        .map(|offset| marker_start + marker.len() + offset)
        .ok_or_else(|| anyhow!("Missing '[' after {marker}"))?;
    let mut depth = 0_i32;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (offset, ch) in input[start..].char_indices() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
                continue;
            }
            if ch == '\\' {
                escaped = true;
                continue;
            }
            if ch == q {
                quote = None;
            }
            continue;
        }
        if ch == '"' || ch == '\'' || ch == '`' {
            quote = Some(ch);
            continue;
        }
        if ch == '[' {
            depth += 1;
        } else if ch == ']' {
            depth -= 1;
            if depth == 0 {
                return Ok(&input[start..=start + offset]);
            }
        }
    }
    bail!("Unterminated array payload for {marker}")
}

fn normalize_unit(raw: RawUnit) -> UnitSpec {
    let item_api_names = raw.items;
    let items = item_api_names
        .iter()
        .map(|i| humanize_api_name(i))
        .collect();
    UnitSpec {
        name: humanize_api_name(&raw.api_name),
        api_name: raw.api_name,
        stars: raw.stars.max(1),
        board_index: raw.board_index,
        items,
        cost: None,
        traits: Vec::new(),
        item_api_names,
    }
}

fn normalize_comp(raw: RawGuide, patch: &str, fetched_at: &str) -> CompGuide {
    let stage = |name: &str| {
        raw.tips
            .iter()
            .find(|t| t.stage.eq_ignore_ascii_case(name))
            .map(|t| strip_html_tags(&t.tip))
            .unwrap_or_default()
    };
    let core_units: Vec<UnitSpec> = raw.final_comp.into_iter().map(normalize_unit).collect();
    let item_priority: Vec<ItemHolderPlan> = core_units
        .iter()
        .filter(|u| !u.items.is_empty())
        .map(|u| ItemHolderPlan {
            holder: u.name.clone(),
            holder_api_name: u.api_name.clone(),
            items: u.items.clone(),
        })
        .collect();
    let mut extra_tips: Vec<String> = raw
        .tips
        .iter()
        .filter(|t| !t.stage.starts_with("Stage "))
        .map(|t| strip_html_tags(&t.tip))
        .filter(|t| !t.is_empty())
        .collect();
    let clean_aug_tip = strip_html_tags(&raw.augments_tip);
    if !clean_aug_tip.is_empty() {
        extra_tips.insert(0, clean_aug_tip);
    }
    CompGuide {
        name: raw.title,
        slug: raw.comp_slug.clone(),
        patch: patch.to_string(),
        set_number: raw.set,
        tier: raw.tier,
        playstyle: raw.style,
        difficulty: raw.difficulty,
        positioning: core_units.clone(),
        core_units,
        optional_units: raw
            .max_cap
            .into_iter()
            .chain(raw.alt_builds)
            .map(normalize_unit)
            .collect(),
        augments: raw
            .augments
            .iter()
            .map(|a| humanize_api_name(&a.api_name))
            .collect(),
        augment_api_names: raw.augments.into_iter().map(|a| a.api_name).collect(),
        augment_priority: raw.augment_types,
        early_units: raw.early_comp.into_iter().map(normalize_unit).collect(),
        item_priority,
        stage_2: stage("Stage 2"),
        stage_3: stage("Stage 3"),
        stage_4: stage("Stage 4"),
        tips: extra_tips,
        source_url: format!("{TFTACADEMY_COMPS_URL}/{}", raw.comp_slug),
        fetched_at: fetched_at.to_string(),
    }
}

#[allow(clippy::too_many_arguments)]
fn build_item_meta_record(
    api_name: &str,
    item_type: &str,
    tier: &str,
    asset: Option<&RawAssetItem>,
    item_assets_by_api: &HashMap<String, RawAssetItem>,
    traits_by_api: &HashMap<String, TraitCatalogEntry>,
    recipe_book: &RecipeBook,
    cdragon: &CDragonLookup,
    patch: &str,
    set_number: i64,
    fetched_at: &str,
    source_url: &str,
) -> ItemMeta {
    let name = asset
        .map(|a| a.name.trim())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| humanize_api_name(api_name));

    let component_api_names = asset
        .map(|a| a.composition.clone())
        .unwrap_or_default();

    let mut components: Vec<String> = component_api_names
        .iter()
        .map(|comp_api| {
            item_assets_by_api
                .get(comp_api)
                .map(|c| c.name.trim().to_string())
                .filter(|s| !s.is_empty())
                .or_else(|| canonical_component(comp_api).map(str::to_string))
                .unwrap_or_else(|| humanize_api_name(comp_api))
        })
        .collect();
    if components.is_empty() {
        if let Some(rec) = recipe_book.recipe_for_item(&name) {
            components = vec![rec.component_a.clone(), rec.component_b.clone()];
        }
    }

    let description = asset
        .map(|a| {
            let mut desc = strip_html_tags(&a.description);
            if desc.is_empty() && !a.rules.is_empty() {
                desc = a
                    .rules
                    .iter()
                    .map(|r| strip_html_tags(r))
                    .collect::<Vec<_>>()
                    .join(" ");
            }
            desc
        })
        .unwrap_or_default();

    let stats_summary = asset
        .map(|a| format_item_stats_summary(a.stats.as_ref()))
        .unwrap_or_default();

    let granted_trait = asset.and_then(|a| resolve_item_granted_trait(a, traits_by_api));
    let is_unique = asset.map(|a| a.unique).unwrap_or(false);

    let (mut name_vi, fallback_icon_url) = cdragon.resolve(api_name, &name);
    if name_vi.is_empty() {
        name_vi = name.clone();
    }
    let icon_url = format!("https://assets.tftacademy.com/items/{api_name}.webp");

    ItemMeta {
        name,
        name_vi,
        api_name: api_name.to_string(),
        tier: tier.to_string(),
        item_type: item_type.to_string(),
        components,
        component_api_names,
        description,
        stats_summary,
        granted_trait,
        is_unique,
        icon_url,
        fallback_icon_url,
        patch: patch.to_string(),
        set_number,
        source_url: source_url.to_string(),
        fetched_at: fetched_at.to_string(),
    }
}

#[allow(clippy::too_many_arguments)]
fn normalize_items(
    data: ItemApiResponse,
    raw_asset_items: &[RawAssetItem],
    item_assets_by_api: &HashMap<String, RawAssetItem>,
    traits_by_api: &HashMap<String, TraitCatalogEntry>,
    recipe_book: &RecipeBook,
    cdragon: &CDragonLookup,
    patch: &str,
    set_number: i64,
    fetched_at: &str,
    source_url: &str,
) -> Result<Vec<ItemMeta>> {
    let mut newest_by_type: BTreeMap<String, RawItemTierList> = BTreeMap::new();
    for list in data.items_tierlists {
        if list.set != set_number {
            continue;
        }
        let replace = newest_by_type
            .get(&list.item_type)
            .map(|prev| list.updated >= prev.updated)
            .unwrap_or(true);
        if replace {
            newest_by_type.insert(list.item_type.clone(), list);
        }
    }

    let mut result = Vec::new();
    let mut seen_apis: HashSet<String> = HashSet::new();

    for (_, list) in newest_by_type {
        for (tier, names) in list.tier {
            for api_name in names {
                let asset = item_assets_by_api.get(&api_name);
                let record = build_item_meta_record(
                    &api_name,
                    &list.item_type,
                    &tier,
                    asset,
                    item_assets_by_api,
                    traits_by_api,
                    recipe_book,
                    cdragon,
                    patch,
                    set_number,
                    fetched_at,
                    source_url,
                );
                seen_apis.insert(api_name);
                result.push(record);
            }
        }
    }

    // Include all 10 `type == "components"` items (`item_type = "components"`, `tier = "S"`)
    // plus any remaining active-set asset items (e.g. Tactician items, trait items like "Maracas")
    let assets_url = format!("https://tftacademy.com/api/assets/items?set={set_number}");
    for asset in raw_asset_items {
        if seen_apis.contains(&asset.api_name) {
            continue;
        }
        let (item_type, tier) = if asset.item_type == "components" {
            ("components", "S")
        } else {
            (
                if asset.item_type.is_empty() {
                    "others"
                } else {
                    asset.item_type.as_str()
                },
                "Unranked",
            )
        };
        let record = build_item_meta_record(
            &asset.api_name,
            item_type,
            tier,
            Some(asset),
            item_assets_by_api,
            traits_by_api,
            recipe_book,
            cdragon,
            patch,
            set_number,
            fetched_at,
            &assets_url,
        );
        seen_apis.insert(asset.api_name.clone());
        result.push(record);
    }

    Ok(result)
}

fn normalize_augments(
    data: AugmentApiResponse,
    aug_assets_by_api: &HashMap<String, RawAssetAugment>,
    cdragon: &CDragonLookup,
    patch: &str,
    set_number: i64,
    fetched_at: &str,
    source_url: &str,
) -> Result<Vec<AugmentMeta>> {
    let mut newest_by_bucket: BTreeMap<(String, i64), RawAugmentTierList> = BTreeMap::new();
    for list in data.augments_tierlists {
        if list.set != set_number {
            continue;
        }
        let key = (list.stage.clone(), list.augmenttier);
        let replace = newest_by_bucket
            .get(&key)
            .map(|prev| list.updated >= prev.updated)
            .unwrap_or(true);
        if replace {
            newest_by_bucket.insert(key, list);
        }
    }

    let mut result = Vec::new();
    let mut seen_apis = HashSet::new();

    for (_, list) in newest_by_bucket {
        for (tier, names) in list.tier {
            for api_name in names {
                let asset = aug_assets_by_api.get(&api_name);
                let name = asset
                    .map(|a| a.name.trim())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| humanize_api_name(&api_name));
                let description = asset
                    .map(|a| strip_html_tags(&a.description))
                    .unwrap_or_default();
                let (mut name_vi, fallback_icon_url) = cdragon.resolve(&api_name, &name);
                if name_vi.is_empty() {
                    name_vi = name.clone();
                }
                let icon_url = format!("https://assets.tftacademy.com/augments/{api_name}.webp");
                seen_apis.insert(api_name.clone());

                result.push(AugmentMeta {
                    name,
                    name_vi,
                    api_name,
                    tier: tier.clone(),
                    augment_tier: list.augmenttier,
                    stage: list.stage.clone(),
                    description,
                    icon_url,
                    fallback_icon_url,
                    patch: patch.to_string(),
                    set_number,
                    source_url: source_url.to_string(),
                    fetched_at: fetched_at.to_string(),
                });
            }
        }
    }

    let assets_url = format!("https://tftacademy.com/api/assets/augments?set={set_number}");
    for (api_name, asset) in aug_assets_by_api {
        if asset.disabled || seen_apis.contains(api_name) {
            continue;
        }
        let name = if !asset.name.trim().is_empty() {
            asset.name.trim().to_string()
        } else {
            humanize_api_name(api_name)
        };
        let description = strip_html_tags(&asset.description);
        let (mut name_vi, fallback_icon_url) = cdragon.resolve(api_name, &name);
        if name_vi.is_empty() {
            name_vi = name.clone();
        }
        let icon_url = format!("https://assets.tftacademy.com/augments/{api_name}.webp");
        let mut stages_to_emit = vec!["All".to_string()];
        for st in &asset.stages {
            if !st.trim().is_empty() && st != "All" {
                stages_to_emit.push(st.trim().to_string());
            }
        }
        for stage_bucket in stages_to_emit {
            result.push(AugmentMeta {
                name: name.clone(),
                name_vi: name_vi.clone(),
                api_name: api_name.clone(),
                tier: "Unranked".to_string(),
                augment_tier: asset.tier.max(1),
                stage: stage_bucket,
                description: description.clone(),
                icon_url: icon_url.clone(),
                fallback_icon_url: fallback_icon_url.clone(),
                patch: patch.to_string(),
                set_number,
                source_url: assets_url.clone(),
                fetched_at: fetched_at.to_string(),
            });
        }
    }

    Ok(result)
}

pub fn humanize_api_name(api_name: &str) -> String {
    static PREFIX_RE: OnceLock<Regex> = OnceLock::new();
    let prefix_re = PREFIX_RE
        .get_or_init(|| Regex::new(r"^(Component_|Item_|Artifact_|[0-9]+_)").expect("valid regex"));

    let mut value = api_name.trim_start_matches("DA_").to_string();
    value = prefix_re.replace(&value, "").to_string();
    value = value
        .split('_')
        .map(|part| part.trim_end_matches(|c: char| c.is_ascii_digit()))
        .collect::<Vec<_>>()
        .join("_");
    let chars: Vec<char> = value.chars().collect();
    let mut output = String::new();
    for (idx, ch) in chars.iter().enumerate() {
        let prev = idx.checked_sub(1).and_then(|i| chars.get(i));
        let next = chars.get(idx + 1);
        let boundary = idx > 0
            && ch.is_uppercase()
            && (prev.is_some_and(|p| p.is_lowercase() || p.is_ascii_digit())
                || (prev.is_some_and(|p| p.is_uppercase())
                    && next.is_some_and(|n| n.is_lowercase())));
        if boundary && !output.ends_with(' ') {
            output.push(' ');
        }
        output.push(if *ch == '_' { ' ' } else { *ch });
    }
    let cleaned = output.split_whitespace().collect::<Vec<_>>().join(" ");
    match normalize_key(&cleaned).as_str() {
        "guinsoosrageblade" => "Guinsoo's Rageblade".to_string(),
        "rabadonsdeathcap" => "Rabadon's Deathcap".to_string(),
        "archangelsstaff" => "Archangel's Staff".to_string(),
        "titansresolve" => "Titan's Resolve".to_string(),
        "steraksgage" => "Sterak's Gage".to_string(),
        "warmogsarmor" => "Warmog's Armor".to_string(),
        "dragonsclaw" => "Dragon's Claw".to_string(),
        "protectorsvow" => "Protector's Vow".to_string(),
        "nashorstooth" => "Nashor's Tooth".to_string(),
        "thiefsgloves" => "Thief's Gloves".to_string(),
        "strikersflail" => "Striker's Flail".to_string(),
        "krakensfury" => "Kraken's Fury".to_string(),
        "giantsbelt" => "Giant's Belt".to_string(),
        "bfsword" => "B.F. Sword".to_string(),
        "ksante" => "K'Sante".to_string(),
        "kda" => "K/DA".to_string(),
        _ => cleaned,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_html_tags_and_cdragon_icon_resolution_behave_defensively() {
        let raw_ability = "Deal <stat type=\"ap\">90/135/200</stat> magic damage &amp; stun.";
        assert_eq!(
            strip_html_tags(raw_ability),
            "Deal 90/135/200 magic damage & stun."
        );

        assert_eq!(cdragon_asset_to_png_url("{f3b734c3102f71ed}"), None);
        assert_eq!(
            cdragon_asset_to_png_url(
                "ASSETS/Characters/TFT18_Gromp/TFT18_Gromp_Square.tex"
            )
            .as_deref(),
            Some("https://raw.communitydragon.org/latest/game/assets/characters/tft18_gromp/tft18_gromp_square.png")
        );

        let picked = pick_preferred_cdragon_icon(
            Some("assets/characters/gromp/tile.tex"),
            Some("assets/characters/gromp/square.tex"),
            Some("{f3b734c3102f71ed}"),
        );
        assert!(picked.ends_with("/tile.png"));
    }

    #[test]
    fn beach_pop_zero_breakpoint_fallback_and_kda_star_flag_work() {
        let resp = AssetTraitsResponse {
            traits: vec![
                RawAssetTrait {
                    id: "87y791e5xrmjfpi".into(),
                    api_name: "DA_OceanSong19".into(),
                    name: "Beach Pop".into(),
                    trait_type: "origin".into(),
                    breakpoints: vec![0],
                    description: "Gain placeable instruments.".into(),
                    effects: vec!["Placeholder so validation lets me chuck it in".into()],
                    set: 19,
                },
                RawAssetTrait {
                    id: "xw00tzrd6ru0vfs".into(),
                    api_name: "DA_KDA19".into(),
                    name: "K/DA".into(),
                    trait_type: "origin".into(),
                    breakpoints: vec![3, 5, 7, 10, 13, 15, 21],
                    description: "K/DA champions release new songs based on their total star level.".into(),
                    effects: vec!["(3) POP/STARS".into()],
                    set: 19,
                },
            ],
        };
        let (traits, _, _) = build_trait_catalog(19, Some(resp), &CDragonLookup::default());
        let beach = traits.iter().find(|t| t.name == "Beach Pop").unwrap();
        assert_eq!(beach.breakpoints, vec![3, 5, 7, 10]);
        assert!(beach.effects.is_empty());

        let kda = traits.iter().find(|t| t.name == "K/DA").unwrap();
        assert!(kda.counts_star_levels);
    }

    #[test]
    fn cdragon_overlay_resolves_radiant_items_augments_and_pbe_set_entries() {
        let latest_en = CDragonRoot {
            items: vec![
                CDragonItem {
                    api_name: Some("TFT5_Item_TrapClawRadiant".into()),
                    name: Some("Radiant Striker's Flail".into()),
                    icon: Some("ASSETS/Maps/TFT/Icons/Items/Hexcore/TFT5_Item_TrapClawRadiant.tex".into()),
                    ..Default::default()
                },
                CDragonItem {
                    api_name: Some("TFT9_Augment_ItemGrabBag".into()),
                    name: Some("Item Grab Bag".into()),
                    icon: Some("ASSETS/Maps/TFT/Icons/Augments/hexcore/ItemGrabBag.tex".into()),
                    ..Default::default()
                },
            ],
            set_data: vec![CDragonSetData {
                number: 18,
                champions: vec![CDragonChampion {
                    api_name: Some("TFT18_Ahri".into()),
                    name: Some("Ahri".into()),
                    tile_icon: Some("ASSETS/Characters/TFT18_Ahri/Ahri_Tile.tex".into()),
                    ..Default::default()
                }],
                traits: vec![CDragonTrait {
                    api_name: Some("DA_Juggernaut18".into()),
                    name: Some("Juggernaut".into()),
                    icon: Some("ASSETS/UX/TraitIcons/Trait_Icon_18_Juggernaut.tex".into()),
                }],
            }],
            sets: BTreeMap::new(),
        };
        let latest_vi = CDragonRoot {
            items: vec![
                CDragonItem {
                    api_name: Some("TFT5_Item_TrapClawRadiant".into()),
                    name: Some("Chùy Xuyên Phá Ánh Sáng".into()),
                    ..Default::default()
                },
                CDragonItem {
                    api_name: Some("TFT9_Augment_ItemGrabBag".into()),
                    name: Some("Túi Đồ".into()),
                    ..Default::default()
                },
            ],
            set_data: vec![CDragonSetData {
                number: 18,
                champions: Vec::new(),
                traits: vec![CDragonTrait {
                    api_name: Some("DA_Juggernaut18".into()),
                    name: Some("Dũng Sĩ".into()),
                    icon: None,
                }],
            }],
            sets: BTreeMap::new(),
        };
        let pbe_en = CDragonRoot {
            items: Vec::new(),
            set_data: vec![CDragonSetData {
                number: 19,
                champions: vec![CDragonChampion {
                    api_name: Some("DA_Smeech19".into()),
                    name: Some("Smeech".into()),
                    tile_icon: Some("ASSETS/Characters/TFT19_Smeech/Smeech_Tile.tex".into()),
                    ..Default::default()
                }],
                traits: Vec::new(),
            }],
            sets: BTreeMap::new(),
        };

        assert_eq!(max_cdragon_set_number(&latest_en), 18);
        let lookup = build_cdragon_lookup_with_overlay(
            19,
            Some(latest_en),
            Some(latest_vi),
            Some(pbe_en),
            None,
        );

        let (rad_vi, rad_icon) = lookup.resolve("DA_StrikersFlailRadiant", "Radiant Striker's Flail");
        assert_eq!(rad_vi, "Chùy Xuyên Phá Ánh Sáng");
        assert!(rad_icon.starts_with("https://raw.communitydragon.org/latest/game/"));

        let (aug_vi, aug_icon) = lookup.resolve("DA_ItemGrabBag", "Item Grab Bag");
        assert_eq!(aug_vi, "Túi Đồ");
        assert!(aug_icon.ends_with("/itemgrabbag.png"));

        let (tr_vi, tr_icon) = lookup.resolve("DA_Juggernaut19", "Juggernaut");
        assert_eq!(tr_vi, "Dũng Sĩ");
        assert!(tr_icon.ends_with("/trait_icon_18_juggernaut.png"));

        let (_, pbe_icon) = lookup.resolve("DA_Smeech19", "Smeech");
        assert!(pbe_icon.starts_with("https://raw.communitydragon.org/pbe/game/"));
    }
}
