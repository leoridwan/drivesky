# OpenSky Comparison & Bangladeshi Bengali (বাংলা) Research Report

## 1. Freefall vs. Opensky vs. DriveSky Architecture Comparison

| Capability | Freefall (`walidboulanouar/freefall`) | Opensky (`saadkamal/opensky`) | DriveSky (Native Rust) |
|---|---|---|---|
| **Core Runtime** | Swift (macOS) + Python Brain + Rust CLI (Win/Linux) | JavaScript / Electron desktop app | **100% Single-Binary Native Rust** (zero Python, zero Node/Electron) |
| **Windows GUI** | None (CLI + `freefall.cmd` only; Drive mode blocked) | Electron bar (heavy RAM, Smart App Control warnings `#157`, slow `#154`) | **Native hardware-accelerated Rust GUI** (~30MB RAM, <150ms launch) |
| **Brain Connection** | Separate Python server on port `8765` (Docker collision `#1048`, refused `#1213`) | In-app JS runtime (local Whisper/Ollama stuck in listening `#161`) | **In-process Rust Brain** (zero port conflicts, hardware-truthful `MicState`) |
| **Execution Modes** | Dry-run, Background, Drive, Guide (macOS) | Point, Click, Type, Local Workflows, `show numbers` | **All 4 Freefall Modes + OpenSky `show numbers` + Local-First Control Match** |
| **Safety Gate** | 4-layer gate (several PowerShell/disk bypasses `#1300-#1304`) | Focus-change approval guard (`#193`), click neighborhood check (`#166`), retry loop block (`#165`) | **Combined 4-Layer Fail-Closed Rust Gate (all bypasses fixed) + OpenSky Focus/Neighborhood/Retry Guards + Windows `IsPassword` Pixel Blackout** |
| **Local-Only Privacy** | Env-var key leak sent screenshots to OpenAI (`#1220`) | Ollama + local Whisper (only scanned first 4 models `#201`) | **Atomic Air-Gapped Local-Only Mode** + full Ollama/LM Studio model discovery |
| **MCP Integration** | MCP Server only | Limited | **Bidirectional MCP** (MCP Server with UUID task IDs & `NeedsUserInput` + External MCP Client) |
| **Bangla / Banglish** | Issue `#1063` requested, minimal support | Docs translated to `bn.md`; UI only EN/KO/ZH | **First-class Bangladeshi Bengali (`bn-BD`) + Banglish** (instant commands, Whisper tech-vocab prompt, correction learning, `bn-BD` TTS, full Bangla UI with `Nirmala UI` font) |
| **Self-Improvement** | Flat `memory.json` + basic private routines | Manual saved workflows | **Self-Improvement Engine + Dedicated Brain Development Agent + Permission-Gated Controlled Self-Development Pipeline** |

---

## 2. Key OpenSky Issues Addressed in DriveSky

1. **#45 / #193 / #204 (Focus Change During Approval)**: DriveSky records the foreground window handle when confirmation opens and cancels execution if focus changes before approval completes.
2. **#166 (False Progress From Clock/Video)**: DriveSky compares local 33×33 pixel patches around the action coordinate rather than whole-screen hashes.
3. **#165 (Coordinate Rounding Retry Loops)**: DriveSky detects repeated clicks within ±8px of an unchanged target and breaks out of the loop automatically.
4. **#161 (Stuck in Listening Mode Locally)**: DriveSky decouples `MicState::Capturing` from planner state, runs adaptive EnergyVAD + Noise Escape, and uses generation IDs (`#202`) so stale errors never overwrite a fresh voice retry.
5. **#162 (Windows App Not Found)**: DriveSky searches running UWP/Win32 windows (`ApplicationFrameHost` -> `CoreWindow`), Start Menu `.lnk` shortcuts, Windows `App Paths`, and friendly aliases (English & Bengali app names!).
6. **#163 (Custom OpenAI-Compatible Endpoints)**: First-class custom Base URL + API key support with HTTPS/loopback validation.
7. **#167 (Multi-Monitor Active Display)**: DriveSky supports both manual monitor pinning AND **Follow Active Window's Display**.
8. **#194 / #205 (Self-Window AX Crash)**: DriveSky skips its own PID/HWND during all UIA/AX queries.
9. **#199 (Workflow Listing Triggers Screen Share)**: Managing/listing/saving/deleting workflows is 100% local and never touches screen capture.
10. **#201 (Ollama Model Discovery Truncation)**: Scans all locally installed Ollama & LM Studio models without truncating at 4.

---

## 3. Bangladeshi Bengali (বাংলা / Banglish) Voice & Localization Strategy

### Natural Speech & Code-Switching Support
- **Accent & Dialect Coverage**: Recognizes Dhaka colloquialisms and regional Bangladeshi phrasing (e.g., `ওপেন করো`, `খোলো`, `করে দাও`, `move করে দাও`, `দেখে বলো`, `আবার করো`, `নিচে নামো`, `উপরে যাও`, `নতুন ট্যাব`, `পেছনে যাও`, `রিফ্রেশ করো`, `বন্ধ করো`, `সেভ করো`).
- **Banglish & Embedded Tech Vocabulary**: Seeds Whisper `initial_prompt` with Bengali-English computing terms (`Chrome, Edge, VS Code, Downloads, Desktop, Terminal, Notepad, Calculator, Explorer, DriveSky, screen, folder, file, move, open, close, scroll, click, tab, copy, paste, undo`).
- **Continuous Correction Learning**: Users can correct misrecognized Bengali/Banglish words (e.g., `"ক্রম"` -> `"Chrome"`, `"ডাউনলোড ফোল্ডার"` -> `"Downloads folder"`), persisted locally in `drivesky-brain` and applied before command matching.
- **Offline Bengali ASR Presets**: Built-in presets for `whisper.cpp` / `faster-whisper` loopback server using Bangladeshi fine-tuned checkpoints (`Arefxp/protiddhoni-bangla-whisper-medium-ggml`, `OmiKhan/bangla-asr-whisper-medium`) or `whisper-large-v3-turbo` (`language: "bn"`).
- **Natural Bengali TTS**: Selects installed Windows `bn-BD` / `Bengali` SAPI/OneCore voices automatically when replying in Bengali, with seamless fallback to OpenAI multilingual streaming TTS (`gpt-4o-mini-tts`) or system voice.
- **Zero-Tofu Native Bengali UI**: Loads Windows `C:\Windows\Fonts\Nirmala.ttf` (macOS `KohinoorBangla.ttc`) into `egui` font definitions at startup and provides full 1-click **English / বাংলা** localization across Command Bar, Settings, Onboarding, Mode descriptions, Safety Confirmations, and Notifications.
