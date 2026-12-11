use crate::domain::ItemRecipe;
use std::collections::HashMap;

pub fn normalize_key(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

pub fn fold_vietnamese_ascii(value: &str) -> String {
    value
        .chars()
        .map(|c| match c {
            'à' | 'á' | 'ạ' | 'ả' | 'ã' | 'â' | 'ầ' | 'ấ' | 'ậ' | 'ẩ' | 'ẫ' | 'ă' | 'ằ'
            | 'ắ' | 'ặ' | 'ẳ' | 'ẵ' => 'a',
            'À' | 'Á' | 'Ạ' | 'Ả' | 'Ã' | 'Â' | 'Ầ' | 'Ấ' | 'Ậ' | 'Ẩ' | 'Ẫ' | 'Ă' | 'Ằ'
            | 'Ắ' | 'Ặ' | 'Ẳ' | 'Ẵ' => 'A',
            'è' | 'é' | 'ẹ' | 'ẻ' | 'ẽ' | 'ê' | 'ề' | 'ế' | 'ệ' | 'ể' | 'ễ' => 'e',
            'È' | 'É' | 'Ẹ' | 'Ẻ' | 'Ẽ' | 'Ê' | 'Ề' | 'Ế' | 'Ệ' | 'Ể' | 'Ễ' => 'E',
            'ì' | 'í' | 'ị' | 'ỉ' | 'ĩ' => 'i',
            'Ì' | 'Í' | 'Ị' | 'Ỉ' | 'Ĩ' => 'I',
            'ò' | 'ó' | 'ọ' | 'ỏ' | 'õ' | 'ô' | 'ồ' | 'ố' | 'ộ' | 'ổ' | 'ỗ' | 'ơ' | 'ờ'
            | 'ớ' | 'ợ' | 'ở' | 'ỡ' => 'o',
            'Ò' | 'Ó' | 'Ọ' | 'Ỏ' | 'Õ' | 'Ô' | 'Ồ' | 'Ố' | 'Ộ' | 'Ổ' | 'Ỗ' | 'Ơ' | 'Ờ'
            | 'Ớ' | 'Ợ' | 'Ở' | 'Ỡ' => 'O',
            'ù' | 'ú' | 'ụ' | 'ủ' | 'ũ' | 'ư' | 'ừ' | 'ứ' | 'ự' | 'ử' | 'ữ' => 'u',
            'Ù' | 'Ú' | 'Ụ' | 'Ủ' | 'Ũ' | 'Ư' | 'Ừ' | 'Ứ' | 'Ự' | 'Ử' | 'Ữ' => 'U',
            'ỳ' | 'ý' | 'ỵ' | 'ỷ' | 'ỹ' => 'y',
            'Ỳ' | 'Ý' | 'Ỵ' | 'Ỷ' | 'Ỹ' => 'Y',
            'đ' => 'd',
            'Đ' => 'D',
            other => other,
        })
        .collect()
}

pub fn canonical_component(raw: &str) -> Option<&'static str> {
    let stripped = raw
        .trim()
        .trim_start_matches("DA_Component_")
        .trim_start_matches("DA_")
        .trim_start_matches("TFT_Item_");
    let key = normalize_key(&fold_vietnamese_ascii(stripped));
    match key.as_str() {
        "bfsword" | "sword" | "kiembf" | "kiem" => Some("B.F. Sword"),
        "recurvebow" | "bow" | "cunggo" | "cung" => Some("Recurve Bow"),
        "needlesslylargerod" | "rod" | "largerod" | "gayquakho" | "gay" => {
            Some("Needlessly Large Rod")
        }
        "tearofthegoddess" | "tear" | "nuocmatnuthan" | "nuocmat" => Some("Tear of the Goddess"),
        "chainvest" | "vest" | "giapluoi" | "giap" => Some("Chain Vest"),
        "giantsbelt" | "belt" | "dailungkhonglo" | "dailung" => Some("Giant's Belt"),
        "negatroncloak" | "cloak" | "aochoangbac" | "aochoang" => Some("Negatron Cloak"),
        "sparringgloves" | "glove" | "gloves" | "gangbaoho" | "gangdautap" | "gang" => {
            Some("Sparring Gloves")
        }
        "spatula" | "spat" | "xengvang" | "xeng" => Some("Spatula"),
        "fryingpan" | "pan" | "goldenpan" | "tacticianspan" | "chaovang" | "chao" => {
            Some("Frying Pan")
        }
        _ => None,
    }
}

pub fn ordered_pair(a: &str, b: &str) -> (String, String) {
    if a <= b {
        (a.to_string(), b.to_string())
    } else {
        (b.to_string(), a.to_string())
    }
}

/// Verified 39 universal 2-component craftable items (36 standard + 3 Tactician items)
/// measured against live TFTAcademy & CommunityDragon (TFT Set 19).
pub fn verified_set19_base_recipes() -> Vec<ItemRecipe> {
    const PROVENANCE: &str = "CommunityDragon-VerifiedBaseline (TFT Set 19)";
    let rows: &[(&str, &str, &str, &str)] = &[
        ("B.F. Sword", "B.F. Sword", "Deathblade", "TFT_Item_CorruptedDeathblade"),
        ("B.F. Sword", "Chain Vest", "Edge of Night", "TFT_Item_GuardianAngel"),
        ("B.F. Sword", "Giant's Belt", "Sterak's Gage", "TFT_Item_SteraksGage"),
        ("B.F. Sword", "Needlessly Large Rod", "Hextech Gunblade", "TFT_Item_HextechGunblade"),
        ("B.F. Sword", "Negatron Cloak", "Bloodthirster", "TFT_Item_Bloodthirster"),
        ("B.F. Sword", "Recurve Bow", "Giant Slayer", "TFT_Item_MadredsBloodrazor"),
        ("B.F. Sword", "Sparring Gloves", "Infinity Edge", "TFT_Item_CorruptedInfinityEdge"),
        ("B.F. Sword", "Tear of the Goddess", "Spear of Shojin", "TFT_Item_CorruptedSpearOfShojin"),
        ("Chain Vest", "Chain Vest", "Bramble Vest", "TFT_Item_BrambleVest"),
        ("Chain Vest", "Giant's Belt", "Sunfire Cape", "TFT_Item_RedBuff"),
        ("Chain Vest", "Needlessly Large Rod", "Crownguard", "TFT_Item_Crownguard"),
        ("Chain Vest", "Negatron Cloak", "Gargoyle Stoneplate", "TFT_Item_CorruptedGargoyleStoneplate"),
        ("Chain Vest", "Recurve Bow", "Titan's Resolve", "TFT_Item_TitansResolve"),
        ("Chain Vest", "Sparring Gloves", "Steadfast Heart", "TFT_Item_NightHarvester"),
        ("Chain Vest", "Tear of the Goddess", "Protector's Vow", "TFT_Item_FrozenHeart"),
        ("Giant's Belt", "Giant's Belt", "Warmog's Armor", "TFT_Item_CorruptedWarmogsArmor"),
        ("Giant's Belt", "Needlessly Large Rod", "Morellonomicon", "TFT_Item_Morellonomicon"),
        ("Giant's Belt", "Negatron Cloak", "Evenshroud", "TFT_Item_SpectralGauntlet"),
        ("Giant's Belt", "Recurve Bow", "Nashor's Tooth", "TFT_Item_Leviathan"),
        ("Giant's Belt", "Sparring Gloves", "Striker's Flail", "TFT_Item_PowerGauntlet"),
        ("Giant's Belt", "Tear of the Goddess", "Spirit Visage", "TFT_Item_CorruptedRedemption"),
        ("Needlessly Large Rod", "Needlessly Large Rod", "Rabadon's Deathcap", "TFT_Item_CorruptedRabadonsDeathcap"),
        ("Needlessly Large Rod", "Negatron Cloak", "Ionic Spark", "TFT_Item_IonicSpark"),
        ("Needlessly Large Rod", "Recurve Bow", "Guinsoo's Rageblade", "TFT_Item_CorruptedGuinsoosRageblade"),
        ("Needlessly Large Rod", "Sparring Gloves", "Jeweled Gauntlet", "TFT_Item_CorruptedJeweledGauntlet"),
        ("Needlessly Large Rod", "Tear of the Goddess", "Archangel's Staff", "TFT_Item_ArchangelsStaff"),
        ("Negatron Cloak", "Negatron Cloak", "Dragon's Claw", "TFT_Item_DragonsClaw"),
        ("Negatron Cloak", "Recurve Bow", "Kraken's Fury", "TFT_Item_RunaansHurricane"),
        ("Negatron Cloak", "Sparring Gloves", "Quicksilver", "TFT_Item_Quicksilver"),
        ("Negatron Cloak", "Tear of the Goddess", "Adaptive Helm", "TFT_Item_AdaptiveHelm"),
        ("Recurve Bow", "Recurve Bow", "Red Buff", "TFT_Item_RapidFireCannon"),
        ("Recurve Bow", "Sparring Gloves", "Last Whisper", "TFT_Item_LastWhisper"),
        ("Recurve Bow", "Tear of the Goddess", "Void Staff", "TFT_Item_StatikkShiv"),
        ("Sparring Gloves", "Sparring Gloves", "Thief's Gloves", "TFT_Item_ThiefsGloves"),
        ("Sparring Gloves", "Tear of the Goddess", "Hand Of Justice", "TFT_Item_CorruptedHandOfJustice"),
        ("Tear of the Goddess", "Tear of the Goddess", "Blue Buff", "TFT_Item_BlueBuff"),
        ("Spatula", "Spatula", "Tactician's Crown", "TFT_Item_ForceOfNature"),
        ("Frying Pan", "Frying Pan", "Tactician's Cape", "TFT_Item_TacticiansRing"),
        ("Frying Pan", "Spatula", "Tactician's Shield", "TFT_Item_TacticiansScepter"),
    ];

    rows.iter()
        .map(|(a, b, name, api)| {
            let (ca, cb) = ordered_pair(a, b);
            ItemRecipe {
                result_name: (*name).to_string(),
                result_api_name: (*api).to_string(),
                component_a: ca,
                component_b: cb,
                is_emblem: false,
                granted_trait: None,
                provenance: PROVENANCE.to_string(),
            }
        })
        .collect()
}

#[derive(Debug, Clone)]
pub struct RecipeBook {
    by_pair: HashMap<(String, String), ItemRecipe>,
    by_result_key: HashMap<String, ItemRecipe>,
}

impl Default for RecipeBook {
    fn default() -> Self {
        Self::from_recipes(verified_set19_base_recipes())
    }
}

impl RecipeBook {
    pub fn from_recipes(live_recipes: Vec<ItemRecipe>) -> Self {
        let mut by_pair = HashMap::new();
        let mut by_result_key = HashMap::new();

        for base in verified_set19_base_recipes() {
            let pair = ordered_pair(&base.component_a, &base.component_b);
            by_result_key.insert(normalize_key(&base.result_name), base.clone());
            by_pair.insert(pair, base);
        }

        for mut rec in live_recipes {
            let ca = canonical_component(&rec.component_a)
                .map(str::to_string)
                .unwrap_or_else(|| rec.component_a.clone());
            let cb = canonical_component(&rec.component_b)
                .map(str::to_string)
                .unwrap_or_else(|| rec.component_b.clone());
            let (oa, ob) = ordered_pair(&ca, &cb);
            rec.component_a = oa.clone();
            rec.component_b = ob.clone();
            if let Some(prev) = by_pair.get(&(oa.clone(), ob.clone())) {
                by_result_key.remove(&normalize_key(&prev.result_name));
            }
            by_result_key.insert(normalize_key(&rec.result_name), rec.clone());
            by_pair.insert((oa, ob), rec);
        }

        Self {
            by_pair,
            by_result_key,
        }
    }

    pub fn recipe_for_item(&self, item_name: &str) -> Option<&ItemRecipe> {
        self.by_result_key.get(&normalize_key(item_name))
    }

    pub fn recipe_for_pair(&self, comp_a: &str, comp_b: &str) -> Option<&ItemRecipe> {
        let ca = canonical_component(comp_a)?;
        let cb = canonical_component(comp_b)?;
        self.by_pair.get(&ordered_pair(ca, cb))
    }

    pub fn all_recipes(&self) -> Vec<ItemRecipe> {
        let mut all: Vec<ItemRecipe> = self.by_pair.values().cloned().collect();
        all.sort_by(|a, b| a.result_name.cmp(&b.result_name));
        all
    }

    /// Computes every distinct legal 2-component craft from the multiset of raw components currently on bench.
    pub fn legal_crafts_from_components(&self, raw_components: &[String]) -> Vec<ItemRecipe> {
        let mut counts: HashMap<String, usize> = HashMap::new();
        for raw in raw_components {
            if let Some(canon) = canonical_component(raw) {
                *counts.entry(canon.to_string()).or_default() += 1;
            }
        }
        let distinct: Vec<String> = counts.keys().cloned().collect();
        let mut craftable = Vec::new();
        for i in 0..distinct.len() {
            for j in i..distinct.len() {
                let a = &distinct[i];
                let b = &distinct[j];
                if a == b && counts.get(a).copied().unwrap_or(0) < 2 {
                    continue;
                }
                let pair = ordered_pair(a, b);
                if let Some(recipe) = self.by_pair.get(&pair) {
                    craftable.push(recipe.clone());
                }
            }
        }
        craftable.sort_by(|x, y| x.result_name.cmp(&y.result_name));
        craftable
    }

    /// Verifies whether `item_name` can legally be crafted right now from `raw_components`.
    pub fn can_craft(&self, item_name: &str, raw_components: &[String]) -> Option<(String, String)> {
        let target_key = normalize_key(item_name);
        self.legal_crafts_from_components(raw_components)
            .into_iter()
            .find(|r| normalize_key(&r.result_name) == target_key)
            .map(|r| (r.component_a, r.component_b))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiset_component_counts_prevent_illegal_double_bow_craft() {
        let book = RecipeBook::default();
        let single_bow = vec!["Bow".to_string(), "Tear".to_string()];
        let crafts = book.legal_crafts_from_components(&single_bow);
        assert_eq!(crafts.len(), 1);
        assert_eq!(crafts[0].result_name, "Void Staff");
        assert!(book.can_craft("Red Buff", &single_bow).is_none());

        let double_bow = vec!["Recurve Bow".to_string(), "Bow".to_string(), "Belt".to_string()];
        assert!(book.can_craft("Red Buff", &double_bow).is_some());
        assert!(book.can_craft("Nashor's Tooth", &double_bow).is_some());
    }

    #[test]
    fn set19_updated_items_and_vietnamese_diacritics_match_baseline() {
        let book = RecipeBook::default();
        let bench = vec![
            "Đai Lưng Khổng Lồ".to_string(),
            "Nước Mắt Nữ Thần".to_string(),
            "Găng Đấu Tập".to_string(),
            "Áo Choàng Bạc".to_string(),
            "Cung Gỗ".to_string(),
        ];
        assert!(book.can_craft("Spirit Visage", &bench).is_some());
        assert!(book.can_craft("Striker's Flail", &bench).is_some());
        assert!(book.can_craft("Kraken's Fury", &bench).is_some());
        assert!(book.can_craft("Void Staff", &bench).is_some());
    }

    #[test]
    fn emblem_recipes_preserve_granted_trait_and_frying_pan_pairs() {
        let book = RecipeBook::from_recipes(vec![
            ItemRecipe {
                result_name: "K/DA Emblem".into(),
                result_api_name: "DA_KDA19_Emblem".into(),
                component_a: "DA_Component_Spatula".into(),
                component_b: "DA_Component_NeedlesslyLargeRod".into(),
                is_emblem: true,
                granted_trait: Some("K/DA".into()),
                provenance: "TFTAcademy Assets".into(),
            },
            ItemRecipe {
                result_name: "Beach Pop Emblem".into(),
                result_api_name: "DA_OceanSong19_Emblem".into(),
                component_a: "Chảo Vàng".into(),
                component_b: "Nước Mắt Nữ Thần".into(),
                is_emblem: true,
                granted_trait: Some("Beach Pop".into()),
                provenance: "TFTAcademy Assets".into(),
            },
        ]);

        let bench = vec![
            "Xẻng Vàng".into(),
            "Needlessly Large Rod".into(),
            "Frying Pan".into(),
            "Tear".into(),
        ];
        let legal = book.legal_crafts_from_components(&bench);
        let kda_emb = legal
            .iter()
            .find(|r| r.result_name == "K/DA Emblem")
            .expect("K/DA Emblem craftable");
        assert!(kda_emb.is_emblem);
        assert_eq!(kda_emb.granted_trait.as_deref(), Some("K/DA"));

        let bp_emb = legal
            .iter()
            .find(|r| r.result_name == "Beach Pop Emblem")
            .expect("Beach Pop Emblem craftable");
        assert!(bp_emb.is_emblem);
        assert_eq!(bp_emb.granted_trait.as_deref(), Some("Beach Pop"));
    }
}
