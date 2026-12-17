use drivesky_core::{CoordinateSpace, DriveSkyConfig, ProviderKind};
use serde::{Deserialize, Serialize};

use crate::types::TaskComplexity;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteDecision {
    pub provider: ProviderKind,
    pub model: String,
    pub complexity: TaskComplexity,
    pub coordinate_space: CoordinateSpace,
    pub reason: String,
}

/// Complexity-based model router and USD cost estimator.
#[derive(Debug, Clone, Default)]
pub struct ModelRouter;

impl ModelRouter {
    pub fn new() -> Self {
        Self
    }

    /// Heuristic task complexity classifier used when the caller has not already assigned complexity.
    pub fn classify_complexity(request: &str, has_image: bool) -> TaskComplexity {
        let lower = request.trim().to_ascii_lowercase();
        let word_count = lower.split_whitespace().count();

        if word_count == 0 {
            return TaskComplexity::Simple;
        }

        const COMPLEX_SIGNALS: &[&str] = &[
            "refactor",
            "debug",
            "architect",
            "compare",
            "analyze",
            "spreadsheet",
            "workflow",
            "automate",
            "across",
            "multiple",
            "step by step",
            "and then",
            "after that",
            "write a script",
            "fix the bug",
            "pull request",
            "code review",
            "benchmark",
        ];

        if word_count >= 28 || COMPLEX_SIGNALS.iter().any(|kw| lower.contains(kw)) {
            return TaskComplexity::Complex;
        }

        const SIMPLE_SIGNALS: &[&str] = &[
            "click ",
            "press ",
            "close ",
            "minimize",
            "maximize",
            "focus ",
            "highlight ",
            "where is ",
            "point to ",
            "find the ",
            "what app",
            "what window",
            "scroll ",
            "open ",
            "switch to ",
        ];

        if word_count <= 10 && SIMPLE_SIGNALS.iter().any(|kw| lower.starts_with(kw) || lower.contains(kw)) {
            return TaskComplexity::Simple;
        }

        if word_count <= 6 && !has_image {
            return TaskComplexity::Simple;
        }

        TaskComplexity::Standard
    }

    /// Selects the best provider and model for `complexity`, preferring local Ollama/LM Studio
    /// for `Simple` tasks when enabled and available, while strictly honoring `local_only_mode`.
    pub fn select_route(
        &self,
        config: &DriveSkyConfig,
        complexity: TaskComplexity,
        local_available: bool,
    ) -> RouteDecision {
        // Hard privacy invariant: in Local-Only mode, never route to a cloud provider.
        if config.privacy.local_only_mode {
            let (provider, model, reason) = if config.models.planner_provider.is_local()
                && !config.models.planner_model.trim().is_empty()
            {
                if complexity == TaskComplexity::Simple
                    && config.models.complexity_routing_enabled
                    && local_available
                    && config.models.fast_local_provider.is_local()
                    && !config.models.fast_local_model.trim().is_empty()
                {
                    (
                        config.models.fast_local_provider,
                        config.models.fast_local_model.clone(),
                        "Local-Only mode: routed Simple task to fast local model".into(),
                    )
                } else {
                    (
                        config.models.planner_provider,
                        config.models.planner_model.clone(),
                        "Local-Only mode: using configured local planner".into(),
                    )
                }
            } else if local_available
                && config.models.fast_local_provider.is_local()
                && !config.models.fast_local_model.trim().is_empty()
            {
                (
                    config.models.fast_local_provider,
                    config.models.fast_local_model.clone(),
                    "Local-Only mode: redirected cloud planner to fast local model".into(),
                )
            } else {
                (
                    ProviderKind::Demo,
                    "drivesky-demo".into(),
                    "Local-Only mode: no local model reachable, falling back to offline Demo".into(),
                )
            };
            let coordinate_space = CoordinateSpace::for_model(provider, &model);
            return RouteDecision {
                provider,
                model,
                complexity,
                coordinate_space,
                reason,
            };
        }

        // Complexity routing: offload Simple tasks to local Ollama/LM Studio when enabled & available.
        if complexity == TaskComplexity::Simple
            && config.models.complexity_routing_enabled
            && local_available
            && matches!(
                config.models.fast_local_provider,
                ProviderKind::Ollama | ProviderKind::LmStudio | ProviderKind::Vllm
            )
            && !config.models.fast_local_model.trim().is_empty()
        {
            let provider = config.models.fast_local_provider;
            let model = config.models.fast_local_model.clone();
            return RouteDecision {
                provider,
                coordinate_space: CoordinateSpace::for_model(provider, &model),
                model,
                complexity,
                reason: "Simple task routed to fast local model for zero-cost low latency".into(),
            };
        }

        // Standard / Complex (or local unavailable): use primary planner.
        let provider = config.models.planner_provider;
        let model = if config.models.planner_model.trim().is_empty() {
            default_model_for_provider(provider).to_string()
        } else {
            config.models.planner_model.clone()
        };
        RouteDecision {
            provider,
            coordinate_space: CoordinateSpace::for_model(provider, &model),
            model,
            complexity,
            reason: format!("Routed {complexity:?} task to primary planner ({})", provider.vendor_name()),
        }
    }
}

pub fn default_model_for_provider(provider: ProviderKind) -> &'static str {
    match provider {
        ProviderKind::OpenAi => "gpt-4o",
        ProviderKind::Anthropic => "claude-sonnet-4-20250514",
        ProviderKind::Gemini => "gemini-2.5-flash",
        ProviderKind::OpenRouter => "anthropic/claude-sonnet-4",
        ProviderKind::Ollama => "qwen2.5vl:7b",
        ProviderKind::LmStudio => "qwen2.5-vl-7b-instruct",
        ProviderKind::Vllm => "Qwen/Qwen2.5-VL-7B-Instruct",
        ProviderKind::OpenAiCompatible => "default",
        ProviderKind::Demo => "drivesky-demo",
    }
}

/// Estimates USD cost for a request based on per-1M-token input/output pricing.
/// Local providers (`Ollama`, `LmStudio`, `Vllm`, `Demo`) always return `$0.0`.
pub fn estimate_cost_usd(
    provider: ProviderKind,
    model: &str,
    tokens_in: u64,
    tokens_out: u64,
) -> f64 {
    if provider.is_local() {
        return 0.0;
    }
    let (in_per_m, out_per_m) = pricing_per_million_tokens(provider, model);
    ((tokens_in as f64) * in_per_m + (tokens_out as f64) * out_per_m) / 1_000_000.0
}

fn pricing_per_million_tokens(provider: ProviderKind, model: &str) -> (f64, f64) {
    let m = model.to_ascii_lowercase();

    // Specific model pricing (USD per 1M input / output tokens).
    if m.contains("gpt-4o-mini") || m.contains("gpt-4.1-mini") || m.contains("gpt-4.1-nano") {
        return (0.15, 0.60);
    }
    if m.contains("gpt-4o") || m.contains("gpt-4.1") {
        return (2.50, 10.00);
    }
    if m.contains("o4-mini") || m.contains("o3-mini") {
        return (1.10, 4.40);
    }
    if m.contains("o3") || m.contains("gpt-5") {
        return (5.00, 15.00);
    }
    if m.contains("claude") && m.contains("haiku") {
        return (0.80, 4.00);
    }
    if m.contains("claude") && m.contains("opus") {
        return (15.00, 75.00);
    }
    if m.contains("claude") && m.contains("sonnet") {
        return (3.00, 15.00);
    }
    if m.contains("gemini") && m.contains("flash") {
        return (0.15, 0.60);
    }
    if m.contains("gemini") && m.contains("pro") {
        return (1.25, 10.00);
    }
    if m.contains("deepseek") {
        return (0.55, 2.19);
    }
    if m.contains("qwen") {
        return (0.40, 1.20);
    }

    match provider {
        ProviderKind::OpenAi => (2.50, 10.00),
        ProviderKind::Anthropic => (3.00, 15.00),
        ProviderKind::Gemini => (0.30, 1.20),
        ProviderKind::OpenRouter => (2.00, 8.00),
        ProviderKind::OpenAiCompatible => (0.50, 1.50),
        ProviderKind::Ollama | ProviderKind::LmStudio | ProviderKind::Vllm | ProviderKind::Demo => {
            (0.0, 0.0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn router_prefers_local_for_simple_and_falls_back_to_primary() {
        let router = ModelRouter::new();
        let mut cfg = DriveSkyConfig::default();
        cfg.models.planner_provider = ProviderKind::Anthropic;
        cfg.models.planner_model = "claude-sonnet-4-20250514".into();
        cfg.models.fast_local_provider = ProviderKind::Ollama;
        cfg.models.fast_local_model = "qwen2.5vl:7b".into();
        cfg.models.complexity_routing_enabled = true;

        // Simple + local available -> Ollama
        let simple = router.select_route(&cfg, TaskComplexity::Simple, true);
        assert_eq!(simple.provider, ProviderKind::Ollama);
        assert_eq!(simple.model, "qwen2.5vl:7b");

        // Simple + local unavailable -> fallback to primary Anthropic
        let fallback = router.select_route(&cfg, TaskComplexity::Simple, false);
        assert_eq!(fallback.provider, ProviderKind::Anthropic);

        // Complex -> primary Anthropic
        let complex = router.select_route(&cfg, TaskComplexity::Complex, true);
        assert_eq!(complex.provider, ProviderKind::Anthropic);

        // Local-Only mode NEVER routes to cloud even for Complex tasks
        cfg.privacy.local_only_mode = true;
        let airgapped = router.select_route(&cfg, TaskComplexity::Complex, true);
        assert!(airgapped.provider.is_local());
        assert_eq!(airgapped.provider, ProviderKind::Ollama);
    }

    #[test]
    fn cost_estimator_zero_for_local_and_accurate_for_cloud() {
        assert_eq!(estimate_cost_usd(ProviderKind::Ollama, "qwen2.5vl:7b", 10_000, 5_000), 0.0);
        assert_eq!(estimate_cost_usd(ProviderKind::Demo, "drivesky-demo", 10_000, 5_000), 0.0);

        // 1M input @ $3.00 + 1M output @ $15.00 = $18.00
        let claude = estimate_cost_usd(
            ProviderKind::Anthropic,
            "claude-sonnet-4-20250514",
            1_000_000,
            1_000_000,
        );
        assert!((claude - 18.0).abs() < 1e-6);

        // 1M input @ $0.15 + 1M output @ $0.60 = $0.75
        let gemini = estimate_cost_usd(ProviderKind::Gemini, "gemini-2.5-flash", 1_000_000, 1_000_000);
        assert!((gemini - 0.75).abs() < 1e-6);
    }

    #[test]
    fn complexity_classifier_distinguishes_simple_standard_complex() {
        assert_eq!(
            ModelRouter::classify_complexity("click Settings", true),
            TaskComplexity::Simple
        );
        assert_eq!(
            ModelRouter::classify_complexity(
                "Debug the failing test suite and refactor the authentication middleware across multiple crates",
                true
            ),
            TaskComplexity::Complex
        );
        assert_eq!(
            ModelRouter::classify_complexity("fill out the shipping form on this page", true),
            TaskComplexity::Standard
        );
    }
}
