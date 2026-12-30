//! Hook resolution and tool execution for agent turns.

use super::Agent;
use super::TurnEvent;
use super::turn::TurnEventSink;
use crate::context::AgentToolContext;
use crate::dispatcher::{ParsedToolCall, ToolExecutionResult};
use crate::observer::ObserverEvent;
use clawseed_api::tool::ToolResult;
use std::future::Future;
use std::time::Instant;
use tokio_util::sync::CancellationToken;

fn cancellation_requested(token: Option<&CancellationToken>) -> bool {
    token.is_some_and(CancellationToken::is_cancelled)
}

async fn await_cancellable<F, T>(future: F, token: Option<&CancellationToken>) -> Option<T>
where
    F: Future<Output = T>,
{
    match token {
        Some(token) => tokio::select! {
            biased;
            () = token.cancelled() => None,
            output = future => Some(output),
        },
        None => Some(future.await),
    }
}

fn validated_presentation(
    tool_name: &str,
    presentation: Option<clawseed_api::tool::ToolPresentation>,
) -> Option<clawseed_api::tool::ToolPresentation> {
    presentation.and_then(|presentation| match presentation.validate() {
        Ok(()) => Some(presentation),
        Err(error) => {
            tracing::warn!(tool = tool_name, %error, "discarding invalid tool presentation");
            None
        }
    })
}

/// Ensure model-facing tool text names every media id produced by the call,
/// so the model can reference it (for example `read_image(media_id=...)`).
fn append_media_metadata(mut output: String, media: &[clawseed_api::media::MediaRef]) -> String {
    for item in media {
        if !output.contains(&item.media_id) {
            output.push('\n');
            output.push_str(&format!("{} media_id={}", item.describe(), item.media_id));
        }
    }
    output
}

/// A tool call resolved through before-hooks, ready for execution.
struct ResolvedToolCall {
    name: String,
    args: serde_json::Value,
    /// Set when a before-hook cancelled this call; `output` contains the reason.
    cancelled: bool,
    /// Set when the provider returned arguments that could not be decoded.
    argument_error: Option<String>,
    output: String,
    tool_call_id: Option<String>,
}

impl Agent {
    async fn approval_denied(
        &self,
        tool_call_id: Option<String>,
        name: &str,
        arguments: &serde_json::Value,
    ) -> Option<ToolExecutionResult> {
        if let Some(gate) = self.approval_gate.as_ref() {
            let call = clawseed_api::hook::ToolCall {
                id: tool_call_id.clone().unwrap_or_default(),
                name: name.to_string(),
                arguments: arguments.clone(),
            };
            return match gate.request_approval(&call).await {
                clawseed_api::hook::ApprovalDecision::Allow => None,
                clawseed_api::hook::ApprovalDecision::Deny(reason) => Some(ToolExecutionResult {
                    name: name.to_string(),
                    output: format!("Denied by approval gate: {reason}"),
                    success: false,
                    tool_call_id,
                    presentation: None,
                    media: Vec::new(),
                    model_visible_media: false,
                }),
            };
        }

        // Without an interactive gate, enforce the permission mode statically:
        // read-only mode runs only read-only calls; "none" runs nothing.
        let allowed = match self.autonomy_level {
            clawseed_config::schema::AutonomyLevel::Full => true,
            clawseed_config::schema::AutonomyLevel::ReadOnly => {
                crate::security::is_read_only_tool_call(name, arguments)
            }
            clawseed_config::schema::AutonomyLevel::None => false,
        };
        if allowed {
            return None;
        }
        let mode = match self.autonomy_level {
            clawseed_config::schema::AutonomyLevel::Full => "full",
            clawseed_config::schema::AutonomyLevel::ReadOnly => "readonly",
            clawseed_config::schema::AutonomyLevel::None => "none",
        };
        Some(ToolExecutionResult {
            name: name.to_string(),
            output: format!(
                "Permission denied: permission mode '{mode}' requires approval for '{name}', but no interactive approval is available"
            ),
            success: false,
            tool_call_id,
            presentation: None,
            media: Vec::new(),
            model_visible_media: false,
        })
    }

    /// Build the tool context for a single tool execution.
    fn build_tool_context(
        &self,
        tool_call_id: Option<String>,
        progress_reporter: Option<clawseed_api::tool_context::ToolProgressReporter>,
    ) -> AgentToolContext {
        AgentToolContext::new(
            self.effective_tool_workspace().to_path_buf(),
            self.user_context.clone(),
            self.active_turn_id.clone(),
            tool_call_id,
            self.current_turn_attachments.clone(),
        )
        .with_home_dir(self.workspace_dir.clone())
        .with_path_policy(
            self.tool_extra_roots.clone(),
            self.tool_writable_roots.clone(),
            self.tool_bind_mounts.clone(),
        )
        .with_knowledge_namespace(
            self.config
                .memory_namespace
                .clone()
                .or_else(|| self.memory.accessible_namespaces().into_iter().next())
                .unwrap_or_else(|| "default".into()),
        )
        .with_media_admitter(self.media_admitter.clone())
        .with_plugin_reload_hook(self.plugin_reload_hook.clone())
        .with_progress_reporter(progress_reporter)
    }

    fn progress_reporter(
        sink: &TurnEventSink,
        tool_call_id: Option<String>,
        tool_name: &str,
    ) -> Option<clawseed_api::tool_context::ToolProgressReporter> {
        let tx = sink.sender()?.clone();
        let id = tool_call_id.unwrap_or_default();
        let name = tool_name.to_string();
        Some(std::sync::Arc::new(move |output: String| {
            let _ = tx.try_send(TurnEvent::ToolProgress {
                id: id.clone(),
                name: name.clone(),
                output,
            });
        }))
    }

    async fn execute_tool_call(
        &self,
        call: &ParsedToolCall,
        sink: &TurnEventSink,
    ) -> ToolExecutionResult {
        let start = Instant::now();

        if let Some(error) = &call.argument_error {
            return ToolExecutionResult {
                name: call.name.clone(),
                output: format!("Error: {error}"),
                success: false,
                tool_call_id: call.tool_call_id.clone(),
                presentation: None,
                media: Vec::new(),
                model_visible_media: false,
            };
        }

        // Hook: before_tool_call
        let mut tool_name = call.name.clone();
        let mut tool_args = call.arguments.clone();
        crate::tool_compat::normalize_tool_call(&mut tool_name, &mut tool_args);
        if let Some(ref hooks) = self.hook_runner {
            match hooks
                .run_before_tool_call(tool_name.clone(), tool_args.clone())
                .await
            {
                crate::hooks::HookRunnerResult::Continue { name, arguments } => {
                    tool_name = name;
                    tool_args = arguments;
                }
                crate::hooks::HookRunnerResult::Cancel(reason) => {
                    tracing::info!(tool = %call.name, %reason, "tool call cancelled by hook");
                    return ToolExecutionResult {
                        name: call.name.clone(),
                        output: format!("Cancelled by hook: {reason}"),
                        success: false,
                        tool_call_id: call.tool_call_id.clone(),
                        presentation: None,
                        media: Vec::new(),
                        model_visible_media: false,
                    };
                }
            }
        }

        if !self.tool_registry.is_call_allowed(&tool_name, &tool_args) {
            return ToolExecutionResult {
                name: tool_name.clone(),
                output: format!(
                    "Error: tool call '{}' is not allowed by the configured tool filter",
                    tool_name
                ),
                success: false,
                tool_call_id: call.tool_call_id.clone(),
                presentation: None,
                media: Vec::new(),
                model_visible_media: false,
            };
        }

        if let Some(denied) = self
            .approval_denied(call.tool_call_id.clone(), &tool_name, &tool_args)
            .await
        {
            return denied;
        }

        // Execute the tool
        let ctx = self.build_tool_context(
            call.tool_call_id.clone(),
            Self::progress_reporter(sink, call.tool_call_id.clone(), &tool_name),
        );
        let (result, success, presentation, media, model_visible_media) =
            if let Some(tool) = self.tool_registry.get_tool(&tool_name) {
                let exposes_media = tool.model_visible_media();
                match tool.execute(tool_args.clone(), &ctx).await {
                    Ok(r) => {
                        self.observer.record_event(&ObserverEvent::ToolCall {
                            tool: tool_name.clone(),
                            duration: start.elapsed(),
                            success: r.success,
                        });
                        let presentation = validated_presentation(&tool_name, r.presentation);
                        let media = r.media;
                        if r.success {
                            (
                                append_media_metadata(r.output, &media),
                                true,
                                presentation,
                                media,
                                exposes_media,
                            )
                        } else {
                            (
                                format!("Error: {}", r.error.unwrap_or(r.output)),
                                false,
                                presentation,
                                media,
                                false,
                            )
                        }
                    }
                    Err(e) => {
                        self.observer.record_event(&ObserverEvent::ToolCall {
                            tool: tool_name.clone(),
                            duration: start.elapsed(),
                            success: false,
                        });
                        (
                            format!("Error executing {}: {e}", tool_name),
                            false,
                            None,
                            Vec::new(),
                            false,
                        )
                    }
                }
            } else {
                (
                    format!("Unknown tool: {}", tool_name),
                    false,
                    None,
                    Vec::new(),
                    false,
                )
            };

        let duration = start.elapsed();

        // Hook: after_tool_call
        if let Some(ref hooks) = self.hook_runner {
            let tool_result_obj = ToolResult {
                media: media.clone(),
                success,
                output: result.clone(),
                error: None,
                presentation: presentation.clone(),
            };
            hooks
                .fire_after_tool_call(&tool_name, &tool_result_obj, duration)
                .await;
        }

        ToolExecutionResult {
            name: tool_name,
            output: result,
            success,
            tool_call_id: call.tool_call_id.clone(),
            presentation,
            media,
            model_visible_media,
        }
    }

    pub(super) async fn execute_tools(
        &self,
        calls: &[ParsedToolCall],
        cancel_token: Option<&CancellationToken>,
        sink: &TurnEventSink,
    ) -> Vec<ToolExecutionResult> {
        if cancellation_requested(cancel_token) {
            return Vec::new();
        }
        if calls.len() <= 1 {
            let mut results = Vec::with_capacity(calls.len());
            for call in calls {
                let Some(result) =
                    await_cancellable(self.execute_tool_call(call, sink), cancel_token).await
                else {
                    return Vec::new();
                };
                results.push(result);
            }
            return results;
        }

        // Multiple tool calls: run before-hooks serially, then execute in parallel
        let resolved = self.resolve_before_hooks(calls).await;
        if cancellation_requested(cancel_token) {
            return Vec::new();
        }
        // Interactive calls share a single pending-question slot in the
        // gateway; run them serially so one prompt cannot overwrite another.
        if resolved.iter().any(|call| call.name == "ask_user") {
            let mut results = Vec::with_capacity(resolved.len());
            for call in &resolved {
                let Some(result) =
                    await_cancellable(self.execute_resolved_tool(call, sink), cancel_token).await
                else {
                    return Vec::new();
                };
                results.push(result);
            }
            return results;
        }
        let futures: Vec<_> = resolved
            .iter()
            .map(|call| self.execute_resolved_tool(call, sink))
            .collect();
        let joined = futures_util::future::join_all(futures);
        await_cancellable(joined, cancel_token)
            .await
            .unwrap_or_default()
    }

    /// Resolve before-hooks for all tool calls (serially), returning the
    /// resolved names/args and whether each was cancelled.
    async fn resolve_before_hooks(&self, calls: &[ParsedToolCall]) -> Vec<ResolvedToolCall> {
        let mut resolved = Vec::with_capacity(calls.len());
        for call in calls {
            let mut tool_name = call.name.clone();
            let mut tool_args = call.arguments.clone();
            crate::tool_compat::normalize_tool_call(&mut tool_name, &mut tool_args);

            if let Some(error) = &call.argument_error {
                resolved.push(ResolvedToolCall {
                    name: call.name.clone(),
                    args: serde_json::Value::Null,
                    cancelled: false,
                    argument_error: Some(error.clone()),
                    output: String::new(),
                    tool_call_id: call.tool_call_id.clone(),
                });
                continue;
            }

            if let Some(ref hooks) = self.hook_runner {
                match hooks
                    .run_before_tool_call(tool_name.clone(), tool_args.clone())
                    .await
                {
                    crate::hooks::HookRunnerResult::Continue { name, arguments } => {
                        tool_name = name;
                        tool_args = arguments;
                    }
                    crate::hooks::HookRunnerResult::Cancel(reason) => {
                        tracing::info!(tool = %call.name, %reason, "tool call cancelled by hook");
                        resolved.push(ResolvedToolCall {
                            name: call.name.clone(),
                            args: serde_json::Value::Null,
                            cancelled: true,
                            argument_error: None,
                            output: format!("Cancelled by hook: {reason}"),
                            tool_call_id: call.tool_call_id.clone(),
                        });
                        continue;
                    }
                }
            }

            resolved.push(ResolvedToolCall {
                name: tool_name,
                args: tool_args,
                cancelled: false,
                argument_error: None,
                output: String::new(),
                tool_call_id: call.tool_call_id.clone(),
            });
        }
        resolved
    }

    /// Execute a single resolved tool call (no before-hooks, they already ran).
    async fn execute_resolved_tool(
        &self,
        resolved: &ResolvedToolCall,
        sink: &TurnEventSink,
    ) -> ToolExecutionResult {
        if let Some(error) = &resolved.argument_error {
            return ToolExecutionResult {
                name: resolved.name.clone(),
                output: format!("Error: {error}"),
                success: false,
                tool_call_id: resolved.tool_call_id.clone(),
                presentation: None,
                media: Vec::new(),
                model_visible_media: false,
            };
        }
        if resolved.cancelled {
            return ToolExecutionResult {
                name: resolved.name.clone(),
                output: resolved.output.clone(),
                success: false,
                tool_call_id: resolved.tool_call_id.clone(),
                presentation: None,
                media: Vec::new(),
                model_visible_media: false,
            };
        }

        if !self
            .tool_registry
            .is_call_allowed(&resolved.name, &resolved.args)
        {
            return ToolExecutionResult {
                name: resolved.name.clone(),
                output: format!(
                    "Error: tool call '{}' is not allowed by the configured tool filter",
                    resolved.name
                ),
                success: false,
                tool_call_id: resolved.tool_call_id.clone(),
                presentation: None,
                media: Vec::new(),
                model_visible_media: false,
            };
        }

        if let Some(denied) = self
            .approval_denied(
                resolved.tool_call_id.clone(),
                &resolved.name,
                &resolved.args,
            )
            .await
        {
            return denied;
        }

        let start = Instant::now();
        let ctx = self.build_tool_context(
            resolved.tool_call_id.clone(),
            Self::progress_reporter(sink, resolved.tool_call_id.clone(), &resolved.name),
        );
        let (result, success, presentation, media, model_visible_media) =
            if let Some(tool) = self.tool_registry.get_tool(&resolved.name) {
                let exposes_media = tool.model_visible_media();
                match tool.execute(resolved.args.clone(), &ctx).await {
                    Ok(r) => {
                        self.observer.record_event(&ObserverEvent::ToolCall {
                            tool: resolved.name.clone(),
                            duration: start.elapsed(),
                            success: r.success,
                        });
                        let presentation = validated_presentation(&resolved.name, r.presentation);
                        let media = r.media;
                        if r.success {
                            (
                                append_media_metadata(r.output, &media),
                                true,
                                presentation,
                                media,
                                exposes_media,
                            )
                        } else {
                            (
                                format!("Error: {}", r.error.unwrap_or(r.output)),
                                false,
                                presentation,
                                media,
                                false,
                            )
                        }
                    }
                    Err(e) => {
                        self.observer.record_event(&ObserverEvent::ToolCall {
                            tool: resolved.name.clone(),
                            duration: start.elapsed(),
                            success: false,
                        });
                        (
                            format!("Error executing {}: {e}", resolved.name),
                            false,
                            None,
                            Vec::new(),
                            false,
                        )
                    }
                }
            } else {
                (
                    format!("Unknown tool: {}", resolved.name),
                    false,
                    None,
                    Vec::new(),
                    false,
                )
            };

        let duration = start.elapsed();

        // Hook: after_tool_call
        if let Some(ref hooks) = self.hook_runner {
            let tool_result_obj = ToolResult {
                media: media.clone(),
                success,
                output: result.clone(),
                error: None,
                presentation: presentation.clone(),
            };
            hooks
                .fire_after_tool_call(&resolved.name, &tool_result_obj, duration)
                .await;
        }

        ToolExecutionResult {
            name: resolved.name.clone(),
            output: result,
            success,
            tool_call_id: resolved.tool_call_id.clone(),
            presentation,
            media,
            model_visible_media,
        }
    }
}
