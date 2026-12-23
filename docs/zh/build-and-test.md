# 编译与测试流程

## 概述

ClawSeed 使用 Cargo workspace 管理多 crate 项目，支持多平台交叉编译（Linux、macOS、Android），并配有完整的 CI 流水线。

## 本地编译

### 基础编译

```bash
# 开发编译（快速，无优化）
cargo build

# Release 编译（最大优化，用于发布）
cargo build --release

# 快速 Release（8 个 codegen units，迭代更快）
cargo build --profile release-fast
```

### 编译 Profile 对比

| Profile | opt-level | LTO | codegen-units | strip | panic | 用途 |
|---------|-----------|-----|---------------|-------|-------|------|
| `dev` | 0 | — | — | — | unwind | 日常开发 |
| `release` | z | fat | 1 | true | abort | 生产发布 |
| `release-fast` | z | fat | 8 | true | abort | 快速迭代 |
| `ci` | z | thin | 16 | true | abort | CI 流水线 |
| `dist` | z | fat | 1 | true | abort | 分发构建 |

### 运行 Gateway

```bash
# 开发模式
cargo run -- gateway --host 0.0.0.0 --port 3000

# Release 模式
./target/release/clawseed gateway --host 0.0.0.0 --port 3000
```

## Android 交叉编译

### 构建脚本

使用 `tools/build-clawseed-android.sh` 进行 Android 交叉编译：

```bash
# 默认编译 aarch64 (arm64-v8a)
./tools/build-clawseed-android.sh

# 指定架构
./tools/build-clawseed-android.sh aarch64   # arm64-v8a
./tools/build-clawseed-android.sh x86_64    # x86_64 (模拟器)
./tools/build-clawseed-android.sh armv7     # armeabi-v7a

# 仅检查（不生成二进制）
./tools/build-clawseed-android.sh aarch64 check
```

### 支持的 Android 架构

| 架构参数 | Rust Target | Android ABI |
|----------|-------------|-------------|
| `aarch64` | `aarch64-linux-android` | `arm64-v8a` |
| `x86_64` | `x86_64-linux-android` | `x86_64` |
| `armv7` | `armv7-linux-androideabi` | `armeabi-v7a` |

### NDK 配置

脚本按以下顺序确定 NDK 根目录，不做版本扫描，固定拼接 `ndk/29.0.14206865`：

1. 优先使用 `ANDROID_NDK_ROOT` 环境变量（直接作为 NDK 根目录）
2. 其次使用 `ANDROID_HOME/ndk/29.0.14206865`
3. `ANDROID_HOME` 未设置时，兜底根路径为 `/home/zuoxin/Android/Sdk`，即 `/home/zuoxin/Android/Sdk/ndk/29.0.14206865`

NDK 需要的组件：
- NDK clang 编译器（API level 21+）
- AR 归档工具
- 设置 `CC`、`AR`、`CARGO_TARGET_*_LINKER` 环境变量

### 编译输出

二进制文件自动复制到 Android 项目的 jniLibs 目录；构建脚本还会从 ONNX Runtime 官方 AAR 提取 `libonnxruntime.so` 一并放入对应 ABI 目录（供 local-embedding 的 load-dynamic 模式运行时加载）：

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

若 AAR 中缺少对应 ABI 的 `libonnxruntime.so`，脚本会警告并跳过，该设备上的 embedding 回退为纯关键词检索。

### Feature Flags

Android 构建使用 `--no-default-features --features android,local-embedding`（脚本内 `FEATURES="android,local-embedding"`）。

| Crate | Feature | 默认 | 说明 |
|-------|---------|------|------|
| `clawseed` | `android` | no | Android 平台适配（构建脚本显式启用） |
| `clawseed` | `local-embedding` | yes | 本地 embedding（构建脚本显式启用） |
| `clawseed-agent` | `cron-engine` | yes | 定时任务引擎 |
| `clawseed-gateway` | `channel-nostr` | no | Nostr 通道 |
| `clawseed-gateway` | `observability-prometheus` | no | Prometheus 指标 |
| `clawseed-gateway` | `tls-tests` | no | TLS 测试 |

### 编译 Android Demo APK

```bash
# 1. 交叉编译 Rust 二进制
./tools/build-clawseed-android.sh aarch64

# 2. 编译 Android APK
cd clients/android
./gradlew assembleDebug    # Debug 版本
./gradlew assembleRelease  # Release 版本

# APK 输出
# app/build/outputs/apk/debug/app-debug.apk
# app/build/outputs/apk/release/app-release.apk
```

如果要为 Android App 配置在线 PRoot runtime 清单，在构建时传入 HTTPS 地址：

```bash
./gradlew \
  -PprootRuntimeManifestUrl=https://example.com/clawseed/proot/manifest.json \
  -PprootRuntimePublisherKeyId=release-2026 \
  -PprootRuntimePublisherKey='<base64-ed25519-public-key>' \
  assembleDebug
```

未配置 manifest 时不会自动下载 runtime；已安装的本地 runtime 仍可由执行后端使用。
开发测试可以显式加入 `-PprootRuntimeAllowUnsigned=true` 使用未签名夹具；该模式也允许通过本地 HTTP manifest/archive 验证安装流程。生产构建不得启用该选项，生产 runtime 必须使用 HTTPS 和签名清单。

### PRoot App 开发夹具（adb 预置）

首个 App 测试版本不依赖下载服务器。生成 fixture 后，脚本会安装 Debug APK，并通过 `run-as` 将 runtime generation 写入应用私有目录：

```bash
./tools/install-proot-runtime-fixture-adb.sh \
  clients/android/app/build/outputs/apk/debug/app-debug.apk \
  <adb-serial>
```

如果 `adb` 不在 PATH，可以设置：

```bash
ADB_BIN=/root/Android/Sdk/platform-tools/adb \
  ./tools/install-proot-runtime-fixture-adb.sh \
  clients/android/app/build/outputs/apk/debug/app-debug.apk \
  <adb-serial>
```

该 fixture 的 `proot` 是 host-shell launcher，只验证 generation、状态、超时、输出限制和工具路由，不提供真实 Linux 用户空间或安全隔离。安装后在对话中调用 `runtime_status` 和 `linux_exec`；真实 PRoot 验收必须替换为官方或自建的 arm64 runtime bundle。下载、断点续传和正式签名发布暂不属于首测路径。

### 真实 PRoot bundle

生成包含 Ubuntu Base、Node.js/npm、Python/pip 的离线 arm64 bundle（完整流程见 [Android 离线 Linux runtime](android-linux-runtime.md)）：

```bash
./tools/build-proot-runtime.sh arm64-v8a build/proot-runtime-arm64
python3 tools/build-tawcroot.py --ndk "$ANDROID_HOME/ndk/28.2.13676358"
./tools/package-proot-bootstrap.sh
```

产物包含 `proot`、`proot-loader`、`proot-libs/` 和含解释器的 `rootfs/`，不包含 DSH。Gradle 将 packaged 目录中的资源打入 APK，优先在设置中离线安装。旧版 tar.gz bundle 也可通过 ADB 预置：

```bash
ADB_BIN=/mnt/c/Users/Lenovo/AppData/Local/Android/Sdk/platform-tools/adb.exe \
./tools/install-proot-runtime-bundle-adb.sh \
  /tmp/clawseed-real-proot/clawseed-proot-runtime-arm64-v8a.tar.gz \
  /tmp/clawseed-real-proot/manifest.json \
  clients/android/app/build/outputs/apk/debug/app-debug.apk \
  <adb-serial>
```

真实 bundle 的执行仍然是 PRoot 用户态兼容层，不提供 Android Root 或内核级隔离。Node.js 和 Python 已纳入离线包；Git 和编译工具链尚未纳入。

已在实体 `arm64-v8a` 设备（Android API 36）完成真实启动验收：

- PRoot ELF 成功从 App 私有目录执行；
- `PROOT_LOADER`、`LD_LIBRARY_PATH`、`PROOT_TMP_DIR` 和 `PROOT_L2S_DIR` 生效；
- Ubuntu Base rootfs 中的 `/etc/lsb-release` 可被真实 guest shell 读取；
- Gateway 日志报告真实 runtime generation 为 `ubuntu-24.04.5-arm64-v8a-proot-5.1.107.102-adb`（历史记录；该 runtime 已被 proot 5.1.107.105（r5）取代）；
- `/api/tools` 注册了 `runtime_status` 和 `linux_exec`。

本次测试 bundle SHA-256：

```text
2806f30a2aeef86be418e66adaf2457208b2c6516cfb4997dd625836cab96e61
```

## Windows ACP 构建与打包

Windows 桌面版发布产物是面向 dsh-Go 的 ACP v1 Agent 后端。在 Windows
（PowerShell）上使用 `tools/build-windows.ps1`：

```powershell
# 运行 Windows/ACP 测试并构建 release 二进制
./tools/build-windows.ps1

# 构建、打包便携 ZIP，并构建 NSIS Setup EXE
./tools/build-windows.ps1 -Package -Version 0.7.6
```

Release 构建参数为：

```text
cargo build --release --locked --no-default-features --features acp,rag-pdf
```

`-Package` 会将 `clawseed.exe`、`packaging/windows/README-Windows.txt` 和
`packaging/windows/clawseed.toml.example` 复制到干净的打包目录，生成
`SHA256SUMS.txt`，创建 `dist/clawseed-windows-x64-acp-<version>.zip`；当检测到
NSIS 3.x（`makensis`）时还会构建 `dist/ClawSeed-Setup-<version>-x64.exe`。
安装程序已嵌入 ClawSeed Logo 图标与版本资源，其 `VERSION`/`VERSION4` 定义来自
解析后的发布版本（默认取 Cargo 包/二进制的版本号）。

在 Linux 上使用 `x86_64-pc-windows-gnu` 交叉编译，并需要提供链接器、归档工具
和资源编译器的 MinGW-w64 工具链（仓库的 `.cargo/config.toml` 未配置 Windows
链接器）：

```bash
cargo build --release --locked --target x86_64-pc-windows-gnu \
  --no-default-features --features acp,rag-pdf

VERSION=0.7.6 ./tools/package-windows.sh
```

`tools/package-windows.sh` 将便携 ZIP 输出到 `target/windows-dist/`（可通过
`OUT_DIR` 覆盖），若找到 `makensis` 则调用
`tools/build-windows-installer.sh`；设置 `BUILD_INSTALLER=0` 可跳过安装包构建。

`Windows ACP Release` 工作流（`.github/workflows/windows-release.yml`）由
`windows-v*` 标签触发，与 Android 发版相互独立：执行测试、构建并打包产物、生成
`SHA256SUMS-windows.txt`、上传工作流 artifact，并将 ZIP、Setup EXE 和校验文件
附加到 GitHub Release。用户安装流程参见[面向 dsh-Go 桌面版的 ACP Agent](acp-agent.md)。

## 其他交叉编译目标

项目在 `.cargo/config.toml` 中配置了多个交叉编译目标。注意：musl/Windows 目标只设置 rustflags，未配置 linker（需环境自行提供，如 musl-gcc）；仅 `aarch64-unknown-linux-gnu` 显式配置了 linker；Android 目标的 linker 由构建脚本通过 `CARGO_TARGET_*_LINKER` 环境变量注入：

| Target | 用途 | .cargo/config.toml 配置 |
|--------|------|--------|
| `x86_64-unknown-linux-musl` | Linux 静态链接 | 仅 rustflags：`-C link-arg=-static` |
| `aarch64-unknown-linux-gnu` | ARM64 Linux (Graviton) | linker = `aarch64-linux-gnu-gcc` |
| `aarch64-unknown-linux-musl` | ARM64 静态链接 | 仅 rustflags：`-static` + 8MB 栈 |
| `x86_64-pc-windows-msvc` | Windows | 仅 rustflags：`/STACK:8388608` |
| `aarch64-linux-android` | Android | rustflags：8MB 栈；linker 由构建脚本环境变量注入（NDK clang） |

```bash
# 编译 Linux 静态二进制
cargo build --release --target x86_64-unknown-linux-musl

# 编译 ARM64 Linux
cargo build --release --target aarch64-unknown-linux-gnu
```

## 测试

### 运行测试

```bash
# 运行所有测试
cargo test

# 运行特定 crate 的测试
cargo test -p clawseed-agent
cargo test -p clawseed-tools

# 运行特定测试
cargo test -p clawseed-agent e2e_single_tool_call_cycle

# 使用 cargo-nextest（并行执行，更快）
cargo nextest run --locked --workspace

# 显示输出（不截断）
cargo test -- --nocapture

# 运行被忽略的测试
cargo test -- --ignored
```

### 测试分类

| 类型 | 位置 | 说明 |
|------|------|------|
| 单元测试 | `src/` 文件内 `#[cfg(test)]` | 测试单个函数/结构体 |
| 集成测试 | `tests/agent_integration.rs` | 完整 Agent 循环 E2E 测试 |
| 健壮性测试 | `tests/agent_robustness.rs` | 错误处理和边界情况 |
| 系统测试 | `tests/agent_system.rs` | 真实后端（SQLite 等）集成 |

### 测试工具

| 工具 | 用途 |
|------|------|
| `MockProvider` | 脚本化 LLM 响应（FIFO 队列） |
| `RecordingProvider` | 记录请求用于断言 |
| `EchoTool` | 回显工具（返回输入） |
| `CountingTool` | 计数工具（追踪调用次数） |
| `RecordingTool` | 记录工具（捕获参数） |
| `FailingTool` | 失败工具（模拟错误） |
| `build_agent()` | 构建测试 Agent（NoneMemory + NoopObserver） |
| `build_agent_with_sqlite_memory()` | 构建带 SQLite 的 Agent |

### 覆盖率

```bash
# 使用 cargo-llvm-cov 生成覆盖率
./tools/coverage.sh

# 输出
# coverage/index.html  — HTML 报告
# lcov.info            — LCOV 格式
```

## CI 流水线

### 流程图

```
┌─────────┐     ┌──────────────────────────────────────────────────┐     ┌───────────────────┐
│  Lint   │────→│         Build / Check / Test（三者并行）           │────→│ CI Required Gate  │
│ (15 min)│     │  ┌──────────┐  ┌──────────────┐  ┌────────────┐  │     │  if: always()     │
│         │     │  │  Build   │  │    Check     │  │    Test    │  │     │  任一 failure /   │
│  fmt    │     │  │  x86_64  │  │ all-features │  │  nextest   │  │     │  cancelled → 失败 │
│  clippy │     │  │  Linux   │  │ no-default   │  │  --locked  │  │     └───────────────────┘
│         │     │  │ (40 min) │  │ (20 min)     │  │ (30 min)   │  │
└─────────┘     │  └──────────┘  └──────────────┘  └────────────┘  │
                └──────────────────────────────────────────────────┘
```

五个 job 全部运行在 ubuntu-latest，Rust 1.95.0。Lint 是快速门禁；Build、Check、Test 均只依赖 Lint，三者并行；Gate 汇总全部结果。

### 阶段详情

#### Stage 1: Lint（15 分钟超时）

- Rust 1.95.0 + rustfmt + clippy
- `cargo fmt --all -- --check`
- `cargo clippy --release --workspace --all-targets -- -D warnings`（所有警告视为错误）
- 使用 rust-cache 加速

#### Stage 2: Build（40 分钟超时，依赖 Lint）

- 构建矩阵仅一个目标：`x86_64-unknown-linux-gnu`（ubuntu-latest）
- 安装 mold 链接器（clang + `-C link-arg=-fuse-ld=mold`）
- `cargo build --release --locked --target x86_64-unknown-linux-gnu`

#### Stage 2b: Check（20 分钟超时，与 Build 并行，依赖 Lint）

- Feature 矩阵检查：
  - `--all-features`
  - `--no-default-features`
- `cargo check --release --locked`

#### Stage 3: Test（30 分钟超时，依赖 Lint，与 Build/Check 并行）

- 使用 **cargo-nextest** 并行执行
- `cargo nextest run --release --locked --workspace`
- 安装 mold 链接器（clang + `-C link-arg=-fuse-ld=mold`）

#### Stage 4: CI Required Gate（`if: always()`）

- 汇总 lint/build/check/test 四个 job 的结果
- 任一 job 为 `failure` 或 `cancelled` 时整体失败

### 并发控制

- 并发分组为 `ci-<PR 编号或提交 SHA>`，`cancel-in-progress: true`：新推送自动取消同组进行中的构建
- 所有 job 必须通过才算成功

## 发布 Crates

**Publish Crates** workflow（`.github/workflows/crates-publish.yml`）会按依赖顺序将可发布的 workspace crate 上传到 crates.io：

`clawseed-api` → `clawseed-config` → `clawseed-providers` → `clawseed-memory` → `clawseed-tools` → `clawseed-agent` → `clawseed-gateway`

`clawseed` 与 `clawseed-acp` 是私有 crate（`publish = false`），不会上传。

crate 采用独立版本号：每个 crate 在自己的 `Cargo.toml` 中声明显式 `version`，`[workspace.dependencies]` 中记录对应内部依赖版本。每次发布只 bump 并发布有改动的 crate；Android 展示的 `SDK_VERSION` 跟随 `clawseed-agent` 版本。

### 触发方式

- 手动：**Actions → Publish Crates → Run workflow**，可选填写 `crate`（逗号分隔的 crate 名称；留空处理全部 crate）与 `dry_run`。
- Tag：推送 `crates-v*` tag（例如 `crates-v0.8.0`），发布所有 manifest 版本尚未出现在 crates.io 的 crate。不要使用 `v*` tag，因为 `v*` 会触发 Android APK workflow。

### 配置

- 在仓库 Secrets 中添加 `CARGO_REGISTRY_TOKEN`，使用具备 publish-new 和 publish-update 权限的 crates.io API token。
- 如需人工审批，创建名为 `crates-io` 的 GitHub Environment 并配置 required reviewers。
- 发布前只 bump 有改动的 crate 版本，并保证该 crate 的 `version` 与 `[workspace.dependencies]` 中对应条目一致。

对每个选中的 crate，workflow 会读取其 manifest 版本并查询 crates.io sparse index：版本已发布则直接跳过（未更新的 crate 不会重发）；版本尚未发布时，使用 `cargo package --locked --no-verify -p <crate>` 预检查打包，再执行 `cargo publish --locked`，并等待该版本出现在 sparse index 后才按依赖顺序发布下一个 crate。失败后可重新运行续传；dry run 仅执行打包检查。crates.io 对新 crate 的发布限流为 burst 5 个、之后每 10 分钟恢复 1 个额度；workflow 会识别限流错误并自动等待重试。

等效手动命令：

```bash
cargo login
cargo publish --locked -p clawseed-api
# 等待新版本在 crates.io index 可见
cargo publish --locked -p clawseed-config
# 仅按依赖顺序发布版本有变化的 crate
```

crates.io 可能对新 crate 发布限流；workflow 会自动处理限流等待重试，手动重新运行也会跳过已发布的版本。

## 代码质量工具

```bash
# 格式化
cargo fmt --all

# Lint 检查
cargo clippy -- -D warnings

# 安全审计
cargo deny check

# 依赖检查
cargo audit
```

## 性能分析

```bash
# 使用 release-fast profile 编译 + samply 分析
./tools/profile.sh
```
