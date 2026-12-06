# 浅色主题配色与交互修复方案

> 状态：已实现——除 A9 外全部落地（A1–A8、A10、A11、B1/B2、C1–C3、D、E、F、G）；A9 为待决策项，原"长度保持 10"前提与代码不符，见 §3。
> 实现证据（2026-12-06 核对）：AppColors.kt:62,104-117（background #F1F4F6、primaryActionLabel/userBubble/inputRestingBorder 等浅色扩展）；GlassSurface.kt:127,143-144（tint 0.66/0.60、chromaMultiplier 0f、whitePoint 0.22/0.30）；ClawseedNavHost.kt:131（渐变 alpha 0.10）；MessageBubble.kt:161（userBubble）；SettingsViewModel.kt:57（dirtySections）；strings.xml:121（chat_model_picker_title）；SessionDrawer.kt:380,416（折叠提示/DateRange）；PersonaManagerScreen.kt:326（MoreVert）；MainActivity.kt:131-132 与 ChatScreen.kt:557,601（画布与遮罩）；ScheduledTasksScreen.kt:179,189-205（A10）；SettingsHome.kt:68,94,110,133,166（A11）；SettingsScreen.kt:1701-1705（C2）；DataTransferSection.kt:831（C3）。
> 所有路径相对于 `clients/android/app/src/main/kotlin/dev/clawseed/demo/`（测试为 `app/src/test/...`）。

## 1. 背景

在模拟器（1080×2424，density 420）上走查浅色模式后确认的问题：

- 设置/管理页的卡片与背景几乎同色（1.03–1.05:1），描边近白（1.05–1.10:1），层级全靠发丝线。
- 页面中部有一条青色带（`primaryContainer` 45% 渐变），玻璃卡片采样后又被 `chromaMultiplier(1.15)` 放大，卡片渲染成 `#F2F8FB` 而不是白。
- 主按钮文字 4.38:1（低于 AA），且与"选中态"同款；分身色是 Tailwind 默认饱和色；用户气泡 1.17:1。
- 聊天页与其它页是两套背景/玻璃体系；聊天页浮动顶栏、输入栏没有遮罩，正文从按钮缝隙和系统导航栏下透出。
- 交互：设置页保存模型不一致且返回即丢弃；模型切换入口用齿轮图标且无当前标记；抽屉折叠后整块空白；分身卡片 `+` 实为"复制"。

已确认的取舍：**只改浅色，深色渲染保持不变**；保留玻璃感但去掉青雾；主按钮保留浅青 tonal，只加深文字和描边；只留一个强调色；交互修 A+B 两档（下列 C–G）。

## 2. 验收指标（以模拟器截图取样为准）

| 指标 | 现状 | 目标 |
|---|---|---|
| 页面背景（设置页中部） | `#E8F2F6` | `#EEF3F5` 左右，中性偏冷 |
| 卡片填充（玻璃） | `#EFF4F7` / `#F2F8FB` | `#F8FAFB`–`#FBFCFD`（中性白） |
| 卡片 / 背景对比 | 1.03–1.05:1 | ≥ 1.08:1 |
| 卡片描边 | `#FAFEFF`（1.05:1） | `#CDD3DC`（约 1.45:1） |
| 首页快捷卡片 | 填充 = 背景 | 纯白 `#FFFFFF`，与背景 ≥ 1.10:1 |
| 主按钮文字 | 4.38:1 | ≥ 4.5:1（`#24505F`，7.05:1） |
| 输入框静止描边 | `#727B88`（3.92:1） | `#858E9B`（3.03:1，守住 WCAG 1.4.11） |
| 用户气泡 / 聊天背景 | 1.17:1 | ≥ 1.4:1 |
| 分身头像白字 | 最低 3.3:1 | ≥ 4.5:1 |
| 深色模式 | — | 截图逐像素无变化 |

## 3. 主题与玻璃（A）

**A1. 颜色 token** — `ui/theme/AppColors.kt`（已实现）
- `LightColors.background`：`#F7F8FA` → `#F1F4F6`（页面画布）。其余 token 全部不动（`outline`、`primary`、`error`、`surfaceContainerHigh` 等被 `AppColorsTest` 约束）。
- 在 `success`（`:93-95`）旁新增浅色专用扩展，全部用 `surface.luminance() > 0.5f` 判断，保证深色逐值不变：

| 扩展 | 浅色 | 深色 |
|---|---|---|
| `primaryActionLabel` | `#24505F` | `primary` |
| `primaryActionBorder` | `#2F5D6E` | `primary` |
| `selectedBorder` | `primary.copy(alpha = 0.55f)` | `primary` |
| `userBubble` | `#C6CFDB` | `surfaceContainerHigh` |
| `inputRestingBorder` | `#858E9B` | `outline` |
| `cardBorder` | `outlineVariant`（`#CDD3DC`） | `outlineVariant` |

**A2. 页面渐变** — `ui/navigation/ClawseedNavHost.kt:132-134`（已实现，现 :131）
中间色标 `primaryContainer` 的 alpha：浅色 `0.45 → 0.10`，深色保持 `0.45`。保留一点可模糊的内容，玻璃仍然成立。

**A3. 玻璃光学** — `ui/components/GlassSurface.kt:115-131`（按已有的 `lightSurface`，`:103`）（已实现，现 :127,143-144）
- 浅色 tint 改为 `Color.White.copy(alpha = if (inputGlass) 0.66f else 0.60f)`；深色保持原表达式。
- `chromaMultiplier(if (lightSurface) 0f else 1.15f)` —— 去掉把背景色度放大 1.15 倍的来源。
- `whitePoint` 浅色由 `0.28 / 0.35` 降到 `0.22 / 0.30`；深色 `-0.18` 不变。

**A4. 玻璃填充** — `GlassSurface.kt:78-85`（已实现）
`GlassLevel.Surface` 在浅色下改为不透明 `surfaceContainerLowest`（`#FFFFFF`），深色仍为 `surface`。首页快捷卡片位于 haze source 子树内、拿不到玻璃，这一步让它们成为真正的白卡片。

**A5. 描边统一** — `GlassSurface.kt:104-111`（已实现）
浅色下所有 `GlassContainer` 层级（无论是否有 haze）描边统一为 `colors.cardBorder`；深色分支原样保留。`ClawSeedCard.kt:32` 未选中态已是 `outlineVariant`，不变。

**A6. 主按钮与选中态** — `GlassSurface.kt:216-228`（已实现）
- `prominent && !dangerous` 且浅色：`contentColor = primaryActionLabel`、`borderColor = primaryActionBorder`（按下态同色）；填充仍是 `primaryContainer`。深色不变。
- 选中态描边降为 `selectedBorder`：`ClawSeedCard.kt:32`、`ClawSeedChoiceChip.kt:31`、`ClawSeedNavigationRow.kt:32`。这样同一浅青底上，按钮（深字 + 实边）与选中（常规字 + 淡边）一眼可分。

**A7. 输入框静止描边** — `ui/components/ClawSeedTextField.kt:38`（已实现）
`unfocusedBorderColor = if (glass) outlineVariant.copy(alpha = 0.5f) else colors.inputRestingBorder`。聚焦 `primary`、错误 `error` 不变。
取舍说明：没有采用"统一到 `outlineVariant`"（1.38:1），因为输入框边界主要靠描边，低于 3:1 不满足 WCAG 1.4.11；`#858E9B` 是仍满足 3:1 的最浅值。

**A8. 用户气泡** — `ui/chat/components/MessageBubble.kt:160`（已实现，现 :161）
`surfaceContainerHigh` → `colorScheme.userBubble`。助手正文及其它 `surfaceContainerHigh` 使用者不变。

**A9. 分身色板** — `ui/persona/PersonaVisuals.kt:36-45`（待决策，未实施）
原计划：替换为与品牌色同明度同饱和度的一组（OKLCH L≈0.52 / C≈0.068，品牌色 `#3D7083` 为 L0.517 / C0.062），并**长度保持 10**以避免哈希索引漂移：
`#8C5955 #865F40 #756939 #54734D #397667 #32747F #466D8E #616590 #785D84 #87596E`
现状核对（2026-12-06）：代码实际为 **8 色 muted 色板**（`#3D7083 #4B718E #5E6F98 #756B91 #8B657F #9A6B68 #927B5B #667E67`，PersonaVisuals.kt:36-45），品牌色 `#3D7083` 即首项；"长度保持 10"的前提不成立。是否替换为上述 10 色方案（会改变现有分身头像颜色，且长度 8→10 引起哈希索引漂移）留待决策。
网关里持久化的 6 位十六进制自定义色（`parsePersonaColor`，`:189`）原样生效，无需迁移。

**A10. 警告横幅** — `ui/scheduled/ScheduledTasksScreen.kt:173-200`（已实现，现 :179,189-205）
描边由 `outlineVariant` 改为 `error.copy(alpha = 0.2f)`；"去设置"链接由 `primary` 改为 `onErrorContainer`，避免青色压在粉色上。

**A11. 分组图标统一强调色** — `ui/settings/SettingsHome.kt:68, 94, 110, 133, 166`（已实现）
五处 `tint` 全部改为 `colorScheme.primary`（`secondary` / `tertiary` 与 `primary` 色相只差 7°，不再假装有区别）。

## 4. 聊天页（B）

**B1. 画布颜色** — `MainActivity.kt:126`（已实现，现 :131-132）
根 `Surface` 颜色：浅色用 `background`（`#F1F4F6`），深色仍用 `surface`（亮度判断）。其它页面自带渐变，不受影响；聊天页由此与设置页统一为"浅灰画布 + 白卡片"。

**B2. 顶栏 / 输入栏遮罩** — `ui/chat/ChatScreen.kt:445-548`（`GlassBackdropHost` 的 `background` lambda）（已实现，现 :557,601）
在消息列表之后追加两个渐变遮罩（仅浅色）：
- 顶部：`align(TopCenter)`，高度 `topSystemInset + 56.dp` 实色 + `24.dp` 渐隐，颜色为聊天画布色。
- 底部：`align(BottomCenter)`，从 `bottomBarTopPx` 向下实色到屏幕底、向上 `24.dp` 渐隐。
必须放在 `background` lambda 内：玻璃控件采样的是 haze source，放在 `content` 里玻璃仍会采样到消息，遮罩等于无效。不改动 `imeInsets`、`chatTopContentPadding` 与系统栏 insets。

## 5. 设置页交互（C）

**C1. 未保存改动提示** — `ui/settings/SettingsViewModel.kt`、`SettingsScreen.kt:139-140`（已实现，dirtySections 见 SettingsViewModel.kt:57）
- `SettingsUiState` 增加 `dirtySections: Set<Int>`（按页面字符串资源 id）。
- 置脏：LLM 表单（`updateChannelName:275`、`updateWireApi:276`、`updateBaseUrl:280`、`toggleCatalogModel:288`、`updateApiKey:298`、`selectModel:302`、`updateVision:307`、`updateReasoningEffort:308`、`updateMaxTokens:316`、`updateContextWindowTokens:320`）、`updateSessionTtlHours:312`、`updateTavilyApiKey:462`、`updateConfigToml:232`。
- 清脏：`saveConfig:687`、`saveSessionTtl:696`、`saveSearchCredentials:701`、`saveConfigToml:714`、`editChannel:236`。
- `goBack()`（`:139`）是顶栏返回与 `BackHandler` 的唯一入口：当前页在 `dirtySections` 中时弹出 `AlertDialog`（"放弃修改" / "继续编辑"），放弃则照常返回并清脏。
- `DataTransferSection()`（`SettingsScreen.kt:314`）新增 `onDirtyChange: (Boolean) -> Unit` 参数；内部对 WebDAV 表单与自动备份策略的字段变更置脏，`saveWebDavSettings`（`DataTransferSection.kt:190`）及备份策略保存成功后清脏。
- 即时生效的页（开关/分段/滑块/语音）沿用现有 `successMessage` snackbar（`:130-135`），不新增。

**C2. 会话天数字段** — `SettingsScreen.kt:1658-1661`（已实现，现 :1701-1705）
`ttlHoursToDays(0)` 返回 `"0"` 而不是空串；`ttlDaysToHours("0")` 与 `SettingsHome.kt:95-97` 的"永不删除"映射都已兼容。

**C3. WebDAV 按钮主次** — `ui/settings/DataTransferSection.kt:791-832`（已实现，现 :831）
"保存 WebDAV 连接"保持 `ClawSeedButton`（Primary）；"测试连接"改为 `ClawSeedOutlinedButton`，宽度、启用条件与 loading 不变。

## 6. 模型切换（D，已实现）

`ui/chat/ChatModelPicker.kt:20-46`、`ui/chat/ChatScreen.kt:643-647`
- 新增参数 `currentProvider: String?`、`currentModel: String?`（取自 `uiState`）；匹配的渠道行与模型行加 `Icons.Default.Check` 尾标和 `stateDescription`。
- 拆开复用按钮：`dismissButton` 为"返回"（仅在已选渠道时显示），`confirmButton` 为"关闭"。
- 标题改用新字符串，不再复用 `persona_provider_label`（中英文都是 "Provider"）。
- 顶栏入口的 `contentDescription` 改用新字符串 `chat_model_picker_open` 并加 tooltip。

## 7. 抽屉（E，已实现）

`ui/drawer/SessionDrawer.kt`
- 折叠态提示（`:359`）：分组折叠时在标题下追加一行 `bodySmall` / `onSurfaceVariant` 文本，内容为前两个会话名以 ` · ` 连接、单行省略（与 `:361-369` 的"全部置顶"提示同一样式）。避免点一下折叠后整块空白、毫无解释。
- 定时任务图标（`:399`）由 `Icons.Default.Info` 改为 `Icons.Default.DateRange`（与"关于"的 info 区分）。

## 8. 分身卡片（F，已实现）

`ui/persona/PersonaManagerScreen.kt:301-320`
- 把"复制"和"删除"收进 `⋮` 溢出菜单（`Icons.Default.MoreVert`），菜单项带文字；卡片上不再出现第二个 `+`（右下角 FAB 的 `+` 才是"新建"）。
- "开始"保留 `Icons.Default.PlayArrow`，`contentDescription` 用新字符串 `persona_start_chat`。

## 9. 定时任务卡片（G，已实现）

`ui/scheduled/ScheduledTasksScreen.kt`
把操作按钮行（`:311-356`）移到重复周期/上次执行信息之后（`:361+`），顺序变为：名称·时间 → 消息 → 模式·分身 → 下次执行 → 重复 → 操作。仅调整顺序。

## 10. 新增字符串（`values/strings.xml` 与 `values-zh-rCN/strings.xml` 同步）

`chat_model_picker_title`、`chat_model_picker_provider`、`chat_model_picker_current`、`chat_model_picker_open`、`persona_start_chat`、`drawer_group_collapsed_hint`、`settings_unsaved_title`、`settings_unsaved_message`、`settings_unsaved_discard`。

## 11. 图标依赖：维持 core-only

`app/build.gradle.kts:164` 注明 "Material Icons (core only to control APK size)"，因此**不新增** `material-icons-extended`。原计划里的 `Tune` / `ContentCopy` / `ChatBubbleOutline` / `Schedule` 改为 core 图标方案：顶栏入口保留齿轮（见下）、复制与删除进溢出菜单、定时任务用 `DateRange`、开始保留 `▶`。

遗留：齿轮图标仍然容易让人以为是"设置"。要彻底解决有两条路，后续单独决定：
1. 引入 `material-icons-extended`，换成 `Tune`。
2. 把模型切换入口从顶栏移到输入栏上方，做成"模型名 ▾"的文字胶囊（顶栏标题也能多出约 56dp 空间）。

## 12. 验证

1. `cd clients/android && ./gradlew :app:testDebugUnitTest --tests '*AppColorsTest'`，再跑全量 `:app:testDebugUnitTest`；为新扩展补一条加法测试（`primaryActionLabel`/`primaryActionBorder` 在 `primaryContainer` 上 ≥4.5、`userBubble` 在 `surface` 上 ≥1.4、`inputRestingBorder` 在 `surfaceContainerLow` 上 ≥3、深色 scheme 与 OLED scheme 不变）。不修改现有断言。
2. `./gradlew :app:lintDebug`、`./gradlew :app:assembleDebug`，`adb install -r app/build/outputs/apk/debug/app-debug.apk`。
3. 模拟器复测并取样：第 2 节的每一项指标；聊天页滚动时顶栏/输入栏下方不再透出正文；四个表单页改完直接返回会弹确认、已保存后不弹；会话设置显示 `0`；模型切换两层都有当前标记；抽屉折叠有提示；分身卡片图标语义正确。
4. 切到深色模式逐屏对比，确认与改动前一致。

## 13. 风险与取舍

- 浅/深判断只有 `surface.luminance() > 0.5f` 一处来源；所有新分支都必须用它，不能用 `isSystemInDarkTheme`。
- 分身色由名称哈希取模，改色板会让现有分身的头像颜色变化；当前色板长度为 8（并非原计划假设的 10），任何长度变化都会引起索引漂移，A9 决策时需一并评估。
- `dirtySections` 必须在保存成功和切换渠道时清零，否则返回会被过期提示拦住。
- 玻璃描边在浅色下统一为 `cardBorder` 后，下拉菜单等浮层（`SessionDrawer.kt:478` 等）会失去原来的 `outline α.46` 边；需要在白底上确认浮层仍可辨认。
- 遮罩是浅色专用；深色模式下同样的透出问题留到深色那一轮处理。
- 输入框静止描边保持 ≥3:1 是有意取舍；若更想要"极淡描边"，可改为 `outlineVariant`，但要接受非文本对比度降到 1.38:1。

> AI生成
