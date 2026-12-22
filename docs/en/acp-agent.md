# ACP Agent for dsh-Go Desktop

ClawSeed can run as an [Agent Client Protocol (ACP) v1](https://agentclientprotocol.com/)
stdio agent backend for desktop clients such as
[dsh-Go](https://github.com/ccch1mneyyy/dsh-Go). The desktop app launches
`clawseed` as a child process and exchanges JSON-RPC over stdin/stdout, so no
gateway server, HTTP port, or background service is required.

Windows x64 release packages are published from `windows-v*` tags as:

- `ClawSeed-Setup-<version>-x64.exe` — per-user installer (recommended)
- `clawseed-windows-x64-acp-<version>.zip` — portable archive
- `SHA256SUMS-windows.txt` — release checksums

The ACP adapter itself is platform-neutral and is enabled by the `acp` Cargo
feature; Windows x64 is the packaged desktop target.

## Install on Windows

### Installer (recommended)

1. Download `ClawSeed-Setup-<version>-x64.exe` from the GitHub Release and
   verify it against `SHA256SUMS-windows.txt`.
2. Run the installer. It installs per-user to
   `%LOCALAPPDATA%\Programs\ClawSeed\clawseed.exe`, adds that directory to the
   current user's `PATH`, and creates `%USERPROFILE%\.clawseed\clawseed.toml`
   only when no configuration exists yet. Existing configuration is never
   overwritten.
3. Sign out/in, or restart Windows Explorer and dsh-Go, so the updated `PATH`
   is inherited. If your client does not resolve `clawseed` from `PATH`, use
   the full executable path in the agent configuration.
4. Uninstall from Windows Settings → Apps. Uninstall removes the install
   directory's `PATH` entry and keeps configuration/workspace data.

### Portable ZIP

Extract the archive to a persistent folder such as `C:\Tools\clawseed` and use
`C:\Tools\clawseed\clawseed.exe` as the ACP agent command. The archive contains
`clawseed.exe`, `clawseed.toml.example`, `README-Windows.txt`, and
`SHA256SUMS.txt`.

## Configure dsh-Go

Add ClawSeed as a Custom ACP Agent in dsh-Go:

| Field | Value |
|-------|-------|
| Label | `ClawSeed` |
| Command | `clawseed` (installer, after restarting dsh-Go) or `%LOCALAPPDATA%\Programs\ClawSeed\clawseed.exe` |
| Args | `acp` |

Then bind/select one of the model channels configured in dsh-Go for this agent.

### Model channels and environment variables

When dsh-Go starts the agent it injects the bound channel's `OPENAI_*`,
`ANTHROPIC_*`, or `GEMINI_*` environment variables (API key, base URL, model,
and context-window suffix). ClawSeed uses those values automatically; for this
flow you do not need to put an API key in `clawseed.toml`.

Configuration precedence is:

```text
CLAWSEED_* environment variables > dsh-Go injected channel env > clawseed.toml
```

dsh-Go context suffixes such as `deepseek-flash[1m]` are normalized to the API
model name (`deepseek-flash`) while the implied context window (for example
`[1m]` = 1 MiB tokens) is preserved.

Without dsh-Go channel injection, configure credentials through
`DEEPSEEK_API_KEY`, `CLAWSEED_API_KEY`, or an explicit `--config` file:

```powershell
clawseed.exe acp --config C:\Private\clawseed.toml
```

Copy `clawseed.toml.example` to `%USERPROFILE%\.clawseed\clawseed.toml` as a
starting point. Never commit or share a configuration containing a real API
key; prefer environment variables or dsh-Go channel credentials.

## Configuration

ACP settings live under `[acp]`:

```toml
[acp]
enabled = true
max_concurrent_sessions = 2
permission_timeout_secs = 120

# Optional bridges — disabled by default.
allow_client_fs = false       # route file tools through ACP client filesystem
allow_client_terminal = false # route shell through ACP client terminal
allow_client_mcp = false      # connect client-provided stdio MCP servers
```

The client filesystem/terminal bridges and client-provided MCP servers are
opt-in because they execute or access resources through the ACP client and
bypass parts of the normal local tool path. Keep them disabled unless your
client supports them and you accept that boundary.

On Windows, shell selection is automatic:

```text
Git Bash -> pwsh -> Windows PowerShell -> cmd.exe
```

Install Git for Windows for the best POSIX command compatibility. Override
selection with `[shell].backend = "auto" | "git-bash" | "pwsh" | "powershell" | "cmd"`
or the `CLAWSEED_WINDOWS_SHELL` environment variable.

## ACP Capabilities

- **Session lifecycle**: `initialize`, `session/new`, `session/resume`,
  `session/load`, `session/list`, `session/delete`, `session/close`,
  `session/prompt`, `session/cancel`, `$/cancel_request`,
  `session/request_permission`, and `session/set_config_option`.
- **Streaming updates**: assistant text/thinking, tool calls, in-progress
  updates, tool locations and diffs/content, and cumulative progress for
  long-running shell commands.
- **Prompts and media**: text and image prompts, `read_image` / `media_read`,
  DeepSeek vision inference, `resource` and `embeddedContext` text/image
  blocks, and image replay on `session/load`.
- **Permissions**: `allow_once`, `allow_always`, `reject_once`, and
  `reject_always`, with session-scoped permission memory and `SecurityPolicy`
  enforcement.
- **Configuration and usage**: model selection, `thought_level`
  reasoning-effort configuration, and context/token usage updates.
- **Errors and stop reasons**: complete `stopReason` mapping (`end_turn`,
  `cancelled`, `max_tokens`, `max_turn_requests`, `refusal`) and structured,
  redacted provider errors.
- **History and cache fidelity**: structured provider-visible history is
  persisted for resume so the cached prompt prefix remains byte-stable, and
  session titles are exposed through `session_info_update` and `session/list`.
- **Windows runtime hardening**: child shells run with stdin closed, bounded
  output capture, timeout/cancellation cleanup via a Windows Job Object
  (kill-on-close) with a `taskkill /T /F` fallback, and streaming progress for
  long-running commands.

## Build and Package

On Windows (PowerShell):

```powershell
# Test, build the ACP-enabled release binary
./tools/build-windows.ps1

# Build and package ZIP + NSIS Setup EXE (requires NSIS 3.x)
./tools/build-windows.ps1 -Package -Version 0.7.6
```

The build uses `--no-default-features --features acp,rag-pdf`. Artifacts are
written to `dist/` (PowerShell) or `target/windows-dist/` (cross-packaging
scripts). See [Build and Test](build-and-test.md#windows-acp-build-and-packaging)
for Linux cross-compilation commands and release workflow details.

## Troubleshooting

- **`clawseed` is not found by dsh-Go**: restart dsh-Go after install (or sign
  out/in), or use the full path `%LOCALAPPDATA%\Programs\ClawSeed\clawseed.exe`.
- **401 / authentication errors**: verify the dsh-Go model channel binding and
  its API key, or set `DEEPSEEK_API_KEY` / `CLAWSEED_API_KEY`.
- **400 model errors with a direct provider config**: remove dsh-Go context
  suffixes if the provider does not accept them.
- **Agent logs**: add `--debug` to the Args for extra ACP diagnostics on
  stderr; dsh-Go writes agent-host logs to
  `%USERPROFILE%\.dsh-go\agents\logs\agent-host.log`.
- **Session files**: `%USERPROFILE%\.clawseed\workspace\acp\sessions\`;
  media files are under `%USERPROFILE%\.clawseed\workspace\acp\media\`.

## Limitations

- Local single-user stdio agent; there is no ACP network (TCP/HTTP/WebSocket)
  server or multi-user authentication flow.
- `session/set_mode` / modes are not exposed; model and reasoning effort use
  `configOptions`.
- Client filesystem/terminal bridges and the client MCP client are opt-in and
  disabled by default; the client MCP bridge is stdio-only.
- The packaged Windows build does not bundle a local embedding/ONNX runtime.
- API keys stored in `clawseed.toml` are plaintext; restrict file permissions
  and prefer environment variables or dsh-Go channel credentials.
