# Android Linux 运行时按需下载开发计划

> 状态：设计稿（2026-12-31），未实施。  
> 范围：从 Android release APK 移除内嵌的 Linux 运行时，改为首次使用时按需下载；复用 OSS 主源 + GitHub Releases 兜底，补齐 manifest 签名、运行时发布流水线、首次启动与设置页体验。  
> 相关文档：[Android Linux 运行时说明](../zh/android-linux-runtime.md)、[开放事项](open-items.md)。

## 背景

v2.5.3 arm64 release APK 大小为 `132,685,053` 字节（约 `126.5 MiB`），拆包后构成如下：

| 组成 | APK 内大小 | 占比 |
|---|---:|---:|
| `assets/clawseed-runtime/runtime.tar.xz` | 83.59 MiB | 66.1% |
| 原生库（`libclawseed.so`、`libonnxruntime.so` 等） | 18.39 MiB | 14.5% |
| DEX（Kotlin/Compose/依赖） | 16.92 MiB | 13.4% |
| BouncyCastle 资源 | 3.96 MiB | 3.1% |
| res / resources | 1.77 MiB | 1.4% |
| PDFBox 资源 | 1.54 MiB | 1.2% |

其中 `runtime.tar.xz` 是 Ubuntu rootfs + Node.js + Python + Git，本身已用 xz 压缩，且 `app/build.gradle.kts` 中 `noCompress += listOf("xz", "gz")`，APK 无法再压缩。它占了约三分之二的体积，导致每次更新 APK 都要重复下载约 83 MiB 的运行时。

### 现有代码基础

仓库里已经实现了远程运行时的大部分能力：

- `clients/android/sdk/embedded/src/main/kotlin/dev/clawseed/sdk/embedded/ProotRuntimeManager.kt`
  - 支持 `manifestUrl` 远程 manifest、按 `runtime_id` 版本化安装；
  - 支持 `tar.gz` / `tar.xz` / `zip`，下载使用 `.part` + HTTP Range 断点续传；
  - 校验 manifest 的 `abi`、`min_android`、`archive_size`、`archive_sha256`；
  - 解压后做可执行文件检查、健康检查、`active.json` 切换、保留上一版本回滚；
  - 通过 `publisherKeys` 调用 `RuntimeManifestVerifier` 做 Ed25519 签名校验。
- `clients/android/sdk/embedded/src/main/kotlin/dev/clawseed/sdk/embedded/RuntimeManifestVerifier.kt`
  - 已实现 canonical JSON（按键排序、排除 `signature`）和 Ed25519 验签。
- `clients/android/app/build.gradle.kts`
  - 已有 `prootRuntimeManifestUrl`、`prootRuntimePublisherKeyId`、`prootRuntimePublisherKey`、`prootRuntimeAllowUnsigned` 四个 Gradle 属性，并写入 `BuildConfig`。
- `clients/android/app/src/main/kotlin/dev/clawseed/demo/ClawseedService.kt`、`ui/settings/ProotRuntimeViewModel.kt`
  - 已把上述配置传给 `ProotRuntimeManager`，已有安装/更新/回滚/健康检查入口和进度状态。
- APK 更新已采用 OSS + GitHub 双源：`AppUpdateChecker`、`ApkDownloader`、`.github/workflows/android-apk.yml`、`tools/build-oss-update.mjs`。

### 现状缺口

1. release APK 仍内嵌 `runtime.tar.xz`；Gradle 默认 `runtimeAbi = "arm64-v8a"` 并挂载 `build/proot-runtime-arm64/packaged`。
2. CI 没有把运行时上传到 OSS / GitHub Releases，也没有给 manifest 签名。
3. `tools/build-proot-runtime.sh` 生成的 manifest 只有单个 `archive_url`，没有备用源；`base_url` 默认还是 `https://example.com/clawseed/proot`。
4. 远程路径的 HTTP 客户端不跟随 3xx 重定向，而 GitHub Releases 下载会 302 到 `objects.githubusercontent.com`。
5. `BuildConfig` 的 manifest URL、publisher key 在 release 构建中仍未配置，release 远程模式处于未启用状态。
6. 首次启动和设置页没有针对“需要下载约 80 MiB、解压后约 360 MiB、需要预留约 450 MiB 空间”的明确提示和网络/存储错误处理。

## 目标与非目标

### 目标

- arm64 release APK 不再包含 `assets/clawseed-runtime/runtime.tar.xz`；预期从约 126.5 MiB 降到约 **43 MiB**（后续 R8 / BouncyCastle 清理另算）。
- 首次安装或运行时丢失时，从网络按需下载运行时；已安装运行时在升级 APK 后继续复用，不重复下载。
- 双源下载：
  - 主源：阿里云 OSS `dl.clawseed.top`；
  - 兜底：GitHub Releases（manifest 与 archive 都可兜底）。
- 所有远程 manifest 必须 Ed25519 签名校验；所有 archive 必须校验大小与 SHA-256；release 禁止 unsigned manifest。
- 下载支持断点续传、切换源时避免复用错误分片、下载失败保留旧版本可回滚、错误可重试。
- 运行时独立于 app 版本发布；设置页可检查更新、重试、回滚、清理。
- 发布流水线自动上传、签名并验证 OSS 与 GitHub 两侧文件。

### 非目标

- 不改 Rust gateway / proot 执行语义，不改运行时内部目录结构和组件检查规则。
- 不把 `libproot.so`、`libproot-loader.so`、`libtalloc.so`、`libandroid-shmem.so`、`libtawcroot.so` 移出 APK（合计不到 1 MiB，且需要作为可执行文件从 `nativeLibraryDir` 运行）。
- 首版不拆分 `libonnxruntime.so`、不开启 R8、不精简 rootfs 内容；这些作为后续独立减重项。
- 不做 Play Asset Delivery / App Bundle 分包；APK 仍从 `dl.clawseed.top` 与 GitHub Release 分发。
- 不提供完全离线首次安装（离线首次安装只保留开发/测试用的打包开关）。
- 不做多 ABI 运行时同时打包；每个构建只发布对应 ABI 的运行时。

## 设计基线

### 1. 下载来源与 URL 约定

**主源 OSS**

- manifest（短缓存 `Cache-Control: public, max-age=60`）：
  `https://dl.clawseed.top/clawseed/runtimes/<abi>/latest.json`
- archive（不可变路径，长缓存 `public, max-age=31536000, immutable`）：
  `https://dl.clawseed.top/clawseed/runtimes/<abi>/<runtime_id>/runtime.tar.xz`
- `Content-Type: application/x-xz`；
- 沿用 APK 发布时的验证方式：HTTP 200、文件大小、SHA-256、Range 206。

**兜底 GitHub Releases**

- archive 使用独立 runtime tag，不跟随每个 app 版本重复上传：
  `https://github.com/lzx1413/clawseed/releases/download/runtime-<runtime_id>/runtime-<abi>.tar.xz`
- manifest 兜底挂在最新 app release 的小文件：
  `https://github.com/lzx1413/clawseed/releases/latest/download/runtime-<abi>.json`
- 每次发布 app 版本时补齐这个 JSON；runtime archive 只在 runtime 变化时上传一次。
- GitHub asset 下载会 302 到 `objects.githubusercontent.com`，客户端必须支持重定向；签名和 SHA-256 校验不因来源改变而放宽。

### 2. Manifest 格式与签名

保持 `schema_version = 1`，对现有字段向后兼容，新增可选字段 `archive_fallback_urls`：

```json
{
  "schema_version": 1,
  "runtime_version": "ubuntu-24.04.5-node-24.22.1-python-3.12.15-git-2.43.0-arm64-v8a-r6",
  "runtime_id": "ubuntu-24.04.5-node-24.22.1-python-3.12.15-git-2.43.0-arm64-v8a-r6",
  "abi": "arm64-v8a",
  "min_android": 26,
  "archive_size": 87654321,
  "unpacked_size": 378000000,
  "archive_format": "tar.xz",
  "archive_url": "https://dl.clawseed.top/clawseed/runtimes/arm64-v8a/<runtime_id>/runtime.tar.xz",
  "archive_fallback_urls": [
    "https://github.com/lzx1413/clawseed/releases/download/runtime-<runtime_id>/runtime-arm64-v8a.tar.xz"
  ],
  "archive_sha256": "<64 lowercase hex>",
  "publisher_key_id": "clawseed-runtime",
  "signature": "<base64(ed25519(canonical_json_without_signature))>",
  "components": {
    "node": "24.22.1",
    "python": "3.12.15",
    "git": "2.43.0"
  }
}
```

约束：

- OSS manifest 与 GitHub manifest 是同一份已签名 JSON，内容完全一致。
- `archive_url`、`archive_fallback_urls` 都只允许 `https://`；客户端按顺序尝试，每个来源都独立记录失败原因。
- `RuntimeManifestVerifier` 已支持 `JSONArray` 和任意字段的 canonical 排序；新增字段不需要修改验签算法，但需要补充对 `archive_fallback_urls` 的签名覆盖测试。
- 签名私钥只放 GitHub Secrets（如 `RUNTIME_PUBLISHER_PRIVATE_KEY`），key id 固定 `clawseed-runtime`；公钥不作为秘密，通过 Gradle 属性/默认常量写入 APK。
- release 构建必须设置 `prootRuntimePublisherKey` 且保持 `prootRuntimeAllowUnsigned = false`；仅本地开发/测试可显式开启 `allowUnsigned`。

### 3. 客户端选择与下载流程

1. **manifest 获取**
   - 并行请求 OSS manifest 与 GitHub manifest，单次超时沿用 `AppUpdateChecker` 的 6 秒级短超时；
   - 跟随最多 5 次 301/302/303/307/308 重定向，仍只允许 HTTPS（HTTP 仅开发模式）；
   - 校验 signature、abi、min_android、archive size/sha 字段合法性；
   - 选择规则：优先 OSS 的有效 manifest；OSS 不可达、非 2xx、超时、验签失败时使用 GitHub 有效 manifest；两者都失败则报错并可重试；
   - 如果两个 manifest 都有效但 `runtime_id` 不同，使用 OSS 结果（两端由同一发布流水线更新，签名保证来源可信）。

2. **archive 下载**
   - 先尝试 `archive_url`，失败（网络错误、超时、403/404/5xx、重定向错误）后依次尝试 `archive_fallback_urls`；
   - 同一来源内保留 `.part` + Range 续传；切换来源前丢弃 `.part`（或 `.part.meta` 记录来源 URL，来源不一致就重建），避免把不同源分片拼在一起；
   - 下载完成后严格校验 `archive_size` 与 `archive_sha256`，不一致删除临时 archive 并尝试下一个来源；
   - 解压前检查 `unpacked_size` 与可用空间（现有 `unpacked_size + unpacked_size / 5 + archiveSize` 规则）。

3. **安装与更新**
   - 复用 `ProotRuntimeManager` 现有版本目录、staging、`active.json`、健康检查与回滚；
   - 首次安装：无 active runtime 时安装到新 generation；
   - 更新：`updateInstalled()` 获取 manifest，若 `runtime_id` 与当前 active 相同则提示已是最新；不同则安装新 generation，保留旧 generation 作为回滚目标；失败保留旧 active 不变；
   - 已安装运行时存在时，正常启动不请求网络；只有用户点“更新运行时”或状态损坏时才访问 manifest；
   - 进度阶段沿用并细化：`manifest` → `download` → `verify` → `extract` → `check` → `ready`；错误信息区分无网络、manifest 验签失败、所有来源失败、空间不足、校验失败、解压/健康检查失败。

4. **首次启动与设置页体验**
   - 首次安装进入引导页时检测 `ProotRuntimeState.NOT_INSTALLED`，展示运行时大小、解压占用、存储空间、下载进度、重试按钮；
   - 提供是否允许蜂窝网络下载的明确提示；默认不静默在蜂窝网络下载，用户确认后继续；
   - release note / 首次引导中说明“本地 Linux 工具需要首次下载运行时”；
   - 设置页 `ProotRuntimeCard` 保留现有状态信息，并显示当前来源/进度、检查更新、重试、回滚、清理入口；
   - 如果运行时缺失，本地 Linux 工具相关入口应显式提示需要先完成下载，不得静默失败。

5. **升级兼容**
   - 老版本用户升级到新 APK 时，已解压的 runtime 仍在 `filesDir/proot-runtime` 的 active generation 中，新包没有内嵌 archive 也能直接 READY，不需要重新下载；
   - 卸载重装或清除数据后视为全新安装，需要重新下载；
   - 开发/测试环境保留一个 Gradle/脚本开关，允许把本地 `packaged` runtime 重新打进 APK，用于离线模拟器和仪器测试；默认 release 关闭。

### 4. CI 发布流程

在 `.github/workflows/android-apk.yml` 的 tag 发布流程中增加：

1. 构建或复用 `build/proot-runtime-arm64`（沿用现有 `build-proot-runtime.sh` 和缓存）；
2. 用 `RUNTIME_PUBLISHER_PRIVATE_KEY` 对 manifest 签名，生成带 `archive_url`、`archive_fallback_urls`、`signature` 的最终 manifest；
3. 上传 archive 到 OSS 版本路径：
   `oss://${OSS_BUCKET}/clawseed/runtimes/arm64-v8a/<runtime_id>/runtime.tar.xz`
   - 长缓存、`application/x-xz`、不可变；
4. 上传最新 manifest 到 OSS：
   `oss://${OSS_BUCKET}/clawseed/runtimes/arm64-v8a/latest.json`
   - 短缓存 60 秒；
5. GitHub 侧：
   - 创建/更新独立 tag `runtime-<runtime_id>` 的 release，上传 `runtime-arm64-v8a.tar.xz`；
   - 把同一份 manifest 作为 `runtime-arm64-v8a.json` 附加到当前 app release，支撑 `releases/latest/download/runtime-arm64-v8a.json`；
6. 校验：
   - OSS archive HTTP 200、大小、SHA-256、Range 206、manifest 可拉取且验签通过；
   - GitHub asset/manifest 可下载且大小、SHA-256 一致；
7. 构建 Android release APK：
   - 不再把 `runtime.tar.xz` 与内嵌 `manifest.json` 放入 APK（proot 相关 native libs 仍保留）；
   - 传入 `-PprootRuntimeManifestUrl=...`、`-PprootRuntimePublisherKeyId=clawseed-runtime`、`-PprootRuntimePublisherKey=...`；
   - 产物校验：`unzip -l` 确认不存在 `assets/clawseed-runtime/runtime.tar.xz`，并记录 APK 大小；
   - 现有 `update.json` 生成、OSS/GitHub 上传与校验逻辑保持不变。

### 5. 代码改动清单

| 文件 | 改动 |
|---|---|
| `tools/build-proot-runtime.sh` | 生成 manifest 时支持传入 OSS 主 URL、GitHub fallback URL；保持 runtime 构建逻辑不变 |
| `tools/sign-runtime-manifest.py`（新增） | 读取 manifest，按 `RuntimeManifestVerifier` 的 canonical JSON 规则签名，输出最终 manifest；提供 verify 子命令供 CI 自检 |
| `.github/workflows/android-apk.yml` | 运行时签名、OSS/GitHub 上传与校验、release 构建参数、APK 体积/内容断言 |
| `clients/android/sdk/embedded/.../ProotRuntimeManager.kt` | 双 manifest 获取与选择、重定向、archive 备用源、分片来源管理、错误分类、同版本更新判断 |
| `clients/android/sdk/embedded/.../RuntimeManifestVerifier.kt` | 保持验签逻辑；补充 fallback 字段签名测试覆盖 |
| `clients/android/app/build.gradle.kts` | release 默认不打包 runtime archive；支持显式 `prootRuntimeBundle` 开发开关；写入默认 manifest URL 与公钥配置 |
| `clients/android/app/src/main/kotlin/dev/clawseed/demo/ClawseedService.kt` / `ui/settings/ProotRuntimeViewModel.kt` | 传递新配置；细化下载状态与错误文案 |
| `clients/android/app/src/main/kotlin/dev/clawseed/demo/ui/onboarding/FirstRunRuntimePrompt.kt` | 首次启动下载引导、进度、重试、蜂窝网络/存储提示 |
| `clients/android/app/src/main/kotlin/dev/clawseed/demo/ui/settings/SettingsScreen.kt` | `ProotRuntimeCard` 显示下载来源/进度/更新/回滚/清理 |
| `clients/android/app/src/main/res/values*/strings.xml` | 中英文新增下载引导、错误、进度文案 |
| `docs/zh/android-linux-runtime.md`、`docs/en/android-linux-runtime.md` | 更新运行时按需下载、离线限制、发布/签名流程说明 |

### 6. 测试与验收

**单元测试（sdk/embedded）**

- manifest 签名校验：正确签名通过；篡改 `archive_url`、`archive_fallback_urls`、size、sha256、abi 后失败；不同 key id 失败；
- 双源选择：OSS 正常用 OSS；OSS 超时/非 2xx/验签失败时用 GitHub；两者都失败返回明确错误；
- 重定向：模拟 302 到另一 HTTPS 地址后能继续下载；拒绝跳到 HTTP；重定向次数超限失败；
- archive 回退：主源 500/断流后切 GitHub 成功；切换来源时不复用旧源 `.part`；
- 续传：同源 Range 206 续传成功；服务端返回 200 时从头下载；大小/SHA-256 不一致时失败；
- 安装/更新：同 `runtime_id` 不重复安装；新 `runtime_id` 安装后旧版本可回滚；失败保留旧 active。

**Android 构建与发布验证**

- release APK 中不存在 `assets/clawseed-runtime/runtime.tar.xz`；
- APK 体积显著下降（以移除 83.6 MiB archive 为基准，目标 < 60 MiB）；
- tag 发布流水线在 OSS 与 GitHub 都生成可访问的 archive 与已签名 manifest，且校验一致。

**真机 / 模拟器验收**

- 全新安装（arm64 真机优先；模拟器用 x86_64 构建配置验证同流程）：
  - 有网首次启动显示下载进度，完成后 runtime `READY`，本地工具可用；
  - 下载中断/杀进程后重进可续传；
  - 屏蔽 OSS 域名（或 hosts/代理）后自动走 GitHub 兜底；
  - 无网启动显示可重试错误，不崩溃；
  - 存储不足时在下载/解压前给出明确错误；
  - 篡改 manifest / archive 被拒绝，不覆盖当前 active；
- 升级验证：
  - 老版本（已内置并解压 runtime）升级到无内嵌 runtime 的新包，不触发重新下载，状态仍 READY；
  - 运行中手动“更新运行时”成功切换 generation，失败可回滚；
  - 清理运行时后回到未安装状态并可重新下载；
- 验证本地开发离线打包开关仍可用于无网络测试。

## 实施阶段

1. **阶段 1：manifest 签名与格式**
   - 扩展构建脚本生成 `archive_fallback_urls`；新增签名工具与验签单元测试；
   - 产物：可手工生成、签名、校验的 manifest。
2. **阶段 2：客户端双源下载**
   - 改造 `ProotRuntimeManager` 的 manifest 双源、重定向、archive 回退、分片来源管理；
   - 产物：SDK 单元测试覆盖签名、回退、续传、更新/回滚。
3. **阶段 3：CI 发布与 release 去内嵌**
   - workflow 上传 OSS/GitHub 运行时与 manifest，release APK 参数切换为远程模式并加体积/内容断言；
   - 产物：新 release APK 不含 runtime archive，发布校验通过。
4. **阶段 4：首次启动与设置页体验**
   - 首次启动下载引导、进度、网络/存储提示、设置页更新/回滚/错误文案；
   - 产物：中英文文案与模拟器/真机验收。
5. **阶段 5：文档与回归**
   - 更新中英文运行时文档、发布说明；回归 APK 更新、现有运行时安装与回滚路径。

## 风险与待确认事项

- **首次启动必须联网**：不内置运行时后，全新安装需要约 80 MiB 下载和约 450 MiB 可用空间；是否允许跳过下载先使用纯聊天（本地工具禁用），还是首次启动必须下载完成，需产品确认。
- **蜂窝网络下载**：80 MiB 流量较大；建议默认提示并让用户选择 Wi-Fi 或继续蜂窝，不静默下载。
- **GitHub 兜底速度**：国内访问 GitHub 可能较慢/不稳定；OSS 是主源，GitHub 只保证可用性，若后续需要第三镜像可在 `archive_fallback_urls` 追加。
- **密钥管理**：Ed25519 私钥需配置到 GitHub Secrets 并制定轮换流程；公钥变更需要发版，旧 key id 应保留一段时间以兼容。
- **发布复杂度**：每次 tag 需要构建/复用 runtime、签名、上传 OSS 与 GitHub 并校验；runtime 构建已有缓存，预计主要增加约 83 MiB 上传耗时。
- **后续减重**：本计划完成后再评估 R8 minify/shrinkResources、BouncyCastle 资源裁剪、PDFBox 资源和 `libonnxruntime.so` 按需化。
