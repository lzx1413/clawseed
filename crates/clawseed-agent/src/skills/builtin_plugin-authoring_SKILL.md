# ClawSeed Plugin Authoring

Use this workflow when the user asks to create or modify a local ClawSeed plugin.

## Workflow

1. Ask for or infer a stable lowercase `plugin_id`, the language (`python` or `node`), the plugin description, and the tools it should expose.
2. Call the `plugin` tool with action `create` to generate the plugin directory, `manifest.json`, entrypoint, and README. Keep the default permissions at `workspace=none`, `media=none` and `network=deny` unless the user explicitly needs broader access. A plugin that receives or returns media needs `permissions.media` set to `read` or `write` plus `"media_contract": 2`; the `plugin` create action adds both when media access is requested.
3. Ensure the active Linux runtime is installed and healthy. Plugin validation and execution always run inside that runtime.
4. Read the generated entrypoint and edit it with `file_edit` or `file_write`. Keep stdout reserved for one JSON response per request. Write diagnostics to stderr. The plugin process is long-lived, so editing the entrypoint does not reload a running process; the gateway or app must be restarted before the change takes effect.
5. Implement CETP v2 methods `negotiate`, `get_provider_info`, `list_tools`, and `execute_tool`. Keep tool names lowercase with digits and underscores.
6. Call the `plugin` tool with action `validate` and the plugin ID. Fix manifest, protocol, schema, or startup errors before enabling the plugin. Validation re-reads the files on disk but does not reload the running process, so a passing validation does not prove the live plugin already runs the new code.
7. Show the generated files, declared permissions, and validation result to the user. Ask for confirmation before changing `[plugins].enabled` or broadening permissions. Do not launch the plugin through host `exec`.
8. Enabling needs two things: `[plugins].enabled = true` with the plugin id listed in `[plugins].allowed` when that list is used, and tool admission for the active persona. Restart the gateway or app afterwards, because the plugin process is created at startup and stays resident. The tool is exposed to the model as `<plugin_id>__<tool_name>`, for example `edge-detect__detect_edges`.

## Protocol requirements

- Read one JSON request per stdin line and write one JSON response per stdout line.
- Preserve the request `id` in every response.
- Return `status="success"` with a JSON `data` value for successful calls.
- Return `status="error"` with a structured `error` object for failures.
- The response envelope is `{"id":"...","status":"success","data":...}`. This is the CETP stdio binding, not generic JSON-RPC.
- `list_tools` returns `tools` with `name`, `description`, and `parameters`. Use `parameters`, not `inputSchema`.
- `execute_tool` receives `tool_name` and `args` inside `params`.
- `params.context.output_dir` (`/out/<call_id>`) is the writable output directory for this call, independent of the workspace permission.
- The host resolves only media ids the bound session owns and materializes them into `params.context.media`. Each item carries `media_id`, `kind`, `name`, `mime_type`, `size_bytes`, `width`, `height`, a temporary guest `path`, and `excerpt` for documents. Read or copy `path` during the call and do not retain it after the response. Oversized or offloaded references arrive with `path: null` and `unavailable_reason: "too_large"`; handle that instead of assuming bytes are present. Never accept model-supplied host paths or use a media id to reach another session.
- `execute_tool` may return `data.output` for LLM-facing text, `data.media` for output declarations, and an optional `data.presentation`. Media must be declared in `media[]` and referenced from presentation v2 `media`/`file` blocks by `media_key`, or by an existing session `media_id`. Legacy v1 `image`/`audio`/`video` presentation blocks are rejected with `PLUGIN_MEDIA_DECLARATION_REQUIRED`. Non-media blocks such as `link`, `markdown`, `search_results` and `profile` remain available; their exact field shapes are listed below.
- `negotiate` returns `selected_version: 2` and `session_token`.
- Do not print logs, progress text, or stack traces to stdout.
- Keep `list_tools` schemas accurate because the Agent uses them for model tool selection.

Media presentation example:

~~~json
{"id":"req-1","status":"success","data":{"output":"generated cat.png","media":[{"key":"cat","kind":"image","root":"out","path":"cat.png","mime_type":"image/png","name":"cat.png"}],"presentation":{"version":2,"blocks":[{"type":"media","kind":"image","items":[{"media_key":"cat"}]}]}}}
~~~

The host validates each declaration (root, path, MIME, size, magic), admits it as session media, and rewrites `media_key` to an opaque `media_id` before the presentation reaches the client. Each declaration carries exactly one of `path`, `data_base64` (max 8 MiB) or `url` (HTTPS, requires `network=allow`). The host validates presentation blocks before they reach the client; `url` declarations and `link` block URLs must use HTTPS.

Write generated files into `params.context.output_dir` and declare them with `root: "out"`. Use `root: "workspace"` only for artifacts that must persist in the project; it requires `permissions.media = "write"` and `permissions.workspace = "write"`. The plugin directory is read-only and can never be an output root. Leave media ID assignment to the host; never return host absolute paths or invent `media_id` values. The client-provided `media_present` tool is for explicit display requests and is not needed when the plugin result already contains a `presentation`.

## Non-media presentation blocks

`presentation.blocks` is a tagged union: every block carries `type`, and the
remaining fields depend on that tag. Field names are strict. A missing or
misspelled field makes the host reject the whole result with
`invalid plugin tool presentation`, and the tool output does not say which field
was wrong, so match these shapes exactly.

| `type` | Required fields | Optional fields |
| --- | --- | --- |
| `markdown` | `text` | none |
| `link` | `title`, `url` | `description`, `source`, `thumbnail` |
| `search_results` | `query`, `items` | none |
| `profile` | `title`, `summary`, `profile_version`, `requires_confirmation`, `items`, `actions` | `plan_id`, `operation_id` |
| `media` | `kind`, `items` | `status`, `job_id`, `prompt`, `revised_prompt`, `error` |
| `file` | `items` | none |

`markdown` carries **`text`**, not `content` and not `markdown`:

~~~json
{"type":"markdown","text":"Edge map generated with a Sobel filter."}
~~~

`search_results` items require `title` and `url`; `id`, `description`, `source`
and `thumbnail` are optional:

~~~json
{"type":"search_results","query":"sobel filter","items":[{"title":"Sobel operator","url":"https://example.com/sobel"}]}
~~~

`link.url` must be HTTPS. `thumbnail` is a media reference object, not a URL
string; plugin-produced media belongs in `media[]` plus a v2 `media` block.
`profile` items carry `id` and `key` with optional `before`, `after`, `source`
and `status`; actions carry `id`, `label`, `command` and `destructive`.

Limits: at most 20 blocks, 20 media items per block, 10 search results, 100
profile items, and 16 KiB of serialized presentation v2. Only the legacy v1
`image`/`audio`/`video` blocks are rejected outright; every block above is
accepted.

Text and media go into one presentation:

~~~json
{"id":"req-1","status":"success","data":{"output":"generated edges.png","media":[{"key":"edges","kind":"image","root":"out","path":"edges.png","mime_type":"image/png","name":"edges.png"}],"presentation":{"version":2,"blocks":[{"type":"markdown","text":"Sobel edge map, 200x150."},{"type":"media","kind":"image","items":[{"media_key":"edges"}]}]}}}
~~~

## Permission rules

Use the smallest permissions that satisfy the request. The generated default is
`workspace=none`, `media=none` and `network=deny`.

- `workspace=none` does not mount `/workspace`. The plugin cannot access the workspace.
- `workspace=read` exposes a temporary snapshot at `/workspace`. The plugin can read it, but changes are discarded when the process exits and the real workspace is not modified.
- `workspace=write` mounts the real workspace at `/workspace`. The plugin can create, modify, and delete workspace files.
- `media=none` (default) is text-only: no input media, no media output. `media=read` receives input media and may generate media into `/out`. `media=write` additionally admits workspace files as session media (also requires `workspace=write`). Any media access requires `"media_contract": 2` in the manifest; without it the host rejects media at runtime.
- The plugin process starts in `/plugin`. Relative paths such as `data/output.png` point into the plugin code mount. Generated media belongs in `params.context.output_dir` (`/out/<call_id>`), declared with `root: "out"`; only persistent project artifacts go below `/workspace`, declared with `root: "workspace"`.
- `network=deny` and `network=allow` describe the plugin's network requirement. They do not provide kernel-level network isolation.
- `environment` is a whitelist of host environment variable names passed to the plugin.

Explain any request for workspace writes or network access. Plugin creation writes files into `.clawseed/plugins/<plugin_id>` and does not enable or execute the plugin by itself.
