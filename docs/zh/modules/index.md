# 模块

ClawSeed 采用 Cargo workspace 组织，各 crate 之间依赖关系清晰。

| Crate | 角色 |
|-------|------|
| [clawseed-api](api.md) | 核心 trait 定义（纯接口，无实现） |
| [clawseed-agent](agent.md) | Agent 循环、Hook、分发、运行时组装 |
| [clawseed-tools](tools.md) | 25+ 内置工具实现 |
| [clawseed-providers](providers.md) | LLM Provider 实现 |
| [clawseed-memory](memory.md) | SQLite 记忆 + 向量搜索 |
| [clawseed-config](config.md) | TOML 配置 schema 与加载 |
| [clawseed-gateway](gateway.md) | Axum HTTP/WS 服务器 + 远程工具桥 |

跨模块专题：[媒体（media v2）](media.md) — 内容寻址存储与不透明身份、媒体 HTTP API、消息引用与模型投影、`media_read`、展示协议 v2、插件媒体契约、workspace 快照与回收。

跨模块专题：[多 Workspace 与路径策略](workspaces.md) — 锚点与会话 cwd 分离、运行时文件系统布局、workspace 注册表与 API、会话绑定与删除事务、外部存储根与 Linux 挂载。

跨模块规则：[平台适配层](platform.md) — 平台无关协议/trait、适配器边界，以及当前和待迁移的平台相关模块。
