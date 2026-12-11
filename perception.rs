use crate::config::{PerceptionProfile, ProviderKind};
use crate::domain::{
    AugmentMeta, BoardObservation, CarouselEntry, ChampionCatalogEntry, ItemBenchSlot,
    LobbySignals, ObservedUnit, ShopCard, UnitSlotPosition,
};
use crate::guard::extract_first_json_object;
use crate::providers::{invoke_model, ModelCall};
use crate::recipes::{canonical_component, fold_vietnamese_ascii, normalize_key};
use crate::store::KnowledgeStore;
use anyhow::{Context, Result};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};

pub fn legacy_item_alias(raw: &str) -> Option<&'static str> {
    let key = normalize_key(&fold_vietnamese_ascii(
        raw.trim()
            .trim_start_matches("TFT_Item_")
            .trim_start_matches("DA_Item_")
            .trim_start_matches("DA_"),
    ));
    match key.as_str() {
        "runaanshurricane" | "runaan" | "runaans" | "cuongphongrunaan" => Some("Kraken's Fury"),
        "statikkshiv" | "shiv" | "daodienstatikk" => Some("Void Staff"),
        "guardbreaker" | "powergauntlet" | "chuyxuyenpha" => Some("Striker's Flail"),
        "redemption" | "corruptedredemption" | "daychuyenchuoitoi" => Some("Spirit Visage"),
        "rapidfirecannon" | "rfc" | "daibaclienthanh" => Some("Red Buff"),
        "nightharvester" => Some("Steadfast Heart"),
        "frozenheart" | "timbang" => Some("Protector's Vow"),
        "spectralgauntlet" => Some("Evenshroud"),
        "madredsbloodrazor" => Some("Giant Slayer"),
        "guardianangel" | "giapthienthan" => Some("Edge of Night"),
        "leviathan" => Some("Nashor's Tooth"),
        "forceofnature" => Some("Tactician's Crown"),
        "tacticiansring" => Some("Tactician's Cape"),
        "tacticiansscepter" => Some("Tactician's Shield"),
        _ => None,
    }
}

pub fn build_roster_grounded_vision_system_prompt(store: &KnowledgeStore) -> String {
    let status = store.status().unwrap_or_default();
    let set_label = status
        .set_number
        .map(|s| format!("Set {s}"))
        .unwrap_or_else(|| "Active Set".to_string());
    let patch_label = status.patch.unwrap_or_else(|| "live".to_string());

    let champions = store.list_champions().unwrap_or_default();
    let traits = store.list_traits().unwrap_or_default();
    let items = store.list_items().unwrap_or_default();
    let augments = store
        .load_asset_catalog()
        .map(|cat| cat.augments)
        .unwrap_or_else(|_| store.list_augments(Some("All")).unwrap_or_default());
    let recipes = store.recipe_book().all_recipes();

    let playable_champions: Vec<&ChampionCatalogEntry> = champions
        .iter()
        .filter(|c| c.is_playable && !c.api_name.starts_with("TFT_Flex_"))
        .collect();

    let mut by_cost: BTreeMap<u8, Vec<String>> = BTreeMap::new();
    for c in &playable_champions {
        by_cost.entry(c.cost).or_default().push(c.name.clone());
    }

    let roster_block = if by_cost.is_empty() {
        "  (KnowledgeStore not yet synced — use canonical English TFT champion names)".to_string()
    } else {
        by_cost
            .into_iter()
            .map(|(cost, mut names)| {
                names.sort();
                names.dedup();
                format!("  {cost}-cost: {}", names.join(", "))
            })
            .collect::<Vec<_>>()
            .join("\n")
    };

    let mut high_costs: Vec<u8> = playable_champions
        .iter()
        .filter(|c| c.cost > 5)
        .map(|c| c.cost)
        .collect();
    high_costs.sort_unstable();
    high_costs.dedup();

    let mut multi_slot_notes: Vec<String> = playable_champions
        .iter()
        .filter(|c| c.team_size > 1)
        .map(|c| format!("{} takes {} slots", c.name, c.team_size))
        .collect();
    multi_slot_notes.sort();
    multi_slot_notes.dedup();

    let mut special_parts: Vec<String> = Vec::new();
    if !high_costs.is_empty() {
        let joined_costs = high_costs
            .iter()
            .map(u8::to_string)
            .collect::<Vec<_>>()
            .join("/");
        special_parts.push(format!("{joined_costs}-cost units exist"));
    }
    if !multi_slot_notes.is_empty() {
        special_parts.push(multi_slot_notes.join(", "));
    }
    let special_roster_note = if special_parts.is_empty() {
        String::new()
    } else {
        format!(" (NOTE: {}!)", special_parts.join(" and "))
    };

    let trait_block = if !traits.is_empty() {
        traits
            .iter()
            .map(|t| t.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    } else {
        let mut derived_traits: Vec<String> = playable_champions
            .iter()
            .flat_map(|c| c.traits.iter().cloned())
            .collect();
        derived_traits.sort();
        derived_traits.dedup();
        if derived_traits.is_empty() {
            "(KnowledgeStore traits not yet synced — use visible in-game English trait names)"
                .to_string()
        } else {
            derived_traits.join(", ")
        }
    };

    let mut emblems: Vec<String> = items
        .iter()
        .filter(|i| i.item_type == "emblems" || i.name.ends_with(" Emblem"))
        .map(|i| i.name.clone())
        .chain(
            recipes
                .into_iter()
                .filter(|r| r.is_emblem)
                .map(|r| r.result_name),
        )
        .collect();
    emblems.sort();
    emblems.dedup();
    let emblem_block = if emblems.is_empty() {
        "(Use exact '<Trait> Emblem' names matching active traits)".to_string()
    } else {
        emblems.join(", ")
    };

    let mut unique_playable: Vec<(&str, u8)> = Vec::new();
    for c in &playable_champions {
        if !unique_playable.iter().any(|(n, _)| *n == c.name.as_str()) {
            unique_playable.push((c.name.as_str(), c.cost));
        }
    }
    let ex_board = unique_playable.first().copied().unwrap_or(("ChampionA", 3));
    let ex_bench = unique_playable
        .get(1)
        .or_else(|| unique_playable.first())
        .copied()
        .unwrap_or(("ChampionB", 2));
    let ex_shop_1 = unique_playable
        .get(2)
        .or_else(|| unique_playable.first())
        .copied()
        .unwrap_or(("ChampionC", 3));
    let ex_shop_2 = unique_playable.last().copied().unwrap_or(("ChampionD", 4));

    let ex_board_name = serde_json::to_string(ex_board.0).unwrap_or_else(|_| "\"ChampionA\"".into());
    let ex_bench_name = serde_json::to_string(ex_bench.0).unwrap_or_else(|_| "\"ChampionB\"".into());
    let ex_shop_1_name =
        serde_json::to_string(ex_shop_1.0).unwrap_or_else(|_| "\"ChampionC\"".into());
    let ex_shop_2_name =
        serde_json::to_string(ex_shop_2.0).unwrap_or_else(|_| "\"ChampionD\"".into());

    let ex_active_traits: Vec<String> = if !traits.is_empty() {
        traits
            .iter()
            .take(2)
            .map(|t| {
                let bp = t.breakpoints.first().copied().unwrap_or(2);
                format!("{} {bp}", t.name)
            })
            .collect()
    } else {
        let mut fallback_traits: Vec<String> = playable_champions
            .iter()
            .flat_map(|c| c.traits.iter())
            .map(|t| format!("{t} 2"))
            .collect();
        fallback_traits.dedup();
        fallback_traits.truncate(2);
        if fallback_traits.is_empty() {
            vec!["TraitA 4".to_string(), "TraitB 2".to_string()]
        } else {
            fallback_traits
        }
    };
    let ex_traits_json =
        serde_json::to_string(&ex_active_traits).unwrap_or_else(|_| "[]".to_string());

    let ex_augments: Vec<String> = vec![augments
        .first()
        .map(|a| a.name.clone())
        .unwrap_or_else(|| "Sample Augment II".to_string())];
    let ex_augments_json =
        serde_json::to_string(&ex_augments).unwrap_or_else(|_| "[]".to_string());

    format!(
        r#"You are a precision Computer Vision state sensor for Teamfight Tactics ({set_label}, Patch {patch_label}).
Extract ONLY what is literally visible on the screenshot into pure JSON.
NEVER guess strategy, NEVER invent off-screen units, and ALWAYS snap names to the exact canonical English {set_label} roster below (even if the in-game UI text is in Vietnamese or another language).

ACTIVE {set_label} PLAYABLE CHAMPIONS BY COST{special_roster_note}:
{roster_block}

ACTIVE {set_label} TRAITS:
  {trait_block}

MODERN ITEM NAMES & RENAMES (NEVER output deprecated old-season item names):
  - Components (10): B.F. Sword, Recurve Bow, Needlessly Large Rod, Tear of the Goddess, Chain Vest, Giant's Belt, Negatron Cloak, Sparring Gloves, Spatula, Frying Pan
  - Modern craftable names: Kraken's Fury (NOT Runaan's Hurricane), Void Staff (NOT Statikk Shiv), Striker's Flail (NOT Guardbreaker), Spirit Visage (NOT Redemption), Red Buff (2x Bow, NOT Rapid Firecannon), Steadfast Heart, Protector's Vow, Evenshroud, Crownguard, Adaptive Helm, Nashor's Tooth
  - Active Emblems: {emblem_block}

SCREEN PHASE DETECTION (`screen_phase`):
  Set `"screen_phase"` to one of: `"planning"` | `"combat"` | `"augment_select"` | `"carousel"` | `"armory"` | `"pve"`.

Required JSON format:
{{
  "stage": "e.g. 4-2",
  "hp": 68,
  "gold": 42,
  "level": 8,
  "xp_current": 12,
  "xp_needed": 68,
  "max_team_size": 8,
  "streak": "win 2" or "lose 3" or null,
  "screen_phase": "planning",
  "board": [
    {{ "name": {ex_board_name}, "stars": 2, "cost": {ex_board_cost}, "items": ["Evenshroud", "Spirit Visage"], "board_row": 0, "board_col": 3 }}
  ],
  "bench": [
    {{ "name": {ex_bench_name}, "stars": 1, "cost": {ex_bench_cost}, "items": [], "bench_slot": 1 }}
  ],
  "shop": [
    {{ "slot": 1, "name": {ex_shop_1_name}, "cost": {ex_shop_1_cost} }},
    {{ "slot": 2, "name": {ex_shop_2_name}, "cost": {ex_shop_2_cost} }}
  ],
  "components": ["Tear of the Goddess", "Frying Pan"],
  "completed_items": [],
  "item_bench_slots": [
    {{ "slot": 1, "name": "Tear of the Goddess", "is_component": true }},
    {{ "slot": 2, "name": "Frying Pan", "is_component": true }}
  ],
  "active_traits": {ex_traits_json},
  "selected_augments": {ex_augments_json},
  "augment_choices": [],
  "carousel_choices": [],
  "armory_choices": [],
  "lobby_signals": null
}}"#,
        ex_board_cost = ex_board.1,
        ex_bench_cost = ex_bench.1,
        ex_shop_1_cost = ex_shop_1.1,
        ex_shop_2_cost = ex_shop_2.1,
    )
}

pub async fn extract_board_from_image(
    profile: &PerceptionProfile,
    store: &KnowledgeStore,
    image_data_url: &str,
    override_api_key: Option<&str>,
) -> Result<(BoardObservation, String)> {
    let api_key = profile.resolve_api_key(override_api_key);
    let system_prompt = build_roster_grounded_vision_system_prompt(store);
    let call = ModelCall {
        provider: profile.provider,
        base_url: profile.resolved_base_url(),
        model: profile.model.clone(),
        api_key,
        system_prompt,
        user_prompt: "Read this live TFT frame and return the exact board state JSON.".to_string(),
        image_data_url: Some(image_data_url.to_string()),
        json_mode: !matches!(profile.provider, ProviderKind::Anthropic),
        temperature: 0.0,
        max_tokens: 1100,
        timeout_secs: profile.timeout_secs,
    };

    let reply = invoke_model(&call)
        .await
        .context("Perception vision model failed to read game screenshot")?;
    let parsed = parse_flexible_observation(&reply.text)?;
    let snapped = snap_observation_to_roster(parsed, store);
    Ok((snapped, reply.model))
}

fn bounded_edit_distance(a: &str, b: &str, max_dist: usize) -> Option<usize> {
    let ac: Vec<char> = a.chars().collect();
    let bc: Vec<char> = b.chars().collect();
    if ac.len().abs_diff(bc.len()) > max_dist {
        return None;
    }
    let mut prev: Vec<usize> = (0..=bc.len()).collect();
    let mut curr = vec![0; bc.len() + 1];
    for i in 1..=ac.len() {
        curr[0] = i;
        let mut row_min = curr[0];
        for j in 1..=bc.len() {
            let cost = usize::from(ac[i - 1] != bc[j - 1]);
            curr[j] = (prev[j] + 1).min(curr[j - 1] + 1).min(prev[j - 1] + cost);
            row_min = row_min.min(curr[j]);
        }
        if row_min > max_dist {
            return None;
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    let d = prev[bc.len()];
    if d <= max_dist {
        Some(d)
    } else {
        None
    }
}

pub fn snap_observation_to_roster(
    mut obs: BoardObservation,
    store: &KnowledgeStore,
) -> BoardObservation {
    let champions = store.list_champions().unwrap_or_default();
    let items = store.list_items().unwrap_or_default();
    let augments = store.list_augments(Some("All")).unwrap_or_default();
    let recipes = store.recipe_book().all_recipes();

    // 1) Build Champion lookup (playable preferred for shop, all for board/bench)
    let mut champ_by_key: HashMap<String, &ChampionCatalogEntry> = HashMap::new();
    let mut playable_keys: Vec<(String, &ChampionCatalogEntry)> = Vec::new();
    for c in &champions {
        if c.api_name.starts_with("TFT_Flex_") {
            continue;
        }
        let nk = normalize_key(&c.name);
        let ak = normalize_key(&c.api_name);
        let vk = normalize_key(&fold_vietnamese_ascii(&c.name_vi));
        // Prefer playable entry when duplicate names exist
        if !champ_by_key.contains_key(&nk) || c.is_playable {
            champ_by_key.insert(nk.clone(), c);
        }
        champ_by_key.insert(ak, c);
        if !vk.is_empty() && (!champ_by_key.contains_key(&vk) || c.is_playable) {
            champ_by_key.insert(vk, c);
        }
        if c.is_playable {
            playable_keys.push((nk, c));
        }
    }

    let snap_champion = |raw_name: &str, playable_only: bool| -> Option<&ChampionCatalogEntry> {
        let trimmed = raw_name.trim();
        if trimmed.is_empty() || trimmed.starts_with("TFT_Flex_") {
            return None;
        }
        let folded_key = normalize_key(&fold_vietnamese_ascii(trimmed));
        if let Some(&hit) = champ_by_key.get(&folded_key) {
            if !playable_only || hit.is_playable {
                return Some(hit);
            }
        }
        if folded_key.len() >= 5 {
            let max_d = if folded_key.len() >= 8 { 2 } else { 1 };
            let mut best: Option<(usize, &ChampionCatalogEntry)> = None;
            for (pk, cand) in &playable_keys {
                if let Some(d) = bounded_edit_distance(&folded_key, pk, max_d) {
                    if best.as_ref().is_none_or(|(bd, _)| d < *bd) {
                        best = Some((d, *cand));
                    }
                }
            }
            if let Some((_, matched)) = best {
                return Some(matched);
            }
        }
        None
    };

    // 2) Build Item lookup (including modern renames, recipes, and Vietnamese catalog names)
    let mut item_by_key: HashMap<String, String> = HashMap::new();
    for r in &recipes {
        item_by_key.insert(normalize_key(&r.result_name), r.result_name.clone());
        item_by_key.insert(normalize_key(&r.result_api_name), r.result_name.clone());
    }
    for m in &items {
        item_by_key.insert(normalize_key(&m.name), m.name.clone());
        item_by_key.insert(normalize_key(&m.api_name), m.name.clone());
        if !m.name_vi.is_empty() {
            item_by_key.insert(normalize_key(&m.name_vi), m.name.clone());
            item_by_key.insert(
                normalize_key(&fold_vietnamese_ascii(&m.name_vi)),
                m.name.clone(),
            );
        }
    }

    // Returns `Ok(canonical_component_name)` if raw is one of the 10 components,
    // or `Err(canonical_completed_item_name)` if it's a completed/emblem/artifact item!
    let classify_and_snap_item = |raw: &str| -> Option<std::result::Result<String, String>> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Some(alias) = legacy_item_alias(trimmed) {
            return Some(Err(alias.to_string()));
        }
        if let Some(comp) = canonical_component(trimmed) {
            return Some(Ok(comp.to_string()));
        }
        let k_exact = normalize_key(trimmed);
        let k_folded = normalize_key(&fold_vietnamese_ascii(trimmed));
        if let Some(hit) = item_by_key
            .get(&k_exact)
            .or_else(|| item_by_key.get(&k_folded))
        {
            if let Some(comp) = canonical_component(hit) {
                return Some(Ok(comp.to_string()));
            }
            return Some(Err(hit.clone()));
        }
        Some(Err(trimmed.to_string()))
    };

    let snap_any_item = |raw: &str| -> Option<String> {
        match classify_and_snap_item(raw)? {
            Ok(c) | Err(c) => Some(c),
        }
    };

    // Separate & snap `obs.components` vs `obs.completed_items`
    let mut clean_components = Vec::new();
    let mut clean_completed = Vec::new();
    for raw in obs.components.drain(..).chain(obs.completed_items.drain(..)) {
        match classify_and_snap_item(&raw) {
            Some(Ok(comp)) => clean_components.push(comp),
            Some(Err(item)) => clean_completed.push(item),
            None => {}
        }
    }
    obs.components = clean_components;
    obs.completed_items = clean_completed;

    // Snap `armory_choices`
    obs.armory_choices = obs
        .armory_choices
        .iter()
        .filter_map(|it| snap_any_item(it))
        .collect();

    // Snap `board` & `bench` units and their equipped items
    for unit in obs.board.iter_mut().chain(obs.bench.iter_mut()) {
        if let Some(cat) = snap_champion(&unit.name, false) {
            unit.name = cat.name.clone();
            if cat.is_playable && cat.cost >= 1 {
                unit.cost = Some(cat.cost);
            } else if !cat.is_playable && cat.cost == 0 {
                unit.cost = Some(0);
            }
        }
        unit.items = unit
            .items
            .iter()
            .filter_map(|it| snap_any_item(it))
            .collect();
    }

    // Snap `unit_positions` champion names
    for pos in &mut obs.unit_positions {
        if let Some(cat) = snap_champion(&pos.name, false) {
            pos.name = cat.name.clone();
        }
    }

    // Snap `item_bench_slots` item/component names & classify `is_component`
    for slot in &mut obs.item_bench_slots {
        match classify_and_snap_item(&slot.name) {
            Some(Ok(comp)) => {
                slot.name = comp;
                slot.is_component = true;
            }
            Some(Err(item)) => {
                slot.name = item;
                slot.is_component = false;
            }
            None => {}
        }
    }

    // Snap `shop` (dropping TFT_Flex_* placeholders!)
    let mut clean_shop = Vec::new();
    for mut card in obs.shop.drain(..) {
        if card.name.trim().starts_with("TFT_Flex_") {
            continue;
        }
        if let Some(cat) = snap_champion(&card.name, true) {
            card.name = cat.name.clone();
            card.cost = Some(cat.cost);
        }
        if !card.name.trim().is_empty() && !card.name.starts_with("TFT_Flex_") {
            clean_shop.push(card);
        }
    }
    obs.shop = clean_shop;

    // Snap `carousel_choices`
    for entry in &mut obs.carousel_choices {
        if let Some(cat) = snap_champion(&entry.champion, true) {
            entry.champion = cat.name.clone();
            entry.cost = Some(cat.cost);
        }
        if let Some(it) = snap_any_item(&entry.item) {
            entry.item = it;
        }
    }

    // 3) Snap Augment names
    if !augments.is_empty() {
        let mut aug_by_key: HashMap<String, &AugmentMeta> = HashMap::new();
        for a in &augments {
            aug_by_key.insert(normalize_key(&a.name), a);
            aug_by_key.insert(normalize_key(&a.api_name), a);
            if !a.name_vi.is_empty() {
                aug_by_key.insert(normalize_key(&a.name_vi), a);
                aug_by_key.insert(normalize_key(&fold_vietnamese_ascii(&a.name_vi)), a);
            }
        }
        let snap_aug = |raw: &str| -> String {
            let trimmed = raw.trim();
            let k1 = normalize_key(trimmed);
            let k2 = normalize_key(&fold_vietnamese_ascii(trimmed));
            if let Some(a) = aug_by_key.get(&k1).or_else(|| aug_by_key.get(&k2)) {
                return a.name.clone();
            }
            trimmed.to_string()
        };
        obs.selected_augments = obs.selected_augments.iter().map(|a| snap_aug(a)).collect();
        obs.augment_choices = obs.augment_choices.iter().map(|a| snap_aug(a)).collect();
    }

    obs.sanitized()
}

/// Parses `BoardObservation` forgivingly across slight schema variations from different local/cloud VLMs.
pub fn parse_flexible_observation(raw_text: &str) -> Result<BoardObservation> {
    let (_, json_slice) = extract_first_json_object(raw_text)
        .with_context(|| format!("Vision model did not return a JSON object: {raw_text}"))?;
    let val: Value = serde_json::from_str(&json_slice)
        .with_context(|| format!("Invalid JSON in vision state extraction: {json_slice}"))?;

    if let Ok(mut direct) = serde_json::from_value::<BoardObservation>(val.clone()) {
        extract_inline_unit_positions(&val, &mut direct);
        return Ok(direct.sanitized());
    }

    let as_str = |k: &str| -> String {
        match val.get(k) {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Number(n)) => n.to_string(),
            _ => String::new(),
        }
    };
    let as_i32 = |k: &str| -> i32 {
        match val.get(k) {
            Some(Value::Number(n)) => n.as_i64().unwrap_or(0) as i32,
            Some(Value::String(s)) => s
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '-')
                .collect::<String>()
                .parse()
                .unwrap_or(0),
            _ => 0,
        }
    };
    let parse_units = |key: &str| -> Vec<ObservedUnit> {
        let Some(arr) = val.get(key).and_then(Value::as_array) else {
            return Vec::new();
        };
        arr.iter()
            .filter_map(|entry| match entry {
                Value::String(name) if !name.trim().is_empty() => Some(ObservedUnit {
                    name: name.trim().to_string(),
                    stars: 1,
                    cost: None,
                    items: Vec::new(),
                }),
                Value::Object(_) => serde_json::from_value::<ObservedUnit>(entry.clone()).ok(),
                _ => None,
            })
            .collect()
    };
    let parse_shop = || -> Vec<ShopCard> {
        let Some(arr) = val.get("shop").and_then(Value::as_array) else {
            return Vec::new();
        };
        arr.iter()
            .enumerate()
            .filter_map(|(idx, entry)| match entry {
                Value::String(name) if !name.trim().is_empty() => Some(ShopCard {
                    slot: (idx + 1) as u8,
                    name: name.trim().to_string(),
                    cost: None,
                }),
                Value::Object(_) => serde_json::from_value::<ShopCard>(entry.clone()).ok(),
                _ => None,
            })
            .collect()
    };
    let parse_strings = |key: &str| -> Vec<String> {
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
    let parse_carousel = || -> Vec<CarouselEntry> {
        let Some(arr) = val.get("carousel_choices").and_then(Value::as_array) else {
            return Vec::new();
        };
        arr.iter()
            .filter_map(|entry| match entry {
                Value::String(s) if !s.trim().is_empty() => {
                    let (champ, item) = s
                        .split_once('+')
                        .or_else(|| s.split_once(':'))
                        .map(|(a, b)| (a.trim().to_string(), b.trim().to_string()))
                        .unwrap_or_else(|| (s.trim().to_string(), String::new()));
                    Some(CarouselEntry {
                        champion: champ,
                        item,
                        cost: None,
                    })
                }
                Value::Object(_) => serde_json::from_value::<CarouselEntry>(entry.clone()).ok(),
                _ => None,
            })
            .collect()
    };

    let mut obs = BoardObservation {
        stage: as_str("stage"),
        hp: as_i32("hp"),
        gold: as_i32("gold"),
        level: as_i32("level"),
        xp_current: val
            .get("xp_current")
            .and_then(Value::as_i64)
            .map(|v| v as i32),
        xp_needed: val
            .get("xp_needed")
            .and_then(Value::as_i64)
            .map(|v| v as i32),
        max_team_size: val
            .get("max_team_size")
            .and_then(Value::as_i64)
            .map(|v| v as i32),
        free_rerolls: val
            .get("free_rerolls")
            .and_then(Value::as_u64)
            .map(|v| v as u8),
        streak: val
            .get("streak")
            .and_then(Value::as_str)
            .map(str::to_string),
        screen_phase: val
            .get("screen_phase")
            .and_then(Value::as_str)
            .map(str::to_string),
        board: parse_units("board"),
        bench: parse_units("bench"),
        shop: parse_shop(),
        components: parse_strings("components"),
        completed_items: parse_strings("completed_items"),
        active_traits: parse_strings("active_traits"),
        selected_augments: parse_strings("selected_augments"),
        augment_choices: parse_strings("augment_choices"),
        carousel_choices: parse_carousel(),
        armory_choices: parse_strings("armory_choices"),
        unit_positions: val
            .get("unit_positions")
            .and_then(|v| serde_json::from_value::<Vec<UnitSlotPosition>>(v.clone()).ok())
            .unwrap_or_default(),
        item_bench_slots: val
            .get("item_bench_slots")
            .and_then(|v| serde_json::from_value::<Vec<ItemBenchSlot>>(v.clone()).ok())
            .unwrap_or_default(),
        lobby_signals: val
            .get("lobby_signals")
            .and_then(|v| serde_json::from_value::<LobbySignals>(v.clone()).ok()),
    };
    extract_inline_unit_positions(&val, &mut obs);
    Ok(obs.sanitized())
}

fn extract_inline_unit_positions(val: &Value, obs: &mut BoardObservation) {
    if !obs.unit_positions.is_empty() {
        return;
    }
    if let Some(arr) = val.get("board").and_then(Value::as_array) {
        for entry in arr {
            let Some(name) = entry.get("name").and_then(Value::as_str).map(str::trim) else {
                continue;
            };
            let row = entry
                .get("board_row")
                .or_else(|| entry.get("row"))
                .and_then(Value::as_u64)
                .map(|v| v.min(3) as u8);
            let col = entry
                .get("board_col")
                .or_else(|| entry.get("col"))
                .and_then(Value::as_u64)
                .map(|v| v.min(6) as u8);
            if !name.is_empty() && row.is_some() && col.is_some() {
                obs.unit_positions.push(UnitSlotPosition {
                    name: name.to_string(),
                    location: "board".to_string(),
                    board_row: row,
                    board_col: col,
                    bench_slot: None,
                });
            }
        }
    }
    if let Some(arr) = val.get("bench").and_then(Value::as_array) {
        for (idx, entry) in arr.iter().enumerate() {
            let Some(name) = entry.get("name").and_then(Value::as_str).map(str::trim) else {
                continue;
            };
            let slot = entry
                .get("bench_slot")
                .or_else(|| entry.get("slot"))
                .and_then(Value::as_u64)
                .map(|v| v.clamp(1, 9) as u8)
                .or_else(|| Some(((idx + 1) as u8).min(9)));
            if !name.is_empty() {
                obs.unit_positions.push(UnitSlotPosition {
                    name: name.to_string(),
                    location: "bench".to_string(),
                    board_row: None,
                    board_col: None,
                    bench_slot: slot,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{CompGuide, ItemMeta, SyncedDataset};
    use tempfile::tempdir;

    #[test]
    fn snap_observation_translates_legacy_items_separates_components_and_snaps_7cost_units() {
        let dir = tempdir().unwrap();
        let store = KnowledgeStore::open(dir.path().join("test.db")).unwrap();
        let fid = store.begin_fetch().unwrap();
        let dataset = SyncedDataset {
            patch: "19.1b".into(),
            set_number: 19,
            fetched_at: "2026-12-10T00:00:00Z".into(),
            source_updated_at: "2026-12-10T00:00:00Z".into(),
            comps: vec![CompGuide {
                name: "Test".into(),
                slug: "test".into(),
                patch: "19.1b".into(),
                set_number: 19,
                ..Default::default()
            }],
            items: vec![ItemMeta {
                name: "Rock Emblem".into(),
                api_name: "DA_Rock19_Emblem".into(),
                tier: "A".into(),
                item_type: "emblems".into(),
                patch: "19.1b".into(),
                set_number: 19,
                ..Default::default()
            }],
            augments: vec![AugmentMeta {
                name: "Pandora's Items II+".into(),
                api_name: "DA_PandorasItemsIIPlus".into(),
                stage: "All".into(),
                tier: "A".into(),
                augment_tier: 2,
                patch: "19.1b".into(),
                set_number: 19,
                ..Default::default()
            }],
            recipes: Vec::new(),
            champions: vec![
                ChampionCatalogEntry {
                    api_name: "DA_BaronNashor19".into(),
                    name: "Baron Nashor".into(),
                    cost: 7,
                    is_playable: true,
                    team_size: 2,
                    traits: vec!["Voidspawn".into()],
                    ..Default::default()
                },
                ChampionCatalogEntry {
                    api_name: "DA_KSante19".into(),
                    name: "K'Sante".into(),
                    cost: 3,
                    is_playable: true,
                    team_size: 1,
                    traits: vec!["Heartsteel".into()],
                    ..Default::default()
                },
            ],
            traits: Vec::new(),
            mechanics_tables: None,
        };
        store.replace_active_dataset(&dataset, fid).unwrap();

        let prompt = build_roster_grounded_vision_system_prompt(&store);
        assert!(prompt.contains("7-cost: Baron Nashor"));
        assert!(prompt.contains("Kraken's Fury"));
        assert!(prompt.contains("Rock Emblem"));

        let raw_obs = BoardObservation {
            stage: "4-2".into(),
            hp: 45,
            gold: 30,
            level: 8,
            screen_phase: Some("augment_select".into()),
            board: vec![ObservedUnit {
                name: "Ksante".into(),
                stars: 2,
                cost: None,
                items: vec!["Redemption".into(), "Guardbreaker".into()],
            }],
            shop: vec![
                ShopCard {
                    slot: 1,
                    name: "Baron Nashor".into(),
                    cost: Some(5), // misread cost gets snapped to 7!
                },
                ShopCard {
                    slot: 2,
                    name: "TFT_Flex_Placeholder".into(),
                    cost: Some(1),
                },
            ],
            // Completed items accidentally put in `components` and raw component in `completed_items`
            components: vec![
                "Golden Pan".into(),
                "Runaan's Hurricane".into(),
                "Statikk Shiv".into(),
            ],
            completed_items: vec!["Kiếm B.F.".into(), "Rapid Firecannon".into()],
            augment_choices: vec!["Pandoras Items II+".into()],
            ..Default::default()
        };

        let snapped = snap_observation_to_roster(raw_obs, &store);
        assert_eq!(snapped.board[0].name, "K'Sante");
        assert_eq!(snapped.board[0].cost, Some(3));
        assert_eq!(
            snapped.board[0].items,
            vec!["Spirit Visage".to_string(), "Striker's Flail".to_string()]
        );

        assert_eq!(snapped.shop.len(), 1);
        assert_eq!(snapped.shop[0].name, "Baron Nashor");
        assert_eq!(snapped.shop[0].cost, Some(7));

        assert_eq!(
            snapped.components,
            vec!["Frying Pan".to_string(), "B.F. Sword".to_string()]
        );
        assert_eq!(
            snapped.completed_items,
            vec![
                "Kraken's Fury".to_string(),
                "Void Staff".to_string(),
                "Red Buff".to_string()
            ]
        );
        assert_eq!(
            snapped.augment_choices,
            vec!["Pandora's Items II+".to_string()]
        );
    }

    #[test]
    fn set20_synthetic_roster_prompt_has_zero_set19_leakage_and_snaps_zero_cost_summons() {
        let dir = tempdir().unwrap();
        let store = KnowledgeStore::open(dir.path().join("set20.db")).unwrap();
        let fid = store.begin_fetch().unwrap();
        let dataset = SyncedDataset {
            patch: "20.1".into(),
            set_number: 20,
            fetched_at: "2027-01-15T00:00:00Z".into(),
            source_updated_at: "2027-01-15T00:00:00Z".into(),
            comps: vec![CompGuide {
                name: "Set 20 Chrono Vanguard".into(),
                slug: "chrono-vanguard".into(),
                patch: "20.1".into(),
                set_number: 20,
                ..Default::default()
            }],
            items: vec![ItemMeta {
                name: "Chrono Emblem".into(),
                api_name: "TFT20_Chrono_Emblem".into(),
                tier: "S".into(),
                item_type: "emblems".into(),
                patch: "20.1".into(),
                set_number: 20,
                ..Default::default()
            }],
            augments: vec![AugmentMeta {
                name: "Temporal Acceleration II".into(),
                api_name: "TFT20_Augment_TemporalAcceleration2".into(),
                stage: "All".into(),
                tier: "S".into(),
                augment_tier: 2,
                patch: "20.1".into(),
                set_number: 20,
                ..Default::default()
            }],
            recipes: Vec::new(),
            champions: vec![
                ChampionCatalogEntry {
                    api_name: "TFT20_Zilean".into(),
                    name: "Zilean".into(),
                    cost: 2,
                    is_playable: true,
                    team_size: 1,
                    traits: vec!["Chrono".into()],
                    ..Default::default()
                },
                ChampionCatalogEntry {
                    api_name: "TFT20_Camille".into(),
                    name: "Camille".into(),
                    cost: 4,
                    is_playable: true,
                    team_size: 1,
                    traits: vec!["Chrono".into(), "Aegis".into()],
                    ..Default::default()
                },
                ChampionCatalogEntry {
                    api_name: "TFT20_ClockworkGolem".into(),
                    name: "Clockwork Golem".into(),
                    cost: 0,
                    is_playable: false,
                    team_size: 0,
                    ..Default::default()
                },
            ],
            traits: vec![
                crate::domain::TraitCatalogEntry {
                    api_name: "TFT20_Chrono".into(),
                    name: "Chrono".into(),
                    trait_type: "origin".into(),
                    breakpoints: vec![2, 4, 6],
                    ..Default::default()
                },
                crate::domain::TraitCatalogEntry {
                    api_name: "TFT20_Aegis".into(),
                    name: "Aegis".into(),
                    trait_type: "class".into(),
                    breakpoints: vec![2, 3, 4],
                    ..Default::default()
                },
            ],
            mechanics_tables: None,
        };
        store.replace_active_dataset(&dataset, fid).unwrap();

        let prompt = build_roster_grounded_vision_system_prompt(&store);
        assert!(prompt.contains("Set 20"));
        assert!(prompt.contains("Zilean"));
        assert!(prompt.contains("Camille"));
        assert!(prompt.contains("Chrono 2"));
        assert!(prompt.contains("Temporal Acceleration II"));
        assert!(!prompt.contains("NOTE:"));

        for forbidden in [
            "Set 19",
            "Baron Nashor",
            "Ekko",
            "K'Sante",
            "Braum",
            "K/DA",
            "Beach Pop",
            "Heartsteel",
            "Juggernaut",
            "Pandora's Items",
            "Rock Emblem",
        ] {
            assert!(
                !prompt.contains(forbidden),
                "Set 20 vision system prompt leaked Set 19 string: {forbidden}"
            );
        }

        let obs = BoardObservation {
            stage: "3-2".into(),
            hp: 80,
            gold: 20,
            level: 6,
            board: vec![ObservedUnit {
                name: "Clockwork Golem".into(),
                stars: 1,
                cost: Some(3), // misread summon cost must snap to 0 and survive sanitized()!
                items: vec![],
            }],
            ..Default::default()
        };
        let snapped = snap_observation_to_roster(obs, &store);
        assert_eq!(snapped.board[0].name, "Clockwork Golem");
        assert_eq!(snapped.board[0].cost, Some(0));
    }
}
