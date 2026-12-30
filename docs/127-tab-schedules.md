# 127 · 标签定时任务

给某一个终端标签或 Agent 对话标签挂定时：到点把一句话（或一条命令）发进这个标签。
规则引擎与工作台卡片定时（docs/118 §7.6）共用；不同的是目标固定为一个标签，不开新会话。

## 1. 行为

- 一个标签最多 20 条。终端标签发给 agent CLI 或普通 shell（shell 里就是执行这条命令）；对话标签发成一条用户消息。
- 标签在忙：`skip`（默认，记 `skipped_busy`）或 `queue`（闲下来就发，只排一次）。没有 `new_session`。
- 应用没开 / 电脑睡着时错过：`catch_up`（默认，补一次）或 `skip`。
- 到点执行由桌面应用负责（10 秒一跳）。daemon（MCP）和 cc-panes-web（手机）只改库；「立即运行」也只是登记，下一跳执行。
- **关标签**：只要标签上有还会触发的定时，就弹确认框并逐条列出。确认后定时停下、标成「标签已关闭」，不删除；
  重新打开这个标签（撤销关闭，或从历史打开同一个对话）时自动恢复。关闭满 30 天清掉。
- 自动化路径关标签（MCP `close_tab`、后端杀会话）不弹框，但同样标成已关闭，`close_tab` 的回包列出被停下的定时。
- **删除**是软删除，30 天后清掉。
- `nextRunAt` 等时间戳是 UTC，规则里的时间按电脑本地时区解释。手机与电脑时区不同时，手机显示的是手机时区的时刻。
- 从手机开的对话在桌面可能没有标签：桌面找不到标签时，只要这个对话还活着就直接发给它。
- 从手机结束一个对话，等同于关掉它的标签：定时停下，在电脑上重新启动这个对话时恢复。
- 分屏标签：关掉其中一格不影响定时，整个标签关掉才停。指定了 `paneId` 的那一格没了，到点记 `failed`。
- 「仅一次」和「立即运行」遇到标签在忙一律排队，不会因为 `skip` 而丢掉。

## 2. 数据形态 `TabSchedule`（camelCase JSON，三端一致）

```jsonc
{
  "id": "ts-…",
  "tabId": "…",                 // 稳定标签 id；对话标签 = chat id
  "tabTitle": "修 bug",          // 最近一次知道的标题，可空
  "tabKind": "terminal",        // terminal | agentChat
  "paneId": null,               // 分屏标签里指定的那一格；空 = 标签的活动格
  "sessionId": "…",             // 最近一次知道的会话 id，可空
  "projectPath": "/x", "cliTool": "claude", // 可空
  "name": null,                 // 可选名字；空则显示 prompt
  "prompt": "继续检查 CI",       // 必填
  "rule": {"kind":"interval","every":30,"unit":"minutes","days":[]},
  "options": {"window":null /* 或 {"start":"09:00","end":"18:00"} */,"startDate":null,"endDate":null,"maxRuns":null,"missed":"catch_up","overlap":"skip"},
  "enabled": true,              // false = 已暂停
  "nextRunAt": "2026-12-30T10:00:00.000Z", // null = 不会再触发
  "queuedFor": null, "runRequestedAt": null, "lastRunAt": null, "runCount": 0,
  "closedAt": null,             // 非空 = 标签已关闭，定时停着
  "createdBy": "user",          // user | agent | phone
  "createdAt": "…", "updatedAt": "…",
  "active": true,               // enabled && !closedAt && (nextRunAt || queuedFor || runRequestedAt)
  "summary": "每 30 分钟",       // 中文摘要；界面请自己本地化
  "recentRuns": [ /* 最近 5 条 TabScheduleRun，新的在前 */ ]
}
```

`rule`（时间为电脑的本地时间，星期 0 = 周日 … 6 = 周六）：

| kind | 字段 |
|---|---|
| `interval` | `every`、`unit`: `minutes`/`hours`、`days`（空 = 每天） |
| `daily` | `times`: `["09:00"]` |
| `weekly` | `days`、`times` |
| `monthly` | `day` 1–31、`times` |
| `once` | `at`: `YYYY-MM-DDTHH:MM`（电脑本地时间）或 RFC 3339 |
| `cron` | `expr`：5 字段 |

`TabScheduleRun`：`{id, scheduleId, tabId, scheduledFor, firedAt, status, sessionId?, detail?, trigger}`，
`status` = `pending` / `sent` / `queued` / `skipped_busy` / `missed` / `failed`，`trigger` = `schedule` / `catch_up` / `manual`。

写请求 `SetTabScheduleRequest`：`{tabId?, sessionId?, tabTitle?, tabKind?, paneId?, projectPath?, cliTool?, name?, prompt, rule, options?, enabled?}`。
新建时 `tabId` / `sessionId` 至少给一个（有 `tabId` 就给 `tabId`；只有 `sessionId` 时后端按会话档案找标签）。
修改时整条替换 `name / prompt / rule / options`，不改目标标签；`enabled` 不给则保持原样。

## 3. REST（cc-panes-web，设备令牌；远程只读时写操作 403 `READ_ONLY`）

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/api/tab-schedules?tabId=&sessionId=` | 数组；参数都可省；含已关闭标签的，不含已删除的 |
| POST | `/api/tab-schedules` | 新建，返回 `TabSchedule` |
| PUT | `/api/tab-schedules/{id}` | 修改，返回 `TabSchedule` |
| POST | `/api/tab-schedules/{id}/enabled` | `{"enabled":bool}`，返回 `TabSchedule` |
| POST | `/api/tab-schedules/{id}/run` | 登记立即运行，返回 `TabSchedule`（`runRequestedAt` 非空） |
| GET | `/api/tab-schedules/{id}/runs` | `TabScheduleRun[]`，最多 50 条 |
| DELETE | `/api/tab-schedules/{id}` | 软删除，返回 `{"ok":true}` |
| POST | `/api/tab-schedules/preview` | `{rule, options?, count?}` → `{summary, next: [RFC3339]}` |

错误体 `{code, message}`：400 `TAB_SCHEDULE_INVALID` / `WORKBENCH_SCHEDULE_INVALID` / `TAB_SCHEDULE_NEVER_FIRES` / `TAB_SCHEDULE_LIMIT`，
404 `TAB_SCHEDULE_NOT_FOUND` / `TAB_NOT_FOUND`。旧版电脑端没有这些路由（404 且无上述 code）：手机端隐藏入口，不报错。

## 4. Tauri 命令（桌面）

`tab_schedule_list({tabId?})`、`tab_schedule_create({request})`、`tab_schedule_update({id, request})`、
`tab_schedule_set_enabled({id, enabled})`、`tab_schedule_run_now({id})`、`tab_schedule_delete({id})`、
`tab_schedule_runs({id})`、`tab_schedule_tabs_closed({tabIds})`、
`tab_schedule_tab_reopened({oldTabId, newTabId})`（两者可相同；恢复并改绑）、
`tab_schedule_report({runId, status, sessionId?, detail?})`。预览复用 `workbench_preview_schedule`。

事件：

- `tab-schedules-changed`（无负载）：任何来源的改动（含 MCP / 手机）后，前端重新拉列表。
- `tab-schedule-fire`：`{runId, scheduleId, tabId, paneId, tabKind, prompt}`。前端找到标签并投递，然后回报
  `sent`（已发出，带 sessionId）/ `busy`（在忙；后端按 overlap 决定跳过还是排队，排队的会用同一个 runId 再发事件）/
  `failed`（带 detail，如标签没打开、会话没在运行）。60 秒没回报记 `missed`。

## 5. MCP

一个工具 `tab_schedule`：`action` = `list` / `set`（默认）/ `pause` / `resume` / `delete` / `run`。
不给 `tabId` = 调用方自己的标签，所以 agent 可以给自己挂定时，也可以用 `list_panes` 的 `tabs[].id` 给别的标签挂。
