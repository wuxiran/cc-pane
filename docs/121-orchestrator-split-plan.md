# CC-Panes Orchestrator 拆分计划（基于 `dev/v0.13.10` @ `a2f75e00`）

> 状态：阶段 0 与阶段 1 批次 1（1.1–1.5）已在 `refactor/orch-split` 分支完成；批次 2（1.6–1.8、1.16–1.19）已在叠加其上的 `refactor/orch-split-2` 分支完成；批次 3（T1、1.9、1.11、1.12）已在再叠一层的 `refactor/orch-split-3` 分支完成。批次 4（1.10、1.13、1.14、1.15）已在 `refactor/orch-split-4` 分支完成，阶段 1 至此全部完成（§4.1i）。批次 5（2.7 窄上下文 `CollabCtx`、2.8 合并两份 launch 为 `LaunchService`）已在 `refactor/orch-split-5` 分支完成（§4.1j）。执行记录与修订见 4.1–4.3（2026-12-13）。下文 1–3 节的行号是规划时基于 `a2f75e00` 的快照；4.3 的符号表按当前分支核对过。原规划：所有行号基于 `a2f75e00`，实施前需按当时代码重新核对。规模用 `wc -l`、`grep` 按 fn/impl 边界实测。主文件中 `#[cfg(test)] mod tests` 起始于 16041 行，这条线以前算生产代码，以后算测试。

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
- `base_tool_router + workflow_tool_router` 合并（6719–6722）说明可以按领域拆路由。rmcp 1.3.0（以 Cargo.lock 为准；早先误写成 1.8）的 `list_all()` 按名字排序（`rmcp-1.3.0/src/handler/server/router/tool.rs:418–421`），拆分不会改变工具列表顺序。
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
- 纯搬移的 commit 写进 `.git-blame-ignore-revs`。这些哈希在 squash 或 rebase 合入后都会失效：要么用 merge commit 合入，要么合入后按落地哈希更新文件（见 4.1）。
- 每个 PR 都跑：
  - `cargo clippy --workspace -- -D warnings`，不要接管道；如果非接不可，检查 `PIPESTATUS[0]`（CLAUDE.md:352）。
  - `cargo test -p cc-panes orchestrator`。
  - 涉及子模块时跑 `cargo test -p cc-panes --lib services::orchestrator_service`。
- 搬移 PR 的回滚一律是直接 revert 单个 commit。因为不改行为，revert 不影响数据。

### 4.1 批次 1（1.1–1.5）落地记录：与原规划的偏差

- **模块是扁平的 `#[path]` 模块，不是嵌套的 `ui::`/`admin::`**。文件放在 `orchestrator_service/ui/`、`orchestrator_service/admin/` 目录里，但声明是 `#[path = "orchestrator_service/ui/ai_panel.rs"] mod ai_panel;`，父模块里的路径是 `ai_panel::*`，不是 `ui::ai_panel::*`。这样调用点一行不改，可以纯搬移。后续 `transport/`、`session/`、`collaboration/` 等也沿用这种做法，目录只起归档作用；要不要改成真正的嵌套模块，放到阶段 1 结束后一次性决定。
- **多领域共用的辅助函数留在父模块**：`McpToolHandler::caller_launch_record`、`McpToolHandler::workspace_of_project` 被派发、协作和 AI 面板同时使用，批次 1 没有搬。它们随 1.14 再定去处（倾向留在主文件）。
- **参数结构体暂不跟着搬**：AI 面板（`McpOpenAiPanelParams`、`McpUpdateAiPanelParams`、`McpAiPanelIdParams`）、browser、runner、cursor bridge 的 `Mcp*Params` 仍在主文件，到 1.9 统一处理。原因是参数结构体会参与 schema 生成，和 1.9 一起搬可以只核对一次 golden。
- **测试共享夹具 `local_runtime`**：`admin/runner_tools.rs` 的测试通过 `super::super::tests::local_runtime` 引用主文件测试模块里的夹具，所以主测试模块里这个函数必须保持可见。在 T1（见 4.2）把共享夹具集中到 `#[cfg(test)]` 的 `orchestrator_service/test_support.rs`。
- **`.git-blame-ignore-revs` 里的哈希只在原样合入时有效**：squash 和 rebase 合入都会改变哈希。`refactor/orch-split` 必须用 merge commit 合入；如果做不到，合入后要用落地后的哈希更新这个文件（文件头注释也要相应改）。
- **护栏在批次 1 之后又加固了一次**（`refactor/orch-split` 上 1.5 之后的提交）：快照改为复用生产的 `router_for_surface` 和 `MCP_SURFACE_MOUNTS`；源码扫描改用 `syn` 并只认模块声明；P0.3 改成"路径+方法"清单；新增块内工具重名检查。仍未覆盖的是事件契约（P0.4）。

### 4.1b 批次 2（1.6–1.8、1.16–1.19）落地记录：与原规划的偏差

分支 `refactor/orch-split-2`，叠在 `refactor/orch-split`（批次 1）上。沿用批次 1 的约定：扁平 `#[path]` 模块（文件在 `session/`、`admin/`、`dispatch/`、`ui/`、`mcp/` 子目录，模块名扁平）、被搬项放宽为 `pub(super)`、父模块 glob 导入、测试随代码搬到新文件的 `#[cfg(test)] mod tests`。每个含工具的新文件一个 `xxx_tool_router`，在 `tool_router()` 里相加并登记进护栏 `sub_tool_routers()`。工具目录 golden 全程未变。

| 步 | 新文件（模块名） | 路由 | 偏差 / 说明 |
|---|---|---|---|
| 1.6 | `session/launch_runtime.rs`（`launch_runtime`） | — | `#[cfg(target_os = "windows")]` 属性、非 Windows 的 `resolve_wsl_launch_info` 桩、`#[cfg_attr(.., allow(dead_code))]` 原样保留；仅 Windows 用的 `canonical_project_path` 导入随迁。`local_runtime()` 夹具和 `default_dispatch_cwd_…` 测试留在主测试模块（runner 测试仍经 `super::super::tests::local_runtime` 引用）；8 个 `orchestrator_project_profile_*` 测试共用 `orchestrator_project_profile_workspace_service` 夹具，留给 T1 |
| 1.7a | `admin/launch_profile_tools.rs`（`launch_profile_tools`） | `launch_profile_tool_router` | 跨域的 `launch_profile_mcp_tools_are_registered_with_safety_schema`（同时断言 dispatch/launch 的 schema）、`core_surface_excludes_admin_tools`、`orchestrator_project_profile_yolo_gate_…` 留在主测试模块 |
| 1.7b | `admin/mcp_config_tools.rs`（`mcp_config_tools`） | `mcp_config_tool_router` | 辅助函数只在本文件用，保持私有，父模块不 glob 导入 |
| 1.8a | `admin/workspace_tools.rs`（`workspace_tools`） | `workspace_tool_router` | `make_task_binding_service` 夹具连同 `archived_workspace_still_blocks_launch_profile_deletion`（跨启动档）一起搬来，夹具不再跨文件共用；辅助函数保持私有 |
| 1.8b | `admin/memory_todo_skill_tools.rs`（`memory_todo_skill_tools`） | `memory_todo_skill_tool_router` | `parse_memory_scope` 被主文件 `McpMemory*Params::into_*` 调用，放宽为 `pub(super)`；无直接单测随迁 |
| 1.8c | `dispatch/task_status.rs`（`task_status`） | `task_status_tool_router` | 计划把它列在 1.8 但没给单独 PR，这里单独一个提交。`task_dispatch_status` 被主文件 `get_task_dispatch` 调用，放宽为 `pub(super)`。`TaskStatus`（1.10）、`TaskDispatchStatusResponse`（1.9 参数/响应结构）暂留主文件 |
| 1.16 | 6 个已有兄弟文件 | `open_terminal_tab_tool_router`、`create_worktree_tool_router`、`ssh_machine_tool_router`、`mesh_tool_router`、`bot_tool_router`、`github_tool_router` | 主文件删掉不再使用的参数结构体导入；`McpOpenTerminalTabParams` 仍被 `create_worktree.rs` 经父模块引用，保留 |
| 1.17 | `ui/files_panes.rs`（`files_panes`） | `ui_files_tool_router` | `query_frontend_panes`、`apply_pane_locations` 被主文件 `collect_plan_live_sessions` 调用，放宽为 `pub(super)` |
| 1.18 | `session/history_tools.rs`（`history_tools`） | `history_tool_router` | — |
| 1.19 | `mcp/handler.rs`（**`mcp_handler`**） | — | 扁平约定下 `handler` 太泛，模块名改为 `mcp_handler`，文件名按计划。`get_info` instructions 不在 golden 内，人工比对函数体逐字节相同 |

批次 2 之后主文件 13144 行，其中生产代码约 9894 行（`#[cfg(test)] mod tests` 之前），主测试模块约 3250 行。

给后续批次的提醒（批次 2 核对时发现）：
- **rustfmt 折行**：加 `pub(super)` 后超过 100 列的签名会被 rustfmt 折成多行，逐行比对会显示为"非搬移行"，需按 token 核对（只差 `pub(super)` 和换行）。
- **1.9**：主文件还剩 88 个 `Mcp*Params`（批次 2 之后约 2096–3685 行）。批次 1/2 已搬走领域（launch profile、MCP 配置、workspace、memory/todo/skill、files/panes、history、task status）的参数仍在主文件，1.9 可直接并入对应新文件。`TaskDispatchStatusResponse` 是夹在参数区里的响应结构，不是 `Mcp*Params`，别漏。
- **T1**：主测试模块里仍有跨域共享的夹具：`local_runtime`（`pub(super)`，`runner_tools` 测试引用）、`orchestrator_project_profile_workspace_service`（8 个 `orchestrator_project_profile_*` 测试，被测函数 `resolve_project_launch_context` 已在 `launch_runtime`）、`DirectiveTestBackend` / `directive_test_service` / `directive_test_runtime(_with_events)` / `register_directive_plan` / `test_pending_directive` / `RecordingPipeEmitter`（1.11 的大头）、`test_pending_report_worker`、`LaunchPromptTestBackend` / `SlowLaunchTestBackend` / `run_launch_timeout` / `launch_prompt_test_request`（1.14）、`make_session_restore_service`、`wait_test_status`（1.12）。
- **1.12**：`DEFAULT_SESSION_OUTPUT_LINES`、`decode_terminal_escapes`、`McpToolHandler::ccchan_say_impl` 仍在主文件，会话 I/O 工具仍在 `base_tool_router`。

### 4.1c 批次 3（T1、1.9、1.11、1.12）落地记录：与原规划的偏差

分支 `refactor/orch-split-3`，叠在 `refactor/orch-split-2`（批次 2）上。约定同 4.1/4.1b：扁平 `#[path]` 模块、被搬项放宽为 `pub(super)`、父模块 glob 导入、测试随代码搬到新文件的 `#[cfg(test)] mod tests`（需要共享夹具的新文件测试模块用 `use super::super::test_support::*; use super::*;`）。每步后 `cargo clippy --workspace -- -D warnings`、`cargo fmt --all --check`、`cargo test -p cc-panes --lib orchestrator`（283 个，按测试函数名比对集合无增减）均通过，工具目录 golden 全程字节不变；每个提交另做 removed-vs-added 的 token 级比对（剔除 `pub(super)` 后，差异只剩新文件头注释、`#[path]`/`mod`/`use` 声明和路由登记）。批次末 `cargo test -p cc-panes --lib` 全量 1043 通过。

| 步 | 新文件（模块名） | 路由 | 偏差 / 说明 |
|---|---|---|---|
| T1 | `test_support.rs`（`test_support`，`#[cfg(test)]`） | — | 搬了 `wait_test_status`、`LaunchPromptTestBackend`、`make_session_restore_service`、`ReclaimEvent`/`SlowLaunchTestBackend`/`run_launch_timeout`、`launch_prompt_test_request`、`DirectiveTestBackend`（含 inherent 方法）、`directive_test_service`、`register_directive_plan`、`RecordingPipeEmitter`、`directive_test_runtime(_with_events)`、`test_pending_directive`、`orchestrator_project_profile_workspace_service`、`test_pending_report_worker`、`local_runtime`。函数体不变，只加 `pub(super)`（含被测试直接读写的结构体字段）；`SlowLaunchTestBackend` 只被 `run_launch_timeout` 用，保持私有。主测试模块 `use super::test_support::*;`（`include!` 的 6 个文件因此无需改动），runner 测试改为 `super::super::test_support::local_runtime` |
| 1.9a | 并入已有领域文件 | — | workspace（8）、memory/todo/skill（10 + 3 个 `impl McpMemory*Params`）、files（3）、browser（9）、runner（10 + `From<McpUpsertRunnerProfileParams>`）、history（3）、MCP 配置（5）、launch profile / runtime config / CLI launcher（11）、AI 面板（4）、cursor bridge（1）、task status（`McpGetTaskStatusParams`、`TaskDispatchStatusResponse`）。统一插在各文件 `#[tool_router]` 之前；节标题注释（`// ===== Runner Registry Params =====` 等）随首个结构体搬走。只在本文件用的保持私有；出现在 `pub(super)` 函数签名里的（launch profile 的 10 个）因 `private_interfaces` 放宽为 `pub(super)`（含字段）。主文件不再用 `memory_todo_skill_tools` 的任何项，删掉其 glob 导入 |
| 1.9b | `mcp/params_dispatch.rs`（`params_dispatch`）、`mcp/params_session.rs`（`params_session`）、`mcp/params_collaboration.rs`（`params_collaboration`） | — | `McpLaunchTaskParams` 连同前面隔一空行的 `/// MCP 工具参数` 文档注释一起搬（它挂在该结构体上，会进 schema 描述）。`params_session` 含 `notification_metadata_schema`、`From<McpTriggerNotificationParams>`；`params_collaboration` 含 `McpGetTaskDispatchParams`、TaskBinding/协作与 plan 参数。三个文件全部 `pub(super)`（含字段），父模块 glob 导入。会话 I/O 参数没有等 1.12 并进 `io_tools.rs`，避免二次搬移 |
| 1.11a | `collaboration/directives.rs`（`directives`） | — | 「leader directive 补投队列」整段连续搬移，连同 7 个 directive 单测。`DirectiveTarget`、`DirectiveEnqueueResult`、`DiscardedDirective` 虽不被外部点名，但字段被外部读或出现在 `pub(super)` 签名里，一并放宽；已是 `pub` 的 `PendingDirective` 只放宽字段 |
| 1.11b | `collaboration/reports.rs`（`reports`） | — | `LeaderReportResult` 到文件末尾的「worker report 补投队列」、DSH leader、`send_worker_report_to_leader_*` 在 1.11a 之后是连续一段，整体搬移，连同 14 个 report 单测（含 `sanitize_pty_line`、`PendingFlushAction`、`LeaderReportResult` 序列化）。`PendingEnqueueResult`、`PendingReportBatch`、`DroppedPendingReport` 同上放宽。`pipe_workspace_id`/`PipeEventSpec`/`emit_pipe_event` 按 4.3 留在父模块（1.14） |
| 1.12a | `session/status_wait.rs`（`status_wait`） | — | 按 4.3 搬了 `adjust_session_status_info_for_query` 到 `query_session_status_for_automatic_submit`；`backend_call_for_state`、`backend_call`、`caller_launch_id_from_extensions`（夹在中间）留在主文件。8 个单测随迁；`AtomicUsize` 只被这些测试用，导入随迁，主测试模块导入相应收窄 |
| 1.12b | `session/io_tools.rs`（`io_tools`） | `session_io_tool_router` | `base_tool_router` 里「PTY Control Tools」整段（10 个工具）+ `DEFAULT_SESSION_OUTPUT_LINES` + `decode_terminal_escapes`（REST `handle_write_to_session` 仍在用，`pub(super)`）+ `McpToolHandler::ccchan_say_impl`（单独一个 `impl` 块，私有）+ `decode_terminal_escapes_cases` 单测。路由在 `tool_router()` 相加并登记进护栏 `sub_tool_routers()`。REST 侧的 `normalize_ccchan_say`/`emit_ccchan_say` 属 1.10，未动 |

批次 3 之后主文件 **7215 行**，其中生产代码 **5627 行**（`#[cfg(test)] mod tests` 之前），主测试模块约 1588 行。新文件：`test_support.rs` 707、`mcp/params_*` 共 570、`directives.rs` 1171（生产 879）、`reports.rs` 1662（生产 1279）、`status_wait.rs` 624（生产 351）、`io_tools.rs` 388（生产 355）。

批次 3 核对时发现、留给后续的事项：
- **预先存在的测试告警**：主测试模块的 `use crate::models::WorkspaceCliEnvironmentDefaults;` 自批次 2 的 1.6 起已无人使用（`cargo test` 有 1 条 unused import 告警；`clippy` 不带 `--all-targets` 所以没拦）。本批没动它，下一个非纯搬移提交顺手删掉。
- **孤儿节标题注释**：主文件 `// ============ MCP Server 层 ============` 下面残留 `// ---- Workspace/Todo/Memory/Skill/File/PTY Control/Launch History MCP 参数 ----` 等空节标题（它们与结构体之间隔着空行，纯搬移时按"不属于任何项"处理，留在原地）。可在下一个非纯搬移提交里删除。
- **`--all-targets` 的 clippy 在仓库里本来就不干净**（测试/示例里的 `std::thread::spawn`、`type_complexity` 等），所以验证一律用 `cargo clippy --workspace -- -D warnings`；搬移只额外核对了 test 构建无新增告警。
- **`include!` 的 6 个测试文件仍在主测试模块**：它们依赖 `test_support` 的夹具和 directives/reports 的 `pub(super)` 项，按第 5 节单独一个 PR 处理时，可分别搬到 `directives.rs`/`reports.rs`/`tab_messaging.rs`/`open_terminal_tab.rs` 的测试模块。

#### 给阶段 2（2.1–2.6）的具体提示

**主文件剩余生产代码（5627 行）大致构成**：数据模型与派发辅助（约 190–650，1.10/1.14/2.1）、`AppState`/`StartLocks`/`backend_call*`（650–775，留）、`OrchestratorService` 与 `start()`（775–1557，1.15/2.x）、`build_router` 与 MCP 中间件（1558–1766，1.10）、`McpToolHandler` 结构与核心方法（1767–2243，含 dispatch plan/binding 辅助，1.14）、`base_tool_router`（2244–3487：只剩 `dispatch_task`/`run_durable_dispatch`/`launch_task`（1.14）和 binding/协作/plan 工具（1.13））、`collect_plan_live_sessions`、路径白名单、REST（3518–5297，1.10）、启动 prompt 与建会话（5298–5627，1.14）。

**`app_handle` 出现次数（按行计，只算生产代码）**：主文件 **50**，子模块 **54**，共 104（第 2.1 节 72 是规划时按另一口径数的，以此为新基线）。
- 主文件 50：
  - `AppState` 字段声明 1；
  - `start()` **24**（状态通知、`update_orchestrator_status`、listener 闭包、runtime 线程、各类 spawn 的句柄克隆；2.2/2.3/2.6 的主战场）；
  - `build_router` **5**（`McpHubService` 的 `try_state` 1 + 交给 acp/mesh/automation/provider-export 子路由 4；2.3/2.6）；
  - MCP `launch_task` **3**（`create_launch_session` 传参、backfill、emit `orchestrator-launch-task`；2.1/2.4）；
  - REST **12**：`handle_launch_task` 2、`handle_hook_event` 2（`HeavyCommandRecorder`/`SessionIndexService` 的 `try_state`）、`record_live_prompt` 1、`handle_session_started` 1、`handle_session_identity_cleared` 1、`handle_plan_tag` 1（这四处都是 emit）、`handle_trigger_notification` 1、`handle_ccchan_say` 1、`emit_ccchan_say` 2；
  - 建会话 **5**：`create_launch_session` 3、`create_backend_session_with_deadline` 2（2.4 `SessionCreator`）。
- 子模块 54：`ui/browser_tools.rs` 25（其中 12 处 `.state::<Arc<BrowserTabManager>>`，2.5）、`ui/files_panes.rs` 5（emit + `pending_queries` 往返，2.1）、`admin/runner_tools.rs` 3、`bot_tools.rs` 3、`workflow_tools.rs` 3、`dispatch_attribution.rs` 2、`github_tools.rs` 2、`lifecycle.rs` 2、`open_terminal_tab.rs` 2、`session/io_tools.rs` 2（`ccchan_say_impl` 把句柄交给主文件的 `emit_ccchan_say`，2.1；`trigger_notification` 调 `NotificationService::trigger(&AppHandle, …)`，2.2）、`ui/ai_panel.rs` 2、`mesh_tools.rs` 1、`tab_messaging.rs` 1、`transfer_tools.rs` 1。
- **本批新建的 `directives.rs`、`reports.rs`、`status_wait.rs` 里没有 `app_handle`**：它们只经 `DirectiveRuntime`/`ReportRuntime`/`AppState` 的 backend、状态机、binding、pipe-event 字段工作，2.7 把两个 Runtime 并进 `CollabCtx` 时不涉及 Tauri 端口。

**主文件生产代码里剩下的 emit 点（2.1 / P0.4 要覆盖）**：`orchestrator-launch-task` 2 处（MCP `launch_task`、REST `handle_launch_task`），`record_live_prompt`、`handle_session_started`、`handle_session_identity_cleared`、`handle_plan_tag` 各 1 处，`emit_ccchan_say` 1 处，以及 `start()` 内经 `update_orchestrator_status` 的状态事件。`try_state` 6 处：`start()` 3（`CursorBridgeHub`、`NotifyPopupService`、`HeavyJobGateState`）、`build_router` 1（`McpHubService`）、`handle_hook_event` 2（`HeavyCommandRecorder`、`SessionIndexService`）。`pending_queries` 在主文件只剩 `AppState`/`OrchestratorService` 的字段与访问器，往返使用方都已在子模块（`files_panes`、`browser_tools`、`tab_messaging`）。

### 4.1d 批次 3 审阅（Codex）留给阶段 2 的要点

- **公开导出**：批次 3 曾让 `PendingDirective`、`PendingDirectiveMap`、`PendingWorkerReport`、`PendingReportMap` 失去 `services::orchestrator_service::*` 下的公开路径，已在主文件用 `pub use directives::{..}` / `pub use reports::{..}` 补回。后续搬移公开项时同样要显式 `pub use`。
- **golden 之外的 serde 行为**：输入 schema 快照看不到 `serde(skip)`+`schemars(skip)` 的内部字段（如 `mcp/params_dispatch.rs`），也看不到 `TaskDispatchStatusResponse` 这类响应结构。阶段 2 补响应 JSON 键名测试和直接反序列化测试（跳过、默认值、别名）。
- **2.1/2.2**：`RecordingUi` 要断言前端往返的请求关联、先登记 pending 再发事件的顺序、5 秒超时、发送失败与迟到回复的清理（`ui/files_panes.rs`）；通知端口保留默认 `source = "mcp"` 与错误返回（`session/io_tools.rs`）。
- **2.3**：`LateServices` 必须保持惰性和 fallback（如 `McpHubService` 缺失时的回退），覆盖「尚未注册 → 随后注册」「持续缺失」两种情况，不能在构造期一次性解析或永久缓存缺失结果。
- **2.4**：`SessionCreator` 的 fake 只替换后端创建边界，测试仍要走真实的 deadline、取消、晚到成功回收，以及按 `reused_existing` 区分释放旧会话与终止新会话的分支。
- **2.5**：`BrowserControl` 返回成功仍须代表 webview 已就绪（前端创建超时后由后端补建），不能只建了标签记录就返回。
- **2.6**：`AppState::for_test` 与两个 collaboration runtime 必须共享同一组 `Arc`、队列、锁和缓存；沿用 `test_support.rs` 的内存库加临时目录模式，临时目录活到测试结束，不启动真实桌面服务。
- **1.10 / 1.13 / 1.14 / 1.15 前置测试**：1.10 补请求级测试（鉴权、token 轮换、401/404/405、middleware 顺序、hook 状态跃迁）；1.13 保护 TaskBinding 更新、report revision、自动汇报与权限/回答/重试/发送的先后关系；1.14 保护 durable receipt、状态写入、spawn 失败、取消、provenance 与晚到成功回收，REST/MCP 两条启动路径的差异留到 2.8；1.15 保持 listener 注册顺序、共享的 turn_end 去重状态、runner 退出记账，以及 ToolRunning 60 秒后对同一 tool_use_id 的复查。

### 4.1e 阶段 2A（2.1–2.3）落地记录

分支 `refactor/orch-p2a`，基于 `dev/v0.13.10` @ `40bb6063`（批次 1–3 已合入）。与 2.4/2.5（`SessionCreator`、`BrowserControl`，另一分支并行）分开做：本批不动 `ui/browser_tools.rs`、`create_launch_session`、`create_backend_session_with_deadline` 和 `open_terminal_tab.rs` 的建会话部分；AppState 只在 `app_handle` 后面追加 `ui`、`notifier`、`late_services` 三个字段，不调整已有字段顺序，`app_handle` 保留到 2.6。每步后 `cargo clippy --workspace -- -D warnings`、`cargo fmt --all --check`、`cargo test -p cc-panes --lib` 均通过（1043 → 1068 → 1071 → 1074），工具目录 golden、REST inventory 和扫描护栏全程未改。

| 步 | 端口（`orchestrator_service/ports.rs`，扁平 `#[path]` 模块 `ports`） | 经端口的调用点 | 说明 |
|---|---|---|---|
| 2.1 | `OrchestratorUi`（`emit_json`/`emit_json_to`/`pending_queries`/`ccchan_say`/默认方法 `announce_launch`）+ `TauriUi`；`impl dyn OrchestratorUi` 上的 `emit`/`emit_to`/`query_frontend`；`events` 常量模块；`deliver_frontend_reply` | `files_panes`（open/close file、open folder、`list_open_files`→`query_open_files`、`query_frontend_panes`）、`tab_messaging::query_frontend`、AI 面板 change+回执与 close、`gh_pr_merge` 确认框（`confirm_merge_with_user` 改为自由函数）、`update_orchestrator_status`、`workflow-changed`、`bots-changed`、`orchestrator-launch-task`（MCP/REST/`open_terminal_tab`）、`history-updated` ×2、`plan-recorded`、`session-last-prompt`、ccchan say；`respond_orchestrator_query` 改用 `deliver_frontend_reply` | payload 先 `serde_json::to_string` 再 `emit_str(_to)`，与原 `emit(&payload)` 逐字节一致（serde_json 未开 `preserve_order`，`Value` 本就按键排序；结构体按声明序）。往返统一为 `FrontendQuery { event, target, request_id, timeout, on_emit_error }`：先登记 pending 再 emit；`OnEmitError::KeepWaiting`（`list_open_files`、`list_panes`/`message_tab`，原来忽略发送错误照等超时）与 `Abort`（plan reconcile、AI 面板、gh 确认、browser 可用）两种发送失败语义都保留；超时清理 pending，迟到应答被丢弃。各调用点的错误串、超时（5s / 2s / 1.5s / 180s）与日志不变。旧常量 `ORCHESTRATOR_STATUS_CHANGED_EVENT`、`WORKFLOW_CHANGED_EVENT`、`PANES_QUERY_EVENT` 保留为 `events::*` 的别名。`bots-changed` 由 `bot_tools::emit_bots_changed` 复刻 `bot_service::emit_changed`（含 `webview_emits_allowed` 闸），后者仍给 bot_service/im_bridge/bot_mesh 用 |
| 2.2 | `OrchestratorNotifier`（`trigger`/`turn_end`/`waiting_input`/`error`/`session_exited`/`slow_tool`）+ `TauriNotifier`（持 `AppHandle`、`NotificationService`、`SettingsService`）；`trigger_with_default_source` | `start()` 状态机 listener（含 ToolRunning 60 秒复查）、MCP `trigger_notification`（抽成 `io_tools::mcp_trigger_notification`）、REST `/api/notifications/trigger`、workflow 审批通知 | 默认 source 仍由调用方给：MCP `"mcp"`、REST `"api"`、workflow 自带 `"workflow"`；错误串原样返回 |
| 2.3 | `Late<T>`（`Fn() -> Option<Arc<T>>`，`get()` 每次现查、不缓存）+ `LateServices`（13 种） | `start()`：CursorBridgeHub、NotifyPopupService（listener 每次跃迁现查）、HeavyJobGateState；`build_router`：McpHubService；`handle_hook_event`：HeavyCommandRecorder、SessionIndexService；子模块：WorkflowService、BotService（bot_tools、dispatch_attribution）、AcpChatService、BotMeshService、TransferService、DeviceTokenService、GithubCliService | 回退（McpHubService/CursorBridgeHub/HeavyJobGateState/TransferService 自建）仍在原调用点、原时机发生，不写回解析器。`BrowserTabManager` 的 `.state::<>` 归 2.5 |

**测试**：`test_support.rs` 新增 `RecordingUi`（记录 target/event/原始 JSON 文本/emit 时刻的 pending id；可配置发送失败、emit 内同步应答、丢弃发送端）与 `RecordingNotifier`。`ports.rs` 的 `mod tests` 共 31 个：事件名常量逐个断言字面量（P0.4）；launch/open-file/close-file/open-folder/gh 确认框按原始 JSON 文本断言键名与顺序，AI 面板、状态、workflow、bots、last-prompt、history-updated ×2、ccchan 断言 payload；往返语义用 `start_paused` 断言「先登记后发」、5 秒（AI 面板 1.5 秒、gh 180 秒）超时、超时与 Abort 发送失败都清理 pending、KeepWaiting 发送失败照等满超时、迟到/重复应答被丢弃、发送端丢弃报「通道已关闭」；通知默认 source 与错误串；`Late` 的「尚未注册→随后注册」「持续缺失每次现查、构造时不解析」「回退不顶替之后注册的正品」。

**`app_handle` 出现次数（按行计，生产代码，口径同 4.1c，含注释行）**：主文件 50 → 31（2.1）→ 26（2.2）→ **20**；子模块 54 → 38 → 36 → **30**。剩下的：
- 主文件 20（其中 1 行是 `late_services` 字段的文档注释）：`AppState` 字段 1；`start()` 6（参数、构造 `TauriUi`/`TauriNotifier`/`LateServices`、AppState 初始化、`PipeEventService` 的 `TauriEmitter`）；`build_router` 交给 acp/mesh/automation/provider-export 子路由 4（2.6）；MCP `launch_task` 2（`create_launch_session` 传参、launch-history backfill）与 REST `handle_launch_task` 1（2.4）；`create_launch_session` 3、`create_backend_session_with_deadline` 2（2.4）。
- 子模块 30：`ui/browser_tools.rs` 25（2.5）、`admin/runner_tools.rs` 3（`create_session_with_recovery`，建会话，随 2.4/2.6）、`open_terminal_tab.rs` 1（建会话，2.4）、`ports.rs` 1（文档注释）。
- `try_state` 在生产代码里只剩 `ports::Late::from_tauri` 一处（browser 的 `.state::<>` 除外）。

**留给 2.4–2.6**：browser 往返可直接用 `state.ui.query_frontend(FrontendQuery { target: Some(events::MAIN_WINDOW), on_emit_error: OnEmitError::Abort, .. }, &event)`，事件名请加进 `ports::events`；2.6 去掉 `app_handle` 时，`start()` 里的端口构造就是组合根，`AppState::for_test` 直接塞 `RecordingUi`/`RecordingNotifier`/`LateServices`（用 `Late::new(|| None)` 或测试槽位）。

**审阅后补充（Codex 审阅 "Approve with nits"，新增提交，不改历史；1074 → 1091 测试）**：
- S1 `RecordingUi` 的自动应答 / 丢弃发送端只针对本次 payload 的 `requestId`/`deliveryId`；新增 `reply(id)`、`fail_emits_for(id)`。补并发关联测试：逆序应答各拿各的、错误 id / 重复应答不影响另一个、一个超时或 Abort 发送失败不动另一个的 pending。
- S2 抽出 `tab_messaging::query_tab_locations_for_enrich`（list_sessions 与派发方标签解析共用 2 秒），超时断言一律用字面值（1500ms / 2s / 5s / 180s），AI 面板发送失败断言零虚拟时间（Abort）。
- S3 `bots-changed` 只剩 `bot_service::emit_changed_via(emit 闭包)` 一份策略，`emit_changed(&AppHandle)` 与端口路径 `bot_tools::emit_bots_changed` 都委托它；`ports::events` 不再登记 `BOTS_CHANGED`。上表 2.1 行「复刻」一句已过时。
- S4 REST 通知抽出 `rest_trigger_notification`，测试直接调它，默认 `"api"` 不由测试传入。**TODO（2.6）**：`LateServices` 的生产接线测试（`build_router` 时 McpHubService 的解析时机等）等 `AppState::for_test` 落地再补。
- S5 固定 JSON 契约：`plan-recorded`（抽 `plan_recorded_payload`）、AI 面板 close（抽 `ai_panel_closed_event`）、状态事件手写期望文本、history-updated 原始文本、`TaskDispatchStatusResponse` 顶层键名、`McpLaunchTaskParams` 的 `serde(skip)` 内部字段 / 默认值 / 无 snake_case 别名。
- I1 端口 `emit`/`emit_to`/`announce_launch` 先按 Tauri 规则校验事件名再序列化，序列化失败文本为 `tauri::Error::Json` 的 `JSON error: …`。
- I3 测试拆到 `ports_tests.rs`（往返协议、请求关联）、`ports_contract_tests.rs`（事件契约、通知端口、`Late`）——均为 `ports.rs` 内的 `#[path]` 子模块——与 `test_support_recording.rs`（经 `test_support::*` 再导出）；各文件均 < 800 行。
- 变异检查（确认失败后已还原）：假实现改回「应答全部 pending」、逆序测试互换 id、`SESSION_ENRICH_TIMEOUT` 2→5 s、`AI_PANEL_DELIVERY_TIMEOUT_MS` 1500→5000、AI 面板 `Abort`→`KeepWaiting`、REST `"api"`→`"mcp"`，各自都有测试失败。

### 4.1f 阶段 2B（2.4、2.5）落地记录

分支 `refactor/orch-p2b`，基于 `dev/v0.13.10` @ `40bb6063`，与做 2.1–2.3 的分支并行。为避免冲突，端口不放 `ports.rs`，各自一个扁平 `#[path]` 模块：`orchestrator_service/session_ports.rs`（`session_ports`）、`orchestrator_service/ui/browser_control.rs`（`browser_control`），父模块 glob 导入。AppState 只在 `app_handle` 后面加两个**私有**字段 `session_creator: Arc<dyn SessionCreator>`、`browser_control: Arc<dyn BrowserControl>`，在 `start()` 构造；`app_handle` 字段保留到 2.6。每步后 `cargo clippy --workspace -- -D warnings`、`cargo fmt --all --check`、`cargo test -p cc-panes --lib`（2.4 后 1054、2.5 后 1061 通过）全绿，工具目录 golden 字节不变，REST inventory 与扫描器护栏通过。

| 步 | 端口 / 生产实现 | 改走端口的地方 | 特征测试 |
|---|---|---|---|
| 2.4 | `SessionCreator { create_session(&TerminalBackendState, request) -> AppResult<CreatedTerminalSession>（阻塞）; spawn_launch_history_backfill(..) }`；`TauriSessionCreator` 只持有 `AppHandle`，分别转调 `create_session_with_recovery` 和 `run_launch_history_backfill` | `create_backend_session_with_deadline`、`create_launch_session`（MCP `launch_task`、REST `handle_launch_task`、`open_terminal_tab`），`runner_tools::AppRunnerTerminal`；MCP `launch_task` 的 Codex backfill（条件抽成 `needs_codex_launch_history_backfill`，判断不变） | `session_ports.rs` 11 个：假创建者**只替换创建边界**，deadline、`cancel_launch`、晚到成功回收、凭证落库、provider 回退都走真实代码。用两个可区分的后端钉住身份：凭证查询、fail-closed 清理、超时回收落在**创建者交回的后端**，`cancel_launch` 和多行 prompt 的就绪探测/提交/旧会话 kill 落在 **AppState 当前后端**（后者是现状，记录在案不改）。覆盖：resolved provider 按字段回退并写进观测行；复用会话只写凭证不写观测行；凭证缺失时新建 kill(Unknown)/复用 release；创建失败原样上抛且无副作用；超时后新建按 LaunchTimeout kill、复用只 release、无 `launch_id` 不 cancel、晚到失败不回收、晚到成功不落凭证；多行 prompt 就绪提交与超时重建（第二次请求带位置参数 prompt）；backfill 条件真值表。超时测试的等待有上限（约 5s 真实时间），回收落错后端会失败而不是挂死（已用变异验证） |
| 2.5 | `BrowserControl`：与 `BrowserTabManager` 的 13 个方法一一对应，错误类型仍是 `AppResult`，工具输出文本不变；`TauriBrowserControl` 只持有 `AppHandle`，每次调用才取 `BrowserTabManager`（保持惰性） | `browser_tools.rs` 的 12 处 `.state::<Arc<BrowserTabManager>>()` 与所有 `&AppHandle` 传参；`ensure_browser_webview` 改收端口（1.5s 前端宽限 + 后端隐藏补建不变）；抽出 `browser_tab_id_from_response` | `browser_control.rs` 7 个：前端立即/宽限期内就绪不补建；宽限期满后按同一 tabId+URL 补建，返回 Background 时 webview 确实存在；补建发现已存在报 Frontend；补建失败上抛；应答 tabId 解析（空白/非字符串/缺失/非 JSON 均无效）；应答里的实际 tabId 原样到达端口。P0.2 源码扫描测试未改且通过 |

**`app_handle` 行数（生产代码）**：主文件 50 → 43（2.4：建会话 5、MCP `launch_task` 2、REST 1 改走端口，`start()` 构造 +1）→ 44（2.5 构造 +1）；`open_terminal_tab.rs` 2 → 1；`admin/runner_tools.rs` 3 → 0；`ui/browser_tools.rs` 25 → 2。端口实现文件本身：`session_ports.rs` 5、`ui/browser_control.rs` 17（这两处就是 2.6 之后唯一该持有句柄的地方）。

**剩下的直接使用（不属于 2.4/2.5）**：`browser_tools.rs` 的 2 处都是 emit（`orchestrator-open-browser-tab` 往返、`orchestrator-close-browser-tab`），`open_terminal_tab.rs` 的 1 处是 emit `orchestrator-launch-task`，主文件里 MCP/REST 两处 `orchestrator-launch-task` emit——全归 2.1 的 `OrchestratorUi`。

**给 2.1 合并时的提示**：`open_browser_tab` 的前端往返与 `ensure_browser_webview` 调用相邻，2.1 改往返时会和本批在同一函数里出现相邻改动，按两边都保留合并即可。`create_launch_session` 的 `app_handle: Option<AppHandle>` 参数已改成非 Option 的 `Arc<dyn SessionCreator>`，原 `None` 分支只在测试里用，移到 `test_support::BackendSessionCreator`。

### 4.1g 2A+2B 合并记录

2A（`refactor/orch-p2a`）与 2B（`refactor/orch-p2b`）都基于 `40bb6063`。在 2A 分支上先 `merge --no-ff origin/dev/v0.13.10`（布局条 `55087a6d`，无冲突），再 `merge --no-ff refactor/orch-p2b`；不 rebase、不 squash（`.git-blame-ignore-revs` 记着搬移提交的哈希）。

**冲突（3 处，均按「两边都保留」解决）**：
- `orchestrator_service.rs` 的 `AppState` 字段：`app_handle` 后依次为 2A 的 `ui`、`notifier`、`late_services`，再接 2B 的 `session_creator`、`browser_control`，共 5 个端口字段。
- `start()` 的 AppState 初始化：保留 2A 先构造的 `ui`/`notifier`/`late_services` 三个变量，加上 2B 的 `TauriSessionCreator`/`TauriBrowserControl` 两个构造器。
- 本文：§4.1e 在前、§4.1f 在后。

`open_terminal_tab.rs`、`test_support.rs`、MCP/REST `launch_task` 自动合并。逐一核过语义：三条启动路径都经 `session_creator` 建会话；凭证落库、deadline、超时回收、Codex backfill 都在；建会话成功后各只有一次 `ui.announce_launch`（`orchestrator-launch-task`）。`pending_queries` 仍是同一个 `Arc`：`TauriUi`、`AppState.pending_queries`、`respond_orchestrator_query` 共用一张表。合并后测试 1120 个，全部通过。

**浏览器事件改走 `OrchestratorUi`（合并后新增提交）**：`ports::events` 新增 `OPEN_BROWSER_TAB`（`orchestrator-open-browser-tab`）、`CLOSE_BROWSER_TAB`（`orchestrator-close-browser-tab`）。
- `open_browser_tab` 的往返抽成 `browser_tools::request_open_browser_tab`，用共享的 `query_frontend`：target `main`、超时 2 秒（`BROWSER_OPEN_REPLY_TIMEOUT`）、发送失败时 `Abort`。三种错误串与原来逐字相同。收尾仍交给 2B 的 `finish_open_browser_tab`（解析应答里的 tabId，再调 `ensure_browser_webview`），其 1.5 秒宽限期与这 2 秒分开计。P0.2 源码扫描测试未改。
- `browser_close` 抽成 `close_browser_tab_and_sync`：原生视图关闭成功后才 `emit_to("main", CLOSE_BROWSER_TAB, {"tabId"})`，两种失败的文本都不变。
- 测试放在 `ui/browser_events_tests.rs`（11 个，`#[path]` 子模块）。payload 按手写 JSON 文本逐字节断言，覆盖两种情况：可选字段齐全、可选字段省略。另外覆盖：先登记后发；超时恰为 2 秒，超时后清理 pending、丢弃迟到应答；Abort 零等待；通道关闭；两个并发请求逆序应答时，按 request id 各拿各的结果；往返与收尾连起来，工具结果带应答里的 tabId；关闭时先关原生视图再发事件；关闭失败不发事件；同步失败时的文本。事件名字面量断言加进了 `ports_tests`。测试 1120 → 1131，golden、REST inventory 和扫描护栏都没动。

**`app_handle` 出现次数（按行计，生产代码，口径同 §4.1c/§4.1e，含注释行）**：合并后主文件 14，子模块 25；浏览器事件改完后主文件 **14**，子模块 **23**，`ui/browser_tools.rs` 从 2 降到 **0**。剩下的出现位置：
- 主文件 14：`AppState` 字段 1；`late_services` 字段的文档注释 1；`start()` 8，包括参数、`TauriUi`、`TauriNotifier`、`LateServices::from_tauri`、AppState 初始化、`TauriSessionCreator`、`TauriBrowserControl`、`PipeEventService` 的 `TauriEmitter`；`build_router` 交给 acp/mesh/automation/provider-export 四个子路由的 State 4。
- 子模块 23：端口实现 `session_ports.rs` 5、`ui/browser_control.rs` 17，以及 `ports.rs` 的 1 行文档注释。所有 MCP/REST 工具体里已经没有直接用 `app_handle` 的地方。

**留给 2.6**：
1. 删掉 `AppState.app_handle` 字段。`start()` 就是组合根，在这里用 `AppHandle` 构造 5 个端口和 `TauriEmitter`。
2. 四个子路由的 State（`AcpBridgeState`、`MeshRouteState`、`AutomationRouteState`、`ProviderExportRouteState`）目前直接要 `AppHandle`。可以在 `start()` 里预先构造好放进 AppState，也可以给它们各自开端口。由 2.6 决定，不能留着从 `state.app_handle` 取。
3. 补上 `AppState::for_test`：直接塞入 `RecordingUi`、`RecordingNotifier`、`LateServices`（`Late::new(|| None)`）、`test_support::BackendSessionCreator` 和一个假 `BrowserControl`。之后就能在工具层端到端测试 `open_browser_tab`、`browser_close`，以及 §4.1e S4 留下的 `LateServices` 接线 TODO。
4. 范围外的说明：`commands/browser_commands.rs` 里有一处 `orchestrator-open-browser-tab` 字面量（Tauri 命令入口，不需要应答），不在 orchestrator 内，本批没有动。

### 4.1h 2.6 记录

分支 `refactor/orch-p26`，基于 `dev/v0.13.10` @ `e5d0f8d5`（2.1–2.5 已合入）。三个提交，每个提交后 `cargo clippy --workspace -- -D warnings`、`cargo fmt --all --check`、`cargo test -p cc-panes --lib` 都通过（1138 → 1149 → 1156）。工具目录 golden、REST inventory 和扫描护栏都没有改。

| 提交 | 内容 |
|---|---|
| `refactor(orchestrator): 2.6 移除 AppState.app_handle` | 删去 `AppState.app_handle` 字段。四个桥子路由（`AcpBridgeState`、`MeshRouteState`、`AutomationRouteState`、`ProviderExportRouteState`）选了改动最小的做法：在 `start()` 里预先构造，不给它们开端口。它们内部到处 `try_state`，开窄端口要改四个文件，不划算。`start()` 在调用 `build_router` 之前，用 AppState 的两枚令牌（同一份 `OrchestratorToken`，轮换照样可见）构造 `BridgeCredentials`，建好四个 `Router`，装进 `BridgeSubRouters { acp, mesh, automations, provider_export }` 交给 `build_router(state, heavy_jobs, bridge)`。`.nest_service("/acp" …)` 等四处挂载仍在 `build_router` 里，路径字面量不变，所以 P0.3 清单不用动。构造时机仍紧挨 `build_router`，在 runtime 线程里 |
| `test(orchestrator): 2.6 AppState::for_test 与端到端接线测试` | 新增 `test_support_app_state.rs`（经 `test_support::*` 再导出）。内容：`AppState::for_test(backend) -> TestApp`；全空的 `empty_late_services()`；`LateSlot<T>`，可以稍后注册，并统计解析次数；假浏览器 `TestBrowserControl`，记下补建和关闭。端口用 `RecordingUi`、`RecordingNotifier`、`TestBrowserControl`、`BackendSessionCreator` 和全空的 `LateServices`。其余服务一律用 `Database::new_fallback()` 内存库加 `TempDir`（`TestApp` 持有，活到测试结束），不起桌面服务。`pending_queries` 就是 UI 端口那一张表 |
| `refactor(orchestrator): 2.6 抽出状态通知 listener 并补 60 秒复查测试` | `start()` 里内联的「状态跃迁 → 状态回写 + 通知」listener 原样提成 `subscribe_status_notification_listener(state, turn_notify, spawn_timer)`，调用点仍在原位，先于 worker report 补投 listener。唯一的新参数是 `TimerSpawner`：生产传 `tauri::async_runtime::spawn`；测试传测试运行时的 `Handle::spawn`，这样暂停时钟才管得到 60 秒定时器。listener 在 hook/PTY 线程上同步回调，不能直接改成 `tokio::spawn`。这一步算是 1.15 的一部分，第二个 listener（worker report 补投）没有动 |

**新增测试（18 个，均做过变异检查：改坏接线确认失败，再还原）**：
- `app_state_tests.rs`：
  - `for_test` 的共享关系与 `start()` 一致：pending 表与 UI 端口是同一个；`ReportRuntime`/`DirectiveRuntime` 和 AppState 克隆用的是同一组 `Arc`。
  - MCP `launch_task`（2B 审阅遗留）。Codex 路径只经端口建一次会话；backfill 的起点早于建会话；之后派且只派一次 backfill，launch id、会话、启动目录都是实际值；launch_history 行已落库；`orchestrator-launch-task` 只发一次。Claude 路径不派 backfill。变异：去掉 `spawn_codex_launch_history_backfill_if_needed` 调用；把起点改到建会话之后取。两种都会失败。
- `ui/browser_events_tests.rs` 追加 3 个，经真实工具方法：
  - `open_browser_tab`：发给 `main` 并带 requestId，先登记再发；按应答里的实际 tabId（不是预分配的）补建 webview，结果也回这个 tabId。前端已建好时不补建。
  - `browser_close`：关闭成功才同步主窗口；关闭失败不发事件。
  - 变异：收尾改用预分配 tabId；`browser_close` 不再同步前端。两种都会失败。
- `app_state_wiring_tests.rs`（经 `build_router` 发真实请求）：
  - 四个桥子路由各挂在原来的前缀上。变异：互换 acp 和 mesh，测试失败。范围只到「`BridgeSubRouters` → `build_router` 挂载」：测试里四个子路由是桩 `Router`，`start()` 里用真实 `BridgeCredentials` 构造四个桥 State 的那段，以及令牌轮换后桥路由的请求级行为，都没有覆盖，排在 1.10 一起补（见 §4.2）。
  - REST `/api/notifications/trigger` 不给 source 时默认 `"api"`，给了就保留；端口报错时返回 400，带原错误串。变异：`"api"` 改成 `"mcp"`，测试失败。
  - `LateServices` 生产接线（关闭 §4.1e S4 的 TODO）：
    - 构造 AppState 时不解析任何惰性服务（解析器在构造前经 `for_test_with_late_services` 注入，见下方「审阅补充」）。`build_router` 只解析 `McpHubService`，只解析一次；之后的请求不再解析。范围仅限 AppState 结构体的组装：生产 `start()` 在拼 AppState **之前**已经经 `late_services.cursor_bridge_hub` 解析过一次（拿不到就自建），结果直接填进 `AppState.cursor_bridge_hub`。
    - 已注册就用注册的那一份，路由持有它。
    - 未注册时就地自建回退；之后才注册的不影响已经建好的路由，下一次 `build_router` 会拿到。
    - 变异：`build_router` 不再查解析器，两个测试都失败。
- `workflow_tools_e2e_tests.rs`：`WorkflowService` 未注册时报不可用；随后注册，同一份 `LateServices` 的下一次调用就能拿到；`create_workflow` 之后推进一步，首阶段进入审批，通知走端口，`source = "workflow"`，同时发 `workflow-changed`。变异：`"workflow"` 改成 `"mcp"`，测试失败。
- `session/status_listener_tests.rs`（真实 `SessionStateMachine`，暂停时钟）：
  - TurnEnd、WaitingInput、Error（带 error_type）、SessionEnd 分别映射到对应通知。
  - `pty-exit` 不通知。
  - turn_notify 标记跳过兜底 TurnEnd，新一轮开始时清标记。
  - 慢工具恰好 60 秒触发（59 秒时没有），只复查一次。
  - 工具已结束，或 tool_use_id 换了，都不通知。
  - `NotifyPopupService` 在每次跃迁时现查，注册之后的那次跃迁开始计时，退出时清掉。
  - 变异：60 改成 59 秒；去掉 tool_use_id 比较；去掉 turn_notify 跳过；popup 在订阅时解析一次；`pty-exit` 判断失效。五种各自都会失败。

**`app_handle` 出现次数（按行计，生产代码，口径同 §4.1c/§4.1e/§4.1g，含注释行）**：主文件 14 → **11**，**全部在 `start()` 里**：参数 1；`TauriUi`、`TauriNotifier`、`LateServices::from_tauri`、`TauriSessionCreator`、`TauriBrowserControl`、`TauriEmitter` 共 6；四个桥子路由 State 共 4。`AppState` 字段、文档注释和 `build_router` 里都已经没有。子模块仍是 23，都是端口实现本身：`session_ports.rs` 5、`ui/browser_control.rs` 17、`ports.rs` 1 行文档注释。主文件 7212 → 7251 行，多出来的是 `BridgeSubRouters`、`TimerSpawner`、listener 函数签名和测试模块声明。新增测试文件都不到 400 行。

**没做 / 留给后面的**：
- `start()` 本身仍然只能在 Tauri 里跑：两个 listener 的注册顺序，以及 `heavy_job_gate`、`cursor_bridge_hub` 两处回退（在 `start()` 里，取 `LateServices::from_tauri`）都没有测试覆盖。回退的逻辑没变，只是测不到。1.15 把 `start()` 拆成 `lifecycle.rs` 时，可以把「拿到 AppState 之后」的部分做成可测函数。
- REST 的 Router 请求级测试（401/404/405/限流、middleware 顺序、`handle_hook_event` 状态跃迁）、`run_durable_dispatch` 失败回写、REST/MCP 两份 launch 的差异特征测试，本批都没有做。`app_state_wiring_tests.rs` 里的 `test_router`/`send` 夹具可以直接复用。
- 桥子路由的生产构造（`start()` 里用 `BridgeCredentials` 建四个桥 State）和令牌轮换的请求级测试没有做，排在 1.10。本批的桥测试只覆盖 `BridgeSubRouters` → `build_router` 的挂载。

**审阅补充（Codex「Approve with comments」，无必改项）**：在原四个提交之后追加提交，不改历史。每个提交后 clippy、fmt、`cargo test -p cc-panes --lib` 都通过（1156 → 1156 → 1160 → 1160），golden、REST inventory 和扫描护栏没有改。
- `/mcp-hub` 接线测试原先发不带 `Accept` 的 GET，rmcp 1.3.0 直接回 406，请求根本到不了 `McpHubHandler`，「请求期不再解析」等于没测。改为带 Bearer、`Accept: application/json, text/event-stream`、`Content-Type: application/json` 的 MCP `initialize` POST（即生产 auth 中间件要求、`inject_mcp_accept_headers` 会补齐的那组头），断言 200、回 `mcp-session-id`、响应里有 Hub handler 的 instructions，然后才断言解析次数。`Arc::strong_count` 检查保留，另加一条：注册路由上 `initialize` 建出的会话持有的是已注册的那一份。变异：会话工厂改为每次新建 `McpHubService`，测试失败。
- 「构造期不解析」原先是在 `test_app()` 建好 AppState 之后才换上记录型解析器，看不到构造过程。新增 `AppState::for_test_with_late_services(backend, late_services)`，在构造前注入；`for_test` 改为委托它（传 `empty_late_services()`）。测试名改为 `app_state_construction_resolves_nothing_and_build_router_resolves_mcp_hub_once`，注释写明 `cursor_bridge_hub` 在生产 `start()` 里的解析时机（见上）。
- `status_listener_tests.rs` 追加 4 个：`DirectiveTestBackend` 覆盖 `apply_hook_status`，记下每次写回和写回时通知端口已收到的调用数，断言每次跃迁先写回、后通知；登记活跃 runner instance，分别验证 `pty-exit` 和 SessionEnd 两条 `mark_exited_by_session` 路径；从没有 tokio 上下文的 `std::thread` 触发 ToolRunning，验证注入的 spawner 仍把 60 秒复查排上运行时。变异：删写回、把写回挪到通知之后、删 `pty-exit` 的 `mark_exited_by_session`、删 SessionEnd 的 `mark_exited_by_session`、测试 spawner 换成依赖当前上下文的 `tokio::spawn`，五种各自只让对应的新测试失败。
- §4.2 的 middleware 顺序原先写反了，已按 `build_router` 实际代码更正（见 1.10 一条）。

### 4.1i 批次 4（1.10、1.13、1.14、1.15）记录

分支 `refactor/orch-split-4`，基于 `dev/v0.13.10` @ `89645c00`（2.1–2.6 已合入）。途中 `dev/v0.13.10` 合入 #244（agy 升级，改了 REST `handle_session_started` 与 `session_started_history_payload` 的签名），在 1.10 纯搬移**之前**以 merge commit `54eb672f` 并入（没有 rebase），所以纯搬移提交里的 `rest_hooks.rs` 已是新版代码。每个提交后 `cargo clippy --workspace -- -D warnings`、`cargo fmt --all --check`、`cargo test -p cc-panes --lib` 都通过（1160 → 1202 passed）；工具目录 golden 字节不变；REST inventory 与扫描护栏只扩充了模块清单，没有放宽断言。

**主文件生产代码（`#[cfg(test)] mod tests` 之前）**：5652（批次开始）→ 5682（合入 #244）→ 3665（1.10）→ 2965（1.13）→ 1488（1.14）→ **858**（1.15）。目标 < 1500 已达成。整个主文件 7251 → 1889 行。

| 步骤 | 提交（★ = 纯搬移，已登记 `.git-blame-ignore-revs`） | 去处 |
|---|---|---|
| 1.10 | `23798200` 抽出 `bridge_credentials`；`3c595c8e` 测试；★`7509fd03`；`9d5fc1f9` 护栏清单 | `transport/router.rs`（`transport_router`：`ApiError`、`TASK_QUEUE_PERMISSION_REQUEST_PATH`、`BridgeSubRouters`、`bridge_credentials`、`build_router`）、`transport/auth.rs`（`transport_auth`：两个 MCP 中间件、`verify_token`、`check_rate_limit`）、`transport/rest_launch.rs`、`rest_sessions.rs`、`rest_hooks.rs`、`rest_memory.rs`、`rest_plan.rs`；`TaskStatus` → `dispatch/task_status.rs`；`generate_token` → `lifecycle.rs`。随迁单测 8 个 |
| 1.13 | `d78dfe76` 测试；★`02698e94`；`2bc55b0e` 护栏清单 | `collaboration/binding_tools.rs`（`binding_tool_router`，11 个工具 + `task_binding_query_json`、`compact_task_bindings` 及 2 个单测）、`collaboration/plan_tools.rs`（`plan_tool_router`，8 个工具 + `collect_plan_live_sessions`） |
| 1.14 | `a2d87f21` 测试；★`cc2f03aa`；`d7b8c59b` 护栏清单 | `dispatch/dispatch.rs`（`dispatch`，`dispatch_tool_router`：派发辅助、pipe-event、`resolve_dispatch_plan`/`create_dispatch_binding`/`mark_dispatch_binding_*`、`dispatch_running_status`、`dispatch_task`、`run_durable_dispatch`，12 个单测）、`session/launch.rs`（`launch`，`launch_tool_router`：`parse_provider_selection`、`resolve_parent_session_from_caller`、`record_launching_task`、`launch_task`、`create_launch_session`、`ResolvedLaunchProvider`、`create_backend_session_with_deadline`、`submit_text_to_session`）、`session/launch_prompt.rs`（`launch_prompt`：prompt 常量与投递，2 个单测）。`base_tool_router` 搬空后删除 |
| 1.15 | `1e3606d6` 抽出补投 listener 与 heavy job 回退；`f1b24675` `install_transition_listeners`；`d8878b4a` 测试；★`dde52b4c`；`52d4e96d` 护栏清单 | `hooks/transition_listeners.rs`（`transition_listeners`：`install_transition_listeners`、`TimerSpawner`、`subscribe_status_notification_listener`、`subscribe_worker_report_flush_listener`）；`lifecycle.rs`：`OrchestratorService::start`（独立 `impl` 块）、`heavy_job_gate_or_passthrough` |

**与原规划的偏差**：
- **模块名**：平铺 `#[path]` 下与已有模块不冲突即可，用了 `transport_router`/`transport_auth`/`rest_*`、`binding_tools`/`plan_tools`、`dispatch`/`launch`/`launch_prompt`、`transition_listeners`。新 `#[tool_router]` 块都带 `vis = "pub(super)"`，在 `tool_router()` 合并、登记进 `sub_tool_routers()`。`tool_router()` 现在以 `dispatch_tool_router() + launch_tool_router()` 开头，再接原来的子路由，末尾追加 binding/plan；golden 按名字排序，不受影响。
- **纯搬移里的必要改动**（都写在提交说明里）：只加 `pub(super)`（含 `private_interfaces` 要求的 REST 请求体、`BridgeSubRouters` 字段、跨文件用到的方法与字段、被同级测试调用的工具方法）；`router.rs` 里 `super::mcp_hub_handler` 改为 `super::super::`；两个跨模块路由常量写成 `super::dispatch_retry::RETRY_PATH`、`super::worker_permissions::WAIT_PATH`，P0.3 扫描器按模块路径解析常量；随迁单测补 `use super::super::test_support::*`；1.14 删掉搬空的 `base_tool_router` 壳和无内容的「辅助函数」分节注释。纯搬移提交都用 token 级比对核过：删掉的 token 全部原样出现在新增里，新增多出的只有模块声明、`use`、文件头注释、`impl` 包装和 `pub(super)`。
- **公开路径**：`LaunchTaskRequest`、`LaunchTaskResponse`、`ProjectInfo`、`ProjectsResponse`、`ApiError`、`TaskStatus` 在父模块 `pub use`，原路径不变；外部 `orchestrator_service::` 引用（`services/mod.rs`、`commands/orchestrator_commands.rs`）不受影响。
- **1.15 的 `start()`**：没有按「拿到 AppState 之后」整段做成可测函数。只提出了两样能独立测的：两个 listener 经 `install_transition_listeners` 按固定顺序注册（补投任务与长工具复查共用注入的 spawner），`heavy_job_gate` 回退提成 `heavy_job_gate_or_passthrough`。`start()` 整体原样搬到 `lifecycle.rs`。runtime 线程里的 `spawn_workflow_driver`、`worker_supervision::install`、三个 level scan / transition consumer 的 spawn 以及四个桥 State 的构造仍在 `start()` 里，依赖 `AppHandle` 与真实运行时，没有测试。
- **测试放置**：新测试是 `#[cfg(test)]` 的平铺同级模块（`transport/router_tests.rs`、`transport/rest_tests.rs`、`collaboration/binding_tools_tests.rs`、`dispatch/dispatch_tools_tests.rs`、`hooks/transition_listeners_tests.rs`），请求级夹具在新的 `test_support_http.rs`（经 `test_support::*` 再导出）。

**新增测试（42 个）与变异结果**：
- 1.10（24 个，`router_tests.rs` 11 + `rest_tests.rs` 13）：每条 REST 路由缺令牌 / 错令牌 401 且无副作用（与 `EXPECTED_REST_ROUTES` 同步）、health 公开、JSON extractor 先于 handler 鉴权（415/422）、`/mcp` `/mcp-full` `/mcp-hub` 的 Bearer 与 `?token=`、令牌轮换下一请求生效、404/405、CORS 在鉴权外层且只回显本地 origin、10MB 体积上限、Accept 补齐、限流按端点分桶且在鉴权后校验前（hook-event 不限流）、桥凭证共享令牌句柄；launch 校验顺序与成功路径、task-status 404、projects 合并去重、会话 I/O、ccchan、hook-event 驱动状态机与通知 listener、惰性服务按请求解析、权限请求 204、session-started / identity-cleared、memory recall、plan-as-memory。14 种变异全部被抓住。
- 1.13（9 个）：终态新 revision 只自动汇报一次、report_to_leader 结果形状、ask_leader / answer_worker_permission / retry_task（熔断）/ send_to_worker 的入口校验与错误文本、空闲送达与忙时排队、「自动汇报 → 指令 → 提问」先后、CRUD 与 query fields/compact、plan 工具。8 种变异全部被抓住。
- 1.14（5 个）：dispatch 回执字段集合与 running 回写、子任务 worker 守则与 pipe 事件 queued → flowing → delivered、建会话失败回写 failed 与 failed 事件、校验失败不留痕、MCP launch_task 回执字段集合（与 REST 不同：多 `launchId`/`notice`/`profileId`/`providerId`/`providerAccountId`）。8 种变异抓住 6 种；存活的两种（最终回写去掉 status、去掉 metadata）在本地 claude 场景下与原代码等价：`mark_dispatch_binding_started` 已提前写 running，额外 metadata 建绑定时已落库。取消、超时回收、provenance、晚到成功回收沿用 `session_ports.rs` 与 `launch_timeout_*` 的已有覆盖。
- 1.15（4 个）：通知 listener 的状态回写先于补投派发、只在 Idle 且有排队时派补投、leader 退出清队列并推 leader-exited 事件、heavy job 门禁优先用 manage 的那份否则现建替身。5 种变异全部被抓住。turn_end 去重、runner 记账、ToolRunning 60 秒复查仍由 `session/status_listener_tests.rs` 覆盖。

**主文件剩下的生产代码（858 行）**：`use`/模块声明（约 270 行）、事件 DTO（`OrchestratorLaunchEvent` 等）、`StartLocks`、`AppState`、`backend_call*`、`caller_launch_id_from_extensions`、`OrchestratorService` 结构与除 `start()` 外的方法、`McpSurface`/`MCP_SURFACE_MOUNTS`、`McpToolHandler` 结构与 `new`/`for_surface`/`router_for_surface`/`workspace_of_project`/`caller_launch_record`/`tool_router()`、路径白名单。

**留给 2.7–2.8 与阶段 3**：
- 2.7：`ReportRuntime`/`DirectiveRuntime` 并进 `CollabCtx`；`AppState` 与 `backend_call*` 可随之迁到 `context.rs`。`workspace_of_project`、`caller_launch_record` 被派发、协作和 AI 面板共用，仍在主文件。
- 2.8：REST `handle_launch_task`（`transport/rest_launch.rs`）与 MCP `launch_task`（`session/launch.rs`）合并。两条路径的差异已有测试锁住：响应字段集合、REST 先限流后校验、两边都写 `tasks` 表与 launch_history、MCP 带父字段改走持久化派发。
- `start()` 的 runtime 线程（manifest、驱动器 / 监督 / 扫描 spawn、桥 State 构造）仍不可测；要测得先把 `AppHandle` 依赖收进端口。
- 阶段 3：`lifecycle.rs`（818 行）和 `dispatch/dispatch.rs`（1075 行，含 12 个单测）是新的最大文件，可按需再拆。

### 4.1j 批次 5（2.7、2.8）记录

分支 `refactor/orch-split-5`，基于 `dev/v0.13.10` @ `1f3698ce`（批次 4 / PR #245 已合入），途中 `dev/v0.13.10` 未移动，没有合并。每个提交后：`cargo clippy -p cc-panes -- -D warnings` 通过；`cargo clippy -p cc-panes --all-targets -- -D warnings` 的报错集合与基线逐条相同（见下方「门禁偏差」）；`cargo fmt --check` 通过；`cargo test -p cc-panes --lib` 全部通过（1205 → 1205 → 1205 → 1205 → 1205 → 1213 → 1214 → 1214 passed，5 ignored；基线 1205）；工具目录 golden 与基线字节相同；REST inventory 与扫描护栏只扩充模块清单（`context.rs`、`session/launch_service.rs`、`session/launch_spec.rs`），没有放宽断言。

| 步骤 | 提交（★ = 纯搬移，已登记 `.git-blame-ignore-revs`） | 内容 |
|---|---|---|
| 2.7 | `c33bf77d` | 新增 `context.rs`（模块 `context`）：`CollabCtx` 取 `ReportRuntime` 与 `DirectiveRuntime` 字段的并集（11 个 `Arc`，`from_app_state` 全部取 AppState 那一份）；两者暂作 `CollabCtx` 的类型别名。directive 测试夹具与 3 个 `include!` 测试的结构体字面量补齐字段；`app_state_tests` 改为逐字段断言共享（补上此前没断言的 `dsh_service`）并断言 `CollabCtx` 克隆仍共享 |
| 2.7 | `c5eda19f`、`5752f051` | report 侧、directive 侧签名改用 `CollabCtx`，各自删除别名。只改类型名 |
| 2.7 | ★`122cb881` | `AppState`、`backend_call_for_state`、`backend_call` 搬到 `context.rs`。私有字段与两个函数放宽为 `pub(super)`；父模块 `pub use context::AppState` 保持原路径。token 级比对：删除的 token 全部出现在新增里，新增多出的只有 `pub use` 一行与 rustfmt 折行的一个尾逗号 |
| 2.7 | `af6f2fe3` | `worker_supervision` 的 `notify_leader`、`install`、`run_stall_monitor`、`scan_stalls_once` 从 `AppState` 收窄为 `CollabCtx`；三个调用方（`lifecycle`、REST 权限请求、`ask_leader`）在调用点 `CollabCtx::from_app_state` |
| 2.8 | `f4ce3756`、`98a8424b` | 特征测试（见下）。后者是变异检查发现缺口后补的，同样先于合并提交 |
| 2.8 | `17fbc4f8` | `LaunchService::launch(LaunchSpec)`：`session/launch_service.rs`（模块 `launch_service`，管线）+ `session/launch_spec.rs`（模块 `launch_spec`，`LaunchSurface`/`LaunchSpec`/`LaunchError`/`LaunchOutcome`）。REST `handle_launch_task` 只剩日志、鉴权、限流与渲染；MCP `launch_task` 只剩「带父字段 → 持久化派发」、日志、取 `?launchId=` 与渲染。`resolve_parent_session_from_caller`、`record_launching_task` 提成以 `&AppState` 为参数的自由函数 `resolve_parent_session`、`record_launching_task`（方法保留并委托，`open_terminal_tab` / 派发归属不动）；`mark_dispatch_binding_started` 由方法改为自由函数（唯一调用方随管线迁走） |

**主文件生产代码（`#[cfg(test)] mod tests` 之前）**：858 → **772** 行（`AppState`/`backend_call*` 迁出，模块声明 +4）。整个主文件 1889 → 1802 行。新文件：`context.rs` 147、`launch_service.rs` 526、`launch_spec.rs` 272；`session/launch.rs` 672 → 311，`transport/rest_launch.rs` 549 → 234。

**2.8 合并后仍保留的对外差异**（全部集中在 `LaunchSurface` 分支或某一侧恒为空的 spec 字段里，由测试锁住）：

| 差异 | REST | MCP | 落在哪 |
|---|---|---|---|
| 鉴权 / 限流 | 先鉴权、限流，再进管线 | 无（MCP 中间件鉴权） | REST handler |
| 带父字段 | — | 改走 `run_durable_dispatch` | MCP 工具 |
| 校验错误 | 400 `{"error": 英文}` | `错误: 中文` | `LaunchError::rest_message` / `mcp_message` |
| 解析器错误 | 400 原文 | `错误: ` + 原文 | 同上 |
| 同时出错先报谁 | cliTool → providerSelection → permissionMode | permissionMode → providerSelection → cliTool | `parse_launch_choices` |
| 超长 prompt 落盘 | 运行时 / cwd 校验**之前**（校验失败也留文件） | 运行时 / cwd / fork 校验**之后**；两侧都在启动档校验之前 | `LaunchService::plan` 的 `early_prompt` |
| 建会话失败 | 500 `Failed to create session: {notice }{err}` | `错误: 创建会话失败: {notice }{err}` | `LaunchError::CreateSession` |
| fork / 内部 resume+prompt / 派发环境变量 / adapter 选项 | 无（REST 忽略 `forkSessionId`） | 有 | `LaunchSpec::from_mcp` |
| `workspacePath` | 进建会话请求、事件、launch_history | 无此参数（传了也忽略），只用工作空间解析结果 | `LaunchSpec::from_rest` |
| launch_history | `record_rest_launch`：落库失败带降级说明进 `notice`；已知 resumeId 直接绑定；**不**派 Codex backfill；先写 history 再登记 `tasks` | 直接写行（失败只告警）；不绑 resumeId；新本地 / WSL Codex 派 backfill；先登记 `tasks` 再写 history | `LaunchService::record` |
| 父会话 | 不推导（URL 带 `?launchId=` 也不） | `?launchId=` → 后端 → launch_history | `LaunchSpec::caller_launch_id` |
| 响应 | `LaunchTaskResponse`：无 `launchId`、`launchProfileId`，空可选字段省略 | JSON 文本：有 `launchId`、`profileId`，空可选字段显式 null | `LaunchOutcome::into_rest_response` / `mcp_json` |

**新增测试（9 个，`session/launch_paths_tests.rs`）**：校验错误逐条对照两侧文本（含 cliTool 未知 / 未开放、providerSelection、permissionMode、相对 cwd、MCP 独有的三种 fork 错误）；四组多参数同时出错的先后；超长 prompt 落盘时机；建会话失败的两侧形状且不留 `tasks`、history 与事件；父会话推导（已知 / 未知 / 无 launchId、REST 带 `?launchId=`、孙会话反查 MCP 新会话）；REST resumeId 去空白后绑进 history、MCP 不绑，只有 MCP 派 Codex backfill；REST `workspacePath` 与 MCP 忽略它、REST 忽略 `forkSessionId`、两侧普通启动无派发环境变量与 adapter 选项、空可选字段 REST 省略 / MCP 显式 null；MCP 内部 resume+prompt 两者都保留；经持久化派发进入管线时建会话请求带 `CC_PANES_TASK_BINDING_ID` / `CC_PANES_DISPATCH_TASK_ID`，且发 `orchestrator-launch-task` 那一刻 TaskBinding 已挂上会话并转 running（包一层 UI 端口在发事件时读绑定）。测试都在合并**之前**提交并对旧代码通过，合并后原样通过。2.7 另把 `app_state_tests` 的共享断言改为逐字段覆盖 `CollabCtx`（不计入新增数）。

**变异检查（对合并后的代码，改坏 → 跑 `orchestrator_service` 全部测试 → 还原）**：

- 2.7：`CollabCtx::from_app_state` 的 `dsh_service` 改为新建一份 → `for_test_shares_queues_locks_and_caches_like_start` 失败。
- 2.8，共 17 种，全部被抓住（M12 第一版写成了非穷尽 `match`、编译不过，换成 M12b 重跑）：
  - M1 MCP 解析器报错顺序改成 REST 的 → `launch_error_precedence_differs_between_surfaces`；
  - M2 / M3 超长 prompt 两侧都提前 / 都不提前落盘 → `long_prompt_is_externalized_before_runtime_checks_only_on_rest`；
  - M4 REST 不绑已知 resumeId、M5 REST 也派 Codex backfill、M12b REST 改走 MCP 式 history 记账、M13 不去 resumeId 空白 → `history_resume_binding_and_codex_backfill_differ_between_surfaces`；
  - M6 父会话永不推导 → `parent_session_is_derived_only_on_mcp_from_caller_launch_id`；
  - M7 REST `workspacePath` 不进事件 / history、M14 MCP 回执 `profileId` 不再是 null → `workspace_path_fork_and_null_fields_differ_between_surfaces`；
  - M8 REST 建会话失败改回 400、M9 MCP 建会话失败文本少一个空格 → `create_session_failure_shapes_per_surface`；
  - M10 `from_mcp` 丢掉内部 resume+prompt 开关 → `mcp_internal_resume_with_prompt_keeps_both`；
  - M11 MCP 回执去掉 `launchId` → `app_state_tests` 与 `dispatch_tools_tests` 的回执测试，以及 `launch_paths_tests` 里用到 `launchId` 的三个；
  - M17 MCP 不再派 Codex backfill → `mcp_launch_task_codex_spawns_backfill_with_pre_creation_start` 与 `history_resume_binding_and_codex_backfill_differ_between_surfaces`；
  - M15 去掉派发绑定的提前挂会话、M16 去掉派发环境变量：第一轮**存活**（合并前就没有测试，§4.1i 记的两个存活变异也与此相关）。补了 `dispatch_launch_injects_env_and_marks_binding_before_announce`（`98a8424b`，先对旧代码通过再恢复合并），重跑后两者都被抓住。

**与原规划的偏差**：
- **门禁**：`cargo clippy -p cc-panes --all-targets -- -D warnings` 在基线上就不通过——9 处与本批无关的既有报错（`examples/browser_macos_smoke.rs` 与若干测试代码里的 `std::thread::spawn`、`type_complexity`、`items_after_test_module`（`lifecycle.rs`）、`iter_last`、`nonminimal_bool`、`field_reassign_with_default`），§4.1c 已记过。本批没有修它们，而是要求：库目标 `cargo clippy -p cc-panes -- -D warnings` 必须通过，`--all-targets` 的报错集合（按「lint 文本 + 文件」比对）每个提交都与基线相同。
- **`StartLocks`、`caller_launch_id_from_extensions` 留在主文件**：前者经 `services/mod.rs` 对外导出，后者属传输层（rmcp `Extensions`）。
- **`CollabCtx` 之外的窄上下文（`SessionCtx`/`DispatchCtx`/`ConfigCtx`/`UiCtx`）没有建**：本批只合并了两个已有 runtime，并收窄了只用协作字段的 `worker_supervision`。`resolve_launch_runtime`、`validate_fork_runtime`、`is_project_registered` 仍收 `&AppState`，所以 `LaunchService` 也持有 `&AppState`，没有做 `LaunchCtx`。
- **日志**：管线里的 `history watcher` 失败、建会话成功 / 失败三条日志改为带 `surface` 字段的统一文本（原来分别以 `REST::launch_task` / `mcp::launch_task` 开头）；REST 原本没有「resolved launch context」这条 debug 日志，现在两侧都有。入口处的 `REST::launch_task` / `mcp::launch_task` info 日志、派发绑定与 history 写入失败的告警文本不变。
- **REST 改用 `create_launch_session_with_backfill_start`**：多取一个用不到的时间戳，没有其他差别。
- **解析器调用的时机**：两侧都先跑 cliTool / providerSelection / permissionMode 三个纯解析器，再做账号回放与工作空间解析（三个解析器是纯函数，挪动不可见）。回放与解析**之间**的先后按入口保留：REST 先回放后解析、MCP 先解析后回放。`17fbc4f8` 曾把 MCP 也改成先回放，审阅指出后由 ``b5a9839d`` 改回（见下方「审阅补充」）。
- **plan 原文「可以先放进 feature flag 或保留旧函数一个版本」没有采用**：两个入口直接切到 `LaunchService`，旧函数体删除；回滚即 revert 该提交。

**留给后面的**：
- REST 先于运行时校验落盘超长 prompt、校验失败后留下文件：这是合并前就有的行为，按「对外差异原样保留」锁进了测试；要改成和 MCP 一样，改 `early_prompt` 一行并更新 `long_prompt_is_externalized_before_runtime_checks_only_on_rest`。
- REST 不给新的本地 Codex 会话派 launch-history backfill、MCP 不把已知 resumeId 绑进 history：同上，是保留下来的差异，可能是历史遗漏，需要产品确认后再统一。
- `run_durable_dispatch` 仍把 MCP `launch_task` 的 JSON 文本反序列化成 `LaunchTaskResponse`（REST 类型）来取结果；可以改为直接调 `LaunchService` 拿 `LaunchOutcome`，但会改变派发失败时回执与 `completion_summary` 的文本来源，留到单独一步并补测试。
- `cursor_bridge_tools` 同样经 `launch_task` 的文本回执取结果，同上。
- 2.7 其余窄上下文按需再建；`workspace_of_project`、`caller_launch_record` 仍在主文件。
- `start()` 的 runtime 线程仍不可测；阶段 3 的拆分不变。

**审阅补充（Codex 审阅批次 5：无必改 bug，确认 `122cb881` 为纯搬移、11 个 `Arc` 全部共享；9 条意见，在 ``b5a9839d`` 一并处理，不改历史；1214 → 1217 测试）**：
- **运行时修复 1**：`17fbc4f8` 让 MCP 先回放账号（读 launch_history）再解析工作空间。合并前 MCP 是先解析后回放；两次读之间若有 resume 绑定落库，会以错误的账号启动。改回按入口区分：REST 先回放后解析，MCP 先解析后回放。两步抽成 `LaunchService::replay_account` / `resolve_context`。
- **运行时修复 2**：建会话成功的同步日志原在 `create()` 里，排在派发绑定提前挂会话之前，拉长了极短命 worker 的 terminal-exit 竞态窗口。挪到挂会话之后（`log_session_created`）。REST 没有派发绑定，位置等同合并前。
- 这两步彼此没有可观测的副作用，所以加了只在测试构建里记录的线程局部步骤轨迹（`trace_step` / `take_launch_step_trace`；生产构建里是空函数），记 `replay_account`、`resolve_context`、`attach_dispatch_binding`、`log_session_created` 的调用顺序。新测试 `account_replay_and_workspace_resolution_keep_per_surface_order`；`dispatch_launch_injects_env_and_marks_binding_before_announce` 追加顺序断言。
- **测试补洞**（`session/launch_paths_tests.rs`）：
  - 3：更正注释（两侧都在启动档校验之前落盘）。新增 `long_prompt_leftovers_per_failure_point`，用 9KB prompt：未知 runtimeKind 时 REST 留 1 个、MCP 不留；fork 失败（只有 MCP）不留；不存在的 profileId 两侧各留 1 个。
  - 4：resume 请求显式用 **Codex**，断言 MCP 不派 backfill。
  - 5：`LaunchPromptTestBackend` 新增 `live_launches`（`find_session_id_by_launch_id` 的数据源）。同一 launchId 在后端与 launch_history 里指向不同会话时取后端那个；只在 history 里的走回退。
  - 6：`CC_PANES_DISPATCH_TASK_ID` 与回执 `dispatchTaskId` 逐字比对。
  - 7：新增 `mcp_launch_with_parent_session_only_routes_to_durable_dispatch`。只带 `parentSessionId` 也建 TaskBinding。现状一并锁住：`parent_id` 为空、不发 pipe 事件、父会话记在派发信封里（只有 `parentBindingId` 才设 `parent_id`）。
  - 8：夹具工作空间有独立根目录 `workspace-root`。MCP 的建会话请求、事件、history 里的 `workspacePath` 都逐字等于它。
  - 9：null 字段断言改为 `mcp.get(key) == Some(&Value::Null)`（缺键不再算通过）。
- **变异检查**（同上做法），13 种全部被抓住：

  - R1 MCP 改回先回放后解析 → `account_replay_and_workspace_resolution_keep_per_surface_order`；
  - R2 成功日志挪回挂会话之前 → `dispatch_launch_injects_env_and_marks_binding_before_announce`；
  - T3a MCP 在启动档校验之后才落盘、T3c MCP 在 fork 校验之前落盘 → `long_prompt_leftovers_per_failure_point`；
  - T4 Codex backfill 的 resume_id 传 None → `history_resume_binding_and_codex_backfill_differ_between_surfaces`；
  - T5a 去掉后端反查、T5b history 优先于后端、T5c 去掉 history 回退 → `parent_session_is_derived_only_on_mcp_from_caller_launch_id`；
  - T6 `CC_PANES_DISPATCH_TASK_ID` 填成 bindingId → `dispatch_launch_injects_env_and_marks_binding_before_announce`；
  - T7 去掉 `parent_session_id.is_some()` 路由 → `mcp_launch_with_parent_session_only_routes_to_durable_dispatch`；
  - T8a 建会话请求不带工作空间根目录 → `workspace_path_fork_and_null_fields_differ_between_surfaces` 与 `orchestrator_project_profile_shared_request_projection_covers_mcp_and_rest`；T8b 事件 / history 不带 → 前者；
  - T9 MCP 回执去掉 `notice` 键 → `workspace_path_fork_and_null_fields_differ_between_surfaces` 与 `mcp_launch_task_receipt_differs_from_rest_and_creates_no_binding`。

### 2.8b REST/MCP 统一（用户确认 2026-12-14）

用户确认 REST `/api/launch-task` 与 MCP `launch_task` 的行为必须一致。分支 `fix/rest-mcp-unify`，基于 `dev/v0.13.10` @ `1371e7a8`。原则：校验全部通过之前不产生副作用；记账（launch_history、resumeId、Codex backfill）两侧相同；校验顺序两侧相同。只保留对外契约：响应形状与键、REST 限流、传输层鉴权、错误文本与状态码，以及只属于一侧的入口参数。上文「2.8 合并后仍保留的对外差异」表格与「留给后面的」里的前三条由本节取代。

| 差异 | 之前 | 之后 | 测试 |
|---|---|---|---|
| 同时出错先报谁 | REST：cliTool → providerSelection → permissionMode；MCP：permissionMode → providerSelection → cliTool | **统一**为 cliTool → providerSelection → permissionMode（与持久化派发 `resolve_dispatch_plan` 的顺序一致） | `launch_error_precedence_matches_between_surfaces` |
| 超长 prompt 落盘 | REST 在运行时 / cwd 校验之前；MCP 在 fork 校验之后；两侧都在启动档校验之前（启动档不存在时两侧都留文件） | **统一**到全部校验（运行时、cwd、fork、启动档）**之后**，任一校验失败都不留文件；成功时两侧各落 1 个 | `long_prompt_is_externalized_only_after_validation_on_both_surfaces`（取代 `long_prompt_is_externalized_before_runtime_checks_only_on_rest` 与 `long_prompt_leftovers_per_failure_point`） |
| 账号回放与工作空间解析的先后 | REST 先回放后解析；MCP 先解析后回放 | **统一**为先解析后回放（回放离建会话最近） | `account_replay_and_workspace_resolution_order_matches_between_surfaces`；core `resume_replays_the_recorded_account_in_the_same_order_on_both_surfaces` |
| launch_history：已知 resumeId | REST 去空白后绑定；MCP 不绑 | **统一**：两侧都去空白后绑定（`record_rest_launch`，文件名沿用） | `history_resume_binding_and_codex_backfill_match_between_surfaces` |
| launch_history：Codex backfill | 只有 MCP 给新本地 / WSL Codex 会话派 | **统一**：两侧都派（resume 启动两侧都不派） | 同上；core `codex_backfill_is_requested_on_both_surfaces` |
| launch_history：落库失败 | REST 降级说明进 `notice`；MCP 只告警 | **统一**：两侧都把降级说明并进 `notice` | 无新测试（逻辑已不分入口，`rest_launch_history` 的单测 `merge_notice_keeps_both_sides` 覆盖拼接） |
| launch_history 与 `tasks` 的先后 | REST 先 history 后 `tasks`；MCP 相反 | **统一**为先 history、再 `tasks`、再 backfill | 不可观测，无测试 |
| 工作空间根（未显式给 workspacePath） | 两侧都取工作空间解析结果（未锁） | 不变，现在锁住 | `workspace_root_matches_and_contract_fields_stay_per_surface` |
| 只带 `parentSessionId`（MCP launch_task / dispatch_task） | 建了 TaskBinding，但 `parent_id` 为空、不发 pipe 事件、无 worker 守则；`report_to_leader` 报 `worker has no parent` | **修复**：解析成父会话的绑定（`find_by_session_id`，同 `find_task_binding_by_session`）；没有绑定、且终端后端报告这个会话的状态不是终态时（退出的会话会以 `Exited` 保留几分钟，存在不等于活着；同 `terminal_backend_state.rs` 的判断），用 `TaskBindingService::find_or_register_session_leader` 在同一事务里登记一个 running、无 plan 的 leader（项目 / 工作空间 / CLI 取父会话的 launch_history，查不到用子任务的）；会话已不在则不挂父任务（修复前的行为）。其 id 当作 `parentBindingId`：子任务 `parent_id` 指向它；父是 leader 时子任务成为 worker 并带 worker 守则；发 queued → flowing → delivered。只认调用方**显式**给的 `parentSessionId`：调用方归属（`attribute_dispatch`）填的父会话在解析之后才写，重派也只把它当归属带过去。解析放在 `resolve_dispatch_plan` 的全部校验之后，且派发先跑启动管线的输入校验（见下一行），校验失败不登记 leader | `mcp_launch_with_parent_session_only_links_to_the_session_binding`（取代 `…_routes_to_durable_dispatch`）、`parent_session_only_launch_registers_leader_and_worker_reports_reach_it`（端到端：登记 leader → worker 有 `parent_id` → `report_to_leader` 返回 sent → leader 会话收到 `[worker-report]`）；core `session_leader_reuses_the_session_binding_or_registers_one_leader`；审阅补充的 `parent_session_only_launch_to_a_dead_session_stays_unlinked`、`retry_carries_a_bare_parent_session_as_attribution_only` |
| 持久化派发（dispatch_task、带父字段的 launch_task）的输入校验 | 派发计划（`TaskDispatchService::plan`）先报 permissionMode，再在 `resolve_dispatch_plan` 里报 providerSelection；不检查 CLI 能否编排（gemini 已注册、能过计划）与空白 prompt，这两类要到建好绑定后的启动管线里才被拒 | **统一**：`resolve_dispatch_plan` 一开头跑 `validate_durable_launch_inputs`——与启动管线同一个 `validate_launch_choices`（cliTool → providerSelection → permissionMode，含「能否编排」）加空白 prompt。结果：报错先后与 launch_task 相同；这些错误在建绑定、登记 leader 之前报。代价：派发里参数错误先于请求形状错误（prompt / resumeId / forkSessionId 互斥）报，未知 cliTool 的文本从计划的 `Unknown cliTool 'x'; expected one of …` 变成管线的 `Unknown cliTool 'x'` | `durable_dispatch_reports_choice_errors_in_the_unified_order`；端到端测试里的 gemini / 空白 prompt 两例 |
| 挂在普通任务（非 leader）下的子任务的 worker 守则 | 只要有 `parent_binding_id` 就注入（叫它 ask_leader、等 `[leader-directive]`），但子任务仍是 Task，`send_to_worker` / directive 队列不认，可能空等。`parentBindingId` 指向普通任务时同样如此（修复前就有） | 只在子任务真的是 leader 的 Worker 时注入；`report_to_leader` 不受影响 | `worker_etiquette_is_injected_only_for_children_of_a_leader` |

**保留的差异**（契约，或语义不明确，留给用户定）：

| 差异 | 为什么保留 |
|---|---|
| 鉴权 / 限流（REST 先鉴权、限流） | 传输层契约 |
| 错误文本与状态码（REST 400/500 英文 `{"error"}`；MCP `错误: 中文`） | 响应契约；客户端按文本 / 状态码判断 |
| 响应形状（REST 无 `launchId`、启动档键叫 `launchProfileId`、空字段省略；MCP 有 `launchId`、`profileId`、空字段显式 null） | 响应契约；`run_durable_dispatch` 与 cursor bridge 也按 MCP 文本解析 |
| 父字段改走持久化派发 | REST 请求体没有 `parentBindingId` / `parentSessionId`；给 REST 加父字段是新功能，未做 |
| 父会话推导（MCP 按 `?launchId=`；REST 带了也不推导） | 调用方 launchId 是 MCP URL 上的传输层身份，REST 客户端（ctl / 外部）没有。**待确认**：是否要 REST 也认 `?launchId=` |
| REST 显式 `workspacePath`（优先于解析结果；MCP 没有此参数） | 入口参数契约；去掉会破坏 REST 客户端，给 MCP 加参数会改工具目录 golden。**待确认**：显式值与解析出的工作空间不一致时是否应以解析结果为准 |
| fork / 内部 resume+prompt / 派发环境变量 / adapter 选项只在 MCP | REST 请求体没有这些字段（`forkSessionId` 传了也忽略）。**待确认**：REST 是否需要 fork |
| 日志标签（`REST::launch_task` / `mcp::launch_task`） | 只是日志 |

`LaunchSurface` 在管线里只剩日志标签一个用途。工具目录 golden 未变（没有改工具描述）。

**变异检查**（对统一后的代码逐个改回旧行为 → 跑 `orchestrator_service`、core `session_launch` 与 `task_binding` 的测试 → 还原），10 种全部被抓住：

- U1 MCP 改回 permissionMode 先报 → `launch_error_precedence_matches_between_surfaces`；
- U2 REST 改回在运行时校验前落盘、U3 两侧改回在启动档校验前落盘 → `long_prompt_is_externalized_only_after_validation_on_both_surfaces`；
- U4 REST 改回先回放后解析 → `account_replay_and_workspace_resolution_order_matches_between_surfaces` 与 core `resume_replays_the_recorded_account_in_the_same_order_on_both_surfaces`；
- U5 MCP 不绑 resumeId → `history_resume_binding_and_codex_backfill_match_between_surfaces`；
- U6 REST 不派 Codex backfill → 同上与 core `codex_backfill_is_requested_on_both_surfaces`；
- P1 去掉 parentSessionId 解析 → 两个 parentSessionId 测试；
- P2 不查已有绑定、总是新登记 → 两个 parentSessionId 测试与 core `session_leader_reuses_the_session_binding_or_registers_one_leader`；
- P3 解析挪到校验之前 → 端到端测试（第一版用 `cliTool: "nope"` 作失败请求，被派发计划提前拦下，变异**存活**；改用最后一道校验「启动档不存在」后被抓住）；
- P4 新登记的父绑定角色改为 Task → 端到端测试与 core 测试。

**审阅补充（Codex 审阅 `fix/rest-mcp-unify`，判定不可合并；4 条，`98dbcb98` 一并处理）**：先 `git merge --no-ff origin/dev/v0.13.10`（带入 S7 握手修复 #261，`94462db1`）。

- P1：只带 `parentSessionId` 时，leader 在启动管线的全部校验之前就登记了——已注册但不能编排的 CLI（gemini）能过派发计划，登记 leader、建好子任务后才被 `choices.rs` 拒，leader 留在 running。另外派发仍先报 permissionMode。改为派发一开头跑启动管线的输入校验（上表「持久化派发的输入校验」一行）。
- P2：重派把调用方归属填的 `parentSessionId` 当显式父会话重放；终端已退出时会给死 PTY 登记 running leader。改为：重派不再传 `parentSessionId`，它放进 `InheritedAttribution.parent_session_id`（`cc-panes-orchestrator`），`attribute_dispatch` 只在没有其他父信息时把它填回信封；登记 leader 前要求终端后端认得这个会话，否则不挂父任务。
- P2：挂在非 leader 父任务下的子任务收到 worker 守则会空等。改为只给真正的 Worker 注入。
- P3：两个新测试的后端报告粘贴未就绪，各等 10 秒超时。`LaunchPromptTestBackend` 置 `ready`；`DirectiveTestBackend` 新增可选的 `distinct_sessions`（每个子会话不同 PTY id）与 `paste_ready`。`launch_paths_tests` 全部 15 个现在约 4 秒（原来 21 秒）。

变异检查（只针对这三处修复），6 种全部被抓住：F1a 去掉派发前置校验 → `durable_dispatch_reports_choice_errors_in_the_unified_order` 与端到端测试；F1b 前置校验先查 permissionMode → 前者；F1c 去掉空白 prompt 前置检查 → 端到端测试；F2a 重派改回传显式 `parentSessionId` → `retry_carries_a_bare_parent_session_as_attribution_only`；F2b 去掉存活检查 → `parent_session_only_launch_to_a_dead_session_stays_unlinked`；F3 有父绑定就注入守则 → `worker_etiquette_is_injected_only_for_children_of_a_leader`。

**审阅第二轮**（关闭 1、3；确认 daemon PTY 用 UUID、状态照常转发，`dsh:` 是另一套非 PTY 机制；仓库里没有客户端依赖旧的报错顺序）：存活检查原来只看 `get_session_status` 有没有返回，退出 5 分钟内的会话（`Exited`）仍会被登记成 running leader。改为 `is_some_and(|status| !status.status.is_terminal())`；`parent_session_only_launch_to_a_dead_session_stays_unlinked` 增加 `Exited` 一例。变异（改回 `.is_some()`）被该测试抓住。合并前先 `git merge --no-ff origin/dev/v0.13.10`（带入 #262）。

审阅确认无问题的：REST、持久化派发、cursor bridge 的响应 JSON 形状没有回归；`BEGIN IMMEDIATE` 下不会并发登记出两个 leader；worker 角色与链接正确；Codex backfill 不会重复派。

**测试数**：`cargo test -p cc-panes --lib` 1215 → 1215 passed（5 ignored；`launch_paths_tests` 12 → 12：两个超长 prompt 测试合成一个，新增端到端测试）；审阅补充后（含 #261 带来的 7 个）1226 passed（`launch_paths_tests` 15、`dispatch_retry` 多 1 个）；`cc-panes-orchestrator` 30 → 30；`cargo test -p cc-panes-core` lib 2689 → 2690 passed（外加已知的 `macos_privacy::spawned_child_inherits_our_responsibility`），集成测试 175 → 175。

### 4.1k 3.1 记录（workflow 驱动器迁入 core）

分支 `refactor/orch-p31`，基于 `dev/v0.13.10` @ `a6d86078`（2.1–2.8 已合入）。与 3.2（`refactor/orch-p32`，新建 `cc-panes-core::orchestration`）并行；本批不建 `orchestration` 模块，对 `services/mod.rs` 只加一行 `pub mod workflow_driver;`。3.2 合入（PR #247）后按 `git merge --no-ff origin/dev/v0.13.10` 合并，没有 rebase。

**门禁**（每个提交后）：`cargo clippy -p cc-panes -p cc-panes-core -- -D warnings` 通过；`--all-targets` 按包加 `--keep-going` 跑（不加时 cargo 在第一个失败的 crate 处停下，报错集合随调度变化，没法比对），报错集合（「lint 文本 + 文件」）与基线逐条相同：cc-panes 9 条（§4.1c / §4.1j 记过的那 9 条），cc-panes-core 的测试 / 示例目标 31 条既有报错；`cargo fmt --check` 通过；工具目录 golden 字节相同；REST inventory 未改，扫描护栏只扩充。`cargo test -p cc-panes --lib`：基线 1217，3.1 各提交后 1224 / 1225。`cargo test -p cc-panes-core` 的 lib：基线 2392，最终 2404，外加已知的环境性失败 `macos_privacy::spawned_child_inherits_our_responsibility`。这个失败会让 cargo 跳过后面的集成测试，所以从 `3e5e0ca2` 起加 `--no-fail-fast`，集成测试 `tests/it` 175 个也跑。期间两个与本批无关的测试各失败过一次，单独重跑都通过，是负载下的时序抖动：`task_verification::editing_then_reverting_during_check_is_stale_but_ignored_build_output_is_not`（`0bffc64b` 那一轮）、`dsh_service::sync::tests::a_session_whose_lease_is_held_is_left_alone`（`087008e6` 那一轮）。

| 步骤 | 提交（★ = 纯搬移，已登记 `.git-blame-ignore-revs`） | 内容 |
|---|---|---|
| 特征测试 | `2a3ac2ce` | `orchestrator_service/workflow_driver_tests.rs`（7 个）：经 `AppState::for_test` 与真实 `run_durable_dispatch` 锁住搬移前的行为（见下）。`RecordingNotifier` 多记完整的 `NotificationRequest` |
| 端口 | `4b95645c` | core 新建 `services/workflow_driver.rs`，只放端口：`WorkflowDispatcher { dispatch(job) -> Result<binding_id, reason> }`（返回 `DispatchFuture`，对象安全）、`WorkflowNotifier { notify(&WorkflowNotice) }`、已有的 `EventEmitter`，以及依赖包 `WorkflowDriver { workflows, bindings, dispatcher, notifier, emitter }` 和 `WORKFLOW_CHANGED_EVENT`。桌面驱动器函数改收 `&WorkflowDriver`；三个桌面实现：`DurableWorkflowDispatcher`（`launch_params_for` + `run_durable_dispatch`，取不到 `bindingId` 时用 `bounded_dispatch_error` 作原因）、`DesktopWorkflowNotifier`（按原 JSON 拼 `NotificationRequest` 再 `trigger`）、`UiEventEmitter`（经 `OrchestratorUi::emit`，payload 字节不变）。`emit_workflow_changed` 删除，`ports_contract_tests` 改走适配器断言同样的字节 |
| 准备 | `3e5e0ca2` | `emit_changed` 直接用 core 常量；删掉桌面 `events::WORKFLOW_CHANGED` 与 `workflow_tools::WORKFLOW_CHANGED_EVENT` 两个别名（搬移后它们在生产代码里没有使用者，留着会触发 dead_code），测试改为断言 core 常量的值 |
| 搬移 | ★`0bffc64b` | `run_driver`、`enqueue_active`、`advance_one`、`dispatch_job`、`notify_approval`、`finish_owned_parent`、`emit_changed` 以及 `SAFETY_TICK`、`WORKFLOW_OWNED_KEY` 原样剪到 core。token 级比对：两侧差异只有 `use` 行和三个 `pub`（`run_driver`、`advance_one`、`WORKFLOW_OWNED_KEY`） |
| core 测试 + 护栏 | `6a6dea87` | `cc-panes-core/src/services/workflow_driver_tests.rs`：假 dispatcher 跑完整工作流（见下）。`refactor_guard_tests` 的扫描清单加入 `workflow_tools.rs`；新增 `workflow_driver_lives_in_core_without_tauri` |
| 年龄护栏（已撤回） | `68536d75`，由 `087008e6` revert | 见下「年龄护栏延后到 3.1b」 |
| 补测试 | `b2614caa` | 变异检查发现的两处缺口：恢复释放的任务重派时持久化状态没变也要发事件；`failed_recovery_stops_the_stage_before_siblings_dispatch`（恢复判失败的 claim 先让阶段失败，同阶段 pending 兄弟不派发）。其中把 claim 调旧的那行只为护栏而写，随 `087008e6` 一并去掉，测试本身保留（不依赖护栏） |
| 审阅补测试 | `4d97fa6a`、`4aa4623b` | Codex 审阅 finding 9 的三处缺口（见下）；后者是变异检查发现 (c) 仍有缺口后补的 |

撤回之后，生产代码与 `6a6dea87` 逐字节相同（`git diff 6a6dea87 087008e6` 只剩测试、文档与 blame-ignore）。

**年龄护栏延后到 3.1b**：`68536d75` 让 `recover_claims` 只回收 `updated_at` 早于 10 分钟的 claim，并在每个安全 tick 重跑恢复。Codex 审阅指出它在现有设计上不安全，问题包括：
- 有回执的 claim（会话已起，或已判失败）也被年龄挡住。崩溃发生在 `dispatch_succeeded` 之前时，护栏期间子绑定的 metadata 改了或绑定被删，就会导致重复启动；
- 恢复只扫活跃工作流，且受 200 条列表上限限制；
- 没有 claim 世代 / 令牌做 CAS，结算不检查受影响行数，两个驱动器之间的竞态可复现；
- `advance` 一次 claim 整批任务再串行启动，16 × 50 秒会超过 10 分钟窗口；
- `save_progress` 会刷新未变化的 claimed 行的 `updated_at`；
- tick 上接管回执时不发 `workflow-changed`；
- 时间戳策略无界：未来时间会把 claim 卡住，格式错误又允许立即释放。

在 W1 租约之前没有任何东西依赖这个护栏（桌面只有一个驱动器），所以从本分支 revert 掉（`087008e6`），在独立分支 `refactor/orch-p31b` 上按这些问题重做，记录见 §4.1l。本分支的 `recover_claims` 恢复为 3.1 之前的语义：启动时无条件恢复，tick 不恢复。

**新增测试**：
- 桌面（`workflow_driver_tests.rs`，7 个，真实持久化派发）：
  - 审批点：通知逐字段核对（kind / title / body / source / dedupeKey）；只通知一次；批准前不派发；各步 `workflow-changed` 计数。
  - 并发池：`p:1` 时 a 起 b 等，c 在不限量的 claude 池同时起；a 完成后 b 起。
  - 派发失败：非法 `permissionMode`，不留子绑定。**`4d97fa6a` 起只经 `spawn_workflow_driver` 的运行循环推进，不再手动推第二轮。**
  - 子任务失败终止后续阶段，自建父任务收尾为 failed；已终结的工作流不再改写父任务。
  - 调用方提供的父任务不被改写。
  - 启动恢复：释放后重派 / 接管 / 判失败，只重派被释放的那个。
  - 驱动循环经唤醒器跑完整个工作流。
  - 测试后端设 `ready = true`，否则每次派发要等 10 秒粘贴轮询，并且会建两次会话。
- core（`workflow_driver_tests.rs`，12 个）：
  - 假端口：`FakeDispatcher` 按派发路径建带回执的子绑定，可按任务注入失败，`4d97fa6a` 起可挂一个闸门让派发挂起；另有 `RecordingNotifier`、`RecordingEmitter`。
  - 上面的桌面场景在 core 里再跑一遍，另加：派发拿到的是渲染后的 prompt；孤儿工作流不通知，通知失败不影响推进；恢复判失败的 claim 先让阶段失败；被释放的任务重派时持久化状态没变也发事件；唤醒通道关闭驱动器即退出。
  - `4d97fa6a` 补的三个：
    - (a) `a_suspended_dispatch_holds_its_claim_and_finishes_before_cancel`：派发挂起期间任务保持 claimed、无回执、不发事件、占住池名额；期间被唤醒的工作流排在后面；挂起中收到取消不会丢下这次派发，许可放行后 claim 照常结算，驱动器在推进下一个工作流之前退出。
    - (b) `safety_tick_rescans_active_workflows_every_sixty_seconds`：不装唤醒器，`start_paused`，用字面量 59 秒 / 61 秒钉住 60 秒的安全 tick，不引用生产常量。core 的 dev-dependencies 加 tokio `test-util`，Cargo.lock 不变；3.2 也加了同一行，合并时取一份。
    - (c) `dispatch_failure_fails_the_workflow_and_owned_parent_through_the_loop`：派发失败只经运行循环变成工作流失败。另留一个单轮测试，锁住「本轮只结算任务」。
- 护栏：编排树的生产代码里不得再定义这 7 个驱动器函数；桌面必须经 `tokio::spawn(run_driver(driver, rx, cancel))` 启动；core `workflow_driver.rs` 的生产代码不含 `tauri`、`thread::spawn`。

**变异检查**（撤回之后、在 `4d97fa6a` 上做：改坏 → 跑 core `workflow_` 与桌面 `workflow` 两组测试 → 还原；护栏跑 `refactor_guard`），共 34 种：

- 驱动器 20 种，19 种被抓住：
  - 去掉审批通知、每轮都通知、通知 body / dedupeKey 改错；
  - 不看 `workflowOwned`、改写已终结的父任务（D6b）、失败写成 completed、失败摘要变通用文本、不收尾父任务；
  - 派发失败不回写、失败原因丢失；
  - 「只在持久化状态变化时发事件」（D12）、每轮都发事件、payload 键名改错；
  - 启动不恢复、先推进一轮再恢复（D16b；第一版变异没去掉原有的恢复块，写错了，改正后重跑）、启动不入队（D18c）；
  - 忽略取消、唤醒通道关闭不退出。

  唯一存活的 D21「wake 只在 pending 清空后才收」视为等价变异：结果相同，只改变同一批 id 的处理时机。
- finding 9 对应 7 种，全部被抓住：
  - (a) 派发结算前就发事件、推进下一个工作流前不查取消、挂起中的派发被丢弃（超时即判失败）；
  - (b) tick 改成 30 秒、改成 120 秒、tick 不重扫；
  - (c) `dispatch_failed` 不唤醒。这一种第一轮**存活**：测试在驱动器开跑前就建了工作流，启动扫描与创建唤醒把它排了两次，掩盖了缺失的唤醒。`4aa4623b` 让 core 与桌面两个测试都先等驱动器空闲再建工作流，重跑后被两者抓住。
- 桌面端口实现 4 种，全部被抓住：通知 source 改成 `mcp`、派发失败原因不再截断、emitter 吞事件、丢 dedupeKey。
- 护栏 3 种，全部被抓住：桌面重新出现驱动器函数、core 驱动器出现 `tauri`、桌面不再经 `run_driver` 启动。
- 撤回前对年龄护栏做过的 6 种变异随护栏一起作废，3.1b 重做。

**与原规划的偏差**：
- **多了一个准备提交 `3e5e0ca2`**：搬移后两个事件名别名在生产代码里没有使用者，dead_code 会让 clippy 失败。所以先把它们和测试引用切到 core 常量，搬移提交才能保持纯搬移。
- **`spawn_workflow_driver` 留在桌面**：它装唤醒器（`WorkflowService::set_waker`、`TaskBindingService::set_terminal_observer`）、构造三个桌面端口，再 `tokio::spawn(core::run_driver)`。core 测试按同样方式接线。daemon 要用的话，这十几行可以下沉成 core 的 `spawn` 辅助，这次没做。
- **`WorkflowNotice` 由 core 填好全部内容**（kind / title / body / source / dedupeKey），桌面只负责转成 `NotificationRequest`。这样通知文本跟着驱动器走，daemon 不用重复拼。
- **plan 里写在 3.1 的年龄护栏没有随本分支落地**，延后到 3.1b（原因见上）。
- 门禁做法同 §4.1j，另外 all-targets 改为按包 `--keep-going`（原因见上）。

**留给后面的**：
- 3.1b：重做 stale-claim 护栏（已完成，§4.1l）。
- 两个进程同时跑驱动器仍须先做 W1 租约；没有租约之前 daemon 不得启用驱动器（§5）。
- `DurableWorkflowDispatcher` 仍经 `run_durable_dispatch` 的 JSON 文本取 `bindingId`（同 §4.1j 的遗留项）；daemon 侧的 dispatcher 要等 3.3 的 `session_launch`。
- 桌面 `workflow_tools.rs` 698 → 609 行；core `workflow_driver.rs` 213 行。

### 4.1l 3.1b 记录（stale-claim 护栏重做）

分支 `refactor/orch-p31b`，基于 `dev/v0.13.10` @ `c6b8b683`（3.1、3.2 已合入）。按 §4.1k「年龄护栏延后到 3.1b」列出的 Codex 意见重做，逻辑在 `cf2afb96`，变异检查补的测试在 `c497925a`（都没有搬移，不登记 blame-ignore）。门禁同 §4.1k。

**不改 schema。claim 令牌就是 claimed 行的 `updated_at`。**（第二轮审阅后作废，改为 V51 迁移，见下「第二轮审阅（Codex）后的修改」。） 理由：
- 迁移由桌面独占，daemon 永远不跑迁移（W2）。新增一列意味着旧 daemon / 旧桌面看到的表和新代码不一致，§4.5 W6 的版本组合要多考虑一种情况。
- `updated_at` 已经是 TEXT NOT NULL，claimed 期间原本只有 `claim_task` 和结算会写它，只要让 `save_progress` 不碰 claimed 行（第 5 条），它就只由 claim 持有者改写，可以直接当令牌。
- 令牌是纳秒精度的 RFC 3339（`claim_token()`），同一进程内严格递增，时钟停住或回拨也一样（原子变量取 `max(墙钟, 上次 + 1ns)`）。同一行每次重新 claim 之前都要先回到 pending，所以同一行不会复用旧令牌；两个进程在同一纳秒给同一行发出相同令牌，才会撞上，实际可以忽略。
- 时间和令牌合在一个字段里，判断陈旧与 CAS 看的是同一个值，不会出现「令牌换了、时间没换」的不一致。
- 旧版本写下的 claimed 行（`to_rfc3339()` 格式）照样能解析，也能做 CAS，升级不需要处理。

**恢复规则**（`claim_recovery(receipt, claim_age(token, now))`，启动时和每个 60 秒安全 tick 都跑）：

| 回执 | 令牌年龄 | 动作 |
|---|---|---|
| 有，且有会话 | 任意 | 立即接管（→ running，记 binding） |
| 有，无会话 | 任意 | 立即判失败（"interrupted during launch"），所以同阶段的 pending 兄弟不会先被派发 |
| 无 | Fresh（取得 / 续期后不到 10 分钟） | 等待（启动可能还在进行） |
| 无 | Stale（≥ 10 分钟） | 释放回 pending |
| 无 | Untrusted | 重新武装：以 CAS 换一个新令牌，10 分钟后再按 Stale 释放 |

时间戳策略（第 8 条）：令牌比当前时间最多超前 2 分钟（`CLAIM_CLOCK_SKEW`），视为时钟偏差，按 Fresh 计，最迟 12 分钟后变 Stale；超前更多或无法解析视为 Untrusted。这样格式错误不会让 claim 立即被释放（派发可能正在进行），远未来的时间也不会把 claim 卡上一天，最坏的情况是晚 10 分钟加一个 tick 释放。Untrusted 只会出现在外部写入或时钟严重错误时，所以会打 warn。

**逐条对应：**
1. **回执优先，不看年龄。** 只有「无回执的释放」等陈旧。有回执的 claim 在启动和 tick 时立即结算，子绑定的 metadata 之后被改、或者绑定被删，都不会再导致重复启动。
2. **顺序与终态工作流。** 启动时 `recover` 仍在 `enqueue_active` 和第一次推进之前；有回执无会话的 claim 立即判失败，同阶段兄弟不会先派发（`failed_recovery_stops_the_stage_before_siblings_dispatch` 仍然通过，这次不需要把 claim 调旧）。恢复不再经工作流列表，终态工作流里的 claim 也会被接管、判失败或释放。被恢复的工作流加入 pending，终态的也一样，所以也会通知。
3. **令牌 CAS。** `claim_task` 返回令牌（`Option<String>`），`DispatchJob` 新增字段 `claim_token`。`settle_claim` / `refresh_claim` 条件里带 `updated_at = token`。`dispatch_succeeded` / `dispatch_failed` 返回 `AppResult<bool>`：结算落空时打 warn，**不唤醒**；那次启动的子绑定之后由恢复按回执接管。恢复的 `apply_recovery` 用读到的令牌做 CAS，按受影响行数判定是否算 touched。双驱动器竞态（Codex 的复现）写成仓库层测试 `two_driver_race_cannot_settle_a_newer_claim`（内存 SQLite，直接用仓库 SQL）。
4. **排队的派发不会超出 claim 的有效期。** 仍然整批 claim（这样池名额照旧被占住），但 `dispatch_job` 在每次启动之前先 `renew_claim`：CAS 换新令牌，换不到就跳过这次启动。陈旧期因此只需覆盖一次启动（约 50 秒），不需要覆盖整批（16 × 50 秒）。本进程的驱动器是串行的，恢复只在两轮推进之间跑，所以不会释放自己正在启动的 claim；能抢走它的只有别的进程。
5. **`save_progress`** 的 UPDATE 加上 `status <> 'claimed'`，并且只写有变化的行（`IS NOT` 比较 status / binding_id / result_json / error）。归约器从不修改 claimed 任务，所以跳过 claimed 行不会丢状态；顺带堵上了一个洞：拿着旧快照的进度保存以前会把 claimed 改回 pending。
6. **直接查 claimed 行**：`WorkflowRepository::claimed_tasks()` 返回 `(workflow_id, stage_index, task_key, token)`，没有状态过滤，也没有条数上限。另有 `claimed_tasks_of(id)`，目前只有测试在用。
7. **tick 接管会通知且不重复。** `run_driver` 维护一个 `recovered` 集合，被恢复的工作流在下一轮推进时 `announce = true`，和这一轮本身的变化合并成一次 `workflow-changed`。`advance_one` 的公开签名不变（内部改调 `advance_announcing(.., false)`）。
8. 见上面的时间戳策略。

**行为变化（需要知道的；第二轮已改回：桌面启动是独占恢复，立即重派）**：崩溃后重启，没有回执的 claim 不再立即重派，要等到取得之后满 10 分钟（之后最多再等一个 tick）。这正是第 1 条要求的保守取舍：派发可能还在别的进程里进行。有回执的 claim 行为不变（立即处理）。

**新增 / 修改的测试**（全部在 core，桌面只调整了一处）：
- 仓库：`two_driver_race_cannot_settle_a_newer_claim`（第 3 条）、`save_progress_skips_claimed_and_unchanged_rows`（第 5 条）、`claim_tokens_strictly_increase`；`claim_is_compare_and_set` 改为带令牌。
- 服务：
  - `claim_recovery_decision_table`：扩展到 3 种年龄 × 回执状态，空 session 字符串当作无会话；
  - `claim_age_policy_bounds_skew_and_distrusts_garbage`：用字面量 599 / 600 秒、120 / 121 秒钉住边界；
  - `receipts_settle_at_once_and_only_receiptless_claims_wait_until_stale`（第 1 条）；
  - `recovery_settles_claims_in_terminal_workflows`（第 2 条）；
  - `recovery_finds_claims_beyond_the_listing_limit`（第 6 条，200 个更新的活跃工作流把目标挤出列表）；
  - `untrusted_claim_tokens_are_rearmed_not_released_or_stranded`（第 8 条，格式错误与 2099 年两种情况）；
  - `settles_compare_the_claim_token`：服务层的 CAS 与续期，结算落空时不唤醒。
  - 两个已有的恢复测试，先把 claim 调旧 11 分钟（模拟很久以前的崩溃）。
- 驱动器：
  - `a_queued_job_whose_claim_was_taken_over_is_not_launched`（第 4 条）：第一个任务挂在闸门上时，另一个驱动器释放并重新 claim 第二个；放行后第二个不派发，对方的令牌不被改动。
  - `tick_adoption_is_announced_once`（第 7 条，`start_paused`）：tick 接管一个已完成的子任务，同一轮推进到 Done，只发一次事件。
  - `tick_adoption_of_a_running_child_is_announced`：接管仍在运行的子任务，推进本身没有变化，也要发一次。
  - `driver_recovers_claims_before_dispatching` 只把无回执的那个 claim 调旧。
- 桌面：`workflow_driver_tests::driver_recovers_claims_before_dispatching` 同样只把无回执的 claim 调旧（`DriverApp` 多持一个 `workflow_db`）；`workflow_tools` 的测试 `job()` 补上 `claim_token`。

**变异检查**（在 `cf2afb96` 上做：改坏 → 跑 core `workflow` 测试 → 还原），共 28 种：

全部被抓住，其中 1 种是第一轮存活后补测试才抓住的：
- 第 1 条：有会话的回执也要等陈旧；无会话的回执也要等陈旧；新鲜的无回执 claim 立即释放。
- 第 2 条：恢复只查活跃工作流；启动不恢复（只靠 tick）；启动时先推进一轮再恢复。
- 第 3 条：结算不比令牌；续期不比令牌；结算丢弃受影响行数（恒为成功）；令牌只取秒级墙钟（不单调、会撞）。
- 第 4 条：claim 丢了照样启动；启动前不续期；续期后 job 仍拿旧令牌。
- 第 5 条：`save_progress` 写 claimed 行；`save_progress` 写未变化的行。
- 第 6 条：恢复按列表的方式截到 200 条。
- 第 7 条：
  - tick 不恢复；
  - 恢复后不通知；
  - 恢复时单独发一次、推进时再发一次（重复）；
  - recovered 集合不清空，以后每一轮都通知（B7d）。B7d 第一轮**存活**：没有测试让被恢复的工作流再推进第二轮。`c497925a` 让 `tick_adoption_of_a_running_child_is_announced` 再等一个 tick，断言事件仍然只有一次，重跑后被抓住。
- 第 8 条：
  - 格式错误按 Stale 处理；
  - 不限制超前；
  - Untrusted 永远等待；
  - Untrusted 立即释放；
  - 重新武装时不换令牌；
  - 陈旧期改成 1 分钟；
  - 偏差容忍改成 10 分钟。

**门禁**（做法同 §4.1k）：
- clippy `-D warnings` 通过；all-targets 报错集合与基线相同（40 条）。第一次跑多出 4 条 `[parent.id.clone()]`，都来自新测试，提交前改成 `as_str()`。
- fmt 通过；golden 字节相同。
- `cargo test -p cc-panes --lib`：1210，与基线相同。
- core lib：2452 → 2464（新增 12 个），外加已知的 `macos_privacy` 环境性失败；`tests/it` 175 个通过。
- 完整门禁是在 `c497925a` 上跑的。`cf2afb96` 跑的是提交前同一份代码（除那 4 处 `as_str` 以外），加上提交后的 core `workflow` 测试。

**留给后面的**：
- 两个进程同时跑驱动器仍然要先有 W1 租约。令牌 CAS 保证两个驱动器不会互相覆盖结算，但阻止不了「对方的 claim 陈旧后被释放并重派」：比如对方挂在一次超过 10 分钟的启动上。
- 结算落空、等恢复接管的那次启动，最迟要到下一个 tick 才会被接管（这里不主动唤醒）。

#### 第二轮审阅（Codex）后的修改

本轮提交：`6c464ea1`（V51 迁移）、`3f7c8bd3`（逻辑）、`5f7d900f`、`89a9764b`（补测试）。上面「不改 schema」那一段**作废**，改为下面的设计。

**改用迁移（V51）。** 用 `updated_at` 当令牌有两个问题。一是令牌跨进程不唯一。二是进程内的高水位 `LAST`：时钟往回跳之后，重新武装出来的令牌一直处在「未来」，在跳回的那段时间里始终是 Untrusted。所以新增两列：
- `claim_generation INTEGER NOT NULL DEFAULT 0`：每次 claim 和续期都 +1，作为 CAS。它由数据库原子递增，跨进程唯一。
- `claimed_at TEXT`：最近一次 claim 或续期的墙钟时间，只用来判断陈旧。

迁移的约定：
- 迁移只追加，归桌面所有；daemon 不跑迁移，以后在 W2 里检查 schema 版本。
- 只加列，旧代码照常读写这张表。
- 已经是 claimed 的存量行，回填 `claimed_at = updated_at`，也就是此前 3.1b 用的值。
- 迁移按语句执行，重放时撞上已存在的列只跳过那一条（与 V42 的约定一致）。
- 测试 `migration_v51_adds_claim_generation_and_backfills_claimed_at` 把表重建成 V50 结构，验证回填，再在已有列上重放一遍 V51。`migration_42_…` 里的已应用版本列表照惯例加上 51。

改成迁移之后：
- 去掉了 `claim_token()` 和 `LAST`；`DispatchJob.claim_token` 改为 `claim_generation: i64`；`ClaimedTask` 改为带 `generation` 和 `claimed_at`。
- `claim_task` 和 `refresh_claim` 用 `UPDATE … RETURNING claim_generation`。
- 新增 `rearm_claim`：只把 `claimed_at` 改成现在，**世代不变**，所以不会把 claim 从持有者手里拿走。
- 时钟往回跳之后，`claimed_at` 超前超过 2 分钟 → Untrusted → 重新武装成「现在」。这时已经没有 `LAST`，「现在」就是真实时间，10 分钟后正常变成 Stale。

**1. 陈旧的进度保存（MUST-FIX）。** `save_progress(before, after)` 改为：
- 只写归约器真正改动的行，并且每一行都带上原状态作条件：
  - workflows 行要求 `status = before.status`；
  - stage 行要求 `status` 和 `error` 等于原值；
  - task 行要求 `status` 和 `binding_id` 等于原值。
- 任何一行条件不满足，就整个事务回滚，返回 `Ok(false)`。
- 涉及 `claimed` 的转换直接拒绝（`Err`），因为归约器从不 claim，也不结算 claim。
- `advance` 遇到冲突就重新读取、重新归约，最多 8 次（`ADVANCE_ATTEMPTS`）。`fail_orphan` 走同一套。

这样，「B 用旧快照把已 running 的任务写回 pending，然后再 claim 一次」以及「旧的 claimed 快照复活一个已结算的 claim」都做不到了。仓库层的 SQLite 复现测试是 `stale_progress_save_cannot_resurrect_a_settled_task`。服务层有两个测试：
- `a_stale_reduction_is_discarded_and_reduced_again`：旧快照这一轮什么都不写，也不 claim；
- `advance_retries_after_a_concurrent_write`：用一个只在测试里编译的钩子 `before_save`，在保存前插入一次「另一个写者」，`advance` 应重新归约，不报错、也不重派。

同一个桌面进程里的竞态也就此堵上，例如驱动器与审批命令之间。

**2. 恢复中途出错（MUST-FIX）。** `recover_claims` 返回 `RecoveryReport { settled, incomplete }`：
- 某个工作流出错，只停下这个工作流（进 `incomplete`），其余工作流照常处理；已经结算的照常通知。
- 只有列出 claimed 行这一步本身失败才返回 `Err`。

驱动器这一侧：
- `incomplete` 里的工作流不推进；如果是 `Err`，就什么都不推进。
- 下一个 tick 重新恢复，并用新结果替换上面这份清单。
- 欠着的通知（`recovered`）在每次恢复后重新入队，被扣住的工作流以后还会补发通知。

测试：
- 服务层 `a_recovery_error_holds_back_only_its_workflow`：用 SQLite 触发器只让一个任务的更新失败。
- 驱动器 `a_workflow_whose_recovery_failed_is_held_until_a_tick_completes_it`：被扣住的工作流里，pending 的兄弟任务不派发；另一个工作流的接管照常通知；tick 补完恢复之后，阶段失败。

**5. 桌面启动恢复（SHOULD-FIX）。** 新增 `RecoveryMode`，作为 `run_driver` 的第 4 个参数：
- `ExclusiveStartup`：没有回执的 claim 无论多新都立即释放。桌面启动时传这个值。理由是 single-instance 守卫、编排循环守卫，以及回执在会话创建之前已经写入。
- `Shared`：tick 和以后的共享驱动器都用这个，仍然按年龄判断。

护栏改成检查桌面以 `run_driver(driver, rx, cancel, RecoveryMode::ExclusiveStartup)` 启动（比较时去掉空白）。桌面测试去掉了「调旧 11 分钟」，改为断言重启后立即重派。

另外，安全 tick 在两轮推进之间也会检查（`tick_due`：`biased` 的 `select!` 加一个立即就绪的分支），所以连续不断的唤醒不会把恢复饿死。测试是 `the_safety_tick_recovers_even_while_dispatch_never_idles`：16 个串行任务，每个 10 秒，期间另一个工作流的回执在 75 秒内被接管。

**6. 回执查找（SHOULD-FIX）。** 改为 `TaskBindingService::find_workflow_receipt`：
- 按 metadata 的 `workflowTask.{workflowId, stageIndex, taskKey}` 一条查询直接找，不再分页遍历父任务的子任务，也不要求 `parent_id`，因为回执本身已经能确定是哪个任务。
- metadata 不是合法 JSON 的行，用 `json_valid` 跳过。
- 匹配到多个时，有会话的优先，其次取最新的。

测试 `recovery_finds_the_receipt_by_its_metadata` 覆盖四种情况：回执不挂在父任务下；有坏 metadata 的兄弟；比它新、但没有会话的重复回执；比它新、有会话、但属于别的阶段或别的工作流的回执。

**8.** `settles_compare_the_claim_generation` 在落空的结算之前就记下 `woken_before`，并断言落空之后唤醒次数不变。

**7. 留给 W1 的前提（不在本批实现）。**
- **正在进行的启动需要 fencing。** 第二个驱动器在 A 还在启动时看到「有回执、无会话」，会按规则把任务判失败（`dispatch.rs:571/630` 之间的窗口），于是一个本来健康的启动被判失败。要堵住它，回执或启动流程需要带上 claim 世代，由持有者 fence。
- **恢复的所有权必须独占。** 只有持有 W1 租约的一方可以跑 `Shared` 恢复和派发。`ExclusiveStartup` 只能由确知自己独占的进程使用（今天只有桌面）。

在 W1 落地之前，daemon 不得启用驱动器（同 §5）。

**本轮变异检查**（在 `5f7d900f` 上做，方法同上；桌面两种跑桌面测试），共 32 种，全部被抓住。其中 8 种第一轮**存活**，由 `89a9764b` 补测试后被抓住：
- 第 1 条：
  - task 行不比原状态（R1a，存活后补）；
  - stage 行不比原状态；
  - workflows 行不比原状态（R1c，存活后补）；
  - 允许涉及 claimed 的转换；
  - 冲突被忽略、照用旧归约；
  - 不重试；
  - 冲突时提交了一半（R1g，存活后补）；
  - 未变化的行也写。
  - 补的测试是 `every_changed_row_checks_its_own_prior_state`。
- 第 2 条：
  - 出错就中止整轮；
  - 驱动器不看被扣清单（`held`）；
  - 被扣清单从不清空；
  - 列 claimed 行失败时不扣住（R2d，存活后补）；
  - 出错的工作流后面的 claim 照常处理（R2e，存活后补）。
  - 补的测试：`nothing_advances_while_claims_cannot_be_listed`（让一行 claimed 的世代不是整数，只有列表查询会失败）；在 `a_recovery_error_holds_back_only_its_workflow` 里加上 `b-later`。
- 世代 / 时钟（第 3、4 条）：
  - 结算不比世代；
  - claim 时世代不 +1；
  - 续期时世代不 +1；
  - 续期不重置 `claimed_at`（R4d，存活后补：`renew_and_rearm_reset_claimed_at`）；
  - 重新武装不比世代；
  - 重新武装时世代 +1；
  - 陈旧仍按 `updated_at` 判断；
  - 迁移不回填。
- 第 5 条：
  - 启动模式被忽略；
  - tick 用了独占模式（R5b，存活后补：tick 期间另一个工作流里新鲜、无回执的 claim 必须保持 claimed）；
  - 两轮推进之间不检查 tick；
  - 启动恢复固定用 Shared；
  - 桌面以 Shared 启动（桌面恢复测试抓住）；
  - 桌面以 Shared 启动（护栏抓住）。
- 第 6 条：
  - 查找时不比 taskKey；
  - 不比 stageIndex（R6b，存活后补）；
  - 去掉 `json_valid` 保护；
  - 优先选没有会话的回执。
- 第 8 条：落空的结算也唤醒驱动器。

第一轮的 28 种变异作用在已经改写的代码上（令牌、`save_progress` 的旧条件），本轮没有原样重跑；它们对应的行为由本轮这 32 种重新覆盖。

**本轮门禁**（在 `89a9764b` 上跑完整一遍）：
- clippy `-D warnings` 通过；all-targets 报错集合与基线相同（40 条）。中途新测试里多出过一条 `await_holding_lock`，在提交前改掉了。
- fmt 通过；golden 字节相同。
- 桌面 lib 1210。
- core lib 2476，外加已知的 `macos_privacy` 环境性失败；`tests/it` 175 个通过。在 `3f7c8bd3` 上那一轮，`task_verification::editing_then_reverting…` 失败过一次，单独重跑 3 次都通过，是 §4.1k 记过的同一个时序抖动。
- `6c464ea1` 单独检出验证过：clippy、core 的 `repository::` 和 `workflow` 测试都通过。

#### 第三轮审阅（Codex）后的修改

Codex 确认以下几项成立：世代 CAS、条件保存、V51 重放、时钟重新武装、独占启动恢复。本轮提交：`f205231a`（V51 增列）、`e2ab733f`（逻辑与测试），以及随后的文档提交。

**1. 已知的启动不得再变成可释放（MUST-FIX）。** V51 还没发布，所以直接在 V51 里加一列 `receipt_binding_id TEXT`，不另开 V52。
- 写入时机：dispatcher 建好子绑定、启动任何会话之前，调用 `WorkflowService::bind_receipt(metadata, binding_id)` 把它记到 claimed 任务行上。这是对 generation 的 CAS，而且只写一次。
- 返回 `Some(false)` 表示 claim 已经丢了，这时不启动。
- 桌面的持久派发（`dispatch.rs`，建绑定之后）经 `workflow_tools::bind_workflow_receipt` 做这一步：失败就把绑定标为 failed，不启动会话。
- `WorkflowDispatcher` 的文档写明了这条契约；core 的假 dispatcher 也照做。

恢复先认这一列：
- 绑定还在：有会话就接管，没有就判失败；
- 绑定已被删：判失败；
- 无论哪种情况都**不会释放**，绑定的 metadata 之后被怎么改写都不影响。

Codex 的复现序列（启动成功 → `dispatch_succeeded` 落库失败 → 恢复结算也失败 → metadata 被普通更新覆盖）写成 `a_recorded_receipt_survives_metadata_replacement`：独占启动恢复也是接管，不释放。其他测试：
- `bind_receipt_is_write_once_for_the_holder`（仓库层）；
- `bind_receipt_refuses_a_lost_claim`；
- 桌面 `durable_dispatch_records_the_receipt_before_launch_and_refuses_a_lost_claim`：真实持久派发后任务行上有回执；持旧世代的 job 不建会话。

**2. 拷贝来的 metadata 会把恢复带偏（MUST-FIX）。**
- 主路径是第 1 条的持久关联。
- 回执指针新增 `claimGeneration`。
- metadata 查找只作为旧数据的兜底，必须满足：
  - 出处：绑定是该工作流的子任务，**或者**它自己的派发信封 `dispatchEnvelope.bindingId` 就是它本身；
  - `stageIndex` 必须是 JSON 整数（`json_type = 'integer'`），JSON `false` 不再匹配阶段 0；
  - 指针里带了 `claimGeneration` 的话，必须是整数，而且等于当前世代（旧指针没有这个字段，照样接受）。

测试：
- `legacy_receipt_lookup_requires_provenance`：别的父任务下、比它新、有会话、metadata 是拷贝来的绑定；无父任务的拷贝；`stageIndex` 为 `false` 或 `"0"`；旧世代。这些都不会胜出，真正的回执仍然被找到。
- `legacy_receipt_lookup_accepts_its_own_envelope_and_prefers_live`。

**3. 扣住期间的唤醒被丢弃（SHOULD-FIX）。**
- 驱动器把落在被扣工作流上的唤醒放进 `deferred`；每次恢复之后，不再被扣的部分重新入队。
- 批准时同一事务里也刷新 `workflows.updated_at`。这样做是安全的：条件保存只比较 status，不比较时间戳。

测试：
- `wake_ups_deferred_by_a_hold_are_requeued_when_it_clears`：200 个更新的活跃工作流把被唤醒的那个挤出重扫列表；第一个 tick 就要把它派发出去；
- `approval_bumps_the_workflow_timestamp`。

**4. 向已失败的工作流启动（SHOULD-FIX）。** `claim_task` 和 `refresh_claim` 在同一条 SQL 里要求两件事：工作流不是终态（running / waiting_approval），任务所在的阶段是 running。串行的批量启动在每次启动前都要续期，所以工作流或阶段一旦失败，排在后面的兄弟任务就续不了期，也就不启动。

测试：
- `claims_and_renewals_require_a_live_workflow_and_running_stage`（仓库层）；
- `queued_siblings_do_not_launch_into_a_failed_workflow`：a 挂起期间别的写者让工作流失败，b 不派发。

仓库测试里原先直接对未开始的阶段 claim 的那几处，改为先用 `started()` 把阶段 0 置为 running（与归约器的顺序一致）。

**5. 批量 claim 中途出错（SHOULD-FIX）。** 改为 `claim_batch`：某个 claim 出错时，本批已经拿到的 claim 按世代放回 pending，然后再返回错误。测试 `a_failed_batch_claim_unwinds_the_claims_already_taken` 用触发器让 b 的 claim 失败，然后验证 a 已回到 pending；去掉触发器后，两个任务都能 claim。

**6. 混合版本写者（文档）。** §4.5 的 W1 / W6 已改：年龄护栏 + CAS **不足以**兜住混合版本的重叠运行。V50 及更早的二进制不认世代和回执列，会无条件结算、按整行写进度。所以在出现任何混合版本的重叠运行之前，W1 / W6 必须先保证写者独占。

**7.** 恢复隔离测试改用固定 id（`wf-a` / `wf-b` / `wf-c`），出错的工作流排在中间，并断言扫描顺序。claim 与回执直接经仓库建立，不依赖 UUID 的排序。

**8.**
- 仓库测试里「最近 claim」的判断改用时间差的绝对值，所以 2999 年的时间判为不通过。
- V51 迁移测试：重放之前先写入非零世代、另一个 `claimed_at` 和回执 id，重放之后断言三者都保持不变。

**本轮变异检查**（在 `e2ab733f` 上做，方法同上），共 22 种，第一轮就全部被抓住：
- 第 1 条（7 种）：
  - 恢复不看已记录的回执；
  - 已记录的回执绑定被删后，按无回执释放；
  - `bind_receipt` 不比世代；
  - `bind_receipt` 允许覆盖已有回执；
  - 桌面不记录回执；
  - 桌面在 claim 已丢时照样启动；
  - 回执指针不带世代。
- 第 2 条（4 种）：
  - 不要求出处；
  - 不认自身信封作为出处；
  - 不检查整数类型；
  - 不比世代。
- 第 3 条（3 种）：
  - 扣住期间的唤醒被丢弃；
  - `deferred` 从不重新入队；
  - 批准不刷新工作流时间戳。
- 第 4 条（4 种）：
  - 可 claim 条件不看工作流状态；
  - 可 claim 条件不看阶段状态；
  - 续期不检查可 claim 条件；
  - claim 不检查可 claim 条件。
- 第 5 条（2 种）：
  - 不回滚已拿到的 claim；
  - 吞掉 claim 错误。
- 第 8 条（2 种）：
  - V51 重放时覆盖 `claimed_at`；
  - V51 重放时重置世代和回执。

**本轮门禁**（在 `e2ab733f` 上跑完整一遍）：
- clippy `-D warnings` 通过；all-targets 报错集合与基线相同（40 条）。
- fmt 通过；golden 字节相同。
- 桌面 lib 1211（新增 1 个）。
- core lib 2485，外加已知的 `macos_privacy` 环境性失败；`tests/it` 175 个通过。
- `f205231a` 单独检出验证过：clippy 通过，core 的 `repository::` 和 `workflow` 测试都通过。

#### 第四轮审阅（Codex）后的修改

Codex 用分支上的 SQL 在内存 SQLite 里逐条复现，确认以下几项成立：已记录回执的路径、批准并发、非工作流派发。本轮提交：`7e7bd79b`（逻辑与测试）、`f1cbd184`（补测试，见变异检查），以及随后的文档提交。没有 schema 变更。

**1. 旧回执仍可能被释放（MUST-FIX）。** 场景：V50 时代 claimed、子会话还活着的任务经过迁移。恢复通过 metadata 找到回执，但结算失败；之后普通更新覆盖了 metadata，下一次过期恢复就会释放 claim，造成二次启动。
- 修法：metadata 兜底路径找到回执后，**先**用 `bind_receipt`（比世代、只写一次）把它记进 `receipt_binding_id`，**再**结算。以后的恢复都走已记录回执的路径，按第三轮第 1 条的规则只会接管或判失败，不会释放。
- 记录失败（返回 false，表示 claim 已变）时什么都不结算，这个工作流记为 incomplete，下一次恢复重来。

测试：
- `a_legacy_receipt_is_pinned_before_settling`：Codex 的复现序列。V50 指针（不带世代）、有会话的子绑定；触发器让结算失败、但允许写回执列；然后覆盖 metadata、去掉触发器，过期恢复的结果是接管（Running），不是释放。
- `a_legacy_receipt_that_cannot_be_pinned_settles_nothing`。

**2. 兄弟绑定能赢得兜底查找（MUST-FIX）。**
- 绑定自己的派发信封里有 `dispatchEnvelope.bindingId`、而且不是它自己的 id，就不是候选（不论它挂在哪个父任务下）。
- 查找改为 `find_workflow_receipts`，按 `created_at, rowid` 返回最多 2 个候选，不再「有会话优先、最新优先」地挑一个。
- **多于 1 个候选即视为歧义：既不接管也不释放**（独占启动也一样）。该工作流记为 incomplete 并打日志（列出候选绑定 id），驱动器照常扣住它，任务保持 claimed，不会被重复启动或错误接管。
- **人工处理：** 看日志里的候选 id，把错误那个绑定的 `workflowTask` metadata 删掉（或删掉该绑定），下一次恢复就会按唯一回执处理。只有 V51 之前启动、还没记下回执的 claim 会走到这里。

测试：
- `a_sibling_whose_envelope_names_another_binding_is_not_a_receipt`：同一工作流下、拷贝了回执 metadata 和别人信封的兄弟绑定（有会话）不被采用，真正的回执（无会话）被采用，任务判失败。
- `ambiguous_legacy_receipts_hold_the_workflow`：两个都合格的子绑定；独占启动、共享、以及超过 10 分钟后的共享恢复都不结算，任务保持 claimed，工作流在 `incomplete` 里。
- 原 `legacy_receipt_lookup_accepts_its_own_envelope_and_prefers_live` 改名为 `legacy_receipt_lookup_accepts_its_own_envelope`：「优先有会话的」那一半现在属于歧义，由上一个测试覆盖。

**3. 批量 claim 瞬时出错后唤醒丢失（MUST-FIX）。** 场景：一个恢复过的旧工作流排在 200 个更新的工作流之后；`claim_batch` 出错，全部回滚，什么都没 claim，`updated_at` 也没变，之后没有 tick 会再捡起它。
- 修法：`advance_announcing` 返回这次推进是否成功；`advance` 出错时，驱动器把这个 id 放进 `deferred`，下一个 tick 的恢复之后重新入队（不再被扣的才入队，与第三轮第 3 条同一路径）。
- 测试 `a_failed_pass_is_retried_on_the_next_tick`：旧工作流的阶段已 running、任务已回到 pending，`updated_at` 设为 2000 年，前面有 200 个更新的活跃工作流；触发器让 claim 失败，唤醒后什么都没派发；去掉触发器，第一个 tick 之后它被派发。

**本轮变异检查**（在 `7e7bd79b` 上做，方法同上），共 8 种：
- 第 1 条（3 种）：不记录旧回执；结算之后才记录；忽略记录失败。
- 第 2 条（3 种）：接受信封指向别的绑定的候选；歧义时取一个；查找只取 1 个。
- 第 3 条（2 种）：失败的推进不放进 `deferred`；推进出错报告为成功。

第一轮有 1 种存活（忽略记录失败）：已有测试里没有让记录失败的场景。`f1cbd184` 补了 `a_legacy_receipt_that_cannot_be_pinned_settles_nothing`，重跑后它也被抓住，8 种全部被抓住。

**本轮门禁**（在 `f1cbd184` 上跑完整一遍）：
- clippy `-D warnings` 通过；all-targets 报错集合与基线相同（40 条）。
- fmt 通过；golden 字节相同。
- 桌面 lib 1211（无变化，本轮只改 core）。
- core lib 2490（新增 5 个），外加已知的 `macos_privacy` 环境性失败；`tests/it` 175 个通过。

### 4.1m 3.3 记录（启动管线迁入 core `session_launch`）

3.3 按 docs/123 的 S5 落地，完整记录（提交、纯搬移、测试数、与 docs/123 §6.1 的偏差、变异检查、留给 S9 的事项）见 **docs/123 §8.1「S5 / 3.3 记录」**。要点：core 新模块 `cc-panes-core/src/services/session_launch/`（端口 `LaunchEnvironment` ⊃ `LaunchSessionBackend` ⊃ `LaunchHistoryBackfill`，窄上下文 `LaunchCtx`）；两次纯搬移 ★`f2981381`、★`12bebabb` 已登记 blame-ignore；src-tauri 只留 `DesktopSessionBackend` / `DesktopLaunchEnvironment`、传输层 DTO 转换与旧签名包装；§4.1i / §4.1j 的特征测试、步骤顺序测试、golden、REST 清单均未改动照过。

### 4.2 修订后的执行顺序

阶段 2 的接缝和特征测试是 1.10、1.14、1.15 的**硬前置**，不能放在后面。顺序如下：

1. **剩余低风险搬移**：1.6、1.7、1.8、1.9、1.11、1.12，再加上新增的 1.16–1.19（薄包装、文件和面板、历史和恢复、`ServerHandler`）。
   - T1（只动测试）：把主测试模块的共享夹具（`local_runtime`、`DirectiveTestBackend` 等）集中到 `test_support.rs`。放在 1.11 之前做，因为 reports/directives 的测试是主测试模块的大头。
2. **阶段 2.1–2.6 加特征测试**（已完成，见 §4.1e–§4.1h）：
   - 2.1 同时补上 P0.4 事件契约断言（`RecordingUi`）——已做；
   - 2.6：`AppState::for_test`、launch/浏览器/通知/`LateServices`/状态通知 listener 端到端——已做（§4.1h）。
3. **高风险搬移**。按下面的顺序，每项先补本项的特征测试（都基于 `AppState::for_test`），再搬：
   1. **1.10（REST）**（已完成，§4.1i）：先补 Router 请求级测试，覆盖 401、404、405、限流、token 轮换、middleware 顺序（Axum 里后加的 `.layer` 包在外层，所以请求进来依次经过 `DefaultBodyLimit` → CORS → `mcp_auth_middleware` → `inject_mcp_accept_headers` → handler），桥子路由的生产构造（`start()` 里的 `BridgeCredentials`），以及 `handle_hook_event` 的状态跃迁。`app_state_wiring_tests.rs` 的 `test_router`/`send` 可以复用。然后把 `build_router`、`BridgeSubRouters`、认证中间件和 REST handler 搬到 `transport/*.rs`。
   2. **1.13（binding 和 plan 工具）**（已完成，§4.1i）：先补 TaskBinding 更新、report revision 的测试，以及自动汇报与权限、回答、重试、发送之间先后顺序的测试，再搬。
   3. **1.14（dispatch 和 launch）**（已完成，§4.1i）：先补测试，覆盖 durable receipt、状态写入、spawn 失败、取消、provenance、晚到成功回收、`run_durable_dispatch` 失败回写，以及 REST 和 MCP 两份 launch 的差异（2.8 要用）。再搬 `launch_task`、`create_launch_session` 等。
   4. **1.15（listener 和 `start()`）**（已完成，§4.1i）：通知 listener 已经提成 `subscribe_status_notification_listener`（§4.1h），只剩搬到 `hooks/transition_listeners.rs`。另外把 worker report 补投 listener 也提出来，补「注册顺序」测试。把 `start()` 在拿到 AppState 之后的部分（`heavy_job_gate` 回退、spawn 驱动器和扫描）做成可测函数。
4. **2.7–2.8**：窄上下文；合并两份 launch。
5. **阶段 3**。

### 4.3 主文件剩余符号 → 目标模块 → 批次

基准：`refactor/orch-split`（批次 1 和护栏加固之后）。**批次 2、3 已完成的行**在"批次"列标了 ✅（`refactor/orch-split-2`、`refactor/orch-split-3`），其行号已失效；未完成行的行号仍是批次 1 之后的位置，以符号名为准。主文件共 17217 行，其中**生产代码 1–13244 行**（`#[cfg(test)] mod tests` 之前），**主测试模块 13245–17217 行（约 3970 行）**；另有 6 个 `include!` 测试文件共 2120 行，它们在 `services/` 下，不计入主文件行数。

**两个目标分开算**：
- **生产代码行数**（`mod tests` 之前）：阶段 1 结束（含 1.10、1.13–1.15）后降到 **< 1500**。
- **主文件总行数**：只有测试跟着代码一起搬（1.2/1.4 的做法），再加上 T1 抽出共享夹具，总行数才会降下来。阶段 1 结束后目标是 **< 2500**；`include!` 文件不动（见第 5 节）。

下表行号是当前分支的近似位置，用来定位；以符号名为准。

| 符号（主文件当前位置） | 目标模块 | 批次 |
|---|---|---|
| 头部 `#[path]` 声明、imports、`pub use`（1–157） | 留在主文件 | — |
| REST/事件 DTO：`LaunchTaskRequest`、`LaunchTaskResponse`、`ProjectInfo`、`ProjectsResponse`、`TaskStatus`（158–244） | `transport/rest_launch.rs`（`TaskStatus` 去 `dispatch/task_status.rs`） | 1.10 |
| 事件 DTO：`OrchestratorLaunchEvent`、`OrchestratorOpenFolderEvent`、`OrchestratorOpenFileEvent`（245–317），`OrchestratorCloseFileEvent`、`OrchestratorQueryEvent`（724–736） | `ports.rs` 的事件契约模块 | 2.1 |
| `ApiError`（737） | `transport/router.rs` | 1.10 |
| 派发辅助：`parse_launch_cli_tool`、`choose_parent_tab_id`、`reconcile_parent_session_id`、`apply_dispatch_parent`、`record_resolved_provider`、`dispatch_binding_metadata(_with)`、`dispatch_task_environment`、`dispatch_envelope_from_binding`、`default_dispatch_binding_title`、`bounded_dispatch_error`（318–579） | `dispatch/dispatch.rs` | 1.14 |
| pipe-event：`pipe_workspace_id`、`PipeEventSpec`、`emit_pipe_event`（424–516） | `dispatch/dispatch.rs`。reports 也在用，1.11 先做时留在父模块 | 1.14 |
| `parse_provider_selection`（580） | `session/launch.rs` | 1.14 |
| `parse_memory_scope`（591） | `admin/memory_todo_skill_tools.rs` | 1.8 ✅ |
| runtime kind：`LaunchRuntimeKind`、`parse_launch_runtime_kind`、`workspace_environment_to_runtime_kind`、`workspace_runtime_kind`、`cli_workspace_default`、`effective_cli_default_key`、`ResolvedLaunchRuntime`、`resolve_runtime_launch_cwd`（605–692） | `session/launch_runtime.rs` | 1.6 ✅ |
| `parse_runtime_mcp_mode`、`parse_runtime_skill_mode`、`parse_bridge_mode`（693–723） | `admin/launch_profile_tools.rs` | 1.7 ✅ |
| `StartLocks`、`AppState`（746–830） | 留在主文件（组合根） | — |
| `backend_call_for_state`、`backend_call`、`caller_launch_id_from_extensions`（831–879） | 留在主文件（横切） | — |
| 状态和 wait：`adjust_session_status_info_for_query`、`resolve_caller_session_id(_for)`、`QueriedSessionStatus`、`probe_pending_approval`、`query_all_session_statuses(_detailed)`、`query_session_status(_detailed)`、`session_status_json`、`WAIT_FOR_SESSION_*`、`normalized_wait_timeout_ms`、`WaitForSessionResult`、`WaitObservation`、`observe_wait_status`、`wait_for_session_with_query`、`query_session_status_for_automatic_submit`（854–1215） | `session/status_wait.rs` | 1.12 ✅ |
| `OrchestratorService` 结构和访问器（1216–1408） | 留在主文件（外观） | — |
| `OrchestratorService::start`（1409–2000）：两个状态机 listener 闭包 | `hooks/transition_listeners.rs` | 1.15 |
| `OrchestratorService::start`：runtime 线程、manifest、各类 spawn | `lifecycle.rs` | 1.15 |
| `OrchestratorService::start`：参数装配和 AppState 构造 | 留在主文件 | — |
| `TASK_QUEUE_PERMISSION_REQUEST_PATH`、`build_router`（2001–2157）；`MCP_SURFACE_MOUNTS` 留在 `McpSurface` 旁边 | `transport/router.rs` | 1.10 |
| `mcp_auth_middleware`、`inject_mcp_accept_headers`（2158–2210） | `transport/auth.rs` | 1.10 |
| 92 个 `Mcp*Params`（2213–3806），以及 `McpMemory*Params` 的 `into_*`、`From<McpUpsertRunnerProfileParams>`、`From<McpTriggerNotificationParams>`、`notification_metadata_schema` | `mcp/params_*.rs` 按领域拆；AI 面板、browser、runner、cursor bridge 的参数并入对应的 `ui/`、`admin/` 文件 | 1.9 ✅（见 4.1c） |
| `decode_terminal_escapes`（2815） | `session/io_tools.rs` | 1.12 ✅ |
| `task_binding_query_json`、`compact_task_bindings`（3365–3406） | `collaboration/binding_tools.rs` | 1.13 |
| 配置辅助：`trim_optional_string`、`required_trimmed`、`normalize_cli_launcher_*`、`clean_*`、`normalize_target_runtime`、`push_unique`、`build_runtime_mcp_policy`、`build_runtime_skill_policy`、`validate_runtime_shared_port`、`allocate_runtime_shared_port`、`build_runtime_shared_mcp_servers`、`runtime_profile_matches_key`、`find_runtime_project_index`、`ensure_mcp_yolo_profile_allowed`、`resolve_orchestrator_launch_profile`、`list_launch_profiles_impl`、`launch_profile_bindings`、`delete_launch_profile_impl`、`bind_workspace_launch_profile_impl`（3807–4468） | `admin/launch_profile_tools.rs` | 1.7 ✅ |
| `build_upsert_shared_mcp_server_config`、`mask_mcp_env_values`、`to_masked_mcp_json`（4055–4135） | `admin/mcp_config_tools.rs` | 1.7 ✅ |
| `unfinished_bindings_in_workspace`、`set_workspace_archived_impl`、`set_workspace_project_archived_impl`、`update_workspace_path_impl`（4282–4401） | `admin/workspace_tools.rs` | 1.8 ✅ |
| `DEFAULT_SESSION_OUTPUT_LINES`（4469） | `session/io_tools.rs` | 1.12 ✅ |
| `McpSurface`、`MCP_SURFACE_MOUNTS`、`McpToolHandler` 结构、`new`/`for_surface`/`router_for_surface`、`tool_router()` | 留在主文件 | — |
| `McpToolHandler::resolve_parent_session_from_caller`、`record_launching_task` | `session/launch.rs` | 1.14 |
| `McpToolHandler::ccchan_say_impl` | `session/io_tools.rs` | 1.12 ✅ |
| `McpToolHandler::try_sync_spec_for_todo` | `admin/memory_todo_skill_tools.rs` | 1.8 ✅ |
| `McpToolHandler::create_runtime_config_impl`、`resolve_runtime_profile_preview`、`supported_cli_launcher_ids`、`list/set/clear_cli_launcher_override(_impl)` | `admin/launch_profile_tools.rs` | 1.7 ✅ |
| `McpToolHandler::resolve_dispatch_plan`、`create_dispatch_binding`、`mark_dispatch_binding_*`，自由函数 `dispatch_running_status`（5001–5275） | `dispatch/dispatch.rs` | 1.14 |
| `McpToolHandler::workspace_of_project`、`caller_launch_record` | 留在主文件（批次 1 的决定，见 4.1） | — |
| 工具 `dispatch_task`、`run_durable_dispatch`、`launch_task`（5292–5898） | `dispatch/dispatch.rs`；`launch_task` 去 `session/launch.rs` | 1.14 |
| 工具：launch profile、runtime config、CLI launcher（5899–6005） | `admin/launch_profile_tools.rs` | 1.7 ✅ |
| 工具：项目 MCP 和共享 MCP（6006–6280） | `admin/mcp_config_tools.rs` | 1.7 ✅ |
| 工具 `memory_*`（6281–6357） | `admin/memory_todo_skill_tools.rs` | 1.8 ✅ |
| 工具 `list_projects`，workspace 相关的 `list_workspaces`、`get_workspace`、`create_workspace`、`add_project_to_workspace`、`set_workspace_*`、`update_workspace_path`、`scan_directory` | `admin/workspace_tools.rs` | 1.8 ✅ |
| 工具 `get_task_status`、方法 `task_dispatch_status`（6408–6469） | `dispatch/task_status.rs` | 1.8 ✅ |
| 工具 `query_todos`、`create_todo`、`update_todo`、`list_skills`、`list_external_skills`（6679–6794） | `admin/memory_todo_skill_tools.rs` | 1.8 ✅ |
| **薄包装**（约 6795 起）：`open_terminal_tab`、`create_worktree`、`list_ssh_machines`、`check_ssh_machine`、`list_contacts`、`message_contact`、`create_bot`、`update_bot`、`get_bot`、`gh_*` | 各自已有的兄弟文件（`open_terminal_tab.rs`、`create_worktree.rs`、`ssh_machine_tools.rs`、`mesh_tools.rs`、`bot_tools.rs`、`github_tools.rs`） | 1.16 ✅ |
| **文件和面板**：`open_folder`、`open_file`、`close_file`、`list_open_files`、`list_panes`、`message_tab`（6795–6896、7021–7122），`query_frontend_panes`、`apply_pane_locations`（8291–8371） | `ui/files_panes.rs` | 1.17 ✅ |
| 会话 I/O 工具：`write_to_session`、`submit_to_session`、`get_session_status`、`wait_for_session`、`list_sessions`、`kill_session`、`trigger_notification`、`send_to_phone`、`ccchan_say`、`get_session_output`（7123–7372） | `session/io_tools.rs`（`session_io_tool_router`） | 1.12 ✅ |
| **历史和恢复**：`list_launch_history`、`list_resume_sessions`、`list_claude_sessions`（7373–7628） | `session/history_tools.rs` | 1.18 ✅ |
| binding 和协作工具：`create/update/delete_task_binding`、`find_task_binding_by_session`、`get_task_dispatch`、`report_to_leader`、`ask_leader`、`answer_worker_permission`、`retry_task`、`send_to_worker`、`query_task_bindings`（7629–8047） | `collaboration/binding_tools.rs` | 1.13 |
| plan 工具：`register_plan_leader/worker/child`、`get_plan_collaboration`、`reconcile_plan_collaboration`、`list_recent_plans`、`search_plans`、`set_plan_archived`，以及 `collect_plan_live_sessions`（8048–8290） | `collaboration/plan_tools.rs` | 1.13 |
| **`impl ServerHandler for McpToolHandler`**（8372–8443） | `mcp/handler.rs`（模块名 `mcp_handler`） | 1.19 ✅ |
| 启动 runtime 解析：`parse_wsl_unc_path`、`windows_path_to_wsl_path`、`find_workspace_for_launch`、`ProjectLaunchContext`、`resolve_project_launch_context`、`apply_project_launch_context_to_request`、`join_remote_path`、`workspace_relative_path`、`resolve_wsl_launch_info`、`resolve_ssh_launch_info`、`runtime_notice`、`select_launch_runtime_kind`、`validate_fork_runtime`、`fork_runtime_conflict`、`resolve_launch_runtime`（8444–8936） | `session/launch_runtime.rs` | 1.6 ✅ |
| `normalize_path`、`registered_path_matches`、`mark_project_path_seen`、`is_project_registered`（8937–8978） | 留在主文件（REST 和 MCP 共用的路径白名单） | — |
| `verify_token`、`check_rate_limit`（8979–9008） | `transport/auth.rs` | 1.10 |
| `handle_health`、`handle_launch_task`、`handle_list_projects`、`handle_task_status`（9009–9482） | `transport/rest_launch.rs` | 1.10 |
| `WriteToSessionRequest` 等请求体，`normalize_ccchan_say`、`emit_ccchan_say`，`handle_list_sessions`、`handle_session_status`、`handle_write_to_session`、`handle_submit_to_session`、`handle_kill_session`、`handle_trigger_notification`、`handle_ccchan_say`（9483–9915） | `transport/rest_sessions.rs` | 1.10 |
| `HookEventRequest`、`TaskQueuePermissionRequest`、`task_queue_permission_http_response`、`handle_task_queue_permission_request`、`handle_hook_event`、`record_live_prompt`、`parse_cc_pane_event`、`handle_session_started`、`handle_session_identity_cleared`（9916–10375，不含 memory） | `transport/rest_hooks.rs` | 1.10 |
| `handle_memory_recall`、`MemoryRecallBody` | `transport/rest_memory.rs` | 1.10 |
| `Plan*Body`、`PlanRecentQuery`、`handle_plan_tag/recent/search/set_archived`、`record_plan_as_memory`、`format_plan_memory_content`、`limit_chars`（10388–10716） | `transport/rest_plan.rs` | 1.10 |
| `generate_token`（10717） | `lifecycle.rs` | 1.10 |
| `cleanup_stale_tasks(_at)`、`task_status_from_session_status`、`refresh_task_status`（10725–10784） | `dispatch/task_status.rs` | 1.8 ✅ |
| 启动 prompt 和建会话：`PROMPT_FILE_THRESHOLD`、`PASTE_READY_*`、`CREATE_LAUNCH_DEADLINE`、`LaunchPromptDelivery`、`prepare_launch_prompt`、`write_prompt_file`、`externalize_long_prompt`、`wait_for_paste_ready`（10785–10891） | `session/launch_prompt.rs` | 1.14 |
| `create_launch_session`、`ResolvedLaunchProvider`、`create_backend_session_with_deadline`、`submit_text_to_session`（10892–11104） | `session/launch.rs` | 1.14 |
| reports：`LeaderReportResult`、`ReportDeliveryLocks`、`report_delivery_lock`、`report_delivery_key`、`ReportRuntime`（11105–11198），以及 `PENDING_REPORT_*` 到 `send_worker_report_to_leader_with_attempt_and_queued_at`、`sanitize_pty_line`、DSH leader（12074–13244） | `collaboration/reports.rs` | 1.11 ✅ |
| directives：`PENDING_DIRECTIVE_*`、`DirectiveRuntime`、`PendingDirective(Map)`、`TabMessageRoute`、`enqueue/take/clear/prune_*_directives`、`dispatch_directive(_locked)`、`flush_*`、`scan_pending_directives_once`、`run_pending_directive_*`、`resolve_directive_targets`、`DirectiveFailure`、`SendToWorkerResult`（11199–12073） | `collaboration/directives.rs` | 1.11 ✅ |
| **主测试模块 `mod tests`**（13245–17217，约 3970 行） | 每个批次把对应测试一起搬到目标文件的 `#[cfg(test)] mod tests`；共享夹具去 `test_support.rs`；6 个 `include!` 文件保持原样，单独一个 PR 处理 | T1 ✅（共享夹具已在 `test_support.rs`），以及每个批次 |

### 阶段 0：护栏（只加测试，不改生产代码）

| 步 | 范围 | 规模 | 风险 | 验证 |
|---|---|---|---|---|
| P0.1 工具目录快照 | 对 `/mcp` 和 `/mcp-full` 两个面生成 name、description、input_schema 的 golden JSON。快照按生产挂载表 `MCP_SURFACE_MOUNTS` 和生产同一个纯函数 `McpToolHandler::router_for_surface` 生成（`build_router` 按同一张表挂载，测试不再自己重写 core 过滤）。防同名覆盖两道：各子路由工具数之和等于合并后工具数（`+` 合并）；每个 `#[tool_router]` 块声明的工具名唯一且声明数等于运行时数（块内同名，在 `list_all()` 之前就被覆盖） | ~150 行加 golden | 无 | 以后每个搬移 PR 都必须保持快照不变 |
| P0.2 源码扫描测试改造 | 16057 行的 `open_browser_tab_ensures_a_webview…` 用 `include_str!("orchestrator_service.rs")` 定位函数，函数一搬就会失败。改成 `refactor_guard_scan.rs`：从主文件出发只收集 `mod`/`#[path]` 声明可达的文件，去注释，用 `syn` 剔除任意名字的 `#[cfg(test)]` 项 | ~400 行（含扫描器单测） | 无 | 本测试 + 扫描器单测 |
| P0.3 REST 路径+方法清单（源码级） | 从 AST 取 `.route(path, method(handler))` 和 `.nest_service(path, ..)`，常量按全限定模块路径解析，按"方法 路径"与清单完全比对（删、改路径、改方法、注释掉都会失败）；断言 `mcp_hub::HUB_PATH` 的值。**只证明源码这样挂了，不发请求**：真正的 Router 请求测试（401/404/方法不匹配）在阶段 2 的 `AppState::for_test` 之后、步骤 1.10 之前补 | ~150 行 | 无 | 本测试 |
| P0.4（缺口，未做） | **事件契约**（事件名和 payload 形状，如 `orchestrator-launch-task`、`ai-panel-changed`、`orchestrator-status-changed`）目前不受 P0.1/P0.3 保护。在 2.1 引入 `RecordingUi` 时加断言；在那之前，可以先用同一个扫描器给 `emit(` 的事件名做一份源码级清单 | ~80 行 | 无 | 2.1 落地 |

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
| 1.10 | REST：认证和中间件、launch、sessions、hooks、plan、memory（11776–13513，以及 2889–2940） | `transport/*.rs` | ~1950 | 中到高（12k–13k 段是近月改动最多的区域）。**前置：2.1–2.6 + REST 特征测试**（见 4.2） |
| 1.11 | directives(13902–14870)、reports(14871–16040) | `collaboration/directives.rs`、`collaboration/reports.rs` | ~2140 | 中 |
| 1.12 | 状态查询和 wait(1195–1582)、会话 I/O 工具(8930–9179) | `session/status_wait.rs`、`session/io_tools.rs` | ~640 | 中 |
| 1.13 | binding、协作、plan 工具（9436–10103） | `collaboration/binding_tools.rs`、`collaboration/plan_tools.rs` | ~670 | 高（#227、#228 仍在这一块迭代）。排在阶段 2.1–2.6 之后（见 4.2） |
| 1.14 | dispatch 和 launch：工具 6726–7336，辅助 300–718、5724–5974、13514–13901 | `dispatch/dispatch.rs`、`session/launch.rs` | ~1650 | 最高，放在阶段 1 最后。**前置：2.1–2.6 + dispatch/launch 特征测试** |
| 1.15 | 把 `start()` 里两个 listener 闭包（2262–2485）提成 `hooks/transition_listeners.rs::install(ctx, turn_notify)`，注册顺序不变 | | ~230 | 中（是函数提取而不是剪切粘贴，需要人工复核捕获的变量）。**前置：2.1–2.6 + listener 特征测试** |
| 1.16 | 薄包装工具：`open_terminal_tab`、`create_worktree`、`list_ssh_machines`/`check_ssh_machine`、`list_contacts`/`message_contact`、`create_bot`/`update_bot`/`get_bot`、`gh_*` 的 `#[tool]` 包装 | 各自已有的同名兄弟文件，每个文件一个 `xxx_tool_router`（同时登记进护栏的 `sub_tool_routers()`） | ~230 | 低 |
| 1.17 | UI 文件和面板：`open_folder`、`open_file`、`close_file`、`list_open_files`、`list_panes`、`message_tab` 工具，`query_frontend_panes`、`apply_pane_locations` | `ui/files_panes.rs`（`ui_files_tool_router`） | ~330 | 低 |
| 1.18 | 历史和恢复：`list_launch_history`、`list_resume_sessions`、`list_claude_sessions` | `session/history_tools.rs` | ~260 | 低 |
| 1.19 | `impl ServerHandler for McpToolHandler` | `mcp/handler.rs` | ~75 | 低（`get_info` 的 instructions 文本不在 P0.1 快照里，靠人工审阅） |

每步的验证除了通用项，还要求：P0.1 快照不变、`core_tool_names_all_exist` 通过、include 进来的测试文件不动。阶段 1 结束后，主文件预计降到 1500 行以下。

### 阶段 2：接缝（行为不变，引入 trait）

| 步 | 范围 | 规模 | 风险 | 验证、回滚 |
|---|---|---|---|---|
| 2.1 | 新建 `ports.rs`，定义 `OrchestratorUi` 和 `TauriUi` 实现；把大约 20 个 emit 点和 4 处 `pending_queries` 往返改成走端口；事件名集中到常量模块 | ~400 | 中：事件名是前端契约，改漏一处就会静默失效 | 加一个 `RecordingUi` 假实现，断言事件名和 payload。revert 即可 |
| 2.2 | `OrchestratorNotifier`，包装 `NotificationService` 带 `&AppHandle` 的方法 | ~200 | 低 | 同上 |
| 2.3 | `LateServices` 惰性解析器，替换 13 种 `try_state` | ~250 | 中：必须保留惰性，避免因初始化顺序改变行为 | 对照 `lib.rs` 里 manage 的顺序 |
| 2.4 | `SessionCreator` 端口，`create_launch_session` 和 `open_terminal_tab` 改成依赖它 | ~200 | 中 | 现有的 launch_timeout、provenance 测试 |
| 2.5 | `BrowserControl` 端口 | ~250 | 低 | — |
| 2.6 | **AppState 去掉 `AppHandle`**（只剩端口实现持有），加 `AppState::for_test(fakes)`。core 服务用 `Database::new_fallback()`（内存库，`runner_tools` 等现有测试已在用）加临时目录。注意 `Database::new_in_memory()` 在 cc-panes-core 里是 `#[cfg(test)]`（`repository/db.rs:1639`），src-tauri 的测试用不了；若确需它，改成 `test-support` feature 导出 | ~300 | 中 | 这一步之后才能补第 5 节列的特征测试：路由 401/404、hook-event 状态跃迁、run_durable_dispatch 失败路径、驱动器端到端 |
| 2.7 | 窄上下文 `context.rs`；把 `ReportRuntime`、`DirectiveRuntime` 并进 `CollabCtx`；自由函数逐步改签名 | 多个小 PR，各 100–300 | 低 | — |
| 2.8 | 合并 REST 和 MCP 两份 launch，抽成 `LaunchService::launch(LaunchSpec)` | ~500 | **高**：先用特征测试锁住两条路径现在的差异（限流、响应形状、history 写入、parent 推导），再合并 | 可以先放进 feature flag 或保留旧函数一个版本 |

### 阶段 3：迁移到 core 和 daemon

| 步 | 范围 | 规模 | 风险 |
|---|---|---|---|
| **3.1【关键：这一步让驱动器可以迁入 daemon】**（已完成，§4.1k；年龄护栏在 3.1b 重做，§4.1l） | 把 `run_driver`、`advance_one`、`dispatch_job`、`notify_approval`、`finish_owned_parent`、`emit_changed`（`workflow_tools.rs:379–562`）搬到 `cc-panes-core/src/services/workflow_driver.rs`。它只依赖 `WorkflowService`、`TaskBindingService` 和三个端口：`WorkflowDispatcher { dispatch(job) -> Result<binding_id> }`、`EventEmitter`（已有）、`WorkflowNotifier`。桌面端用 `run_durable_dispatch` 实现 dispatcher。同时把 `recover_claims` 改成只回收 `updated_at` 早于 N 分钟的 claimed 任务（年龄护栏，不需要迁移） | ~400 | 中。验证：用假 dispatcher 跑完整工作流（审批、并发池、失败、恢复） |
| 3.2 | report 和 directive 队列的纯逻辑、wait 观测搬到 `cc-panes-core::orchestration` | ~1200 | 中 |
| 3.3（已完成，§4.1m / docs/123 §8.1） | 启动管线核心搬到 core 的 `session_launch`，带 `LaunchEnvironment` 端口（密钥、信任、placement 通告）。**这一步让 daemon 也能派发** | ~1500 | 高。和 terminal_service 的拆分错开做 |
| 3.4 | cc-panes-api 只承载路由常量和 DTO 契约；如果 daemon 不挂共享路由，就继续保持空壳 | ~200 | 低 |

#### 3.2 记录（report / directive 队列纯逻辑与 wait 观测迁入 `cc-panes-core::orchestration`）

分支 `refactor/orch-p32`，基于 `dev/v0.13.10` @ `a6d86078`（2.1–2.8 已合入，`CollabCtx` 在 `context.rs`）；与 3.1（`../cc-pane-wt-orch-p31`，workflow 驱动器）并行，本步没碰 `workflow_tools.rs` 与驱动器，共享文件只改了 core `lib.rs` 一行（`pub mod orchestration;`）和 `dispatch/dispatch.rs` 一处（`pipe_workspace_id` 换成 `pub(super) use`）。途中 `dev/v0.13.10` 未移动，没有合并。

| 提交（★ = 纯搬移，已登记 `.git-blame-ignore-revs`） | 内容 |
|---|---|
| `b7bbbb45` | 特征测试（22 个，见下），对旧代码通过后才开始搬 |
| ★`df21f943` | 代码搬移：`collaboration/reports.rs`、`collaboration/directives.rs`、`session/status_wait.rs` 里的纯逻辑，整个 `report_delivery_cache.rs`（连同它的 2 个测试），`dispatch.rs` 的 `pipe_workspace_id`。只做机械改动：可见性放宽、core 内 `cc_panes_core::` → `crate::`、模块文档与 `use`。可见性具体是：60 处 `pub(super)` → `pub`（类型、函数、常量，以及 `PendingWorkerReport`、`DroppedPendingReport`、`PendingEnqueueResult`、`PendingReportBatch`、`PendingDirective`、`TabMessageRoute`、`DirectiveTarget`、`DiscardedDirective`、`DirectiveEnqueueResult`、`WaitForSessionResult` 的全部字段，`report_delivery_cache` 的两个常量与 `contains` / `insert`）；原本私有、src-tauri 要用的改为 `pub`：`report_delivery_key`、`dropped_pending_report`、`is_delivery_failure_reason`、`clear_pending_reports`、`pending_level_action`、`PENDING_REPORT_MAX_PER_LEADER`、`take_pending_directives`、`clear_pending_directives`、`prune_expired_pending_directives`、`PENDING_DIRECTIVE_TTL_SECS`、`PendingDirectiveBatch` 及其两个字段、四个 `WAIT_FOR_SESSION_*` 常量、`WaitObservation`、`observe_wait_status`；仍私有的是 `pending_report_expired`、`pending_directive_expired` 与回执缓存内部（`Receipt`、`receipts`、`sequence`、`prune`）。`PendingWorkerReport` 的字段后来由审阅修复 5（`8e9f04f8`）收回为 `pub(crate)`（见下）。src-tauri 侧按原可见性 re-export（只给测试用的放在 `#[cfg(test)]` 下），调用点与测试不动。token 级比对：删除而未新增的只有 60 个 `(super)` 与被删的 `#[path]` 模块声明；新增而未删除的只有 `pub`、`use` 行与文档 |
| ★`3d090ba8` | 测试搬移：38 个只测纯逻辑的测试随代码进 core（report 17、directive / 目标解析 8、wait 13），函数体不变（仅 `cc_panes_core::` → `crate::`）。`orchestration/test_support.rs` 是 src-tauri 同名夹具的逐字拷贝（改路径），src-tauri 原夹具保留给留下的测试。token 级比对同上 |
| `632373a6` | 护栏（见下） |
| `39848c16` | 变异检查发现缺口后补的 wait 超时契约测试（见下） |
| （本提交） | 本节与 `.git-blame-ignore-revs` |

**边界怎么划的（保守：只搬「离开 tauri 和桌面服务也成立」的东西）**

`cc-panes-core/src/orchestration/`：

| 文件 | 内容 | 依赖 |
|---|---|---|
| `report_queue.rs` | `PendingWorkerReport` / `PendingReportMap` / `DroppedPendingReport` / `PendingEnqueueResult` / `PendingReportBatch`；TTL 与每 leader 上限；入队（版本与去重规则：旧版本拒收、同版本同状态保留最早正文与 TTL 只抬 attempt、同版本换状态按入队时间取代）、取出、清空；`report_correlation_id`、`report_delivery_key`、`is_delivery_failure_reason`；`PendingFlushAction` 与 `pending_flush_action` / `pending_level_action`（会话状态 → 补投动作，report 与 directive 共用） | `TaskBinding`、`SessionStatus` |
| `report_delivery_cache.rs` | 已投递 / 已失败回执的有界 LRU + TTL 缓存（去重） | std |
| `directive_queue.rs` | `DirectiveTarget` / `DirectiveKind` / `TabMessageRoute` / `PendingDirective` / `PendingDirectiveMap` / `DiscardedDirective` / `DirectiveEnqueueResult` / `PendingDirectiveBatch`；TTL 与按类别上限；入队（id 去重）、取出、清空、过期清理；`resolve_directive_targets`（send_to_worker 授权与目标解析） | `TaskBinding`、`TaskBindingService`（core 本来就有） |
| `wait.rs` | 超时常量与 `normalized_wait_timeout_ms`；`WaitForSessionResult`；`WaitObservation` / `observe_wait_status`；`wait_for_session_with_query`（快照 → 订阅 → 再快照 → 跃迁 / 15 秒重查 / 超时；会话状态查询由调用方以闭包注入，本身就是端口） | `SessionStateMachine`、`SessionStatusInfo`、tokio 定时器与 broadcast |
| `pipe.rs` | `pipe_workspace_id` | — |

**留在 src-tauri 的**（都是「投递」：碰 PTY、终端后端、管道事件、metadata 写入，或者是 MCP 回执形状）：

- 两把投递锁（`ReportDeliveryLocks` / `DirectiveDeliveryLocks` 与取锁函数）、`next_report_attempt` / `claim_report_failure`（读写 `CollabCtx` 里的缓存）：锁与 await 的先后一行没动。
- 入队后的「双检 + `tokio::spawn` 补投」、`flush_*`、`scan_*_once`、`run_*_level_scan`、`run_pending_directive_transition_consumer`：它们 spawn 任务、读后端状态。
- 状态读取（`read_session_status_for_automatic_submit`、`query_session_status_for_automatic_submit`、`query_directive_session_status`）：要 `TerminalBackend`；`query_directive_session_status` 里「hook 显示 WaitingInput 就压过后端 Idle」的规则也是纯的，但抽出来要改函数结构，不算纯搬移，留给以后。
- 管道事件与 metadata 记账（`emit_*`、`record_*`、`mark_report_dropped`、`directive_binding_ids`、`directive_message_preview`）、tab 消息补救。
- MCP 回执类型 `LeaderReportResult`、`SendToWorkerResult`、`DirectiveFailure`、`QueriedSessionStatus` / `session_status_json`，以及 `sanitize_pty_line`、`DSH_LEADER_PREFIX` / dsh leader 解析（依赖 `crate::commands::dsh_workspace_sync`）。
- `adjust_session_status_info_for_query`：纯，但属于状态查询而不是 wait，本步不扩大范围。

**没有新建 port / trait**：搬过去的都是数据结构与同步函数，加上已经以闭包注入查询的 wait 循环，不需要端口。`CollabCtx` 的 11 个 `Arc` 字段、`from_app_state` 与共享断言一行没改；`PendingReportMap` / `PendingDirectiveMap` 的类型名不变（现在是 core 类型的 re-export），所以 `AppState` / `CollabCtx` 的字段类型不变。

**门禁**（每个提交后，`CARGO_TARGET_DIR=/Volumes/wxr-2t/mac-offload/rust/cc-book-target-agy`）：`cargo clippy -p cc-panes -p cc-panes-core -- -D warnings` 通过；`--all-targets --keep-going` 的报错集合（按「lint 文本 + 文件」比对）每个提交都与基线逐条相同（cc-panes 9 条，§4.1j 记过；cc-panes-core 另有 31 条既有的测试 / 示例代码报错，同样逐条不变）；`cargo fmt --check` 通过；工具目录 golden 与 `origin/dev/v0.13.10` 字节相同；REST inventory 与扫描护栏原有断言不变，只新增。

| 提交 | `cargo test -p cc-panes --lib` | `cargo test -p cc-panes-core` lib |
|---|---|---|
| 基线 `a6d86078` | 1217 passed，5 ignored | 2392 passed，1 failed（见下） |
| `b7bbbb45` | 1239（+22 特征测试） | 2392 |
| `df21f943` | 1237（缓存的 2 个测试随文件进 core） | 2394 |
| `3d090ba8` | 1199（−38） | 2432（+38） |
| `632373a6` | 1200（+1 护栏） | 2434（+2 护栏） |
| `39848c16` | 1200 | 2435 |
| `03cf7fcd`（审阅 1） | 1200 | 2435 |
| `3561057f`（审阅 2） | 1200 | 2437（+2 受控时钟唤醒） |
| `a65686ab`（审阅 3） | 1202（+1 护栏、+1 扫描器单测） | 2436（−1：源码护栏移到 src-tauri） |
| `a2cc88d3`（审阅 4） | 1202 | 2437（+1 清单解析） |
| `8e9f04f8`（审阅 5） | 1202 | 2437；doctest 0 → 1（`compile_fail`） |
| `039e0e4d`（审阅 6） | 1202 | 2440（+3 字面值契约） |

core 的 `tests/it` 175、`runner_launch_ownership` 1 全程不变。core 唯一的失败是已知的环境问题 `macos_privacy::spawned_child_inherits_our_responsibility`。`dsh_service::sync::tests::a_session_whose_lease_is_held_is_left_alone` 在 `b7bbbb45` 与 `03cf7fcd` 两轮全量并发跑时各失败一次（两个提交都没碰 core），单独重跑全部通过；在 `3d1af08a` 上不带任何改动连跑 5 次全量 core 测试也复现 1 次。原因在测试本身：`flock` 锁挂在打开的文件描述上，同进程里别的测试此时 fork 子进程，子进程在 exec 之前共享这个描述，`drop(holder)` 之后锁要等子进程 exec 才放，第二次 `sync_homes` 仍看到租约。与本步无关，按既有偶发记。

**特征测试（`b7bbbb45`，22 个，先对旧代码通过）**：
- report 队列：`report_correlation_id` 的逐字格式（有 / 无 `dispatchEnvelope.taskId`、taskId 非字符串回退 worker id、leader 缺省为 `unresolved`）；`pipe_workspace_id` 的回退顺序；入队条目的 correlation / workspace / attempt / queued_at；TTL 是「严格大于」；入队顺带清掉别的 worker 的过期条目；旧版本拒收且不动队列；同版本同状态保留最早正文与 TTL、只抬 attempt（低 attempt 不回退）；同版本换状态在入队时间更早时拒收、否则以 `superseded` 取代；按 leader 隔离；`ReportDeliveryKey` 四个字段。
- directive 队列：TTL 严格大于；`prune` 保留未过期条目、清空后删 key、不存在的 key 不插空队列；入队先清过期再按 id 去重；溢出丢同类最老的一条并回 `queue-overflow`；取出 / 清空保持 FIFO 并删 key。
- 目标解析：九条错误分支的原文（调用方未登记、空白 workerSessionId、未登记 worker、别的 leader 的 worker、目标是 leader、空白 planId、planId 不属于调用方、plan 无 worker、两参都给 / 都不给）与两侧去空白的成功路径。
- wait：会话不存在时除非在等 Exited 否则报 `会话 'x' 不存在`；显式等待 WaitingInput / Error 时算满足而不是 blocked；不匹配的活状态（含 Exited）继续等、turn_seq 取状态机快照；`WaitForSessionResult` 的 JSON 形状（camelCase、无 blockedReason 时省略）；查询错误原样透传；别的会话的跃迁不触发重查（两次快照 + 超时一次 = 3 次查询）。

**护栏（`632373a6` 新增，审阅修复 1 / 3 / 4 加固；以下是现状）**：
- src-tauri `refactor_guard_tests::core_orchestration_production_is_free_of_desktop_and_runtime_dependencies`（`a65686ab`，取代 `632373a6` 放在 core 的文本截断版）：复用本文件的 `syn` 扫描器，从 `cc-panes-core/src/orchestration/mod.rs` 经模块声明递归收集文件，按 AST 剔除注释与所有 `#[cfg(test)]` 项（任意位置、任意名字），剩下的生产代码不得出现 `tauri::`、`AppHandle`、`thread::spawn`、`tokio::spawn`、`spawn_blocking`、`TerminalBackend`、`PipeEventService`、`Emitter`；目录（含子目录）里每个 `.rs` 都必须被某个 `mod` 声明（生产或测试），游离文件判失败；六个生产文件与两个测试专用文件逐一点名。扫描器新增 `declared_files()` 及其单测。
- core `orchestration/boundary_tests.rs`（`a2cc88d3`）：`tauri_dependencies()` 按 `package` 解析真实 crate 名（`workspace = true` 时查工作区根的 `[workspace.dependencies]`），覆盖 `[dependencies]` / `[dev-dependencies]` / `[build-dependencies]` 与各 `target.*` 段；真实清单必须为空，合成清单锁住改名、target、build、工作区继承四种情况。
- src-tauri `refactor_guard_tests::moved_queue_and_wait_logic_has_a_single_home_in_core`（`03cf7fcd` 起按 AST 标识符）：编排生产代码里不得再定义搬走的 41 个函数 / 类型（自由函数、impl / trait 方法、struct / enum / type / union；不受泛型与排版影响，自检确认收集器看得到泛型函数与 impl 方法），且必须经 `cc_panes_core::orchestration::{report_queue, report_delivery_cache, directive_queue, wait, pipe}` 使用它们。

**变异检查**（对搬移后的 core 代码，改坏 → 先跑 core `orchestration` 测试、存活再跑 src-tauri `orchestrator_service` 测试 → 还原）。第一轮 42 种，40 种被抓住，2 种存活；补测试后重跑并追加 2 种，全部被抓住：
- report 队列 16 种（R1–R16：TTL 边界、入队不清过期、旧版本被收、同版本不抬 attempt、同版本较晚快照覆盖正文、换状态不拒收较早快照、换状态同一时刻被拒、上限差一、溢出丢最新、取出不删 key、关联 id 忽略派发信封、`unresolved` 文本、回执键 status 换成 id、`pending_level_action(None)` 改成 None、`superseded` 当失败、清空不删 key）：15 种由 core 测试抓住，R15 由留在 src-tauri 的 `superseded_pending_report_is_not_delivery_failure` 抓住。
- directive 队列与目标解析 11 种（D1–D11：TTL 边界、prune 不删空 key、去重不抬 attempt、上限不分类别、溢出丢同类最新、入队不清过期、workerSessionId / planId 不去空白、不查 worker 的 parent、空 plan 放行、不查调用方角色）：D4 由 src-tauri 的 `tab_messages_cannot_evict_leader_directives_on_overflow` 抓住，其余由 core 测试抓住。
- wait 12 种（W1–W12）：W8「超时不生效」让带超时的测试永远挂住（手动结束测试进程，按「被抓住（挂死）」计）；**W10 / W11（改最大 / 默认超时常量）第一轮存活**：已有测试拿常量和常量比。工具说明写着「默认 180000，最大 570000」，golden 只锁文字不锁取值，于是补了 `wait_timeout_bounds_match_the_documented_tool_contract`（`39848c16`），重跑 W10、W11 与新增的 W13（最小值常量）、W14（去掉下限夹取），全部被抓住。
- pipe 1 种、回执缓存 2 种（TTL 边界、LRU 改成淘汰最新）：被抓住。
- 护栏 2 种（对 `632373a6` 版护栏）：桌面端重新定义 `pipe_workspace_id` → `moved_queue_and_wait_logic_has_a_single_home_in_core`；core 编排代码里加一个 `tokio::spawn` → 当时 core 侧的 `orchestration_sources_stay_free_of_desktop_and_runtime_dependencies`（已由 `a65686ab` 的结构化版本取代）。审阅后的护栏变异见下。

**与原规划的偏差 / 留给后面的**：
- 原表估「~1200 行」：实际搬走的生产代码约 820 行（含模块头：report ~270、directive ~270、wait ~190、缓存 ~80、pipe 9），因为投递、扫描、状态读取都按上面的边界留在桌面端。要让 daemon 也能补投，下一步是给「读会话状态 / 写会话 / 发管道事件 / 记 metadata」定端口，再把 `flush_*` / `scan_*` / `dispatch_directive` 迁过去；那一步会动锁与 await，应单独做并先补并发特征测试。
- `report_delivery_cache.rs` 不在原文点名的三个文件里，但它就是 report 的去重规则、纯 std，随 report 队列一起搬了。
- `3d090ba8` 登记为纯搬移：测试函数体逐 token 不变；夹具文件是 src-tauri 夹具的逐字拷贝，不含生产逻辑。
- `orchestration` 模块以 `pub mod` 暴露子模块，没有在 `mod.rs` 做 glob re-export，避免和 3.1 的 `services` 导出互相影响。

**审阅补充（Codex 审阅 3.2：无必改项，确认两次搬移为纯搬移、38 个搬移测试未被削弱；6 条意见逐条修复，均为非搬移提交，不改历史）**：

| 意见 | 提交 | 修复 | 变异（全部被抓住） |
|---|---|---|---|
| 1 单一归属护栏按文本找 `fn wait_for_session_with_query(`，真实声明是泛型 `<F, Fut>(` | `03cf7fcd` | 用扫描器 AST 收集函数（含 impl / trait 方法）与类型标识符比对，名单扩到 41 个 | G1b：在 `session/status_wait.rs` 恢复一个泛型的本地 `wait_for_session_with_query` 包装 → `moved_queue_and_wait_logic_has_a_single_home_in_core`（旧的文本护栏放过它） |
| 2 两条唤醒路径没有被真循环证明（旧的跃迁测试截止 1 s，忽略跃迁也会被超时重查救回） | `3561057f` | 两个 `#[tokio::test(start_paused = true)]`：截止 600 s；跃迁唤醒用外层独立超时 5 s（早于 15 s 重查），定时重查唤醒用 20 s 且无任何跃迁、断言耗时落在 [15 s, 20 s)。core dev-dependencies 开 tokio `test-util`（src-tauri 已开，锁文件不变） | W15 忽略所有跃迁 → `matching_transition_wakes_the_loop_before_recheck_or_deadline`；W16 删掉 interval 分支 → `periodic_recheck_wakes_the_loop_without_any_transition`。各只被对应的新测试抓住 |
| 3 边界护栏不递归、按第一个 `mod tests` 截断 | `a65686ab` | 改为 src-tauri 的结构化、递归护栏（见上「护栏」）；core 侧只留清单检查 | B1 已声明的 `orchestration/x/y.rs` 里放 `tokio::spawn`；B2 未声明的同名文件；B3 `report_queue.rs` 测试模块**之后**的生产函数里放 `tokio::spawn` → 都被 `core_orchestration_production_is_free_of_desktop_and_runtime_dependencies` 抓住 |
| 4 清单检查只看键名 | `a2cc88d3` | 按 `package` / 工作区继承解析真实包名 | M4a 忽略 `package`、M4b 忽略工作区继承 → 合成清单测试；M4c 往真实 `cc-panes-core/Cargo.toml` 加 `desktop = { package = "tauri", version = "2" }`（事后还原 `Cargo.lock`）→ `core_manifest_has_no_tauri_dependency` |
| 5 队列元素字段从 `pub(super)` 变成了 `pub` | `8e9f04f8` | `PendingWorkerReport` 只由入队创建、`correlation_id` / `workspace_id` 由快照推出、`queued_at` 决定 TTL，src-tauri 只读：字段改为 `pub(crate)`，提供 `worker()` / `into_worker()` / `correlation_id()` / `workspace_id()` / `attempt()` / `queued_at()`；补投循环先读 attempt / queued_at 再 `into_worker()` 交出快照（取值相同、中间无副作用）。其余保持 `pub`：`PendingDirective` 由 src-tauri 在 5 处生产代码构造并改写 `attempt` / `message` / `submit`，`TabMessageRoute` 被构造并改写 `reroutes` / `notice`，`DiscardedDirective` 在 src-tauri 构造，`WaitForSessionResult` 是序列化 DTO、cursor_bridge 测试直接构造；入队 / 取出结果、批次、`DroppedPendingReport`、`DirectiveTarget` 是纯返回值，src-tauri 逐字段读取或移出，加访问器只是镜像 | `compile_fail` doctest 锁住 core 之外不能写字段；把 `queued_at` 放回 `pub` → doctest 失败（「Test compiled successfully, but it's marked `compile_fail`」） |
| 6 TTL / 容量测试拿常量比常量 | `039e0e4d` | 三个字面值契约测试：report 30 分钟（1800 s 仍在、1801 s 过期）与每 leader 32 条；directive 30 分钟与每目标每类 32 条（32 + 32 并存，第 33 条 leader 指令丢最老的 leader 指令）；回执缓存 4096 条 LRU、24 小时（86399 s 仍在、86400 s 失效） | 修复前 K1–K6 全部存活；修复后 report TTL 30→31 分钟、report 上限 32→33、directive TTL 30→31 分钟、directive 上限 32→33、缓存容量 4096→4095、缓存寿命 24→23 小时全部被抓住 |

### 4.5 子计划：workflow 驱动器迁入 daemon

**先讲清楚一个判断：只搬驱动器不够。** 桌面不在时：
- worker 收尾用的 `update_task_binding` 是一个 MCP 调用，URL 是固定端口 47821/47822（`orchestrator_manifest.rs:24`），由桌面监听；
- hook 也发往桌面；
- `record_terminal_exit` 依赖桌面的事件监听（`lib.rs:770`）。

所以子任务的完成信号根本到不了 daemon，驱动器搬过去，工作流照样卡住。真正能让工作流离开桌面继续推进的最小集合是：驱动器、worker 汇报入口、建会话、PTY 退出到 binding 的回写。下面按这个目标分步。

| 步 | 内容 |
|---|---|
| W0（ADR） | 在两条路线里选一条。**A**：daemon 宿主驱动器，并提供一个最小 worker 面。**B**：daemon 常驻占用编排固定端口，充当前门；桌面通过 control WS 注册成 UI 提供者，仅 UI 类工具（browser、panes、open file）转发给桌面，桌面不在就报"桌面未运行"。**推荐 B 作为终态**：CLI 会话里的 MCP URL 是启动时写死的，没法在两个进程之间切换，A 的 worker 面没有办法被已在运行的会话访问到 |
| W1 状态归属 | 新建 `orchestration_leases(name, owner_kind, pid, started_at, heartbeat_at, epoch)` 表，由桌面迁移创建。只有持有租约的一方运行 `recover_claims` 和派发；心跳 10 秒，超过 30 秒视为过期可接管。**不加租约就让两个进程同时跑驱动器是危险的**：B 进程的恢复逻辑会把 A 进程正在派发、还没回执的 claimed 任务放回 pending，导致重复派发。3.1b 的年龄护栏、世代 CAS 和持久回执只在**同一版本、同一时刻只有一个写者**的前提下成立，不能替代租约（见 §4.1l 第三轮第 6 条） |
| W2 持久化 | daemon 以 follower 身份打开 data.db：不跑迁移，读取 schema 版本，只有落在自己支持的区间内才启用驱动器，否则让桌面继续驱动。WAL 支持多进程。**daemon 跑在 WSL 里、数据目录是 `/mnt/c` 的情况下不启用**：WAL 依赖共享内存，在 drvfs 上不安全（`main.rs` 的 `normalize_host_path` 说明 WSL daemon 存在） |
| W3 唤醒 | 桌面侧的 `create_workflow`、`approve_workflow_stage`（`commands/workflow_commands.rs:17`）改为调用 daemon 的 `POST /api/workflows/wake`；子任务终态通过 daemon 本地的 PTY 退出直接调 `record_terminal_exit`；其余情况靠 60 秒 tick 兜底 |
| W4 派发 | daemon 用 3.3 的 `session_launch` 加自己的 `LaunchEnvironment`：密钥沿用 follower 的钥匙串回退；Claude 目录信任写入需要搬过去或者跳过（**待确认**）。桌面不在时没人接 `orchestrator-launch-task` 事件，会话要等桌面启动后经现有 adoption 流程（docs/61，`terminal_commands.rs:512–590`）落成标签。需要验证 launch_history 和 provenance 足够让这些会话被正确采纳 |
| W5 桌面职责 | 编排 UI、审批按钮、通知展示（daemon 经 control WS 推 `workflow-changed` 和审批事件，复用 `ControlSessionNotifier` 的模式；桌面重连时拉一次快照补齐，参考 `identity_routes.rs` 的做法）；租约的后备持有者 |
| W6 版本兼容 | **新桌面 + 旧 daemon**：daemon 没有 `capabilities.workflowDriver`，桌面照旧自己驱动（即现状）。**新桌面 + 新 daemon**：daemon 持有租约，桌面驱动器待命，只监视租约。**旧桌面 + 新 daemon**（降级，或者 daemon 因有活会话暂缓换代，见 `terminal_daemon_lifecycle.rs:185`）：旧桌面不认租约。因此 daemon 只在当前连接的桌面声明了 `workflow_lease_v1` 时才驱动，一旦有不声明的桌面连上就立即让出。残留风险：旧桌面在连上 control WS 之前就已启动了自己的驱动器。**年龄护栏加 CAS 不足以兜住这种情况**：V50 及更早的二进制不认 `claim_generation` / `receipt_binding_id`，会按旧语义无条件结算、按旧快照整行写进度。所以在出现任何混合版本的重叠运行之前，W1 / W6 必须先保证写者独占（只有持有租约、且声明了 `workflow_lease_v1` 的一方写工作流表；daemon 在无法确认这一点时不驱动）。所有新增的 status 字段都必须允许缺失（CLAUDE.md:355） |

---

## 5. 不要做的事、主要风险、需要先补的测试

**不要做：**
- 不要一次性把 AppState 改成嵌套结构或批量重命名字段。
- 搬移时不要改工具的名字、描述、参数 schema，也不要改 REST 路径和事件名。这些是前端、cli-hook、ctl、web、移动端的契约：工具目录由 P0.1 守护，REST 路径+方法由 P0.3 守护（源码级）；**事件名和 payload 目前没有护栏**（P0.4，2.1 补），搬移时要人工核对。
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

其中 REST、hook、驱动器这几项要到 2.6 之后才写得出来，所以 2.1–2.6 和这些特征测试**必须**排在 1.10、1.14、1.15 和阶段 3 之前（硬依赖，不是"或者交错"），具体顺序见 4.2。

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
