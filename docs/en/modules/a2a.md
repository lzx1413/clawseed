# clawseed-a2a — Agent2Agent (A2A) Client and Server

## Overview

`clawseed-a2a` implements the A2A v1 wire contract for ClawSeed and exposes
ClawSeed agents over an optional Agent2Agent boundary.

A2A is the **Agent ↔ Agent** layer, separate from the other ClawSeed protocols:

| Boundary | Protocol |
|---|---|
| Agent ↔ Agent | **A2A v1** (JSON-RPC over HTTP + SSE) |
| Editor/client ↔ coding Agent | [ACP](https://agentclientprotocol.com/) |
| Agent ↔ local tools/system | CETP, MCP, built-in tools |

The default workspace build does not compile A2A support. It is controlled by
the `a2a` Cargo feature and is disabled by default in configuration:

```toml
[a2a]
enabled = false
```

Related docs: [Architecture](../architecture.md), [Gateway](gateway.md),
[Tools](tools.md), [Config](config.md), [Build and Test](../build-and-test.md).

## Feature Flags and Build

| Crate | Feature | Default | Description |
|---|---|---|---|
| `clawseed` | `a2a` | no | Enables the `a2a-serve` CLI and A2A tools/feature chain |
| `clawseed-agent` | `a2a` | no | Forwards `a2a` to `clawseed-tools` |
| `clawseed-gateway` | `a2a` | no | Enables the A2A server module and `clawseed-a2a` dependency |
| `clawseed-tools` | `a2a` | no | Registers A2A tools when `[a2a].enabled = true` |

Useful checks and builds:

```bash
cargo check -p clawseed --locked --no-default-features --features a2a
cargo check -p clawseed --locked --no-default-features --features acp,a2a
cargo test -p clawseed-a2a --locked
cargo test -p clawseed-gateway --features a2a --test a2a_e2e --locked
```

The Android build script defaults to `android,local-embedding,a2a`; the
Windows build script and Windows CI job build with `acp,a2a`.

## Configuration (`[a2a]`)

```toml
[a2a]
enabled = true
default_timeout_secs = 60
max_concurrent_tasks = 2
max_delegation_depth = 1
max_artifact_bytes = 10485760
max_response_bytes = 2000000
allowed_domains = []                  # empty allows any public host
allow_private_hosts = ["127.0.0.1"]   # explicit local/private trust

[[a2a.agents]]
id = "windows-clawseed"
name = "Windows ClawSeed"
agent_card_url = "http://127.0.0.1:18080"
trust_level = "personal"              # personal | organization | public
allowed_skills = ["assistant"]        # empty denies all; "*" allows all
auth_profile = "windows-bearer"
max_task_secs = 900

[a2a.auth_profiles.windows-bearer]
kind = "bearer"                       # bearer | api_key
token_env = "CLAWSEED_A2A_TOKEN"      # secret reference only, never inline
# header = "X-API-Key"                # optional for kind = "api_key"

[a2a.server]
name = "ClawSeed Agent"
description = "Local ClawSeed agent runtime exposed over A2A"
# public_url = "https://win.example/a2a"  # optional; CLI --public-url overrides
# token_env = "CLAWSEED_A2A_TOKEN"        # optional; CLI --token-env overrides

[[a2a.server.skills]]
id = "assistant"
name = "ClawSeed Agent"
description = "Run a task with the local ClawSeed agent."
```

- `agent_card_url` may be a full Agent Card URL ending in `.json`, or a base
  URL that is resolved to `/.well-known/agent-card.json`.
- Secrets are read from the environment variable named by `token_env`; they
  are never logged or placed in request bodies.
- `allowed_skills` is a strict allowlist. An empty list denies every remote
  skill; `"*"` allows all skills declared by the Agent Card.
- `[a2a.server]` configures the Agent Card published by `a2a-serve`: `name`,
  `description`, optional `public_url`/`token_env`, and an optional
  `[[a2a.server.skills]]` list. An empty skills list publishes the default
  `assistant` skill; duplicate or empty skill ids are rejected at startup.

## Agent Card

The server publishes its Agent Card at:

```http
GET /.well-known/agent-card.json
```

The Card is generated at runtime from `[a2a.server]` and server state:

- `supportedInterfaces`: one JSON-RPC `1.0` interface at the configured public
  interface URL (`--public-url` > `[a2a.server].public_url` > default
  `http://<host>:<port>/a2a`);
- `capabilities`: `streaming = true`, `pushNotifications = false`;
- `skills`: configured `[[a2a.server.skills]]`, or the default `assistant`
  skill when the list is empty;
- when a bearer token is configured, `securitySchemes` declares
  `bearerAuth` (`httpAuthSecurityScheme`) and `securityRequirements` carries
  the corresponding requirement.

The Agent Card endpoint is public; the `/a2a` RPC endpoint can require a
bearer token via `--token-env` or `[a2a.server].token_env`. If a message's
metadata carries a `skill` field, the server rejects unknown skill ids with
`-32602 Invalid params`.

Client-side discovery:

1. Resolve the Card URL and enforce URL policy.
2. Fetch and validate required fields, interface URLs, and unique skill ids.
3. Cache the Card in `A2aClient` memory by configured agent id.
4. Select the first `JSONRPC` interface whose `protocolVersion` matches `1.0`
   on major/minor.

## A2A Server

The server is implemented in `clawseed-gateway` (`a2a_server`) and exposed by
the `a2a-serve` CLI subcommand:

```bash
clawseed a2a-serve --config ~/.clawseed/clawseed.toml \
  --host 127.0.0.1 --port 18080 \
  --public-url http://127.0.0.1:18080/a2a \
  --token-env CLAWSEED_A2A_TOKEN
```

### Agent management API (gateway)

When `clawseed gateway` runs with the `a2a` feature, authenticated clients
can manage remote agents at runtime through the gateway REST API:

| Method | Path | Purpose |
|---|---|---|
| GET | `/api/a2a/agents` | List enabled state, agents, auth profile names, and cached Agent Cards |
| POST | `/api/a2a/agents` | Fetch/validate a remote Card and add an agent (`agent_card_url`, optional `id`, `name`, `trust_level`, `allowed_skills`, `auth_profile`, `max_task_secs`) |
| PATCH | `/api/a2a/agents/{id}` | Update name, trust level, allowed skills, auth profile, or max task seconds |
| POST | `/api/a2a/agents/{id}/refresh` | Refresh the cached Agent Card; failures keep the previous card and record `last_error` |
| DELETE | `/api/a2a/agents/{id}` | Remove the agent and its cached Agent Card |

Behavior:

- Adding an agent explicitly trusts a private/loopback Agent Card host by
  appending it to `[a2a].allow_private_hosts` after the policy check fails once;
  public HTTPS/allowed-domain rules still apply.
- Agent configuration is persisted in the main TOML config; cached Agent Card
  snapshots are persisted atomically under
  `<workspace>/gateway/a2a_cards.json` and survive gateway restarts.
- Every mutation rebuilds the fixed A2A tools from the new `[a2a]` config,
  marks them with `ToolSource::A2a`, replaces them in the shared tool bundle,
  bumps `tools_epoch`, and publishes `a2a_tools_updated` so live WebSocket
  agents refresh at their next turn boundary.

### Routes

| Route | Method | Purpose |
|---|---|---|
| `/.well-known/agent-card.json` | GET | Public Agent Card |
| `/a2a` | POST | A2A JSON-RPC 2.0 endpoint |

### JSON-RPC methods

| Method | Purpose |
|---|---|
| `SendMessage` | Send a message/task and return a Task |
| `SendStreamingMessage` | Same request, returns `text/event-stream` |
| `GetTask` | Fetch a task; supports `historyLength` |
| `ListTasks` | Filter by `contextId`/`status`; `pageSize` 1..100 |
| `CancelTask` | Cancel a non-terminal task |
| `SubscribeToTask` | Stream updates for a non-terminal task |

### Authentication and bind safety

- If `--token-env` names a non-empty environment variable, `/a2a` requires
  `Authorization: Bearer <value>`; the Agent Card remains public.
- Binding a non-loopback address without `--token-env` is refused at startup.
- For emulator/device testing prefer loopback plus `adb reverse`, or pass a
  token and set `--public-url` to the address reachable by the client.

### Task lifecycle

`SendMessage` creates a task (`SUBMITTED`), starts execution (`WORKING`), and
returns either immediately (`configuration.returnImmediately = true`) or after
a terminal/interrupted state. Execution is delegated to `A2aExecutor`;
`LocalA2aExecutor` creates a real ClawSeed `Agent` from the server config and
runs `turn_streamed` with the task cancellation token.

- Success creates a text artifact named `result` (unless the executor supplied
  artifacts) and finishes with `TASK_STATE_COMPLETED`.
- Failure finishes with `TASK_STATE_FAILED` and a safe status message; detailed
  provider errors stay in server logs.
- `CancelTask` cancels the token and transitions to `TASK_STATE_CANCELED`;
  late executor results do not overwrite a terminal state.
- SSE streams emit `task`, `statusUpdate`, and `artifactUpdate` JSON-RPC
  envelopes and close after a terminal status update.

## A2A Client

The client lives in the `clawseed-a2a` crate and is used by tools registered
in `clawseed-tools`.

### Protocol behavior

- `SendMessage`, `SendStreamingMessage`, `GetTask`, `ListTasks`, `CancelTask`,
  `SubscribeToTask` over JSON-RPC 2.0 HTTP + SSE.
- Requests carry `A2A-Version: 1.0` and JSON-RPC fields (`jsonrpc`, `id`,
  `method`, `params`); `tenant` is injected when the selected interface
  declares one.
- Streaming responses parse SSE `data:` events, including multi-line payloads,
  comments, and chunk boundaries; terminal events close the stream.
- Errors map to stable categories (`auth`, `timeout`, `network`,
  `task_not_found`, `task_not_cancelable`, `version_unsupported`,
  `policy_denied`, `too_large`, etc.) with a `retryable` flag.

### Outbound URL security policy

Every target URL (Card URL and RPC interface URL) is validated:

- Only `http` and `https` are allowed.
- Cloud metadata hosts are always rejected.
- Loopback/private hosts require an entry in `allow_private_hosts`.
- Non-empty `allowed_domains` restricts hosts (`example.com`, `*.example.com`).
- Public hosts require HTTPS; redirects are limited and responses are bounded
  by `max_response_bytes`.

## Tools Registered by the Client

When the `a2a` feature is compiled and `[a2a].enabled = true` with at least one
configured agent, `clawseed-tools` appends four fixed tools in this order:

| Tool | Description |
|---|---|
| `a2a_list_agents` | List configured remote agents with availability, trust, allowed skills and Card summary; optional `agent` for detail and `refresh` to bypass cached Card |
| `a2a_call` | Delegate a task to `agent`/`skill` with `message`; optional `context_id`, `task_id`, `return_immediately` |
| `a2a_task_status` | Fetch remote task state, message, and artifacts by `agent` + `task_id` |
| `a2a_task_cancel` | Request cancellation of a remote task |

The built-in `a2a-delegation` skill is seeded with the other built-in skills
and teaches the persona when to delegate, how to inspect agents/skills, how to
write self-contained briefs, and how to summarize results safely.

Tool behavior:

- `a2a_list_agents` summarizes configured agents and discovered Agent Cards
  without dumping raw Card JSON; unreachable agents report their error
  category in the list.
- `a2a_call` discovers/validates the Agent Card, enforces `allowed_skills`,
  injects `skill` and `request_id` metadata, and returns a concise LLM-facing
  task summary (state, source agent, skill, task/context ids, untrusted remote
  result, artifacts) plus a `presentation` v2 Markdown block for UI rendering.
- Remote output is treated as untrusted data; tokens and full provider errors
  are never returned in tool errors. Failed tasks still return their safe
  summary in `output` alongside the structured error payload.
- Tool definitions and ordering are fixed and independent of remote Card or
  skill changes so the provider-visible tool prefix stays stable for prompt
  cache. Enabling A2A adds only these fixed tool definitions to the cached
  prefix; per-turn and resume context cost is zero because no system prompt or
  history is rewritten. Tool outputs and presentations are bounded by fixed
  character limits.

## Testing

```bash
cargo test -p clawseed-a2a -p clawseed-config --locked
cargo test -p clawseed-gateway --features a2a --test a2a_e2e --locked
cargo test -p clawseed-tools --locked --features a2a \
  --lib registry::tests::a2a_tools_register_only_when_configured
./tools/ci-local.sh
```

`a2a_e2e` covers the real HTTP/SSE client against the Axum server, the real
`LocalA2aExecutor` with a mock OpenAI-compatible provider, task management,
cancellation, subscriptions, and bearer auth.

Cross-device smoke test (Android emulator ↔ Windows desktop):

1. Build/install the Android APK with the `a2a` embedded feature.
2. Run `clawseed.exe a2a-serve --config ... --host 127.0.0.1 --port 18080`.
3. `adb reverse tcp:18080 tcp:18080`.
4. Configure the Android app `[a2a]` agent with
   `agent_card_url = "http://127.0.0.1:18080"` and `allowed_skills = ["assistant"]`.
5. In chat (or via the embedded gateway), invoke `a2a_call`.

The Windows server executes a real ClawSeed agent and therefore needs a
working LLM provider credential (or an unauthenticated local/mock provider).
Without valid credentials the A2A task returns `TASK_STATE_FAILED`.

## Current Limitations

The current milestone is a minimal A2A foundation:

- Task state is in-memory on the server; restart loses tasks. Gateway-managed
  agents persist Agent Card snapshots under `gateway/a2a_cards.json`; the
  client used by tools still caches Cards in memory and refreshes on agent
  config changes or `refresh: true`.
- Multiple server skills can be declared in `[a2a.server].skills`, but they
  all route to the same local agent executor; there is no per-skill handler
  routing yet.
- No `input-required`/`auth-required` interactive flow, push notifications,
  or durable idempotency deduplication yet.
- Auth supports Bearer/API-Key only; no OAuth/mTLS/token exchange yet.
- Agent Card signing is not yet implemented.
- Only the JSON-RPC binding is implemented (REST/gRPC are future work).
- `a2a_call` is blocking unless `return_immediately = true`; long-running
  background task UI and SSE-driven chat updates are planned for a later
  milestone.
- Client TaskStore persistence, long-running task tracking, and Android task
  cards are planned for M2.2.
