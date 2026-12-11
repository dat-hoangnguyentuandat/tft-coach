use crate::domain::CoachingLanguage;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    Openrouter,
    Gemini,
    Openai,
    Anthropic,
    Deepseek,
    Groq,
    OpenaiCompatible,
    Ollama,
    RuleOnly,
    LocalOcr,
}

impl ProviderKind {
    pub fn from_loose(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "openrouter" | "open_router" | "or" => Self::Openrouter,
            "gemini" | "google" | "google_gemini" => Self::Gemini,
            "openai" | "chatgpt" => Self::Openai,
            "anthropic" | "claude" => Self::Anthropic,
            "deepseek" | "deepseek_custom" | "deep_seek" => Self::Deepseek,
            "groq" => Self::Groq,
            "ollama" => Self::Ollama,
            "rule_only" | "rule" | "deterministic" | "none" => Self::RuleOnly,
            "local_ocr" | "local-ocr" | "ocr" | "win_ocr" | "winrt_ocr" => Self::LocalOcr,
            _ => Self::OpenaiCompatible,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Openrouter => "openrouter",
            Self::Gemini => "gemini",
            Self::Openai => "openai",
            Self::Anthropic => "anthropic",
            Self::Deepseek => "deepseek",
            Self::Groq => "groq",
            Self::OpenaiCompatible => "openai_compatible",
            Self::Ollama => "ollama",
            Self::RuleOnly => "rule_only",
            Self::LocalOcr => "local_ocr",
        }
    }

    pub fn default_base_url(&self) -> &'static str {
        match self {
            Self::Openrouter => "https://openrouter.ai/api/v1",
            Self::Gemini => "https://generativelanguage.googleapis.com/v1beta",
            Self::Openai => "https://api.openai.com/v1",
            Self::Anthropic => "https://api.anthropic.com/v1",
            Self::Deepseek => "https://api.deepseek.com/v1",
            Self::Groq => "https://api.groq.com/openai/v1",
            Self::OpenaiCompatible => "http://127.0.0.1:8080/v1",
            Self::Ollama => "http://127.0.0.1:11434",
            Self::RuleOnly | Self::LocalOcr => "",
        }
    }

    pub fn default_api_key_env(&self) -> Option<&'static str> {
        match self {
            Self::Openrouter => Some("OPENROUTER_API_KEY"),
            Self::Gemini => Some("GEMINI_API_KEY"),
            Self::Openai => Some("OPENAI_API_KEY"),
            Self::Anthropic => Some("ANTHROPIC_API_KEY"),
            Self::Deepseek => Some("DEEPSEEK_API_KEY"),
            Self::Groq => Some("GROQ_API_KEY"),
            Self::OpenaiCompatible | Self::Ollama | Self::RuleOnly | Self::LocalOcr => None,
        }
    }

    pub fn requires_api_key(&self) -> bool {
        matches!(
            self,
            Self::Openrouter
                | Self::Gemini
                | Self::Openai
                | Self::Anthropic
                | Self::Deepseek
                | Self::Groq
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DialectKind {
    UniversalGrounded,
    TftQwen3Vi,
    CustomTemplate,
}

impl Default for DialectKind {
    fn default() -> Self {
        Self::UniversalGrounded
    }
}

impl DialectKind {
    pub fn infer_for_model(model_name: &str) -> Self {
        let lower = model_name.to_ascii_lowercase();
        if lower.contains("tft-qwen3") || lower.contains("tft_qwen3") {
            Self::TftQwen3Vi
        } else {
            Self::UniversalGrounded
        }
    }
}

fn resolve_key_chain(
    provider: ProviderKind,
    explicit: Option<&String>,
    env_override: Option<&String>,
    call_override: Option<&str>,
) -> String {
    if let Some(k) = call_override {
        if !k.trim().is_empty() {
            return k.trim().to_string();
        }
    }
    if let Some(k) = explicit {
        if !k.trim().is_empty() {
            return k.trim().to_string();
        }
    }
    if let Some(env_name) = env_override {
        if !env_name.trim().is_empty() {
            if let Ok(val) = std::env::var(env_name.trim()) {
                if !val.trim().is_empty() {
                    return val.trim().to_string();
                }
            }
        }
    }
    if let Some(default_env) = provider.default_api_key_env() {
        if let Ok(val) = std::env::var(default_env) {
            if !val.trim().is_empty() {
                return val.trim().to_string();
            }
        }
    }
    String::new()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PerceptionProfile {
    pub provider: ProviderKind,
    #[serde(default)]
    pub base_url: String,
    pub model: String,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub api_key_env: Option<String>,
    #[serde(default = "default_timeout")]
    pub timeout_secs: u64,
}

impl PerceptionProfile {
    pub fn resolve_api_key(&self, override_key: Option<&str>) -> String {
        resolve_key_chain(
            self.provider,
            self.api_key.as_ref(),
            self.api_key_env.as_ref(),
            override_key,
        )
    }

    pub fn resolved_base_url(&self) -> String {
        let trimmed = self.base_url.trim();
        if trimmed.is_empty() {
            self.provider.default_base_url().to_string()
        } else {
            trimmed.to_string()
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReasoningProfile {
    pub provider: ProviderKind,
    #[serde(default)]
    pub base_url: String,
    pub model: String,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub api_key_env: Option<String>,
    #[serde(default)]
    pub dialect: DialectKind,
    #[serde(default)]
    pub supports_vision: bool,
    #[serde(default = "default_true")]
    pub supports_json_mode: bool,
    #[serde(default = "default_temp")]
    pub temperature: f32,
    #[serde(default = "default_max_tokens")]
    pub max_tokens: u32,
    #[serde(default = "default_timeout")]
    pub timeout_secs: u64,
    #[serde(default)]
    pub system_template: Option<String>,
    #[serde(default)]
    pub user_template: Option<String>,
}

impl ReasoningProfile {
    pub fn resolve_api_key(&self, override_key: Option<&str>) -> String {
        resolve_key_chain(
            self.provider,
            self.api_key.as_ref(),
            self.api_key_env.as_ref(),
            override_key,
        )
    }

    pub fn resolved_base_url(&self) -> String {
        let trimmed = self.base_url.trim();
        if trimmed.is_empty() {
            self.provider.default_base_url().to_string()
        } else {
            trimmed.to_string()
        }
    }

    /// Build an ad-hoc profile on the fly from any caller supplying `{provider, base_url, model, api_key}`.
    pub fn ad_hoc(provider: &str, base_url: &str, model: &str, api_key: &str) -> Self {
        let kind = ProviderKind::from_loose(provider);
        let dialect = DialectKind::infer_for_model(model);
        let lower_model = model.to_ascii_lowercase();
        let supports_vision = match kind {
            ProviderKind::Gemini | ProviderKind::Anthropic => true,
            ProviderKind::RuleOnly | ProviderKind::LocalOcr | ProviderKind::Deepseek => false,
            ProviderKind::Openrouter
            | ProviderKind::Openai
            | ProviderKind::Groq
            | ProviderKind::Ollama
            | ProviderKind::OpenaiCompatible => {
                lower_model.contains("vl")
                    || lower_model.contains("vision")
                    || lower_model.contains("gpt-4o")
                    || lower_model.contains("gpt-4.1")
                    || lower_model.contains("gpt-5")
                    || lower_model.contains("gemini")
                    || lower_model.contains("claude")
                    || lower_model.contains("gemma3")
                    || lower_model.contains("minicpm-v")
                    || lower_model.contains("pixtral")
                    || lower_model == "openrouter/auto"
            }
        };
        let is_r1 = lower_model.contains("deepseek-r1") || lower_model.contains("reasoner");
        let supports_json_mode = !matches!(dialect, DialectKind::TftQwen3Vi) && !is_r1;

        Self {
            provider: kind,
            base_url: if base_url.trim().is_empty() {
                kind.default_base_url().to_string()
            } else {
                base_url.trim().to_string()
            },
            model: model.trim().to_string(),
            api_key: if api_key.trim().is_empty() {
                None
            } else {
                Some(api_key.trim().to_string())
            },
            api_key_env: kind.default_api_key_env().map(str::to_string),
            dialect,
            supports_vision,
            supports_json_mode,
            temperature: if matches!(dialect, DialectKind::TftQwen3Vi) {
                0.2
            } else {
                0.1
            },
            max_tokens: if matches!(dialect, DialectKind::TftQwen3Vi) {
                320
            } else {
                950
            },
            timeout_secs: 30,
            system_template: None,
            user_template: None,
        }
    }
}

fn default_true() -> bool {
    true
}
fn default_temp() -> f32 {
    0.15
}
fn default_max_tokens() -> u32 {
    850
}
fn default_timeout() -> u64 {
    30
}
fn default_top_k() -> usize {
    3
}
fn default_lock_stage() -> String {
    "3-2".to_string()
}
fn default_bind() -> String {
    "127.0.0.1:8787".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HarnessConfig {
    pub active_reasoning_profile: String,
    pub active_perception_profile: String,
    #[serde(default)]
    pub fallback_reasoning_profiles: Vec<String>,
    #[serde(default)]
    pub default_coaching_language: CoachingLanguage,
    #[serde(default = "default_true")]
    pub allow_fallback: bool,
    #[serde(default = "default_top_k")]
    pub top_k_comps: usize,
    #[serde(default = "default_lock_stage")]
    pub lock_comp_from_stage: String,
    #[serde(default = "default_bind")]
    pub gateway_bind: String,
    #[serde(default)]
    pub database_path: Option<String>,
    #[serde(default)]
    pub clickbotz_config_path: Option<String>,
    #[serde(default)]
    pub perception_profiles: BTreeMap<String, PerceptionProfile>,
    #[serde(default)]
    pub reasoning_profiles: BTreeMap<String, ReasoningProfile>,
}

impl Default for HarnessConfig {
    fn default() -> Self {
        toml::from_str(include_str!("config/models.toml"))
            .expect("Embedded config/models.toml must be valid TOML")
    }
}

impl HarnessConfig {
    pub fn load_from_file(path: impl AsRef<Path>) -> Result<Self> {
        let path_ref = path.as_ref();
        let raw = std::fs::read_to_string(path_ref)
            .with_context(|| format!("Failed to read Harness config at {}", path_ref.display()))?;
        let parsed: Self = toml::from_str(&raw)
            .with_context(|| format!("Invalid TOML in {}", path_ref.display()))?;
        Ok(parsed)
    }

    pub fn save_to_file(&self, path: impl AsRef<Path>) -> Result<()> {
        let path_ref = path.as_ref();
        if let Some(parent) = path_ref.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let rendered = toml::to_string_pretty(self)
            .context("Failed to serialize HarnessConfig to TOML")?;
        let tmp = path_ref.with_extension("toml.tmp");
        std::fs::write(&tmp, rendered)?;
        std::fs::rename(&tmp, path_ref)?;
        Ok(())
    }

    pub fn load_or_default(explicit_path: Option<&Path>) -> Result<(Self, Option<PathBuf>)> {
        if let Some(p) = explicit_path {
            return Ok((Self::load_from_file(p)?, Some(p.to_path_buf())));
        }
        let candidates = Self::candidate_config_paths();
        for candidate in candidates {
            if candidate.is_file() {
                if let Ok(cfg) = Self::load_from_file(&candidate) {
                    return Ok((cfg, Some(candidate)));
                }
            }
        }
        Ok((Self::default(), None))
    }

    fn candidate_config_paths() -> Vec<PathBuf> {
        let mut paths = Vec::new();
        if let Ok(env_path) = std::env::var("TFT_HARNESS_CONFIG") {
            if !env_path.trim().is_empty() {
                paths.push(PathBuf::from(env_path));
            }
        }
        paths.push(PathBuf::from("config/models.toml"));
        paths.push(PathBuf::from("../config/models.toml"));
        paths.push(PathBuf::from("../../config/models.toml"));
        if let Ok(exe) = std::env::current_exe() {
            for ancestor in exe.ancestors().skip(1).take(6) {
                paths.push(ancestor.join("config").join("models.toml"));
            }
        }
        if let Ok(appdata) = std::env::var("APPDATA") {
            paths.push(
                PathBuf::from(appdata)
                    .join("com.tftaicoach.desktop")
                    .join("models.toml"),
            );
        }
        paths
    }

    pub fn resolve_database_path(&self) -> PathBuf {
        self.resolve_database_path_with_config(None)
    }

    pub fn resolve_project_root_with_config(config_file: Option<&Path>) -> Option<PathBuf> {
        config_file.and_then(|cfg| {
            let parent = cfg.parent()?;
            if parent.file_name().and_then(|n| n.to_str()) == Some("config") {
                parent.parent().map(Path::to_path_buf)
            } else {
                Some(parent.to_path_buf())
            }
        })
    }

    pub fn resolve_database_path_with_config(&self, config_file: Option<&Path>) -> PathBuf {
        let project_root = Self::resolve_project_root_with_config(config_file);

        if let Some(custom) = &self.database_path {
            let trimmed = custom.trim();
            if !trimmed.is_empty() {
                let p = PathBuf::from(trimmed);
                if p.is_absolute() {
                    return p;
                }
                if let Some(root) = &project_root {
                    return root.join(p);
                }
                return p;
            }
        }
        if let Some(root) = project_root {
            return root.join("data").join("tft-synapse.db");
        }
        PathBuf::from("data/tft-synapse.db")
    }

    pub fn resolve_clickbotz_config_path_with_config(&self, config_file: Option<&Path>) -> PathBuf {
        let project_root = Self::resolve_project_root_with_config(config_file);
        if let Some(custom) = &self.clickbotz_config_path {
            let trimmed = custom.trim();
            if !trimmed.is_empty() {
                let p = PathBuf::from(trimmed);
                if p.is_absolute() {
                    return p;
                }
                if let Some(root) = &project_root {
                    return root.join(p);
                }
                return p;
            }
        }
        if let Some(root) = project_root {
            return root.join("config").join("clickbotz.toml");
        }
        PathBuf::from("config/clickbotz.toml")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_models_toml_has_cloud_first_defaults_and_all_providers() {
        let cfg = HarnessConfig::default();
        assert!(
            cfg.reasoning_profiles
                .contains_key(&cfg.active_reasoning_profile),
            "Active reasoning profile '{}' must exist in reasoning_profiles",
            cfg.active_reasoning_profile
        );
        assert!(
            cfg.perception_profiles
                .contains_key(&cfg.active_perception_profile),
            "Active perception profile '{}' must exist in perception_profiles",
            cfg.active_perception_profile
        );
        assert_eq!(
            cfg.fallback_reasoning_profiles,
            vec![
                "cloud-openrouter-auto".to_string(),
                "deterministic-rule-only".to_string()
            ]
        );
        assert_eq!(cfg.default_coaching_language, CoachingLanguage::Vi);

        for required in [
            "cloud-gemini-flash",
            "cloud-gemini-flash-lite",
            "cloud-gemini-pro",
            "cloud-openrouter-auto",
            "cloud-openrouter-reasoning",
            "cloud-openai-gpt-4.1",
            "cloud-openai-gpt-4.1-mini",
            "cloud-anthropic-sonnet",
            "cloud-anthropic-haiku",
            "cloud-deepseek-v3",
            "cloud-groq-llama",
            "local-tft-qwen3-0.6b",
            "local-ollama-qwen3",
            "local-lm-studio",
            "custom-finetuned-template",
            "deterministic-rule-only",
        ] {
            assert!(
                cfg.reasoning_profiles.contains_key(required),
                "Missing reasoning profile {required}"
            );
        }
    }

    #[test]
    fn provider_kind_from_loose_resolves_urls_and_env_keys() {
        assert_eq!(ProviderKind::from_loose("openrouter"), ProviderKind::Openrouter);
        assert_eq!(ProviderKind::from_loose("deepseek_custom"), ProviderKind::Deepseek);
        assert_eq!(ProviderKind::from_loose("groq"), ProviderKind::Groq);
        assert_eq!(ProviderKind::from_loose("openai"), ProviderKind::Openai);
        assert_eq!(ProviderKind::from_loose("claude"), ProviderKind::Anthropic);
        assert_eq!(ProviderKind::from_loose("google"), ProviderKind::Gemini);
        assert_eq!(ProviderKind::from_loose("ollama"), ProviderKind::Ollama);
        assert_eq!(ProviderKind::from_loose("rule_only"), ProviderKind::RuleOnly);
        assert_eq!(ProviderKind::from_loose("lmstudio"), ProviderKind::OpenaiCompatible);

        let or_prof = ReasoningProfile::ad_hoc("openrouter", "", "openrouter/auto", "");
        assert_eq!(or_prof.base_url, "https://openrouter.ai/api/v1");
        assert_eq!(or_prof.api_key_env.as_deref(), Some("OPENROUTER_API_KEY"));
        assert!(or_prof.supports_vision);

        let ds_prof = ReasoningProfile::ad_hoc("deepseek_custom", "", "deepseek-chat", "");
        assert_eq!(ds_prof.base_url, "https://api.deepseek.com/v1");
        assert_eq!(ds_prof.api_key_env.as_deref(), Some("DEEPSEEK_API_KEY"));
    }

    #[test]
    fn root_layout_config_and_database_paths_resolve_without_src_prefix() {
        let candidates = HarnessConfig::candidate_config_paths();
        assert!(candidates.contains(&PathBuf::from("config/models.toml")));
        assert!(candidates.contains(&PathBuf::from("../config/models.toml")));
        assert!(!candidates.iter().any(|p| {
            p.components()
                .any(|c| c.as_os_str() == std::ffi::OsStr::new("src"))
        }));

        let cfg = HarnessConfig::default();
        let abs_cfg = Path::new("E:/Project/tft-coach/config/models.toml");
        assert_eq!(
            cfg.resolve_database_path_with_config(Some(abs_cfg)),
            PathBuf::from("E:/Project/tft-coach").join("data/tft-synapse.db")
        );
        let rel_cfg = Path::new("config/models.toml");
        assert_eq!(
            cfg.resolve_database_path_with_config(Some(rel_cfg)),
            PathBuf::from("data/tft-synapse.db")
        );
    }
}
