ClawSeed Windows x64 ACP package
================================

Contents
--------
  clawseed.exe            ClawSeed runtime with ACP stdio server
  clawseed.toml.example   Safe sample configuration (no API key)
  README-Windows.txt      This file
  SHA256SUMS.txt          SHA-256 checksums for package files

Quick start (dsh-Go on Windows)
-------------------------------
1. Extract this archive to a persistent folder, for example:
     C:\Tools\clawseed\

2. Configure credentials (choose one method):

   A. dsh-Go model channel (recommended when using dsh-Go):
      Configure your model channel in dsh-Go and bind it to the custom ACP
      agent. dsh-Go injects OPENAI_* / ANTHROPIC_* / GEMINI_* environment
      variables into the agent process; ClawSeed picks them up automatically.
      Precedence: CLAWSEED_* > dsh-Go env > clawseed.toml.

   B. Environment variable + sample config:
      Copy clawseed.toml.example to:
        %USERPROFILE%\.clawseed\clawseed.toml
      Set DEEPSEEK_API_KEY (or CLAWSEED_API_KEY) in your user environment.
      Do not commit or share files that contain real API keys.

   C. Explicit config file:
      Put your clawseed.toml in a private folder and pass --config:
        clawseed.exe acp --config C:\Private\clawseed.toml

3. Add ClawSeed as a Custom ACP Agent in dsh-Go:
     Label:   ClawSeed
     Command: C:\Tools\clawseed\clawseed.exe
     Args:    acp
     (or Args: acp --config C:\Private\clawseed.toml)

4. Start a new conversation and test:
   - normal text streaming
   - tool calls (shell, file read/write/edit, search)
   - image attachment / screenshot
   - permission prompt (allow once / always / reject / reject always)
   - session list/resume
   - long-running shell output progress
   - model / reasoning-effort settings

Configuration notes
-------------------
- Default config: %USERPROFILE%\.clawseed\clawseed.toml
- Default workspace: %USERPROFILE%\.clawseed\workspace
- Example provider section (no embedded key):
    [providers]
    fallback = "custom:https://api.deepseek.com"
    [providers.models."custom:https://api.deepseek.com"]
    model = "deepseek-flash"
    base_url = "https://api.deepseek.com"
- dsh-Go model suffixes such as deepseek-flash[1m] are normalized to the API
  model name while preserving the implied context window (e.g. [1m] = 1 MiB).
- Optional ACP settings (all disabled by default):
    [acp]
    allow_client_fs = false       # route file tools through ACP client fs
    allow_client_terminal = false # route shell through ACP client terminal
    allow_client_mcp = false      # connect client-provided stdio MCP servers

Windows shell
-------------
Shell tools automatically select:
  Git Bash (C:\Program Files\Git\bin\bash.exe)
  -> pwsh -> Windows PowerShell -> cmd.exe
Install Git for Windows for the best POSIX command compatibility.
Set [shell].backend in config or CLAWSEED_WINDOWS_SHELL to override
(auto | git-bash | pwsh | powershell | cmd).

ACP features included
---------------------
- ACP v1 stdio server: initialize, session/new, session/resume, session/load,
  session/list, session/delete, session/close, session/prompt, session/cancel,
  $/cancel_request, session/request_permission, session/set_config_option
- Streaming assistant text/thinking, tool calls, in-progress updates,
  tool locations/diffs/content, and live shell output progress
- Permissions: allow_once, allow_always, reject_once, reject_always with
  session-scoped memory (SecurityPolicy is still enforced)
- Complete stopReason mapping: end_turn, cancelled, max_tokens,
  max_turn_requests, refusal
- Structured, redacted provider errors
- Model selection and thought_level (reasoning effort) configOptions
- usage_update context/token reporting
- Image prompts, media admission, read_image/media_read, DeepSeek vision
- Structured history resume preserving cached prefix bytes
- resource/embeddedContext text and image prompts
- session_info_update titles and session_info_update/session/list catalog
- Optional client fs/terminal bridge and stdio MCP client (opt-in above)

Known limitations
-----------------
- Local single-user stdio agent. No ACP network server (TCP/HTTP/WebSocket),
  no authenticate/multi-user flow.
- session/set_mode / modes are not exposed; model and thought_level are
  controlled via configOptions.
- MCP client is stdio-only and opt-in. Dynamic tools/list_changed refresh,
  HTTP/SSE transport, and automatic reconnect are not included.
- Client fs/terminal bridge is basic opt-in support; verify with your client.
- Local embedding/ONNX runtime is not bundled in this Windows build.
- API key storage in clawseed.toml is plaintext; use environment variables or
  dsh-Go channel credentials where possible, restrict file permissions, and
  rotate keys if exposed.

Diagnostics and troubleshooting
-------------------------------
- Add --debug to the Args in dsh-Go for extra ACP diagnostics on stderr.
- dsh-Go agent-host log: %USERPROFILE%\.dsh-go\agents\logs\agent-host.log
- ClawSeed session files: %USERPROFILE%\.clawseed\workspace\acp\sessions\
- Media files: %USERPROFILE%\.clawseed\workspace\acp\media\
- 401/authentication errors: verify the dsh-Go channel key or DEEPSEEK_API_KEY;
  error messages are redacted and classified in ACP error.data.kind.
- 400 model errors: remove dsh-Go suffixes if using a direct provider config.
- Tool timeout: check shell backend availability; Git for Windows is recommended.
- Session not found: session files were deleted or belong to another workspace;
  start a new session or check session/list.
