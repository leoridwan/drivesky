# DriveSky — Lightweight, Intelligent Native Rust Desktop AI Assistant

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-Edition%202024-orange.svg)](Cargo.toml)
[![Primary Target](https://img.shields.io/badge/Windows-10%20%2F%2011%20Native-0078D4.svg)](packaging/windows)
[![macOS](https://img.shields.io/badge/macOS-Apple%20Silicon-black.svg)](packaging/macos)

**DriveSky** is a fast, lightweight, single-binary **native Rust** desktop AI assistant for **Windows 10/11** (primary) and **macOS Apple Silicon**, combining and surpassing the best capabilities of **[Freefall](https://github.com/walidboulanouar/freefall)** and **[Opensky](https://github.com/saadkamal/opensky)** — with **first-class Bangladeshi Bengali (`বাংলা`) & Banglish voice/UI support**, an **in-process AI brain**, **bidirectional MCP**, **self-improvement**, **Brain Development Agent**, and a **permission-gated Controlled Self-Development Pipeline**.

Zero Python runtime required. Zero Node.js/Electron bloat. Zero port-8765 Docker Desktop conflicts.

---

## Key Features

### 1. Native Desktop Automation & 4 Operating Modes
- **Dry-run** *(safe default)* — Plans steps and previews targets without moving the cursor or sending input.
- **Background** — Acts inside the target app via Windows UI Automation (`IUIAutomation`) & child HWND routing (fixing Win11 Notepad background typing) while your cursor stays free.
- **Drive** *(explicit opt-in)* — Controls real mouse & keyboard with **15 ms per-character paced `SendInput`** (eliminating Windows 11 Notepad typing corruption), per-character `TypingWatch`, modifier guard, UIPI safe-release, and **`Esc Esc` emergency stop**.
- **Guide** — Explains visually and draws numbered badges/boxes/arrows on screen while hard-refusing all mutating input.
- **Opensky Visual Control Numbering (`show numbers` / `click N` / `নম্বর দেখাও` / `২ নম্বর ক্লিক করো`)** — Local zero-LLM control labeling and deterministic clicking.
- **Multi-Monitor & Follow Active Display** — Enumerate monitors (`--list-monitors`), pin a display, or automatically follow the active foreground window.

### 2. First-Class Bangladeshi Bengali (`বাংলা`) & Banglish Support
- Understands natural Dhaka & regional Bangladeshi Bengali speech and mixed **Banglish** with embedded English technical terms — no English translation needed:
  - `"আমার কম্পিউটারে Chrome ওপেন করো।"` → opens Chrome immediately (0 cloud API calls!)
  - `"এই ফাইলটা Downloads folder-এ move করে দাও।"` → plans and executes with safety checks
  - `"আমার screen দেখে বলো কী সমস্যা হয়েছে।"` → analyzes your screen and replies in natural Bengali
  - `"আগের কাজটা আবার করো।"` → replays your previous task cleanly
- **Bangla-Aware Speech Pipeline**: Whisper initial-prompt seeded with Bangladeshi Bengali + English tech vocabulary, offline GGML presets (`protiddhoni-bangla-whisper-medium-ggml`, `bangla-asr-whisper-medium`, `whisper-large-v3-turbo`), user correction learning, and automatic **`bn-BD` Bengali TTS**.
- **Full Bilingual UI (`English` / `বাংলা`)**: Instant 1-click toggle across Command Bar, Settings, Onboarding, History, Dashboard, and Notifications, using native Windows **`Nirmala.ttf`** (macOS `KohinoorBangla.ttc`) for crisp, zero-tofu Bengali rendering.

### 3. Multi-Provider AI & Air-Gapped Local-Only Privacy
- **Cloud Providers**: OpenAI, Anthropic Claude, Google Gemini (`norm1000` + auto thinking-config fallback), OpenRouter, Custom OpenAI-compatible endpoints.
- **Local Models**: Ollama (full model discovery + `OLLAMA_API_KEY` + Qwen XML retry), LM Studio, vLLM, and an **Offline Demo** assistant that works out of the box with zero keys.
- **Master Air-Gapped Local-Only Mode**: Atomically forces local planner, offline safety decider, local loopback Whisper, and system TTS — hard-blocking ALL non-loopback network egress (eliminating Freefall `#1220`).
- **Windows DPAPI Secret Vault**: Encrypts API keys bound to your Windows user account (`CryptProtectData`); keys are never echoed or logged.
- **Cross-Platform Password Pixel Redaction**: Masks `IsPassword` UIA rectangles in RGB pixels *before* JPEG encoding.

### 4. Bidirectional MCP (Server + External Client)
- **DriveSky MCP Server (`drivesky --mcp`)**: Exposes 9 tools (`drivesky_observe`, `drivesky_run_task`, `drivesky_task_status`, `drivesky_tasks`, `drivesky_act`, `drivesky_point`, `drivesky_decide`, `drivesky_stop`, `drivesky_set_mode`) over `stdio` or loopback Streamable HTTP with `>=32`-char constant-time Bearer auth, persistent UUID task IDs, and explicit `needs_user_input` status.
- **External MCP Client**: Connects to external stdio & Streamable HTTP MCP servers, gates every tool call through `SafetyGate`, and fences all tool outputs against prompt injection.

### 5. Self-Improvement, Brain Development Agent & Controlled Self-Development
- **Self-Improvement Engine**: Learns from user corrections (including Bangla/Banglish ASR vocabulary), remembers approved preferences, caches frequent workflows locally, records mistake avoidance hints, reduces redundant API calls, and lets you inspect, pause, or delete all learning data at any time.
- **Brain Development Agent**: Evaluates DriveSky intelligence (IQ/reliability score, weaknesses, ranked proposals), benchmarks configured providers, routes tasks by complexity, and sandbox-tests proposals before user approval.
- **Controlled Self-Development Pipeline**: Automatically detects recurring bug patterns, prepares isolated `selfdev/*` git branches, runs automated `cargo test`/`clippy` + security reviews, compares baseline vs. candidate performance, maintains version history, and supports clean rollback. **Never modifies production code or installs software without explicit user permission.**

---

## Quick Start

### Run Native GUI
```powershell
cargo run --release --bin drivesky
```

### CLI Modes
```powershell
# Run a task in safe Dry-run mode (English or Bangla)
drivesky --text "আমার কম্পিউটারে Chrome ওপেন করো।" --mode dry-run

# List visible desktop & UWP apps with friendly names
drivesky --list-apps

# List all connected monitors & DPI scales
drivesky --list-monitors

# Run system preflight diagnostics (OS, monitors, mics, Bangla font, local AI)
drivesky --doctor

# Run Brain Development Agent evaluation & provider benchmarks
drivesky --benchmark

# Start DriveSky MCP server (stdio or authenticated loopback HTTP)
drivesky --mcp
drivesky --mcp --http --port 8766
```

### Build Windows Portable Package & MSI Installer
```powershell
# Portable single-binary ZIP (no admin rights required)
.\packaging\windows\build-portable.ps1 -Version 0.1.0

# Windows x64 MSI installer (requires WiX Toolset v5 / dotnet)
.\packaging\windows\build-msi.ps1 -Version 0.1.0
```

### Build macOS Apple Silicon DMG
```bash
bash packaging/macos/build-dmg.sh 0.1.0 aarch64-apple-darwin
```

---

## Documentation & Research
- [ARCHITECTURE.md](ARCHITECTURE.md) — 9-crate Rust workspace architecture & data flow
- [SECURITY.md](SECURITY.md) — Threat model, 4-layer fail-closed safety gate, privacy guarantees
- [docs/RESEARCH_REPORT.md](docs/RESEARCH_REPORT.md) — Freefall GitHub issue & community research
- [docs/OPENSKY_AND_BANGLA_RESEARCH.md](docs/OPENSKY_AND_BANGLA_RESEARCH.md) — Opensky comparison & Bangladeshi Bengali speech strategy
- [packaging/cloudflare/README.md](packaging/cloudflare/README.md) — Optional future Cloudflare release-manifest template (not deployed automatically)

---

## License & Attribution

DriveSky is licensed under the **MIT License** — see [LICENSE](LICENSE) and [NOTICE.md](NOTICE.md).
Built with gratitude and full MIT attribution to **[Freefall](https://github.com/walidboulanouar/freefall)** (`Copyright (c) 2026 Freefall contributors`) and **[Opensky](https://github.com/saadkamal/opensky)** (`Copyright (c) 2026 Saad Kamal and Opensky contributors`).
