//! Observability module — re-exports from observer.rs and adds the
//! Prometheus text-exposition observer used by the gateway `/metrics` endpoint.

pub use crate::observer::*;

use std::collections::BTreeMap;
use std::sync::Mutex;

/// Sub-module for trait-specific types.
pub mod traits {
    pub use crate::observer::ObserverMetric;
}

/// In-process Prometheus observer.
///
/// Records agent events/metrics as counters, gauges and summaries, and
/// renders them in the Prometheus text exposition format via [`Self::encode`].
/// The gateway exposes it at `/metrics` when built with the
/// `observability-prometheus` feature. No external dependencies or push
/// gateway are required; scraping is pull-based.
pub struct PrometheusObserver {
    inner: Mutex<Metrics>,
}

#[derive(Default)]
struct Metrics {
    /// Integer counters, keyed by `name` or `name{label="value",...}`.
    counters: BTreeMap<String, u64>,
    /// Floating-point counters (e.g. accumulated cost).
    float_counters: BTreeMap<String, f64>,
    /// Gauges (last observed value).
    gauges: BTreeMap<String, f64>,
    /// Summaries keyed by base name + labels: (sum, count).
    summaries: BTreeMap<String, (f64, u64)>,
}

impl crate::observer::Observer for PrometheusObserver {
    fn record_event(&self, event: &crate::observer::ObserverEvent) {
        use crate::observer::ObserverEvent::*;
        let mut m = self.inner.lock().unwrap();
        match event {
            AgentStart { provider, model } => {
                inc(
                    &mut m.counters,
                    &key(
                        "clawseed_agent_starts_total",
                        &[("provider", provider), ("model", model)],
                    ),
                    1,
                );
            }
            LlmRequest {
                provider, model, ..
            } => {
                inc(
                    &mut m.counters,
                    &key(
                        "clawseed_llm_requests_total",
                        &[("provider", provider), ("model", model)],
                    ),
                    1,
                );
            }
            LlmResponse {
                provider,
                model,
                duration,
                success,
                input_tokens,
                output_tokens,
                ..
            } => {
                let labels = [
                    ("provider", provider.as_str()),
                    ("model", model.as_str()),
                    ("success", if *success { "true" } else { "false" }),
                ];
                inc(
                    &mut m.counters,
                    &key("clawseed_llm_responses_total", &labels),
                    1,
                );
                observe(
                    &mut m.summaries,
                    "clawseed_llm_duration_seconds",
                    &[("provider", provider), ("model", model)],
                    duration.as_secs_f64(),
                );
                if let Some(tokens) = input_tokens {
                    inc(
                        &mut m.counters,
                        &key(
                            "clawseed_llm_input_tokens_total",
                            &[("provider", provider), ("model", model)],
                        ),
                        *tokens,
                    );
                }
                if let Some(tokens) = output_tokens {
                    inc(
                        &mut m.counters,
                        &key(
                            "clawseed_llm_output_tokens_total",
                            &[("provider", provider), ("model", model)],
                        ),
                        *tokens,
                    );
                }
            }
            AgentEnd {
                provider,
                model,
                duration,
                cost_usd,
                ..
            } => {
                inc(
                    &mut m.counters,
                    &key(
                        "clawseed_agent_ends_total",
                        &[("provider", provider), ("model", model)],
                    ),
                    1,
                );
                observe(
                    &mut m.summaries,
                    "clawseed_agent_duration_seconds",
                    &[("provider", provider), ("model", model)],
                    duration.as_secs_f64(),
                );
                if let Some(cost) = cost_usd {
                    add_float(
                        &mut m.float_counters,
                        &key(
                            "clawseed_cost_usd_total",
                            &[("provider", provider), ("model", model)],
                        ),
                        *cost,
                    );
                }
            }
            ToolCallStart { tool, .. } => {
                inc(
                    &mut m.counters,
                    &key("clawseed_tool_calls_started_total", &[("tool", tool)]),
                    1,
                );
            }
            ToolCall {
                tool,
                duration,
                success,
            } => {
                let labels = [
                    ("tool", tool.as_str()),
                    ("success", if *success { "true" } else { "false" }),
                ];
                inc(
                    &mut m.counters,
                    &key("clawseed_tool_calls_total", &labels),
                    1,
                );
                observe(
                    &mut m.summaries,
                    "clawseed_tool_duration_seconds",
                    &[("tool", tool)],
                    duration.as_secs_f64(),
                );
            }
            TurnComplete => {
                inc(&mut m.counters, "clawseed_turns_complete_total", 1);
            }
            HeartbeatTick => {
                inc(&mut m.counters, "clawseed_heartbeat_ticks_total", 1);
            }
            CacheHit {
                cache_type,
                tokens_saved,
            } => {
                inc(
                    &mut m.counters,
                    &key("clawseed_cache_hits_total", &[("cache_type", cache_type)]),
                    1,
                );
                inc(
                    &mut m.counters,
                    &key(
                        "clawseed_cache_tokens_saved_total",
                        &[("cache_type", cache_type)],
                    ),
                    *tokens_saved,
                );
            }
            CacheMiss { cache_type } => {
                inc(
                    &mut m.counters,
                    &key("clawseed_cache_misses_total", &[("cache_type", cache_type)]),
                    1,
                );
            }
            Error { component, .. } => {
                inc(
                    &mut m.counters,
                    &key("clawseed_errors_total", &[("component", component)]),
                    1,
                );
            }
        }
    }

    fn record_metric(&self, metric: &crate::observer::ObserverMetric) {
        use crate::observer::ObserverMetric::*;
        let mut m = self.inner.lock().unwrap();
        match metric {
            RequestLatency(duration) => {
                observe(
                    &mut m.summaries,
                    "clawseed_request_latency_seconds",
                    &[],
                    duration.as_secs_f64(),
                );
            }
            TokensUsed(tokens) => {
                inc(&mut m.counters, "clawseed_tokens_used_total", *tokens);
            }
            ActiveSessions(count) => {
                m.gauges
                    .insert("clawseed_active_sessions".into(), *count as f64);
            }
        }
    }

    fn name(&self) -> &str {
        "prometheus"
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

impl PrometheusObserver {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(Metrics::default()),
        }
    }

    /// Render all recorded metrics in the Prometheus text exposition format.
    pub fn encode(&self) -> String {
        let m = self.inner.lock().unwrap();
        let mut out = String::new();

        let mut last_base = String::new();
        for (k, v) in &m.counters {
            emit_type(&mut out, &mut last_base, k, "counter");
            out.push_str(&format!("{k} {v}\n"));
        }
        for (k, v) in &m.float_counters {
            emit_type(&mut out, &mut last_base, k, "counter");
            out.push_str(&format!("{k} {v}\n"));
        }
        for (k, v) in &m.gauges {
            emit_type(&mut out, &mut last_base, k, "gauge");
            out.push_str(&format!("{k} {v}\n"));
        }
        for (k, (sum, count)) in &m.summaries {
            let base = base_name(k);
            if base != last_base {
                out.push_str(&format!("# TYPE {base} summary\n"));
                last_base = base.to_string();
            }
            let suffix = label_suffix(k);
            out.push_str(&format!("{base}_sum{suffix} {sum}\n"));
            out.push_str(&format!("{base}_count{suffix} {count}\n"));
        }
        out
    }
}

impl Default for PrometheusObserver {
    fn default() -> Self {
        Self::new()
    }
}

/// Create an observer based on configuration.
/// Currently returns a NoopObserver regardless of config.
pub fn create_observer(
    _config: &clawseed_config::schema::Config,
) -> Box<dyn crate::observer::Observer> {
    Box::new(crate::observer::NoopObserver)
}

// ── internal helpers ────────────────────────────────────────────────────────

fn inc(counters: &mut BTreeMap<String, u64>, key: &str, by: u64) {
    *counters.entry(key.to_string()).or_insert(0) += by;
}

fn add_float(counters: &mut BTreeMap<String, f64>, key: &str, by: f64) {
    *counters.entry(key.to_string()).or_insert(0.0) += by;
}

fn observe(
    summaries: &mut BTreeMap<String, (f64, u64)>,
    base: &str,
    labels: &[(&str, &str)],
    value: f64,
) {
    let entry = summaries.entry(key(base, labels)).or_insert((0.0, 0));
    entry.0 += value;
    entry.1 += 1;
}

/// Build a metric key with Prometheus label syntax.
fn key(base: &str, labels: &[(&str, &str)]) -> String {
    if labels.is_empty() {
        return base.to_string();
    }
    let inner: Vec<String> = labels
        .iter()
        .map(|(k, v)| format!("{k}=\"{}\"", escape_label_value(v)))
        .collect();
    format!("{base}{{{}}}", inner.join(","))
}

fn escape_label_value(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

fn base_name(key: &str) -> &str {
    key.split('{').next().unwrap_or(key)
}

fn label_suffix(key: &str) -> &str {
    match key.find('{') {
        Some(idx) => &key[idx..],
        None => "",
    }
}

fn emit_type(out: &mut String, last_base: &mut String, key: &str, kind: &str) {
    let base = base_name(key);
    if base != last_base {
        out.push_str(&format!("# TYPE {base} {kind}\n"));
        *last_base = base.to_string();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::observer::{Observer, ObserverEvent, ObserverMetric};
    use std::time::Duration;

    #[test]
    fn heartbeat_renders_exact_counter_line() {
        let obs = PrometheusObserver::new();
        obs.record_event(&ObserverEvent::HeartbeatTick);
        let text = obs.encode();
        assert!(text.contains("clawseed_heartbeat_ticks_total 1"), "{text}");
        assert!(
            text.contains("# TYPE clawseed_heartbeat_ticks_total counter"),
            "{text}"
        );
    }

    #[test]
    fn tool_calls_record_success_and_duration() {
        let obs = PrometheusObserver::new();
        obs.record_event(&ObserverEvent::ToolCall {
            tool: "shell".into(),
            duration: Duration::from_millis(1500),
            success: true,
        });
        obs.record_event(&ObserverEvent::ToolCall {
            tool: "shell".into(),
            duration: Duration::from_millis(500),
            success: false,
        });
        let text = obs.encode();
        assert!(
            text.contains("clawseed_tool_calls_total{tool=\"shell\",success=\"true\"} 1"),
            "{text}"
        );
        assert!(
            text.contains("clawseed_tool_calls_total{tool=\"shell\",success=\"false\"} 1"),
            "{text}"
        );
        assert!(
            text.contains("clawseed_tool_duration_seconds_sum{tool=\"shell\"} 2"),
            "{text}"
        );
        assert!(
            text.contains("clawseed_tool_duration_seconds_count{tool=\"shell\"} 2"),
            "{text}"
        );
    }

    #[test]
    fn gauges_and_metrics_render() {
        let obs = PrometheusObserver::new();
        obs.record_metric(&ObserverMetric::ActiveSessions(3));
        obs.record_metric(&ObserverMetric::TokensUsed(120));
        obs.record_metric(&ObserverMetric::RequestLatency(Duration::from_millis(200)));
        let text = obs.encode();
        assert!(
            text.contains("# TYPE clawseed_active_sessions gauge"),
            "{text}"
        );
        assert!(text.contains("clawseed_active_sessions 3"), "{text}");
        assert!(text.contains("clawseed_tokens_used_total 120"), "{text}");
        assert!(
            text.contains("clawseed_request_latency_seconds_count 1"),
            "{text}"
        );
    }

    #[test]
    fn label_values_are_escaped() {
        let obs = PrometheusObserver::new();
        obs.record_event(&ObserverEvent::Error {
            component: "a\"b\\c".into(),
            message: "ignored".into(),
        });
        let text = obs.encode();
        assert!(text.contains("component=\"a\\\"b\\\\c\""), "{text}");
    }

    #[test]
    fn empty_observer_encodes_empty_string() {
        assert_eq!(PrometheusObserver::new().encode(), "");
    }
}
