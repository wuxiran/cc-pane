# 123 · 编排迁入 daemon：路线 B（W0 决策与设计，基于 `dev/v0.13.10` @ `ce79eb4d`）

> **实施进度（S8b-2 至 S13）**  默认宿主为桌面。选择自动模式后，兼容的 daemon 当选时可在桌面关闭后继续推进工作流。工具目录保留 131 项，其中 92 项由宿主处理，39 项由桌面执行。实际接线见 §8.5 和文末 S11 记录。[隔离验收清单](route-b-acceptance.md) 列出了自动覆盖与仍需实机验收的边界。
>
> 下文保留 W0 的原始设计与基线，阶段性变更以各节实施记录为准。
> 基线：`dev/v0.13.10` @ `ce79eb4d`。orchestrator 拆分阶段 1–2、3.1（驱动器进 core）、3.1b（V51 claim 世代与持久回执）、3.2 都已合入（docs/121 §4.1k、§4.1l）。
> 下文所有 `file:line` 都在该提交上核对过。缩写：`OS/` = `src-tauri/src/services/orchestrator_service/`，`OS.rs` = `src-tauri/src/services/orchestrator_service.rs`。S6 第三片（§8.2）之后，搬走的文件在 `cc-panes-orchestrator/src/service/` 下的同名相对路径（`OS/X` → `cc-panes-orchestrator/src/service/X`；`mcp_hub_handler.rs`、`session_prompt_service.rs` → crate 根的 `mcp_hub_handler.rs`、`session_prompt.rs`），下文按提交核对的 `file:line` 不改。
> 上游文档：docs/121 §3.2（crate 边界）、§4.1k / §4.1l（3.1 / 3.1b 及其留给 W1 / W6 的前提）、§4.5（W0–W6 子计划）；docs/17（daemon）；docs/61（无主会话接管）。

---

## 0. 结论摘要

- **路线 B**：daemon 常驻，持有编排固定端口（release 47821 / dev 47822），作为 MCP、REST、hook 的唯一前门。桌面运行时通过 control WS 注册成 **UI 提供者**，daemon 只把 UI 类工具转发给它；桌面不在时，这类工具返回 `DESKTOP_NOT_RUNNING`，其余编排照常运行。
- **盘点**：131 个 MCP 工具里，(a) daemon 原生 85、(b) 转发桌面 25、(c) 需先移植或搬迁 21。22 条 REST 路由加 8 个挂载点里，(a) 20、(b) 1、(c) 9（§2）。(a) 类全部依赖 daemon 能以 follower 身份打开 data.db（W2）。
- **「编排宿主」由三样东西一起定义**：DB 租约（W1）、端口、写者。三者必须属于同一个进程，切换顺序固定为**租约 → 排空 → 端口**。端口不能当互斥锁用（§3.3、§10）。
- **桌面宿主路径不删**。它在整个兼容窗口里都是回退：旧 daemon、schema 超出 daemon 窗口、桌面比 daemon 新、开关关闭时，都由桌面驱动（§7）。
- **3.3（`session_launch` + `LaunchEnvironment`）是 daemon 能派发的硬前置**（§6）。它排在 S5，必须先于 S9（daemon 派发）。
- 有 11 个问题需要用户拍板，每个都附了推荐答案（§9）。最关键的两个是 Q1（宿主与 PTY 同进程的升级冻结问题）和 Q4（宿主选举规则）。

---

## 1. 背景与决策

### 1.1 现状：编排长在桌面进程里

- 桌面 `setup` 创建 `OrchestratorService::new`（`src-tauri/src/lib.rs:2177`），在 `lib.rs:3095` 调 `start()`。
- `start()`（`OS/lifecycle.rs:404`）做的事依次是：
  1. 起一条专用线程和 2 worker 的 tokio runtime（`OS/lifecycle.rs:569`）；
  2. 绑定固定端口（`:603`），失败最多重试 5 次，间隔 1/2/4/8 秒（`:239–240`）；
  3. 发布 manifest（`:652–676`）；
  4. 之后才 spawn workflow 驱动器（`:711`）和 worker 监督（`:713`），构造 4 个持有 `AppHandle` 的桥子路由（`:717–741`），最后 `build_router` 并 `axum::serve`（`:743`、`:755`）。
- 应用退出时 `orchestrator_cleanup.shutdown()`（`lib.rs:4239`）。退出后 `retire` 只在 pid/startedAt 都匹配时才把 manifest 标成 `stopped`（`OS/lifecycle.rs:765`，`cc-panes-core/src/utils/orchestrator_manifest_lifecycle.rs:49–67`）。
- daemon（`cc-panes-daemon`）只托管 PTY：
  - 它自己持有 `TerminalService` 和 `InProcessTerminalBackend`（`cc-panes-daemon/src/main.rs:355–376`）；
  - 默认绑 `127.0.0.1:0`（`main.rs:35–42`、`:233–236`）；
  - **不打开 data.db**（`main.rs` 里没有 `Database`），也不跑迁移；
  - 由桌面按设置拉起（`terminal.daemon_enabled` 默认 `true`，`cc-panes-core/src/models/settings.rs:488–489`、`:604–606`；拉起逻辑在 `lib.rs:2610–2650`）。
- docs/121 §4.5 已指出：只搬驱动器不够。
  - worker 收尾用的 `update_task_binding` 是 MCP 调用，hook 打到桌面端口。
  - `record_terminal_exit` 依赖桌面的 Tauri 事件监听：`lib.rs:2817–2860` 监听 `TERMINAL_EXIT` / `SESSION_KILLED`，再调 `record_task_binding_terminal_exit`（`lib.rs:751–790`），最终写入 `TaskBindingService::record_terminal_exit`（`cc-panes-core/src/services/task_binding_service.rs:168`）。
  - 所以桌面不在时，子任务的完成信号根本到不了 daemon。

### 1.2 为什么选 B 而不是 A

核心理由：**CLI 会话里的 MCP 端点是启动时写死的，没法在两个进程之间迁移。** 证据如下：

1. **MCP URL 写进了每个会话的配置。**
   - Claude 适配器生成 `http://127.0.0.1:{port}/mcp?token=…&launchId=…`，并带 `Authorization` 头（`cc-cli-adapters/src/claude.rs:350–365`）。
   - WSL Codex 写 `http://{windows_host}:{port}/mcp?token=…`（`cc-panes-core/src/services/terminal_service/wsl_codex.rs:681`，`launchId` 在 `:699`）。
   - `ORCHESTRATOR_FIXED_PORT` 的注释写明了：「CLI 自己的 MCP client 只在进程启动时解析一次端点……端口一漂移就永久失联」（`cc-panes-core/src/utils/orchestrator_manifest.rs:5–24`）。
2. **hook 环境变量也写进了会话。** `CC_PANES_API_PORT/TOKEN/BASE_URL` 在建会话时注入（`cc-panes-core/src/services/terminal_service.rs:3612–3623`）。cli-hook 先用环境变量，只在环境变量缺失或探活失败时才读 manifest（`cc-panes-cli-hook/src/common/http.rs:26–49`，`cc-panes-ctl/src/discovery.rs:124–139`）。
3. **能逐次重新解析端点的 stdio 代理是灰度开关，默认关闭**（`mcpProxyEnabled` 缺省 `false`，`cc-cli-adapters/src/lib.rs:1789–1795`）。绝大多数在跑的会话走 HTTP 直连。
4. 今天桌面重启之所以不断联，靠的是「**同端口 + 复用旧 token**」：
   - `OrchestratorService::new` 从 manifest 读回上一轮的 token（`OS.rs:436–452`）；
   - 端口只来自常量或逃生阀（`OS.rs:418–420`、`:463`，`OS/lifecycle.rs:158–180`）。

推论：在 A（daemon 宿主驱动器，再加一个最小 worker 面）里，worker 面必须是另一个端点，已在运行的会话永远到不了它。B 让**端口保持不变、换的是端口背后的进程**，这正好沿用了「桌面重启不断联」的机制。

### 1.3 路线 B 在本文里的精确定义

「编排宿主（orchestration host）」是**同时满足下面三条的那个进程**：

1. **持有 W1 租约**（§5.2），而且租约 epoch 是当前值；
2. **监听固定端口**，并发布 `mcp-orchestrator.json`（pid / startedAt 是自己的）；
3. **是编排表的唯一写者**（`workflow_*`、`task_bindings`，§5.5）。

稳态下宿主是 daemon。桌面只在兼容回退时当宿主（§7）。**不允许**三者分属不同进程：例如 daemon 持端口、桌面跑驱动器。

### 1.4 本文不做的事

- 不改任何生产代码，不定实现细节以外的 UI 文案。
- 不把 Bot、Mesh、ACP、Automation 这些 Tauri 绑定的服务移植到 core（列为 (c)，另行排期）。
- 不改变工具名、描述、参数 schema，不改 REST 路径和事件名（沿用 docs/121 §5 的禁令）。

---

## 2. 盘点：每个 MCP 工具和 REST 路由归哪一类

### 2.1 分类口径

- **(a) daemon 原生**：实现只依赖 cc-panes-core 的服务、`TerminalBackend` 和 data.db 仓库，daemon 可以自己构造这些依赖。
- **(b) 转发桌面**：本质上需要桌面的 webview、窗口或前端状态，包括原生浏览器视图、布局 / 标签、编辑器、前端往返和确认框。
- **(c) 需先移植或搬迁**：今天依赖 src-tauri 里的非 UI 实现（启动管线、通知、Tauri 绑定的服务），或者需要先定进程归属。

依据有两个：
- 工具目录 golden `OS/testdata/mcp_tool_catalog.golden.json`（`core` 81 个，`full` 131 个；`core` 是 `full` 的子集。初版按 W0 基线 `ce79eb4d` 的 golden 写的 78 / 128 在当时是对的；工作台的 3 个工具是之后 `b1c2a909` 加的，S6 第二片按当前 golden 更新基线）；
- REST 清单护栏 `EXPECTED_REST_ROUTES` / `EXPECTED_NESTED_PREFIXES`（`OS/refactor_guard_tests.rs:524–555`，断言在 `:604`）。

工具位置用 `#[tool]` 修饰的 `async fn` 逐个核对过（全部 131 个都找到了）。

今天所有 Tauri 依赖都经 `AppState`（`OS/context.rs:47–121`）上的 5 个端口字段访问：
- `ui`（`:88`），实现是 `TauriUi`，`OS/ports.rs:207`；
- `notifier`（`:90`）；
- `late_services`（`:92`，`OS/ports.rs:433–447`）；
- `session_creator`（`:94`，`OS/session_ports.rs:26`）；
- `browser_control`（`:96`）。

这为 B 提供了现成的接缝：daemon 给这 5 个端口各提供一个非 Tauri 实现。

另外有一个**全局前提**：每次工具调用都会先写 `mcp_tool_call_stats_repo`（`OS/mcp/handler.rs:10–27`）。所以即使是最简单的 (a) 工具，也要求 daemon 能打开 data.db（W2）。

### 2.2 MCP 工具（131）

#### (a) daemon 原生：85 个

| 依赖 | 工具（实现位置） |
|---|---|
| 只要 `TerminalBackend` | `write_to_session`（`OS/session/io_tools.rs:117`）、`submit_to_session`（`:140`）、`kill_session`（`:255`）、`get_session_output`（`:307`） |
| `TerminalBackend` + `SessionStateMachine`（core；**依赖 hook 也在宿主**，见 (c) 的 `/api/hook-event`） | `get_session_status`（`io_tools.rs:178`）、`wait_for_session`（`:192`）、`list_sessions`（`:248`；可选的标签补全走 UI，桌面不在时降级成无 tabId） |
| `TaskBindingService`（data.db） | `create_task_binding`（`OS/collaboration/binding_tools.rs:9`）、`update_task_binding`（`:45`）、`delete_task_binding`（`:99`）、`find_task_binding_by_session`（`:117`）、`get_task_dispatch`（`:135`）、`query_task_bindings`（`:396`）、`register_plan_leader`（`OS/collaboration/plan_tools.rs:9`）、`register_plan_worker`（`:52`）、`register_plan_child`（`:84`）、`get_plan_collaboration`（`:116`）、`reconcile_plan_collaboration`（`:142`；可选的 panes 补全走 UI） |
| 协作队列（`CollabCtx`：TaskBinding + backend + pending 队列 + DSH） | `report_to_leader`（`binding_tools.rs:144`）、`ask_leader`（`:157`）、`answer_worker_permission`（`:223`；进程内的 held 表在 `OS/worker_permissions.rs:29–31`，**必须与权限 hook 路由在同一进程**）、`send_to_worker`（`:307`） |
| Plan 归档、Todo、Memory、Skill（core） | `list_recent_plans`（`plan_tools.rs:169`）、`search_plans`（`:190`）、`set_plan_archived`（`:210`）、`memory_search` / `memory_add` / `memory_get` / `memory_update` / `memory_delete` / `memory_stats`（`OS/admin/memory_todo_skill_tools.rs:265/280/295/306/318/328`）、`query_todos`（`:344`）、`create_todo`（`:367`）、`update_todo`（`:389`）、`list_skills`（`:414`）、`list_external_skills`（`:424`） |
| 工作空间、项目、启动档、MCP 配置（core；daemon 已有 Workspace / LaunchProfile / SharedMcp / Settings，`cc-panes-daemon/src/main.rs:340–351`） | `list_projects`（`OS/admin/workspace_tools.rs:205`）、`list_workspaces`（`:258`）、`get_workspace`（`:294`）、`create_workspace`（`:341`）、`add_project_to_workspace`（`:360`）、`set_workspace_archived`（`:383`）、`set_workspace_project_archived`（`:407`）、`update_workspace_path`（`:431`）、`scan_directory`（`:452`）、`list_launch_profiles`（`OS/admin/launch_profile_tools.rs:1059`）、`create_runtime_config`（`:1071`）、`delete_launch_profile`（`:1085`）、`bind_workspace_launch_profile`（`:1107`）、`list_cli_launcher_overrides`（`:1130`）、`set_cli_launcher_override`（`:1138`）、`clear_cli_launcher_override`（`:1152`）、`list_mcp_servers` / `get_mcp_server` / `upsert_mcp_server` / `remove_mcp_server`（`OS/admin/mcp_config_tools.rs:152/177/200/243`）、`get_shared_mcp_config`（`:271`）、`import_shared_mcp_from_claude`（`:417`） |
| Runner（`RunnerService` 基于 data.db，但不建 PTY） | `list_runner_profiles` / `upsert_runner_profile` / `delete_runner_profile`（`OS/admin/runner_tools.rs:135/152/166`）、`plan_runner_launch`（`:179`）、`list_workspace_port_reservations`（`:208`）、`list_active_runners`（`:238`）、`list_port_conflicts`（`:255`）、`kill_runner_pid`（`:272`）、`stop_runner`（`:285`） |
| 历史与会话档案（core，读 data.db 或 CLI 目录） | `list_launch_history`（`OS/session/history_tools.rs:47`）、`list_resume_sessions`（`:90`）、`list_claude_sessions`（`:269`）、`list_ai_panel_history`（`OS/ui/ai_panel.rs:867`，只读仓库） |
| 工作台（`WorkbenchService`，core，data.db；docs/118） | `workbench_list_tasks`（`OS/workbench_tools.rs:187`）、`workbench_get_task`（`:239`）、`workbench_create_task`（`:295`；每个调用方 10 分钟内限 10 张，进程内表）。只有 `workbench_get_task` 经 UI 往返补齐 `sessions[].pane`，2 秒等不到就不填（契约允许为空），桌面不在时降级；list / create 不碰 UI |
| 其他 core 服务 | `get_task_status`（`OS/dispatch/task_status.rs:39`；`taskId` 路径读的是进程内 `tasks` 表，由 launch 写入，`OS/session/launch.rs:61`，所以**必须与 launch 在同一进程**）、`get_workflow_status`（`OS/workflow_tools.rs:101`）、`check_ssh_machine`（`OS/ssh_machine_tools.rs:142`）、`list_ssh_machines`（`:134`）、`gh_pr_status` / `gh_pr_create` / `gh_ci_failed_logs` / `gh_ci_rerun` / `gh_issue_list` / `gh_issue_view`（`OS/github_tools.rs:271/277/289/295/301/307`；daemon 要自己构造 `GithubCliService`）、`send_to_phone`（`OS/session/io_tools.rs:288`；Transfer 和 DeviceToken 都在 core） |

(a) 的注意事项：
- **写入缓存失效。** 工作空间、启动档、设置类工具写的是桌面也在缓存的文件，今天它们不发变更事件。daemon 当宿主后，要经 `orchestratorEvent`（§4.4）通知桌面重读。
- **跨进程写。** `update_task_binding` 等写入依赖 `TaskBindingService` 的**进程内** `update_lock`（`task_binding_service.rs:22`，用途说明在 `:238–253`）。跨进程时这把锁失效，见 §5.5 / S3。

#### (b) 转发桌面：25 个

| 类别 | 工具（实现位置） | 依赖 |
|---|---|---|
| 内置浏览器（原生 webview） | `open_browser_tab`（`OS/ui/browser_tools.rs:240`）、`browser_navigate`（`:278`）、`browser_evaluate`（`:297`）、`browser_screenshot`（`:316`）、`browser_click`（`:338`）、`browser_list_tabs`（`:355`）、`browser_snapshot`（`:365`）、`browser_click_element`（`:381`）、`browser_fill`（`:397`）、`browser_press_key`（`:415`）、`browser_scroll`（`:431`）、`browser_close`（`:452`） | `browser_control`（`BrowserTabManager`）；`open_browser_tab` 和 `browser_close` 另有前端往返 / `emit_to(main)` |
| 编辑器、文件、布局 | `open_folder`（`OS/ui/files_panes.rs:37`）、`open_file`（`:60`）、`close_file`（`:134`）、`list_open_files`（`:156`）、`list_panes`（`:164`）、`message_tab`（`:180`） | `ui.emit` 或 `query_frontend`（`OS/ports.rs:162–204`）。`message_tab` 在前端不应答时，会退回后端的会话档案解析（`OS/tab_messaging.rs:409–411`），可以部分降级 |
| AI 面板 | `open_ai_panel`（`OS/ui/ai_panel.rs:612`）、`update_ai_panel`（`:668`）、`close_ai_panel`（`:720`）、`claim_ai_panel`（`:760`）、`get_ai_panel_events`（`:880`） | 进程内的 `ai_panels` 注册表（`OS/context.rs:116`），由前端经 `record_ai_panel_event` 填充（`OS.rs:571`，Tauri 命令 `src-tauri/src/commands/orchestrator_commands.rs:90`）。**整个注册表留在桌面** |
| 原生窗口 / 确认框 | `ccchan_say`（`OS/session/io_tools.rs:298`）、`gh_pr_merge`（`OS/github_tools.rs:283`；合并前弹确认框 `confirm_merge_with_user`，`:231`、`:245`） | ccchan 窗口；`CONFIRM_GH_MERGE` 往返 |

#### (c) 需先移植或搬迁：21 个

| 卡点 | 工具（实现位置） | 现在卡在哪 |
|---|---|---|
| **C1 启动管线（3.3）** | `dispatch_task`（`OS/dispatch/dispatch.rs:519`）、`retry_task`（`OS/collaboration/binding_tools.rs:267`）、`launch_task`（`OS/session/launch.rs:95`）、`open_terminal_tab`（`OS/open_terminal_tab.rs:746`）、`start_runner`（`OS/admin/runner_tools.rs:194`）、`create_worktree`（`OS/create_worktree.rs:191`；可选的 setup 会开终端标签）、`cursor_bridge`（`OS/admin/cursor_bridge_tools.rs:69`；`do` 走 `launch_task`）、`create_workflow`（`OS/workflow_tools.rs:69`）、`approve_stage`（`:82`） | `session_creator` → `create_session_with_recovery(&AppHandle)`（`src-tauri/src/services/terminal_backend_state.rs:239–315`），再加 `announce_launch`（`OS/session/launch_service.rs:587`）。workflow 两个工具本身只写库，但推进要靠驱动器派发（`OS/workflow_tools.rs:409–438`、`:458` 起的 `DurableWorkflowDispatcher`） |
| **C2 通知端口** | `trigger_notification`（`OS/session/io_tools.rs:277`） | `NotificationService` 在 src-tauri（`src-tauri/src/services/notification_service.rs:138`），投递是系统通知加弹出卡片窗口 |
| **C3 Tauri 绑定的服务** | `list_contacts`（`OS/mesh_tools.rs:129`）、`message_contact`（`:137`）、`create_bot`（`OS/bot_tools.rs:311`）、`update_bot`（`:318`）、`get_bot` （`:328`） | `late_services.bot_mesh` / `.bots`（`OS/mesh_tools.rs:55`、`OS/bot_tools.rs:76`）。`BotService` 和 `BotMeshService` 在 src-tauri，持有 `AppHandle` |
| **C4 进程归属未定** | `get_shared_mcp_status`（`OS/admin/mcp_config_tools.rs:281`）、`upsert_shared_mcp_server`（`:291`）、`remove_shared_mcp_server`（`:352`）、`start_shared_mcp_server`（`:365`）、`stop_shared_mcp_server`（`:378`）、`restart_shared_mcp_server`（`:404`） | 共享 MCP 的 server 子进程**归 app 所有**，daemon 侧的 running map 恒为空，只能靠桌面推送（`cc-panes-daemon/src/server.rs:1881–1883`，处理在 `:1955`）。daemon 宿主如果直接 start，会和桌面的 `SharedMcpService` 争端口和进程 |

### 2.3 REST 路由（22）与挂载点（8）

路由注册在 `OS/transport/router.rs:80–123`，挂载在 `:124–140`。

| 路由 | handler | 类 | 依赖 / 说明 |
|---|---|---|---|
| `GET /api/health` | `OS/transport/rest_launch.rs:81` | a | 返回 `service/pid/startedAt`，是 ctl 和 core 身份核对的锚点（§3.5） |
| `GET /api/projects` | `rest_launch.rs:140` | a | ProjectService（data.db） |
| `GET /api/task-status/{task_id}` | `rest_launch.rs:203` | a | 进程内 `tasks` 表，必须和 launch 在同一进程 |
| `GET /api/sessions` | `OS/transport/rest_sessions.rs:107` | a | backend |
| `GET /api/session-status/{session_id}` | `rest_sessions.rs:150` | a | backend |
| `POST /api/write-to-session` | `rest_sessions.rs:192` | a | backend |
| `POST /api/submit-to-session` | `rest_sessions.rs:237` | a | backend |
| `POST /api/kill-session` | `rest_sessions.rs:290` | a | backend |
| `POST /api/terminal/session-started` | `OS/transport/rest_hooks.rs:331` | a | LaunchHistoryService；`history-updated` 事件改走 §4.4 |
| `POST /api/terminal/session-identity-cleared` | `rest_hooks.rs:410` | a | 同上 |
| `POST /api/task-queue/permission-request` | `rest_hooks.rs:129` | a | TaskQueue + CollabCtx（core） |
| `POST /api/task-queue/permission-request/wait` | `OS/worker_permissions.rs:201`（路径常量 `:15`） | a | 读进程内 held 表（`:29–31`），和上一条必须同进程 |
| `POST /api/memory/recall` | `OS/transport/rest_memory.rs:4` | a | MemoryService |
| `POST /api/plan/tag` | `OS/transport/rest_plan.rs:56` | a | PlanArchive / TB / Memory；`plan-recorded` 事件走 §4.4 |
| `GET /api/plan/recent` | `rest_plan.rs:245` | a | data.db |
| `POST /api/plan/search` | `rest_plan.rs:274` | a | data.db |
| `POST /api/plan/archive` | `rest_plan.rs:313` | a | data.db |
| `POST /api/ccchan/say` | `rest_sessions.rs:370` | **b** | ccchan 窗口 |
| `POST /api/launch-task` | `rest_launch.rs:93` | **c**（C1） | LaunchService |
| `POST /api/retry-dispatched-task` | `OS/dispatch_retry.rs:93`（路径常量 `:37`） | **c**（C1） | `run_durable_dispatch`。桌面 UI 的「重试」本来就经 HTTP 打到自己的编排端口（`OS/dispatch_retry.rs:45–70`），宿主换成 daemon 后自然跟过去 |
| `POST /api/notifications/trigger` | `rest_sessions.rs:337` | **c**（C2） | notifier |
| `POST /api/hook-event` | `rest_hooks.rs:227` | **c**（C2 + 搬迁） | 驱动 `SessionStateMachine.on_event`（`:277`），这一条决定 `wait_for_session` 等 (a) 工具的正确性；用到 `late_services.heavy_command_recorder`（`:257`，在 src-tauri）；状态跃迁 listener 会发通知（`OS/hooks/transition_listeners.rs`） |
| 挂载 `/mcp`、`/mcp-full` | `router.rs:53–61`、`:138–140`，表在 `OS.rs:625–626` | a | 传输层本身；工具按上表分类 |
| 挂载 `/mcp-hub` | `router.rs:64–77`、`:137`；`src-tauri/src/services/mcp_hub_handler.rs` | a | 只依赖 core 的 `McpHubService` 和 `SharedMcpService`（`cc-panes-core/src/services/mcp_hub/mod.rs:97–103`） |
| 挂载 `/api/heavy-jobs` | `src-tauri/src/services/heavy_job_routes.rs:224` | c（C3） | `HeavyJobGateState` 在 src-tauri（取自 `OS/lifecycle.rs:809–819`）；没有直接用 `AppHandle`，属于搬迁，不属于 UI |
| 挂载 `/acp` | `src-tauri/src/services/acp_bridge_routes.rs:67` | c（C3） | `AcpBridgeState` 持有 `AppHandle`，并经 `try_state` 取 `AcpChatService`；含 WS 推流 |
| 挂载 `/mesh` | `src-tauri/src/services/bot_mesh/routes.rs:45` | c（C3） | BotMeshService |
| 挂载 `/automations` | `src-tauri/src/services/automation_routes.rs:60` | c（C3） | AutomationService |
| 挂载 `/provider-export` | `src-tauri/src/services/provider_export_routes.rs:48` | c（C3） | 服务在 core，但 State 持有 `AppHandle` 并直接 emit；daemon 的 ProviderService 是只读 follower |

这 4 个桥子路由由组合根传入 `app_handle` 来构造（`OS/lifecycle.rs:717–741`，`OS/transport/router.rs:18–33`）。

### 2.4 (b) / (c) 依赖的 Tauri 专属件清单

- **`AppState.ui`**：
  - 事件名表 `OS/ports.rs:17–47`；
  - `query_frontend` `:162–204`；
  - pending 表 `OS/context.rs:102`，应答入口 `deliver_frontend_reply`（`OS/ports.rs:56–68`）。
- **`AppState.notifier`**：trait 在 `OS/ports.rs:260–283`，Tauri 实现在 `:300–330`。
- **`AppState.late_services`**（`OS/ports.rs:433–447`）里属于 src-tauri 的：
  - `BotService`、`AcpChatService`、`BotMeshService`、`NotifyPopupService`、`HeavyJobGateState`、`HeavyCommandRecorder`。
  - 其余（Workflow、Transfer、DeviceToken、GithubCli、CursorBridgeHub、SessionIndex、McpHub）是 core 类型。
- **`AppState.session_creator`**：`OS/session_ports.rs:26–45`，Tauri 实现 `:45–70`。它包住了 `create_session_with_recovery` 里的 6 件事：
  - daemon 换代复检（`terminal_backend_state.rs:244`）；
  - YOLO pin（`:246`、`:634–646`）；
  - Claude 目录信任写入（`:248`、`:379–464`）；
  - SSH 密码（`:249`、`:466–494`）；
  - 供应商密钥推送（`:251–255`、`:496–512`）；
  - 脱敏网关预检（`:258–263`、`:531`）。
- **`AppState.browser_control`**：`OS/context.rs:96`。
- **AppState 里直接持有的 src-tauri 类型**（daemon 要换成 core 类型或端口）：
  - `terminal_backend: Arc<TerminalBackendState>`（`OS/context.rs:56`）；
  - `notification_service`、`ccchan_service`（`:75–76`）。
  - 其余服务字段都是 core 类型，可以直接迁过去。

### 2.5 计数

| | (a) | (b) | (c) | 合计 |
|---|---|---|---|---|
| MCP 工具（core 面 81） | 54 | 19 | 8 | 81 |
| MCP 工具（仅 full 面） | 31 | 6 | 13 | 50 |
| **MCP 工具合计** | **85** | **25** | **21** | **131** |
| REST 路由 | 17 | 1 | 4 | 22 |
| 挂载点 | 3 | 0 | 5 | 8 |
| **REST + 挂载合计** | **20** | **1** | **9** | **30** |

---

## 3. 端口归属与交接

### 3.1 现状事实

- **端口固定，不回退 `:0`。**
  - release 用 47821，dev 用 47822，由 `cfg!(debug_assertions)` 决定（`orchestrator_manifest.rs:24`）；
  - 逃生阀是 `CC_PANES_ORCHESTRATOR_PORT`，不接受 0（`:27–48`）；
  - 绑定失败只重试，不换端口（`OS/lifecycle.rs:207–246`）。
- **绑定地址按设置和 WSL 信号决定。**
  - `auto` 模式：没有 WSL 信号绑回环；WSL 走 NAT 时绑 `0.0.0.0`（`OS/lifecycle.rs:20–41`、`:67–121`）。
  - WSL 信号要读工作空间和 **launch history**（`:124–155`），后者在 data.db 里。
- **manifest**：
  - 内容是 `service/pid/startedAt/mcpServers.ccpanes/bridge.token`（`OS/lifecycle.rs:652–668`）；
  - 发布和退役都在跨进程文件锁下进行（`orchestrator_manifest_lifecycle.rs:12–67`）；
  - 退役保留 token（同文件 `:1–2`）。
- **token**：
  - 会话 token 跨重启复用（`OS.rs:441–452`）；
  - 桥 token 每次启动新生成，只给 cc-panes-web 用（`OS.rs:412–414`、`:457`）；
  - 轮换 `rotate_token` 同时改 manifest 和内存（`OS.rs:528–541`）。
- **身份核对**：
  - core 的 `health_matches_manifest` 要求 `service == "cc-panes-orchestrator"`，且 pid / startedAt 与 manifest 一致（`orchestrator_manifest.rs:107–143`）；
  - 建会话前探活用的就是它（`terminal_service.rs:1424–1465`，`healthy_orchestrator_info` `:6995–7036`）；
  - ctl 的 `validate_identity` 对「字段存在但不匹配」直接硬失败（`cc-panes-ctl/src/discovery.rs:257–288`），这一规则见 CLAUDE.md:355。
- **daemon 自己的 API** 绑 `127.0.0.1:{随机}`，用另一枚 token（`cc-panes-daemon/src/main.rs:35–46`、`:233`）。这枚 token 能 kill 会话、推密钥、关停 daemon（`server.rs:723–790`、`:834–841`）。

### 3.2 daemon 怎么绑定 47821 / 47822

1. **两个监听器，绝不合并。**
   - daemon 维持现有的私有 API 监听（随机端口、daemon token）；
   - 另起一个**编排监听**：固定端口，用编排 token，只挂 §2 的路由表。
   - 理由：编排 token 会注入每一个 CLI 会话（`terminal_service.rs:3617–3623`），不能让它获得 daemon API 的权限。
   - router.rs:124 的注释（「WSL 会话也只能到这里（到不了 daemon）」）说明，今天的安全边界本来就是这样划的。
2. **端口和数据目录由桌面显式传入，不靠 daemon 自己的 `cfg!`。**
   - 新增启动参数：`--orchestrator-port <u16>`、`--orchestrator-bind-mode <auto|loopback|all>`，以及开关 `--orchestrator-host`（S8）。
   - 理由：`ORCHESTRATOR_FIXED_PORT` 和 `APP_DIR_NAME` 都取决于**编译者**的 `debug_assertions`。dev 桌面配 release daemon（`CCPANES_TERMINAL_DAEMON_BIN`，`terminal_daemon_lifecycle.rs:14`、`:370–375`）时，两边会对不上。CLAUDE.md:349 记录过 dev / release 串台无法自察的事故。
   - daemon 把实际生效的端口写进 `/api/daemon/status`，供桌面核对。
3. **绑定地址复用 `decide_bind`**（搬到 core）：
   - 工作空间信号 daemon 已经能拿到；
   - launch-history 信号经 follower DB 只读获取；
   - 拿不到时按原逻辑 fail-open 到 `0.0.0.0`（`OS/lifecycle.rs:107–119`）。
4. **重试**沿用 1/2/4/8 秒、5 次（`OS/lifecycle.rs:239–240`）。5 次都失败时：**释放租约**，状态里报 `bindFailed`，让桌面回退当宿主（§3.3）。
5. **`/api/health` 的身份字段**：
   - 编排监听上必须报 `service: "cc-panes-orchestrator"`，`pid` = daemon pid，`startedAt` = **本次取得宿主身份的时刻**（不是 daemon 进程的启动时刻）。
   - daemon 私有监听继续报 `cc-panes-daemon`（`server.rs:817–824`）。
   - 这样 `health_matches_manifest` 和 ctl 都不用改。

### 3.3 宿主选举与交接协议

**选举**（推荐规则，Q4）：

- daemon **有资格当宿主**，要同时满足 5 条：
  - 以 `--orchestrator-host` 启动；
  - 不在 WSL 里（`running_under_wsl`，`main.rs:172–179`）；
  - 数据目录不在 drvfs；
  - DB 的 schema 版本落在自己支持的窗口内（§5.4）；
  - 开关不是 `desktop`。
- 有 route-B 感知的桌面在线时：
  - daemon 有资格、且 `daemon.orchestratorProtocol >= desktop.orchestratorProtocol` → daemon 当宿主；
  - 否则桌面当宿主，daemon 让出。
- 有不感知 route B 的旧桌面在线时：daemon 让出（§3.4）。
- 没有桌面时：daemon 有资格就当宿主。
- **租约是唯一裁决。** 端口跟着租约走，选举只决定「谁去申请」。

**交接 X → Y**（每次换宿主都走这一套，包括桌面 ↔ daemon，以及 daemon 换代）：

1. Y 发起（经 control WS 或 daemon 私有 API 的 `POST /api/orchestrator/handover`）。
2. X **停止接新的启动**：
   - 启动类工具返回可重试错误 `ORCHESTRATOR_HANDOVER`；
   - 驱动器停止 claim。
3. X **排空在途启动**：
   - 上限是 `CREATE_LAUNCH_DEADLINE` 50 秒（`OS/session/launch_prompt.rs:12`）加余量；
   - 用的是现成的「请求随 graceful shutdown 排空」语义（`OS/dispatch_retry.rs:54–56` 注释，`OS/lifecycle.rs:755`）。
4. X 依次：关监听（axum graceful），`retire` manifest（保留 token），**以 clean 标记释放租约**。
5. Y 申请租约（epoch + 1）→ 从 manifest 读回 token（同 `OS.rs:441–452`）→ 绑端口（带重试）→ 发布 manifest（自己的 pid / startedAt）→ 启动驱动器：
   - 只有租约是从 clean 状态拿到的，才用 `RecoveryMode::ExclusiveStartup`；
   - 否则用 `Shared`（`cc-panes-core/src/services/workflow_service.rs:87–96`）。
6. **顺序不可颠倒：先排空，再放端口。** 如果 X 先放端口，Y（或旧桌面）会以 `ExclusiveStartup` 起驱动器。这时 X 那次已写回执、尚无会话的启动会被判失败（3.1b 第三轮第 1 条的回执路径），或者在 V50 语义下被释放后重派。

交接期间不可避免的损失，今天桌面重启时同样存在：
- MCP streamable-http 的会话是进程内的 `LocalSessionManager`（`OS/transport/router.rs:53–61`），CLI 端会重新 initialize；
- cli-hook 超时只有 750 毫秒（`cc-panes-cli-hook/src/common/http.rs:59–65`），这期间的 hook 会丢失；
- 进程内的 report / directive 队列（`OS/context.rs:104–114`）和权限 held 表会丢失。

### 3.4 旧桌面已经占着端口，或者旧桌面后启动

- **新 daemon 启动时，旧桌面正占着 47821。**
  - daemon 先看 manifest：`lifecycle == ready` 且身份探活通过，说明别人是宿主。
  - 这时它**不去抢**，不申请租约，也不绑端口（旧桌面不认识租约）。
  - 只有 manifest 是 `stopped`，或者 pid 已死、探活不通，并且没有不感知 route B 的桌面连着 control WS，才开始申请。
- **新 daemon 已是宿主，旧桌面后启动**（降级，或者 daemon 跨版本存活）：
  - 旧桌面绑不上端口：5 次共约 15 秒后进入 Failed（`OS/lifecycle.rs:603–627`）。
  - **它的驱动器不会启动**，因为 `spawn_workflow_driver` 在绑定成功之后（`:711` 晚于 `:603`）。所以不会出现双驱动器。
  - daemon 在 control WS 上看到 `kind=desktop` 的连接（`server.rs:1833`），如果在 T（推荐 5 秒）内没收到 `uiProviderHello`，就判为旧桌面，执行让出（§3.3 第 2–4 步）。
  - 如果排空超过旧桌面的重试窗口，旧桌面会停在 Failed，需要用户重启它。§7 记作残留风险。
  - 旧桌面的 `healthy_orchestrator_info` 读的是 manifest。daemon 当宿主时，旧桌面新建的会话会注入 daemon 的端口和 token。这能正常工作，只是 UI 工具会返回「桌面未运行」。
- **旧桌面关掉了 daemon 模式**（`daemon_enabled=false`）：它不连 control WS，daemon 察觉不到。这是残留风险（§7 第 7 行）。

### 3.5 token 和 manifest 怎么迁

- **会话 token**：新宿主一律从 manifest 读回（`orchestrator_manifest::read_endpoint`），不自己生成。只有 manifest 不存在时才生成。
- **桥 token**：每次取得宿主身份时新生成，写进 manifest。cc-panes-web 每个请求都重读 manifest（`cc-panes-web/src/routes/acp.rs:96–106`），所以自动跟上。
- **轮换**：`rotate_token`（`OS.rs:528–541`）只改本进程内存。宿主换成 daemon 后，桌面设置页的「更换令牌」必须改成请求宿主执行（S12）。否则桌面改了 manifest 文件，daemon 内存里仍是旧值，新会话会拿到错的 token。
- **manifest 退役**：`retire` 比对 pid / startedAt（`orchestrator_manifest_lifecycle.rs:59–63`）。桌面退出时不会误退役 daemon 发布的 manifest，这一条现有行为天然成立。
- **manifest 文件锁**：Unix 用 `flock`，Windows 用 `share_mode(0)` 独占打开（`orchestrator_manifest_lifecycle.rs:12–38`）。daemon 和桌面共用同一把，不用改。

### 3.6 端口冲突、dev 与 release

- **dev 和 release**：数据目录、manifest、端口一一对应（`orchestrator_manifest.rs:15–24`），每套各有自己的 daemon（daemon manifest 在 `{data_dir}/runtime/`，`terminal_daemon_lifecycle.rs:45`）。只要按 §3.2 第 2 条显式传参，就不会串台。
- **同类型重复实例**：被 single-instance 插件拦住（`lib.rs:2207–2210`）。
- **第三方占端口**：和今天一样报错，引导使用逃生阀。逃生阀必须由桌面经 `--orchestrator-port` 传给 daemon。daemon 跨桌面重启存活，不能靠继承环境变量：`start_daemon_process` 不清环境，但也只在拉起那一刻继承（`terminal_daemon_lifecycle.rs:301–345`）。
- **不要把 bind 当互斥锁。**
  - 绑 `0.0.0.0` 和绑 `127.0.0.1` 同一端口会不会冲突，在不同 OS 上语义不同。Windows 上，未设 `SO_EXCLUSIVEADDRUSE` 时，「通配 + 具体地址」的组合**是否被拒需要实测**。现有 Windows 绑定代码没有设这个选项（`OS/lifecycle.rs:191–203`）。
  - 所以排他性只由租约保证，端口冲突只是辅助信号。

### 3.7 与 daemon 换代的交互（`terminal_daemon_lifecycle.rs:186`）

- **现有换代守卫**：
  - 有活会话就推迟（`terminal_daemon_lifecycle.rs:186–193`）；
  - 有其他桌面连着就推迟（`:194–203`）；
  - 换代流程是 shutdown → 最多等 5 秒退出 → 拉起新进程（`:219–244`、`:248–258`）。
  - CLAUDE.md:345 记录过 daemon 带着 22 个会话存活 23 小时的情况。
- **路线 B 的直接后果：编排代码的升级被 PTY 的寿命冻结。** 只要有会话活着，旧 daemon 里的编排逻辑就一直在线。这是 Q1 / Q4 的来源。
  - 推荐的「协议更新者当宿主」规则（§3.3）让新桌面在线时接管编排，缓解冻结。
  - 桌面退出后，旧 daemon 在 schema 窗口内恢复宿主身份，跑的是旧代码。可用性不低于今天：今天桌面一退出就没有编排。
- **新增的换代守卫输入**：
  - `/api/daemon/status` 增加可缺失字段 `orchestrator: { host: bool, inflightLaunches: u32, leaseEpoch }`（遵守 CLAUDE.md:355）；
  - `decide_daemon_upgrade`（`:166–217`）在 `inflightLaunches > 0` 时推迟。
- **shutdown 的顺序**：现在的 `/api/daemon/shutdown` 立即 `request_shutdown`（`server.rs:834–841`）。宿主 daemon 的关停必须先走 §3.3 的排空和退役，而桌面的 `wait_for_daemon_exit` 只等 5 秒（`terminal_daemon_lifecycle.rs:237`）。所以桌面换代前要先调 handover（把宿主收回桌面或置空），再 shutdown。
- **self-check 被取代退出**（`cc-panes-daemon/src/self_check.rs:75–127`）这条路径也必须先释放租约，再退出。

### 3.8 WSL

- daemon 可以跑在 WSL 里（例如在 WSL 里直连 cc-panes-web 的场景）。这时它会把 Windows 数据目录翻译成 `/mnt/c/...`（`main.rs:136–150`、`:152–170`）。
- 规则：**WSL 里的 daemon 永远不当编排宿主，也不打开 data.db。**
  - mirrored 网络下，WSL 的 `127.0.0.1` 直达宿主（`OS/lifecycle.rs:21–23` 的注释），WSL daemon 绑 47821 会和 Windows 侧的宿主撞端口；
  - drvfs 上的 WAL 不安全（§5.4）。
- WSL 里的 CLI 会话照旧经 Windows 宿主 IP 回连（`wsl_codex.rs:681`）。宿主（Windows 原生 daemon）的绑定地址按 §3.2 第 3 条决定。

---

## 4. 桌面作为 UI 提供者

### 4.1 注册与能力声明

现有 control WS 的形态：
- URL 是 `ws://{addr}/ws/control?token=&kind=desktop&instanceId=`（`cc-panes-core/src/services/daemon_client.rs:288–296`）；
- daemon 按 `kind == desktop` 计数（`server.rs:1833`、`:1894`）；
- 入站消息是 tag 枚举，未知类型被 `#[serde(other)] Unknown` 静默忽略（`server.rs:1870–1885`、`:1966–1968`）。所以**新版桌面给旧 daemon 发新消息是安全的**；
- 桌面侧有指数退避重连（1–60 秒，`src-tauri/src/services/terminal_daemon_control_link.rs:17–18`、`:240–330`），每次连上都会重发全量状态（`:278–325`）。

新增上行消息 `uiProviderHello`。每次连上都发，与 hidden 列表同一时机：

```json
{"type":"uiProviderHello","protocol":1,"instanceId":"app-…",
 "capabilities":["ui_provider_v1","ui_call_handshake_v1","workflow_lease_v1","orchestrator_event_v1"],
 "orchestratorProtocol":1,"appVersion":"0.13.x",
 "bridgeEndpoint":{"url":"http://127.0.0.1:<rand>","token":"…"}}
```

- `ui_provider_v1`：桌面能执行 §4.2 的 `uiCall`。
- `ui_call_handshake_v1`：桌面遵守 §4.2 的执行握手（收到 `uiGo` 才执行）。daemon 在 welcome 里也声明它；双方都声明才转发 `uiCall`。
- `workflow_lease_v1`：桌面认识 W1 租约，所以不会在没有租约时自己驱动，也会把编排写入交给宿主（§5.5）。**daemon 只在所有在线桌面都声明了它的情况下才驱动**（docs/121 §4.5 W6）。
- `bridgeEndpoint`：可选，见 §4.6。

daemon 的应答是下行消息 `uiProviderWelcome {accepted, primary, host: "daemon"|"desktop"|"none", leaseEpoch}`。daemon 的 `/api/daemon/status` 增加可缺失字段 `capabilities: ["orchestrator_host_v1", …]`。桌面侧的 `TerminalDaemonClient` 状态结构已经按 `Option` 解析新字段（`daemon_client.rs:56–61`），照这个做法即可。

### 4.2 UI 工具转发协议

**接入点**：daemon 的 MCP handler 在 `call_tool` 这个唯一拦截点（对应今天的 `OS/mcp/handler.rs:10–27`）按工具名查 §2.2 (b) 表：
- **是 (b) 工具**：
  - 有 primary 提供者就转发；
  - 没有就返回 `isError: true`，文本是 JSON `{"code":"DESKTOP_NOT_RUNNING","retryable":true,"tool":"…"}`。
- **`tools/list` 不变。** (b) 工具照常列出，schema 与 golden 逐字节一致。客户端会缓存工具列表，而且 golden 是契约（docs/121 §5）。

**帧格式**（daemon ↔ 桌面，走同一条 control WS）：

| 方向 | 消息 | 字段 |
|---|---|---|
| D→W | `uiCall` | `callId`、`tool`、`surface`（core/full）、`args`（原样 JSON）、`callerLaunchId`（取自 MCP URL 的 `launchId`，`OS.rs:393–404`）、`deadlineMs`（接单窗口） |
| W→D | `uiAccept` | `callId`：桌面收到 `uiCall`，**尚未执行任何东西** |
| D→W | `uiGo` | `callId`、`deadlineMs`（执行预算）：调用仍在途且在窗口内，daemon 已标成执行中；桌面**只有**收到它才执行 |
| W→D | `uiResult` | `callId`、`ok`、`text`（工具原始返回字符串）或 `error` |
| D→W | `uiCancel` | `callId`、`reason`（`timeout` / `clientCancelled` / `hostChanged`） |
| W→D | `uiBusy` | `callId`：桌面拒绝（前端未就绪等），daemon 立即按 `DESKTOP_NOT_READY` 返回 |

**桌面侧执行**：桌面保留一个**只挂 (b) 工具**的进程内 `McpToolHandler`，State 用现有的 Tauri 端口实现。`uiCall` 直接调用对应的 `#[tool]` 方法，返回字符串原样回传。这样转发前后的工具行为逐字节相同，也不需要在 daemon 里重写 UI 逻辑。

**执行握手**（能力 `ui_call_handshake_v1`，hello 与 welcome 双方都声明才生效；见 §8.2「S8 前置修复：出队后超时竞态」）：
- `uiCall` → 桌面回 `uiAccept` → daemon 在判超时的同一把锁里决定：仍在途、属于该连接、窗口未过 → 标成执行中、回 `uiGo`；否则回 `uiCancel`（已撤销的调用在撤销时就已发过）。
- 桌面只在收到 `uiGo` 后执行。所以 daemon 一旦报了 `UI_CALL_TIMEOUT`，该调用就再也拿不到 `uiGo`，与传输耽搁多久无关。
- 兼容：daemon 拒绝没声明握手的桌面（`accepted = false`）；桌面在 welcome 没声明握手时对每个 `uiCall` 立刻回 `uiBusy`。双方都不会等对方永远不会发的帧。

**超时**：
- `deadline` 由 daemon 按工具设定，取「工具现有前端超时 + 2 秒」。它既是接单窗口（`uiCall.deadlineMs` 写出时的剩余部分），也是执行预算（`uiGo.deadlineMs` 整段）；
- 窗口内没放行 → `uiCancel{timeout}`，返回 `UI_CALL_TIMEOUT`（**确定没执行**）。窗口不加宽限；
- 放行后 `执行预算 + 2s` 内没结果 → `uiCancel{timeout}`，返回 `UI_CALL_EXECUTION_TIMEOUT`（**可能已执行**）。桌面执行到期自行放弃，也回这个码；
- `isError` 文本带 `mayHaveExecuted`（`UiError::never_executed` 的取反），调用方据此决定能否重试；
- 迟到的 `uiResult` 直接丢弃，语义同 `deliver_frontend_reply`：没有 pending 就丢（`OS/ports.rs:56–68`）。

**取消**：rmcp 收到 MCP 客户端的取消通知后只设置请求令牌。转发 handler 监听该令牌并丢弃转发 future，daemon 的 drop guard 对已发出的调用发送 `uiCancel {clientCancelled}`。若桌面此时接单，注册表在放行前也会检查同一令牌。桌面能中止的就中止（前端往返），不能中止的执行完就丢弃结果。

**幂等**：`uiCall` **不自动重试**。连接在调用中途断开时返回 `DESKTOP_DISCONNECTED`，文本注明「结果未知」，因为 `browser_click` 之类的操作不幂等。

**通道**：现在的 control 下行是对所有订阅者的广播，满了就丢（`cc-panes-daemon/src/ws_emitter.rs:22`、`:57`、`:259–264`、`:405–417`）。`uiCall` 不能走这条通道，**每条连接要另开一条有界、可靠的定向队列**（满了就返回 `DESKTOP_BUSY`，不丢消息）。

### 4.3 多窗口与多实例

- **多窗口**（main、ccchan、通知弹窗……）是桌面进程内部的事。转发只到「桌面进程」这一层，到桌面之后仍由现有的 `emit_to(MAIN_WINDOW)` 等路由（`OS/ports.rs:46`）。
- **多实例**：
  - 同构建类型的第二个桌面被 single-instance 拦住（`lib.rs:2207`）；
  - dev 和 release 各连各的 daemon；
  - 但 `desktopClientCount > 1` 确实出现过（docs/61 事故，`server.rs:212–216` 的注释）。
- **规则**：
  - primary = 最近一次发送 hello 的 route-B 感知桌面；
  - primary 断开后，按 hello 时间顺延到下一个；
  - 在途的 `uiCall` 以 `DESKTOP_DISCONNECTED` 结束，不迁移到别的实例；
  - cc-panes-web 之类非 desktop kind 的连接不参与。
- **AI 面板注册表**（`OS/context.rs:116`）属于 primary 桌面进程。primary 切换后，面板状态以新 primary 为准。这是可接受的降级，因为面板本来就是进程内生命周期（`:115` 的注释）。

### 4.4 下行事件（`orchestratorEvent`）

- **问题**：daemon 的 `WsEmitter::emit` 会丢掉所有不带 `sessionId` 的事件（`ws_emitter.rs:426–428`），所以 `workflow-changed`、TaskBinding 变更、pipe 事件、`history-updated`、`plan-recorded` 都过不去。
- **做法**：
  - 新增控制消息类型 `{"type":"orchestratorEvent","event":"…","payload":…}`；
  - 宿主侧给 `TaskBindingService`、`PipeEventService`、驱动器的 `EventEmitter`（`cc-panes-core/src/services/workflow_driver.rs:57–63`）、`OrchestratorUi::emit_json` 装一个 `ControlEventEmitter`；
  - 桌面 control link 收到后，用**原事件名、原 payload 字节**调用 `app.emit`。前端不需要改。
- **通道**：走广播通道，可以丢。每类事件都有「重连拉快照」兜底（§4.5），这与 `ws_emitter.rs:410–413` 注释里的既有约定一致。

### 4.5 重连与快照同步

- **现成模式**：control 不重放，桌面连上后拉一次 `/api/sessions/identity` 补齐（`cc-panes-daemon/src/identity_routes.rs:9–21`；桌面侧 `replay_identity_events` 在 `terminal_daemon_control_link.rs:278`）。
- **照做**：daemon 私有 API 增加 `GET /api/orchestrator/snapshot`，返回：
  - 宿主状态（host / epoch / port / lifecycle）；
  - 活跃工作流的 `{id, updatedAt}`；
  - **待播报的启动**（launch outbox，§6.3）；
  - 待投递的通知摘要（Q5）。
- **桌面在 `uiProviderWelcome` 之后拉一次快照**：
  - 对每个工作流发一次本地 `workflow-changed`，前端照常重新查询；
  - 对 outbox 逐条走 `orchestrator-launch-task` 的现有监听。前端按 `sessionId` 去重（`web/hooks/useOrchestratorListener.ts:39–49`），重复播报是幂等的。

### 4.6 桥子路由（`/acp`、`/mesh`、`/automations`、`/provider-export`）

- 这 4 个子路由是 (c)，背后的服务短期不会进 core，而且 `/acp` 含 WebSocket 推流（`acp_bridge_routes.rs:5`、`:16`）。在 control WS 上隧道化代价太高。
- **推荐（Q7）**：
  - 桌面另起一个 **loopback 私有监听**（随机端口 + 独立 token），把这 4 个子路由原样挂在上面；
  - 地址经 `uiProviderHello.bridgeEndpoint` 上报；
  - daemon 编排监听上的这 4 个前缀做**反向代理**，桥 token 校验仍由子路由自己的 `BridgeCredentials` 完成（`OS/transport/router.rs:26–33`）；
  - 桌面不在时返回 503 + `HOST_UNAVAILABLE`。这与 cc-panes-web 今天在桌面关闭时看到的结果一致（`cc-panes-web/src/routes/acp.rs:113–115`）。
- **`/api/heavy-jobs`** 没有 `AppHandle`，属于搬迁项：
  - S14 之前同样反代给桌面；
  - 桌面不在时透传关闭，对应现有的 `DisabledHeavyJobEnvironment` 替身语义（`OS/lifecycle.rs:809–819`）。

---

## 5. 状态归属（W1 / W2）

### 5.1 现状：谁在写编排表

| 写者 | 写什么 | 位置 |
|---|---|---|
| 桌面编排（MCP / REST / 驱动器） | `task_bindings`、`workflow_*` | `OS/collaboration/*`、`cc-panes-core/src/services/workflow_driver.rs` |
| 桌面 Tauri 命令（UI） | `task_bindings` 的增删改；批准工作流阶段 | `src-tauri/src/commands/task_binding_commands.rs:8–90`；`src-tauri/src/commands/workflow_commands.rs:16–23` |
| 桌面 PTY 退出监听 | `task_bindings.status/exit_code` | `lib.rs:751–790` |
| **cc-panes-web** | `task_bindings` 的增删改 | `cc-panes-web/src/routes/mod.rs:862–886`，持有自己的 `TaskBindingService`（`cc-panes-web/src/main.rs:406`） |

两个关键事实：
- `TaskBindingService` 靠**进程内** `update_lock` 保证「读旧值 + 写新值」的原子性（`task_binding_service.rs:22`、`:238–253`）。跨进程时，这个保证今天就已经不成立，因为 web 是第二个写者。
- `Database::new` **总是跑迁移**（`cc-panes-core/src/repository/db.rs:1396–1437`，`run_migrations` 在 `:1534`）。cc-panes-web 用的就是它（`cc-panes-web/src/main.rs:390–393`），所以 docs/121 所说的「迁移由桌面独占」今天在 web 上就不成立。

### 5.2 租约表（W1）

由桌面的 V53 迁移创建（S1 已落地，见 §8.2）。本文初稿写的是 V52，但 V52 在基线上已被工作台（docs/118）占用，顺延为 V53。

```sql
CREATE TABLE IF NOT EXISTS orchestration_leases (
  name           TEXT PRIMARY KEY,          -- 固定 'orchestration'
  owner_id       TEXT,                      -- app_instance_id / daemon 进程标识，NULL = 无主
  owner_kind     TEXT,                      -- 'desktop' | 'daemon'
  pid            INTEGER,
  started_at     INTEGER,                   -- 该持有者取得宿主身份的时刻（= manifest startedAt）
  heartbeat_at   TEXT NOT NULL,             -- RFC3339，同机同时钟
  epoch          INTEGER NOT NULL DEFAULT 0,-- 每次易主 +1，fencing token
  protocol       INTEGER NOT NULL DEFAULT 0,-- orchestratorProtocol
  released_clean INTEGER NOT NULL DEFAULT 0 -- 持有者按 §3.3 排空后释放 = 1
);
```

- **申请**：单条 `UPDATE … SET owner_id=?, epoch=epoch+1, heartbeat_at=now, released_clean=0 WHERE name='orchestration' AND (owner_id IS NULL OR heartbeat_at < now-30s OR owner_id=?) RETURNING epoch, <旧 released_clean>`。
  - 心跳 10 秒，30 秒算过期（docs/121 §4.5 W1）。
  - 同一持有者重复申请算续期，epoch 不变。
- **释放**：`SET owner_id=NULL, released_clean=1 WHERE owner_id=? AND epoch=?`。
- **fencing**：
  - 驱动器的 claim / 续期 / 结算 / `bind_receipt` SQL 增加条件 `AND EXISTS (SELECT 1 FROM orchestration_leases WHERE name='orchestration' AND epoch=? AND owner_id=?)`。
  - 这和 3.1b 的世代 CAS 放在同一条语句里（`workflow_service.rs:317`、`:410–432`、`:435`）。
  - 租约一旦易主，旧持有者的写入就全部落空（影响 0 行），走现有的「结算落空不唤醒、等恢复」路径（docs/121 §4.1l 第 3 条）。
- **`ExclusiveStartup` 的使用条件**：只有申请时读到的旧 `released_clean = 1`，才允许以 `RecoveryMode::ExclusiveStartup` 起驱动器（语义见 `workflow_service.rs:87–96`）。租约是过期接管的，一律用 `Shared`。这替代了今天「桌面单实例即独占」的假设（`OS/workflow_tools.rs:430–437` 的注释）。

### 5.3 谁跑迁移

- **只有桌面跑迁移，daemon 永远不跑。** 这保持 docs/121 §4.1l 的约定。
- **cc-panes-web 改用 follower 打开**（S2b）。web 和桌面同版本发布，不需要自己迁移。DB 比 web 旧时，web 降级为只读并提示「先启动桌面完成升级」。S2 审阅后曾推迟到 S10（web 的文件 / 进程副作用和 DB 写入混在一起，做不到原子；见文末「S2 记录」）。**S2b 已落地随附部分**：随附 web 不迁移、旧库只读降级、写路由 deny-by-default；仓储仍用一条不迁移的普通连接、写入门控，逐个仓储改 follower 句柄留给 S10。见 §8.2「S2b 记录」。

### 5.4 daemon 作为 follower 打开 data.db（W2）

- **新增 `Database::open_follower(path, window: RangeInclusive<i64>)`**：
  - 设置 WAL、`busy_timeout`、外键这些连接参数，与 `Database::new` 相同（`db.rs:1411–1430`）；
  - **不建 `schema_migrations`，不跑迁移**；
  - 读 `MAX(version)`（`db.rs:1640–1652`），不在窗口内就返回 `SchemaOutOfWindow`。
- **窗口**：
  - 下限 = daemon 依赖的最老版本（route B 需要 V53 租约表）；
  - 上限 = daemon 编译时 `MIGRATIONS` 的最大版本。
  - DB 比 daemon 新（新桌面迁过了、旧 daemon 因活会话没换代）时，daemon 不当宿主，按 §3.3 让出。
  - 窗口每次开机检查一次，每次申请租约前再检查一次。
- **drvfs**：跑在 WSL 里、数据目录在 `/mnt/<盘符>/` 下时直接拒绝（§3.8）。WAL 依赖共享内存，在 drvfs 上不安全（docs/121 §4.5 W2）。
- **写入（S2 实现时补充）**：follower 只能经 `Database::follower_write_tx` 写库：`BEGIN IMMEDIATE` 后在事务内重查窗口，不在窗口内就回滚并返回 `DB_SCHEMA_OUT_OF_WINDOW`；读写句柄平时是 `query_only`。S8 的 daemon 所有写入都必须走它。实际行为（不改 `journal_mode`、库旧于窗口默认报错、新于窗口只读打开）见文末「S2 记录」。
- **follower 打不开时**：(a) 类工具无法运行，daemon 不当宿主。端口要么留给桌面，要么没人监听（与今天桌面不在时相同）。

### 5.5 写者独占

- **规则**：编排表（`workflows`、`workflow_stages`、`workflow_tasks`、`task_bindings`）**只由宿主写**。
- **非宿主进程的写入改为请求宿主**：
  - 桌面的 `task_binding_commands.rs` 和 `workflow_commands.rs`，在宿主是 daemon 时，改调宿主的私有 API（S10）。桌面的「重试」已经是 HTTP，见 `OS/dispatch_retry.rs:45–70`。
  - cc-panes-web 的 `/api/task-bindings*` 改为代理到宿主（S10）。
  - PTY 退出回写在 daemon 当宿主时，由 daemon 本地完成（§6.4）。桌面的 `lib.rs:2817–2860` 监听要关掉，否则会出现第二个写者。
- **兜底（S3，独立于宿主迁移）**：把 `update_lock` 保护的「读旧值 + 写新值」改成 SQLite 事务（`BEGIN IMMEDIATE`）或条件 UPDATE。这样即使出现第二个写者（今天的 web、兼容期的旧桌面），也不会丢更新、不会重复通知 leader。
- **混合 V50 / V51 写者**：V50 及更早的二进制不认识 `claim_generation` / `receipt_binding_id`，会无条件结算、按整行写进度（docs/121 §4.1l 第三轮第 6 条）。只靠 CAS 兜不住，所以：
  - daemon 只在所有在线桌面都声明了 `workflow_lease_v1` 时才驱动（§4.1）；
  - 有旧桌面连着就让出，**并且在它断开之前不再申请租约**；
  - 降级到 V50 之前，必须先停掉 daemon 宿主（§7、§10）。

### 5.5a S3 记录（TaskBinding 读改写跨进程安全）

> 分支 `feat/rb-s3-binding-xproc`，基于 `dev/v0.13.10` @ `7770d81f`，后来合入了 `374cdd09`（S5）。只改了 core 的 repo / service 层：没有迁移，没有改调用方，src-tauri 和 cc-panes-web 的代码都没动。后来又合入 `c641013f`（S6 第一片）和 S7（#255）。本节写的是 Codex 第三轮审阅修订之后的状态。

**做法：一个 `BEGIN IMMEDIATE` 事务包住整段读改写。**
- 新增 `TaskBindingRepository::write_tx`（`cc-panes-core/src/repository/task_binding_write_tx.rs`）。闭包里只能用 `BindingTx` 上的方法，它们都跑在同一个事务里：读（`get`、`find_by_session_id`、`find_leader_by_plan`、`find_worker_for_registration`、`find_workers_of`），写（`insert`、`update_with_result_reset`、`update_if_unchanged`、`delete`、`delete_cascade`）。写锁在第一次读之前就已拿到，所以另一个进程的写者必须等这边提交，它随后读到的是已提交的行。
- 服务里所有会发事件的写入都走 `write_and_publish`，事务也都由它来开：`create`、`update`、`update_returning_previous_status`、`update_returning_previous_report_revision`、`update_patch`、`append_metadata_array_item`、`record_terminal_exit`、`delete`、`delete_cascade`、`register_plan_leader`、`register_plan_worker`、`reconcile_plan_collaboration`。
  - 每个方法都在同一个事务里完成「读旧值 → 决策 → 写 → 读回本次写入的行」。
  - 返回值和事件 payload 用的都是事务内读回的那一行。
- `register_plan_worker` 在事务内解析 leader。并发的 `delete_cascade` 只有两种结果：要么先删掉 leader，注册失败；要么连新 worker 一起删掉。不会留下孤儿 worker（`parent_id` 没有外键）。
- 注册 worker 时，session / resume id 先 trim 再查找和写入，`" pty-2 "` 不会再建出第二行。
- `delete_cascade` 原来用 deferred 事务，现在也走 `write_tx`（IMMEDIATE）。在它等锁期间别人提交的子行，也会一起删掉。
- reconcile 仍先在事务外读一次、算出要改什么，但写入改成条件 UPDATE（`update_if_unchanged`）：
  - 条件是 `session_id IS <读到的值> AND report_revision = <读到的值>`；改 waiting 时再加 `AND status = 'running'`。
  - 读到之后 worker 被重新注册（新 session，revision 也随之 +1），或者别的写者写进了结果，这一行就不会被改成 waiting，也不会被回写成旧会话的 pane / tab。
  - 没有任何要改的时候不开写事务。
- report revision 的自增本来就在 SQL 里（`report_revision + CASE …`），DB 层不会丢增量。S3 修的是它周围的读：旧 revision 和返回的行现在来自同一个事务，跨进程不会再出现「两边都看到 0→1、都去通知 leader」。

**发布顺序与回调（`cc-panes-core/src/services/task_binding_publish.rs`）。**
- `write_and_publish` 的步骤：
  1. 拿到进程内锁 `publish_order`；
  2. 开事务并提交；
  3. 仍持锁，把这次产生的事件和观察者调用追加进 outbox；
  4. 放锁；
  5. 排空 outbox。
- 这样 outbox 的顺序就是本进程的提交顺序。update 先提交、delete 后提交时，前端一定先收到 update、再收到 delete，不会被一个过期的 update「复活」。
- 回调（emitter、终端观察者、未上报退出观察者）在排空时执行，**不持有任何服务锁**。同一时刻只有一个线程在排空，按 FIFO 顺序。
- 回调里同步写回服务（比如终端观察者里调 `update_patch`）不会死锁：内层写入照常提交，它的发布追加到 outbox，由同一轮排空在当前回调结束后发出，仍按提交顺序。代价是内层调用返回时，它自己的发布还没发出去。
- 每个回调单独包在 `catch_unwind` 里（未上报退出观察者是逐个包的）。panic 只记一条 error 日志，排空照常继续：
  - 别的写者排在后面的发布不会滞留，不需要等第三次写入才发出，服务被丢弃时也不会因此丢失；
  - 正在排空的写者照常返回自己已提交的结果，不会因为替别人发布时回调 panic 而 unwind。例如 `worker_report_requests.rs` 仍能拿到返回值、安排 leader 上报。
- panic 之后的收尾本身也可能 unwind，所以另有两道防护：
  - **payload 析构**：payload 的析构函数可能再次 panic。payload 放在自己的 `catch_unwind` 里析构，若再产生第二个 payload，就 `mem::forget` 掉。日志只写固定文案，外加 `&str` / `String` 的 downcast，不对 payload 做别的操作。
  - **兜底 `DrainGuard`**：如果排空循环仍以某种方式 unwind，RAII 守卫会把 `draining` 复位。这样下一个写者会把积压的发布按原顺序全部发出，包括更早入队的，而不是看到 `draining == true` 就直接返回、让它们永久滞留。
- `publish_order` 只管发布顺序，不承担读改写的正确性；后者由 SQL 事务保证，跨进程同样成立。

**SQLITE_BUSY 的处理。**
- 用了 `BEGIN IMMEDIATE`，再加上 WAL，竞争只会出现在 `BEGIN` 这一步。事务内的语句已经持有写锁，所以闭包只执行一次，不会重放。
- `BEGIN` 只靠连接的 `busy_timeout` 等待（5 秒，由 `Database::new` 设置，S3 没改），**不额外重试**。最坏情况和 S3 之前一次普通写入相同：等 5 秒后返回 `database is locked`，什么都没写。第一版的「再重试 2 次」在审阅后去掉了，因为最坏可能在 tokio worker 上持有连接互斥锁约 15 秒。
- `record_terminal_exit` 先做一次不加锁的读。终端没有对应的绑定（大多数情况）时直接返回，不碰写锁。
- `Database::new_fallback`（内存库）没有设 `busy_timeout`，但它只有一个连接，不存在竞争。

**单进程行为保持不变**（`task_binding_rmw_tests.rs` 的特征测试先在旧代码上写好并通过，提交 `27668044`）。下面几处有细微差别：
- `update` 和 `update_returning_*` 现在先校验请求，再开事务。校验失败时与原来一样：返回错误、不写库、不发事件，只是不再先读一次旧值。
- 发布改为「提交 → 入队 → 放锁后排空」。单线程调用的顺序和时机与原来相同；只有回调里嵌套写入时，内层调用会在自己的事件发出前返回（见上）。
- `register_plan_worker`、`create`、`delete`、reconcile 原来连进程内的锁都没加，现在都在事务里、按顺序发布。同一 session 并发注册不会再建出两行。
- 原来的 `update` 写完之后再另读一次行，跨进程时可能读到别人的写入。现在返回的一定是本次写入的那一行。

**测试：**
- `task_binding_xproc_tests.rs`：两个 `TaskBindingService` 各自用 `Database::new` 打开同一个临时文件，即两条连接、两把 `publish_order`，等同于两个进程。
  - 每个用例先跑一轮确定性阶段：第三条连接持写锁 300 ms，两边的调用都排在锁后，然后放锁。之后再跑多轮 barrier 竞速。
  - 覆盖的场景：status 跃迁只被观察到一次；report revision 并发时 `(prev, new)` 恰为连续的 `(k, k+1)`；相同结果只有一个调用看到 revision 变化；未上报退出只通知一次；metadata 追加和 merge-patch 不丢。
  - 这 4 个用例在旧实现上全部失败。
- `task_binding_race_tests.rs`：审阅修订的回归测试。交错由仅测试可见的钩子确定性地制造：事务前（`BeforeTx`）、提交后（`AfterCommit`）、等 `publish_order` 时（`OrderContended`）。不靠 sleep，只有 `delete_cascade` 那一条例外（见下表）。
- 以上用例都连续跑过 10 遍，全部通过。

**变异检查（第一轮）：**

| # | 变异 | 结果 |
|---|---|---|
| M1 | `update_returning_previous_status` 的旧值改在事务外读 | 被杀（status 跃迁用例） |
| M2 | `update_returning_previous_report_revision` 的旧值改在事务外读 | 被杀（revision 用例） |
| M3 | `BEGIN IMMEDIATE` 改成 `DEFERRED` | 被杀（4 个跨进程用例 + busy 用例） |
| M4 | 去掉 reconcile 条件 UPDATE 的状态条件 | 被杀（第一轮的 repo 用例 + 原有 reconcile 用例） |
| M5 | revision 方法返回提交后另读的行 | 第一轮存活；审阅修订后由 R10a 杀掉 |
| M6 | `record_terminal_exit` 的查找移到事务外 | 被杀（未上报退出用例） |
| M7 | `append_metadata_array_item` 的读移到事务外 | 被杀（metadata 用例） |
| M8 | `publish_order` 换成每次一把新锁 | 第一轮存活；审阅修订后由 R4 杀掉 |

**审阅修订（Codex 第一轮）与变异检查：**

| 审阅项 | 修订 | 回归测试 | 变异 → 结果 |
|---|---|---|---|
| #1 worker 注册在事务外解析 leader，可能留下孤儿 | leader 解析移进事务 | `worker_registration_never_orphans_…`：A 的 `BeforeTx` 里由 B 提交 `delete_cascade` | R1 解析移回事务外 → 被杀 |
| #2 reconcile 的 CAS 只比 status，pane / tab 回写没有身份条件 | `update_if_unchanged`：session + revision（+ status） | `reconcile_leaves_a_worker_that_was_re_registered_meanwhile`（waiting 和 pane 两种情况）；repo 用例逐个条件验证 | R2a 不带条件 / R2b 同时去掉 session 和 revision / R2c 只去 session / R2d 只去 revision → 全部被杀（R2c、R2d 由 repo 用例杀掉；服务层用例里两个条件互为冗余，因为换 session 一定会让 revision +1） |
| #3 BUSY 时最坏卡 15 秒；没有绑定的终端退出也要拿写锁 | 去掉 BEGIN 重试；先做一次不加锁的读 | `busy_begin_waits_one_busy_timeout_…`（300 ms 超时，断言耗时 < 600 ms，有重试时至少 1050 ms）；`terminal_exit_without_a_binding_…`（写锁被占时仍立即返回） | R3a 去掉预读 → 被杀；R3b 加回 2 次重试 → 被杀 |
| #4 普通 update / delete / worker 注册绕过 `publish_order` | 所有发事件的写入都走 `write_and_publish` | `a_stale_update_is_never_published_after_a_later_delete`：A 在 `AfterCommit` 放行 B 去删除，然后等 B 报告「卡在 publish_order 上」或「已完成」。只靠 channel，没有 sleep | R4（= M8）`publish_order` 每次一把新锁 → 被杀 |
| #5 回调在持锁时执行，写回服务会死锁 | 选 (b)：outbox，回调在锁外执行，保持 FIFO | `an_observer_can_write_back_…`：终端观察者同步调 `update_patch`，30 秒 `recv_timeout` 兜底，并断言事件顺序 | R5 在持锁时排空 → 被杀（死锁，30 秒后超时） |
| #8 `delete_cascade` 用 deferred 事务 | 改走 `write_tx` | `cascade_delete_includes_a_child_committed_while_it_waited`：第三条连接持锁、插入子行，300 ms 后提交。**这一条用了 sleep**：要等 deferred 实现先完成读，才能复现窗口 | R8 `write_tx` 改成 DEFERRED → 被杀（另有 5 个用例同时失败） |
| #9 注册 worker 时用原始 session 查找、用 trim 后的值写入 | 查找和写入都用 trim 后的值（resume 同样处理） | `worker_registration_trims_the_session_…` | R9 改回原始值 → 被杀 |
| #10 M5 缺测试 | 加了仅测试可见的 `AfterCommit` 钩子 | `returned_row_and_event_are_this_writers_…`：A 提交后、返回前，由 B 提交新结果；A 的返回值和事件 payload 仍是 A 自己写入的 revision 和摘要 | R10a 返回值改为提交后另读 → 被杀；R10b 事件 payload 改为发出时另读 → 被杀 |

**审阅修订（Codex 第二轮）：**

| 审阅项 | 修订 | 回归测试 | 变异 → 结果 |
|---|---|---|---|
| 回调 panic 会让别的写者已提交的通知滞留或丢失；替别人发布时 panic 会让排空的写者 unwind（`task_binding_publish.rs` 的排空循环与 `DrainReset`） | 每个回调包 `catch_unwind(AssertUnwindSafe)`，记日志后继续排空；`DrainReset` 随之删除 | `a_panicking_callback_does_not_strand_or_unwind_other_writers`：A 的终端回调先把排空挂住，由 B 提交 `record_terminal_exit`（B 只入队就返回），然后 A 的回调 panic，B 的终端回调也 panic。断言 A 返回 `Ok`，并且不经过第三次写入，B 的 update 事件和未上报退出回调都已发出。同步只用 channel | P0 用修订前的 `task_binding_publish.rs` → 被杀；P1 `guarded` 不加 `catch_unwind` → 被杀 |

**审阅修订（Codex 第三轮）：**

| 审阅项 | 修订 | 回归测试 | 变异 → 结果 |
|---|---|---|---|
| 捕获 panic 之后，`error!` 或 payload 析构仍可能让写者在 `draining == true` 时 unwind；`DrainReset` 已删，之后所有写者都会直接返回，事件永久滞留 | (b) payload 在独立的 `catch_unwind` 里析构，第二个 payload 用 `forget` 丢掉；日志只取 `&str` / `String`。(a) 恢复 RAII 守卫 `DrainGuard` 作兜底 | `a_panic_payload_whose_drop_panics_is_contained`：A 的回调用 `panic_any` 抛出一个析构时会 panic 的 payload，期间 B 已入队；断言 A 返回 `Ok`、B 的事件都已发出。`after_a_drain_unwinds_the_next_writer_drains_the_backlog`：用仅测试可见的 `AfterDeliver` 钩子在受保护的回调之外强制 unwind，留下 A 的终端回调；断言下一个写者按顺序先发出这条积压，再发自己的事件 | Q1 payload 直接析构 → 被杀；Q2 守卫不复位 → 被杀 |
| 测试里存在不设上限的 `recv()` | 全部改为 `recv_timeout(5s)` | — | — |

未覆盖：多个未上报退出观察者里，前一个 panic 时后一个仍会执行（逐个包裹）这一点没有确定性测试。观察者存在 `HashMap` 里，执行顺序不固定。

**后续工作（审阅提出，早于 S3 就存在，本次不修）：**
- **调用方自己做的读改写，事务开得太晚**：
  - `cc-panes-core/src/services/workflow_driver.rs` 的 `finish_owned_parent`（约 :270 处 `get`、:298 处 `update`）；
  - `src-tauri/…/dispatch/dispatch.rs`（约 :439、:485）；
  - `src-tauri/…/workflow_tools.rs` 的 `merge_validated_result` / `store_validated_result`（约 :330、:349）。
  - 它们都是先 `get`、在服务外做决策，再调 `update`，事务到 `update` 才开始，读和写之间仍可能被别的写者插入。需要为这些场景增加服务方法：在 `write_and_publish` 里带条件读改写，或者用 `update_if_unchanged` 那样的 CAS。
- **只通知一次 ≠ 只投递一次**：kill 哨兵 `-1` 先触发一次上报入队，随后真实退出码到达，按 revision 把它判为过期。结果 leader 一次都没收到。去重口径要从「revision 变化」改成「对 leader 的投递是否完成」，这是 report 管线的问题，不在 binding 层。
- **在执行器上阻塞**：服务方法是同步的，持有共享连接的互斥锁时可能最多等一个 `busy_timeout`（5 秒）。从 tokio worker 上调用时，这段时间会占住一个 worker。应把调用方改为 `spawn_blocking`，或者给服务包一层异步外壳。本次只把最坏情况压回到 S3 之前的水平。

**不在 S3 范围内的写者：**
- `cc-panes-ctl/src/offline_db.rs` 离线模式自带 `UPDATE task_bindings` SQL，不走 `TaskBindingService`。
- `task_completion` 本来就是事务加 `revision` 条件 UPDATE。

### 5.6 在途启动的 fencing

**问题**：在 `bind_workflow_receipt`（`OS/dispatch/dispatch.rs:576`）和 `mark_dispatch_binding_running`（`:686`）之间，夹着真正建会话的 `launch_task`（`:635`），最长 50 秒。这期间另一个宿主看到的是「有回执、无会话」，会按 3.1b 的规则判失败（docs/121 §4.1l 第二轮第 7 条）。

**设计**（S4，建立在 V51 `claim_generation` 和 `receipt_binding_id` 之上）：
1. **回执带上宿主 epoch。** `DispatchJob` 增加 `lease_epoch`。新迁移 V54 给 `workflow_tasks` 增加 `launch_epoch INTEGER` 和 `launch_started_at TEXT`（不改 V53，理由见 §8.2），由 `bind_receipt` 在同一条 CAS 里写入。
2. **建会话前后各查一次 fence。**
   - 调 `SessionCreator::create_session` 之前确认租约 epoch 仍是自己的；
   - 建完之后再确认一次。如果租约已经丢了，就 kill 刚建出来的会话，把绑定标成 `failed: fenced`，不写 running。
   - 「建会话」这个副作用没法和 SQL 原子化，只能用「前检 + 后检 + 补偿」。
3. **恢复规则补一行**（只在 `Shared` 模式下）：`receipt 且无会话 且 launch_epoch ≠ 当前 epoch 且 now - launch_started_at < CREATE_LAUNCH_DEADLINE + 宽限` → **等待**，不判失败。超时后再按原规则判失败。旧宿主的后检会在那之前 kill 掉可能建出的会话。
4. 测试沿用 3.1b 的做法，用内存 SQLite 加两个服务实例复现，参照 `two_driver_race_cannot_settle_a_newer_claim`：
   - 旧宿主挂在建会话上时被接管 → 新宿主等待 → 旧宿主后检失败并补偿 → 新宿主判失败并重派；
   - 不允许出现两次启动都成功的结果。

> **落地（S4，见 §8.2 S4 记录）**：钩子不放在派发器外、也不放在 `LaunchEnvironment` 上，而是 fence 随 `LaunchSpec` 进 core 管线；宽限取到覆盖一次 paste 重建（窗口 140 秒）；等待规则只在 `leaseEnforce` 开时生效；另加一条「fenced 回执（确定无会话）立即放回 pending 重派」，否则 §5.6 第 4 条里的「重派」无从发生（工作流没有任务级重试）。

---

## 6. daemon 建会话（W4）

### 6.1 3.3 必须提供什么

docs/121 §3.2 规定 core 要有 `services/session_launch/`。按路线 B，它至少要满足下面几条：

1. **`LaunchEnvironment` 端口**。把 `create_session_with_recovery` 里依赖 `AppHandle` 的 6 件事拆成方法（`terminal_backend_state.rs:239–315`）：
   - `pin_effective_yolo`（`:634–646`；只用 LaunchProfile 和 Workspace，core 能做）；
   - `trust_directories`（`:379–464`；核心逻辑已在 `cc-panes-core/src/services/claude_trust_service.rs`）；
   - `ssh_password`（`:466–494`）；
   - `provider_secrets`（`:496–512`）；
   - `redact_gateway_precheck`（`:531`）；
   - `before_create` 钩子：桌面实现里放「daemon 换代复检」（`:244`）和「掉线重连」（`:267–314`）；daemon 实现里为空。
2. **`announce(OrchestratorLaunchEvent)`** 和 **`backfill_launch_history`**（`OS/session_ports.rs:39–45`）作为端口方法：
   - 桌面实现 = 现在的 `TauriUi::announce_launch` 加上 backfill；
   - daemon 实现 = 有 primary UI 提供者就经 `orchestratorEvent` 发出去，**并且总是写入 launch outbox**（§6.3）。
3. **留在 core、两边共用的部分**：
   - deadline、取消、晚到成功回收（`OS/session/launch.rs:183–260`，`CREATE_LAUNCH_DEADLINE` 在 `OS/session/launch_prompt.rs:12`）；
   - 出生凭证落库（`persist_created_session_or_cleanup`，`cc-panes-core/src/services/session_provenance_persist.rs:59`）；
   - `tasks` 表；
   - 运行时、prompt、MCP / skills 解析。
4. **fence 钩子**：`create_session` 前后可以插入 §5.6 的 epoch 检查。
5. **`TerminalBackend` 参数化**：桌面传 `TerminalBackendState`；daemon 传它自己的 `InProcessTerminalBackend`（`cc-panes-daemon/src/main.rs:372`），不经 HTTP 回连自己。

### 6.2 daemon 的 `LaunchEnvironment` 实现

- **密钥**：daemon 进程内的 `TerminalService` 直接解析。`ProviderService::follower` 在没收到推送时会自己读钥匙串（`main.rs:338–343`）。桌面在线时，桌面仍可以先推送（`sync_provider_secrets`，`terminal_backend_state.rs:513–528`），避免 daemon 读钥匙串。无桌面时是否允许 daemon 读钥匙串，见 Q3。
- **SSH 密码**：`SshMachineService` 在 core（`cc-panes-core/src/services/ssh_machine_service.rs`），daemon 构造一个即可，同样存在 Q3 的钥匙串问题。
- **Claude 目录信任**：见 Q2。推荐 daemon 调用同一个 core 函数，读同一个设置开关 `terminal.auto_trust_registered_projects`（`terminal_backend_state.rs:387–390`）。`ensure_trusted` 与 CLI 共用 `.claude.json.lock` 目录锁，持锁后会重读（`claude_trust_service.rs:7–10`、`:98–115`），所以多进程同时写是安全的。
- **YOLO pin、脱敏网关**：都在 daemon 进程内判定。
- **出生凭证**：daemon 构造 `SessionRestoreService`（core），写入同一个 data.db（follower 连接）。

### 6.3 无桌面时建的会话，桌面上线后怎么变成标签

**现状**：
- 建会话后，`announce_launch` 通知前端建标签（`OS/session/launch_service.rs:587`；失败被忽略）。
- docs/61 规定：没有 UI leaf 锚点的 MCP / runner 会话**只允许人工接管**（docs/61「阶段 3」）。人工接管入口是 `adopt_terminal_session`（`src-tauri/src/commands/terminal_commands.rs:557–634`），快照是 `get_terminal_adoption_snapshot`（`:512–519`）。

**设计：launch outbox**

- daemon 宿主每次成功建会话，就把完整的 `OrchestratorLaunchEvent` 放进**进程内** outbox，以 `sessionId` 为键。
- outbox 只放在内存里就够了：它的寿命不超过 PTY 的寿命，两者都在 daemon 进程里（前提是 Q1 选择同进程）。
- 出队条件：
  - primary 桌面回执 `launchAck {sessionId, tabId}`（新的上行消息）；
  - 或者会话退出。
- 桌面上线后经快照（§4.5）拿到 outbox，逐条走现有的 `orchestrator-launch-task` 监听。
  - 监听按 `sessionId` 去重（`web/hooks/useOrchestratorListener.ts:39–49`），并用 `sessionId` 建绑定到已有 PTY 的标签（`:160–175`），**不会新建 PTY**。
  - 建好标签之后，前端正常的布局持久化会写入 observation，会话就有了 leaf 锚点，不再停留在 manual-only。

**S9 必须验证的项**（目前没有证据证明已经成立，列为测试项）：
1. 经 launch 事件建出的标签，attach 时是否会对「非本实例创建」的会话申请 docs/61 租约（claim）。daemon 本地建的会话没有任何实例 claim 过，按「有租约才强制」规则，所有实例都能写。
2. placement / layout 路由（`useOrchestratorListener.ts:150–160` 一带）在桌面重启后，对已经不存在的 layout 是否有合理回退。
3. `launch_history` 和 provenance 是否足以让 `find_live_session_for_resume`（`terminal_commands.rs:530–556`）把这些会话识别为活会话，避免用户手动续接时开出第二份。

### 6.4 PTY 退出回写与 hook

- **PTY 退出**：daemon 宿主给自己的 `TerminalService` 装一个「tee」emitter，`terminal-exit` / `session-killed` 照常交给 `WsEmitter`，同时调用 `TaskBindingService::record_terminal_exit`（逻辑同 `lib.rs:751–790`）。桌面侧的 `lib.rs:2817–2860` 回写在 daemon 当宿主时关闭（§5.5）。
- **hook**：
  - `/api/hook-event`、权限请求和 wait、`session-started` 都在宿主上；
  - `SessionStateMachine` 和状态跃迁 listener 随宿主走，注册顺序约束见 docs/121 §5；
  - daemon 本来就有 `apply_hook_status`（`terminal_service.rs:7054`），宿主可以直接调用，不再经过 `/api/sessions/{id}/hook-status` 往返（`server.rs:748`）。
- **通知**（C2）：
  - 宿主的 `OrchestratorNotifier` 实现：有 primary 就发 `notifyRequest`，由桌面用现有的 `NotificationService::trigger` 显示；
  - 没有 primary 就按 Q5 处理。
  - `ControlSessionNotifier`（`cc-panes-daemon/src/control_notifier.rs:18–43`）是现成的同类模式。

---

## 7. 版本兼容矩阵（W6）

记号：
- 桌面 **L** = 不认识 route B（不发 `uiProviderHello`）；**N** = 认识。
- daemon **L** = 没有 `orchestrator_host_v1`；**N** = 有。
- 「驱动」= 谁持有租约、谁跑驱动器、谁写编排表。三者恒为同一进程。

| # | 组合 | 谁监听 47821 / 47822 | 谁驱动 | 说明 |
|---|---|---|---|---|
| 1 | L 桌面 + L daemon | 桌面 | 桌面 | 今天的行为 |
| 2 | N 桌面 + L daemon | 桌面 | 桌面（持租约） | daemon 的 status 没有 capability（按 serde 缺省解析）→ 桌面回退当宿主。daemon 之后换代成 N（0 会话、`terminal_daemon_lifecycle.rs:166–217`）后，下次桌面启动、或换代完成时立即按 §3.3 交接给 daemon |
| 3 | N 桌面 + N daemon，daemon 有资格且协议 ≥ 桌面 | daemon | daemon | 桌面注册 UI 提供者，不起自己的监听和驱动器，编排写入经宿主（§5.5） |
| 4 | N 桌面 + N daemon，桌面协议更新，或 DB 超出 daemon 窗口 | 桌面 | 桌面 | daemon 让出（§3.3）。桌面退出时排空、释放租约，daemon 重新评估：在窗口内就恢复宿主身份（旧代码），否则没有宿主（同今天桌面关闭后的状态） |
| 5 | L 桌面 + N daemon（降级，或 daemon 跨版本存活） | daemon → 让出后归桌面 | daemon → 让出后归桌面 | 旧桌面绑不上端口时驱动器不启动（`OS/lifecycle.rs:711` 晚于 `:603`）。daemon 在 T 秒内没收到 hello → 排空、退役、释放。如果排空超过旧桌面约 15 秒的重试窗口，旧桌面停在 Failed，**需要重启旧桌面**。旧桌面断开前 daemon 不再申请租约 |
| 6 | 无桌面 + N daemon | daemon（有资格时） | daemon | (b) 工具返回 `DESKTOP_NOT_RUNNING`；启动进 outbox；桥子路由返回 503 |
| 7 | 无桌面 + L daemon | 无 | 无 | 今天的行为：MCP 失联，ctl 经 daemon 降级（CLAUDE.md:354） |
| 8 | L 桌面（`daemon_enabled=false`）+ N daemon 仍在运行 | daemon | daemon | 旧桌面不连 control WS，daemon 察觉不到，旧桌面的编排绑不上端口。旧桌面 UI 直接写编排表 → **混合写者**。旧桌面是 V51 时，靠 3.1b 的条件保存兜住 workflow 表，task_bindings 靠 S3；是 V50 时没有兜底 → 列为必须避免的操作（§10） |
| 9 | 混合 V50 / V51 写者（任意组合里出现了 V50 桌面） | 必须只有 V50 桌面一方 | V50 桌面 | 只可能经 #5 / #8 进入。#5 由「让出 + 断开前不申请」保证独占；#8 无法自动保证 |
| 10 | N 桌面 + N daemon，开关 = `desktop`（kill switch） | 桌面 | 桌面 | 桌面启动时请求 daemon 让出；daemon 以 `--orchestrator-host` 启动但开关关闭时不申请 |

规则汇总：
- 所有新增的 status / hello 字段都可以缺失：缺失时降级，不能当成失败（CLAUDE.md:355）。
- 新版桌面给旧 daemon 发新消息是安全的（`server.rs:1885`）。
- 旧版桌面收到新下行消息：现有 control link 对未知 `type` 的处理需要在 S7 核对，补一个忽略未知类型的测试。

---

## 8. 分阶段落地

标记：**[前置]** = 后续步骤依赖它；**∥** = 可以和同组的其他步骤并行。每一步都单独成 PR（或 PR 组），沿用 docs/121 §4 的门禁：clippy `-D warnings` 不接管道、golden 字节相同、REST 清单护栏、`cargo test` 基线比对。

| 步 | 内容 | 开关 / kill switch | 测试 | 风险 |
|---|---|---|---|---|
| S0 | 本文（W0） | — | — | — |
| S1 [前置] ∥ | V53 迁移（原写 V52，已被工作台占用）：`orchestration_leases`；core `LeaseRepository`（申请、心跳、释放、fence 子句）；桌面编排 `start()` 申请并心跳租约，作为唯一持有者，行为不变 | 无需开关（行为中性）；`orchestrator.leaseEnforce` 默认关，只记录不拦截 | 申请 / 过期接管 / clean 释放 / epoch 单调；V53 重放；两个服务实例在同一个文件 DB 上抢租约 | 低 |
| S2 [前置] ∥ | `Database::open_follower` + schema 窗口 + drvfs 拒绝 | — | 窗口上下边界；不写 `schema_migrations`；`/mnt/c` 路径在 WSL 下拒绝 | 低 |
| S2b ∥（**随附部分已做，仓储 follower 化留 S10**，见 §8.2「S2b 记录」） | cc-panes-web 随附时以 follower 探测打开、不迁移；写入门控 | web 回退开关 `CCPANES_WEB_DB_MODE=migrate` | DB 旧于 web 时只读降级；写路由 deny-by-default | 中 |
| S3 [前置] ∥ | TaskBinding 的读改写移进 SQL 事务，不再依赖进程内 `update_lock` | — | 两个 `TaskBindingService` 实例并发 `update_returning_previous_status`，只通知一次；report revision 并发 | 中 |
| S4 [前置，依赖 S1] | 在途启动 fencing（§5.6）：V54 加 `launch_epoch` / `launch_started_at`；前检、后检、补偿；Shared 恢复的等待规则 | `leaseEnforce` | 双宿主竞态（内存 SQLite）；后检失败 kill 并补偿；变异检查沿用 §4.1l 的做法 | 高 |
| **S5 = 3.3** [前置] ∥（与 S1–S4 并行，和 terminal_service 拆分错开） | core `session_launch` + `LaunchEnvironment`（§6.1）；桌面用 Tauri 实现，行为不变 | — | docs/121 §4.1i 列的 launch 特征测试全部照过；端口契约测试 | 高 |
| S6 ∥（launch 区域在 S5 之后） | 新 crate `cc-panes-orchestrator`（Q8）：纯搬移 `McpToolHandler`、参数、路由、REST、auth、(a) 工具；端口保持 trait；golden 和 REST 护栏随迁；src-tauri 只留端口实现、(b) 工具和组合根 | — | golden 字节相同；`--color-moved`；护栏扩充到新 crate | 中（冲突） |
| S7 ∥（与 S6 并行） | control WS 协议 v1：hello、welcome、`uiCall/uiResult/uiCancel/uiBusy`、`orchestratorEvent`、`launchAck`；每条连接的可靠队列；`/api/orchestrator/snapshot`；DTO 放 cc-panes-api（docs/121 §3.2）；桌面实现 UI 提供者 | 桌面 hello 由 `orchestrator.host != desktop` 控制 | 双侧契约测试；旧 daemon 忽略；旧桌面忽略未知下行；队列满返回 `DESKTOP_BUSY` 而不是丢消息 | 中 |
| S8 [依赖 S1、S2、S6、S7] | daemon 宿主骨架：`--orchestrator-host/port/bind-mode`；follower DB；选举；租约；绑定；manifest；health 身份；(a) 工具；(b) 转发；(c) 暂时返回 `NOT_YET_IN_DAEMON_HOST`；交接和让出协议；桌面在 daemon 当宿主时不起自己的监听 | **设置 `orchestrator.host = desktop|auto`（默认 `desktop`）**，环境变量 `CC_PANES_ORCHESTRATOR_HOST` 覆盖；daemon 侧环境变量 `CC_PANES_DAEMON_ORCHESTRATOR=0` 是硬关 | 矩阵 #2–#6、#10 的集成测试（独立 dev 数据目录）；`health_matches_manifest` 和 ctl `validate_identity` 通过；交接期间 hook 和 MCP 重新 initialize | 高 |
| S9 [依赖 S4、S5、S8] | daemon 派发：daemon 的 `LaunchEnvironment`；驱动器进 daemon（RecoveryMode 按 §5.2）；launch outbox；PTY 退出 tee；hook、状态机、listener；notifier 转发 | 同 S8 | 无桌面跑完整工作流（审批靠 `approve_stage` 工具）；桌面上线后 outbox 成标签、不重复建 PTY；§6.3 的三个验证项 | 高 |
| S10 [依赖 S8] | 桌面和 web 的编排写入改经宿主（§5.5）；桌面在 daemon 当宿主时关闭 PTY 退出回写 | 随 S8 开关 | 两边同时写的回归测试；开关关闭时恢复直写 | 中 |
| S11 [依赖 S7、S8] | 桥子路由反代（§4.6）和 heavy-jobs 反代 | 随 S8 开关 | web 代理链路 `/api/acp`、WS 推流；无桌面时返回 503 | 中 |
| S12 [依赖 S8] | token 轮换、编排状态 UI 改为查询宿主；更新 ctl 文案（`cc-panes-ctl/src/discovery.rs:158–162`）；CLAUDE.md:354 的能力分层 | — | 轮换后新会话拿到新 token，旧会话 401 | 低 |
| S13 [依赖全部] | 灰度：参照 docs/61 的生产前置清单，独立 dev 数据目录 + 独立 daemon；Windows / macOS / WSL 都要验收；之后默认值切到 `auto` | 开关回到 `desktop` 即回滚 | 矩阵全部行 | — |
| S14（分项启用） | C3 / C4 移植：Bot、Mesh、ACP、Automation 进 core；共享 MCP 进程归属（Q10）；HeavyJobGate 进 core | 各自开关 | — | — |

关键路径：S1 → S4 → (S5) → S8 → S9 → S13。S2、S3、S6、S7 和它们并行。
**3.3 的位置**：它就是 S5，是 S9 的硬前置。S6 搬 launch 区域必须排在 S5 之后，避免同一段代码搬两次。

### 8.1 S5 / 3.3 记录

分支 `feat/rb-s5-launch-core`，基于 `dev/v0.13.10` @ `7770d81f`。门禁每个提交都跑：`cargo clippy -p cc-panes -p cc-panes-core -- -D warnings` 干净；`--all-targets` 的错误集与基线逐条相同（40 条，均为既有）；`cargo fmt --check`；golden 与 `7770d81f` 字节相同；cc-panes lib 与 cc-panes-core 全部测试，只有既知的 `macos_privacy::spawned_child_inherits_our_responsibility` 失败。

| 步 | 提交 | 内容 |
|---|---|---|
| 端口 | `b8793cbf` | 行为不变地把管线改成「窄上下文 + 端口」：`LaunchCtx`（10 个服务句柄 + `cli_registry` + `tasks` 表，全是 `Arc` 克隆）、`LaunchHistoryBackfill` ⊂ `LaunchSessionBackend`（`backend()` / `backend_kind()` / 阻塞的 `create_session()`）⊂ `LaunchEnvironment`（`announce_launch`、默认空实现的 `observe_step`）。桌面实现 `DesktopSessionBackend`（`TerminalBackendState` + `SessionCreator`）与 `DesktopLaunchEnvironment`（再加 `OrchestratorUi`）。`LaunchService { ctx, env }`；原 `#[cfg(test)] trace_step` 改为经 `env.observe_step`，桌面实现转回 `launch_service::trace_step`（仍只在测试构建里记录）。旧签名（`&TerminalBackendState` + `&dyn SessionCreator`）留成包装，2.4 / 2.8 的特征测试一行没改 |
| 搬移 1 | ★`f2981381` | 端口、`TerminalBackendKind` / `CreatedTerminalSession` / `LaunchHistoryBackfillRequest`、`OrchestratorLaunchEvent`、`tasks` 表、项目白名单与父会话反查、参数解析、派发绑定、`runtime` / `prompt` / `replay_account` / `rest_launch_history` 整文件 → `cc-panes-core/src/services/session_launch/` |
| 搬移 2 | ★`12bebabb` | `LaunchSpec` / `LaunchOutcome` / `LaunchError`（`spec.rs`）、`LaunchService`（`service.rs`）、建会话 deadline / 晚到回收 / backfill 起点（`create.rs`） |
| 测试 + 护栏 | `2715d7bc` | 见下；blame-ignore 登记两次搬移 |

两次搬移的 token 级比对：删除侧多出的只有 `pub(super)` 里的 `(`、`super`、`)`（改为 `pub`）、一个 `#[path]` 字符串和失效的 import；新增侧只有 `use` / `mod` / `pub` / 模块文档。22 个纯逻辑测试随文件进 core，名字逐一对照（src-tauri 1214 → 1192，core 2536 → 2558）。测试 + 护栏之后 src-tauri 1197（+3 端口委托 + 2 护栏），core 2566（+8 假环境）；审阅后加强测试，core 2567（+1 接管测试，REST 顺序测试并入 resume 测试）。

**src-tauri 留下的**：`DesktopLaunchSpec::{from_rest, from_mcp}` 与 `RestLaunchOutcome::into_rest_response`（扩展 trait，传输层 DTO 是 src-tauri 类型；调用点 `LaunchSpec::from_rest(req)` / `outcome.into_rest_response()` 不变）、`desktop_launch_service(&AppState)` 组装、测试步骤轨迹、两个桌面端口实现、旧签名包装、`is_project_registered(state, path)`。`launch_ports.rs` / `launch_runtime.rs` / `launch_prompt.rs` 成为一行 re-export（护栏 `scanned_tree_covers_declared_modules_only` 要求这些文件存在，未放宽）。

**与 §6.1 的偏差（有意）：**
1. **没有把 `create_session_with_recovery` 拆成 6 个端口方法。** `LaunchSessionBackend::create_session` 是一个粗粒度方法，桌面实现原样调 `SessionCreator::create_session(&TerminalBackendState, request)`，YOLO pin、Claude 目录信任、SSH 密码、provider 密钥、脱敏网关预检、daemon 换代复检、掉线重连都还在 `terminal_backend_state.rs` 里。理由：这些步骤在 `create_session_with_recovery` 内部互相交织（重连后要重做密钥推送等），拆开就要动 terminal_service / `TerminalBackendState` 的内部，而本步要求不碰；粗粒度也足够让 daemon 写自己的实现（它的版本本来就不需要换代复检与重连）。S9 实现 daemon 的 `create_session` 时，若想与桌面共享信任 / YOLO / 网关判定，再从 `terminal_backend_state.rs` 抽 core 函数。
2. **没有 fence 钩子（§6.1 第 4 条）。** S4 尚未落地，没有 epoch 可查；钩子形状应由 S4 决定（**S4 已定：fence 随 `LaunchSpec` 进 core 管线，见 §8.2 S4 记录**）。S9 可以在 daemon 的 `create_session` 实现里前后包检查，或者给 `LaunchEnvironment` 加带默认实现的 `before_create` / `after_create`（对桌面零影响）。
3. **`TerminalBackend` 参数化（第 5 条）经端口完成**：管线只通过 `LaunchSessionBackend::backend()` / `backend_kind()` 取后端，daemon 直接返回自己的 `InProcessTerminalBackend` 即可。

**测试：**
- core `session_launch/service_tests.rs`：假环境把端口调用（含 `backend()` / `backend_kind()` 读取）记进同一本流水账，钉住：MCP 先 `resolve_context` 后 `replay_account`、REST 相反，且两个入口 resume 时都把 launch_history 里记的供应商 + 账号放回建会话请求；`create` → `attach_dispatch_binding` → `log_session_created` → （MCP 本地新 Codex）`backfill` → `announce`；校验失败一个端口都不碰（连后端都不读）；建会话失败不写 `tasks`、不通告；走到成功日志那一步时派发绑定已真实写成 running 且带会话 id（看数据库，不只看标记），通告时同样，建会话请求带 `CC_PANES_TASK_BINDING_ID` / `CC_PANES_DISPATCH_TASK_ID`；Codex backfill 只在 MCP，端口被调用时 launch_history 行已在，扫描目录是实际启动目录（项目下子目录 cwd，不是项目根）；`LaunchService` 建好后 daemon 才接管，这次启动照样按 daemon 走（构造时不读后端，种类与父会话反查都用新后端）；多行 prompt 只在 InProcess 后端等就绪后粘贴，Daemon 走位置参数；父会话先问端口后端（后端赢过 history），查不到退回 launch_history；事件的 tab / pane 就是写进建会话请求的出生锚点。
- src-tauri `session/launch_ports_tests.rs`：`LaunchCtx::from(&AppState)` 与 AppState 共享每一个句柄（`ptr_eq`，含 `tasks` 与 `cli_registry`）；`DesktopSessionBackend` 把同一个 `TerminalBackendState` 指针和请求交给 `SessionCreator`，backfill 原样转发，`try_enable_daemon` 之后种类与后端立即跟随；`DesktopLaunchEnvironment` 经 `OrchestratorUi` 发 `orchestrator-launch-task`，`observe_step` 进步骤轨迹。
- 护栏：`launch_pipeline_has_a_single_home_in_core`（被搬的 65 个函数 / 类型名不得在 orchestrator_service 生产代码里再定义；REST、MCP 都必须经 `desktop_launch_service(..).launch(LaunchSpec::from_*(..))`）；`core_session_launch_production_is_free_of_desktop_dependencies`（core 生产代码不含 `tauri`、`AppHandle`、`AppState`、`TerminalBackendState`、`SessionCreator`、`OrchestratorUi`、`Emitter`、`thread::spawn`，目录里无游离文件）。

**变异检查**（每次只改一处，跑相关测试后还原）：

| 变异 | 杀死它的测试 |
|---|---|
| REST 改成先解析后回放 | core `rest_launch_replays_account_before_resolving_context`；src-tauri `account_replay_and_workspace_resolution_keep_per_surface_order` |
| 去掉 `observe_step("resolve_context")` | core 5 个流水账测试；src-tauri 同上 |
| 去掉 `observe_step("attach_dispatch_binding")` | core `dispatch_binding_is_attached_before_the_log_step_and_announce`；src-tauri `dispatch_launch_injects_env_and_marks_binding_before_announce` |
| 先通告后记账 | core 4 个；src-tauri `dispatch_launch_injects_env_and_marks_binding_before_announce` |
| 跳过 Codex backfill | core `codex_backfill_is_requested_only_on_mcp`；src-tauri `history_resume_binding_and_codex_backfill_differ_between_surfaces` |
| 父会话先查 history 再问后端 | core `parent_session_is_resolved_through_the_port_backend_then_history`；src-tauri `parent_session_is_derived_only_on_mcp_from_caller_launch_id`（初版记录写成「src-tauri 没杀死」是错的：那次只跑了 core 过滤器，审阅后补跑确认被杀死） |
| Daemon 后端也延后粘贴多行 prompt | core `prompt::tests::launch_prompt_selection_defers_only_in_process_multiline_text`、`multiline_prompt_is_pasted_only_on_in_process_backends`（src-tauri 特征测试没杀死） |
| 桌面 `backend_kind` 写死 InProcess | src-tauri `desktop_session_backend_delegates_to_terminal_state_and_creator` |
| `LaunchCtx` 用新的空 `tasks` 表 | src-tauri `launch_ctx_from_app_state_shares_every_handle`（`launch_paths_tests` **没**杀死：它们不经 `get_task_status` 读表） |
| 桌面建会话换一个 `TerminalBackendState` | src-tauri 两个端口委托测试 |
| 桌面 `observe_step` 空实现 | src-tauri 端口测试 + 两个顺序特征测试 |
| 桌面 `announce_launch` 空实现 | src-tauri 端口测试 + 4 个特征测试 |
| 桌面环境丢掉 backfill 转发 | src-tauri `desktop_launch_environment_uses_the_app_state_ports` |
| 桌面再定义一个 `merge_notice` | 护栏 `launch_pipeline_has_a_single_home_in_core` |
| core 生产代码出现 `"tauri::AppHandle"` 字面量 | 护栏 `core_session_launch_production_is_free_of_desktop_dependencies` |
| core 目录放一个未声明的 `stray.rs` | 同上 |

16 个变异全部被杀死。其中 2 个（Daemon 也延后粘贴、`LaunchCtx` 用新 `tasks` 表）只有本步新增的测试能杀死，说明这几处原来没有覆盖。

**审阅（Codex）后加强测试**，每条都有对应变异，全部被杀死：

| 变异 | 杀死它的测试 |
|---|---|
| 派发绑定的真实写入挪到成功日志之后，`attach_dispatch_binding` 标记留在原处 | `dispatch_binding_is_attached_before_the_log_step_and_announce`（在 `log_session_created` 步骤读库） |
| 校验之前读 `backend_kind()` / `backend()`（两种） | `validation_failure_touches_no_port` |
| 构造 `LaunchService` 时缓存后端种类 | `backend_taken_over_after_construction_is_the_one_used`、`validation_failure_touches_no_port` |
| backfill 拿 `spec.project_path` 而不是 `plan.launch_cwd` | `codex_backfill_is_requested_only_on_mcp`（cwd 为项目子目录） |
| backfill 挪到写 launch_history 行之前 | 同上（端口被调用时查行） |
| 回放账号变成空操作 / 只在 MCP 上跳过 | `resume_replays_the_recorded_account_in_per_surface_order`（两种） |

**拿不准、需要审阅者留意的行为点：**
- `LaunchCtx` 与 `DesktopLaunchEnvironment` 每次调用现组装（REST 每个请求、MCP 每次 `launch_task`），只克隆十几个 `Arc`；`backend()` / `backend_kind()` 仍在用到时现读 `TerminalBackendState`，所以 daemon 晚到接管的时机语义不变（端口测试锁住）。
- `resolve_parent_session` 改收 `&dyn LaunchSessionBackend`，`backend()` 在确有 `caller_launch_id` 时才取（原来也是）。
- `open_terminal_tab` 仍走旧签名包装 `create_launch_session(&TerminalBackendState, &dyn SessionCreator, ..)`，内部构造 `DesktopSessionBackend` 再进 core 的 `launch_session`；行为与原来相同，但它不经 `LaunchEnvironment`（它本来就自己发事件）。
- 步骤轨迹从管线内的 `#[cfg(test)]` 调用变为端口调用：生产构建里 `observe_step` 多了一次虚调用（桌面实现是空函数）。
- 跑门禁时见过一次 `task_verification::editing_then_reverting_during_check_is_stale_but_ignored_build_output_is_not` 失败，重跑通过，与本步无关（不碰该模块），记为既有 flaky。

**S9 的 daemon `LaunchEnvironment` 还需要：**
1. `create_session`：自己做 Claude 目录信任（`claude_trust_service::ensure_trusted`，读 `terminal.auto_trust_registered_projects`，Q2）、YOLO pin、SSH 密码与 provider 密钥（钥匙串，Q3）、脱敏网关预检——这些现在都在桌面的 `create_session_with_recovery` 里，core 管线不替它做。出生凭证（`persist_created_session_or_cleanup`）、deadline 与晚到回收已在 core `create.rs`，daemon 只需传入自己构造的 `SessionRestoreService`。
2. fence：S4 的 epoch 前检 / 后检 / 补偿，放在 `create_session` 前后（见上偏差 2）。
3. `announce_launch`：有 primary UI 提供者时经 `orchestratorEvent` 下发，并且总是写 launch outbox（§6.3）。
4. `spawn_launch_history_backfill`：daemon 版不依赖 `AppHandle`（桌面版经 `SessionCreator` 起 tauri 异步任务）。
5. `LaunchCtx`：用 follower 连接（§5.4）构造的服务组装；`tasks` 表是宿主进程内的，`get_task_status` 要读同一张。
6. 传输层：daemon 的 REST / MCP 入口要有自己的 `LaunchSpec` 转换（桌面的 `DesktopLaunchSpec` 在 src-tauri；S6 搬 crate 时可一并移走）。**S6 已移到 `cc_panes_orchestrator::launch_spec`**，见 §8.2。

### 8.2 S6 记录（第一片）

分支 `refactor/rb-s6-orch-crate`，基于 `dev/v0.13.10` @ `374cdd09`（S5 已合入）。**本步只落了第一片**：新 crate 建好、护栏扩到新 crate、与 `AppState` 无关的叶子件纯搬移过去；`McpToolHandler`、工具、REST handler 与路由**还没搬**，原因和剩余步骤见下。

门禁每个提交都跑（`CARGO_TARGET_DIR` 独立）：`cargo clippy -p cc-panes -p cc-panes-core -p cc-panes-orchestrator -- -D warnings` 干净；`--all-targets --keep-going` 的错误集与基线逐条相同（40 条，均为既有，按「文件 + 信息」比，忽略行号）；`cargo fmt --all --check`；golden 与 `374cdd09` 字节相同（sha 校验）；cc-panes lib、cc-panes-core（`--no-fail-fast`）、cc-panes-orchestrator 全部测试，只有既知的 `macos_privacy::spawned_child_inherits_our_responsibility` 失败。

| 步 | 提交 | 内容 |
|---|---|---|
| 骨架 | `aa5d774b` | 新 crate `cc-panes-orchestrator`（依赖 core、rmcp、axum，不依赖 tauri）；工作区成员 + src-tauri 依赖；护栏 `dependency_closure_has_no_tauri` |
| 搬移 1 | ★`49b68300` | 拆分护栏扫描器 `refactor_guard_scan.rs`（+ 单测）→ `guard_scan.rs`，`cfg(any(test, feature = "guard-scan"))`，src-tauri 以 dev-dependency 打开 feature |
| 搬移 2 | ★`cbe110f0` | `OrchestratorToken` → `token.rs`；`RestRateLimiter` / `RestEndpoint` → `rest_rate_limit.rs`；`inject_mcp_accept_headers` / `verify_token` / `check_rate_limit` → `auth.rs` |
| 搬移 3 | ★`6d633b67` | `mcp/params_{session,dispatch,collaboration}.rs`（26 个 `Mcp*Params` + `notification_metadata_schema`）→ `mcp/`；`pending_approval.rs`；`InheritedAttribution` → `dispatch_attribution.rs` |
| 搬移 4 | ★`99178da6` | REST 启动 DTO（`LaunchTaskRequest` / `LaunchTaskResponse` / `ProjectInfo` / `ProjectsResponse`）→ `transport/rest_launch.rs`；`DesktopLaunchSpec` / `RestLaunchOutcome` → `launch_spec.rs`（§8.1 S9 第 6 条） |
| 护栏 | `a547c4fe` | 见下 |
| 收尾 | （本提交） | blame-ignore 登记四次搬移；本节；`launch_spec.rs` 过时注释 |

四次搬移逐行比对（`git show -M --unified=0`，增删行按多重集求差）：删除侧多出的只有 `pub(super)` / `pub(crate)`（改为 `pub`）、`#[path] mod` 声明和 `use super::*`；新增侧只有显式 `use`、`pub use` / `pub(super) use` 引回、`mod` 声明和模块文档。唯一挪位置的是 `impl From<McpTriggerNotificationParams> for NotificationRequest`：`NotificationRequest` 是 src-tauri 类型，原样留在 src-tauri（挪进 `session/io_tools.rs`，测试模块之前）。src-tauri 的外部路径全部不变（`services::rest_rate_limit`、`services::OrchestratorToken`、`orchestrator_service::{LaunchTaskRequest, ..}`、`orchestrator_service::pending_approval` 都改成 re-export）。

**测试数**：src-tauri lib 1197 → 1171（−26 = 扫描器 8 + 鉴权 4 + 令牌 1 + 限流 4 + pending_approval 6 + 参数 3，全部随文件迁移，名字未改）；新 crate 0 → 29（26 个迁入 + 3 个新护栏）；cc-panes-core 2748 通过 / 1 既知失败，前后相同。

**护栏**：
- src-tauri `refactor_guard_tests` 改为同时看 `orchestrator_service` 与 `cc-panes-orchestrator` 两棵模块树：源码扫描 `orchestrator_production_source`、单一归属（queue / wait、launch 管线）、`#[tool]` 声明唯一性、REST 路径+方法清单。REST 常量按各自 crate 根解析（新 crate 的 `crate::X` 相对它自己的根），两边清单合并后必须与 `EXPECTED_REST_ROUTES` / `EXPECTED_NESTED_PREFIXES` 完全一致，所以路由搬过去不用改清单，两边各挂一次会多出一条而失败。清单与 golden 都没改。`scanned_tree_covers_declared_modules_only` 自检新 crate 的参数 / DTO / 转换文件确实被扫到。
- 新 crate `crate_guard_tests`：`dependency_closure_has_no_tauri`（按 `Cargo.lock` 走依赖闭包，出现 `tauri*` / `wry` / `tao` / `cc-panes` 失败，含合成锁文件的解析器自检）；`production_source_is_free_of_desktop_dependencies`（生产代码不含 `tauri`、`AppHandle`、`Emitter`、`TerminalBackendState`、`cc_panes_lib`、`thread::spawn`；`src/` 下无游离 `.rs`）。
- golden 测试 `mcp_tool_catalog_matches_golden` 仍在 src-tauri（它要 `McpToolHandler::router_for_surface`），参数 schema 已来自新 crate 的 derive，字节相同。

**变异检查**（每次只改一处，跑后还原），全部被杀死：

| 变异 | 杀死它的测试 |
|---|---|
| `Cargo.lock` 里给本 crate 加依赖 `"tauri"` | `dependency_closure_has_no_tauri` |
| 新 crate 加一条 `.route("/api/mutant", get(..))` | `rest_path_and_method_inventory_matches_source` |
| 新 crate 定义 `take_pending_reports` | `moved_queue_and_wait_logic_has_a_single_home_in_core` |
| 新 crate 生产代码出现 `"tauri::AppHandle"` 字面量 | `production_source_is_free_of_desktop_dependencies` |
| 新 crate `src/stray.rs` 未声明 | 同上 |
| 合并扫描漏掉新 crate（`all_orchestrator_modules` 只返回 src-tauri 树） | `scanned_tree_covers_declared_modules_only` |

**还在 src-tauri、需要 Tauri 类型且没有端口的东西**（这是没把 `McpToolHandler` 搬走的原因）：
1. **`AppState`**（`OS/context.rs`）直接持有 src-tauri 类型：
   - `terminal_backend: Arc<TerminalBackendState>`（`:75`）。工具只用 `backend()` / `kind()` 和 `backend_call*`，但 `SessionCreator::create_session(&TerminalBackendState, ..)`（`OS/session_ports.rs:17–19`）和 `DesktopSessionBackend` 要具体类型。需要 core 侧的句柄（把 `TerminalBackendState` 的后端切换 / 远程路由部分移进 core，`create_session_with_recovery(&AppHandle)` 留成桌面扩展），或者 `AppState` 改存 trait 对象、`SessionCreator` 自己持有 `TerminalBackendState`。
   - `notification_service: Arc<NotificationService>`、`ccchan_service: Arc<CCChanService>`（`:95–96`）：没有工具读，只有组合根（`OS/lifecycle.rs:463/467`）用来构造端口，可以直接从 `AppState` 拿掉——但会碰 `test_support_app_state.rs`，与 S1 冲突，本片没做。
   - `late_services: LateServices`（`OS/ports.rs:433`）里有 6 个 src-tauri 类型（`BotService`、`AcpChatService`、`BotMeshService`、`NotifyPopupService`、`HeavyJobGateState`、`HeavyCommandRecorder`），需要按用途拆成端口 trait（docs/123 §2.4 C3）。
   - 端口 trait 本身：`OrchestratorNotifier` 的签名用 src-tauri 的 `NotificationRequest` / `NotificationTriggerResult`（`OS/ports.rs:14`、`:260–266`）；`BrowserControl`（`OS/ui/browser_control.rs:16`）用 `BrowserTabInfo` / `BrowserDomSnapshot`（src-tauri `browser_service`）；`SessionCreator` 见上；`OrchestratorUi` 的 `event_payload_json` 借用 `tauri::Error` 生成错误文本（`OS/ports.rs:72–82`），搬走时要按原文本手写（逻辑改动，单独提交）。`ports.rs` 是 S1 正在改的文件，本片不碰。
2. **`McpToolHandler` 和全部 128 个工具**：`#[tool_router]` / `#[tool]` 在 `impl McpToolHandler` 里生成固有方法，固有 impl 只能写在定义类型的 crate 里，所以 handler、`tool_router()` 合并与 (a) 工具必须一起搬，前提是上面的 `AppState` 先变成无 Tauri 类型。(b) 类工具留在 src-tauri 的做法（下一片用）：src-tauri 定义 `DesktopTools(McpToolHandler)` 并 `Deref` 到 handler（工具体里的 `self.state`、`self.caller_launch_record()` 一字不改），在它上面写 `#[tool_router]`，再把 `ToolRouter<DesktopTools>` 的每条 `ToolRoute` 用 `ToolRoute::new_dyn` 重新包成 `ToolRouter<McpToolHandler>`（`ToolCallContext` 字段全 pub）。`ToolRouter::list_all` 按名字排序，golden 不受合并来源影响。
3. **REST handler、`build_router`、`mcp_auth_middleware`、`mcp/handler.rs`**：都取 `State<AppState>` / `self.state`，跟着第 1 条走。
4. **组合根 `OS/lifecycle.rs` / `start()`、`ports.rs`、`test_support_app_state.rs`、`app_state_wiring_tests.rs`**：按约定留在 src-tauri，减少与 S1 的冲突。

**下一片的顺序建议**（每步单独提交，逻辑改动与搬移分开）：
1. S1 合入后：`AppState` 去掉 `notification_service` / `ccchan_service`；端口 trait 的 DTO（`NotificationRequest`、`NotificationTriggerResult`、`BrowserTabInfo`、`BrowserDomSnapshot`）纯搬移到新 crate 或 core；`event_payload_json` 去掉 `tauri::Error`（保持错误文本，ports_contract_tests 已钉住）。
2. `TerminalBackendState` 拆分（或 `AppState.terminal_backend` 换成 core 句柄）——这一步碰 `terminal_backend_state.rs` 与 `SessionCreator`，需要先补端口委托测试。
3. `LateServices` 按 C3 拆端口：Bot / Mesh / ACP / Automation / HeavyJob 的工具留在 src-tauri 当 (b)/(c)，其余 core 类型直接搬。
4. 端口 trait、`AppState`、`CollabCtx`、`backend_call*` 纯搬移进新 crate；然后 `McpToolHandler` + (a) 工具 + REST handler + 路由 + `mcp/handler.rs` 纯搬移（golden、REST 清单、`--color-moved` 照本节做法核对）；(b) 工具改挂 `DesktopTools` 适配。
5. `refactor_guard_tests` 中只依赖源码的部分随代码搬进新 crate；golden 测试跟 `McpToolHandler` 走，golden 文件原样 `git mv`。

**拿不准的点**：
- 扫描器在新 crate 里用 `cfg(any(test, feature = "guard-scan"))` 编译，`syn` / `proc-macro2` 是可选依赖。resolver 2 下 dev-dependency 打开的 feature 不进 src-tauri 的正常构建，但 `Cargo.lock` 里本 crate 的依赖列表会多出 `syn` / `proc-macro2`（无害，闭包护栏不受影响）。
- `DesktopLaunchSpec` 这个名字现在在宿主无关的 crate 里，留到工具与 REST handler 搬完再改名，避免现在改调用点。
- `pending_approval` 的可见性从 `pub(crate)` 放宽为 `pub`（跨 crate 必需），调用点没变。

### 8.2 S6 记录（第二片）

分支 `refactor/rb-s6b-appstate-ports`，基于 `dev/v0.13.10` @ `7c004c4f`（S1、S6 第一片、S7 已合入），收尾时合入 `08a2dc67`（S3）。**本片只改逻辑、不搬代码**：让 `AppState` 持有的每样东西都经端口 trait 或宿主无关类型到达 handler / 工具，下一片就能把 `McpToolHandler`、工具、REST handler、`build_router`、`mcp_auth_middleware`、`mcp/handler.rs` 纯搬移。行为不变；golden 与 `7c004c4f` 字节相同；REST 清单与单一归属护栏没放宽。

门禁（`CARGO_TARGET_DIR` 独立）：`cargo clippy -p cc-panes -p cc-panes-core -p cc-panes-orchestrator -p cc-panes-daemon -- -D warnings` 干净；`--all-targets --keep-going` 在 `7c004c4f` 上是 0 error / 30 条 warning（按「文件 + 信息」去行号比），本片之后集合逐条相同；`cargo fmt --all --check`；测试数见下。

| 步 | 提交 | 内容 |
|---|---|---|
| 审阅修订 | `255ecb3f` | 第一片 Codex 审阅：①（should-fix）扫描器只剔 `cfg(test)` / `cfg(all(test, ..))`，`cfg(any(test, feature = "guard-scan"))` 的 `guard_scan.rs` 被当成生产代码扫——新 crate 护栏与 src-tauri 合并视图都按文件显式排除，并断言它不在生产视图、但确实在模块树上；②（nit）锁文件解析器自检里唯一通往 `tauri-runtime` 的路径改成经过两条带版本的依赖（`name ver (source)`、`name ver`） |
| 事件名 | `f28a4584` | `event_payload_json` 不再借 `tauri::Error`：按 tauri 2.11 的 `#[error(..)]` 手写两条错误文本；`ports_tests` 仍拿真实 `tauri::Error` 的文本比对，升级改措辞会在那里失败 |
| DTO | ★`03e006ea` | 纯搬移：`NotificationRequest` / `NotificationTriggerResult`（含 `From<McpTriggerNotificationParams>`）→ `cc_panes_orchestrator::notification`；`BrowserViewport` / `BrowserElement` / `BrowserDomSnapshot` / `BrowserTabInfo` → `cc_panes_orchestrator::browser`。serde 属性逐字未改；src-tauri 原路径 re-export。唯一的可见性变化：`NotificationTriggerResult::{sent, skipped}` 改 `pub`（跨 crate） |
| 去字段 | `3927a96c` | `AppState` 去掉 `notification_service` / `ccchan_service`：没有工具读，`start()` 仍收这两个参数，直接交给 `TauriNotifier` / `TauriUi` |
| 终端端口 | `84a7db6d` | `AppState.terminal_backend: Arc<TerminalBackendState>` + `session_creator: Arc<dyn SessionCreator>` 合成一个 `Arc<dyn LaunchSessionBackend>`（S5 的 core 端口，字段名不变）。桌面实现就是 S5 的 `DesktopSessionBackend`（`TerminalBackendState` + `TauriSessionCreator`），`start()` 组装一次；`backend()` / `backend_kind()` 仍每次现读 `TerminalBackendState`，daemon 晚到接管照样立即可见。`CollabCtx`、`backend_call_for_state`、`open_terminal_tab` 的就绪探测 / 发命令、`AppRunnerTerminal`（建会话改走端口）都收端口；`open_terminal_tab` 直接调 core `launch_session`，旧签名包装 `create_launch_session` 只剩测试用（`#[cfg(test)]`） |
| 惰性服务 | `e90ee396` | `LateServices` 里 6 个 src-tauri 类型按用途拆开，见下 |
| 护栏 | `e5ef1569` | `app_state_holds_no_desktop_types`，见下 |
| 计数 | `e3565c5c` | §0 / §2 的基线更新为 131 / 81（第一片 Codex nit）：128 / 78 对 W0 基线 `ce79eb4d` 是对的，工作台的 `workbench_list_tasks` / `workbench_get_task` / `workbench_create_task` 是之后 `b1c2a909` 加的，现补进 §2.2 (a)，(a) 85、core 面 (a) 54。§8.2 第一片记录里的「128 个工具」是当时的原文，不改 |

**成为端口的（宿主无关一侧都在 `cc-panes-orchestrator` 或 core，生产代码受新 crate 护栏约束）：**

| `AppState` 里原来的东西 | 现在 | 桌面实现 |
|---|---|---|
| `terminal_backend: Arc<TerminalBackendState>`、`session_creator` | `terminal_backend: Arc<dyn LaunchSessionBackend>`（core `session_launch::ports`） | `DesktopSessionBackend` |
| `late_services.bots`（工具侧只在派发归属里取 Bot 名） | `late_services.bot_names: Late<dyn host_ports::BotNameLookup>` | `BotService::get(id).name` |
| `late_services.acp_chat` | `late_services.acp_chat: Late<dyn host_ports::AgentChatTitles>` | `AcpChatService::chat_title` |
| `late_services.notify_popup` | `late_services.notify_popup: Late<dyn host_ports::TurnClock>` | `NotifyPopupService::{note_transition, forget_session}` |
| `late_services.heavy_command_recorder` | `late_services.heavy_command_recorder: Late<dyn host_ports::HookCommandRecorder>` | `HeavyCommandRecorder::record_hook_event` |
| `late_services.bots` / `.bot_mesh`（Bot / Mesh 工具，属 (c) C3，留在桌面）、`.heavy_job_gate`（只有组合根用） | 宿主侧 `ports::DesktopLateServices`，放在新字段 `AppState.host: host_ports::HostExtensions`（按 `TypeId` 存、构造后只读的类型表），桌面工具经 `DesktopLateServices::of(&state)` 取；没放（非桌面宿主）按「服务未就绪」回错，与解析器返回 `None` 同口径 | — |
| `OrchestratorNotifier` / `BrowserControl` 的 DTO | 在新 crate（见上） | — |
| `event_payload_json` 的 `tauri::Error` | 手写文本 | — |

- `Late<T>` 放宽成 `T: ?Sized`，新增 `Late::erased(fn(Arc<T>) -> Arc<U>)`：同一个解析器换成 trait 对象视图，每次 `get` 仍只现查一次内层、不缓存，解析时机与原来逐次相同（`logging_late_services` / `logging_desktop_late_services` 两套记录器证明构造、克隆 `AppState` 都不解析，`build_router` 只解析 `mcp_hub` 一次）。
- `build_router` 不再碰 `HeavyJobGateState`：`/api/heavy-jobs` 的子路由由 `start()` 构造好放进 `BridgeSubRouters.heavy_jobs`，挂载路径仍在 `build_router` 里（REST 清单护栏照旧看得到 `.nest_service("/api/heavy-jobs", ..)`）。`heavy_job_gate_or_passthrough` 改收解析器 + 令牌。
- 新 crate 依赖 `cc-cli-adapters`（`HookCommandRecorder` 要 `CcPaneEvent`；它本来就在 core 的闭包里，闭包护栏不变）。

**护栏 / 测试：**
- src-tauri `app_state_holds_no_desktop_types`：按 AST 走 `AppState`、`LateServices`、`CollabCtx` 每个字段类型的路径段，三个结构体都必须被扫到。判定规则 `desktop_type_violations`（审阅后由精确名单改为规则）：任一段以 `tauri` 开头（`tauri::WebviewWindow`、`tauri_plugin_*`），或以 `Tauri` / `Desktop` 开头（`TauriUi`、`TauriNotifier`、`TauriSessionCreator`、`TauriBrowserControl`、`DesktopSessionBackend`、`DesktopLaunchEnvironment`、`DesktopLateServices` …），或在名单里（`AppHandle`、`WebviewWindow` / `Webview` / `Window`、`TerminalBackendState`、`SessionCreator`、`NotificationService`、`CCChanService`、`BotService`、`AcpChatService`、`BotMeshService`、`NotifyPopupService`、`HeavyJobGateState`、`HeavyCommandRecorder`、`BrowserTabManager`）。`desktop_type_rule_rejects_tauri_paths_and_desktop_adapters` 给规则配了 13 个反例与 7 个正例。
- 新增：`Late::erased` 每次经内层现查、拿到托管的同一个对象；`AppState::for_test` 把 `DesktopLateServices` 放进 `host`，拿掉后 `get_bot` / `list_contacts` 回 `BOT_SERVICE_UNAVAILABLE` / `ACP_HOST_UNAVAILABLE`；`HostExtensions` 单测（新 crate）。审阅后补：晚注册正向用例 `desktop_bot_and_mesh_resolve_after_late_registration`（Bot 注册前「未就绪」，注册并保存后同一个 handler 的 `get_bot` 返回它；`BotMeshService::new` 要 `AppHandle`，单测造不出实例，Mesh 只锁「每次调用都经 `host` 里的解析器现查」）；`build_router_serves_heavy_jobs_acquire_with_auth_and_token_rotation`（经生产 `build_router` 打 `/api/heavy-jobs/acquire`：带令牌透传、无令牌 401、轮换后旧令牌 401 新令牌通过）。
- 改写（断言不变）：换建会话边界的 5 处测试由 `state.session_creator = ..` 改为 `TestApp::state_with_creator(..)`（终端后端状态仍是同一份，指针断言改看 `TestApp::terminal`）；独立的就绪探测 / directive 夹具用 `test_session_backend(..)`；重负载门禁的回退测试直接给解析器。

**变异检查**（每次只改一处，跑后还原），全部被杀死：

| 变异 | 杀死它的测试 |
|---|---|
| 锁文件解析器对带 source 的依赖项把整串当包名 | `lock_parser_sees_transitive_and_versioned_entries`（旧 fixture 杀不死） |
| 生产视图不再排除 `guard_scan.rs` | `production_source_is_free_of_desktop_dependencies` |
| `AppState` 加一个 `#[cfg(any())]` 的 `Arc<TerminalBackendState>` 字段（编译期消失、扫描器看得见） | `app_state_holds_no_desktop_types` |
| 同上，字段类型换成 `Arc<tauri::WebviewWindow>` / `Arc<DesktopSessionBackend>` / `Arc<ports::TauriUi>`（审阅指出旧名单漏掉，三种各一次） | `app_state_holds_no_desktop_types` |
| 规则去掉 `tauri` 前缀 / `Tauri` 前缀 / `Desktop` 前缀（各一次） | `desktop_type_rule_rejects_tauri_paths_and_desktop_adapters` |

**Codex 审阅（MERGEABLE，无 must-fix）后修订**：① should-fix：护栏的精确名单漏掉 `Arc<tauri::WebviewWindow>`、`Arc<DesktopSessionBackend>`、`Arc<ports::TauriUi>`，改为上面的规则并配反例；② nit：补 Bot / Mesh 晚注册正向用例；③ nit：经 `build_router` 测 `/api/heavy-jobs/acquire` 的鉴权与令牌轮换；④ nit：§2 的计数改写为「基线更新」（128 对 `ce79eb4d` 是对的，工作台工具来自 `b1c2a909`），并订正只有 `workbench_get_task` 走 2 秒 UI 补 pane。

**测试数**（`7c004c4f` → 本片）：src-tauri lib 1207 → 1213（+3 端口 / 接线测试、+2 护栏；没有测试被删或迁走）；cc-panes-orchestrator 29 → 30（+1 `HostExtensions`）；cc-panes-daemon 133 通过（bin 测试，`--lib` 门禁不含它）；cc-panes-core 2602 通过 / 1 既知失败（`macos_privacy::spawned_child_inherits_our_responsibility`），集成测试 175，前后相同。没遇到 flaky。

**还挡着纯搬移的东西**（都不含 Tauri 类型，属于「定义在 src-tauri 文件里」而不是「需要重新设计」）：
1. **端口 trait 与 Tauri 实现同文件**：`ports.rs`（`OrchestratorUi` + `TauriUi`、`OrchestratorNotifier` + `TauriNotifier`、`Late` + `Late::from_tauri`、`LateServices::from_tauri`、`DesktopLateServices` 与 4 个窄端口的 src-tauri 实现）、`ui/browser_control.rs`（`BrowserControl` + `TauriBrowserControl`）、`session_ports.rs`（`SessionCreator` / `TauriSessionCreator` / `DesktopSessionBackend` / `DesktopLaunchEnvironment` 都留桌面）。下一片按文件拆：trait、`FrontendQuery` / `query_frontend` / `deliver_frontend_reply` / `events`、`Late`（不含 `from_tauri`，改成 src-tauri 的自由函数或扩展 trait）、`LateServices` 结构体进新 crate；Tauri 实现留下。
2. **`AppState` 里定义在 src-tauri 的宿主无关类型**：`StartLocks`（`orchestrator_service.rs`）、`dispatch_retry::RetryGate`、`AiPanelRegistry`（`ui/ai_panel.rs`；AI 面板工具是 (b)，但注册表本身无 Tauri）、`ReportDeliveryLocks` / `DirectiveDeliveryLocks` 类型别名。随 `AppState` 一起搬。
3. **(a) 代码引用的 src-tauri 小件**（都不碰 Tauri，纯搬移到 core 或新 crate）：`bot_service::BOT_CHAT_PREFIX`（`dispatch_attribution.rs`、`mesh_tools.rs`）、`session_prompt_service::{prompt_from_hook_payload, SESSION_LAST_PROMPT_EVENT}`（`rest_hooks.rs`、`ports::events`）、`TurnNotifyRegistry`（`start()` 交给状态 listener，做「本轮已富通知」去重）、`mcp_hub_handler::McpHubHandler`（`build_router` 的 `/mcp-hub`）、`bridge_auth::BridgeCredentials`（`bridge_credentials`，组合根用）。
4. **`build_router` 还有一处要拆**：CORS 用 `local_origin::is_allowed_local_origin`，该文件其余部分有 Tauri 引用，要把这个纯函数单独抽出来。
5. **`orchestrator_service.rs` 的 `use super::*` 星号导入**：工具文件经它拿到 `crate::services::*`、`crate::utils::*` 等；搬移时要换成显式 `use`（第一片的做法），工作量大但机械。

**下一片的确切清单**（逻辑与搬移分开提交，golden / REST 清单 / `--color-moved` 照第一片做法核对）：
1. 拆文件（逻辑不变）：`ports.rs` → 宿主无关部分 + `tauri_ports.rs`；`browser_control.rs` → trait + `tauri_browser_control.rs`；`Late::from_tauri` / `LateServices::from_tauri` / `DesktopLateServices::from_tauri` 改成 src-tauri 自由函数。
2. 小件下沉：`BOT_CHAT_PREFIX`、`prompt_from_hook_payload` / `SESSION_LAST_PROMPT_EVENT`、`TurnNotifyRegistry`、`McpHubHandler`、`is_allowed_local_origin` 进 core（或新 crate），src-tauri 原路径 re-export。
3. 纯搬移进新 crate：端口 trait、`events`、`FrontendQuery` 族、`Late` / `LateServices`、`AppState`、`CollabCtx`、`backend_call*`、`StartLocks`、`RetryGate`、`AiPanelRegistry`、两个 delivery-lock 别名。
4. 纯搬移：`McpToolHandler`（`mcp/handler.rs`）+ (a) 工具 + REST handler + `build_router` / `BridgeSubRouters` + `mcp_auth_middleware`；(b) / (c) 工具（browser、files/panes、AI 面板、ccchan、`gh_pr_merge`、bot、mesh）改挂 `DesktopTools` 适配（第一片 §8.2 第 2 条的做法），Bot / Mesh 工具经 `DesktopLateServices::of` 不变。
5. `refactor_guard_tests` 中只依赖源码的部分与 `app_state_holds_no_desktop_types` 随代码进新 crate；golden 测试跟 `McpToolHandler` 走，golden 文件 `git mv`。

**拿不准的点：**
- `AppState.host` 是类型表（`TypeId` → `Arc<dyn Any>`）：比给 `AppState` 加一个桌面专属字段更通用，但取值靠运行时类型，取不到时静默按「未就绪」处理。生产 `start()` 和 `for_test` 都放了 `DesktopLateServices`，新测试锁住「拿掉就回未就绪」。若下一片 `DesktopTools` 直接持有 `DesktopLateServices`，这个字段可以删掉。
- `terminal_backend` 字段名没改（类型已是 `LaunchSessionBackend`），为了少碰 S4 正在改的派发文件；搬移时可以顺手改名 `sessions`。
- 派发归属里的 Bot 名、Agent 对话标题原来就没有测试覆盖（测试里 `bots` / `acp_chat` 一直是未注册），本片的端口转发同样只靠类型检查与代码审阅。
- `NotificationTriggerResult::{sent, skipped}` 现在是 `pub`，宿主无关代码理论上可以自造结果；目前只有 `NotificationService` 调用。

### 8.2 S6 记录（第三片）

分支 `refactor/rb-s6c-move-surface`，基于 `dev/v0.13.10` @ `27e1e692`，中途合入 `86e9265e`（#267 S8a）与 `fc3facb4`（#266），收尾合入 `fc678070`（#268 S8b 设计）。**本片把 `McpToolHandler`、宿主无关的 MCP 工具、REST handler、`build_router`、`mcp_auth_middleware`、`mcp/handler.rs` 纯搬移进 `cc-panes-orchestrator`**（新模块 `cc_panes_orchestrator::service`，src-tauri 的 `orchestrator_service` 原路径 re-export）。先做 5 个使能提交（每个都能单独编译、测试通过），再做 1 个纯搬移提交。行为不变；golden 字节相同；REST 清单、单一归属护栏没放宽；生产代码没有 `std::thread::spawn`。

| 步 | 提交 | 内容 |
|---|---|---|
| E1 端口拆文件 | `8cb1e4e3` | `ports.rs` 拆成宿主无关的 `ports_shared.rs`（`events`、`PendingQueryMap`、`deliver_frontend_reply`、`event_payload_json`、`OrchestratorUi` / `OnEmitError` / `FrontendQuery*`、`OrchestratorNotifier`、`Late`、`LateServices`）和 Tauri 实现（`TauriUi`、`TauriNotifier`、`DesktopLateServices`、`host_ports` 的实现）。`Late::from_tauri` / `LateServices::from_tauri` 改成 src-tauri 的扩展 trait `FromTauri` |
| E2 拆出桌面件 | `228e72a1` | 要搬的文件里不搬的部分先拆出去：`TauriBrowserControl` → `ui/tauri_browser_control.rs`；`DesktopLaunchEnvironment` 并进 `session/launch_service.rs`；`retry_dispatched_task`（`impl OrchestratorService`）与 `ready_port` → `dispatch_retry_client.rs`；`browser_instruction_line` → `ui/browser_instruction.rs`；`unix_time_millis` 由 `lifecycle.rs` 移到 `transport/rest_hooks.rs`；`bridge_credentials` 由 `router.rs` 移到根模块 |
| 合并 | `c397ab19` | 合入 #266 / #267（S8a），无冲突 |
| E3 `DesktopTools` | `12fa22b0` | Bot（3）/ Mesh（2）/ 浏览器（12）共 17 个工具改挂 `pub(super) struct DesktopTools(McpToolHandler)`，用 `ToolRoute::new_dyn` 包回 `ToolRouter<McpToolHandler>`（`rehost_desktop_routes`）；`AppState.host_tools: HostToolRouter`（`fn() -> ToolRouter<McpToolHandler>`）由宿主注入，`router_for_surface(surface, host_tools)` = `tool_router() + host_tools`。golden 字节相同 |
| E4 测试夹具 | `c4b10d0c` | `AppState::for_test*` 改成 src-tauri 的扩展 trait `AppStateTestExt`（`AppState` 搬走后固有方法不能留在 src-tauri） |
| E5 WebView 闸门 | `9bad04e1` | `rest_hooks::emit_last_prompt` 原来直接调 `crate::webview_reliability::webview_emits_allowed()`；改成 `OrchestratorUi::emits_allowed()`（默认 `true`，`TauriUi` 返回原函数） |
| E6 护栏 | `2c369bfc` | 新 crate 护栏的 `Emitter` 由子串匹配改为完整标识符匹配（见「拿不准的点」） |
| **纯搬移** | ★`f7155720` | 见下；已加进 `.git-blame-ignore-revs`（`09c63c32`） |
| 合并 | `b5c92748` | 合入 `fc678070`（#268，只改 docs/123 §8.4），无冲突 |

**搬进新 crate 的**（`git show -M f7155720`：49 个文件 rename，重命名相似度 52%–100%，低的是小文件或测试块被拆走的文件）：
- `orchestrator_service/` 下：`context`、`create_worktree`、`admin/*`、`collaboration/{binding_tools, directives, plan_tools, reports}`、`dispatch/{dispatch, task_status}`、`dispatch_attribution`、`dispatch_retry`、`github_tools`、`mcp/handler`、`open_terminal_tab`、`session/*`（`history_tools`、`io_tools`、`launch*`、`status_wait`）、`ssh_machine_tools`、`tab_message_recovery`、`tab_messaging`、`transfer_tools`、`transport/*`（`auth`、`router`、`rest_*`）、`ui/{ai_panel, browser_control, browser_instruction, files_panes}`、`worker_permissions`、`worker_report_requests`、`worker_supervision`、`workbench_tools`、`workflow_tools` → `cc-panes-orchestrator/src/service/` 同名路径；`ports_shared.rs` → `service/ports.rs`。
- 根模块的宿主无关部分 → `service.rs`：数据模型与事件、`StartLocks`、`caller_launch_id_from_extensions`、`McpSurface` / `MCP_SURFACE_MOUNTS`、`HostToolRouter`、`McpToolHandler`、项目路径白名单。
- 其他：`services/session_prompt_service.rs` → `session_prompt.rs`；`services/mcp_hub_handler.rs`、`commands/dsh_workspace_sync.rs` → 新 crate 根；`services/local_origin.rs` → core `utils::local_origin`（文件里有 `tauri://` 字面量，新 crate 护栏按子串禁 `tauri`，放 core 不影响行为）；`BOT_CHAT_PREFIX` / `AUTOMATION_CHAT_PREFIX` 定义改到 `dispatch_attribution`，`bot_service` / `automation_service` re-export。
- 工具数：crate 里 114 个 `#[tool]`，src-tauri `DesktopTools` 17 个，合计 131（golden full 面 131、core 面 81，字节不变）。AI 面板、files / panes、`ccchan_say`、`gh_pr_merge` 本来就经 `OrchestratorUi` 端口，声明与函数体一起进了 crate。
- 搬移提交里的修补只有四类：`crate::services|models|utils::` → `cc_panes_core::`、`cc_panes_orchestrator::` → `crate::` 等路径；`pub(super)` / `pub(crate)` → `pub`（跨 crate）；测试要用的少数 `cfg(test)` 项改 `cfg(any(test, feature = "test-support"))`（src-tauri 作为 dev-dependency 打开该 feature）；用到 `TestApp` / `AppStateTestExt` 等桌面夹具的 7 个 `#[cfg(test)] mod tests` 块（`binding_tools`、`task_status`、`reports`、`dispatch`、`status_wait`、`directives`、`runner_tools`）与 `workflow_tools` 的两个测试模块声明逐字移到 src-tauri 原位置旁的 `*_desktop_tests.rs`，测试本体一字未改（脚本逐块比对）。

**留在 src-tauri 的，以及原因：**

| 留下的 | 原因 |
|---|---|
| `OrchestratorService`、`start()` / `lifecycle.rs`、`lease`、`host_coordinator.rs` | 组合根（S8a 刚改过；S8b 在 daemon 侧另有组合根） |
| `ports.rs`（`TauriUi`、`TauriNotifier`、`FromTauri`、`DesktopLateServices`、`host_ports` 实现）、`tauri_browser_control.rs`、`session_ports.rs` | Tauri / `TerminalBackendState` / `SessionCreator` 实现 |
| `bot_tools`、`mesh_tools`、`ui/browser_tools`、`desktop_tools.rs`（17 个工具） | 函数体用 `BotService`、`BotMeshService`、`BrowserOpenTabEvent`、`ScreenshotService`，经 `DesktopTools` + `new_dyn` 挂回去。**U3 仍待 S8b-0**：E3 在 #268 合入前已提交，按协调要求不重做，声明进 crate + `DesktopToolHost` 端口留给 S8b-0 |
| `dispatch_retry_client.rs` | `impl OrchestratorService`（src-tauri 类型） |
| `hooks/transition_listeners.rs` | 要 `TurnNotifyRegistry`，只有 `lifecycle` 用 |
| `bridge_credentials` | 用 `bridge_auth`，组合根才需要 |
| 全部测试文件、`test_support*`、上面 8 个 `*_desktop_tests.rs`、`refactor_guard_tests` 与 golden 文件 | 依赖 `TestApp` / 桌面夹具；golden 仍在 `src-tauri/.../testdata/`，护栏扫两棵树 |

**门禁**（`CARGO_TARGET_DIR` 独立）：
- `cargo clippy -p cc-panes -p cc-panes-core -p cc-panes-orchestrator -p cc-panes-daemon -p cc-panes-api -p cc-panes-web -- -D warnings` 干净；`cargo fmt --all --check` 干净。
- `--all-targets --keep-going`：基线 `27e1e692` 0 error / 33 条 warning（「文件 + 信息」去行号），之后同为 0 / 33，唯一差别是 `reports.rs` 测试里那条 `std::thread::spawn` 随测试块到了 `reports_desktop_tests.rs`。
- golden `mcp_tool_catalog.golden.json` 与基线字节相同；`rest_path_and_method_inventory_matches_source`、单一归属、`#[tool]` 唯一性、`sub_tool_routers` 照旧通过。护栏只改了扫描范围与路径：`scanned_tree_covers_declared_modules_only` 的期望文件按新位置列（20 个改列在新 crate 下），`app_state_holds_no_desktop_types` 改扫两棵树（三个结构体现在在 crate 里）；新 crate 护栏自检多列 `service.rs`、`service/transport/router.rs`、`service/workflow_tools.rs`。
- 测试（搬移前 `9bad04e1` → 搬移后）：src-tauri lib 1254 通过 / 5 忽略 → 1137 / 4，cc-panes-orchestrator 30 → 145 / 1 忽略（`--list` 按名字比对：一个不少，只有 `local_origin` 的 3 个随文件去了 core，另加 E6 的 1 个护栏单测）；cc-panes-core lib 2785 通过 / 1 既知失败（`macos_privacy::spawned_child_inherits_our_responsibility`），集成 `it` 175；cc-panes-daemon 191；cc-panes-api 16；cc-panes-web 290。没遇到 flaky。

**S8b 需要的：**
1. **U3（S8b-0）**：把 `DesktopTools` 的 17 个声明（Bot 3、Mesh 2、浏览器 12）搬进 crate，函数体走 `DesktopToolHost`；之后 `AppState.host_tools` / `HostToolRouter` / `rehost_desktop_routes` 可以删。#268 说的 36 个「桌面执行」工具里，其余 19 个（AI 面板、files / panes、`ccchan_say`、`gh_pr_merge` 等）的声明已经在 crate，函数体经 `OrchestratorUi`，S8b-0 只需决定它们是否也改走 `DesktopToolHost`。
2. daemon 侧的组合根：`OrchestratorService` / `start()` 的等价物（`build_router`、`McpToolHandler::for_surface`、`AppState` 构造都已在 crate）；`lease` / `host_coordinator` 按 S8a 的形状接。
3. `transition_listeners` 与 `TurnNotifyRegistry`：daemon 要状态转换通知就得把它们下沉（或给端口）。
4. `DesktopLaunchEnvironment` 现在定义在 crate 的 `session/launch_service.rs`（名字带 Desktop 但不含桌面类型）；S8b 若给 daemon 用，建议改名，并让 `app_state_holds_no_desktop_types` 的 `Desktop` 前缀规则继续成立。
5. `test-support` feature：src-tauri 测试要用的 crate 内部项暂经此 feature 公开；daemon 的测试如需同样的夹具可以复用。

**拿不准的点：**
- E6 放宽了新 crate 护栏对 `Emitter` 的匹配（子串 → 完整标识符），因为搬进来的 `workflow_tools` 用 core 的 `EventEmitter`（`UiEventEmitter` / `ui_event_emitter`）。`tauri::Emitter` 无论怎么引入都是独立标识符，`tauri` 子串规则也还在，所以实际拦截能力不变；配了正反例单测。
- `local_origin` 进了 core 而不是新 crate，纯粹因为新 crate 护栏禁 `tauri` 子串（CORS 白名单里有 `tauri://localhost`）。
- 大量 `pub(super)` 改成 `pub`：跨 crate 无法更窄；`cfg(any(test, feature = "test-support"))` 下多了几项公开 API。
- src-tauri 根模块用 `use cc_panes_orchestrator::service::*` 加一批 `#[cfg(test)]` 导入给测试的 `use super::*` 供名字，是过渡写法；测试迁进 crate 后可删。

### 8.2 S1 记录（编排租约）

分支 `feat/rb-s1-lease`，基于 `dev/v0.13.10` @ `7770d81f`。

**迁移号：V53，不是 V52。** 基线上 V52 已经是工作台（`workbench_*`，docs/118）。租约表按 §5.2 的列原样建在 V53：`name / owner_id / owner_kind / pid / started_at / heartbeat_at / epoch / protocol / released_clean`。同一条迁移插入种子行 `('orchestration', heartbeat_at = 1970-01-01, epoch = 0, released_clean = 1)`。种子行无主、算 clean：从来没有持有者，也就没有在途工作。重放靠 `CREATE TABLE IF NOT EXISTS` 加 `INSERT OR IGNORE`，不会覆盖已有的行。种子行**只由迁移插入**：运行时发现行不见了直接报错，不补种子（见下「审阅修订」第 2 条）。

**S4 用 V54，不改 V53。** 迁移只追加：dev 构建一旦跑过 V53，`schema_migrations` 里就记下了 53，之后再改 V53 的内容也不会重跑，补的列会悄悄缺失。另外 `launch_epoch` / `launch_started_at` 加在 `workflow_tasks` 上，和租约表没有关系，没有理由塞进同一条迁移。所以 §5.6 和 §8 S4 行已改成 V54。
**S2 / S8：** S2 在 `db_follower.rs` 里加了 `DAEMON_FOLLOWER_MIN_SCHEMA_VERSION = 51`（尚未合入）。S8 让 daemon 申请租约时，必须把这个下限提到 **53**（租约表所在版本），见 §5.4「下限」。

**实现**（core 不依赖 tauri，没有 `std::thread::spawn`）：
- `cc-panes-core/src/models/orchestration_lease.rs`：
  - 常量：`LEASE_HEARTBEAT_INTERVAL` = 10 秒，`LEASE_TTL` = 30 秒，`LEASE_CLOCK_SKEW` = 60 秒，`ORCHESTRATOR_PROTOCOL` = 1；
  - `lease_vacancy(row, now)`：判断 Free / Expired / Live；
  - `LeaseGrant::allows_exclusive_startup()`：只有「非续期、非过期接管、旧 `released_clean = 1`」才为真（§5.2）；
  - `lease_fence_clause(epoch_param, owner_param)`：fence 子句，见下。
- `cc-panes-core/src/repository/orchestration_lease_repo.rs`（`LeaseRepository`）：`try_acquire`、`heartbeat`、`release`、`holds`、`read`。调用方传入时钟，仓库在拿到连接、读完要判断的那一行之后才取时间，CAS 每次重试都重新取（审阅修订第 1 条）。
- `cc-panes-core/src/services/orchestration_lease_service.rs`（`LeaseService`）：
  - 固定一个持有者身份，时钟可注入；
  - 在内存里缓存当前 `LeaseFence`；
  - `tick()`：持有时心跳，没持有或刚丢时重新申请；
  - `LeaseHeartbeat`：先立即 tick 一次，之后每 10 秒一次；每次 tick 在 blocking 线程池上跑；`first_attempt()` 等第一次申请结束；`stop_and_release()` 发停止信号、等循环结束（在途的 tick 跑完）再释放（审阅修订第 3、4 条）。
  - `holds_fence(&LeaseFence)`：按调用方捕获的 epoch + owner 查库（审阅修订第 6 条）。
- 桌面 `OS/lease.rs` + `lifecycle.rs`：
  - 端口绑好、manifest 写好之后起租约任务，**不等待**，服务器立即 serve；只有驱动器经闸门等第一次申请结束（上限 10 秒），等待中收到 cancel 就不起驱动器（第二轮修订第 1 条）；
  - 退出：cancel 或服务器结束任一触发，租约任务停心跳 → **unclean** 释放（`released_clean` 保持 0），返回带类型的结局；`start()` 在 runtime 结束前 join 它；退出路径没有同步等待（第二轮修订第 2 条）；
  - 身份：`app_instance_id()`、`desktop`、pid、编排 `startedAt`；
  - 仓库经 `LateServices.orchestration_lease` 取（`lib.rs` 里 manage 了 `Arc<LeaseRepository>`）。

**与 §5.2 草案的差别：**
- **申请不是单条 UPDATE。** §5.2 要求返回旧的 `released_clean`，但 `UPDATE … RETURNING` 只能返回新值。所以改成两步：
  - 先读行；
  - 再以 `epoch`、`owner_id`、`heartbeat_at` 三者都等于读到的值为条件做 CAS 更新（`epoch + 1`、`released_clean = 0`）；
  - CAS 落空就重读，最多 4 次。
  - 两个连接同时抢时，SQLite 把写串行化，输的一方影响 0 行。
- **过期判断在 Rust 里做，不在 SQL 里比字符串。** 理由：`heartbeat_at` 可能是别的 RFC 3339 写法，也可能是垃圾值。写入一律用 UTC、固定微秒精度。
- **时钟偏差：**
  - 心跳超前当前时间 ≤ 60 秒：视为时钟回拨，仍算 Live；
  - 超前更多，或无法解析：算 Expired。远未来的时间不会把租约钉死。
  - 持有者的心跳和释放只看 `owner_id + epoch`，不看时间，所以时钟怎么跳，持有者都能续上。
  - 时钟前跳超过 30 秒时，别人可以接管。旧持有者下一次心跳失败，丢掉 fence；它之后的写入被 fence 挡掉。
- **释放清空全部持有者字段**（`owner_id`、`owner_kind`、`pid`、`started_at`），epoch 不变。同一持有者释放后再申请，拿到新的 epoch。
- **申请放在端口之后，与服务并发；只有驱动器等它。** 所有提前 return 的路径都不持有租约。§3.3 要求「租约 → 排空 → 端口」，这个顺序由 S8 在交接协议里调整。

**fence 子句（S4 直接用）：**
- 用法：`… WHERE <原条件> AND {lease_fence_clause(i, j)}`，`?i` 绑定 `fence.epoch`，`?j` 绑定 `fence.owner_id`。
- 生成的 SQL：`EXISTS (SELECT 1 FROM orchestration_leases WHERE name='orchestration' AND epoch=?i AND owner_id=?j)`。
- 它只查归属，不查新鲜度。过期但没人接管的租约仍然属于原持有者；接管必然让 epoch +1。
- 想先问一次再决定（S4 的前检 / 后检）：用 `LeaseService::holds_fence(&job.fence)`，传 job 捕获的 fence。它用的是同一个子句。`holds()` 只查当前缓存的 fence，缓存可能已经换成本进程更新的 epoch，不能用来验证旧 job。

**`orchestrator.leaseEnforce`：**
- 默认关。在 S1 里开和关都**不拦截任何东西**。
- 唯一的区别：「租约在别人手里」的日志级别从 info 提到 warn。
- 桌面拿不到租约（或者没 manage 仓库）时，照常起驱动器，照常用 `ExclusiveStartup`。
- 日志里记下 `exclusive_startup_allowed`，供 S4 / S9 对照。
- TS 类型加了 `leaseEnforce?`，没有设置界面。

**测试**（首版，审阅修订另见下）：core 新增 25 个，桌面新增 3 个。
- 申请 / 续期：
  - 种子行；
  - 首次申请（clean 交接）；
  - Live 时拒绝他人；同一持有者续期，epoch 不变；
  - 心跳让租约跨过 TTL 仍然 Live。
- 过期接管：接管后，旧持有者的心跳、释放、`holds` 全部落空。
- 释放：clean 释放；同一持有者释放后再申请拿到新 epoch；释放后旧 epoch 被 fence 挡掉。
- epoch：跨 12 轮接管和释放，严格 +1。
- 时钟：
  - 边界用字面量钉住（29 / 30 秒、60 / 61 秒）；
  - 回拨 50 秒仍 Live，持有者照常续期；
  - 2099 年的心跳可以被接管；
  - 前跳 5 分钟后被接管，旧持有者心跳失败；
  - 垃圾时间戳按过期处理。
- CAS：
  - 读到的心跳已变 → 落空；
  - 读到的 epoch 已变（同一时间戳又被申请、释放过一轮）→ 落空。
- fence 子句：挡住伪造的 owner、旧 epoch、已释放的租约、同一持有者的旧 epoch。
- V53 迁移：
  - 用文件 DB 删表，回到 V52，重开后表和种子行都在；
  - 持有中删掉 53 及以后的版本记录再重开，行逐字段不变，fence 仍然有效。
- 并发：
  - 两个 `LeaseService` 各开一条连接，打开同一个文件 DB，用 barrier 在 blocking 线程上同时申请：40 轮里每轮恰好一个赢（或者原持有者续期），另一个被拒；
  - 另有 30 轮，每轮换新的持有者身份，epoch 每轮恰好 +1。
- service：`tick` 的取得 → 续期 → 被接管 → 报 Lost → 重新取得；心跳失败立刻丢掉 fence；暂停时钟下心跳循环按 10 秒间隔续期。
- 桌面：
  - `start_desktop_lease` 第一个 tick 就取得租约，身份字段正确，`stop` 之后 clean 释放；
  - 租约被别人持有时，`enforce` 开和关都不拦截，`stop` 不动别人的租约；
  - 没 manage 仓库时返回 None。
- `orchestrator_settings`：`leaseEnforce` 默认关，能往返序列化。
- 既有测试 `migration_42_…` 的已应用版本列表补上了 53。

**变异检查**（改坏 → 跑 core `orchestration_lease` + `db::tests`，或桌面 `lease::tests` → 还原），共 28 种，全部被抓住。其中 2 种第一轮**存活**，补了测试之后才被抓住：
- M9：申请的 CAS 去掉 epoch 比较。原因：心跳时间戳比较几乎总能兜住。补了 `takeover_compares_the_epoch_it_read`。
- M19：心跳失败后不清 fence。原因：`tick` 随后的申请会顺带清掉。补了 `failed_heartbeat_drops_the_fence`。

其余 26 种（第一轮就被抓住）：
- 过期判断：TTL 边界 `>=` 改成 `>`；去掉偏差上限；偏差从 60 秒改成 600 秒；无法解析的时间算 Live。
- `allows_exclusive_startup`：不看是否过期接管。
- fence 子句：去掉 epoch；去掉 owner。
- 接管：去掉心跳 CAS；epoch 不 +1；不清 `released_clean`；Live 也接管；同一持有者走接管分支。
- 心跳：不比 epoch。
- 释放：不置 clean；不比 epoch；不清 owner。
- 行被删后不补种子（审阅修订后此项改为 F2：补种子即被抓住）。
- service：释放不清 fence；丢了租约不重新申请。
- 心跳间隔改成 20 秒。
- 种子行：`released_clean = 0`；没有种子行；重放用 `INSERT OR REPLACE`。
- 桌面：`stop` 不释放；`startedAt` 写错；心跳任务不 tick。

**门禁：**
- clippy `-D warnings` 通过。
- all-targets 报错集合与基线逐条相同：40 条，9 条 cc-panes、31 条 core，都是既有的。
- fmt 通过。
- golden 字节相同。
- `cargo test -p cc-panes --lib`：1214 → 1217，含 REST 清单和扫描护栏。
- core lib：2536 → 2561 通过，外加已知的 `macos_privacy` 环境性失败；`tests/it` 175 个通过。

**留给 S4：**
- 新列走 **V54**。
- `DispatchJob.lease_epoch` 取自 `LeaseService::fence()`。它是心跳 / 申请成功后的缓存，可能已经过时，所以真正的保证在 SQL 里：把 `lease_fence_clause` AND 进 claim、续期、结算、`bind_receipt`。
- 前检 / 后检用 `holds_fence(&captured)`，不要用 `holds()`。
- 现在 `LeaseService` 只活在 `lifecycle.rs` 的 `DesktopLease` 里，还没进 `AppState` / 驱动器。S4 要把它（或 `Arc<LeaseService>`）接进 `DurableWorkflowDispatcher` 和 `WorkflowService`。
- `leaseEnforce` 打开时的语义由 S4 定义。建议：不持有租约就不起驱动器，fence 落空时按「结算落空」处理。
- **S1 从不写 `released_clean = 1`。** 退出时驱动器只是 abort，并没有排空在途启动，所以桌面只做 unclean 释放。**clean 释放必须和排空一起由 S8 实现**：排空在途启动（§3.3）之后才允许 `release()`（clean）。在那之前，下一个持有者拿到的都是 `allows_exclusive_startup() = false`；桌面今天仍无条件用 `ExclusiveStartup`，这是 S1 刻意保留的现状，S4 / S9 按租约选恢复模式时要改。

#### 审阅修订（Codex 审阅 `12c3fdde` 后）

Codex 判定 `12c3fdde` 不可合入。下面逐条对应修改。每条都有一个测试，在 `12c3fdde` 的行为下会失败：用变异把 `12c3fdde` 的写法放回去，测试即失败。

**必须修：**
1. **延迟的竞争者会偷走健康的租约。**
   - 原因：`now` 在拿数据库互斥之前就取好了，CAS 重试时也一直沿用。B 在 t=1 取时间，卡住；A 在 t=70 心跳；B 恢复后看到的心跳比 `now` 超前 69 秒，超出 60 秒偏差，按过期处理，于是接管。
   - 修法：仓库改为接收时钟，在拿到连接、读完要判断的那一行之后才取时间，每次重试重新取。心跳和释放也是拿到连接之后才取时间。
   - 测试：
     - `a_delayed_contender_cannot_steal_a_freshly_renewed_lease`：文件 DB，两条连接；时钟钩子在 B 取时间的那一刻让 A 在另一条连接上心跳；
     - `every_acquire_retry_samples_the_clock_again`：第一次 CAS 落空，重试时必须用新的时间。
2. **运行时补种子会让 epoch 回到 0。**
   - 原因：行被删后补种子，epoch 从 0 重来，下一个持有者又拿到 epoch 1，旧的 (A, 1) fence 重新有效。
   - 修法：行缺失直接报错（fail closed），种子只由 V53 迁移插入。
   - 测试：`a_deleted_row_fails_closed_instead_of_restarting_the_epoch`，替换原来认可这条不安全路径的 `a_deleted_row_is_reseeded`。

**应该修：**
3. **心跳阻塞 runtime。**
   - 修法：`LeaseHeartbeat` 的每次 tick 走 `spawn_blocking`。循环先把在途的 tick 等完，再看停止信号；`stop_and_release` 发停止信号，等循环结束后才释放（释放也在 blocking 线程池上跑）。
   - 测试：
     - `a_slow_tick_does_not_block_the_runtime`：单线程 runtime，tick 被互斥卡住约 1 秒，50 毫秒的 sleep 仍按时完成；
     - `stop_waits_for_an_in_flight_tick_before_releasing`：在途的 tick 是一次被互斥卡住的申请。若 stop 不等它，释放时手里没有租约，卡住的申请之后又会拿到租约。
4. **租约只是排在驱动器之前，并没有在驱动器之前取得。**（第二轮修订第 1 条改为：不推迟 serve，只有驱动器等。）
   - 修法：`start_desktop_lease` 改为 async，等第一次申请结束（成功、被拒、出错都算，上限 10 秒）才返回；`lifecycle.rs` 在它之后才 `spawn_workflow_driver`。
   - 测试：
     - `desktop_lease_is_acquired_before_start_returns_and_released_clean_on_stop`：返回之后、不让出执行，立即检查 fence 和行；
     - `first_attempt_resolves_when_the_lease_is_held_elsewhere`：被拒也算一次申请结束。
5. **正常退出不保证 clean 释放。**（第二轮作废：S1 不做 clean 释放，见第二轮修订第 2 条。下面的安全性说法是错的，保留原文只为留痕。）
   - 修法：选「在退出路径上直接释放，有上限地等回执」。
     - `spawn_release_on_cancel`：cancel 一到，不等 axum 优雅排空，abort 驱动器 → 停心跳 → 释放 → 发回执；
     - `OrchestratorService::shutdown()` 发出 cancel 后，最多等 2 秒拿回执，超时打 warn（租约 30 秒后自然过期）；
     - 没有租约时立即丢掉回执发送端，`shutdown()` 不必等；
     - 服务器自己停下（没有 cancel）时，serve 返回后由 `LeaseShutdown::finish` 释放。
   - ~~为什么安全：释放之前驱动器已被 abort，所以 clean 释放时本进程不再写编排表。~~ **这条不成立**：abort 只是取消驱动器的 future，已经发出的启动（会话可能已建、回执可能已写）没有被排空；axum 上还在排空的 MCP 请求（`dispatch_task` 等）也会继续写编排表。把这种状态标成 `released_clean = 1`，会让下一个持有者以 `ExclusiveStartup` 立即重派，可能重复启动。所以第二轮改成 unclean 释放。
   - 测试：`cancel_releases_the_lease_and_acks_without_waiting_for_the_server`、`finish_releases_when_the_server_stops_without_cancel`、`no_lease_means_shutdown_does_not_wait`、`ack_wait_is_bounded`、`shutdown_waits_for_the_release_ack`（服务层：回执 200 毫秒后到，`shutdown()` 必须等到它）。
6. **`holds()` 查的是当前缓存的 fence，对 S4 来说 epoch 不对。**
   - 修法：新增 `holds_fence(&LeaseFence)`，按调用方捕获的 epoch 和 owner 查库。上面「fence 子句」和「留给 S4」已改成用它。
   - 测试：`holds_fence_checks_the_captured_epoch_not_the_cached_one`，走 A/1 → B/2 → A/3 的序列，A/1 必须失败。
7. **心跳返回 Err 时仍保留缓存的 fence。**
   - 修法：心跳和申请只要不是明确成功，都丢掉 fence（fail closed）。下一次 tick 会以续期的方式拿回同一个 epoch。
   - 测试：`a_heartbeat_or_acquire_error_drops_the_fence`。

**变异检查**（做法同上）：新增 17 种，全部被抓住。
- F1a：取时间放在拿连接之前，即 `12c3fdde` 的写法。
- F1b：取时间放在第一次读之前，且只取一次。
- F1c：重试时沿用第一次的时间。
- F2：补种子，即 `12c3fdde` 的写法。
- F3a：stop 用 abort，不等循环结束。
- F3b：tick 直接在 runtime worker 上跑。被 `a_slow_tick_…` 抓住；`stop_waits_…` 在这个变异下会死锁，进程被手动杀掉。
- F4a：start 不等第一次申请。
- F4b：第一次申请的信号在 tick 之前就发出。
- F5a：cancel 时不释放。
- F5b：`shutdown` 不等回执。
- F5c：cancel 时不 abort 驱动器。第一轮是挂住而不是失败，于是给测试里等驱动器的地方加了 5 秒上限，重跑后正常失败。
- F5d：服务器自己停下时不释放。
- F6：`holds_fence` 查缓存的 fence。
- F7a：心跳 Err 保留 fence，即 `12c3fdde` 的写法。
- F7b：申请 Err 保留 fence。
- M19′：心跳落空（`Ok(false)`）保留 fence。
- M26′：stop 不释放。
- M28′：心跳任务不 tick。

首版 28 种里，代码没变的 24 种在新代码上重跑，仍然全部被抓住。

**门禁：**
- clippy `-D warnings` 通过；all-targets 报错集合与基线逐条相同（40 条）；fmt 通过；golden 字节相同。
- `cargo test -p cc-panes --lib`：1217 → 1222。
- core lib：2561 → 2568 通过，外加已知的 `macos_privacy` 失败；`tests/it` 175 个通过。

#### 第二轮审阅修订（Codex 审阅 `ea6deae4` 后）

核心原语（第一轮 1、2、3、6、7）已确认修好。剩下的问题都在桌面生命周期的协调上。范围收窄：S1 保持行为中性，真正的排空和 clean 交接归 S8。本轮基于 `8e234719`（已合入 S5）。

1. **不推迟对外服务。**
   - 问题：上一版的顺序是 bind → manifest → mark_ready → 等租约（最多 10 秒）→ 驱动器 → 路由 → serve，而 CLI hook 的超时只有 750 毫秒。
   - 修法：
     - `start_desktop_lease` 改回同步，只起任务、不等待，服务器照常立即 serve；
     - 驱动器经 `spawn_gated_driver` 闸门起：等第一次申请结束（上限 10 秒）；等待期间收到 cancel 就不起；起之前再看一次 cancel；
     - 闸门关闭（`DriverGate::close`）后不会再起驱动器，已起的会被 abort。
   - 测试：
     - `serving_is_not_delayed_by_a_blocked_first_acquire`：用时钟钩子把第一次申请卡在数据库调用里，此时 HTTP 探针照样拿到 200，驱动器没起；放行后驱动器才起；
     - `cancel_during_the_first_acquire_skips_the_driver`；
     - `a_closed_gate_never_spawns_a_late_driver`；
     - `closing_the_gate_aborts_a_running_driver`。
2. **S1 不做 clean 释放。**
   - 修法：
     - 新增 `release_unclean`（仓库、服务）和 `LeaseHeartbeat::stop_and_release_unclean`：清掉持有者，`released_clean` 保持 0。
     - 选它而不是「停心跳等过期」，因为重启快：行立即空出来，重启后的桌面第一次 tick 就能拿到，不用等 30 秒、也不会在这期间打「被别人持有」。桌面今天无条件用 `ExclusiveStartup`、`leaseEnforce` 默认关，这两点不受影响。
     - 一个任务（`own_lease`）独占租约：cancel 或服务器结束（`DesktopLeaseRun::finish`）任一触发；先停心跳并等在途的 tick，再做 unclean 释放，上限 7 秒。
     - 结局带类型：`LeaseExit::{Released, NotOwned, Failed, Timeout}`。只有 `Released` 记「released」。
     - `start()` 在 serve 返回后 `finish()`，也就是在 runtime 结束前一定会 join 这个任务。
     - 去掉了 `shutdown()` 里 2 秒的同步等待和回执通道。cancel 一到，租约任务就自己释放，不等 axum 排空；进程先退出就让租约 30 秒后过期，这是尽力而为。
   - 第一轮第 5 条里「为什么安全」的说法是错的，已划掉并说明原因。clean 释放必须和排空一起做，列为 S8 的要求（见上面「留给 S4」最后一条）。
   - 测试：
     - `cancel_alone_releases_before_the_server_stops`；
     - `server_completion_alone_releases_unclean`；
     - `cancel_racing_server_completion_with_a_blocked_heartbeat`：心跳卡在数据库调用里时，cancel 和服务器结束同时触发；只释放一次，epoch 不变，结局 `Released`；
     - `a_failed_release_reports_failed`：表被改名，结局 `Failed`；
     - `a_lease_held_elsewhere_reports_not_owned`：别人持有时驱动器照起，结局 `NotOwned`；
     - `a_stuck_release_reports_timeout`；
     - core：`unclean_release_frees_the_lease_without_claiming_a_drain`。
3. **测试的写法。**
   - 交错全部用显式钩子强制：时钟钩子把指定的那次数据库调用卡住，并通过通道通知「已进入」。
   - 所有等待都有上限（5 秒），没有 sleep，不会挂住。
   - 连跑 40 次没有失败。`a_closed_gate_…` 第一次连跑时失败过一次：被 abort 的等待者已经丢掉了接收端，导致 `send` 返回 Err。已改为忽略 `send` 的结果。

**变异检查**：14 种，全部被抓住，没有一种挂住（每种上限 120 秒）。
- G1：闸门等待时不看 cancel。被 `cancel_during_the_first_acquire_…` 抓住，即「cancel 后不起驱动器」。
- G2：闸门不等第一次申请。
- G3：闸门不看 Closed。
- G4：close 不 abort 驱动器。
- G5：退出写 `released_clean = 1`。
- G6：NotOwned 报成 Released。
- G7：Failed 报成 Released。
- G8：释放不设上限。
- G9：租约任务不响应 cancel。
- G10：租约任务不响应服务器结束。
- G11：start 内联同步申请。被 HTTP 探针测试抓住。
- G12：stop 不等在途的 tick。
- C1：`release_unclean` 写 clean。
- C2：`release_unclean` 不比 epoch。

**门禁：**
- clippy `-D warnings` 通过。
- all-targets 报错集合与基线逐条相同（40 条）。第一次跑多出 2 条：测试专用的 `service` 字段和方法没人用，删掉后恢复。
- fmt 通过；golden 字节相同。
- `cargo test -p cc-panes --lib`：1205 → 1208。
- core lib：2599 → 2600 通过，外加已知的 `macos_privacy` 失败；`tests/it` 175 个通过。

#### 第三轮审阅修订（Codex 审阅 `c11c9f93` 后，只改测试）

Codex 没有发现生产代码需要修改。唯一的阻断是一个复现出来的测试抖动。
- **`closing_the_gate_aborts_a_running_driver` 抖动**：
  - 原因：`gate.settled()` 只说明闸门的等待者结束了，不说明驱动器已经被 poll 过。`close()` 可能在 `DropSignal` 构造之前就 abort 了驱动器，`done_tx` 于是被直接丢掉，没有发送。
  - 修法：驱动器构造好守卫后立即发一次启动握手，测试收到握手（有上限）之后才 `close()`。
- **两个 core 测试不再依赖调度：**
  - `stop_waits_for_an_in_flight_tick_before_releasing`：去掉 150 毫秒的 sleep 和不设上限的 recv。改用与桌面测试相同的时钟钩子，把第一次申请停在「已读到空闲行、尚未写入」的位置，并通过通道通知。然后：
    - 在 300 毫秒的有界窗口内确认 stop 没有结束（正确实现下不可能结束）；
    - 放行后 stop 返回 `Ok(true)`，行已空出，没有被重新申请。
  - `a_slow_tick_does_not_block_the_runtime`：去掉真实的 1 秒 sleep 和 600 毫秒的断言。在单线程 runtime 上用钩子停住 tick，另起一个任务并等它跑完，同时断言 tick 仍停在钩子里（`is_parked()`）。如果 tick 内联在唯一的 runtime 线程上，那个任务只能在钩子超时之后才跑，那时 `is_parked()` 已经是 false。
  - 剩下的 `tokio::time::sleep` 只在 `start_paused` 的测试里，用的是虚拟时间，结果是确定的。
- **连跑**（直接跑测试二进制）：
  - 桌面 `lease::tests` 共 11 个，200 次 0 失败；
  - core 中改写的 2 个加上 `heartbeat_loop_renews_every_interval`，200 次 0 失败；
  - core `orchestration_lease` 整组，30 次 0 失败。
- **变异**：三种都被抓住，没有挂住。
  - stop 不等在途的 tick → `stop_waits_…`；
  - tick 内联在 runtime 上 → `a_slow_tick_…`；
  - close 不 abort 驱动器 → `closing_the_gate_…`。
- **门禁**：
  - clippy `-D warnings`、all-targets 报错集合（与基线相同的 40 条）、fmt、golden 全部通过。
  - `cargo test -p cc-panes --lib` 1182 个通过（合入 S6 第一片之后的数；本轮没有增减测试）。
  - core lib 2600 个通过，外加已知的 `macos_privacy` 失败。
  - `tests/it` 175 个通过。整套第一次跑时 `task_verification::timeout_preserves_output_and_kills_descendants` 因机器负载超过 8 秒上限失败了一次，与租约无关；单独重跑 3 次、整套重跑 1 次都通过。
### 8.2 S7 记录

分支 `feat/rb-s7-control-proto`，基于 `dev/v0.13.10` @ `374cdd09`，实现提交 `a5b99458`。门禁：`cargo clippy -p cc-panes -p cc-panes-core -p cc-panes-api -p cc-panes-daemon -- -D warnings` 干净；`--all-targets --keep-going` 的错误集与基线相同（40 条，均为既有，按「文件 + 消息」比对，行号随编辑漂移）；`cargo fmt --all --check`；`mcp_tool_catalog.golden.json` 与基线字节相同；四个 crate 全部测试，只有既知的 `macos_privacy::spawned_child_inherits_our_responsibility` 失败。

**协议 v1（`cc-panes-api/src/control/`）**

| 方向 | `type` | 字段 | 说明 |
|---|---|---|---|
| W→D | `uiProviderHello` | `protocol`、`instanceId`、`capabilities`、`orchestratorProtocol`、`appVersion`、`bridgeEndpoint?` | 除 `protocol` / `instanceId` 外都可缺省 |
| D→W | `uiProviderWelcome` | `protocol`、`accepted`、`primary`、`host`（`daemon`/`desktop`/`none`）、`leaseEpoch?`、`capabilities`、`reason?` | 缺 `ui_provider_v1` 或 `protocol = 0` 时 `accepted = false` 并注销该连接；welcome 入不了队时 hello 不生效并关连接 |
| D→W | `uiCall` | `callId`、`tool`、`surface`（`core`/`full`）、`args`、`callerLaunchId?`、`deadlineMs` | 走定向队列；`deadlineMs` 是**写出时的剩余预算**，已撤销 / 已过期的不写出 |
| W→D | `uiResult` | `callId`、`ok`、`text?`、`error? {code, message, retryable}` | 只认发起连接的回执，迟到的丢 |
| D→W | `uiCancel` | `callId`、`reason`（`timeout`/`clientCancelled`/`hostChanged`） | 只为已写出的调用发；走独立的优先通道，容量 = 在途上限，必然入得了队 |
| W→D | `uiBusy` | `callId`、`reason?` | → `DESKTOP_NOT_READY` |
| D→W | `orchestratorEvent` | `event`、`payload` | 走广播、可丢，快照兜底；桌面只转发 §4.4 白名单里的事件名 |
| W→D | `launchAck` | `sessionId`、`tabId?` | 只认 primary，出 outbox |

- 能力常量：`ui_provider_v1`、`workflow_lease_v1`、`orchestrator_event_v1`；协议号 `CONTROL_PROTOCOL_VERSION = ORCHESTRATOR_PROTOCOL_VERSION = 1`。
- 错误码：`DESKTOP_NOT_RUNNING`、`DESKTOP_NOT_READY`、`DESKTOP_BUSY`（这三个 `retryable = true`）、`DESKTOP_DISCONNECTED`、`UI_CALL_TIMEOUT`、`UI_TOOL_FAILED`。`UiError::tool_error_text(tool)` 给出 §4.2 的 `isError` 文本。
- 解析：`ControlUplink::parse` / `ControlDownlink::parse` 先读 `type`；不属于本协议 → `Ok(None)`，交给原有解析器；属于本协议但字段坏了 → `Err`（留痕，不当成「不是我的」）。没有给 `ControlInboundMessage` / `DaemonControlMessage` 加任何变体，旧解析器即旧对端的行为。
- 快照：`GET /api/orchestrator/snapshot` → `{protocol, host {role, epoch?, port?, lifecycle}, workflows [{id, updatedAt}], pendingLaunches [{sessionId, payload}], pendingNotifications [{dedupeKey, title, body?, count, lastAtMs}]}`，列表都可缺省。路径常量在 core `daemon_client::ORCHESTRATOR_SNAPSHOT_PATH`，api 重导出。
- 金样：`cc-panes-api/testdata/control_v1/*.json`（每种消息至少一份，`uiResult` 成功 / 失败各一份，外加快照）。`fixtures` feature 把它们暴露给 daemon 与桌面的 dev-dependency，双侧用同一份字节。改协议时 `CC_PANES_BLESS_CONTROL_GOLDEN=1` 重写，再在评审里看 diff。

**daemon**
- `ui_provider.rs`：`UiProviderRegistry` + `DirectedQueue`（每条 control 连接一条 `mpsc(64)`，在 `handle_control_ws` 的 select 里和广播并列排空）。`call()`：没有 primary → `DESKTOP_NOT_RUNNING`；`try_send` 满 → 立刻 `DESKTOP_BUSY`，不入队、不登记 pending、不会晚到；`deadline + 2s` 超时 → 发 `uiCancel{timeout}`、返回 `UI_CALL_TIMEOUT`；调用方 drop future → drop guard 发 `uiCancel{clientCancelled}`；连接断开 → 绑在它上面的 pending 全部 `DESKTOP_DISCONNECTED`。welcome 在注册锁内入队，一定排在该连接的任何 `uiCall` 之前。
- 选主（§4.3）：primary = `hello_seq` 最大的已接受连接；重发 hello 刷新顺位；断开后自动顺延；在途调用不迁移；`kind != desktop` 的连接发 hello 被忽略。
- `orchestrator_control.rs`：`OrchestratorControl { providers, outbox, host }`、`LaunchOutbox`（内存、按 `sessionId` 覆盖、`launchAck` 或会话退出时移除）、快照路由。宿主状态恒为 `none` / `stopped`、`workflows` 为空——S8 填。
- `ControlEventEmitter`（`control_notifier.rs`）：core `EventEmitter` → `WsEmitter::publish_orchestrator_event`，绕开 `emit` 的 sessionId 守卫。S8 / S9 才装到宿主服务上。
- `call()`、`outbox().push()` 在生产二进制里还没有调用方（S8 的 `call_tool` 拦截点、S9 的 `announce_launch`），用 `cfg_attr(not(test), allow(dead_code))` 标出，与 `ws_emitter.rs` 的既有做法一致。

**桌面**
- 设置 `orchestrator.host`：`"desktop"`（默认）| `"auto"`，其他值由 `merge_missing_defaults` 修回 `desktop`。环境变量 `CC_PANES_ORCHESTRATOR_HOST` 覆盖留给 S8（§8 S8 行）。前端类型 `web/types/settings.ts` 没加字段：文件正好在 500 行棘轮上限，而本步没有 UI。
- `services/ui_provider_link.rs`（不依赖 tauri）：`UiProviderSession` 把下行变成动作（`Emit` / `PullSnapshot`），在 tokio 任务里执行 `uiCall`（自带 `deadlineMs` 超时 → `uiResult{UI_CALL_TIMEOUT}`），`uiCancel` 与断线都 `abort` 任务且不回传结果，重复 `callId` 只执行一次。
- 工具分发经 `UiToolDispatcher` 端口。**本步没有接真实的 (b) 工具**：`McpToolHandler::call_tool` 需要 rmcp 的 `RequestContext`（带 peer），桌面侧要么起进程内 MCP 回环、要么按名字直调 `#[tool]` 方法，两种都要动 `orchestrator_service/mcp`，而 S6 正把它搬进 `cc-panes-orchestrator`。默认 `UnwiredUiToolDispatcher` 对每个调用回 `uiBusy`（→ `DESKTOP_NOT_READY`，可重试），不会假装成功；S8 在组合根调 `set_ui_tool_dispatcher`。
- `terminal_daemon_control_link.rs`：每次连上时，只有 `orchestrator.host != desktop` 才建会话、发 hello（在 hidden / sharedMcpUrls 补发之后）；开关关闭时本协议的下行直接落到旧解析器（即被忽略），行为与旧桌面相同。welcome 被接受后在阻塞池里拉一次快照：每个工作流发一次本地 `workflow-changed {id}`，每个待播报启动发一次 `orchestrator-launch-task`（原 payload）。`orchestratorEvent` 按原事件名、原 payload `app.emit`，受 WebView 门禁约束。hello 不声明 `workflow_lease_v1`（S1 的租约语义落地前声明它，daemon 会以为可以驱动）。`launchAck` 的发送函数已备好，前端建完标签后的回执接线随 S9。

**没有登记进 `boundary_events.rs`**：那张表管的是终端 daemon 的事件族，TS 镜像（`daemonEventContract.ts`）与扫源测试按 `ControlInboundMessage` / `DaemonControlMessage` 的变体核对。协议 v1 另有自己的契约：api 的金样测试要求每个 `TYPES` 都有金样，daemon 测试要求每份上行金样都被协议处理器消费（不落到旧解析器），桌面测试要求每份下行金样都被会话处理。

**测试**（基线 → 本步）：cc-panes-api 3 → 15；cc-panes-daemon 99 → 126；cc-panes-core 2748 → 2750（+1 设置、+1 快照客户端）；cc-panes lib 1197 → 1214。
- 契约：金样逐字节等于 Rust 规范值并能解析回同一个值、序列化后再解析不变、上下行不串、关键键名单独钉住；最小 hello / 新版 hello（多字段、未知能力）/ 未知枚举值 / 旧 daemon 的残缺快照都按降级解析。
- 旧对端：daemon `legacy_inbound_parser_ignores_every_protocol_v1_uplink`（每份上行金样在旧 `ControlInboundMessage` 里都是 `Unknown`）；桌面 `legacy_parser_ignores_every_protocol_v1_downlink`（每份下行金样在旧 `parse_control_event` 里都是 `None`）。
- 超时 / 取消 / 忙：daemon 侧 `timeout_returns_ui_call_timeout_and_cancels_on_the_desktop`（等满 deadline + 宽限）、`dropping_the_call_future_sends_client_cancelled`、`completed_call_does_not_send_a_cancel`、`full_queue_returns_desktop_busy_without_dropping_anything`（已入队的仍在且有序，被拒的从未入队，排空后恢复）、`busy_reply_is_desktop_not_ready`、`closed_queue_is_desktop_disconnected`；桌面侧 deadline、取消（分发 future 被 drop、无结果）、未就绪、未接线分发、断线中止。
- 多窗口 / 多实例：`multi_instance_picks_exactly_one_primary_by_latest_hello`（调用只到 primary、非属主回执无效、primary 断开时在途调用 `DESKTOP_DISCONNECTED` 且不迁移、顺延后可用）、`re_hello_makes_an_instance_primary_again`、web 连接的 hello 不注册（单元 + 真实 WS）、`launchAck` 只认 primary。
- 重连 + 快照：真实监听 + tokio-tungstenite 的 `reconnect_fails_in_flight_calls_and_snapshot_survives_until_acked`（断线 → 在途调用 `DESKTOP_DISCONNECTED` → 注销 → 重连 hello 重新成为 primary → 快照仍带断线期间的启动 → primary `launchAck` 后出队）；桌面侧 `reconnect_starts_a_fresh_session_that_pulls_the_snapshot_again`、`snapshot_replays_workflows_and_pending_launches_as_local_events`；core 快照客户端（带 token、404 → `None`、401 → 错误）。

**变异检查**（每次只改一处，跑对应 crate 的测试后还原）：

| 变异 | 杀死它的测试 |
|---|---|
| api `ControlUplink::parse` 不再按 `TYPES` 过滤（认领旧消息） | `legacy_and_unrelated_messages_are_not_claimed`、`every_golden_round_trips_through_parse` |
| `DESKTOP_BUSY` 不再 retryable | `retryable_flag_follows_the_error_code` |
| `callerLaunchId` 线上改名 | `golden_fixtures_match_canonical_values`、`every_golden_round_trips_through_parse` |
| `UiCancelReason` 去掉 `#[serde(other)]` | `unknown_enum_values_from_newer_peers_degrade` |
| primary 改成最早 hello | `multi_instance_picks_exactly_one_primary_by_latest_hello`、`re_hello_makes_an_instance_primary_again`、`launch_ack_only_counts_from_the_primary` |
| 队列满时不报 BUSY（入不了队也登记 pending 干等） | `full_queue_returns_desktop_busy_without_dropping_anything` |
| drop guard 不发 `uiCancel{clientCancelled}` | `dropping_the_call_future_sends_client_cancelled` |
| 超时不发 `uiCancel{timeout}` | `timeout_returns_ui_call_timeout_and_cancels_on_the_desktop` |
| 去掉 2 秒宽限 | 同上（断言等满 deadline + 宽限） |
| 接受非属主连接的 `uiResult` | `multi_instance_picks_exactly_one_primary_by_latest_hello` |
| `uiBusy` 映射成 `UI_TOOL_FAILED` | `busy_reply_is_desktop_not_ready` |
| web 连接的 hello 也注册 | `hello_on_a_web_connection_is_ignored`、WS `hello_on_a_web_connection_gets_no_welcome` |
| `launchAck` 不查 primary | `launch_ack_only_counts_from_the_primary` |
| outbox 重复放入时追加而不是覆盖 | `outbox_keeps_order_replaces_in_place_and_removes` |
| 快照不带 outbox | `snapshot_reflects_host_state_and_outbox`、WS 重连测试 |
| `handle_control_ws` 退出时不注销连接 | WS `reconnect_fails_in_flight_calls_and_snapshot_survives_until_acked` |
| `handle_control_ws` 不走协议处理器 | WS 重连测试、`desktop_hello_is_welcomed_and_serves_a_ui_call_over_the_socket` |
| `ControlEventEmitter` 什么也不发 | `orchestrator_events_reach_control_subscribers_without_a_session_id` |
| 非法 `host` 不修回 `desktop` | `orchestrator_host_round_trips_and_invalid_values_fall_back_to_desktop` |
| 默认 `host` 改成 `auto` | 同上 + `missing_fields_fall_back_to_defaults` |
| 快照客户端把 404 当错误 | `orchestrator_snapshot_is_fetched_with_auth_and_absent_on_legacy_daemons` |
| 快照客户端不带 token | 同上 |
| 桌面无视 `host` 设置总发 hello | `hello_is_gated_by_orchestrator_host_setting` |
| 桌面声明 `workflow_lease_v1` | `hello_declares_only_implemented_capabilities` |
| `uiCancel` 只摘表不 abort | `cancel_aborts_the_call_and_suppresses_its_result` |
| 会话 drop 时不 abort | `dropping_the_session_aborts_in_flight_calls` |
| 重复 `callId` 执行两次 | `duplicate_call_ids_are_dispatched_once` |
| 被拒的 welcome 也拉快照 | `rejected_welcome_does_not_pull_a_snapshot` |
| 快照补播丢掉待播报启动 | `snapshot_replays_workflows_and_pending_launches_as_local_events`、`reconnect_starts_a_fresh_session_that_pulls_the_snapshot_again` |
| 未就绪回成 `uiResult` 失败 | `not_ready_answers_ui_busy`、`unwired_dispatcher_answers_busy_not_success` |
| 桌面 deadline 到期什么也不回 | `desktop_deadline_gives_up_with_ui_call_timeout` |

共 34 个变异：30 个直接被杀死；1 个（outbox 去掉 `return`）编译不过，改写成「查找永不命中」后被 `outbox_keeps_order_replaces_in_place_and_removes` 杀死（两者都计入上表，共 31 行）；3 个存活，逐个核对后都是等价变异：
- `welcome.primary` 写成 `accepted`：被接受的 hello 一定拿到最大的 `hello_seq`，所以那一刻它必然是 primary，两者恒等。
- 断线时不显式发 `DESKTOP_DISCONNECTED`：`PendingCall` 被移除后 reply 发送端一起 drop，`call()` 走 `RecvError` 分支，返回的错误码和文案完全相同。显式发送保留，只为可读性。
- 桌面任务在「已被取消」时仍发结果：取消路径本身会 `abort` 任务，这个检查只在「分发刚好完成、还没摘表」的竞态窗口里起作用，单元测试无法稳定构造。
- 另有一处没有单元测试覆盖：control link 里 `ui_provider_enabled(&app_handle)` 的接线本身（需要 `AppHandle`）。判定函数 `ui_provider_link::ui_provider_enabled` 有测试（T1），接线是一行 `.then(..)`。

**拿不准、需要审阅者留意的：**
- `orchestratorEvent` 的 payload 是 `serde_json::Value`，转发后对象键按字母序（`Value` 默认不保序），不是 §4.4 说的「原 payload 字节」。前端按字段读，不受影响；真要逐字节，需要开 serde_json 的 `raw_value` 并放弃 tag 枚举。
- primary 切换时不会给被降级的连接补发 welcome（`primary=false`）；桌面目前不依赖这个字段做决定。S8 若需要，可以在 `register` 里给其余 provider 推一条更新。
- `/api/daemon/status` 没加 `capabilities`：S7 的 daemon 不能当宿主，不应声明 `orchestrator_host_v1`。桌面靠「发了 hello 没收到 welcome」识别旧 daemon，不需要提前探测。
- 设置改动在 control link 下次（重）连时生效，不会热切换。

#### 评审修复（第二轮）

Codex 评审判为不可合并。`git merge --no-ff origin/dev/v0.13.10` 是空操作（dev 仍在 `374cdd09`，分支已包含）。下面每一项都带「没有修复就失败」的测试，并做了变异检查。上文描述与此处冲突时以此处为准。

**必修 1：超时 / 取消后的调用仍可能被执行。** 原来 `call()` 超时或被 drop 时只摘 pending、`try_push` 一个 `uiCancel`；队列满时取消丢了，原 `uiCall` 仍在队里，桌面收到后又起算一整段 `deadlineMs`。现在：
- 定向队列分两条通道：普通帧 `Outbound::{Text, Call{call, expires_at}}`（容量 64），`uiCancel` 走独立优先通道。写端 `DirectedReceiver::next(&registry)` 用 `biased` select 先排空取消。
- `uiCall` 在**出队时**才序列化：`prepare_call` 查 pending 还在、属于本连接、未过期，才标 `sent = true`，并把 `deadlineMs` 改写成此刻剩余预算（至少 1ms）。已撤销或已过期的调用被压下，永不写出。采用的是剩余预算方案，不是 epoch 毫秒，因为不依赖两侧时钟。
- `cancel()` 只为 `sent` 的调用发 `uiCancel`。没写出的不用发（写端会压下）。
- 取消必然入队：每个 provider 有在途上限 `MAX_IN_FLIGHT_PER_PROVIDER = 32`，计入「pending 调用 + 已入取消通道、未写出的 `uiCancel`」；取消通道容量也是 32；写端写出一条取消就 `cancel_written` 归还名额。
- 测试：
  - `withdrawn_calls_stuck_in_a_saturated_queue_are_never_transmitted`：满队列里一个超时、一个被 drop，排空后只有 welcome，也没有多余的 `uiCancel`。
  - `cancel_of_a_sent_call_is_delivered_ahead_of_a_saturated_queue`。
  - `deadline_is_rewritten_to_the_remaining_budget_at_send_time`。
  - `call_that_expired_in_the_queue_is_suppressed`。

**建议 2：在途上限。** 见上。`in_flight_limit_bounds_outstanding_calls_per_provider` 覆盖三点：超限返回 `DESKTOP_BUSY`；未写出的取消占名额；写出后名额归还。

**建议 3：桌面重复投递。** `UiProviderSession` 用 `CallTable{running, finished(FIFO 1024)}`（先进先出淘汰，不是 LRU；见下文「S8 前置修复」的去重说明）。完成或取消（包括取消先于调用到达）都记入历史，`seen()` 命中就忽略。测试：`duplicate_arriving_after_completion_is_not_executed_again`、`call_arriving_after_its_cancel_is_not_executed`、`finished_call_history_is_bounded`。

**建议 4：登记以 welcome 入队为条件。** `register` 先在锁内推 welcome，入队成功才登记。失败时：
- 撤掉该连接原有登记（primary 回落到别的连接，在途调用 `DESKTOP_DISCONNECTED`）；
- 返回 `WelcomeNotQueued`；
- `handle_text` 返回 `UplinkOutcome::Close`，`handle_control_ws` 断开连接，桌面重连后重新 hello。

测试：`re_hello_against_a_saturated_queue_rolls_back_and_deregisters`、`hello_whose_welcome_cannot_be_queued_closes_the_connection`。

**建议 5：快照补播围栏。** 每次 welcome 发出的 `PullSnapshot` 都带一张 `SnapshotTicket`；会话 drop（断线）时作废全部票。补播在 `ticket.apply_if_current` 内、持围栏锁执行。测试：
- `snapshot_responses_completing_out_of_order_apply_only_the_newest`；
- `snapshot_arriving_after_disconnect_is_dropped`。

**建议 6：补播不抢焦点。**
- 桌面给快照里的待播报启动加 `replayed: true`。
- 前端 `isQuietLaunch`（`silent` 或 `replayed`）的启动遵守以下规则：
  - 不切布局、不切视图、不弹落位提示；
  - 重复启动不 `selectTab`；
  - 落位经 `placeWithoutFocus` 执行：前后记下并恢复各布局面板的 `activeTabId` 与活动面板。原来空着的面板保持新标签激活，新分出的面板不受影响。
- 新文件 `web/hooks/orchestratorLaunchFocus.ts`，`useOrchestratorListener.ts` 由 413 行增至 419 行（棘轮 471）。
- vitest：
  - `replayed 启动落位但不改当前面板的选中标签`；
  - `placement=silent 分屏落位也不移动活动面板与选中`；
  - `replayed 的重复启动不把已存在的标签切到前台`。

**建议 7：每份快照一次对齐。** 快照补播改为恰好一次 `workflow-changed {id: null, source: "snapshot", workflowIds}`，空快照也发。前端收到任何 `workflow-changed` 都整表重查，所以断线期间删掉的工作流也会被清掉。测试：`snapshot_reconciles_workflows_once_and_marks_replayed_launches`、`empty_snapshot_still_reconciles_the_workflow_table`。

**建议 8：事件名白名单。** 桌面只转发 `FORWARDED_EVENTS`：`workflow-changed`、`orchestrator-launch-task`、`task-binding-changed`、`orchestration-pipe-event`、`history-updated`、`plan-recorded`。其他事件名 warn 后丢弃，比如往返查询类的 `orchestrator-query-panes` 和确认框 `orchestrator-confirm-gh-merge`。测试：`orchestrator_events_outside_the_allowlist_are_dropped`、`forwarded_event_names_match_their_owners`。

**测试数**（上一轮 → 本轮）：cc-panes-api 15 → 15；cc-panes-daemon 126 → 133；cc-panes-core 2750 → 2750（仍只有既知的 `macos_privacy` 失败）；cc-panes lib 1214 → 1222；前端 `useOrchestratorListener.test.tsx` +3（全量 vitest 923 个文件、8023 个通过）。门禁同上一轮：clippy `-D warnings` 干净、all-targets 错误集仍是基线 40 条、fmt、MCP 金样字节不变、`tsc --noEmit` 干净。

**变异检查（本轮 27 个，26 个被杀死）：**

| 变异 | 杀死它的测试 |
|---|---|
| 写端照发已撤销的调用 | `withdrawn_calls_stuck_in_a_saturated_queue_are_never_transmitted` |
| 写端照发队列里已过期的调用 | `call_that_expired_in_the_queue_is_suppressed` |
| `deadlineMs` 不改写成剩余预算 | `deadline_is_rewritten_to_the_remaining_budget_at_send_time` |
| 不标 `sent`（已写出的调用不发取消） | 超时 / drop 取消测试、`cancel_of_a_sent_call_is_delivered_ahead_of_a_saturated_queue` |
| 没写出的调用也发 `uiCancel` | `withdrawn_calls_stuck_in_a_saturated_queue_are_never_transmitted`、`call_that_expired_in_the_queue_is_suppressed` |
| 取消改走可满的普通队列 | `cancel_of_a_sent_call_is_delivered_ahead_of_a_saturated_queue` |
| 去掉在途上限 | `in_flight_limit_bounds_outstanding_calls_per_provider` |
| 未写出的取消不占名额 | 同上 |
| 写出取消后不归还名额 | 同上 |
| welcome 入不了队仍登记 | `re_hello_against_a_saturated_queue_rolls_back_and_deregisters`、`hello_whose_welcome_cannot_be_queued_closes_the_connection` |
| 失败的重发 hello 保留旧登记 | `re_hello_against_a_saturated_queue_rolls_back_and_deregisters` |
| welcome 失败不要求关连接 | `hello_whose_welcome_cannot_be_queued_closes_the_connection` |
| 桌面忽略已完成历史 | `duplicate_arriving_after_completion_is_not_executed_again` |
| 取消先到时不记历史 | `call_arriving_after_its_cancel_is_not_executed` |
| 历史不淘汰 | `finished_call_history_is_bounded` |
| 围栏永不拒绝 | `snapshot_responses_completing_out_of_order_apply_only_the_newest`、`snapshot_arriving_after_disconnect_is_dropped` |
| 断线不作废票 | `snapshot_arriving_after_disconnect_is_dropped` |
| 新拉取不取代旧票 | `snapshot_responses_completing_out_of_order_apply_only_the_newest` |
| 白名单关闭 | `orchestrator_events_outside_the_allowlist_are_dropped` |
| 空快照不对齐 | `empty_snapshot_still_reconciles_the_workflow_table` |
| 补播启动不带 `replayed` | `snapshot_reconciles_workflows_once_and_marks_replayed_launches` |
| 重复的补播启动仍 `selectTab` | vitest「replayed 的重复启动不把已存在的标签切到前台」 |
| 安静启动不经 `placeWithoutFocus` | vitest「replayed 启动落位…」「placement=silent 分屏落位…」 |
| `isQuietLaunch` 不认 `replayed` | vitest「replayed 启动落位…」 |
| 不恢复活动面板 | vitest「placement=silent 分屏落位…」 |
| 不恢复面板选中标签 | vitest「replayed 启动落位…」 |

存活 1 个：`handle_control_ws` 收到 `UplinkOutcome::Close` 时 `continue` 而不是 `break`。真实 WS 测试里写端一直在排空定向队列，构造不出「welcome 入不了队」。判定逻辑（返回 `Close`、撤销登记）由上面的单元测试锁住，服务器循环里只剩一行 `=> break`。

---

#### 第二轮 Codex 复审（2026-12-14，MERGEABLE）

- 原 must-fix（排队中已撤回 / 超时的调用仍被发出）确认修复；取消通道名额无泄漏（pending 移除与取消计数同锁，断线清零）。
- **S8 前必须解决（should-fix）**：出队后超时竞态。剩 100 ms 的调用已序列化，随后 socket 写或桌面端读卡住 3 s；daemon 在 2 s 宽限后向调用方报超时，桌面端之后先收到 `uiCall` 再收到 `uiCancel`，仍会以新的 100 ms 预算执行。相对截止时间解决了时钟偏差，但解决不了传输延迟。今天不可达：生产中没有 daemon 调用方，`host=auto` 时桌面端 dispatcher 也返回 `uiBusy`。S8 需要的保证可选：桌面端执行前的确认握手，或调用方以「可能已执行」处理超时（幂等 / 结果对账）。
- 已完成 id 表是 FIFO 而非 LRU；淘汰后理论上可重放旧的已取消 id，但当前 daemon id 唯一、不重试、连接有序，不可达。S8 若引入重试须改为带代际的去重。

（以上两条均已在下一节处理。）

#### S8 前置修复：出队后超时竞态

分支 `fix/rb-s7-dequeue-race`，基于 `dev/v0.13.10` @ `1371e7a8`。

**问题**（上节 Codex 复审）：`deadlineMs` 是写出时的剩余预算。剩 100 ms 的 `uiCall` 已经序列化，随后 socket 写或桌面读卡住 3 s。daemon 在超时后向调用方报 `UI_CALL_TIMEOUT`、发 `uiCancel`；桌面之后先收到 `uiCall`，以新的 100 ms 预算执行，再收到 `uiCancel` 时工具可能已经做完了。相对期限解决了时钟偏差，但解决不了传输延迟：只要「开始执行」是桌面单方面决定的，daemon 就无法保证「报了超时 = 没执行」。

**保证**：daemon 一旦向调用方报告**放行前**的超时（`UI_CALL_TIMEOUT`）或放行前的撤销（调用方在 `uiGo` 决定之前取消），桌面就永远不会开始执行该调用。放行（daemon 已决定发 `uiGo`）之后的取消是尽力而为：即使 `uiGo` 还在队列里，桌面仍可能执行，调用方收到的类型是「可能已执行」（见 `ui_provider_handshake_tests.rs` 的放行后取消用例）。已经开始执行的调用另有自己的有界期限，超时报 `UI_CALL_EXECUTION_TIMEOUT`，类型上与「确定没执行」分开。

**设计：执行握手**（能力 `ui_call_handshake_v1`）

1. daemon 写出 `uiCall`（仍在出队时序列化、压下已撤销 / 已过期的、改写剩余预算）。此时它只是「请接单」，`deadlineMs` 是接单窗口。
2. 桌面收到后登记为「等放行」，回 `uiAccept{callId}`。**不执行任何东西。**
3. daemon 的 `on_accept` 持注册表锁判定：
   - 调用仍在途、属于这条连接、已写上线、`now < expires_at` → 标成执行中（`executing_until = now + 执行预算`），经优先通道回 `uiGo{callId, deadlineMs = 执行预算}`；
   - 窗口已过、但调用方计时器还没来得及处理 → 就地判 `UI_CALL_TIMEOUT` 回给调用方，回 `uiCancel{timeout}`；
   - 调用已不在途（超时 / 撤销 / 完成）→ 什么也不发：已写上线的调用在撤销时已经发过 `uiCancel`；
   - 非属主连接、还没写上线、重复的 accept → 忽略。
4. 桌面只在收到 `uiGo`、且该 id 在「等放行」表里时执行（取出即删，所以恰好一次），执行期限取 `uiGo.deadlineMs`，到期回 `UI_CALL_EXECUTION_TIMEOUT`。收到 `uiCancel` 就把它从「等放行」表里删掉、记入历史，之后的 `uiGo` / 重复 `uiCall` 都不再执行。
5. `call()` 的计时器到点时也持同一把锁判定（`wake`）：没放行且窗口已过 → 摘表、发 `uiCancel`（若已写上线）、返回 `UI_CALL_TIMEOUT`；已放行 → 睡到 `executing_until + 宽限`，到点仍无结果 → 摘表、发 `uiCancel{timeout}`、返回 `UI_CALL_EXECUTION_TIMEOUT`。

**为什么成立**：「报超时」和「放行」都只在 `UiProviderRegistry.state` 锁里发生，且两者互斥——报超时会把调用摘表（之后的 accept 只能得到 `Unknown`），放行只对在表里、未过期、未放行的调用做（窗口一过 accept 自己就判超时）。桌面执行的唯一入口是 `uiGo`，而 `uiGo` 只由放行产生。所以「向调用方报了 `UI_CALL_TIMEOUT`」与「该调用的 `uiGo` 曾经入队」不可能同时成立。传输延迟只会让放行晚到，晚到的放行对应的调用在 daemon 侧已是执行中，超时会被报成「可能已执行」——偏保守，但类型正确。

**为什么不用备选方案（调用方把超时一律当「可能已执行」）**：握手可行，代价只是每次调用多一个往返（本机 loopback WS，相对 UI 工具的秒级耗时可以忽略）。备选方案把幂等 / 结果对账的负担推给每个 (b) 工具的调用方，而 `browser_click` 之类根本无法对账。

**细节**：
- 接单窗口不加宽限：窗口一过就能确定「没执行」，没有理由让调用方多等。2 s 宽限只用在放行之后等结果。
- 执行预算 = 整段 `deadline`（工具的前端超时 + 2 s），从放行时起算；不是窗口剩余部分。调用方最长等待 = 窗口 + 预算 + 宽限。
- `uiGo` 与 `uiCancel` 走同一条优先 FIFO，同一调用的 `uiGo` 一定先于它的 `uiCancel`（放行后被取消 → 桌面先开始、再中止）。一个调用最多同时占两条优先帧，所以优先通道容量改为在途上限的两倍；未写出的 `uiGo` 和 `uiCancel` 一样占在途名额（`unsent_priority`），写出后归还。`uiGo` 万一入不了队（不变式被破坏）就不标执行中，调用照常按窗口判 `UI_CALL_TIMEOUT`。
- 桌面「等放行」最多等 `uiCall.deadlineMs + GO_WAIT_SLACK(2 s)`，从收到时起算，到点丢弃并记入历史。daemon 只在窗口内放行，这个上限只为让表有界；放弃之后再到的 `uiGo` 不执行（daemon 侧报「可能已执行」，偏保守）。
- 桌面计时都在收到帧时取 `Instant`（`sleep_until` / `timeout_at`），不在任务第一次被调度时起算。
- daemon 侧时钟统一换成 `tokio::time::Instant`，测试能用虚拟时钟。
- `uiResult` 先于 `uiGo` 到达（违反协议的桌面）仍照常交付：它就是真实结果，不影响上面的保证（保证只关乎「报了超时之后」）。
- 断线：`DESKTOP_DISCONNECTED` 仍是「结果未知」，没有按是否已放行细分（见「拿不准」）。

**错误分类**（`UiError::never_executed`，`isError` 文本新增 `mayHaveExecuted`）：

| 码 | 含义 | 可能已执行 |
|---|---|---|
| `DESKTOP_NOT_RUNNING` / `DESKTOP_NOT_READY` / `DESKTOP_BUSY` | 没有桌面 / 桌面拒绝 / 队列或在途已满 | 否 |
| `UI_CALL_TIMEOUT` | 接单窗口内没放行 | 否（握手保证） |
| `UI_CALL_EXECUTION_TIMEOUT` | 放行后执行预算 + 宽限内没结果，或桌面执行到期放弃 | **是** |
| `DESKTOP_DISCONNECTED`、`UI_TOOL_FAILED`、工具自身的错误码 | 断线 / 工具报错 | 是 |

**协议与兼容**：
- 新增上行 `uiAccept{callId}`、下行 `uiGo{callId, deadlineMs}`；新增能力 `ui_call_handshake_v1`；新增错误码 `UI_CALL_EXECUTION_TIMEOUT`。`CONTROL_PROTOCOL_VERSION` 不变（仍为 1）：新帧是增量的，按 S7 规则旧对端把它们当未知类型忽略（旧 daemon 的 `ControlInboundMessage::Unknown`、旧桌面的 `parse_control_event → None`，两侧原有的「每份金样都被旧解析器忽略」测试自动覆盖了新金样）；是否使用握手由能力协商决定，而不是协议号。
- 新桌面 + 旧 daemon：旧 welcome 不带 `ui_call_handshake_v1` → 桌面对每个 `uiCall` 立刻回 `uiBusy`（→ `DESKTOP_NOT_READY`），不执行、不等 `uiGo`。S7 的 daemon 生产代码里没有 `call()` 调用方，实际不会发 `uiCall`。
- 旧桌面 + 新 daemon：hello 不带 `ui_call_handshake_v1` → welcome `accepted = false`、不登记，调用方得到 `DESKTOP_NOT_RUNNING`（可重试）；daemon 从不等旧桌面的 `uiAccept`。S7 的桌面本来就对每个调用回 `uiBusy`（未接线分发），没有损失。
- 被拒的 welcome 即使带了能力也不算协商成功。还没收到 welcome 时同样按「未协商」处理。
- 金样：新增 `up_ui_accept.json`、`down_ui_go.json`；`up_ui_provider_hello.json`、`down_ui_provider_welcome.json` 的能力列表加 `ui_call_handshake_v1`；`up_ui_result_error.json` 改为桌面执行到期的真实形态（`UI_CALL_EXECUTION_TIMEOUT`）。

**去重（FIFO vs LRU）**：桌面的已结束 id 表是 FIFO（容量 1024），上文「建议 3」原写作 LRU，已更正。本次没有引入重试或重复投递路径，所以没有改成带代际的去重，而是写明不变式：callId 在一条连接内唯一（daemon 进程内单调 `ui-N`、不重试；daemon 重启必然断线，桌面换新会话和新表）。握手还让 FIFO 淘汰变得无害：被淘汰的旧 id 即使被重放，桌面也只会回 `uiAccept`，daemon 没有对应的在途调用，不会回 `uiGo`。S8 若引入 daemon 侧重试，仍须改为带代际的去重。

**测试**（全部用 `start_paused` 虚拟时钟 + `time::advance` 精确推进到边界，调用 future 用 `poll!` 手动推进，或有界 yield；不用 sleep）。daemon 侧 `cc-panes-daemon/src/ui_provider_handshake_tests.rs`：
- `stalled_transport_after_serialization_never_gets_a_go`：Codex 的原场景。剩 100 ms 时序列化，推进 3 s，调用方得到 `UI_CALL_TIMEOUT`；之后到的 `uiAccept` 是 `Unknown`，桌面只收到 `uiCancel{timeout}`，没有 `uiGo`。
- `accept_arriving_after_the_window_is_refused_with_a_cancel`：窗口刚过、调用方计时器还没跑，判定来自 `on_accept`。
- `accept_inside_the_window_goes_with_the_full_execution_budget`：差 1 ms 放行，过了窗口也不再判 `UI_CALL_TIMEOUT`。
- `normal_path_goes_exactly_once`：恰好一个 `uiGo`，重复 accept 被忽略，成功后没有 `uiCancel`。
- `client_cancel_while_the_accept_is_in_flight_never_goes`、`client_cancel_after_go_is_ordered_behind_the_go`：接单期间取消的两种先后顺序。
- `timeouts_are_classified_by_whether_the_call_was_released`：没放行的恰好在窗口处 `UI_CALL_TIMEOUT`；放行的恰好在 放行 + 预算 + 宽限 处 `UI_CALL_EXECUTION_TIMEOUT`，并发 `uiCancel{timeout}`。
- `accept_is_only_honoured_from_the_owner_for_a_transmitted_call`、`unsent_go_holds_an_in_flight_slot`。
- 旧桌面：`hello_without_the_execution_handshake_is_rejected`（`ui_provider_tests.rs`）。WS 端到端 `desktop_hello_is_welcomed_and_serves_a_ui_call_over_the_socket` 改为走完整握手。

桌面侧 `src-tauri/src/services/ui_provider_link_handshake_tests.rs`：
- `late_call_followed_by_its_cancel_never_executes`：桌面视角的原场景，`uiCall` 晚到、紧跟 `uiCancel`，之后乱序的 `uiGo` / 重复 `uiCall` 都不执行。
- `cancel_during_accept_drops_the_call`、`release_executes_exactly_once_with_the_go_budget`（预算取自 `uiGo`，精确到 1 ms）、`unreleased_call_is_abandoned_after_the_accept_window`、`dropping_the_session_discards_calls_awaiting_release`。
- 旧 daemon：`without_a_negotiated_handshake_calls_are_declined_not_awaited`（没有 welcome / welcome 不带能力）、`rejected_welcome_does_not_enable_the_handshake`。
- 原有执行类测试改为先走握手；`desktop_deadline_gives_up_with_ui_call_timeout` 断言新码 `UI_CALL_EXECUTION_TIMEOUT`。

api：`timeouts_are_classified_by_whether_the_tool_may_have_run`；`wire_field_names_are_the_documented_ones` 钉住 `uiGo` / `uiAccept` 的键名与能力名。

**测试数**（基线 `1371e7a8` → 本步）：cc-panes-api 15 → 16；cc-panes-daemon 133 → 143；cc-panes lib 1215 → 1222；cc-panes-orchestrator 30 → 30。门禁：clippy `-D warnings` 干净；`--all-targets --keep-going` 错误集与基线相同（40 条，按「文件 + 消息」比对）；`cargo fmt --all --check`；没有 `std::thread::spawn`。没有改前端。

**变异检查**（每次只改一处，跑对应 crate 的测试后还原；脚本化执行，24 个全部被杀死）：

| 变异 | 杀死它的测试 |
|---|---|
| M1 `on_accept` 不查接单窗口（过期也放行） | `accept_arriving_after_the_window_is_refused_with_a_cancel` |
| M2 `on_accept` 不查属主连接 | `accept_is_only_honoured_from_the_owner_for_a_transmitted_call` |
| M3 `on_accept` 放行还没写上线的调用 | 同上 |
| M4 重复的 `uiAccept` 再放行一次 | `normal_path_goes_exactly_once` |
| M5 计时器报超时却不摘表（之后的 accept 仍找得到它） | `stalled_transport_after_serialization_never_gets_a_go`、`timeouts_are_classified_by_whether_the_call_was_released`，以及 4 个原有的取消 / 名额测试 |
| M6 放行后的超时报成 `UI_CALL_TIMEOUT` | `timeouts_are_classified_by_whether_the_call_was_released` |
| M7 放行后不加宽限 | 同上 |
| M8 `wake` 不看执行中状态（放行后仍按窗口判超时） | 同上、`accept_inside_the_window_goes_with_the_full_execution_budget` |
| M9 未写出的 `uiGo` 不占在途名额 | `unsent_go_holds_an_in_flight_slot` |
| M10 `uiGo` 走普通帧队列 | `client_cancel_after_go_is_ordered_behind_the_go`、`timeouts_are_classified_…`、`unsent_go_holds_an_in_flight_slot` |
| M11 hello 不要求 `ui_call_handshake_v1` | `hello_without_the_execution_handshake_is_rejected` |
| M12 接单窗口加宽限 | `timeouts_are_classified_by_whether_the_call_was_released` |
| W1 桌面收到 `uiCall` 就执行（原缺陷） | `late_call_followed_by_its_cancel_never_executes`、`cancel_during_accept_drops_the_call`、`release_executes_exactly_once_with_the_go_budget`、`unreleased_call_is_abandoned_after_the_accept_window`、`dropping_the_session_discards_calls_awaiting_release`、`desktop_deadline_gives_up_with_ui_call_timeout` |
| W2 `uiCancel` 不清「等放行」表 | `late_call_followed_by_its_cancel_never_executes`、`cancel_during_accept_drops_the_call`、`unreleased_call_is_abandoned_after_the_accept_window` |
| W3 不管 daemon 是否声明握手都接单 | `without_a_negotiated_handshake_calls_are_declined_not_awaited`、`rejected_welcome_does_not_enable_the_handshake` |
| W4 被拒的 welcome 也开启握手 | `rejected_welcome_does_not_enable_the_handshake` |
| W5 等放行超时后不丢弃 | `unreleased_call_is_abandoned_after_the_accept_window` |
| W6 等放行不加 `GO_WAIT_SLACK` | 同上 |
| W7 `uiGo` 不消费「等放行」项（重复 `uiGo` 再执行） | `release_executes_exactly_once_with_the_go_budget`、`duplicate_call_ids_are_dispatched_once` |
| W8 执行预算不取 `uiGo.deadlineMs` | 同上 |
| W9 桌面执行到期报 `UI_CALL_TIMEOUT` | `desktop_deadline_gives_up_with_ui_call_timeout`、`release_executes_exactly_once_with_the_go_budget` |
| W10 会话 drop 不清「等放行」表 | `dropping_the_session_discards_calls_awaiting_release` |
| A1 `UI_CALL_EXECUTION_TIMEOUT` 算作「确定没执行」 | `timeouts_are_classified_by_whether_the_tool_may_have_run` |
| A2 `mayHaveExecuted` 恒为 false | 同上 |

没有存活的变异。没有单测的接线：`handle_uplink` 里 `UiAccept → on_accept` 这一行由 WS 端到端测试覆盖（去掉它，桌面收不到 `uiGo`）。

**拿不准、需要审阅者留意的：**
- 新 daemon 拒绝 S7 首版桌面（没有握手能力）。这是有意的：保证不能对它成立，而它本来也不执行任何工具。若 S8 前已有用户装着 S7 首版桌面且开了 `host=auto`，它们会看到 `DESKTOP_NOT_RUNNING` 而不是 `DESKTOP_NOT_READY`。
- 每次 UI 调用多一个 WS 往返。本机 loopback 下是亚毫秒级，没有实测。
- `uiGo.deadlineMs` 不在写出时改写：`uiGo` 在传输里被耽搁时，桌面仍拿整段预算从收到时起算，daemon 的执行期限从放行时起算，两者会错开耽搁的时长。结果只是更多的 `UI_CALL_EXECUTION_TIMEOUT`（类型正确）。
- `DESKTOP_DISCONNECTED` 没有按「是否已放行」细分。放行前断线其实可以确定没执行（桌面会话随断线丢弃，「等放行」表一起清掉），S8 若需要可以拆出一个不可能已执行的码。
- 窗口不加宽限，`UI_CALL_TIMEOUT` 比原来早 2 s 报出。这只影响没放行的调用（桌面没回 accept），对它们多等没有意义。

### 8.2 S2b 记录

分支 `feat/rb-s2b-web-follower`，基于 `dev/v0.13.10` @ `1371e7a8`（S2 已合入）。S2 审阅后推迟的 S2b 在这里做完一部分：随附 web 不再迁移 data.db，库比 web 旧时只读降级，写路由改为 deny-by-default 的精确表；逐个仓储改成 follower 句柄仍留给 S10（理由见「仓储访问的决定」）。

#### 做了什么

- **随附 web 以 follower 打开**（`cc-panes-web/src/db_open.rs`）：
  - 随附 = `--companion` 或桌面无条件设置的 `CCPANES_WEB_COMPANION=1`（S2 已在桌面侧就绪）。标记在 tokio runtime 起来之前读完并从 web 自身环境删掉，不传给 web 拉起的终端会话。
  - 打开分三步：① `Database::open_follower_with(path, 窗口 = LATEST..=LATEST, WhenOlder::ReadOnly)` 探测，**不迁移、不建 `schema_migrations`、不建库**，drvfs / 库不存在 / 空主库 / 非 WAL 在这里拒绝；② 关掉探测连接，用新的 `Database::open_companion` 给现有仓储开普通连接（见下）；③ 核对这条连接打开的确实是 data.db 本身（`PRAGMA database_list` 的主库文件与路径比 (dev, inode)），内存库或别的文件直接报错。
  - 窗口：web 和桌面同版本发布，下限 = 上限 = 本二进制的 `LATEST_SCHEMA_VERSION`。库比 web 旧 → 只读，原因 `SchemaOlder`，日志和 503 都提示「start the CC-Panes desktop app to finish upgrading the database」（先启动桌面完成升级）；库比 web 新 → 只读，提示升级 web。
  - 独立部署（没有随附标记：Dockerfile、`--headless` 远程）照旧打开即迁移——S2 记录已说明它们没有桌面替它迁移。
  - **回退开关**：`--db-mode` / `CCPANES_WEB_DB_MODE`，`auto`（默认，按随附标记选）/ `follower`（强制）/ `migrate`（恢复 S2b 之前的打开即迁移，不门控）。
  - drvfs：follower 模式拒绝；migrate 模式只告警（WSL web 读 Windows 桌面数据目录是现有用法）。
- **core 新增**（`cc-panes-core/src/repository/db_companion.rs`，`db.rs` 的子模块）：`Database::open_companion(path)`：只接受绝对路径、非空普通文件；`SQLITE_OPEN_READ_WRITE` 不带 `CREATE`、不带 `URI`；不迁移、不改 `journal_mode`；连接参数与 `Database::new` 相同；打开时 `query_only = ON`。另有 `set_query_only`（读回核对；follower 上返回 `DB_FOLLOWER_RAW_CONNECTION`）、`query_only`、`main_handle_is_read_only`、`main_database_file`。桌面不调用它们。
- **写入门控**（`cc-panes-web/src/db_access.rs`，`DbAccess`）：
  - 连接层：只读期间 `query_only = ON`，漏网的写在 SQLite 层被拒、不提交；
  - 路由层：见下面的路由表；
  - 两层之间的竞态用 `tokio::sync::RwLock`：每个 `DbWrite` 请求**读完请求体之后**取读锁，handler 在独立 tokio 任务里跑完才释放（客户端断开也一样）；把连接切成 `query_only` 要拿写锁，即等在途写请求全部结束。已放行的写请求从头到尾看到的都是可写连接。权限不变的重查不拿写锁，不阻塞写请求。
  - 「待只读」：发现该变只读时**先**把缓存改成只读，再等写锁。新 `DbWrite` 请求立刻 503、后台写者立刻跳过，不排在切换后面；缓存（对外判定）和连接实际状态（`applied_writable`）分开记，被取消的切换由下一次重查补完。
  - 状态来源：每 5 秒重读 `MAX(schema_migrations.version)`；缓存为只读时，写请求当场再重查一次，桌面刚迁完就不用等下一个周期。可写 → 只读只在库变得比 web 新（或重查失败）时发生。
  - migrate 模式是 `DbAccess::unrestricted()`：不加锁、不门控，与之前相同。
  - `/api/health` 多了 `dbReadOnly` / `dbReadOnlyReason` / `schemaVersion`（公开探针，不带路径）。
- **记忆库别名检查**（S2 记录要求 S10 带回来，这里带回）：随附模式下 `general.memoryDbPath` 是 SQLite `file:` URI（`MemoryDatabase::new` 开着 URI 解析，文件系统比较对它无效），或与 data.db 是同一个文件（同路径、符号链接、硬链接；两者都存在时比文件身份：Unix 只 `stat` 比 (dev, inode)、**从不打开文件**（见第二轮 CRITICAL），Windows 用 `same-file` 比（卷序列号, 文件索引）；否则 canonicalize）时拒绝，退回内存库并登记到 `StorageHealth`（前端会提示，不是静默）。随附模式下 data.db 本身拒绝 `:memory:`、空串、`file:` URI、相对路径（§5.4 / S2 记录没有规定这一条，按任务补的路径规范化检查）。

#### 仓储访问的决定

S2 的 follower 不交出裸连接（`connection()` 返回 `DB_FOLLOWER_RAW_CONNECTION`），而 web 用到的仓储和服务（`cc-panes-core/src/repository`、`services` 里 24 个非测试文件、约 208 处 `connection()`）全靠它。一次改成 `follower_read` / `follower_write_tx` 回调等于重写这些仓储，按任务说明**不做**。采用 S2 记录建议的折中：**web 继续用普通连接读写，但写入门控**——follower API 只用来做不迁移的打开探测；普通连接由 `open_companion` 打开，同样不迁移。逐个仓储的 follower 化留给 S10（届时 web 的编排写入按 Q9 本来就要改走宿主，剩下的本地写入再统一「先 DB（经 `follower_write_tx`）后外部效果」）。

代价：随附 web 在库**可写**时仍是普通写者，写入不在 `follower_write_tx` 的「事务内重查窗口」保护下。库被更新的桌面迁到 web 之后的版本时，最多有一个重查周期（5 秒）web 的写会落到新 schema 上——与 S2b 之前（web 打开即迁移后照常写）相同，不更差。实际中随附 web 随桌面一起启停，新桌面会重新拉起同版本的 web。

#### 路由表

位置：`cc-panes-web/src/route_policy.rs` 的 `ROUTE_POLICY`，按「方法 + 路由模板」逐条登记；守卫是同文件的 `guard`，挂在受保护路由和免鉴权路由（`/api/health`、`/api/device/*`、`/api/auth/*`）两处，覆盖**每一条**注册路由。鉴权中间件在它外层，未鉴权请求拿到的是 401 而不是 503。

- 计数：338 条 `.route(` 声明，341 个方法注册（与 Codex 审计一致），表里 341 条：`Read` 151、`WriteAllowed` 125、`DbWrite` 63、`DbCacheRebuild` 2（复审前是 151 / 124 / 66：`verification/run` 改为 `WriteAllowed`，两个 refresh 改为 `DbCacheRebuild`）。
- `Read`：不写 data.db。所有 GET，以及按精确路径登记的 POST 查询：`/api/todos/query`、`/api/task-bindings/query`、`/api/git/diff`、`/api/terminal/path-link/resolve`、`/api/runner/ports/conflicts`、`/api/agent-transcript`、`/api/memories/search|session-context|format`、`/api/launch-profiles/preview`、两个 migration preview、`/api/providers/{id}/credentials`、`/api/skill-library/probe|check`。**没有任何前缀或后缀豁免**（S2 时的 `/query` 结尾豁免已去掉）。
- `WriteAllowed`：有写操作但不写 data.db（文件、进程、git、钥匙串、memory.db、转给桌面的 `ANY` 代理），只读时照常放行。`POST /api/usage-stats/input` 也在这里：它只累加内存里的增量，写库由受门控的后台 flush 做，写失败时增量保留。
- `DbWrite`：经 `ProjectService`、`TodoService`、`SpecService`、`TaskBindingService`、`TaskVerificationService`（criteria、accept）、`LaunchHistoryService`、`LayoutSnapshotService`、`SessionRestoreService`、`RunnerService` 写库的非 GET 路由，外加 `POST /api/sessions`（#1）、`POST /api/sessions/{id}/adopt`（#2）、`POST /api/workspace-snapshots/{…}/restore`。`POST /api/task-bindings/{id}/verification/run` 不在这里：它只写数据目录下的证据文件，data.db 只读，所以是 `WriteAllowed`（复审前误归 `DbWrite`，一次检查会占许可 300–600 秒）。
- `DbCacheRebuild`：`POST /api/usage-stats/refresh`、`POST /api/session-index/refresh`，重扫日志、写 data.db（会话索引、用量统计，以及 Pi / OMP 会话绑定到启动历史——后者是持久数据，不是缓存），耗时不定。只读时同样 503，放行后**不持路由许可**：扫描里每次写库各取一个短许可（与后台扫描同一套 `BackgroundWriteGate`），取不到（只读、待只读、正在切换）就停下；读日志、解析期间不持许可、不挡切换。
- `DbWrite`、`DbCacheRebuild` 只读时返回 `503`，体为 `{"code":"DB_READ_ONLY","reason":"schemaOlder|schemaNewer|notWal|fileNotWritable|verificationFailed|switching","message":…,"schemaVersion","minSchemaVersion","maxSchemaVersion"}`。
- **deny-by-default**：查不到的「方法 + 模板」、没有 `MatchedPath`、不认识的方法（如 `OPTIONS`）一律按 `DbWrite`。新路由默认受限。
- 穷举测试（`route_policy_tests.rs`）：从 `routes/mod.rs` 的 `build_router`、`fork_review.rs`、`task_verification.rs`（挂在 `/api` 下）源码里解析出全部 `.route(...)` 和链式方法（`get(a).post(b)`、带 `.layer(...)`、闭包 handler），与表做双向比对（缺的、多的、重复的）；另外断言其他路由模块和 `main.rs` / `web_auth.rs` / `ws_handler.rs` 里没有 `.route(` / `.nest(` / `.route_service(`，`src/routes/` 下新增的源文件必须登记进扫描清单，`build_router` 只有那一个 `/api` nest。运行时测试（`routes/db_read_only_tests.rs`）对表里**每一条** `DbWrite` 路由发真实请求，确认只读时都是 `503 DB_READ_ONLY`。
- 分类依据：对每个 handler 做了调用闭包扫描（handler 及同模块被调函数里出现的持库服务），再人工核对 `WriteAllowed` 清单（工作空间 / 迁移 / git / 技能等服务不持有 `Database`）。

#### Codex S2 第二轮 #1、#2、#4、#10

| # | 处理 | 测试 |
|---|---|---|
| #1 `POST /api/sessions` | **修复**：归 `DbWrite`，只读时在 spawn 之前拒绝；放行后 handler 期间持有写许可，`persist_created_session_or_cleanup` 不会因为中途变只读而失败 | `terminal::tests::read_only_db_rejects_create_and_adopt_before_touching_the_backend`：mock 后端 `created` 为空 |
| #2 adopt | **修复**：归 `DbWrite`，普通和强制接管都在拿 claim 之前拒绝，不会顶掉别的 owner | 同上：`adopted`、`force_adopted`、`releases` 都为空；对照组（可写）确实走到后端 |
| #4 预检与并发迁移 | **web 侧的竞态修复**：S2 时的问题是「预检通过 → 库变只读 → handler 的 DB 写被拒，文件副作用已发生」。现在库层面的拒写（`query_only`）只在没有在途 `DbWrite` 请求时切换，预检通过的请求不会在中途被拒。**core 服务里的顺序问题留给 S10**（它们与 follower 无关，桌面同样存在，见下） | `db_access_tests::read_only_transition_waits_for_in_flight_writes`；`db_read_only_tests::read_only_spec_mutations_have_no_file_side_effects`（只读时删 / 归档 / 改内容都 503，文件和记录都不变） |
| #10 后台写者 | **修复**：core 新增 `BackgroundWriteGate`，用量统计的 flush 和定时扫描、会话索引扫描每个周期写库前问一次；web 随附模式接到 `DbAccess::is_writable`（只读时跳过本周期，恢复后自动继续），桌面不设置，恒放行。`flush_pending` 不再先 `mem::take` 后丢：逐条 upsert（每条单语句、原子），失败时把**没写进去的**增量放回累加器，已写的不放回 | core：`usage_stats_service::flush_tests` 4 个（整体失败保留、中途失败只放回未写的、`flush_cycle` 和扫描都看门），`session_index_service::background_gate_tests`；web：`db_access_tests::desktop_migration_makes_web_writable_without_restart`（gate 随状态变） |

#### 留给 S10

- **仓储 follower 化**：web 的仓储改走 `follower_read` / `follower_write_tx`（或编排写入改由宿主代理，Q9），去掉 `open_companion` 这条普通连接。在那之前，可写期间 web 的写不受「事务内重查窗口」保护（见上「代价」）。
- **#4 的 core 顺序问题**（桌面和 web 共有，不随 follower 出现，本步不改以保持桌面行为不变）：
  - ~~`SpecService::delete_spec`（`spec_service.rs` `delete_spec`）先删关联 Todo、再删文件（错误只记日志）、最后删库记录：库删除失败时文件已经没了。~~ **已修**（`deb4d06a`）：`SpecRepository::delete_with_todo` 在一个事务里删记录和关联 Todo（含子任务），提交后才删文件；删文件失败只记日志、返回成功，留下孤儿文件而不是孤儿记录。测试 `spec_service::ordering_tests::delete_that_fails_in_the_database_keeps_the_file_and_the_todo`、`delete_leaves_an_orphan_file_rather_than_an_orphan_record`。
  - ~~`SpecService::archive_spec_file` 先 rename 到 `archived/`，再 `let _ =` 吞掉 `file_name` 更新的错误：库写失败时记录指向不存在的文件。~~ **已修**（`deb4d06a`，Codex R1 后返工）。最终做法是「先改库、事务内挪文件、再提交」：
    - `SpecRepository::update_then` 在一个事务里先 UPDATE（归档后的文件名、状态、`archived_at` 在同一条语句里），再挪文件，最后提交。UPDATE 写不进去时文件不动；挪文件失败就回滚。
    - 事务从 UPDATE 起持写锁，spec 保存（`touch_then`）在同一个库上与它串行：进程内靠连接互斥，跨进程靠 SQLite 写锁。
    - 只有「挪完之后 COMMIT 失败」才需要把文件挪回去。挪回去**绝不覆盖**（Codex R1 HIGH）：用 `hard_link`（目标已存在时原子地失败）再删归档名。原路径上已有新文件时（提交失败到挪回之间被重新保存、或被外部编辑器重建），保留归档文件、不动新文件，返回点名两条路径的错误并记日志。
    - 不支持硬链接的文件系统退回「先查再 rename」，查和挪之间还有一个很小的窗口。
    - 测试（`spec_service::ordering_tests`）：`archive_that_fails_in_the_database_leaves_the_file_in_place`；`archive_failing_after_the_rename_moves_the_file_back`；`archive_rollback_never_overwrites_a_recreated_original`，用测试注入点在挪完之后重建原文件并让提交前失败，断言新内容保留、归档副本还在、错误含两条路径。
  - `RunnerService::kill_instance` 先杀进程再 `mark_instance_exited`：记录失败时进程已死、库里仍是运行中。**部分**：记录失败时报错这一条原来就有（`?`），本分支只补了测试 `runner_service::tests::kill_whose_exit_record_fails_returns_the_error`。对账需要 Alive/Gone/Unknown 三态 + 后代/监听端口确认 + 单事务 + PID 身份校验（重试 kill 的 PID 复用是既有问题），留给 S10。
    - 曾试过「根进程不在就标成已退出」的对账（`refresh_port_claims` 和重试 kill 里），Codex R1（发现 2–6）否掉了，本分支已撤回。理由如下：
      - 启动器（`npm`、shell 包装）先退出、子进程仍在监听端口时，会被误判成已退出。
      - sysinfo 枚举失败（Windows 上常见）时返回「没有这个进程」，被当成「确认已死」，需要区分「未知」。
      - 清端口登记和标成已退出分两次提交，中间失败会留下半截状态。
      - `register_implicit_instance` 登记后立即刷新端口，对账若把它标成退出，返回给调用方的却仍是登记时的 Running。
      - 重试 kill 按 `root_pid` 杀，PID 被复用时会杀错进程（既有问题，与对账无关，但对账依赖同一个 PID，需要身份校验，例如启动时间）。
  - spec 保存（`save_spec_content`）的独立 bug 已由 dev 上的 #262 修复，本分支合并时以 dev 为准。
- **非路由的写者**：web 进程里除了上面两类后台任务，其他不经路由的写库路径（例如 in-process 终端后端、push 监视器只读不写）在只读期间会撞上 `query_only` 报错并记日志，不会提交；没有逐一改成看门。
- `/ws/*` 的消息通道不经路由守卫（升级请求是 GET，归 `Read`）；目前 WS 消息只转发终端 I/O，不写 data.db。S10 若在 WS 上加写库消息，需要在消息层复用 `DbAccess::begin_write`。

#### 测试

| 测试 | 基线 `1371e7a8` | 复审前 | 复审修复后（已合入 dev `5122ec21`） | 第二轮修复后 | 第三轮修复后（已合入 #263） |
|---|---|---|---|---|---|
| `cargo test -p cc-panes-web` | 249 | 281 | 287（+6：URI 记忆库、放弃的切换、4 个许可范围） | 290（+3：Unix 不开文件、准入不排队、后台许可挡切换） | 290 |
| `cc-panes-core` lib | 2689（+1 已知失败） | 2702（+1 已知失败：`macos_privacy::spawned_child_inherits_our_responsibility`） | 2734（+1 同一已知失败；含 #262 带来的测试和本次 2 个） | 2739（+5：Pi 绑定 / 索引写各自取许可、用量扫描、flush、许可持有令牌；+1 同一已知失败） | 2742（+2 本轮，其余来自 #263；+1 同一已知失败） |
| `cc-panes-core` `tests/it` | 175 | 175 | 175 | 175 | 175 |
| `cargo test -p cc-panes --lib` | 1215 | 1215（src-tauri 无改动，golden 随之字节相同） | 1222（增量全部来自 #261；src-tauri 与 dev 无差异） | 1222 | 1226（增量来自 #263；src-tauri 与 dev 无差异） |

- web 新增 32 个：`route_policy_tests.rs` 6 个（表与源码双向一致、只在扫描清单里注册路由、扫描器解析链式方法、精确分类与 deny-by-default、GET 全是 Read、`src/routes/` 新文件必须登记）；`db_open_tests.rs` 10 个（旧库不迁移且只读、窗口内经普通仓储可写、不建缺失的库、migrate 模式是旧行为、drvfs 拒绝、`:memory:` / URI / 相对路径拒绝、打开的文件核对、记忆库别名（同路径 / 符号链接 / 硬链接）、模式解析、标记只认 `1`）；`db_access_tests.rs` 8 个（桌面迁移后不重启即可写、写请求重查过期的只读缓存、**切换等在途写请求**、权限不变的重查不等、不受限不门控、拒绝 follower 库、健康字段、文件不可写时只读）；`routes/db_read_only_tests.rs` 5 个（**每一条** `DbWrite` 路由只读时 503、spec 删 / 归档 / 改内容无文件副作用、`WriteAllowed` 照常、迁移后恢复、`/api/health`）；`terminal.rs` 1 个（#1、#2）；`main.rs` 2 个（`--db-mode` 解析、随附判定与回退开关）。
- core 新增 13 个：`db_companion_tests.rs` 6 个、`background_write_gate` 1 个、`usage_stats_flush_tests.rs` 5 个、`session_index_service::background_gate_tests` 1 个。

#### 变异检查

每次改一处、只跑相关测试，40 个，全部被杀：

- 路由策略：守卫不查 `DbWrite`；未登记路由按 Read；没有 `MatchedPath` 按 Read；去掉 `ANY` 回退；加回 `/query` 结尾豁免；`POST /api/sessions`、adopt 改成 `WriteAllowed`；删掉表里一条；受保护路由不挂守卫。
- 门控：写请求不重查；写请求不持有许可；切换不拿写锁；权限不变也拿写锁（「不等」测试抓到）；不设 `query_only`；旧库 / 新库按可写；只读句柄按可写（第一次存活，补了 `chmod 0444` 的测试后被杀）；接受 follower 库；后台 gate 恒开；健康字段丢失。
- 打开：去掉路径检查；随附连接改成 `Database::new`（迁移）；探测改成拒绝旧库；打开文件核对恒通过；去掉记忆库别名检查；`same_file` 不比 inode；`auto` 不看随附标记；标记接受任意值；忽略环境标记。
- core：companion 打开不设 `query_only`；会建文件；接受相对路径（测试用 cwd 下真实存在的 `Cargo.toml`）；接受空文件；内存库报成文件；flush 失败丢增量；flush 失败把已写的也放回（第一版变异写错编译不过，改正后被杀）；`flush_cycle`、用量扫描、索引扫描各自不看门；未设置的 gate 拒绝。
- 没有单独测试的接线（说明，不是遗漏的守卫）：`main.rs` 里把 gate 接到两个服务、启动 5 秒重查任务——函数本身都有测试，`main` 的组装没有集成测试；`open_companion` 不带 `SQLITE_OPEN_URI` 与「只接受绝对路径」重叠（绝对路径不可能以 `file:` 开头），加回 URI 标志是等价变异。

#### Codex S2b 复审（2026-12-14，NOT MERGEABLE）与修复

Codex 确认无误的部分：桌面和独立部署的 web 行为不变；路由计数一致，抽查的分类没有错归；没有锁顺序死锁；WS 升级归 `Read`；`query_only` 不会在事务中途切换；用量 flush 的保留逻辑正确。

先 `--no-ff` 合入 `origin/dev/v0.13.10`（#261 S7 握手、#262 spec 原子保存）。只有本文档冲突（S7 的新段落和本节在同一位置），两边都保留；`spec_service` / `spec_repo` / `atomic_file` 自动合并，以 dev 为准。

| # | 问题 | 修复 | 测试 |
|---|---|---|---|
| MUST-FIX 1 | 记忆库路径写成 `file:` URI 时，`same_file` 当文件路径比较判为不同，`MemoryDatabase::new`（`Connection::open`，开着 URI 解析）对 data.db 开第二条不受门控的连接并建记忆表；Windows 上 canonicalize 认不出硬链接 | 随附模式下记忆库路径以 `file:` 开头（不分大小写）一律拒绝，退回内存库并登记 `StorageHealth`；`same_file` 改用 `same-file` crate（Unix (dev, inode)、Windows（卷序列号, 文件索引），lockfile 里本来就有），两边都存在时比文件身份 | `db_open_tests::memory_db_sqlite_uri_is_refused_in_companion_mode`：三种 URI 写法都被拒，data.db 里没有 `memories*` 表 |
| MUST-FIX 2 | 5 秒的过期写入上界没兑现：验证运行持许可 300–600 秒；许可在读请求体之前就拿了；发现要变只读后切换先等写锁，期间后台写者和新请求看到的还是「可写」、新请求排在切换后面 | ①「待只读」：要变只读时先改缓存再等写锁，`begin_write` 和后台 gate 立刻看到；`begin_write` 的当场重查用 `try_lock` / `try_write`，从不排队；缓存和连接实际状态（`applied_writable`）分开记，被放弃的切换由下一次重查补完。② 守卫先用 axum `Bytes` 提取器读完请求体（上限、413/400 与 handler 自己的提取器相同），再取许可。③ `verification/run` 只写证据文件，改归 `WriteAllowed`；两个 refresh 改为新类 `DbCacheRebuild`：只读时 503，放行后不持许可 | `db_write_permit_tests`：`pending_read_only_rejects_new_writes_immediately`（在途写未完时新写 1 秒内 503、gate 关）、`slow_request_body_does_not_hold_the_write_permit`、`cache_rebuild_route_does_not_hold_the_write_permit`；`db_access_tests::abandoned_transition_is_completed_by_the_next_refresh`；分类测试锁住三条改动 |
| MUST-FIX 3 | 请求被取消时许可随 future 丢掉，`spawn_blocking` 里的写还在跑，切换可能中途把 `query_only` 打开；`sync_tasks_inner` 忽略回收打勾的失败，按旧状态重写 spec 文件，抹掉已打的勾 | 守卫把 `DbWrite` handler 放进独立 tokio 任务、许可随任务走：客户端断开只丢响应，handler（包括它等待的 `spawn_blocking`）跑完才释放许可。这比逐个 handler 把许可挪进闭包覆盖面更全。`sync_tasks_inner` 回收失败直接返回错误、不写文件 | `cancelled_request_keeps_its_permit_until_the_handler_finishes`；core `spec_service::save_tests::sync_tasks_fails_without_rewriting_when_reclaiming_a_checkbox_fails`（触发器让子任务更新失败：报错、文件不变；撤掉触发器后同步正常） |
| MUST-FIX 4 | drvfs 测试的 `/mnt/c/...` 在 Windows 上不是绝对路径，先撞上相对路径检查 | 测试改为 `#[cfg(unix)]`（WSL 只在 Linux 上） | — |
| SHOULD-FIX 5 | 随附连接关闭时会 checkpoint 崩溃现场 | `open_companion` 也设 `SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE` | `db_follower_io_tests::companion_connection_closing_last_never_checkpoints_a_crash_image`（复用 S2 崩溃现场夹具，`query_only` 开 / 关两种状态关闭后主库和 `-wal` 都不变） |

共用行为变化：`SpecService::sync_tasks` 桌面也走。以前回收打勾写库失败时静默继续、按旧状态重写文件；现在返回错误、文件不动。这是按复审要求修的 bug，不是 follower 专属的改动。

复审后仍留给 S10：
- `POST /api/task-bindings/{id}/completion/accept` 仍是 `DbWrite`，`accept` 在写库之前会算一次仓库指纹（`list_with_running`）。大仓库上这一步可能要几秒，期间持许可。要缩短得把许可下放到 core 服务里（只包住 `completion_repository` 的那次写），core 目前不认识许可，本步不改。
- 许可只能约束「已放行的请求跑完再切换」，不能抢占。`DbWrite` handler 本身没有时间上限。除上面的 accept 外，表里的 `DbWrite` handler 都是单次或少量库操作。
- Windows 上的文件身份比较没有在 Windows 上实测（本机 macOS），靠 `same-file` crate 自己的实现。

复审修复的变异检查（只对 must-fix 的守卫和 should-fix 5，每次一处、只跑相关测试），12 个全部被杀：
- 记忆库 URI 检查关掉。
- 不发布「待只读」。
- `begin_write` 重查改成排队等 `refreshing`。
- `begin_write` 重查改成等写锁。第一次存活，在 `abandoned_transition…` 里补了「在途写未完时重查 1 秒内拒绝」后被杀。
- 许可在读请求体之前拿。
- handler 不放进独立任务。
- `DbCacheRebuild` 持许可。
- `sync_tasks` 吞错。
- 去掉 `NO_CKPT_ON_CLOSE`。
- 重查比缓存而不比连接实际状态。
- `apply` 不记实际状态。
- `verification/run` 改回 `DbWrite`。第一次存活，在分类测试里锁住后被杀。

`same_file` 的 Windows 分支无法在本机变异。

#### Codex S2b 第二轮复审（2026-12-14，NOT MERGEABLE）与修复

第一轮的 3（取消与 spec 回收）、4、5 确认关闭。另外确认没有新问题的部分：独立任务里 handler panic 的处理、请求扩展、请求体提取、流式路由、WS 升级、验证运行改类、桌面的 spec 同步。

| 级别 | 问题 | 修复 | 测试 |
|---|---|---|---|
| CRITICAL | `same-file` 要打开、关闭文件才能取身份，而 `ensure_opened_file_is`（和记忆库别名检查）在随附连接打开**之后**调用它。Unix 上关闭本进程对 data.db 的任何 fd 都会丢掉该进程的 SQLite POSIX 锁（sqlite.org/howtocorrupt.html），桌面可能在随附连接还活着时 checkpoint 并删掉 `-wal` | Unix 上回到只用 `std::fs::metadata` 比 (dev, inode)，不开 fd；`same-file` 只在 Windows 上编译和使用（Windows 的 `LockFileEx` 锁按句柄计，没有这个问题）。审计随附路径：探测连接在随附连接打开之前就关了；打开之后对 data.db 路径的使用只剩 `ensure_opened_file_is` 和记忆库别名检查，两者都走 `same_file`；`DbAccess` 的重查（版本、只读句柄）全走 SQLite 连接本身，不碰文件；web 和 core 里别处没有按路径访问 data.db | `db_open_tests::same_file_on_unix_never_opens_the_file`：硬链接的原文件权限改成 000，只 `stat` 的实现照样认出同一文件，要 `open` 的实现会失败、退回路径比较、判成不同（root 下探针无效，测试跳过） |
| HIGH | `DbCacheRebuild` 不只写可重建的缓存：会话索引扫描会把 Pi / OMP 会话绑定写进持久的启动历史。已放行的扫描可能在「待只读」发布之后还在写，而此时另一个 `DbWrite` 让 `query_only` 仍然关着 | `BackgroundWriteGate` 从「返回 bool」改成「发许可」：web 的许可就是一把 `try_read_owned` 拿到的切换读锁，持有期间不会切只读；只读、待只读、正在切换时不给。会话索引的 Pi 绑定、`upsert_session` + `upsert_scan_state`、`ensure_scan_algo_version`、`learn_root`，用量扫描的每个文件的写入、算法版本重置，以及 flush 的每条增量，都在写之前各取一个许可，写完就放；取不到时扫描整轮停下（错误文本 `BACKGROUND_WRITES_PAUSED`，不对每个文件各报一次），flush 把剩下的增量放回内存。读日志、解析期间不持许可。桌面不设 gate，许可恒给、是空的 | core：`session_index_service::tests::pi_scan_writes_nothing_once_the_gate_stops_issuing_permits`（没有启动历史绑定、没有索引行）、`flush_tests::usage_scan_file_writes_nothing_without_a_permit`、`flush_tests::flush_without_a_permit_keeps_every_delta`、`background_write_gate::tests::permit_holds_the_host_token_until_dropped`；web：`db_access_tests::background_permit_holds_off_the_read_only_switch` |
| MEDIUM | 第一轮第 2 条没做完：请求看到缓存可写之后、`read_owned().await` 之前，别的任务可能已发布「待只读」并让切换排上写锁；tokio 的 `RwLock` 写者优先，请求会排在所有在途许可后面 | 取锁改成 `try_read_owned()`：取不到就按只读拒绝（503；缓存还是可写时原因报 `verificationFailed`，表示切换正在进行），取到之后再复查缓存。HTTP 写请求和后台许可共用这一步 | `db_access_tests::write_admission_fails_closed_when_a_transition_is_queued`：持有一个在途许可、直接排一个写者（缓存仍可写），`begin_write` 1 秒内被拒，后台许可也不给；在途许可放掉后写者完成、写请求恢复 |

第二轮修复的变异检查（只对这三处守卫）：
- 9 个变异，8 个被杀：
  - CRITICAL：Unix 比身份前先打开两个文件；Unix 只比路径。
  - HIGH：
    - 会话索引的 Pi 绑定不取许可。
    - 索引写入不取许可。第一次存活：gate 全拒时绑定那一步先停了，写入的守卫没被走到。补了「只给一个许可」的测试后被杀。
    - 用量扫描的写入不取许可。
    - flush 的增量不取许可。
    - web 的后台许可不拿锁（只看缓存）。
  - MEDIUM：写入准入改回 `read_owned().await`。
- 存活 1 个：取到读锁之后不再复查缓存。缓存检查和 `try_read_owned` 之间没有 `.await`，所以只有另一个线程恰好在这两步之间发布「待只读」、且切换还没排上写锁时，两种写法的行为才不同，无法确定性地构造。这种交错下请求会被放行，但切换要等它的许可，连接在它跑完之前保持可写，不会出现半截写入；复查只是把这个窗口再缩小。
- `learn_root`（hook 上报新的会话根目录）也改成先取许可，但没有单独的测试和变异。

第二轮之后仍留给 S10：
- ~~文件类路由（文件浏览、读文件、历史快照等）若被用户指向 data.db 本身，同样会在本进程里开关 data.db 的 fd、丢掉 SQLite 锁。~~ **已修**（`deb4d06a`）：新增 `cc-panes-web/src/data_db_guard.rs`（`AppState::data_db_guard`，`main` 用数据目录构造，测试默认不保护）。`/api/fs/read|raw|write|create-file|create-directory` 拒绝目标，`delete|rename|copy|move` 拒绝源（是 data.db 系列文件或包含数据目录的目录），也拒绝落点（改名 / 复制 / 移动成 data.db 系列文件）；本地历史的 7 个带 `filePath` 的路由同样拒绝，统一回 `403`，正文以 `PROTECTED_DATA_DB:` 开头；内容搜索（`/api/fs/search/contents`）经 core 新增的 `search_project_contents_skipping` 跳过这些文件。判定方式：文件名不分大小写、所在目录与数据目录 (dev, inode) 相同；手动跟符号链接（含悬空链接，链接环按受保护处理）；链接数大于 1 的文件再比 (dev, inode) 认硬链接。Unix 上只 `lstat` / `stat` / `readlink`，复用 `db_open::same_identity`，**不打开目标**。Windows 上身份比较用 `same-file`，会开句柄（`LockFileEx` 按句柄计，不丢锁）。
  - Codex R1 MEDIUM 曾促使先用大小、修改时间筛，再比身份。Codex R2 HIGH 指出这会漏掉真正的硬链接：两次 `stat` 之间 WAL 一追加，大小就变了。现在去掉了这层筛，任何会变的元数据都不参与判定。
  - Unix：对每个普通文件直接比 (dev, inode)（只 `stat`，不开文件）。
  - Windows：stable Rust 拿不到不开句柄的文件身份（`file_index`、`number_of_links` 都是 nightly），所以对每个普通文件都开句柄比，正确性优先，代价是内容搜索时多开句柄。
  - 测试 `data_db_guard::tests::hard_link_is_recognised_whatever_the_size_or_mtime`（WAL 追加前后都认出）。顺序测试构造不出两次 `stat` 之间的竞态，所以另加源码守卫 `identity_decision_never_consults_mutable_metadata`，锁住「判定里不出现会变的元数据」。没拦的：`/api/fs/list`、`/api/fs/info`、`/api/fs/search/files` 只 `stat` / 列目录，不开文件；本地历史的整项目操作（`init`、`labels/restore` 等）仍靠 `HistoryService::set_protected_roots`，它只拒绝数据目录**内部**的项目，祖先目录（例如把家目录当项目）的监听快照没有拦。测试 `data_db_guard::tests` 6 个（含 data.db 权限 000 时硬链接照样认出）、`resources_tests::fs_routes_refuse_the_data_db_files`、`local_history_tests::local_history_file_routes_refuse_the_data_db_files`。
- ~~`begin_write` 在切换进行中报的原因是 `verificationFailed`（`ReadOnlyReason` 没有「切换中」这一项）~~ **已修**（`deb4d06a`）：core 的 `ReadOnlyReason` 新增 `Switching`，标签 `switching`。`try_read_owned` 取不到、缓存仍可写时报它（HTTP 写请求和后台许可都走这里）。前端没有镜像这个枚举的 TS 类型，所以 TS 侧没改。测试 `db_access_tests::write_admission_fails_closed_when_a_transition_is_queued`（改为断言 `Switching`）。

#### Codex S2b 第三轮复审（2026-12-14）与修复

第二轮的 CRITICAL（Unix 不开 data.db 的 fd）和 MEDIUM（准入不排队）确认关闭；没有发现桌面回退、flush 增量丢失或锁顺序反转。先 `--no-ff` 合入 `origin/dev/v0.13.10`（#263 启动统一），无冲突。剩下的两处都在 `usage_stats_service.rs`：

| 级别 | 问题 | 修复 | 测试 |
|---|---|---|---|
| HIGH | 用量扫描在 `resolve_session_workspace()` **之前**就取了许可；Codex、Pi / OMP 的归属要重新打开并解析会话文件，慢文件系统会在持许可期间挡住只读切换 | 归属工作空间和三份聚合（按日、按模型、会话记录）都在取许可之前算完，许可只包住 `replace_file_usage` / `delete_jsonl_stats` 和 `upsert_scan_state` 两次写 | `flush_tests::usage_scan_resolves_the_workspace_before_taking_the_permit`：gate 在发许可的那一刻删掉 Codex 会话文件；先归属的实现读得到 `session_meta`，行落在启动历史里的工作空间 `ws-a`；先取许可的实现退回文件名作会话 id，落到全局工作空间 |
| MEDIUM | 算法版本要重置、却拿不到许可时，`ensure_scan_algo_version()` 不告诉调用方，扫描带着旧的 `scan_state` 继续：本该重算的文件会因为 mtime + size 没变被跳过 | `ensure_scan_algo_version()` 返回 `bool`，需要重置却被暂停时为 `false`，`refresh_usage_stats_from_cache` 整轮停下（返回 `Ok`，与 flush 暂停一致：暂停不是错误）。读版本失败、清空失败仍按原来的行为继续扫 | `flush_tests::deferred_algo_reset_stops_the_whole_scan`：gate 只拒绝第一次（重置），之后照常发许可；整轮只问了一次 gate，`usage_stats` 和 `usage_scan_state` 都是空的 |

变异检查（3 个，全部被杀）：
- 在归属之前先取一次许可。
- 重置被暂停后仍继续扫描。
- 重置被暂停时 `ensure_scan_algo_version()` 报「没问题」。

#### 门禁

`CARGO_TARGET_DIR=/Volumes/wxr-2t/mac-offload/rust/cc-book-target-web`：

- `cargo clippy -p cc-panes-web -p cc-panes-core -p cc-panes -p cc-panes-orchestrator -- -D warnings`：通过。
- `--all-targets --keep-going`：错误集合（lint 文本 + 文件）与基线 `1371e7a8`（在 `git archive` 导出的干净副本上测）逐条相同，42 条，都是既有的。复审修复后（合入 dev 之后）、第二轮、第三轮修复后（合入 #263 之后）各重跑一次，仍逐条相同。
- `cargo fmt --all --check`：通过。
- 生产代码没有新增 `std::thread::spawn`（`main.rs` 测试里那一处是既有的，在 42 条基线里）；core、web 不依赖 tauri；src-tauri 没有改动，桌面行为不变（core 的新入口桌面都不调用；共用的行为变化只有两处：`flush_pending` 写失败时不再丢增量；`sync_tasks` 回收打勾失败时报错、不重写文件）。

---

### 8.2 S4 记录（在途启动 fencing）

分支 `feat/rb-s4-fencing`，基于 `dev/v0.13.10` @ `7c004c4f`（已含 S1），中途 `--no-ff` 合入 `08a2dc67`（S3，#257）。门禁：
- `cargo clippy -p cc-panes -p cc-panes-core -p cc-panes-orchestrator -p cc-panes-daemon -- -D warnings` 干净。
- `--all-targets --keep-going` 的告警集与 `7c004c4f` 基线相同：39 条，按「文件 + 消息」比对，忽略行号。第一次跑多出 1 条，是本步新测试里的 `[x.clone()]`，已改成 `slice::from_ref`。
- `cargo fmt --all --check` 通过；`mcp_tool_catalog.golden.json` 与 `7c004c4f` 字节相同。
- REST 清单护栏、扫描护栏都在 cc-panes lib 测试里，通过。refactor guard 一行没改。

**做了什么**
1. **V54**（不改 V53）：`workflow_tasks.launch_epoch INTEGER`、`launch_started_at TEXT`，只加列，重放时 ALTER 被跳过。
2. **仓库**（`workflow_repo.rs`）：新增 `claim_task_fenced` / `refresh_claim_fenced` / `bind_receipt_fenced` / `settle_claim_fenced`。
   - 原方法保留，等于传 `None`，SQL 语义与原来相同。
   - 带 fence 时把 `(?e IS NULL OR lease_fence_clause(e, o))` AND 进同一条语句。
   - `bind_receipt_fenced` 在写回执的同一条 CAS 里写 `launch_epoch` / `launch_started_at`，只在第一次写回执时写，同一回执重复绑定不改。
   - 结算回 pending 时清掉 `receipt_binding_id` 和两列 launch。今天的代码路径里不会出现「pending 带回执」，所以只影响下面的 fenced 放回。
   - `ClaimedTask` 多带这两列。
3. **`DispatchJob.lease_epoch: Option<i64>`**：claim 时取 `LeaseService::fence()`（缓存）的 epoch。enforce 时 claim 本身就按这个 fence 做了 SQL fence，所以这个 epoch 在 claim 那一刻是真的。
4. **`WorkflowService` 接上租约**：
   - `set_lease(Option<WorkflowLease { service: Arc<LeaseService>, enforce }>)`；
   - 桌面 `DesktopLeaseRun::workflow_lease()` → `spawn_workflow_driver(state, cancel, lease)`，在起驱动器之前装上；
   - `DurableWorkflowDispatcher` 持有 `Arc<WorkflowService>`，派发时 `launch.launch_fence = workflows.launch_fence(job)`；
   - `bind_workflow_receipt` 把这个 fence 交给 `bind_receipt`，它记 epoch，enforce 时 fence 这次写。
5. **core 启动管线的前检 / 后检 / 补偿**（`session_launch/fence.rs` + `service.rs`）：
   - `LaunchFence { lease, fence, enforce }` 随 `LaunchSpec.launch_fence` 走。在 MCP 参数里它是 `#[serde(skip)] #[schemars(skip)]` 的内部字段，调用方传不进来，golden 不变。
   - 顺序：`plan` → **前检** → `create` → **后检** → `record`（挂派发绑定 = 写 running）→ 通告。
   - 两次检查都用 `LeaseService::holds_fence(&captured)` 查库，在 blocking 线程池上跑，不用缓存的 `holds()`。
   - 后检失败：补偿 = `TerminalBackend::kill_and_confirm`（复审后，见下文「复审第一轮」），返回 `LaunchError::Fenced`，不挂绑定、不写 `tasks` / launch_history、不通告。
   - 错误文本以 `[LAUNCH_FENCED] epoch=<E> ` 开头；退出没有被确认（kill 失败、超时没见退出、后端无法确认、会话已查不到）时改以 `[LAUNCH_FENCED_UNCLEAN] epoch=<E> ` 开头。
   - **只有 enforce 的 fence 进关键路径**（复审后）。enforce 关时管线里没有任何 fence 检查，只在挂绑定之后异步记一条日志。
   - `run_durable_dispatch` 照旧把这段文本经 `mark_dispatch_binding_failed` 写进子绑定的 `completion_summary`。这个函数用 `TaskBindingService::update`，即 S3 的 `write_tx` + 有序发布路径，所以「failed: fenced」也按 S3 的提交顺序发布。
6. **恢复规则**（`workflow_service.rs`）：
   - **等待（只在 Shared 且 enforce）**：回执无会话，且 `launch_epoch ≠ 当前 epoch`，且 `now - launch_started_at < CREATE_LAUNCH_DEADLINE + LAUNCH_FENCE_GRACE` → `Wait`。超时后按原规则 `Fail`。
     - 「当前 epoch」= 恢复方缓存的 fence epoch；enforce 时恢复方必然持有租约。
     - 任何一项未知（没有 epoch、时间解析不了、时间超前超过 `CLAIM_CLOCK_SKEW`）都按原规则。
     - `LAUNCH_FENCE_GRACE` = 50 + 10 + 30 秒。同一次启动可能建两次会话（paste 就绪超时 → kill → 带位置参数再建一次），所以宽限覆盖第二个 deadline、就绪等待，再加规划、后检和补偿的 30 秒。窗口合计 140 秒。
   - **fenced 放回（只在 enforce，复审后收紧）**：回执绑定是 Failed、没有会话、`completion_summary` 以规范的 clean 头 `[LAUNCH_FENCED] epoch=<E> ` 开头（可带 MCP 的 `错误: ` 前缀），且 `E` 等于这张回执 CAS 时记下的 `launch_epoch` → `ClaimRecovery::ReleaseFenced` → 结算回 pending → 重派。
     - 这个标记只在「确定没有会话活着」时写：前检失败（没建），或后检失败且 kill 成功。
     - unclean 标记不放回：照常等待，窗口过后判失败。
     - enforce 关时从不写这个标记，所以这条对桌面默认零影响。
   - 恢复的结算、旧回执的 pin，在 enforce 时都按恢复方当前的 fence 做 SQL fence；不持有租约时什么都不结算。
7. **驱动器**（`workflow_driver.rs`）：
   - `run_driver` 开头用 `startup_recovery_mode`：enforce 时把 `ExclusiveStartup` 降成 `Shared`（见下），否则原样。
   - enforce 且不持有租约（缓存 fence 为空）时不恢复、不推进，连进度保存都不做。唤醒先放进 deferred；之后某个 safety tick 发现已持有租约，才跑启动恢复并入队。
   - 不 enforce 时 `may_drive()` 恒真，循环与原来逐步相同。

**钩子形状：都不选。fence 随 `LaunchSpec` 进 core 管线，由管线自己查。** 理由：
- **派发器外包（`DurableWorkflowDispatcher` 前后各查一次）太粗。** `run_durable_dispatch` → `launch_task` 返回时，core 的 `record()` 已经提前把会话挂到派发绑定上（写了 running），也已经通告前端建标签。后检和补偿必须落在「建会话」和「挂绑定」之间，只有管线看得见这条缝。
- **`LaunchEnvironment::before_create/after_create` 不合适。**
  - 环境是宿主级的端口：桌面按调用现组装，daemon（S9）会有自己的实现。fence 却属于某一次派发（job 捕获的 epoch）。
  - 放在环境上，每个宿主都得把 per-job 状态塞进环境，还得各自实现 kill 补偿。
  - 放在管线里，检查和补偿在 core 只写一份，S9 的 daemon 环境什么都不用加。
- 对桌面零影响：`launch_fence` 只在 workflow 派发时为 `Some`。其它所有启动（REST、MCP `launch_task` / `dispatch_task`、cursor bridge）都是 `None`，管线一步不多。§8.1 S5 记录「偏差 2」由此关闭。

**`leaseEnforce` 语义**
- **关（默认）：桌面行为与今天相同。**
  - 驱动器照常起，`ExclusiveStartup` 不变；
  - claim / 续期 / 回执 / 结算的 SQL 不带 fence；
  - 恢复不用等待规则；
  - 管线里不做 fence 检查（复审 MUST-FIX 1）；挂绑定之后在一个脱离的任务里查一次库、只记 info（「enforce 会拦下这次启动」），从不拦截。
  - 唯一的新副作用：每次 workflow 派发多一次脱离关键路径的索引读，回执多写两列。
- **开：**
  - 不持有租约就不驱动；
  - 启动恢复用 `Shared`（S1 从不 clean 释放，在 S8 做排空 + clean 释放之前，没有任何 grant 满足 `allows_exclusive_startup`）；
  - claim / 续期 / 回执 / 结算都做 SQL fence；
  - 前检 / 后检失败就停下或补偿；
  - 丢了 fence 的结算不落地（`settle` 返回 false 并记「lost (or fenced)」），由新宿主的恢复决定去向；
  - Shared 恢复用等待规则；
  - 查不了库（`holds_fence` 出错）按丢失处理（fail closed）。

**单桌面为什么不会误判**
- epoch 只在「易主」或「释放后再申请」时变。同一持有者心跳失败后，下一次 tick 以续期拿回**同一个** epoch（S1）。`holds_fence` 只查归属不查新鲜度：心跳晚到、甚至租约已过期但没人接管时，它仍然成立。所以心跳抖动不会让前检 / 后检失败。
- 第一次申请还没结束：驱动器本来就经闸门等它（≤10 秒）。enforce 关时 job 没有 epoch 就不带 fence，什么都不查。enforce 开时没有 fence 就不驱动，不会拿一个空 epoch 去查。
- 心跳出错使缓存 fence 暂时为空：enforce 时驱动器在下一个 safety tick 之前暂停（不 claim），但在途 job 用的是自己捕获的 fence 查库，不受缓存影响。
- 唯一会让单桌面在 enforce 时「被 fence」的是数据库错误（fail closed）。此时 kill 掉新会话，结算按 job 的 fence 能落地，任务记 Failed，不会重复启动。

**测试**（全部用内存 SQLite；两个宿主 = 同一个库上两个 `WorkflowService` + 两个 `LeaseService`，各自注入时钟，B 比 A 的心跳晚 31 秒，申请即接管；交错用钩子强制，等待都有上限，没有 sleep）
- core `session_launch/fence_tests.rs`（6 个，复用 `service_tests` 的假环境，新增 `on_create` 钩子与 kill 失败开关）：
  - `a_held_fence_is_checked_around_create_and_launches_normally`：流水账钉住顺序 `fence_before_create → create → fence_after_create → attach_dispatch_binding → log → announce`；
  - `a_lost_fence_before_create_creates_no_session`：前检失败，不建会话；
  - `a_fence_lost_during_create_kills_the_session_and_writes_nothing`：建会话钩子里 B 接管 → kill、绑定无会话且仍 pending、不写 `tasks`、不通告；
  - `a_failed_compensation_is_reported_unclean`；
  - `enforce_off_only_logs_a_lost_fence`：前后都丢失，照常启动；
  - `the_check_uses_the_captured_epoch_not_the_cache`：A 释放后又拿到更新的 epoch，旧 fence 仍失效。
- core `workflow_fencing_tests.rs`（9 个）：
  - `bind_receipt_records_the_launch_epoch_in_the_same_write`；
  - `a_host_that_lost_the_lease_cannot_renew_bind_or_settle`：续期、回执、两种结算都被挡；`may_drive`、启动模式；
  - `enforce_off_writes_and_decides_exactly_as_before`；
  - `shared_recovery_waits_for_another_epochs_launch_then_falls_back`：窗口内三个时间点都等待，`ExclusiveStartup` 不等，窗口边界判失败；
  - `the_wait_rule_needs_a_different_recorded_epoch`：同 epoch、无 epoch 都按原规则；
  - `a_fenced_receipt_is_released_and_redispatched`：放回、B 在 epoch 2 重新 claim、新回执被接受、结算成功；unclean 不放回；
  - `recovery_without_the_lease_settles_nothing`；
  - `launch_may_be_in_flight_decision_table`；
  - `a_stale_cached_fence_cannot_claim`（变异 M16 之后补的）。
- core `workflow_driver_tests::an_enforcing_driver_waits_for_the_lease`：暂停时钟；跨过一个 safety tick 都不推进（连阶段状态都不变）；拿到租约后的下一个 tick 派发，job 带 epoch 1。
- src-tauri `workflow_fencing_e2e_tests.rs`（3 个，走真实 `run_durable_dispatch` 与 core 管线；测试后端加了 `on_next_create` 停车钩子）：
  - `a_host_taken_over_mid_create_compensates_and_the_new_host_redispatches_once`，即 §5.6 第 4 条：A 停在建会话里 → B 接管、Shared 恢复等待 → 放行 A，后检失败、kill `launch-session-1`、子绑定 failed 且带标记、无会话、任务仍 claimed（A 的结算被 fence）→ B 恢复放回 pending → B 重派 → `launch-session-2`。断言全程**只有一次**成功启动。
  - `without_compensation_the_new_host_fails_the_claim_after_the_window`：A 死在建会话中途，B 窗口内等，窗口后判失败，不重派。
  - `enforce_off_launch_is_unchanged_by_a_takeover`：同样的接管，启动照常完成，不 kill。
- enforce 关时桌面不变：docs/121 §4.1i 的 launch 特征测试（`launch_paths_tests`、`launch_ports_tests`、`dispatch_tools_tests`）和全部 workflow 驱动器特征测试一行没改，照过。refactor guard（`tokio::spawn(run_driver(driver,rx,cancel,RecoveryMode::ExclusiveStartup,))`）也没改。enforce 时降成 `Shared` 的决定在 core 的 `startup_recovery_mode` 里做。

**变异检查**（每次只改一处，跑相关过滤器，还原；脚本化执行）

| # | 变异 | 杀死它的测试 |
|---|---|---|
| M1 | 去掉前检 | core `a_lost_fence_before_create_creates_no_session`、`the_check_uses_the_captured_epoch_not_the_cache`、两个流水账测试 |
| M2 | 去掉后检 | core `a_fence_lost_during_create_…`、`a_failed_compensation_…`、`a_held_fence_…`；src-tauri `a_host_taken_over_mid_create_…` |
| M3 | 后检失败但不 kill（补偿） | core `a_fence_lost_during_create_…`、`a_failed_compensation_…`；src-tauri `a_host_taken_over_mid_create_…` |
| M4 | 去掉 Shared 等待规则 | core `shared_recovery_waits_…`、`a_fenced_receipt_…`；src-tauri `a_host_taken_over_mid_create_…`、`without_compensation_…` |
| M5 | 回执 CAS 不写 `launch_epoch` | core `bind_receipt_records_the_launch_epoch_…`、`shared_recovery_waits_…`、`a_fenced_receipt_…`；src-tauri 两个竞态测试 |
| M6 | 检查用缓存的 `holds()` 而不是 `holds_fence` | core `the_check_uses_the_captured_epoch_not_the_cache` |
| M7 | 忽略 enforce（关也拦） | core `enforce_off_only_logs_a_lost_fence`；src-tauri `enforce_off_launch_is_unchanged_by_a_takeover` |
| M8 | 结算不做 SQL fence | core `a_host_that_lost_the_lease_cannot_renew_bind_or_settle`；src-tauri `a_host_taken_over_mid_create_…` |
| M9 | fenced 回执不放回 | core `a_fenced_receipt_is_released_and_redispatched`；src-tauri `a_host_taken_over_mid_create_…` |
| M10 | 放回 pending 不清旧回执 | 同上两个（重派的新回执被拒） |
| M11 | 驱动器不按租约闸住 | core `an_enforcing_driver_waits_for_the_lease` |
| M12 | unclean 标记当成 clean | core `a_fenced_receipt_is_released_and_redispatched` |
| M13 | 派发器不带 launch fence | src-tauri `a_host_taken_over_mid_create_…`、`without_compensation_…` |
| M14 | 回执写入不做 SQL fence | core `a_host_that_lost_the_lease_cannot_renew_bind_or_settle` |
| M15 | 后检挪到挂绑定（写 running）之后 | core `a_held_fence_…`、`a_fence_lost_during_create_…`；src-tauri `a_host_taken_over_mid_create_…` |
| M16 | claim 不做 SQL fence | 第一轮**存活**：每个测试里要么缓存为空（提前返回），要么缓存有效。补了 `a_stale_cached_fence_cannot_claim`（B 已接管、A 的心跳还没跑，A 推进 claim 不到）之后被杀死 |

16 种，最终全部被杀死；M16 第一轮存活，补测试之后被杀死。新测试连跑 30 次：core 那组（fence_tests + workflow fencing + 驱动器）0 失败，src-tauri `fencing` 那组 0 失败。

**测试数**（基线 = `7c004c4f`；合入 S3 后的基线 = 下表减去本步新增）
- cc-panes lib：1207 → 1210（+3 端到端；S3 在此 crate 没加测试）。
- core lib：2602 → 2643 通过，外加既知的 `macos_privacy` 失败。其中本步 +16（6 + 9 + 1），其余 +25 来自 S3。`tests/it` 175 个通过。
- orchestrator 29（改了 1 个测试，没有增减）；daemon 133。

**留给 S8 / S9**
- **S8：clean 释放 + 排空。** 在那之前，enforce 时启动恢复一律 `Shared`：claim 了但没回执的任务要等 `STALE_CLAIM_AGE`（10 分钟）才放回；回执无会话的走等待规则后判失败。S8 做了 clean 交接，就应该按 `grant.allows_exclusive_startup()` 选模式（`LeaseService` 目前只缓存 fence、不缓存 grant，届时要一并存下）。
- **S8：首次取得租约后立即开始驱动。** enforce 时如果第一次申请没在闸门的 10 秒内成功，驱动器要等下一个 safety tick（≤60 秒）才开始。可以让心跳在 `Acquired` 时唤醒驱动器。
- **S9：daemon 的 `LaunchEnvironment` 不需要为 fencing 做任何事。** 只要它的派发器像桌面一样设 `launch.launch_fence = workflows.launch_fence(job)`，并且 `set_lease` 传 `enforce = true`。
- **S9 / S10：`save_progress`（归约器的状态转移）没有 fence。** 它不碰 claim，只按「读到的旧状态」做条件写；两个宿主都在推进时，最坏是重复做同一个转移，被条件写挡掉一次。写者独占（§5.5）由 S10 收口。`rearm_claim` 同样没 fence（它不改归属，只重启陈旧时钟）。
- **残留窗口：** 后检通过之后、`record()` 挂绑定之前，宿主停顿超过整个窗口（140 秒），新宿主会按原规则判失败（不重派）。那个会话会以「绑定 running、任务 failed」的形态留下来。这不会造成重复启动，因为只有带 clean 标记才会重派，但会有一个游离会话。缩小它要么给 TaskBinding 写入也加租约 fence（跨表，S10），要么让 `record()` 前再查一次（只是缩小，消不掉）。
- **daemon 后端的会话在宿主崩溃时不随进程消失。** A 崩溃在建会话中途时，daemon 里可能留下一个没人认领的会话，B 只会判失败、不会重派。清理这类孤儿属于 §6.3 的 outbox / 接管（S9）。

**拿不准、需要审阅者留意的点**
- kill 用的是 `KillReason::LaunchTimeout`，不是新的 reason。前端把它归为「回收类」（保留标签显示退出）；而被 fence 的会话从未通告，前端根本没有标签，所以用现有值最省事。如果日后要在日志 / 遥测里区分，要同时改 TS 的 `KillReason`。
- 被 kill 的会话的出生凭证（session restore 行）不清理。这与 paste 就绪超时重建时 kill 旧会话的既有路径一致。
- fenced 放回依赖 `completion_summary` 里的标记字符串，加上「Failed 且无会话」两个条件。别的写者若把带这个标记的文本写进一个无会话的失败绑定，会触发一次重派。我们自己的代码不会这么写。改成结构化字段需要新列或改 metadata（会覆盖回执指针），所以没做（复审后已收紧，见下）。

#### 复审第一轮（Codex）与处理

先 `--no-ff` 合入 S6 第二片（#258，`48c34e62`），再合入 S2（#259，`1371e7a8`），都没有冲突。S6 那次 `AppState` 改成 `terminal_backend: Arc<dyn LaunchSessionBackend>`、`host_ports` 拆分，本步代码不受影响。

| # | 审阅意见 | 处理 | 守护测试 | 变异 |
|---|---|---|---|---|
| MUST-FIX 1 | enforce 关时日志型后检在建会话和挂绑定之间 await 一次查库：worker 秒退时 `record_terminal_exit` 找不到绑定，死 worker 被记成 running；driver 中途被取消还会留下没挂绑定的会话 | 只有 `enforce` 的 fence 进管线（`spec.launch_fence.filter(enforce)`）。关时管线里没有任何 fence 步骤，挂绑定之后由 `observe_unenforced_fence` 在 `tokio::spawn` 的脱离任务里查库记日志 | core `enforce_off_reads_no_lease_between_create_and_attach`：把租约库锁住 1.5 秒，启动必须在 1 秒内完成并挂上绑定，流水账里没有 fence 步骤，随后 `record_terminal_exit` 把绑定记成 Failed（与 dev 相同） | R1 |
| MUST-FIX 2 | 补偿成功不代表 worker 停了：`kill_with_reason` 忽略 `process.kill()` 的结果 | 新增 `TerminalBackend::kill_and_confirm(id, reason, within) -> KillConfirmation`。trait 默认实现 = kill 后报 `Unconfirmed`（无法确认的后端不得触发重派）。`TerminalService` 的实现返回真实的 kill 结果，并在 `FENCED_KILL_CONFIRM_TIMEOUT`（5 秒）内轮询 wait 线程写入的 exit code。进程内后端、路由后端委托它。只有 `Exited` 才写 clean 头；kill 失败、超时、NotFound、后端无法确认都写 `[LAUNCH_FENCED_UNCLEAN]`，恢复不重派。`kill_with_reason` 的外部行为不变（多了一条 kill 失败的 warn） | core `kill_and_confirm_needs_a_successful_kill_and_an_observed_exit`、`an_unconfirmed_exit_is_unclean`；src-tauri `an_unconfirmed_kill_is_never_redispatched`（测试后端记录存活进程：kill 无效时 A 的进程一直活着，B 窗口后判失败、不重派，全程只有一个进程）；原端到端测试增加断言：补偿后没有存活进程，重派后只有 `launch-session-2` | R2 R3 R4 |
| MUST-FIX 3 | enforce 时在回执 CAS 前被接管：A 已建子绑定（带 workflowTask），B 接管，A 的 fenced bind 失败；B 的旧回执查找找到这个子绑定，pin 成 null epoch 回执并判任务失败——一个从未启动的任务被永久判失败 | enforce 时派发器在子绑定的 `workflowTask` 里加 `leaseEpoch`（`WorkflowService::receipt_metadata`）。恢复时旧回执查找找到的候选若带这个戳且没有会话，就是「现代、回执从未提交」：现代派发先写回执、再建会话，所以它从未启动。戳是**别的** epoch：那个宿主的 fenced bind 永远不可能成功 → 任务立即放回 pending，子绑定若未终态则标 Failed（`workflow receipt never committed …`）。戳是**本** epoch：本进程的派发器还可能 bind 成功 → 按「没有回执」的年龄规则处理，不 pin。没有戳的（真正的旧回执）规则不变 | core `a_takeover_before_the_receipt_cas_returns_the_task_to_pending`（真实的 fenced bind 失败 → B 恢复放回 pending → B 在 epoch 2 重派；以及 A 在 bind 前崩溃的变体）、`uncommitted_children_of_our_epoch_and_legacy_children_keep_their_rules` | R5 R6 R7 |
| SHOULD-FIX 4 | 用 `contains("[LAUNCH_FENCED]")` 匹配标记太宽，而且 enforce 关时也生效 | 规范格式 `[LAUNCH_FENCED] epoch=<E> …`，只认开头（允许 MCP 的 `错误: ` 前缀）；unclean 头不匹配；`E` 必须等于这张回执 CAS 时写下的 `launch_epoch`（同一条 CAS 绑定 generation）；只在 enforce 时生效。没做成独立结构化列：要么加列，要么改 metadata（会覆盖回执指针），这一轮不值得 | core `fenced_evidence_must_be_canonical_for_the_receipt_epoch_and_enforced`（文中引用、别的 epoch、旧格式都不放回；enforce 关时规范头也按原规则判失败） | R8 R9 R10 M12 |
| SHOULD-FIX 5 | paste 重试没有单独 fence；paste / submit 出错会跳过后检 | `launch_session_fenced`（旧的 `launch_session*` 等于传 `None`，签名不变）在 deferred prompt 粘贴前（`BeforePaste`）、paste 超时重建前（`BeforeRetry`）各设一个检查点，失败返回 `LaunchSessionError::Fenced { live }`，由管线补偿 `live`。会话已存在之后的错误（就绪查询、submit、kill 旧会话失败）返回 `FailedWithSession`，enforce 时管线照样跑后检；租约仍在手时与原来一样报建会话失败 | core `a_fence_lost_before_pasting_kills_without_pasting`、`a_fence_lost_before_the_paste_retry_creates_no_second_session`、`a_failed_paste_still_runs_the_post_check` | R11 R12 R13 |
| SHOULD-FIX 6 | 手动重试（`dispatch_retry`）会和自动重派赛跑 | `retry_params` 拒绝「归工作流恢复管」的子绑定：带 `workflowTask` 指针，且摘要以 fenced 头（clean 或 unclean）或 `workflow receipt never committed` 开头（`is_workflow_recovery_owned`）。普通失败的工作流子任务和非工作流绑定仍可重试 | src-tauri `retry_refuses_workflow_children_under_workflow_recovery`；core `workflow_recovery_owns_fenced_and_orphaned_children_only` | R14 |

**变异（第二轮）**：M1–M16 按新代码重新定位后重跑，R1–R14 是新增的。除 M7 外全部被杀死。M7（`admit` 忽略 enforce）现在是**等价变异**：`admit` 只在 enforce 时于管线里调用，enforce 关时只在脱离任务里调用、结果被丢弃，所以分支只影响日志。「关也拦」这一行为改由 R1（把未 enforce 的 fence 放回管线）守护，R1 被杀死。

**门禁与测试数（第二轮，合入 S6 第二片与 S2 之后）**
- clippy `-D warnings` 干净（新加的两处复杂类型改成别名 `LaunchedSession`、`ExitCodeSlot`）；`--all-targets` 告警集与 `7c004c4f` 基线相同（39 条）；fmt 通过；golden 与 `7c004c4f` 字节相同。
- core lib 2715 通过 + 既知 `macos_privacy` 失败（本轮新增 10：fence_tests 5、workflow fencing 4、`terminal_service` 1）；core `tests/it` 175 通过（`task_verification::timeout_preserves_output_and_kills_descendants` 第一次失败、单独重跑通过，本步未改动相关代码）；cc-panes lib 1220（本轮新增 2：端到端 1、重试 1）；orchestrator 30；daemon 133。

**仍然拿不准**
- daemon 后端（`DaemonTerminalBackend`）没有覆盖 `kill_and_confirm`，走默认 `Unconfirmed`。所以桌面跑 daemon 后端且 enforce 时，被 fence 的启动一律是 unclean：任务在窗口后判失败、不重派。安全（不重复），但 §5.6 第 4 条的「重派」只在进程内后端上成立。daemon 要能确认，需要协议里带回退出码（S9）。
- 会话在 kill 前已经自己退出、从会话表里移除时，`kill_and_confirm` 返回 NotFound，被归为 unclean。保守，代价是这种情形下任务判失败。
- `kill_and_confirm` 在 blocking 线程上以 10 ms 间隔轮询 exit code，最多 5 秒。只在 fenced 补偿时用。

#### 复审第二轮（Codex）与处理

第二轮确认已关闭：#1（OFF 时 create→attach 路径干净）、#4；脱离任务里的 OFF 观测没问题；5 秒确认只在 fenced 补偿里用；普通 kill 路径不变；真正丢了的回执 CAS 进不了 `create_session`。上一张表里 SHOULD-FIX 6 一行的「按摘要前缀判断」已被下表第 2 行取代。

| # | 审阅意见 | 处理 | 守护测试 | 变异 |
|---|---|---|---|---|
| MUST-FIX 1 | 陈旧的恢复会破坏别的宿主正在进行的启动：A 还缓存 epoch 1，B 已拿到 epoch 2；A 在 B 的回执提交前读到 claim，B 提交回执并进入建会话，A 再把 B 带戳、无会话的子绑定当孤儿标 Failed（先于有 fence 的结算），结算虽然失败但子绑定已被改。更糟：A 恢复途中重新拿到 epoch 3，结算成功并抹掉 B 已提交的回执（CAS 只比 generation 不比 `receipt_binding_id IS NULL`） | 「放回 pending」与「把孤儿标 Failed + 记恢复归属」放进**同一个** `BEGIN IMMEDIATE` 事务（`TaskBindingService::patch_if_guard`，走 S3 的写路径和有序发布）：先在事务里跑 `WorkflowRepository::release_receiptless_on`（同一 generation、`status = 'claimed'`、`receipt_binding_id IS NULL`、恢复方当前 fence 有效），只有它生效才改子绑定。所有恢复结算改用 `settle_recovered_claim_fenced`，额外要求 claim 的回执恰好是做决定时看到的那张（`receipt_binding_id IS ?`，无回执即 `IS NULL`）。前提：`workflow_tasks` 与 `task_bindings` 在同一个库（生产就是同一个 `data.db`；桌面端到端测试的工作流库是独立的，那条路径没在那里跑） | core `a_stale_recovery_cannot_touch_another_hosts_committed_launch`（B 绑定前 A 的陈旧 fence 放不回；B 提交后 A 不改子绑定；A 再拿到 epoch 3 也抹不掉 B 的回执）、`a_valid_release_and_the_orphan_mark_land_together_before_the_receipt`（另一顺序：A 持有效 fence 先放回，孤儿标记同时落地，B 的回执 CAS 失败）、`the_recovery_settle_requires_the_expected_receipt` | R15 R16 R17 R18 |
| MUST-FIX 2 | 手动重试仍会复制一个真正丢了回执 CAS 的孤儿：A 记的是「workflow claim lost before launch」，B 看到子绑定已 Failed 就不写孤儿摘要、直接放回，重试守卫两者都不认；反过来守卫只看摘要前缀、不要求 `leaseEpoch` 出处也不要求无会话，OFF 下普通 worker 的报告里碰巧有这段文字就不能重试（回归） | 恢复归属改成子绑定上的结构化元数据 `workflowTask.recovery = {reason, leaseEpoch}`（`RecoveryReason`：`receiptNotCommitted` / `launchFenced` / `launchFencedUnclean`），只写在带戳（`leaseEpoch`）的子绑定上：桌面派发在回执 CAS 丢失或启动被 fence 时与 Failed 同一次写入（`mark_workflow_child_failed`）；恢复的孤儿事务里也写（子绑定已是 Failed 时只补元数据、保留原摘要）。重试守卫 `is_workflow_recovery_owned` = 带戳 + 有 `recovery` + 无会话，**从不看摘要**。不带戳（enforce 关 / 旧派发）的子绑定元数据不变、重试与 dev 完全一样 | core `a_takeover_before_the_receipt_cas_returns_the_task_to_pending`（顺序一：A 先记 lost-CAS，B 后放回，归属保持、A 的原文保留）与 `a_valid_release_and_…`（顺序二）、`workflow_recovery_owns_only_stamped_sessionless_children_with_a_recorded_reason`；src-tauri `a_lost_receipt_cas_hands_a_stamped_child_to_recovery_only`（真实派发标记；不带戳的子绑定元数据原样）、`retry_refuses_only_recovery_owned_workflow_children`（带戳+归属拒绝；有会话、无归属、OFF 不带戳且摘要含各种标记都可重试） | R19 R20 R21 R22 |
| MUST-FIX 3 | paste 超时重建绕过了确认式拆除：`BeforeRetry` 之后用普通 `backend.kill()`（仍吞掉真实 kill 失败）；拆除期间租约易主时位置参数重建不再检查；之后对第二个会话的确认式补偿会写出 CLEAN，尽管第一个会话从未确认死亡 | 只对 enforce 的启动：`BeforeRetry` 检查 → 第一个会话 `kill_and_confirm` → 未确认就返回 `FailedWithSession`（第一个会话仍记在账上，管线后检只能以 unclean 收场，绝不建第二个）→ 确认退出后**紧挨着重建再查一次**归属，失败则 `Fenced { live: None }`（此时确实没有会话活着）。OFF 与非 workflow 路径（`fence = None`）仍是原来的普通 kill + 重建 | core `an_enforced_paste_retry_confirms_teardown_and_rechecks_before_creating`（拆除未确认：不重建；拆除期间被接管：重查拦下、只建过一次）、`an_unconfirmed_retry_teardown_never_ends_clean`（未确认 + 易主 → 管线后检得 unclean）；`a_fence_lost_before_the_paste_retry_creates_no_second_session` 的 `None` 分支照旧重建 | R23 R24 |

**变异（第三轮）**：M1–M16、R1–R14 按第二轮代码重新定位后重跑，新增 R15–R24。除 M7（等价变异，理由同上）外全部被杀死。

**门禁与测试数（第三轮，合入 #261、#262、#263 之后）**：#263（REST/MCP 启动统一）自动合并、无冲突；统一校验（`validate_launch_choices`）在 `validate_launch_spec` 里、先于 plan / 前检 / 建会话 / 后检，两者都保留。clippy `-D warnings` 干净；`--all-targets` 告警集与 `7c004c4f` 基线相同（39 条）；fmt 通过；golden 不变。core lib 2751 通过 + 既知 `macos_privacy` 失败（本轮新增 6）；core `tests/it` 175；cc-panes lib 1232（本轮新增 1）；orchestrator 30；daemon 143。

**拿不准（第二轮新增）**
- 事务式放回依赖两张表同库。生产成立；若将来 workflow 库和 task binding 库分开（例如 daemon 用 follower 打开不同文件），`release_receiptless_on` 会在事务里报「no such table」，恢复把该工作流记为 incomplete（不会误放回）。
- 拆除未确认但租约仍在手时，结果是普通的建会话失败（任务判失败、不重派），不是 unclean fenced：此时没有接管者，也就没有重派的竞争。

#### 复审第三轮（Codex）与处理

第三轮确认已关闭：事务式孤儿放回 / 回执 CAS、paste 超时拆除；enforce 关无回归（不带戳的子绑定保持 dev 的重试行为、不写元数据、热路径不多一次事务）；#263 后 fencing 与校验的顺序完好；无锁倒置（`publish_order → write_tx → connection`）。剩下两条只涉及 enforce 开。

| # | 审阅意见 | 处理 | 守护测试 | 变异 |
|---|---|---|---|---|
| HIGH 1 | 恢复归属元数据写失败会重新打开重复派发：`update_patch` 遇到瞬时 `SQLITE_BUSY`、只写状态的兜底却成功时，恢复仍看到 clean 摘要而重派，手动重试又因为没有元数据被放行 | 标记策略挪进 core 的 `record_failed_workflow_child`（桌面派发只调用它）：带戳且归恢复管的子绑定（真实 CAS 丢失或规范 fenced 头）**从不**在没有归属标记时被写成 Failed。那一次原子补丁（状态、摘要、`workflowTask.recovery`）最多试 `WORKFLOW_CHILD_MARK_ATTEMPTS`（3）次，每次本身已在 `busy_timeout` 里等过 BUSY；仍失败就 **fail closed**：没有只写状态的兜底，子绑定原样留着。恢复那边：回执已提交的，子绑定不是「Failed + 规范 clean 头 + 结构化 `launchFenced` 归属且 epoch 相同」就不放回，窗口后判失败、不重派；回执没提交的，由恢复自己的事务放回并标孤儿。干净重派规则 `fenced_without_session` 现在同时要求摘要与结构化归属 | core `a_recovery_owned_child_is_never_marked_failed_without_its_marker`（写入一直失败：尝试 3 次、从不兜底、结果 `LeftUnmarked`；第二次成功：一次原子写入带归属；不带戳 / 存储错误：走普通标记）、`a_clean_summary_without_recorded_ownership_is_not_redispatched`（只有摘要：窗口内等待、窗口后判失败） | R25 R26 |
| MEDIUM 2 | 回执存储错误被当成 CAS 丢失：`bind_workflow_receipt` 对数据库错误和真实 CAS 丢失都返回 `Err`，两者都打上 `receiptNotCommitted` 归属；瞬时错误过去后 `dispatch_failed` 仍能结算自己的 claim，工作流结束了，手动重试却永远被拒。单宿主即可触发 | `bind_workflow_receipt` 返回类型化的 `ReceiptBindError { Lost, Storage(String) }`：只有 `bind_receipt` 的 `Some(false)`（claim 已被放回 / 重新 claim，或 enforce 时租约易主）是 `Lost`；工作流服务不可用、写库出错都是 `Storage`。派发只在 `Lost` 时传 `receipt_lost = true`；`Storage` 走普通失败标记（不写归属，可手动重试） | src-tauri `a_receipt_storage_error_is_an_ordinary_failure`（真实 `run_durable_dispatch`，工作流服务不可用：子绑定 Failed、无 `recovery`、不归恢复管、从未建会话） | R27 R28 |

**变异（第四轮，按要求只查这两处守卫）**：R25–R28 全部被杀死。派发端本身不再有兜底分支（`LeftUnmarked` 只记日志），兜底与否完全由 core 的 `record_failed_workflow_child` 决定，R25 守着它。

**门禁（第四轮，精简）**：定向测试（core `workflow` / `session_launch`，src-tauri `fencing` / `retry_`）+ 一次全量。clippy `-D warnings` 干净；`--all-targets` 告警集与基线相同（39 条）；fmt 通过；golden 不变。core lib 2753 通过 + 既知 `macos_privacy` 失败（本轮新增 2）；core `tests/it` 175；cc-panes lib 1233（本轮新增 1）；orchestrator 30；daemon 143。

#### 复审第四轮（Codex）与处理

| # | 审阅意见 | 处理 | 守护测试 | 变异 |
|---|---|---|---|---|
| 1 | 带戳子绑定因存储错误失败后，在 `dispatch_failed` 结算它的 claim 之前就能手动重试。如果这次结算也失败，手动重试会启动一个替身，而原 claim 仍没有回执；同 epoch 的恢复随后把这条过期 claim 放回（`workflow_service.rs` 同 epoch 分支）并自动重派，任务跑两次 | 手动重试多一道守卫 `refuse_while_workflow_claim_outstanding`（`dispatch_retry.rs`，在 `retry_params` 之后、校验工作区之前）：只对带 `workflowTask.leaseEpoch` 戳的子绑定生效，按子绑定指针（`workflowId` / `stageIndex` / `taskKey` / `claimGeneration`）调用 `WorkflowService::retry_blocked_by_outstanding_claim`，后者查 `WorkflowRepository::claim_is_outstanding_without_receipt`：同一任务、`status = 'claimed'`、**同一代** `claim_generation`、`receipt_binding_id IS NULL`。只在这条 claim 仍未结算时拒绝；一旦被结算、放回或重新 claim（代数变了），普通存储失败照常可重试，不会被永久挡住。工作流服务未就绪时拒绝（稍后可重试）。不带戳的子绑定（enforce 关）不查工作流，保持 dev 行为 | src-tauri `manual_retry_waits_until_the_childs_claim_is_settled`（真实 claim + `receipt_metadata` 戳：claim 未结算时拒绝；`dispatch_failed` 结算后放行；去掉戳后不查工作流、直接放行） | R29 |

**变异（第五轮，只查这一处守卫）**：R29（守卫恒不拒绝）被 `manual_retry_waits_until_the_childs_claim_is_settled` 杀死。

**门禁（第五轮，精简）**：先 `--no-ff` 合入 `cd967b4d`（S2b，#264；docs/123 冲突按两边都保留解决，S2b 记录在前、S4 在后），再在合并结果上跑。定向测试（src-tauri `fencing` / `retry_`）+ 一次全量。clippy `-D warnings` 干净；`--all-targets` 告警集与基线相同（39 条）；fmt 通过；golden 不变。core lib 2775 通过（含 #264 带来的新增）+ 既知 `macos_privacy` 失败；core `tests/it` 175；cc-panes lib 1234（本轮新增 1）；orchestrator 30；daemon 143。

### 8.3 S8a 记录（daemon 宿主骨架）

S8 拆成两片：**S8a**（本片）只做宿主身份——开关、选举、租约、端口、manifest、health 身份、心跳、让出 / 交接、排空后释放，以及桌面在 daemon 当宿主时不起自己的监听；**S8b** 在 S6 第三片之后把工具面搬进 daemon 宿主。S8a 的工具面全部是占位。

**开关与默认行为**
- daemon 参数 `--orchestrator-host`、`--orchestrator-port`、`--orchestrator-bind-mode auto|loopback|all`（`cc-panes-daemon/src/orchestrator_host/mod.rs`）。环境变量 `CC_PANES_DAEMON_ORCHESTRATOR=0|false|off|no` 是硬关；WSL 内的 daemon 不当宿主；没有端口不当宿主。这些都是进程级的静态原因：supervisor 根本不起，`/api/daemon/status` 报 `orchestrator.phase = disabled` 和原因码。
- 设置 `orchestrator.host = desktop|auto`（默认 `desktop`），环境变量 `CC_PANES_ORCHESTRATOR_HOST` 只在取值合法时覆盖（`OrchestratorSettings::effective_host_mode`；纯函数版本 `host_mode_with_env` 供测试，不受进程环境影响）。daemon 每 2 秒至多重读一次设置，运行中切回 `desktop` 会让出；**配置文件在但读不了 / 解析失败时按 `desktop`**（不沿用内存里上次的 `auto`），文件不存在时按默认设置 + 环境变量。
- **默认 `desktop` 下什么都不变**：桌面 `lib.rs` 照旧直接调 `start()`；`start_daemon_process` 不加任何宿主参数（daemon 命令行逐字节相同）；即使 daemon 带了 `--orchestrator-host`，开关为 `desktop` 时它也不打开 data.db、不碰租约和端口（判定顺序：开关 → 打开 follower → 窗口）。`desktop` 模式的桌面不发 hello，在 daemon 眼里是「旧桌面」，即使 daemon 正在当宿主也会在 hello 超时（5 s）内让出——在桌面约 15 s 的绑定重试窗口之内。

**选举（`orchestrator_host/election.rs`，纯函数）** 优先级：没资格 > 交接请求 > 旧桌面（`kind=desktop` 连接超过 5 s 没发 `uiProviderHello`）> 更新协议的桌面（Q4：协议高者胜，相等归 daemon）> 不在宿主时：还有未定类的桌面连接、或 manifest 显示别的进程正在当宿主且 health 身份探活通过 > 申请。判定为申请之后仍要租约裁决：拿不到租约就不绑端口——**端口不是互斥，租约才是**。

**任期（`orchestrator_host/supervisor.rs`）**
1. 以每任期一个的持有者身份 `daemon-{pid}-{startedAt}` 经 follower 申请租约（`LeaseRepository` 在 follower 上一律走 `follower_write_tx`：每次写入都在 `BEGIN IMMEDIATE` 里重查 schema 窗口）。`startedAt` 是取得宿主身份的时刻，也是 manifest / health 报的值。
2. 心跳 10 s，用 core 新增的**只续不抢**的 `TermHeartbeat`：只续本任期的 fence，任何一次续租没成功（被接管、被释放、出错）本任期就结束，绝不像 S1 的 `LeaseHeartbeat` 那样重新申请、在新 epoch 下继续；释放也只针对本任期的 fence（`release_fence`）。S1 桌面默认路径仍用 `LeaseHeartbeat`，没有改。
3. 绑端口：§3.2 第 4 条的 1/2/4/8 s 重试，5 次都失败 → 按拿到时的状态释放租约、冷却 30 s。每次绑定前对数据库核对 fence 与资格；退避期间续租失败、关停立即结束任期，连接 / hello / 交接请求变化立即重判。绑定地址沿用桌面的规则（`decide_bind` 等搬到 `cc-panes-core/src/utils/orchestrator_bind.rs`，桌面 re-export，行为不变）。
4. manifest：与桌面同形；会话 token 沿用上一任宿主留下的 manifest（已在运行的 CLI 会话不断联），没有才生成；桥 token 每任期新生成。发布之前、开门（`InflightGate::open` + serve）之前各对**数据库**核对一次 fence（`holds_fence`）、资格与选举，任一不过就不发布 / 退役已发布的、释放。先写 manifest 再 serve。core `health_matches_manifest` 和 ctl `validate_identity` 都接受 daemon 宿主（测试覆盖）。
5. 当宿主期间：续租失败立即结束；每个周期（生产 1 s）监听是否还活着、对数据库核对 fence、重跑选举（`hosting = true`：未定类桌面与外来 manifest 不再让 daemon 让出，旧桌面 / 更新协议 / 交接 / 开关 / 窗口仍会）。
6. 结束：
   - 让出或关停：`orchestrator.host` 状态置 `draining` → 关门（新请求 503 `ORCHESTRATOR_HANDOVER`，retryable）→ 排空（上限 60 s）→ 关监听 → 退役 manifest（保留 token）→ 释放租约。**只有排空完成、且拿到时就是 clean 交接（`allows_exclusive_startup`）才 clean 释放**，否则 unclean：继承来的 unclean 不会被洗白。
   - 租约被接管或查不清（`LeaseLost`）：不排空，立即关门、停监听、退役；释放落空（`NotOwned`）。
   - 当宿主期间库被迁出窗口：让出；follower 不在窗口外写，所以释放失败、租约等 30 s 过期——fail closed。
- 宿主 runtime 是 `thread::Builder` 线程上的 2 worker tokio runtime（Q1）；daemon 关停时先 `join`（排空 + 释放），再 `persist_all`。

**工具面占位（`orchestrator_host/listener.rs`）** `GET /api/health` 报 `{status, service, pid, startedAt}`；其余路径先鉴权（Bearer 或 `?token=`，常量时间比较，401），通过后返回 503 `NOT_YET_IN_DAEMON_HOST`。`McpToolHandler` 和工具没有搬动。

**daemon 私有 API**
- `/api/daemon/status` 新增 `capabilities: ["orchestrator_host_v1"]` 和 `orchestrator`（`DaemonOrchestratorStatus`：`enabled / eligible / host / phase / reason / leaseEpoch / port / inflightLaunches`，全部可缺省）。supervisor 一建好就报 `starting`，桌面不会把初始的 `disabled` 误读成「daemon 不会当宿主」。
- `POST /api/orchestrator/handover`（daemon token）：请求 daemon 交出宿主身份；daemon 让出并在 30 s 保持期内不再申请。
- control WS：`handle_control_ws` 登记连接、hello 记录 `orchestratorProtocol` 与是否声明 `host_coordination_v1`、断开时注销（`OrchestratorControl` 三处一行的钩子，S7 的协议和队列没有改）。宿主状态经已有的 `set_host_state` 进 welcome 和快照。

**桌面（只在 `auto`）** `orchestrator_service/host_coordinator.rs`：协调线程（`thread::Builder`）每 2 s 看一次——租约在别人手里且活着 → 不起监听（UI 提供者照 S7 挂在 daemon 上）；租约空着时，daemon 不存在 / 旧 daemon / 明确不当宿主 → 以 S1 桌面身份申请；daemon 可能当宿主（`starting / acquiring / binding / hosting`，或在等我们 hello）或问不到 → 先让 10 s。
- 拿到租约后把 **fence** 作为 `DesktopHostTerm` 交给 `start()`：auto 任期不起 S1 的租约任务，改用 `TermHeartbeat` 只续这个 fence；**发布 manifest 之前、起驱动器之前各对数据库核对一次**，不过就不发布 / 退役、不起驱动器、释放；续租失败时先 abort 驱动器，再关监听（graceful），退役 manifest，状态报 failed。默认 `desktop` 下 `take_host_term()` 为 `None`，这些守卫全是空操作，S1 路径不变。
- 取消：取消句柄在协调线程起来**之前**登记；申请前、`start()` 前各查一次取消；`start_host_term` 与 `shutdown()` 在同一把锁下互斥，关停之后不会再起；拿到租约后被取消就 unclean 交还。协调线程起不来时 **fail closed**（不起编排监听）。
- hello 声明新能力 `host_coordination_v1`。daemon 只把声明了它的桌面当作会协调的桌面；发了 hello 却没声明的（S7 首版、S8a 之前的 dev：它们在 `auto` 下照样无条件 `start()`）立即按旧桌面让出。
- 拉起 daemon 时的宿主参数取自桌面启动时的设置快照（`TerminalDaemonLifecycle::snapshot_orchestrator_host_args`），不再每次拉起都重读配置文件。
- WSL 信号的启动历史一半：桌面与 daemon 同一条规则——最近 500 次启动（`orchestrator_bind::recent_launches_signal_wsl` / `RECENT_LAUNCH_RUNTIME_KINDS_SQL`）。

**覆盖的矩阵行**（`orchestrator_host/supervisor_tests.rs`，真实 data.db + follower + 临时端口；`host_coordinator_tests.rs`；`orchestrator_host_ws_tests.rs`）
| 行 | 测试 |
|---|---|
| #2 N 桌面 + L daemon | `daemon_hints_are_read_from_the_status`（缺 capability → Legacy → 桌面立即申请）、`without_a_daemon_host_the_desktop_starts_at_once` |
| #3 同协议新桌面 | `equal_protocol_keeps_the_daemon_and_a_newer_desktop_takes_precedence`（welcome 报 `host: daemon` 与 epoch）、`the_desktop_waits_while_the_daemon_hosts_and_takes_over_when_it_goes_away`、`real_lease_handover_from_a_daemon_host_to_the_desktop` |
| #4 桌面协议更新 / 库超出窗口 | 同上（协议 2 的桌面）、`a_database_newer_than_the_window_keeps_the_daemon_out`、`a_migration_past_the_window_while_hosting_makes_the_daemon_step_down` |
| #5 旧桌面 | `a_legacy_desktop_makes_the_daemon_yield_until_it_disconnects`（让出、断开前不申请、旧桌面租约活着时不绑端口、unclean 退出后接手且不宣称 clean）、`a_live_foreign_manifest_is_respected`、`control_connections_feed_the_host_election` |
| #6 无桌面 | `without_a_desktop_the_daemon_hosts_with_a_verifiable_identity`（manifest、health、ctl 身份、占位工具面、clean 关停）、`the_daemon_reuses_the_previous_hosts_session_token` |
| #10 开关 | `switch_desktop_never_touches_lease_port_or_manifest`、`switching_to_desktop_while_hosting_yields`、`static_kill_switches_never_start_the_supervisor`、`orchestrator_host_args_are_empty_unless_the_switch_is_auto` |
| 选举 / 交接 | `desktop_and_daemon_racing_never_produce_two_hosts`（8 轮，屏障同时起跑）、`a_daemon_restart_hands_over_clean_with_a_higher_epoch`、`a_desktop_restart_hands_the_host_to_the_daemon_without_claiming_a_drain`、`the_lease_is_the_arbiter_and_no_lease_means_no_port`、`a_handover_request_yields_and_holds_off_for_the_hold`、`a_stolen_lease_stops_the_host_at_once`、`bind_failure_releases_the_lease` |
| 排空 | `release_waits_for_in_flight_work_and_is_clean_after_the_drain`（排空中仍持租约、503 `ORCHESTRATOR_HANDOVER`、health 仍通）、`a_drain_that_times_out_releases_unclean` |

所有等待都有上限（10 s，watch 驱动），「某事不发生」用 300 ms 有界窗口断言。测试只绑 `127.0.0.1:0` 分到的端口，不碰 47821 / 47822 / 18080。

**变异检查**（第一轮，全部被测试抓住）：clean 释放不看继承状态；跳过排空；去掉 fence 检查；忽略开关；排空时不关门；忽略旧桌面；协议相等归桌面；忽略外来 manifest；`stopped` manifest 当活着；占位监听不鉴权；协调器无视活租约；协调器不让 daemon。

**留给 S8b / S9 的**
- S8b（S6 第三片之后）：daemon 宿主上的 (a) 工具、(b) 经 S7 握手路径（`uiAccept / uiGo`，#261）转发给桌面、(c) 继续 `NOT_YET_IN_DAEMON_HOST`；MCP golden 与 REST 护栏随之。auto 模式下 daemon 当宿主期间 MCP / REST 不可用——这是 `auto` 仍不能当默认值的原因。
- 在途计数（`InflightGate`）现在只有测试会进；S8b 的工具调用和 S9 的启动要经它进门，排空才有意义。
- 桌面 → daemon 的运行期交接（桌面当宿主时 daemon 变得有资格）没有做：桌面一旦起了监听就当到退出。桌面退出时 S1 仍是 unclean 释放，daemon 接手后不能独占启动。
- 桌面不调 `POST /api/orchestrator/handover`；daemon 在 `desktop` 开关下靠「没 hello = 旧桌面」让出。桌面启动时主动请求让出（矩阵 #10 原文）留给 S13 灰度前。
- daemon 是在桌面启动时按当时的开关拉起的：运行中把开关从 `desktop` 改成 `auto`，要等 daemon 换代才带上宿主参数（之前桌面看到 `notRequested`，自己当宿主）。
- S9：daemon 的 `LaunchEnvironment`、驱动器进 daemon（`RecoveryMode` 按 §5.2，`allows_exclusive_startup` 已经如实传递）、outbox、hook / 状态机。

**拿不准的**
- 桌面的「让 daemon 10 s」与 daemon 的 hello 超时 5 s 是经验值，没在真机上调过。
- `a_migration_past_the_window_while_hosting…` 接受两种结局（窗口让出或 fence 查不清）：哪一个先发生取决于这一轮先查 fence 还是先查窗口，两者都停服务、都不在窗口外写。
- 选举每轮在不当宿主时会对外来 manifest 发一次 HTTP 探活（只在其余条件都允许申请时）。
- ~~发了 hello 的 S7 首版桌面按「会协调」算~~：第一版记录在这里写错了——S7 首版和 S8a 之前的 dev 在 `auto` 下会发 hello，**同时**无条件 `start()`。已改为看 `host_coordination_v1`（见下）。
- auto 任期失去租约时（第二轮审阅修订）：**立即**退役 manifest、状态置失败、停驱动器和监督任务，不等连接排空；graceful 排空最多 2 s（`LOST_TERM_DRAIN`），到时丢掉 serve future、关监听，剩下的连接任务（例如长连的 MCP SSE）随编排 runtime 结束被取消（`end_term` 释放有 7 s 上限，所以最多再多几秒）。这几秒里已在处理中的请求的编排写入还没有 fence（S4 的事），仍可能与新宿主交错。测试 `an_open_stream_does_not_hold_up_cleanup_after_the_lease_is_lost`（真实 axum + 一直开着的流式响应：清理 1 s 内完成，服务器在排空上限后被收掉）。变异 3 个全部被杀死：清理等排空之后才做；排空不设上限；无视失去信号。

#### S8a 审阅修订（Codex 第一轮：不可合并 → 修订）

| # | 问题 | 修法 | 测试 |
|---|---|---|---|
| M1 | auto 下桌面可以在不持有租约时服务：协调器把授予压成 bool，`start()` 之后靠 S1 只记日志的心跳；暂停后被接管再恢复仍会发布、起驱动器；协调线程起不来就跳过申请 | fence 作为 `DesktopHostTerm` 交给 `start()`；发布前、起驱动器前对数据库核对；任期心跳只续该 fence，丢失即 abort 驱动器、关监听、退役；协调线程起不来不起监听 | `the_term_guard_checks_the_database_and_passes_the_default_path`、`losing_the_term_stops_the_server_and_the_driver`、`ending_a_lost_term_does_not_touch_the_new_holder`、`start_receives_the_acquired_fence` |
| M2 | daemon 绑定退避只看关停；当宿主时 fence 只在缓存变了才查库 | 每次绑定前、发布前、开门前、每个周期都对数据库核对 fence 与资格；退避期间续租失败 / 关停立即结束，连接 / 交接变化立即重判 | `a_stolen_lease_stops_the_host_within_a_poll_not_a_heartbeat`（心跳 1 h，靠每周期查库）、`losing_the_lease_during_bind_backoff_ends_the_term_before_publication`、`a_handover_during_bind_backoff_ends_the_term_before_publication` |
| M3 | 复用的 S1 心跳失去后会重新申请，拿到更新的 epoch 后仍按原授予的 `inherited_clean` 释放 | core `TermHeartbeat`（只续不抢，丢失即结束）+ `release_fence`；S1 默认不变 | core `a_term_heartbeat_never_reacquires_and_releases_only_its_own_fence`、`a_term_heartbeat_renews_and_releases_its_fence`；daemon `after_a_takeover_the_next_term_carries_the_unclean_state` |
| M4 | 协调器只在失败的一轮后查取消，查状态 / 申请期间到达的关停会漏掉 | 申请前、`start()` 前查取消；句柄先登记后起线程；`start_host_term` 与 `shutdown` 互斥；取消后交还租约 | `a_cancel_that_arrives_during_a_status_read_stops_before_acquiring`、`a_cancel_that_arrives_during_the_acquire_hands_the_lease_back`、`a_start_refused_by_shutdown_hands_the_lease_back`、`after_shutdown_the_coordinator_can_neither_register_nor_start`、`shutdown_cancels_a_registered_coordinator_and_takes_the_pending_term_path` |
| S5 | hello ≠ 会协调 | `host_coordination_v1`；没声明的 hello 立即按旧桌面 | `a_hello_without_host_coordination_counts_as_a_legacy_desktop`、`a_desktop_that_does_not_coordinate_is_yielded_to_like_a_legacy_one` |
| S6 | WSL 启动历史规则不一致（500 条 vs 全部） | core 共用规则 | `only_the_recent_launch_window_counts`、`the_wsl_launch_signal_uses_the_desktops_recent_window` |
| S7 | 默认模式下每次拉起 daemon 都同步重读配置；daemon 配置坏了仍沿用旧 `auto` | 启动快照；坏配置 → `desktop` | `orchestrator_host_args_are_empty_unless_the_switch_is_auto`、`a_failed_reload_never_keeps_a_previous_auto`、`a_corrupt_config_file_turns_hosting_off` |
| S8 | 测试：竞态用裸 socket；被接管只证明「最终停了」；临时端口预留在用之前就放掉；设置测试依赖进程环境 | 竞态里桌面一方按 auto 桌面的顺序（申请 → 绑定 → 查库 → 发布）走，并断言只有赢家发布 manifest；接管测试把心跳设成 1 h、断言 5 s 内停；端口占位到用之前（再由绑定重试兜底）；设置判定改纯函数传 env | 同上 |

另：任期结束后状态没有离开 `hosting`（`/api/daemon/status` 会短暂报 `host: true`），新测试抓到后改为任期结束即置 `standby(cooldown)`。

**变异检查（第二轮，只针对必修项的守卫；每次改一处，跑对应 crate 的测试后还原）**，21 个全部被杀死：
- daemon：`recheck` 忽略数据库 fence；退避不理续租失败；退避不理连接 / 交接变化；当宿主周期不查库；当宿主不理续租失败；发布前不核对；开门前不核对。后三个第一轮存活，为此加了测试钩子 `TermHooks`（绑定后、发布后各一个插入点，生产为空）和三个测试：`a_takeover_between_bind_and_publication_never_publishes`、`a_takeover_between_publication_and_admission_never_admits`、`a_failed_renewal_ends_the_term_without_waiting_for_a_poll`。
- core：`TermHeartbeat` 失去后重新申请；失去不通知；释放用缓存的 fence 而不是任期 fence。最后一个第一轮存活，加了 `a_term_release_ignores_a_newer_cached_fence`。
- 桌面：任期守卫恒放行；忽略续租失败；失去时不 abort 驱动器；申请前不查取消；申请后不查取消；`start_host_term` 不看关停；`register_host_coordinator` 不看关停；`start` 被拒后不交还租约。

**与 S4（#265）的衔接**：S4 的 workflow fencing 从 S1 租约任务拿租约（`DesktopLeaseRun::workflow_lease`）。auto 任期不起 S1 租约任务，合入后若不处理，auto 桌面的驱动器就**完全没有** S4 fencing。已改为 auto 任期用任期自己的租约服务（`term_workflow_lease`，缓存的 fence 即任期 fence），enforce 同样取 `orchestrator.lease_enforce`；默认路径不变。测试 `an_auto_term_hands_its_own_fence_to_the_workflow_fencing`。S4 记录里「留给 S8」的两条（按 `allows_exclusive_startup` 选恢复模式、首次取得租约即唤醒驱动器）S8a 没做：daemon 宿主还不跑驱动器，留给 S8b。

没覆盖到的：`lifecycle.rs` 里调用这些守卫的位置（Tauri `start()` 在单测里起不来）和 `lib.rs` 协调线程起不来时的 fail closed，都只靠代码审阅。

### 8.4 S8b 设计（实施前）

> 状态：设计，未实施。基线 `dev/v0.13.10` @ `86e9265e`（S8a #267 已合入）。本节的 `file:line` 都在该提交上核对过。S6 第三片（下称 S6c，分支 `refactor/rb-s6c-move-surface`，进行中）会把 `McpToolHandler`、工具、REST handler、`build_router`、`mcp_auth_middleware`、`mcp/handler.rs` 搬进 `cc-panes-orchestrator`。这些文件搬走后路径会变，实施时**以符号名为准**。
> 范围：§8 的 S8 行里 S8a 没做的部分，即 daemon 宿主上的 (a) 工具、(b) 转发、(c) 返回 `NOT_YET_IN_DAEMON_HOST`，再加上 S8a「留给 S8b」的三条（§8.3 末尾）：工具调用经 `InflightGate` 进门、S4 留下的两条驱动器事项、MCP golden 与 REST 护栏随之。
> 不在范围：daemon 建会话、派发、驱动器真正在 daemon 里跑（S9）；桌面 / web 的编排写入改经宿主（S10）；桥子路由反代（S11）；token 轮换与状态 UI（S12）。

#### 8.4.0 结论

- **一套路由，两个宿主。** daemon 直接用 S6c 之后 crate 里的 `build_router` 和 `McpToolHandler`，不另写一份。宿主差异全部经 `AppState` 上的端口注入：已有 5 个，S8b-0 再加 3 个，即 `HostSurfacePolicy`、`Admission`、`DesktopToolHost`（§8.4.1）。所以 `tools/list` 在两个宿主上由同一段代码生成，golden 天然相同（§8.4.2 末）。
- **分类（S8b 完成时）**：
  - MCP 131 个：(a) daemon 执行 86 个；(b) 经握手转发桌面 UI 24 个；(c) 21 个。(c) 又分两种：
    - (c1) 12 个：只有桌面有实现，经同一条握手转发，桌面不在时返回 `DESKTOP_NOT_RUNNING`；
    - (c2) 9 个：启动类，一律返回 `NOT_YET_IN_DAEMON_HOST`，S9 解除。
  - REST 22 条加挂载点 8 个：(a) 22、(b) 1、(c2) 7。
  - 与 §2 相比有三处变化，都列在 §8.4.2：`message_tab` 由 (b) 改为 (a)；`/api/hook-event` 由 (c) 改为 (a)；C2、C3、C4 由「需先移植」改为「转发桌面」（C4 即 Q10 原定的做法）。
- **硬前置（阻塞）**：data.db 的仓储几乎全部直接调 `Database::connection()`。这个方法在 follower 上一律返回 `DB_FOLLOWER_RAW_CONNECTION`（`cc-panes-core/src/repository/db.rs:1806`）；目前只有 `LeaseRepository` 走 `follower_read` / `follower_write_tx`（`orchestration_lease_repo.rs:91–104` 的分派宏）。
  - 后果：不先把仓储改成 follower 可用，daemon 上**任何**碰 data.db 的 (a) 工具都会失败，连 `call_tool` 开头的调用计数也写不进去（`OS/mcp/handler.rs:17–25`）。
  - 这件事 S2b 原本推到 S10（「逐个仓储改 follower 句柄留给 S10」，§5.3）。S8b 必须把它提前，单列为 S8b-R（§8.4.7）。
- **另一个协调点**：S6c 原计划让 (b) 类工具以 `DesktopTools` 的形式留在 src-tauri，再用 `ToolRoute::new_dyn` 重新包装（§8.2 S6 第一片第 2 条）。这样 daemon 链接不到这些工具的声明，`tools/list` 就对不上。
  - S8b-0 的做法：把这 36 个「桌面执行」工具的**声明**（`#[tool]`、描述、参数类型）也放进 crate，函数体统一走 `DesktopToolHost` 端口。
  - 如果 S6c 还没合入，最好让 S6c 直接按这个形状做，免得同一批工具搬两次（【待拍板】U3）。

#### 8.4.1 daemon 侧的 `AppState`

**构造分两层**
- **`HostServices`**：随 `HostDb` 走，follower 打开一次就构造一次，缓存在 supervisor 里（与 `cached_db` 同生命周期，`supervisor.rs:345` 的 `term(db, cached_db, ..)`）。里面是全部无状态或基于 data.db、文件的服务。
  - 新增：`orchestrator_host::start`（`cc-panes-daemon/src/orchestrator_host/mod.rs:285`）多收一个 `HostSeed`，内容是 daemon 已经构造好的进程级对象：`TerminalService`、`InProcessTerminalBackend`、`CliToolRegistry`、`ProviderService`（follower）、`LaunchProfileService`、`SharedMcpService`、`ExternalSkillRegistry`、`WsEmitter`。
  - 这些对象今天在 `create_terminal_backend`（`cc-panes-daemon/src/main.rs:359`）里构造后就被丢掉，要扩展 `TerminalParts` 把它们带出来。调用点在 `main.rs:302`。
- **每任期一份的 `AppState`**：会话 token、桥 token、`started_at`，以及所有进程内的表（`tasks`、pending 队列、delivery 锁、`ai_panels`、`pending_queries`），**每个任期都新建**。`SessionStateMachine` 也每任期新建，理由见 §8.4.3 第 5 步。
  - 这样上一任期的在途状态不会带进下一任期；§3.3 已经接受交接时丢掉这部分进程内状态。

**字段逐个落实**（行号是 `src-tauri/src/services/orchestrator_service/context.rs` 的，S6c 会把它搬进 crate）。分类：**实现** = daemon 自己做；**转发** = 经 S7 control WS 和握手交给桌面；**不可用** = 返回错误码。

| 字段 | 位置 | daemon 实现 | 类 | 片 |
|---|---|---|---|---|
| `retry_gate` | `:68` | 新建 `RetryGate`；只有 `/api/retry-dispatched-task` 用，这条路由是 (c2) | 实现（闲置） | 1 |
| `token` | `:70` | `OrchestratorToken::new(本任期会话 token)`，token 取自上一任 manifest（`supervisor.rs:455–460`）。`mcp_auth_middleware` 用它，轮换留 S12 | 实现 | 1 |
| `bridge_token` | `:72` | 本任期新生成的桥 token。**改动**：`manifest_value(.., &generate_token(), ..)`（`supervisor.rs:472`）里现生成、写进 manifest 的那枚，要先生成好，同时交给 manifest 和 `AppState` | 实现 | 1 |
| `started_at` | `:73` | `HostIdentity.started_at`（取得宿主身份的时刻）。`handle_health`（`OS/transport/rest_launch.rs:12`）报 `std::process::id()` 和它，与 S8a 占位监听报的值相同（`listener.rs:72–79`） | 实现 | 1 |
| `local_terminal_service` | `:74` | daemon 的 `TerminalService` | 实现 | 1 |
| `terminal_backend: Arc<dyn LaunchSessionBackend>` | `:79`；trait 在 `cc-panes-core/src/services/session_launch/ports.rs:43` | 新增 `DaemonSessionBackend`：`backend()` 返回 `InProcessTerminalBackend`；`backend_kind()` 返回 `Local`；`create_session()` 返回 `AppError` `NOT_YET_IN_DAEMON_HOST`（S9 换成 daemon 的 `LaunchEnvironment`）；`spawn_launch_history_backfill()` 空操作（S9） | 实现 / 建会话不可用 | 1 |
| `session_restore_service` | `:82` | core `SessionRestoreService`（follower 仓储） | 实现 | R→1 |
| `provider_service` | `:83` | daemon 的 follower `ProviderService`（`main.rs` 中的 `ProviderService::follower`） | 实现 | 1 |
| `launch_profile_service` | `:84` | daemon 已有一份；按文件戳重读（`launch_profile_service.rs:83–167`），跨进程安全 | 实现 | 1 |
| `shared_mcp_service` | `:85` | daemon 已有一份；它的 running map 由桌面推送（`server.rs:1881–1883`）。生命周期工具是 (c1) | 实现（配置） | 1 |
| `mcp_config_service` | `:86` | core `McpConfigService::new(..)` | 实现 | 1 |
| `project_service` | `:87` | core，follower 仓储（`project_repo`） | 实现 | R→1 |
| `workspace_service` | `:88` | daemon 已有一份（`main.rs:313` 那份，与 `HostContext` 共用） | 实现 | 1 |
| `ssh_machine_service` | `:89` | core。**注意**：配置缓存在内存里（`ssh_machine_service.rs:32`），daemon 侧要在每次读之前重读，见风险 K4 | 实现 | 1 |
| `todo_service` | `:90` | core，follower 仓储（`todo_repo`） | 实现 | R→1/2 |
| `memory_service` | `:91` | core `MemoryService::new(memory_db_path)`。memory.db 是独立库，`cc-memory/src/db.rs` 只做 `CREATE TABLE IF NOT EXISTS`，不属于 data.db 的迁移约定 | 实现 | 1 |
| `task_binding_service` | `:92` | core，follower 仓储（`task_binding_repo` + `task_binding_write_tx`）。S3 的 `BEGIN IMMEDIATE` 要改成 `follower_write_tx` | 实现 | R→2 |
| `task_queue_service` | `:93` | core（`task_queue_repository`） | 实现 | R→2 |
| `spec_service` / `skill_service` / `external_skill_registry` | `:94–96` | core；registry 用 daemon 已建的那份 | 实现 | 1 |
| `launch_history_service` | `:97` | core（`history_repo`，24 处裸连接） | 实现 | R→1/2 |
| `history_watch_manager` | `:98` | core `HistoryWatchManager::new(..)` | 实现 | 1 |
| `settings_service` | `:101` | daemon 的那份。**注意**：`Mutex<AppSettings>` 是内存缓存（`settings_service.rs:10`），见风险 K4 | 实现 | 1 |
| `plan_archive_service` | `:102` | core（`plan_repo`） | 实现 | R→1/2 |
| `runner_service` | `:104` | core（`runner_repo`，含 `conn.transaction()`，`runner_repo.rs:311`） | 实现 | R→1/2 |
| `dsh_service` | `:106` | core `DshService` | 实现 | 1 |
| `start_locks` | `:107` | 新建（只有启动类工具用） | 实现（闲置） | 1 |
| `session_state_machine` | `:109` | **每任期新建**；`/api/hook-event` 在 S8b-2 进 daemon 后由它驱动 | 实现 | 2 |
| `ui: Arc<dyn OrchestratorUi>` | `:111`；trait 在 `ports.rs:93` | 新增 `DaemonUi`，四个方法分别处理：<br>`emit_json` / `emit_json_to` → `WsEmitter::publish_orchestrator_event`（`ws_emitter.rs:393`），桌面只转发 `FORWARDED_EVENTS` 白名单（`ui_provider_link.rs:45`）；<br>`pending_queries` → 一张永远空的表；<br>`ccchan_say` → 有 primary 时 fire-and-forget 发一个 `uiCall{tool:"ccchan_say"}`，没有时 `Err(DESKTOP_NOT_RUNNING)`；<br>`announce_launch` → S9 的 outbox。<br>**新增 trait 方法** `answers_queries() -> bool`（默认 `true`，`DaemonUi` 为 `false`）：为 `false` 时 `query_frontend` 立即返回 `FrontendQueryError::Emit`，不再按 `OnEmitError::KeepWaiting` 白等到超时（`query_frontend`，`ports.rs:166–210`） | 事件：实现；查询：不可用（立即降级）；ccchan：转发 | 0/1 |
| `notifier: Arc<dyn OrchestratorNotifier>` | `:113`；trait 在 `ports.rs:267` | 新增 `DaemonNotifier`：`trigger` 返回 `Err(NOT_YET_IN_DAEMON_HOST)`；`turn_end` / `waiting_input` / `error` / `session_exited` / `slow_tool` 只记 debug 日志。实时投递和 Q5 的内存环都是 S9 的「notifier 转发」（【待拍板】U5） | 不可用（S9） | 1 |
| `late_services.workflow` | `ports.rs:453` | core `WorkflowService`（follower `workflow_repo`）。S8b 只读（`get_workflow_status`），不 `set_waker`、不起驱动器 | 实现（只读） | R→1 |
| `late_services.bot_names` / `.acp_chat` | `ports.rs:455` / `:457`；trait 在 `host_ports.rs:18` / `:24` | `Late::new(\|\| None)`；派发归属里的 Bot 名、对话标题缺省。只有派发路径用到，派发是 (c2) | 不可用（缺省值） | 1 |
| `late_services.transfer` / `.device_tokens` | `ports.rs:458–459` | core `TransferService`、`DeviceTokenService`，`send_to_phone` 要用。daemon 构造不出来时用 `None`，工具回原有的「服务未就绪」文本 | 实现 | 2 |
| `late_services.github_cli` | `ports.rs:460` | core `GithubCliService::new(..)` | 实现 | 1 |
| `late_services.cursor_bridge_hub`，以及 `AppState.cursor_bridge_hub`（`:137`） | `ports.rs:461` | core `CursorBridgeHub::new(app_paths)`；`cursor_bridge` 工具是 (c2) | 实现（闲置） | 1 |
| `late_services.notify_popup`（`TurnClock`） | `ports.rs:463`；trait 在 `host_ports.rs:29` | `None`：桌面弹窗的轮次时钟由桌面的 hook 镜像驱动（§8.4.4 D2） | 不可用（桌面镜像代做） | 2 |
| `late_services.heavy_command_recorder` | `ports.rs:465`；trait 在 `host_ports.rs:36` | `None`；`handle_hook_event` 已经按 `if let Some` 跳过（`OS/transport/rest_hooks.rs:257`）。桌面镜像代做 | 不可用（桌面镜像代做） | 2 |
| `late_services.session_index` | `ports.rs:466` | `None`：会话索引只由桌面写（桌面镜像代做），避免两个写者 | 不可用（桌面代做） | 2 |
| `late_services.mcp_hub` | `ports.rs:467` | core `McpHubService`，供 `/mcp-hub` 挂载用 | 实现 | 2 |
| `late_services.workbench` | `ports.rs:469` | core `WorkbenchService`（`workbench_repo` 含 `.transaction()`，`:207`） | 实现 | R→1/2 |
| `late_services.orchestration_lease` | `ports.rs:471` | 本任期的 `LeaseRepository`（`HostDb::lease_repository`，`db.rs:49`） | 实现 | 1 |
| `host: HostExtensions` | `:117`；`host_ports.rs:46` | 空表。`DesktopLateServices`（`ports.rs:503–506`：bots / bot_mesh / heavy_job_gate）不放进去。用它的 Bot / Mesh 工具在 daemon 上走 `DesktopToolHost` 转发，永远不会在 daemon 里执行 | 不可用（工具转发） | 0 |
| `browser_control` | `:119`；trait 在 `ui/browser_control.rs:16` | `UnavailableBrowserControl`：每个方法返回 `AppError` `DESKTOP_NOT_RUNNING`。浏览器工具都是 (b)，在 daemon 上不会调到它，这个实现只是兜底 | 不可用 | 0 |
| `app_paths` | `:120` | daemon 的 `AppPaths` | 实现 | 1 |
| `tasks` | `:121` | 每任期新建、为空；只有 launch 往里写（S9）。`get_task_status` 的 `taskId` 路径回原有的未找到文本 | 实现（空） | 1 |
| `last_request_times` | `:123` | 新建 | 实现 | 1 |
| `pending_queries` | `:125` | 新建（永远空） | 实现（闲置） | 1 |
| `pending_worker_reports` … `directive_delivery_locks` | `:128–135` | 每任期新建；补投扫描和 listener 在 S8b-2 起 | 实现 | 2 |
| `pipe_event_service` | `:136` | `PipeEventService::new(ControlEventEmitter)`（`cc-panes-daemon/src/control_notifier.rs:49`）；`ORCHESTRATION_PIPE_EVENT` 在白名单里 | 实现 | 1 |
| `ai_panels` | `:139` | 新建、为空。AI 面板工具是 (b)，注册表归桌面（§4.3） | 闲置 | 1 |
| `ai_panel_repo` | `:141` | core，只读（`list_ai_panel_history`） | 实现 | R→1 |
| `mcp_tool_call_stats_repo` | `:143` | core，follower 写；写失败只记日志（`handler.rs:20–24`） | 实现 | R→1 |
| **新** `surface_policy: Arc<dyn HostSurfacePolicy>` | S8b-0 | 按工具名或 REST 路径返回 `Local` / `Unavailable{code, lifted_by}`。桌面实现 `AllLocal`；daemon 实现 `DaemonSurfacePolicy`，表见 §8.4.2 | — | 0 |
| **新** `admission: Arc<dyn Admission>` | S8b-0 | `enter(kind) -> Option<Guard>`。桌面实现恒放行；daemon 实现包住 `InflightGate::enter`（`gate.rs:64`） | — | 0 |
| **新** `desktop_tools: Arc<dyn DesktopToolHost>` | S8b-0 | 方法 `call(&self, state: &AppState, call: DesktopToolCall{tool, surface, args: Value, caller_launch_id}) -> BoxFuture<String>`。<br>桌面实现 `LocalDesktopTools`：今天这 36 个工具的函数体原样搬进来，按名字 `match`。<br>daemon 实现 `ForwardingDesktopTools`：`OrchestratorControl::providers().call(UiCallRequest{..})`（`cc-panes-daemon/src/ui_provider.rs:163`、`:430`），`Ok(text)` 原样返回，`Err(e)` 返回 `e.tool_error_text(tool)`，并标 `isError` | 转发 | 0/3 |

`DesktopToolHost` 用 `&AppState` 作参数，而不是让实现自己持有 `AppState`：`AppState` 里本来就挂着这个端口，自己持有会形成 `Arc` 环。桌面转发执行时传的是「UI 提供者 `AppState`」（§8.4.4 D1）。

#### 8.4.2 工具面：逐工具行为

**`call_tool` 的顺序**（今天的拦截点在 `OS/mcp/handler.rs:10–28`，S6c 之后在 crate 里）：
1. 调用计数。不变，fire-and-forget。
2. `surface_policy.tool(name)`：返回 `Unavailable` 就直接回 `isError`，正文见下面的格式。不进门，也不进路由。
3. `admission.enter(kind)`：`kind` 是 `Write` 或 `Exempt`，下面的表里标出哪些工具豁免。闸门关着时回 `isError` `{"code":"ORCHESTRATOR_HANDOVER","retryable":true,"tool":…}`，与 S8a 占位监听的 503 同码（`listener.rs:108–117`）。
4. `tool_router.call(..)`。属于 D 集合的工具，函数体只做一件事：`self.state.desktop_tools.call(&self.state, DesktopToolCall{..})`，其中 `caller_launch_id` 取自 `caller_launch_id_from_extensions`（`OS.rs:353`）。

为什么在 `call_tool` 里进门，而不是在 HTTP middleware 里：streamable-http 的 POST 先返回一个 SSE 响应体，工具结果之后才从这个流里出来。middleware 的 guard 在 handler 返回时就已经释放，排空等于没等。REST handler 都是同步出响应的，所以 REST 照样在 middleware 里进门（见下）。

**错误正文（逐字约定）**
- (c2) 以及 S8b-1 期间尚未开放的工具：`isError: true`，正文
  `{"code":"NOT_YET_IN_DAEMON_HOST","retryable":false,"tool":"<name>","liftedBy":"S9","message":"the daemon is the orchestration host but this tool has not moved into it yet (route B); switch orchestrator.host to desktop to use it"}`。
  - `liftedBy` 取 `S8b-2` / `S9` / `S11`，由策略表给出。
  - 码与 `listener::NOT_YET_IN_DAEMON_HOST`（`listener.rs:28`）相同。常量搬进 crate，两边共用。
- (b) / (c1) 在没有桌面、桌面未就绪、桌面忙、超时、断线时：S7 的 `UiError::tool_error_text(tool)`（`cc-panes-api/src/control/messages.rs:273`），即 `{"code","retryable","mayHaveExecuted","tool","message"}`。
  - 没有桌面时 `code = DESKTOP_NOT_RUNNING`、`retryable = true`、`mayHaveExecuted = false`。
  - 桌面在线但没声明 `ui_call_handshake_v1` 时，welcome 被拒（`accepted = false`，§8.2「S8 前置修复」），对调用方同样是 `DESKTOP_NOT_RUNNING`。
- REST 的 (c2)：`503`，body 为 `{"code":"NOT_YET_IN_DAEMON_HOST","retryable":false,"path":…,"message":…}`，与 `listener.rs:119–128` 相同。闸门关着时是 `503` `ORCHESTRATOR_HANDOVER`。

**(a) daemon 执行：86 个**

只读的 43 个，S8b-1 开放：

| 组 | 工具 | 说明 |
|---|---|---|
| 会话读 | `get_session_output`、`get_session_status`、`wait_for_session`、`list_sessions` | 后三个的状态来自 hook 状态机。S8b-2 之前 hook 还没进 daemon，状态只靠 PTY 推断。`wait_for_session` 是长轮询，**豁免进门**，否则排空会被它拖满 60 s。`list_sessions` 的标签补全靠 `answers_queries = false` 立即降级为不带 tabId（`tab_messaging.rs:30`、`:188–192` 原本等 2 s） |
| 绑定 / plan 读 | `find_task_binding_by_session`、`get_task_dispatch`、`query_task_bindings`、`get_plan_collaboration`、`list_recent_plans`、`search_plans` | follower 读 |
| memory / todo / skill 读 | `memory_search`、`memory_get`、`memory_stats`、`query_todos`、`list_skills`、`list_external_skills` | |
| 工作空间 / 启动档 / MCP 配置读 | `list_projects`、`list_workspaces`、`get_workspace`、`scan_directory`、`list_launch_profiles`、`list_cli_launcher_overrides`、`list_mcp_servers`、`get_mcp_server`、`get_shared_mcp_config` | 文件类服务的缓存问题见风险 K4 |
| runner 读 | `list_runner_profiles`、`list_workspace_port_reservations`、`list_active_runners`、`list_port_conflicts` | |
| 历史 | `list_launch_history`、`list_resume_sessions`、`list_claude_sessions`、`list_ai_panel_history` | |
| 工作台读 | `workbench_list_tasks`、`workbench_get_task` | `get_task` 的 `sessions[].pane` 立即降级为空（契约允许，§2.2） |
| 状态 | `get_task_status`、`get_workflow_status` | `taskId` 路径读的是本任期的 `tasks` 表，S9 之前恒为空，回原有的未找到文本；`bindingId` 路径正常 |
| SSH / GitHub 读 | `check_ssh_machine`、`list_ssh_machines`、`gh_pr_status`、`gh_ci_failed_logs`、`gh_issue_list`、`gh_issue_view` | |

有写入或副作用的 43 个，S8b-2 开放；S8b-1 期间由策略表返回 `NOT_YET_IN_DAEMON_HOST`，`liftedBy: "S8b-2"`：

| 组 | 工具 | 说明 |
|---|---|---|
| 会话 I/O | `write_to_session`、`submit_to_session`、`kill_session` | |
| 绑定 / plan 写 | `create_task_binding`、`update_task_binding`、`delete_task_binding`、`register_plan_leader`、`register_plan_worker`、`register_plan_child`、`reconcile_plan_collaboration`、`set_plan_archived` | `reconcile` 的 panes 补全立即降级 |
| 协作 | `report_to_leader`、`ask_leader`、`answer_worker_permission`、`send_to_worker` | 队列和 held 表在本任期 `AppState` 里；补投 listener 装在本任期的状态机上（§8.4.3） |
| **跨面板（由 (b) 改为 (a)）** | `message_tab` | 如果转发给桌面，排队的 directive 会落进桌面「UI 提供者 `AppState`」的队列。可那里没有状态机 listener，没人补投。所以改成在 daemon 执行：标签解析走「前端不应答 → 后端会话档案」的既有回退（`tab_messaging.rs:409–411`），排队与补投都在宿主。代价是拿不到前端的实时标签布局（【待拍板】U4） |
| memory / todo 写 | `memory_add`、`memory_update`、`memory_delete`、`create_todo`、`update_todo` | |
| 工作空间 / 启动档 / MCP 配置写 | `create_workspace`、`add_project_to_workspace`、`set_workspace_archived`、`set_workspace_project_archived`、`update_workspace_path`、`create_runtime_config`、`delete_launch_profile`、`bind_workspace_launch_profile`、`set_cli_launcher_override`、`clear_cli_launcher_override`、`upsert_mcp_server`、`remove_mcp_server`、`import_shared_mcp_from_claude` | 写文件。桌面缓存的问题见 K4 |
| runner 写 | `upsert_runner_profile`、`delete_runner_profile`、`plan_runner_launch`、`kill_runner_pid`、`stop_runner` | `plan_runner_launch` 会不会写端口预留没有核实，保守归入写 |
| 工作台 / GitHub / 手机 | `workbench_create_task`、`gh_pr_create`、`gh_ci_rerun`、`send_to_phone` | `workbench_create_task` 的限流表在进程内，每任期新建。`send_to_phone` 需要 `transfer` / `device_tokens` |

**(b) 经握手转发桌面 UI：24 个**（S8b-3）

| 组 | 工具 | 转发期限 `deadline`（= 现有超时 + 2 s，按 S7 的定义） |
|---|---|---|
| 内置浏览器 | `open_browser_tab`、`browser_navigate`、`browser_evaluate`、`browser_screenshot`、`browser_click`、`browser_list_tabs`、`browser_snapshot`、`browser_click_element`、`browser_fill`、`browser_press_key`、`browser_scroll`、`browser_close` | 14 s：CDP 10 s（`browser_service.rs:32`）+ 前端宽限 1.5 s（`ui/browser_tools.rs:16`），再加 2 s 后取整 |
| 编辑器 / 布局 | `open_folder`、`open_file`、`close_file`、`list_open_files`、`list_panes` | 7 s：`FRONTEND_QUERY_TIMEOUT` / `PANES_QUERY_TIMEOUT` 都是 5 s（`ui/files_panes.rs:6`、`tab_messaging.rs:28`） |
| AI 面板 | `open_ai_panel`、`update_ai_panel`、`close_ai_panel`、`claim_ai_panel`、`get_ai_panel_events` | 4 s：投递超时 1.5 s（`ui/ai_panel.rs:509`）。有等待参数的工具取「参数上限 + 2 s」 |
| 原生窗口 / 确认框 | `ccchan_say`、`gh_pr_merge` | `ccchan_say` 5 s；`gh_pr_merge` 185 s：确认框 180 s（`github_tools.rs:11`）+ gh 执行余量。原则上应该是 182 s，但合并本身也要时间，实施时按实测再定 |

**(c) 21 个**

(c1) 只有桌面有实现，转发桌面，**桌面不在时返回 `DESKTOP_NOT_RUNNING`**（S8b-3）。12 个：

| 卡点（§2） | 工具 | 期限 | 说明 |
|---|---|---|---|
| C2 通知 | `trigger_notification` | 10 s | `NotificationService` 在 src-tauri |
| C3 Bot / Mesh | `list_contacts`、`message_contact`、`create_bot`、`update_bot`、`get_bot` | 10 s；`message_contact` 为 `clamp(wait,1,1800)` + 10 s（`mesh_tools.rs:11`、`:115`） | 原定 S14 移植；转发不改语义，桌面那边的写入只涉及 Bot 配置，不碰编排表（【待拍板】U2） |
| C4 共享 MCP 进程 | `get_shared_mcp_status`、`upsert_shared_mcp_server`、`remove_shared_mcp_server`、`start_shared_mcp_server`、`stop_shared_mcp_server`、`restart_shared_mcp_server` | 60 s | Q10 已拍板 |

(c2) 启动类，**不管桌面在不在都返回 `NOT_YET_IN_DAEMON_HOST`**，`liftedBy: "S9"`。9 个：`dispatch_task`、`retry_task`、`launch_task`、`open_terminal_tab`、`start_runner`、`create_worktree`、`cursor_bridge`、`create_workflow`、`approve_stage`。
- 理由：启动要 daemon 的 `LaunchEnvironment`（S9）。转给桌面执行也不行：桌面会写 `task_bindings`、进程内的 `tasks` 表和 announce，违反 §5.5 的写者独占。
- workflow 的两个工具本身只写库，但 S8b 不起驱动器（§8.4.3），写进去的工作流不会推进，所以一并归入 (c2)。

**转发的统一规则**（适用于 (b) 和 (c1)，D = 这 36 个）
- `DESKTOP_OWNED_TOOLS`（crate 常量）就是 D。守卫测试检查：D ⊆ golden；D 与 `LocalDesktopTools` 的 `match` 分支逐一相等；每个 D 工具在 `FORWARD_DEADLINES` 里都有期限。
- 桌面执行转发来的调用时，再做两项检查：
  - `tool` ∈ D，否则回 `uiResult{error: UI_TOOL_FAILED "NOT_FORWARDABLE"}`，防止桌面在 daemon 当宿主时执行会写编排表的工具；
  - `tool` 在 `uiCall.surface` 这个面上（core 面只认 `CORE_MCP_TOOLS`），防止越权扩面。
- D 的函数体（今天的代码）不碰 `task_binding_service` 的写方法，也不碰 `WorkflowService`。用 `guard_scan` 扫 `LocalDesktopTools` 所在文件来钉住这一点。`ui/ai_panel.rs:418` 的 `find_by_session_id` 是读，允许。
- 长时间的转发调用（`message_contact` 最长 30 分钟）会一直占着 primary 的在途名额（`MAX_IN_FLIGHT_PER_PROVIDER = 32`，`ui_provider.rs:43`）。这些调用**豁免进门**：它们不写本进程的编排表，排空不必等它们。
- 只读的 (b) 调用同样豁免。有副作用的 (b) / (c1) 也豁免：它们在桌面执行，daemon 交接不影响结果的归属；daemon 侧 future 被丢时，drop guard 照 S7 发 `uiCancel{clientCancelled}`。

**REST 22 条与挂载点 8 个**（REST 的进门与策略都放在一个 middleware 里，叠在 `mcp_auth_middleware` 之后）

| 路由 | 类 | 片 | 说明 |
|---|---|---|---|
| `GET /api/health` | a | 1 | 不鉴权、不进门 |
| `GET /api/projects`、`GET /api/task-status/{id}`、`GET /api/sessions`、`GET /api/session-status/{id}`、`GET /api/plan/recent`、`POST /api/plan/search`、`POST /api/memory/recall` | a | 1 | 只读；`task-status` 在 S9 之前恒为未找到 |
| `POST /api/write-to-session`、`/submit-to-session`、`/kill-session` | a | 2 | |
| `POST /api/terminal/session-started`、`/session-identity-cleared` | a | 2 | `history-updated` 走 `orchestratorEvent`（在白名单里） |
| `POST /api/task-queue/permission-request` | a | 2 | |
| `POST /api/task-queue/permission-request/wait` | a | 2 | 长轮询，**豁免进门** |
| `POST /api/plan/tag`、`POST /api/plan/archive` | a | 2 | `plan-recorded` 走 `orchestratorEvent` |
| **`POST /api/hook-event`** | **a**（§2 原为 c） | 2 | 驱动本任期状态机，见 §8.4.3。`heavy_command_recorder` / `session_index` 在 daemon 侧为 `None`，桌面镜像代做（§8.4.4 D2）。通知 listener 走 `DaemonNotifier`，S9 之前不投递（【待拍板】U1、U5） |
| `POST /api/ccchan/say` | b | 3 | 经 `DaemonUi::ccchan_say` |
| `POST /api/launch-task`、`POST /api/retry-dispatched-task` | c2 | — | S9 解除 |
| `POST /api/notifications/trigger` | c2 | — | S9 解除（notifier 转发） |
| 挂载 `/mcp`、`/mcp-full` | a | 1 | 工具按上面的表 |
| 挂载 `/mcp-hub` | a | 2 | `McpHubService` + daemon 的 `SharedMcpService`，运行中的 URL 来自桌面推送 |
| 挂载 `/api/heavy-jobs` | a（透传） | 1 | `heavy_job_gate_or_passthrough(None)`：daemon 上不限流，与桌面没有 gate 时的替身语义相同（§4.6）。S11 改为反代桌面 |
| 挂载 `/acp`、`/mesh`、`/automations`、`/provider-export` | c2 | — | 每个挂载一个只回 `503 NOT_YET_IN_DAEMON_HOST`（`liftedBy: "S11"`）的小 router。`build_router` 照旧 nest 这 5 个前缀，`EXPECTED_NESTED_PREFIXES` 不变 |

**计数**

| | (a) | (b) | (c1) | (c2) | 合计 |
|---|---|---|---|---|---|
| MCP 工具 | 86（读 43 + 写 43） | 24 | 12 | 9 | 131 |
| REST 路由 | 18 | 1 | 0 | 3 | 22 |
| 挂载点 | 4 | 0 | 0 | 4 | 8 |

与 §2.5 对账：
- MCP：(a) 85 + `message_tab` = 86；(b) 25 − `message_tab` = 24；(c) 21 = C1 9 + C2 1 + C3 5 + C4 6，按 S8b 的处理拆成 c1 12 + c2 9。
- REST：(a) 17 + `hook-event` = 18；(c) 4 − 1 = 3。
- 挂载：`/api/heavy-jobs` 由 c 改为 a（透传）。

**golden 怎么保证两个宿主一致**
1. **同源。** S6c 之后 `McpToolHandler::router_for_surface` 在 crate 里。S8b-0 之后它不再接受宿主注入的路由：D 的声明也在 crate 里，两个宿主只是给 `desktop_tools` 端口不同的实现。`tools/list` 来自 `ToolRouter::list_all()`（`handler.rs:30–40`），所以按构造两边相同。
2. **crate 里的 golden 测试**：`mcp_tool_catalog_matches_golden`（今天在 `refactor_guard_tests.rs:418`，S6c 把它和 golden 文件一起 `git mv` 进 crate）。它是唯一的目录断言，桌面和 daemon 共用。
3. **daemon 端到端补一条**：`daemon_host_serves_the_golden_catalog`。真实的 daemon 宿主（supervisor 起任期）上，对 `/mcp` 和 `/mcp-full` 各走一遍 `initialize` → `tools/list`，结果与 golden 的 `core` / `full` 两段逐字节比对。这一条防的是挂载错误：挂错工具面、挂错 handler、漏挂。
4. **策略不改目录**：`surface_policy` 只作用于 `call_tool`。测试 `policy_never_changes_the_listing`：对每一种策略（`AllLocal`、`DaemonSurfacePolicy` 在 S8b-1 时的样子、最终的样子）构造 handler，`list_all()` 都等于 golden。
5. **策略表的覆盖面**：`daemon_policy_covers_every_tool_and_route`。
   - 对 golden 里 131 个名字逐个断言 policy 结果与本节的表一致：表作为测试数据，(c2) 的名字必须恰好是那 9 个。
   - 对 `EXPECTED_REST_ROUTES` / `EXPECTED_NESTED_PREFIXES`（`refactor_guard_tests.rs:597`、`:625`）逐条做同样的断言。
   - 新增工具时测试失败，逼新工具的作者明确给出它在 daemon 上的类。

#### 8.4.3 启动接线（daemon 任期内）

在 `Supervisor::term`（`supervisor.rs:345`）现有顺序上插入下面这些步骤，S8a 的步骤保持不变：

1. 申请租约，起 `TermHeartbeat`，记下 `inherited_clean = grant.allows_exclusive_startup()`（`supervisor.rs:388–400`）。（S8a）
2. 解析绑定地址，带重试绑定（`:411–452`）。（S8a）
3. 读会话 token，**先生成桥 token**，再写 manifest：recheck → publish → recheck（`:455–495`）。（S8a；桥 token 的生成时机改了）
4. **新：构造任期工具面 `TermSurface::build(&host_services, TermIdentity{token, bridge_token, started_at, epoch, fence, inherited_clean})`。**
   - 起一个**本任期专用**的 tokio runtime：2 worker，`thread_name = cc-panes-orchestrator-term`。
   - 在这个 runtime 上组装 `AppState`（§8.4.1）、`DaemonSurfacePolicy`，以及 `build_router(state, daemon_bridge_subrouters)`。
   - 失败时（例如 follower 服务构造失败）走 `end_unserved`，新增 `TermEnding::SurfaceFailed`：退役 manifest、按拿到时的状态释放，不 serve。
5. **新（S8b-2）：在本任期的状态机上装 listener，起后台任务。**
   - `install_transition_listeners`（`OS/hooks/transition_listeners.rs:8`），`spawn` 投到本任期 runtime；
   - `worker_supervision::install`；
   - `run_pending_report_level_scan`、`run_pending_directive_level_scan`、`run_pending_directive_transition_consumer`（桌面在 `lifecycle.rs:731–737` 起的那几个）。
   - 全部挂在 `TermSurface.tasks: JoinSet` 和任期取消信号上。
   - **状态机每任期新建**：listener 注册之后没有注销接口。如果状态机按进程只建一份，每个任期都会再装一遍，补投就会重复。
6. **（S9，S8b 只留接缝）起驱动器。** 顺序同桌面：先起驱动器，再开门（`lifecycle.rs:689` 早于 `:729` / `:779`）。
   - `WorkflowLease{service: 本任期租约服务, enforce: settings.orchestrator.lease_enforce, exclusive_startup: inherited_clean}`；
   - `RecoveryMode = if inherited_clean { ExclusiveStartup } else { Shared }`，**不看 enforce**。daemon 和桌面会交替当宿主，「单实例即独占」的假设在 daemon 上从来不成立；
   - S8b 里这一步是 `TermSurface.driver = None`。
7. `gate.open()`，在本任期 runtime 上 serve（取代 `listener::router` 占位，`supervisor.rs:496–500`），状态置 `Hosting`。（S8a 改接线）

**S4 留下的两条**（§8.2 S4 记录「留给 S8 / S9」）。这两条在 S8b-4 落地，作用于 core 和桌面 auto 任期。daemon 在 S9 起驱动器时直接复用。
- **按 grant 选恢复模式。**
  - `WorkflowLease` 增加 `exclusive_startup: bool`（`workflow_service.rs:64`）。
  - `startup_recovery_mode`（`:549`）改为：enforce 且 `exclusive_startup` 时返回 `requested`，enforce 且非 clean 时返回 `Shared`；不 enforce 时维持原样。
  - 桌面 auto 任期：`DesktopHostTerm`（`host_coordinator.rs:124`）补上 `exclusive_startup`（取自协调器申请时的 grant）；`term_workflow_lease`（`:345`）把它传进去；`spawn_workflow_driver`（`workflow_tools.rs:431`）不再写死 `ExclusiveStartup`（`:460`），改由调用方传入。auto 任期按第 6 步的规则传，**不看 enforce**；默认 `desktop` 路径照旧传 `ExclusiveStartup`，行为不变。
  - S1 默认路径不 clean 释放，所以 `LeaseService` 只需要给 S1 心跳路径缓存「首次 grant 是否允许独占」，它恒为 `false`，行为不变。
- **首次取得租约即唤醒驱动器。**
  - `WorkflowService` 增加 `kick()`（一个 `Notify`）；`run_driver` 的 `select!`（`workflow_driver.rs:114`）多一个分支，收到 kick 就立刻跑一次 `on_tick`。
  - S1 的 `LeaseHeartbeat` 在「之前没持有 → 本次 `Acquired`」时调 `kick()`。只在 `leaseEnforce` 开时有意义：首次申请没赶上 `FIRST_ATTEMPT_WAIT`（`lease.rs:30`）时，不必再等 `SAFETY_TICK` 的 60 s（`workflow_driver.rs:22`）。
  - daemon 任期和桌面 auto 任期都是先拿到租约再起驱动器，`start_when_allowed` 第一次就能通过，这一条对它们自然成立，只需用测试钉住。

**任期结束：拆除**（复用 S8a 的两条路径，`supervisor.rs:526–551`）

- **让出 / 关停**，即 `ending != LeaseLost`：
  1. 状态置 `draining`，`gate.close()`。之后新的工具调用和 REST 请求都拿到 `ORCHESTRATOR_HANDOVER`。
  2. 取消驱动器（S9）和第 5 步的后台任务，在 5 s 上限内等 `JoinSet` 收齐。它们有自己的 DB 写入，不经闸门，所以必须先停。
  3. `gate.drain(60 s)`（`gate.rs:77`）。
  4. `serving.stop(listener_stop)`。
  5. `TermSurface::shutdown`：在 `spawn_blocking` 里 `runtime.shutdown_timeout(LOST_TERM_DRAIN = 2 s)`（同桌面，`host_coordinator.rs:393`）。axum 的连接任务是 `tokio::spawn` 出来的，只有关掉整个 runtime 才能把它们一起收掉。daemon 的宿主 runtime 跨任期常驻，**所以工具面不能直接跑在宿主 runtime 上**。
  6. 退役 manifest，然后释放。clean 的条件改成三者同时成立：`drained`、第 2 步按时收齐、`inherited_clean`。
- **失去租约**，即 `LeaseLost`：
  1. `gate.close()`；
  2. 取消后台任务，不等；
  3. `serving.stop`；
  4. `TermSurface::shutdown`（2 s）；
  5. 退役 manifest；
  6. 释放（`NotOwned`）。
  - 不排空。
  - 已经进门、正在执行的写入在这 2 s 里仍可能与新宿主交错。这与 S8a 桌面 auto 任期的已知残留相同（§8.3「拿不准的」最后一条），编排表靠 S4 fence 和 S3 事务兜底。
- 在途的转发调用（`uiCall`）挂在进程级的 `UiProviderRegistry` 上，不属于某个任期。它们的 MCP future 会随任期 runtime 一起被丢掉，drop guard 照 S7 发 `uiCancel{clientCancelled}`。不需要新增 `hostChanged` 的发送路径。

#### 8.4.4 daemon 当宿主时的桌面

| # | 桌面路径 | S8b 怎么做 | 归属 |
|---|---|---|---|
| D1 | `UiToolDispatcher` 仍是 `UnwiredUiToolDispatcher`（`ui_provider_link.rs:131`），对每个调用都回 `uiBusy` | **S8b-3**：协调器判定 daemon 当宿主（S8a 的「租约在别人手里且活着 → 不起监听」）时：<br>① 由 `OrchestratorService::ui_provider_state(..)` 构造一份「UI 提供者 `AppState`」。服务与 `start()` 相同；`pending_queries` / `ai_panels` 共用 `OrchestratorService` 上的同一个 `Arc`，所以 `respond_orchestrator_query` / `record_ai_panel_event` 照常落到它身上。**但不绑端口、不发 manifest，也不装 listener、驱动器、监督和扫描**。<br>② `set_ui_tool_dispatcher(LocalDesktopTools 适配器)`（`:151`）。<br>守卫测试：构造这份 `AppState` 后，状态机的订阅数为 0，也没有 spawn 任何任务 | S8b |
| D2 | 桌面进程里的 `SessionStateMachine` 由 hook 驱动（`lib.rs:3240` 注入 `TerminalService`；`TaskQueueWorker`（`src-tauri/src/services/task_queue_worker.rs`）和 IM 桥（`lib.rs:3253–3266`）都订阅它）。hook 改打 daemon 之后，桌面的这份状态机就不再更新：排队的 prompt 不出队，IM 推送也停了 | **S8b-2：hook 镜像。**<br>daemon 的 `/api/hook-event` 处理完后，发一条 `orchestratorEvent{event:"session-hook-observed", payload:{sessionId, event, payload}}`。<br>桌面 control link 对这个名字**单独处理**：不进 `FORWARDED_EVENTS`，不转发给前端。处理内容是：桌面本地 `session_state_machine.on_event(..)`、`HeavyCommandRecorder::record_hook_event`、会话索引的更新。<br>这些都是桌面今天本来就在做的事，单写者不变。镜像只对**桌面自己的**状态机生效，桌面在这种模式下没有装编排 listener（见 D1），所以不会重复补投。<br>通道可丢：广播通道本来就可丢；状态机有 PTY 推断兜底 | S8b |
| D3 | 桌面编排监听 | S8a 已做：daemon 当宿主时桌面不起监听 | S8a |
| D4 | `task_binding_commands.rs:9–90`（UI 对 `task_bindings` 的增删改）、`workflow_commands.rs:17`（批准阶段） | **不动。** S8b 期间桌面与 daemon 同时写 `task_bindings`，S3 的事务化读改写兜底，不会丢更新、不会重复通知。只在 auto 下出现 | S10 |
| D5 | PTY 退出回写：`lib.rs:2980–3012` 监听 `TERMINAL_EXIT` / `SESSION_KILLED`，调 `record_task_binding_terminal_exit`（`:881`） | **不动，桌面仍是唯一写者。** daemon 在 S8b 不做退出回写。S9 在 daemon 加 tee 时，**必须与 S10 关闭桌面这一路同一个 PR 合入**，否则会在中间某个版本出现两个写者，或者谁都不写 | S9 + S10 |
| D6 | cc-panes-web `/api/task-bindings*` | 不动（S2b 已加写入门控） | S10 |
| D7 | 「重试」按钮经 HTTP 打宿主（`OS/dispatch_retry.rs:45–70`） | 自动跟到 daemon，S8b 期间得到 (c2) 的 503，UI 照常显示失败 | S9 |
| D8 | `rotate_token`、编排状态页、ctl 文案 | 不动 | S12 |
| D9 | `TerminalService::set_orchestrator_info(port, token)`（`lib.rs:3236`） | 不用改。建会话前的 `healthy_orchestrator_info` 读 manifest，新会话自动拿到 daemon 的端口和 token（§3.4） | — |

#### 8.4.5 开关

- **daemon 侧**：S8b 的全部代码只在 `Supervisor::term` 里运行。任期只在下面这些条件同时成立时才会出现：
  - daemon 以 `--orchestrator-host` 启动。只有设置是 `auto` 时，`snapshot_orchestrator_host_args` 才会加上这个参数；
  - 不是硬关：`CC_PANES_DAEMON_ORCHESTRATOR=0`；
  - 设置仍是 `auto`：每 2 s 重读一次，配置坏了按 `desktop` 处理；
  - 有资格，且拿到了租约。
  默认 `desktop` 下：daemon 命令行逐字节不变；不打开 follower；不构造 `HostServices`。§8.3「开关与默认行为」全部照旧。
- **桌面 / crate 侧（S8b-0 的接缝）**：默认实现全部行为中性。`AllLocal` 策略、恒放行的 `Admission`、`LocalDesktopTools` 直接执行，`TauriUi::answers_queries() = true`。用 golden 字节相同、docs/121 §4.1i 的 launch 特征测试、REST 清单护栏、`app_state_holds_no_desktop_types` 这几项证明行为不变。
- **桌面的 UI 提供者 `AppState` 与 hook 镜像消费者**：只在 `ui_provider_enabled`（`orchestrator.host != desktop`）且 welcome 被接受时才构造或生效。沿用 S7 的门控。
- **回滚**：设置改回 `desktop`，或者 `CC_PANES_ORCHESTRATOR_HOST=desktop`，或者 daemon 环境变量硬关。三者都会让 daemon 在一个选举周期内让出（S8a 已测）。
- **不新增** S8b 内部的开关（例如「退回占位工具面」）。占位已经被 (c2) 策略覆盖，多一个开关就多一行兼容矩阵。

#### 8.4.6 测试计划

**用什么跑**
- daemon 端到端用 S8a 的 `orchestrator_host/supervisor_tests.rs`：
  - 真实 data.db：先由「桌面」`Database::new` 迁移，再开 follower；
  - 宿主跑在真实 supervisor 上；
  - `http()` helper 在 `:263`。
- 加上 `orchestrator_host_ws_tests.rs` 的 tokio-tungstenite 假桌面：它发 hello，声明 `ui_call_handshake_v1` 和 `host_coordination_v1`，按握手回 `uiAccept` / `uiResult`。
- MCP 客户端：在 daemon 测试里写一个约 80 行的原始 JSON-RPC helper：`initialize` → 取 `Mcp-Session-Id` → `notifications/initialized` → `tools/list` / `tools/call`，解析 SSE 的 `data:` 行。这样不必给 rmcp 开 `client` feature。

**怎么避开真实端口 47821 / 47822 / 18080**
- 端口一律用 `reserve_port()`（`supervisor_tests.rs:52`）在 `127.0.0.1:0` 上占住，用之前才放开，再由绑定重试兜底（S8a 的做法）。数据目录用 tempdir，manifest、token、data.db 都在里面。测试不读 `CC_PANES_ORCHESTRATOR_PORT`。
- **新增运行期护栏**：`listener::bind` 在 `cfg(test)` 下遇到端口 ∈ {47821, 47822, 18080} 时直接 panic。
- **新增源码护栏**：`no_test_targets_a_production_port`。扫 daemon、crate、桌面编排测试源码里的这三个字面量，只允许出现在白名单文件里：`orchestrator_manifest.rs` 的常量测试，以及 mesh / web 里与绑定无关的 URL 夹具。
- 桌面侧单测不起 Tauri，不碰端口。

**测试清单**（按片）

| 片 | 测试 | 断言 |
|---|---|---|
| 0 | crate `policy_hook_short_circuits_before_admission_and_router` | `Unavailable` 的正文逐字等于 §8.4.2；不进门；路由没被调用 |
| 0 | crate `closed_admission_returns_orchestrator_handover`、`exempt_tools_do_not_enter_the_gate` | |
| 0 | crate `desktop_owned_tools_go_through_the_port_with_the_caller_launch_id` | 假 `DesktopToolHost` 记录 `tool`、`surface`、`args`，以及取自 `?launchId=` 的 caller |
| 0 | crate `policy_never_changes_the_listing`、golden（已有，搬家） | |
| 0 | src-tauri `local_desktop_tools_cover_exactly_the_desktop_owned_set`、`forward_deadlines_cover_every_desktop_owned_tool` | 名字集合逐一相等 |
| 0 | `query_frontend_fails_fast_when_the_ui_does_not_answer_queries` | `answers_queries = false` 时立即返回 `Emit`，不等到超时（虚拟时钟） |
| R | 每个改造过的仓储：同一组用例分别在主库和 follower 上各跑一遍（参数化 fixture） | follower 上不再出现 `DB_FOLLOWER_RAW_CONNECTION`；窗口外写入返回 `DB_SCHEMA_OUT_OF_WINDOW`；SQL 闸门放行仓储用到的全部语句 |
| R | 两进程写同一文件：桌面 `Database::new` + daemon follower 并发 `update_returning_previous_status` | 只通知一次（S3 的用例换成 follower） |
| 1 | daemon `daemon_host_serves_the_golden_catalog` | §8.4.2 第 3 条 |
| 1 | daemon `read_only_tools_answer_from_the_follower` | 桌面侧写入绑定 / todo / 工作空间后，daemon 的 `query_task_bindings`、`query_todos`、`list_workspaces` 能读到 |
| 1 | daemon `write_tools_are_not_yet_until_s8b_2`、`launch_family_is_not_yet_in_daemon_host`（9 个工具 + 3 条 REST + 4 个挂载） | 正文、HTTP 状态、`liftedBy` |
| 1 | daemon `health_identity_still_matches_the_manifest` | 换成真实工具面之后，`health_matches_manifest` 和 ctl `validate_identity` 仍然通过（S8a 用例重跑） |
| 1 | daemon `each_term_gets_a_fresh_state` | 交接后再取得宿主：`tasks`、pending 队列都是空的；bridge token 与 manifest 一致且换了新值 |
| 1 | daemon `term_runtime_shutdown_kills_open_streams` | 一条一直开着的 MCP SSE 流不拖住拆除；runtime 在 `LOST_TERM_DRAIN` 内结束（对应 S8a 的 `an_open_stream_does_not_hold_up_cleanup_after_the_lease_is_lost`） |
| 1 | daemon `a_tool_call_in_flight_delays_a_clean_yield`、`a_lease_lost_mid_call_does_not_drain` | 让出时排空会等进了门的调用；失去租约时不等 |
| 2 | daemon `hook_events_drive_the_term_state_machine` | `/api/hook-event` → `get_session_status` / `wait_for_session` 看到跃迁 |
| 2 | daemon `queued_report_is_flushed_once_after_idle` | 补投只发生一次；换任期之后旧 listener 不再触发 |
| 2 | daemon `background_writers_stop_before_drain_completes` | 拆除第 2 步：后台任务没收齐时，释放必须是 unclean |
| 2 | daemon `hook_mirror_is_published_without_session_id`；桌面 `hook_mirror_feeds_the_local_state_machine_only` | 桌面镜像更新状态机与记录器，不 `app.emit` |
| 3 | daemon + 假桌面 `ui_tool_round_trip_over_the_handshake` | `browser_list_tabs`：MCP 结果逐字节等于假桌面的 `uiResult.text` |
| 3 | daemon `ui_tools_without_a_desktop_are_desktop_not_running`（24 + 12 个逐个） | `mayHaveExecuted = false` |
| 3 | daemon `forward_deadline_is_per_tool` | 虚拟时钟：`message_contact` 的期限随 `wait` 变化；超时分类沿用 S7 |
| 3 | 桌面 `forwarded_call_outside_the_set_is_refused`、`forwarded_call_outside_its_surface_is_refused` | |
| 3 | 桌面 `ui_provider_state_installs_no_orchestration_side_effects` | D1 的守卫 |
| 4 | core `startup_mode_follows_the_grant`（矩阵：enforce × clean） | |
| 4 | core `first_acquire_kicks_the_driver` | 虚拟时钟：`Acquired` 之后的恢复不等 `SAFETY_TICK` |
| 4 | 桌面 `an_auto_term_starts_shared_unless_inherited_clean` | |
| 全部 | 矩阵 #3、#6 重跑（S8a 的 `supervisor_tests`），工具面换成真实的 | |

**变异检查**（每片照 S8a 的做法，一次只改一处，跑完还原）：策略恒 `Local`；`call_tool` 跳过进门；进门放在 middleware 而不是 `call_tool`；豁免表为空；状态机按进程共用；拆除不关 runtime；拆除先排空、后停后台任务；桌面执行 D 之外的工具；桌面不查 surface；`answers_queries` 被忽略；恢复模式无视 grant；kick 不唤醒。

**人工冒烟**（S13 之前，只用 dev 数据目录）：
- 独立数据目录 + `CC_PANES_ORCHESTRATOR_PORT=<空闲端口，不用 47821 / 47822 / 18080>` + 设置 `auto`；
- 用 dev 构建的 daemon；
- 在 Claude 会话里分别调用 `list_workspaces`（a）、`browser_list_tabs`（b）、`dispatch_task`（c2），再关掉桌面后调一次 (b)。
- 不替换已安装的 release。

#### 8.4.7 分片与风险

| 片 | 内容 | 依赖 | 行为变化 | 风险 |
|---|---|---|---|---|
| **S8b-0** 接缝 | crate：`HostSurfacePolicy` / `Admission` / `DesktopToolHost` 三个端口；`call_tool` 的顺序；`OrchestratorUi::answers_queries`；D 的 36 个声明和参数类型进 crate，函数体走端口；`DESKTOP_OWNED_TOOLS`、`FORWARD_DEADLINES`。桌面：`LocalDesktopTools`。`NOT_YET_IN_DAEMON_HOST` 常量进 crate | S6c | 无：默认实现中性，golden 字节相同 | 中（与 S6c 冲突，U3） |
| **S8b-R** 仓储 follower 化 | 照 `LeaseRepository` 的写法（`orchestration_lease_repo.rs:32–104`），在 core 抽一层 `DbAccess`：`read(\|h\|..)` / `write(\|h\|..)`，主库走裸连接，follower 走 `follower_read` / `follower_write_tx`。逐个改造 (a) 用到的仓储：`history_repo` 24、`todo_repo` 21、`workflow_repo` 18、`workbench_repo` 18、`task_queue_repository` 16、`runner_repo` 15、`task_binding_repo` 10 + `task_binding_write_tx` 2 + `task_binding_service` 1、`project_repo` 9、`spec_repo` 8、`session_restore_repo` 7、`plan_repo` 6、`ai_panel_repo` 6、`mcp_tool_call_stats_repo` 3、`task_completion_repo` 3，共约 165 处。`unchecked_transaction` / `transaction()`（`workflow_repo.rs:99/183/235`、`runner_repo.rs:311`、`workbench_repo.rs:207`）改成整段 `follower_write_tx`。可以拆成 R1 读、R2 写 | S2 | 无（主库路径不变） | **高**（量大；SQL 闸门可能拒掉仓储里的个别语句） |
| **S8b-1** 只读工具面 | `HostServices` / `HostSeed`；`TermSurface`（任期 runtime、`AppState`、`build_router`、拆除）；`DaemonUi` / `DaemonNotifier` / `DaemonSessionBackend` / `UnavailableBrowserControl`；策略表：读 43 个开放，其余 `NOT_YET`；REST 只读 7 条加 heavy-jobs 透传 | 0、R1 | 仅 auto | 中 |
| **S8b-2** 写入与 hook | 写 43 个和 REST 写 10 条开放；hook-event、每任期状态机与 listener、补投扫描、监督；hook 镜像（daemon 发送 + 桌面消费）；`/mcp-hub` | 1、R2 | 仅 auto | 高 |
| **S8b-3** (b) / (c1) 转发 | `ForwardingDesktopTools`；桌面 UI 提供者 `AppState` 与 `LocalDesktopTools` 分发器（替换 `UnwiredUiToolDispatcher`）；`ccchan/say` | 0、1（与 2 可以并行） | 仅 auto | 中 |
| **S8b-4** S4 留下的两条 | `exclusive_startup`、`kick()`；桌面 auto 任期按 grant 选模式 | 无（随时可做） | 仅 auto 与 `leaseEnforce` | 低 |

建议顺序：S8b-4 和 S8b-0 先做，S8b-4 可以立刻开始；然后 R1 → S8b-1；R2 → S8b-2，S8b-3 与 S8b-2 并行。S8b-3 合入之后，auto 模式下 daemon 宿主才算「工具面完整（启动类除外）」，S9 可以开始。

**风险**
- **K1 仓储量**：见 S8b-R。follower 的 SQL 闸门拒 DDL、PRAGMA、多语句和事务控制（`db_follower_handle.rs:1–15`）。任何在运行期建表、执行 `PRAGMA`、`execute_batch` 的仓储都要先改；在 R 片里逐个列出来。
- **K2 S8b 期间 `task_bindings` 有两个写者**：桌面 UI 命令和桌面 PTY 退出回写（D4、D5）。只在 auto 下出现，靠 S3 兜底。S9 / S10 的合入顺序见 D5。
- **K3 失去租约后的残留写入**：已经进门的调用在 2 s 内仍可能完成写入（§8.4.3）。与 S8a 桌面 auto 任期的残留相同，靠 S4 fence 和 S3 事务兜底。
- **K4 文件类服务的进程内缓存**：`SettingsService`（`settings_service.rs:10`，`Mutex<AppSettings>`）、`SshMachineService`（`ssh_machine_service.rs:32`）在 daemon 和桌面各有一份。
  - 读：daemon 的实例在每次 (a) 读之前都要按文件戳重读。`LaunchProfileService` 已经这样做了，照它的写法。
  - 写：daemon 写设置类文件之后，桌面的内存副本是旧的；桌面下次整体保存时可能把它覆盖回去。
  - 今天 MCP 写这些文件时也不发变更事件（§2.2 (a) 注意事项），但今天两边是同一个实例，所以不会互相覆盖。S8b-2 要给 `set_cli_launcher_override` 一类工具逐个确认写到哪个文件；会被桌面覆盖的，就发一条 `orchestratorEvent` 让桌面重读，或者暂时归入 (c2)。
- **K5 通知**：S9 之前，daemon 当宿主时状态跃迁通知（轮次结束、等输入、报错、退出）**不投递**；`trigger_notification` 工具经 (c1) 转发照常可用。auto 不是默认值，可以接受（U5）。
- **K6 hook 镜像可丢**：桌面状态机偶尔错过事件，由 PTY 推断兜底。`TaskQueueWorker` 的出队可能因此晚一些。
- **K7 长转发调用占在途名额**：见 §8.4.2 转发规则。
- **K8 每次工具调用都要一次 follower 写事务**（调用计数）：`BEGIN IMMEDIATE` 会与桌面的写入争锁（`busy_timeout` 5 s）。如果实测有影响，再把计数改成批量写入。

**【待拍板】需要用户决定的问题**（每条附推荐答案）

| # | 问题 | 推荐 | 理由 |
|---|---|---|---|
| **U1** | §8 把「hook、状态机、listener」放在 S9。S8b-2 要不要提前接 `/api/hook-event`？ | **提前**到 S8b-2 | 不接的话，`wait_for_session`、`get_session_status` 和协作补投这些 (a) 工具在 daemon 上语义是错的；桌面的状态机、`TaskQueueWorker`、IM 桥也一直是旧值（S8a 起 hook 就是 503） |
| **U2** | C3（Bot / Mesh 5 个）和 C2 的 `trigger_notification`，是在 S8b 经握手转发桌面执行，还是 S9 / S14 之前一律 `NOT_YET`？ | **转发** | 转发是现成的机制，桌面侧执行的就是今天的函数体，也不碰编排表；与 Q10 对共享 MCP 的处理一致 |
| **U3** | S6c 的 `DesktopTools`（声明留在 src-tauri，用 `ToolRoute::new_dyn` 重新包装）要不要改成「声明进 crate + `DesktopToolHost` 端口」？ | **改**，最好在 S6c 里直接这样做 | 否则 daemon 链接不到这 30 个工具的声明，`tools/list` 无法与 golden 一致；在 S8b-0 再改等于同一批工具搬两次 |
| **U4** | `message_tab` 由 (b) 改为 (a)，在 daemon 执行，标签只能按后端会话档案解析，可以吗？ | **可以** | 转发给桌面的话，排队的消息没人补投，正确性问题比标签布局更重要 |
| **U5** | S9 之前，daemon 当宿主时不投递状态跃迁通知，可以吗？还是在 S8b 就新增 `orchestratorNotify` 下行消息？ | **S9 之前不投递** | auto 不是默认值；新消息要改 S7 协议和金样，适合与 S9 的 notifier 转发、Q5 内存环一起做 |
| **U6** | S8b 不在 daemon 里跑驱动器：daemon 当宿主期间工作流不推进，`create_workflow` / `approve_stage` 返回 `NOT_YET`，可以吗？ | **可以** | 驱动器的派发依赖 daemon 的 `LaunchEnvironment`（S9）。没有派发就跑恢复，会把在途任务判失败 |
| **U7** | 仓储 follower 化原定在 S10（随 web），现在必须提前到 S8b-R，可以吗？ | **可以** | 这是 S8b 的硬前置。web 在 S10 直接复用这层抽象，工作量不会重复 |

### 8.4a S8b-R 记录（仓储 follower 化）

分支 `feat/rb-s8b-r-follower-repos`，基于 `dev/v0.13.10` @ `fc678070`（S8b 设计 #268）。本片只做 §8.4.7 的 S8b-R：让 (a) 工具面用到的 data.db 仓储在主库（桌面）和 follower（daemon）`Database` 上都能跑。R1（读）和 R2（写、事务）没有拆成两个分支：一个仓储方法整体改成一种访问方式，按读写拆开反而要改两遍；提交按「访问层 → 全部仓储 → 测试 → 修复」分开。S8b-0/1/2 没有开始。

#### 访问层（`cc-panes-core/src/repository/db_access.rs`，`db.rs` 的子模块）

照 `LeaseRepository` 的分派写法，但不再每个仓储自己写宏，统一成 `Database` 上的四个入口：

| 入口 | 主库（桌面） | follower（daemon） |
|---|---|---|
| `read(\|r: &DbRead\| ..)` | 拿连接锁后直接执行，与原来的 `connection()` 相同 | `follower_read`（读句柄、SQL 闸门） |
| `write(\|w: &DbWrite\| ..)` | 拿连接锁，**不开事务**，逐条自动提交——与原来逐条 `execute` 完全相同 | `follower_write_tx`：整段一个 `BEGIN IMMEDIATE`，事务内重查窗口 |
| `write_tx(behavior, \|w\| ..)` | `transaction_with_behavior(behavior)`，`Ok` 提交、`Err` 回滚——与原来的 `transaction()` / `unchecked_transaction()`（`Deferred`）、S3 的 `Immediate` 相同 | 同 `write` |
| `write_tx_outcome(behavior, \|w\| ..)` | 同 `write_tx`；回调返回 `TxOutcome::Rollback(v)` 时不提交（`Transaction` 的 drop 回滚）、交回 `v` | 回滚、交回 `v`（Codex 第一轮第 2 条，见下） |
| `read_snapshot(\|r\| ..)` | `Deferred` 读事务 | 新增 `Database::follower_read_snapshot`：`BEGIN DEFERRED` 读事务（读句柄结束不了它，结束时由 `ReadScope` 的 `Drop` 收尾，含 panic）；句柄另带连接世代 |

- **句柄**：`DbRead` / `DbWrite`（`DbWrite` 解引用成 `DbRead`），返回 `rusqlite::Result`，仓储里 `QueryReturnedNoRows`、`.optional()`、`e.to_string()` 的写法照旧。方法：`query_row`、`query_rows`（单次执行，写事务里可以是 `… RETURNING`）、`with_statement` / `prepare`（**只收只读语句**；`prepare` 返回 `DbStatement`，解引用成 `Statement`）、`data_version`、`total_changes`、`connection_generation`；`DbWrite` 另有 `execute`、`last_insert_rowid`、`changes`、`execute_batch`（**只在主库可用**，follower 上直接 `DB_FOLLOWER_SQL_REJECTED`，不碰连接）。
- **主库字节相同**：主库分支直接转给 `Connection` 的同名方法，同一条 SQL、同一组参数。唯一新增的检查是 `prepare` / `with_statement` 拒绝写语句（主库 `DB_ACCESS_WRITE_THROUGH_PREPARE`、follower 是只读闸门的 `DB_FOLLOWER_SQL_REJECTED`），两边都拒，免得只在 follower 上暴露；写语句一律走单次执行的 `execute` / `query_row` / `query_rows`。
- **follower 不变量**：
  - 没有裸连接：句柄只持有 `FollowerReader` / `FollowerTx` 的引用；`prepare` 交出的语句拿不到连接。
  - 句柄忙标志：`FollowerReader` / `FollowerTx` 新增 `pub(crate)` 的 `with_statement_raw` / `prepare_held`，复用同一个 `OperationGuard`；`prepare_held` 交出的语句**持有期间**忙标志一直置位，同一回调里在它释放前再跑别的语句返回 `DB_FOLLOWER_REENTRANT`。写事务里只能持有只读语句（`sqlite3_stmt_readonly`）；写语句只有「一条 SQL、执行一次」的入口，每次执行之后照旧检查 `is_autocommit()`（`with_statement_raw` 的回调只由访问层给出，仓储拿不到）。
  - 重入：回调里再调同一个库的入口照旧 `DB_FOLLOWER_REENTRANT`（主库上同样的嵌套会自锁死，所以现有仓储本来就没有）。
  - 窗口：写入只经 `follower_write_tx`，事务内重查，没有别的写路径。
- **错误**：闸门 / 重入 / 事务结束这类 follower 错误包在 `rusqlite::Error::UserFunctionError(AppError)` 里交给仓储；`AppError::from(rusqlite::Error)` 取回原 `AppError`，错误码不丢（桌面连接不会产生这种包装）。仓储自己的错误类型经 `FromDbAccess` 承载访问层错误：`AppError` 原样、`String` 等于原来的 `.map_err(|e| e.to_string())`、`anyhow::Error`。follower 写回调返回 `Err` 时，`follower_write_tx` 收到占位错误回滚，调用方拿到的是回调自己的错误。
- **回调里不做非 DB 副作用**：本片改造的回调只有 SQL 和内存里的组装；`TaskBindingService` 的通知照旧在提交之后发（outbox）。唯一例外 `SpecRepository::touch_then`（见下）。

#### 改造了哪些仓储

全部 14 个（§8.4.7 表里的清单）：`todo_repo`、`history_repo`、`workflow_repo`、`workbench_repo`、`task_queue_repository`、`runner_repo`、`task_binding_repo` + `task_binding_write_tx` + `task_binding_query_snapshot` + `task_binding_service` 的 S4 guard、`project_repo`、`spec_repo`（含 #269 的 `update_then` / `delete_with_todo`）、`session_restore_repo`、`plan_repo`、`ai_panel_repo`、`mcp_tool_call_stats_repo`、`task_completion_repo`。非测试代码里的 `connection()` 一处不剩。

- **事务**：设计里列的 5 处之外还有 `history_repo` 4 处、`task_queue_repository` 14 处、`project_repo`、`plan_repo`、`session_restore_repo`、`task_completion_repo` 2 处、`spec_repo` 1 处、S3 的 `task_binding_write_tx` 1 处，加上 #269 带来的 `spec_repo` 2 处，共 32 处，全部改成 `write_tx`（S3 的 `BindingTx` 是 `Immediate`，其余 `Deferred`，与原来相同）。逐个核对了「事务里提前 `return Ok`、原来不提交」的路径（见下「Codex 第一轮」第 2 条）：`WorkflowRepository::save_progress` 以私有错误类型 `SaveError::Conflict` 走出 `write_tx`（回滚）再转成 `Ok(false)`；其余 6 处改用 `write_tx_outcome` 的 `Rollback`，两边都照原来回滚。
- **读写归类**：读方法进 `read`，有写的进 `write`。`WorkflowRepository::claim_task_fenced` / `refresh_claim_fenced` 用 `query_row` 跑 `UPDATE … RETURNING`，第一版误归 `read`（follower 读闸门拒掉，桌面因为裸连接照常），矩阵测试抓到，改为 `write`。之后扫过所有 `read` 闭包里的 `INSERT` / `UPDATE` / `DELETE` / `REPLACE` / `RETURNING`，没有别的。
- **持有语句**：`TodoRepository::stats` 连续三次 `prepare` 用同一个变量名遮蔽，旧语句没释放，follower 上第二次 `prepare` 报 `DB_FOLLOWER_REENTRANT`；每次用完 `drop(stmt)`。
- **写语句不再 `prepare` 一次多次执行**：`session_restore_repo::save_sessions`、`prune_generation` 改成每行一次 `execute`（同一条 SQL）；`plan_repo::bump_recall` 的 `INSERT … RETURNING` 改用单次执行的 `query_rows`（第一版用的 `with_statement` 见「Codex 第一轮」第 1 条）。
- **闸门挡住的语句（K1）**，follower 上另走一条路径，主库 SQL 不变：
  - `task_bindings` 分页查询（`query_snapshot`）：原来在 `Deferred` 事务里读 `PRAGMA main.data_version`。改成 `read_snapshot` + `DbRead::data_version`（follower 上是句柄内部的固定语句，不经闸门、仍占忙标志）。
  - `SessionRestoreRepository::prune_generation`：原来建 TEMP 表暂存存活会话 id；follower 上改用 `json_each(?3)` 传 JSON 数组，删除条件相同（`prune_generation_follower`）。矩阵测试核对两条路径结果一致。
- **不允许在 follower 上做的**：`SpecRepository::touch_then`（`save_spec_content` 的「先写文件、再提交」）和合并 #269 带来的 `update_then`（`archive_spec_file` 在事务里 rename 文件）都在写事务里回调做文件操作，是 follower 写事务里的非 DB 副作用，follower 上直接返回 `DB_FOLLOWER_SIDE_EFFECT_IN_TX`、不调回调（`refuse_side_effect_on_follower`）。daemon 上的 spec 保存 / 归档要先改成「先 DB 后文件」，留给 S8b-2。
- **合并 #269**（spec 删除 / 归档顺序）：新增的 `SpecRepository::delete_with_todo`（删记录和关联 Todo）改成一个 `write_tx`；`update_on` / `TodoRepository::delete_on` 的参数由 `&Connection` 改成 `&DbWrite`；`update_then` 见上。本片没有改 service。

**没有改造的**（不在 §8.4 的 (a) 工具面，或设计已定由桌面代做）：`orchestration_lease_repo`（S1 起就是 follower 可用的，保留它自己的 `LeaseSql`）、`heavy_commands_repo`、`session_index_repo`（§8.4.1：daemon 侧为 `None`，桌面镜像代做）、`usage_stats_repo`（只由桌面后台写）、`layout_snapshot_repo`、`mesh_peer_repo`（Bot / Mesh 经 `DesktopToolHost` 转发）、`history_file_repo`（另一个库文件），以及 `services/session_relocation`（桌面的迁移功能）。web（S10）直接复用这层抽象。

#### 桌面行为的变化（都在失败路径上）

- `touch_then`、`update_then`、`delete_with_todo`、`session_restore::prune_generation`、`task_bindings` 分页快照原来给「开事务 / 提交失败」配了自己的错误文字（如 `Failed to start terminal prune transaction`），现在开事务 / 提交失败时是 SQLite 原文。
- `save_sessions` / `prune_generation` 的「预备语句失败」不再单独出现（SQL 是常量），出错时落在逐行执行的错误文字里。
- follower 上 `write` 是一个事务：回调中途出错时前面的写入一起回滚；主库仍是逐条自动提交（与原来相同）。两边成功路径的结果相同。

#### 测试

- `repository/follower_matrix/`（`#[cfg(test)]`，38 个）：
  - `on_both` 夹具：主库 = `Database::new`；follower = 先用 `Database::new` 建库迁移再关掉，`open_follower(path, daemon_follower_window())` 打开，另留一条桌面连接在同一文件上核对。全部在 `tempfile` 临时目录，不碰真实数据目录、不绑端口。
  - 每个改造过的仓储都有覆盖（13 个文件，`task_completion_repo` 与 `task_binding_write_tx` 在 `task_binding.rs` 里），几乎调用每个公开方法，两边各跑一遍，最后经桌面连接核对 follower 写进去的数据；每个文件另有一个 follower 专属用例：桌面把库「迁」出窗口后写入返回 `DB_SCHEMA_OUT_OF_WINDOW`、不写任何东西。
  - `access.rs` 10 个：读写两边都落盘；`QueryReturnedNoRows` 原样；`prepare` 拒写语句；follower 写回调出错整段回滚并交回回调的错误；主库 `write` 仍是自动提交、`write_tx` 回滚；窗口外不执行回调；嵌套与持有语句返回 `DB_FOLLOWER_REENTRANT`；闸门错误保留错误码；`read_snapshot` 两边都看到同一个快照（中途另一条连接提交）；`execute_batch` 只在主库。
  - `guard.rs` 2 个：已改造仓储的非测试部分不得出现 `connection()`、`.transaction(`、`.unchecked_transaction(`、`.transaction_with_behavior(`、`rusqlite::Connection`、`&Connection`。
- `task_binding_query_snapshot` 原有 3 个测试改成在真实 `Database` 上跑（第三个用 `write_tx` 里的写入模拟快照变化）。
- Codex 第一轮之后另加的测试见下。

**变异检查**（每次改一处、只跑相关测试，全部被杀）：`read` 不分派 follower；`write` 不分派 follower；follower 写回调的错误被替换；主库 `prepare` 放行写语句；`prepare_held` 不占忙标志；`AppError::from` 不取回包装的错误码；主库 `write_tx` 出错也提交；`follower_read_snapshot` 不开读事务；在已改造仓储里植入 `connection()`（护栏）；`save_progress` 冲突时提交。另有一个变异写法（回调错误时改为提交）编译不过，由「回调错误被替换」那一条代替。

#### 门禁

最后一次合并 `origin/dev/v0.13.10`（`1285b51c`，含 #269、#270、#271）之后跑，`CARGO_TARGET_DIR=/Users/wuxiran/workspace/rust/target-rb-s8br`；基线是同一个 dev 提交（另一个工作树、另一个 target 目录）：

- `cargo clippy -p cc-panes-core -p cc-panes -p cc-panes-web -p cc-panes-daemon -p cc-panes-orchestrator -- -D warnings`（逐个 crate）：通过。
- `cargo clippy --workspace --all-targets --keep-going -- -D warnings`：报错集合（「文件 + 消息」去重）与 dev 逐条相同，44 条，都是既有报错。
- `cargo fmt --all --check`：通过。
- 本分支相对 dev 只改了 `cc-panes-core/`、本文档，以及第一轮第 3 条带来的 `cc-panes-daemon/src/orchestrator_host/db.rs` 一行注释；src-tauri、orchestrator、web 无差异，MCP golden（`mcp_tool_catalog.golden.json`）字节相同。
- 第一轮修复后重跑（dev 仍是 `1285b51c`）：逐 crate `clippy -D warnings` 通过；`fmt --check` 通过；`clippy -p <crate> --all-targets --keep-going` 的告警 / 报错集合（「文件 + 消息」去重，6 个 crate 共 33 条）与 dev 逐条相同。
- 测试数（第一轮修复后）：

| 测试 | dev `1285b51c` | 本分支 |
|---|---|---|
| `cc-panes-core` lib | 2797（+1 已知失败） | 2840（+43：`follower_matrix` 42 个（第一版 38 + 第一轮 `r1.rs` 4 个），`task_binding_race_tests` 1 个；+1 同一已知失败 `macos_privacy::spawned_child_inherits_our_responsibility`） |
| `cc-panes-core` `tests/it` | 175 | 175 |
| `cargo test -p cc-panes --lib` | 1139（4 ignored） | 1139 |
| `cargo test -p cc-panes-web` | 300 | 300 |
| `cargo test -p cc-panes-daemon` | 191 | 191 |
| `cargo test -p cc-panes-orchestrator` | 146（1 ignored） | 146 |

  已知不稳定的 `task_verification` 超时用例这几轮没有失败。

#### Codex 第一轮（NOT MERGEABLE，5 条）的处理

1. **（高）`with_statement` 能在事务被提前结束后再写。** `DbRead::with_statement` / `FollowerTx::with_statement_raw` 把可重复执行的写语句交给回调，事务是否结束只在整个回调之后才查：触发器 `RAISE(ROLLBACK)` 结束事务后，回调再执行一次同一条语句就在自动提交下落盘。处理：
   - `with_statement` 改成只收只读语句（内部走 `prepare`）。写语句只剩访问层自己给出的单次执行入口 `execute` / `query_row` / `query_rows`（私有 `run_once`），每次执行后立刻检查事务。
   - `bump_recall` 改用 `query_rows`。
   - 护栏另禁止已改造仓储里出现 `with_statement_raw`、`follower_write_tx(`、`follower_read(`。
   - 测试 `r1::raise_rollback_ends_the_follower_write_and_nothing_autocommits_after_it`：follower 上的触发器在中途 `RAISE(ROLLBACK)`（分别经 `execute` 和 `INSERT … RETURNING` 的 `query_rows` 触发）。之后同一回调里的 `execute` 和 `query_rows` 都返回 `DB_FOLLOWER_TX_ENDED`，整个写入也报这个错，库里一行都没有。`r1::with_statement_only_takes_read_only_statements_on_both`：两边都拒绝 `with_statement` 收写语句。
2. **（中）提前返回由回滚变成了提交。** 按 32 处事务逐一核对 dev 上的原代码：在 `commit()` 之前 `return Ok` 的有 9 处。`save_progress` 的 3 处已处理；其余 6 处是 `history_repo` 的 `update_resume_session_with_source_by_pty`、`update_session_started_with_result`、`mark_launch_failed_by_pty`，以及 `spec_repo` 的 `update_then`、`touch_then`、`delete_with_todo`。这 6 处改用新增的 `Database::write_tx_outcome`，提前返回时给 `TxOutcome::Rollback(..)`：
   - 主库上不提交，`Transaction` 的 drop 回滚，与原来相同；
   - follower 上交给 `follower_write_tx` 一个占位错误让它回滚，值照样交回。
   
   其余提前返回都先提交（`plan_repo` 1 处、`history_repo` 1 处、`task_queue_repository` 9 处），或者返回 `Err`（两边都回滚），都与原来相同。测试 `r1::write_tx_outcome_rolls_back_or_commits_on_both`：两边 `Rollback` 都不留行、交回值，回滚后 follower 仍可写；`Commit` 提交。
3. **（高）V53 的 follower 能认领、却结算不了工作流任务。** S8b-R 之后 daemon 经 follower 跑 `claim_task_fenced` / `bind_receipt` / `release_receiptless` 等，这些 SQL 读写 V54 的 `launch_epoch` / `launch_started_at`，而窗口下限还是 V53。处理：按 S2 记录里「窗口下限随宿主依赖的最老 schema 走」的规则，把 `DAEMON_FOLLOWER_MIN_SCHEMA_VERSION` 提到 **54**，窗口现在是 `54..=54`。没有选只在工作流操作里单独判断：daemon 当宿主后的第一件事就是恢复 / 认领在途任务，V53 的库上当宿主没有意义，在打开时拒掉更简单，也不会留下「能拿租约、不能结算」的中间状态。
   - 测试：`daemon_window_starts_at_the_launch_fencing_migration`（原 `daemon_window_starts_at_the_lease_migration`）。只迁移到 52 和只迁移到 53 的真实库都被 daemon 窗口拒绝（`SchemaTooOld`），文件不变；真实 V54 库读写打开，租约表和两列 launch 都在。常量测试改为 `daemon_window_is_v54_to_latest`。
   - S2 记录里「窗口 = `53..=LATEST`」的说法到此为止；`cc-panes-daemon` 里一处注释同步改成 `54..=LATEST`，没有改代码。
4. **（高）follower 上已提交的绑定更新可能丢通知。** `follower_write_tx` 的 `CommittedButCleanupFailed` 被访问层转成了普通错误，`write_and_publish` 在 `?` 处返回，提交后的通知没有入队。处理：访问层 `follower_write` 先把回调的值存起来；遇到 `CommittedButCleanupFailed` 且回调要求提交时，照样交回值并记一条告警，于是 `write_and_publish` 照常入队、发出通知，恰好一次。失败信号不丢：`follower_write_tx` 已把 follower 标成 `ReadOnly(VerificationFailed)`，之后的写入都被拒，要等 `refresh_follower` 重新核对 `query_only` 才恢复。
   - 测试 `a_follower_write_committed_with_a_cleanup_failure_still_publishes_once`（`task_binding_race_tests.rs`）用 S2 的 `fail_restore_once` 注入恢复失败，核对四件事：
     - `update` 返回新行，通知只发一条，桌面连接看得到这次写入；
     - follower 状态为 `VerificationFailed`；
     - 下一次写返回 `DB_FOLLOWER_READ_ONLY`，并且不发通知；
     - `refresh_follower` 之后能再写。
5. **（中）follower 换连接后，分页版本号可能撞上。** `refresh_follower` 在只读、读写之间切换时会换一条新连接，新连接的 `total_changes` 和 `data_version` 从头计数。处理：
   - `FollowerState` 加连接世代 `generation`，在连接锁里换句柄时加一；
   - `follower_read_snapshot` 在同一把连接锁里读出世代，交给句柄（`DbRead::connection_generation`）；
   - follower 的版本号是 `task-page-v1:{epoch}:g{世代}:{total_changes}:{data_version}`，桌面的格式不变。
   
   测试 `r1::follower_page_revisions_carry_the_connection_generation` 的场景：桌面先迁出窗口，follower 刷新到只读；桌面再退回窗口内，follower 刷新回读写。世代从 g0 变成 g2，版本号随之不同；桌面版本号里没有世代。

**§8.4.6 的主库 + follower 并发通知。** `task_binding_race_tests` 里两个跨连接用例，原来只在两个桌面主库上跑。现在改成对三种组合各跑一遍：两个主库、主库 + daemon follower、follower + 主库。这两个用例是：
- `worker_registration_never_orphans_a_worker_under_a_concurrent_cascade_delete`：A 开事务前，B 级联删除了 leader；
- `returned_row_and_event_are_this_writers_even_if_another_commits_right_after`：A 提交之后、返回之前，B 又提交了一次，A 返回的行和发出的通知仍是 A 自己的。

两边各有一个 `TaskBindingService`，开在同一个库文件上。跨进程的 fixture（两个桌面进程）没有改。

**第一轮的变异检查**（每次改一处，只跑相关测试）：
- 被杀：
  - `with_statement` 改回能执行写语句；
  - 主库 `Rollback` 也提交；
  - follower `Rollback` 也提交；
  - `CommittedButCleanupFailed` 不交回值；
  - 窗口下限改回 53（2 个用例失败）；
  - 换连接不加世代。
- 存活：把护栏里的 `with_statement_raw` 改名后护栏仍通过。这是因为已改造仓储里本来就没有这个调用，护栏只防以后新增。

#### 留下的

- **S8b-2**：daemon 上的 spec 保存 / 归档（`touch_then`、`update_then`）要改成「先 DB 后文件」再放开；`spec` / `runner` 的服务层顺序问题（S2b「留给 S10」#4）仍在另一个分支里处理。
- `orchestration_lease_repo` 没有并入这层抽象（行为相同，只是两套写法）；之后改它时可以顺手统一。
- 主库上 `write` 仍是逐条自动提交，没有借机改成事务——那是桌面行为变化，不在本片范围。
- K8（每次工具调用一次 follower 写事务）没有变化。

---

### 8.4b S8b-4 记录

分支 `feat/rb-s8b4-recovery-wake`，基于 `dev/v0.13.10` @ `fc678070`（S8b 设计 #268）。做的是 S4 记录「留给 S8」的两条，也就是 §8.4.3 末尾「S4 留下的两条」：按 grant 选恢复模式；首次取得租约即唤醒驱动器。daemon 仍然不跑驱动器，S9 起驱动器时直接复用这里的 core API（`LeaseStartup::Term`、`kick`）。

**做了什么**
1. **core `LeaseService`**（`orchestration_lease_service.rs`）
   - 缓存「开启当前持有的那次 grant」：`opened: (LeaseFence, allows_exclusive_startup)`。只在 fence 变化时记录。续期 grant（`renewed = true`，fence 不变）保留原来的答案，不会把 clean 洗成 unclean；进程重启后续上自己旧 epoch 的那次「续期」是本实例没见过的 fence，按 grant 记为 `false`。
   - `grant_allows_exclusive_startup(&fence)`、`holding_allows_exclusive_startup()`（不持有恒 `false`）。
   - `set_on_acquired(hook)`。S1 `LeaseHeartbeat` 某次 tick 的结果是 `LeaseTick::Acquired` 时调用这个钩子，即「之前没持有 → 本次取得」。`Renewed` / `HeldByOther` / `Lost` / 出错都不调。`TermHeartbeat` 不调：任期本来就是先拿租约再起驱动器。
2. **core `WorkflowService` / 驱动器**
   - `WorkflowLease` 增加 `startup: LeaseStartup`（**与 §8.4.3 的形状有偏差**，见下）：
     - `SingleInstance`：S1 桌面默认路径。enforce 关时照旧返回 `requested`。enforce 开时看 `holding_allows_exclusive_startup()`。
     - `Term { exclusive_startup }`：route B 任期。clean 才返回 `requested`，否则 `Shared`，**不看 enforce**。
   - `startup_recovery_mode` 按上面的规则判定；`Shared` 不会被升级。
   - 驱动器改成在**真正跑启动恢复的那一刻**（`start_when_allowed`）才调 `startup_recovery_mode`，不再在 `run_driver` 开头算。enforce 时驱动器可能先等租约，等拿到时 grant 才确定。enforce 关时两者等价。
   - `kick()` / `kicked()`（`Arc<Notify>`）。`run_driver` 的 `select!` 多一个分支，收到 kick 立刻跑一次 `on_tick`。还在等租约时跑启动恢复；已经开始驱动时跑 Shared 恢复，并放出 deferred 的唤醒。
   - `set_lease` 在 **enforce 开时**把 `kick` 装成租约服务的 acquired 钩子。enforce 关时不装：默认路径下驱动器本来就不等租约，多一次 kick 等于多一轮恢复，属于行为变化。
   - 启动恢复刚跑完时，顺手吃掉起驱动器之前积下的 kick。原因：S1 的第一次 tick 早于闸门放行驱动器，那次 kick 已经被这轮启动恢复覆盖，不需要再跑一轮。
3. **桌面**
   - `DesktopHostTerm` 增加 `exclusive_startup`，由 `DesktopHostTerm::acquired(service, fence)` 从协调器那次申请的 grant 取（`lib.rs` 改用它）。
   - `term_workflow_lease` 传 `LeaseStartup::Term { exclusive_startup }`。
   - S1 的 `DesktopLeaseRun::workflow_lease` 传 `SingleInstance`。

**与 §8.4.3 规格的偏差（有意为之）**

规格要求 `spawn_workflow_driver`（`workflow_tools.rs`）不再写死 `ExclusiveStartup`、改由调用方传入；auto 任期按 grant 传，并且不看 enforce。本片没有改 `workflow_tools.rs`：这个文件里有 `#[tool]` handler，另一条并行的线（S6c）正在把工具和 REST handler 搬进 `cc-panes-orchestrator`，这次明确要求不碰这些文件。

行为上等价的做法是把「不看 enforce」放进 `WorkflowLease` 本身，即上面的 `LeaseStartup::Term`：
- 桌面仍然传 `ExclusiveStartup`；
- core 对 `Term { exclusive_startup: false }` 一律降成 `Shared`。

refactor guard 里的 `tokio::spawn(run_driver(driver,rx,cancel,RecoveryMode::ExclusiveStartup,))` 因此一字未改。S9 的 daemon 起驱动器时传 `WorkflowLease { startup: Term { exclusive_startup: inherited_clean }, .. }`，`requested` 传什么都行。S6c 合入之后，如果仍想把模式改成由调用方传入，只需在 `spawn_workflow_driver` 加一个参数，core 不用动。

**默认 `desktop` 的行为**
- `leaseEnforce` 关（默认）：启动恢复仍是 `ExclusiveStartup`，不装 kick 钩子，驱动器循环与之前逐步相同。唯一的差别是 `select!` 多一个永远不会就绪的分支，外加启动后一次立即完成的空 poll。
- `leaseEnforce` 开：S4 记录写的是「enforce 时一律 `Shared`」，并说明「S8 做了 clean 交接，就应该按 `grant.allows_exclusive_startup()` 选模式」。本片照这句做了。
  - §8.4.3 说 S1 缓存的这个值「恒为 false，行为不变」，**这个前提不完全成立**。
  - V5x 迁移种下的租约行是空的、`released_clean = 1`。所以这个库**第一次**被申请时，grant 允许独占（`first_acquire_takes_the_seeded_row_with_a_clean_handover`）。
  - 前任是 clean 释放的 daemon 任期（之前用过 `auto`）时也一样。
  - 这两种情况下，enforce 开的 S1 桌面现在会以 `ExclusiveStartup` 起，而不是 `Shared`。按 §5.2 的语义这样做是对的：从没有人持有过，或者前任已经排空，就不会有在途启动。
  - 其余情况仍是 `Shared`：S1 只做 unclean 释放；同一 `app_instance_id` 重启后续上旧 epoch 算续期；过期接管不是 clean 交接。
  - 如果审阅者认为 S1 应该恒为 `Shared`，只要把 `SingleInstance` 的 enforce 分支改成 `false`，变异 M2 正好就是这个改动。
- auto 任期：之前 enforce 关时是 `ExclusiveStartup`、开时是 `Shared`；现在两种情况都按任期 grant 选。这正是 §8.4.3 第 6 步「不看 enforce」的要求，只影响 `auto`。

**测试**
- core
  - `the_opening_grant_decides_exclusive_startup`：首次 grant 为 clean；续期保留答案；unclean 释放后的新 epoch 为 `false`；不持有为 `false`；clean 释放后再申请为 `true`。
  - `the_heartbeat_calls_the_acquired_hook_only_when_it_acquires`：被别人持有时不调；取得时调 1 次；之后 3 次续期不调。
  - `startup_mode_follows_the_grant`：enforce × clean × `SingleInstance/Term` 共 8 格；`Shared` 不升级；S1 enforce 下失去持有后为 `Shared`。
  - `first_acquire_kicks_the_driver`：虚拟时钟。另一个进程先持有，enforce 驱动器在等。对方 unclean 释放，心跳周期 5 s，`Acquired` 之后 5 s 虚拟时间内就派发了，远早于 `SAFETY_TICK`（60 s）。
  - `only_an_enforcing_lease_kicks_the_driver`：enforce 关时取得租约不留 kick，开时留。
- 桌面 `an_auto_term_starts_shared_unless_inherited_clean`：真实 data.db。
  - 种子行上的 clean grant → `ExclusiveStartup`（enforce 开 / 关都是）；
  - 前任 daemon unclean 释放 → `Shared`（开 / 关都是）；
  - 前任 clean 释放 → 又是 `ExclusiveStartup`。
- 改动的既有测试只有一种：`WorkflowLease` 字面量补上 `startup: LeaseStartup::SingleInstance`（core fencing 4 处、driver 1 处、src-tauri e2e 2 处），`real_term` 改用 `DesktopHostTerm::acquired`。断言一行没改。
- 测试不绑端口，只用内存库或 tempdir。

**变异检查**（一次改一处，跑相关过滤器，然后还原），11 个全部被杀死：

| # | 变异 | 杀死它的测试 |
|---|---|---|
| M1 | `Term` 无视 grant（恒独占） | `startup_mode_follows_the_grant` |
| M2 | S1 enforce 无视 grant（恒 `Shared`） | `startup_mode_follows_the_grant` |
| M3 | 驱动器 `select!` 去掉 kick 分支 | `first_acquire_kicks_the_driver` |
| M4 | 心跳 `Acquired` 不调钩子 | `first_acquire_kicks_the_driver`、`the_heartbeat_calls_the_acquired_hook_only_when_it_acquires` |
| M5 | `set_lease` 不装钩子 | `first_acquire_kicks_the_driver` |
| M6 | 续期覆盖开启 grant 的答案 | `the_opening_grant_decides_exclusive_startup` |
| M7 | 每次成功 tick 都调钩子（续期也调） | `the_heartbeat_calls_the_acquired_hook_only_when_it_acquires` |
| M8 | S1 enforce 关也按 grant 选 | `enforce_off_writes_and_decides_exactly_as_before`、`startup_mode_follows_the_grant` |
| M9 | enforce 关也装 kick 钩子 | `only_an_enforcing_lease_kicks_the_driver` |
| M10 | `DesktopHostTerm::acquired` 无视 grant（恒独占） | `an_auto_term_starts_shared_unless_inherited_clean` |
| M11 | auto 任期传 `SingleInstance` | `an_auto_term_starts_shared_unless_inherited_clean` |

**门禁**
- `cargo clippy -p cc-panes -p cc-panes-core -p cc-panes-orchestrator -p cc-panes-daemon -- -D warnings`：干净。
- `--all-targets --keep-going`：没有 error。告警集与 `fc678070` 相同，都是 42 条，按「文件 + 消息」比对，忽略行号。
- `cargo fmt --all --check`：通过。`mcp_tool_catalog.golden.json` 没有改动，golden 测试在 cc-panes lib 里通过。
- 测试：
  - core lib：2787 通过，只有既知的 `macos_privacy::spawned_child_inherits_our_responsibility` 失败；
  - core `tests/it`：175 通过；
  - cc-panes `--lib`：1255 通过；
  - daemon：191 通过；
  - orchestrator：30 通过。

**拿不准的**
- 上面的形状偏差（`LeaseStartup` 代替「调用方传模式」）和 S1 enforce「恒为 false」前提的出入，需要审阅者拍板。
- 「启动恢复在真正跑时才判定模式」与「启动后吃掉积下的 kick」两处没有专门的变异测试。前者只会让 S1 enforce 的判定更贴近恢复时刻：没持有时一律 `Shared`，所以它只会更保守或相同。后者去掉只会多一轮 Shared 恢复。
- `set_lease` 换租约时不卸旧服务上的钩子：旧服务之后取得租约会多 kick 一次，只是多一轮恢复。生产上每个 `WorkflowService` 只装一次租约。
- `lifecycle.rs` 没改：auto 任期与 S1 路径的分派仍由 `term_workflow_lease` / `workflow_lease` 决定。`lib.rs` 里 `DesktopHostTerm::acquired` 的调用位置和以前一样只靠审阅（Tauri `start()` 起不来）。

### 8.4c S8b-0 记录

分支 `feat/rb-s8b0-seams`，基于 `dev/v0.13.10` @ `1285b51c`（#271 S6c 已合入）。做的是 §8.4.7 的 S8b-0「接缝」：`AppState` 上加三个端口，桌面实现全部行为中性；按 U3 把 `DesktopTools` 的 17 个工具声明搬进 crate，函数体走端口。桌面行为不变，golden 字节相同，护栏没放宽，生产代码没有 `std::thread::spawn`。

| 步 | 提交 | 内容 |
|---|---|---|
| 接缝 | `7a05df5c` | crate 新模块 `service/host_surface.rs`：三个端口、错误码与正文、`call_tool` 的顺序、REST middleware、`DESKTOP_OWNED_TOOLS` / `DESKTOP_HOSTED_TOOLS` / `FORWARD_DEADLINES`、提取器 `UiToolInvocation`；`OrchestratorUi::answers_queries`；src-tauri 的 `LocalDesktopTools`。17 个工具的声明仍在 src-tauri，但函数体已经改成 `self.run_ui_tool(call).await`，原函数体原样挪成 `LocalDesktopTools` 调的自由函数 |
| **纯搬移** | ★`b1480e64` | 17 个声明与 14 个参数类型搬进 crate，见下；已加进 `.git-blame-ignore-revs` |
| 收尾 | `43d0d726` | 删 `HostToolRouter` / `AppState.host_tools` / `desktop_tool_router`；`tool_router()` 直接含三组路由，`router_for_surface(surface)` 不再接受宿主输入；golden `git mv` 进 crate；crate 级 golden 测试与声明形状护栏 |
| 文档 | （本节） | |

**三个端口**（都在 `cc_panes_orchestrator::service::host_surface`，`AppState` 新字段 `host_surface`（策略 + 进门，见下「快路径」）与 `ui_tools`）

| 端口 | 形状 | 桌面实现 |
|---|---|---|
| `HostSurfacePolicy` | `for_tool(name) -> ToolDisposition{Local, ForwardToDesktop, Unavailable(Unavailable{code, lifted_by})}`；`for_route(method, path) -> RouteDisposition{Local, Unavailable(..)}`，`path` 是路由模板（`/api/task-status/{task_id}`）或挂载前缀（`/mcp`） | `AllLocal` |
| `Admission` | `enter(AdmissionKind{Write, Exempt}) -> Option<AdmissionGuard>`，`None` = 闸门关着；`AdmissionGuard::holding(T)` 让 daemon 把 `InflightGate` 的 guard 塞进去 | `AlwaysAdmit` |
| `UiToolHost`（规格名 `DesktopToolHost`） | `call(&self, state: &AppState, call: UiToolCall{tool, surface, args: Value, caller_launch_id, caller_bot_id}) -> Pin<Box<Future<Output = Result<String, String>>>>`，`Err` = `isError` 正文 | `LocalDesktopTools`（src-tauri `desktop_tools.rs`，按名字 `match` 17 个） |

- `call_tool`（`service/mcp/handler.rs`）：调用计数（不变）→ `tool_preflight`：策略 `Unavailable` 直接回 `isError`，不进门；→ 进门，闸门关着回 `isError` `ORCHESTRATOR_HANDOVER`；凭证持有到调用结束 → `ForwardToDesktop` 不进路由，直接 `run_ui_tool`；否则进路由。正文逐字按 §8.4.2。
- 豁免进门：工具 = D（36 个）+ `wait_for_session`；REST = `GET /api/health`、`POST /api/task-queue/permission-request/wait`，以及 MCP 挂载点（`/mcp`、`/mcp-full`、`/mcp-hub`；工具调用在 `call_tool` 里进门）。
- REST：`host_surface_middleware` 叠在 `inject_mcp_accept_headers` 里层，即在 `mcp_auth_middleware` 之后。`Unavailable` 回 `503 {"code":"NOT_YET_IN_DAEMON_HOST","retryable":false,"path":…,"liftedBy":…,"message":…}`，闸门关着回 `503 ORCHESTRATOR_HANDOVER`。REST handler 各自鉴权，不经 `mcp_auth_middleware`，所以要拒绝时先看凭证：没带有效的会话令牌或桥令牌（Bearer 或 `?token=`）就回与 handler 相同的 401。这样仍是「鉴权在前」，与 S8a 占位监听一致。放行时不看凭证。
- 声明的函数体：`async fn create_bot(&self, call: UiToolInvocation, Parameters(_): Parameters<McpCreateBotParams>) -> Result<String, String> { self.run_ui_tool(call).await }`。`UiToolInvocation` 是 rmcp 提取器，写在 `Parameters` 前面，**克隆**原始参数，并取出工具名、`launchId`、`acpChatId=bot-<id>`。参数校验仍由 rmcp 按声明的类型做，坏参数到不了端口。返回类型 `Result<String, String>` 不产生 output schema，golden 不变。
- `OrchestratorUi::answers_queries()`（默认 `true`）：为 `false` 时 `query_frontend` 不登记 pending、不发事件，立即返回 `FrontendQueryError::Emit`。
- 常量：`NOT_YET_IN_DAEMON_HOST`、`ORCHESTRATOR_HANDOVER`、`DESKTOP_NOT_RUNNING` 进 crate。另有 `NoUiTools`（一律 `DESKTOP_NOT_RUNNING`，正文同 S7 `UiError::tool_error_text`），供测试桩和尚未接转发的宿主用。
- `FORWARD_DEADLINES`：照 §8.4.2 的表；`message_contact` 是 `WaitArg`，`clamp(timeoutSecs 或 300, 1, 1800) + 10 s`，`waitReply = false` 时只算 10 s。`forward_deadline(tool, args)` 给 S8b-3 用。

- **快路径**（Codex 审查后补）：策略与进门不各自挂在 `AppState` 上，而是装进 `HostSurface { policy, admission, passthrough }`。字段私有，只能经 `HostSurface::new(policy, admission)` 构造，构造时算一次 `passthrough = policy.is_passthrough() && admission.is_passthrough()`。两个 trait 的 `is_passthrough()` 默认 `false`，只有 `AllLocal` / `AlwaysAdmit` 回 `true`。桌面用 `HostSurface::desktop()`。为真时 REST middleware 直接 `next.run(req)`，`HostSurface::tool_preflight` 直接放行（本地、不持有凭证）：每次请求只多一次分支，不分配路径字符串、不克隆方法、不调 trait、不查表。换端口只能整体重建，所以这个 `bool` 不会与端口不一致。`D` 的成员判断改成 `is_desktop_owned`（36 个分支的 `match`），不再线性扫。测试：crate `host_surface_fast_path_only_when_both_ports_pass_through`、`is_desktop_owned_matches_the_set`；src-tauri `desktop_host_surface_takes_the_fast_path`（经生产路由，看策略有没有被问到）。变异 4 个，都被杀死：关掉 middleware 快路径、关掉工具快路径、`&&` 改 `||`、`match` 少一个分支。

**搬了什么**（`git show -M b1480e64`）
- `src-tauri/.../bot_tools.rs` 的 `McpCreateBotParams` / `McpUpdateBotParams` / `McpGetBotParams` 与 `bot_tool_router` 块 → `cc-panes-orchestrator/src/service/desktop_owned/bot_tools.rs`；`mesh_tools.rs` 的 2 个参数类型与 `mesh_tool_router` → `desktop_owned/mesh_tools.rs`；`ui/browser_tools.rs` 的 9 个参数类型与 `browser_tool_router` → `desktop_owned/browser_tools.rs`。名字、描述（文档注释）、schema、路由名都没变；`list_all` 按名字排序，顺序也不变。
- 搬移提交里的修补只有这些：`impl DesktopTools` → `impl McpToolHandler`；`pub(super)` 与浏览器参数的私有字段 → `pub`；`vis = "pub(super)"` → `"pub"`；新文件头与 `use`；`service.rs` 的模块声明；src-tauri 从 crate 重新导入参数类型；`desktop_tool_router()` 直接加三组 `McpToolHandler` 路由，于是已经没用的 `DesktopTools` 与 `rehost_desktop_routes` 一起删掉，`refactor_guard_tests` 的 `sub_tool_routers` 改列新主人；没用了的导入挪进 `cfg(test)` 块。按行比对：目标文件比源多出的只有文件头和 `use`。
- 函数体留在 src-tauri（`bot_tools.rs`、`mesh_tools.rs`、`ui/browser_tools.rs`），由 `LocalDesktopTools` 调用。和原来的差别只有两处：`self.state` 改成 `state`；调用方身份不再从 `Extensions` 取，而是取 `UiToolCall`（`caller_bot_from_extensions` 搬进 crate 根模块；新增 `resolve_caller_session_id_for_launch_id`，原 `resolve_caller_session_id_for` 改为委托它）。逐函数脚本比对过。
- golden：`src-tauri/src/services/orchestrator_service/testdata/mcp_tool_catalog.golden.json` → `cc-panes-orchestrator/testdata/mcp_tool_catalog.golden.json`（`git mv`，sha1 `dfe5dbe7…` 前后相同）。src-tauri 的 `mcp_tool_catalog_matches_golden` 改读新路径，照旧比对。

**与 §8.4 规格的偏差（有意为之）**
1. **`DesktopToolHost` 在代码里叫 `UiToolHost`。** `app_state_holds_no_desktop_types` 拒绝 `AppState` 字段类型里任何以 `Desktop` 开头的标识符，`Arc<dyn DesktopToolHost>` 过不了。不放宽护栏，就只能改名；取 S7 `uiCall` 的同一个词。字段名是 `ui_tools`，不是 `desktop_tools`。集合常量仍叫 `DESKTOP_OWNED_TOOLS`（常量不受该规则约束）。
2. **D 的 36 个里，只有 17 个的函数体总是走端口。** 另外 19 个（编辑器 / 布局 5、AI 面板 5、`ccchan_say`、`gh_pr_merge`、`trigger_notification`、共享 MCP 6）的声明和函数体 S6c 时就在 crate 里，函数体经 `OrchestratorUi` 等端口。S8b-0 没有把它们的函数体挪到端口后面，而是让策略多一个 `ForwardToDesktop`：daemon 的策略对 D 返回它，`call_tool` 就不进路由、整体交给 `UiToolHost`；桌面的 `AllLocal` 下它们照旧在路由里执行。这样 19 个工具一行没改，daemon 上又能整体转发。代价是：S8b-3 桌面执行**转发来的**调用时，`LocalDesktopTools` 还得为这 19 个各加一个按名执行的入口，函数体在 crate 里，要拆出可调用的函数。所以 `local_desktop_tools_cover_exactly_…` 这里比对的是 `DESKTOP_HOSTED_TOOLS`（17 个），不是 D。
3. **`UiToolCall` 比规格多一个 `caller_bot_id`。** `update_bot`（防止 Bot 改自己的引擎或目录）和 `message_contact`（转发链接力）要用 MCP URL 上的 `acpChatId`；跨进程转发拿不到 `Extensions`，只能把它和 `launchId` 一起取出来带上。
4. **端口返回 `Result<String, String>`**，不是规格写的 `BoxFuture<String>`。`Err` 映射成 `isError`，`ForwardingDesktopTools` 的失败就靠它。
5. **REST middleware 的「鉴权在前」**：见上。规格没写这一点。不这样做的话，daemon 上没带令牌的请求会先拿到 503，而 S8a 占位监听回的是 401。
6. `NOT_YET_IN_DAEMON_HOST` / `ORCHESTRATOR_HANDOVER` 常量进了 crate，但 daemon 的 `listener.rs` 还用它自己那两个同值常量：daemon 目前不依赖 `cc-panes-orchestrator`，加这条依赖属于 S8b-1。
7. 规格测试计划里的 `policy_never_changes_the_listing` 没写成测试，因为现在按构造就成立：`for_surface` 只调 `router_for_surface(surface)`，不读 `AppState` 的任何端口，策略只在 `call_tool` 里起作用。同理，crate 级 golden 测试没用 `UiToolHost` 桩：列表根本不经过它。

**测试**（新增，全部不绑端口）
- crate `host_surface_tests`（13 个）：`policy_hook_short_circuits_before_admission_and_router`（正文逐字，不进门）、`closed_admission_returns_orchestrator_handover`、`exempt_tools_do_not_enter_the_gate`、`forward_disposition_skips_the_router`、`desktop_policy_and_admission_are_neutral`、`route_preflight_rejects_unavailable_routes_and_a_closed_gate`、`route_exemptions_cover_health_long_poll_and_mcp_mounts`、`nested_matched_paths_reduce_to_their_mount`、`desktop_owned_sets_are_consistent`、`forward_deadlines_cover_every_desktop_owned_tool`、`message_contact_deadline_follows_its_wait`、`invocation_carries_raw_args_and_caller_identity`、`query_frontend_fails_fast_when_the_ui_does_not_answer_queries`（虚拟时钟：0 等待、不发事件、pending 为空；对照组照旧等满 5 s）。
- crate `catalog_golden_tests`（3 个）：`crate_alone_produces_the_golden_tool_catalog`（只用本 crate 产出 core / full 两面，与 golden 逐字节比；`UPDATE_GOLDEN=1` 可重写）、`desktop_owned_tools_are_in_the_golden_catalog`（D ⊆ golden）、`desktop_hosted_declarations_only_forward_to_the_port`（按 AST 检查 `desktop_owned/` 下每个 `#[tool]` 的函数体恰好是 `self.run_ui_tool(call).await`，名字集合恰好是 `DESKTOP_HOSTED_TOOLS`）。
- src-tauri `host_surface_desktop_tests`（5 个），走生产 `build_router` 发真实 MCP（`initialize` → `notifications/initialized` → `tools/call`，解析 SSE）和 REST 请求：
  - `desktop_owned_tools_go_through_the_port_with_the_caller_launch_id`：17 个工具各调一次，记录桩收到的 `UiToolCall` 与预期逐个相等（工具面、原始参数、`launchId`、`acpChatId`）；core 面上工具面为 `Core`；坏参数（`remotePolicy`）被 rmcp 拒绝，到不了端口。
  - `local_desktop_tools_cover_exactly_the_desktop_hosted_set`：全量目录里的每个名字都交给 `LocalDesktopTools`，有分支的恰好是那 17 个。
  - `call_tool_applies_policy_then_admission_then_router`：`Unavailable` 正文逐字；`ForwardToDesktop` 的 `list_panes` 进端口，前端收不到查询；闸门关着时 `memory_stats` 回 HANDOVER，D 里的 `get_bot` 豁免、照常执行。
  - `rest_middleware_applies_policy_by_route_template`：没带令牌先 401；`GET /api/task-status/abc` 按模板 `/api/task-status/{task_id}` 判为 503；闸门关着时 `kill-session` 回 503 HANDOVER；健康检查与 `/mcp` 豁免。
  - `local_desktop_tool_bodies_never_touch_orchestration_tables`：`desktop_tools.rs`、`bot_tools.rs`、`mesh_tools.rs`、`ui/browser_tools.rs` 的生产代码里没有 `task_binding_service`、`late_services.workflow`、`WorkflowService`。
- 改动的既有测试只有调用方式：`browser_events_tests` 的 4 处、`ports_contract_tests` 的 2 个用例原来调 `DesktopTools::new(..).xxx(_impl)`，现在调自由函数。断言一行没改。`open_browser_tab_ensures_a_webview_before_reporting_success` 原来取第一个 `async fn open_browser_tab(`，现在第一个是 crate 里的声明，所以改成在全部同名定义里找函数体那一个，断言的字串只把 `&self.state.browser_control` 换成 `&state.browser_control`。`scanned_tree_covers_declared_modules_only` 和 crate 的 `production_source_is_free_of_desktop_dependencies` 的自检清单只**加**了 `host_surface.rs` 与 `desktop_owned/*`。

**变异检查**（一次改一处，跑相关过滤器，然后还原），10 个全部被杀死：

| # | 变异 | 杀死它的测试 |
|---|---|---|
| M1 | `call_tool` 无视 `Unavailable`（当 `Local`） | `call_tool_applies_policy_then_admission_then_router` |
| M2 | `call_tool` 跳过进门 | `call_tool_applies_policy_then_admission_then_router` |
| M3 | `ForwardToDesktop` 当 `Local` | `call_tool_applies_policy_then_admission_then_router` |
| M4 | 豁免表为空 | `call_tool_applies_policy_then_admission_then_router` |
| M5 | `answers_queries` 被忽略 | `query_frontend_fails_fast_when_the_ui_does_not_answer_queries` |
| M6 | `build_router` 不挂 REST middleware | `rest_middleware_applies_policy_by_route_template` |
| M7 | `LocalDesktopTools` 少一个分支（`browser_scroll`） | `local_desktop_tools_cover_exactly_the_desktop_hosted_set` |
| M8 | 提取器不带 `acpChatId` | `desktop_owned_tools_go_through_the_port_with_the_caller_launch_id` |
| M9 | crate 里某个声明自己回结果、不走端口 | `desktop_hosted_declarations_only_forward_to_the_port` |
| M10 | REST middleware 拒绝前不看凭证 | `rest_middleware_applies_policy_by_route_template` |

**门禁**（`CARGO_TARGET_DIR` 独立；基线在另一个 worktree 里跑同一提交 `1285b51c`）
- `cargo clippy -p cc-panes -p cc-panes-orchestrator -p cc-panes-core -p cc-panes-daemon -p cc-panes-api -p cc-panes-web -- -D warnings`：干净。`cargo fmt --all --check`：通过。
- `--all-targets --keep-going`，按包跑，按「文件 + 信息」去行号比：与基线逐条相同（cc-panes 11 条、cc-panes-core 31 条、cc-panes-web 2 条，其余 0 条，都是既有的）。
- golden：`cc-panes-orchestrator/testdata/mcp_tool_catalog.golden.json` 与基线的旧路径文件 sha1 相同；crate 与 src-tauri 两处 golden 测试都通过。
- 测试（基线 → 本片）：cc-panes lib 1139 通过 / 4 忽略 → 1144 / 4（`--list` 按名字比：一个不少，新增 5 个）；cc-panes-orchestrator 146 / 1 → 162 / 1（一个不少，新增 16 个）；cc-panes-core lib 2797 通过 + 既知失败 `macos_privacy::spawned_child_inherits_our_responsibility`（名单不变）；core `tests/it` 175；cc-panes-daemon 191；cc-panes-api 16；cc-panes-web 300。名单都与基线相同。没遇到 flaky。

**留给 S8b-1 / S8b-3 的**
1. daemon 依赖 `cc-panes-orchestrator`，`listener.rs` 改用 crate 的两个常量。
2. `DaemonSurfacePolicy`：D 的 36 个返回 `ForwardToDesktop`，其余照 §8.4.2 的表；`InflightGate` 包成 `Admission`，guard 放进 `AdmissionGuard::holding`。
3. `ForwardingDesktopTools`：`forward_deadline(tool, args)` 已经备好。
4. 桌面执行转发来的调用时：`tool ∈ DESKTOP_OWNED_TOOLS` 与工具面检查；为 19 个函数体在 crate 里的 D 工具加按名执行入口（偏差 2）。
5. 规格 §8.4.6 第 0 片的 `forward_deadlines_cover_every_desktop_owned_tool` 已在 crate 里；`local_desktop_tools_cover_exactly_the_desktop_owned_set` 要等第 4 条做完，才能从 17 个扩到 36 个。

**拿不准的**
- 偏差 1（改名）和偏差 2（19 个工具靠策略整体转发，不改函数体）需要审阅者拍板。偏差 2 如果要改成规格原样，19 个工具的 `#[tool]` 函数体都得改成走端口，`LocalDesktopTools` 再调 crate 里拆出来的函数。工作量与 S8b-3 第 4 条相同，只是提前做。
- 新增的 REST middleware 在桌面上是纯透传，但它确实多了一层：每个请求多一次 `MatchedPath` 查找、一次虚调用。按 §8.4.2 它属于 S8b-0 / S8b-1 的接缝，现在加上是为了在桌面默认路径上先把「行为不变」钉住。
- `FORWARD_DEADLINES` 的 `gh_pr_merge` 185 s 照规格，规格本身写着「实施时按实测再定」。
- 测试数里的 `mcp_tool_catalog_matches_golden` 等桌面护栏仍在 src-tauri，与 crate 的 golden 测试读同一个文件，两边算一份断言、两个入口。

### 8.4d S8b-1 记录

分支 `feat/rb-s8b1-readonly`，从 `feat/rb-s8b0-seams` 拉出；先 `--no-ff` 合入 `dev/v0.13.10`（S8b-R，`d32607ce`），S8b-0 落地（#273 `33b3dbcf`）后再 `--no-ff` 合入一次（`0fcec2e0`）并改用 `HostSurface`。没有 rebase。做的是 §8.4.7 的 S8b-1「只读工具面」：auto 模式下 daemon 赢得任期后，在 follower `Database` 上组一份 `AppState`，用 crate 的 `build_router` 在任期自己的 tokio runtime 上服务 `/mcp`、`/mcp-full` 和 REST；任期一结束，runtime 整个关掉。默认 `host = desktop` 不进这里，桌面代码一行没改，golden 字节相同。

| 步 | 提交 | 内容 |
|---|---|---|
| 合入 S8b-R | `d32607ce` | 见偏差 1 |
| K4 跟盘 | `33b9599c` | core：`utils::disk_follower::DiskFollower`（mtime + 长度的戳 + 节流，文件消失不算变化）；`SshMachineService::following_disk(interval)`、`SharedMcpService::new_following_disk(paths, interval)`：读之前按戳重读，解析失败保留上一份好配置，不隔离、不保存。桌面实例不变 |
| 工具面 | `1dd55e55` | daemon：`policy.rs`、`host_ports.rs`、`surface.rs`、`supervisor.rs` / `listener.rs` / `mod.rs` / `main.rs` 接线；测试 `policy_tests.rs`、`surface_tests.rs` |
| 合入 S8b-0 | `0fcec2e0` | #273（含快路径 `f7d6fa57`） |
| 适配 | `6ce375d3` | `AppState.host_surface = HostSurface::new(DaemonSurfacePolicy, GateAdmission)`；两者都不覆盖 `is_passthrough()`（默认 `false`），daemon 永远不走快路径 |
| 文档 | （本节） | |

**daemon 服务什么**（`DaemonSurfacePolicy`，`cc-panes-daemon/src/orchestrator_host/policy.rs`）

| 类 | 数量 | 处置 | 正文 |
|---|---|---|---|
| 只读工具（§8.4.2 的 43 个减 `check_ssh_machine`（偏差 2）与 4 个 `gh_*` 读（偏差 7）） | 38 | `Local`，在 follower 上执行 | — |
| D（`is_desktop_owned`） | 36 | `ForwardToDesktop` → `NoUiTools` | `DESKTOP_NOT_RUNNING`（转发是 S8b-3） |
| 写入（§8.4.2 的 43 个，含 `message_tab`（U4），加 `check_ssh_machine` 与 `gh_pr_status` / `gh_ci_failed_logs` / `gh_issue_list` / `gh_issue_view`） | 48 | `Unavailable` | `NOT_YET_IN_DAEMON_HOST`，`liftedBy: "S8b-2"` |
| 启动类 | 9 | `Unavailable` | `NOT_YET_IN_DAEMON_HOST`，`liftedBy: "S9"` |
| 未分类（新加的工具没进表） | — | `Unavailable` | `liftedBy: "unclassified"`（默认拒绝） |

四组两两不交，并集等于 golden 的 131 个（`daemon_policy_covers_every_tool_and_route` 读 golden 核对）。

REST（`for_route` 只看路径：路由模板，或挂载点前缀）：
- `Local`：`GET /api/health` 与只读 7 条（`/api/projects`、`/api/task-status/{task_id}`、`/api/sessions`、`/api/session-status/{session_id}`、`/api/plan/recent`、`/api/plan/search`、`/api/memory/recall`）；挂载点 `/mcp`、`/mcp-full`（工具调用在 `call_tool` 里按上表处置）。
- `503 NOT_YET_IN_DAEMON_HOST`：写入 10 条与 `/mcp-hub` → `S8b-2`；`/api/ccchan/say` → `S8b-3`；`/api/launch-task`、`/api/retry-dispatched-task`、`/api/notifications/trigger` → `S9`；`/api/heavy-jobs`、`/acp`、`/mesh`、`/automations`、`/provider-export` → `S11`（偏差 3）；没列出的 → `unclassified`。
- 挂载点下的请求，middleware 拿到的可能是原始路径（`/acp/anything`），所以 `classify_path` 先精确匹配，再按「等于前缀或前缀 + `/`」归到挂载点（`/mcp-fullx` 不算 `/mcp-full`）。503 正文里的 `path` 是 middleware 给的路径。
- 鉴权在前：不带令牌先 401（S8b-0 的 middleware 行为，e2e 逐条验）。

**进门**：`GateAdmission { gate: InflightGate }`：`Write` → `gate.enter()`，guard 装进 `AdmissionGuard::holding`；`Exempt` → `unheld`。让出排空时闸门一关，`Local` 的读回 `ORCHESTRATOR_HANDOVER`，D 与健康检查照常。

**任期工具面**（`surface.rs`）
- `HostSeed`：进程级对象（`AppPaths`、`SettingsService`、终端服务与 `TerminalBackend`、provider / 启动档 / 外部 skill、`WorkspaceService`、SSH 凭证、`EventEmitter`），`main.rs` 构造一次，跨任期共用。
- `TermSurface::build(seed, db, gate, TermIdentity{token, bridge_token, started_at})`：建任期 runtime（2 个 worker，线程名 `cc-panes-orchestrator-term`），在 runtime 里 `assemble` 出 `AppState`（仓储全部走 `HostDb::database()` 的 follower；每个任期一份新的 `SessionStateMachine`、内存表、pending），再 `build_router`。桥挂载点（`/acp`、`/mesh`、`/automations`、`/provider-export`）给 503 的兜底 router。
- 端口实现（`host_ports.rs`）：`DaemonUi`（事件经 control 下行 `orchestratorEvent`；`answers_queries() = false`；`ccchan_say` 回 `DESKTOP_NOT_RUNNING`）、`DaemonNotifier`（`trigger` → `NOT_YET` S9，其余只记 debug，U5：不推状态变化通知）、`DaemonSessionBackend`（`create_session` → `NOT_YET`）、`UnavailableBrowserControl`（一律 `DESKTOP_NOT_RUNNING`）、`DaemonWorkbenchEnvironment`。
- `LateServices`：workflow（只读）、github_cli、cursor_bridge_hub、workbench、orchestration_lease 为 `Some`，其余 `None`。
- 拆除经过两轮修正。最终行为见下文「限时交接」。每个任期有自己的 runtime，关闭时一并取消 axum 连接和 MCP 订阅。遇到卡住的同步任务时不保证线程立即退出。
- `listener.rs`：占位 router 删掉；`ServeHandle::spawn_on(runtime, listener, router)`；测试构建里 `bind()` 遇到 47821 / 47822 / 18080 直接 panic。

**与规格的偏差 / 规格与代码不一致时取的安全做法**
1. **提前合入 S8b-R。** S8b-0 分支上还没有 follower 仓储，S8b-1 离不开它，所以在 S8b-0 落地前先把 `dev/v0.13.10` 合进来；S8b-0 落地后又合一次。都是 `--no-ff`。
2. **`check_ssh_machine` 归写入（S8b-2）。** §8.4.2 把它列为只读，但它会写 `known_hosts`。daemon 现在不该写用户文件，所以拒绝，`liftedBy: "S8b-2"`。
3. **`/api/heavy-jobs` 不透传，回 `NOT_YET` S11。** §8.4.7 写的是「heavy-jobs 透传」，但这条挂载点的实现（`HeavyJobGateState`）在 src-tauri，daemon 拿不到；`/api/ccchan/say` 依赖桌面，归 S8b-3。
4. **工具面在发布 manifest 之前建**（规格写的是之后）。建失败就 `end_unserved(SurfaceFailed)`，不会发布一个端口上没有服务的 manifest。
5. **没有跨任期缓存的 `HostServices`。** 服务每个任期在 `assemble` 里新建，只有 `HostSeed` 跨任期；省掉「缓存里的服务还指着上个任期的 runtime / 状态」这一类问题，代价是每次取得宿主多一次构造（毫秒级）。
6. **K4（设置 / SSH / 共享 MCP 的缓存）**：设置已由 `settings_host_mode` 每 2 s 重读同一个 `Arc`；SSH 与共享 MCP 用新的跟盘实例（1 s 节流）。跟盘实例永远不隔离文件、不保存。
7. **4 个 GitHub 读（`gh_pr_status`、`gh_ci_failed_logs`、`gh_issue_list`、`gh_issue_view`）不开放**，`liftedBy: "S8b-2"`：它们的 `gh` 子进程取消不了，会把任期拆除拖到 90 s（见「第一轮审查后」）。子进程能随任期取消（进程组 + 取消令牌）之后再挪回只读表。

**第一轮审查记录（过渡实现，等待策略已由后面的限时交接替代）**
- **[P1] 拆除留下还在跑的阻塞工作。** `shutdown_timeout` 到点就返回，已经在跑的 `spawn_blocking`（`gh` 子进程最长 90 s；`call_tool` 里 fire-and-forget 的调用计数写；follower 读；终端后端调用）和 worker 线程上正在执行的同步代码都还活着，可能在 manifest 退役、租约释放、下一个任期开始之后还在碰 data.db。改法：
  1. 任期 runtime 用 `on_thread_start` / `on_thread_stop` 数活着的线程（worker 与阻塞池都算）。`TermSurface::shutdown` 在 `shutdown_timeout` 之后接着等这个数归零才返回；supervisor 在它返回之后才退役 manifest、释放租约，所以下一个任期不会与上一任的残留工作同时在这份库上。还没开始跑的阻塞任务随 runtime 丢掉，不会再碰库。调用计数因此不用改：在跑的会被等完，没跑的被丢掉。
  2. 等待不设上限（每 5 s 记一条 warn），所以能跑很久的工作不能开放：4 个 `gh_*` 读每次起 `gh` 子进程、最长 90 s、取消不了，改回 `NOT_YET_IN_DAEMON_HOST`（`liftedBy: "S8b-2"`，偏差 7）。剩下的阻塞工作都是进程内的短操作（follower 读、计数写、进程内终端后端、工作台列表）。
  3. 测试 `term_shutdown_waits_for_running_blocking_work`：在任期 runtime 上起一个 800 ms 的阻塞「读」，用 50 ms 的上限拆除，断言 `shutdown` 返回时它已经跑完。
- **[P2] 测试碰真实配置目录。** `AppPaths::new(Some(tempdir))` 只把数据目录放进 tempdir，配置目录仍按环境变量 / home 解析并 `create_dir_all`（debug 构建是 `~/.cc-panes-dev`）。改法：core 新增 `AppPaths::with_config_dir(config_dir, data_dir)`（`new` 委托它，行为不变）；`test_seed` 与 `a_disk_following_instance_reads_changes_and_never_quarantines` 把配置目录也放进 tempdir；`screenshots_dir` 改取 `AppPaths` 的配置目录（生产就是 `app_config_dir()`），不再直接调全局函数。`each_term_gets_a_fresh_state` 断言测试的配置目录在 tempdir 下。排查：`~/.cc-panes-dev` 是早已存在的开发数据目录（109 项，最早 2026-04），今天没有任何文件被改动；对已存在目录的 `create_dir_all` 是空操作，控制中心子目录都建在数据目录（tempdir）下，所以测试没有在里面留下东西。
- 新增变异（4 个，全部杀死）：M11 `shutdown` 不等线程 → `term_shutdown_waits_for_running_blocking_work`；M12 等待在线程还活着时就放弃 → 同上；M13 `gh_issue_list` 换进只读表 → `daemon_policy_covers_every_tool_and_route`、`write_tools_are_not_yet_until_s8b_2`；M14 `test_seed` 用真实配置目录 → `each_term_gets_a_fresh_state`。

**限时交接（第二轮复审及后续复核，`1874458a`）**

`list_resume_sessions` 可能等待 WSL 子进程，`list_skills` 可能卡在文件读取上。第一轮的无限等待会让宿主持续续约。只给线程等待设置期限仍有缺口，两个 worker 同时阻塞会让 axum 在取消监听后也无法被调度。

1. 正常交接时先关闸，排空期间仍续约。丢失租约时跳过排空。supervisor 直接收回监听 socket，axum 优雅退出超时就取消，不再无限等待取消完成。
2. 通知心跳停止安排下一次续约，退役本任期的 manifest。已在途的续约允许结束，正常释放仍需等待它完成。
3. 任期 runtime 关闭最多等 2 秒，残留工作额外等 10 秒。这 12 秒只计 runtime 收尾，不含前面的排空、停监听和文件操作。线程归零才走原有释放路径。
4. 仍有线程时报告 `wedged`、`eligible=false`，不释放租约，不再竞选。下一个宿主在最后一次心跳超过 30 秒后按非干净接管恢复。daemon 主服务仍持有终端后端（`main.rs` 的 `_terminal_service_guard` 和 `DaemonConfig`），因此只停编排宿主，不退出拥有 PTY 的进程。

新增四个测试覆盖阻塞池超时、放弃租约、正常交接后再次当选、两个 worker 同时阻塞。最后一项在修复前因 manifest 未退役而失败，修复后可在阻塞未解除时重新绑定端口。测试回拨临时库的心跳时间，让桌面通过实际的 `LeaseService::acquire` 接管，检查 epoch 增加且禁止独占恢复。

在临时源码副本上逐一引入七项错误（M15–M21），相应测试均失败。覆盖取消线程等待上限、仍然释放、继续续约、重新竞选、不退役 manifest、不收回 socket 和无限等待监听任务取消。正常副本的双 worker 测试通过。

**测试**（全部 tempdir（数据与配置目录）、端口 0；不碰 `~/.cc-panes*`）
- `policy_tests.rs`：`daemon_policy_covers_every_tool_and_route`（读 golden；四表不交、并集；逐工具处置与 `liftedBy`；路由与挂载点集合；挂载前缀归类；源码护栏：`router.rs` 生产部分 22 个 `.route(`、7 个 `.nest_service(`，新路由要先进表）；`gate_admission_counts_writes_and_lets_exempt_calls_through`。
- `surface_tests.rs`（真实 supervisor、真实 data.db、真实 HTTP；原始 JSON-RPC over streamable-HTTP 客户端）：
  - `daemon_host_serves_the_golden_catalog`：`/mcp`、`/mcp-full` 的 `tools/list` 重新序列化成 `{"core","full"}` 后与 golden 文件**逐字节**相同；
  - `read_only_tools_answer_from_the_follower`：宿主起来之后桌面写绑定 / todo / 工作空间，daemon 的 `query_task_bindings` / `query_todos` / `list_workspaces` / `get_task_status` 读得到；REST `GET /api/sessions`、`POST /api/plan/search` 200；
  - `write_tools_are_not_yet_until_s8b_2`：48 个逐字比正文；参数合法的 `create_todo` / `create_task_binding` 也被拒，库里什么都没有；36 个 D 回 `DESKTOP_NOT_RUNNING`；REST 写入 503；
  - `launch_family_is_not_yet_in_daemon_host`：9 个工具（两个挂载点）、3 条 REST、4 个桥挂载点、heavy-jobs、`/mcp-hub`，各带 `liftedBy`；不带令牌 401；
  - `a_closed_gate_answers_tool_calls_with_handover`、`each_term_gets_a_fresh_state`（含「不走快路径」）、`a_new_term_publishes_a_new_bridge_token`、`term_runtime_shutdown_kills_open_streams`（开着 GET 订阅流时偷走租约：任期在上限内结束、流被关、端口放开）。
- S8a 的 `supervisor_tests` 改用真实工具面：无令牌 401、`POST /api/launch-task` 503 S9、`GET /api/sessions` 200；排空用 `GET /api/projects` → 503 `ORCHESTRATOR_HANDOVER`；冒充旧桌面的 foreign host 改成只答 health 的小 router。
- core：`disk_follower` 2 个；`a_disk_following_instance_sees_another_writer_and_keeps_the_last_good_config`；`a_disk_following_instance_reads_changes_and_never_quarantines`。

**变异**（10 个，全部杀死；第一轮审查后另加 4 个，见上）

| # | 变异 | 杀死它的测试 |
|---|---|---|
| M1 | S8b-2 写入工具 → `Local` | `daemon_policy_covers_every_tool_and_route`、`write_tools_are_not_yet_until_s8b_2` |
| M2 | `for_tool` 一律 `Local` | 同上 + `launch_family_is_not_yet_in_daemon_host` |
| M3 | `Write` 不进闸门 | `gate_admission_…`、`release_waits_for_in_flight_work_…`、`a_closed_gate_answers_tool_calls_with_handover` |
| M4 | `LeaseLost` 拆除不关任期 runtime（`mem::forget`） | `term_runtime_shutdown_kills_open_streams` |
| M5 | daemon 策略 `is_passthrough() = true` | `each_term_gets_a_fresh_state` |
| M6 | 去掉挂载前缀归类 | `daemon_policy_covers_…`、`launch_family_…` |
| M7 | 去掉测试里的生产端口护栏 | `binding_a_production_port_in_a_test_panics` |
| M8 | SSH 跟盘实例不重读 | `a_disk_following_instance_sees_another_writer_…` |
| M9 | 共享 MCP 跟盘实例不重读 | `a_disk_following_instance_reads_changes_…` |
| M10 | `Exempt` 也进闸门 | `gate_admission_…`、`release_waits_…`、`a_closed_gate_…` |

**第一轮验证记录**
（`CARGO_TARGET_DIR` 独立；基线在另一个 worktree 里跑 dev `33b3dbcf`）
- `cargo clippy -p cc-panes -p cc-panes-orchestrator -p cc-panes-core -p cc-panes-daemon -p cc-panes-api -p cc-panes-web -- -D warnings`：干净。`cargo fmt --all --check`：通过。
- `--all-targets --keep-going`，按包跑，按「文件 + 信息」去行号比：与基线逐条相同（cc-panes 11 条、cc-panes-core 30 条、cc-panes-web 2 条，其余 0 条，都是既有的）。
- golden：`git diff 33b3dbcf HEAD -- cc-panes-orchestrator/testdata` 为空；crate 与 src-tauri 的 golden 测试都通过，daemon e2e 逐字节比同一个文件。
- 测试（基线 → 本片，`--list` 按名字比，一个不少）：cc-panes lib 1145 / 4 忽略 → 相同；cc-panes-orchestrator 164 / 1 → 相同；cc-panes-core lib 2840 → 2845（新增 5 个）+ 既知失败 `macos_privacy::spawned_child_inherits_our_responsibility`（两边相同）；core `tests/it` 175 → 175；cc-panes-daemon 191 → 204（新增 13 个）；cc-panes-api 16；cc-panes-web 300。没遇到 flaky（`task_verification` 这次没超时）。
- 生产代码没有新增 `std::thread::spawn`；测试只绑端口 0。以上门禁在第一轮审查的修复之后重跑过，结果如上。

**合入 #274 后的复核（`f9127e56`）**

daemon 208 项通过，含双 worker 阻塞、真实 HTTP、工具目录逐字节比较和正常交接。orchestrator 167 项通过、1 项忽略，API 18 项通过，core 集成 175 项通过。core 单元测试 2845 项通过、8 项忽略。`utils::macos_privacy::tests::spawned_child_inherits_our_responsibility` 在本机仍失败，单跑 #274 同树基线也在同一断言失败。未改动该测试及权限设置。

**拿不准的**
- 偏差 2、3 需要审阅者确认：`check_ssh_machine` 如果确认可以在 daemon 里写 `known_hosts`，挪回只读表即可；heavy-jobs 要透传，得先把 `HeavyJobGateState` 搬出 src-tauri。
- `/api/plan/search` 等只读 REST 在 daemon 上按 `session_id` 反查绑定，查的是 follower：桌面刚写的绑定，要等 follower 追上（S8b-R 的窗口）才看得到。
- 503 正文里挂载点的 `path` 是请求路径（`/acp/anything`），不是挂载前缀；S8b-0 的 middleware 对 `nest_service` 有时拿不到 `MatchedPath`。分类不受影响（按前缀），只是正文字段不统一。
- `DaemonUi` 的事件下行到 control 连接；没有桌面连着时就丢了（U5：不做状态变化通知），这是预期，但还没有端到端验证桌面一侧收到后的表现。

### 8.4e S8b-3a 记录（桌面侧转发执行）

分支 `feat/rb-s8b3a-desktop-forward`，基于 `dev/v0.13.10` @ `33b3dbcf`（#273 S8b-0 已合入）。做的是 S8b-3 的**桌面一半**：桌面能执行 daemon 经 S7 control WS 转发来的「桌面执行」工具（D，36 个）。daemon 一半（`ForwardingDesktopTools`、daemon 的 `AppState`、`DaemonSurfacePolicy`）不在本片，留给 S8b-3b；`cc-panes-daemon/src/orchestrator_host/` 没动。

**怎么接上的**

- **分发器**：src-tauri 新模块 `orchestrator_service/forwarded_tools.rs` 的 `ForwardedToolDispatcher` 实现 S7 的 `UiToolDispatcher`，替换 `UnwiredUiToolDispatcher`。它只是分发器，握手（`uiCall` → `uiAccept` → `uiGo` / `uiCancel`）、执行期限、取消照旧全在 `UiProviderSession` 里，一行没改。所以：
  - daemon 判超时 / 已撤销（`uiCancel`）的调用、接单窗口过了还没 `uiGo` 的调用，根本到不了分发器，**永不执行**；
  - 放行之后的 `uiCancel` 中止在跑的 future、不回结果，**尽力而为**（已经发出的前端事件、已经写下的 Bot 配置收不回）。
- **先查后跑**（§8.4.2「转发的统一规则」）：`forwarded_tool_call(UiCall)`：
  - `uiCall.surface` 是 `Unknown` → 拒绝；
  - crate `host_surface::check_forwarded_call(tool, surface)`：`tool ∉ D` → `NOT_FORWARDABLE: …`；core 面上不存在（`CORE_MCP_TOOLS` 之外）→ `NOT_ON_SURFACE: …`；
  - 拒绝回 `uiResult{error: UI_TOOL_NOT_FORWARDABLE}`（新码，见下），**确定没执行**；拒绝的调用连「UI 提供者 `AppState`」都不构造。
- **同一个函数体**：通过的调用交给 `LocalDesktopTools`，它从 17 个扩到 36 个：
  - 17 个桌面函数体（Bot 3、Mesh 2、浏览器 12）照旧；
  - 19 个函数体在 crate 里的（编辑器 / 布局 5、AI 面板 5、`ccchan_say`、`gh_pr_merge`、`trigger_notification`、共享 MCP 6）走 crate 新增的 `McpToolHandler::run_crate_bodied_desktop_tool(call)`：按名调**同一个** `#[tool]` 方法（不是拆出来的副本），handler 用 `McpToolHandler::for_direct_call(state, surface)` 构造（空路由，不为 131 个工具生成 schema）。集合常量 `CRATE_BODIED_DESKTOP_TOOLS`（19 个）。
  - 本地调用路径不变：桌面 `AllLocal` 下这 19 个照旧在路由里执行，到不了 `LocalDesktopTools`。
- **调用方身份原样**：`uiCall.callerLaunchId` / `callerBotId` 原样进 `UiToolCall`。19 个里有 6 个要 `launchId`（`open_file` 与 AI 面板 5 个），原来直接拿 `extensions: Extensions`；改成 crate 新提取器 `CallerLaunchId(Option<String>)`（与 `caller_launch_id_from_extensions` 等价，不影响参数 schema），函数体里 `resolve_caller_session_id_for(&self.state, &extensions, op)` 换成等价的 `resolve_caller_session_id_for_launch_id(&self.state, caller_launch_id.as_deref(), op)`。这样方法可以不经 rmcp 直接调。
- **结果与本地调用逐字相同**：
  - `Ok(text)` → `uiResult{ok: true, text}`；
  - `Err(text)` → `uiResult{isError: true, text}`（新字段，见下），转发方原样回 `isError`；
  - 参数解析失败是例外：本地调用时 rmcp 回的是 JSON-RPC `invalid_params`，不是 `isError`。转发执行时 `LocalDesktopTools` / `forwarded_params` 产生同一句正文（前缀 `INVALID_PARAMS_PREFIX = "failed to deserialize parameters: "`，与 rmcp 1.3 逐字相同），分发器把它认成 `uiResult{error: UI_TOOL_INVALID_PARAMS}`（新码，确定没执行），由转发方还原成同一个协议错误。
  - 今天 D 的 36 个函数体除参数错之外都回 `Ok`（`String`），所以本地调用 `isError` 恒为假；`isError` 通道是为「正文原样、标志原样」留的。
- **D1「UI 提供者 `AppState`」**：`OrchestratorService::start` 的 31 个参数收成 `OrchestratorStateInputs`（`lib.rs` 的 `orchestrator_state_inputs(app)` 从 Tauri 托管状态取）；`AppState` 的拼装拆成 `assemble_state`（`start()` 与新方法共用，字段与原来逐一相同）。新方法 `ui_provider_state(&inputs)` 只拼 `AppState`：不绑端口、不发 manifest、不装状态机 listener、不起驱动器 / 监督 / 扫描、不 spawn。`pending_queries` / `ai_panels` 等与 `OrchestratorService` 共用同一个 `Arc`，`respond_orchestrator_query` / `record_ai_panel_event` 照常落到它身上。
- **装配与开关**：`lib.rs` setup 里只有 `orchestrator.host != desktop`（与 S7 UI 提供者同一个判断 `desktop_is_host()`）的分支调 `install_forwarded_tool_dispatcher`；`AppState` 由 `ForwardedToolDispatcher::lazy` 在**第一次有调用通过检查时**才构造，之后复用。默认 `desktop` 下：不装分发器、不发 hello（S7 原样），本片代码一行都不跑。

**协议（`cc-panes-api`，全部增量、按能力协商）**

| 项 | 内容 |
|---|---|
| 能力 `ui_tool_forward_v1` | 桌面 hello 声明；daemon welcome 也声明才算协商成功。没声明（S7 的 daemon）时 `UiProviderSession` 放行之后照旧当 `UnwiredUiToolDispatcher`（回 `uiBusy`），与 S7 逐字相同 |
| `uiCall.callerBotId` | 可缺省，`None` 不上线；S7 金样不变 |
| `uiResult.isError` | 可缺省，`false` 不上线。为真时 `ok = false`、`error = UI_TOOL_FAILED`（正文同 `text`）：不认识它的对端照旧当「工具报错」，不会当成功。`UiResult::tool_error`、`UiResult::into_reply() -> UiReply{Text, ToolError, Failed}` 给 daemon 一半用 |
| 码 `UI_TOOL_NOT_FORWARDABLE` | 集合外 / 工具面外；`never_executed`、不可重试 |
| 码 `UI_TOOL_INVALID_PARAMS` | 参数解析失败，正文与 rmcp 相同；`never_executed`、不可重试。转发方应回 `ErrorData::invalid_params(message)` |

daemon 的 `ui_provider.rs` 只给 `UiCall` 字面量补了 `caller_bot_id: None`（加字段的编译要求），转发时填它属于 daemon 一半。

**与 §8.4 规格的偏差**
1. 规格写的拒绝是 `uiResult{error: UI_TOOL_FAILED "NOT_FORWARDABLE"}`。`UI_TOOL_FAILED` 被 S7 归为「可能已执行」，对拒绝来说不对，所以新加 `UI_TOOL_NOT_FORWARDABLE`（确定没执行）；正文仍以 `NOT_FORWARDABLE` / `NOT_ON_SURFACE` 开头。
2. 新加能力 `ui_tool_forward_v1` 与 `UI_TOOL_INVALID_PARAMS`、`isError`：规格没写，但「结果与 `isError` 原样」「调用方 Bot 身份」「参数错与本地相同」都需要协议多带一点东西，按「增量 + 能力门控」加。
3. 规格 D1 说协调器「判定 daemon 当宿主时」构造 `AppState`、装分发器。这里改成：setup 在非 `desktop` 分支装分发器，`AppState` 第一次真有转发调用时才构造。懒构造把代价推到真有调用时，桌面自己当宿主时（daemon 不会转发）永远不构造。control link 每次连上时共享同一个分发器槽，在收到 `uiGo` 时才读取槽里的实现。
4. 19 个 crate 函数体没有「拆出可调用的函数」，而是把 `#[tool]` 方法本身改成 `pub(crate)`（参数类型同）直接按名调，6 个用 `CallerLaunchId` 提取器代替 `Extensions`。这样本地与转发执行的是同一个方法，不会漂移。

**第一轮审查后的修复（P2，桌面启动顺序）**

启动时 control WS 可能在 setup 安装真实分发器前完成连接。原先会话保存的是连接那一刻的分发器，先连上的会话会一直回 `uiBusy`，直到断线重连。现在每个 `TerminalDaemonControlLink` 持有一个 `UiToolDispatcherSlot`，首次连接和重连都共享这个槽。setup 仍在非 `desktop` 分支安装一次，不提前读取 Tauri 托管状态。已协商转发的会话在收到 `uiGo` 时读取分发器，尚未安装时回 `uiBusy`，安装后同一连接立即可用。已回忙的调用不会重放。旧 daemon 仍走 S7 路径。

回归测试 `an_early_connection_picks_up_the_dispatcher_without_reconnecting` 使用 control link 的实际会话构造方法，覆盖安装前放行回忙、接单后到放行前安装成功、重连后复用同一个分发器，检查两次有效调用各执行一次。没有启动原生窗口或真实 WebSocket。

**测试**（全部不绑端口；本地调用经生产 `build_router` + `tower::oneshot`）
- src-tauri `forwarded_tools_tests`（9 个）：
  - `forwarded_calls_match_local_calls_in_every_group`：Bot `get_bot`、Mesh `list_contacts`、浏览器 `browser_list_tabs`，以及 19 个里的 `list_panes`、`list_open_files`（前端往返）、`open_ai_panel`（带 `launchId`，拒绝正文里带着 `L-9`）、`ccchan_say`、`get_shared_mcp_status`、`trigger_notification`：转发执行的正文与 `isError` 与本地 MCP 调用逐字相同，`ccchan_say` 的副作用两边各一次；`AppState` 只构造一次。
  - `forwarded_bad_params_match_the_local_invalid_params_error`：`create_bot`（桌面函数体）与 `ccchan_say`（crate 函数体）的坏参数，本地 `-32602` 的 message 与转发的 `UI_TOOL_INVALID_PARAMS` 正文相同，没执行。
  - `forwarded_call_outside_the_set_is_refused`：`dispatch_task`、`create_task_binding`、`message_tab`、`memory_stats`、不存在的名字、空名字：`UI_TOOL_NOT_FORWARDABLE`，`AppState` 没构造，前端没收到任何事件。
  - `forwarded_call_outside_its_surface_is_refused`：D 里不在 core 面的工具在 core 面上被拒（`NOT_ON_SURFACE`），同一个在 full 面照常执行；`Unknown` 面被拒。
  - `caller_identity_flows_through_unchanged`、`every_desktop_owned_tool_has_exactly_one_body_entry`。
  - `timed_out_or_cancelled_calls_never_execute_with_the_real_dispatcher`（虚拟时钟，真实分发 + 真实 `UiProviderSession`）：`uiCancel{timeout}` / `uiCancel{clientCancelled}` 之后再来 `uiGo`、取消先于调用到达、接单窗口过期后迟到的 `uiGo`：都不执行；放行的调用恰好执行一次，重复 `uiGo` 不再执行，`uiResult` 与本地调用的正文相同。
  - `cancel_after_go_aborts_the_running_call_without_a_result`：`list_panes` 已把查询发给前端（副作用已发生）后 `uiCancel`：中止、不回结果。
  - `ui_provider_state_installs_no_orchestration_side_effects`（D1 守卫，源码层）：`ui_provider_state` / `assemble_state` / `tauri_ui_ports` 的函数体里没有 `spawn`、`install_transition_listeners`、`subscribe`、`bind_fixed_port`、manifest 发布、驱动器、监督、扫描、`build_router`；`lib.rs` 只在非 `desktop` 分支装分发器。规格要的是运行期断言（订阅数为 0、没 spawn），但构造它要 Wry 的 `AppHandle`，`mock_app` 给不出，只能扫源码；运行期能测的部分（拒绝的调用不构造 `AppState`、构造只发生一次）在上面几条里。
- src-tauri `ui_provider_link_tests`：新增 `tool_error_is_returned_verbatim_with_the_is_error_flag`、`real_dispatch_requires_the_forward_capability_in_the_welcome`（只声明握手的 welcome：放行后 `uiBusy`、分发器没被调；换成声明了的 welcome 后才调）。改动的既有用例：测试 welcome 加上新能力；`every_downlink_golden_is_understood_by_the_session` 的金样 welcome 是 S7 形状，断言从「分发 1 次」改为「0 次」（门控生效）；`reconnect_…` 的 welcome 加新能力；`hello_declares_only_implemented_capabilities` 多断言一条。
- src-tauri `host_surface_desktop_tests`：`local_desktop_tools_cover_exactly_the_desktop_hosted_set` → `…_desktop_owned_set`（17 → 36，前端查询由假前端立即应答）；`local_desktop_tool_bodies_never_touch_orchestration_tables` 的扫描清单加 `forwarded_tools.rs`；三个 MCP 测试 helper 改 `pub(super)` 供复用。
- crate `host_surface_tests`：`forwarded_calls_are_checked_against_the_set_and_the_surface`（全量目录逐个）、`crate_bodied_and_desktop_hosted_partition_the_desktop_owned_set`、`forwarded_params_errors_use_the_rmcp_wording`。
- `cc-panes-api`：`tool_error_result_carries_the_raw_body_and_degrades_to_a_failure`、`caller_bot_id_is_optional_on_the_wire`；两个分类测试加上两个新码。

**变异检查**（一次改一处，跑对应用例，然后还原）
原先的 11 个和修复后新增的 M12 均被测试捕获，编译全部通过。

| # | 变异 | 杀死它的测试 |
|---|---|---|
| M1 | 分发器跳过集合 / 工具面检查 | `forwarded_call_outside_the_set_is_refused` |
| M2 | 工具面检查失效（core 面也放行全部 D） | `forwarded_call_outside_its_surface_is_refused` |
| M3 | 会话无视 `ui_tool_forward_v1`，总交给真实分发 | `real_dispatch_requires_the_forward_capability_in_the_welcome` |
| M4 | 工具 `isError` 当成功文本回传 | `tool_error_is_returned_verbatim_with_the_is_error_flag` |
| M5 | 转发时丢掉 `callerBotId` | `caller_identity_flows_through_unchanged` |
| M6 | crate 函数体拿不到 `launchId` | `forwarded_calls_match_local_calls_in_every_group` |
| M7 | 参数错当 `isError` 回 | `forwarded_bad_params_match_the_local_invalid_params_error` |
| M8 | `LocalDesktopTools` 漏一个 crate 函数体（`list_panes`） | `local_desktop_tools_cover_exactly_the_desktop_owned_set` |
| M9 | `uiGo` 之前的 `uiCancel` 不丢掉等放行的调用（S7 保证） | `timed_out_or_cancelled_calls_never_execute_with_the_real_dispatcher` |
| M10 | `ui_provider_state` 装状态机 listener | `ui_provider_state_installs_no_orchestration_side_effects` |
| M11 | `desktop` 模式下也装真实分发 | `ui_provider_state_installs_no_orchestration_side_effects` |
| M12 | 建会话时就取出当时的分发器，忽略之后的安装 | `an_early_connection_picks_up_the_dispatcher_without_reconnecting`（收到 `uiBusy`，应为 `uiResult`） |

**门禁**（`CARGO_TARGET_DIR` 独立；基线在另一个 worktree 里跑 `33b3dbcf`）
- `cargo clippy -p cc-panes -p cc-panes-orchestrator -p cc-panes-core -p cc-panes-daemon -p cc-panes-api -p cc-panes-web -- -D warnings`：干净。`cargo fmt --all --check`：通过。
- `--all-targets --keep-going`，按包跑，按「文件 + 信息」去行号比：与基线逐条相同（cc-panes 10 条、cc-panes-core 21 条、cc-panes-web 2 条，其余 0 条，都是既有的）。
- golden：`cc-panes-orchestrator/testdata/mcp_tool_catalog.golden.json` sha1 `dfe5dbe7…` 与基线相同；control 协议金样（`cc-panes-api` fixtures）没动。
- 测试：cc-panes lib 修复后重跑 1157 通过 / 4 忽略；其余包为修复前结果，cc-panes-orchestrator 167 / 1；cc-panes-core lib 2840 通过 + 既知失败 `macos_privacy::spawned_child_inherits_our_responsibility`（第一次全量跑时 `dsh_service::sync::a_session_whose_lease_is_held_is_left_alone` 在机器高负载下失败过一次，单跑 3 次、全量重跑都通过；core 本片没改）；core `tests/it` 175；cc-panes-daemon 191；cc-panes-api 18；cc-panes-web 300。

**留给 S8b-3b（daemon 一半）的**
1. `ForwardingDesktopTools`：只在 primary 桌面的 hello 声明了 `ui_tool_forward_v1` 时转发（否则回 `DESKTOP_NOT_RUNNING` 或 `DESKTOP_NOT_READY`），welcome 声明它；`UiCallRequest` 加 `caller_bot_id` 并填进 `UiCall`。
2. 结果折法用 `UiResult::into_reply()`：`Text` → 成功；`ToolError` → `isError` 正文原样；`Failed` 里 `UI_TOOL_INVALID_PARAMS` → `ErrorData::invalid_params(message, None)`（与本地 rmcp 相同），其余 → `UiError::tool_error_text(tool)`。
3. 期限用 `forward_deadline(tool, args)`。

**拿不准的**
- 偏差 1 的新码与偏差 3 的「setup 时装、懒构造」需要审阅者拍板。
- `gh_pr_merge` 的确认框弹在桌面主窗口，转发执行时也一样；期限 185 s 仍是规格的估计值，没实测。
- `UiToolDispatcher::dispatch` 在会话持着在途表锁时同步调用；本实现在那里只做纯检查，`AppState` 的构造（取 Tauri 托管状态）放在返回的 future 里，不在锁内。
- 运行期改 `orchestrator.host`（不重启）时：S8a 的协调器本来就只在 setup 时起，本片沿用；从 `desktop` 切到 `auto` 不重启的话，hello 会声明 `ui_tool_forward_v1` 但分发器仍是 `Unwired`，调用方拿到可重试的 `DESKTOP_NOT_READY`，不会误执行。

### 8.4f S8b-3b 记录（daemon 发起转发）

`feat/rb-s8b3b-forward` 接通 §8.4d 的宿主与 §8.4e 的桌面执行端。默认 `host = desktop` 仍在本地路由。选择 `auto` 且 daemon 当选后，38 个只读工具在本地执行，36 个桌面工具经控制连接执行。其余 48 个暂缓工具和 9 个启动工具继续按策略拒绝。

**请求路径**

- 各任期的 `ForwardingDesktopTools` 复用 daemon 的 `OrchestratorControl`。检查工具归属与 Core / Full 可见性，按 `forward_deadline` 确定预算，保留原始参数和 URL 提取的调用方身份。桌面在执行前独立复核。
- `UiProviderRegistry::forward` 在同一把锁内选主、核对能力并入队。只有双方协商了握手与 `ui_tool_forward_v1` 才能执行。无桌面返回 `DESKTOP_NOT_RUNNING`，旧主桌面返回 `DESKTOP_NOT_READY`。不改投其他桌面，不自动重试。
- 保留工具返回值和 `isError` 原文。单独处理 `UI_TOOL_INVALID_PARAMS`，还原 JSON-RPC `-32602`。其他转发错误仍携带 `retryable` 和 `mayHaveExecuted`。
- `POST /api/ccchan/say` 保留 REST 鉴权、限流和参数校验，经同一个异步工具端口转发，避免在任期 worker 上阻塞等待同步 UI 回调。只在桌面交付时截到 240 个字符。无桌面时返回结构化 503，桌面投递失败时沿用 400。

**取消**

复审确认 rmcp 1.3 处理 `notifications/cancelled` 时只取消令牌。旧实现即使接到通知仍会等待接单，真实 HTTP 回归收到的是 `Timeout`。修复后 handler 优先响应令牌，丢弃转发 future。即使 handler 尚未再次调度，`on_accept` 在注册表锁内也会检查令牌，已取消就摘表并通知桌面。放行之后仍然只能尽力取消，不能撤回已发生的 UI 操作。

**验证范围**

- `forwarding_tests.rs` 用真实任期、临时端口、HTTP MCP 和 REST，加生产 control 队列与模拟桌面回执。覆盖全部 36 个工具、跨面拒绝、两种身份、参数错误、旧主桌面、断线恢复及取消后迟到的接单。
- `orchestrator_control_ws_tests.rs` 另用真实 WebSocket 验证握手、身份和错误原文。`ui_provider_handshake_tests.rs` 用虚拟时钟与手动 poll 固定取消时序。
- 未用原生桌面逐项操作浏览器、Bot 或窗口。没有改变用户设置，没有开启写入或启动类工具。

### 8.5 S8b-2、S9、S10、S12 集成记录

#### 运行方式

在设置的「设备与访问」里选择编排宿主，重启应用后生效。现有 daemon 如果早于本版本或启动时没有启用宿主功能，会继续持有原来的终端，桌面负责回退。要使用新能力，须等后台服务正常换代。切勿为了切换宿主而强杀有活跃会话的进程。

#### 工具、Hook 和通知

- 38 个读取、45 个原计划暂缓的工具、9 个启动类工具在 daemon 宿主任期里运行。3 个配置写入（共享 MCP 导入、设置或清除 CLI 启动命令）与原有 36 个桌面工具一起转发。由持有可写设置实例的桌面修改文件，避免旧缓存覆盖桌面设置。共享 MCP 子进程仍由桌面管理，Hub 仅采用桌面确认仍在运行且与配置端口相符的本机条目。
- 任期接收 Hook、更新终端状态、补投报告和指令并运行 worker 监督。PTY 读线程和退出线程查询当前任期的状态机，退出时移除本任期引用。关闭准入后先取消扫描，排空期间保留同步监听，已接纳的 Hook 仍能完成状态回写。GitHub 子命令也检查任期取消信号。
- 桌面通过专用 control 队列接收 Hook，更新重负载命令记录、转录索引及任务队列和 IM 的状态订阅。镜像跳过宿主同步监听，原始 Hook 数据不送入 WebView。
- 桌面在线时通知交主桌面处理。离线时内存最多保留 50 个去重键，桌面恢复后汇总投递一次。自然退出且没有桌面接收时也记入摘要。中途断开的非幂等操作不会自动重放。
- 记忆库路径与 data.db 重合、指向内存或无法持久化时拒绝写入，其他工具保持服务。打开失败时的空库只可读。

#### 无桌面启动与交接

- `launch.rs` 使用当前 daemon 的终端注册表和出生凭证，复用 core 启动管线。启动前、发布及保存凭证时检查任期。正常交接允许已接纳的启动收尾，失去租约或排空到期后不再发布迟到的 PTY。
- 只有持有租约且每个桌面都支持工作流租约时才驱动任务。恢复模式来自取得租约时的交接记录。审批、报告和退出通过同一份绑定服务唤醒工作流。Runner 使用相同的启动期限及回收路径。
- 启动事件进入与 daemon 同寿的内存 outbox，主桌面完成认领、按 sessionId 去重并落位后回执。未收到回执的事件在重新连接、主桌面变化或周期检查时重送。会话退出会移除事件。
- S9 和 S10 必须一同交付。桌面与随附 Web 的绑定、审批和协作写入通过宿主内部接口提交。只有桥身份可以调用该接口。写事务获取 SQLite 写锁后检查 owner 与 epoch。旧任期不能写入，非宿主不得在请求失败后回退成本地写。退出事件在 daemon 进程内跨任期保留到成功处理。独立部署的 Web 保留原有迁移方式。

#### 桥和令牌

S11 的 HTTP 与 WebSocket 转发见文末记录。设置页按当前活动宿主显示状态。令牌由实际宿主轮换，daemon 私有端点还检查任期，桌面与 daemon 在写入 manifest 的文件锁内核对 pid 和 startedAt。新会话读取新令牌，旧会话原有的编排请求会收到 401，桥令牌不随会话令牌轮换。

#### 验收与默认值

按 [隔离验收清单](route-b-acceptance.md) 执行 S13。无桌面工作流测试使用临时 HOME、真实本地 PTY 和模拟 CLI，不调用真实模型。macOS 钥匙串弹窗归属、原生 Windows、WSL 和历史版本组合需要相应环境独立验证。按 Q11，默认值切换留到灰度验收通过后的下一个版本。S14 已按增补范围实施。实际启用方式、交接条件和隔离测试见[后台服务与设备接管](route-b-acceptance.md#后台服务与设备接管)。

### 8.6 合入后独立审查（#274–#281 → #282–#285）

#274–#281 合入后，由另一组 reviewer 逐个 PR 独立审查。dev `be893735` 上六套 Rust 测试和前端测试全过（`macos_privacy::spawned_child_inherits_our_responsibility` 在本机启动方式下必挂，CI 通过），找到的都是测试未覆盖的逻辑问题。修复四个 PR，均经 Codex 复审到 MERGEABLE：

- **#284 交接**：正常交接时，已接纳的工作流启动被 `create_session` 第二次 `gate.enter()` 拒绝，任务判失败、整条工作流失败。现在已接纳的工作用 `enter_admitted()`，交接拒绝变成干净的 `[LAUNCH_FENCED]`，留给恢复重派。daemon 启动即建退出队列（上限 1024、单 drain、逐条退避）。桌面转发工具在闸门关闭后拒绝、计入排空（`message_contact` 拒绝但不计入）。
- **#283 daemon**：`shutdown_if_idle` 计入 ACP、bot、自动化、出站 mesh 跟踪（`HostedWork` 准入票据，与 stopping 同锁）。重负载账本写入在事务内校验租约。共享 MCP 在 daemon 失联时回退本地所有权。远程端点解析放在分离线程上，按 peer 单飞、20 秒超时，跟踪有 65 分钟硬上限。
- **#285 设置**：`update_settings` 从磁盘保留 `orchestrator.background`、宿主模式和 daemon 开关，旧快照不能恢复已撤销授权。config.toml 缺失时受保护字段取默认值。登录自启动错误码透传到前端。ACP 路由的宿主模式在启动时定格。
- **#282 Web**：无桌面 Web 改为显式授权 `orchestrator.background.web`（默认关），通过 `web_companion_v2` 协商；对只认 v1 的旧 daemon 不委托，请它停掉自己的 Web。残留或失效的 manifest 不再传给子进程。归属不明时按 `web-companion.lock` 判断能否本地启停。

**留给后续**：

- 出站 mesh 解析线程只按 peer 有界：follower 连接或凭证库长期卡住，同时又频繁增删、重新配对设备时，线程会累积。
- mesh 状态轮询仍同步读 `devices.json`；`fetch_peer_group` 可达路径仍同步读 record（均为既有问题）。
- 「已回执仍在跟踪」的 mesh 测试依赖 1.2 秒首轮询时机；peer detach 测试用 200ms sleep，不是严格屏障。
- 首次共享 MCP 归属选择仍在 setup 路径上同步执行（daemon 卡住时最多拖 2 秒）。
- 桌面只有一次持有写入者任期的机会：任期因续约失败结束后，旧 fence 留在一次性槽里，直到重启（#277 审查）。
- Windows 卸载只按 `binaries\cc-panes-daemon.exe` 匹配，换代留下的 `.old` daemon 卸载后仍在运行。
- 新旧版本混跑时，旧写入方不加 `device_tokens.json.write-lock`，会丢掉 `paired` 字段（失败方向是关闭）。
- 空间侧栏只显示 `workspaceName` 匹配可见工作空间、且在最近 50 条启动历史里的远程会话，与设备页不一致（#278）。
- `cargo clippy --workspace --all-targets -D warnings` 在 dev 上已有约 70 条存量 lint（测试代码、cc-cli-adapters、cc-wechat-mcp、cc-panes-ctl 等）；CI 只跑不带 `--all-targets` 的版本。

## 9. 已拍板的问题

> 2026-12-14：用户确认 Q1–Q11 全部采用下表「推荐答案」。Q3 仍以 macOS 实测为前提，实测出现记在 daemon/CLI 名下的钥匙串弹窗就按表中方案 fail-closed。本文的 Codex 审阅意见将以后续 PR 修订。

| # | 问题 | 推荐答案 | 理由 |
|---|---|---|---|
| Q1 | 编排宿主放在 PTY daemon **同一进程**，还是同一二进制的**独立进程**（`--role orchestrator`，经 `TerminalDaemonClient` 访问 PTY）？ | **同一进程**（按已定决策）。同时做两件事：编排跑在独立的 tokio runtime 里（同桌面今天的 2 worker，`OS/lifecycle.rs:569`），并采用 Q4 的「协议更新者当宿主」规则 | 同进程时，launch outbox 和 PTY 寿命一致（§6.3），PTY 退出回写可靠（§6.4），不必再造一条 daemon→编排的可靠事件通道（control 广播会丢，`ws_emitter.rs:405–417`）。代价是编排的 panic 会波及 PTY，编排升级被会话寿命冻结（§3.7）。如果灰度期出现编排导致的崩溃，再拆进程 |
| Q2 | Claude 目录信任写入放在 daemon 里做吗？（docs/121 §4.5 W4「待确认」） | **做**。daemon 调用 core 的 `claude_trust_service`，读同一个设置开关，只对 local runtime 生效；WSL daemon 不做 | 核心逻辑已在 core；与 CLI 共用目录锁，持锁后重读（`claude_trust_service.rs:7–10`、`:98–115`）；跳过它会让无桌面启动的 Claude 卡在信任弹窗上 |
| Q3 | 无桌面时，daemon 自己读钥匙串（供应商密钥、SSH 密码）可以吗？macOS 的授权弹窗记在谁名下？ | **允许**（今天 web 直连 daemon 时已经是这样，`main.rs:338–343`），但要在 macOS 实测。实测如果出现记在 daemon / CLI 名下的弹窗，就把托管供应商和 SSH 密码类启动在无桌面时 fail-closed，报 `DESKTOP_REQUIRED_FOR_SECRETS` | TCC 归属依赖 daemon 由 app 直接 spawn（`terminal_daemon_lifecycle.rs:297–300`），而且会漂移（`:160–185`）。钥匙串弹窗不能在后台无人值守时出现 |
| Q4 | 新桌面和新 daemon 都有资格时，谁当宿主？ | **协议号更高的一方当宿主，相同时 daemon 当宿主** | 缓解编排升级被冻结的问题（§3.7）。代价是桌面退出时会多一次交接 |
| Q5 | 无桌面时，`trigger_notification` 和状态跃迁通知怎么办？ | daemon 在内存里按 dedupeKey 保留最近 N 条（推荐 50），桌面上线后在快照里汇总投递；IM 推送等 S14 移植 Bot 之后再做 | 通知本来就是给人看的。丢了会漏掉审批提醒；全量补投又会刷屏 |
| Q6 | 无桌面时 `open_terminal_tab` 的语义？（它是 (c)，既建会话也开标签） | **照常建会话 + 进 outbox**，返回值里标注 `tabPending: true` | 和 `dispatch_task` 一致，桌面上线后成为标签 |
| Q7 | 桥子路由和 heavy-jobs 怎么转发？ | 桌面私有 loopback 监听 + daemon 反向代理（§4.6）；UI 工具走 control WS 的 RPC | `/acp` 有 WS 推流，在 control WS 上隧道化代价高；HTTP 反代天然支持超时和取消 |
| Q8 | `McpToolHandler` 等放在哪个 crate？ | 新建 **`cc-panes-orchestrator`**（依赖 core、rmcp、axum，不依赖 tauri）；cc-panes-api 只放路由常量、DTO 和 control 协议类型 | rmcp 目前只在 src-tauri（`src-tauri/Cargo.toml:73`），core 不应该引入 MCP 服务端框架；桌面回退当宿主时也要链接同一份代码 |
| Q9 | cc-panes-web 今天自己跑迁移，还直接写 `task_bindings`，怎么处理？ | 改用 follower 打开（S2b），binding 写入代理到宿主（S10） | 让「迁移只在桌面」「写者独占」真正成立 |
| Q10 | 共享 MCP server 进程归谁？ | 短期**仍归桌面**：6 个生命周期工具在 daemon 宿主上按 (b) 转发给桌面执行，无桌面时返回 `DESKTOP_NOT_RUNNING`。是否移到 daemon，等 S14 单独决定 | 今天 daemon 的 running map 恒为空，依赖桌面推送 URL（`server.rs:1881–1883`）；两个进程同时管同一组 server 会争端口 |
| Q11 | 默认值和灰度节奏？ | 第一个版本带上能力，默认 `desktop`；在 dev 数据目录上灰度通过（S13 清单）后的下一个版本切到 `auto`；桌面宿主回退路径至少保留到支持窗口内的最老 daemon 都退役 | 参照 docs/61 的灰度纪律；daemon 跨版本存活是常态（CLAUDE.md:345） |

---

## 10. 风险与禁止事项

**不要做：**
- 不要把编排监听合并进 daemon 私有 API 监听，也不要让编排 token 获得 daemon API 的权限（§3.2 第 1 条）。
- 不要让 daemon 跑迁移；不要在 WSL daemon 或 drvfs 上打开 data.db；不要让 WSL daemon 当宿主（§3.8、§5.3、§5.4）。
- 不要在没有租约和 fencing 的情况下，让两个进程同时驱动或同时写编排表（docs/121 §5 原有禁令，本文扩展到 `task_bindings`）。
- 交接时**不要先放端口、后排空在途启动**（§3.3 第 6 条）。
- 不要把端口 bind 当作互斥锁（§3.6）。
- 不要在 `tools/list` 里隐藏 (b) 工具，不要改工具 schema、REST 路径和事件名（golden、P0.3、P0.4 契约）。
- 不要用 control 的广播通道承载 `uiCall`，它满了会丢（§4.2）；不要用 `WsEmitter::emit` 发编排事件，没有 sessionId 的会被吞掉（§4.4）。
- 不要按 daemon 自身的 `cfg!(debug_assertions)` 决定端口和数据目录（§3.2 第 2 条）。
- 兼容窗口内不要删除桌面宿主路径（§7）。
- 不要在仍有 N daemon 宿主运行时把桌面降级到 V50。降级前先关掉 daemon 宿主（开关设为 `desktop`，或者在没有会话时停掉 daemon），见 §7 #8 / #9。
- 不要假设 daemon 已经换代。验证 daemon 侧的修复前，先确认 manifest 的 `startedAt`（CLAUDE.md:345）。

**主要风险：**
1. **升级冻结**：编排代码随 PTY daemon 的寿命存活（§3.7）。缓解：Q4、`inflightLaunches` 换代守卫、桌面回退。
2. **崩溃半径**：同进程时，编排的 panic 会波及全部 PTY（Q1）。缓解：编排用独立 runtime，工具边界做 panic 隔离，灰度期监控。
3. **混合写者**：旧桌面、web、关了 daemon 模式的旧桌面（§7 #8）。缓解：S3、S10、让出协议，再加上文档化的禁止操作。
4. **交接期间的瞬时损失**：MCP 会话需要重新 initialize，hook 丢失，进程内队列丢失（§3.3 末尾）。这和今天桌面重启时一样，不额外承诺。
5. **旧桌面停在 Failed**：排空超过旧桌面约 15 秒的重试窗口时出现（§3.4），需要重启旧桌面。
6. **Windows 绑定语义未验证**：通配地址和具体地址同端口的组合要实测（§3.6）。
7. **钥匙串和 TCC**：无桌面读钥匙串的行为在 macOS 上未验证（Q3）。
8. **daemon 建的会话被采纳**：§6.3 的三个验证项目前没有证据证明成立，S9 必须先补测试。

### 实施最关键的文件
- `cc-panes-daemon/src/main.rs`、`cc-panes-daemon/src/server.rs`、`cc-panes-daemon/src/ws_emitter.rs`
- `src-tauri/src/services/terminal_daemon_lifecycle.rs`、`src-tauri/src/services/terminal_daemon_control_link.rs`
- `src-tauri/src/services/orchestrator_service/lifecycle.rs`、`OS/ports.rs`、`OS/session_ports.rs`、`OS/transport/router.rs`
- `src-tauri/src/services/terminal_backend_state.rs`
- `cc-panes-core/src/utils/orchestrator_manifest.rs`、`cc-panes-core/src/utils/orchestrator_manifest_lifecycle.rs`
- `cc-panes-core/src/repository/db.rs`、`cc-panes-core/src/services/workflow_service.rs`、`cc-panes-core/src/services/task_binding_service.rs`

---

## S2 记录

分支 `feat/rb-s2-follower`，基于 `dev/v0.13.10` @ `7770d81f`，途中 `git merge --no-ff` 并入 S5（`374cdd09`）、S6 第一片（`c641013f`）以及 S7、S1、S3（`08a2dc67`）、S6b（`48c34e62`）。本步不加迁移，不改 daemon（daemon 接入是 S8），只提供 S8 要用的 core API。

**范围（Codex 第二、三轮后重定）**：S2 只交付 core 的 follower API；spec 保存的修复也已撤出本分支，记为独立 bug（见「spec 保存：独立 bug，已修」）。原计划的 S2b（cc-panes-web 改用 follower 打开 data.db）**推迟到 S10**，见下方「S2b 推迟到 S10」。web 的代码已用一个 revert 式提交（`f77aa876`）恢复到与 `origin/dev/v0.13.10` 完全相同；桌面无条件给随附 web 设 `CCPANES_WEB_COMPANION=1` 这一处保留（Codex 已确认无害，web 目前不读它，S10 用它区分随附和独立部署）。

### S2：`Database::open_follower`

代码在 `cc-panes-core/src/repository/`：

- `db_follower.rs`：打开、窗口判定、drvfs、`refresh_follower`。它是 `db.rs` 的子模块，可以直接访问 `Database` 的私有字段和 `MIGRATIONS`，不用放宽可见性。
- `db_follower_conn.rs`：只读 / 读写两种连接的打开方式。
- `db_follower_write.rs`：唯一的写入口 `Database::follower_write_tx`、只读入口 `Database::follower_read`、清理守卫。
- `db_follower_handle.rs`：交给回调的受限句柄 `FollowerTx` / `FollowerReader`，以及重入登记。
- `db_follower_sql.rs`：受限句柄的 SQL 闸门（词法扫描）。
- 测试：`db_follower_tests.rs`（窗口、drvfs、错误码）、`db_follower_io_tests.rs`（写入边界、文件字节、并发升级）、`db_follower_guard_tests.rs`（第三轮：裸连接、panic、重入、事务提前结束、空主库、清理失败）。

**入口**：

- `Database::open_follower(path, window)`：库旧于窗口时报错，平台自动探测；
- `Database::open_follower_with(path, FollowerOptions { window, when_older, platform })`：完整版；
- `Database::follower_write_tx(|tx: &FollowerTx| ...)`：follower 的**唯一**写入口（见下）；
- `Database::follower_read(|r: &FollowerReader| ...)`：follower 的只读访问；
- `Database::refresh_follower()`：重查版本，在只读 / 读写句柄之间切换；
- `Database::follower_status()`、`Database::read_schema_version()`。
- **follower 的 `Database::connection()` 一律返回 `DB_FOLLOWER_RAW_CONNECTION`**（第三轮第 1 条）。桌面（非 follower）的 `connection()` 不变。这意味着现有仓储（`SpecRepository` 等，内部都调 `connection()`）不能直接挂在 follower 上；S8 需要的读写要写成 `follower_read` / `follower_write_tx` 的回调。

**窗口判定**（`SchemaPosition::classify`，两端都闭）：

- 低于下限：默认返回 `FollowerOpenError::SchemaTooOld { found, window }`；调用方传 `WhenOlder::ReadOnly` 时改为只读打开，原因 `SchemaOlder`。
- 高于上限：只读打开，原因 `SchemaNewer`。这是任务要求的「受限模式」。§5.4 原文写的是返回 `SchemaOutOfWindow`，这里改成只读打开，并把位置放进 `FollowerDatabase::position()`。S8 看到 `Newer` 就不当宿主，按 §3.3 让出，结论和原文一致，只是 daemon 还能读。
- 窗口内：读写打开。**不改 `journal_mode`**：库必须已经是 WAL，否则返回 `NotWal`。理由：§5.4 只要求连接参数与 `Database::new` 一致，WAL 正是桌面的 `Database::new` 设的；一个非 WAL 的 data.db 说明桌面从没正常打开过它，follower 不该替它写这一笔。连接级参数与 `Database::new` 相同：`synchronous=NORMAL`、`busy_timeout=5000`、外键。

**只读原因** `ReadOnlyReason`：`SchemaOlder`、`SchemaNewer`、`NotWal`（refresh 时库已进窗口但不是 WAL）、`FileNotWritable`（SQLite 静默给了只读句柄）、`VerificationFailed`（最近一次重查失败）。

**drvfs**（`HostPlatform`）：

- `under_wsl` 时，下面两类路径在打开文件之前直接返回 `OnDrvfs`：
  - `/mnt/<单个字母>[/…]`；
  - `/proc/mounts` 里类型为 `drvfs`，或 `9p` 加 `aname=drvfs` 的挂载点（覆盖 `wsl.conf` 改过 automount root 的情况）。
- 字面判断之后，还按解析符号链接后的真实路径再判一次。
- 非 WSL 平台恒不拒绝。`HostPlatform::detect()` 读 `/proc/sys/kernel/osrelease` 和 `/proc/mounts`，判断方式与 daemon 的 `running_under_wsl` 相同。测试直接构造 `HostPlatform`，macOS 上也能测。

**错误**：

- `FollowerOpenError`：`InvalidWindow`、`OnDrvfs`、`Missing`、`EmptyMainFile`、`SchemaTooOld`、`NotWal`、`Sqlite`，错误码依次是 `DB_FOLLOWER_INVALID_WINDOW`、`DB_FOLLOWER_ON_DRVFS`、`DB_FOLLOWER_MISSING`、`DB_FOLLOWER_EMPTY_MAIN`、`DB_SCHEMA_TOO_OLD`、`DB_FOLLOWER_NOT_WAL`、`DB_FOLLOWER_OPEN_FAILED`，参数里带 `found`、`min`、`max`、`path`。
- `FollowerWriteError`（第三轮第 6 条：原注释说「只有 `Writer` 表示回调执行过」是错的，`Sqlite` 也可能发生在回调之后，甚至提交之后。现在拆开，契约写在类型注释的表里，另有 `committed()`）：

| 变体 | 错误码 | 回调执行了吗 | 提交了吗 |
|---|---|---|---|
| `NotFollower` | `DB_FOLLOWER_NOT_FOLLOWER` | 否 | 否 |
| `Reentrant` | `DB_FOLLOWER_REENTRANT` | 否 | 否 |
| `Poisoned` | `DB_FOLLOWER_POISONED` | 否 | 否 |
| `NotWritable { access }` | `DB_FOLLOWER_READ_ONLY` | 否 | 否 |
| `OutOfWindow { found, window }` | `DB_SCHEMA_OUT_OF_WINDOW`（带 `found`、`min`、`max`） | 否 | 否 |
| `Begin` | `DB_FOLLOWER_WRITE_FAILED` | 否 | 否 |
| `Writer(AppError)` | 回调错误自己的码；没有码时为 `DB_FOLLOWER_WRITE_FAILED`。`code()` 与转换成 `AppError` 后的码一致（第四轮：原来 `code()` 恒为 `DB_FOLLOWER_WRITE_FAILED`，转换后却保留回调的码；无码的回调错误转换后现在带上 `DB_FOLLOWER_WRITE_FAILED`） | 是 | 否（已回滚） |
| `TransactionEnded` | `DB_FOLLOWER_TX_ENDED` | 是 | 否（已回滚） |
| `CommitFailed` | `DB_FOLLOWER_WRITE_FAILED` | 是 | 否（已尝试回滚） |
| `CommittedButCleanupFailed` | `DB_FOLLOWER_CLEANUP_FAILED` | 是 | **是** |

- 受限句柄拒绝语句时，句柄方法返回 `AppError` `DB_FOLLOWER_SQL_REJECTED`；事务已被提前结束后返回 `DB_FOLLOWER_TX_ENDED`；在同一句柄上嵌套执行语句返回 `DB_FOLLOWER_REENTRANT`。

**窗口常量**：

- `LATEST_SCHEMA_VERSION = MIGRATIONS[MIGRATIONS.len() - 1].version`：编译期常量，并入 S1 后是 **53**，新增迁移时自动前进。
- `DAEMON_FOLLOWER_MIN_SCHEMA_VERSION = 53`：S1 的租约迁移 V53（`orchestration_leases`，§5.2）。daemon 当宿主必须先拿租约，没有这张表就不能当宿主；V51 的 claim 世代 CAS（docs/121 3.1b）随之包含在内。S2 最初取 51（租约迁移还没落地），并入 S1（#256）后按计划只改这一行提到 53。
- `daemon_follower_window()` = `53..=LATEST_SCHEMA_VERSION`，现在是 `53..=53`。
- 编译期断言 `DAEMON_FOLLOWER_MIN_SCHEMA_VERSION <= LATEST_SCHEMA_VERSION`。
- **版本号**：§5.2 原文写的是「V51 最新，租约是 V52」，实际 V52 被 workbench 表占用，租约落在 V53。窗口相关的测试里显式写 `51..=52` 的（「打开之后才建的表」复现、真实旧库不补迁移）用的是自带窗口，不依赖这个常量。

### follower 现在确切保证什么

**不迁移、不建库**：不调 `run_migrations`，不建 `schema_migrations`（版本用 `read_schema_version` 读，表不存在时为 0）；打开不带 `SQLITE_OPEN_CREATE`，库不存在返回 `Missing`。

**空主库**（第三轮第 5 条）：主库文件 0 字节、旁边 `-wal` 非空时，SQLite 读第一页 schema 就会删掉这个 WAL，只读连接也一样。follower 在探测之前检查文件长度，0 字节直接返回 `EmptyMainFile`，WAL 原样留给桌面恢复。

**文件字节**：

- 版本和 `journal_mode` 用 `SQLITE_OPEN_READ_ONLY` 连接探测；窗口外留用这条只读连接。
- **所有** follower 连接都设 `SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE`：关闭时不 checkpoint、不删 `-wal`，即使它是最后一条连接（Codex 第二轮第 5 条）。
- 因此：只读 follower 和读写 follower **打开再关闭**（期间不写）都不改主库文件，也不改已存在的 `-wal`。测试覆盖「WAL 里有未 checkpoint 的帧、没有任何别的连接」的崩溃现场副本：只读窗口两种、读写窗口一种，关闭后主库和 `-wal` 逐字节相同。
- `-wal` 原本不存在时，WAL 读者最多建出一个**空**的 `-wal`；`-shm` 是 wal-index（共享内存，不是库内容），读者靠它取读锁，可能被创建或改写。
- 不改 `journal_mode`（见上，非 WAL 返回 `NotWal` 或在 refresh 时保持只读）。

**写入边界**（Codex 第二轮第 3 条、第三轮第 1–4 条）：

- **唯一的写入口是 `Database::follower_write_tx(|tx| ...)`。follower 的每个写者（S8 的 daemon）都必须用它写库。**它：
  1. 同一线程重入、连接锁中毒、缓存状态不是 `ReadWrite` → 对应错误，不碰库；
  2. 临时关 `query_only`，`BEGIN IMMEDIATE` 拿写锁——桌面的迁移也要写锁，插不进来；
  3. 在事务内重读 `MAX(schema_migrations.version)`：不在窗口内 → 回滚、状态降为 `ReadOnly(SchemaOlder|SchemaNewer)`、返回 `OutOfWindow`，回调不执行；
  4. 回调拿到 `&FollowerTx`；回调返回后若事务已被提前结束 → `TransactionEnded`（并标 `VerificationFailed`）；回调 `Err` → 回滚、`Writer`；`Ok` → `COMMIT`；
  5. 恢复 `query_only = ON`。提交后恢复失败 → `CommittedButCleanupFailed`；其他路径上恢复失败 → 返回原错误，状态同样标 `VerificationFailed`。
- **没有裸连接**（第三轮第 1 条）：原来 `connection()` 直接交出 `MutexGuard<Connection>`，调用方关掉 `query_only` 就能绕过窗口检查直接写。现在 follower 的 `connection()` 返回错误，桌面调用方不受影响。`query_only` 只剩第二道保险。注意：**SQLite 在 `query_only` 下仍然允许 checkpoint**（`PRAGMA wal_checkpoint`），所以受限句柄拒绝一切 PRAGMA。
- **受限句柄**（第三轮第 4 条）：`FollowerTx` / `FollowerReader` 不解引用成 `Connection`，只暴露单条语句的 `execute` / `query_row` / `query_row_optional` / `query_rows`（`FollowerTx` 另有 `last_insert_rowid`）。每条 SQL 先过 `db_follower_sql` 的闸门：
  - 首关键字白名单：读句柄 `SELECT` / `WITH` / `VALUES`，并要求 `sqlite3_stmt_readonly`（挡住 `WITH … DELETE`）；写句柄另加 `INSERT` / `REPLACE` / `UPDATE` / `DELETE`。PRAGMA、ATTACH / DETACH、BEGIN / COMMIT / ROLLBACK / SAVEPOINT、DDL、VACUUM 都被拒；
  - 只允许一条语句（rusqlite 0.32 未开 `extra_check` 时会静默忽略第二条，所以自己检查）；
  - 拒绝 `OR ROLLBACK`（会结束外层事务）和 `OR FAIL`（会留下半条语句的效果）；
  - 词法扫描跳过注释、字符串和带引号的标识符，字符串里的关键字不算。它不是解析器，真正兜底的是下一条。
- **事务被提前结束**（第三轮第 4 条）：Codex 的复现是 `INSERT OR ROLLBACK` 撞主键结束了事务，回退的 `UPDATE` 随后在自动提交下写进库、绕过窗口检查。现在 `OR ROLLBACK` 直接被拒；对闸门挡不住的情况（例如 schema 里带 `RAISE(ROLLBACK)` 的触发器），写句柄在**每条语句之后**检查 `is_autocommit()`：一旦事务已结束，句柄作废，之后的语句一律返回 `DB_FOLLOWER_TX_ENDED`，不会在自动提交下执行；回调返回后 `follower_write_tx` 报 `TransactionEnded` 并把 follower 标为 `VerificationFailed`。结束前的写入随那次回滚撤销。
- **panic 安全**（第三轮第 2 条）：清理放在 `WriteScope` 的 `Drop` 里，回调 panic 展开时同样执行：回滚未结束的事务、恢复 `query_only`、把 follower 标为 `VerificationFailed`。回滚报错，或回滚后事务仍未结束（`!is_autocommit`），同样标 `VerificationFailed`（第四轮）。之后连接锁处于中毒状态：`follower_write_tx` / `follower_read` / `read_schema_version` / `refresh_follower` 都返回 `Poisoned`（`DB_FOLLOWER_POISONED`），并在缓存里标 `VerificationFailed`——即使中毒不是经 `follower_write_tx` 造成的。中毒不清除：写者 panic 过的 follower 要重新打开。
- **句柄内的重入**（第四轮）：rusqlite 在语句操作**里面**才转换参数（`ToSql`）、调用行映射闭包，这两处的用户代码能在外层检查之后、SQLite 执行之前，用同一个 `FollowerTx` / `FollowerReader` 再跑语句。上面的线程局部登记表只管 `Database` 的入口，管不到句柄上的嵌套。现在每个句柄同一时刻只允许一个语句操作（`busy` 标志 + 随 `Drop` 复位的守卫，panic 展开时也复位），嵌套调用返回 `DB_FOLLOWER_REENTRANT`、不执行。
- **重入**（第三轮第 3 条）：回调运行时持有连接锁，回调里再调同一个 follower 的 `follower_write_tx` / `follower_read` / `refresh_follower` / `read_schema_version` 原本会自锁死。现在用线程局部登记表（按 `Database` 地址）检出，返回 `Reentrant`（`DB_FOLLOWER_REENTRANT`）；登记在离开作用域（含 panic 展开）时清掉。
- 第一轮的 TEMP 触发器（打开时给每张表装 `BEFORE INSERT/UPDATE/DELETE`）**已去掉**：它们只覆盖打开时已有的表，Codex 用 V52 的 workbench 表复现了漏洞；而且每行都查一次 `MAX(version)`，Codex 测到批量删除明显变慢。
- 不在 core 范围内的：回调里写文件、杀进程等非 DB 副作用，事务回滚不了，由调用方保证「先 DB 后外部效果」或可补偿（S8 / S10 的事）。

**句柄的真实权限**（Codex 第二轮第 8 条）：打开后、refresh 升级后都核对 `is_readonly(Main)`。主库文件不可写时 SQLite 会**静默**给只读句柄，此时报 `ReadOnly(FileNotWritable)` 而不是读写。

**refresh**（Codex 第二轮第 6 条）：

- `refresh_follower()` 重读版本并按**句柄的实际状态**切换：旧库被迁进窗口 → 换读写句柄（要求 WAL，否则 `ReadOnly(NotWal)`）；迁出窗口 → 换只读句柄。
- 失败时**不**沿用旧状态：状态改成 `ReadOnly(VerificationFailed)` 并返回错误，调用方必须按不可写处理；`follower_write_tx` 也会因此拒绝写入，直到下一次 refresh 成功。连接锁中毒时 refresh 同样标 `VerificationFailed` 并返回 `Poisoned`（见上）。
- refresh 成功前一律重新设 `query_only = ON` 并读回核对（第四轮）：`CommittedButCleanupFailed` 之后留着的句柄可能还是 `query_only = OFF`，原来成功的 refresh 会照样报读写。
- refresh 只为让状态及时；真正的窗口检查在 `follower_write_tx` 的事务里，不依赖轮询。

### S2b 推迟到 S10

> 后续：S2b 的随附部分已在 `feat/rb-s2b-web-follower` 落地，见 §8.2「S2b 记录」；下面是推迟时的原文。

Codex 第二轮结论：web 有 338 条路由，文件系统副作用和 DB 副作用混在一起（spec 文件、runner 杀进程、带强制 provenance 的会话创建 / 接管），本步做不到原子。S10 里 web 的编排写入按 Q9 本来就要走宿主，届时一起做。

已撤掉的 web 部分（`f77aa876`，revert 式提交，撤销 `67004f16`、`32cb4a8d`、`90db4958`、`aacbb8bc` 里 web 的改动）：`--db-mode` / `CCPANES_WEB_DB_MODE`、随附时自动用 follower、`schema_guard` 路由守卫和 `503 SCHEMA_READ_ONLY`、`/api/health` 的 schema 字段、后台任务等待可写、记忆库别名检查。

**留给 S10 的起点**：

- **Codex 路由审计**：第一轮的守卫覆盖了 60 条依赖 data.db 的写路由，漏了 2 条：`POST /api/sessions` 和会话 adopt。按前缀登记写路由（`DB_BACKED_WRITE_PREFIXES`）这种做法天然会漏，S10 应改成 **deny-by-default**：只读时除显式放行的读路由外一律拒绝，新路由默认受限。Codex 的原话还要求：不要一刀切禁掉所有 POST；用精确的「方法 + 路径」分类取代对 `/query` 结尾的全局豁免（`POST /api/todos/query`、`POST /api/task-bindings/query` 是合法的查询）；加一个穷举所有路由的策略测试。审计口径：338 条路由声明、341 个方法注册。
- **半截副作用**（Codex 第二轮 #1、#2、#4、#10）：原文见文末「附录：Codex S2 第二轮审阅原文」，下面是要点：
  - #1 `POST /api/sessions`：daemon 支持 claims 时，建 PTY 之后还要强制写 provenance（可能还有首个 observation）；库只读时写入失败，web 再杀掉新建的会话（或释放复用的会话）并返回 500，进程在清理前已经跑起来了。要在 spawn 之前判断持久化能否成功。
  - #2 会话接管（`POST /api/sessions/{id}/adopt`）：先拿 daemon claim，再执行 `transfer_observation_owner()` 的 UPDATE；强制接管顶掉别的 owner 后持久化失败，web 释放新拿的 claim、返回 500，但不恢复被顶掉的 owner。要在拿 claim 之前拦住。
  - #4 预检挡不住并发迁移：中间件查完版本就放掉连接锁再跑 handler；桌面在中间迁到 V53 时，spec 删除先删了文件、再被拒绝删库记录（文件没了、记录还在）；归档先 rename 文件，文件名更新的错误还被忽略；`runner_service.rs` 先杀进程再记录退出。要用受检写事务加可逆的暂存或补偿。
  - #10 后台写者只在启动时等可写：之后降级不会暂停它们；用量统计的 `flush_pending()` 先 `mem::take` 掉累积的增量再写库，写失败这些增量就丢了。要在每个写周期前重查权限，写失败时保留增量。
  - S10 的处理方向：web 的编排写入改由宿主代理（Q9）；剩下的本地写入统一「先 DB（经 `follower_write_tx`）后外部效果」，外部效果失败时补偿，或者给出可重放的记录。
- **记忆库指向 data.db**（第一轮第 6 条）：随 S2b 一起撤掉。它保护的是「follower 不写 data.db」这条不变量，只在 follower 模式下成立；migrate 模式下 web 本来就写 data.db。S10 恢复 follower 模式时要带回来（实现见 `aacbb8bc` 的 `db_open::open_memory_service`：Unix 上比 (dev, inode)，否则 canonicalize）。
- **桌面侧已就绪**：`CCPANES_WEB_COMPANION=1` 无条件设置（`web_access_lifecycle.rs::configure_companion_command`），不依赖 daemon manifest；S10 的 web 用它区分随附和独立部署，不能用 `CCPANES_APP_INSTANCE_ID`（只在 manifest 存在时才设）。
- 第一轮 S2b 里仍然成立、S10 可以直接沿用的结论：独立部署（Dockerfile、`--headless` 远程）没有桌面替它迁移，不能一律用 follower；随附标记要在 tokio runtime 起来之前从 web 自身环境里删掉，避免传给它拉起的终端会话；drvfs 上 migrate 模式只告警不拒绝（WSL web 读 Windows 桌面数据目录是现有用法）。

### spec 保存：独立 bug，已修

与 follower 无关，第三轮决定从本分支撤出（`0c3b34ab` 把 `spec_service.rs`、`spec_repo.rs` 恢复到 `origin/dev`，删掉 `spec_service_save_tests.rs`），单独修。

- **bug**：`SpecService::save_spec_content` 先 `std::fs::write` 覆盖 spec 文件，再 `let _ = self.spec_repo.update(...)` 吞掉元数据更新的错误。库写不进去（只读、锁超时）时照样返回成功；文件是原地截断重写，写到一半失败会留下残缺文件。
- **本分支试过的修法**（`2c24819e`，已撤）：`SpecRepository::touch_then(id, before_commit)` 在一个事务里 `UPDATE specs SET updated_at`，影响行数为 0 返回 `Ok(false)`，`before_commit` 里用 `utils::atomic_file::write_atomic_preserving_mode` 写文件，成功后才 `COMMIT`。
- **Codex 指出、修 bug 时要一起处理的问题**，都在 `utils::atomic_file` 这个共用助手里：
  - 父目录不存在时会**重建**它（`create_dir_all`）：spec 目录被删掉后保存会悄悄把它建回来，而不是报错；
  - 目标是符号链接时，rename 会**替换链接本身**，而不是写进链接指向的文件；
  - 临时文件名是「原文件名 + `.tmp-<pid>-<纳秒>`」，长 slug 的 spec 文件名加上后缀会超过 255 字节的文件名上限，保存直接失败。
- **已修**（分支 `fix/spec-atomic-save`，基于 `origin/dev/v0.13.10` 的 `1371e7a8`）：
  - `SpecRepository::touch_then(id, before_commit)`：一个事务里 `UPDATE specs SET updated_at`；0 行返回 `Ok(false)`（服务层报 `SPEC_NOT_FOUND`）；`UPDATE` 失败直接返回错误、不碰文件；在事务里读出这一行交给 `before_commit`（文件位置按这份数据算），钩子成功后才 `COMMIT`，失败回滚。
  - 写文件不再用 `write_atomic_preserving_mode`，改用新的 `utils::atomic_file::replace_user_file_atomic`（`write_atomic` / `write_atomic_preserving_mode` 原样保留，别的调用方不受影响），三个问题逐条处理：父目录不存在就报错、不建；目标是符号链接时 `canonicalize` 后在真实文件旁暂存并 rename，链接保留，解析失败（悬空、循环）报错；暂存名固定为 17 字节的 `.ccp-<8 位十六进制>.tmp`，`create_new` 撞名时换名重试、不碰已有文件。另外：沿用原权限（新文件按 umask，和 `fs::write` 一样），任何一步失败都删掉暂存文件。
  - Codex 复审（NOT MERGEABLE）后补的：暂存前检查解析后的目标——已存在就必须是普通文件（FIFO、socket、目录、设备直接或经链接都报错，不拿普通文件顶掉），并以写方式（不截断、不创建）试开一次，打不开就报错，所以 0444 的 spec 和原来 `fs::write` 一样存不进去（暂存 + rename 只要目录可写，不检查会绕过只读）；查目标时除 NotFound 以外的元数据错误一律上报（原来会被当成普通路径、丢掉权限）。
  - Codex 第二轮复审：先 stat 再 open 有竞争窗口——其间目标被换成 FIFO（或指向 FIFO 的链接），阻塞的写打开会一直等读者，而此时持有 SQLite 事务和库连接锁。Unix 上改为直接以 `O_NONBLOCK | O_NOFOLLOW` 写打开，再用**打开的句柄**的元数据确认是普通文件（无读者的 FIFO 立即 `ENXIO`，有读者时被句柄检查拒绝，换进来的链接 `ELOOP`），不是就报错、什么都不写；非 Unix 保持原样。
  - **与 `fs::write` 的有意差异**：悬空符号链接即使链接目标的父目录存在也报错（`fs::write` 会顺着链接新建目标文件）；rename 换 inode，硬链接会分开、属主变成当前用户。
  - 顺序：刷新 `updated_at` → 暂存 + fsync + rename → `COMMIT`。**剩下的窗口**：rename 已完成而 `COMMIT` 失败——文件是新内容、`updated_at` 没前进，调用方收到错误。文件系统和 SQLite 没有共同的提交点，这一步合不掉；`touch_then` 和 `save_spec_content` 的注释里都写明了。
  - 测试：`cc-panes-core/src/services/spec_service_save_tests.rs`（原 bug 两条：库写不进去时报错且文件不动、整体替换而非原地截断；另有行不存在、写文件失败回滚且无暂存残留、项目被移走不重建目录、符号链接写穿、悬空链接报错（链接目标的父目录不存在 / 存在两种）、255 字节文件名、权限保留、只读 spec 拒绝、FIFO / socket 拒绝、归档 spec），`atomic_file.rs` 里 `user_file_write_*`（含 `refuses_a_read_only_file`、`refuses_non_regular_targets`、`reports_unexpected_metadata_errors`、`rejects_a_dangling_symlink_with_an_existing_parent`）/ `staging_name_is_short_and_fixed_length` / `failed_user_file_write_*`，`spec_repo.rs` 里 `touch_then_*`。每个守卫都做了变异检查（14 个：建父目录、不解析链接、悬空链接退回写链接本身、旧的长暂存名、不清暂存、不保留权限两种、撞名删文件、撞名不重试、忽略 0 行（仓库层、服务层各一）、钩子失败照样提交、吞掉 UPDATE 错误、原地 `fs::write`），全部被测试杀死；复审后新加的两道守卫（只读检查、非普通文件拒绝）各做一个变异，也都被杀死；第二轮的打开探测（`probe_returns_promptly_with_an_error_for_a_fifo` 限时 5 秒、`probe_does_not_follow_a_swapped_in_symlink`）对去掉 `O_NONBLOCK`、去掉 `O_NOFOLLOW`、去掉句柄元数据检查三个变异也都杀死。
  - 没动：`sync_tasks` / `append_log` 仍用 `std::fs::write` 原地写 spec 文件；归档、删除的「先文件后库」问题（Codex 第四轮第 4 条）属 S10。

### 测试

- `db_follower_tests.rs`（24 个）：都在真实文件库上跑（`Database::new` 建库后截短或补写 `schema_migrations`）。
  - 窗口：`classify` 两端闭；恰在下限、上限时读写打开、能经 `follower_write_tx` 写；下限减 1 时 `SchemaTooOld` 或按要求只读（写入口返回 `NotWritable`、直接写报 readonly）；上限加 1 时只读；空窗口报错；读写句柄的连接参数（`journal_mode=wal`、外键、`query_only=1`）。
  - 不迁移：三种打开后 `schema_migrations` 不变；被拒的旧库不被迁移；不建 `schema_migrations`；库不存在不建文件；只读打开后库文件逐字节不变。
  - drvfs：`/mnt/c`、`/mnt/d` 只在 WSL 下拒绝；`/mnt/wsl`、`/mnt/cc`、相对路径、`/var/mnt/c` 不拒绝；自定义挂载点、指向 drvfs 的符号链接拒绝；打开前就拒绝；`/proc/mounts` 解析（WSL1/2、`\040`）；WSL 内核串识别。
  - 错误码映射到 `AppError`。
- `db_follower_io_tests.rs`（20 个）：夹具用 `Database::run_migrations_to` 真的只迁到指定版本（`workflow_tasks` 确实没有 `claim_generation` 列）。
  - daemon 窗口从 V53 开始：真实 V52 库（没有 `orchestration_leases`）被拒且文件不变，真实 V53 库读写打开、租约表在；V50 被 daemon 窗口拒绝且不被迁移；窗口内的真实旧库（V51，窗口 `51..=52`）读写打开后不补跑 V52（没有 workbench 表、版本仍是 51）；回滚日志库窗口内 `NotWal` 且文件不变、窗口外只读且文件不变。
  - 崩溃现场：只读 follower（两种窗口）、读写 follower（窗口内、没有别的连接）关闭后主库和 `-wal` 不变；桌面开着库时读写 follower 打开关闭不写。
  - **Codex 第二轮第 3 条的复现**：V51 打开、窗口 `51..=52`；另一条连接跑真实 V52（建 workbench 表）后，经 `follower_write_tx` 写 `workbench_tasks` 成功；桌面升到 V53 后再写被拒（`OutOfWindow { found: 53 }`、`DB_SCHEMA_OUT_OF_WINDOW`），行数不变、状态降为 `SchemaNewer`、再写 `NotWritable`；refresh 后句柄真的换成只读（`is_readonly`）。
  - `BEGIN IMMEDIATE`：follower 写事务进行中，桌面插入新版本拿不到锁（`busy_timeout=0` 立即报 locked），follower 的写照常提交，版本不变。
  - 内部连接上直接 INSERT / UPDATE / DELETE 都报 readonly（`query_only` 这第二道保险仍在）；写入口提交后、闭包出错回滚后 `query_only` 都恢复。
  - 只读 follower 和普通 `Database` 调写入口分别得到 `NotWritable`、`NotFollower`。
  - 主库 `chmod 0444`：窗口内打开报 `FileNotWritable`；旧库只读打开、桌面用早已开着的可写句柄迁进窗口后 refresh 也报 `FileNotWritable`（桌面连接要一直开着：同一进程里 SQLite 会把已关闭连接的 `O_RDWR` fd 留给同一 inode 复用，新句柄其实可写）。
  - 用真实 `Database::new` 把旧库迁进窗口后 refresh 升为读写、能写；非 WAL 库迁进窗口后 `ReadOnly(NotWal)`。
  - 版本表被破坏时 refresh 返回错误、状态为 `VerificationFailed`、写入口拒绝。
- `db_follower_guard_tests.rs`（18 个，第三、四轮）：
  - follower 的 `connection()` 报 `DB_FOLLOWER_RAW_CONNECTION`，桌面的照常；
  - 读句柄只跑单条只读查询：`PRAGMA query_only = OFF`、`PRAGMA wal_checkpoint`、INSERT、`SELECT 1; DELETE`、ATTACH、`WITH … DELETE`、BEGIN 都报 `DB_FOLLOWER_SQL_REJECTED`，`query_only` 仍为 1；
  - 写句柄拒绝 PRAGMA、COMMIT / ROLLBACK / SAVEPOINT、DDL、`OR ROLLBACK` / `OR FAIL`、多语句；字符串里的关键字不算；
  - SQL 闸门的词法：注释、带引号的标识符、`''` 转义、结尾分号；
  - 回调 panic（`catch_unwind`）：半截写入回滚、`query_only` 恢复为 1、状态 `VerificationFailed`；之后写入 `Poisoned`、refresh 报 `DB_FOLLOWER_POISONED`；
  - 锁在 `follower_write_tx` 之外中毒时，refresh 自己标 `VerificationFailed`；
  - 回调里重入 `follower_write_tx` / `follower_read` / `refresh_follower` / `read_schema_version` 都得到 `Reentrant`，外层照常提交，之后不再算重入；
  - schema 里带 `RAISE(ROLLBACK)` 的触发器结束事务：触发语句和之后的回退写入都报 `DB_FOLLOWER_TX_ENDED`，整体 `TransactionEnded`，库里没有任何一行，状态 `VerificationFailed`；
  - Codex 的 `INSERT OR ROLLBACK` + 回退 `UPDATE`：`OR ROLLBACK` 被拒，回退 `UPDATE` 留在受检事务里提交；
  - 主库 0 字节 + 非空 `-wal`：两种窗口都报 `EmptyMainFile`，`-wal` 字节不变；
  - 第四轮：`ToSql` 实现在参数转换时用同一写句柄插入、写句柄 `query_row` 的映射闭包里插入、读句柄 `query_rows` / `query_row_optional` 的映射闭包里查询，都得到 `DB_FOLLOWER_REENTRANT`、嵌套语句没执行，外层照常完成；映射 panic 后句柄可继续用；
  - 第四轮：提交后清理失败、内部 `query_only` 确实为 0，refresh 成功后为 1；两种注入的回滚失败（报错但已回滚、报成功但事务还在）都标 `VerificationFailed`；`Writer` 的 `code()` 与转换后的码一致（有码、无码两种）；
  - 提交后恢复 `query_only` 失败（测试注入）：`CommittedButCleanupFailed`、`committed()` 为真、行确实写进去了、状态 `VerificationFailed`；回调出错路径上恢复失败：返回 `Writer`，状态同样 `VerificationFailed`。
- 桌面：`web_access_lifecycle.rs` 2 个（无 manifest 时也设随附标记；有 manifest 时标记和租约身份都设）。

### 变异检查

每次改一处，只跑相关测试。会自锁死的变异由运行器在 7 分钟后整组进程杀掉，记为「挂死」（等于被测试抓到）。

- **第三轮**：27 个，全部被杀（5 个以挂死被杀）。
  - 裸连接 / SQL 闸门：follower 的 `connection()` 照常交出（挂死：重入测试里回调调 `connection()` 自锁死）；读句柄不过关键字闸门；读句柄不查 `stmt_readonly`；写句柄不过关键字闸门；放行 `OR ROLLBACK`；放行 `OR FAIL`；放行多语句；不跳注释；不跳引号。
  - panic：`Drop` 不恢复 `query_only`；panic 时不标 `VerificationFailed`；`Drop` 不回滚；锁中毒时不标记；refresh 忽略中毒。
  - 重入：写入口、读入口、`read_schema_version`、refresh 各自不查重入（4 个都挂死）；登记永不清除。
  - 事务提前结束：回调后不查；查到不标记；句柄每条语句后不查 `is_autocommit`；句柄执行前不查是否已作废。
  - 空主库不拒绝；提交后清理失败被吞掉；`finish` 失败不标记；`BEGIN` 代替 `BEGIN IMMEDIATE`。
- **第四轮**：12 个，全部被杀：写句柄不加操作守卫；读句柄 `query_row` / `query_row_optional` / `query_rows` 各自不加守卫；守卫不复位；守卫从不拒绝；refresh 不重设 `query_only`；重设时不真的设；`Drop` 忽略回滚结果；`Drop` 回滚后不复查 `is_autocommit`；`Writer` 的 `code()` 忽略回调的码；无码的回调错误原样透传。
- **窗口下限提到 53**：把常量改回 52，被「daemon 窗口从 V53 开始」和常量测试抓到。
- **第二轮**（`follower_write_tx` 之前的形状，第三轮改写后这些检查仍在对应位置）：
  - core follower：16 个，全部被杀。
  - 事务内不重查窗口；`DEFERRED` 代替 `IMMEDIATE`（第一次存活，补了「写事务进行中桌面迁移不进来」后被杀）；事务后不恢复 `query_only`；读写句柄不设 `query_only`；不设 `NO_CKPT_ON_CLOSE`；打开后不核对 `is_readonly`；升级后不核对 `is_readonly`；refresh 失败沿用旧状态；写入口不看缓存状态；越窗后不降级状态；闭包出错照样提交；refresh 不换只读句柄（补了 `is_readonly` 断言，因为 `query_only` 也报 readonly）；refresh 不升级；非 WAL 原因标错。
  - 另有 1 个存活后**删掉了被测代码**：写入口里「句柄只读」的检查与缓存状态重复（状态在打开 / refresh 时就按句柄定下来；万一不一致，SQLite 自己也会拒写），删掉后无行为变化。
- 第一轮的 core 变异在第二轮代码上重跑（代码已重排的按新位置改写）：17 个，杀死 16 个。
  - 杀死：去掉 drvfs 检查；下界开区间；上界开区间；新库读写；`Reject` 变只读；不检查文件存在；任意 `/mnt/<名>` 算 drvfs；忽略 `under_wsl`；不认 `9p aname=drvfs`；不解析符号链接；只读句柄用读写方式打开（原 HEAD 行为）；窗口内非 WAL 照样打开（原 HEAD 行为）；`run_migrations_to` 忽略目标版本；读写 follower 打开时跑迁移（第一次存活：截短 `schema_migrations` 的夹具上重跑迁移会失败回滚，补了真实 V51 夹具的测试后被杀）。
  - 存活 1 个，等价：「表不存在时建 `schema_migrations`」。现在读版本的句柄要么是 `SQLITE_OPEN_READ_ONLY`，要么是 `query_only`，注入的 `CREATE TABLE` 被 SQLite 拒掉；唯一能执行它的地方是 `follower_write_tx` 的事务里，而那时版本为 0、不在窗口内，事务回滚。这正是本轮要的保证。
  - 不再适用：「不设 `query_only`」并入上面的「读写句柄不设 `query_only`」；「只读时改 `journal_mode`」在只读句柄上执行不了；第一轮触发器守卫的 3 个变异随触发器删除。
- spec：第二轮做过 6 个变异（杀死 5 个），代码已随第三轮撤出本分支。
- 随附标记（桌面）：第一轮的 3 个桌面侧变异重跑，全部被杀（只在有 manifest 时设，即原 HEAD 行为；完全不设；无 manifest 时也设 instance id）。web 侧的变异随 S2b 撤掉。

### 门禁

每个提交后都跑，`CARGO_TARGET_DIR=/Volumes/wxr-2t/mac-offload/rust/cc-book-target-p2b`（`65fa2998` 只改测试 lint，由紧随其后的合并提交的门禁覆盖）：

- `cargo clippy -p cc-panes -p cc-panes-core -p cc-panes-web -p cc-panes-orchestrator -- -D warnings`：通过（并入 S6 后加上新 crate）。
- `--all-targets --keep-going`：报错集合（「lint 文本 + 文件」）与基线逐条相同，共 42 条，都是既有报错。`68049aab` 曾新增 2 条（`err_expect`，在本分支的测试里），`65fa2998` 修掉。
- `cargo fmt --all --check`：通过。
- 工具目录 golden 字节相同（`dfe5dbe7…`）；REST inventory 和扫描护栏随 `cargo test -p cc-panes --lib` 通过。
- 测试数（最终，已含 S5、S6、S7、S1、S3、S6b）：

| 测试 | 基线 `7770d81f` | 当前 `origin/dev`（`48c34e62`） | 本分支 |
|---|---|---|---|
| `cargo test -p cc-panes --lib` | 1214 | 1213 | 1215 |
| `cc-panes-core` lib | 2536 | 2627 | 2689 |
| `cc-panes-core` `tests/it` | 175 | 175 | 175 |
| `cargo test -p cc-panes-web` | 249 | 249 | 249 |
| `cargo test -p cc-panes-orchestrator` | — | 30 | 30 |

  - cc-panes 另有 5 个 ignored；`cc-panes-core` lib 另有已知的环境性失败 `macos_privacy::spawned_child_inherits_our_responsibility`。
  - 本分支新增：core 62 个（`db_follower_tests.rs` 24、`db_follower_io_tests.rs` 20、`db_follower_guard_tests.rs` 18），桌面 2 个（随附标记）；web、orchestrator 与 `origin/dev` 相同。

### 审阅经过

- **第一轮（NOT MERGEABLE）**：8 条全部处理（`67004f16`…`aacbb8bc`）。其中 web 相关的（随附 web 用 follower、只读守卫、健康字段、后台任务、记忆库别名、drvfs 提示）已随 S2b 撤掉；保留的是桌面随附标记、spec 保存修复和 core 的「只读探测 / 不改 `journal_mode` / 真实旧版本夹具」。第一轮用的 TEMP 触发器窗口守卫在第二轮被证明有漏洞，已换成 `follower_write_tx`。
- **合并 S5**：`dev/v0.13.10` 合入 S5（#253，`374cdd09`）后以 `git merge --no-ff` 并入（`db5a1dcb`），没有冲突；S5 记录在 §8.1，本记录在文末。第二轮开始前再次 fetch，`origin/dev/v0.13.10` 仍是 `374cdd09`，无需再合并。
- **第二轮（NOT MERGEABLE → 重定范围）**：
  - `f77aa876`：web 恢复到 `origin/dev`（S2b 推迟到 S10）；
  - `28cbd51f`：`follower_write_tx`、去掉触发器、`NO_CKPT_ON_CLOSE`、`is_readonly` 核对、refresh 失败不沿用旧状态（Codex #3、#5、#6、#8）；
  - `2c24819e`：spec 保存的行数检查、原子写、写完文件再提交（Codex #11）；
  - 本文档更新。
- **第三轮（NOT MERGEABLE）**：Codex 确认 web 与 dev 同树、随附标记无条件、打开不迁移、`BEGIN IMMEDIATE` + 事务内版本检查能与桌面迁移正确串行。处理：
  - 合并 S6 第一片（#254，`c641013f`，合并提交 `99f6a5d1`）；门禁加上新 crate `cc-panes-orchestrator` 的 clippy 和测试；
  - `0c3b34ab`：撤掉 spec 保存修复，记为独立 bug；
  - `68049aab`（+ `65fa2998` 测试 lint）：必改项 1–6（没有裸连接、受限句柄、panic 安全、重入、事务提前结束、空主库、错误契约）；
  - 合并 S7（#255）、S1（#256）、S3（#257）（`1dfb6b8b`，`git merge --no-ff`，没有冲突；S1、S6、S7 记录在 §8，S3 在 §5.5a，本记录在文末，都保留）；
  - `33962862`：窗口下限按计划提到 V53；
  - 本文档更新。
- **第四轮（NOT MERGEABLE，1 个阻断项）**：Codex 关闭了第三轮第 1、3、5 条和 V53 窗口，确认桌面行为不变、web / spec 文件与 dev 逐字节相同。处理（`7e76787f`）：
  - 阻断项：句柄内重入（`ToSql` / 行映射闭包在语句操作内跑嵌套语句）→ 每个句柄同一时刻一个语句操作；
  - refresh 重设并核对 `query_only`；`Drop` 回滚失败或事务仍在时标 `VerificationFailed`；`Writer` 的错误码与转换后一致；
  - 文末附上 Codex 第二轮 #1、#2、#4、#10 原文，S10 段落改为按原文的要点。
  - 做完后 dev 已合入 S6b（#258，`48c34e62`），以 `git merge --no-ff` 并入（`44f59477`），没有冲突，合并后门禁通过。

### 附录：Codex S2 第二轮审阅原文（发现 #1、#2、#4、#10，留给 S10）

下面四条是 Codex 第二轮审阅（审阅范围 `374cdd09...e41a5446`，即 web follower 模式还在本分支时）的原文，逐字照录，只把标题降一级。行号和文件（`schema_guard.rs`、`schema_read_only_tests.rs` 等）指的是那时的代码；web 的这部分已在 `f77aa876` 撤掉，S10 重做 web follower 模式时从这里的复现步骤开始。

#### 1. [must-fix] POST /api/sessions requires database persistence

**Location:** `cc-panes-web/src/schema_guard.rs:30`, `cc-panes-web/src/routes/terminal.rs:413`, `cc-panes-core/src/services/session_provenance_persist.rs:59`

The explicit exemption assumes launch history is the only database write involved in session creation. That assumption is incorrect.

With a claims-capable daemon:

- Web creates the PTY.
- `persist_created_session_or_cleanup()` writes mandatory provenance and potentially an initial observation.
- The read-only database rejects persistence.
- Web kills the newly created session or releases the reused session, returning HTTP 500.

The current daemon explicitly advertises claims support at `cc-panes-daemon/src/server.rs:207`.

This is precisely the partial-side-effect problem round one identified. A spawned process can execute before cleanup occurs.

**Fix:** Reject session creation before spawning when mandatory persistence cannot succeed. Preserve the exemption only for backends that genuinely require no database persistence. Reverse the unconditional exemption asserted at `cc-panes-web/src/routes/schema_read_only_tests.rs:271`.

#### 2. [must-fix] Session adoption is another uncovered database-writing route

**Location:** `cc-panes-web/src/routes/mod.rs:113`, `cc-panes-web/src/routes/terminal.rs:730`, `cc-panes-core/src/repository/session_restore_repo.rs:236`

`POST /api/sessions/{id}/adopt` first acquires the daemon claim, then calls `transfer_observation_owner()`, which executes an SQL `UPDATE`.

**Scenario:** A forced adoption displaces another owner. Persistence subsequently fails because the follower is read-only. Web releases the newly acquired claim and returns 500, but does not restore the displaced owner's claim.

**Fix:** Gate adoption before performing either normal or forced acquisition. Add an HTTP-level regression test asserting that the backend receives no adoption call during schema read-only mode.

#### 4. [must-fix] Request preflight does not prevent concurrent migration from causing partial mutations

**Location:** `cc-panes-web/src/schema_guard.rs:143`, `cc-panes-core/src/services/spec_service.rs:223`, `cc-panes-core/src/services/spec_service.rs:651`

The middleware checks the version and releases the database mutex before executing the handler.

**Scenario:**

1. A spec deletion passes the V52 preflight.
2. Desktop commits V53.
3. The handler deletes the spec file.
4. The TEMP trigger rejects the subsequent database deletion.

The file is gone while its database record remains. Archiving has the equivalent problem: the rename occurs before persistence, and the filename update still ignores errors at `spec_service.rs:667`.

Another example is `cc-panes-core/src/services/runner_service.rs:252`, where the process is killed before recording its exit.

**Fix:** Protect mixed database/filesystem operations with a checked write transaction and reversible staging or compensation. The HTTP guard is useful for early rejection, but cannot independently guarantee atomicity.

#### 10. [should-fix] Background writers are gated only at startup

**Location:** `cc-panes-web/src/main.rs:521`, `cc-panes-core/src/services/usage_stats_service.rs:371`

The implementation waits for writability once, then starts permanent background loops. A subsequent downgrade does not pause them.

This is acknowledged in the S2 record, but the impact is more than logging: `flush_pending()` removes accumulated input statistics with `mem::take` before attempting persistence. A rejected flush loses those deltas.

**Fix:** Recheck access before background write cycles and retain pending deltas when persistence fails.

## S11 记录

基线为 `7e3a915c`。本片实现 §4.6 和 Q7 的桌面私有桥。默认 `orchestrator.host = desktop` 继续使用原来的公开监听，不注册 UI 提供者，不开启私有端口。

- **桌面。** `terminal_daemon_control_link` 只在启用 UI 提供者时为本次连接绑定 `127.0.0.1:0`，生成独立随机凭证，经 `uiProviderHello.bridgeEndpoint` 交给 daemon。断开时关闭监听，重连重新绑定。监听失败时仍可发送不含端点的 hello。端点不写 manifest，也不传给 CLI。
- **挂载。** `mount_bridge_routes` 和 `desktop_bridge_routes` 让两个监听共用同一份路径与子路由实现。私有监听只挂 `/acp`、`/mesh`、`/automations`、`/provider-export`、`/api/heavy-jobs`。门禁在 control link 启动前注册，公开与私有监听使用同一个门禁对象，回收任务在 app 运行时只启动一次，交接不会丢失租约计时。
- **授权。** daemon 在每次请求中按任期共享句柄核对公开 Bearer。私有一跳只带该端点的独立 Bearer 和 daemon 判定的角色。会话请求不转发来源头，只有桥请求保留 `x-ccpanes-origin`。桌面校验私有 Bearer 后，按角色恢复本地令牌，再交给既有 `BridgeCredentials` 或门禁做原样检查。门禁只接受会话令牌。这样跨进程时不要求桌面的桥令牌与 daemon 这一任的桥令牌相同。
- **传输。** 每次选当前 primary，不向次席补发。只接受字面量回环地址和非零端口。HTTP/1 每次连接一次，直连上限 3 秒，等待响应头上限 235 秒，请求体上限 10 MiB。保留原方法、编码路径、查询串和上游状态，不自动跳转或重试。ACP WS 升级前的失败按 HTTP 返回，升级成功后双向复制字节流，提供者断开或重新登记即结束该连接上的推流。
- **离线。** 旧桌面未上报端点、无 primary 或端点无效时，四个桥返回 `503 HOST_UNAVAILABLE`。门禁按关闭状态应答，申请返回 `passthrough`，归还与心跳分别返回 `released: false` 和 `alive: false`，快照为空。两端共用 `cc_panes_api::heavy_jobs` 请求类型。已向桌面发送后发生断线，结果不确定，返回 503，避免重复申请。

**验证方法**

`bridge_proxy_tests` 在临时数据目录启动真实 daemon 编排监听，给 control 登记临时桌面服务，覆盖五个挂载点、主次切换、来源信任、无桌面、升级前 404、WS 文本与二进制帧、断线清理。桌面 `private_bridge` 测试独立绑定回环端口，使用真实凭证分类与门禁，桌面业务处理器由测试替身代替。额外的跨进程测试要先构建 web 二进制，测试会自行启动隔离的 headless web，监听随机端口并读取临时 manifest。

```sh
cargo build --locked -p cc-panes-web
CCPANES_TEST_WEB_BINARY="$CARGO_TARGET_DIR/debug/cc-panes-web" \
  cargo test --locked -p cc-panes-daemon real_web_companion -- --ignored
```
