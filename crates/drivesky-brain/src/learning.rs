//! Self-Improvement Learning Engine (`LearningEngine`).
//!
//! 100% local persistence in `{data_dir}/learning.json`:
//! - Fully inspectable (`inspect_all`), pauseable (`set_paused`), and deletable (`delete_all_learning_data`).
//! - Learns user ASR/intent corrections (feeding Bangladeshi Bengali & Banglish vocabulary automatically).
//! - Caches safe, sanitized repeated workflows (zero raw passwords, zero brittle raw click coordinates).
//! - Tracks repeated mistake patterns per app to inject avoidance hints into future prompts.
//! - Computes live efficiency metrics (success rate, instant-command hit rate, API calls & USD saved).
//! - Auto-suggests reusable workflows when a user repeats similar tasks >= 3 times.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::Result;
use chrono::{DateTime, Utc};
use drivesky_core::{TaskRecord, TaskStatus};
use drivesky_safety::{fence_untrusted, redact_secrets};
use drivesky_voice::{BanglaCorrectionRule, is_bangla_intent};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const ESTIMATED_AVG_CLOUD_CALL_USD: f64 = 0.008;
const MAX_CORRECTIONS: usize = 300;
const MAX_WORKFLOWS: usize = 100;
const MAX_MISTAKES: usize = 150;
const MAX_SUGGESTIONS: usize = 50;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserCorrection {
    pub id: Uuid,
    pub timestamp: DateTime<Utc>,
    pub original_text: String,
    pub corrected_text: String,
    pub context_app: Option<String>,
    pub is_bangla: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LearnedWorkflow {
    pub id: Uuid,
    pub name: String,
    pub trigger_phrases: Vec<String>,
    /// Safe normalized DSL steps (secrets redacted, raw coordinates stripped).
    pub steps: Vec<String>,
    pub app_context: Option<String>,
    pub success_count: u32,
    pub created_at: DateTime<Utc>,
    pub last_used_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MistakePattern {
    pub id: Uuid,
    pub app_or_scope: String,
    pub error_signature: String,
    pub occurrences: u32,
    pub avoidance_hint: String,
    pub last_seen: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProviderPerfStat {
    pub provider: String,
    pub calls: u64,
    pub successes: u64,
    pub failures: u64,
    pub total_latency_ms: u64,
    pub total_cost_usd: f64,
}

impl ProviderPerfStat {
    pub fn avg_latency_ms(&self) -> f64 {
        if self.calls == 0 {
            0.0
        } else {
            (self.total_latency_ms as f64) / (self.calls as f64)
        }
    }

    pub fn success_rate_pct(&self) -> f64 {
        if self.calls == 0 {
            100.0
        } else {
            (self.successes as f64) * 100.0 / (self.calls as f64)
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TaskMetrics {
    pub total_tasks: u64,
    pub succeeded_tasks: u64,
    pub failed_tasks: u64,
    pub stopped_tasks: u64,
    pub instant_command_hits: u64,
    pub cached_workflow_hits: u64,
    pub total_api_calls_saved: u64,
    pub total_usd_saved: f64,
    pub total_usd_spent: f64,
    pub provider_stats: HashMap<String, ProviderPerfStat>,
}

impl TaskMetrics {
    pub fn success_rate_pct(&self) -> f64 {
        if self.total_tasks == 0 {
            100.0
        } else {
            (self.succeeded_tasks as f64) * 100.0 / (self.total_tasks as f64)
        }
    }

    pub fn failure_rate_pct(&self) -> f64 {
        if self.total_tasks == 0 {
            0.0
        } else {
            (self.failed_tasks as f64) * 100.0 / (self.total_tasks as f64)
        }
    }

    pub fn instant_hit_rate_pct(&self) -> f64 {
        if self.total_tasks == 0 {
            0.0
        } else {
            (self.instant_command_hits as f64) * 100.0 / (self.total_tasks as f64)
        }
    }

    pub fn cached_workflow_hit_rate_pct(&self) -> f64 {
        if self.total_tasks == 0 {
            0.0
        } else {
            (self.cached_workflow_hits as f64) * 100.0 / (self.total_tasks as f64)
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeatureSuggestion {
    pub id: Uuid,
    pub title: String,
    pub description: String,
    pub trigger_pattern: String,
    pub repeat_count: u32,
    pub dismissed: bool,
    pub created_at: DateTime<Utc>,
}

/// Complete inspectable snapshot of DriveSky's local learning database.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LearningSnapshot {
    pub paused: bool,
    pub corrections: Vec<UserCorrection>,
    pub workflows: Vec<LearnedWorkflow>,
    pub mistakes: Vec<MistakePattern>,
    pub metrics: TaskMetrics,
    pub suggestions: Vec<FeatureSuggestion>,
    /// Tracks normalized request frequency for >=3 repeat workflow/feature auto-suggestions.
    #[serde(default)]
    pub request_frequencies: HashMap<String, u32>,
}

/// Pure-local Self-Improvement Learning Engine backed by `{data_dir}/learning.json`.
#[derive(Debug)]
pub struct LearningEngine {
    path: PathBuf,
    state: RwLock<LearningSnapshot>,
}

impl LearningEngine {
    pub fn open(data_dir: impl AsRef<Path>) -> Result<Self> {
        let dir = data_dir.as_ref();
        std::fs::create_dir_all(dir)?;
        let path = dir.join("learning.json");
        let snapshot = if path.exists() {
            std::fs::read_to_string(&path)
                .ok()
                .and_then(|raw| serde_json::from_str::<LearningSnapshot>(&raw).ok())
                .unwrap_or_default()
        } else {
            LearningSnapshot::default()
        };
        Ok(Self {
            path,
            state: RwLock::new(snapshot),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn is_paused(&self) -> bool {
        self.state.read().paused
    }

    pub fn set_paused(&self, paused: bool) -> Result<()> {
        let mut guard = self.state.write();
        guard.paused = paused;
        write_atomic_json(&self.path, &*guard)
    }

    pub fn inspect_all(&self) -> LearningSnapshot {
        self.state.read().clone()
    }

    pub fn metrics(&self) -> TaskMetrics {
        self.state.read().metrics.clone()
    }

    pub fn list_workflows(&self) -> Vec<LearnedWorkflow> {
        self.state.read().workflows.clone()
    }

    pub fn delete_all_learning_data(&self) -> Result<()> {
        let mut guard = self.state.write();
        let was_paused = guard.paused;
        *guard = LearningSnapshot {
            paused: was_paused,
            ..LearningSnapshot::default()
        };
        if self.path.exists() {
            let _ = std::fs::remove_file(&self.path);
        }
        write_atomic_json(&self.path, &*guard)
    }

    /// Records the outcome of a completed, stopped, or failed task.
    /// Always updates efficiency metrics; skips new pattern learning while `paused == true`.
    pub fn record_task_outcome(&self, task: &TaskRecord, app_context: Option<&str>) -> Result<()> {
        let mut guard = self.state.write();

        // 1. Update aggregate TaskMetrics
        guard.metrics.total_tasks = guard.metrics.total_tasks.saturating_add(1);
        match task.status {
            TaskStatus::Done => {
                guard.metrics.succeeded_tasks = guard.metrics.succeeded_tasks.saturating_add(1);
            }
            TaskStatus::Failed => {
                guard.metrics.failed_tasks = guard.metrics.failed_tasks.saturating_add(1);
            }
            TaskStatus::Stopped => {
                guard.metrics.stopped_tasks = guard.metrics.stopped_tasks.saturating_add(1);
            }
            _ => {}
        }

        if task.used_instant_command {
            guard.metrics.instant_command_hits =
                guard.metrics.instant_command_hits.saturating_add(1);
            guard.metrics.total_api_calls_saved =
                guard.metrics.total_api_calls_saved.saturating_add(1);
            guard.metrics.total_usd_saved += ESTIMATED_AVG_CLOUD_CALL_USD;
        }
        if task.used_cached_workflow {
            guard.metrics.cached_workflow_hits =
                guard.metrics.cached_workflow_hits.saturating_add(1);
            guard.metrics.total_api_calls_saved =
                guard.metrics.total_api_calls_saved.saturating_add(1);
            guard.metrics.total_usd_saved += ESTIMATED_AVG_CLOUD_CALL_USD;
        }
        guard.metrics.total_usd_spent += task.estimated_cost_usd.max(0.0);

        // Per-provider stats
        let prov_key = if task.provider_used.trim().is_empty() {
            "unknown".to_string()
        } else {
            task.provider_used.clone()
        };
        let stat = guard
            .metrics
            .provider_stats
            .entry(prov_key.clone())
            .or_insert_with(|| ProviderPerfStat {
                provider: prov_key,
                ..ProviderPerfStat::default()
            });
        stat.calls = stat.calls.saturating_add(1);
        if task.status == TaskStatus::Done {
            stat.successes = stat.successes.saturating_add(1);
        } else if task.status == TaskStatus::Failed {
            stat.failures = stat.failures.saturating_add(1);
        }
        stat.total_latency_ms = stat
            .total_latency_ms
            .saturating_add(task.clocks.active_total_ms());
        stat.total_cost_usd += task.estimated_cost_usd.max(0.0);

        if guard.paused {
            return write_atomic_json(&self.path, &*guard);
        }

        // 2. Track repeated requests -> auto-suggest workflow/shortcut after >= 3 repetitions
        let norm_req = normalize_trigger_key(&task.request);
        if !norm_req.is_empty() && task.status == TaskStatus::Done {
            let count = {
                let entry = guard.request_frequencies.entry(norm_req.clone()).or_insert(0);
                *entry = entry.saturating_add(1);
                *entry
            };

            if count >= 3 {
                let already_suggested = guard
                    .suggestions
                    .iter()
                    .any(|s| s.trigger_pattern == norm_req);
                if !already_suggested {
                    guard.suggestions.insert(
                        0,
                        FeatureSuggestion {
                            id: Uuid::new_v4(),
                            title: format!("Save reusable workflow for \"{}\"", truncate_str(&task.request, 42)),
                            description: format!(
                                "You ran this task {count} times. Saving it as a local workflow lets DriveSky execute it instantly with zero cloud API calls."
                            ),
                            trigger_pattern: norm_req.clone(),
                            repeat_count: count,
                            dismissed: false,
                            created_at: Utc::now(),
                        },
                    );
                    guard.suggestions.truncate(MAX_SUGGESTIONS);
                }

                // Auto-learn safe workflow if we have clean, non-coordinate, non-secret steps.
                let safe_steps = extract_safe_workflow_steps(task);
                if !safe_steps.is_empty() {
                    if let Some(existing) = guard
                        .workflows
                        .iter_mut()
                        .find(|w| w.trigger_phrases.iter().any(|t| normalize_trigger_key(t) == norm_req))
                    {
                        existing.success_count = existing.success_count.saturating_add(1);
                        existing.last_used_at = Utc::now();
                    } else {
                        guard.workflows.insert(
                            0,
                            LearnedWorkflow {
                                id: Uuid::new_v4(),
                                name: slugify_workflow_name(&task.request),
                                trigger_phrases: vec![task.request.trim().to_string()],
                                steps: safe_steps,
                                app_context: app_context.map(|s| s.to_string()),
                                success_count: count,
                                created_at: Utc::now(),
                                last_used_at: Utc::now(),
                            },
                        );
                        guard.workflows.truncate(MAX_WORKFLOWS);
                    }
                }
            }
        }

        // 3. Record repeated mistake patterns on failure
        if task.status == TaskStatus::Failed {
            let err_sig = redact_secrets(
                task.error
                    .as_deref()
                    .unwrap_or("unspecified task failure"),
            );
            let scope = app_context.unwrap_or("general").to_string();
            let short_sig = truncate_str(&err_sig, 140);
            if let Some(existing) = guard.mistakes.iter_mut().find(|m| {
                m.app_or_scope.eq_ignore_ascii_case(&scope) && m.error_signature == short_sig
            }) {
                existing.occurrences = existing.occurrences.saturating_add(1);
                existing.last_seen = Utc::now();
            } else {
                let hint = derive_avoidance_hint(&scope, &short_sig);
                guard.mistakes.insert(
                    0,
                    MistakePattern {
                        id: Uuid::new_v4(),
                        app_or_scope: scope,
                        error_signature: short_sig,
                        occurrences: 1,
                        avoidance_hint: hint,
                        last_seen: Utc::now(),
                    },
                );
                guard.mistakes.truncate(MAX_MISTAKES);
            }
        }

        write_atomic_json(&self.path, &*guard)
    }

    /// Records a user correction (e.g., fixing a Banglish/Bangla ASR misrecognition or preferred action).
    pub fn record_user_correction(
        &self,
        original: &str,
        corrected: &str,
        context_app: Option<&str>,
    ) -> Result<UserCorrection> {
        let orig = redact_secrets(original.trim());
        let corr = redact_secrets(corrected.trim());
        let item = UserCorrection {
            id: Uuid::new_v4(),
            timestamp: Utc::now(),
            is_bangla: is_bangla_intent(&orig) || is_bangla_intent(&corr),
            original_text: orig,
            corrected_text: corr,
            context_app: context_app.map(|s| s.to_string()),
        };

        let mut guard = self.state.write();
        if !guard.paused && !item.original_text.is_empty() && !item.corrected_text.is_empty() {
            guard.corrections.insert(0, item.clone());
            guard.corrections.truncate(MAX_CORRECTIONS);
            write_atomic_json(&self.path, &*guard)?;
        }
        Ok(item)
    }

    /// Exports user corrections as `BanglaCorrectionRule`s for `drivesky-voice::BanglaNormalizer`.
    pub fn asr_correction_rules(&self) -> Vec<BanglaCorrectionRule> {
        let guard = self.state.read();
        guard
            .corrections
            .iter()
            .filter(|c| c.original_text != c.corrected_text)
            .map(|c| BanglaCorrectionRule {
                from: c.original_text.clone(),
                to: c.corrected_text.clone(),
                case_insensitive: c.original_text.is_ascii(),
            })
            .collect()
    }

    /// Explicitly saves a named local workflow (zero cloud calls, zero raw passwords/coordinates).
    pub fn save_workflow(
        &self,
        name: &str,
        trigger_phrases: Vec<String>,
        steps: Vec<String>,
        app_context: Option<String>,
    ) -> Result<LearnedWorkflow> {
        let clean_name = name.trim().to_string();
        let safe_steps: Vec<String> = steps
            .into_iter()
            .filter_map(|s| sanitize_workflow_step(&s))
            .collect();
        let triggers: Vec<String> = if trigger_phrases.is_empty() {
            vec![clean_name.clone()]
        } else {
            trigger_phrases
        };

        let wf = LearnedWorkflow {
            id: Uuid::new_v4(),
            name: clean_name.clone(),
            trigger_phrases: triggers,
            steps: safe_steps,
            app_context,
            success_count: 1,
            created_at: Utc::now(),
            last_used_at: Utc::now(),
        };

        let mut guard = self.state.write();
        guard
            .workflows
            .retain(|w| !w.name.eq_ignore_ascii_case(&clean_name));
        guard.workflows.insert(0, wf.clone());
        guard.workflows.truncate(MAX_WORKFLOWS);
        write_atomic_json(&self.path, &*guard)?;
        Ok(wf)
    }

    /// Looks up a cached local workflow matching a user request or explicit workflow name.
    pub fn lookup_cached_workflow(&self, request: &str) -> Option<LearnedWorkflow> {
        let key = normalize_trigger_key(request);
        if key.is_empty() {
            return None;
        }
        let guard = self.state.read();
        guard
            .workflows
            .iter()
            .find(|wf| {
                normalize_trigger_key(&wf.name) == key
                    || wf
                        .trigger_phrases
                        .iter()
                        .any(|p| normalize_trigger_key(p) == key)
            })
            .cloned()
    }

    /// Builds a concise, fenced prompt enrichment block from learned avoidance hints
    /// and recent user corrections (never leaks secrets or raw coordinates).
    pub fn build_prompt_enrichment(&self, active_app: Option<&str>) -> String {
        let guard = self.state.read();
        if guard.paused {
            return String::new();
        }
        let mut lines = Vec::new();

        // Relevant mistake avoidance hints
        let mut matching_mistakes: Vec<&MistakePattern> = guard
            .mistakes
            .iter()
            .filter(|m| {
                active_app.map_or(true, |app| {
                    m.app_or_scope.eq_ignore_ascii_case(app) || m.app_or_scope == "general"
                })
            })
            .collect();
        matching_mistakes.sort_by(|a, b| b.occurrences.cmp(&a.occurrences));
        for m in matching_mistakes.into_iter().take(5) {
            lines.push(format!(
                "- Avoid ({}, seen {}x): {}",
                m.app_or_scope, m.occurrences, m.avoidance_hint
            ));
        }

        // Recent user preference / ASR intent corrections
        for corr in guard.corrections.iter().take(5) {
            lines.push(format!(
                "- User correction: \"{}\" means \"{}\"",
                truncate_str(&corr.original_text, 60),
                truncate_str(&corr.corrected_text, 60)
            ));
        }

        if lines.is_empty() {
            String::new()
        } else {
            fence_untrusted("LEARNED_MEMORY", &lines.join("\n"), 2000)
        }
    }
}

fn normalize_trigger_key(s: &str) -> String {
    s.trim()
        .trim_matches(|c: char| matches!(c, '.' | ',' | '!' | '?' | '।' | '"' | '\''))
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn slugify_workflow_name(s: &str) -> String {
    let trimmed = s.trim();
    if trimmed.chars().count() <= 36 {
        trimmed.to_string()
    } else {
        let mut out: String = trimmed.chars().take(33).collect();
        out.push_str("...");
        out
    }
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

/// Extracts safe, replayable DSL steps from a successful task.
/// Excludes raw coordinate clicks (which are brittle across window layouts) and any password/secret typing.
fn extract_safe_workflow_steps(task: &TaskRecord) -> Vec<String> {
    task.steps
        .iter()
        .filter(|s| s.status == TaskStatus::Done)
        .filter_map(|s| sanitize_workflow_step(&s.command_line))
        .collect()
}

fn sanitize_workflow_step(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    // Never cache raw coordinate clicks/drags or potential password/secret entry!
    if lower.starts_with("click ")
        || lower.starts_with("double_click ")
        || lower.starts_with("drag ")
        || lower.starts_with("move ")
        || lower.contains("password")
        || lower.contains("passcode")
        || lower.contains("secret")
        || lower.contains("token")
    {
        return None;
    }
    let scrubbed = redact_secrets(trimmed);
    if scrubbed.contains("[redacted]") {
        return None;
    }
    Some(scrubbed)
}

fn derive_avoidance_hint(scope: &str, err_sig: &str) -> String {
    let lower = err_sig.to_ascii_lowercase();
    if lower.contains("coordinate") || lower.contains("outside frame") || lower.contains("retry loop") {
        format!("In {scope}, prefer accessibility actions (el_press/el_type) over repeated raw pixel clicks.")
    } else if lower.contains("focus changed") {
        format!("In {scope}, verify active window focus before sending destructive or confirmed actions.")
    } else if lower.contains("password") {
        "Never attempt to read or type into password fields; ask the user to enter credentials manually.".into()
    } else if lower.contains("timeout") {
        format!("In {scope}, wait briefly for the UI to settle or use a simpler single-step command.")
    } else {
        format!("Previous error in {scope}: {err_sig}. Inspect the current UI state before retrying.")
    }
}

fn write_atomic_json<T: Serialize>(path: &Path, data: &T) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let raw = serde_json::to_string_pretty(data)?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, raw)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}
