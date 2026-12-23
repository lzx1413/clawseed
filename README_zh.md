<p align="center">
  <img src="assets/clawseed.png" alt="ClawSeed" width="240" />
</p>

<p align="center">
  <strong>基于 Rust、可在 Android 手机上运行的 AI Agent。</strong>
</p>

<p align="center">
  <a href="https://github.com/lzx1413/clawseed/releases/latest"><strong>下载最新 Android APK</strong></a>
</p>

<p align="center">
  <a href="LICENSE-MIT"><img src="https://img.shields.io/badge/license-MIT%20OR%20Apache%202.0-blue.svg" alt="License" /></a>
  <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/rust-edition%202024-orange?logo=rust" alt="Rust Edition 2024" /></a>
  <a href="https://github.com/lzx1413/clawseed/actions/workflows/ci.yml"><img src="https://github.com/lzx1413/clawseed/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
  <a href="README.md">English</a> | <strong>中文</strong>
</p>

<p align="center">
  <img src="docs/assets/clawseed-prev.jpeg" alt="ClawSeed 在笔记本与 Android 手机上的运行界面" width="720" />
</p>

---

ClawSeed 是一款直接运行在 Android 手机上的 AI Agent 应用。Gateway、Agent 循环、记忆和工具都在设备本地执行；数据只会因你选择的 LLM 提供商、模型下载，以及你主动开启的备份或更新而离开手机。安装 APK、配置提供商即可开始对话，无需自建服务器。

同一套 Rust 运行时也提供面向 **[dsh-Go](https://github.com/ccch1mneyyy/dsh-Go) 桌面版**的 Windows x64 **ACP v1 stdio Agent 后端**。dsh-Go 可直接启动 `clawseed acp` 并使用 dsh-Go 中配置的模型通道，详见 [ACP Agent 指南](docs/zh/acp-agent.md)。

## 功能

- **dsh-Go 桌面版 ACP Agent** — Windows x64 `clawseed acp` stdio 后端，支持会话恢复、权限、图片、流式工具进度、模型/推理强度配置，并自动使用 dsh-Go 模型通道环境变量
- **流式聊天与富媒体** — 内容寻址的图片、音频、视频和文档（PDF、DOCX、Markdown、文本、CSV）统一管线，支持流式上传、断点续读，以及 LaTeX、Markdown、表格和代码高亮
- **分身系统** — 为不同任务设置独立人格、模型、思考模式、记忆、工具、技能、插件准入，并自动拥有独立工作区的专属助手
- **技能系统** — 按需加载的可复用多步工作流，可声明权限，激活指令作为工具结果追加到对话历史
- **持续积累的记忆** — 会话记忆、结构化用户画像和手动维护的知识图谱
- **定时任务与语音** — 可重复的定时提示（每日/工作日/单次），可选的语音播报
- **跨应用工具** — 通过 CETP 调用其他 Android App 暴露的能力，例如九财花的持仓与行情数据
- **端内与 Linux 工具** — 内置设备信息、位置工具；可选 arm64 或 x86_64 Linux 运行时承载 Python/Node.js 插件和 CLI 工具，支持插件热重载与单次调用文件暂存
- **多 Workspace** — 每个分身和会话绑定到独立项目目录，记忆、技能与人格仍集中在同一锚点；支持 Workspace 备份恢复，Android 可选开启共享存储访问
- **提供商自由** — DeepSeek、通义千问、OpenAI 兼容接口、Anthropic、Ollama、OpenCode 等预设，以及支持 ChatGPT 登录的自定义渠道
- **思考与掌控** — 可折叠的扩展思维链卡片、上下文压力环与用量详情、一键重新生成、会话管理和平板双栏布局
- **主题与手感** — 浅色、深色和 OLED 模式，六种配色预设与自定义色相，可选触觉反馈

## 快速开始

1. [下载最新 APK](https://github.com/lzx1413/clawseed/releases/latest) 并安装到 Android 设备。
2. 打开应用，在设置中配置 Provider 和模型。
3. 开始对话；按需添加附件、创建分身或设置定时提示。

安装与使用细节：[Android 使用指南](docs/zh/android-demo.md) · [媒体与附件](docs/zh/android-file-attachments.md) · [全部版本](https://github.com/lzx1413/clawseed/releases)

### dsh-Go 桌面版 Windows Agent

从 [Windows 版本发布](https://github.com/lzx1413/clawseed/releases?q=windows-v) 下载 `ClawSeed-Setup-<version>-x64.exe` 安装包或便携版 ZIP；在 dsh-Go 中新增 Custom ACP Agent，Command 填 `clawseed`、Args 填 `acp`，然后绑定 dsh-Go 中配置的模型通道。安装程序按用户安装并将 `clawseed` 加入 `PATH`，且不会覆盖已有配置。模型通道优先级、配置项与故障排查见 [ACP Agent 指南](docs/zh/acp-agent.md)。

## 动态

- **ClawSeed Android 2.5.0** — 新增 MCP 全链路支持（运行时、Gateway 与 Android 端服务器管理、工具/资源/Prompt 浏览、按分身控制 MCP server、Streamable HTTP 与 Linux 运行时 stdio）；升级记忆提取、排序、时态/实体召回与 embedding 修复；扩展 ACP 适配器与 Windows 桌面 Agent；Rust runtime 升级至 0.8.0 并支持各 crate 独立版本发布。[发布说明](CHANGELOG.md)

历史版本：[CHANGELOG](CHANGELOG.md) · [GitHub Releases](https://github.com/lzx1413/clawseed/releases)

## 底层 Rust 运行时

应用构建在 ClawSeed 开源的 Rust Agent 运行时之上：静态、可审计的核心（Agent 循环、Provider、记忆、分身、Hook、审批、工具注册表），加上可动态发现、加载和限权的扩展层（Linux 插件、CETP 应用工具、WebSocket 远程工具），扩展无需重新编译核心。同一套 crate 也可以构建 CLI、机器人、由移动客户端通过 WebSocket 注册设备工具的服务端 Agent，以及面向 dsh-Go 桌面版的 Windows ACP Agent 后端。

- [架构总览](docs/zh/architecture.md) · [构建与测试](docs/zh/build-and-test.md) · [模块参考](docs/zh/modules/index.md)
- [面向 dsh-Go 桌面版的 ACP Agent](docs/zh/acp-agent.md) · [远程工具调用](docs/zh/remote-tool-call.md) · [Android 客户端](clients/android/README_zh.md) · [教程](docs/zh/tutorials/index.md)
- [多 Workspace 与路径策略](docs/zh/modules/workspaces.md) — 会话工作目录、workspace 注册表、删除语义与外部存储根

ClawSeed 的 trait 驱动架构源自 [ZeroClaw](https://github.com/zeroclaw-labs/zeroclaw)，但定位为运行时而非应用，并在其上提供了完整的 Android 应用。

## 许可证

双重许可：[MIT](LICENSE-MIT) 或 [Apache 2.0](LICENSE-APACHE)，可任选其一。
