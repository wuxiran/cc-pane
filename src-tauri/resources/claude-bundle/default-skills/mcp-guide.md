---
name: ccpanes-mcp-guide
description: How to use the {{app_name}} core MCP tools: dispatch, session I/O, wait, notify, memory, todo, AI panel. 触发词：怎么派任务、怎么等会话、怎么发控制键、通知卡片、记忆写哪个 scope。编排其他会话之前、或某个 ccpanes 工具调用不对劲时先读这里。
---

# {{app_name}} core MCP 使用指南

会话里挂的 `{{mcp_server_name}}` 是 **core 面**：会话、派发、编排、plan、memory、通知、AI 面板，
外加几个只读查询。工具描述故意写得很短，细节都在这里。管理台操作（工作空间、启动档、
共享 MCP、runner、media、browser、文件）不在会话 MCP 里，见 `ccpanes-admin` skill。

## 派发与跟踪

```
dispatch_task(projectPath, prompt | resumeId | forkSessionId, cliTool?, parentBindingId?, parentSessionId?, …)
  → { taskId, bindingId, sessionId, status, cliTool, mcp, notice }
get_task_status(bindingId)   → TaskBinding + 派发信封（父子关系、目标 CLI、mcp 能力）
get_task_status(taskId)      → 只查启动事件，不代表任务进度
wait_for_session / get_session_output → 真正的进度
```

- `prompt` 与 `resumeId` 互斥。恢复会话时不注入 prompt。
- `forkSessionId` 分叉一个已有会话：新会话继承它的完整历史、拿到自己的会话 ID，原会话不受影响。可同时传 `prompt` 作为分支的第一条消息；与 `resumeId` 互斥。只支持 claude / codex，不支持 ssh。
- 自己是 leader 时一定传 `parentBindingId`（没有 binding 就传 `parentSessionId`），worker 才能 `report_to_leader`。
- **派完就结束本轮，别轮询。** 挂了 parent 的 worker 完成/失败会推 `[worker-report]`；思考 10 分钟或工具 15 分钟没动静会推一次 `[worker-alert]`；没上报就退出也会推 `status=failed` 的 `[worker-report]`，summary 里写着第几次尝试和下一步。
- 你是被派出的 worker：要人拍板的问题用 `ask_leader(question, options?, recommended?)`，然后结束本轮等 `[leader-directive]` 回复；不要用 AskUserQuestion。
- 你是 leader：收到 `[worker-question]` 能从任务推出答案就 `send_to_worker` 直接答，推不出或涉及不可逆操作再问用户；收到 `[worker-permission]` 用 `answer_worker_permission(requestId, allow|deny, reason)`，拿不准就别回（2 分钟后转给用户）。
- `retry_task(bindingId)`：原样重派失败的 dispatch_task 任务（新会话、仍挂在你下面）。同一任务失败满 3 次熔断、拒绝重派——那时把情况交给用户决定。
- 目标 CLI 不支持 MCP（返回值 `mcp.canControlOrchestration=false`）时，它收得到首条 prompt，但不会主动回报；用 `wait_for_session` + `get_session_output` 兜底。
- `placement`：`beside` 在调用者旁边分屏并聚焦（默认，用户立刻能看到）；`tab` 作为标签加入调用者所在窗格，只在用户明确要求"后台 / 同一窗格"时用；`silent` 不切布局、不切视图、不弹提示。指定了 `paneId` 就按 `paneId` 落位，`placement` 忽略。默认前端**不会**为 agent 启动跳布局，只弹一条可跳转提示。
- `layoutName` 不存在时前端自动建布局；`list_panes` 查现有 `layoutId` / `paneId`。
- `profileId` 显式指定启动配置并覆盖工作空间绑定；YOLO 配置受设置里 `orchestrator.allowMcpYoloProfiles` 门控。
- `runtimeKind`（local / wsl / ssh）高于工作空间默认环境。

恢复会话：`list_launch_history(projectPath)` 或 `list_resume_sessions(cliTool, projectPath)` 拿 `resumeSessionId` / `sessionId`，
再 `dispatch_task(resumeId=…, cliTool=…, runtimeKind=…)`。分叉同理，把 ID 传给 `forkSessionId`；
要分叉自己这个会话时，取 `list_launch_history` 里 `projectId` 等于环境变量 `CC_PANES_LAUNCH_ID` 的那条。

## 等待与读输出

`wait_for_session(sessionId | launchId, waitFor: [...], timeoutMs?)`

- 合法状态（小写驼峰）：`initializing` `idle` `thinking` `toolRunning` `compacting` `waitingInput` `error` `exited`。
- 事件驱动、无忙轮询；`waitingInput` / `error` 会立刻带 `blockedReason` 返回。
- `timeoutMs` 默认 180000，范围 1000..570000；超时后再调一次即可续等。

`get_session_output(sessionId, lines?)`

- **默认只返回尾部 50 行**（纯文本，ANSI 已剥）。要更多传 `lines`（100–500 常见），`lines: 0` 才是全部缓冲——别在循环里传 0。
- 已退出会话能否读取取决于后端保留输出；若无可读归档，工具会返回无可读取的保留输出。
- 判断任务是否完成看输出和 `get_session_status`，不要只看 `get_task_status(taskId)`。
- worker 卡在审批框（如 Codex `Allow the ccpanes MCP server to run tool …?`）时，`get_session_status` / `list_sessions` 报 `waitingInput` 并带 `pendingApproval`（框里的问题原文），`currentToolName` 为待批工具。
- `query_task_bindings` 返回体大时传 `fields: ["title","status","cliTool","updatedAt"]` 投影（`id` 恒保留），或 `compact: true` 截断 prompt。

## 打开普通终端标签

需要一个**用户看得见**的普通 shell（不是 AI CLI）时用 `open_terminal_tab`，例如在标签里 `ssh heze`、跑 dev server、看日志：

```
open_terminal_tab(cwd?, command?, title?, runtimeKind?, projectPath?, machineId?, paneId?, layoutId?, layoutName?, placement?)
  → { success, sessionId, taskId, tabId, terminalPaneId, paneId, cwd, runtimeKind, commandSent, commandError? }
```

- 默认作为新标签落在**调用者所在窗格**（`placement=tab`）；`beside` 改为在旁边分屏。`paneId` / `layoutId` / `layoutName` 同 dispatch_task。
- `cwd` 省略时用调用者自己的工作目录，否则项目根；本地 `cwd` 必须是已存在的绝对目录。项目按 `projectPath` → 包含 `cwd` 的已注册项目 → 调用者所在项目推断，都推不出时报错。
- `runtimeKind` 默认 `local`（不继承工作空间默认环境）；`ssh` / `wsl` 按项目所在工作空间的运行环境配置连接。
- `command` 是**单行**命令，shell 出现提示符后才发送（和 `submit_to_session` 同一机制）。`commandSent=false` 时看 `commandError`：提示符超时、shell 已退出，或者 shell 正停在密码 / 确认提示——这些情况都**不会**发送，等用户处理完再 `submit_to_session`。
- 之后用 `submit_to_session` / `get_session_output` / `wait_for_session` / `kill_session` 操作这个 `sessionId`。普通 shell 没有 AI CLI 的 hook 状态上报，判断命令是否跑完以 `get_session_output` 为准。
- 只想后台跑命令、不需要用户看见：用 `start_runner`（管理台）。

### 在「设备」里保存的 SSH 机器上开终端

- `list_ssh_machines()` → `{ machines: [{ id, name, host, port, user, tags, description, defaultPath, routed }] }`（不含凭据）。
- `check_ssh_machine(machineId)` → `{ reachable, message, latencyMs, os, ccPanes, canDeploy }`：`os` 为 `linux` / `macos` / `windows`；`ccPanes` 非空表示对方已在跑 CC-Panes（`baseUrl`、`pairingSupported`）。
- `open_terminal_tab(machineId, cwd?, command?)`：直接在这台机器上开 shell，不需要已注册项目；`cwd` 是远端目录（`/…` 或 `~…`），省略用机器默认目录或 `~`。Windows 主机的远端 shell 可能是 cmd 或 PowerShell，`command` 按对方 shell 写。
- 机器的增删改只在 UI 里做。命令行同样可用：`cc-panes-ctl machines list|check <id或名称>|open <id或名称>`。

## 往会话里写东西

| 想做什么 | 用哪个 |
|---|---|
| 发 prompt、slash 命令、多行文本 | `submit_to_session(sessionId, text)`：bracketed-paste 整体写入，等 TUI 就绪后单独补一个回车 |
| 发控制键、不要自动回车 | `write_to_session(sessionId, text)` |

控制键必须用 JSON `\u` 转义（`\x` 不是合法 JSON，写 `"\\x03"` 只会送出 4 个字面字符）：
Esc `"\u001b"`，Shift+Tab `"\u001b[Z"`，Ctrl+C `"\u0003"`，Ctrl+D `"\u0004"`，回车 `"\r"`（CR 不是 LF）。
控制键只能走 `write_to_session`——`submit_to_session` 总会追加回车，Esc 会变成 Esc+Enter。字面反斜杠写 `\\`。

Codex worker 偶尔"活着但一动不动"（prompt 到了 TUI 却没提交）：`write_to_session(sessionId, "\r")` 发一个裸回车，不要 kill 重发。

## 给其他面板发消息（按 tabId）

协调同一布局里的其他 agent 面板（不是自己派出的 worker）时用 `message_tab`，**不要**记 sessionId 或 CLI 自己的对端名——
那两个在进程重启、标签恢复后都会变；`tabId` 不变。
用户可按 F1 复制当前标签的 CCP ID（就是裸 `tabId`，键位可在 设置 → 快捷键 改），用户贴给你的 CCP ID 可直接当 `message_tab` 的 `tabId` 用。

```
list_panes()  → layouts[].panes[].tabs[]: { id, title, contentType, cliTool, sessionId, savedSessionId, sessionState, terminalSessionIds, terminalLeaves }
message_tab(tabId, message, submit?)
  → { success, tabId, sessionId, directiveId, delivery: "delivered" | "queued", resolvedVia: "layout" | "provenance", note?, tabTitle?, layoutName? }
```

- 每次调用都现场把 `tabId` 解析成当前会话，标签恢复后自动跟到新会话。
- 消息前自动加 `[来自 <标题> · tabId=<你的 tabId>] `，收方可以直接 `message_tab` 回信。
- 目标忙（thinking / 工具运行中 / 审批框）时 `delivery="queued"`，回到 idle 后按顺序补投；空闲会话立即提交（空闲会话不会自己读消息，提交就是唤醒）。
- **queued 不保证送达**：排队期间目标会话终止，会按 tabId 转投该标签的新会话；仍投不了（或排队超时）会给你的标签回投一条 `[CC-Panes 通知] … 未送达（directiveId=…）`。
- 分屏标签只投给 agent leaf；全是纯 shell 时拒绝，多个 agent leaf 时报歧义（列出 terminalSessionIds，可改用 `submit_to_session`）。
- 正文里的控制字符会被剔除，行首的 `[来自 ` / `[leader-directive]` 会被加 `\` 转义——来源头只能由 CC-Panes 生成。
- tab 不存在、不是终端、没有活会话时返回 `错误: …`。`sessionState` 含义：`running` 已挂载；`detached` 会话在后台活着但所在布局未挂载（照样可投）；`restoring` / `idle` 且 `sessionId=null` 是真没恢复，先让用户切过去。
- `list_sessions` 每条会话也带 `tabId` / `tabTitle` / `layoutName` / `paneId` / `projectPath` / `cliTool`（拿不到就省略；标签已关只给 `originTabId`）。

## Bot 通讯录

- `list_contacts(refresh?)`：本机 Bot + 已配对电脑上共享的 Bot，按电脑分组；`message_contact(bot, text, device?, waitReply?, timeoutSecs?)` 给其中一个发消息（默认等回复）。
- 新建 / 修改 Bot 不在 core：`"$CC_PANES_CTL" --json call create_bot --arg name=… --arg engineId=claude`（`update_bot` / `get_bot` 同理，见 `ccpanes-admin`）。新建的 Bot 不共享、不自动放行，远程权限只能在桌面 UI 改；没有删除工具。

## leader / worker

- `register_plan_leader(planPath, projectPath, sessionId, …)`：`sessionId` 是 leader 自己的 PTY 会话 ID（环境变量 `CC_PANES_PTY_SESSION_ID`）。从 dsh 网页会话调用时传 `leaderKind="dsh"`，`sessionId` 可空串，worker 回执会以聊天消息送回。
- `register_plan_worker(...)`：只在复用旧会话时手动登记；新派的 worker 用 `dispatch_task(parentBindingId)` 自动登记。`workerKind="reviewer"` 表示评审员。
- `send_to_worker(workerSessionId | planId, message, submit?)`：给一个或该 plan 全部 worker 下发；worker 忙时排队，回到 idle / waitingInput 再投。`submit=false` 只放进输入框不回车。
- `report_to_leader(workerId, status?, summary?)`：只在确认自动投递失败或 leader 明确要求时补投；同一结果版本会去重，queued:true 不需重试。
- `get_plan_collaboration` / `reconcile_plan_collaboration`：默认 compact，`verbose=true` 才带 prompt / metadata / completionSummary。

## 通知与面板

`trigger_notification(kind, title, body?, sessionId?, requiresInput?, inputPlaceholder?, …)`

- `requiresInput=true` 时卡片带输入框，用户输入会以提交形式写回 `sessionId` 指定的会话——此时 `sessionId` 必填，自己的从 `CC_PANES_PTY_SESSION_ID` 取。
- 只在长任务完成、需要用户决策、出错需人介入时发；琐碎问答不要发。

`send_to_phone(path, note?, deviceId?)`：把电脑上的文件发到用户已配对的手机（CC-Panes App 收到推送后自动下载，存进「文件」App）。

- 用户说「发到我手机」「传给我」，或你生成了报告 / 截图 / 安装包这类要用户在手机上看的产物时用；`path` 用绝对路径（相对路径按当前项目目录解析）。
- 返回 `pairedDevices: 0` 时说明还没配对手机，照 `hint` 告诉用户去哪配对，不要说「已发到手机」。

Agent Chat 对话标签（不是终端）的回复里可以直接放图，不用调工具：

- ` ```html-preview ` 围栏放一段静态 HTML 或内联 `<svg>`（图表、示意图、对比表、界面样稿），写完即内嵌显示；流程图、时序图用 ` ```mermaid `。
- 不运行脚本，也不加载网络图片 / 字体 / CDN；样式写在 `<style>` 或 `style=` 里，图片用 `data:`。单块不超过 256 KB。
- 颜色用 `var(--app-text-primary)`、`var(--app-text-secondary)`、`var(--app-border)`、`var(--app-panel-bg)`、`var(--app-accent)`、`var(--app-status-success|warning|danger)`，深浅主题都看得清。
- 给用户看源码时仍用普通 ` ```html ` / ` ```svg `，它默认是代码，旁边有「预览」按钮。需要按钮回传时才用 AI 面板。

AI 面板（`open_ai_panel` / `update_ai_panel` / `close_ai_panel` / `claim_ai_panel` / `get_ai_panel_events` / `list_ai_panel_history`）

- `display`：`auto`（默认，听用户偏好）/ `dialog`（请求弹框）/ `dock`（请求右侧 Dock）/ `silent`（只标未读）。`dialog` / `dock` 可盖过用户的自动打开偏好，但受「允许 AI 请求弹出面板」总闸约束。
- **返回值 `delivery`（dialog / dock / unread / disabled / unknown）才是真实投递结果**。调用成功不等于用户看见了，先读 `delivery` 和 `hint` 再向用户描述，不要一看到 panelId 就说"已弹出"。
- `close_ai_panel` 只是离开活跃集并释放持有者，内容仍在历史里；`claim_ai_panel` 认领无人持有的历史面板，事件序号从 1 重来，仍被活会话持有会被拒绝。

## 工作台画布

画布（画布标签、卡片位置、区域框、绑定、自动整理开关）只在桌面前端，两个工具经前端执行；桌面没开时报错。卡片之间的连线存在后端，`link` / `unlink` 桌面没开也能改。

- `canvas_get(sheetId?)`：画布标签列表 + 当前（或指定）画布的卡片 `{taskId,title,state,workspace,project,x,y,zoneId}`、区域框 `{id,name,x,y,width,height,taskIds}`、`autoTidy`，以及连线 `links`（至少一端在这张画布上）：`{id, from:{id,title}, to:{id,title}, kind, createdBy}`。改之前先读它拿 id。
  - `kind`：`flow` 流程（from 完成后做 to，有向）｜`parent` 父子（from 是 to 的父任务）｜`related` 关联（无向）｜`follows` 接续（to 是从 from 拆出来的，只读）
  - `createdBy`：`user` / `mcp`；父子、接续由任务关系推导，为 `system`（id 形如 `parent:<子任务>` / `follows:<后一个任务>`）
  - 连线只是标注，不会自动启动任何任务。要按流程推进，自己读 `links` 再决定派发。
- `canvas_edit(op, …)`，返回执行后的摘要（同 `canvas_get`），失败回 `{ok:false,error}`：
  - `switch_sheet(sheetId)` / `create_sheet(name, taskIds?)`（新画布成为当前画布）
  - `add_tasks` / `remove_tasks(taskIds, sheetId?)`：「全部任务」画布（id `all`）不能增删
  - `move_cards(moves=[{taskId,x,y}])`：同手动拖卡，会关掉自动整理
  - `tidy`、`set_auto_tidy(value)`（打开时立即整理一次）
  - `create_zone(name, taskIds)`：建刚好包住这些卡的区域框并绑定；`bind(zoneId, taskIds)` / `unbind(taskIds)`
  - `focus(taskId)`：打开工作台，居中闪一下并打开详情面板
  - `link(from, to, kind?)`：连线，`kind` 缺省 `flow`；`parent` 走父子规则（最多两层），流程线不能成环，同种重复会被拒；`follows` 不能手动连
  - `unlink(linkId)` 或 `unlink(from, to, kind)`：删线；删 `parent` 线 = 清掉子任务的父任务；`follows` 只读
- 除 `create_sheet` / `add_tasks` / `remove_tasks` 外都作用于当前画布；任务 id 用 `canvas_get` 或 `workbench_list_tasks` 查。
- `workbench_get_task` 的 `relations.links` 列出这张卡进出的流程 / 关联线；父子、接续看 `relations.parent/children/follows/followedBy`。

## 工作台定时

卡片可以挂定时：到点把 prompt 发进卡上空闲的会话；没有活会话就在卡的工作空间用卡的 CLI 开新会话（需要桌面开着）。

- 读：`workbench_get_task` / `workbench_list_tasks`（brief 也带）/ `canvas_get` 的卡片都有 `schedules`（`summary`、`rule`、`enabled`、`nextRunAt`、最近运行）。
- 写：`workbench_set_schedule(taskId?, action, scheduleId?, rule?, options?, prompt?, enabled?)`，`action` = `set`（默认；不给 `scheduleId` 就新建）/ `pause` / `resume` / `delete` / `clear`；不传 `taskId` = 你自己那张卡。
  - `rule`：`{kind:"interval",every:30,unit:"minutes",days:[1,2,3,4,5]}` / `{kind:"daily",times:["09:00"]}` / `{kind:"weekly",days:[1,3],times:["10:00"]}` / `{kind:"monthly",day:1,times:["09:00"]}` / `{kind:"once",at:"2026-12-20T10:30"}` / `{kind:"cron",expr:"*/15 9-18 * * 1-5"}`（星期 0 = 周日，本地时区）。
  - `options`：`window{start,end}`、`startDate` / `endDate`、`maxRuns`、`missed`（`catch_up` / `skip`）、`overlap`（`skip` / `queue` / `new_session`）。
  - 规则不会再触发（一次性时间已过等）会报错，不会悄悄存下。

## 标签定时

`tab_schedule(action?, tabId?, scheduleId?, prompt?, name?, rule?, options?, enabled?)`：到点把 `prompt` 发进某个终端标签或 Agent 对话标签（需要桌面开着）。用户说「每隔 / 每天 / 几点提醒你做 X」时用它，别自己 sleep 或轮询。

- `action`：`set`（默认；不给 `scheduleId` 就新建）/ `list` / `pause` / `resume` / `delete` / `run`（马上跑一次）。
- 不给 `tabId` = 你自己的标签；别的标签用 `list_panes` 的 `tabs[].id`。纯 shell 标签里 `prompt` 会当命令执行。
- `rule` / `options` 与上面的工作台定时相同，`overlap` 只有 `skip`（默认）/ `queue`。
- 用户关掉标签时定时会停下，重新打开后恢复。

## 记忆与待办

`memory_add(title, content, scope?, category?, importance?, workspaceName?, projectPath?, sessionId?, tags?)`

- `scope`：`global` / `workspace` / `project`（默认）/ `session`；`project` 必填 `projectPath`，`session` 必填 `sessionId`，`workspace` / `project` 建议填 `workspaceName`。
- `category`：decision / lesson / preference / pattern / fact（默认）/ plan，或自定义。
- `importance` 1–5；**≥ 4 才会在会话启动时被召回**（项目 → 工作空间 → 全局，最多 5 条）。
- `memory_search(query, scope?, category?, minImportance?, sortBy?, limit?, offset?)`：`sortBy` 可选 relevance / created_at / updated_at / importance。
- 环境变量 `CC_PANES_*` 全缺失说明 CLI 不在 {{app_name}} 管控下，不要写共享池。

待办：`create_todo` / `update_todo` / `query_todos`。AI 代替用户创建的派工项必须 `todoType="ai-work-item"`；`query_todos(excludeTodoType="ai-work-item")` 只看用户自己的任务；`scope` + `scopeRef`（工作空间名或项目路径）限定范围。

## plan 召回

- `search_plans(projectPath, keyword, sessionId, workspaceName?, limit?)`：关键词匹配 intent / followups / tags，命中会计热度（同 plan + 同 session 去重）。用于"上次 / 之前 / 我们做过"。
- `list_recent_plans(projectPath, workspaceName?, limit?)`：按时间看最近的，不计热度。
- `set_plan_archived(id, archived)`：归档后不再召回，可恢复。
