//! The `todo_write` built-in tool — maintains a user-visible task list.
//!
//! The tool is stateless: it validates a complete replacement list and returns
//! a short summary. The model's tool-call arguments in the conversation
//! timeline are the source of truth for client-side projections.

use async_trait::async_trait;
use clawseed_api::tool::{Tool, ToolResult};
use clawseed_api::tool_context::ToolContext;
use serde_json::{Value, json};

pub const MAX_TODO_ITEMS: usize = 30;
pub const MAX_TODO_CONTENT_CHARS: usize = 200;

const STATUSES: [&str; 3] = ["pending", "in_progress", "completed"];

pub struct TodoWriteTool;

impl TodoWriteTool {
    pub fn new() -> Self {
        Self
    }
}

impl Default for TodoWriteTool {
    fn default() -> Self {
        Self::new()
    }
}

fn failure(message: impl Into<String>) -> ToolResult {
    let message = message.into();
    ToolResult {
        success: false,
        output: message.clone(),
        error: Some(message),
        presentation: None,
        media: Vec::new(),
    }
}

#[async_trait]
impl Tool for TodoWriteTool {
    fn name(&self) -> &str {
        "todo_write"
    }

    fn description(&self) -> &str {
        "Maintain the user-visible task list for multi-step work. Pass the complete \
         list each time; an empty array clears it. Update it when starting a task, \
         changing the plan, or finishing an item. Do not use it for simple one-step replies."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "todos": {
                    "type": "array",
                    "maxItems": MAX_TODO_ITEMS,
                    "description": "Complete replacement list. Pass [] to clear the list.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "content": {
                                "type": "string",
                                "description": format!(
                                    "Short task description, up to {MAX_TODO_CONTENT_CHARS} characters."
                                )
                            },
                            "status": {
                                "type": "string",
                                "enum": STATUSES,
                                "description": "Task state: pending, in_progress, or completed."
                            }
                        },
                        "required": ["content", "status"]
                    }
                }
            },
            "required": ["todos"]
        })
    }

    async fn execute(&self, args: Value, _ctx: &dyn ToolContext) -> anyhow::Result<ToolResult> {
        let Some(todos) = args.get("todos") else {
            return Ok(failure("Missing required parameter: todos"));
        };
        let Some(items) = todos.as_array() else {
            return Ok(failure("Parameter todos must be an array"));
        };
        if items.len() > MAX_TODO_ITEMS {
            return Ok(failure(format!("Todo list exceeds {MAX_TODO_ITEMS} items")));
        }

        let mut completed = 0usize;
        for (index, item) in items.iter().enumerate() {
            let Some(object) = item.as_object() else {
                return Ok(failure(format!(
                    "Todo item {} must be an object",
                    index + 1
                )));
            };
            let content = match object.get("content").and_then(Value::as_str) {
                Some(content) => content.trim(),
                None => {
                    return Ok(failure(format!(
                        "Todo item {} is missing string content",
                        index + 1
                    )));
                }
            };
            if content.is_empty() {
                return Ok(failure(format!(
                    "Todo item {} content must not be empty",
                    index + 1
                )));
            }
            if content.chars().count() > MAX_TODO_CONTENT_CHARS {
                return Ok(failure(format!(
                    "Todo item {} content exceeds {MAX_TODO_CONTENT_CHARS} characters",
                    index + 1
                )));
            }
            let status = match object.get("status").and_then(Value::as_str) {
                Some(status) if STATUSES.contains(&status) => status,
                Some(status) => {
                    return Ok(failure(format!(
                        "Todo item {} has invalid status '{status}'",
                        index + 1
                    )));
                }
                None => {
                    return Ok(failure(format!(
                        "Todo item {} is missing string status",
                        index + 1
                    )));
                }
            };
            if status == "completed" {
                completed += 1;
            }
        }

        let output = if items.is_empty() {
            "Todo list cleared.".to_string()
        } else {
            format!("Todo list updated ({completed}/{}).", items.len())
        };
        Ok(ToolResult {
            success: true,
            output,
            error: None,
            presentation: None,
            media: Vec::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    struct TestContext;

    impl ToolContext for TestContext {
        fn workspace_dir(&self) -> &Path {
            Path::new("/tmp")
        }
    }

    fn ctx() -> TestContext {
        TestContext
    }

    #[test]
    fn name_and_schema() {
        let tool = TodoWriteTool::new();
        assert_eq!(tool.name(), "todo_write");
        let schema = tool.parameters_schema();
        assert_eq!(schema["required"], json!(["todos"]));
        assert_eq!(schema["properties"]["todos"]["maxItems"], MAX_TODO_ITEMS);
        assert_eq!(
            schema["properties"]["todos"]["items"]["required"],
            json!(["content", "status"])
        );
        assert_eq!(
            schema["properties"]["todos"]["items"]["properties"]["status"]["enum"],
            json!(["pending", "in_progress", "completed"])
        );
    }

    #[tokio::test]
    async fn accepts_replacement_list_and_reports_counts() {
        let tool = TodoWriteTool::new();
        let result = tool
            .execute(
                json!({
                    "todos": [
                        { "content": "  read code  ", "status": "completed" },
                        { "content": "write implementation", "status": "in_progress" },
                        { "content": "run tests", "status": "pending" }
                    ]
                }),
                &ctx(),
            )
            .await
            .unwrap();

        assert!(result.success);
        assert_eq!(result.output, "Todo list updated (1/3).");
        assert!(result.error.is_none());
    }

    #[tokio::test]
    async fn empty_list_clears() {
        let tool = TodoWriteTool::new();
        let result = tool.execute(json!({ "todos": [] }), &ctx()).await.unwrap();

        assert!(result.success);
        assert_eq!(result.output, "Todo list cleared.");
    }

    #[tokio::test]
    async fn allows_multiple_in_progress_items() {
        let tool = TodoWriteTool::new();
        let result = tool
            .execute(
                json!({
                    "todos": [
                        { "content": "first", "status": "in_progress" },
                        { "content": "second", "status": "in_progress" }
                    ]
                }),
                &ctx(),
            )
            .await
            .unwrap();

        assert!(result.success);
        assert_eq!(result.output, "Todo list updated (0/2).");
    }

    #[tokio::test]
    async fn accepts_max_chars_and_rejects_too_long_content() {
        let tool = TodoWriteTool::new();
        let ok_content = "你".repeat(MAX_TODO_CONTENT_CHARS);
        let ok = tool
            .execute(
                json!({ "todos": [{ "content": ok_content, "status": "pending" }] }),
                &ctx(),
            )
            .await
            .unwrap();
        assert!(ok.success);

        let too_long = "你".repeat(MAX_TODO_CONTENT_CHARS + 1);
        let rejected = tool
            .execute(
                json!({ "todos": [{ "content": too_long, "status": "pending" }] }),
                &ctx(),
            )
            .await
            .unwrap();
        assert!(!rejected.success);
        assert!(rejected.error.unwrap().contains("exceeds"));
    }

    #[tokio::test]
    async fn rejects_invalid_payloads() {
        let tool = TodoWriteTool::new();
        let cases = [
            json!({}),
            json!({ "todos": "not an array" }),
            json!({ "todos": [42] }),
            json!({ "todos": [{ "content": "missing status" }] }),
            json!({ "todos": [{ "content": "   ", "status": "pending" }] }),
            json!({ "todos": [{ "content": "bad status", "status": "done" }] }),
            json!({
                "todos": (0..=MAX_TODO_ITEMS)
                    .map(|i| json!({ "content": format!("task {i}"), "status": "pending" }))
                    .collect::<Vec<_>>()
            }),
        ];

        for args in cases {
            let result = tool.execute(args, &ctx()).await.unwrap();
            assert!(!result.success, "expected failure");
            assert!(result.error.is_some());
            assert!(!result.output.is_empty());
        }
    }

    #[tokio::test]
    async fn result_does_not_echo_list_contents() {
        let tool = TodoWriteTool::new();
        let result = tool
            .execute(
                json!({
                    "todos": [
                        { "content": "private task detail", "status": "pending" }
                    ]
                }),
                &ctx(),
            )
            .await
            .unwrap();

        assert!(result.success);
        assert!(!result.output.contains("private task detail"));
    }
}
