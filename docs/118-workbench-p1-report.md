# 工作台 P1 骨架 · 实现报告

分支 `wb/try-opus`，代码共四个提交（本报告另为第五个）：

| 提交 | 内容 |
|---|---|
| `b1c2a909` | 后端：持久化、自动归组、状态推导、fallback 摘要、Tauri 命令、MCP 工具 |
| `e4139a20` | 修 clippy `-D warnings` 的两处告警 |
| `390124fd` | 前端：首页画布 / 时间线 / 切换图、侧栏「需要你」、带我去 |
| `d2367bae` | 修手建卡「继续」时会另建一张重复卡的问题 |

`WORKBENCH-TASK.md` 是 leader 放的任务文件，没有提交。

---

## 1. 必须项完成情况

### 后端

| 必须项 | 状态 | 说明 |
|---|---|---|
| `WorkbenchTask` 持久化与服务：sessions + range | 完成 | 迁移 V52 新增四张表，`cc-panes-core/src/repository/db.rs`。会话段主键是 `(task_id, session_id, range_from)`，同一会话 `/clear` 前后分属两个任务时各有一段 `turn:a..turn:b` |
| relations：parent（最多两层） | 完成 | `ops.rs::check_parent` 校验三条：父任务不能再有父，有子任务的不能降级成子任务，不能挂自己 |
| relations：follows | 完成 | 有 `followedBy` 反查。删除任务时把子任务和接续它的任务摘开 |
| 自动归组（§4） | 完成 | 见 `signals.rs::resolve_task_for_new_session`，按优先级：<br>① worker 按 TaskBinding 挂到 leader 的任务（role=worker）<br>② resume 回原任务<br>③ 认领 10 分钟内同项目同 CLI 的手建卡<br>④ 都不中就按第一句话自动建卡，标题取前 40 字；shell 会话不建<br>⑤ `/clear` 后的下一句确定性切段，新卡 `follows` 旧卡<br>⑥ 防噪音：会话退出且总轮数 < 2 的自动卡直接归档 |
| 状态推导（§5） | 完成 | 实时推导，不入库，见 `state.rs`。<br>**需要你**的四种：<br>• 等回复：waitingInput 不带工具，或摘要里有问题且会话空闲<br>• 等授权：waitingInput 带工具名<br>• 报错：error 状态或退出码 1..=128<br>• 待验收：一轮结束晚于 lastSeenAt<br>**其余状态**：在跑、搁置（含 snooze）、完成、归档<br>**父任务**：会汇总子任务的「需要你」，带 `fromChild`；子任务全部完成时给 `suggestDone` |
| 确定性 fallback 摘要（不用模型） | 完成 | `digest.rs` 读 transcript 尾部 512KB，取最后一条 assistant 消息的首句作为「停在哪」、末尾问句作为「在等你」。每会话 60 秒防抖，在独立线程里刷新 |
| Tauri 命令，Rust/TS 类型同步 | 完成 | 9 个命令：list / get / create / update / delete / merge / attach_session / mark_seen / refresh_digest。<br>TS 镜像在 `web/types/workbench.ts`，与 `models/workbench.rs` 字段一一对应 |
| MCP `workbench_list_tasks` | 完成 | 支持 `includeArchived` / `workspace` / `states` / `detail=brief\|full` 参数，返回 `{tasks, counts}` |
| MCP `workbench_get_task`（返回 `ccpanes.task-thread/1`） | 完成 | 不传 `taskId` 时默认取调用方自己的任务。`sessions[].pane` 由前端 panes 查询回填，超时 2 秒 |
| MCP `workbench_create_task`（支持 `parent`） | 完成 | 受管会话只能给自己的任务建子任务；每个调用方 10 分钟内最多建 10 个；origin 记为 `agent` |

### 前端

| 必须项 | 状态 | 说明 |
|---|---|---|
| 左侧任务画布（`@xyflow/react`） | 完成 | `web/components/workbench/canvas/` |
| 任务卡片 + 工作空间区域框 | 完成 | **卡片**：<br>• 需要你：状态色描边加外发光，等得越久越亮；超过 1 小时左边加粗<br>• 在跑：状态点呼吸<br>• 搁置：卡片变暗，超过 3 天时长变琥珀色<br>• 父任务卡更宽，带进度条<br>• 「看起来做完了？」一键完成<br>**区域框**：每个工作空间一个虚线框，拖标题整组移动 |
| 父子连线、`follows` 虚线箭头 | 完成 | 父子：灰色直角线。follows：紫色虚线箭头，标「接续」。worker：青色虚线连到卡片下的小条 |
| 底部工具条 | 完成 | 选择/抓手、新建任务、整理、撤销/重做、缩小/百分比/放大、适应窗口。<br>快捷键：V、H、N、0、⌘Z、⇧⌘Z、⌘A、Esc |
| 右键菜单：空白处「新建任务」 | 完成 | 「在这里新建任务」，新卡落在点击位置；同一菜单里还有「整理画布」「适应窗口」 |
| 右键菜单：卡片 | 完成 | **去布局**（会话已关时显示「继续」）、**新建子任务…**（新卡落在父任务下方）、**设为子任务**（子菜单列出候选父任务，已是子任务时显示「脱离父任务」）、**标记完成**（已完成的显示「重新打开」）。<br>另有：查看详情、刷新摘要、归档、删除（有确认框） |
| 多选、框选 | 完成 | 空白处拖动即框选；⇧/⌘/Ctrl 点击加选；⌘A 全选；拖任一选中卡，选中的一起移动。<br>多选右键：「全部标记完成」「建父任务」 |
| 可拖动、可缩放的浮动详情面板 | 完成 | 拖标题栏移动，拖右下角调整大小，位置和尺寸会持久化。<br>内容：需要你的具体问题、目标、停在哪、会话段（第 a–b 轮）、关系（点名字飞过去）、脉络。点标题可改名 |
| 画布视图持久化 | 完成 | 卡片位置、视口、详情面板位置存在 localStorage `cc-panes:workbench-canvas`。只摆新出现的卡，用户拖过的不动 |
| 顶部视图切换：画布 / 时间线 / 切换图 | 完成 | 时间线：泳道 = 会话，按布局分组；等你的段画琥珀斜纹；范围可选近 3 小时 / 24 小时 / 7 天。<br>切换图：每行一个窗口，箭头上写切分时间、方式、原因，带「合并回去」。<br>两者都只读 `ccpanes.task-thread/1` 的真实数据，不另存东西 |
| 侧栏常驻「需要你」条 | 完成 | 挂在 `Sidebar` 主体顶部，不随侧栏视图切换消失。<br>最多 3 条，每条一行：种类 + 标题 + 已等时长；超出显示「+N 去工作台」；没有时收成一行「没有在等你的事」。<br>活动栏首页图标上同步显示琥珀数字徽标 |
| 「带我去」跳到正确布局和窗格 | 完成 | 选会话的优先级：在等你的那个 → 活着的 main → 任意活着的。<br>复用 `focusNotificationSession` 跨布局、跨弹出窗口聚焦，只查找，不改布局。<br>聚焦后：标记看过，并在目标窗格顶部贴回顾横幅（8 秒或开始输入时收起）。<br>会话都关了：在当前布局里 resume 原会话 |
| 真实数据 + 实时刷新 | 完成 | 数据全部来自 Tauri 命令。<br>刷新时机：收到 `workbench-changed` 后防抖 120ms、终端状态表变化后防抖 400ms 整表重拉，另有 60 秒兜底刷新。<br>常驻订阅由 `WorkbenchBackground` 挂在 `MainViewSwitcher` 上，侧栏条和徽标在任何视图下都是新的 |
| 所有可见文案走 i18n（中英） | 完成 | 新增 `workbench` 命名空间，中英两份键完全一致，`i18nParity` 测试通过 |

---

## 2. 设计取舍与偏离文档之处

1. **MCP 工具名用 `workbench_get_task`**。任务文件指定的是这个名字，docs/119 里写的是 `workbench_get_thread`。返回内容就是 `ccpanes.task-thread/1`。
2. **多了一张事件表**，共四张：`workbench_tasks`、`workbench_task_sessions`、`workbench_task_events`、`workbench_digests`。
   - 脉络（timeline）里的系统节点要跨重启保留：开始、卡住、报错、退出、标记完成、改父任务、切段依据等。
   - 每个任务最多保留 60 条事件。
3. **切段依据单独记一条 `handoff` 事件**（`code: "split"`），并写进新卡的 `relations.split`。文档原意是记在新卡第一个 `goal` 节点上。拆开放，是为了让 goal 节点只保存用户原话，确定性的切分理由不混进目标文本里。
4. **「待验收」只看 main 会话**。worker 跑完一轮不点亮父任务，否则 leader 派出几个 worker 时，卡片会频繁闪成「待验收」。「看过」的判定：窗口在前台、处于分屏视图、聚焦的窗格里正是这个会话。每一轮只上报一次。
5. **完成的任务仍留在画布上，归档的才隐藏**。文档写的是「完成 / 归档不在主列表」。顶部计数确实不含完成，但画布上保留完成卡，这样父任务的进度条和子任务关系还看得见，用户想清理时右键归档即可。
6. **区域框 = 工作空间自动分组**。没有做手动区域框、绑定/解绑、多张画布。P1 的验收标准不需要这些，自由区域框会把画布状态从「位置」扩成「位置 + 区域 + 绑定」三份数据。
7. **画布状态存在 localStorage**，不在工作空间级数据库，也不跨机器同步。撤销栈只存在内存里（上限 50 步），不跨重启。合并和删除不进撤销栈：合并的反操作是拆分，这属于 P3。
8. **首页默认进工作台**。原来的概览仪表盘没有删：工作台右上角「概览」可切过去，概览页头部「工作台」可切回来。选择记在 localStorage `cc-panes:home-mode`。画布依赖 xyflow，所以按需懒加载。
9. **「去布局」直接跳到首选会话**，没有展开子菜单列出这个任务涉及的每个布局和窗格。多会话任务只能跳到优先级最高的那个。
10. **时间线范围改成滚动窗口**（近 3 小时 / 近 24 小时 / 近 7 天），没有按日历算「今天 / 本周」。泳道按会话划分，worker 泳道没有缩进在 leader 下面。
11. **新增 3 个 MCP 工具进了 `CORE_MCP_TOOLS`**，agent 默认能看到。MCP 工具目录的 golden 文件已同步更新，只有新增，没有删减。
12. **数据库迁移的测试改了两处已有测试**，都在 `db.rs`：已应用版本列表的断言加上 52；V51 回放测试的清理条件从 `= 51` 改为 `>= 51`。迁移执行器按最大版本号判断，不改的话 V51 回放会被 V52 挡住。

---

## 3. 测试与检查

所有 cargo 命令都带 `CARGO_TARGET_DIR=/Users/wuxiran/workspace/rust/cc-pane-wt-wb-opus/../cc-book-target-cc-pane-wt-wb-opus`。下表是最终代码的结果。

| 命令 | 结果 |
|---|---|
| `npx tsc --noEmit` | 通过，0 错误 |
| `npm run test:run`（全量前端） | **916 个文件，7959 通过，5 跳过**，exit 0 |
| `npx vitest run web/components/workbench web/lib/workbench web/stores/useWorkbenchStore.test.ts` | 新增测试 **12 个文件、49 个用例**，全部通过 |
| `npx vitest run web/test`（各类守卫：i18nParity / colorGuard / noRawText / lineRatchet / layoutTraversalGuard / toastSingleSource 等） | 18 个文件全部通过 |
| `cargo check -p cc-panes`（src-tauri） | 通过 |
| `cargo clippy --workspace -- -D warnings` | 通过 |
| `cargo fmt --all -- --check` | 通过 |
| `cargo test -p cc-panes-core --lib -- workbench repository::` | 210 通过（含新增 workbench 测试 31 个：服务 + 仓储） |
| `cargo test -p cc-panes --lib -- orchestrator_service refactor_guard_tests hooks:: transport::rest_hooks` | 443 通过，含 workbench MCP 工具测试 3 个和 golden 目录守卫 |
| `cargo test -p cc-cli-adapters --lib` | 362 通过 |

**一个与本次改动无关的不稳定用例。** 第一次跑上面的 `cc-panes` 测试时，正好与全量前端测试同时进行，机器 CPU 被占满，结果是 442 通过、1 失败：`transition_listeners_tests::idle_leader_flush_delivers_queued_report_to_its_leader`。

- **原因是用例自身的时序竞态。** 投递逻辑（`collaboration/directives.rs`）的顺序是：先提交，再做 `record_directive_event` 的数据库写入，最后才发 `Delivered` 管道事件。用例一看到提交就立刻断言管道事件，负载高时两者之间的间隔会被拉开，断言就落空。
- **与工作台无关。** 测试环境里 workbench 服务为空，新加的监听器直接返回。
- **复核结果：** 单独跑 5 次全部通过；空载时重跑整组，443 全部通过。
- **处理：** 这个用例不是本次引入的，没有动它。

**新增测试覆盖面：**

后端：
- 自动建卡与标题截断；shell 会话不建卡
- worker 归队；resume 回原任务；手建卡认领，以及过期后「继续」重开认领
- `/clear` 切段；切段后合并回去
- 五种状态与四种「需要你」的推导，父任务汇总
- 防噪音归档、看过、fallback 摘要各提取函数、两层父子校验、MCP 参数与限流

前端：
- 状态排序、等待分档、画布布局（整理后卡片和区域互不重叠、新卡找位置不动旧卡、存档容错）
- 时间线与切换图数据、看过判定
- store（并发合并、引用计数订阅、退订后不再重拉）
- 图构建、撤销栈、侧栏条、回顾横幅、详情面板
- 带我去 / 继续
- WorkbenchView 冒烟测试：真实渲染 xyflow，覆盖三个视图切换、右键卡片标记完成、详情面板、新建对话框

---

## 4. 已知问题与未做的部分

**按要求不在 P1 范围内**：模型摘要（P2）、agent 自报（P3）、定时任务（P3.2）、右侧工作台助手（P3.5）。详情面板里「定时复查」按钮是禁用的占位。

已知限制与未做：

1. **没有在真实 app 里跑过。** 按要求没有启动 `tauri dev`。渲染和交互由 jsdom 测试覆盖，但拖拽和缩放的手感、各主题下 xyflow 的视觉效果、首页布局的真实观感都还没人看过。
2. **只走 hook 通道的会话不会建卡。** 工作台的数据来源是 app 进程里的 HTTP hook。如果 WSL/SSH 等远程会话的 hook 回不到本机 app，状态只能经 OSC 通道进 daemon，这类会话不会自动建卡。
3. **摘要只有确定性版本。** `done` 和 `nextStep` 恒为空。切分只有 `/clear` 这一种确定性来源，没有模型切分，也没有「可能换了任务」的灰色箭头。
4. **自动切段后的底部提示没做**（§7.8 第 3 条：「窗格 N 自动切到新任务…」，带定位、看切换图、撤销）。新卡出现时会闪三下。
5. **卡片右键菜单里文档列出的几项没做**：稍后提醒（后端的 `snoozeUntil` 已支持，缺 UI）、记一笔后放下（转 todo）、移到区域、交给助手。同样没做的还有：搁置超过 3 天时卡片展开的三选一行；todo「开始」与任务互链。
6. **会话侧的手动归组没有 UI。** 「移到任务…」「拆成新任务」对应的 `workbench_attach_session` 命令和前端 service 已有，但没有入口。拖一张卡到另一张卡上合并（P3）也没做，目前只能在切换图里「合并回去」。
7. **画布不支持多标签、便签、自定义区域框、小地图、快捷键说明，也没有选择工具条**（排成行/列、⌘G 成组）。撤销历史不持久化，也不与助手共用。
8. **手建卡的认领依赖时间窗口。** 新会话要在新建或「继续」后 10 分钟内、在同项目里用同一个 CLI 提交第一句话，才会认领这张卡；否则会自动另建一张。另外，在详情里改名或改目标也会刷新这个窗口（`update_task` 会更新 `updated_at`）。
9. **原概览页的「工作台」侧栏**（`HomeWorkbench`，列活跃会话和最近项目）没有调整，和新工作台有部分信息重复。
10. **通知（§7.4）没改。** 通知文案还没有换成 `needsYou` 的原问题，也没有「同一任务 10 分钟内不重复通知」。

---

## 5. 用户在 app 里怎么找到工作台

1. **点活动栏最上面的「首页」图标（小房子）**，首页现在默认就是工作台。图标上的琥珀数字是需要你处理的事情数。
2. **工作台左上角**有「画布 / 时间线 / 切换图」三个视图切换，旁边是「需要你 / 在跑 / 搁置」计数，点计数会飞到等得最久的那张卡。右上角依次是搜索、「新任务」、「概览」（回到原来的首页仪表盘，在那里点「工作台」再切回来）。
3. **在分屏视图里**，侧栏最上方常驻「需要你」条。点一条就带你到对应的布局和窗格，窗格顶部会出现回顾横幅。「打开工作台」或「+N 去工作台」会切到首页并飞到那张卡。
4. **卡片从哪来**：在任何 agent 会话（Claude / Codex 等走 hook 的 CLI）里提交第一句话，工作台会自动出现一张卡。也可以点「新任务」、按 N、右键空白处「在这里新建任务」手动建。手动建时填了「第一句话」会立刻开会话认领这张卡；不填的话卡片先搁置，之后在卡片上点「继续」再开会话。
5. **画布操作**：单击卡片打开详情浮层，双击「带我去」。右键卡片可建子任务、设父任务、标记完成。空白处拖动框选，按 H 或中键拖动平移，滚轮缩放。底部工具条有整理、撤销 / 重做、适应窗口。
6. 数据存在应用数据库（迁移 V52，dev 版在 `~/.cc-panes-dev/data.db`）。画布摆放存在本机 localStorage。

---

## 第二轮：吸收 Neon 与 Codex 的长处

按 `WORKBENCH-ABSORB.md` 的清单做。只借思路，按本分支自己的分层重写：后端仍是 `cc-panes-core/src/services/workbench/` 下的小模块，前端是 `web/lib/workbench/` 纯函数加 `canvas/` 下的小组件和小 hook。没有整文件搬，也没有改那两个 worktree。

### 提交

| 提交 | 内容 |
|---|---|
| `d86a4fca` | A1 启动与发现新会话时对账已在跑的终端 |
| `ea791f8d` | A2 从卡上开的终端按 launch id 精确挂到这张卡 |
| `55570b23` | B3–B7 画布多标签、手动区域框、多选工具条、底部栏、卡片右键补全（含后端 `workbench_split_session`） |
| `60372ab9` | B8 时间线 worker 泳道缩进 |
| `7043ec24` | C9 自动切段底部提示 |

### 逐条

**A. 借 Codex**

1. **启动时对账已在跑的终端（做了）。** 新增 `WorkbenchService::reconcile_live()`（`reconcile.rs`）和命令 `workbench_reconcile`。
   - 对每个活着、还没有任何段的 agent 会话，按「新会话」规则（同一个 `resolve_task_for_new_session`：期望启动 → 编排绑定 → 10 分钟认领 → 新建）挂进任务。
   - 第一句话与轮数从会话历史补：先读 transcript；没有 resume id 时查会话索引的 `first_prompt`；再退到启动记录的 `last_prompt`。
   - 前端 store 先对账再拉列表。`statusMap` 里出现没见过的会话时防抖对账一次；60 秒轮询也先对账。
   - 跳过的情况：shell 标签、已退出的会话、没有任何输入也没有绑定的会话，以及 `/clear` 之后已经有段的会话。
   - 借鉴：Codex `services/workbench.rs` 的 `reconcile_live` / `observe` 思路，即启动时把 live 会话补成观测。本分支没有照搬它的观测表，而是复用现有的「新会话归属」决策，所以对账和 hook 进来的新会话走同一条规则。
2. **launch id 精确挂卡（做了）。** `OpenTerminalOptions.onLaunchId` 在真的新开 PTY 时回调本次 launch id。工作台「继续」和带第一句话的「新任务」都用它调 `workbench_expect_launch(taskId, launchId)`。
   - 新会话的上下文带 launch id（来自启动记录），归属决策的第 0 步就是认领这个期望。
   - 10 分钟窗口降为兜底。期望本身也有同样的 TTL，任务删了就不认。
   - 借鉴：Codex `hooks/useOpenTerminal.ts` 的 `onLaunchId` 回调。

**B. 借 Neon**

3. **画布多标签（做了）。** 「全部任务」固定，不能关也不能改名；自定义画布可以 + / 改名（双击或右键）/ 关闭（进回收站，最多 20 个，可恢复）。
   - 每张画布有自己的卡片集合、位置、相机、区域框、绑定、视图模式和撤销历史。
   - 卡片右键与多选工具条都能「加到画布 / 移出画布」，没有目标画布时新建一张并切过去。
   - 带我去、侧栏飞卡时，如果卡不在当前画布，会先回到「全部任务」。
   - 旧版单画布存档自动迁进「全部任务」。
   - 借鉴：Neon `useWorkbenchStore` 的 canvasState（`taskIds` 为 null 表示全部、每画布 viewport）。
4. **手动区域框（做了）。** 区域框可以新建（底部栏按钮或右键空白处）、改名、拉伸（`NodeResizer`，有最小尺寸）、删除（只解绑，不动卡）。
   - 绑定 / 解绑；默认绑定开关开着时，新建或拖进框的卡自动绑定，拖出原框自动解绑。
   - 嵌套时取最内层。拖标题整组移动：绑定的卡和嵌套的框一起走，没绑定的卡留在原地。
   - 拖卡经过框时高亮，卡角有链条标记。工作空间自动区域保留，垫在最底层。
   - 借鉴：Neon 的 zones / bindings / autoBind。
5. **多选工具条（做了）。** 选中两张及以上时浮在选区上方（xyflow `NodeToolbar`）：
   - ⌘G 绑定成组（以选区外接框建框）、⇧⌘G 解散（仅当它们同在一个框时出现）
   - 绑定到区域、解绑
   - 排成行 / 列 / 网格
   - 加到画布、建父任务、全部完成

   ⌘A 全选当前画布，右键多选菜单里也有同样的操作。借鉴：Neon 的 selection toolbar 与 `arrange`。
6. **底部栏（做了）。**
   - 小地图开关（M），按状态着色。
   - 快捷键说明浮层（?）。
   - 画布历史面板：逐步列出「时间 + 说明」，点一步退回到它之前；被撤销的划线，可以重做到那一步。

   每个可撤销操作都带一句中文 / 英文说明，例如「绑定成组（3 张卡）」「移动区域『iOS』（带 2 张绑定的卡）」「稍后提醒『…』」。借鉴：Neon 的 historyLog。
7. **卡片右键补全（做了）。**
   - 稍后提醒：1 小时后、明早 9 点（本地时间），可取消，可撤销。卡右上角显示「HH:MM 提醒」，非今天会带日期。到点前任务算搁置，后端原有语义。
   - 从当前会话拆出新任务：新增 `workbench_split_session`（`split.rs`），在当前轮次关掉原段，建一个接续原任务的新任务（`split.how = user`），会话从这一轮起归新任务，两边各记一条交接。
   - 把会话移到任务…：子菜单列出其它任务，走既有的 `workbench_attach_session`。会话多于一个时先选会话（「claude · 主会话」）。
   - 另外顺手补了移到区域、解除绑定、加到画布、移出画布。
8. **时间线 worker 泳道缩进（做了）。**
   - 每条泳道带上身份和 leader：worker 先在同任务里找 main 会话，没有再看父任务；多个 main 时取 worker 加入时正在场、时间最近的那个。
   - worker 泳道紧跟 leader、缩进一级，带「└」连接符和「worker」标记，泳道略矮。
   - leader 不在当前时间窗里的 worker 留在顶层；worker 不挂在 worker 下。跨布局的 worker 归到 leader 的布局分组，并注明它实际在哪个布局。
   - 借鉴：Neon `WorkbenchTimelineView.tsx` 的子泳道做法。Neon 只是在布局组里把 worker 排在后面，这里按真实 leader 会话挂。

**C. 第一轮报告里漏掉的**

9. **自动切段底部提示（做了）。** 后台比较相邻两次任务表。新出现、接续了别的任务、切分方式是 system / model、2 分钟内创建的任务，弹一次「窗格 N 自动切到新任务『…』」，停留 10 秒，悬停时暂停。
   - 首次加载不弹，用户自己拆的不弹，同一张卡只弹一次。
   - 窗格号按新任务在跑的会话所在布局的面板顺序数，只读查找；找不到就不带窗格号。
   - 三个按钮：定位（飞到卡）、看切换图（切到切换图并选中）、撤销（合并回它接续的任务）。
   - 实现上用全局唯一的 `toast`，三个按钮放在说明行里，所以不需要新的通知组件。

### 与参考实现不同的取舍

- **画布数据仍放 localStorage**（`cc-panes:workbench-canvases`，第二版结构）。Neon 也是前端存。多标签、区域框和绑定都是这台机器上的摆放偏好，不进数据库；换机器丢失可以接受，也不动布局数据结构。
- **画布历史在内存里，每张画布最多 50 步，不持久化。** Neon 的 historyLog 会落盘。这里撤回要调后端（标记完成、设父任务等），重启后再撤回容易和后端状态打架，所以只保留本次运行的历史。
- **「把会话移到任务」不进撤销历史。** 原归属段在后端会被关掉，没有对称的反操作接口；需要时可以从目标任务再移回去。「拆出新任务」同理，撤回靠切换图里的「合并回去」。
- **没做便签。** Neon 有画布便签，不在这次清单里。
- **多选工具条用 xyflow 的 `NodeToolbar`**，跟着选区走，平移和缩放时位置正确；Neon 是固定在顶部的条。
- **拆出新任务的标题**默认「原标题（续）」，`title_locked`，之后可以在详情里改。

### 检查结果

最后一次全量检查是在 `7043ec24` 之后跑的：

| 检查 | 结果 |
|---|---|
| `npx tsc --noEmit` | 通过 |
| `npm run test:run` | 923 个文件、8023 通过、2 跳过、0 失败（含行数棘轮、i18n 对齐、配色与原生 title 等守卫） |
| `cargo fmt --all -- --check` | 通过 |
| `cargo clippy --workspace -- -D warnings` | 通过 |
| `cargo test -p cc-panes-core --lib -- workbench repository::` | 225 通过，0 失败（其中 workbench 46 个：对账 7、launch id 与拆分 8） |
| `cargo test -p cc-panes --lib -- workbench orchestrator_service refactor_guard_tests app_state_wiring` | 443 通过，0 失败 |
| `cargo test -p cc-cli-adapters --lib` | 362 通过，0 失败（对 A1/A2 提交单独验证时跑的） |

新增前端测试：
- `canvasBook`：画布标签、回收站、存档解析与迁移、最内层区域、绑定 / 解绑、整组移动、成组 / 解散、排列。
- `useCanvasHistory` / `useCanvasModel`：带说明的历史、退回到某步 / 重做到某步、每画布一条历史、视图按画布记住。
- `useCanvasActions`、`CanvasTabs`、`snooze`。
- 时间线嵌套（9 个用例）。
- 自动切段的判定与提示。
- `WorkbenchView` 集成：多选成组再 ⌘Z、多标签、底部栏、稍后提醒、拆出、带视图的外部聚焦。

额外修的一处：`types/terminal.ts` 加了 `onLaunchId` 后超过 500 行棘轮，所以把 `OpenTerminalOptions` 拆到 `types/openTerminal.ts`，原处保留再导出，调用方不用改。

### 仍未做 / 已知限制

- 第一轮第 4 节对照：
  - 第 4 条（自动切段提示）、第 6 条（会话侧手动归组的入口）、第 8 条（手建卡只靠时间窗认领）本轮已解决。
  - 第 5、7 条大部分已做。仍没做的有：「记一笔后放下（转 todo）」、「交给助手」、搁置超 3 天的三选一行、todo「开始」与任务互链、便签、撤销历史持久化与助手共用、拖卡到卡上合并（P3）。
  - 第 1、2、3、9、10 条仍然成立。
- 区域框的拖动与拉伸手感、`NodeToolbar` 的位置、小地图在各主题下的观感，只有 jsdom 测试，没在真实 app 里看过（按要求没启动 `tauri dev`）。
- 画布标签和区域框是单机数据，多台机器之间不同步。
