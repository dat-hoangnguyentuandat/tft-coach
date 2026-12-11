pub mod automation;
pub mod autoplay;
pub mod capture;
pub mod config;
pub mod dialect;
pub mod domain;
pub mod engine;
pub mod gateway;
pub mod guard;
pub mod local_vision;
pub mod mechanics;
pub mod memory;
pub mod overlay;
pub mod perception;
pub mod pipeline;
pub mod providers;
pub mod recipes;
pub mod store;
pub mod sync;

pub use automation::{
    color_matches_rgb, compile_decision_to_macro_for_rect, is_f9_emergency_pressed,
    parse_key_chord, project_reference_point, unproject_to_reference_point, AnchorFrame,
    BoardGridCalibration, CalibratedAnchor, CapturedPoint, ClickBotzBridge, ClickBotzConfig,
    ClickBotzStatus, CompiledAutomationPlan, ExecuteOptions, ExecutionReport, LinearSlotGrid,
    MacroScript, MacroStep, MacroStepKind, ParsedKeyChord, ScreenPoint, StepExecutionLog,
    WindowRect,
};
pub use autoplay::{AutoPlayConfig, AutoPlayController, AutoPlayStatus, AutoPlayTurnLog};
pub use capture::{capture_window_jpeg, CaptureRequest, CapturedFrame};
pub use config::{
    DialectKind, HarnessConfig, PerceptionProfile, ProviderKind, ReasoningProfile,
};
pub use domain::{
    AssetCatalog, AugmentMeta, BoardObservation, CarouselEntry, ChampionCatalogEntry,
    CoachingLanguage, CoachDecision, CompCandidate, CompGuide, CraftableSlam, GroundedPacket,
    HudCandidateSummary, HudItemSlam, HudShopAction, ItemMeta, ItemRecipe, LiveHudAdvice,
    LobbySignals, ObservedUnit, ShopCard, StoreStatus, SyncedDataset, TraitCatalogEntry,
};
pub use mechanics::{
    EconMechanicsReport, SetMechanicsTables, SurvivalMode, SurvivalReport, SynergyBreakpoint,
    SynergyReport,
};
pub use memory::{MatchMemory, UserCoachingOverrides};
pub use local_vision::{
    detect_combat_timer_bar, detect_friendly_unit_bars, extract_board_local_from_frame,
    extract_board_local_from_rgb, load_image_file_rgb24, ocr_inspector_champion_name,
    parse_stage_ocr, parse_uint_ocr, snap_augment_ocr, snap_champion_ocr, snap_traits_ocr,
    strip_vietnamese_diacritics, LocalSlotIdentityCache,
};
pub use overlay::{compute_hud_anchor, format_hud_lines, run_native_overlay, HudDisplayLines, OverlayTelemetry};
pub use pipeline::{
    AdHocModelSpec, AnalyzeInput, AnalyzeOutput, HarnessCoordinator, HarnessStatusReport,
    OverlaySettingsUpdate,
};
pub use providers::{ConnectionProbeReport, ConnectionProbeRequest};
pub use store::KnowledgeStore;
