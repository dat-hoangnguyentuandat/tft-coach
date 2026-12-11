pub use crate::domain::CoachingLanguage;
use crate::domain::{BoardObservation, CompCandidate, MatchMemorySnapshot};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;

pub fn parse_stage_ordinal(stage: &str) -> Option<(u8, u8)> {
    let trimmed = stage.trim();
    let (major, minor) = trimmed.split_once('-')?;
    let maj = major.trim().parse::<u8>().ok()?;
    let min = minor.trim().parse::<u8>().ok()?;
    if (1..=9).contains(&maj) && (1..=12).contains(&min) {
        Some((maj, min))
    } else {
        None
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UserCoachingOverrides {
    #[serde(default)]
    pub locked_comp_slug: Option<String>,
    #[serde(default)]
    pub contested_comps: Vec<String>,
    #[serde(default)]
    pub coaching_language: Option<CoachingLanguage>,
}

#[derive(Debug, Default, Clone)]
struct MemoryInner {
    round_count: usize,
    last_stage: Option<(u8, u8)>,
    last_hp: Option<i32>,
    last_gold: Option<i32>,
    hp_delta_last_round: Option<i32>,
    locked_comp_slug: Option<String>,
    locked_comp_name: Option<String>,
    locked_carry: Option<String>,
    last_top_comp_slug: Option<String>,
    recent_stages: Vec<String>,
    user_locked_comp_slug: Option<String>,
    contested_comps: Vec<String>,
    coaching_language: CoachingLanguage,
}

impl MemoryInner {
    fn reset_match_preserving_language(&mut self) {
        let lang = self.coaching_language;
        *self = Self {
            coaching_language: lang,
            ..Default::default()
        };
    }

    fn to_snapshot(&self) -> MatchMemorySnapshot {
        MatchMemorySnapshot {
            match_round_count: self.round_count,
            locked_comp_slug: self
                .user_locked_comp_slug
                .clone()
                .or_else(|| self.locked_comp_slug.clone()),
            locked_comp_name: self.locked_comp_name.clone(),
            locked_carry: self.locked_carry.clone(),
            hp_delta_last_round: self.hp_delta_last_round,
            recent_stages: self.recent_stages.clone(),
            user_locked_comp_slug: self.user_locked_comp_slug.clone(),
            contested_comps: self.contested_comps.clone(),
            coaching_language: self.coaching_language,
            last_top_comp_slug: self.last_top_comp_slug.clone(),
        }
    }
}

/// Cross-round memory keeping carry, composition plans, and user lobby overrides stable across planning phases.
/// Automatically detects match resets when stage regresses or HP jumps up into a new lobby.
pub struct MatchMemory {
    lock_from: (u8, u8),
    inner: Mutex<MemoryInner>,
}

impl MatchMemory {
    pub fn new(lock_from_stage: &str) -> Self {
        Self::with_default_language(lock_from_stage, CoachingLanguage::Vi)
    }

    pub fn with_default_language(lock_from_stage: &str, default_lang: CoachingLanguage) -> Self {
        let lock_from = parse_stage_ordinal(lock_from_stage).unwrap_or((3, 2));
        Self {
            lock_from,
            inner: Mutex::new(MemoryInner {
                coaching_language: default_lang,
                ..Default::default()
            }),
        }
    }

    pub fn reset(&self) {
        self.inner.lock().unwrap().reset_match_preserving_language();
    }

    pub fn set_lobby_locks(&self, locked: Option<String>, contested: Vec<String>) {
        let mut state = self.inner.lock().unwrap();
        let clean_lock = locked
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let mut clean_contested = Vec::new();
        for slug in contested {
            let trimmed = slug.trim();
            if !trimmed.is_empty() && !clean_contested.iter().any(|s: &String| s == trimmed) {
                clean_contested.push(trimmed.to_string());
            }
        }

        if let Some(lock_slug) = &clean_lock {
            let lk = crate::recipes::normalize_key(lock_slug);
            clean_contested.retain(|c| c != lock_slug && crate::recipes::normalize_key(c) != lk);
            if state.user_locked_comp_slug.as_deref() != Some(lock_slug.as_str()) {
                state.locked_comp_name = None;
                state.locked_carry = None;
            }
            state.user_locked_comp_slug = Some(lock_slug.clone());
            state.locked_comp_slug = Some(lock_slug.clone());
        } else {
            state.user_locked_comp_slug = None;
            state.locked_comp_slug = None;
            state.locked_comp_name = None;
            state.locked_carry = None;
        }

        if let Some(auto_slug) = &state.locked_comp_slug {
            let ak = crate::recipes::normalize_key(auto_slug);
            if clean_contested
                .iter()
                .any(|c| c == auto_slug || crate::recipes::normalize_key(c) == ak)
            {
                state.locked_comp_slug = None;
                state.locked_comp_name = None;
                state.locked_carry = None;
            }
        }

        state.contested_comps = clean_contested;
    }

    pub fn get_lobby_locks(&self) -> (Option<String>, Vec<String>) {
        let state = self.inner.lock().unwrap();
        (
            state.user_locked_comp_slug.clone(),
            state.contested_comps.clone(),
        )
    }

    pub fn set_coaching_language(&self, lang: CoachingLanguage) {
        self.inner.lock().unwrap().coaching_language = lang;
    }

    pub fn coaching_language(&self) -> CoachingLanguage {
        self.inner.lock().unwrap().coaching_language
    }

    pub fn apply_overrides(&self, overrides: UserCoachingOverrides) {
        self.set_lobby_locks(overrides.locked_comp_slug, overrides.contested_comps);
        if let Some(lang) = overrides.coaching_language {
            self.set_coaching_language(lang);
        }
    }

    pub fn overrides(&self) -> UserCoachingOverrides {
        let state = self.inner.lock().unwrap();
        UserCoachingOverrides {
            locked_comp_slug: state.user_locked_comp_slug.clone(),
            contested_comps: state.contested_comps.clone(),
            coaching_language: Some(state.coaching_language),
        }
    }

    pub fn observe_round(&self, obs: &BoardObservation) -> MatchMemorySnapshot {
        let mut state = self.inner.lock().unwrap();
        let current_ord = parse_stage_ordinal(&obs.stage);

        let is_new_match = match (state.last_stage, current_ord, state.last_hp) {
            (Some(prev), Some(curr), _) if curr < prev => true,
            (Some(prev), Some((1, _)), _) if prev.0 >= 2 && state.round_count > 3 => true,
            (_, _, Some(prev_hp)) if obs.hp > prev_hp + 25 => true,
            _ => false,
        };
        if is_new_match {
            state.reset_match_preserving_language();
        }

        let is_same_reanalyze = state.round_count > 0
            && state.last_stage == current_ord
            && current_ord.is_some()
            && state.last_hp == Some(obs.hp)
            && state.last_gold == Some(obs.gold);

        if !is_same_reanalyze {
            state.round_count += 1;
            state.hp_delta_last_round = state.last_hp.map(|prev| obs.hp - prev);
            if obs.hp > 0 {
                state.last_hp = Some(obs.hp);
            }
            state.last_gold = Some(obs.gold);
            if let Some(ord) = current_ord {
                state.last_stage = Some(ord);
            }
            if state.recent_stages.last().map(String::as_str) != Some(obs.stage.as_str()) {
                state.recent_stages.push(obs.stage.clone());
                if state.recent_stages.len() > 8 {
                    state.recent_stages.remove(0);
                }
            }
        }

        state.to_snapshot()
    }

    pub fn commit_after_ranking(&self, obs: &BoardObservation, candidates: &[CompCandidate]) {
        let Some(best) = candidates.first() else {
            return;
        };
        let mut state = self.inner.lock().unwrap();
        state.last_top_comp_slug = Some(best.slug.clone());

        if let Some(user_slug) = state.user_locked_comp_slug.clone() {
            state.locked_comp_slug = Some(user_slug.clone());
            if let Some(matched) = candidates.iter().find(|c| c.slug == user_slug) {
                state.locked_comp_name = Some(matched.name.clone());
                if !matched.primary_carry.is_empty() {
                    state.locked_carry = Some(matched.primary_carry.clone());
                }
            }
            return;
        }

        let current_ord = parse_stage_ordinal(&obs.stage);
        let past_lock_stage = current_ord.is_some_and(|ord| ord >= self.lock_from);

        if let Some(locked_slug) = &state.locked_comp_slug {
            if locked_slug == &best.slug {
                return;
            }
            let locked_still_viable = candidates
                .iter()
                .find(|c| &c.slug == locked_slug)
                .is_some_and(|c| best.score - c.score < 10);
            if locked_still_viable && obs.hp >= 30 {
                return;
            }
        }

        let strong_lead = candidates
            .get(1)
            .map(|second| best.score - second.score >= 4)
            .unwrap_or(true);
        if (past_lock_stage && best.score >= 16) || (best.score >= 22 && strong_lead) {
            state.locked_comp_slug = Some(best.slug.clone());
            state.locked_comp_name = Some(best.name.clone());
            if !best.primary_carry.is_empty() {
                state.locked_carry = Some(best.primary_carry.clone());
            }
        }
    }

    pub fn snapshot(&self) -> MatchMemorySnapshot {
        self.inner.lock().unwrap().to_snapshot()
    }

    /// Accepts a strategic comp recommendation from the async LLM (`qwen3.8-27b`) on Stage >= 2-1
    /// when the user has not manually locked a comp and the comp is not marked contested.
    pub fn hint_comp_from_llm(
        &self,
        slug: &str,
        name: &str,
        primary_carry: Option<&str>,
        stage: &str,
    ) {
        let slug = slug.trim();
        if slug.is_empty() {
            return;
        }
        if !parse_stage_ordinal(stage).is_some_and(|ord| ord >= (2, 1)) {
            return;
        }
        let mut state = self.inner.lock().unwrap();
        if state.user_locked_comp_slug.is_some() {
            return;
        }
        let sk = crate::recipes::normalize_key(slug);
        if state
            .contested_comps
            .iter()
            .any(|c| crate::recipes::normalize_key(c) == sk)
        {
            return;
        }
        state.locked_comp_slug = Some(slug.to_string());
        if !name.trim().is_empty() {
            state.locked_comp_name = Some(name.trim().to_string());
        }
        if let Some(carry) = primary_carry.map(str::trim).filter(|s| !s.is_empty()) {
            state.locked_carry = Some(carry.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_regression_clears_locks_and_contested_while_preserving_language() {
        let mem = MatchMemory::with_default_language("3-2", CoachingLanguage::Vi);
        mem.set_coaching_language(CoachingLanguage::En);
        mem.set_lobby_locks(
            Some("kda-ahri".to_string()),
            vec!["true-damage-ekko".to_string()],
        );

        let r1 = BoardObservation {
            stage: "4-2".into(),
            hp: 62,
            gold: 30,
            level: 8,
            ..Default::default()
        };
        let snap1 = mem.observe_round(&r1);
        assert_eq!(snap1.match_round_count, 1);
        assert_eq!(snap1.user_locked_comp_slug.as_deref(), Some("kda-ahri"));
        assert_eq!(snap1.contested_comps, vec!["true-damage-ekko".to_string()]);
        assert_eq!(snap1.coaching_language, CoachingLanguage::En);

        // New match detected at Stage 2-1 with 100 HP -> clears locks & contested, keeps English!
        let r2 = BoardObservation {
            stage: "2-1".into(),
            hp: 100,
            gold: 10,
            level: 4,
            ..Default::default()
        };
        let snap2 = mem.observe_round(&r2);
        assert_eq!(snap2.match_round_count, 1);
        assert!(snap2.locked_comp_slug.is_none());
        assert!(snap2.user_locked_comp_slug.is_none());
        assert!(snap2.contested_comps.is_empty());
        assert_eq!(snap2.coaching_language, CoachingLanguage::En);
    }

    #[test]
    fn reanalyzing_same_board_does_not_inflate_round_counter() {
        let mem = MatchMemory::new("3-2");
        let obs = BoardObservation {
            stage: "3-5".into(),
            hp: 71,
            gold: 42,
            level: 7,
            ..Default::default()
        };
        let s1 = mem.observe_round(&obs);
        let s2 = mem.observe_round(&obs);
        assert_eq!(s1.match_round_count, 1);
        assert_eq!(s2.match_round_count, 1);
    }
}
