//! Controlled Self-Development Pipeline (`SelfDevPipeline`).
//!
//! ABSOLUTE SAFETY INVARIANT:
//! - NEVER modifies the production `main` / `master` branch directly.
//! - NEVER auto-applies patches or installs software without `explicit_user_permission == true`.
//! - Persists full proposal lifecycle, test/security verification reports, performance comparisons,
//!   and version/rollback audit trail in `{data_dir}/self_dev.json`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use drivesky_core::{ActivityLevel, ActivityLogEntry, TaskRecord, TaskStatus};
use drivesky_safety::redact_secrets;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelfDevStatus {
    Proposed,
    BranchCreated,
    TestsPassed,
    Reviewed,
    ApprovedByUser,
    Applied,
    RolledBack,
    Rejected,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PerfMetrics {
    pub avg_latency_ms: f64,
    pub estimated_ram_mb: f64,
    pub test_pass_rate_pct: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PerfComparison {
    pub baseline: PerfMetrics,
    pub candidate: PerfMetrics,
    pub latency_delta_ms: f64,
    pub ram_delta_mb: f64,
    pub pass_rate_delta_pct: f64,
    pub regression_detected: bool,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerificationReport {
    pub cargo_test_ok: bool,
    pub cargo_clippy_ok: bool,
    pub security_review_ok: bool,
    pub security_findings: Vec<String>,
    pub summary: String,
    pub checked_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SelfDevProposal {
    pub id: Uuid,
    pub title: String,
    pub bug_pattern: String,
    pub suggested_change: String,
    pub target_files: Vec<String>,
    pub branch_name: String,
    pub status: SelfDevStatus,
    pub test_report: Option<VerificationReport>,
    pub security_review_report: Option<String>,
    pub perf_comparison: Option<PerfComparison>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionRecord {
    pub id: Uuid,
    pub proposal_id: Option<Uuid>,
    pub branch_name: String,
    pub commit_hash: String,
    pub applied_at: DateTime<Utc>,
    pub rolled_back: bool,
    pub rollback_target: Option<String>,
    pub notes: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SelfDevState {
    pub proposals: Vec<SelfDevProposal>,
    pub versions: Vec<VersionRecord>,
}

/// User-permission-gated Controlled Self-Development Pipeline.
#[derive(Debug)]
pub struct SelfDevPipeline {
    path: PathBuf,
    state: RwLock<SelfDevState>,
}

impl SelfDevPipeline {
    pub fn open(data_dir: impl AsRef<Path>) -> Result<Self> {
        let dir = data_dir.as_ref();
        std::fs::create_dir_all(dir)?;
        let path = dir.join("self_dev.json");
        let state = if path.exists() {
            std::fs::read_to_string(&path)
                .ok()
                .and_then(|s| serde_json::from_str::<SelfDevState>(&s).ok())
                .unwrap_or_default()
        } else {
            SelfDevState::default()
        };
        Ok(Self {
            path,
            state: RwLock::new(state),
        })
    }

    pub fn list_proposals(&self) -> Vec<SelfDevProposal> {
        self.state.read().proposals.clone()
    }

    pub fn list_versions(&self) -> Vec<VersionRecord> {
        self.state.read().versions.clone()
    }

    pub fn add_proposal(
        &self,
        title: impl Into<String>,
        bug_pattern: impl Into<String>,
        suggested_change: impl Into<String>,
        target_files: Vec<String>,
    ) -> Result<SelfDevProposal> {
        let title_str = title.into();
        let id = Uuid::new_v4();
        let short_id = &id.to_string()[..8];
        let branch_name = format!("selfdev/{}-{short_id}", slugify_branch(&title_str));

        let proposal = SelfDevProposal {
            id,
            title: title_str,
            bug_pattern: redact_secrets(&bug_pattern.into()),
            suggested_change: suggested_change.into(),
            target_files,
            branch_name,
            status: SelfDevStatus::Proposed,
            test_report: None,
            security_review_report: None,
            perf_comparison: None,
            created_at: Utc::now(),
        };

        let mut guard = self.state.write();
        guard.proposals.insert(0, proposal.clone());
        write_atomic_json(&self.path, &*guard)?;
        Ok(proposal)
    }

    /// Scans recent task failures and error/security activity logs to propose concrete bugfixes.
    /// Proposals remain in `SelfDevStatus::Proposed` until explicitly tested and approved by the user.
    pub fn detect_bug_proposals(
        &self,
        tasks: &[TaskRecord],
        logs: &[ActivityLogEntry],
    ) -> Result<Vec<SelfDevProposal>> {
        let mut error_counts: HashMap<String, usize> = HashMap::new();
        for task in tasks.iter().filter(|t| t.status == TaskStatus::Failed) {
            if let Some(err) = task.error.as_deref() {
                let key = normalize_error_bucket(err);
                *error_counts.entry(key).or_insert(0) += 1;
            }
        }
        for log in logs
            .iter()
            .filter(|l| matches!(l.level, ActivityLevel::Error | ActivityLevel::Security))
        {
            let key = normalize_error_bucket(&log.summary);
            *error_counts.entry(key).or_insert(0) += 1;
        }

        let mut created = Vec::new();
        let existing_patterns: Vec<String> = self
            .state
            .read()
            .proposals
            .iter()
            .map(|p| p.bug_pattern.clone())
            .collect();

        for (pattern, count) in error_counts {
            if count < 2 || existing_patterns.contains(&pattern) {
                continue;
            }
            let (title, change, files) = map_bug_pattern_to_proposal(&pattern, count);
            let prop = self.add_proposal(title, pattern, change, files)?;
            created.push(prop);
        }
        Ok(created)
    }

    /// Creates an isolated `selfdev/...` git branch for a proposal.
    /// Refuses if the repository is currently on a dirty `main` / `master` branch without isolation.
    pub fn create_isolated_branch(&self, repo_dir: &Path, proposal_id: Uuid) -> Result<String> {
        let branch_name = {
            let guard = self.state.read();
            let prop = guard
                .proposals
                .iter()
                .find(|p| p.id == proposal_id)
                .ok_or_else(|| anyhow::anyhow!("Self-dev proposal {proposal_id} not found"))?;
            if !prop.branch_name.starts_with("selfdev/") {
                bail!("Refused branch '{}': must use isolated selfdev/ prefix", prop.branch_name);
            }
            prop.branch_name.clone()
        };

        let current_branch = git_output(repo_dir, &["rev-parse", "--abbrev-ref", "HEAD"])?;
        let status_porcelain = git_output(repo_dir, &["status", "--porcelain"])?;
        if (current_branch == "main" || current_branch == "master") && !status_porcelain.is_empty() {
            bail!(
                "Refused to branch from dirty '{current_branch}' production branch; commit or stash changes first."
            );
        }

        let _ = git_output(repo_dir, &["checkout", "-b", &branch_name])?;

        let mut guard = self.state.write();
        if let Some(prop) = guard.proposals.iter_mut().find(|p| p.id == proposal_id) {
            prop.status = SelfDevStatus::BranchCreated;
        }
        write_atomic_json(&self.path, &*guard)?;
        Ok(branch_name)
    }

    /// Runs automated `cargo test`, `cargo clippy`, and static security pattern review on an isolated branch.
    pub fn run_automated_verification(
        &self,
        repo_dir: &Path,
        proposal_id: Uuid,
    ) -> Result<VerificationReport> {
        // Ensure we are NOT modifying production main/master!
        if let Ok(branch) = git_output(repo_dir, &["rev-parse", "--abbrev-ref", "HEAD"]) {
            if branch == "main" || branch == "master" {
                bail!(
                    "Verification refused on protected branch '{branch}'. Switch to an isolated selfdev/ branch first."
                );
            }
        }

        let test_out = Command::new("cargo")
            .args(["test", "--workspace"])
            .current_dir(repo_dir)
            .output()
            .context("failed to execute cargo test")?;
        let cargo_test_ok = test_out.status.success();

        let clippy_out = Command::new("cargo")
            .args(["clippy", "--workspace", "--all-targets"])
            .current_dir(repo_dir)
            .output()
            .context("failed to execute cargo clippy")?;
        let cargo_clippy_ok = clippy_out.status.success();

        let security_findings = scan_diff_for_security_issues(repo_dir);
        let security_review_ok = security_findings.is_empty();

        let summary = format!(
            "cargo test: {} | cargo clippy: {} | security review: {} ({} finding(s))",
            if cargo_test_ok { "PASS" } else { "FAIL" },
            if cargo_clippy_ok { "PASS" } else { "FAIL" },
            if security_review_ok { "PASS" } else { "WARN" },
            security_findings.len()
        );

        let report = VerificationReport {
            cargo_test_ok,
            cargo_clippy_ok,
            security_review_ok,
            security_findings,
            summary: summary.clone(),
            checked_at: Utc::now(),
        };

        let mut guard = self.state.write();
        if let Some(prop) = guard.proposals.iter_mut().find(|p| p.id == proposal_id) {
            prop.test_report = Some(report.clone());
            prop.security_review_report = Some(summary);
            if cargo_test_ok && security_review_ok {
                prop.status = SelfDevStatus::TestsPassed;
            }
        }
        write_atomic_json(&self.path, &*guard)?;
        Ok(report)
    }

    /// Compares baseline vs candidate latency, RAM, and test pass-rate to detect regressions.
    pub fn compare_performance(
        &self,
        proposal_id: Uuid,
        baseline: PerfMetrics,
        candidate: PerfMetrics,
    ) -> Result<PerfComparison> {
        let latency_delta_ms = candidate.avg_latency_ms - baseline.avg_latency_ms;
        let ram_delta_mb = candidate.estimated_ram_mb - baseline.estimated_ram_mb;
        let pass_rate_delta_pct = candidate.test_pass_rate_pct - baseline.test_pass_rate_pct;

        let regression_detected = pass_rate_delta_pct < -0.5
            || latency_delta_ms > (baseline.avg_latency_ms * 0.15).max(100.0)
            || ram_delta_mb > 40.0;

        let summary = format!(
            "Latency {:+.1}ms | RAM {:+.1}MB | Pass rate {:+.1}% | Regression: {}",
            latency_delta_ms,
            ram_delta_mb,
            pass_rate_delta_pct,
            if regression_detected { "YES" } else { "NO" }
        );

        let comparison = PerfComparison {
            baseline,
            candidate,
            latency_delta_ms,
            ram_delta_mb,
            pass_rate_delta_pct,
            regression_detected,
            summary,
        };

        let mut guard = self.state.write();
        if let Some(prop) = guard.proposals.iter_mut().find(|p| p.id == proposal_id) {
            prop.perf_comparison = Some(comparison.clone());
            if !regression_detected && prop.status == SelfDevStatus::TestsPassed {
                prop.status = SelfDevStatus::Reviewed;
            }
        }
        write_atomic_json(&self.path, &*guard)?;
        Ok(comparison)
    }

    /// Approves a proposal and records a version entry.
    ///
    /// HARD FAIL-CLOSED SAFETY INVARIANT:
    /// Always returns `Err` when `explicit_user_permission == false`!
    pub fn approve_and_record_version(
        &self,
        proposal_id: Uuid,
        explicit_user_permission: bool,
        commit_hash: Option<String>,
    ) -> Result<VersionRecord> {
        if !explicit_user_permission {
            bail!(
                "BLOCKED: Controlled Self-Development NEVER applies changes without explicit_user_permission == true."
            );
        }

        let mut guard = self.state.write();
        let prop = guard
            .proposals
            .iter_mut()
            .find(|p| p.id == proposal_id)
            .ok_or_else(|| anyhow::anyhow!("Self-dev proposal {proposal_id} not found"))?;

        if let Some(ref perf) = prop.perf_comparison {
            if perf.regression_detected {
                bail!(
                    "BLOCKED: Performance/pass-rate regression detected ({}); resolve regression before applying.",
                    perf.summary
                );
            }
        }

        prop.status = SelfDevStatus::ApprovedByUser;
        let record = VersionRecord {
            id: Uuid::new_v4(),
            proposal_id: Some(prop.id),
            branch_name: prop.branch_name.clone(),
            commit_hash: commit_hash.unwrap_or_else(|| format!("approved-{}", &prop.id.to_string()[..8])),
            applied_at: Utc::now(),
            rolled_back: false,
            rollback_target: None,
            notes: format!("User explicitly approved proposal '{}'", prop.title),
        };
        prop.status = SelfDevStatus::Applied;
        guard.versions.insert(0, record.clone());
        write_atomic_json(&self.path, &*guard)?;
        Ok(record)
    }

    /// Rejects a proposal cleanly.
    pub fn reject_proposal(&self, proposal_id: Uuid, reason: &str) -> Result<()> {
        let mut guard = self.state.write();
        let prop = guard
            .proposals
            .iter_mut()
            .find(|p| p.id == proposal_id)
            .ok_or_else(|| anyhow::anyhow!("Self-dev proposal {proposal_id} not found"))?;
        prop.status = SelfDevStatus::Rejected;
        prop.security_review_report = Some(format!("Rejected by user: {reason}"));
        write_atomic_json(&self.path, &*guard)
    }

    /// Rolls back to a previous commit/version and records the rollback in version history.
    pub fn rollback_version(
        &self,
        repo_dir: Option<&Path>,
        target_commit: &str,
    ) -> Result<VersionRecord> {
        let target = target_commit.trim();
        if target.is_empty() {
            bail!("Rollback target commit cannot be empty");
        }
        // Reject git flag injection on target_commit.
        if target.starts_with('-')
            || !target
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/'))
        {
            bail!("Invalid rollback commit reference: '{target}'");
        }

        let mut git_note = format!("Recorded rollback to '{target}'");
        if let Some(dir) = repo_dir {
            let status = git_output(dir, &["status", "--porcelain"])?;
            if !status.is_empty() {
                bail!("Cannot run git rollback in dirty workspace; commit or stash changes first.");
            }
            let _ = git_output(dir, &["revert", "--no-edit", target])?;
            git_note = format!("Git reverted commit '{target}' cleanly");
        }

        let mut guard = self.state.write();
        for ver in &mut guard.versions {
            if ver.commit_hash == target {
                ver.rolled_back = true;
            }
        }
        if let Some(matching_prop_id) = guard
            .versions
            .iter()
            .find(|v| v.commit_hash == target)
            .and_then(|v| v.proposal_id)
        {
            if let Some(prop) = guard.proposals.iter_mut().find(|p| p.id == matching_prop_id) {
                prop.status = SelfDevStatus::RolledBack;
            }
        }

        let rollback_rec = VersionRecord {
            id: Uuid::new_v4(),
            proposal_id: None,
            branch_name: "rollback".into(),
            commit_hash: format!("rollback-{}", &Uuid::new_v4().to_string()[..8]),
            applied_at: Utc::now(),
            rolled_back: true,
            rollback_target: Some(target.to_string()),
            notes: git_note,
        };
        guard.versions.insert(0, rollback_rec.clone());
        write_atomic_json(&self.path, &*guard)?;
        Ok(rollback_rec)
    }
}

fn git_output(repo_dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(repo_dir)
        .output()
        .with_context(|| format!("failed to invoke git {:?}", args))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("git {:?} failed: {}", args, redact_secrets(stderr.trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn scan_diff_for_security_issues(repo_dir: &Path) -> Vec<String> {
    let mut findings = Vec::new();
    let Ok(diff) = git_output(repo_dir, &["diff", "--unified=0"]) else {
        return findings;
    };
    for line in diff.lines().filter(|l| l.starts_with('+') && !l.starts_with("+++")) {
        let lower = line.to_ascii_lowercase();
        if lower.contains("sk-proj-") || lower.contains("sk-ant-") || lower.contains("aiza") {
            findings.push("Potential hardcoded API key detected in diff".into());
        }
        if lower.contains("self_dev_require_approval = false") {
            findings.push("Forbidden disablement of self_dev_require_approval detected".into());
        }
        if lower.contains("danger_accept_invalid_certs") {
            findings.push("TLS certificate validation bypass detected".into());
        }
    }
    findings
}

fn slugify_branch(title: &str) -> String {
    let mut slug = String::new();
    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
        if slug.len() >= 28 {
            break;
        }
    }
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        "fix".to_string()
    } else {
        trimmed.to_string()
    }
}

fn normalize_error_bucket(err: &str) -> String {
    let scrubbed = redact_secrets(err.trim());
    let lower = scrubbed.to_ascii_lowercase();
    if lower.contains("timeout") {
        "provider_or_ui_timeout".into()
    } else if lower.contains("coordinate") || lower.contains("retry loop") {
        "coordinate_grounding_drift".into()
    } else if lower.contains("whisper") || lower.contains("stt") {
        "voice_stt_error".into()
    } else if lower.contains("mcp") {
        "mcp_transport_error".into()
    } else {
        scrubbed.chars().take(80).collect()
    }
}

fn map_bug_pattern_to_proposal(pattern: &str, count: usize) -> (String, String, Vec<String>) {
    match pattern {
        "provider_or_ui_timeout" => (
            "Adaptive timeout and retry backoff for slow responses".into(),
            format!("Observed {count} timeout failures; add adaptive retry with smaller image edge."),
            vec!["crates/drivesky-providers/src/client.rs".into()],
        ),
        "coordinate_grounding_drift" => (
            "Improve AX-first fallback on coordinate click misses".into(),
            format!("Observed {count} coordinate misses; tighten click neighborhood diff and AX fallback."),
            vec!["crates/drivesky-brain/src/planner.rs".into()],
        ),
        "voice_stt_error" => (
            "Harden local/cloud STT error recovery and Bangla prompt seeding".into(),
            format!("Observed {count} STT failures; improve loopback error diagnostics and fallback."),
            vec!["crates/drivesky-voice/src/stt.rs".into()],
        ),
        other => (
            format!("Investigate recurring failure: {other}"),
            format!("Pattern '{other}' occurred {count} times; add regression test and targeted guard."),
            vec!["crates/drivesky-brain/src/planner.rs".into()],
        ),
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
