# 120 · 多 Agent 协同：让团队自己消化问题，只把拍板的事交给人

> 2026-12-08。来源：对照 Orca（`../references/orca`，SQLite 邮箱 + 任务台账）与 T3 Code
> （`../references/t3code-latest`，MCP 委派 + durable workflows）的协同做法。两家共同的核心不是
> 「同时跑很多 Agent」，而是 **leader 不轮询、worker 的问题和失败先在团队内消化**。

## 目标

1. **派完不管，完成叫醒**：leader 派完就结束本轮；worker 完成 / 失败 / 卡住都会自动推给 leader。
2. **失败自己兜底**：worker 没交差就退出 → leader 收到带「第几次尝试 + 下一步」的报告；同一任务失败
   3 次熔断，交给用户。
3. **问题和审批先在团队内消化**（Phase 2）：worker 的问题先给 leader，推得出就自己答；权限请求 leader
   可拒、可按用户授权的范围批；只有真正要拍板的才推给用户。

## Phase 1（本次）

| 机制 | 实现 |
|---|---|
| 未上报退出 → 叫醒 leader | `TaskBindingService::record_terminal_exit` 在进行中（pending/running/waiting）的子任务被判 failed 时回调 `set_unreported_exit_observer`；`orchestrator_service/worker_supervision.rs` 把它转成 `[worker-report] status=failed summary=worker 会话已退出（exit=N），没有上报结果（第 k/3 次尝试）…`，走现有 worker-report 投递（leader 空闲才提交、忙/弹框时排队）。已自行上报 completed/failed 的不触发。 |
| 重派 + 熔断 | MCP `retry_task(bindingId)` = 现有 `retry_binding`（原 prompt/CLI/工作区、新会话、仍挂原 leader，链路记在 `metadata.ui.retryOf`）。沿 `retryOf` 数尝试次数，满 `MAX_TASK_ATTEMPTS = 3` 拒绝。不做自动重派：重跑可能重复副作用，由 leader 判断。 |
| 卡住报警 | 每 60s 扫 running 且有 parent 的 worker：状态机 `Thinking/Compacting` 10 分钟、`ToolRunning` 15 分钟没有任何 hook 事件 → 给 leader 投一行 `[worker-alert]`，同一段沉默（同一 `updated_at`）只报一次。只看 hook 事件不看 PTY 输出：Claude 的 spinner 每秒重绘。 |
| 不轮询 | core MCP instructions 的「派发」一行、`mcp-guide`、`plantocodex` 的软超时表改为「结束本轮等推送」；`wait_for_session` 只留给没有 parent / 不支持 MCP 的 CLI。 |

## Phase 2（下一步）

- `ask_leader`：worker 有问题时不用 `AskUserQuestion`，改问 leader（`[worker-question]`），leader 能从任务推出答案就
  `send_to_worker` 回答，推不出再问用户（带选项和推荐）。
- worker 权限请求转给 leader：Claude 的 `PermissionRequest` hook 是同步的，可以挂起等 leader 决定；拒绝随时可以，
  批准需用户在设置里开启且限定范围；超时回落到人工弹框。Codex 没有对应 hook，只能提醒 leader。

## 不做

- 自动重派（见上）。
- Orca 那种 SQLite 邮箱 + `check` 指针投递：我们已有按会话状态门控的 FIFO 投递队列，长文本也已外置成文件指针
  （`externalize_long_prompt`），够用。
