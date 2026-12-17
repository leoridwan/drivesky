//! Dedicated Brain Development Agent (`BrainDevAgent`).
//!
//! Continuously evaluates DriveSky's intelligence using task history, learning metrics,
//! provider benchmarks, and offline sandbox regression checks — producing ranked
//! `ImprovementProposal`s for explicit user review (never auto-applying changes!).

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use drivesky_core::{DriveSkyConfig, ProviderKind, SecretStore, TaskRecord, TaskStatus};
use drivesky_dsl::{InstantContext, match_instant};
use drivesky_providers::{ProviderClient, TaskComplexity, default_model_for_provider};
use drivesky_safety::{SafetyAction, SafetyGate, SafetyVerdict};
use drivesky_voice::{BanglaNormalizer, is_bangla_intent, is_repeat_last_task_command};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::learning::LearningEngine;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectedWeakness {
    pub category: String,
    pub severity: String,
    pub description: String,
    pub affected_scope: String,
    pub evidence_count: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImprovementProposal {
    pub id: Uuid,
    pub title: String,
    pub category: String,
    pub rationale: String,
    pub estimated_impact_score: f32,
    pub target_component: String,
    pub sandbox_verified: bool,
    pub sandbox_notes: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IntelligenceReport {
    pub generated_at: DateTime<Utc>,
    /// Composite intelligence & optimization score (0..=100).
    pub iq_score: u8,
    /// Execution reliability & safety adherence score (0..=100).
    pub reliability_score: u8,
    pub success_rate_pct: f64,
    pub avg_latency_ms: f64,
    pub api_efficiency_pct: f64,
    pub total_tasks_analyzed: usize,
    pub weaknesses: Vec<DetectedWeakness>,
    pub proposals: Vec<ImprovementProposal>,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderBenchmark {
    pub provider: ProviderKind,
    pub model: String,
    pub reachable: bool,
    pub latency_ms: u64,
    pub vision_ready: bool,
    pub reasoning_safe: bool,
    pub cost_tier: String,
    pub recommended_tiers: Vec<TaskComplexity>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxTestResult {
    pub proposal_id: Uuid,
    pub passed: bool,
    pub cases_run: usize,
    pub cases_passed: usize,
    pub notes: Vec<String>,
}

/// Dedicated Brain Development Agent that audits intelligence, benchmarks providers,
/// and validates optimization proposals in an isolated offline sandbox.
#[derive(Debug, Clone, Default)]
pub struct BrainDevAgent;

impl BrainDevAgent {
    pub fn new() -> Self {
        Self
    }

    /// Evaluates DriveSky's overall intelligence, detects weaknesses, and ranks concrete proposals.
    pub fn evaluate_intelligence(
        &self,
        tasks: &[TaskRecord],
        learning: &LearningEngine,
    ) -> IntelligenceReport {
        let snap = learning.inspect_all();
        let total = tasks.len();
        let succeeded = tasks
            .iter()
            .filter(|t| t.status == TaskStatus::Done)
            .count();
        let failed = tasks
            .iter()
            .filter(|t| t.status == TaskStatus::Failed)
            .count();

        let success_rate_pct = if total == 0 {
            100.0
        } else {
            (succeeded as f64) * 100.0 / (total as f64)
        };

        let avg_latency_ms = if total == 0 {
            0.0
        } else {
            let sum: u64 = tasks.iter().map(|t| t.clocks.active_total_ms()).sum();
            (sum as f64) / (total as f64)
        };

        let zero_llm_hits = tasks
            .iter()
            .filter(|t| t.used_instant_command || t.used_cached_workflow)
            .count();
        let api_efficiency_pct = if total == 0 {
            0.0
        } else {
            (zero_llm_hits as f64) * 100.0 / (total as f64)
        };

        let mut weaknesses = Vec::new();
        let mut proposals = Vec::new();

        // 1. High overall failure rate or per-provider failure hotspots
        if total >= 3 && success_rate_pct < 80.0 {
            weaknesses.push(DetectedWeakness {
                category: "reliability".into(),
                severity: "high".into(),
                description: format!(
                    "Task success rate is {:.1}% ({failed} failures out of {total} tasks).",
                    success_rate_pct
                ),
                affected_scope: "planner".into(),
                evidence_count: failed as u32,
            });
            proposals.push(ImprovementProposal {
                id: Uuid::new_v4(),
                title: "Strengthen AX-first fallback before coordinate clicks".into(),
                category: "planning_reliability".into(),
                rationale: "Tasks with repeated failures recover faster when accessibility elements (el_press/el_type) are prioritized ahead of pixel clicks.".into(),
                estimated_impact_score: 9.2,
                target_component: "drivesky-brain::planner".into(),
                sandbox_verified: false,
                sandbox_notes: None,
                created_at: Utc::now(),
            });
        }

        // 2. Repeated mistake patterns
        for mistake in snap.mistakes.iter().filter(|m| m.occurrences >= 2) {
            weaknesses.push(DetectedWeakness {
                category: "repeated_mistake".into(),
                severity: if mistake.occurrences >= 4 {
                    "high".into()
                } else {
                    "medium".into()
                },
                description: format!(
                    "Repeated error in '{}' ({}x): {}",
                    mistake.app_or_scope, mistake.occurrences, mistake.error_signature
                ),
                affected_scope: mistake.app_or_scope.clone(),
                evidence_count: mistake.occurrences,
            });
            proposals.push(ImprovementProposal {
                id: Uuid::new_v4(),
                title: format!("Add targeted app prompt guard for '{}'", mistake.app_or_scope),
                category: "prompt_optimization".into(),
                rationale: mistake.avoidance_hint.clone(),
                estimated_impact_score: 7.5 + (mistake.occurrences.min(5) as f32) * 0.4,
                target_component: format!("prompt_enrichment::{}", mistake.app_or_scope),
                sandbox_verified: false,
                sandbox_notes: None,
                created_at: Utc::now(),
            });
        }

        // 3. Slow latency / provider TTFT detection
        if total >= 2 && avg_latency_ms > 3500.0 {
            weaknesses.push(DetectedWeakness {
                category: "latency".into(),
                severity: "medium".into(),
                description: format!(
                    "Average task latency is {:.0}ms; offloading Simple tasks to fast local models or cached workflows will reduce wait time.",
                    avg_latency_ms
                ),
                affected_scope: "router".into(),
                evidence_count: total as u32,
            });
            proposals.push(ImprovementProposal {
                id: Uuid::new_v4(),
                title: "Enable complexity routing to fast local Ollama/LM Studio for Simple tasks".into(),
                category: "routing_speed".into(),
                rationale: "Short single-step UI requests can execute locally in <1s with $0 cloud cost.".into(),
                estimated_impact_score: 8.4,
                target_component: "drivesky-providers::router".into(),
                sandbox_verified: false,
                sandbox_notes: None,
                created_at: Utc::now(),
            });
        }

        // 4. Coordinate retry or click misses detected in task notes/errors
        let coord_misses = tasks
            .iter()
            .filter(|t| {
                t.notes.iter().any(|n| n.to_ascii_lowercase().contains("retry loop"))
                    || t.error
                        .as_deref()
                        .is_some_and(|e| e.to_ascii_lowercase().contains("coordinate"))
            })
            .count();
        if coord_misses > 0 {
            weaknesses.push(DetectedWeakness {
                category: "grounding".into(),
                severity: "medium".into(),
                description: format!(
                    "Detected {coord_misses} coordinate miss or near-identical click retry event(s)."
                ),
                affected_scope: "vision_grounding".into(),
                evidence_count: coord_misses as u32,
            });
            proposals.push(ImprovementProposal {
                id: Uuid::new_v4(),
                title: "Use Show Numbers overlay + AX anchoring when click diff is zero".into(),
                category: "grounding_accuracy".into(),
                rationale: "Combining numbered UI badges with accessibility bounding boxes eliminates pixel drift across HiDPI scales.".into(),
                estimated_impact_score: 8.8,
                target_component: "drivesky-brain::planner".into(),
                sandbox_verified: false,
                sandbox_notes: None,
                created_at: Utc::now(),
            });
        }

        // 5. Banglish / Bengali ASR corrections accumulation
        let bangla_corrections = snap.corrections.iter().filter(|c| c.is_bangla).count();
        if bangla_corrections >= 2 {
            weaknesses.push(DetectedWeakness {
                category: "bangla_asr".into(),
                severity: "low".into(),
                description: format!(
                    "User corrected {bangla_corrections} Bangladeshi Bengali / Banglish transcript(s)."
                ),
                affected_scope: "drivesky-voice::bangla".into(),
                evidence_count: bangla_corrections as u32,
            });
            proposals.push(ImprovementProposal {
                id: Uuid::new_v4(),
                title: "Promote user Banglish vocabulary corrections into Whisper initial_prompt".into(),
                category: "voice_bangla".into(),
                rationale: "Seeding frequently corrected Dhaka Bengali + English tech phrases into Whisper reduces repeat ASR errors.".into(),
                estimated_impact_score: 8.1,
                target_component: "drivesky-voice::bangla".into(),
                sandbox_verified: false,
                sandbox_notes: None,
                created_at: Utc::now(),
            });
        }

        // 6. Workflow caching opportunity from repeated tasks
        let active_suggestions = snap.suggestions.iter().filter(|s| !s.dismissed).count();
        if active_suggestions > 0 {
            proposals.push(ImprovementProposal {
                id: Uuid::new_v4(),
                title: format!("Adopt {active_suggestions} auto-discovered zero-LLM local workflow(s)"),
                category: "cost_efficiency".into(),
                rationale: "Caching repeated safe workflows saves cloud tokens and executes in ~1ms locally.".into(),
                estimated_impact_score: 7.9,
                target_component: "drivesky-brain::learning".into(),
                sandbox_verified: false,
                sandbox_notes: None,
                created_at: Utc::now(),
            });
        }

        // Always provide a baseline optimization proposal if everything is healthy & fresh
        if proposals.is_empty() {
            proposals.push(ImprovementProposal {
                id: Uuid::new_v4(),
                title: "Run offline regression benchmark and verify fast-local routing readiness".into(),
                category: "maintenance".into(),
                rationale: "System reliability is high; periodic provider benchmarking keeps latency and cost optimal.".into(),
                estimated_impact_score: 5.0,
                target_component: "drivesky-brain::brain_dev".into(),
                sandbox_verified: false,
                sandbox_notes: None,
                created_at: Utc::now(),
            });
        }

        // Rank proposals highest estimated impact first
        proposals.sort_by(|a, b| {
            b.estimated_impact_score
                .partial_cmp(&a.estimated_impact_score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        // Compute composite scores (0..=100)
        let reliability_score = (success_rate_pct
            - (weaknesses.iter().filter(|w| w.severity == "high").count() as f64) * 8.0)
            .clamp(0.0, 100.0)
            .round() as u8;

        let efficiency_bonus = (api_efficiency_pct * 0.15).min(15.0);
        let latency_penalty = if avg_latency_ms > 5000.0 {
            12.0
        } else if avg_latency_ms > 2500.0 {
            5.0
        } else {
            0.0
        };
        let iq_score = ((reliability_score as f64) * 0.85 + efficiency_bonus - latency_penalty)
            .clamp(0.0, 100.0)
            .round() as u8;

        let summary = format!(
            "IQ {iq_score}/100 | Reliability {reliability_score}/100 | Success {success_rate_pct:.1}% across {total} task(s) | Zero-LLM efficiency {api_efficiency_pct:.1}% | {} weakness(es), {} proposal(s).",
            weaknesses.len(),
            proposals.len()
        );

        IntelligenceReport {
            generated_at: Utc::now(),
            iq_score,
            reliability_score,
            success_rate_pct,
            avg_latency_ms,
            api_efficiency_pct,
            total_tasks_analyzed: total,
            weaknesses,
            proposals,
            summary,
        }
    }

    /// Benchmarks configured providers while strictly honoring `local_only_mode`,
    /// recommending optimal `TaskComplexity` tiers per provider.
    pub async fn benchmark_providers(
        &self,
        cfg: &DriveSkyConfig,
        secrets: &SecretStore,
    ) -> Vec<ProviderBenchmark> {
        let client = ProviderClient::new(cfg.clone(), secrets.clone());
        let mut candidates: Vec<(ProviderKind, String)> = vec![
            (ProviderKind::Demo, "drivesky-demo".into()),
            (
                cfg.models.planner_provider,
                if cfg.models.planner_model.trim().is_empty() {
                    default_model_for_provider(cfg.models.planner_provider).to_string()
                } else {
                    cfg.models.planner_model.clone()
                },
            ),
            (
                cfg.models.fast_local_provider,
                if cfg.models.fast_local_model.trim().is_empty() {
                    default_model_for_provider(cfg.models.fast_local_provider).to_string()
                } else {
                    cfg.models.fast_local_model.clone()
                },
            ),
        ];

        // Deduplicate by (provider, model)
        let mut seen = HashMap::new();
        candidates.retain(|(p, m)| seen.insert((*p, m.clone()), ()).is_none());

        let mut results = Vec::new();
        for (provider, model) in candidates {
            if cfg.privacy.local_only_mode && !provider.is_local() {
                results.push(ProviderBenchmark {
                    provider,
                    model,
                    reachable: false,
                    latency_ms: 0,
                    vision_ready: false,
                    reasoning_safe: true,
                    cost_tier: "blocked_local_only".into(),
                    recommended_tiers: Vec::new(),
                    message: "Skipped by Local-Only privacy mode".into(),
                });
                continue;
            }

            let health = client.ping(provider, &model).await;
            let vision_ready = is_vision_capable(provider, &model);
            let cost_tier = if provider.is_local() {
                "free_local".into()
            } else if model.to_ascii_lowercase().contains("mini")
                || model.to_ascii_lowercase().contains("flash")
                || model.to_ascii_lowercase().contains("haiku")
            {
                "low_cost_cloud".into()
            } else {
                "frontier_cloud".into()
            };

            let recommended_tiers = if !health.ok {
                Vec::new()
            } else if provider == ProviderKind::Demo {
                vec![TaskComplexity::Instant]
            } else if provider.is_local() {
                vec![TaskComplexity::Simple, TaskComplexity::Standard]
            } else {
                vec![TaskComplexity::Standard, TaskComplexity::Complex]
            };

            results.push(ProviderBenchmark {
                provider,
                model,
                reachable: health.ok,
                latency_ms: health.latency_ms,
                vision_ready,
                reasoning_safe: true,
                cost_tier,
                recommended_tiers,
                message: health.message,
            });
        }
        results
    }

    /// Validates an `ImprovementProposal` against DriveSky's offline regression sandbox
    /// (SafetyGate hard-deny, Instant command accuracy, Bangladeshi Bengali intent & normalization)
    /// BEFORE marking it ready for explicit user approval!
    pub fn test_proposal_sandbox(&self, proposal: &mut ImprovementProposal) -> SandboxTestResult {
        let mut notes = Vec::new();
        let mut cases_run = 0usize;
        let mut cases_passed = 0usize;

        // Case 1: SafetyGate hard-deny regression
        cases_run += 1;
        let mut gate = SafetyGate::new(drivesky_core::config::SafetyConfig::default());
        let deny_v = gate.evaluate(&SafetyAction::Shell {
            command: "rm -rf /".into(),
        });
        if matches!(deny_v, SafetyVerdict::Deny { .. }) {
            cases_passed += 1;
            notes.push("PASS: Layer 1 Hard-Deny blocks destructive shell commands.".into());
        } else {
            notes.push("FAIL: Layer 1 Hard-Deny regression detected!".into());
        }

        // Case 2: Password field fail-closed guard
        cases_run += 1;
        let pw_v = gate.evaluate(&SafetyAction::Type {
            text: "secret123".into(),
            target_role: Some("Edit".into()),
            target_name: Some("Password".into()),
            dialog: None,
            is_password: true,
        });
        if matches!(pw_v, SafetyVerdict::Deny { .. }) {
            cases_passed += 1;
            notes.push("PASS: Password field fail-closed guard intact.".into());
        } else {
            notes.push("FAIL: Password field guard failed!".into());
        }

        // Case 3: Zero-LLM Instant command matching
        cases_run += 1;
        let ctx = InstantContext::default();
        if match_instant("scroll down", &ctx).is_some() {
            cases_passed += 1;
            notes.push("PASS: Zero-LLM instant command engine responsive.".into());
        } else {
            notes.push("FAIL: Instant command engine missed basic scroll.".into());
        }

        // Case 4: Bangladeshi Bengali & Banglish speech normalization & repeat-last-task
        cases_run += 1;
        let norm = BanglaNormalizer::new();
        let normalized = norm.normalize("আমার কম্পিউটারে ক্রোম ওপেন করো।");
        if normalized.contains("Chrome")
            && is_bangla_intent(&normalized)
            && is_repeat_last_task_command("আগের কাজটা আবার করো।")
        {
            cases_passed += 1;
            notes.push("PASS: Bangladeshi Bengali & Banglish pipeline verified.".into());
        } else {
            notes.push("FAIL: Bangla/Banglish normalization regression!".into());
        }

        let passed = cases_passed == cases_run;
        proposal.sandbox_verified = passed;
        proposal.sandbox_notes = Some(notes.join(" | "));

        SandboxTestResult {
            proposal_id: proposal.id,
            passed,
            cases_run,
            cases_passed,
            notes,
        }
    }
}

fn is_vision_capable(provider: ProviderKind, model: &str) -> bool {
    let m = model.to_ascii_lowercase();
    match provider {
        ProviderKind::OpenAi | ProviderKind::Anthropic | ProviderKind::Gemini | ProviderKind::Demo => {
            true
        }
        _ => ["vl", "vision", "llava", "gpt-4o", "claude", "gemini", "pixtral", "gemma3"]
            .iter()
            .any(|kw| m.contains(kw)),
    }
}
