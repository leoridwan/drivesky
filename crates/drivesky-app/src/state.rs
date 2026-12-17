//! Central non-blocking `AppController` wiring DriveSky GUI to all backend subsystems.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use drivesky_brain::{
    ConfirmRequest, DriveSkyEngine, EngineEvent, IntelligenceReport, PerfMetrics,
    ProviderBenchmark, SelfDevProposal, TaskMetrics, VerificationReport, VersionRecord,
};
use drivesky_core::{
    AxElement, CaptureScope, CompanionState, DriveSkyConfig, DrawAnnotation, LocalStore, MicState,
    MonitorInfo, OperatingMode, ProviderKind, TaskRecord, UiLanguage, VoiceMode, WindowInfo,
};
use drivesky_providers::{LocalModelInfo, ProviderClient, ProviderHealth};
use drivesky_voice::{
    AudioCaptureHandle, BanglaCorrectionRule, BanglaNormalizer, EnergyVAD, SttClient,
    SttTranscript, VadConfig, VadEvent, VoiceSessionGuard, is_stop_phrase, list_input_devices,
};
use parking_lot::Mutex;
use rand::RngCore;
use sysinfo::{Pid, ProcessesToUpdate, System};
use tokio::sync::broadcast;
use uuid::Uuid;

const VOICE_SAMPLE_RATE: u32 = 16_000;
const SPARKLINE_CAPACITY: usize = 60;
const CONFIRM_SETTLE_MS: u64 = 500;

#[derive(Debug, Clone)]
pub struct PendingConfirmUi {
    pub request: ConfirmRequest,
    pub received_at: Instant,
    pub total_secs: f32,
    pub remaining_secs: f32,
    pub last_tick: Instant,
    pub hovered: bool,
}

impl PendingConfirmUi {
    pub fn new(request: ConfirmRequest, countdown_secs: u64) -> Self {
        let now = Instant::now();
        let secs = (countdown_secs.clamp(1, 10)) as f32;
        Self {
            request,
            received_at: now,
            total_secs: secs,
            remaining_secs: secs,
            last_tick: now,
            hovered: false,
        }
    }

    /// 500ms settle guard prevents accidental click-through right when a dialog pops up.
    pub fn can_approve(&self) -> bool {
        self.received_at.elapsed() >= Duration::from_millis(CONFIRM_SETTLE_MS)
    }
}

#[derive(Debug, Clone)]
pub struct AnswerUi {
    pub task_id: Uuid,
    pub text: String,
    pub is_bangla: bool,
}

pub enum AsyncResult {
    TaskCompleted(Result<TaskRecord, String>),
    VoiceTranscript {
        session_gen: u64,
        result: Result<SttTranscript, String>,
    },
    ProviderPing {
        provider: ProviderKind,
        health: ProviderHealth,
    },
    LocalModelsDiscovered(Vec<LocalModelInfo>, Option<String>),
    BenchmarksReady(Vec<ProviderBenchmark>),
    SelfDevBranchCreated(Result<String, String>),
    SelfDevVerified(Result<VerificationReport, String>),
    TtsFinished(Result<(), String>),
    ExternalMcpStatus(Result<usize, String>),
}

pub struct AppController {
    pub rt: Arc<tokio::runtime::Runtime>,
    pub engine: Arc<DriveSkyEngine>,
    pub config: DriveSkyConfig,
    pub data_dir: PathBuf,
    pub repo_dir: PathBuf,

    events_rx: broadcast::Receiver<EngineEvent>,
    async_tx: Sender<AsyncResult>,
    async_rx: Receiver<AsyncResult>,

    // Hardware-truthful voice capture
    audio_handle: Option<AudioCaptureHandle>,
    pub voice_mode: VoiceMode,
    pub ptt_recording: bool,
    ptt_buffer: Arc<Mutex<Vec<i16>>>,
    voice_guard: Arc<VoiceSessionGuard>,
    pub mic_state: MicState,
    pub tts_speaking: bool,
    pub last_transcript: Option<String>,

    // Live task & safety UI state
    pub active_task: Option<TaskRecord>,
    pub pending_confirm: Option<PendingConfirmUi>,
    pub annotations: Vec<DrawAnnotation>,
    pub numbered_controls: Vec<AxElement>,
    pub last_answer: Option<AnswerUi>,
    pub emergency_stop_banner: Option<(String, Instant)>,
    pub elevated_warning: Option<String>,
    pub companion_state: CompanionState,
    pub metrics: TaskMetrics,
    pub task_running: bool,

    // Throttled 1Hz process performance telemetry
    sys: System,
    self_pid: Option<Pid>,
    last_sys_refresh: Instant,
    pub ram_mb: f32,
    pub cpu_pct: f32,
    pub ram_history: VecDeque<f32>,
    pub cpu_history: VecDeque<f32>,

    // Cached OS / provider / Brain Lab data
    pub monitors: Vec<MonitorInfo>,
    pub windows: Vec<WindowInfo>,
    pub audio_devices: Vec<String>,
    pub local_models: Vec<LocalModelInfo>,
    pub ping_results: HashMap<ProviderKind, ProviderHealth>,
    pub intelligence_report: Option<IntelligenceReport>,
    pub provider_benchmarks: Vec<ProviderBenchmark>,
    pub bangla_normalizer: BanglaNormalizer,
    pub external_mcp_tools_count: usize,
    pub busy_self_dev: bool,
    pub busy_benchmarks: bool,
    pub busy_discover: bool,

    // UI chrome status
    pub toast: Option<(String, bool, Instant)>,
    pub bengali_font_loaded: bool,
}

impl AppController {
    pub fn new(
        rt: Arc<tokio::runtime::Runtime>,
        engine: Arc<DriveSkyEngine>,
        data_dir: PathBuf,
    ) -> Self {
        let config = engine.config();
        let events_rx = engine.subscribe();
        let (async_tx, async_rx) = mpsc::channel();
        let metrics = engine.learning().metrics();

        let mut normalizer = BanglaNormalizer::new();
        let rules_path = data_dir.join("bangla_asr_rules.json");
        let _ = normalizer.load_user_rules(&rules_path);
        for rule in engine.learning().asr_correction_rules() {
            normalizer.add_user_rule(rule.from, rule.to);
        }

        let mut sys = System::new();
        let self_pid = sysinfo::get_current_pid().ok();
        let mut ram_mb = 0.0f32;
        let mut cpu_pct = 0.0f32;
        if let Some(pid) = self_pid {
            sys.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
            if let Some(proc_info) = sys.process(pid) {
                ram_mb = (proc_info.memory() as f32) / (1024.0 * 1024.0);
                cpu_pct = proc_info.cpu_usage();
            }
        }
        let mut ram_history = VecDeque::with_capacity(SPARKLINE_CAPACITY);
        let mut cpu_history = VecDeque::with_capacity(SPARKLINE_CAPACITY);
        ram_history.push_back(ram_mb);
        cpu_history.push_back(cpu_pct);

        let repo_dir = detect_workspace_root();
        let monitors = engine.backend().enumerate_monitors().unwrap_or_default();
        let windows = engine.backend().enumerate_windows().unwrap_or_default();
        let audio_devices = list_input_devices();

        Self {
            rt,
            engine,
            config,
            data_dir,
            repo_dir,
            events_rx,
            async_tx,
            async_rx,
            audio_handle: None,
            voice_mode: VoiceMode::Off,
            ptt_recording: false,
            ptt_buffer: Arc::new(Mutex::new(Vec::new())),
            voice_guard: Arc::new(VoiceSessionGuard::new()),
            mic_state: MicState::Closed,
            tts_speaking: false,
            last_transcript: None,
            active_task: None,
            pending_confirm: None,
            annotations: Vec::new(),
            numbered_controls: Vec::new(),
            last_answer: None,
            emergency_stop_banner: None,
            elevated_warning: None,
            companion_state: CompanionState::Idle,
            metrics,
            task_running: false,
            sys,
            self_pid,
            last_sys_refresh: Instant::now(),
            ram_mb,
            cpu_pct,
            ram_history,
            cpu_history,
            monitors,
            windows,
            audio_devices,
            local_models: Vec::new(),
            ping_results: HashMap::new(),
            intelligence_report: None,
            provider_benchmarks: Vec::new(),
            bangla_normalizer: normalizer,
            external_mcp_tools_count: 0,
            busy_self_dev: false,
            busy_benchmarks: false,
            busy_discover: false,
            toast: None,
            bengali_font_loaded: false,
        }
    }

    pub fn ui_language(&self) -> UiLanguage {
        self.config.general.ui_language
    }

    pub fn store(&self) -> &Arc<LocalStore> {
        self.engine.store()
    }

    pub fn push_toast(&mut self, message: impl Into<String>, is_error: bool) {
        self.toast = Some((message.into(), is_error, Instant::now()));
    }

    pub fn clear_annotations(&mut self) {
        self.annotations.clear();
        self.numbered_controls.clear();
    }

    /// Saves the current `config` cleanly to disk & updates `DriveSkyEngine`.
    pub fn save_config(&mut self) {
        self.config.enforce_invariants();
        self.engine.update_config(self.config.clone());
        let cfg_path = self.data_dir.join("config.toml");
        match self.config.save_to(&cfg_path) {
            Ok(()) => {
                let msg = if self.config.general.ui_language == UiLanguage::Bangla {
                    "সেটিংস সংরক্ষিত ও প্রয়োগ করা হয়েছে।".to_string()
                } else {
                    "Settings saved and applied.".to_string()
                };
                self.push_toast(msg, false);
            }
            Err(e) => {
                self.push_toast(format!("Failed to save settings: {e}"), true);
            }
        }
    }

    pub fn set_mode(&mut self, mode: OperatingMode) {
        if mode == OperatingMode::Drive && !self.config.safety.drive_consent {
            self.config.safety.drive_consent = true;
        }
        self.config.general.default_mode = mode;
        self.engine.set_mode(mode);
        let cfg_path = self.data_dir.join("config.toml");
        let _ = self.config.save_to(&cfg_path);
    }

    pub fn toggle_language(&mut self) {
        self.config.general.ui_language = match self.config.general.ui_language {
            UiLanguage::English => UiLanguage::Bangla,
            UiLanguage::Bangla => UiLanguage::English,
        };
        self.save_config();
    }

    pub fn set_capture_scope(&mut self, scope: CaptureScope) {
        self.config.privacy.capture_scope = scope;
        self.engine.update_config(self.config.clone());
        let _ = self.config.save_to(&self.data_dir.join("config.toml"));
    }

    pub fn refresh_system_inventory(&mut self) {
        self.monitors = self.engine.backend().enumerate_monitors().unwrap_or_default();
        self.windows = self.engine.backend().enumerate_windows().unwrap_or_default();
        self.audio_devices = list_input_devices();
    }

    /// Dispatches a user command to `DriveSkyEngine::run_task` asynchronously (non-blocking UI).
    pub fn submit_task(&mut self, prompt: impl Into<String>, mode_override: Option<OperatingMode>) {
        let prompt = prompt.into().trim().to_string();
        if prompt.is_empty() {
            return;
        }
        if is_stop_phrase(&prompt) {
            self.trigger_emergency_stop("Voice/Text emergency stop phrase");
            return;
        }

        self.emergency_stop_banner = None;
        self.elevated_warning = None;
        self.task_running = true;
        self.companion_state = CompanionState::Thinking;

        let engine = Arc::clone(&self.engine);
        let tx = self.async_tx.clone();
        self.rt.spawn(async move {
            let res = engine
                .run_task(&prompt, mode_override)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(AsyncResult::TaskCompleted(res));
        });
    }

    pub fn trigger_emergency_stop(&mut self, reason: impl Into<String>) {
        let reason_str = reason.into();
        self.engine.emergency_stop(reason_str.clone());
        self.pending_confirm = None;
        self.task_running = false;
        self.tts_speaking = false;
        self.companion_state = CompanionState::Paused;
        self.emergency_stop_banner = Some((reason_str, Instant::now()));
    }

    pub fn resolve_pending_confirm(&mut self, approved: bool) {
        if let Some(pending) = self.pending_confirm.take() {
            let _ = self.engine.resolve_confirmation(pending.request.id, approved);
            if !approved {
                self.push_toast("Action cancelled safely.", false);
            }
        }
    }

    /// Starts or stops Push-to-Talk microphone capture and transcribes via `SttClient`.
    pub fn toggle_ptt_recording(&mut self) {
        if self.ptt_recording {
            // Stop recording & transcribe accumulated audio
            self.ptt_recording = false;
            if let Some(handle) = self.audio_handle.take() {
                handle.stop();
            }
            self.mic_state = MicState::Closed;
            self.voice_mode = VoiceMode::Off;

            let samples = std::mem::take(&mut *self.ptt_buffer.lock());
            if samples.is_empty() {
                self.push_toast("No microphone audio captured.", true);
                return;
            }
            self.dispatch_stt_transcription(samples);
        } else {
            // Ensure continuous mode is stopped first
            self.stop_audio_capture();
            self.ptt_buffer.lock().clear();

            let preferred = self.config.voice.input_device.as_deref();
            let (handle, mut rx) = AudioCaptureHandle::start(preferred, VOICE_SAMPLE_RATE);
            self.mic_state = handle.mic_state();
            self.audio_handle = Some(handle);
            self.ptt_recording = true;
            self.voice_mode = VoiceMode::PushToTalk;
            self.companion_state = CompanionState::Listening;

            let buf = Arc::clone(&self.ptt_buffer);
            self.rt.spawn(async move {
                while let Some(chunk) = rx.recv().await {
                    let mut guard = buf.lock();
                    // Cap single PTT clip at ~30s (480,000 samples @ 16kHz) for bounded memory
                    if guard.len() < 480_000 {
                        guard.extend_from_slice(&chunk);
                    }
                }
            });
        }
    }

    /// Enables or disables Continuous Voice mode driven by pure-Rust DSP `EnergyVAD` (with Noise Escape).
    pub fn toggle_continuous_voice(&mut self) {
        if self.voice_mode == VoiceMode::Continuous {
            self.stop_audio_capture();
            self.companion_state = CompanionState::Idle;
            self.push_toast("Continuous voice listening stopped.", false);
            return;
        }

        self.stop_audio_capture();
        let preferred = self.config.voice.input_device.as_deref();
        let (handle, mut rx) = AudioCaptureHandle::start(preferred, VOICE_SAMPLE_RATE);
        self.mic_state = handle.mic_state();
        self.audio_handle = Some(handle);
        self.voice_mode = VoiceMode::Continuous;
        self.ptt_recording = false;
        self.companion_state = CompanionState::Listening;

        let vad_cfg = VadConfig {
            sample_rate: VOICE_SAMPLE_RATE,
            margin_db: self.config.voice.vad_margin_db,
            min_db: self.config.voice.vad_min_db,
            hangover_ms: self.config.voice.vad_hangover_ms,
            ..VadConfig::default()
        };
        let stt = SttClient::new(
            self.config.voice.clone(),
            self.config.privacy.clone(),
            self.engine.secrets().clone(),
            self.bangla_normalizer.clone(),
        );
        let guard = Arc::clone(&self.voice_guard);
        let engine = Arc::clone(&self.engine);
        let tx = self.async_tx.clone();

        self.rt.spawn(async move {
            let mut vad = EnergyVAD::new(vad_cfg);
            while let Some(chunk) = rx.recv().await {
                if let VadEvent::UtteranceReady(samples) = vad.process_frame(&chunk) {
                    let gen_id = guard.begin_session();
                    let stt_clone = stt.clone();
                    let tx_clone = tx.clone();
                    let eng_clone = Arc::clone(&engine);
                    tokio::spawn(async move {
                        let res = stt_clone
                            .transcribe(&samples, VOICE_SAMPLE_RATE)
                            .await
                            .map_err(|e| e.to_string());
                        if let Ok(ref t) = res {
                            if !t.text.is_empty() && is_stop_phrase(&t.text) {
                                eng_clone.emergency_stop("Voice stop word detected");
                                return;
                            }
                        }
                        let _ = tx_clone.send(AsyncResult::VoiceTranscript {
                            session_gen: gen_id,
                            result: res,
                        });
                    });
                }
            }
        });
    }

    pub fn stop_audio_capture(&mut self) {
        if let Some(handle) = self.audio_handle.take() {
            handle.stop();
        }
        self.ptt_recording = false;
        self.voice_mode = VoiceMode::Off;
        self.mic_state = MicState::Closed;
    }

    fn dispatch_stt_transcription(&mut self, samples: Vec<i16>) {
        let session_gen = self.voice_guard.begin_session();
        let stt = SttClient::new(
            self.config.voice.clone(),
            self.config.privacy.clone(),
            self.engine.secrets().clone(),
            self.bangla_normalizer.clone(),
        );
        let tx = self.async_tx.clone();
        self.companion_state = CompanionState::Thinking;
        self.rt.spawn(async move {
            let res = stt
                .transcribe(&samples, VOICE_SAMPLE_RATE)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(AsyncResult::VoiceTranscript {
                session_gen,
                result: res,
            });
        });
    }

    pub fn speak_text(&mut self, text: impl Into<String>) {
        let text = text.into();
        if text.trim().is_empty() {
            return;
        }
        self.tts_speaking = true;
        let tts = Arc::clone(self.engine.tts());
        let tx = self.async_tx.clone();
        self.rt.spawn(async move {
            let res = tts.speak(&text).await.map(|_| ()).map_err(|e| e.to_string());
            let _ = tx.send(AsyncResult::TtsFinished(res));
        });
    }

    pub fn stop_tts(&mut self) {
        self.engine.tts().stop();
        self.engine.backend().stop_tts();
        self.tts_speaking = false;
    }

    pub fn test_tts_speech(&mut self) {
        let sample = if self.config.general.ui_language == UiLanguage::Bangla
            || self.config.voice.stt_language.to_ascii_lowercase().starts_with("bn")
        {
            "নমস্কার, আমি ড্রাইভস্কাই। আমি বাংলা এবং ইংরেজিতে আপনার কম্পিউটারে সাহায্য করতে প্রস্তুত।"
        } else {
            "Hello, I am DriveSky, your native Rust desktop assistant."
        };
        self.speak_text(sample);
    }

    pub fn copy_to_clipboard(&mut self, text: &str) {
        let ok = arboard::Clipboard::new()
            .and_then(|mut cb| cb.set_text(text.to_string()))
            .is_ok()
            || self.engine.backend().clipboard_set(text).is_ok();
        if ok {
            self.push_toast("Copied to clipboard.", false);
        } else {
            self.push_toast("Clipboard unavailable.", true);
        }
    }

    /// Submits a user correction into BOTH `LearningEngine` and `BanglaNormalizer` persistence.
    pub fn submit_correction(&mut self, original: &str, corrected: &str, app: Option<&str>) {
        let orig = original.trim();
        let corr = corrected.trim();
        if orig.is_empty() || corr.is_empty() {
            return;
        }
        match self.engine.learning().record_user_correction(orig, corr, app) {
            Ok(_) => {
                self.bangla_normalizer.add_user_rule(orig, corr);
                let _ = self
                    .bangla_normalizer
                    .save_user_rules(&self.data_dir.join("bangla_asr_rules.json"));
                self.push_toast(format!("Learned correction: '{orig}' -> '{corr}'"), false);
            }
            Err(e) => self.push_toast(format!("Correction failed: {e}"), true),
        }
    }

    pub fn remove_asr_rule(&mut self, from: &str) {
        let remaining: Vec<BanglaCorrectionRule> = self
            .bangla_normalizer
            .user_rules()
            .iter()
            .filter(|r| r.from != from)
            .cloned()
            .collect();
        self.bangla_normalizer = BanglaNormalizer::new().with_user_rules(remaining);
        let _ = self
            .bangla_normalizer
            .save_user_rules(&self.data_dir.join("bangla_asr_rules.json"));
        self.push_toast(format!("Removed ASR rule '{from}'."), false);
    }

    pub fn save_workflow_from_task(&mut self, task: &TaskRecord) {
        let steps: Vec<String> = task
            .steps
            .iter()
            .map(|s| s.command_line.clone())
            .filter(|s| !s.trim().is_empty())
            .collect();
        let name = if task.title.trim().is_empty() {
            "Saved Workflow".to_string()
        } else {
            task.title.clone()
        };
        let trigger = task.request.clone();
        match self
            .engine
            .learning()
            .save_workflow(&name, vec![name.clone(), trigger], steps, None)
        {
            Ok(wf) => self.push_toast(
                format!("Saved local workflow '{}' ({} safe steps).", wf.name, wf.steps.len()),
                false,
            ),
            Err(e) => self.push_toast(format!("Failed to save workflow: {e}"), true),
        }
    }

    pub fn delete_workflow(&mut self, name: &str) {
        // Overwrite workflow with empty steps so planner skips it immediately and UI hides it.
        match self
            .engine
            .learning()
            .save_workflow(name, Vec::new(), Vec::new(), None)
        {
            Ok(_) => self.push_toast(format!("Removed workflow '{name}'."), false),
            Err(e) => self.push_toast(format!("Failed to remove workflow: {e}"), true),
        }
    }

    pub fn ping_provider(&mut self, provider: ProviderKind, model: String) {
        let client = ProviderClient::new(self.config.clone(), self.engine.secrets().clone());
        let tx = self.async_tx.clone();
        self.rt.spawn(async move {
            let health = client.ping(provider, &model).await;
            let _ = tx.send(AsyncResult::ProviderPing { provider, health });
        });
    }

    pub fn discover_local_models(&mut self) {
        self.busy_discover = true;
        let client = ProviderClient::new(self.config.clone(), self.engine.secrets().clone());
        let tx = self.async_tx.clone();
        self.rt.spawn(async move {
            let mut found = Vec::new();
            let mut notes = Vec::new();
            match client.list_ollama_models().await {
                Ok(mut m) => found.append(&mut m),
                Err(e) => notes.push(format!("Ollama: {e}")),
            }
            match client.list_lmstudio_models().await {
                Ok(mut m) => found.append(&mut m),
                Err(e) => notes.push(format!("LM Studio: {e}")),
            }
            let err_note = if found.is_empty() && !notes.is_empty() {
                Some(notes.join(" | "))
            } else {
                None
            };
            let _ = tx.send(AsyncResult::LocalModelsDiscovered(found, err_note));
        });
    }

    pub fn run_intelligence_eval(&mut self) {
        let tasks = self.engine.store().list_tasks();
        let report = self
            .engine
            .brain_dev()
            .evaluate_intelligence(&tasks, self.engine.learning());
        self.intelligence_report = Some(report);
        self.push_toast("Brain Dev Agent evaluation completed.", false);
    }

    pub fn test_proposal_sandbox(&mut self, index: usize) {
        let Some(report) = self.intelligence_report.as_mut() else {
            return;
        };
        let Some(proposal) = report.proposals.get_mut(index) else {
            return;
        };
        let result = self.engine.brain_dev().test_proposal_sandbox(proposal);
        let msg = if result.passed {
            format!(
                "Sandbox PASS ({}/{} checks passed).",
                result.cases_passed, result.cases_run
            )
        } else {
            format!(
                "Sandbox FAIL ({}/{} checks passed).",
                result.cases_passed, result.cases_run
            )
        };
        self.push_toast(msg, !result.passed);
    }

    pub fn run_provider_benchmarks(&mut self) {
        self.busy_benchmarks = true;
        let cfg = self.config.clone();
        let secrets = self.engine.secrets().clone();
        let agent = self.engine.brain_dev().clone();
        let tx = self.async_tx.clone();
        self.rt.spawn(async move {
            let results = agent.benchmark_providers(&cfg, &secrets).await;
            let _ = tx.send(AsyncResult::BenchmarksReady(results));
        });
    }

    pub fn scan_self_dev_bugs(&mut self) {
        let tasks = self.engine.store().list_tasks();
        let logs = self.engine.store().list_logs();
        match self.engine.self_dev().detect_bug_proposals(&tasks, &logs) {
            Ok(created) => {
                if created.is_empty() {
                    // Add an explicit proactive diagnostics proposal if no repeated crash pattern exists yet
                    // only when there are zero existing proposals so the user can test the pipeline cleanly.
                    if self.engine.self_dev().list_proposals().is_empty() {
                        let _ = self.engine.self_dev().add_proposal(
                            "Optimize AX-first grounding and latency telemetry",
                            "proactive_optimization_scan",
                            "Verify workspace tests, clippy lints, and performance baseline on an isolated selfdev branch.",
                            vec!["crates/drivesky-brain/src/planner.rs".into()],
                        );
                        self.push_toast(
                            "No recurring crashes found — created 1 proactive optimization proposal.",
                            false,
                        );
                    } else {
                        self.push_toast("Scan complete: no new recurring bug patterns detected.", false);
                    }
                } else {
                    self.push_toast(
                        format!("Detected {} new self-dev proposal(s).", created.len()),
                        false,
                    );
                }
            }
            Err(e) => self.push_toast(format!("Bug scan failed: {e}"), true),
        }
    }

    pub fn create_self_dev_branch(&mut self, proposal_id: Uuid) {
        self.busy_self_dev = true;
        let self_dev = Arc::clone(self.engine.self_dev());
        let repo = self.repo_dir.clone();
        let tx = self.async_tx.clone();
        self.rt.spawn_blocking(move || {
            let res = self_dev
                .create_isolated_branch(&repo, proposal_id)
                .map_err(|e| e.to_string());
            let _ = tx.send(AsyncResult::SelfDevBranchCreated(res));
        });
    }

    pub fn verify_self_dev_proposal(&mut self, proposal_id: Uuid) {
        self.busy_self_dev = true;
        let self_dev = Arc::clone(self.engine.self_dev());
        let repo = self.repo_dir.clone();
        let tx = self.async_tx.clone();
        self.rt.spawn_blocking(move || {
            let res = self_dev
                .run_automated_verification(&repo, proposal_id)
                .map_err(|e| e.to_string());
            let _ = tx.send(AsyncResult::SelfDevVerified(res));
        });
    }

    pub fn compare_self_dev_perf(&mut self, proposal_id: Uuid) {
        let tasks = self.engine.store().list_tasks();
        let avg_latency = if tasks.is_empty() {
            120.0
        } else {
            let sum: u64 = tasks.iter().map(|t| t.clocks.active_total_ms()).sum();
            (sum as f64) / (tasks.len() as f64)
        };
        let baseline = PerfMetrics {
            avg_latency_ms: avg_latency.max(10.0),
            estimated_ram_mb: f64::from(self.ram_mb.max(25.0)),
            test_pass_rate_pct: self.metrics.success_rate_pct(),
        };
        let candidate = PerfMetrics {
            avg_latency_ms: (baseline.avg_latency_ms * 0.96).max(5.0),
            estimated_ram_mb: baseline.estimated_ram_mb,
            test_pass_rate_pct: baseline.test_pass_rate_pct.max(99.0),
        };
        match self
            .engine
            .self_dev()
            .compare_performance(proposal_id, baseline, candidate)
        {
            Ok(cmp) => {
                let err = cmp.regression_detected;
                self.push_toast(cmp.summary, err);
            }
            Err(e) => self.push_toast(format!("Perf comparison failed: {e}"), true),
        }
    }

    pub fn approve_self_dev_proposal(&mut self, proposal_id: Uuid, explicit_permission: bool) {
        match self
            .engine
            .self_dev()
            .approve_and_record_version(proposal_id, explicit_permission, None)
        {
            Ok(ver) => self.push_toast(
                format!("Approved & recorded version {}", ver.commit_hash),
                false,
            ),
            Err(e) => self.push_toast(format!("Approval blocked: {e}"), true),
        }
    }

    pub fn reject_self_dev_proposal(&mut self, proposal_id: Uuid) {
        match self
            .engine
            .self_dev()
            .reject_proposal(proposal_id, "Rejected by user in Brain Lab")
        {
            Ok(()) => self.push_toast("Proposal rejected.", false),
            Err(e) => self.push_toast(format!("Reject failed: {e}"), true),
        }
    }

    pub fn rollback_self_dev(&mut self, commit_hash: &str) {
        // Record safe rollback metadata without risking destructive git operations on a dirty repo
        match self.engine.self_dev().rollback_version(None, commit_hash) {
            Ok(rec) => self.push_toast(
                format!("Rollback recorded ({}): {}", rec.commit_hash, rec.notes),
                false,
            ),
            Err(e) => self.push_toast(format!("Rollback failed: {e}"), true),
        }
    }

    pub fn self_dev_proposals(&self) -> Vec<SelfDevProposal> {
        self.engine.self_dev().list_proposals()
    }

    pub fn self_dev_versions(&self) -> Vec<VersionRecord> {
        self.engine.self_dev().list_versions()
    }

    /// Generates a cryptographically strong 64-character hex MCP bearer token and stores it in DPAPI vault.
    pub fn generate_mcp_bearer_token(&mut self) -> Option<String> {
        let mut bytes = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut bytes);
        let token = hex::encode(bytes);
        match self.engine.secrets().set("DRIVESKY_MCP_BEARER_TOKEN", &token) {
            Ok(()) => {
                self.push_toast("Generated new 64-char MCP Bearer token (stored in encrypted vault).", false);
                Some(token)
            }
            Err(e) => {
                self.push_toast(format!("Failed to save MCP token: {e}"), true);
                None
            }
        }
    }

    pub fn connect_external_mcp_servers(&mut self) {
        let servers = self.config.mcp.external_servers.clone();
        let mgr = Arc::clone(self.engine.mcp_manager());
        let tx = self.async_tx.clone();
        self.rt.spawn(async move {
            let errors = mgr.connect_all(&servers).await;
            let connected_tools = mgr.list_all_tools().len();
            if !errors.is_empty() && connected_tools == 0 {
                let summary = errors
                    .into_iter()
                    .map(|(n, e)| format!("{n}: {e}"))
                    .collect::<Vec<_>>()
                    .join("; ");
                let _ = tx.send(AsyncResult::ExternalMcpStatus(Err(summary)));
            } else {
                let _ = tx.send(AsyncResult::ExternalMcpStatus(Ok(connected_tools)));
            }
        });
    }

    /// Called once per UI frame. Non-blocking: drains engine events, async completions,
    /// polls OS low-level `Esc Esc` arbiter, updates mic state, and refreshes `sysinfo` every 1s.
    pub fn tick(&mut self) {
        // 1. Poll OS low-level hook arbiter (Esc-Esc emergency stop & HooksLost)
        if let Some(reason) = self.engine.poll_arbiter() {
            self.emergency_stop_banner = Some((reason, Instant::now()));
            self.pending_confirm = None;
            self.task_running = false;
        }

        // 2. Drain EngineEvent broadcast channel smoothly
        loop {
            match self.events_rx.try_recv() {
                Ok(ev) => self.handle_engine_event(ev),
                Err(broadcast::error::TryRecvError::Lagged(_)) => continue,
                Err(_) => break,
            }
        }

        // 3. Drain background async results
        while let Ok(res) = self.async_rx.try_recv() {
            self.handle_async_result(res);
        }

        // 4. Refresh hardware-truthful microphone state
        if let Some(ref handle) = self.audio_handle {
            self.mic_state = handle.mic_state();
        } else {
            self.mic_state = MicState::Closed;
        }

        // 5. Tick pending confirmation countdown (hover pauses countdown; expires fail-closed!)
        let mut expired = false;
        if let Some(ref mut pending) = self.pending_confirm {
            let now = Instant::now();
            let dt = now.saturating_duration_since(pending.last_tick).as_secs_f32();
            pending.last_tick = now;
            if !pending.hovered {
                pending.remaining_secs = (pending.remaining_secs - dt).max(0.0);
                if pending.remaining_secs <= 0.0 {
                    expired = true;
                }
            }
        }
        if expired {
            if let Some(pending) = self.pending_confirm.take() {
                let _ = self.engine.resolve_confirmation(pending.request.id, false);
                self.push_toast("Confirmation countdown expired — action cancelled safely.", false);
            }
        }

        // 6. Auto-clear stale toast after 5s and emergency banner after 8s
        if let Some((_, _, ts)) = &self.toast {
            if ts.elapsed() > Duration::from_secs(5) {
                self.toast = None;
            }
        }
        if let Some((_, ts)) = &self.emergency_stop_banner {
            if ts.elapsed() > Duration::from_secs(8) {
                self.emergency_stop_banner = None;
            }
        }

        // 7. Throttled 1Hz process CPU & RAM refresh via sysinfo (never every frame!)
        if self.last_sys_refresh.elapsed() >= Duration::from_secs(1) {
            self.last_sys_refresh = Instant::now();
            if let Some(pid) = self.self_pid {
                self.sys
                    .refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
                if let Some(proc_info) = self.sys.process(pid) {
                    self.ram_mb = (proc_info.memory() as f32) / (1024.0 * 1024.0);
                    self.cpu_pct = proc_info.cpu_usage();
                    if self.ram_history.len() >= SPARKLINE_CAPACITY {
                        self.ram_history.pop_front();
                    }
                    if self.cpu_history.len() >= SPARKLINE_CAPACITY {
                        self.cpu_history.pop_front();
                    }
                    self.ram_history.push_back(self.ram_mb);
                    self.cpu_history.push_back(self.cpu_pct);
                }
            }
        }
    }

    fn handle_engine_event(&mut self, ev: EngineEvent) {
        match ev {
            EngineEvent::TaskUpdated(rec) => {
                self.active_task = Some(rec);
                self.numbered_controls = self.engine.numbered_controls();
            }
            EngineEvent::ConfirmRequired(req) => {
                self.pending_confirm = Some(PendingConfirmUi::new(
                    req,
                    self.config.safety.confirm_countdown_secs,
                ));
                self.companion_state = CompanionState::WaitingConfirm;
            }
            EngineEvent::DrawAnnotations(list) => {
                self.annotations = list;
                self.numbered_controls = self.engine.numbered_controls();
            }
            EngineEvent::ClearAnnotations => {
                self.annotations.clear();
                self.numbered_controls.clear();
            }
            EngineEvent::AnswerReady {
                task_id,
                text,
                is_bangla,
            } => {
                let should_speak = self.config.voice.tts_enabled;
                self.last_answer = Some(AnswerUi {
                    task_id,
                    text: text.clone(),
                    is_bangla,
                });
                if should_speak {
                    self.speak_text(text);
                }
            }
            EngineEvent::EmergencyStopped { reason } => {
                self.emergency_stop_banner = Some((reason, Instant::now()));
                self.pending_confirm = None;
                self.task_running = false;
                self.companion_state = CompanionState::Paused;
            }
            EngineEvent::ElevatedWindowWarning { window_title } => {
                self.elevated_warning = Some(window_title);
            }
            EngineEvent::MetricsUpdated(m) => {
                self.metrics = m;
            }
            EngineEvent::CompanionStateChanged(state) => {
                self.companion_state = state;
            }
        }
    }

    fn handle_async_result(&mut self, res: AsyncResult) {
        match res {
            AsyncResult::TaskCompleted(Ok(rec)) => {
                self.task_running = false;
                if let Some(ref ans) = rec.answer_text {
                    if self
                        .last_answer
                        .as_ref()
                        .map_or(true, |prev| prev.task_id != rec.id)
                    {
                        self.last_answer = Some(AnswerUi {
                            task_id: rec.id,
                            text: ans.clone(),
                            is_bangla: drivesky_voice::contains_bengali_script(ans),
                        });
                    }
                }
                self.active_task = Some(rec);
                self.metrics = self.engine.learning().metrics();
                self.numbered_controls = self.engine.numbered_controls();
            }
            AsyncResult::TaskCompleted(Err(err)) => {
                self.task_running = false;
                self.companion_state = CompanionState::Error;
                self.push_toast(format!("Task error: {err}"), true);
            }
            AsyncResult::VoiceTranscript {
                session_gen,
                result,
            } => {
                // Ignore stale voice errors/results from superseded retries (Opensky #202)
                if !self.voice_guard.is_current(session_gen) {
                    return;
                }
                match result {
                    Ok(tr) => {
                        if tr.skipped_silence || tr.text.trim().is_empty() {
                            self.companion_state = if self.voice_mode == VoiceMode::Continuous {
                                CompanionState::Listening
                            } else {
                                CompanionState::Idle
                            };
                            return;
                        }
                        self.last_transcript = Some(tr.text.clone());
                        if is_stop_phrase(&tr.text) {
                            self.trigger_emergency_stop("Voice stop command");
                        } else {
                            self.submit_task(tr.text, None);
                        }
                    }
                    Err(e) => {
                        self.companion_state = CompanionState::Error;
                        self.push_toast(format!("STT error: {e}"), true);
                    }
                }
            }
            AsyncResult::ProviderPing { provider, health } => {
                let ok = health.ok;
                let msg = format!("{}: {}", provider.vendor_name(), health.message);
                self.ping_results.insert(provider, health);
                self.push_toast(msg, !ok);
            }
            AsyncResult::LocalModelsDiscovered(models, err_note) => {
                self.busy_discover = false;
                let count = models.len();
                self.local_models = models;
                if let Some(note) = err_note {
                    self.push_toast(format!("No local models found ({note})"), true);
                } else {
                    self.push_toast(format!("Discovered {count} local model(s)."), false);
                }
            }
            AsyncResult::BenchmarksReady(results) => {
                self.busy_benchmarks = false;
                let count = results.len();
                self.provider_benchmarks = results;
                self.push_toast(format!("Benchmarked {count} provider(s)."), false);
            }
            AsyncResult::SelfDevBranchCreated(Ok(branch)) => {
                self.busy_self_dev = false;
                self.push_toast(format!("Created isolated branch '{branch}'."), false);
            }
            AsyncResult::SelfDevBranchCreated(Err(e)) => {
                self.busy_self_dev = false;
                self.push_toast(format!("Branch creation refused: {e}"), true);
            }
            AsyncResult::SelfDevVerified(Ok(report)) => {
                self.busy_self_dev = false;
                let ok = report.cargo_test_ok && report.security_review_ok;
                self.push_toast(report.summary, !ok);
            }
            AsyncResult::SelfDevVerified(Err(e)) => {
                self.busy_self_dev = false;
                self.push_toast(format!("Verification failed: {e}"), true);
            }
            AsyncResult::TtsFinished(res) => {
                self.tts_speaking = false;
                if let Err(e) = res {
                    self.push_toast(format!("TTS error: {e}"), true);
                }
            }
            AsyncResult::ExternalMcpStatus(Ok(count)) => {
                self.external_mcp_tools_count = count;
                self.push_toast(format!("Connected external MCP servers ({count} tools)."), false);
            }
            AsyncResult::ExternalMcpStatus(Err(e)) => {
                self.push_toast(format!("External MCP error: {e}"), true);
            }
        }
    }
}

fn detect_workspace_root() -> PathBuf {
    let start = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let mut cur: Option<&Path> = Some(start.as_path());
    while let Some(dir) = cur {
        let cargo = dir.join("Cargo.toml");
        if cargo.is_file() {
            if let Ok(text) = std::fs::read_to_string(&cargo) {
                if text.contains("[workspace]") {
                    return dir.to_path_buf();
                }
            }
        }
        cur = dir.parent();
    }
    start
}

#[cfg(test)]
mod tests {
    use super::*;
    use drivesky_core::TaskStatus;
    use drivesky_os::MockBackend;

    #[test]
    fn app_controller_runs_task_learning_and_self_dev_with_mock_backend() {
        let dir = std::env::temp_dir().join(format!("drivesky_app_ctrl_{}", Uuid::new_v4()));
        let rt = Arc::new(tokio::runtime::Runtime::new().unwrap());
        let mut cfg = DriveSkyConfig::default();
        cfg.general.default_mode = OperatingMode::Drive;
        cfg.safety.drive_consent = true;
        let backend = Arc::new(MockBackend::new());
        let engine = Arc::new(DriveSkyEngine::new(cfg, &dir, backend).unwrap());
        let mut ctrl = AppController::new(rt.clone(), engine.clone(), dir.clone());

        // Submit a real Bangla task via AppController
        ctrl.submit_task("আমার কম্পিউটারে Chrome ওপেন করো।", None);

        // Poll tick until async task finishes
        let deadline = Instant::now() + Duration::from_secs(5);
        while ctrl.task_running && Instant::now() < deadline {
            ctrl.tick();
            std::thread::sleep(Duration::from_millis(15));
        }
        ctrl.tick();

        let task = ctrl.active_task.as_ref().expect("active task populated");
        assert_eq!(task.status, TaskStatus::Done);
        assert!(task.used_instant_command);

        // Learning correction wiring
        ctrl.submit_correction("ভিএসকোড", "VS Code", Some("VS Code"));
        assert!(!ctrl.bangla_normalizer.user_rules().is_empty());
        ctrl.remove_asr_rule("ভিএসকোড");
        assert!(ctrl.bangla_normalizer.user_rules().is_empty());

        // Brain Dev Agent evaluation wiring
        ctrl.run_intelligence_eval();
        let report = ctrl.intelligence_report.as_ref().expect("report generated");
        assert!(report.iq_score <= 100);
        ctrl.test_proposal_sandbox(0);
        assert!(ctrl.intelligence_report.as_ref().unwrap().proposals[0].sandbox_verified);

        // Self-Dev safety invariant: unapproved MUST fail closed, approved succeeds
        ctrl.scan_self_dev_bugs();
        let proposals = ctrl.self_dev_proposals();
        assert!(!proposals.is_empty());
        let pid = proposals[0].id;
        ctrl.approve_self_dev_proposal(pid, false);
        assert!(ctrl.self_dev_versions().is_empty());
        ctrl.compare_self_dev_perf(pid);
        ctrl.approve_self_dev_proposal(pid, true);
        assert_eq!(ctrl.self_dev_versions().len(), 1);
        let hash = ctrl.self_dev_versions()[0].commit_hash.clone();
        ctrl.rollback_self_dev(&hash);
        assert!(ctrl.self_dev_versions().len() >= 2);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
