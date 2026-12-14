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
| 未上报退出 → 叫醒 leader | `TaskBindingService::record_terminal_exit` 在进行中（pending/running/waiting）的子任务被判 failed 时回调 `set_unreported_exit_observer`；`cc-panes-orchestrator/src/service/worker_supervision.rs` 把它转成 `[worker-report] status=failed summary=worker 会话已退出（exit=N），没有上报结果（第 k/3 次尝试）…`，走现有 worker-report 投递（leader 空闲才提交、忙/弹框时排队）。已自行上报 completed/failed 的不触发。 |
| 重派 + 熔断 | MCP `retry_task(bindingId)` = 现有 `retry_binding`（原 prompt/CLI/工作区、新会话、仍挂原 leader，链路记在 `metadata.ui.retryOf`）。沿 `retryOf` 数尝试次数，满 `MAX_TASK_ATTEMPTS = 3` 拒绝。不做自动重派：重跑可能重复副作用，由 leader 判断。 |
| 卡住报警 | 每 60s 扫 running 且有 parent 的 worker：状态机 `Thinking/Compacting` 10 分钟、`ToolRunning` 15 分钟没有任何 hook 事件 → 给 leader 投一行 `[worker-alert]`，同一段沉默（同一 `updated_at`）只报一次。只看 hook 事件不看 PTY 输出：Claude 的 spinner 每秒重绘。 |
| 不轮询 | core MCP instructions 的「派发」一行、`mcp-guide`、`plantocodex` 的软超时表改为「结束本轮等推送」；`wait_for_session` 只留给没有 parent / 不支持 MCP 的 CLI。 |

## Phase 2

| 机制 | 实现 |
|---|---|
| 问题先问 leader | MCP `ask_leader(question, options?, recommended?)`：按调用会话找到 worker 绑定，给 leader 投 `[worker-question]`（含选项、worker 推荐、以及「推得出就 `send_to_worker` 直接答，推不出或涉及不可逆操作再问用户」）。worker 拿到 `next: 结束本轮等回复`。`dispatch_task` 带 parent 且目标 CLI 能用 MCP 时，在首条 prompt 末尾追加协作约定（用 `ask_leader` 不用 `AskUserQuestion`、完成时 `update_task_binding`）。 |
| 权限请求先给 leader 审 | 设置「leader 代审 worker 的权限请求」（`orchestrator.leaderReviewsWorkerPermissions`，默认关）。开启后挂在 PTY leader 下的 Claude worker 的 `PermissionRequest`：快请求照旧 750ms 返回，后端决定转给 leader 时回 `202 {requestId}` 并投 `[worker-permission]`；hook 再调 `/api/task-queue/permission-request/wait` 最多等 120s。leader 用 `answer_worker_permission(requestId, allow|deny, reason)` 作答（只有该 worker 的 leader 能答），deny 的理由会作为拒绝信息给 worker。超时 → 204，Claude 照常弹框给用户。`AskUserQuestion` 不走这条（用 `ask_leader`）。Claude 的 PermissionRequest hook timeout 由 5s 调到 135s 以容纳等待。 |
| Codex | 没有同步权限 hook，暂不支持代审；它的问题仍可用 `ask_leader`。 |

## 不做

- 自动重派（见上）。
- Orca 那种 SQLite 邮箱 + `check` 指针投递：我们已有按会话状态门控的 FIFO 投递队列，长文本也已外置成文件指针
  （`externalize_long_prompt`），够用。
