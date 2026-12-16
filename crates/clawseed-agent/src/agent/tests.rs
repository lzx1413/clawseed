use super::Agent;
use anyhow::Result;
use async_trait::async_trait;
use clawseed_api::memory_traits::Memory;
use clawseed_api::provider::{ChatRequest, ChatResponse, ConversationMessage, Provider};
use clawseed_api::tool::{Tool, ToolResult};
use clawseed_api::user_profile::{UserContext, UserProfileStore};
use parking_lot::Mutex;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use crate::dispatcher::{NativeToolDispatcher, XmlToolDispatcher};
use crate::observer::Observer;

struct MockProvider {
    responses: Mutex<Vec<ChatResponse>>,
}

struct VisionMockProvider {
    responses: Mutex<Vec<ChatResponse>>,
}

struct ProfileInferenceProvider;

struct CountingInferenceProvider {
    responses: Mutex<Vec<anyhow::Result<ChatResponse>>>,
    inference_calls: Arc<AtomicUsize>,
}

#[async_trait]
impl Provider for MockProvider {
    async fn chat_with_system(
        &self,
        _system_prompt: Option<&str>,
        _message: &str,
        _model: &str,
        _temperature: Option<f64>,
    ) -> Result<String> {
        Ok("ok".into())
    }

    async fn chat(
        &self,
        _request: ChatRequest<'_>,
        _model: &str,
        _temperature: Option<f64>,
    ) -> Result<ChatResponse> {
        let mut guard = self.responses.lock();
        if guard.is_empty() {
            return Ok(ChatResponse {
                text: Some("done".into()),
                tool_calls: vec![],
                usage: None,
                reasoning_content: None,
                reasoning_blocks: Vec::new(),
                stop_reason: clawseed_api::provider::StopReason::EndTurn,
            });
        }
        Ok(guard.remove(0))
    }
}

#[async_trait]
impl Provider for VisionMockProvider {
    async fn chat_with_system(
        &self,
        _system_prompt: Option<&str>,
        _message: &str,
        _model: &str,
        _temperature: Option<f64>,
    ) -> Result<String> {
        Ok("ok".into())
    }

    async fn chat(
        &self,
        _request: ChatRequest<'_>,
        _model: &str,
        _temperature: Option<f64>,
    ) -> Result<ChatResponse> {
        let mut guard = self.responses.lock();
        if guard.is_empty() {
            return Ok(response(
                "done",
                clawseed_api::provider::StopReason::EndTurn,
            ));
        }
        Ok(guard.remove(0))
    }

    fn supports_image_attachments(&self, _model: &str) -> bool {
        true
    }
}

#[async_trait]
impl Provider for ProfileInferenceProvider {
    async fn background_chat(
        &self,
        _request: ChatRequest<'_>,
        model: &str,
        temperature: Option<f64>,
        _limits: clawseed_api::provider::BackgroundLimits,
    ) -> Result<ChatResponse> {
        Ok(response(
            &self.chat_with_system(None, "", model, temperature).await?,
            Default::default(),
        ))
    }

    async fn chat_with_system(
        &self,
        _system_prompt: Option<&str>,
        _message: &str,
        model: &str,
        _temperature: Option<f64>,
    ) -> Result<String> {
        assert_eq!(model, "learning-model");
        Ok(r#"{"items":[{"key":"preference.response_style","value":"concise","category":"preference","confidence":0.95,"expires_in_days":null}]}"#.into())
    }

    async fn chat(
        &self,
        _request: ChatRequest<'_>,
        model: &str,
        _temperature: Option<f64>,
    ) -> Result<ChatResponse> {
        assert_eq!(model, "chat-model");
        Ok(ChatResponse {
            text: Some("Understood.".into()),
            tool_calls: vec![],
            usage: None,
            reasoning_content: None,
            reasoning_blocks: Vec::new(),
            stop_reason: clawseed_api::provider::StopReason::EndTurn,
        })
    }
}

#[async_trait]
impl Provider for CountingInferenceProvider {
    async fn background_chat(
        &self,
        _request: ChatRequest<'_>,
        model: &str,
        temperature: Option<f64>,
        _limits: clawseed_api::provider::BackgroundLimits,
    ) -> Result<ChatResponse> {
        Ok(response(
            &self.chat_with_system(None, "", model, temperature).await?,
            Default::default(),
        ))
    }

    async fn chat_with_system(
        &self,
        _system_prompt: Option<&str>,
        _message: &str,
        _model: &str,
        _temperature: Option<f64>,
    ) -> Result<String> {
        self.inference_calls.fetch_add(1, Ordering::SeqCst);
        Ok(r#"{"items":[]}"#.into())
    }

    async fn chat(
        &self,
        _request: ChatRequest<'_>,
        _model: &str,
        _temperature: Option<f64>,
    ) -> Result<ChatResponse> {
        let mut responses = self.responses.lock();
        if responses.is_empty() {
            anyhow::bail!("unexpected provider call");
        }
        responses.remove(0)
    }
}

struct MockTool;

struct AttachmentCaptureTool {
    counts: Arc<Mutex<Vec<usize>>>,
}

#[async_trait]
impl Tool for AttachmentCaptureTool {
    fn name(&self) -> &str {
        "capture_attachments"
    }

    fn description(&self) -> &str {
        "capture attachment count"
    }

    fn parameters_schema(&self) -> serde_json::Value {
        serde_json::json!({"type": "object"})
    }

    async fn execute(
        &self,
        _args: serde_json::Value,
        ctx: &dyn clawseed_api::tool_context::ToolContext,
    ) -> Result<ToolResult> {
        self.counts.lock().push(ctx.image_attachments().len());
        Ok(ToolResult {
            media: Vec::new(),
            success: true,
            output: "captured".into(),
            error: None,
            presentation: None,
        })
    }
}

#[async_trait]
impl Tool for MockTool {
    fn name(&self) -> &str {
        "echo"
    }
    fn description(&self) -> &str {
        "echo"
    }
    fn parameters_schema(&self) -> serde_json::Value {
        serde_json::json!({"type": "object"})
    }

    async fn execute(
        &self,
        _args: serde_json::Value,
        _ctx: &dyn clawseed_api::tool_context::ToolContext,
    ) -> Result<ToolResult> {
        Ok(ToolResult {
            media: Vec::new(),
            success: true,
            output: "tool-out".into(),
            error: None,
            presentation: None,
        })
    }
}

fn make_memory() -> Arc<dyn Memory> {
    Arc::new(clawseed_memory::none::NoneMemory::new())
}

#[tokio::test]
async fn turn_without_tools_returns_text() {
    let provider = Box::new(MockProvider {
        responses: Mutex::new(vec![ChatResponse {
            text: Some("hello".into()),
            tool_calls: vec![],
            usage: None,
            reasoning_content: None,
            reasoning_blocks: Vec::new(),
            stop_reason: clawseed_api::provider::StopReason::EndTurn,
        }]),
    });

    let observer: Arc<dyn Observer> = Arc::new(crate::observer::NoopObserver);
    let mut agent = Agent::builder()
        .provider(provider)
        .tools(vec![Box::new(MockTool)])
        .memory(make_memory())
        .observer(observer)
        .tool_dispatcher(Box::new(XmlToolDispatcher))
        .workspace_dir(std::path::PathBuf::from("/tmp"))
        .build()
        .expect("agent builder should succeed");

    let response = agent.turn("hi").await.unwrap();
    assert_eq!(response, "hello");
}

#[tokio::test(start_paused = true)]
async fn completed_turn_schedules_profile_inference() {
    let dir = tempfile::tempdir().unwrap();
    let store =
        Arc::new(clawseed_memory::user_profile::SqliteUserProfileStore::new(dir.path()).unwrap());
    let observer: Arc<dyn Observer> = Arc::new(crate::observer::NoopObserver);
    let user_model_config = clawseed_config::schema::UserModelConfig {
        auto_infer: true,
        ..Default::default()
    };
    let mut agent = Agent::builder()
        .provider(Box::new(ProfileInferenceProvider))
        .model_name("chat-model".into())
        .tools(vec![Box::new(MockTool)])
        .memory(make_memory())
        .observer(observer)
        .tool_dispatcher(Box::new(NativeToolDispatcher))
        .workspace_dir(dir.path().to_path_buf())
        .user_profile_store(store.clone())
        .user_context(UserContext {
            user_id: "owner".into(),
            session_id: Some("session-1".into()),
            persona_id: None,
        })
        .user_model_config(user_model_config)
        .build()
        .expect("agent builder should succeed");

    agent.memory_model = Some("learning-model".into());
    assert_eq!(
        agent.turn("Please keep responses concise.").await.unwrap(),
        "Understood."
    );

    tokio::time::advance(std::time::Duration::from_secs(179)).await;
    assert!(store.load("owner").await.unwrap().items.is_empty());
    agent.turn("Thanks.").await.unwrap();
    tokio::time::advance(std::time::Duration::from_secs(179)).await;
    assert!(store.load("owner").await.unwrap().items.is_empty());
    agent.shutdown_learning().await;
    let profile = store.load("owner").await.unwrap();
    assert_eq!(profile.items.len(), 1);
    assert_eq!(profile.items[0].key, "preference.response_style");
}

fn response(text: &str, stop_reason: clawseed_api::provider::StopReason) -> ChatResponse {
    ChatResponse {
        text: Some(text.into()),
        tool_calls: vec![],
        usage: None,
        reasoning_content: None,
        reasoning_blocks: Vec::new(),
        stop_reason,
    }
}

fn learning_test_agent(
    responses: Vec<anyhow::Result<ChatResponse>>,
) -> (Agent, Arc<AtomicUsize>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let store =
        Arc::new(clawseed_memory::user_profile::SqliteUserProfileStore::new(dir.path()).unwrap());
    let observer: Arc<dyn Observer> = Arc::new(crate::observer::NoopObserver);
    let agent = Agent::builder()
        .provider(Box::new(CountingInferenceProvider {
            responses: Mutex::new(responses),
            inference_calls: calls.clone(),
        }))
        .tools(vec![])
        .memory(make_memory())
        .observer(observer)
        .tool_dispatcher(Box::new(NativeToolDispatcher))
        .workspace_dir(dir.path().to_path_buf())
        .user_profile_store(store)
        .user_context(UserContext {
            user_id: "owner".into(),
            session_id: Some("session-1".into()),
            persona_id: None,
        })
        .user_model_config(clawseed_config::schema::UserModelConfig {
            auto_infer: true,
            ..Default::default()
        })
        .build()
        .unwrap();
    (agent, calls, dir)
}

#[tokio::test(start_paused = true)]
async fn standard_and_streamed_turn_each_schedule_learning_once() {
    for streamed in [false, true] {
        let (mut agent, calls, _dir) =
            learning_test_agent(vec![Ok(response("done", Default::default()))]);
        if streamed {
            let (event_tx, _event_rx) = tokio::sync::mpsc::channel(8);
            agent
                .turn_streamed("Please keep responses concise.", event_tx, None, false)
                .await
                .unwrap();
        } else {
            agent.turn("Please keep responses concise.").await.unwrap();
        }
        agent.shutdown_learning().await;
        assert_eq!(calls.load(Ordering::SeqCst), 1, "streamed={streamed}");
    }
}

#[tokio::test]
async fn failed_and_cancelled_turns_do_not_schedule_learning() {
    let (mut failed_agent, failed_calls, _dir) =
        learning_test_agent(vec![Err(anyhow::anyhow!("provider failed"))]);
    assert!(
        failed_agent
            .turn("Please keep responses concise.")
            .await
            .is_err()
    );
    failed_agent.shutdown_learning().await;
    assert_eq!(failed_calls.load(Ordering::SeqCst), 0);

    let (mut cancelled_agent, cancelled_calls, _dir) =
        learning_test_agent(vec![Ok(response("unused", Default::default()))]);
    let cancellation = tokio_util::sync::CancellationToken::new();
    cancellation.cancel();
    let (event_tx, _event_rx) = tokio::sync::mpsc::channel(8);
    assert!(
        cancelled_agent
            .turn_streamed(
                "Please keep responses concise.",
                event_tx,
                Some(cancellation),
                false,
            )
            .await
            .is_err()
    );
    cancelled_agent.shutdown_learning().await;
    assert_eq!(cancelled_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test(start_paused = true)]
async fn truncated_turn_returns_without_automatic_continuation() {
    use clawseed_api::provider::StopReason;

    let (mut agent, calls, _dir) =
        learning_test_agent(vec![Ok(response("partial", StopReason::MaxTokens))]);
    assert_eq!(
        agent.turn("Please keep responses concise.").await.unwrap(),
        "partial"
    );
    agent.shutdown_learning().await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn turn_with_native_dispatcher_handles_tool_results_variant() {
    let provider = Box::new(MockProvider {
        responses: Mutex::new(vec![
            ChatResponse {
                text: Some(String::new()),
                tool_calls: vec![clawseed_api::provider::ToolCall {
                    id: "tc1".into(),
                    name: "echo".into(),
                    arguments: "{}".into(),
                }],
                usage: None,
                reasoning_content: None,
                reasoning_blocks: Vec::new(),
                stop_reason: clawseed_api::provider::StopReason::EndTurn,
            },
            ChatResponse {
                text: Some("done".into()),
                tool_calls: vec![],
                usage: None,
                reasoning_content: None,
                reasoning_blocks: Vec::new(),
                stop_reason: clawseed_api::provider::StopReason::EndTurn,
            },
        ]),
    });

    let observer: Arc<dyn Observer> = Arc::new(crate::observer::NoopObserver);
    let mut agent = Agent::builder()
        .provider(provider)
        .tools(vec![Box::new(MockTool)])
        .memory(make_memory())
        .observer(observer)
        .tool_dispatcher(Box::new(NativeToolDispatcher))
        .workspace_dir(std::path::PathBuf::from("/tmp"))
        .build()
        .expect("agent builder should succeed");

    let response = agent.turn("hi").await.unwrap();
    assert_eq!(response, "done");
    assert!(
        agent
            .history()
            .iter()
            .any(|msg| matches!(msg, ConversationMessage::ToolResults(_)))
    );
}

#[tokio::test]
async fn streamed_turn_passes_current_attachments_to_tools() {
    let provider = Box::new(VisionMockProvider {
        responses: Mutex::new(vec![
            ChatResponse {
                text: Some(String::new()),
                tool_calls: vec![clawseed_api::provider::ToolCall {
                    id: "tc-image".into(),
                    name: "capture_attachments".into(),
                    arguments: "{}".into(),
                }],
                usage: None,
                reasoning_content: None,
                reasoning_blocks: Vec::new(),
                stop_reason: clawseed_api::provider::StopReason::EndTurn,
            },
            response("done", clawseed_api::provider::StopReason::EndTurn),
        ]),
    });
    let counts = Arc::new(Mutex::new(Vec::new()));
    let observer: Arc<dyn Observer> = Arc::new(crate::observer::NoopObserver);
    let mut agent = Agent::builder()
        .provider(provider)
        .tools(vec![Box::new(AttachmentCaptureTool {
            counts: counts.clone(),
        })])
        .memory(make_memory())
        .observer(observer)
        .tool_dispatcher(Box::new(NativeToolDispatcher))
        .workspace_dir(std::path::PathBuf::from("/tmp"))
        .build()
        .expect("agent builder should succeed");
    let attachment = clawseed_api::provider::ImageAttachment {
        id: "att_0123456789abcdef0123456789abcdef".into(),
        mime_type: "image/png".into(),
        size_bytes: 1,
        width: 1,
        height: 1,
        resolved_path: None,
    };
    let (event_tx, _event_rx) = tokio::sync::mpsc::channel(8);

    agent
        .turn_streamed_with_media(
            "inspect this image",
            vec![attachment],
            Vec::new(),
            event_tx,
            None,
            false,
        )
        .await
        .unwrap();

    assert_eq!(*counts.lock(), vec![1]);
}

#[test]
fn builder_allowed_tools_none_keeps_all_tools() {
    let provider = Box::new(MockProvider {
        responses: Mutex::new(vec![]),
    });

    let observer: Arc<dyn Observer> = Arc::new(crate::observer::NoopObserver);
    let agent = Agent::builder()
        .provider(provider)
        .tools(vec![Box::new(MockTool)])
        .memory(make_memory())
        .observer(observer)
        .tool_dispatcher(Box::new(NativeToolDispatcher))
        .workspace_dir(std::path::PathBuf::from("/tmp"))
        .allowed_tools(None)
        .build()
        .expect("agent builder should succeed");

    assert_eq!(agent.tool_registry.tool_specs().len(), 1);
    assert_eq!(agent.tool_registry.tool_specs()[0].name, "echo");
}

#[test]
fn builder_allowed_tools_some_filters_tools() {
    let provider = Box::new(MockProvider {
        responses: Mutex::new(vec![]),
    });

    let observer: Arc<dyn Observer> = Arc::new(crate::observer::NoopObserver);
    let agent = Agent::builder()
        .provider(provider)
        .tools(vec![Box::new(MockTool)])
        .memory(make_memory())
        .observer(observer)
        .tool_dispatcher(Box::new(NativeToolDispatcher))
        .workspace_dir(std::path::PathBuf::from("/tmp"))
        .allowed_tools(Some(vec!["nonexistent".to_string()]))
        .build()
        .expect("agent builder should succeed");

    assert!(agent.tool_registry.tool_specs().is_empty());
}

#[test]
fn builder_registers_profile_crud_tools_when_profile_store_is_available() {
    let dir = tempfile::tempdir().unwrap();
    let store =
        Arc::new(clawseed_memory::user_profile::SqliteUserProfileStore::new(dir.path()).unwrap());
    let observer: Arc<dyn Observer> = Arc::new(crate::observer::NoopObserver);
    let agent = Agent::builder()
        .provider(Box::new(MockProvider {
            responses: Mutex::new(vec![]),
        }))
        .tools(vec![])
        .memory(make_memory())
        .observer(observer)
        .tool_dispatcher(Box::new(NativeToolDispatcher))
        .workspace_dir(dir.path().to_path_buf())
        .user_profile_store(store)
        .user_context(UserContext {
            user_id: "owner".into(),
            session_id: None,
            persona_id: None,
        })
        .build()
        .expect("agent builder should succeed");

    let names = agent
        .tool_registry
        .tool_specs()
        .into_iter()
        .map(|spec| spec.name)
        .collect::<Vec<_>>();
    assert!(names.contains(&"user_profile_search".to_string()));
    assert!(names.contains(&"user_profile_change_plan".to_string()));
    assert!(names.contains(&"user_profile_apply_plan".to_string()));
    assert!(names.contains(&"user_profile_delete".to_string()));
    assert!(!names.contains(&"user_profile_undo".to_string()));
}

#[test]
fn add_remote_tools_no_duplicates_on_repeated_calls() {
    struct NamedMockTool {
        name: String,
    }
    #[async_trait]
    impl Tool for NamedMockTool {
        fn name(&self) -> &str {
            &self.name
        }
        fn description(&self) -> &str {
            "mock"
        }
        fn parameters_schema(&self) -> serde_json::Value {
            serde_json::json!({"type": "object"})
        }
        async fn execute(
            &self,
            _args: serde_json::Value,
            _ctx: &dyn clawseed_api::tool_context::ToolContext,
        ) -> Result<ToolResult> {
            Ok(ToolResult {
                media: Vec::new(),
                success: true,
                output: "ok".into(),
                error: None,
                presentation: None,
            })
        }
    }

    let provider = Box::new(MockProvider {
        responses: Mutex::new(vec![]),
    });
    let observer: Arc<dyn Observer> = Arc::new(crate::observer::NoopObserver);
    let mut agent = Agent::builder()
        .provider(provider)
        .tools(vec![])
        .memory(make_memory())
        .observer(observer)
        .tool_dispatcher(Box::new(XmlToolDispatcher))
        .workspace_dir(std::path::PathBuf::from("/tmp"))
        .build()
        .expect("agent builder should succeed");

    let make_named = |n: &str| -> Box<dyn Tool> {
        Box::new(NamedMockTool {
            name: n.to_string(),
        })
    };

    agent.add_remote_tools(
        vec![make_named("tool_a"), make_named("tool_b")],
        "s1".to_string(),
    );
    assert_eq!(agent.tool_registry.len(), 2);
    agent.add_remote_tools(
        vec![make_named("tool_a"), make_named("tool_b")],
        "s1".to_string(),
    );
    assert_eq!(agent.tool_registry.len(), 2);
}

#[test]
fn refresh_plugin_tools_swaps_plugin_entries_and_refreshes_filters() {
    use clawseed_api::tool_registry::ToolSource;

    struct NamedMockTool {
        name: String,
    }
    #[async_trait]
    impl Tool for NamedMockTool {
        fn name(&self) -> &str {
            &self.name
        }
        fn description(&self) -> &str {
            "mock"
        }
        fn parameters_schema(&self) -> serde_json::Value {
            serde_json::json!({"type": "object"})
        }
        async fn execute(
            &self,
            _args: serde_json::Value,
            _ctx: &dyn clawseed_api::tool_context::ToolContext,
        ) -> Result<ToolResult> {
            Ok(ToolResult {
                media: Vec::new(),
                success: true,
                output: "ok".into(),
                error: None,
                presentation: None,
            })
        }
    }

    let observer: Arc<dyn Observer> = Arc::new(crate::observer::NoopObserver);
    let mut agent = Agent::builder()
        .provider(Box::new(MockProvider {
            responses: Mutex::new(vec![]),
        }))
        .tools(vec![])
        .memory(make_memory())
        .observer(observer)
        .tool_dispatcher(Box::new(NativeToolDispatcher))
        .workspace_dir(std::path::PathBuf::from("/tmp"))
        .build()
        .expect("agent builder should succeed");

    let make_named = |n: &str| -> Box<dyn Tool> {
        Box::new(NamedMockTool {
            name: n.to_string(),
        })
    };
    agent
        .tool_registry
        .register(make_named("builtin_x"), ToolSource::BuiltIn);
    agent.tool_registry.register(
        make_named("p__one"),
        ToolSource::Plugin {
            plugin_id: "p".into(),
        },
    );
    agent.add_remote_tools(vec![make_named("remote_r")], "s1".to_string());

    let new_plugin: Arc<dyn Tool> = Arc::new(NamedMockTool {
        name: "p__two".into(),
    });
    let bundle = vec![Arc::clone(&new_plugin)];
    let mut sources = std::collections::HashMap::new();
    sources.insert(
        "p__two".to_string(),
        ToolSource::Plugin {
            plugin_id: "p".into(),
        },
    );

    agent.refresh_plugin_tools(
        &bundle,
        &sources,
        vec!["builtin_x".into(), "p__two".into()],
        vec![],
    );

    // Old plugin tool is gone; built-in and remote entries are untouched.
    let mut names = agent.tool_registry.all_tool_names();
    names.sort();
    assert_eq!(names, vec!["builtin_x", "p__two", "remote_r"]);
    assert_eq!(
        agent.tool_registry.get_entry("remote_r").unwrap().source,
        ToolSource::Remote {
            session: "s1".into()
        }
    );
    // Admission filters apply to the specs the model sees.
    let specs: Vec<String> = agent
        .tool_registry
        .tool_specs()
        .into_iter()
        .map(|spec| spec.name)
        .collect();
    assert_eq!(specs, vec!["builtin_x", "p__two"]);

    // A second refresh is idempotent; empty filters allow everything again.
    agent.refresh_plugin_tools(&bundle, &sources, vec![], vec![]);
    assert_eq!(agent.tool_registry.len(), 3);
    assert_eq!(agent.tool_registry.tool_specs().len(), 3);
}

#[tokio::test]
async fn skill_activation_updates_history_not_sentinel() {
    // Create a skill directory with manifest.toml + SKILL.md
    let dir = tempfile::tempdir().unwrap();
    let skill_dir = dir
        .path()
        .join(".clawseed")
        .join("skills")
        .join("test-skill");
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(
        skill_dir.join("manifest.toml"),
        r#"[skill]
name = "test-skill"
description = "A test skill"
"#,
    )
    .unwrap();
    std::fs::write(skill_dir.join("SKILL.md"), "# Test Skill\nDo the thing.\n").unwrap();

    // Load the skill index
    let skill_index = crate::skills::load_skill_index(dir.path());

    // Provider returns a tool call for Skill, then a final response
    let provider = Box::new(MockProvider {
        responses: Mutex::new(vec![
            ChatResponse {
                text: Some(String::new()),
                tool_calls: vec![clawseed_api::provider::ToolCall {
                    id: "tc-skill-1".into(),
                    name: "Skill".into(),
                    arguments: r#"{"skill": "test-skill"}"#.into(),
                }],
                usage: None,
                reasoning_content: None,
                reasoning_blocks: Vec::new(),
                stop_reason: clawseed_api::provider::StopReason::EndTurn,
            },
            ChatResponse {
                text: Some("done".into()),
                tool_calls: vec![],
                usage: None,
                reasoning_content: None,
                reasoning_blocks: Vec::new(),
                stop_reason: clawseed_api::provider::StopReason::EndTurn,
            },
        ]),
    });

    let observer: Arc<dyn Observer> = Arc::new(crate::observer::NoopObserver);
    let mut agent = Agent::builder()
        .provider(provider)
        .tools(vec![Box::new(clawseed_tools::skill_tool::SkillTool::new())])
        .memory(make_memory())
        .observer(observer)
        .tool_dispatcher(Box::new(NativeToolDispatcher))
        .workspace_dir(dir.path().to_path_buf())
        .skill_index(skill_index)
        .build()
        .expect("agent builder should succeed");

    let _response = agent.turn("use test-skill").await.unwrap();

    // Verify no sentinel JSON in history
    for msg in agent.history() {
        if let ConversationMessage::ToolResults(results) = msg {
            for result in results {
                assert!(
                    !result.content.contains("__skill_action"),
                    "Sentinel JSON leaked into history: {}",
                    result.content
                );
                assert!(
                    !result.content.contains("__skill_name"),
                    "Sentinel JSON leaked into history: {}",
                    result.content
                );
            }
        }
        if let ConversationMessage::Chat(chat) = msg {
            assert!(
                !chat.content.contains("__skill_action"),
                "Sentinel JSON leaked into history chat: {}",
                chat.content
            );
        }
    }

    // Verify the skill was activated and history contains the activation message
    assert_eq!(agent.active_skills.len(), 1);
    assert_eq!(agent.active_skills[0].skill.name, "test-skill");
    let has_activation_msg = agent.history().iter().any(|msg| {
        if let ConversationMessage::ToolResults(results) = msg {
            results.iter().any(|r| r.content.contains("activated"))
        } else {
            false
        }
    });
    assert!(
        has_activation_msg,
        "History should contain skill activation message"
    );
}

#[tokio::test]
async fn token_compaction_replaces_old_prefix_and_keeps_recent_tail() {
    let provider = Box::new(MockProvider {
        responses: Mutex::new(vec![ChatResponse {
            text: Some("summary of the old context".into()),
            tool_calls: vec![],
            usage: None,
            reasoning_content: None,
            reasoning_blocks: Vec::new(),
            stop_reason: clawseed_api::provider::StopReason::EndTurn,
        }]),
    });
    let config = clawseed_config::schema::AgentConfig {
        context_compaction_enabled: true,
        context_compaction_trigger_tokens: Some(2_000),
        context_compaction_target_tokens: 256,
        context_compaction_keep_recent_messages: 1,
        context_compaction_keep_recent_turns: Some(1),
        ..Default::default()
    };

    let old_context = "old decision and tool output ".repeat(500);
    let newest = "newest request must remain verbatim";
    let mut agent = Agent::builder()
        .provider(provider)
        .tools(Vec::new())
        .memory(make_memory())
        .observer(Arc::new(crate::observer::NoopObserver))
        .tool_dispatcher(Box::new(NativeToolDispatcher))
        .workspace_dir(std::path::PathBuf::from("/tmp"))
        .config(config)
        .build()
        .expect("agent builder should succeed");
    agent.seed_history(&[
        clawseed_api::provider::ChatMessage::system("stable system prompt"),
        clawseed_api::provider::ChatMessage::user(old_context.clone()),
        clawseed_api::provider::ChatMessage::assistant(old_context.clone()),
        clawseed_api::provider::ChatMessage::user(old_context.clone()),
        clawseed_api::provider::ChatMessage::assistant("old answer"),
        clawseed_api::provider::ChatMessage::user(newest),
    ]);

    assert!(agent.maybe_compact_context(None).await.unwrap());
    assert!(agent.context_compaction().is_some());
    assert!(agent
        .history()
        .iter()
        .any(|message| matches!(message, ConversationMessage::Chat(chat) if chat.content.contains("summary of the old context"))));
    assert!(agent.history().iter().any(
        |message| matches!(message, ConversationMessage::Chat(chat) if chat.content == newest)
    ));
    let raw_old_context_messages = agent.history().iter().filter(
        |message| matches!(message, ConversationMessage::Chat(chat) if chat.content == old_context),
    );
    assert_eq!(raw_old_context_messages.count(), 1);
}

#[tokio::test]
async fn token_compaction_runs_when_fixed_prompt_pushes_request_over_threshold() {
    let provider = Box::new(MockProvider {
        responses: Mutex::new(vec![ChatResponse {
            text: Some("summary of the completed turn".into()),
            tool_calls: vec![],
            usage: None,
            reasoning_content: None,
            reasoning_blocks: Vec::new(),
            stop_reason: clawseed_api::provider::StopReason::EndTurn,
        }]),
    });
    let config = clawseed_config::schema::AgentConfig {
        context_compaction_enabled: true,
        context_compaction_trigger_tokens: Some(2_000),
        context_compaction_target_tokens: 256,
        context_compaction_keep_recent_messages: 1,
        system_prompt: Some("fixed system context ".repeat(600)),
        context_compaction_keep_recent_turns: Some(1),
        ..Default::default()
    };

    let mut agent = Agent::builder()
        .provider(provider)
        .tools(Vec::new())
        .memory(make_memory())
        .observer(Arc::new(crate::observer::NoopObserver))
        .tool_dispatcher(Box::new(NativeToolDispatcher))
        .workspace_dir(std::path::PathBuf::from("/tmp"))
        .config(config)
        .build()
        .expect("agent builder should succeed");
    agent.seed_history(&[
        clawseed_api::provider::ChatMessage::user("completed turn question"),
        clawseed_api::provider::ChatMessage::assistant("completed turn answer"),
        clawseed_api::provider::ChatMessage::user("current request"),
    ]);

    assert!(agent.maybe_compact_context(None).await.unwrap());
    assert!(agent
        .history()
        .iter()
        .any(|message| matches!(message, ConversationMessage::Chat(chat) if chat.content.contains("summary of the completed turn"))));
    assert!(agent.history().iter().any(
        |message| matches!(message, ConversationMessage::Chat(chat) if chat.content == "current request")
    ));
    assert!(!agent.history().iter().any(
        |message| matches!(message, ConversationMessage::Chat(chat) if chat.content == "completed turn question" || chat.content == "completed turn answer")
    ));
}

#[test]
fn resolve_context_window_prefers_channel_and_model_overrides() {
    let mut config = clawseed_config::schema::Config::default();
    config.agent.context_window_tokens = Some(64_000);
    let mut profile = clawseed_config::schema::ModelProviderConfig {
        context_window_tokens: Some(128_000),
        ..Default::default()
    };
    profile
        .model_context_windows
        .insert("big".into(), 1_000_000);
    config.providers.models.insert("channel".into(), profile);
    config.providers.fallback = Some("channel".into());

    assert_eq!(
        super::resolve_context_window(&config, "big"),
        Some(1_000_000)
    );
    assert_eq!(
        super::resolve_context_window(&config, "small"),
        Some(128_000)
    );

    config
        .providers
        .models
        .get_mut("channel")
        .unwrap()
        .context_window_tokens = None;
    assert_eq!(
        super::resolve_context_window(&config, "small"),
        Some(64_000)
    );
    config.agent.context_window_tokens = Some(0);
    assert_eq!(super::resolve_context_window(&config, "small"), None);
}

#[tokio::test]
async fn oversized_tool_result_is_pruned_only_in_model_history() {
    struct HugeTool;
    #[async_trait]
    impl Tool for HugeTool {
        fn name(&self) -> &str {
            "huge_tool"
        }
        fn description(&self) -> &str {
            "returns a large payload"
        }
        fn parameters_schema(&self) -> serde_json::Value {
            serde_json::json!({"type": "object", "properties": {}})
        }
        async fn execute(
            &self,
            _args: serde_json::Value,
            _ctx: &dyn clawseed_api::tool_context::ToolContext,
        ) -> Result<ToolResult> {
            Ok(ToolResult {
                success: true,
                output: "中".repeat(200),
                error: None,
                media: Vec::new(),
                presentation: None,
            })
        }
    }

    let provider = Box::new(MockProvider {
        responses: Mutex::new(vec![
            ChatResponse {
                text: Some("calling tool".into()),
                tool_calls: vec![clawseed_api::provider::ToolCall {
                    id: "call-1".into(),
                    name: "huge_tool".into(),
                    arguments: "{}".into(),
                }],
                usage: None,
                reasoning_content: None,
                reasoning_blocks: Vec::new(),
                stop_reason: clawseed_api::provider::StopReason::ToolUse,
            },
            ChatResponse {
                text: Some("done".into()),
                tool_calls: vec![],
                usage: None,
                reasoning_content: None,
                reasoning_blocks: Vec::new(),
                stop_reason: clawseed_api::provider::StopReason::EndTurn,
            },
        ]),
    });
    let config = clawseed_config::schema::AgentConfig {
        tool_result_prune_enabled: true,
        tool_result_prune_threshold_chars: 50,
        tool_result_prune_head_chars: 20,
        tool_result_prune_tail_chars: 10,
        ..Default::default()
    };
    let mut agent = Agent::builder()
        .provider(provider)
        .tools(vec![Box::new(HugeTool)])
        .memory(make_memory())
        .observer(Arc::new(crate::observer::NoopObserver))
        .tool_dispatcher(Box::new(NativeToolDispatcher))
        .workspace_dir(std::path::PathBuf::from("/tmp"))
        .config(config)
        .build()
        .unwrap();

    agent.turn("run the tool").await.unwrap();
    let tool_output = agent
        .history()
        .iter()
        .find_map(|message| match message {
            ConversationMessage::ToolResults(results) => {
                results.first().map(|result| result.content.clone())
            }
            _ => None,
        })
        .expect("tool result should be in history");
    assert!(tool_output.starts_with(&"中".repeat(20)));
    assert!(tool_output.ends_with(&"中".repeat(10)));
    assert!(tool_output.contains("characters truncated"));
}

#[tokio::test]
async fn compaction_treats_xml_tool_results_as_part_of_the_previous_turn() {
    let provider = Box::new(MockProvider {
        responses: Mutex::new(vec![ChatResponse {
            text: Some("summary including tool output".into()),
            tool_calls: vec![],
            usage: None,
            reasoning_content: None,
            reasoning_blocks: Vec::new(),
            stop_reason: clawseed_api::provider::StopReason::EndTurn,
        }]),
    });
    let config = clawseed_config::schema::AgentConfig {
        context_compaction_enabled: true,
        context_compaction_trigger_tokens: Some(500),
        context_compaction_target_tokens: 256,
        context_compaction_keep_recent_turns: Some(1),
        ..Default::default()
    };
    let mut agent = Agent::builder()
        .provider(provider)
        .tools(Vec::new())
        .memory(make_memory())
        .observer(Arc::new(crate::observer::NoopObserver))
        .tool_dispatcher(Box::new(XmlToolDispatcher))
        .workspace_dir(std::path::PathBuf::from("/tmp"))
        .config(config)
        .build()
        .unwrap();
    agent.seed_history(&[
        clawseed_api::provider::ChatMessage::system("system"),
        clawseed_api::provider::ChatMessage::user("old question"),
        clawseed_api::provider::ChatMessage::assistant("old tool call answer"),
        clawseed_api::provider::ChatMessage::user(format!(
            "[Tool results]\n<tool_result>{}</tool_result>",
            "x".repeat(3000)
        )),
        clawseed_api::provider::ChatMessage::assistant("old final answer"),
        clawseed_api::provider::ChatMessage::user("current request"),
    ]);

    assert!(agent.maybe_compact_context(None).await.unwrap());
    let compaction = agent.context_compaction().unwrap();
    // Real user/assistant chat messages covered: old question + two answers.
    // The XML tool-result container is part of the summarized history but is
    // not counted as a persisted chat row.
    assert_eq!(compaction.source_chat_messages, 3);
    assert!(!agent.history().iter().any(|message| matches!(
        message,
        ConversationMessage::Chat(chat) if crate::history::is_tool_results_message(chat)
    )));
    assert!(agent.history().iter().any(|message| matches!(
        message,
        ConversationMessage::Chat(chat) if chat.content == "current request"
    )));
}

#[tokio::test]
async fn compaction_keeps_current_turn_user_reference_valid() {
    let provider = Box::new(MockProvider {
        responses: Mutex::new(vec![
            ChatResponse {
                text: Some("summary of completed turn".into()),
                tool_calls: vec![],
                usage: None,
                reasoning_content: None,
                reasoning_blocks: Vec::new(),
                stop_reason: clawseed_api::provider::StopReason::EndTurn,
            },
            ChatResponse {
                text: Some("final answer".into()),
                tool_calls: vec![],
                usage: None,
                reasoning_content: None,
                reasoning_blocks: Vec::new(),
                stop_reason: clawseed_api::provider::StopReason::EndTurn,
            },
        ]),
    });
    let config = clawseed_config::schema::AgentConfig {
        context_compaction_enabled: true,
        context_compaction_trigger_tokens: Some(500),
        context_compaction_target_tokens: 256,
        context_compaction_keep_recent_turns: Some(1),
        ..Default::default()
    };
    let mut agent = Agent::builder()
        .provider(provider)
        .tools(Vec::new())
        .memory(make_memory())
        .observer(Arc::new(crate::observer::NoopObserver))
        .tool_dispatcher(Box::new(NativeToolDispatcher))
        .workspace_dir(std::path::PathBuf::from("/tmp"))
        .config(config)
        .build()
        .unwrap();
    agent.seed_history(&[
        clawseed_api::provider::ChatMessage::user("old question ".repeat(300)),
        clawseed_api::provider::ChatMessage::assistant("old answer"),
    ]);

    agent.turn("current request").await.unwrap();
    let current = agent
        .current_turn_user_content()
        .expect("current turn user should still be found after compaction");
    assert!(current.ends_with("] current request"), "{current}");
    assert!(agent.context_compaction().is_some());
}
