//! Stable A2A error taxonomy and JSON-RPC mapping.

use serde_json::{Value, json};
use thiserror::Error;

/// Categorized error returned by the A2A client, card parser, and tools.
#[derive(Debug, Error)]
pub enum A2aError {
    #[error("invalid A2A configuration: {0}")]
    InvalidConfig(String),
    #[error("invalid URL: {0}")]
    InvalidUrl(String),
    #[error("blocked URL: {0}")]
    BlockedUrl(String),
    #[error("unknown remote agent: {0}")]
    UnknownAgent(String),
    #[error("A2A protocol version is not supported: {0}")]
    UnsupportedVersion(String),
    #[error("unsupported A2A transport binding: {0}")]
    UnsupportedBinding(String),
    #[error("unsupported operation: {0}")]
    UnsupportedOperation(String),
    #[error("unsupported auth profile kind: {0}")]
    UnsupportedAuth(String),
    #[error("missing auth credential: {0}")]
    AuthMissing(String),
    #[error("authentication failed: {0}")]
    Auth(String),
    #[error("network error: {0}")]
    Network(String),
    #[error("request timed out")]
    Timeout,
    #[error("HTTP error {status}: {message}")]
    Http { status: u16, message: String },
    #[error("remote protocol error {code}: {message}")]
    Protocol {
        code: i64,
        message: String,
        data: Option<Value>,
    },
    #[error("invalid protocol response: {0}")]
    InvalidResponse(String),
    #[error("invalid agent card: {0}")]
    InvalidCard(String),
    #[error("response exceeds size limit of {limit} bytes")]
    ResponseTooLarge { limit: usize },
    #[error("request canceled")]
    Canceled,
    #[error("invalid task state transition: {from} -> {to}")]
    InvalidTransition { from: String, to: String },
    #[error("invalid arguments: {0}")]
    InvalidArguments(String),
    #[error("policy denied: {0}")]
    PolicyDenied(String),
    #[error("task store error: {0}")]
    Store(String),
}

impl A2aError {
    /// Stable error category for tool results, UI, and audit logs.
    pub fn category(&self) -> &'static str {
        match self {
            Self::InvalidConfig(_) => "invalid_config",
            Self::InvalidUrl(_) => "invalid_url",
            Self::BlockedUrl(_) | Self::PolicyDenied(_) => "policy_denied",
            Self::UnknownAgent(_) | Self::InvalidArguments(_) => "invalid_arguments",
            Self::UnsupportedVersion(_) => "version_unsupported",
            Self::UnsupportedBinding(_)
            | Self::UnsupportedOperation(_)
            | Self::UnsupportedAuth(_) => "unsupported",
            Self::AuthMissing(_) | Self::Auth(_) => "auth",
            Self::Network(_) => "network",
            Self::Timeout => "timeout",
            Self::Http { status, .. } => match *status {
                401 | 403 => "auth",
                404 => "not_found",
                429 => "rate_limited",
                500..=599 => "remote_unavailable",
                _ => "http_error",
            },
            Self::Protocol { code, .. } => category_for_jsonrpc_code(*code),
            Self::InvalidResponse(_) | Self::InvalidCard(_) => "invalid_response",
            Self::ResponseTooLarge { .. } => "too_large",
            Self::Canceled => "canceled",
            Self::InvalidTransition { .. } => "invalid_state",
            Self::Store(_) => "store_error",
        }
    }

    /// Whether the caller may retry the same logical request.
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Network(_) | Self::Timeout => true,
            Self::Http { status, .. } => *status == 429 || (500..=599).contains(status),
            Self::Protocol { code, .. } => *code == -32603,
            _ => false,
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "category": self.category(),
            "message": self.to_string(),
            "retryable": self.is_retryable(),
        })
    }

    pub fn jsonrpc(code: i64, message: impl Into<String>, data: Option<Value>) -> Self {
        Self::Protocol {
            code,
            message: message.into(),
            data,
        }
    }
}

fn category_for_jsonrpc_code(code: i64) -> &'static str {
    match code {
        -32001 => "task_not_found",
        -32002 => "task_not_cancelable",
        -32003 | -32004 | -32007 | -32008 => "unsupported",
        -32005 => "invalid_arguments",
        -32006 => "invalid_response",
        -32009 => "version_unsupported",
        -32700 | -32600 => "invalid_request",
        -32601 => "method_not_found",
        -32602 => "invalid_arguments",
        -32603 => "remote_failure",
        _ => "remote_failure",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_a2a_jsonrpc_errors_to_stable_categories() {
        assert_eq!(
            A2aError::jsonrpc(-32001, "missing", None).category(),
            "task_not_found"
        );
        assert_eq!(
            A2aError::jsonrpc(-32009, "bad version", None).category(),
            "version_unsupported"
        );
        assert_eq!(
            A2aError::jsonrpc(-32602, "bad args", None).category(),
            "invalid_arguments"
        );
        assert_eq!(
            A2aError::InvalidTransition {
                from: "Draft".into(),
                to: "Completed".into(),
            }
            .category(),
            "invalid_state"
        );
    }

    #[test]
    fn http_status_retryability_and_category() {
        let auth = A2aError::Http {
            status: 401,
            message: "Unauthorized".into(),
        };
        assert_eq!(auth.category(), "auth");
        assert!(!auth.is_retryable());

        let unavailable = A2aError::Http {
            status: 503,
            message: "Unavailable".into(),
        };
        assert_eq!(unavailable.category(), "remote_unavailable");
        assert!(unavailable.is_retryable());
    }

    #[test]
    fn error_json_exposes_category_without_remote_payload() {
        let err = A2aError::Protocol {
            code: -32001,
            message: "task not found".into(),
            data: Some(json!({"secret": "value"})),
        };
        let value = err.to_json();
        assert_eq!(value["category"], "task_not_found");
        assert_eq!(value["retryable"], false);
        assert!(value.get("data").is_none());
    }
}
