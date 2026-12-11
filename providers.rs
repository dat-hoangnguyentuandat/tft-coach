use crate::config::ProviderKind;
use crate::domain::{
    CoachingLanguage, CoachDecision, GroundedPacket, HudItemSlam, HudShopAction,
};
use crate::recipes::{canonical_component, normalize_key};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct ModelCall {
    pub provider: ProviderKind,
    pub base_url: String,
    pub model: String,
    pub api_key: String,
    pub system_prompt: String,
    pub user_prompt: String,
    pub image_data_url: Option<String>,
    pub json_mode: bool,
    pub temperature: f32,
    pub max_tokens: u32,
    pub timeout_secs: u64,
}

#[derive(Debug, Clone)]
pub struct RawModelReply {
    pub text: String,
    pub provider: String,
    pub model: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ConnectionProbeRequest {
    #[serde(default)]
    pub profile_id: Option<String>,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectionProbeReport {
    pub ok: bool,
    pub provider: String,
    pub resolved_base_url: String,
    pub requested_model: String,
    pub responded_model: Option<String>,
    pub supports_vision: bool,
    pub latency_ms: u64,
    pub message: String,
}

fn shared_http_client() -> Result<&'static reqwest::Client> {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    if let Some(c) = CLIENT.get() {
        return Ok(c);
    }
    let built = reqwest::Client::builder()
        .user_agent("TFT-Synapse-Harness/0.2")
        .build()?;
    let _ = CLIENT.set(built);
    Ok(CLIENT.get().expect("HTTP client initialized"))
}

pub fn is_loopback_base_url(raw_url: &str) -> bool {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return false;
    }
    let without_scheme = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
        .unwrap_or(trimmed);
    let authority = without_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("");
    let authority = authority
        .rsplit_once('@')
        .map(|(_, host_port)| host_port)
        .unwrap_or(authority);

    if let Some(bracketed) = authority.strip_prefix('[') {
        if let Some((ipv6_host, _)) = bracketed.split_once(']') {
            return ipv6_host.eq_ignore_ascii_case("::1")
                || ipv6_host.eq_ignore_ascii_case("0:0:0:0:0:0:0:1");
        }
        return false;
    }

    let host = authority
        .split_once(':')
        .map(|(h, _)| h)
        .unwrap_or(authority);
    host.eq_ignore_ascii_case("127.0.0.1")
        || host.eq_ignore_ascii_case("localhost")
        || host.eq_ignore_ascii_case("::1")
}

pub async fn invoke_model(call: &ModelCall) -> Result<RawModelReply> {
    if matches!(call.provider, ProviderKind::RuleOnly | ProviderKind::LocalOcr) {
        bail!("Local/RuleOnly provider is handled locally without network transport");
    }

    // Fast-fail (< 0.1ms, zero socket/TLS work) when a remote cloud provider has empty API key,
    // while exempting loopback `127.0.0.1` / `localhost` / `[::1]` servers (LM Studio, vLLM, llama-server).
    if call.provider.requires_api_key()
        && !is_loopback_base_url(&call.base_url)
        && call.api_key.trim().is_empty()
    {
        let env_hint = call.provider.default_api_key_env().unwrap_or("API_KEY");
        bail!(
            "Cloud provider '{}' requires a non-empty API key (configure in UI, models.toml, or {})",
            call.provider.as_str(),
            env_hint
        );
    }

    let client = shared_http_client()?;
    let req_timeout = Duration::from_secs(call.timeout_secs.max(5));

    match call.provider {
        ProviderKind::Openrouter
        | ProviderKind::Openai
        | ProviderKind::Deepseek
        | ProviderKind::Groq
        | ProviderKind::OpenaiCompatible => {
            invoke_openai_family(client, call, req_timeout).await
        }
        ProviderKind::Gemini => invoke_gemini(client, call, req_timeout).await,
        ProviderKind::Ollama => invoke_ollama(client, call, req_timeout).await,
        ProviderKind::Anthropic => invoke_anthropic(client, call, req_timeout).await,
        ProviderKind::RuleOnly | ProviderKind::LocalOcr => unreachable!(),
    }
}

pub async fn probe_model_connection(
    provider: ProviderKind,
    base_url: &str,
    model: &str,
    api_key: &str,
    supports_vision: bool,
) -> ConnectionProbeReport {
    let started = Instant::now();
    let resolved_base_url = if base_url.trim().is_empty() {
        provider.default_base_url().to_string()
    } else {
        base_url.trim().to_string()
    };
    let requested_model = model.trim().to_string();

    if matches!(provider, ProviderKind::RuleOnly | ProviderKind::LocalOcr) {
        return ConnectionProbeReport {
            ok: true,
            provider: provider.as_str().to_string(),
            resolved_base_url,
            requested_model: requested_model.clone(),
            responded_model: Some(requested_model),
            supports_vision: matches!(provider, ProviderKind::LocalOcr),
            latency_ms: 0,
            message: if matches!(provider, ProviderKind::LocalOcr) {
                "Local Windows 11 OCR + Icon/HP-Bar Vision active (offline, zero VLM).".to_string()
            } else {
                "Deterministic RuleOnly Challenger solver active (offline, <1ms).".to_string()
            },
        };
    }

    let probe_call = ModelCall {
        provider,
        base_url: resolved_base_url.clone(),
        model: requested_model.clone(),
        api_key: api_key.trim().to_string(),
        system_prompt: "You are a health check endpoint. Reply ONLY with {\"ok\":true}."
            .to_string(),
        user_prompt: "Return {\"ok\":true}".to_string(),
        image_data_url: None,
        json_mode: !matches!(provider, ProviderKind::Anthropic),
        temperature: 0.0,
        max_tokens: 64,
        timeout_secs: 15,
    };

    match invoke_model(&probe_call).await {
        Ok(reply) => ConnectionProbeReport {
            ok: true,
            provider: provider.as_str().to_string(),
            resolved_base_url,
            requested_model,
            responded_model: Some(reply.model),
            supports_vision,
            latency_ms: started.elapsed().as_millis() as u64,
            message: "Connection verified.".to_string(),
        },
        Err(err) => ConnectionProbeReport {
            ok: false,
            provider: provider.as_str().to_string(),
            resolved_base_url,
            requested_model,
            responded_model: None,
            supports_vision,
            latency_ms: started.elapsed().as_millis() as u64,
            message: format!("{err:#}"),
        },
    }
}

fn split_data_url(data_url: &str) -> (&str, &str) {
    if let Some((header, b64)) = data_url.split_once(',') {
        let mime = header
            .strip_prefix("data:")
            .and_then(|s| s.split(';').next())
            .filter(|s| !s.is_empty())
            .unwrap_or("image/jpeg");
        (mime, b64)
    } else {
        ("image/jpeg", data_url)
    }
}

fn is_openai_reasoning_series(model_name: &str) -> bool {
    let lower = model_name.trim().to_ascii_lowercase();
    let tail = lower.rsplit('/').next().unwrap_or(lower.as_str());
    tail.starts_with("o1")
        || tail.starts_with("o3")
        || tail.starts_with("o4")
        || tail.starts_with("gpt-5")
}

async fn invoke_openai_family(
    client: &reqwest::Client,
    call: &ModelCall,
    req_timeout: Duration,
) -> Result<RawModelReply> {
    let raw_base = if call.base_url.trim().is_empty() {
        call.provider.default_base_url()
    } else {
        call.base_url.trim()
    };
    let base = raw_base.trim_end_matches('/');
    if base.is_empty() {
        bail!("{} base_url cannot be empty", call.provider.as_str());
    }
    let url = if base.ends_with("/chat/completions") {
        base.to_string()
    } else {
        format!("{base}/chat/completions")
    };

    let user_content = if let Some(img_url) = &call.image_data_url {
        json!([
            { "type": "text", "text": call.user_prompt },
            { "type": "image_url", "image_url": { "url": img_url, "detail": "high" } }
        ])
    } else {
        json!(call.user_prompt)
    };

    let is_reasoning_series = is_openai_reasoning_series(&call.model);
    let is_openrouter =
        matches!(call.provider, ProviderKind::Openrouter) || url.contains("openrouter.ai");
    let model_lower = call.model.to_ascii_lowercase();
    let disable_qwen3_thinking = (model_lower.contains("qwen3") || model_lower.contains("qwen-3"))
        && !model_lower.contains("tft-qwen3");

    let build_body = |with_json_format: bool, with_no_think: bool| -> Value {
        let mut obj = json!({
            "model": call.model,
            "messages": [
                { "role": "system", "content": call.system_prompt },
                { "role": "user", "content": user_content }
            ]
        });
        if is_reasoning_series {
            obj["max_completion_tokens"] = json!(call.max_tokens.max(512));
        } else {
            obj["temperature"] = json!(call.temperature);
            obj["max_tokens"] = json!(call.max_tokens.max(128));
        }
        if with_json_format {
            obj["response_format"] = json!({ "type": "json_object" });
        }
        if with_no_think {
            obj["chat_template_kwargs"] = json!({ "enable_thinking": false });
        }
        obj
    };

    let send_once = |with_json: bool, with_no_think: bool| {
        let mut req = client
            .post(&url)
            .timeout(req_timeout)
            .json(&build_body(with_json, with_no_think));
        if !call.api_key.trim().is_empty() {
            req = req.bearer_auth(call.api_key.trim());
        }
        if is_openrouter {
            req = req
                .header("HTTP-Referer", "https://github.com/tft-synapse/tft-ai-coach")
                .header("X-Title", "TFT Synapse AI Coach");
        }
        req.send()
    };

    let mut resp = send_once(call.json_mode, disable_qwen3_thinking).await?;
    // Retry cleanly without optional flags if server/router rejects `json_object` or `chat_template_kwargs` with HTTP 400
    if resp.status().as_u16() == 400 && (call.json_mode || disable_qwen3_thinking) {
        resp = send_once(false, false).await?;
    }
    let status = resp.status();
    if !status.is_success() {
        let err_body = resp.text().await.unwrap_or_default();
        bail!(
            "{} endpoint ({url}) returned HTTP {status}: {err_body}",
            call.provider.as_str()
        );
    }

    let payload: Value = resp
        .json()
        .await
        .with_context(|| format!("Invalid JSON from {} endpoint", call.provider.as_str()))?;

    let content = payload
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let reasoning = payload
        .pointer("/choices/0/message/reasoning_content")
        .and_then(Value::as_str)
        .or_else(|| {
            payload
                .pointer("/choices/0/message/reasoning")
                .and_then(Value::as_str)
        })
        .unwrap_or_default();

    let combined = if !reasoning.trim().is_empty() && !content.contains("<think>") {
        format!("<think>\n{}\n</think>\n{content}", reasoning.trim())
    } else {
        content.to_string()
    };
    if combined.trim().is_empty() {
        bail!(
            "{} model '{}' returned empty message content",
            call.provider.as_str(),
            call.model
        );
    }

    let responded_model = payload
        .get("model")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(&call.model)
        .to_string();

    Ok(RawModelReply {
        text: combined,
        provider: call.provider.as_str().to_string(),
        model: responded_model,
    })
}

async fn invoke_gemini(
    client: &reqwest::Client,
    call: &ModelCall,
    req_timeout: Duration,
) -> Result<RawModelReply> {
    let raw_model = call.model.trim().trim_start_matches("models/");
    let model = if raw_model.is_empty() || raw_model.contains("1.5-flash") {
        "gemini-2.5-flash"
    } else {
        raw_model
    };
    let base = if call.base_url.trim().is_empty() || call.base_url.contains("/openai") {
        ProviderKind::Gemini.default_base_url()
    } else {
        call.base_url.trim().trim_end_matches('/')
    };
    let url = format!(
        "{base}/models/{model}:generateContent?key={}",
        call.api_key.trim()
    );

    let mut user_parts = vec![json!({ "text": call.user_prompt })];
    if let Some(img_url) = &call.image_data_url {
        let (mime, b64) = split_data_url(img_url);
        user_parts.push(json!({
            "inline_data": {
                "mime_type": mime,
                "data": b64
            }
        }));
    }

    let mut gen_cfg = json!({
        "temperature": call.temperature,
        "maxOutputTokens": call.max_tokens.max(256)
    });
    if call.json_mode {
        gen_cfg["responseMimeType"] = json!("application/json");
    }

    let mut body = json!({
        "contents": [{ "role": "user", "parts": user_parts }],
        "generationConfig": gen_cfg
    });
    if !call.system_prompt.trim().is_empty() {
        body["systemInstruction"] = json!({
            "parts": [{ "text": call.system_prompt }]
        });
    }

    let mut active_model = model.to_string();
    let mut resp = client
        .post(&url)
        .timeout(req_timeout)
        .json(&body)
        .send()
        .await?;

    if (resp.status().as_u16() == 404 || resp.status().as_u16() == 503)
        && model != "gemini-3.1-flash-lite"
    {
        let fallback_url = format!(
            "{base}/models/gemini-3.1-flash-lite:generateContent?key={}",
            call.api_key.trim()
        );
        if let Ok(fb_resp) = client
            .post(&fallback_url)
            .timeout(req_timeout)
            .json(&body)
            .send()
            .await
        {
            if fb_resp.status().is_success() {
                active_model = "gemini-3.1-flash-lite".to_string();
                resp = fb_resp;
            }
        }
    }

    let status = resp.status();
    if !status.is_success() {
        let err_body = resp.text().await.unwrap_or_default();
        bail!("Gemini endpoint returned HTTP {status}: {err_body}");
    }

    let payload: Value = resp.json().await.context("Invalid JSON from Gemini API")?;
    let mut thought_parts = Vec::new();
    let mut answer_parts = Vec::new();

    if let Some(parts_arr) = payload
        .pointer("/candidates/0/content/parts")
        .and_then(Value::as_array)
    {
        for p in parts_arr {
            let is_thought = p.get("thought").and_then(Value::as_bool).unwrap_or(false);
            if let Some(t) = p.get("text").and_then(Value::as_str) {
                if is_thought {
                    if !t.trim().is_empty() {
                        thought_parts.push(t.trim().to_string());
                    }
                } else {
                    answer_parts.push(t.to_string());
                }
            }
        }
    }

    let answer_text = answer_parts.join("\n");
    let combined = if !thought_parts.is_empty() && !answer_text.contains("<think>") {
        format!(
            "<think>\n{}\n</think>\n{}",
            thought_parts.join("\n"),
            answer_text
        )
    } else {
        answer_text
    };

    if combined.trim().is_empty() {
        bail!("Gemini returned no text candidates");
    }

    let responded_model = payload
        .get("modelVersion")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or(active_model);

    Ok(RawModelReply {
        text: combined,
        provider: "gemini".to_string(),
        model: responded_model,
    })
}

async fn invoke_ollama(
    client: &reqwest::Client,
    call: &ModelCall,
    req_timeout: Duration,
) -> Result<RawModelReply> {
    let base = if call.base_url.trim().is_empty() {
        ProviderKind::Ollama.default_base_url()
    } else {
        call.base_url.trim().trim_end_matches('/')
    };
    let url = format!("{base}/api/chat");

    let mut user_msg = json!({
        "role": "user",
        "content": call.user_prompt
    });
    if let Some(img_url) = &call.image_data_url {
        let (_, b64) = split_data_url(img_url);
        user_msg["images"] = json!([b64]);
    }

    let mut body = json!({
        "model": call.model,
        "stream": false,
        "options": {
            "temperature": call.temperature,
            "num_predict": call.max_tokens.max(200)
        },
        "messages": [
            { "role": "system", "content": call.system_prompt },
            user_msg
        ]
    });
    if call.json_mode {
        body["format"] = json!("json");
    }

    let resp = client
        .post(&url)
        .timeout(req_timeout)
        .json(&body)
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        let err_body = resp.text().await.unwrap_or_default();
        bail!("Ollama endpoint ({url}) returned HTTP {status}: {err_body}");
    }

    let payload: Value = resp.json().await.context("Invalid JSON from Ollama API")?;
    let text = payload
        .pointer("/message/content")
        .and_then(Value::as_str)
        .context("Ollama response missing /message/content")?
        .to_string();

    Ok(RawModelReply {
        text,
        provider: "ollama".to_string(),
        model: call.model.clone(),
    })
}

async fn invoke_anthropic(
    client: &reqwest::Client,
    call: &ModelCall,
    req_timeout: Duration,
) -> Result<RawModelReply> {
    let base = if call.base_url.trim().is_empty() {
        ProviderKind::Anthropic.default_base_url()
    } else {
        call.base_url.trim().trim_end_matches('/')
    };
    let url = if base.ends_with("/messages") {
        base.to_string()
    } else {
        format!("{base}/messages")
    };

    let mut content_blocks = Vec::new();
    if let Some(img_url) = &call.image_data_url {
        let (mime, b64) = split_data_url(img_url);
        content_blocks.push(json!({
            "type": "image",
            "source": {
                "type": "base64",
                "media_type": mime,
                "data": b64
            }
        }));
    }
    content_blocks.push(json!({
        "type": "text",
        "text": call.user_prompt
    }));

    let system_prompt = if call.json_mode {
        format!(
            "{}\n\nIMPORTANT: Output ONLY a single valid JSON object. Do not wrap in markdown code fences or add commentary outside the JSON object.",
            call.system_prompt.trim()
        )
    } else {
        call.system_prompt.clone()
    };

    let body = json!({
        "model": call.model,
        "max_tokens": call.max_tokens.max(300),
        "temperature": call.temperature,
        "system": system_prompt,
        "messages": [
            { "role": "user", "content": content_blocks }
        ]
    });

    let resp = client
        .post(&url)
        .timeout(req_timeout)
        .header("x-api-key", call.api_key.trim())
        .header("anthropic-version", "2023-06-01")
        .json(&body)
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        let err_body = resp.text().await.unwrap_or_default();
        bail!("Anthropic endpoint returned HTTP {status}: {err_body}");
    }
    let payload: Value = resp.json().await.context("Invalid JSON from Anthropic API")?;

    let mut thinking_parts = Vec::new();
    let mut text_parts = Vec::new();
    if let Some(arr) = payload.get("content").and_then(Value::as_array) {
        for b in arr {
            match b.get("type").and_then(Value::as_str) {
                Some("thinking") => {
                    if let Some(th) = b.get("thinking").and_then(Value::as_str) {
                        if !th.trim().is_empty() {
                            thinking_parts.push(th.trim().to_string());
                        }
                    }
                }
                _ => {
                    if let Some(t) = b.get("text").and_then(Value::as_str) {
                        text_parts.push(t.to_string());
                    }
                }
            }
        }
    }

    let answer_text = text_parts.join("\n");
    let combined = if !thinking_parts.is_empty() && !answer_text.contains("<think>") {
        format!(
            "<think>\n{}\n</think>\n{}",
            thinking_parts.join("\n"),
            answer_text
        )
    } else {
        answer_text
    };
    if combined.trim().is_empty() {
        bail!("Anthropic returned empty content");
    }

    let responded_model = payload
        .get("model")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(&call.model)
        .to_string();

    Ok(RawModelReply {
        text: combined,
        provider: "anthropic".to_string(),
        model: responded_model,
    })
}

/// Zero-LLM deterministic Challenger decision builder (< 1ms) used by `ProviderKind::RuleOnly`
/// or as instant fallback when cloud keys / local servers are unavailable.
pub fn synthesize_deterministic_decision(packet: &GroundedPacket) -> CoachDecision {
    let lang = packet.memory.coaching_language;
    let is_vi = matches!(lang, CoachingLanguage::Vi);
    let best = packet.top_candidates.first();
    let target_comp = best
        .map(|c| c.name.clone())
        .unwrap_or_else(|| {
            if is_vi {
                "Đội Hình Mạnh Nhất Linh Hoạt".to_string()
            } else {
                "Flexible Strongest Board".to_string()
            }
        });
    let comp_confidence = best
        .map(|c| {
            if c.is_locked_line {
                if is_vi {
                    format!("Đã chốt · {}", c.fit_label)
                } else {
                    format!("Locked · {}", c.fit_label)
                }
            } else {
                format!("{} (score {})", c.fit_label, c.score)
            }
        })
        .unwrap_or_else(|| "Uncommitted (Sync TFTAcademy)".to_string());

    let mut shop_actions: Vec<HudShopAction> = packet
        .shop_evaluations
        .iter()
        .map(|s| HudShopAction {
            name: s.name.clone(),
            action: s.verdict.clone(),
            cost: s.cost,
            reason: s.reason.clone(),
        })
        .collect();

    // Never fight down a board slot in PREP when bench is empty and we have gold (NEVER panic-buy during combat!).
    let is_combat = packet
        .observation
        .screen_phase
        .as_deref()
        .is_some_and(|p| p.eq_ignore_ascii_case("combat"));
    let is_transition_empty_board =
        packet.observation.board.is_empty() && packet.observation.level >= 2;
    let is_rolling = packet.deterministic_econ_action == "SLOW_ROLL"
        || packet.deterministic_econ_action == "HARD_ROLL";
    let is_early_stage = crate::memory::parse_stage_ordinal(&packet.observation.stage)
        .is_some_and(|(m, _)| m <= 2);
    let mut needed_for_board: usize = if is_combat
        || is_transition_empty_board
        || is_rolling
        || !packet.observation.bench.is_empty()
    {
        0
    } else {
        (packet.synergy.open_team_slots.max(0) as usize).min(1)
    };
    if needed_for_board > 0 && packet.observation.gold > 0 {
        let already_buying: usize = shop_actions
            .iter()
            .filter(|a| a.action.eq_ignore_ascii_case("BUY"))
            .count();
        needed_for_board = needed_for_board.saturating_sub(already_buying);
        let spent_gold: i32 = shop_actions
            .iter()
            .filter(|a| a.action.eq_ignore_ascii_case("BUY"))
            .map(|a| i32::from(a.cost.unwrap_or(1)))
            .sum();
        let mut rem_gold = (packet.observation.gold - spent_gold).max(0);
        // Pass 1: promote HOLD cards; Pass 2: only promote SKIP cards in Stage 1-2 when board is under-filled
        let verdicts: &[&str] = if is_early_stage {
            &["HOLD", "SKIP"]
        } else {
            &["HOLD"]
        };
        for &target_verdict in verdicts {
            if needed_for_board == 0 || rem_gold <= 0 {
                break;
            }
            let mut idxs: Vec<usize> = shop_actions
                .iter()
                .enumerate()
                .filter(|(_, a)| a.action.eq_ignore_ascii_case(target_verdict))
                .map(|(i, _)| i)
                .collect();
            // Prefer stronger cost units if comfortably above interest floor, else cheapest to preserve econ
            idxs.sort_by_key(|&i| {
                let c = shop_actions[i].cost.unwrap_or(1);
                if rem_gold >= 10 {
                    std::cmp::Reverse(c)
                } else {
                    std::cmp::Reverse(10u8.saturating_sub(c))
                }
            });
            for i in idxs {
                if needed_for_board == 0 {
                    break;
                }
                let cost = i32::from(shop_actions[i].cost.unwrap_or(1));
                if cost <= rem_gold {
                    rem_gold -= cost;
                    needed_for_board -= 1;
                    shop_actions[i].action = "BUY".to_string();
                    shop_actions[i].reason = if is_vi {
                        "Mua để lấp đủ ô trống trên sân.".to_string()
                    } else {
                        "Buy to fill open board slot.".to_string()
                    };
                }
            }
        }
    }

    // Enforce multiset component budget across deterministic slams
    let mut comp_budget: HashMap<String, usize> = HashMap::new();
    for raw in &packet.observation.components {
        if let Some(canon) = canonical_component(raw) {
            *comp_budget.entry(canon.to_string()).or_default() += 1;
        }
    }
    let mut item_slams = Vec::new();
    // 1) Equip unassigned completed / artifact / radiant items already on the item bench onto role-matched board holders
    // using 3rd-party `relevant_champions` (recommended_items + role) and `relevant_items` stats.
    let champ_glossary_map: HashMap<String, &crate::domain::ChampionGlossaryEntry> = packet
        .relevant_champions
        .iter()
        .map(|c| (normalize_key(&c.name), c))
        .collect();
    let item_glossary_map: HashMap<String, &crate::domain::ItemGlossaryEntry> = packet
        .relevant_items
        .iter()
        .map(|it| (normalize_key(&it.name), it))
        .collect();
    let mut assigned_per_unit: HashMap<String, usize> = HashMap::new();
    for done_item in &packet.observation.completed_items {
        if item_slams.len() >= 3 {
            break;
        }
        let ik = normalize_key(done_item);
        let item_text = item_glossary_map
            .get(&ik)
            .map(|m| {
                format!(
                    "{} {} {}",
                    m.name.to_ascii_lowercase(),
                    m.stats_summary.to_ascii_lowercase(),
                    m.description.to_ascii_lowercase()
                )
            })
            .unwrap_or_else(|| done_item.to_ascii_lowercase());
        let is_tank_item = (item_text.contains("armor")
            || item_text.contains("magic resist")
            || item_text.contains("max health")
            || item_text.contains("sunfire")
            || item_text.contains("warmog")
            || item_text.contains("gargoyle")
            || item_text.contains("dragon's claw")
            || item_text.contains("bramble")
            || item_text.contains("protector's vow")
            || item_text.contains("evenshroud"))
            && !item_text.contains("ability power")
            && !item_text.contains("attack damage");
        let is_ap_item = item_text.contains("ability power")
            || item_text.contains("mana")
            || item_text.contains("blue buff")
            || item_text.contains("jeweled")
            || item_text.contains("statikk")
            || item_text.contains("rabadon")
            || item_text.contains("shojin")
            || item_text.contains("nashor")
            || item_text.contains("blighting");
        let is_ad_item = item_text.contains("attack damage")
            || item_text.contains("attack speed")
            || item_text.contains("infinity edge")
            || item_text.contains("last whisper")
            || item_text.contains("giant slayer")
            || item_text.contains("sterak")
            || item_text.contains("titan's")
            || item_text.contains("guinsoo")
            || item_text.contains("sniper's focus");

        let mut best_holder: Option<(i32, String)> = None;
        for u in &packet.observation.board {
            let uk = normalize_key(&u.name);
            let cur_items = u.items.len() + assigned_per_unit.get(&uk).copied().unwrap_or(0);
            if cur_items >= 3 {
                continue;
            }
            let is_anon = u.name.starts_with("Unit_");
            let cat = champ_glossary_map.get(&uk).copied();
            let role_l = cat.map(|c| c.role.to_ascii_lowercase()).unwrap_or_default();
            let mut sc: i32 = if is_anon { -40 } else { 15 };
            sc += i32::from(u.stars) * 14 + i32::from(u.cost.unwrap_or(1)) * 4;
            if cat.is_some_and(|c| c.recommended_items.iter().any(|r| normalize_key(r) == ik)) {
                sc += 90;
            }
            if best.is_some_and(|c| normalize_key(&c.primary_carry) == uk && !is_tank_item) {
                sc += 65;
            }
            if is_tank_item {
                if role_l.contains("tank") {
                    sc += 55;
                } else if role_l.contains("fighter") {
                    sc += 25;
                } else if role_l.contains("carry") || role_l.contains("caster") || role_l.contains("marksman") {
                    sc -= 60;
                }
            } else if is_ap_item {
                if role_l.contains("magic") && !role_l.contains("tank") {
                    sc += 55;
                } else if role_l.contains("tank") {
                    sc -= 55;
                }
            } else if is_ad_item {
                if role_l.contains("attack") && !role_l.contains("tank") {
                    sc += 55;
                } else if role_l.contains("fighter") {
                    sc += 25;
                } else if role_l.contains("tank") {
                    sc -= 55;
                }
            }
            if best_holder.as_ref().map(|(bs, _)| sc > *bs).unwrap_or(true) {
                best_holder = Some((sc, u.name.clone()));
            }
        }
        if let Some((sc, holder_name)) = best_holder {
            // Only equip onto a compatible holder (or if 3+ completed items are piling up)
            if sc >= 0 || packet.observation.completed_items.len() >= 3 {
                *assigned_per_unit.entry(normalize_key(&holder_name)).or_default() += 1;
                item_slams.push(HudItemSlam {
                    item: done_item.clone(),
                    target_unit: holder_name,
                    consumes: Vec::new(),
                    why: if is_vi {
                        "Lắp trang bị hoàn chỉnh đúng tướng vai trò phù hợp theo meta.".to_string()
                    } else {
                        "Equip completed item onto role-matched board holder.".to_string()
                    },
                });
            }
        }
    }
    // 2) Craft 2-component BIS / Tempo slams within multiset component budget
    for c in packet
        .legal_crafts
        .iter()
        .filter(|c| c.verdict == "SLAM_BIS" || c.verdict == "SLAM_TEMPO")
    {
        let need_same = c.component_a == c.component_b;
        let can_afford = if need_same {
            comp_budget.get(&c.component_a).copied().unwrap_or(0) >= 2
        } else {
            comp_budget.get(&c.component_a).copied().unwrap_or(0) >= 1
                && comp_budget.get(&c.component_b).copied().unwrap_or(0) >= 1
        };
        if can_afford {
            *comp_budget.entry(c.component_a.clone()).or_default() -= 1;
            *comp_budget.entry(c.component_b.clone()).or_default() -= 1;
            item_slams.push(HudItemSlam {
                item: c.item_name.clone(),
                target_unit: c.recommended_holder.clone(),
                consumes: vec![c.component_a.clone(), c.component_b.clone()],
                why: c.why.clone(),
            });
            if item_slams.len() >= 3 {
                break;
            }
        }
    }

    let augment_pick = packet
        .augment_evaluations
        .first()
        .map(|a| a.name.clone());

    let mut tips = Vec::new();
    if let Some(c) = best {
        if !c.stage_tip.is_empty() {
            tips.push(c.stage_tip.clone());
        }
        if !c.frontline_units.is_empty() {
            let prefix = if is_vi {
                "Hàng trước chủ lực"
            } else {
                "Frontline core"
            };
            tips.push(format!("{prefix}: {}", c.frontline_units.join(", ")));
        }
    }
    if !packet.synergy.one_off_breakpoints.is_empty() {
        let bp = &packet.synergy.one_off_breakpoints[0];
        if let Some(u) = &bp.suggested_unit {
            let avail = bp.available_now.as_deref().unwrap_or("roll");
            let msg = if is_vi {
                format!(
                    "Mốc +1 {}: thêm {} ({}) lên {}/{}.",
                    bp.trait_name, u, avail, bp.next_breakpoint, bp.next_breakpoint
                )
            } else {
                format!(
                    "+1 {} breakpoint: add {} ({}) for {}/{}.",
                    bp.trait_name, u, avail, bp.next_breakpoint, bp.next_breakpoint
                )
            };
            tips.push(msg);
        }
    }
    if tips.is_empty() {
        tips.push(if is_vi {
            "Đặt tank chính giữa hàng đầu che chắn trực diện cho carry tuyến sau.".to_string()
        } else {
            "Place main tank front-center in front of primary backline carry.".to_string()
        });
    }

    let raw_advice = if is_vi {
        format!(
            "[{}] {} Hướng đội hình: {}. {}",
            packet.survival.mode.localized_badge(lang),
            packet.deterministic_econ_action,
            target_comp,
            packet.deterministic_econ_reason
        )
    } else {
        format!(
            "[{}] {}: {} Angle {}.",
            packet.survival.mode.localized_badge(lang),
            packet.deterministic_econ_action,
            packet.deterministic_econ_reason,
            target_comp
        )
    };

    CoachDecision {
        target_comp,
        comp_confidence,
        econ_action: packet.deterministic_econ_action.clone(),
        econ_details: packet.deterministic_econ_reason.clone(),
        shop_actions,
        sell_bench: packet.synergy.recommended_sell_bench.clone(),
        board_in: packet.synergy.recommended_board_in.clone(),
        board_out: packet.synergy.recommended_board_out.clone(),
        carry: best
            .map(|c| c.primary_carry.clone())
            .filter(|s| !s.is_empty()),
        frontline: best.map(|c| c.frontline_units.clone()).unwrap_or_default(),
        item_slams,
        augment_pick,
        positioning_tips: tips,
        reasoning_trace: None,
        raw_advice,
        guard_repairs: Vec::new(),
        active_reasoning_model: "synapse-deterministic-v2".to_string(),
        active_perception_model: None,
        latency_ms: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cloud_provider_with_empty_api_key_fast_fails_under_one_millisecond() {
        let call = ModelCall {
            provider: ProviderKind::Gemini,
            base_url: String::new(),
            model: "gemini-2.5-flash".into(),
            api_key: "   ".into(),
            system_prompt: "sys".into(),
            user_prompt: "usr".into(),
            image_data_url: None,
            json_mode: true,
            temperature: 0.0,
            max_tokens: 64,
            timeout_secs: 20,
        };
        let t0 = Instant::now();
        let res = invoke_model(&call).await;
        let elapsed = t0.elapsed();
        assert!(res.is_err());
        assert!(
            elapsed.as_millis() < 50,
            "Expected immediate fast-fail without network I/O (< 50ms), took {}us",
            elapsed.as_micros()
        );
    }

    #[tokio::test]
    async fn loopback_base_url_exempts_openai_and_deepseek_from_mandatory_api_key() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        assert!(is_loopback_base_url("http://127.0.0.1:1234/v1"));
        assert!(is_loopback_base_url("http://localhost:8000/v1"));
        assert!(is_loopback_base_url("http://[::1]:8080/v1"));
        assert!(!is_loopback_base_url(""));
        assert!(!is_loopback_base_url("https://api.openai.com/v1"));
        assert!(!is_loopback_base_url("https://localhost.example.com/v1"));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        tokio::spawn(async move {
            for _ in 0..2 {
                if let Ok((mut socket, _)) = listener.accept().await {
                    let mut buf = vec![0_u8; 4096];
                    let _ = socket.read(&mut buf).await;
                    let body = r#"{"id":"local-1","model":"local-qwen3","choices":[{"message":{"content":"{\"ok\":true}"}}]}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                    let _ = socket.flush().await;
                }
            }
        });

        for provider in [ProviderKind::Openai, ProviderKind::Deepseek] {
            let call = ModelCall {
                provider,
                base_url: format!("http://127.0.0.1:{}/v1", addr.port()),
                model: "local-qwen3".into(),
                api_key: String::new(),
                system_prompt: "sys".into(),
                user_prompt: "usr".into(),
                image_data_url: None,
                json_mode: true,
                temperature: 0.0,
                max_tokens: 64,
                timeout_secs: 5,
            };
            let reply = invoke_model(&call).await.expect("loopback keyless call must succeed");
            assert_eq!(reply.model, "local-qwen3");
            assert!(reply.text.contains("true"));
        }
    }
}
