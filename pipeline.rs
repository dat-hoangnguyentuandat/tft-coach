use crate::automation::{
    ClickBotzBridge, ClickBotzStatus, CompiledAutomationPlan, ExecuteOptions, ExecutionReport,
};
use crate::autoplay::{AutoPlayController, AutoPlayStatus};
use crate::capture::CapturedFrame;
use crate::config::{
    DialectKind, HarnessConfig, PerceptionProfile, ProviderKind, ReasoningProfile,
};
use crate::dialect::render_reasoning_prompt;
use crate::domain::{
    AssetCatalog, BoardObservation, CoachingLanguage, CoachDecision, GroundedPacket, LiveHudAdvice,
    MatchMemorySnapshot, StoreStatus,
};
use crate::engine::HarnessEngine;
use crate::guard::{apply_deterministic_guards, parse_and_guard_decision};
use crate::local_vision::{
    extract_board_local_from_frame, prewarm_local_vision, LocalSlotIdentityCache,
};
use crate::memory::{MatchMemory, UserCoachingOverrides};
use crate::perception::{extract_board_from_image, snap_observation_to_roster};
use crate::providers::{
    invoke_model, probe_model_connection, synthesize_deterministic_decision,
    ConnectionProbeReport, ConnectionProbeRequest, ModelCall,
};
use crate::store::KnowledgeStore;
use crate::sync::MetaSyncClient;
use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdHocModelSpec {
    pub provider: String,
    #[serde(default)]
    pub base_url: String,
    pub model: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub dialect: Option<DialectKind>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AnalyzeInput {
    #[serde(default)]
    pub observation: Option<BoardObservation>,
    #[serde(default)]
    pub image_data_url: Option<String>,
    #[serde(default)]
    pub reasoning_profile: Option<String>,
    #[serde(default)]
    pub perception_profile: Option<String>,
    #[serde(default)]
    pub ad_hoc_reasoning: Option<AdHocModelSpec>,
    #[serde(default)]
    pub ad_hoc_perception: Option<AdHocModelSpec>,
    #[serde(default)]
    pub override_api_key: Option<String>,
    #[serde(default)]
    pub coaching_language: Option<CoachingLanguage>,
    #[serde(default)]
    pub compile_clickbotz_plan: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OverlaySettingsUpdate {
    pub perception_profile_id: String,
    pub perception_provider: String,
    pub perception_base_url: String,
    pub perception_model: String,
    pub perception_api_key: Option<String>,
    pub reasoning_profile_id: String,
    pub reasoning_provider: String,
    pub reasoning_base_url: String,
    pub reasoning_model: String,
    pub reasoning_api_key: Option<String>,
    pub live_execute: bool,
    pub poll_interval_ms: u64,
    #[serde(default)]
    pub use_local_ocr: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnalyzeOutput {
    pub packet: GroundedPacket,
    pub decision: CoachDecision,
    pub hud_advice: LiveHudAdvice,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automation_plan: Option<CompiledAutomationPlan>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileInfo {
    pub id: String,
    pub provider: String,
    pub base_url: String,
    pub model: String,
    pub dialect: Option<String>,
    pub supports_vision: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HarnessStatusReport {
    pub active_reasoning_profile: String,
    pub active_perception_profile: String,
    pub coaching_language: CoachingLanguage,
    pub allow_fallback: bool,
    pub has_cached_observation: bool,
    pub locked_comp_slug: Option<String>,
    pub contested_comp_slugs: Vec<String>,
    pub config_path: Option<String>,
    pub database_path: String,
    pub store: StoreStatus,
    pub memory: MatchMemorySnapshot,
    pub clickbotz: ClickBotzStatus,
    pub autoplay: AutoPlayStatus,
    pub reasoning_profiles: Vec<ProfileInfo>,
    pub perception_profiles: Vec<ProfileInfo>,
}

pub struct HarnessCoordinator {
    store: Arc<KnowledgeStore>,
    memory: Arc<MatchMemory>,
    clickbotz: Arc<ClickBotzBridge>,
    autoplay: Arc<AutoPlayController>,
    local_slot_cache: Arc<LocalSlotIdentityCache>,
    icon_cache_path: PathBuf,
    config: RwLock<HarnessConfig>,
    config_path: Option<PathBuf>,
    last_observation: Mutex<Option<BoardObservation>>,
    last_decision_pair: Mutex<Option<(GroundedPacket, CoachDecision)>>,
}

impl HarnessCoordinator {
    pub fn open_default(explicit_config: Option<&Path>, explicit_db: Option<&Path>) -> Result<Self> {
        let (cfg, cfg_path) = HarnessConfig::load_or_default(explicit_config)?;
        let db_path = explicit_db
            .map(Path::to_path_buf)
            .unwrap_or_else(|| cfg.resolve_database_path_with_config(cfg_path.as_deref()));
        let store = Arc::new(KnowledgeStore::open(db_path)?);
        let memory = Arc::new(MatchMemory::with_default_language(
            &cfg.lock_comp_from_stage,
            cfg.default_coaching_language,
        ));
        let project_root = HarnessConfig::resolve_project_root_with_config(cfg_path.as_deref());
        let cb_cfg_path = cfg.resolve_clickbotz_config_path_with_config(cfg_path.as_deref());
        let clickbotz = Arc::new(ClickBotzBridge::open(
            Some(&cb_cfg_path),
            project_root.as_deref(),
        )?);
        let icon_cache_path = project_root
            .as_deref()
            .map(|r| r.join("data").join("item_icon_sigs.json"))
            .unwrap_or_else(|| PathBuf::from("data/item_icon_sigs.json"));
        Ok(Self {
            store,
            memory,
            clickbotz,
            autoplay: Arc::new(AutoPlayController::new()),
            local_slot_cache: Arc::new(LocalSlotIdentityCache::new()),
            icon_cache_path,
            config: RwLock::new(cfg),
            config_path: cfg_path,
            last_observation: Mutex::new(None),
            last_decision_pair: Mutex::new(None),
        })
    }

    pub fn with_store(
        store: Arc<KnowledgeStore>,
        cfg: HarnessConfig,
        cfg_path: Option<PathBuf>,
    ) -> Self {
        let memory = Arc::new(MatchMemory::with_default_language(
            &cfg.lock_comp_from_stage,
            cfg.default_coaching_language,
        ));
        let project_root = HarnessConfig::resolve_project_root_with_config(cfg_path.as_deref());
        let cb_cfg_path = cfg.resolve_clickbotz_config_path_with_config(cfg_path.as_deref());
        let clickbotz = Arc::new(
            ClickBotzBridge::open(Some(&cb_cfg_path), project_root.as_deref())
                .unwrap_or_else(|_| ClickBotzBridge::open(None, None).expect("default ClickBotzBridge")),
        );
        let icon_cache_path = project_root
            .as_deref()
            .map(|r| r.join("data").join("item_icon_sigs.json"))
            .unwrap_or_else(|| PathBuf::from("data/item_icon_sigs.json"));
        Self {
            store,
            memory,
            clickbotz,
            autoplay: Arc::new(AutoPlayController::new()),
            local_slot_cache: Arc::new(LocalSlotIdentityCache::new()),
            icon_cache_path,
            config: RwLock::new(cfg),
            config_path: cfg_path,
            last_observation: Mutex::new(None),
            last_decision_pair: Mutex::new(None),
        }
    }

    pub fn store(&self) -> &Arc<KnowledgeStore> {
        &self.store
    }

    pub fn memory(&self) -> &Arc<MatchMemory> {
        &self.memory
    }

    pub fn clickbotz(&self) -> &Arc<ClickBotzBridge> {
        &self.clickbotz
    }

    pub fn autoplay(&self) -> &Arc<AutoPlayController> {
        &self.autoplay
    }

    pub fn local_slot_cache(&self) -> &Arc<LocalSlotIdentityCache> {
        &self.local_slot_cache
    }

    pub fn icon_cache_path(&self) -> &Path {
        &self.icon_cache_path
    }

    pub fn uses_local_ocr(&self, perception_override: Option<&str>) -> bool {
        let cfg = self.config.read().unwrap();
        let pid = perception_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(cfg.active_perception_profile.as_str());
        if pid.eq_ignore_ascii_case("local-win-ocr") || pid.eq_ignore_ascii_case("local_ocr") {
            return true;
        }
        cfg.perception_profiles
            .get(pid)
            .map(|p| matches!(p.provider, ProviderKind::LocalOcr))
            .unwrap_or(false)
    }

    pub fn observe_frame_local(&self, frame: &CapturedFrame) -> Result<BoardObservation> {
        let catalog = self.store.load_asset_catalog()?;
        let cb_cfg = self.clickbotz.config_snapshot();
        extract_board_local_from_frame(
            frame,
            &catalog,
            &cb_cfg,
            &self.icon_cache_path,
            Some(&self.local_slot_cache),
        )
    }

    pub fn prewarm_local_ocr(&self) {
        if let Ok(catalog) = self.store.load_asset_catalog() {
            prewarm_local_vision(&self.icon_cache_path, &catalog);
        }
    }

    pub fn compile_last_clickbotz_plan(&self) -> Option<CompiledAutomationPlan> {
        let guard = self.last_decision_pair.lock().unwrap();
        guard
            .as_ref()
            .map(|(pkt, dec)| self.clickbotz.compile_plan(dec, pkt))
    }

    pub async fn execute_last_clickbotz_plan(
        &self,
        options: ExecuteOptions,
    ) -> Result<Option<(CompiledAutomationPlan, ExecutionReport)>> {
        let Some(plan) = self.compile_last_clickbotz_plan() else {
            return Ok(None);
        };
        let report = self.clickbotz.execute_script(&plan.script, options).await?;
        Ok(Some((plan, report)))
    }

    pub fn config_snapshot(&self) -> HarnessConfig {
        self.config.read().unwrap().clone()
    }

    pub fn reset_memory(&self) {
        self.memory.reset();
        *self.last_observation.lock().unwrap() = None;
        *self.last_decision_pair.lock().unwrap() = None;
    }

    pub fn set_lobby_locks(&self, locked: Option<String>, contested: Vec<String>) {
        self.memory.set_lobby_locks(locked, contested);
    }

    pub fn get_lobby_locks(&self) -> (Option<String>, Vec<String>) {
        self.memory.get_lobby_locks()
    }

    pub fn set_coaching_language(&self, lang: CoachingLanguage) {
        self.memory.set_coaching_language(lang);
        self.config.write().unwrap().default_coaching_language = lang;
    }

    pub fn coaching_language(&self) -> CoachingLanguage {
        self.memory.coaching_language()
    }

    pub fn apply_overrides(&self, overrides: UserCoachingOverrides) {
        if let Some(lang) = overrides.coaching_language {
            self.config.write().unwrap().default_coaching_language = lang;
        }
        self.memory.apply_overrides(overrides);
    }

    pub fn asset_catalog(&self) -> Result<AssetCatalog> {
        self.store.load_asset_catalog()
    }

    pub fn last_observation_snapshot(&self) -> Option<BoardObservation> {
        self.last_observation.lock().unwrap().clone()
    }

    pub fn last_decision_snapshot(&self) -> Option<CoachDecision> {
        self.last_decision_pair
            .lock()
            .unwrap()
            .as_ref()
            .map(|(_, d)| d.clone())
    }

    pub fn apply_and_save_overlay_settings(&self, upd: OverlaySettingsUpdate) -> Result<()> {
        let vlm_id = upd.perception_profile_id.trim().to_string();
        let llm_id = upd.reasoning_profile_id.trim().to_string();
        if vlm_id.is_empty() || llm_id.is_empty() {
            bail!("Profile ID không được để trống.");
        }
        let vlm_model = upd.perception_model.trim().to_string();
        let llm_model = upd.reasoning_model.trim().to_string();
        if vlm_model.is_empty() || llm_model.is_empty() {
            bail!("Tên model VLM và LLM không được để trống.");
        }

        let vlm_provider = ProviderKind::from_loose(&upd.perception_provider);
        let llm_provider = ProviderKind::from_loose(&upd.reasoning_provider);

        let vlm_key = upd
            .perception_api_key
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let llm_key = upd
            .reasoning_api_key
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let next_cfg = {
            let mut cfg = self.config.write().unwrap();
            if upd.use_local_ocr {
                cfg.active_perception_profile = "local-win-ocr".to_string();
                cfg.perception_profiles.insert(
                    "local-win-ocr".to_string(),
                    PerceptionProfile {
                        provider: ProviderKind::LocalOcr,
                        base_url: String::new(),
                        model: "win11-ocr-icon-cv".to_string(),
                        api_key: None,
                        api_key_env: None,
                        timeout_secs: 10,
                    },
                );
            } else {
                cfg.active_perception_profile = vlm_id.clone();
                let vlm_entry = cfg
                    .perception_profiles
                    .entry(vlm_id)
                    .or_insert_with(|| PerceptionProfile {
                        provider: vlm_provider,
                        base_url: upd.perception_base_url.trim().to_string(),
                        model: vlm_model.clone(),
                        api_key: vlm_key.clone(),
                        api_key_env: vlm_provider.default_api_key_env().map(str::to_string),
                        timeout_secs: 30,
                    });
                vlm_entry.provider = vlm_provider;
                vlm_entry.base_url = if upd.perception_base_url.trim().is_empty() {
                    vlm_provider.default_base_url().to_string()
                } else {
                    upd.perception_base_url.trim().to_string()
                };
                vlm_entry.model = vlm_model;
                if vlm_key.is_some() {
                    vlm_entry.api_key = vlm_key;
                }
                if vlm_entry.api_key_env.is_none() {
                    vlm_entry.api_key_env = vlm_provider.default_api_key_env().map(str::to_string);
                }
            }

            cfg.active_reasoning_profile = llm_id.clone();

            let llm_entry = cfg
                .reasoning_profiles
                .entry(llm_id)
                .or_insert_with(|| {
                    ReasoningProfile::ad_hoc(
                        llm_provider.as_str(),
                        &upd.reasoning_base_url,
                        &llm_model,
                        llm_key.as_deref().unwrap_or(""),
                    )
                });
            llm_entry.provider = llm_provider;
            llm_entry.base_url = if upd.reasoning_base_url.trim().is_empty() {
                llm_provider.default_base_url().to_string()
            } else {
                upd.reasoning_base_url.trim().to_string()
            };
            llm_entry.model = llm_model.clone();
            llm_entry.dialect = DialectKind::infer_for_model(&llm_model);
            // When Local OCR is active, strictly disable vision payloads so ANY text-only model works!
            llm_entry.supports_vision =
                !upd.use_local_ocr && !matches!(llm_provider, ProviderKind::RuleOnly);
            // Keep enough token headroom so Vietnamese Challenger JSON never truncates mid-object
            llm_entry.max_tokens = llm_entry.max_tokens.clamp(768, 1200);
            llm_entry.timeout_secs = llm_entry.timeout_secs.clamp(25, 45);
            if llm_key.is_some() {
                llm_entry.api_key = llm_key;
            }
            if llm_entry.api_key_env.is_none() {
                llm_entry.api_key_env = llm_provider.default_api_key_env().map(str::to_string);
            }
            cfg.clone()
        };

        let save_models_path = self
            .config_path
            .clone()
            .unwrap_or_else(|| PathBuf::from("config/models.toml"));
        next_cfg.save_to_file(&save_models_path)?;

        let mut cb = self.clickbotz.config_snapshot();
        cb.enabled = upd.live_execute;
        cb.dry_run = !upd.live_execute;
        self.clickbotz.update_config(cb, true)?;

        Ok(())
    }

    pub async fn test_connection(&self, req: ConnectionProbeRequest) -> ConnectionProbeReport {
        let cfg = self.config_snapshot();
        let override_key = req.api_key.as_deref().filter(|s| !s.trim().is_empty());

        let profile_lookup = req
            .profile_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                req.model
                    .as_deref()
                    .and_then(|m| m.strip_prefix("profile:").or_else(|| m.strip_prefix("synapse:")))
            });

        if let Some(pid) = profile_lookup {
            let pid = pid.trim();
            if let Some(r_prof) = cfg.reasoning_profiles.get(pid) {
                let key = r_prof.resolve_api_key(override_key);
                return probe_model_connection(
                    r_prof.provider,
                    &r_prof.resolved_base_url(),
                    &r_prof.model,
                    &key,
                    r_prof.supports_vision,
                )
                .await;
            }
            if let Some(p_prof) = cfg.perception_profiles.get(pid) {
                let key = p_prof.resolve_api_key(override_key);
                return probe_model_connection(
                    p_prof.provider,
                    &p_prof.resolved_base_url(),
                    &p_prof.model,
                    &key,
                    true,
                )
                .await;
            }
            return ConnectionProbeReport {
                ok: false,
                provider: "unknown".to_string(),
                resolved_base_url: String::new(),
                requested_model: pid.to_string(),
                responded_model: None,
                supports_vision: false,
                latency_ms: 0,
                message: format!("Profile '{pid}' not found in HarnessConfig."),
            };
        }

        if req
            .provider
            .as_deref()
            .is_some_and(|p| p.eq_ignore_ascii_case("synapse") || p.eq_ignore_ascii_case("harness"))
        {
            let target_id = req
                .model
                .as_deref()
                .filter(|m| !m.trim().is_empty() && !m.eq_ignore_ascii_case("auto"))
                .unwrap_or(&cfg.active_reasoning_profile);
            if let Some(r_prof) = cfg.reasoning_profiles.get(target_id) {
                let key = r_prof.resolve_api_key(override_key);
                return probe_model_connection(
                    r_prof.provider,
                    &r_prof.resolved_base_url(),
                    &r_prof.model,
                    &key,
                    r_prof.supports_vision,
                )
                .await;
            }
        }

        if let Some(provider_str) = req.provider.as_deref().filter(|s| !s.trim().is_empty()) {
            let model_str = req.model.as_deref().unwrap_or("");
            let base_str = req.base_url.as_deref().unwrap_or("");
            let key_str = req.api_key.as_deref().unwrap_or("");
            let ad_hoc = ReasoningProfile::ad_hoc(provider_str, base_str, model_str, key_str);
            let resolved_key = ad_hoc.resolve_api_key(override_key);
            return probe_model_connection(
                ad_hoc.provider,
                &ad_hoc.resolved_base_url(),
                &ad_hoc.model,
                &resolved_key,
                ad_hoc.supports_vision,
            )
            .await;
        }

        // Default: probe active reasoning profile
        if let Some(active) = cfg.reasoning_profiles.get(&cfg.active_reasoning_profile) {
            let key = active.resolve_api_key(override_key);
            probe_model_connection(
                active.provider,
                &active.resolved_base_url(),
                &active.model,
                &key,
                active.supports_vision,
            )
            .await
        } else {
            ConnectionProbeReport {
                ok: false,
                provider: "unknown".to_string(),
                resolved_base_url: String::new(),
                requested_model: cfg.active_reasoning_profile,
                responded_model: None,
                supports_vision: false,
                latency_ms: 0,
                message: "Active reasoning profile missing from HarnessConfig.".to_string(),
            }
        }
    }

    pub fn set_active_profiles(
        &self,
        reasoning_id: Option<&str>,
        perception_id: Option<&str>,
    ) -> Result<()> {
        let mut cfg = self.config.write().unwrap();
        if let Some(r_id) = reasoning_id {
            if !cfg.reasoning_profiles.contains_key(r_id) {
                bail!("Unknown reasoning profile '{r_id}'");
            }
            cfg.active_reasoning_profile = r_id.to_string();
        }
        if let Some(p_id) = perception_id {
            if !cfg.perception_profiles.contains_key(p_id) {
                bail!("Unknown perception profile '{p_id}'");
            }
            cfg.active_perception_profile = p_id.to_string();
        }
        Ok(())
    }

    pub fn upsert_reasoning_profile(
        &self,
        id: String,
        profile: ReasoningProfile,
        make_active: bool,
    ) {
        let mut cfg = self.config.write().unwrap();
        cfg.reasoning_profiles.insert(id.clone(), profile);
        if make_active {
            cfg.active_reasoning_profile = id;
        }
    }

    pub fn status_report(&self) -> Result<HarnessStatusReport> {
        let cfg = self.config.read().unwrap();
        let reasoning_profiles = cfg
            .reasoning_profiles
            .iter()
            .map(|(id, p)| ProfileInfo {
                id: id.clone(),
                provider: p.provider.as_str().to_string(),
                base_url: p.resolved_base_url(),
                model: p.model.clone(),
                dialect: Some(format!("{:?}", p.dialect)),
                supports_vision: p.supports_vision,
            })
            .collect();
        let perception_profiles = cfg
            .perception_profiles
            .iter()
            .map(|(id, p)| ProfileInfo {
                id: id.clone(),
                provider: p.provider.as_str().to_string(),
                base_url: p.resolved_base_url(),
                model: p.model.clone(),
                dialect: None,
                supports_vision: true,
            })
            .collect();

        let mem_snap = self.memory.snapshot();
        let (locked_comp_slug, contested_comp_slugs) = self.memory.get_lobby_locks();
        let has_cached_observation = self.last_observation.lock().unwrap().is_some();

        Ok(HarnessStatusReport {
            active_reasoning_profile: cfg.active_reasoning_profile.clone(),
            active_perception_profile: cfg.active_perception_profile.clone(),
            coaching_language: mem_snap.coaching_language,
            allow_fallback: cfg.allow_fallback,
            has_cached_observation,
            locked_comp_slug,
            contested_comp_slugs,
            config_path: self.config_path.as_ref().map(|p| p.display().to_string()),
            database_path: self.store.path().display().to_string(),
            store: self.store.status()?,
            memory: mem_snap,
            clickbotz: self.clickbotz.status(),
            autoplay: self.autoplay.status(),
            reasoning_profiles,
            perception_profiles,
        })
    }

    pub async fn sync_knowledge(&self) -> Result<StoreStatus> {
        let fetch_id = self.store.begin_fetch()?;
        let client = MetaSyncClient::new()?;
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(180),
            client.fetch_full_dataset(),
        )
        .await;

        match result {
            Err(_) => {
                let msg = "Knowledge sync timed out after 180s; active SQLite cache preserved";
                let _ = self.store.record_fetch_failure(fetch_id, msg);
                bail!("{msg}");
            }
            Ok(Err(err)) => {
                let msg = format!("Knowledge sync failed; active SQLite cache preserved: {err:#}");
                let _ = self.store.record_fetch_failure(fetch_id, &msg);
                bail!("{msg}");
            }
            Ok(Ok(dataset)) => {
                if let Err(err) = self.store.replace_active_dataset(&dataset, fetch_id) {
                    let msg = format!("Dataset storage failed; cache preserved: {err:#}");
                    let _ = self.store.record_fetch_failure(fetch_id, &msg);
                    bail!("{msg}");
                }
                self.store.status()
            }
        }
    }

    pub async fn reanalyze_last_board(&self, mut input: AnalyzeInput) -> Result<Option<AnalyzeOutput>> {
        if input.observation.is_none() && input.image_data_url.is_none() {
            let cached = self.last_observation.lock().unwrap().clone();
            let Some(obs) = cached else {
                return Ok(None);
            };
            input.observation = Some(obs);
        }
        let out = self.analyze(input).await?;
        Ok(Some(out))
    }

    pub async fn analyze(&self, input: AnalyzeInput) -> Result<AnalyzeOutput> {
        let started = Instant::now();
        let cfg = self.config_snapshot();

        if let Some(lang) = input.coaching_language {
            self.memory.set_coaching_language(lang);
        }
        let active_lang = self.memory.coaching_language();

        // 1) Resolve reasoning candidate chain
        let mut reasoning_queue: Vec<(String, ReasoningProfile)> = Vec::new();
        if let Some(ad_hoc) = &input.ad_hoc_reasoning {
            let maybe_profile_id = ad_hoc
                .model
                .strip_prefix("profile:")
                .or_else(|| ad_hoc.model.strip_prefix("synapse:"))
                .or_else(|| {
                    if ad_hoc.provider.eq_ignore_ascii_case("synapse")
                        || ad_hoc.provider.eq_ignore_ascii_case("harness")
                    {
                        let trimmed = ad_hoc.model.trim();
                        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
                            Some(cfg.active_reasoning_profile.as_str())
                        } else {
                            Some(trimmed)
                        }
                    } else {
                        None
                    }
                });
            if let Some(pid) = maybe_profile_id {
                let prof = cfg
                    .reasoning_profiles
                    .get(pid.trim())
                    .cloned()
                    .ok_or_else(|| anyhow!("Unknown Harness profile '{}'", pid.trim()))?;
                reasoning_queue.push((pid.trim().to_string(), prof));
            } else {
                let mut prof = ReasoningProfile::ad_hoc(
                    &ad_hoc.provider,
                    &ad_hoc.base_url,
                    &ad_hoc.model,
                    &ad_hoc.api_key,
                );
                if let Some(d) = ad_hoc.dialect {
                    prof.dialect = d;
                }
                reasoning_queue.push((format!("adhoc:{}", prof.model), prof));
            }
        } else {
            let target_id = input
                .reasoning_profile
                .as_deref()
                .filter(|s| !s.trim().is_empty() && !s.eq_ignore_ascii_case("auto"))
                .unwrap_or(&cfg.active_reasoning_profile);
            if let Some(prof) = cfg.reasoning_profiles.get(target_id) {
                reasoning_queue.push((target_id.to_string(), prof.clone()));
            } else {
                bail!("Reasoning profile '{target_id}' not found in HarnessConfig");
            }
        }

        let primary_provider = reasoning_queue.first().map(|(_, p)| p.provider);

        if cfg.allow_fallback {
            for fb_id in &cfg.fallback_reasoning_profiles {
                if !reasoning_queue.iter().any(|(id, _)| id == fb_id) {
                    if let Some(fb_prof) = cfg.reasoning_profiles.get(fb_id) {
                        reasoning_queue.push((fb_id.clone(), fb_prof.clone()));
                    }
                }
            }
        }

        // 2) Stage 1 — Pluggable Roster-Grounded Perception (Image -> Structured BoardObservation)
        let mut perception_used: Option<String> = None;
        let observation = if let Some(obs) = input.observation.clone() {
            snap_observation_to_roster(obs.sanitized(), &self.store)
        } else if let Some(img_url) = &input.image_data_url {
            let perception_prof = self.resolve_perception_profile(&cfg, &input, &reasoning_queue)?;
            let key_override = input
                .override_api_key
                .as_deref()
                .filter(|_| Some(perception_prof.provider) == primary_provider || input.ad_hoc_perception.is_some())
                .or_else(|| input.ad_hoc_perception.as_ref().map(|p| p.api_key.as_str()))
                .or_else(|| {
                    input
                        .ad_hoc_reasoning
                        .as_ref()
                        .filter(|r| ProviderKind::from_loose(&r.provider) == perception_prof.provider)
                        .map(|r| r.api_key.as_str())
                });
            let (obs, vis_model) =
                extract_board_from_image(&perception_prof, &self.store, img_url, key_override)
                    .await?;
            perception_used = Some(vis_model);
            obs
        } else {
            bail!("AnalyzeInput requires either `observation` JSON or `image_data_url` screenshot");
        };

        // Cache latest observation for instant <2ms/one-click reanalysis on Lock/Contested toggles
        *self.last_observation.lock().unwrap() = Some(observation.clone());

        // 3) Stage 2 — Deterministic Challenger Grounded Harness Engine + MatchMemory
        let packet = HarnessEngine::build_grounded_packet(
            &self.store,
            &self.memory,
            observation,
            cfg.top_k_comps,
        )?;

        // 4) Stage 3 & 4 — Reasoning Model Invocation + Post-Generation Multiset RuleGuard
        let mut last_err: Option<anyhow::Error> = None;
        let mut final_decision: Option<CoachDecision> = None;

        for (idx, (prof_id, prof)) in reasoning_queue.iter().enumerate() {
            let scoped_override_key = if idx == 0 || Some(prof.provider) == primary_provider {
                input.override_api_key.as_deref()
            } else {
                None
            };
            match self
                .execute_reasoning_profile(
                    prof_id,
                    prof,
                    &packet,
                    active_lang,
                    input.image_data_url.as_deref(),
                    scoped_override_key,
                )
                .await
            {
                Ok(mut decision) => {
                    if last_err.is_some() {
                        decision.guard_repairs.push(format!(
                            "Recovered via fallback profile '{prof_id}' after primary model failure."
                        ));
                    }
                    final_decision = Some(decision);
                    break;
                }
                Err(err) => {
                    log::warn!("Reasoning profile '{prof_id}' failed: {err:#}");
                    last_err = Some(err);
                }
            }
        }

        let mut decision = match final_decision {
            Some(d) => d,
            None => {
                return Err(last_err.unwrap_or_else(|| anyhow!("No reasoning profile succeeded")))
            }
        };

        decision.active_perception_model = perception_used;
        decision.latency_ms = started.elapsed().as_millis() as u64;
        let hud_advice = decision.to_live_hud_advice(&packet, active_lang);
        let automation_plan = if input.compile_clickbotz_plan {
            Some(self.clickbotz.compile_plan(&decision, &packet))
        } else {
            None
        };
        *self.last_decision_pair.lock().unwrap() = Some((packet.clone(), decision.clone()));

        Ok(AnalyzeOutput {
            packet,
            decision,
            hud_advice,
            automation_plan,
        })
    }

    fn resolve_perception_profile(
        &self,
        cfg: &HarnessConfig,
        input: &AnalyzeInput,
        reasoning_queue: &[(String, ReasoningProfile)],
    ) -> Result<PerceptionProfile> {
        if let Some(ad_hoc_vis) = &input.ad_hoc_perception {
            let kind = ProviderKind::from_loose(&ad_hoc_vis.provider);
            return Ok(PerceptionProfile {
                provider: kind,
                base_url: if ad_hoc_vis.base_url.trim().is_empty() {
                    kind.default_base_url().to_string()
                } else {
                    ad_hoc_vis.base_url.clone()
                },
                model: ad_hoc_vis.model.clone(),
                api_key: if ad_hoc_vis.api_key.trim().is_empty() {
                    None
                } else {
                    Some(ad_hoc_vis.api_key.clone())
                },
                api_key_env: kind.default_api_key_env().map(str::to_string),
                timeout_secs: 30,
            });
        }
        if let Some(pid) = input
            .perception_profile
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            if let Some(p) = cfg.perception_profiles.get(pid) {
                return Ok(p.clone());
            }
            bail!("Unknown perception profile '{pid}'");
        }
        if let Some((_, primary_reasoning)) = reasoning_queue.first() {
            if primary_reasoning.supports_vision {
                return Ok(PerceptionProfile {
                    provider: primary_reasoning.provider,
                    base_url: primary_reasoning.resolved_base_url(),
                    model: primary_reasoning.model.clone(),
                    api_key: primary_reasoning.api_key.clone(),
                    api_key_env: primary_reasoning.api_key_env.clone(),
                    timeout_secs: primary_reasoning.timeout_secs,
                });
            }
        }
        cfg.perception_profiles
            .get(&cfg.active_perception_profile)
            .cloned()
            .ok_or_else(|| {
                anyhow!(
                    "Active reasoning model is text-only, and active_perception_profile '{}' was not found",
                    cfg.active_perception_profile
                )
            })
    }

    async fn execute_reasoning_profile(
        &self,
        profile_id: &str,
        profile: &ReasoningProfile,
        packet: &GroundedPacket,
        lang: CoachingLanguage,
        image_data_url: Option<&str>,
        override_key: Option<&str>,
    ) -> Result<CoachDecision> {
        if matches!(profile.provider, ProviderKind::RuleOnly) {
            let mut det = synthesize_deterministic_decision(packet);
            apply_deterministic_guards(&mut det, packet);
            det.active_reasoning_model = format!("{profile_id} ({})", profile.model);
            return Ok(det);
        }

        let rendered = render_reasoning_prompt(profile, packet, lang);
        let attach_image = if profile.supports_vision
            && matches!(profile.dialect, DialectKind::UniversalGrounded)
        {
            image_data_url.map(str::to_string)
        } else {
            None
        };

        let call = ModelCall {
            provider: profile.provider,
            base_url: profile.resolved_base_url(),
            model: profile.model.clone(),
            api_key: profile.resolve_api_key(override_key),
            system_prompt: rendered.system,
            user_prompt: rendered.user,
            image_data_url: attach_image,
            json_mode: profile.supports_json_mode,
            temperature: profile.temperature,
            max_tokens: profile.max_tokens,
            timeout_secs: profile.timeout_secs,
        };

        let reply = invoke_model(&call).await?;
        let mut decision = parse_and_guard_decision(&reply.text, packet)?;
        decision.active_reasoning_model = format!("{profile_id} ({})", reply.model);
        Ok(decision)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{CompGuide, ObservedUnit, SyncedDataset, UnitSpec};
    use tempfile::tempdir;

    #[tokio::test]
    async fn coordinator_caches_observation_reanalyzes_with_overrides_and_populates_hud_wire_fields()
    {
        let dir = tempdir().unwrap();
        let store = Arc::new(KnowledgeStore::open(dir.path().join("test.db")).unwrap());
        let fid = store.begin_fetch().unwrap();
        let ds = SyncedDataset {
            patch: "19.1b".into(),
            set_number: 19,
            fetched_at: "2026-12-10T00:00:00Z".into(),
            source_updated_at: "2026-12-10T00:00:00Z".into(),
            comps: vec![
                CompGuide {
                    name: "K/DA Ahri".into(),
                    slug: "kda-ahri".into(),
                    patch: "19.1b".into(),
                    set_number: 19,
                    tier: "S".into(),
                    playstyle: "Fast 8".into(),
                    core_units: vec![UnitSpec {
                        api_name: "DA_19_Ahri".into(),
                        name: "Ahri".into(),
                        stars: 2,
                        cost: Some(4),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                CompGuide {
                    name: "True Damage Ekko".into(),
                    slug: "true-damage-ekko".into(),
                    patch: "19.1b".into(),
                    set_number: 19,
                    tier: "A".into(),
                    playstyle: "3-Cost Reroll".into(),
                    core_units: vec![UnitSpec {
                        api_name: "DA_Ekko19".into(),
                        name: "Ekko".into(),
                        stars: 3,
                        cost: Some(3),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        store.replace_active_dataset(&ds, fid).unwrap();

        let mut cfg = HarnessConfig::default();
        cfg.active_reasoning_profile = "deterministic-rule-only".into();
        let coord = HarnessCoordinator::with_store(store, cfg, None);

        // No cached observation before first analyze
        assert!(coord
            .reanalyze_last_board(AnalyzeInput::default())
            .await
            .unwrap()
            .is_none());

        let probe = coord
            .test_connection(ConnectionProbeRequest {
                profile_id: Some("deterministic-rule-only".into()),
                ..Default::default()
            })
            .await;
        assert!(probe.ok);

        let out1 = coord
            .analyze(AnalyzeInput {
                observation: Some(BoardObservation {
                    stage: "4-2".into(),
                    hp: 20,
                    gold: 36,
                    level: 7,
                    board: vec![ObservedUnit {
                        name: "Ahri".into(),
                        stars: 1,
                        cost: Some(4),
                        items: vec![],
                    }],
                    ..Default::default()
                }),
                ..Default::default()
            })
            .await
            .unwrap();

        assert_eq!(out1.hud_advice.target_comp_slug, "kda-ahri");
        assert!(out1.hud_advice.locked_comp_slug.is_none());
        assert_eq!(out1.hud_advice.tempo_mode, "TOP4_EMERGENCY_ALL_IN");
        assert_eq!(out1.hud_advice.tempo_label, "SINH TỒN · XẢ VÀNG");
        assert!(out1.hud_advice.lives_left >= 1);
        assert_eq!(out1.hud_advice.candidates.len(), 2);

        // Toggle user lock to `true-damage-ekko`, switch language to English, and reanalyze cached board!
        coord.set_lobby_locks(
            Some("true-damage-ekko".into()),
            vec!["kda-ahri".into()],
        );
        coord.set_coaching_language(CoachingLanguage::En);

        let out2 = coord
            .reanalyze_last_board(AnalyzeInput::default())
            .await
            .unwrap()
            .expect("cached board reanalyzed");
        assert_eq!(out2.hud_advice.target_comp_slug, "true-damage-ekko");
        assert_eq!(
            out2.hud_advice.locked_comp_slug.as_deref(),
            Some("true-damage-ekko")
        );
        assert_eq!(
            out2.hud_advice.contested_comp_slugs,
            vec!["kda-ahri".to_string()]
        );
        assert_eq!(out2.hud_advice.tempo_label, "SURVIVAL · ALL-IN");
    }
}
