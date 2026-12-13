# CC-Panes Orchestrator 拆分计划（基于 `dev/v0.13.10` @ `a2f75e00`）

> 状态：规划（2026-12-13），未开始实施。所有行号基于 `a2f75e00`，实施前需按当时代码重新核对。规模用 `wc -l`、`grep` 按 fn/impl 边界实测。主文件中 `#[cfg(test)] mod tests` 起始于 16041 行，这条线以前算生产代码，以后算测试。

---

## 1. 盘点：主文件和子模块各管什么

### 1.1 `src-tauri/src/services/orchestrator_service.rs`（20903 行）分区

| 区段 | 行号 | 行数 | 内容 | 依赖类型 |
|---|---|---|---|---|
| 头部、`#[path]` 子模块声明、imports | 1–140 | 140 | — | — |
| REST/事件 DTO | 140–300 | ~160 | `LaunchTaskRequest`、`OrchestratorLaunchEvent`(229) 等 | 纯数据 |
| 派发、pipe-event、runtime-kind 辅助 | 300–718 | ~420 | `apply_dispatch_parent`、`PipeEventSpec`(417)、`parse_launch_runtime_kind` | 纯逻辑 |
| AI 面板注册表和校验 | 719–1100 | ~380 | `AiPanelRegistry`(807) | 纯逻辑，有测试 |
| `AppState` 和 `StartLocks` | 1100–1193 | ~95 | `AppState`(1129)，45 个字段 | 组合根 |
| backend 调用、调用方识别、状态查询 | 1195–1378 | ~185 | `backend_call`、`resolve_caller_session_id_for` | 经 `TerminalBackend` 访问 |
| wait_for_session | 1379–1582 | ~205 | `observe_wait_status`、`wait_for_session_with_query` | 纯逻辑，有测试 |
| 绑定决策、端口、监听器 | 1583–1801 | ~220 | `decide_bind`、`decide_port`(1733) | 纯逻辑，有测试 |
| 生命周期状态 | 1802–1945 | ~145 | `OrchestratorStatus`、`update_orchestrator_status`(1888，emit) | 依赖 Tauri |
| `OrchestratorService` 外观和 `start()` | 1946–2730 | ~785 | `start()` 在 2139–2729，31 个参数；状态机通知 listener 在 2262–2432；report 补投 listener 在 2434–2485；runtime 线程、manifest、各类 spawn 在 2499–2713 | 依赖 Tauri，是混合区 |
| axum 路由和中间件 | 2731–2940 | ~210 | `build_router`(2733)、`mcp_auth_middleware`(2889) | 传输层 |
| MCP 参数结构体 | 2943–4537 | ~1595 | 约 100 个 `Mcp*Params` | 纯数据 |
| 配置类辅助 | 4538–5199 | ~660 | runtime config、MCP policy、workspace 归档、launch profile 等 `*_impl` | 纯逻辑为主 |
| `McpToolHandler` 结构和核心方法 | 5200–6528 | ~1330 | new/new_core(5219/5290)；runtime config 实现(5344–5724)；派发 plan/binding(5724–5974)；cursor bridge(5991–6528) | 混合 |
| cursor bridge 自由函数、browser webview attach | 6529–6717 | ~190 | `ensure_browser_webview`(6686) | 混合 |
| `#[tool_router(router = base_tool_router)]` 工具实现 | 6725–10561 | ~3840 | 细分见 1.2 | 混合 |
| runner 协调器 | 10562–10801 | ~240 | `RunnerTerminal` trait(10562)，已有接缝 | 有测试 |
| plan 活会话、AI 面板作用域和投递、前端 panes 查询 | 10802–11112 | ~310 | `query_frontend_panes`(11032) 走前端往返 | 依赖 Tauri |
| `ServerHandler` | 11113–11240 | ~128 | `get_info`、调用统计 | 传输层 |
| 启动 runtime 解析（WSL/SSH/路径） | 11241–11775 | ~535 | `resolve_launch_runtime`(11585) | 纯逻辑，有测试 |
| REST handlers | 11776–13513 | ~1740 | 认证和限流 11776–11805；`handle_launch_task` 11818–12179（约 360 行，与 MCP launch_task 重复）；会话 I/O、通知、ccchan 12393–12712；hook-event 和 task-queue 权限 12713–12971；memory recall、session-started 12972–13172；plan REST 13173–13513 | 传输层，夹带 Tauri |
| 任务表、启动 prompt、建会话 | 13514–13901 | ~388 | `create_launch_session`(13689)、`create_backend_session_with_deadline`(13751) | 经 `Option<AppHandle>` 依赖 Tauri |
| 汇报运行时、leader directive 队列 | 13902–14870 | ~970 | `ReportRuntime`(13966)、`DirectiveRuntime`(14022) | 纯逻辑加 backend，测试较好 |
| 待投 worker report、leader 投递 | 14871–16040 | ~1170 | `send_worker_report_to_leader_*`(15671) | 同上 |
| 测试 | 16041–20903 | ~4862 | 143 个测试，另 `include!` 了 6 个文件共 2120 行（16045–16050） | — |

### 1.2 工具实现区（6725–10561）细分

| 领域 | 行号 | 约行数 |
|---|---|---|
| dispatch_task、run_durable_dispatch、launch_task | 6730–7336 | 610（launch_task 单函数约 410 行） |
| launch profile、runtime config、CLI launcher | 7337–7443 | 107 |
| 项目 MCP 和共享 MCP | 7444–7718 | 275 |
| memory | 7719–7795 | 77 |
| 项目、task status、workspace | 7796–8116 | 321 |
| todo、skills | 8117–8232 | 116 |
| open folder/file、终端标签、worktree、ssh、contacts、bot、gh（薄包装） | 8233–8460 | 228 |
| browser_* | 8461–8827 | 367 |
| 文件和 panes、message_tab | 8828–8929 | 102 |
| 会话 I/O（write/submit/status/wait/kill/notify/output） | 8930–9179 | 250 |
| launch history、resume、claude sessions | 9180–9435 | 256 |
| task binding 和协作（report、ask、answer、retry、send_to_worker、query） | 9436–9884 | 449 |
| plan leader/worker/child、plans | 9885–10103 | 219 |
| runners | 10104–10264 | 161 |
| AI 面板 | 10265–10561 | 297 |

### 1.3 子模块 `orchestrator_service/`（共 6271 行）

| 文件 | 行数 | 测试数 | 说明 |
|---|---|---|---|
| `workflow_tools.rs` | 697 | 7 | 3 个工具（独立 `workflow_tool_router`，61 行）、结构化结果、驱动器(379–562)。7 个测试只测参数映射，`run_driver`/`advance_one` 没有测试 |
| `tab_messaging.rs` | 900 | 0（测试在 `orchestrator_tab_message_tests.rs`，21 个） | 前端往返(150–163) |
| `open_terminal_tab.rs` | 741 | 0（外置 15 个） | 建会话并 emit `orchestrator-launch-task`(657) |
| `dispatch_attribution.rs` | 508 | 12 | 通过 `try_state` 取 Bot/AcpChat |
| `dispatch_retry.rs` | 463 | 9 | 自带 REST 路由 |
| `bot_tools.rs` | 466 | 6 | |
| `worker_supervision.rs` | 367 | 5 | 未上报退出观察者、卡顿扫描 |
| 其余 11 个 | 各 58–309 | — | gh、mesh、ssh、transfer、权限等 |

已有先例：
- `base_tool_router + workflow_tool_router` 合并（6719–6722）说明可以按领域拆路由。rmcp 1.8 的 `list_all()` 按名字排序（`rmcp-1.8.0/src/handler/server/router/tool.rs:580`），拆分不会改变工具列表顺序。
- `ReportRuntime` 和 `DirectiveRuntime::from_app_state` 已经是"窄上下文"的写法。

---

## 2. 耦合分析

### 2.1 AppState 字段按区域的使用（字段访问计数，含跨行链式调用）

| 区域 | 主要字段 |
|---|---|
| 状态查询和 wait | `session_state_machine`、`terminal_backend` |
| `start()` | `session_state_machine`、`notification_service`、`settings_service`、`runner_service`、`app_handle`，另外还要 `turn_notify_registry`（不在 AppState 里，是 start 的参数） |
| 路由 | `token`、`bridge_token`、`app_handle`（4 处交给 acp/mesh/automation/provider-export 子路由）、`shared_mcp_service` |
| 派发和启动 | `terminal_backend`、`session_restore_service`、`launch_history_service`、`history_watch_manager`、`launch_profile_service`、`workspace_service`、`pipe_event_service`、`task_binding_service`、`tasks`、`app_handle` |
| 配置类工具 | `shared_mcp_service`(20)、`launch_profile_service`、`mcp_config_service`、`workspace_service`、`settings_service` |
| 协作（reports/directives/plans） | `task_binding_service`(38+20)、`terminal_backend`、`session_state_machine`、`pending_*`、`*_locks`、`pipe_event_service`、`dsh_service`、`plan_archive_service` |
| browser | 只用 `app_handle`（12 次 `.state::<Arc<BrowserTabManager>>`） |
| REST | `token`(21)、`last_request_times`(10)、`memory_service`、`plan_archive_service`、`launch_history_service`、`app_handle`(8) |
| AI 面板 | `ai_panels`、`ai_panel_repo`、`app_handle` |
| workflow 驱动器 | `task_binding_service`、`notification_service`、`settings_service`、`app_handle`（取 WorkflowService 和 emit） |

`app_handle` 一共 72 处（主文件 57，子模块 15），是 Tauri 耦合的主要来源。它被用来做三件不同的事：

1. **服务定位**：13 种类型通过 `try_state::<Arc<T>>` 取。包括 WorkflowService、BotService、AcpChatService、TransferService、GithubCliService、DeviceTokenService、CursorBridgeHub、NotifyPopupService、HeavyJobGateState、HeavyCommandRecorder、SessionIndexService、McpHubService、BotMeshService。还有 12 次 `.state::<Arc<BrowserTabManager>>`。
2. **UI 事件和前端往返**：大约 20 个 emit 点，事件名包括 `orchestrator-launch-task`(7317/12161/open_terminal_tab:657)、`orchestrator-open-folder/file/close-file/query-open-files/query-panes`、`ai-panel-changed`、`workflow-changed`、`orchestrator-status-changed`、`SESSION_LAST_PROMPT_EVENT`(12960)，以及 13081/13145/13278 三处。`pending_queries` 的 oneshot 往返有 4 个使用方：browser(8493)、list_open_files(8862)、tab_messaging(150)、`query_frontend_panes`(10979)。
3. **Tauri 原生能力**：浏览器 webview、`NotificationService::trigger(&AppHandle, …)`、`TerminalBackendState::create_session_with_recovery(&AppHandle, …)`（`terminal_backend_state.rs:239`）。

### 2.2 最严重的交叉依赖

1. **workflow 驱动器经 `McpToolHandler::new(state).run_durable_dispatch(...)` 派发**（`workflow_tools.rs:479`）。也就是说，驱动器依赖整个 MCP handler，进而依赖完整的启动管线。
2. **启动管线绑在桌面**。`create_session_with_recovery` 在 `terminal_backend_state.rs:244–260` 里会做：daemon 换代复检、YOLO pin、Claude 目录信任写入、从钥匙串读 SSH 密码和供应商密钥再推给 daemon、redact gateway 校验。这些全部靠 `AppHandle` 取服务。
3. **`start()` 里内联了两个状态机 listener**（2262–2485），顺序有约束：2436–2438 的注释写明 report 补投 listener 必须在通知 listener 之后注册。这段闭包目前没法单测。
4. **REST 和 MCP 各有一份 launch**（11818–12179 和 6928–7336）。两份都调 `resolve_project_launch_context`、`resolve_launch_runtime`、`prepare_launch_prompt`、`create_launch_session`，并 emit `orchestrator-launch-task`。
5. **测试拿不到 AppState**。AppState 含 `AppHandle<Wry>`，仓库里没开 tauri `test` feature（`terminal_daemon_event_bridge_tests.rs:97` 的注释已经说明 mock_app 构造不出 Wry 句柄），全测试区也没有任何地方构造过 AppState。所以 MCP 工具层和 REST 层基本没有直接测试。
6. **hook 依赖桌面**。`/api/hook-event`(12866) 驱动 `SessionStateMachine` 和通知；`record_task_binding_terminal_exit`（`lib.rs:750`）依赖桌面的 Tauri 事件监听。两者都是"子任务进入终态"的来源。

### 2.3 三类代码的划分

- **纯逻辑，可以直接进 core**：DTO 和参数结构；wait 观测(1412)；绑定决策；AI 面板注册表；runtime 解析(11241–11775)；pending report 和 directive 队列（TTL、去重、上限）；`workflow_status_json` 等结构化结果辅助。
- **依赖 Tauri**：`start()`、browser、AI 面板投递、open file/folder、panes 往返、通知、建会话前的准备、launch-history backfill（7265）、Bot/AcpChat 归属。
- **依赖传输层**：`build_router`、两个中间件、REST handlers、`ServerHandler`、`McpToolHandler` 的 `Parameters<…>` 包装，以及 `Extensions`（调用方的 launchId）。

### 2.4 现成可以承接的东西

- **cc-panes-core**
  - `events::EventEmitter` 和 `SessionNotifier` trait（`cc-panes-core/src/events/mod.rs:12/27`）。src-tauri 已有 `TauriEmitter`（`emitter.rs:10`），daemon 已有 `WsEmitter`（`ws_emitter.rs:410`）。
  - `TerminalBackend` trait（daemon_client 和 in-process 两种实现，测试里的 `DirectiveTestBackend` 也靠它）。
  - `WorkflowService` 和 `workflow_engine` 都是纯的（382 和 400 行，19 个测试）。
  - `TaskBindingService` 的 terminal observer(51) 和 unreported-exit observer(46)。
  - `TaskDispatchService`、`SessionStateMachine`、`PipeEventService`。
- **cc-panes-api**：只有 80 行（lib 10、error 66、`routes/mod.rs` 4），是空壳，目前没有任何 crate 依赖它。
- **cc-panes-daemon**
  - 自己持有 `TerminalService`（`main.rs:355`）。
  - `ProviderService::follower`（`main.rs:340`）：没收到桌面推的密钥时，daemon 会自己读钥匙串。
  - `/api/sessions/{id}/hook-status`（`server.rs:745`）、identity 和 claims 路由。
  - `ControlSessionNotifier`：会话副作用经 control WS 回传给桌面。
  - **daemon 不打开 data.db**（daemon 源码里没有 `Database`），也不跑迁移。

---

## 3. 目标结构

### 3.1 src-tauri 内的模块树

目录沿用现有的 `orchestrator_service/`，不改外部 `use` 路径。外部只用到 `OrchestratorService`、`StartLocks`（`services/mod.rs:90`）和 `AiPanel`、`OrchestratorStatus`（`commands/orchestrator_commands.rs`）。

```
orchestrator_service.rs        外观 + AppState 组合根 + McpToolHandler 结构 + 路由合并（目标 < 1200 行）
orchestrator_service/
  lifecycle.rs                 绑定决策 / 端口 / 状态 / runtime 线程
  ports.rs                     OrchestratorUi / OrchestratorNotifier / SessionCreator / BrowserControl / LateServices
  context.rs                   SessionCtx / DispatchCtx / CollabCtx / ConfigCtx / UiCtx（from_app_state）
  transport/{router,auth,rest_launch,rest_sessions,rest_hooks,rest_plan,rest_memory}.rs
  mcp/{params_*.rs, handler.rs}  参数结构按领域拆；ServerHandler
  session/{status_wait,io_tools,launch,launch_runtime,launch_prompt}.rs
  dispatch/{dispatch,attribution,retry,task_status}.rs
  collaboration/{reports,directives,tab_messaging,supervision,permissions,plan_tools,binding_tools}.rs
  workflow/{tools,driver_wiring}.rs
  hooks/{hook_event,transition_listeners}.rs
  ui/{browser_tools,ai_panel,files_panes}.rs
  admin/{launch_profile_tools,mcp_config_tools,workspace_tools,memory_todo_skill_tools,runner_tools,cursor_bridge_tools}.rs
```

每个含工具的文件各自有一个 `#[tool_router(router = xxx_tool_router, vis = "pub(super)")]`，统一在 `tool_router()`（6719）里相加。

### 3.2 crate 边界（最终形态）

- **cc-panes-core**
  - `services/workflow_driver.rs`：驱动循环，对端口泛型。
  - `orchestration/`：report 和 directive 队列、wait 观测、派发元数据。
  - `services/session_launch/`：runtime 解析、prompt 准备、基于 `TerminalBackend` 加 `LaunchEnvironment` 端口建会话。
- **cc-panes-api**：要么承载"编排 HTTP 契约"（路由常量和 DTO，供 cli-hook、ctl、web、server 共用），要么在 daemon 真要挂路由之前保持不动。不要为了填满它而搬代码。
- **cc-panes-daemon**：带 capability 开关的 workflow 宿主（见 4.5）。
- **src-tauri**：只留 Tauri 端口实现、UI 类工具和组合根。

### 3.3 AppState 怎么变窄

- **不重命名、不嵌套 AppState 的字段**。字段访问有数百处，散在 20 多个文件里，正在开发的分支会大面积冲突。
- 沿用 `ReportRuntime` 的写法：新增窄上下文结构，每个带 `from_app_state(&AppState)`，然后逐个把自由函数和新代码迁到窄上下文上。AppState 继续当组合根。
- `app_handle` 拆成以下端口，AppState 里改存 `Arc<dyn …>`：
  - `OrchestratorUi`：`emit(event, payload)`、`query_frontend(kind, payload, timeout)`、`announce_launch(OrchestratorLaunchEvent)`。
  - `OrchestratorNotifier`：trigger、turn_end、waiting、error、slow_tool。
  - `SessionCreator`：封装 `create_session_with_recovery` 和 backfill。
  - `BrowserControl`。
  - `LateServices`：对每种服务提供一个 `Fn() -> Option<Arc<T>>` 惰性解析器，保持 `try_state` 原来的延迟语义。部分服务在 `setup` 期间才 manage，不能在 start 时一次性取值。WorkflowService 在 `lib.rs:2274` 的 builder 阶段就 manage 了，可以直接注入。

---

## 4. 分阶段 PR 计划

通用做法：
- 每个纯搬移 PR 都用"`#[path]` 子模块 + 被搬项改 `pub(super)` + 父模块 `use sub::*;`"的方式，调用点一行不改。
- 审阅时用 `git diff --color-moved=dimmed-zebra -w`。
- 纯搬移的 commit 写进 `.git-blame-ignore-revs`。
- 每个 PR 都跑：
  - `cargo clippy --workspace -- -D warnings`，不要接管道；如果非接不可，检查 `PIPESTATUS[0]`（CLAUDE.md:352）。
  - `cargo test -p cc-panes orchestrator`。
  - 涉及子模块时跑 `cargo test -p cc-panes --lib services::orchestrator_service`。
- 搬移 PR 的回滚一律是直接 revert 单个 commit。因为不改行为，revert 不影响数据。

### 阶段 0：护栏（只加测试，不改生产代码）

| 步 | 范围 | 规模 | 风险 | 验证 |
|---|---|---|---|---|
| P0.1 工具目录快照 | 对 `/mcp` 和 `/mcp-full` 两个面的 `list_all()` 生成 name、description、input_schema 的 golden JSON；再加一个"各子路由工具数之和等于合并后工具数"的测试（`+` 合并时同名会静默覆盖） | ~150 行加 golden | 无 | 以后每个搬移 PR 都必须保持快照不变 |
| P0.2 源码扫描测试改造 | 16057 行的 `open_browser_tab_ensures_a_webview…` 用 `include_str!("orchestrator_service.rs")` 定位函数，函数一搬就会失败。改成扫描一组文件 | ~30 行 | 无 | 本测试 |
| P0.3 REST 路径清单 | 把 cli-hook、ctl、web 实际调用的路径（`/api/hook-event`、`/api/memory/recall`、`/api/plan/*`、`/api/terminal/session-started`、`/api/task-queue/permission-request`、`worker_permissions::WAIT_PATH`、`dispatch_retry::RETRY_PATH` 等）列成断言，对源码做扫描。真正的路由测试放到阶段 2 之后 | ~60 行 | 无 | 本测试 |

### 阶段 1：纯搬移（按"冲突少、独立性高"的顺序排）

| 步 | 搬什么 | 去哪 | 规模（搬移行数） | 冲突风险 |
|---|---|---|---|---|
| 1.1 | 绑定决策和生命周期状态（1583–1945） | `lifecycle.rs` | ~360 | 低 |
| 1.2 | AI 面板：注册表(719–1100)、作用域和投递(10833–11031)、工具(10265–10561，新建 `ai_panel_tool_router`)，加上 20750 附近的测试 | `ui/ai_panel.rs` | ~1000 | 低 |
| 1.3 | browser 工具(8461–8827)、`ensure_browser_webview`(6678–6717)、`browser_instruction_line`(11187) | `ui/browser_tools.rs` | ~450 | 低 |
| 1.4 | runner 工具(10104–10264)、协调器(10562–10801)，加上约 19000–19500 的测试 | `admin/runner_tools.rs` | ~400，测试 ~500 | 低 |
| 1.5 | cursor bridge（5991–6528、6529–6665，以及工具 9579） | `admin/cursor_bridge_tools.rs` | ~750 | 低到中 |
| 1.6 | 启动 runtime 解析(11241–11775)，加上 20500 附近的测试 | `session/launch_runtime.rs` | ~535 | 中 |
| 1.7 | 配置类：工具 7337–7718、辅助 4538–5199、实现 5344–5724 | 拆成 `admin/launch_profile_tools.rs` 和 `admin/mcp_config_tools.rs` 两个 PR | ~1450 | 中 |
| 1.8 | memory、项目、workspace、todo、skills 工具（7719–8232） | `admin/workspace_tools.rs`、`admin/memory_todo_skill_tools.rs` | ~520 | 中 |
| 1.9 | MCP 参数结构（2943–4537） | `mcp/params_*.rs`，跟随各领域 | ~1600 | 中（新增参数的 PR 必然冲突，但解决办法是机械的：把字段加到新文件里） |
| 1.10 | REST：认证和中间件、launch、sessions、hooks、plan、memory（11776–13513，以及 2889–2940） | `transport/*.rs` | ~1950 | 中到高（12k–13k 段是近月改动最多的区域） |
| 1.11 | directives(13902–14870)、reports(14871–16040) | `collaboration/directives.rs`、`collaboration/reports.rs` | ~2140 | 中 |
| 1.12 | 状态查询和 wait(1195–1582)、会话 I/O 工具(8930–9179) | `session/status_wait.rs`、`session/io_tools.rs` | ~640 | 中 |
| 1.13 | binding、协作、plan 工具（9436–10103） | `collaboration/binding_tools.rs`、`collaboration/plan_tools.rs` | ~670 | 高（#227、#228 仍在这一块迭代） |
| 1.14 | dispatch 和 launch：工具 6726–7336，辅助 300–718、5724–5974、13514–13901 | `dispatch/dispatch.rs`、`session/launch.rs` | ~1650 | 最高，放在阶段 1 最后 |
| 1.15 | 把 `start()` 里两个 listener 闭包（2262–2485）提成 `hooks/transition_listeners.rs::install(ctx, turn_notify)`，注册顺序不变 | | ~230 | 中（是函数提取而不是剪切粘贴，需要人工复核捕获的变量） |

每步的验证除了通用项，还要求：P0.1 快照不变、`core_tool_names_all_exist` 通过、include 进来的测试文件不动。阶段 1 结束后，主文件预计降到 1500 行以下。

### 阶段 2：接缝（行为不变，引入 trait）

| 步 | 范围 | 规模 | 风险 | 验证、回滚 |
|---|---|---|---|---|
| 2.1 | 新建 `ports.rs`，定义 `OrchestratorUi` 和 `TauriUi` 实现；把大约 20 个 emit 点和 4 处 `pending_queries` 往返改成走端口；事件名集中到常量模块 | ~400 | 中：事件名是前端契约，改漏一处就会静默失效 | 加一个 `RecordingUi` 假实现，断言事件名和 payload。revert 即可 |
| 2.2 | `OrchestratorNotifier`，包装 `NotificationService` 带 `&AppHandle` 的方法 | ~200 | 低 | 同上 |
| 2.3 | `LateServices` 惰性解析器，替换 13 种 `try_state` | ~250 | 中：必须保留惰性，避免因初始化顺序改变行为 | 对照 `lib.rs` 里 manage 的顺序 |
| 2.4 | `SessionCreator` 端口，`create_launch_session` 和 `open_terminal_tab` 改成依赖它 | ~200 | 中 | 现有的 launch_timeout、provenance 测试 |
| 2.5 | `BrowserControl` 端口 | ~250 | 低 | — |
| 2.6 | **AppState 去掉 `AppHandle`**（只剩端口实现持有），加 `AppState::for_test(fakes)`。core 服务用 `Database::new_in_memory()` 加临时目录 | ~300 | 中 | 这一步之后才能补第 5 节列的特征测试：路由 401/404、hook-event 状态跃迁、run_durable_dispatch 失败路径、驱动器端到端 |
| 2.7 | 窄上下文 `context.rs`；把 `ReportRuntime`、`DirectiveRuntime` 并进 `CollabCtx`；自由函数逐步改签名 | 多个小 PR，各 100–300 | 低 | — |
| 2.8 | 合并 REST 和 MCP 两份 launch，抽成 `LaunchService::launch(LaunchSpec)` | ~500 | **高**：先用特征测试锁住两条路径现在的差异（限流、响应形状、history 写入、parent 推导），再合并 | 可以先放进 feature flag 或保留旧函数一个版本 |

### 阶段 3：迁移到 core 和 daemon

| 步 | 范围 | 规模 | 风险 |
|---|---|---|---|
| **3.1【关键：这一步让驱动器可以迁入 daemon】** | 把 `run_driver`、`advance_one`、`dispatch_job`、`notify_approval`、`finish_owned_parent`、`emit_changed`（`workflow_tools.rs:379–562`）搬到 `cc-panes-core/src/services/workflow_driver.rs`。它只依赖 `WorkflowService`、`TaskBindingService` 和三个端口：`WorkflowDispatcher { dispatch(job) -> Result<binding_id> }`、`EventEmitter`（已有）、`WorkflowNotifier`。桌面端用 `run_durable_dispatch` 实现 dispatcher。同时把 `recover_claims` 改成只回收 `updated_at` 早于 N 分钟的 claimed 任务（年龄护栏，不需要迁移） | ~400 | 中。验证：用假 dispatcher 跑完整工作流（审批、并发池、失败、恢复） |
| 3.2 | report 和 directive 队列的纯逻辑、wait 观测搬到 `cc-panes-core::orchestration` | ~1200 | 中 |
| 3.3 | 启动管线核心搬到 core 的 `session_launch`，带 `LaunchEnvironment` 端口（密钥、信任、placement 通告）。**这一步让 daemon 也能派发** | ~1500 | 高。和 terminal_service 的拆分错开做 |
| 3.4 | cc-panes-api 只承载路由常量和 DTO 契约；如果 daemon 不挂共享路由，就继续保持空壳 | ~200 | 低 |

### 4.5 子计划：workflow 驱动器迁入 daemon

**先讲清楚一个判断：只搬驱动器不够。** 桌面不在时：
- worker 收尾用的 `update_task_binding` 是一个 MCP 调用，URL 是固定端口 47821/47822（`orchestrator_manifest.rs:24`），由桌面监听；
- hook 也发往桌面；
- `record_terminal_exit` 依赖桌面的事件监听（`lib.rs:770`）。

所以子任务的完成信号根本到不了 daemon，驱动器搬过去，工作流照样卡住。真正能让工作流离开桌面继续推进的最小集合是：驱动器、worker 汇报入口、建会话、PTY 退出到 binding 的回写。下面按这个目标分步。

| 步 | 内容 |
|---|---|
| W0（ADR） | 在两条路线里选一条。**A**：daemon 宿主驱动器，并提供一个最小 worker 面。**B**：daemon 常驻占用编排固定端口，充当前门；桌面通过 control WS 注册成 UI 提供者，仅 UI 类工具（browser、panes、open file）转发给桌面，桌面不在就报"桌面未运行"。**推荐 B 作为终态**：CLI 会话里的 MCP URL 是启动时写死的，没法在两个进程之间切换，A 的 worker 面没有办法被已在运行的会话访问到 |
| W1 状态归属 | 新建 `orchestration_leases(name, owner_kind, pid, started_at, heartbeat_at, epoch)` 表，由桌面迁移创建。只有持有租约的一方运行 `recover_claims` 和派发；心跳 10 秒，超过 30 秒视为过期可接管。**不加租约就让两个进程同时跑驱动器是危险的**：B 进程的恢复逻辑会把 A 进程正在派发、还没回执的 claimed 任务放回 pending，导致重复派发。3.1 的年龄护栏只是兜底 |
| W2 持久化 | daemon 以 follower 身份打开 data.db：不跑迁移，读取 schema 版本，只有落在自己支持的区间内才启用驱动器，否则让桌面继续驱动。WAL 支持多进程。**daemon 跑在 WSL 里、数据目录是 `/mnt/c` 的情况下不启用**：WAL 依赖共享内存，在 drvfs 上不安全（`main.rs` 的 `normalize_host_path` 说明 WSL daemon 存在） |
| W3 唤醒 | 桌面侧的 `create_workflow`、`approve_workflow_stage`（`commands/workflow_commands.rs:17`）改为调用 daemon 的 `POST /api/workflows/wake`；子任务终态通过 daemon 本地的 PTY 退出直接调 `record_terminal_exit`；其余情况靠 60 秒 tick 兜底 |
| W4 派发 | daemon 用 3.3 的 `session_launch` 加自己的 `LaunchEnvironment`：密钥沿用 follower 的钥匙串回退；Claude 目录信任写入需要搬过去或者跳过（**待确认**）。桌面不在时没人接 `orchestrator-launch-task` 事件，会话要等桌面启动后经现有 adoption 流程（docs/61，`terminal_commands.rs:512–590`）落成标签。需要验证 launch_history 和 provenance 足够让这些会话被正确采纳 |
| W5 桌面职责 | 编排 UI、审批按钮、通知展示（daemon 经 control WS 推 `workflow-changed` 和审批事件，复用 `ControlSessionNotifier` 的模式；桌面重连时拉一次快照补齐，参考 `identity_routes.rs` 的做法）；租约的后备持有者 |
| W6 版本兼容 | **新桌面 + 旧 daemon**：daemon 没有 `capabilities.workflowDriver`，桌面照旧自己驱动（即现状）。**新桌面 + 新 daemon**：daemon 持有租约，桌面驱动器待命，只监视租约。**旧桌面 + 新 daemon**（降级，或者 daemon 因有活会话暂缓换代，见 `terminal_daemon_lifecycle.rs:185`）：旧桌面不认租约。因此 daemon 只在当前连接的桌面声明了 `workflow_lease_v1` 时才驱动，一旦有不声明的桌面连上就立即让出。残留风险：旧桌面在连上 control WS 之前就已启动了自己的驱动器，这时只能靠年龄护栏和 CAS claim 兜底。所有新增的 status 字段都必须允许缺失（CLAUDE.md:355） |

---

## 5. 不要做的事、主要风险、需要先补的测试

**不要做：**
- 不要一次性把 AppState 改成嵌套结构或批量重命名字段。
- 搬移时不要改工具的名字、描述、参数 schema，也不要改 REST 路径和事件名。这些是前端、cli-hook、ctl、web、移动端的契约，由 P0.1 和 P0.3 守护。
- 不要在同一个 PR 里既搬代码又改逻辑或格式；不要对没碰的文件跑 rustfmt。
- 不要改变两个状态机 listener 的注册顺序（2436–2438）。
- 不要在加上租约之前让两个进程同时跑驱动器。不要让 daemon 跑迁移。不要在 WSL daemon 里通过 `/mnt/c` 打开 SQLite。
- 不要让 core 或 daemon 依赖 tauri；不要用 `std::thread::spawn`（clippy.toml 禁止）。
- 没有特征测试之前，不要合并 REST 和 MCP 两份 launch（2.8）。不要和 terminal_service 的 `create_session_with_outcome` 拆分同时进行。
- 不要和生产代码搬移同一个 PR 去改 `include!` 的测试布局（16045–16050）。

**主要风险：**
- **合并冲突**：近 30 天有 28 个 commit 碰过这个文件和子目录，近 60 天的改动在 0k–19k 全区间都有分布，12k–13k（REST 和建会话）、6k（派发）最集中。缓解办法：搬移用脚本按行号剪切，当天 rebase 当天合；提前公告几个小时的冻结窗口；正在进行的 PR 把改动重放到新文件里。
- **`+` 合并路由时同名静默覆盖**：P0.1 的计数测试防这个。
- **惰性服务定位换成注入后的初始化顺序**：2.3 用惰性解析器规避。
- **源码扫描测试和文件位置绑定**：主文件 16059 行、core `terminal_service.rs:9289`、`browser_service.rs:1168`、`terminal_daemon_event_bridge_tests.rs:103`。

**搬移之前必须先补特征测试的区域**（目前直接测试为零）：
- `handle_hook_event`(12866)；
- `start()` 里的 listener（turn_end 去重、60 秒慢工具计时、runner 的 `mark_exited_by_session`）；
- 全部 REST handler 和认证中间件；
- `run_durable_dispatch` 的 pipe-event 各阶段和失败回写；
- send_to_worker、ask_leader、answer_worker_permission、retry_task 这几个工具入口；
- AI 面板工具入口（注册表本身有测试）；
- workflow 的 `run_driver` 和 `advance_one`；
- plan REST(13224–13513)；
- `tab_messaging.rs`、`open_terminal_tab.rs` 本身（测试在外置文件里，但只覆盖部分）。

其中 REST、hook、驱动器这几项要到 2.6 之后才写得出来，所以 2.1–2.6 要排在 1.10、1.14、1.15 和阶段 3 之前，或者与它们交错推进。

---

## 6. terminal_service.rs 的顶层拆分建议

文件位置：`cc-panes-core/src/services/terminal_service.rs`，11631 行，加上子目录共 21831 行。

- **最大的单点**：`create_session_with_outcome` 一个函数就有 2969–5531 行，约 2560 行。按阶段拆成管线：
  - 启动规格解析（供应商环境、MCP/skills/hub、redact gateway、WSL/SSH）：约 2969–4280；
  - spawn：4280–4500；
  - 会话挂接（writer、reader、batch 线程注册）：4500–5531。
- **纯逻辑，可以直接成文件，而且测试较好（本文件有 137 个测试）**：
  - 状态类型和推断（677–960、1935–2197、7126–7414）放到 `status/`；
  - `ReplayBuffer`（959–1325）放到 `replay_buffer.rs`；
  - writer 和 Windows 输出清洗（1600–1935）放到 `output_io.rs`；
  - MCP/skill 选择辅助（200–550）放到 `launch/mcp_skills.rs`；
  - shell 检测（550–677）并入已有的 `shell.rs`。
- **impl 里其余方法按职责分组**：会话 I/O（write、submit、resize、kill，6040–6350）；输出和回放查询（6350–6740）；资源策略和内存（5798–6000）；编排信息和 hook 状态（6963–7100）。
- **测试**：7414–11631，约 4200 行，跟着代码一起拆。
- **另一个巨型文件**：`terminal_service/wsl_codex.rs` 有 4318 行，单独排期。
- **兼容提醒**：terminal_service 同时被 daemon 和桌面（in-process）使用。纯搬移不改协议，但旧 daemon 会长期在线，任何启动行为上的改动都要考虑新旧 daemon 并存（AGENTS.md:160–168）。

---

## 7. 尚未确认的点

- `LateServices` 里每种服务是在 builder 阶段还是 `setup` 阶段 manage 的，目前只核对了 WorkflowService（`lib.rs:2274`）。
- REST 和 MCP 两份 launch 的具体行为差异还没有逐行比对。
- daemon 自己读钥匙串在 macOS 上的授权弹窗归属（TCC）问题，以及 Claude 目录信任写入能不能放在 daemon 里做。
- daemon 在桌面不在时建的会话，能不能被现有 adoption 流程完整采纳（包括 placement 和 parent 关系）。
- 各区段的"冲突热度"是用近 60 天 diff hunk 的位置估的，hunk 用的是当时的行号，只能当近似值。

### 实施最关键的文件
- `src-tauri/src/services/orchestrator_service.rs`
- `src-tauri/src/services/orchestrator_service/workflow_tools.rs`
- `src-tauri/src/services/terminal_backend_state.rs`
- `cc-panes-core/src/services/workflow_service.rs`
- `cc-panes-core/src/services/task_binding_service.rs`
