# 开放事项与待决策

> 内部跟踪文档，不是当前功能文档；当前行为以对应模块文档和代码为准。

## UI 与主题

- **分身色板（A9）**：当前 `PersonaVisuals.kt` 为 8 色 muted 色板（`#3D7083` 开头）。原浅色主题方案建议替换为 10 色 OKLCH 色板；但名称哈希按色板长度取模，长度 8→10 会改变现有分身颜色并引起索引漂移。需决定保留 8 色、仅在 8 色内换色，或接受迁移。

## 用户画像与导出隐私

- **Android 计划确认/撤销接线**：SDK 已有 `createUserProfileChangePlan`、`applyUserProfileChangePlan`、`undoUserProfileOperation`，但 app 层尚未接入 UI 与真机验收。
- **导出隐私策略**：当前 Android 代码没有 `excludeSensitive` 开关，导出按所选分类显式包含 `USER_PROFILE`/`MEMORY`。需决定新增隐私过滤开关，或在导出界面明确提示并要求确认。
- **发版验收**：使用签名一致的 Release APK，在保留现有应用数据的前提下完成真机覆盖升级验收。

## 知识图谱与记忆

- 后续自动召回/有效时间/拓扑/导入路线见 [知识图谱路线图](knowledge-graph-roadmap.md)。当前仍是手动捕获、检索、关系和证据管理。
- Android `DataCategory` / `DataTransferManager` 尚未包含 `knowledge.db`；知识库备份与恢复仍为待实施项。
- 后台语义合并、历史问答、普通记忆有效期等记忆增强仍为后续阶段。

## Windows

- **P2**：Windows 本地 embedding / ONNX Runtime 打包方案或明确降级策略；DPAPI / Windows Credential Manager 凭据存储；代码签名、SmartScreen 与 release 体积/稳定性基线。
- **P3**：跨平台 UI 策略（继续 dsh-Go，或独立 fork/自研薄 ACP Client；注意 AGPL-3.0 合规）。
- **发布证据**：按 [Windows 发版验收清单](windows-release-acceptance-checklist.md) 记录一次实际 Windows CI 与发版验收结果。

## A2A

- [个人 Agent A2A 架构设计](personal-agent-a2a-architecture.md) 是未来设计，当前未实施。需要确认是否继续作为长期路线保留；若近期不做 A2A，可从文档目录删除（git 历史仍可追溯）。
