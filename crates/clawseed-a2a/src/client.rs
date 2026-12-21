//! A2A v1 JSON-RPC/HTTP+SSE client.

use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Arc;
use std::time::Duration;

use clawseed_config::schema::{A2aAgentConfig, A2aConfig};
use futures_util::stream::{self, BoxStream, StreamExt};
use parking_lot::RwLock;
use reqwest::header::{HeaderName, HeaderValue};
use reqwest::{Client, Url};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::auth::resolve_auth_headers;
use crate::card::{AgentCard, AgentInterface, resolve_card_url};
use crate::error::A2aError;
use crate::types::{
    A2A_PROTOCOL_VERSION, ListTasksRequest, ListTasksResponse, SendMessageRequest,
    SendMessageResponse, StreamResponse, Task,
};

/// Boxed stream of parsed A2A stream events.
pub type A2aEventStream = BoxStream<'static, Result<StreamResponse, A2aError>>;

/// A2A v1 client implementing the JSON-RPC over HTTP + SSE binding.
#[derive(Clone)]
pub struct A2aClient {
    config: A2aConfig,
    http: Client,
    cards: Arc<RwLock<HashMap<String, AgentCard>>>,
}

impl A2aClient {
    pub fn new(config: A2aConfig) -> Result<Self, A2aError> {
        let builder = Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::limited(2))
            .user_agent(format!("clawseed-a2a/{}", env!("CARGO_PKG_VERSION")));
        let builder = clawseed_config::schema::apply_runtime_proxy_to_builder(builder, "a2a");
        let http = builder
            .build()
            .map_err(|err| A2aError::Network(err.to_string()))?;
        Ok(Self {
            config,
            http,
            cards: Arc::new(RwLock::new(HashMap::new())),
        })
    }

    pub fn config(&self) -> &A2aConfig {
        &self.config
    }

    /// Look up a configured remote agent by id.
    pub fn agent_config(&self, agent_id: &str) -> Result<&A2aAgentConfig, A2aError> {
        self.config
            .agents
            .iter()
            .find(|agent| agent.id == agent_id)
            .ok_or_else(|| A2aError::UnknownAgent(agent_id.to_string()))
    }

    pub fn clear_card_cache(&self) {
        self.cards.write().clear();
    }

    pub fn configured_agents(&self) -> &[A2aAgentConfig] {
        &self.config.agents
    }

    pub fn cached_card(&self, agent_id: &str) -> Option<AgentCard> {
        self.cards.read().get(agent_id).cloned()
    }

    pub fn invalidate_card(&self, agent_id: &str) {
        self.cards.write().remove(agent_id);
    }

    pub fn invalidate_all_cards(&self) {
        self.cards.write().clear();
    }

    /// Fetch, validate, and cache the Agent Card for a configured agent.
    pub async fn discover(&self, agent: &A2aAgentConfig) -> Result<AgentCard, A2aError> {
        if let Some(card) = self.cards.read().get(&agent.id).cloned() {
            return Ok(card);
        }
        let card_url = resolve_card_url(&agent.agent_card_url)?;
        let card_url = validate_target_url(card_url.as_str(), &self.config)?;
        let timeout = Duration::from_secs(self.config.default_timeout_secs.max(1));
        let response = self
            .http
            .get(card_url)
            .timeout(timeout)
            .send()
            .await
            .map_err(map_reqwest_error)?;
        if !response.status().is_success() {
            return Err(A2aError::Http {
                status: response.status().as_u16(),
                message: response
                    .status()
                    .canonical_reason()
                    .unwrap_or("agent card request failed")
                    .to_string(),
            });
        }
        let body = read_limited(response, self.config.max_response_bytes).await?;
        let card: AgentCard = serde_json::from_slice(&body).map_err(|err| {
            A2aError::InvalidCard(format!("failed to parse agent card JSON: {err}"))
        })?;
        card.validate()?;
        self.cards.write().insert(agent.id.clone(), card.clone());
        Ok(card)
    }

    /// Discover the card and select its preferred supported JSON-RPC interface.
    pub async fn resolve_interface(
        &self,
        agent: &A2aAgentConfig,
    ) -> Result<(AgentCard, AgentInterface), A2aError> {
        let card = self.discover(agent).await?;
        let interface = card.jsonrpc_interface(A2A_PROTOCOL_VERSION)?.clone();
        validate_target_url(&interface.url, &self.config)?;
        Ok((card, interface))
    }

    /// Send a message/task and wait for a direct message or task response.
    pub async fn send_message(
        &self,
        agent: &A2aAgentConfig,
        request: SendMessageRequest,
    ) -> Result<SendMessageResponse, A2aError> {
        let (_, interface) = self.resolve_interface(agent).await?;
        let mut params = serde_json::to_value(&request)
            .map_err(|err| A2aError::InvalidArguments(err.to_string()))?;
        inject_tenant(&mut params, &interface);
        let result = self
            .call_json(
                agent,
                &interface,
                "SendMessage",
                params,
                agent.max_task_secs.max(1),
            )
            .await?;
        let response: SendMessageResponse = serde_json::from_value(result).map_err(|err| {
            A2aError::InvalidResponse(format!("invalid SendMessage response: {err}"))
        })?;
        if !response.validate() {
            return Err(A2aError::InvalidResponse(
                "SendMessage response has neither task nor message".into(),
            ));
        }
        Ok(response)
    }

    /// Send a streaming message and return a parsed SSE event stream.
    pub async fn send_streaming_message(
        &self,
        agent: &A2aAgentConfig,
        request: SendMessageRequest,
    ) -> Result<A2aEventStream, A2aError> {
        let (card, interface) = self.resolve_interface(agent).await?;
        if !card.capabilities.streaming {
            return Err(A2aError::UnsupportedOperation(
                "agent does not declare streaming capability".into(),
            ));
        }
        let mut params = serde_json::to_value(&request)
            .map_err(|err| A2aError::InvalidArguments(err.to_string()))?;
        inject_tenant(&mut params, &interface);
        self.post_stream(
            agent,
            &interface,
            "SendStreamingMessage",
            params,
            agent.max_task_secs.max(1),
        )
        .await
    }

    pub async fn get_task(
        &self,
        agent: &A2aAgentConfig,
        task_id: &str,
        history_length: Option<i32>,
    ) -> Result<Task, A2aError> {
        require_task_id(task_id)?;
        let (_, interface) = self.resolve_interface(agent).await?;
        let mut params = json!({"id": task_id});
        if let Some(length) = history_length {
            params["historyLength"] = json!(length);
        }
        inject_tenant(&mut params, &interface);
        let result = self
            .call_json(
                agent,
                &interface,
                "GetTask",
                params,
                self.config.default_timeout_secs.max(1),
            )
            .await?;
        serde_json::from_value(result)
            .map_err(|err| A2aError::InvalidResponse(format!("invalid GetTask response: {err}")))
    }

    pub async fn list_tasks(
        &self,
        agent: &A2aAgentConfig,
        request: ListTasksRequest,
    ) -> Result<ListTasksResponse, A2aError> {
        let (_, interface) = self.resolve_interface(agent).await?;
        let mut params = serde_json::to_value(&request)
            .map_err(|err| A2aError::InvalidArguments(err.to_string()))?;
        inject_tenant(&mut params, &interface);
        let result = self
            .call_json(
                agent,
                &interface,
                "ListTasks",
                params,
                self.config.default_timeout_secs.max(1),
            )
            .await?;
        serde_json::from_value(result)
            .map_err(|err| A2aError::InvalidResponse(format!("invalid ListTasks response: {err}")))
    }

    pub async fn cancel_task(
        &self,
        agent: &A2aAgentConfig,
        task_id: &str,
    ) -> Result<Task, A2aError> {
        require_task_id(task_id)?;
        let (_, interface) = self.resolve_interface(agent).await?;
        let mut params = json!({"id": task_id});
        inject_tenant(&mut params, &interface);
        let result = self
            .call_json(
                agent,
                &interface,
                "CancelTask",
                params,
                self.config.default_timeout_secs.max(1),
            )
            .await?;
        serde_json::from_value(result)
            .map_err(|err| A2aError::InvalidResponse(format!("invalid CancelTask response: {err}")))
    }

    pub async fn subscribe_to_task(
        &self,
        agent: &A2aAgentConfig,
        task_id: &str,
    ) -> Result<A2aEventStream, A2aError> {
        require_task_id(task_id)?;
        let (card, interface) = self.resolve_interface(agent).await?;
        if !card.capabilities.streaming {
            return Err(A2aError::UnsupportedOperation(
                "agent does not declare streaming capability".into(),
            ));
        }
        let mut params = json!({"id": task_id});
        inject_tenant(&mut params, &interface);
        self.post_stream(
            agent,
            &interface,
            "SubscribeToTask",
            params,
            self.config.default_timeout_secs.max(1),
        )
        .await
    }

    async fn call_json(
        &self,
        agent: &A2aAgentConfig,
        interface: &AgentInterface,
        method: &str,
        params: Value,
        timeout_secs: u64,
    ) -> Result<Value, A2aError> {
        let url = validate_target_url(&interface.url, &self.config)?;
        let body = json!({
            "jsonrpc": "2.0",
            "id": Uuid::new_v4().to_string(),
            "method": method,
            "params": params,
        });
        let mut request = self
            .http
            .post(url)
            .timeout(Duration::from_secs(timeout_secs.max(1)))
            .header("A2A-Version", A2A_PROTOCOL_VERSION)
            .header("Content-Type", "application/json")
            .json(&body);
        for (name, value) in self.auth_headers(agent)? {
            request = request.header(name, value);
        }
        let response = request.send().await.map_err(map_reqwest_error)?;
        let status = response.status();
        let bytes = read_limited(response, self.config.max_response_bytes).await?;
        let parsed: Option<Result<Value, serde_json::Error>> = if bytes.is_empty() {
            None
        } else {
            Some(serde_json::from_slice(&bytes))
        };
        if !status.is_success() {
            if let Some(Ok(value)) = &parsed
                && let Some(error) = value.get("error")
            {
                return Err(parse_jsonrpc_error(error));
            }
            return Err(A2aError::Http {
                status: status.as_u16(),
                message: status
                    .canonical_reason()
                    .unwrap_or("HTTP request failed")
                    .to_string(),
            });
        }
        let envelope = match parsed {
            Some(Ok(value)) => value,
            Some(Err(err)) => {
                return Err(A2aError::InvalidResponse(format!(
                    "invalid JSON-RPC response: {err}"
                )));
            }
            None => {
                return Err(A2aError::InvalidResponse("empty JSON-RPC response".into()));
            }
        };
        parse_jsonrpc_envelope(envelope)
    }

    async fn post_stream(
        &self,
        agent: &A2aAgentConfig,
        interface: &AgentInterface,
        method: &str,
        params: Value,
        timeout_secs: u64,
    ) -> Result<A2aEventStream, A2aError> {
        let url = validate_target_url(&interface.url, &self.config)?;
        let body = json!({
            "jsonrpc": "2.0",
            "id": Uuid::new_v4().to_string(),
            "method": method,
            "params": params,
        });
        let mut request = self
            .http
            .post(url)
            .timeout(Duration::from_secs(timeout_secs.max(1)))
            .header("A2A-Version", A2A_PROTOCOL_VERSION)
            .header("Content-Type", "application/json")
            .header("Accept", "text/event-stream")
            .json(&body);
        for (name, value) in self.auth_headers(agent)? {
            request = request.header(name, value);
        }
        let response = request.send().await.map_err(map_reqwest_error)?;
        let status = response.status();
        if !status.is_success() {
            let bytes = read_limited(response, self.config.max_response_bytes)
                .await
                .unwrap_or_default();
            if let Ok(value) = serde_json::from_slice::<Value>(&bytes)
                && let Some(error) = value.get("error")
            {
                return Err(parse_jsonrpc_error(error));
            }
            return Err(A2aError::Http {
                status: status.as_u16(),
                message: status
                    .canonical_reason()
                    .unwrap_or("stream request failed")
                    .to_string(),
            });
        }
        Ok(sse_event_stream(response, self.config.max_response_bytes))
    }

    fn auth_headers(
        &self,
        agent: &A2aAgentConfig,
    ) -> Result<Vec<(HeaderName, HeaderValue)>, A2aError> {
        let Some(profile_name) = agent
            .auth_profile
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
        else {
            return Ok(Vec::new());
        };
        let profile = self.config.auth_profiles.get(profile_name).ok_or_else(|| {
            A2aError::InvalidConfig(format!("auth profile {profile_name} is not configured"))
        })?;
        let mut headers = Vec::new();
        for (name, value) in resolve_auth_headers(profile)? {
            let header_name = HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| A2aError::InvalidConfig("invalid auth header name".into()))?;
            let header_value = HeaderValue::from_str(&value)
                .map_err(|_| A2aError::InvalidConfig("invalid auth header value".into()))?;
            headers.push((header_name, header_value));
        }
        Ok(headers)
    }
}

fn require_task_id(task_id: &str) -> Result<(), A2aError> {
    if task_id.trim().is_empty() {
        Err(A2aError::InvalidArguments(
            "task_id must not be empty".into(),
        ))
    } else {
        Ok(())
    }
}

fn inject_tenant(params: &mut Value, interface: &AgentInterface) {
    if let Some(tenant) = interface
        .tenant
        .as_deref()
        .filter(|value| !value.is_empty())
        && let Some(object) = params.as_object_mut()
    {
        object
            .entry("tenant")
            .or_insert_with(|| Value::String(tenant.to_string()));
    }
}

fn map_reqwest_error(err: reqwest::Error) -> A2aError {
    if err.is_timeout() {
        A2aError::Timeout
    } else {
        A2aError::Network(err.to_string())
    }
}

async fn read_limited(response: reqwest::Response, limit: usize) -> Result<Vec<u8>, A2aError> {
    if let Some(length) = response.content_length()
        && length > limit as u64
    {
        return Err(A2aError::ResponseTooLarge { limit });
    }
    let mut bytes = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(map_reqwest_error)?;
        if bytes.len().saturating_add(chunk.len()) > limit {
            return Err(A2aError::ResponseTooLarge { limit });
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn parse_jsonrpc_envelope(envelope: Value) -> Result<Value, A2aError> {
    if envelope.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err(A2aError::InvalidResponse(
            "response is not a JSON-RPC 2.0 envelope".into(),
        ));
    }
    if let Some(error) = envelope.get("error") {
        return Err(parse_jsonrpc_error(error));
    }
    envelope
        .get("result")
        .cloned()
        .ok_or_else(|| A2aError::InvalidResponse("JSON-RPC response missing result".into()))
}

fn parse_jsonrpc_error(error: &Value) -> A2aError {
    let code = error.get("code").and_then(Value::as_i64).unwrap_or(-32603);
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("unknown remote error")
        .to_string();
    let data = error.get("data").cloned();
    A2aError::jsonrpc(code, message, data)
}

fn sse_event_stream(response: reqwest::Response, limit: usize) -> A2aEventStream {
    struct State {
        stream: BoxStream<'static, reqwest::Result<bytes::Bytes>>,
        buffer: String,
        data_lines: Vec<String>,
        pending: VecDeque<Result<StreamResponse, A2aError>>,
        total: usize,
        limit: usize,
        done: bool,
    }

    let stream: BoxStream<'static, reqwest::Result<bytes::Bytes>> =
        Box::pin(response.bytes_stream());
    let state = State {
        stream,
        buffer: String::new(),
        data_lines: Vec::new(),
        pending: VecDeque::new(),
        total: 0,
        limit,
        done: false,
    };

    Box::pin(stream::unfold(state, |mut state| async move {
        loop {
            if let Some(item) = state.pending.pop_front() {
                return Some((item, state));
            }
            if state.done {
                return None;
            }
            match state.stream.next().await {
                None => {
                    state.done = true;
                    if !state.buffer.is_empty() {
                        let line = std::mem::take(&mut state.buffer);
                        handle_sse_line(
                            &mut state.data_lines,
                            line.trim_end_matches('\r'),
                            &mut state.pending,
                        );
                    }
                    if !state.data_lines.is_empty() {
                        let data = state.data_lines.join("\n");
                        state.data_lines.clear();
                        if let Some(item) = parse_sse_data(&data) {
                            state.pending.push_back(item);
                        }
                    }
                    if let Some(item) = state.pending.pop_front() {
                        return Some((item, state));
                    }
                    return None;
                }
                Some(Err(err)) => {
                    state.done = true;
                    return Some((Err(map_reqwest_error(err)), state));
                }
                Some(Ok(chunk)) => {
                    state.total = state.total.saturating_add(chunk.len());
                    if state.total > state.limit {
                        state.done = true;
                        return Some((
                            Err(A2aError::ResponseTooLarge { limit: state.limit }),
                            state,
                        ));
                    }
                    state.buffer.push_str(&String::from_utf8_lossy(&chunk));
                    while let Some(index) = state.buffer.find('\n') {
                        let line = state.buffer[..index].trim_end_matches('\r').to_string();
                        state.buffer.drain(..=index);
                        handle_sse_line(&mut state.data_lines, &line, &mut state.pending);
                    }
                }
            }
        }
    }))
}

fn handle_sse_line(
    data_lines: &mut Vec<String>,
    line: &str,
    pending: &mut VecDeque<Result<StreamResponse, A2aError>>,
) {
    if line.is_empty() {
        if !data_lines.is_empty() {
            let data = data_lines.join("\n");
            data_lines.clear();
            if let Some(item) = parse_sse_data(&data) {
                pending.push_back(item);
            }
        }
        return;
    }
    if line.starts_with(':') {
        return;
    }
    if let Some(rest) = line.strip_prefix("data:") {
        let payload = rest.strip_prefix(' ').unwrap_or(rest);
        data_lines.push(payload.to_string());
    }
}

fn parse_sse_data(data: &str) -> Option<Result<StreamResponse, A2aError>> {
    let trimmed = data.trim();
    if trimmed.is_empty() {
        return None;
    }
    let value: Value = match serde_json::from_str(trimmed) {
        Ok(value) => value,
        Err(err) => {
            return Some(Err(A2aError::InvalidResponse(format!(
                "invalid SSE JSON payload: {err}"
            ))));
        }
    };
    Some(parse_stream_envelope(value))
}

fn parse_stream_envelope(value: Value) -> Result<StreamResponse, A2aError> {
    let result = parse_jsonrpc_envelope(value)?;
    serde_json::from_value(result)
        .map_err(|err| A2aError::InvalidResponse(format!("invalid stream event: {err}")))
}

/// Validate an outbound URL against scheme, allowlist, private-host, and
/// cloud-metadata policy.
pub fn validate_target_url(raw: &str, config: &A2aConfig) -> Result<Url, A2aError> {
    let url = Url::parse(raw.trim()).map_err(|err| A2aError::InvalidUrl(err.to_string()))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(A2aError::InvalidUrl(format!(
            "only http(s) URLs are allowed: {raw}"
        )));
    }
    let host = url
        .host_str()
        .ok_or_else(|| A2aError::InvalidUrl("URL is missing a host".into()))?
        .to_ascii_lowercase();
    let host = host.trim_end_matches('.').to_string();
    if is_metadata_host(&host) {
        return Err(A2aError::BlockedUrl(format!(
            "cloud metadata host is not allowed: {host}"
        )));
    }
    let private = is_private_host(&host);
    let private_allowed = config
        .allow_private_hosts
        .iter()
        .any(|entry| host_matches(&host, entry));
    if private && !private_allowed {
        return Err(A2aError::BlockedUrl(format!(
            "private or loopback host is not allowlisted: {host}"
        )));
    }
    if !config.allowed_domains.is_empty()
        && !config
            .allowed_domains
            .iter()
            .any(|entry| host_matches(&host, entry))
    {
        return Err(A2aError::BlockedUrl(format!(
            "host is not in allowed_domains: {host}"
        )));
    }
    if url.scheme() == "http" && !private {
        return Err(A2aError::BlockedUrl(
            "HTTPS is required for non-local hosts".into(),
        ));
    }
    Ok(url)
}

fn host_matches(host: &str, pattern: &str) -> bool {
    let pattern = pattern.trim().trim_end_matches('.').to_ascii_lowercase();
    if pattern.is_empty() {
        return false;
    }
    if pattern == "*" {
        return true;
    }
    if let Some(suffix) = pattern.strip_prefix("*.") {
        return host != suffix && host.ends_with(&format!(".{suffix}"));
    }
    host == pattern
}

fn is_metadata_host(host: &str) -> bool {
    matches!(
        host,
        "metadata.google.internal"
            | "metadata.goog"
            | "instance-data"
            | "169.254.169.254"
            | "169.254.170.2"
            | "100.100.100.200"
            | "fd00:ec2::254"
    )
}

fn is_private_host(host: &str) -> bool {
    if host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
        || host.ends_with(".home.arpa")
    {
        return true;
    }
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => is_private_v4(ip),
        Ok(IpAddr::V6(ip)) => is_private_v6(ip),
        Err(_) => false,
    }
}

fn is_private_v4(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || octets[0] == 0
        || (octets[0] == 100 && (octets[1] & 0xc0) == 64)
}

fn is_private_v6(ip: Ipv6Addr) -> bool {
    let segments = ip.segments();
    if ip.is_loopback() || ip.is_unspecified() {
        return true;
    }
    if let Some(mapped) = ip.to_ipv4_mapped() {
        return is_private_v4(mapped);
    }
    (segments[0] & 0xfe00) == 0xfc00 || (segments[0] & 0xffc0) == 0xfe80
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default_config() -> A2aConfig {
        A2aConfig::default()
    }

    #[test]
    fn rejects_private_and_metadata_hosts_by_default() {
        let config = default_config();
        assert_eq!(
            validate_target_url("http://127.0.0.1:8080/a2a", &config)
                .unwrap_err()
                .category(),
            "policy_denied"
        );
        assert_eq!(
            validate_target_url("https://169.254.169.254/latest", &config)
                .unwrap_err()
                .category(),
            "policy_denied"
        );
        assert_eq!(
            validate_target_url("http://metadata.google.internal/", &config)
                .unwrap_err()
                .category(),
            "policy_denied"
        );
        assert_eq!(
            validate_target_url("https://example.com/a2a", &config)
                .unwrap()
                .host_str(),
            Some("example.com")
        );
    }

    #[test]
    fn requires_https_for_public_http_and_honors_allowlists() {
        let config = default_config();
        assert!(validate_target_url("http://example.com/a2a", &config).is_err());

        let mut config = default_config();
        config.allowed_domains = vec!["*.example.com".into()];
        assert!(validate_target_url("https://api.example.com/a2a", &config).is_ok());
        assert!(validate_target_url("https://example.com/a2a", &config).is_err());
        assert!(validate_target_url("https://evil.test/a2a", &config).is_err());

        let mut config = default_config();
        config.allow_private_hosts = vec!["127.0.0.1".into()];
        assert!(validate_target_url("http://127.0.0.1:8080/a2a", &config).is_ok());
        assert!(validate_target_url("http://localhost:8080/a2a", &config).is_err());
        // Metadata is blocked even when private hosts are allowed.
        config.allow_private_hosts.push("169.254.169.254".into());
        assert!(validate_target_url("http://169.254.169.254/latest", &config).is_err());
    }

    #[test]
    fn parses_jsonrpc_success_and_error_envelopes() {
        let success = parse_jsonrpc_envelope(json!({
            "jsonrpc": "2.0",
            "id": "1",
            "result": {"ok": true}
        }))
        .unwrap();
        assert_eq!(success["ok"], true);

        let error = parse_jsonrpc_envelope(json!({
            "jsonrpc": "2.0",
            "id": "1",
            "error": {"code": -32001, "message": "missing", "data": []}
        }))
        .unwrap_err();
        assert_eq!(error.category(), "task_not_found");

        assert!(parse_jsonrpc_envelope(json!({"result": {}})).is_err());
    }

    #[test]
    fn parses_multi_line_sse_events() {
        let payload = parse_sse_data(
            "{\n  \"jsonrpc\": \"2.0\",\n  \"id\": \"1\",\n  \"result\": {\"message\": {\"messageId\": \"m1\", \"role\": \"ROLE_AGENT\", \"parts\": [{\"text\": \"hi\"}]}}\n}",
        )
        .unwrap()
        .unwrap();
        assert_eq!(payload.kind(), "message");
        assert!(parse_sse_data("").is_none());
        assert!(parse_sse_data("not json").unwrap().unwrap_err().category() == "invalid_response");
    }

    #[test]
    fn unknown_agent_is_reported_as_invalid_arguments() {
        let client = A2aClient::new(default_config()).unwrap();
        assert_eq!(
            client.agent_config("missing").unwrap_err().category(),
            "invalid_arguments"
        );
    }
}
