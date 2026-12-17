//! `drivesky-brain` — DriveSky AI Agent Engine, Self-Improvement Learning Engine,
//! Dedicated Brain Development Agent, and User-Permission-Gated Controlled Self-Development Pipeline.

pub mod brain_dev;
pub mod learning;
pub mod planner;
pub mod self_dev;

pub use brain_dev::{
    BrainDevAgent, DetectedWeakness, ImprovementProposal, IntelligenceReport, ProviderBenchmark,
    SandboxTestResult,
};
pub use learning::{
    FeatureSuggestion, LearnedWorkflow, LearningEngine, LearningSnapshot, MistakePattern,
    ProviderPerfStat, TaskMetrics, UserCorrection,
};
pub use planner::{ConfirmRequest, DriveSkyEngine, EngineEvent, click_neighborhood_mean_diff};
pub use self_dev::{
    PerfComparison, PerfMetrics, SelfDevPipeline, SelfDevProposal, SelfDevState, SelfDevStatus,
    VerificationReport, VersionRecord,
};

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use drivesky_core::{DriveSkyConfig, OperatingMode, ProviderKind, TaskStatus};
    use drivesky_mcp::McpBridge;
    use drivesky_os::MockBackend;
    use drivesky_safety::{SafetyAction, SafetyGate, SafetyVerdict};
    use drivesky_voice::contains_bengali_script;
    use uuid::Uuid;

    use super::*;

    fn temp_dir(prefix: &str) -> PathBuf {
        std::env::temp_dir().join(format!("drivesky_brain_{prefix}_{}", Uuid::new_v4()))
    }

    fn make_engine(dir: &PathBuf, mode: OperatingMode) -> (Arc<DriveSkyEngine>, Arc<MockBackend>) {
        let mut cfg = DriveSkyConfig::default();
        cfg.general.default_mode = mode;
        cfg.models.planner_provider = ProviderKind::Demo;
        cfg.models.planner_model = "drivesky-demo".into();
        cfg.safety.drive_consent = true;
        let mock = Arc::new(MockBackend::new());
        let engine = Arc::new(DriveSkyEngine::new(cfg, dir, mock.clone()).unwrap());
        (engine, mock)
    }

    #[tokio::test]
    async fn bangla_open_chrome_and_repeat_last_task_work_with_zero_api_calls() {
        let dir = temp_dir("bangla_open_repeat");
        let (engine, mock) = make_engine(&dir, OperatingMode::Drive);

        // 1. "আমার কম্পিউটারে Chrome ওপেন করো।" -> instant open Chrome (0 cloud API calls!)
        let rec1 = engine
            .run_task("আমার কম্পিউটারে Chrome ওপেন করো।", None)
            .await
            .unwrap();
        assert_eq!(rec1.status, TaskStatus::Done);
        assert!(rec1.used_instant_command);
        assert_eq!(rec1.tokens_in, 0);
        assert_eq!(mock.opened_targets(), vec!["Chrome".to_string()]);
        assert!(engine.learning().metrics().total_api_calls_saved >= 1);

        // 2. "আগের কাজটা আবার করো।" -> replays opening Chrome!
        let rec2 = engine.run_task("আগের কাজটা আবার করো।", None).await.unwrap();
        assert_eq!(rec2.status, TaskStatus::Done);
        assert_eq!(mock.opened_targets().len(), 2);
        assert_eq!(mock.opened_targets()[1], "Chrome");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn bangla_screen_visual_diagnosis_replies_in_natural_bangla() {
        let dir = temp_dir("bangla_diag");
        let (engine, _mock) = make_engine(&dir, OperatingMode::Guide);

        let rec = engine
            .run_task("আমার screen দেখে বলো কী সমস্যা হয়েছে।", None)
            .await
            .unwrap();
        assert_eq!(rec.status, TaskStatus::Done);
        let ans = rec.answer_text.expect("expected Bengali diagnosis answer");
        assert!(
            contains_bengali_script(&ans),
            "expected Bengali script response, got: {ans}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn opensky_show_numbers_and_click_1_with_interactive_confirmation() {
        let dir = temp_dir("show_numbers");
        let (engine, mock) = make_engine(&dir, OperatingMode::Background);

        // Subscribe before running so we receive DrawAnnotations and ConfirmRequired events
        let mut rx = engine.subscribe();

        // 1. "show numbers" -> zero-LLM local AX enumeration + numbered annotations
        let show = engine.run_task("show numbers", None).await.unwrap();
        assert_eq!(show.status, TaskStatus::Done);
        assert!(show.used_instant_command);
        assert_eq!(engine.numbered_controls().len(), 3);

        // Spawn helper to auto-approve the ConfirmRequired event for clicking "Submit" (risky label!)
        let engine_for_confirm = Arc::clone(&engine);
        let approver = tokio::spawn(async move {
            while let Ok(ev) = rx.recv().await {
                if let EngineEvent::ConfirmRequired(req) = ev {
                    engine_for_confirm.resolve_confirmation(req.id, true);
                    break;
                }
            }
        });

        // 2. "click 1" -> activates element #1 ("Submit") after user approves ConfirmPill
        let click_rec = engine.run_task("click 1", None).await.unwrap();
        let _ = approver.await;
        assert_eq!(click_rec.status, TaskStatus::Done);
        assert!(!mock.recorded_actions().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn guide_mode_refuses_mutating_and_dry_run_never_posts_real_input() {
        let dir = temp_dir("modes");
        let (engine, mock) = make_engine(&dir, OperatingMode::Guide);

        // Guide mode refuses mutating command ("open Chrome")
        let guide_rec = engine
            .run_task("আমার কম্পিউটারে Chrome ওপেন করো।", Some(OperatingMode::Guide))
            .await
            .unwrap();
        assert_eq!(guide_rec.status, TaskStatus::Failed);
        assert!(mock.opened_targets().is_empty());
        assert!(mock.recorded_actions().is_empty());

        // Dry-run mode previews cleanly WITHOUT opening apps or posting OS input!
        let dry_rec = engine
            .run_task("আমার কম্পিউটারে Chrome ওপেন করো।", Some(OperatingMode::DryRun))
            .await
            .unwrap();
        assert_eq!(dry_rec.status, TaskStatus::Done);
        assert!(mock.opened_targets().is_empty());
        assert!(mock.recorded_actions().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn safety_gate_denies_destructive_powershell_and_unix_commands() {
        let mut gate = SafetyGate::new(drivesky_core::config::SafetyConfig::default());
        assert!(matches!(
            gate.evaluate(&SafetyAction::Shell {
                command: "rm -rf /".into()
            }),
            SafetyVerdict::Deny { .. }
        ));
        assert!(matches!(
            gate.evaluate(&SafetyAction::Shell {
                command: "Remove-Item -Recurse -Force C:\\".into()
            }),
            SafetyVerdict::Deny { .. }
        ));

        let dir = temp_dir("mcp_act_deny");
        let (engine, _) = make_engine(&dir, OperatingMode::Drive);
        let res = engine
            .act(vec!["type \"rm -rf /\\n\"".into()])
            .await
            .unwrap();
        assert_eq!(res.denied, 1);
        assert_eq!(res.executed, 0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn self_improvement_learning_brain_dev_and_controlled_self_dev_pipeline() {
        let dir = temp_dir("self_improve");
        let (engine, _) = make_engine(&dir, OperatingMode::DryRun);
        let learning = engine.learning();

        // Record corrections & save local workflow
        let corr = learning
            .record_user_correction("ভিস কোড", "VS Code", Some("VS Code"))
            .unwrap();
        assert!(corr.is_bangla);
        assert!(!learning.asr_correction_rules().is_empty());

        let wf = learning
            .save_workflow(
                "open workspace",
                vec!["open workspace".into()],
                vec!["open notepad".into()],
                Some("Notepad".into()),
            )
            .unwrap();
        assert_eq!(wf.steps.len(), 1);
        assert!(learning.lookup_cached_workflow("open workspace").is_some());

        // Pause prevents new corrections from being stored
        learning.set_paused(true).unwrap();
        assert!(learning.is_paused());
        let before_count = learning.inspect_all().corrections.len();
        learning
            .record_user_correction("ignored", "ignored_fix", None)
            .unwrap();
        assert_eq!(learning.inspect_all().corrections.len(), before_count);
        learning.set_paused(false).unwrap();

        // Run a couple tasks so BrainDevAgent can evaluate real history
        let _ = engine.run_task("scroll down", None).await.unwrap();
        let _ = engine.run_task("list workflows", None).await.unwrap();

        let mut report = engine
            .brain_dev()
            .evaluate_intelligence(&engine.store().list_tasks(), learning);
        assert!(report.iq_score <= 100);
        assert!(!report.proposals.is_empty());

        // Sandbox test proposal before approval
        let sandbox = engine
            .brain_dev()
            .test_proposal_sandbox(&mut report.proposals[0]);
        assert!(sandbox.passed);
        assert!(report.proposals[0].sandbox_verified);

        // Delete all learning data works cleanly
        learning.delete_all_learning_data().unwrap();
        assert!(learning.inspect_all().corrections.is_empty());
        assert!(learning.list_workflows().is_empty());

        // Controlled Self-Development Pipeline:
        // MUST REFUSE unapproved apply (explicit_user_permission == false -> Err!)
        let self_dev = engine.self_dev();
        let prop = self_dev
            .add_proposal(
                "Fix coordinate drift on HiDPI displays",
                "coordinate_grounding_drift",
                "Prefer AX bounding boxes before pixel clicks",
                vec!["crates/drivesky-brain/src/planner.rs".into()],
            )
            .unwrap();
        assert!(prop.branch_name.starts_with("selfdev/"));

        let unapproved = self_dev.approve_and_record_version(prop.id, false, None);
        assert!(
            unapproved.is_err(),
            "Controlled Self-Development MUST fail closed when explicit_user_permission == false"
        );

        // Compare performance with no regression
        let perf = self_dev
            .compare_performance(
                prop.id,
                PerfMetrics {
                    avg_latency_ms: 850.0,
                    estimated_ram_mb: 55.0,
                    test_pass_rate_pct: 100.0,
                },
                PerfMetrics {
                    avg_latency_ms: 720.0,
                    estimated_ram_mb: 52.0,
                    test_pass_rate_pct: 100.0,
                },
            )
            .unwrap();
        assert!(!perf.regression_detected);

        // Explicitly approved -> succeeds & records version, then rollback records cleanly!
        let ver = self_dev
            .approve_and_record_version(prop.id, true, Some("abc1234".into()))
            .unwrap();
        assert_eq!(ver.commit_hash, "abc1234");
        assert!(!ver.rolled_back);

        let rb = self_dev.rollback_version(None, "abc1234").unwrap();
        assert!(rb.rolled_back);
        assert_eq!(rb.rollback_target.as_deref(), Some("abc1234"));
        assert!(self_dev.list_versions().len() >= 2);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
