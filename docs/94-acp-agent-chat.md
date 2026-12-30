# 94 · ACP Agent Chat：结构化 agent 对话标签

> 状态：已落地（0.12.10 开发线）。本文是设计决策与排障判据的单一事实源；
> 操作层面见引擎清单与自定义配置一节。

## 1. 是什么

Codex 在引擎列表里只有一个「Codex」（id `codex-app-server`）：优先走原生 App Server，起不来（老版本没有
`app-server` 子命令 / spawn 失败 / initialize 失败）时自动改走 `codex`（codex-acp 桥）并提示「已改用 ACP 兼容模式」；
设置 → 工具 → Agent Chat 可开「Codex 始终使用 ACP 兼容模式」。旧 id `codex` 的会话照旧经 ACP 续接（id 兼容决策见
`src-tauri/src/commands/acp_chat_commands/launch.rs` 文件头）。入口、CLI 用法和协议边界见 [Codex App Server 接入](./codex-app-server.md)。

**运行配置（launch profile）**：启动页的引擎 chip 旁可选运行配置（默认「系统默认」= CLI 自己的登录与配置）。
只支持本机的 Codex（App Server：`-c` 覆盖 + 环境变量 / `CODEX_HOME`；ACP 兜底：`CODEX_CONFIG` JSON + 同一份环境变量）
与 Claude（claude-agent-acp：`ANTHROPIC_*` / `CLAUDE_CONFIG_DIR` / 模型环境变量；原生 Claude 片段只有 `env` 段生效，
用户 `~/.claude/settings.json` 的 `env` 仍可能覆盖进程环境）。其余引擎与远程（SSH）会话不支持（后端拒绝，界面说明）。
解析规则与终端启动同源（`TerminalService::build_agent_chat_launch_overlay`），但不继承工作空间供应商。
配置只在会话启动时生效；会话 meta / 快照记 `launchProfileId`，重启、续接、分叉沿用。

`agent-chat` 是第 9 种 pane 标签类型：Cursor 式的结构化 agent 对话（流式
Markdown 气泡、工具调用卡、审批/提问卡、plan 面板、diff 内联），背后引擎
是用户已装的 CLI（claude/codex/grok/gemini/…），经 **ACP（Agent Client
Protocol，Zed 系标准）** 通信。与终端标签是并列关系，不替代 TUI。

**落位（0.12.23 起）**：Agent Chat 标签与终端、浏览器、文件等标签一样开在**任意普通布局**里——
所有入口都经 `openAgentChat`，落在 `options.layoutId`（缺省当前布局）的 `options.paneId`
（缺省活动窗格），**不切布局**；标签可在布局间自由拖动。0.11.x 引入的「Agent Chat 专用
固定布局」（`layout-agent-chat`：自动供给、不可删/改名/拖动，纯度 enforcer 把终端等赶回
CLI 布局，rehydrate 时把散落的对话标签归拢进来）已取消。当初它是产品形态选择（对话
单独一个空间），不是为了规避会话中断：ACP 会话活在后端子进程、对话状态在
`useAgentChatStore`（按 tabId），标签组件随布局切换卸载/重挂本来就成立——专用布局自己
也会被切走。它的 enforcer 修的「空白区 / 关闭路径混入终端标签」两类事故只是纯度规则
本身的副产物，规则取消后不复存在。

旧数据迁移（`cc-panes-layout` 持久化 v5 → v6，`stores/panes/legacyAgentChatLayout.ts`，只跑一次）：
旧专用布局若是**空壳**——单个窗格（未分屏），没有标签或只有一个「空白新对话」——直接删除；
否则原样保留为普通布局（id、名字不变，用户可自行删改）。「空白新对话」= `agent-chat`
标签且无 `projectPath` / `agentEngineId` / `parentTabId` / `forkReviewId`、标题仍为默认
「Agent Chat」（对话正文不随标签持久化，只能按标签字段判定）。删掉的若是当前布局，
`currentLayoutId` 回落第一个普通布局；一个普通布局都不剩时 `ensureLayoutState` 补默认布局。

Agent Chat 工作空间（`ensure_agent_chat_workspace`，`isAgentChat`）仍是没选项目时新对话的默认
cwd，但和默认工作空间一样**不进侧边栏工作空间列表**；例外是用户往里加过项目
（`projects` 非空）时照常列出，否则那些项目没有入口。启动页项目菜单里的显示不变。

同族但不同物：`AgentChatView`（终端标签内的 Terminal⇄Chat 切换视图）是
**只读 transcript 回看**（读 CLI 落盘的 jsonl），与本文的活会话标签是两条
轨道，注意区分。

## 2. 为什么选 ACP（决策记录）

- docs/55 H3 曾判「Native Chat 第二渲染管线不做」，理由是会产生第二套消息
  协议、审批 UI 和适配矩阵。**ACP 把这三样全部外部化了**：协议是行业标准
  （v1 稳定，v2 draft 于 2026-07 发布）、适配器由 agentclientprotocol org
  维护、审批/plan/diff 都在 spec 里。判定的前提消失，故重启。
- 订阅经济学：claude-agent-acp 包官方 Agent SDK，走 `claude login` 凭据，
  订阅额度可用（对比 pi 魔改路线要走 API key 计费）。
- 撤退成本被刻意压低：ACP 同时是内部 schema。若适配器生态死亡，替换面只有
  「引擎桥」一层（自写 stream-json→ACP 映射器），前端与 Rust client 不动。

## 3. 架构

```
Chat UI (React) ←acp-chat-event← AcpChatService (src-tauri, ndjson JSON-RPC)
                                     │ spawn（Job Object 防孤儿）
                                     ▼
                     适配器进程（claude-agent-acp 等）→ CLI 运行时
```

- **app 进程内、非 PTY、不进 daemon**：不触碰 boundary_events 契约面。app
  重启即断进程，续接走 `session/load`（见 §5）。web 模式（cc-panes-web）
  不支持，桌面 only。
- 事件信封 `{chatId, kind, payload}`，kind ∈ state / update /
  permission_request / turn_ended / history_replay / notification / protocol_noise。
  `session/update` 的 params **原样透传**，未知变体前端降级可见（notice
  去重提示）——这是 v1→v2 过渡期的协议漂移探针，不许静默丢弃。
- token 流防渲染风暴：`agent_message_chunk` 在监听层 16ms 合批再进
  Zustand（`useAgentChatStore` 的 chunkBuffers），非 chunk 事件先排空缓冲
  保序。xterm 输出洪水的同族问题，同族治法。
- 关键 id 语义：`chatId` = tab id（运行时身份）；`acpSessionId` = 对话的
  稳定身份（历史 meta 按它落盘）。**不要混用**——docs/69 的 launch id 教训
  在这里的对应物。

## 4. 引擎注册表与自定义

内置 11 家（`acp_chat_commands.rs::ACP_ENGINES`）：claude/codex/pi 走 npx
桥接包（**版本 pin**，防远端发布改协议），grok/gemini/qwen/opencode/
copilot/cursor-agent/kimi/openclaw 走各自原生 ACP 出口。列表按已安装优先
排序。

自定义逃生阀：`<data>/agent-chats/engines.json` 放数组
`[{id,label,executable,args,requirement?}]`，与内置合并（同 id 内置优先，
坏文件忽略并落日志）。ACP 注册表 40+ 家全部可由此接入，硬编码大表是
Orca 架构的必要之恶，不是我们的（docs/55 H6 数量竞赛不追的延续）。

## 5. 会话生命周期

- 握手：initialize（记录协商 `protocolVersion` 进快照，v2 分叉依据）→
  有 resume id 且 agent 广告 `loadSession` 时走 `session/load`（agent 全量
  回放历史成 update 流），否则 `session/new`。**load 失败降级新会话必须可
  见**（notice），resume 链路静默降级的老教训。
- 恢复回放使用 `history_replay` 的 begin/commit/abort 边界：历史更新先进入临时缓冲，
  成功后替换当前会话正文；拒绝、超时或取消会丢弃临时回放，保留原画面和其他项目的历史前缀。
- 审批按 requestKey 排队；成功回复后才出队，发送失败保留原审批供重试。
- 启动阶段等待已选模式、模型及配置项应用完成，再开放手动输入和发送首条任务。
  缓存模式已不可用时明确报错；配置失败且进程仍可用时可改选本次广告的配置，再明确重启。
- 历史：每个对话按 acpSessionId 落一个 meta JSON（engine/cwd/title/时间），
  引擎选择页列出可筛选、可续接。loadSession 引擎的正文回放靠协议；非 loadSession
  引擎的兜底见下条「本地转写」。标题三来源
  （meta 的 `titleSource`）：`auto` = 首条 prompt 截 60 字；`agent` = 引擎经
  `session_info_update` 给的（claude/codex/copilot/cursor 实测首轮后发一次，
  覆盖 auto）；`user` = 手改，agent 不得覆盖，清空即放弃手改。前端收到
  `session_info_update` 时派发 `ccpanes:agent-chat-history-changed` 让侧栏即时重拉。
- 本地转写（消息正文兜底）：前端在回合结束 / 会话退出 / 关标签时，把当前会话正文段
  （`transcriptStart` 之后的渲染条目，去掉附件原文与 `promptBlocks`，>48K 字符的内嵌图片
  降级为占位）经 `save_acp_chat_transcript` 交后端，按 acpSessionId 整段替换写到
  `<data>/agent-chats/transcripts/<id>.json`（临时文件 + rename；只给有 meta 的会话写）。
  续接时若引擎不广告 loadSession 或 `session/load` 被拒，后端在 `session/new` 成功后、
  emit ready 之前推 `transcript_restore {fromAcpSessionId, acpSessionId, items, truncated}`
  （`emit_live`，不进运行日志），前端把旧转写夹在「之前的对话记录（只读）」与「以下为恢复
  后的新会话」两条分隔线之间放进只读前缀；同一标签原地重启（旧正文仍在画面上）不重复插入。
  旧转写同时写成新会话文件的 `inherited` 段，前端之后只替换 `items` 段，所以链式降级
  （S1→S2→S3）不丢更早记录。**loadSession 成功不推送**——协议回放是真相，不重复。
  只读前缀内的 plan / tool_call 不会被新会话的更新就地改写（查找下界是 `transcriptStart`）。
  有界：单会话 ≤2000 条、≤2MB（先淘汰 inherited 再淘汰最旧正文，`truncated` 让分隔线
  注明「较早部分已截断」）、单字符串 ≤64KB；目录内转写文件 ≤200 个（按修改时间淘汰最旧，
  不动 meta）；历史删除时 meta 与转写一起删。选文件而非 SQLite：meta 本就是同目录的
  JSON 文件，单会话整段读写、无需查询，且不占 core DB 的 migration 版本号。
  Codex 原生 App Server 会话走同一前端保存路径（有 meta 即落盘），恢复注入只在 ACP 降级路径实现。
- 分叉：更多菜单 → 创建聊天分叉，选择同目录或独立 Git 工作树。仅向明确
  广告 `agentCapabilities.sessionCapabilities.fork` 的引擎调用 `session/fork`，
  校验返回的新会话 ID 与父会话不同。失败时不会退回加载父会话或新建空会话。
  Codex ACP 固定为 `2.2.2`，Claude ACP 保持 `0.70.0`，两者均支持原生分叉。
  前端复制可见转写，不复制父会话的待审批请求、运行中工具终端或用量状态。
  独立工作树从当前提交出发，复制已跟踪文件的未提交修改和未忽略的新普通文件；
  未跟踪符号链接/嵌套仓库会明确报错并清理本次创建的工作树。创建成功但引擎
  启动失败时保留工作树，错误信息显示其路径，原会话仍可用。
- 停止：adapter 与客户端工具终端统一管理进程组/Job Object，取消不会被等待退出的任务吞掉。
  文件写入保留既有权限和软链接，重试消息保留原始文本、图片与资源引用块。
- 回收：关标签走 `TAB_LIFECYCLE["agent-chat"].onClosed`（组件未挂载路径可
  达），generating 中关闭有 closeGuard 确认。

## 5.0 排队与插话

生成中按 Enter 排队（下一轮发），`⌘↵` / `Ctrl+Enter` 插话；`Alt+↑` 改最后一条排队消息。

- 数据在 `useChatQueueStore`（只存内存），发送时机在 `chatQueue.ts` 的模块级订阅里，标签卸载后照常推进。
- 插话走 `steer_acp_chat` → `AcpChatService::steer`，返回 `SteerOutcome`：
  - `accepted`：当前回合已收下，不开新回合。原生 Codex 走 `turn/steer`；在 initialize 里声明
    `_meta.steering.supported` 的 ACP agent（claude-agent-acp）走扩展请求 `_session/steering`。
    2026-12-30 实测 claude-agent-acp 0.70.0：正在执行的命令会被中断，模型带着新消息在同一回合重来；
  - `deferred`：这一轮收不了（回合刚结束、agent 明确拒绝、斜杠命令；Codex 还包括含 `$技能` 的消息，它只在 `turn/start` 加载技能），留到下一轮；
  - `unsupported`：agent 没声明插话能力（ACP v1 本身没有这个方法），或旧 daemon 不认识该动作，界面改为取消当前回合，结束后马上发。
  - 超时、断线等说不准是否送达的情况报错，消息放回队列并暂停，**不自动重发**。
- 用户停止、回合非 `end_turn` 结束、会话退出或发送失败都会暂停队列；为插话而打断的那条（`next`）不受影响。

### 5.0.1 从这里编辑（退回）

`chatRewind.ts` → `rewind_acp_chat` → `AcpChatService::rewind`，返回 `ready` / `rewound` / `unsupported`。

- 原生 Codex 用 `thread/revert`：线程 id 不变，可以退到第一轮之前。界面消息不带原生回合 id，所以从末尾往前逐条比对内容，有一条对不上（插话、`/goal` 开的回合、旧存储格式的线程）就返回 `unsupported`。
- `unsupported`（含所有 ACP 引擎，claude-agent-acp 0.70.0 没有对应方法）改走重开会话：同引擎、同设置，附上之前对话的摘录。失败时续接原会话。
- 顺序是先确认退得回去，再恢复文件，最后退回对话。文件按「这一轮到最新一轮」整段恢复（`turn_checkpoint_service/range.rs`），两轮之间被别处改过的文件会让恢复被拒绝。
- 目标激活时算忙，不能退回。

### 5.0.2 `/goal`

- 原生 Codex：`thread/goal/*`。目标激活时 Codex 约 30ms 后自己开下一轮，`native/goal.rs` 在 `turn/started` 接管成正式回合（检查点、运行记录、审批、停止照常）。用户停止先暂停目标再打断；续接和分叉时先暂停，不自动开工。
- claude-agent-acp：initialize 声明 `_meta.goal` 才支持，设定就是一轮普通回合，回合中清除走 `_session/goal`，没有暂停。
- 其他引擎返回 `unsupported`，内容不会当普通消息发出去；引擎自己广告了 `/goal` 命令的除外，照普通命令发。

### 5.0.3 用量上限与自动继续

`turn_ended.usageLimit = {"resetsAt": 毫秒 | null}` 由 `usage_limit.rs` 识别，只认等到重置就能继续的订阅额度；瞬时 429、过载、余额和消费上限都不算。
用户点了「重置后继续」才会到点发送，每次开启最多自动发 3 条，只存内存。目标因额度停下时恢复目标，而不是发一条普通消息。

### 5.0.4 侧边对话

`/side`、`/btw` 或选中文字打开。能原生分叉就分叉；生成途中分叉只对实测过的 `claude`、`codex`、`codex-app-server` 开放（`fork_gate.rs`），其他引擎等回合结束。不能分叉的引擎和 SSH 会话另开新会话并附摘录。与主对话的关联只存内存。

### 5.0.5 内嵌预览

`visual/` 渲染 `html-preview`、`svg-preview` 和 Mermaid。HTML / SVG 放在没有 same-origin 的沙箱 iframe 里，CSP 禁网、只放行我们自己那段脚本的 hash（`tauri.conf.json` 里同一个 hash，改脚本要一起改）。

## 5.1 输入框里的 `@Bot` / `@引擎`（委托给联系人）

- `@` 补全先列 Bot 联系人（头像 + 名字 + 引擎），再列可用引擎（「默认 Bot」），最后列文件。
  选中时插入无空格 token（`Code Reviewer` → `@Code_Reviewer`），同时在 `useBotAskStore.mentions`
  记一条结构化提及——**发送按记录路由，不从文本反推名字**；记录丢失时只兜底识别以手建 Bot token
  开头的草稿。命中 Bot 的 `@token` 不进 `buildPromptBlocks` 的 resource_link。
- 草稿含提及 → 不发给当前会话，走 `ask_bot(askId, botId, text, fromChatId)`：`BotService::ask`
  复用 IM 的 `submit_external` 通路（排队 ≤30min、单轮 ≤60min），公告 origin = `chat` +
  `fromChatId`，`promptId` = askId（前端据此把卡片标成「已接下」）。取消 `cancel_bot_ask`：
  本条被接下前直接放弃，接下后才发 ACP cancel——**绝不在接下前 cancel**，否则会取消 Bot 正在跑的别人的回合。
- `@引擎` → `ensure_engine_bot(engineId, cwd)`：同引擎同 cwd 只建一个 `autoCreated` Bot
  （旧 bot.json 缺字段 = 手建；编辑器改不了这个标记），之后与 `@Bot` 同路。
- 委托卡片停靠在输入框上方（`BotAskCards`，状态在 `useBotAskStore`，内存态：切标签保持、刷新丢失）。
  Bot 回合里的审批只在 Bot 对话里处理，卡片只提示并跳转。桌面端独有（Web 壳下目录为空、不出现这两组）。

## 6. MCP 注入（差异项）

`session/new`/`load` 的 `mcpServers` 注入 ccpanes orchestrator MCP（http
形态，URL 从 orchestrator manifest 直读，按 agent 的 `mcpCapabilities`
过滤）。Chat 里的 agent 因此能派工/开终端/查会话。注意：当前 URL 不带
launchId，leader 语义类工具不可用；串台 gotcha（CLAUDE.md agent 实例身份
那条）对 chat 同样适用。

## 6.1 权限自动放行（按 ToolKind 多选）与引擎实测矩阵

用户在 composer 的「权限」下拉按类勾选（读取与搜索 / 编辑文件 / 执行命令 /
网络访问 / 其他工具 / 全部），展开成 ACP ToolKind 集合交后端；后端对每个
`session/request_permission` 做三级 kind 解析后匹配：**请求自带 `toolCall.kind`
→ 同 `toolCallId` 在 `tool_call` 流里报过的 kind（有界缓存）→ 标题前缀推断**
（`infer_tool_kind_from_title`，白名单外归 other）。选项挑选规则：按类放行只在
**恰好一个 `allow_once`** 时代答（Cursor AskQuestion / Codex 沙箱权限档是 N 个
allow_once 并列 = 提问，不能替用户乱选）；通配 `*`（Automations）保留「必推进」。
代答后 emit `ccpanes/auto-approved`（带 `resolvedKind`），前端进消息流留痕。

引擎实测（0.12.10，探针 `tmp/acp-perm-probe.cjs`：真机起会话跑读/搜/执行/写/改/联网，
记录权限请求原始 payload；跑不起来的按源码或本地 bundle 核对）：

| 引擎 | 权限请求带 kind | 备注 | usage_update |
|---|---|---|---|
| claude | 是（真机） | 实测 edit/fetch；`echo` 在 default 模式不弹。**本机若 `~/.claude/settings.json` 是 bypassPermissions + allow 全量，ACP set_mode 压不过它，永远不弹** | 是 |
| codex | 是（源码） | 命令联网归 **execute**（不是 fetch）；MCP 工具审批归 execute；沙箱权限档 kind=other 且多 allow_once → 不代答 | 是 |
| copilot | 是（真机） | execute/edit/fetch | 否 |
| opencode | 是（真机） | 默认配置不问权限，需 `permission: {edit/bash/webfetch: "ask"}`；`OPENCODE_CONFIG` 会整体替换配置（provider 丢失→挂死），项目级 `opencode.json` 才是合并 | 看 provider |
| grok | 从不弹权限（真机） | 6 类工具全自动执行；其 `x.ai/hooks` pre_tool_use 是另一套机制 | 否 |
| gemini / qwen | 是（源码） | `toAcpToolKind` 全映射 | 否 / 是 |
| cursor | 是（本地 bundle） | Write/Delete→edit, Shell→execute, MCP→other, AskQuestion→other（多选） | 否 |
| **kimi** | **否**（源码） | tool_call 与权限请求都无 kind，标题 `Shell: …`/`WriteFile: …`/`StrReplaceFile: …`，靠标题推断兜底 | 否 |
| openclaw | 是（源码） | 只转发命令审批，恒 execute（需本机 gateway） | 否 |
| pi | 是（源码） | 仅扩展 UI 提问走 request_permission，恒 other | 否 |

## 6.2 协议覆盖面（0.12.10 补齐批次）

| 面 | 状态 | 落点 |
|---|---|---|
| `configOptions` / `session/set_config_option` / `config_option_update` | ✅ | 快照 `configOptions` 整表透传（`session/new` 响应、set 响应、通知三处替换；mode/model 类别镜像进 legacy `modes`/`models`，反向亦然）。composer 经 `ConfigOptionSelectors` 渲染 select 类，legacy 选择器已占的类别去重；`thought_level` 显示为「思维深度」。偏好按 configId 记进 `enginePrefs.preferredConfigOptions`，启动后对仍广告的项自动应用。**注意** claude-agent-acp #714：set 成功后不发通知，所以以响应体为准。 |
| 客户端 `fs/read_text_file` / `fs/write_text_file` | ✅ | `acp_client_ops.rs`；绝对路径、`line`/`limit` 窗口、写入走临时文件 + rename。`clientCapabilities.fs` 两项已广告 true。 |
| 客户端 `terminal/create|output|wait_for_exit|kill|release` | ✅ | `acp_client_ops::AcpTerminalManager`：每 terminalId 一个子进程（Job/进程组守卫），stdout+stderr 合并进有界缓冲（`outputByteLimit`，上限 4MB，从前截断到 UTF-8 边界），退出码进 `exitStatus`；输出去抖 80ms 经 `terminal_output` 事件推前端，`ToolCallCard` 的 `{type:"terminal"}` 块按 terminalId 订阅实时渲染。会话结束 `release_all`。请求在读循环外 spawn 处理——`wait_for_exit` 会阻塞。 |
| `authenticate` | ✅ | `session/new` 回 `-32000 auth_required` 时按 `initialize.authMethods` 逐个 `authenticate` 再重试一次；都不成功则 `ACP_AUTH_REQUIRED` 带方法名列表报给用户（交互式登录仍需在终端完成）。 |
| `promptCapabilities.image` 门控 | ✅ | composer 只在 agent 广告 `image: true` 时内嵌图片；有路径的图片转 `resource_link`，粘贴/拖放的丢弃并 notice。 |
| `session/fork` | ✅ | 按引擎广告的分叉能力发送原生请求，校验父子会话 ID 独立；提供同目录与独立工作树两种模式。 |
| `session/list` / `session/resume` / `session/close` | ⏳ | v2 / unstable，等适配器跟进（§7 v2 适配时机）。 |

## 7. 排障判据

- **引擎绿点 ≠ 可用**：npx 型引擎的 available 只代表 npm 在；底层 CLI 未
  登录会在握手失败信息里带出 stderr 尾巴（`ACP_HANDSHAKE_FAILED`）。
- **gemini 报 unknown option**：老版本开关叫 `--experimental-acp`，升级
  gemini 或用 engines.json 覆写 args。
- **恢复出的会话是空的**：看是否出现「未能续接」notice——引擎不广告
  loadSession（或 load 被拒）时属预期降级，此时应紧跟本地转写的只读前缀；没有前缀
  说明旧会话从未成功落盘（升级前的会话、只有 notice 的会话、或 `transcripts/<id>.json`
  已被淘汰/随历史删除）。
- **审批卡不出现**：先看 composer 权限下拉是否勾了该类（会有「已自动放行」
  留痕）；claude 还要看 `~/.claude/settings.json`——`defaultMode:
  bypassPermissions` + allow 列表会让 ACP 的 set_mode 失效，永远不弹（§6.1）。
- **v2 适配时机**：等 claude-agent-acp 发布 v2 支持；改动面 =
  `session/load`→`session/resume`（replayFrom 游标）+ 历史列表换协议原生
  `session/list`。快照里的 `protocolVersion` 是分叉依据。

## 8. 已知未做

多题问答向导（ACP v1 无对应形状，等 v2；usage 已由 `usage_update` RFD 落地，
composer 右下用量环，仅 claude/codex/qwen/opencode 上报）；N10 跨 CLI 会话索引与
N3b 额度展示是独立战场（docs/83）。恢复出的只读前缀没有客户端终端输出快照
（`terminals` 不落盘），工具卡里的 terminal 块只剩标题。

> 0.12.23 划掉：消息本地落盘兜底已落地（§5「本地转写」）——非 loadSession 引擎恢复后
> 不再是空画面。

> 2026-09 核对已划掉两条：语音输入已由 `ChatVoiceButton` 落地（与终端麦克风共用
> `lib/voiceAudio`，经 `useVoiceInputStore` 互斥）；`@` 引用已有文件 picker
> （`ChatComposer` 接 `openFileDialog`，图片/文件附件 + `resource_link` 组装）。
