//! DriveSky — Native Cross-Platform Desktop AI Assistant (GUI + CLI + Bidirectional MCP).

mod app;
mod i18n;
mod state;
mod theme;
mod ui;

use std::sync::Arc;

use anyhow::{Context, Result, bail};
use clap::{Parser, ValueEnum};
use drivesky_brain::DriveSkyEngine;
use drivesky_core::{CaptureScope, DriveSkyConfig, OperatingMode, SecretStore};
use drivesky_mcp::DriveSkyMcpServer;
use drivesky_os::create_default_backend;
use drivesky_providers::ProviderClient;
use drivesky_safety::SafetyGate;
use drivesky_voice::{list_input_devices, validate_local_whisper_url};
use tokio::sync::watch;

use crate::app::DriveSkyGuiApp;
use crate::state::AppController;
use crate::theme::find_bengali_font_path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliMode {
    #[value(name = "dry-run")]
    DryRun,
    #[value(name = "background")]
    Background,
    #[value(name = "drive")]
    Drive,
    #[value(name = "guide")]
    Guide,
}

impl From<CliMode> for OperatingMode {
    fn from(value: CliMode) -> Self {
        match value {
            CliMode::DryRun => OperatingMode::DryRun,
            CliMode::Background => OperatingMode::Background,
            CliMode::Drive => OperatingMode::Drive,
            CliMode::Guide => OperatingMode::Guide,
        }
    }
}

#[derive(Debug, Parser)]
#[command(
    name = "drivesky",
    version,
    about = "DriveSky — lightweight, privacy-first native Rust desktop AI assistant (GUI + CLI + MCP)"
)]
pub struct Cli {
    /// Run a single prompt headlessly via DriveSkyEngine and exit
    #[arg(long, value_name = "PROMPT")]
    pub text: Option<String>,

    /// Operating mode override for --text or GUI startup
    #[arg(long, value_enum)]
    pub mode: Option<CliMode>,

    /// Target a single application in Private App privacy scope
    #[arg(long, value_name = "APP")]
    pub private: Option<String>,

    /// List all visible desktop & UWP windows with friendly names
    #[arg(long)]
    pub list_apps: bool,

    /// List all connected monitors with bounds, work area, and DPI scale
    #[arg(long)]
    pub list_monitors: bool,

    /// Run DriveSky as a Model Context Protocol (MCP) server (stdio by default)
    #[arg(long)]
    pub mcp: bool,

    /// Use loopback Streamable HTTP transport with --mcp (127.0.0.1 only)
    #[arg(long)]
    pub http: bool,

    /// Loopback HTTP port for --mcp --http (defaults to config.mcp.server_http_port)
    #[arg(long, value_name = "PORT")]
    pub port: Option<u16>,

    /// Run comprehensive DriveSky environment, font, audio, privacy, and provider diagnostics
    #[arg(long)]
    pub doctor: bool,

    /// Run BrainDevAgent intelligence evaluation and provider latency benchmarks
    #[arg(long)]
    pub benchmark: bool,

    /// Emit machine-readable JSON output for CLI commands
    #[arg(long)]
    pub json: bool,
}

fn main() -> Result<()> {
    init_logging();

    #[cfg(windows)]
    drivesky_os::init_windows_dpi_and_com();

    let cli = Cli::parse();
    let data_dir = DriveSkyConfig::data_dir();
    let mut cfg = DriveSkyConfig::load().unwrap_or_default();
    if let Some(m) = cli.mode {
        cfg.general.default_mode = m.into();
    }
    cfg.enforce_invariants();

    let backend = create_default_backend();

    if cli.list_apps {
        return run_list_apps(backend.as_ref(), cli.json);
    }

    if cli.list_monitors {
        return run_list_monitors(backend.as_ref(), cli.json);
    }

    let rt = Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("drivesky-rt")
            .build()
            .context("failed to initialize Tokio runtime")?,
    );

    if cli.doctor {
        return rt.block_on(run_doctor(&cfg, &data_dir, backend.as_ref(), cli.json));
    }

    // Apply optional Private App scope if requested via --private
    if let Some(ref app_query) = cli.private {
        let win = backend.resolve_target_app(app_query)?;
        cfg.privacy.capture_scope = CaptureScope::PrivateApp {
            app_name: win.friendly_name.clone(),
            pid: Some(win.pid),
            start_time: Some(win.process_start_time),
        };
    }

    let engine = Arc::new(DriveSkyEngine::new(cfg.clone(), &data_dir, backend)?);

    if cli.benchmark {
        return rt.block_on(run_benchmark(&engine, cli.json));
    }

    if cli.mcp {
        return rt.block_on(run_mcp(engine, &cfg, cli.http, cli.port));
    }

    if let Some(ref prompt) = cli.text {
        let mode_override = cli.mode.map(OperatingMode::from);
        return rt.block_on(run_cli_text(&engine, prompt, mode_override, cli.json));
    }

    // Default: Launch native lightweight eframe/egui GUI
    let controller = AppController::new(rt, engine, data_dir);
    let native_options = eframe::NativeOptions {
        centered: true,
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1080.0, 720.0])
            .with_min_inner_size([860.0, 560.0])
            .with_resizable(true),
        ..Default::default()
    };

    eframe::run_native(
        "DriveSky — Native Rust Desktop AI Assistant",
        native_options,
        Box::new(move |cc| Ok(Box::new(DriveSkyGuiApp::new(cc, controller)))),
    )
    .map_err(|e| anyhow::anyhow!("DriveSky GUI failed to launch: {e}"))
}

fn init_logging() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn,drivesky=info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .with_writer(std::io::stderr)
        .try_init();
}

fn run_list_apps(backend: &dyn drivesky_os::OsBackend, as_json: bool) -> Result<()> {
    let windows = backend.enumerate_windows()?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&windows)?);
        return Ok(());
    }
    println!(
        "Visible desktop & UWP windows ({}) on {}:",
        windows.len(),
        backend.platform_name()
    );
    for (idx, w) in windows.iter().enumerate() {
        let flags = format!(
            "{}{}",
            if w.is_uwp { " [UWP]" } else { "" },
            if w.is_elevated { " [ELEVATED]" } else { "" }
        );
        println!(
            "  {:>2}. {:<24} | PID {:<6} | Mon #{} | {}x{}{} — {}",
            idx + 1,
            w.friendly_name,
            w.pid,
            w.monitor_id,
            w.bounds.w,
            w.bounds.h,
            flags,
            w.title
        );
    }
    Ok(())
}

fn run_list_monitors(backend: &dyn drivesky_os::OsBackend, as_json: bool) -> Result<()> {
    let monitors = backend.enumerate_monitors()?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&monitors)?);
        return Ok(());
    }
    println!(
        "Connected monitors ({}) on {}:",
        monitors.len(),
        backend.platform_name()
    );
    for (idx, m) in monitors.iter().enumerate() {
        println!(
            "  {}. {} (id={}{}): bounds={}x{} @ ({},{}) | work={}x{} @ ({},{}) | scale={:.0}%",
            idx + 1,
            m.name,
            m.id,
            if m.is_primary { ", primary" } else { "" },
            m.bounds.w,
            m.bounds.h,
            m.bounds.x,
            m.bounds.y,
            m.work_area.w,
            m.work_area.h,
            m.work_area.x,
            m.work_area.y,
            m.scale_factor * 100.0
        );
    }
    Ok(())
}

async fn run_cli_text(
    engine: &DriveSkyEngine,
    prompt: &str,
    mode_override: Option<OperatingMode>,
    as_json: bool,
) -> Result<()> {
    let rec = engine.run_task(prompt, mode_override).await?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&rec)?);
        return Ok(());
    }
    println!("Task ID   : {}", rec.id);
    println!("Status    : {:?}", rec.status);
    println!("Mode      : {}", rec.mode.label());
    println!("Provider  : {}", rec.provider_used);
    println!(
        "Timing    : {} ms active (See {} | Think {} | Act {} | Check {})",
        rec.clocks.active_total_ms(),
        rec.clocks.see_ms,
        rec.clocks.think_ms,
        rec.clocks.act_ms,
        rec.clocks.check_ms
    );
    if let Some(ref ans) = rec.answer_text {
        println!("\n{ans}");
    }
    if let Some(ref err) = rec.error {
        eprintln!("\nError: {err}");
    }
    Ok(())
}

async fn run_mcp(
    engine: Arc<DriveSkyEngine>,
    cfg: &DriveSkyConfig,
    use_http: bool,
    port_override: Option<u16>,
) -> Result<()> {
    let safety = SafetyGate::new(cfg.safety.clone());
    let bridge: Arc<dyn drivesky_mcp::McpBridge> = engine.clone();
    let server = Arc::new(DriveSkyMcpServer::new(bridge, safety));

    if use_http {
        let port = port_override.unwrap_or(cfg.mcp.server_http_port);
        let token = engine
            .secrets()
            .resolve("DRIVESKY_MCP_BEARER_TOKEN", false, false)
            .map(|s| s.expose().to_string())
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "Missing DRIVESKY_MCP_BEARER_TOKEN (>=32 printable ASCII chars). Generate one in Settings -> MCP or set the DRIVESKY_MCP_BEARER_TOKEN environment variable."
                )
            })?;
        let (_tx, rx) = watch::channel(false);
        eprintln!("DriveSky MCP HTTP server listening on http://127.0.0.1:{port}/mcp");
        server.serve_http(port, token, rx).await
    } else {
        server.serve_stdio().await
    }
}

async fn run_doctor(
    cfg: &DriveSkyConfig,
    data_dir: &std::path::Path,
    backend: &dyn drivesky_os::OsBackend,
    as_json: bool,
) -> Result<()> {
    let monitors = backend.enumerate_monitors().unwrap_or_default();
    let windows = backend.enumerate_windows().unwrap_or_default();
    let audio_inputs = list_input_devices();
    let bengali_font = find_bengali_font_path();
    let whisper_url_valid = validate_local_whisper_url(&cfg.voice.local_whisper_url).is_ok();

    let secrets = SecretStore::new(data_dir);
    let client = ProviderClient::new(cfg.clone(), secrets);
    let planner_health = client
        .ping(cfg.models.planner_provider, &cfg.models.planner_model)
        .await;
    let ollama_models = client.list_ollama_models().await.ok();
    let lmstudio_models = client.list_lmstudio_models().await.ok();

    #[cfg(windows)]
    let wgc_available = drivesky_os::probe_wgc_available();
    #[cfg(not(windows))]
    let wgc_available = false;

    let report = serde_json::json!({
        "platform": backend.platform_name(),
        "data_dir": data_dir.display().to_string(),
        "local_only_mode": cfg.privacy.local_only_mode,
        "self_dev_require_approval": cfg.learning.self_dev_require_approval,
        "wgc_available": wgc_available,
        "monitors_count": monitors.len(),
        "visible_windows_count": windows.len(),
        "audio_inputs": audio_inputs,
        "bengali_font": bengali_font.as_ref().map(|p| p.display().to_string()),
        "whisper_local_url_valid": whisper_url_valid,
        "planner_provider": cfg.models.planner_provider.vendor_name(),
        "planner_model": cfg.models.planner_model,
        "planner_health": planner_health,
        "ollama_models_count": ollama_models.as_ref().map(|v| v.len()),
        "lmstudio_models_count": lmstudio_models.as_ref().map(|v| v.len()),
    });

    if as_json {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }

    println!("DriveSky Doctor Diagnostics");
    println!("===========================");
    println!("Platform           : {}", backend.platform_name());
    println!("Data Directory     : {}", data_dir.display());
    println!("Local-Only Mode    : {}", cfg.privacy.local_only_mode);
    println!("Self-Dev Gate      : require_approval={}", cfg.learning.self_dev_require_approval);
    #[cfg(windows)]
    println!("Windows WGC Probe  : {}", if wgc_available { "available" } else { "fallback (DXGI/GDI)" });
    println!("Monitors Detected  : {}", monitors.len());
    println!("Visible Windows    : {}", windows.len());
    println!("Audio Input Devices: {}", audio_inputs.len());
    println!(
        "Bengali Font       : {}",
        bengali_font
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "NOT FOUND (fallback)".into())
    );
    println!(
        "Local Whisper URL  : {} ({})",
        cfg.voice.local_whisper_url,
        if whisper_url_valid { "strict loopback OK" } else { "INVALID" }
    );
    println!(
        "Planner Ping       : {} [{}] — {}",
        cfg.models.planner_provider.vendor_name(),
        if planner_health.ok { "OK" } else { "FAIL" },
        planner_health.message
    );
    println!(
        "Ollama Local       : {}",
        ollama_models
            .map(|v| format!("reachable ({} models)", v.len()))
            .unwrap_or_else(|| "not running".into())
    );
    println!(
        "LM Studio Local    : {}",
        lmstudio_models
            .map(|v| format!("reachable ({} models)", v.len()))
            .unwrap_or_else(|| "not running".into())
    );

    if !cfg.learning.self_dev_require_approval {
        bail!("Safety invariant violated: self_dev_require_approval must always be true");
    }
    Ok(())
}

async fn run_benchmark(engine: &DriveSkyEngine, as_json: bool) -> Result<()> {
    let tasks = engine.store().list_tasks();
    let intel = engine
        .brain_dev()
        .evaluate_intelligence(&tasks, engine.learning());
    let cfg = engine.config();
    let benchmarks = engine
        .brain_dev()
        .benchmark_providers(&cfg, engine.secrets())
        .await;

    if as_json {
        let out = serde_json::json!({
            "intelligence": intel,
            "provider_benchmarks": benchmarks,
        });
        println!("{}", serde_json::to_string_pretty(&out)?);
        return Ok(());
    }

    println!("DriveSky BrainDevAgent Benchmark");
    println!("================================");
    println!("{}", intel.summary);
    println!("\nProvider Benchmarks:");
    for b in &benchmarks {
        println!(
            "  - {:<20} {:<26} | {:<11} | {:>5}ms | {} ({})",
            b.provider.vendor_name(),
            b.model,
            if b.reachable { "REACHABLE" } else { "OFFLINE" },
            b.latency_ms,
            b.cost_tier,
            b.message
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_parses_all_modes_and_flags_cleanly() {
        let cli = Cli::try_parse_from([
            "drivesky",
            "--text",
            "আমার কম্পিউটারে Chrome ওপেন করো।",
            "--mode",
            "dry-run",
            "--private",
            "Notepad",
            "--json",
        ])
        .unwrap();
        assert_eq!(
            cli.text.as_deref(),
            Some("আমার কম্পিউটারে Chrome ওপেন করো।")
        );
        assert_eq!(cli.mode, Some(CliMode::DryRun));
        assert_eq!(cli.private.as_deref(), Some("Notepad"));
        assert!(cli.json);

        let mcp_cli =
            Cli::try_parse_from(["drivesky", "--mcp", "--http", "--port", "9001"]).unwrap();
        assert!(mcp_cli.mcp);
        assert!(mcp_cli.http);
        assert_eq!(mcp_cli.port, Some(9001));

        let doctor_cli = Cli::try_parse_from(["drivesky", "--doctor"]).unwrap();
        assert!(doctor_cli.doctor);

        let bench_cli = Cli::try_parse_from(["drivesky", "--benchmark"]).unwrap();
        assert!(bench_cli.benchmark);

        assert_eq!(OperatingMode::from(CliMode::DryRun), OperatingMode::DryRun);
        assert_eq!(OperatingMode::from(CliMode::Background), OperatingMode::Background);
        assert_eq!(OperatingMode::from(CliMode::Drive), OperatingMode::Drive);
        assert_eq!(OperatingMode::from(CliMode::Guide), OperatingMode::Guide);
    }
}
