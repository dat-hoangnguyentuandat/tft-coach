use anyhow::{bail, Context, Result};
use std::path::PathBuf;
use std::sync::Arc;
use tft_synapse::automation::ExecuteOptions;
use tft_synapse::autoplay::AutoPlayConfig;
use tft_synapse::capture::{capture_window_jpeg, CaptureRequest};
use tft_synapse::dialect::render_reasoning_prompt;
use tft_synapse::domain::{BoardObservation, CoachingLanguage};
use tft_synapse::engine::HarnessEngine;
use tft_synapse::gateway::run_gateway_server;
use tft_synapse::local_vision::{extract_board_local_from_rgb, load_image_file_rgb24};
use tft_synapse::overlay::run_native_overlay;
use tft_synapse::pipeline::{AnalyzeInput, HarnessCoordinator};
use tft_synapse::providers::ConnectionProbeRequest;

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("overlay");

    let find_flag = |flag: &str| -> Option<String> {
        args.windows(2)
            .find(|w| w[0] == flag)
            .map(|w| w[1].clone())
    };
    let has_switch = |flag: &str| -> bool { args.iter().any(|a| a == flag) };

    let config_path = find_flag("--config").map(PathBuf::from);
    let db_path = find_flag("--db").map(PathBuf::from);

    match cmd {
        "status" => {
            let coord =
                HarnessCoordinator::open_default(config_path.as_deref(), db_path.as_deref())?;
            println!(
                "{}",
                serde_json::to_string_pretty(&coord.status_report()?)?
            );
        }
        "models" => {
            let coord =
                HarnessCoordinator::open_default(config_path.as_deref(), db_path.as_deref())?;
            let rep = coord.status_report()?;
            println!("Active Reasoning Profile  : {}", rep.active_reasoning_profile);
            println!("Active Perception Profile : {}", rep.active_perception_profile);
            println!("Coaching Language         : {}", rep.coaching_language.as_str());
            println!("\nConfigured Reasoning Profiles:");
            for p in &rep.reasoning_profiles {
                let marker = if p.id == rep.active_reasoning_profile {
                    "*"
                } else {
                    " "
                };
                println!(
                    " [{marker}] {:<28} provider={:<18} model={:<26} dialect={}",
                    p.id,
                    p.provider,
                    p.model,
                    p.dialect.as_deref().unwrap_or("-")
                );
            }
            println!("\nConfigured Perception Profiles:");
            for p in &rep.perception_profiles {
                let marker = if p.id == rep.active_perception_profile {
                    "*"
                } else {
                    " "
                };
                println!(
                    " [{marker}] {:<28} provider={:<18} model={}",
                    p.id, p.provider, p.model
                );
            }
        }
        "sync" => {
            let coord =
                HarnessCoordinator::open_default(config_path.as_deref(), db_path.as_deref())?;
            println!("Syncing live TFTAcademy compositions/champions/traits/items/augments/tables + CommunityDragon EN/VI encyclopedia...");
            let status = coord.sync_knowledge().await?;
            println!("{}", serde_json::to_string_pretty(&status)?);
        }
        "test" => {
            let coord =
                HarnessCoordinator::open_default(config_path.as_deref(), db_path.as_deref())?;
            let req = ConnectionProbeRequest {
                profile_id: find_flag("--profile"),
                provider: find_flag("--provider"),
                base_url: find_flag("--base-url"),
                model: find_flag("--model"),
                api_key: find_flag("--api-key"),
            };
            let report = coord.test_connection(req).await;
            println!("{}", serde_json::to_string_pretty(&report)?);
        }
        "analyze" => {
            let state_path = find_flag("--state").context(
                "Usage: tft-harness analyze --state <observation.json> [--profile <id>] [--lang vi|en] [--dialect-preview]",
            )?;
            let raw_state = std::fs::read_to_string(&state_path)
                .with_context(|| format!("Could not read state file {state_path}"))?;
            let obs: BoardObservation = serde_json::from_str(&raw_state)
                .with_context(|| format!("Invalid BoardObservation JSON in {state_path}"))?;

            let coord =
                HarnessCoordinator::open_default(config_path.as_deref(), db_path.as_deref())?;
            let profile_override = find_flag("--profile");
            let lang_override = find_flag("--lang").map(|l| CoachingLanguage::from_loose(&l));
            if let Some(l) = lang_override {
                coord.set_coaching_language(l);
            }

            if has_switch("--dialect-preview") {
                let cfg = coord.config_snapshot();
                let pid = profile_override
                    .as_deref()
                    .unwrap_or(&cfg.active_reasoning_profile);
                let prof = cfg
                    .reasoning_profiles
                    .get(pid)
                    .with_context(|| format!("Unknown profile '{pid}'"))?;
                let packet = HarnessEngine::build_grounded_packet(
                    coord.store(),
                    coord.memory(),
                    obs.clone(),
                    cfg.top_k_comps,
                )?;
                let rendered =
                    render_reasoning_prompt(prof, &packet, coord.coaching_language());
                println!("=== SYSTEM PROMPT ({pid}) ===\n{}\n", rendered.system);
                println!("=== USER PROMPT ({pid}) ===\n{}\n", rendered.user);
            }

            let out = coord
                .analyze(AnalyzeInput {
                    observation: Some(obs),
                    reasoning_profile: profile_override,
                    coaching_language: lang_override,
                    compile_clickbotz_plan: has_switch("--clickbotz-plan"),
                    ..Default::default()
                })
                .await?;
            println!("{}", serde_json::to_string_pretty(&out)?);
        }
        "clickbotz" => {
            let sub = args.get(1).map(String::as_str).unwrap_or("status");
            let coord =
                HarnessCoordinator::open_default(config_path.as_deref(), db_path.as_deref())?;
            match sub {
                "status" => {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&coord.clickbotz().status())?
                    );
                }
                "probe" => {
                    let pt = coord.clickbotz().probe_cursor_now()?;
                    println!("{}", serde_json::to_string_pretty(&pt)?);
                }
                "capture" => {
                    let raw_anchors = find_flag("--anchors").context(
                        "Usage: tft-harness clickbotz capture --anchors shop_1,shop_2,shop_3,shop_4,shop_5 [--save-rect] [--provenance <tag>]",
                    )?;
                    let anchors: Vec<String> = raw_anchors
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    let captured = coord.clickbotz().capture_anchors_interactive(
                        &anchors,
                        has_switch("--save-rect"),
                        find_flag("--provenance").as_deref(),
                        true,
                    )?;
                    println!("{}", serde_json::to_string_pretty(&captured)?);
                }
                "capture-board-grid" => {
                    let odd_offset = find_flag("--odd-row-offset")
                        .and_then(|v| v.parse::<i32>().ok())
                        .unwrap_or(0);
                    let grid = coord.clickbotz().capture_board_grid_interactive(
                        odd_offset,
                        has_switch("--save-rect"),
                        true,
                    )?;
                    println!("{}", serde_json::to_string_pretty(&grid)?);
                }
                "capture-bench-grid" => {
                    let slots = find_flag("--slots")
                        .and_then(|v| v.parse::<u8>().ok())
                        .unwrap_or(9);
                    let grid = coord.clickbotz().capture_linear_grid_interactive(
                        "bench",
                        slots,
                        has_switch("--save-rect"),
                        true,
                    )?;
                    println!("{}", serde_json::to_string_pretty(&grid)?);
                }
                "capture-item-grid" => {
                    let slots = find_flag("--slots")
                        .and_then(|v| v.parse::<u8>().ok())
                        .unwrap_or(10);
                    let grid = coord.clickbotz().capture_linear_grid_interactive(
                        "item",
                        slots,
                        has_switch("--save-rect"),
                        true,
                    )?;
                    println!("{}", serde_json::to_string_pretty(&grid)?);
                }
                "stop" => {
                    let stopped = coord.clickbotz().stop_active();
                    println!(
                        "{}",
                        serde_json::json!({ "ok": true, "stopped_active_runner": stopped })
                    );
                }
                "plan" => {
                    let state_path = find_flag("--state").context(
                        "Usage: tft-harness clickbotz plan --state <observation.json> [--profile <id>] [--write-ini]",
                    )?;
                    let raw_state = std::fs::read_to_string(&state_path)
                        .with_context(|| format!("Could not read state file {state_path}"))?;
                    let obs: BoardObservation = serde_json::from_str(&raw_state)
                        .with_context(|| format!("Invalid BoardObservation JSON in {state_path}"))?;
                    let out = coord
                        .analyze(AnalyzeInput {
                            observation: Some(obs),
                            reasoning_profile: find_flag("--profile"),
                            compile_clickbotz_plan: true,
                            ..Default::default()
                        })
                        .await?;
                    let plan = out
                        .automation_plan
                        .context("Failed to compile ClickBotz automation plan")?;
                    if has_switch("--write-ini") {
                        let out_path = find_flag("--ini").map(PathBuf::from);
                        let saved = coord
                            .clickbotz()
                            .save_macro_ini(&plan.script, out_path.as_deref())?;
                        eprintln!("Wrote ClickBotz macro INI to {}", saved.display());
                    }
                    println!("{}", serde_json::to_string_pretty(&plan)?);
                }
                "run" => {
                    let execute_live = has_switch("--execute");
                    let opts = ExecuteOptions {
                        dry_run: Some(!execute_live),
                        force_enable: has_switch("--force-enable"),
                        loop_mode: has_switch("--loop"),
                        target_window_title: find_flag("--window-title"),
                        target_window_exe: find_flag("--window-exe"),
                        ..Default::default()
                    };
                    if let Some(ini_path) = find_flag("--ini") {
                        let script = coord
                            .clickbotz()
                            .load_macro_ini(Some(std::path::Path::new(&ini_path)))?;
                        let rep = coord.clickbotz().execute_script(&script, opts).await?;
                        println!("{}", serde_json::to_string_pretty(&rep)?);
                    } else if let Some(state_path) = find_flag("--state") {
                        let raw_state = std::fs::read_to_string(&state_path)
                            .with_context(|| format!("Could not read state file {state_path}"))?;
                        let obs: BoardObservation = serde_json::from_str(&raw_state)
                            .with_context(|| format!("Invalid BoardObservation JSON in {state_path}"))?;
                        let out = coord
                            .analyze(AnalyzeInput {
                                observation: Some(obs),
                                reasoning_profile: find_flag("--profile"),
                                compile_clickbotz_plan: true,
                                ..Default::default()
                            })
                            .await?;
                        let plan = out
                            .automation_plan
                            .context("Failed to compile ClickBotz automation plan")?;
                        let rep = coord.clickbotz().execute_script(&plan.script, opts).await?;
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "plan": plan,
                                "execution": rep
                            }))?
                        );
                    } else {
                        let script = coord.clickbotz().load_macro_ini(None)?;
                        let rep = coord.clickbotz().execute_script(&script, opts).await?;
                        println!("{}", serde_json::to_string_pretty(&rep)?);
                    }
                }
                "import-calibration" => {
                    let raw_anchors = find_flag("--anchors").context(
                        "Usage: tft-harness clickbotz import-calibration --anchors shop_1,shop_2,shop_3,shop_4,shop_5 [--ini <path>]",
                    )?;
                    let anchors: Vec<String> = raw_anchors
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    let ini_path = find_flag("--ini").map(PathBuf::from);
                    let prov = find_flag("--provenance");
                    let imported = coord.clickbotz().import_calibration_from_macro_ini(
                        &anchors,
                        ini_path.as_deref(),
                        None,
                        prov.as_deref(),
                        true,
                    )?;
                    println!("{}", serde_json::to_string_pretty(&imported)?);
                }
                other => bail!(
                    "Unknown clickbotz subcommand '{other}'. Use: status | probe | capture | capture-board-grid | capture-bench-grid | capture-item-grid | plan | run | import-calibration | stop"
                ),
            }
        }
        "capture" => {
            let coord =
                HarnessCoordinator::open_default(config_path.as_deref(), db_path.as_deref())?;
            let cb_cfg = coord.clickbotz().config_snapshot();
            let req = CaptureRequest {
                target_window_title: find_flag("--window-title")
                    .unwrap_or(cb_cfg.target_window_title),
                target_window_exe: find_flag("--window-exe").unwrap_or(cb_cfg.target_window_exe),
                fallback_primary_screen: has_switch("--fallback-screen"),
                max_width: find_flag("--max-width")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(1280),
                jpeg_quality: find_flag("--quality")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(82),
                skip_jpeg: false,
            };
            let mut frame = capture_window_jpeg(&req)?;
            if let Some(out_path) = find_flag("--out") {
                frame.save_jpeg(&out_path)?;
                eprintln!("Saved captured frame JPEG to {out_path}");
            }
            if !has_switch("--include-base64") {
                frame.image_data_url = format!("<omitted; {} bytes JPEG>", frame.jpeg_bytes_len);
            }
            println!("{}", serde_json::to_string_pretty(&frame)?);
        }
        "autoplay" => {
            let sub = args.get(1).map(String::as_str).unwrap_or("status");
            let coord = Arc::new(HarnessCoordinator::open_default(
                config_path.as_deref(),
                db_path.as_deref(),
            )?);
            match sub {
                "status" => {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&coord.autoplay().status())?
                    );
                }
                "start" => {
                    let ap_cfg = AutoPlayConfig {
                        dry_run: !has_switch("--execute"),
                        force_enable: has_switch("--force-enable"),
                        reasoning_profile: find_flag("--profile"),
                        perception_profile: find_flag("--perception"),
                        override_api_key: find_flag("--api-key"),
                        poll_interval_ms: find_flag("--poll-ms")
                            .and_then(|v| v.parse().ok())
                            .unwrap_or(900),
                        max_turns: find_flag("--max-turns").and_then(|v| v.parse().ok()),
                        fallback_primary_screen: has_switch("--fallback-screen"),
                        pause_on_combat: !has_switch("--no-combat-pause"),
                        ..Default::default()
                    };
                    let final_status = coord
                        .autoplay()
                        .run_foreground(Arc::clone(&coord), ap_cfg)
                        .await?;
                    println!("{}", serde_json::to_string_pretty(&final_status)?);
                }
                other => bail!("Unknown autoplay subcommand '{other}'. Use: start | status"),
            }
        }
        "local-vision" => {
            let coord =
                HarnessCoordinator::open_default(config_path.as_deref(), db_path.as_deref())?;
            let catalog = coord.store().load_asset_catalog()?;
            let cb_cfg = coord.clickbotz().config_snapshot();
            let started = std::time::Instant::now();
            let obs = if let Some(img_path) = find_flag("--image") {
                let (rgb, w, h) = load_image_file_rgb24(std::path::Path::new(&img_path))?;
                extract_board_local_from_rgb(
                    &rgb,
                    w,
                    h,
                    &catalog,
                    &cb_cfg,
                    coord.icon_cache_path(),
                    Some(coord.local_slot_cache()),
                )?
            } else {
                let req = CaptureRequest {
                    target_window_title: cb_cfg.target_window_title.clone(),
                    target_window_exe: cb_cfg.target_window_exe.clone(),
                    fallback_primary_screen: has_switch("--fallback-screen"),
                    max_width: 0,
                    jpeg_quality: 75,
                    skip_jpeg: true,
                };
                let frame = capture_window_jpeg(&req)?;
                coord.observe_frame_local(&frame)?
            };
            eprintln!("Local OCR perception completed in {}ms", started.elapsed().as_millis());
            println!("{}", serde_json::to_string_pretty(&obs)?);
        }
        "overlay" => {
            let coord = Arc::new(HarnessCoordinator::open_default(
                config_path.as_deref(),
                db_path.as_deref(),
            )?);
            let rt_handle = tokio::runtime::Handle::current();
            tokio::task::spawn_blocking(move || run_native_overlay(coord, rt_handle)).await??;
        }
        "serve" => {
            let coord = Arc::new(HarnessCoordinator::open_default(
                config_path.as_deref(),
                db_path.as_deref(),
            )?);
            let bind =
                find_flag("--bind").unwrap_or_else(|| coord.config_snapshot().gateway_bind);
            run_gateway_server(coord, &bind).await?;
        }
        "help" | "--help" | "-h" => {
            println!(
                "TFT Synapse — Cloud-First, Multi-Season Challenger TFT Harness Framework\n\n\
                 Commands:\n\
                 \x20 tft-harness models [--config path]                       List all reasoning & vision profiles\n\
                 \x20 tft-harness status [--config path] [--db path]           Inspect active profile, SQLite store & MatchMemory\n\
                 \x20 tft-harness sync   [--config path] [--db path]           Sync live TFTAcademy + CommunityDragon Set encyclopedia\n\
                 \x20 tft-harness test   [--profile <id>] [--provider <p> --model <m> --api-key <k>]\n\
                 \x20 tft-harness analyze --state <file.json> [--profile <id>] [--lang vi|en] [--dialect-preview] [--clickbotz-plan]\n\
                 \x20 tft-harness capture [--out frame.jpg] [--window-title <t>] [--window-exe <e>] [--fallback-screen]\n\
                 \x20 tft-harness clickbotz <status|probe|capture|capture-board-grid|capture-bench-grid|capture-item-grid|plan|run|import-calibration|stop>\n\
                 \x20 tft-harness autoplay <start|status> [--profile <id>] [--perception <id>] [--execute] [--max-turns N]\n\
                 \x20 tft-harness overlay [--config path] [--db path]          Launch compact top-left TFT HUD & Settings overlay (default)\n\
                 \x20 tft-harness serve  [--bind 127.0.0.1:8787] [--config path]\n"
            );
        }
        other => bail!("Unknown subcommand '{other}'. Run `tft-harness --help`."),
    }
    Ok(())
}
