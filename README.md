# TFT Synapse (`E:\Project\tft-coach`)

Model-agnostic **Teamfight Tactics (TFT) Harness Framework** written in Rust (`tft-synapse` library + `tft-harness` CLI & OpenAI-compatible HTTP Gateway).

It decouples **Screen Perception**, **Live Patch Knowledge & Recipe Math**, **Cross-Round Match Memory**, **Model Transport & Prompt Dialect**, and **Deterministic Rule Guards**, so **any** model—fine-tuned specialist (`TFT-Qwen3-0.6B`), general local LLM (`Ollama`, `llama.cpp`, `LM Studio`, `vLLM`), cloud LLM/VLM (`Gemini`, `OpenAI`, `OpenRouter`, `Anthropic Claude`, `DeepSeek`), or zero-LLM deterministic mode—can drive `tft-ai-coach` or external overlays without fine-tuning weights every patch.

## Architecture

1. **Perception (`perception.rs`)**: Converts a passive screenshot (`data:image/jpeg;base64,...`) into a structured `BoardObservation` JSON via any configured VLM sensor (`vlm-gemini-flash-lite`, `vlm-ollama-local`, `vlm-openai-compatible`), or accepts `BoardObservation` JSON directly.
2. **Knowledge Store & Multi-Source Sync (`store.rs`, `sync.rs`, `recipes.rs`)**: Shares the SQLite database with `tft-ai-coach` and syncs live **TFTAcademy** compositions/items/augments (`api/tierlist/comps`, `items`, `augments`) together with **CommunityDragon** 2-component item recipes (`en_us.json` + verified Set 19 baseline).
3. **Deterministic Context Pruner & MatchMemory (`engine.rs`, `memory.rs`)**: Tracks cross-round `MatchMemory` (auto-resetting on new matches, locking committed comp & carry past `3-2`), evaluates HP/Level against the `Mốc top 4` stage tempo curve, prunes 50+ guides down to **Top-3 candidate comps**, solves every legally craftable item slam from current bench components, and pre-tags all 5 shop slots (`BUY` / `HOLD` / `SKIP`).
4. **Prompt Dialects & Pluggable Transports (`dialect.rs`, `providers.rs`)**:
   - `universal_grounded`: Zero-training grounded RAG JSON prompt for any general instruct LLM/VLM.
   - `tft_qwen3_vi`: Exact Vietnamese prompt serializer and `<think>...</think>` JSON parser trained into `tft-qwen3-0.6b-q8_0.gguf`.
   - `custom_template`: Declarative `{{stage}}`, `{{top_comps}}`, `{{legal_slams}}`, `{{grounded_json}}` templates in `config/models.toml` for custom fine-tuned models.
   - Transports: `openai_compatible`, `gemini`, `ollama`, `anthropic`, `rule_only`.
5. **Post-Generation Rule Guard (`guard.rs`)**: Strips `<think>` blocks, extracts balanced JSON, blocks hallucinated shop buys absent from the visible 5-card shop, filters uncraftable item slams whose components are not on the bench, enforces gold limits, and converts output into `LiveHudAdvice` for the `tft-ai-coach` click-through HUD.

## Build & Verify Commands (Windows)

`rust-toolchain.toml` pins `stable-x86_64-pc-windows-gnu` automatically, and `config/models.toml` stores the shared SQLite knowledge base locally at `E:\Project\tft-coach\data\tft-synapse.db`.

```powershell
Set-Location E:\Project\tft-coach
cargo test
cargo build --release --bins
```

## CLI & Gateway Usage

```powershell
# 1. List all configured reasoning & vision profiles in config/models.toml
.\target\release\tft-harness.exe models

# 2. Sync live TFTAcademy Set 19 guides + CommunityDragon item recipes into SQLite
.\target\release\tft-harness.exe sync

# 3. Run grounded analysis on a BoardObservation JSON file (with prompt preview)
.\target\release\tft-harness.exe analyze --state examples\sample_round_4_3.json --profile local-tft-qwen3-0.6b --dialect-preview

# 4. Run standalone OpenAI-compatible & native Harness HTTP Gateway on 127.0.0.1:8787
.\target\release\tft-harness.exe serve --bind 127.0.0.1:8787
```

## Plugging Any Model

Edit [`config/models.toml`](./config/models.toml) to add or switch `active_reasoning_profile` and `active_perception_profile`, or hot-swap at runtime via:

- **`tft-ai-coach` Settings UI**: Linked directly via `tft-synapse = { path = "E:/Project/tft-coach" }` (or the relative path to this root directory) in `tft-ai-coach/src-tauri/Cargo.toml`. Select **Synapse Profile** to pick any profile from `config/models.toml`, or pick `OpenAI-compatible` / `Ollama` / `Gemini` / `Anthropic` / `Rule-Only`.
- **HTTP Gateway Hot-Swap**: `POST http://127.0.0.1:8787/v1/harness/profile` with `{"reasoning_profile": "local-ollama-qwen3"}`.

## Native Rust TFT Auto-Player (`capture.rs`, `automation.rs`, `autoplay.rs`)

Full closed-loop TFT Auto-Player ported natively into Rust Win32 (`BitBlt`/`PrintWindow` + JPEG capture + `SendInput` click/key/drag-drop/hover-key + `GetPixel` RGB + `GetForegroundWindow`/`GetClientRect` guards) — **zero AutoHotkey runtime or external EXE dependency**. Configured in [`config/clickbotz.toml`](./config/clickbotz.toml).

- **Safety defaults**: `enabled = false` and `dry_run = true`. All screen anchors and grids (`shop_1..5`, `augment_1..3`, `board_grid` 4×7, `bench_grid` 1..9, `item_grid` 1..10) start **uncalibrated** and are gated until captured on your monitor.
- **Per-action runtime guards**: verifies target window focus and `expected_client_rect` before every click, key, and drag waypoint; applies bounded delay jitter & eased drag paths; releases held mouse/modifier keys via RAII guards on abort; pauses during combat/carousel phases; polls `F9` emergency stop across both macro steps and the outer autoplay loop.

```powershell
# 1. Inspect native Rust ClickBotz & Auto-Player readiness
.\target\release\tft-harness.exe clickbotz status

# 2. Test Win32 window capture & frame hash (add --out frame.jpg to save)
.\target\release\tft-harness.exe capture --fallback-screen

# 3. Calibrate screen anchors & grids with F8 in a TFT practice lobby (Esc cancels)
.\target\release\tft-harness.exe clickbotz capture --anchors shop_1,shop_2,shop_3,shop_4,shop_5 --save-rect
.\target\release\tft-harness.exe clickbotz capture --anchors augment_1,augment_2,augment_3
.\target\release\tft-harness.exe clickbotz capture-board-grid --save-rect
.\target\release\tft-harness.exe clickbotz capture-bench-grid
.\target\release\tft-harness.exe clickbotz capture-item-grid

# 4. Run closed-loop Auto-Player (dry-run by default; add --execute once enabled = true in config/clickbotz.toml)
.\target\release\tft-harness.exe autoplay start --profile cloud-gemini-flash --perception vlm-gemini-flash
```

HTTP Gateway endpoints:
- `POST /v1/harness/capture`
- `GET  /v1/harness/autoplay/status` | `POST /v1/harness/autoplay/start` | `POST /v1/harness/autoplay/stop`
- `GET  /v1/harness/clickbotz/status` | `GET /v1/harness/clickbotz/probe`
- `GET  /v1/harness/clickbotz/macro` | `POST /v1/harness/clickbotz/macro`
- `POST /v1/harness/clickbotz/plan` | `POST /v1/harness/clickbotz/execute` | `POST /v1/harness/clickbotz/stop`
- `POST /v1/harness/clickbotz/calibrate/import`
