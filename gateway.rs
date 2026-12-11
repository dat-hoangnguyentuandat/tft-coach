use crate::automation::{ExecuteOptions, MacroScript, WindowRect};
use crate::autoplay::AutoPlayConfig;
use crate::capture::{capture_window_jpeg, CaptureRequest};
use crate::domain::{BoardObservation, CoachingLanguage};
use crate::guard::extract_first_json_object;
use crate::pipeline::{AnalyzeInput, HarnessCoordinator};
use crate::providers::ConnectionProbeRequest;
use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

const MAX_HTTP_BODY_BYTES: usize = 16 * 1024 * 1024;

fn deserialize_double_option<'de, T, D>(
    deserializer: D,
) -> std::result::Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

pub async fn run_gateway_server(
    coordinator: Arc<HarnessCoordinator>,
    bind_addr: &str,
) -> Result<()> {
    let listener = TcpListener::bind(bind_addr)
        .await
        .with_context(|| format!("Failed to bind TFT Synapse Gateway on {bind_addr}"))?;
    println!("TFT Synapse Harness Gateway listening on http://{bind_addr}");
    println!("  OpenAI Drop-in Endpoint : POST http://{bind_addr}/v1/chat/completions");
    println!("  OpenAI Models List      : GET  http://{bind_addr}/v1/models");
    println!("  Active Set Encyclopedia : GET  http://{bind_addr}/v1/harness/assets");
    println!("  Native Harness Analyze  : POST http://{bind_addr}/v1/harness/analyze");
    println!("  Instant Board Reanalyze : POST http://{bind_addr}/v1/harness/reanalyze");
    println!("  Lobby & Lang Overrides  : POST http://{bind_addr}/v1/harness/overrides");
    println!("  Probe Model Connection  : POST http://{bind_addr}/v1/harness/test-connection");
    println!("  Hot-Swap Active Profile : POST http://{bind_addr}/v1/harness/profile");
    println!("  Live Meta & Recipe Sync : POST http://{bind_addr}/v1/harness/sync");
    println!("  ClickBotz Status        : GET  http://{bind_addr}/v1/harness/clickbotz/status");
    println!("  ClickBotz Macro INI     : GET/POST http://{bind_addr}/v1/harness/clickbotz/macro");
    println!("  ClickBotz Compile Plan  : POST http://{bind_addr}/v1/harness/clickbotz/plan");
    println!("  ClickBotz Execute Plan  : POST http://{bind_addr}/v1/harness/clickbotz/execute");
    println!("  ClickBotz Calibrate     : POST http://{bind_addr}/v1/harness/clickbotz/calibrate/import");
    println!("  ClickBotz Probe / Stop  : GET  http://{bind_addr}/v1/harness/clickbotz/probe | POST /stop");
    println!("  Screen Capture Frame    : POST http://{bind_addr}/v1/harness/capture");
    println!("  Auto-Player Control     : GET  http://{bind_addr}/v1/harness/autoplay/status | POST /start | /stop");

    loop {
        let (stream, _) = listener.accept().await?;
        let coord = Arc::clone(&coordinator);
        tokio::spawn(async move {
            if let Err(err) = handle_connection(stream, coord).await {
                log::warn!("Gateway HTTP connection error: {err:#}");
            }
        });
    }
}

async fn handle_connection(mut stream: TcpStream, coord: Arc<HarnessCoordinator>) -> Result<()> {
    let (reader_half, mut writer_half) = stream.split();
    let mut reader = BufReader::new(reader_half);

    let mut request_line = String::new();
    if reader.read_line(&mut request_line).await? == 0 {
        return Ok(());
    }
    let parts: Vec<&str> = request_line.trim().split_whitespace().collect();
    if parts.len() < 2 {
        return write_json_response(
            &mut writer_half,
            400,
            &json!({"error": "Malformed HTTP request"}),
        )
        .await;
    }
    let method = parts[0].to_ascii_uppercase();
    let raw_path = parts[1];
    let path = raw_path.split('?').next().unwrap_or(raw_path);

    let mut headers: HashMap<String, String> = HashMap::new();
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).await?;
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    if method == "OPTIONS" {
        return write_cors_preflight(&mut writer_half).await;
    }

    let content_length = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0);
    if content_length > MAX_HTTP_BODY_BYTES {
        return write_json_response(
            &mut writer_half,
            413,
            &json!({"error": "Payload exceeds 16 MB limit"}),
        )
        .await;
    }

    let mut body = vec![0_u8; content_length];
    if content_length > 0 {
        reader.read_exact(&mut body).await?;
    }

    let bearer_key = headers
        .get("authorization")
        .and_then(|h| h.strip_prefix("Bearer ").or_else(|| h.strip_prefix("bearer ")))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let (status_code, payload) = route_request(&method, path, &body, bearer_key, &coord).await;
    write_json_response(&mut writer_half, status_code, &payload).await
}

async fn route_request(
    method: &str,
    path: &str,
    body: &[u8],
    bearer_key: Option<String>,
    coord: &Arc<HarnessCoordinator>,
) -> (u16, Value) {
    match (method, path) {
        ("GET", "/health") | ("GET", "/v1/harness/status") => match coord.status_report() {
            Ok(rep) => (200, serde_json::to_value(rep).unwrap_or_default()),
            Err(err) => (500, json!({ "error": err.to_string() })),
        },
        ("GET", "/v1/harness/assets") => match coord.asset_catalog() {
            Ok(cat) => (200, serde_json::to_value(cat).unwrap_or_default()),
            Err(err) => (500, json!({ "error": format!("{err:#}") })),
        },
        ("GET", "/v1/models") => match coord.status_report() {
            Ok(rep) => {
                let mut data: Vec<Value> = rep
                    .reasoning_profiles
                    .iter()
                    .map(|p| {
                        json!({
                            "id": p.id,
                            "object": "model",
                            "created": 1760000000,
                            "owned_by": format!("tft-synapse:{}", p.provider),
                            "underlying_model": p.model,
                        })
                    })
                    .collect();
                data.insert(
                    0,
                    json!({
                        "id": "auto",
                        "object": "model",
                        "created": 1760000000,
                        "owned_by": "tft-synapse",
                        "underlying_model": rep.active_reasoning_profile,
                    }),
                );
                (200, json!({ "object": "list", "data": data }))
            }
            Err(err) => (500, json!({ "error": err.to_string() })),
        },
        ("POST", "/v1/harness/test-connection") => {
            let parsed = if body.is_empty() {
                Ok(ConnectionProbeRequest::default())
            } else {
                serde_json::from_slice::<ConnectionProbeRequest>(body)
            };
            match parsed {
                Err(err) => (
                    400,
                    json!({ "error": format!("Invalid ConnectionProbeRequest JSON: {err}") }),
                ),
                Ok(mut req) => {
                    if req.api_key.as_deref().unwrap_or("").trim().is_empty() {
                        req.api_key = bearer_key;
                    }
                    let report = coord.test_connection(req).await;
                    (200, serde_json::to_value(report).unwrap_or_default())
                }
            }
        }
        ("POST", "/v1/harness/overrides") => {
            #[derive(Deserialize, Default)]
            struct OverridesPayload {
                #[serde(default, deserialize_with = "deserialize_double_option")]
                locked_comp_slug: Option<Option<String>>,
                #[serde(default, alias = "contested_comp_slugs")]
                contested_comps: Option<Vec<String>>,
                #[serde(default)]
                coaching_language: Option<String>,
            }
            match serde_json::from_slice::<OverridesPayload>(body) {
                Err(err) => (
                    400,
                    json!({ "error": format!("Invalid overrides JSON: {err}") }),
                ),
                Ok(req) => {
                    let (cur_lock, cur_contested) = coord.get_lobby_locks();
                    let next_lock = match req.locked_comp_slug {
                        Some(explicit_opt) => explicit_opt,
                        None => cur_lock,
                    };
                    let next_contested = req.contested_comps.unwrap_or(cur_contested);
                    coord.set_lobby_locks(next_lock, next_contested);
                    if let Some(lang_raw) = &req.coaching_language {
                        if !lang_raw.trim().is_empty() {
                            coord.set_coaching_language(CoachingLanguage::from_loose(lang_raw));
                        }
                    }
                    match coord.status_report() {
                        Ok(rep) => (200, serde_json::to_value(rep).unwrap_or_default()),
                        Err(err) => (500, json!({ "error": err.to_string() })),
                    }
                }
            }
        }
        ("POST", "/v1/harness/reanalyze") => {
            let parsed = if body.is_empty() {
                Ok(AnalyzeInput::default())
            } else {
                serde_json::from_slice::<AnalyzeInput>(body)
            };
            match parsed {
                Err(err) => (
                    400,
                    json!({ "error": format!("Invalid AnalyzeInput JSON: {err}") }),
                ),
                Ok(mut input) => {
                    if input.override_api_key.is_none() {
                        input.override_api_key = bearer_key;
                    }
                    match coord.reanalyze_last_board(input).await {
                        Ok(Some(out)) => (200, serde_json::to_value(out).unwrap_or_default()),
                        Ok(None) => (
                            404,
                            json!({ "error": "No cached board observation available yet; run analyze first." }),
                        ),
                        Err(err) => (500, json!({ "error": format!("{err:#}") })),
                    }
                }
            }
        }
        ("POST", "/v1/harness/analyze") => {
            let parsed: Result<AnalyzeInput, _> = serde_json::from_slice(body);
            match parsed {
                Err(err) => (
                    400,
                    json!({ "error": format!("Invalid AnalyzeInput JSON: {err}") }),
                ),
                Ok(mut input) => {
                    if input.override_api_key.is_none() {
                        input.override_api_key = bearer_key;
                    }
                    match coord.analyze(input).await {
                        Ok(out) => (200, serde_json::to_value(out).unwrap_or_default()),
                        Err(err) => (500, json!({ "error": format!("{err:#}") })),
                    }
                }
            }
        }
        ("POST", "/v1/harness/profile") => {
            #[derive(Deserialize)]
            struct SwitchReq {
                reasoning_profile: Option<String>,
                perception_profile: Option<String>,
            }
            match serde_json::from_slice::<SwitchReq>(body) {
                Err(err) => (400, json!({ "error": err.to_string() })),
                Ok(req) => match coord.set_active_profiles(
                    req.reasoning_profile.as_deref(),
                    req.perception_profile.as_deref(),
                ) {
                    Ok(()) => match coord.status_report() {
                        Ok(rep) => (200, serde_json::to_value(rep).unwrap_or_default()),
                        Err(err) => (500, json!({ "error": err.to_string() })),
                    },
                    Err(err) => (400, json!({ "error": err.to_string() })),
                },
            }
        }
        ("POST", "/v1/harness/sync") => match coord.sync_knowledge().await {
            Ok(st) => (200, serde_json::to_value(st).unwrap_or_default()),
            Err(err) => (502, json!({ "error": format!("{err:#}") })),
        },
        ("POST", "/v1/harness/memory/reset") => {
            coord.reset_memory();
            (200, json!({ "ok": true, "message": "MatchMemory reset" }))
        }
        ("GET", "/v1/harness/clickbotz/status") => {
            let st = coord.clickbotz().status();
            (200, serde_json::to_value(st).unwrap_or_default())
        }
        ("GET", "/v1/harness/clickbotz/macro") => match coord.clickbotz().load_macro_ini(None) {
            Ok(script) => (200, serde_json::to_value(script).unwrap_or_default()),
            Err(err) => (404, json!({ "error": format!("{err:#}") })),
        },
        ("POST", "/v1/harness/clickbotz/macro") => {
            match serde_json::from_slice::<MacroScript>(body) {
                Err(err) => (400, json!({ "error": format!("Invalid MacroScript JSON: {err}") })),
                Ok(script) => match coord.clickbotz().save_macro_ini(&script, None) {
                    Ok(saved) => (
                        200,
                        json!({
                            "ok": true,
                            "path": saved.display().to_string(),
                            "step_count": script.steps.len()
                        }),
                    ),
                    Err(err) => (400, json!({ "error": format!("{err:#}") })),
                },
            }
        }
        ("POST", "/v1/harness/clickbotz/plan") => {
            #[derive(Deserialize, Default)]
            struct PlanReq {
                #[serde(default)]
                write_ini: bool,
            }
            let req = if body.is_empty() {
                Ok(PlanReq::default())
            } else {
                serde_json::from_slice::<PlanReq>(body)
            };
            match req {
                Err(err) => (400, json!({ "error": format!("Invalid plan JSON: {err}") })),
                Ok(plan_req) => match coord.compile_last_clickbotz_plan() {
                    None => (
                        404,
                        json!({ "error": "No cached CoachDecision available yet; run /v1/harness/analyze first." }),
                    ),
                    Some(plan) => {
                        let written_ini = if plan_req.write_ini && plan.ready_to_execute {
                            coord
                                .clickbotz()
                                .save_macro_ini(&plan.script, None)
                                .ok()
                                .map(|p| p.display().to_string())
                        } else {
                            None
                        };
                        (
                            200,
                            json!({
                                "plan": plan,
                                "written_ini": written_ini
                            }),
                        )
                    }
                },
            }
        }
        ("POST", "/v1/harness/clickbotz/execute") => {
            #[derive(Deserialize, Default)]
            struct ExecReq {
                #[serde(default)]
                script: Option<MacroScript>,
                #[serde(flatten)]
                options: ExecuteOptions,
            }
            let parsed = if body.is_empty() {
                Ok(ExecReq::default())
            } else {
                serde_json::from_slice::<ExecReq>(body)
            };
            match parsed {
                Err(err) => (400, json!({ "error": format!("Invalid execute JSON: {err}") })),
                Ok(req) => {
                    if let Some(script) = req.script {
                        match coord.clickbotz().execute_script(&script, req.options).await {
                            Ok(report) => (200, serde_json::to_value(report).unwrap_or_default()),
                            Err(err) => (500, json!({ "error": format!("{err:#}") })),
                        }
                    } else {
                        match coord.execute_last_clickbotz_plan(req.options).await {
                            Ok(Some((plan, report))) => (
                                200,
                                json!({
                                    "plan": plan,
                                    "execution": report
                                }),
                            ),
                            Ok(None) => (
                                404,
                                json!({ "error": "No cached CoachDecision available yet; run analyze or pass `script`." }),
                            ),
                            Err(err) => (500, json!({ "error": format!("{err:#}") })),
                        }
                    }
                }
            }
        }
        ("POST", "/v1/harness/clickbotz/calibrate/import") => {
            #[derive(Deserialize)]
            struct CalImportReq {
                anchors: Vec<String>,
                #[serde(default)]
                expected_client_rect: Option<WindowRect>,
                #[serde(default)]
                provenance: Option<String>,
                #[serde(default = "default_persist_true")]
                persist: bool,
            }
            fn default_persist_true() -> bool {
                true
            }
            match serde_json::from_slice::<CalImportReq>(body) {
                Err(err) => (400, json!({ "error": format!("Invalid calibrate import JSON: {err}") })),
                Ok(req) => match coord.clickbotz().import_calibration_from_macro_ini(
                    &req.anchors,
                    None,
                    req.expected_client_rect,
                    req.provenance.as_deref(),
                    req.persist,
                ) {
                    Ok(imported) => (
                        200,
                        json!({
                            "ok": true,
                            "imported": imported,
                            "status": coord.clickbotz().status()
                        }),
                    ),
                    Err(err) => (400, json!({ "error": format!("{err:#}") })),
                },
            }
        }
        ("GET", "/v1/harness/clickbotz/probe") => match coord.clickbotz().probe_cursor_now() {
            Ok(pt) => (200, serde_json::to_value(pt).unwrap_or_default()),
            Err(err) => (500, json!({ "error": format!("{err:#}") })),
        },
        ("POST", "/v1/harness/clickbotz/stop") => {
            let stopped = coord.clickbotz().stop_active();
            (200, json!({ "ok": true, "stopped_active_runner": stopped }))
        }
        ("POST", "/v1/harness/capture") => {
            #[derive(Deserialize, Default)]
            struct GwCapReq {
                #[serde(default)]
                target_window_title: Option<String>,
                #[serde(default)]
                target_window_exe: Option<String>,
                #[serde(default)]
                fallback_primary_screen: bool,
                #[serde(default)]
                max_width: Option<u32>,
                #[serde(default)]
                jpeg_quality: Option<u8>,
                #[serde(default)]
                include_image: bool,
            }
            let parsed = if body.is_empty() {
                Ok(GwCapReq::default())
            } else {
                serde_json::from_slice::<GwCapReq>(body)
            };
            match parsed {
                Err(err) => (400, json!({ "error": format!("Invalid capture JSON: {err}") })),
                Ok(req) => {
                    let cb_cfg = coord.clickbotz().config_snapshot();
                    let cap_req = CaptureRequest {
                        target_window_title: req
                            .target_window_title
                            .unwrap_or(cb_cfg.target_window_title),
                        target_window_exe: req
                            .target_window_exe
                            .unwrap_or(cb_cfg.target_window_exe),
                        fallback_primary_screen: req.fallback_primary_screen,
                        max_width: req.max_width.unwrap_or(1280),
                        jpeg_quality: req.jpeg_quality.unwrap_or(82),
                        skip_jpeg: false,
                    };
                    let include_image = req.include_image;
                    match tokio::task::spawn_blocking(move || capture_window_jpeg(&cap_req)).await {
                        Ok(Ok(mut frame)) => {
                            if !include_image {
                                frame.image_data_url.clear();
                            }
                            (200, serde_json::to_value(frame).unwrap_or_default())
                        }
                        Ok(Err(err)) => (500, json!({ "error": format!("{err:#}") })),
                        Err(err) => (500, json!({ "error": format!("Capture task error: {err}") })),
                    }
                }
            }
        }
        ("GET", "/v1/harness/autoplay/status") => {
            let st = coord.autoplay().status();
            (200, serde_json::to_value(st).unwrap_or_default())
        }
        ("POST", "/v1/harness/autoplay/start") => {
            let parsed = if body.is_empty() {
                Ok(AutoPlayConfig::default())
            } else {
                serde_json::from_slice::<AutoPlayConfig>(body)
            };
            match parsed {
                Err(err) => (400, json!({ "error": format!("Invalid AutoPlayConfig JSON: {err}") })),
                Ok(mut ap_cfg) => {
                    if ap_cfg.override_api_key.is_none() {
                        ap_cfg.override_api_key = bearer_key;
                    }
                    match coord.autoplay().start_background(Arc::clone(coord), ap_cfg) {
                        Ok(st) => (200, serde_json::to_value(st).unwrap_or_default()),
                        Err(err) => (409, json!({ "error": format!("{err:#}") })),
                    }
                }
            }
        }
        ("POST", "/v1/harness/autoplay/stop") => {
            let ap_stopped = coord.autoplay().stop();
            let cb_stopped = coord.clickbotz().stop_active();
            (
                200,
                json!({
                    "ok": true,
                    "stopped_autoplay": ap_stopped,
                    "stopped_clickbotz": cb_stopped,
                    "status": coord.autoplay().status()
                }),
            )
        }
        ("POST", "/v1/chat/completions") | ("POST", "/chat/completions") => {
            handle_openai_chat_completions(body, bearer_key, coord).await
        }
        _ => (
            404,
            json!({ "error": format!("Unknown endpoint: {method} {path}") }),
        ),
    }
}

async fn handle_openai_chat_completions(
    body: &[u8],
    bearer_key: Option<String>,
    coord: &Arc<HarnessCoordinator>,
) -> (u16, Value) {
    let Ok(req_json) = serde_json::from_slice::<Value>(body) else {
        return (400, json!({ "error": { "message": "Invalid JSON body" } }));
    };

    let requested_model = req_json
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("auto")
        .trim();

    let mut image_data_url: Option<String> = None;
    let mut user_texts: Vec<String> = Vec::new();

    if let Some(messages) = req_json.get("messages").and_then(Value::as_array) {
        for msg in messages {
            let role = msg.get("role").and_then(Value::as_str).unwrap_or("");
            if role != "user" {
                continue;
            }
            match msg.get("content") {
                Some(Value::String(s)) => user_texts.push(s.clone()),
                Some(Value::Array(parts)) => {
                    for part in parts {
                        if let Some(t) = part.get("text").and_then(Value::as_str) {
                            user_texts.push(t.to_string());
                        }
                        if let Some(url) = part
                            .pointer("/image_url/url")
                            .and_then(Value::as_str)
                            .filter(|u| !u.is_empty())
                        {
                            image_data_url = Some(url.to_string());
                        }
                    }
                }
                _ => {}
            }
        }
    }

    let combined_text = user_texts.join("\n");
    let parsed_obs = extract_first_json_object(&combined_text)
        .ok()
        .and_then(|(_, js)| serde_json::from_str::<BoardObservation>(&js).ok())
        .filter(|obs| !obs.stage.is_empty() && obs.stage != "unknown");

    let cfg = coord.config_snapshot();
    let reasoning_profile = if requested_model.is_empty()
        || requested_model.eq_ignore_ascii_case("auto")
        || requested_model.eq_ignore_ascii_case("default")
        || !cfg.reasoning_profiles.contains_key(requested_model)
    {
        None
    } else {
        Some(requested_model.to_string())
    };

    let input = AnalyzeInput {
        observation: parsed_obs,
        image_data_url,
        reasoning_profile,
        override_api_key: bearer_key,
        ..Default::default()
    };

    match coord.analyze(input).await {
        Ok(output) => {
            let hud_json = serde_json::to_string(&output.hud_advice).unwrap_or_default();
            let resp = json!({
                "id": format!("chatcmpl-synapse-{}", chrono::Utc::now().timestamp_millis()),
                "object": "chat.completion",
                "created": chrono::Utc::now().timestamp(),
                "model": output.decision.active_reasoning_model,
                "choices": [
                    {
                        "index": 0,
                        "message": {
                            "role": "assistant",
                            "content": hud_json,
                        },
                        "finish_reason": "stop"
                    }
                ],
                "usage": {
                    "prompt_tokens": 0,
                    "completion_tokens": 0,
                    "total_tokens": 0
                }
            });
            (200, resp)
        }
        Err(err) => (
            500,
            json!({
                "error": {
                    "message": format!("{err:#}"),
                    "type": "harness_execution_error"
                }
            }),
        ),
    }
}

async fn write_cors_preflight(writer: &mut tokio::net::tcp::WriteHalf<'_>) -> Result<()> {
    let resp = "HTTP/1.1 204 No Content\r\n\
                Access-Control-Allow-Origin: *\r\n\
                Access-Control-Allow-Methods: GET, POST, OPTIONS\r\n\
                Access-Control-Allow-Headers: Content-Type, Authorization\r\n\
                Content-Length: 0\r\n\
                Connection: close\r\n\r\n";
    writer.write_all(resp.as_bytes()).await?;
    writer.flush().await?;
    Ok(())
}

async fn write_json_response(
    writer: &mut tokio::net::tcp::WriteHalf<'_>,
    status: u16,
    body_val: &Value,
) -> Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        413 => "Payload Too Large",
        502 => "Bad Gateway",
        _ => "Internal Server Error",
    };
    let payload = serde_json::to_vec(body_val)?;
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Content-Type: application/json; charset=utf-8\r\n\
         Access-Control-Allow-Origin: *\r\n\
         Access-Control-Allow-Methods: GET, POST, OPTIONS\r\n\
         Access-Control-Allow-Headers: Content-Type, Authorization\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n",
        payload.len()
    );
    writer.write_all(header.as_bytes()).await?;
    writer.write_all(&payload).await?;
    writer.flush().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::HarnessConfig;
    use crate::domain::{CompGuide, ObservedUnit, SyncedDataset, UnitSpec};
    use crate::store::KnowledgeStore;
    use tempfile::tempdir;

    #[tokio::test]
    async fn overrides_endpoint_never_promotes_autolock_and_handles_explicit_null_unlock() {
        let dir = tempdir().unwrap();
        let store = Arc::new(KnowledgeStore::open(dir.path().join("gw_test.db")).unwrap());
        let fid = store.begin_fetch().unwrap();
        let ds = SyncedDataset {
            patch: "19.1b".into(),
            set_number: 19,
            fetched_at: "2026-12-10T00:00:00Z".into(),
            source_updated_at: "2026-12-10T00:00:00Z".into(),
            comps: vec![
                CompGuide {
                    name: "True Damage Ekko".into(),
                    slug: "true-damage-ekko".into(),
                    patch: "19.1b".into(),
                    set_number: 19,
                    tier: "S".into(),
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
            ],
            ..Default::default()
        };
        store.replace_active_dataset(&ds, fid).unwrap();

        let mut cfg = HarnessConfig::default();
        cfg.active_reasoning_profile = "deterministic-rule-only".into();
        let coord = Arc::new(HarnessCoordinator::with_store(store, cfg, None));

        // 1) Initial analyze at Stage 4-2 auto-locks `true-damage-ekko` in MatchMemory,
        //    but `user_locked_comp_slug` and `get_lobby_locks().0` MUST remain None!
        let out1 = coord
            .analyze(AnalyzeInput {
                observation: Some(BoardObservation {
                    stage: "4-2".into(),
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
                }),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(out1.hud_advice.target_comp_slug, "true-damage-ekko");
        assert_eq!(
            coord.memory().snapshot().locked_comp_slug.as_deref(),
            Some("true-damage-ekko")
        );
        assert!(coord.get_lobby_locks().0.is_none());
        assert!(out1.hud_advice.locked_comp_slug.is_none());

        // 2) Contesting the auto-locked comp via POST /v1/harness/overrides (omitting `locked_comp_slug`)
        //    must NOT promote the auto-lock; it must clear auto-lock and pivot on reanalyze!
        let (code, status_val) = route_request(
            "POST",
            "/v1/harness/overrides",
            br#"{"contested_comps":["true-damage-ekko"]}"#,
            None,
            &coord,
        )
        .await;
        assert_eq!(code, 200);
        assert!(status_val["locked_comp_slug"].is_null());
        assert_eq!(
            status_val["contested_comp_slugs"],
            json!(["true-damage-ekko"])
        );
        assert!(coord.memory().snapshot().locked_comp_slug.is_none());

        let (code_re, re_val) =
            route_request("POST", "/v1/harness/reanalyze", b"", None, &coord).await;
        assert_eq!(code_re, 200);
        assert_eq!(re_val["hud_advice"]["target_comp_slug"], "kda-ahri");

        // 3) Explicit user lock -> sets `locked_comp_slug`
        let (code_lock, lock_val) = route_request(
            "POST",
            "/v1/harness/overrides",
            br#"{"locked_comp_slug":"true-damage-ekko"}"#,
            None,
            &coord,
        )
        .await;
        assert_eq!(code_lock, 200);
        assert_eq!(lock_val["locked_comp_slug"], "true-damage-ekko");

        // 4) Omitting `locked_comp_slug` while updating `contested_comps` preserves explicit user lock
        let (code_keep, keep_val) = route_request(
            "POST",
            "/v1/harness/overrides",
            br#"{"contested_comps":["kda-ahri"]}"#,
            None,
            &coord,
        )
        .await;
        assert_eq!(code_keep, 200);
        assert_eq!(keep_val["locked_comp_slug"], "true-damage-ekko");
        assert_eq!(keep_val["contested_comp_slugs"], json!(["kda-ahri"]));

        // 5) Explicit `{"locked_comp_slug": null}` deserializes as `Some(None)` and clears user lock!
        let (code_clear, clear_val) = route_request(
            "POST",
            "/v1/harness/overrides",
            br#"{"locked_comp_slug":null}"#,
            None,
            &coord,
        )
        .await;
        assert_eq!(code_clear, 200);
        assert!(clear_val["locked_comp_slug"].is_null());
        assert!(coord.get_lobby_locks().0.is_none());
        assert!(coord.memory().snapshot().locked_comp_slug.is_none());
        assert_eq!(clear_val["contested_comp_slugs"], json!(["kda-ahri"]));

        // 6) ClickBotz gateway endpoints: status, plan compilation, and dry-run execute
        let (cb_code, cb_status) =
            route_request("GET", "/v1/harness/clickbotz/status", b"", None, &coord).await;
        assert_eq!(cb_code, 200);
        assert!(cb_status["dry_run"].is_boolean());
        assert_eq!(cb_status["backend"], json!("rust-native-win32"));

        let (plan_code, plan_val) =
            route_request("POST", "/v1/harness/clickbotz/plan", b"{}", None, &coord).await;
        assert_eq!(plan_code, 200);
        assert!(plan_val.get("plan").is_some());

        let (exec_code, exec_val) = route_request(
            "POST",
            "/v1/harness/clickbotz/execute",
            br#"{"dry_run":true}"#,
            None,
            &coord,
        )
        .await;
        assert_eq!(exec_code, 200);
        assert_eq!(exec_val["execution"]["dry_run"], json!(true));

        let (ap_code, ap_val) =
            route_request("GET", "/v1/harness/autoplay/status", b"", None, &coord).await;
        assert_eq!(ap_code, 200);
        assert_eq!(ap_val["state"], json!("idle"));
        assert_eq!(ap_val["dry_run"], json!(true));
    }
}
