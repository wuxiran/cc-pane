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

## 只读 leader 与恢复诊断

完成计划并确认可用的 worker 后，调用 `register_plan_leader`，给需要只读约束的
leader 传 `metadata: {"readOnly":true}`。内置 plantocodex 默认不传：它后面的步骤还要用
`submit_to_session`、`kill_session` 和 `git diff`，只读 leader 会被拒绝。只在绑定
为 pending、running、waiting 期间生效。同时有多个绑定时，普通任务不会覆盖只读 leader。

- 有 launchId 的 CC-Panes MCP 调用在转发前按工具名检查。保留查询、派工、问答、重试和当前 leader 自己的终态更新。禁止打开任意命令终端、直接写入 PTY、修改启动配置等。
- Claude 的项目 `PreToolUse` 需启用并同步到新版 hook。会拒绝编辑、写入、任意 shell 和未识别工具。请在登记前用完需要 shell 的准备步骤。
- 原生工具检查依赖 hook 能及时联系编排宿主。旧版异步 hook、禁用 hook、网络中断、其他 CLI 的原生工具和缺少身份的外部调用不在可靠覆盖范围内。需要系统级隔离时仍须使用文件权限或沙箱。
- 已绑定 worker 未交差就退出时，若该 PTY 的历史已记录恢复失败，单条失败报告带 `[worker-alert]` 和匹配原因。
- `list_launch_history` 的 `snapshot` 是创建时的配置指纹。包含运行环境、解析后的 profile、供应商、账号和模型 ID、YOLO 选择、profile / 账号配置 / 启动命令 / MCP 参数的 SHA-256。账号配置指纹排除密钥和标为敏感的环境变量值。哈希用于比较，不提供凭据回放。远程运行环境记录宿主启动命令，不能据此证明远端实际程序版本。

## 投递与暂停处理

升级桌面主库和常驻 daemon 后使用。V58 起，忙时排队先写 SQLite，再返回 queued。
等待用户输入时不自动提交。消费后删除，启动时从 SQLite 还原未确认项，保留原时间和 FIFO 顺序。
活跃队列沿用半小时有效期和容量限制。写入 PTY 与 SQLite 确认之间崩溃时，仍可能重复送达。
消息正文与汇报快照保存在实例的本地 data.db 中，发送前请去掉密钥。

目标终止、异常或不可用时，将未送达项移到 paused。标签消息例外：该标签已有新会话
（恢复后的会话带同一个 originTabId）时直接转投过去，没有才留在 paused。用普通本地终端选择正确实例，
先查看预览，再逐条决定。用户明确重试时按原 tab 或绑定重新找活会话并重新计时，旧目标
仍不可用时保留暂停记录。discard 只删除指定暂停项。

```sh
cc-panes-ctl --dev call delivery_queue --arg action=list
cc-panes-ctl --dev call delivery_queue --arg action=retry --arg id="$DELIVERY_ID"
cc-panes-ctl --dev call delivery_queue --arg action=discard --arg id="$DELIVERY_ID"
```

`report_to_leader`、`ask_leader`、`send_to_worker` 支持可选 `intent`。
`question` 走主动提交路径，`inform` 只存收件箱，不粘贴或回车。省略沿用旧行为，
其中 `send_to_worker(submit=false)` 是只粘贴。静默通知不改变终态自动汇报规则。
有 launchId 的调用只可查看和确认自己的收件箱。没有 launchId 的普通 ctl 终端可管理本实例。
需要用户处理的暂停项和收件箱项保留到用户明确处理为止。

```sh
cc-panes-ctl --dev call delivery_queue --arg action=inbox
cc-panes-ctl --dev call delivery_queue --arg action=ack --arg id="$NOTICE_ID"
```

## 绑定代码评审与合并撤销

1. 在干净的关联工作树上登记 `workerKind=reviewer`，让 reviewer 用
   `cc-panes-ctl review-tree <源工作树>` 取得完整的 head 和 tree。评审前后核对两项均未变化。
2. 评审者在自己的会话调用 `update_task_binding`，传 `status=completed`、评审摘要和下面的
   metadata。verdict 可取 approve 或 reject。仅评审计划时无需代码结论。
   同一结果版本的结论不能改写，重新评审应发起新任务或新结果版本。

```json
{"codeReview":{"head":"<完整提交 ID>","tree":"<完整树 ID>","verdict":"approve"}}
```

3. 用户确认后，在本机运行以下命令。目标提交必须是已评审源提交的祖先。分叉时先在源端
   整合并重新评审。命令复核当前 reviewer 结果版本、会话、源工作树、提交与树，
   使用完整提交 ID 创建双亲合并提交。保存返回的 merge 值。

```sh
cc-panes-ctl review-tree "$TARGET"
cc-panes-ctl --dev merge-reviewed "$TARGET" "$SOURCE" --reviewer "$REVIEWER_BINDING" --expected-head "$TARGET_HEAD"
```

4. 仅在工作区干净、该合并仍为 HEAD 时，可用下列命令生成反向提交。它会核对反向提交的树
   与合并前一致。不执行 reset、强推或清理工作树。手工 Git 合并不走这套检查。

```sh
cc-panes-ctl undo-reviewed "$TARGET" --merge "$MERGE_COMMIT"
```

## 移动端终端输入

Android 与 iOS 的 WebSocket input / resize 文本帧携带 `version: 1` 与唯一 `requestId`。
相同身份、相同终端的重发必须沿用同一 ID。服务端在本进程内保留 120 秒，最多 65536 个
请求，满时拒绝新版本帧，过期自然恢复。校验失败和重复帧不会写 PTY。旧版无字段 JSON
与二进制输入兼容，但没有去重保障。进程重启后窗口重置。
