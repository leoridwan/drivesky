# DriveSky Architecture

DriveSky is structured as a **9-crate modular Rust workspace** compiled into a single, lightweight native binary (`drivesky.exe` on Windows 10/11, `drivesky` on macOS Apple Silicon) with zero Python or Node.js runtime dependencies.

## Crate Dependency Graph

```text
                       ┌──────────────────────┐
                       │     drivesky-app     │  Native egui/eframe GUI (EN/বাংলা),
                       │   (GUI + CLI + HUD)  │  Performance Dashboard, Brain Lab, CLI
                       └──────────┬───────────┘
                                  │
                       ┌──────────▼───────────┐
                       │    drivesky-brain    │  Agent Planner, Self-Improvement,
                       │  (In-Process Engine) │  Brain Dev Agent, Controlled Self-Dev
                       └─┬────┬────┬────┬────┬┘
           ┌─────────────┘    │    │    │    └──────────────┐
           ▼                  ▼    │    ▼                   ▼
 ┌──────────────────┐ ┌───────────┐│┌──────────────┐ ┌──────────────┐
 │ drivesky-voice   │ │drivesky-  │││drivesky-     │ │ drivesky-os  │
 │ (Audio/VAD/STT/  │ │   mcp     │││  providers   │ │ (Win32/UIA/  │
 │  Bangla/TTS)     │ │(Srv+Cli)  │││(Cloud+Local) │ │  macOS/Mock) │
 └────────┬─────────┘ └─────┬─────┘│└──────┬───────┘ └──────┬───────┘
          │                 │      ▼       │                │
          │         ┌───────┴──────────────┴────────┐       │
          │         │ drivesky-safety & drivesky-dsl│       │
          │         │  (4-Layer Gate, Parser, EN+BN)│       │
          │         └──────────────┬────────────────┘       │
          └────────────────────────┼────────────────────────┘
                                   ▼
                       ┌──────────────────────┐
                       │    drivesky-core     │  Types, Config Invariants, Mapping,
                       │                      │  DPAPI Vault, Pure-Rust Atomic Store
                       └──────────────────────┘
```

## Crate Responsibilities

| Crate | Purpose |
|---|---|
| `drivesky-core` | Shared domain types (`OperatingMode`, `MicState`, `TaskRecord` UUIDs, `SixClocks`, `UiLanguage`), config invariants, multi-monitor & `norm1000` coordinate mapping, Windows DPAPI secret vault, pure-Rust atomic JSON persistence. |
| `drivesky-dsl` | Streaming `LineParser` (multi-command line splitting `#1052`, smart/curly quotes `#1092`, 16 Guide draw primitives, anti-phishing & link stripping) and zero-LLM multilingual Instant Commands (EN, ES, Bangladeshi Bengali/Banglish `#1063`, HI, UR, PT-BR, ZH, 24+ browsers `#1084`, negation guard `#1017`, Opensky `show numbers`/`click N`). |
| `drivesky-safety` | 4-layer Fail-Closed Safety Gate (`deny.rs`, `rules.rs`, `prompt_guard.rs`, `arbiter.rs`): Unix/Windows/PowerShell hard-deny rules (`#298`, `#322`, `#1028`, `#1300`–`#1304`), ReDoS backtracking cap, multilingual + homoglyph risk floor, `TypedLine` split-command buffer, untrusted prompt fencing, 64 KiB linear secret scrubber, and `Esc Esc` / `HooksLost` input arbiter. |
| `drivesky-os` | Native Windows 10/11 engine (Per-Monitor DPI v2, `EnumDisplayMonitors`, UWP `ApplicationFrameHost`→`CoreWindow` resolution, `BitBlt`/`PrintWindow` + WGC probe `#1266`, pre-encode `IsPassword` pixel blackout, `IUIAutomation` cached walk, 15 ms paced `SendInput` + `TypingWatch` `#939`, child-HWND background typing `#1215`, `WH_KEYBOARD_LL`/`WH_MOUSE_LL` with `GetMessageW -1` guard, native SAPI TTS), macOS Apple Silicon backend, and deterministic `MockBackend`. |
| `drivesky-providers` | Zero-SDK async `reqwest` + SSE streaming adapters for OpenAI, Anthropic, Gemini (`norm1000` + 400 retry `#1226`), OpenRouter, Ollama (`OLLAMA_API_KEY` `#1276`, Qwen XML retry `#1060`, full model discovery `#201`), LM Studio, vLLM, Custom OpenAI-compatible, Offline Demo, complexity `ModelRouter`, and hard Local-Only egress guard (`#1220`). |
| `drivesky-mcp` | Bidirectional MCP: DriveSky MCP Server (9 tools, stdio & loopback Streamable HTTP with `>=32`-char HMAC Bearer auth, persistent UUIDs `#1159`, `NeedsUserInput` `#1164`) + External MCP Client (stdio & Streamable HTTP, safety-gated & prompt-fenced). |
| `drivesky-voice` | Arbitrary-rate multi-channel audio resampler (`#1207`), `EnergyVAD` + Noise Escape (`#161`), monotonic `VoiceSessionGuard` (`#202`), Bangladeshi Bengali (`bn-BD`) & Banglish normalizer/presets, live `cpal` capture with hardware-truthful `MicState` stall detection (`#1156`, `#1182`), strict loopback Whisper JSON validation (`#1223`), and `bn-BD`-aware TTS. |
| `drivesky-brain` | Unified `DriveSkyEngine`, Opensky focus-change approval guard (`#193`), 33×33 click-neighborhood diff (`#166`), ±8 px retry loop breaker (`#165`), `LearningEngine` (self-improvement), `BrainDevAgent` (intelligence evaluation & sandbox testing), and permission-gated `SelfDevPipeline` (isolated branches, automated tests, rollback). |
| `drivesky-app` | Native `eframe`/`egui` desktop application with `Nirmala.ttf` Bengali font rendering, full English/বাংলা localization, Spotlight-style Command Bar, Confirmation modal, Guide/numbered overlay panel, 6-Clock Task History, live `sysinfo` Performance Dashboard, Brain Lab, 8-pane Control Center, Onboarding, and full CLI. |
