# 119 · 任务脉络通用格式（Task Thread JSON）

> 状态：设计稿
> 关联：docs/118-workbench.md（工作台、摘要管线、工作台助手）
> 用途：工作台各方之间唯一的数据契约。轻量模型、agent 自报、工作台助手、任务画布、右侧对话里的脉络卡、MCP 工具、iOS 远程，都读写同一种格式。

## 1. 两个文档类型

| 类型 | `schema` 值 | 是什么 |
|---|---|---|
| **任务脉络** | `ccpanes.task-thread/1` | 一件事的全部脉络：目标、状态、时间线、用到的会话、产出物、与其他任务的关系 |
| **窗格脉络总览** | `ccpanes.pane-threads/1` | 按「布局 → 窗格 → 标签」列出每个窗格当前在做哪件事、之前做过哪些。任务本体按 id 放在 `tasks` 字典里，一件事跨多个窗格时不会重复 |

你在右侧喊助手「把每个窗格的任务脉络列出来」时，助手调用 `workbench_pane_threads` 拿到的就是第二种，然后按 §5 的固定版式渲染。

## 2. 任务脉络 `ccpanes.task-thread/1`

```jsonc
{
  "schema": "ccpanes.task-thread/1",
  "id": "task_01JF3K…",                 // 稳定 id
  "title": "修复终端粘贴卡顿",
  "goal": "大段粘贴时终端不再卡顿",        // 一句话目标
  "state": "needs_you",                  // needs_you | running | parked | done | archived
  "needsYou": {                          // state=needs_you 时必填，否则 null
    "kind": "reply",                     // reply 等回复 | permission 等授权 | error 报错 | review 待验收
    "question": "节流改 8ms，还是改成按帧合并？",
    "options": ["8ms 节流（改一行）", "按帧合并（改 3 个文件）"],   // 可选：能直接点选的选项
    "since": "2026-12-14T09:12:00+08:00"
  },
  "project": { "path": "/Users/…/cc-pane", "workspace": "cc-pane" },

  "relations": {
    "parent": null,                      // 父任务 id（最多两层）
    "children": [],                      // 子任务 id
    "follows": "task_01JF2A…",           // 同一个窗口里紧接在哪个任务之后（「做完一个接着下一个」）
    "split": { "at": "turn:15", "how": "model", "confidence": 0.86, "why": "上一个任务的结论已给出，新 prompt 换了话题" },  // 本任务是怎么从前一个任务切出来的；how: system（/clear、新对话）| model | user
    "followedBy": null
  },

  "sessions": [                          // 这件事用到的会话片段，按时间排序
    {
      "sessionId": "pty_7c1e…",
      "cli": "claude",                   // claude | codex | grok | opencode | shell …
      "role": "main",                    // main | worker
      "bindingId": null,                 // 编排派出时的 TaskBinding id
      "pane": { "layoutId": "lay_1", "layoutName": "cc-pane 主线", "paneId": "p_3", "tabId": "t_9" },
      "range": { "from": "turn:15", "to": null },   // 会话记录中的区间；to=null 表示仍是当前段
      "alive": true,
      "resumeId": "b3f1…"
    }
  ],

  "progress": {
    "done": ["定位到 PTY 写入节流", "写好复现脚本", "两种方案跑了基准"],
    "now": "两种方案都跑了基准，等你选",
    "next": ["按选定方案改代码", "补回归测试"],
    "percent": null                      // 只有 agent 自报或 OSC 进度时才填，不让模型瞎猜
  },

  "timeline": [                          // 脉络本身：按时间的关键节点，最多 20 条，更早的压进 earlier
    { "at": "2026-12-14T08:40:00+08:00", "kind": "goal",     "text": "开始：大段粘贴卡顿", "by": "user" },
    { "at": "2026-12-14T08:52:00+08:00", "kind": "step",     "text": "定位到 PTY 写入节流 16ms", "by": "model",
      "refs": [{ "type": "file", "value": "cc-panes-core/src/pty/writer.rs" }] },
    { "at": "2026-12-14T09:05:00+08:00", "kind": "decision", "text": "放弃改 xterm 配置，改后端节流", "by": "agent" },
    { "at": "2026-12-14T09:12:00+08:00", "kind": "blocker",  "text": "两种方案需要你选", "by": "model" }
  ],
  "earlier": "此前尝试过调整 xterm 的 scrollback，无效。",   // 被压缩掉的早期脉络，一两句

  "artifacts": {
    "files":    ["cc-panes-core/src/pty/writer.rs", "scripts/paste-bench.sh"],
    "commits":  [],
    "branches": ["fix/paste-throttle"],
    "prs":      [],
    "urls":     []
  },

  "digest": {
    "source": "model",                   // agent 自报 | model 模型推测 | fallback 确定性摘要 | user 用户手改
    "model": "claude-haiku-…",
    "generatedAt": "2026-12-14T09:12:30+08:00",
    "cursor": "turn:22",                 // 读到会话记录的位置，下次增量
    "confidence": 0.8                    // 模型自评，低于 0.5 时界面标「不确定」
  },

  "schedules": [                         // 定时任务（docs/118 §7.6）
    {
      "id": "ws-1f0c…",
      "taskId": "wt-…",
      "rule": { "kind": "interval", "every": 30, "unit": "minutes", "days": [1,2,3,4,5] },
      // kind: interval{every,unit,days?} | daily{times} | weekly{days,times} | monthly{day,times}
      //     | once{at} | cron{expr}；星期 0=周日，时间 HH:MM，本地时区
      "options": { "window": { "start": "09:00", "end": "18:00" }, "startDate": null, "endDate": null,
                   "maxRuns": null, "missed": "catch_up", "overlap": "skip" },  // missed: catch_up|skip；overlap: skip|queue|new_session
      "prompt": "看看有没有新报错",      // null = 卡的目标 / 第一句话
      "enabled": true,                   // false = 已暂停
      "nextRunAt": "2026-12-17T02:30:00.000Z",
      "runCount": 3,
      "summary": "工作日 每 30 分钟 · 09:00–18:00",
      "recentRuns": [ { "firedAt": "…", "status": "sent", "action": "send", "sessionId": "…", "trigger": "schedule" } ]
      // status: pending | sent | launched | queued | skipped_busy | missed | failed
    }
  ],

  "locks": ["title"],                    // 用户改过、不许模型再覆盖的字段
  "createdAt": "2026-12-14T08:40:00+08:00",
  "updatedAt": "2026-12-14T09:12:30+08:00"
}
```

### 字段归属：谁能写什么

| 字段 | 系统 | 轻量模型 | agent 自报 | 工作台助手 | 用户 |
|---|---|---|---|---|---|
| `id` `createdAt` `sessions[].pane` `alive` | ✅ | | | | |
| `state` | ✅ 由会话状态推导 | 只能建议（`suggestDone`） | 只能建议 | 经确认后可改 | ✅ |
| `needsYou` | ✅ 等输入 / 报错时 | ✅ 写具体问题 | ✅ | | |
| `title` `goal` | 首个 prompt | ✅（未被锁时） | ✅ | ✅ | ✅（写入后自动锁定） |
| `progress` `timeline` `earlier` | | ✅ | ✅（优先于模型） | | ✅ |
| `artifacts` | ✅ 从 git 与工具调用提取 | ✅ | ✅ | | |
| `relations` | worker / fork 自动 | 建议「换任务了」 | 建子任务 | ✅ | ✅ |

**合并规则**：同一字段，`user` 高于 `agent`，`agent` 高于 `model`，`model` 高于 `fallback`。较新的低优先级来源不覆盖较旧的高优先级来源，除非高优先级来源超过 30 分钟没有更新。

### `timeline.kind` 取值

| kind | 含义 | 画布 / 脉络卡上的样子 |
|---|---|---|
| `goal` | 开始或改目标 | 起点 |
| `check` | 定时复查的结果 | ⏰，通过为绿、发现问题为琥珀 |
| `step` | 完成了一步 | 普通节点 |
| `decision` | 做了取舍（为什么选 A 不选 B） | 菱形，最值得回看 |
| `blocker` | 卡住了 / 在等你 | 琥珀色 |
| `handoff` | 交给 worker，或从别的会话接过来 | 带箭头 |
| `done` | 完成 | 终点 |

## 3. 窗格脉络总览 `ccpanes.pane-threads/1`

```jsonc
{
  "schema": "ccpanes.pane-threads/1",
  "generatedAt": "2026-12-14T09:15:00+08:00",
  "scope": { "workspace": "cc-pane" },          // 也可以是单个布局，或全部
  "layouts": [
    {
      "id": "lay_1", "name": "cc-pane 主线",
      "panes": [
        {
          "paneId": "p_3",
          "tabs": [
            {
              "tabId": "t_9", "sessionId": "pty_7c1e…", "cli": "claude", "title": "claude · cc-pane",
              "current": "task_01JF3K…",          // 这个窗口现在在做的任务
              "history": ["task_01JF2A…"]         // 这个窗口之前做过的任务，按时间倒序
            }
          ]
        }
      ]
    }
  ],
  "unplaced": ["task_01JF1Z…"],                  // 会话已关闭、不在任何窗格里的任务
  "tasks": { "task_01JF3K…": { /* 完整的 task-thread */ } },
  "stats": { "needs_you": 3, "running": 2, "parked": 3 }
}
```

`tasks` 里的任务本体在助手调用时可以按需裁剪：`detail: "brief"` 只给 `title / state / needsYou / progress.now`，`detail: "full"` 给完整脉络。

## 4. MCP 工具

| 工具 | 返回 | 谁能用 |
|---|---|---|
| `workbench_pane_threads({ scope?, detail? })` | `pane-threads/1` | 所有 CC-Panes 管理的会话（只读） |
| `workbench_get_thread({ taskId })` | `task-thread/1` | 所有会话（只读） |
| `workbench_report({ taskId?, patch })` | 更新后的 `task-thread/1` | agent 只能改自己当前那张卡；`patch` 只能包含 §2 字段归属表里 agent 能写的字段 |
| `workbench_create_task({ title, goal?, parent?, follows?, startNow? })` | `task-thread/1` | 普通 agent：只建不启动、限频；助手：按自主程度 |
| `workbench_set_schedule({ taskId?, action: set\|pause\|resume\|delete\|clear, scheduleId?, rule?, options?, prompt?, enabled? })` | `{ taskId, title, schedules[] }` | 所有会话；不传 taskId = 自己那张卡；一张卡最多 20 条。读走 `workbench_get_task` / `workbench_list_tasks`（brief 也带 `schedules`） |
| `workbench_split_session({ sessionId, at, title? })` | 新旧两份 `task-thread/1` | 助手与用户；模型判断换任务时由系统发起提示 |

`workbench_report` 不传 `taskId` 时，默认指调用方会话当前所在的那张卡。

## 5. 助手渲染版式（脉络卡）

你喊「把每个窗格的任务脉络列出来」时，助手**不自由发挥**，固定按下面的版式输出，确保每次长得一样、可以扫读：

```
【cc-pane 主线】
  ▸ 窗格 1 · claude ── 修复终端粘贴卡顿        🟠 等你回复 · 42 分钟
      目标  大段粘贴时终端不再卡顿
      脉络  定位节流 → 写复现脚本 → ◆ 改后端不改 xterm → 两种方案跑基准
      现在  等你选：8ms 节流 / 按帧合并
      之前  这个窗口先做完了「诊断日志瘦身」
  ▸ 窗格 2 · claude（leader）+ 2 worker ── 画布连线改造   🟢 待验收
      ...
【iOS】
  ...
—— 需要你 3 · 在跑 2 · 搁置 3
```

规则：布局为一级，窗格为二级；每个窗格一行标题 + 最多四行（目标 / 脉络 / 现在 / 之前）；脉络取 `timeline` 最近 5 条，用 → 串起来，`decision` 前加 ◆；排序按「需要你 → 在跑 → 搁置」。界面上这是一张可交互的卡片：点标题就飞到画布上那张卡，点「现在」里的选项直接回复会话。

## 6. 版本与兼容

- `schema` 带主版本号。加字段不升版本，读方必须忽略不认识的字段；改字段含义或删字段才升到 `/2`。
- 所有时间用带时区的 ISO 8601。
- 会话记录游标统一写成 `turn:<n>`（按轮）或 `byte:<n>`（终端回退时按字节）。
- Rust 端定义为 `serde` 结构体并导出 TS 类型，走现有的 Rust↔TS 契约检查（`rust-ts-bridge-checker`）。
