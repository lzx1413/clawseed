# Build and Test Workflow

## Overview

ClawSeed uses a Cargo workspace to manage a multi-crate project, supporting cross-compilation for multiple platforms (Linux, macOS, Android), with a comprehensive CI pipeline.

## Local Builds

### Basic Compilation

```bash
# Dev build (fast, no optimization)
cargo build

# Release build (maximum optimization, for distribution)
cargo build --release

# Fast release (8 codegen units, faster iteration)
cargo build --profile release-fast
```

### Build Profile Comparison

| Profile | opt-level | LTO | codegen-units | strip | panic | Use Case |
|---------|-----------|-----|---------------|-------|-------|----------|
| `dev` | 0 | — | — | — | unwind | Daily development |
| `release` | z | fat | 1 | true | abort | Production release |
| `release-fast` | z | fat | 8 | true | abort | Fast iteration |
| `ci` | z | thin | 16 | true | abort | CI pipeline |
| `dist` | z | fat | 1 | true | abort | Distribution builds |

### Running the Gateway

```bash
# Development mode
cargo run -- gateway --host 0.0.0.0 --port 3000

# Release mode
./target/release/clawseed gateway --host 0.0.0.0 --port 3000
```

## Android Cross-Compilation

### Build Script

Use `tools/build-clawseed-android.sh` for Android cross-compilation:

```bash
# Default: build aarch64 (arm64-v8a)
./tools/build-clawseed-android.sh

# Specify architecture
./tools/build-clawseed-android.sh aarch64   # arm64-v8a
./tools/build-clawseed-android.sh x86_64    # x86_64 (emulator)
./tools/build-clawseed-android.sh armv7     # armeabi-v7a

# Check only (no binary output)
./tools/build-clawseed-android.sh aarch64 check
```

### Supported Android Architectures

| Arch Argument | Rust Target | Android ABI |
|---------------|-------------|-------------|
| `aarch64` | `aarch64-linux-android` | `arm64-v8a` |
| `x86_64` | `x86_64-linux-android` | `x86_64` |
| `armv7` | `armv7-linux-androideabi` | `armeabi-v7a` |

### NDK Configuration

The script resolves the NDK root in the following order, with no version scanning — it always appends the fixed `ndk/29.0.14206865`:

1. First: `ANDROID_NDK_ROOT` environment variable (used directly as the NDK root)
2. Then: `ANDROID_HOME/ndk/29.0.14206865`
3. If `ANDROID_HOME` is unset, the fallback root is `/home/zuoxin/Android/Sdk`, i.e. `/home/zuoxin/Android/Sdk/ndk/29.0.14206865`

Required NDK components:
- NDK clang compilers (API level 21+)
- AR archiver
- Sets `CC`, `AR`, `CARGO_TARGET_*_LINKER` environment variables

### Build Output

The binary is automatically copied to the Android project's jniLibs directory. The build script also extracts `libonnxruntime.so` from the official ONNX Runtime AAR into the matching ABI directory (loaded at runtime by the local-embedding load-dynamic mode):

```
clients/android/app/src/main/jniLibs/
├── arm64-v8a/
│   ├── libclawseed.so
│   └── libonnxruntime.so
├── armeabi-v7a/
│   ├── libclawseed.so
│   └── libonnxruntime.so
└── x86_64/
    ├── libclawseed.so
    └── libonnxruntime.so
```

If the AAR lacks `libonnxruntime.so` for the ABI, the script warns and skips it; embedding on that device falls back to keyword-only search.

### Feature Flags

Android builds use `--no-default-features --features android,local-embedding` (`FEATURES="android,local-embedding"` in the script).

| Crate | Feature | Default | Description |
|-------|---------|---------|-------------|
| `clawseed` | `android` | no | Android platform adaptation (explicitly enabled by the build script) |
| `clawseed` | `local-embedding` | yes | Local embedding (explicitly enabled by the build script) |
| `clawseed-agent` | `cron-engine` | yes | Cron scheduling engine |
| `clawseed-gateway` | `channel-nostr` | no | Nostr channel |
| `clawseed-gateway` | `observability-prometheus` | no | Prometheus metrics |
| `clawseed-gateway` | `tls-tests` | no | TLS tests |

### Building the Android Demo APK

```bash
# 1. Cross-compile Rust binary
./tools/build-clawseed-android.sh aarch64

# 2. Build Android APK
cd clients/android
./gradlew assembleDebug    # Debug build
./gradlew assembleRelease  # Release build

# APK output
# app/build/outputs/apk/debug/app-debug.apk
# app/build/outputs/apk/release/app-release.apk
```

To configure an online PRoot runtime manifest for the Android app, pass HTTPS addresses at build time:

```bash
./gradlew \
  -PprootRuntimeManifestUrl=https://example.com/clawseed/proot/manifest.json \
  -PprootRuntimePublisherKeyId=release-2026 \
  -PprootRuntimePublisherKey='<base64-ed25519-public-key>' \
  assembleDebug
```

Without a configured manifest, no runtime is downloaded automatically; an already-installed local runtime can still be used by the execution backend.
For development testing you can explicitly add `-PprootRuntimeAllowUnsigned=true` to use unsigned fixtures; this mode also allows validating the install flow via local HTTP manifest/archive. Production builds must not enable this option — production runtimes must use HTTPS and signed manifests.

### PRoot App Development Fixture (adb preinstall)

The first app test build does not depend on a download server. After generating the fixture, the script installs the Debug APK and writes the runtime generation into the app's private directory via `run-as`:

```bash
./tools/install-proot-runtime-fixture-adb.sh \
  clients/android/app/build/outputs/apk/debug/app-debug.apk \
  <adb-serial>
```

If `adb` is not on PATH, you can set:

```bash
ADB_BIN=/root/Android/Sdk/platform-tools/adb \
  ./tools/install-proot-runtime-fixture-adb.sh \
  clients/android/app/build/outputs/apk/debug/app-debug.apk \
  <adb-serial>
```

The fixture's `proot` is a host-shell launcher; it only validates generation, status, timeouts, output limits, and tool routing, and provides no real Linux userspace or security isolation. After installing, call `runtime_status` and `linux_exec` in a conversation; real PRoot acceptance must replace it with an official or self-built arm64 runtime bundle. Downloads, resumable transfers, and formal signed releases are not part of the first-test path.

### Real PRoot Bundle

Generate an offline arm64 bundle containing Ubuntu Base, Node.js/npm, and Python/pip (full workflow in [Android offline Linux runtime](android-linux-runtime.md)):

```bash
./tools/build-proot-runtime.sh arm64-v8a build/proot-runtime-arm64
python3 tools/build-tawcroot.py --ndk "$ANDROID_HOME/ndk/28.2.13676358"
./tools/package-proot-bootstrap.sh
```

The artifacts include `proot`, `proot-loader`, `proot-libs/`, and a `rootfs/` with interpreters; DSH is not included. Gradle packages the resources from the packaged directory into the APK, preferring offline install in Settings. Legacy tar.gz bundles can also be preinstalled via ADB:

```bash
ADB_BIN=/mnt/c/Users/Lenovo/AppData/Local/Android/Sdk/platform-tools/adb.exe \
./tools/install-proot-runtime-bundle-adb.sh \
  /tmp/clawseed-real-proot/clawseed-proot-runtime-arm64-v8a.tar.gz \
  /tmp/clawseed-real-proot/manifest.json \
  clients/android/app/build/outputs/apk/debug/app-debug.apk \
  <adb-serial>
```

Execution of the real bundle is still the PRoot userspace compatibility layer; it provides no Android root or kernel-level isolation. Node.js and Python are included in the offline package; Git and compiler toolchains are not yet included.

Real-launch acceptance has been completed on a physical `arm64-v8a` device (Android API 36):

- The PRoot ELF executed successfully from the app's private directory;
- `PROOT_LOADER`, `LD_LIBRARY_PATH`, `PROOT_TMP_DIR`, and `PROOT_L2S_DIR` took effect;
- `/etc/lsb-release` in the Ubuntu Base rootfs was readable by a real guest shell;
- Gateway logs reported the real runtime generation as `ubuntu-24.04.5-arm64-v8a-proot-5.1.107.102-adb` (historical record; this runtime has been superseded by proot 5.1.107.105 (r5));
- `/api/tools` registered `runtime_status` and `linux_exec`.

SHA-256 of the bundle used in this test:

```text
2806f30a2aeef86be418e66adaf2457208b2c6516cfb4997dd625836cab96e61
```

## Windows ACP Build and Packaging

The Windows desktop release is the ACP v1 agent backend for dsh-Go. On Windows
(PowerShell), use `tools/build-windows.ps1`:

```powershell
# Run Windows/ACP tests and build the release binary
./tools/build-windows.ps1

# Build, package the portable ZIP, and build the NSIS Setup EXE
./tools/build-windows.ps1 -Package -Version 0.7.6
```

The release build uses:

```text
cargo build --release --locked --no-default-features --features acp,rag-pdf
```

`-Package` copies `clawseed.exe`, `packaging/windows/README-Windows.txt`, and
`packaging/windows/clawseed.toml.example` into a clean package directory,
generates `SHA256SUMS.txt`, creates
`dist/clawseed-windows-x64-acp-<version>.zip`, and—when NSIS 3.x
(`makensis`) is available—builds `dist/ClawSeed-Setup-<version>-x64.exe`.
The installer embeds the ClawSeed logo icon and version resource; its
`VERSION`/`VERSION4` defines come from the resolved release version (defaulting
to the Cargo package/binary version).

On Linux, cross-compile with `x86_64-pc-windows-gnu` and a MinGW-w64 toolchain
providing the linker, archive tool, and resource compiler (the repository's
`.cargo/config.toml` does not configure a Windows linker):

```bash
cargo build --release --locked --target x86_64-pc-windows-gnu \
  --no-default-features --features acp,rag-pdf

VERSION=0.7.6 ./tools/package-windows.sh
```

`tools/package-windows.sh` writes the portable ZIP to
`target/windows-dist/` (override with `OUT_DIR`) and invokes
`tools/build-windows-installer.sh` when `makensis` is found. Set
`BUILD_INSTALLER=0` to skip the installer.

The `Windows ACP Release` workflow (`.github/workflows/windows-release.yml`)
runs on `windows-v*` tags independently of Android releases: it runs the tests,
builds and packages the artifacts, writes `SHA256SUMS-windows.txt`, uploads a
workflow artifact, and attaches the ZIP, Setup EXE, and checksum file to the
GitHub Release. See [ACP Agent for dsh-Go Desktop](acp-agent.md) for the user
installation flow.

## Other Cross-Compilation Targets

The project configures multiple cross-compilation targets in `.cargo/config.toml`. Note: the musl/Windows targets only set rustflags and do not configure a linker (the environment must provide one, e.g. musl-gcc); only `aarch64-unknown-linux-gnu` has an explicit linker; the Android target's linker is injected by the build script via the `CARGO_TARGET_*_LINKER` environment variable:

| Target | Use Case | .cargo/config.toml configuration |
|--------|----------|--------|
| `x86_64-unknown-linux-musl` | Linux static linking | rustflags only: `-C link-arg=-static` |
| `aarch64-unknown-linux-gnu` | ARM64 Linux (Graviton) | linker = `aarch64-linux-gnu-gcc` |
| `aarch64-unknown-linux-musl` | ARM64 static linking | rustflags only: `-static` + 8MB stack |
| `x86_64-pc-windows-msvc` | Windows | rustflags only: `/STACK:8388608` |
| `aarch64-linux-android` | Android | rustflags: 8MB stack; linker injected by the build script env (NDK clang) |

```bash
# Build Linux static binary
cargo build --release --target x86_64-unknown-linux-musl

# Build ARM64 Linux
cargo build --release --target aarch64-unknown-linux-gnu
```

## Testing

### Running Tests

```bash
# Run all tests
cargo test

# Run tests for a specific crate
cargo test -p clawseed-agent
cargo test -p clawseed-tools

# Run a specific test
cargo test -p clawseed-agent e2e_single_tool_call_cycle

# Using cargo-nextest (parallel execution, faster)
cargo nextest run --locked --workspace

# Show output (no truncation)
cargo test -- --nocapture

# Run ignored tests
cargo test -- --ignored
```

### Test Categories

| Type | Location | Description |
|------|----------|-------------|
| Unit tests | `#[cfg(test)]` within `src/` files | Test individual functions/structs |
| Integration tests | `tests/agent_integration.rs` | Full agent cycle E2E tests |
| Robustness tests | `tests/agent_robustness.rs` | Error handling and edge cases |
| System tests | `tests/agent_system.rs` | Real backend (SQLite, etc.) integration |

### Test Utilities

| Tool | Purpose |
|------|---------|
| `MockProvider` | Scripted LLM responses (FIFO queue) |
| `RecordingProvider` | Record requests for assertion |
| `EchoTool` | Echo tool (returns input) |
| `CountingTool` | Counting tool (tracks invocation count) |
| `RecordingTool` | Recording tool (captures arguments) |
| `FailingTool` | Failing tool (simulates errors) |
| `build_agent()` | Build test agent (NoneMemory + NoopObserver) |
| `build_agent_with_sqlite_memory()` | Build agent with SQLite memory |

### Coverage

```bash
# Generate coverage with cargo-llvm-cov
./tools/coverage.sh

# Output
# coverage/index.html  — HTML report
# lcov.info            — LCOV format
```

## CI Pipeline

### Flow Diagram

```
┌─────────┐     ┌──────────────────────────────────────────────────┐     ┌───────────────────┐
│  Lint   │────→│        Build / Check / Test (all parallel)        │────→│ CI Required Gate  │
│ (15 min)│     │  ┌──────────┐  ┌──────────────┐  ┌────────────┐  │     │  if: always()     │
│         │     │  │  Build   │  │    Check     │  │    Test    │  │     │  any failure /    │
│  fmt    │     │  │  x86_64  │  │ all-features │  │  nextest   │  │     │  cancelled → fail │
│  clippy │     │  │  Linux   │  │ no-default   │  │  --locked  │  │     └───────────────────┘
│         │     │  │ (40 min) │  │ (20 min)     │  │ (30 min)   │  │
└─────────┘     │  └──────────┘  └──────────────┘  └────────────┘  │
                └──────────────────────────────────────────────────┘
```

All five jobs run on ubuntu-latest with Rust 1.95.0. Lint is the fast gate; Build, Check, and Test each depend only on Lint and run in parallel; Gate aggregates all results.

### Stage Details

#### Stage 1: Lint (15-minute timeout)

- Rust 1.95.0 + rustfmt + clippy
- `cargo fmt --all -- --check`
- `cargo clippy --release --workspace --all-targets -- -D warnings` (all warnings as errors)
- Uses rust-cache for speed

#### Stage 2: Build (40-minute timeout, gated on Lint)

- Build matrix has a single target: `x86_64-unknown-linux-gnu` (ubuntu-latest)
- Installs mold linker (clang + `-C link-arg=-fuse-ld=mold`)
- `cargo build --release --locked --target x86_64-unknown-linux-gnu`

#### Stage 2b: Check (20-minute timeout, parallel with Build, gated on Lint)

- Feature matrix checks:
  - `--all-features`
  - `--no-default-features`
- `cargo check --release --locked`

#### Stage 3: Test (30-minute timeout, gated on Lint, parallel with Build/Check)

- Uses **cargo-nextest** for parallel execution
- `cargo nextest run --release --locked --workspace`
- Installs mold linker (clang + `-C link-arg=-fuse-ld=mold`)

#### Stage 4: CI Required Gate (`if: always()`)

- Aggregates results of the lint/build/check/test jobs
- Fails if any job result is `failure` or `cancelled`

### Concurrency Control

- Concurrency group `ci-<PR number or commit SHA>` with `cancel-in-progress: true`: new pushes automatically cancel in-progress builds in the same group
- All jobs must pass for success

## Publishing Crates

The **Publish Crates** workflow (`.github/workflows/crates-publish.yml`) uploads publishable workspace crates to crates.io in dependency order:

`clawseed-api` → `clawseed-config` → `clawseed-providers` → `clawseed-memory` → `clawseed-tools` → `clawseed-agent` → `clawseed-gateway`

`clawseed` and `clawseed-acp` are private crates (`publish = false`) and are not uploaded.

Crates are versioned independently: each crate has its own explicit `version` in its `Cargo.toml`, and `[workspace.dependencies]` records the matching version for each internal dependency. A release only bumps and publishes the crates that changed. The Android app's displayed `SDK_VERSION` tracks `clawseed-agent`.

### Triggers

- Manual: **Actions → Publish Crates → Run workflow**, optionally providing `crate` (comma-separated crate names; empty processes all crates) and `dry_run`.
- Tag: push a `crates-v*` tag (for example `crates-v0.8.0`) to publish every crate whose manifest version is not yet on crates.io. Do not use `v*` tags, which trigger the Android APK workflow.

### Configuration

- Add a repository secret `CARGO_REGISTRY_TOKEN` containing a crates.io API token with publish-new and publish-update permissions.
- Create a GitHub Environment named `crates-io` with required reviewers if manual approval is desired.
- Bump the version of each crate that changed and keep its `version` and its `[workspace.dependencies]` entry in sync before running the workflow.

For each selected crate, the workflow reads its manifest version and checks the crates.io sparse index. If that version is already published, the crate is skipped (so unchanged crates are not republished). For versions that are not yet published, it validates packaging with `cargo package --locked --no-verify -p <crate>`, publishes with `cargo publish --locked`, and waits until the version is visible in the sparse index before moving to the next crate in dependency order. A failed run can be resumed and a dry run only performs the packaging checks. crates.io allows a burst of 5 new crates and then refills one new-crate slot every 10 minutes; the workflow detects rate-limit errors, waits, and retries automatically.

Manual equivalent:

```bash
cargo login
cargo publish --locked -p clawseed-api
# wait until the new version is visible in the crates.io index
cargo publish --locked -p clawseed-config
# continue in dependency order for the crates whose versions changed
```

crates.io may rate-limit new crate publishing; the workflow handles this automatically, and a manual re-run also skips already-published versions.

## Code Quality Tools

```bash
# Format
cargo fmt --all

# Lint check
cargo clippy -- -D warnings

# Security audit
cargo deny check

# Dependency audit
cargo audit
```

## Profiling

```bash
# Build with release-fast profile + samply profiler
./tools/profile.sh
```
