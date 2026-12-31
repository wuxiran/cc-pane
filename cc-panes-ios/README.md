# CC-Panes iOS（原生 SwiftUI）

iPhone / iPad 原生客户端：远程查看、操作电脑上 CC-Panes 的终端会话。设计参照 t3code 的移动端
（连接、序号续传、后台策略），但用 SwiftUI 原生实现。Android 原生版在 `cc-panes-android/`（Kotlin + Compose，按本工程逐模块重写）。

iPhone 与 iPad 是**两个独立 App**，共用一份共享源码组：

| 目录 | 进哪个 target | 内容 |
|------|---------------|------|
| `CCPanes/`（共享层，CCPanesKit） | 两个都进 | App 基础（AppModel / ConnectionHub / HomeRouter / `AppShell`）、Core、Terminal、Chat、Contacts、Local、各 tab 视图（iPad 在面板里复用）、`Features/Deck/`（DeckItem / DeckOpener 桥） |
| `CCPanes/Features/iPad/` | 只进 iPad | 工作台、侧栏树、标签栏、分屏、命令面板、⌘ 快捷键、会话窗口 |
| `CCPanesPhone/` | 只进 iPhone | `@main` + 底部 tab 外壳 `HomeView`、Info.plist |
| `CCPanesPad/` | 只进 iPad | `@main`（主窗口 + 会话窗口 + 菜单命令）、Info.plist |

| Target | 产物 | Bundle id | 设备 | Scheme |
|--------|------|-----------|------|--------|
| `CCPanes` | CC-Panes | `com.ccpanes.ios` | iPhone（`TARGETED_DEVICE_FAMILY=1`） | `CCPanes`（测试 `CCPanesTests`） |
| `CCPanesPad` | CC-Panes Pad | `com.ccpanes.ipad` | iPad（`=2`） | `CCPanesPad`（测试 `CCPanesPadTests`） |
| `CCPanesTests` | 共享层逻辑测试（宿主 iPhone App） | | | `CCPanes` |
| `CCPanesPadTests` | iPad 外壳测试（工作台 / 侧栏树 / 按布局分屏） | | | `CCPanesPad` |
| `CCPanesUITests` / `CCPanesPadUITests` | 截图辅助 | | | `CCPanesUIShots` / `CCPanesPadUIShots` |

共享层没做成 framework：两万多行都是 internal，抽 framework 需全量补 `public`。两个 App 各编一份共享源码。
iPad App 带编译条件 `CCPANES_PAD`——共享层需要按设备取不同值时用 `#if CCPANES_PAD`，不再做运行时 sizeClass / idiom 判断：
iPad App 恒为工作台（Slide Over / 窄分屏也不回落底部 tab），iPhone App 恒为底部 tab。
权限与网络声明（本地网络说明、`_ccpanes._tcp` Bonjour、ATS 局域网 / `ts.net` / Tailscale `100.64.0.0/10` 例外）由 `project.yml` 的模板两边共用。
两个 App 的 Keychain / UserDefaults 互相独立（bundle 不同，没有共享 App Group），各自配对电脑。

## 构建

```bash
brew install xcodegen          # 或下载 XcodeGen release 二进制
xcodegen generate              # 由 project.yml 生成 CCPanes.xcodeproj（不入库）
# iPhone App
xcodebuild -project CCPanes.xcodeproj -scheme CCPanes \
  -destination 'platform=iOS Simulator,name=iPhone 17 Pro' \
  -skipPackagePluginValidation -skipMacroValidation test
# iPad App
xcodebuild -project CCPanes.xcodeproj -scheme CCPanesPad \
  -destination 'platform=iOS Simulator,name=iPad Pro 13-inch (M5)' \
  -skipPackagePluginValidation -skipMacroValidation test
```

`-skipPackagePluginValidation` 是必需的：SwiftTerm 带 build-info 插件，命令行构建不加会卡在
"Validate plug-in"。在 Xcode 里打开时点一次「Trust & Enable」即可。

## 调试启动参数

- 地址簿里开着「保持连接」的电脑**同时在线**（ConnectionHub），无需选「当前电脑」；`-autoConnect YES` 保留兼容（已是默认行为）
- `-openSession <sessionId>`：连接后直接进入该会话终端（按会话所在电脑自动匹配）
- `-initialTab sessions|workspace|me|search|contacts|chat|terminal|settings|computers`：初始 tab（iPhone 三个主 tab 是会话 / 工作空间 / 我的；
  `contacts` / `chat` / `terminal` = 从「我的」打开的整页，后两个是旧页面）；`settings` = 落在首页并打开电脑面板 → 设置，
  `computers` = 只打开电脑面板；`-searchQuery <文本>` 搜索 tab 预填查询
- `-simulateOffline YES`（DEBUG）：底部状态条把第一台电脑显示为离线（截图验证橙色态）；`-autoScroll YES`（DEBUG）：终端 tab 3 秒后滚到底
- `-acpMock YES`：「对话」走进程内 mock（含 `user_prompt` / `permission_resolved` / configOptions / Bot 对话）；
  `-openChat <chatId>` 直接打开该对话，`-acpMockResolveAfter N` N 秒后模拟「电脑端已审批」
- 真后端联调（仅 DEBUG，`AcpDebugHooks`）：`-acpCreate '<engineId>|<cwd>'` 启动即新建对话；`-acpAutoSend <text>` 首次 live 后发一条；
  `-acpAutoApprove <optionId|cancel> -acpAutoApproveAfter N` 审批卡出现 N 秒后自动回复；`-acpDropAfter N` live 后 N 秒模拟断线（验 afterSeq 续传）；
  每次合批把 transcript 摘要写到 `Documents/acp-debug-<chatId>.json`（`simctl get_app_container … data` 取证）
- `-pairAddress <url> -pairCode <6位>`：启动即配对并连接（配合本地假服务验证配对流程）
- `-connectMode pair|direct`：连接页默认方式（默认「配对码」）
- `-directAddress <url>[,<url>…]`：启动即把这些地址各记为一台电脑并同时连接（免登录服务端，截图 / UI 调试用）；
  `-directOnly YES` 同时暂停地址簿里其他电脑。mock（`-acpMock` / `-mockMirror`）只挂在第一个地址那台电脑上，免得多台各显示一份样例
- `-mockMirror YES`：「终端」tab 用内置样例布局（八个布局、四种相位），不请求镜像接口；另追加两台虚拟电脑
  （在线的「Windows 工作站」三个布局 + 离线的「build-nas」），测多电脑密度
- `-mockUnread YES`（DEBUG，配合 `-mockMirror`）：在样例布局上造几条手机本地会话标记（做完未读 / 置顶 / 归档 / 稍后提醒），截图验证用
- `-layoutPicker YES`：「终端」tab 启动即打开布局 / 电脑选择器；`-layoutPickerMode layouts|computers` 选视角（同时也是持久化键），
  `-layoutPickerDetent large` 直接展开、`-layoutPickerQuery <文本>` 预填搜索（截图用）
- `-mirrorLayout <布局名>`：「终端」tab 默认选中该布局（仅在未主动选择时生效）；`-launchSheet <项目名>`：「工作区」打开该项目的启动 sheet（只打开不启动）；`-workspaceOpen history|<工作空间名>`：「工作区」直接落在全部历史 / 某个工作空间里
- 定时任务（docs/95，`Features/Automations/`）：`-openAutomations YES`（iPad）启动即打开定时任务 sheet，`-initialTab automations`（iPhone）打开电脑面板 →「定时任务」；
  `-automationSelect <任务名>` 选中该任务（DEBUG），`-automationEdit YES` 再打开编辑表单（没选中时 = 从第一个模板新建）
- 标签定时任务（docs/127，`Features/TabSchedules/`，仅 DEBUG，iPhone 首页）：`-openTabSchedules <会话 id>` 打开该会话的定时任务，
  再加 `-tabScheduleEdit YES` 直接进新建表单；`-confirmKill <会话 id>` 弹出关闭确认（看会停下的定时）
- `-appearance system|light|dark`：外观（设置页「外观」同一开关，默认跟随系统）
- `-mockContacts YES`：「通讯录」用内置样例（本机 / Tailscale / 离线三台电脑，覆盖待审批、工作中、未启动与四级远程权限），
  对话落到进程内 ACP mock（建议同时带 `-acpMock YES`）；`-openContact <电脑id/botId>` 直接进 Bot 对话，
  `-contactDetail <电脑id/botId>` 直接进详情，`-contactConfirmFull YES` 进详情即弹「完全信任」确认（mock 电脑 id：`mock-mac` / `mock-win` / `mock-nas`；
  真后端用 `current/<botId>` 指代当前电脑）
- 通讯录联调（仅 DEBUG）：`-contactSetPolicy <deny|ask_origin|allowlist|full>` 进详情后走点按同一路径 PATCH（full 先弹红色确认 2 秒再带 `confirmFull:true`），
  `-contactSetKinds read,search` 改 allowlist 类型；`-acpAutoApprove kind:allow_once` 按选项 kind 自动审批（真引擎 optionId 不固定）

- 本机会话（docs/112 §6，`CCPanes/Local/`）：`-localMock YES` 本机对话走进程内 SSE 桩（独立数据目录 + 内存密钥 + 两个 mock 供应商，
  消息带 `#401` / `#overloaded` / `#slow` 演示错误与停止）；`-openLocalChat <chatId|new|latest>` 直接进本机对话，`-localAutoSend <text>` 进入后发一条；`-openNewChat YES` 打开新建对话（`-ccpanes.lastChatComputer local-iphone` 预选本机）；
  `-initialTab localModels` 打开「本机模型」页，`-localImportCode <6位>` 进导入页并自动提交（目标 = 第一台在线且已配对的电脑）

```bash
xcrun simctl launch --terminate-running-process <udid> com.ccpanes.ios -autoConnect YES -openSession <id>
# iPad App 同参数，bundle 换成 com.ccpanes.ipad
# 两台同时在线（dev 18081 + release 18080 只读查看）
xcrun simctl launch --terminate-running-process <udid> com.ccpanes.ios \
  -directAddress http://127.0.0.1:18081,http://127.0.0.1:18080 -directOnly YES -acpMock YES -mockMirror YES -mockContacts YES
```

截图辅助（真实手势下滑，验证 iOS 26 tab 栏收起 + 状态条并排）：独立 scheme `CCPanesUIShots`（不进 `CCPanes` 的测试集），
`TEST_RUNNER_SHOT_DIR=<目录> TEST_RUNNER_SHOT_ADDRESS=<地址> xcodebuild test -scheme CCPanesUIShots …`。

## 首页（iOS 26 Liquid Glass）

- 四个主 tab：对话 · 通讯录 · 终端 · 工作区（线条 SF Symbol，选中由系统填充）+ 独立搜索 tab（`Tab(role: .search)`，右侧单独玻璃圆，搜索框落在底部）。
  角标为各电脑之和：对话 = 非 Bot 对话待处理（审批 + 提问），通讯录 = Bot 待处理，终端 = 等待输入。
- 统一搜索跨全部在线电脑：对话（含历史续接）/ Bot / 项目 / 终端会话分组，结果带电脑名，点按切 tab 并打开；输入电脑名可只看那台。
  原「对话 / 通讯录 / 工作区」顶部搜索框已并入（结果直接打开对话 / Bot / 启动 sheet，覆盖原过滤用途）。
- 底部状态条（`tabViewBottomAccessory`）：「N 台在线 · 线路」+ 待处理数（与搜索页「需要你处理」同一份：对话审批 / 提问 + 等待输入的终端），点按跳第一条（无则打开电脑面板）；
  有电脑离线 / 令牌失效时转橙色并给原因，点按重连（令牌失效 → 电脑面板重新配对）。tab 栏下滑收起（`.tabBarMinimizeBehavior(.onScrollDown)`），
  收起时状态条缩成并排的紧凑胶囊；全屏终端时 tab 栏与状态条一起隐藏（状态条隐藏需 iOS 26.1 的 `isEnabled`）。
- 「终端」tab：标题即范围切换器（「布局名 ▾ 2/8」+「电脑 · N 会话 · 同步于…」），点按弹出选择器 sheet（medium / large）：
  「按布局」两列卡片网格（多电脑按电脑分节，首项「全部会话」）/「按电脑」电脑列表（点行 = 该电脑全部布局，展开可直接选布局），
  顶部搜索按布局名 / 电脑名过滤。内容区左右滑在当前范围的布局间翻页（分页容器，首页「全部」按布局分节）。
  范围 / 翻页逻辑在 `Core/MirrorScope.swift`（纯函数，`MirrorScopeTests`）；真实手势翻页见 `CCPanesUIShots` 的 `testLayoutPaging`。
- 各 tab 右上角统一的电脑按钮（状态点）→ 电脑面板：全部电脑的实时状态、线路、「保持连接」开关、改名 / 地址 / 重新配对 / 删除、配对新电脑、设置。
- 部署目标仍为 iOS 18：iOS 26 API 全在 `#available` 后；iOS 18 回落为常规 tab 栏 + 各 tab 底部的同款状态条（safeAreaInset）。
- 多电脑：`ConnectionHub` 为每台「保持连接」的电脑维持一条 REST 连接与各自的列表模型；按可见 tab 刷新（可见 5s，角标数据 30s，工作区可见时 30s），
  离线指数退避（2s 起，封顶 60s），回前台 / 下拉立即全量刷新；WebSocket 仍只在打开的对话 / 终端页上建立。
  显示名：用户改的名字 > 服务端 hostname > `host:port`；重名追加「开发版」或端口；同 `instanceId` 的多条地址自动合并。
  旧版电脑端（无 `/api/acp`、`/api/bots`）标「版本较旧」，终端 / 工作区照常。

## iPad App（桌面式工作台，`CCPanesPad/` + `CCPanes/Features/iPad/`）

- **形态**：iPad App 的首页恒为工作台 `IPadHomeView`（`CCPanesPad/PadApp.swift` 传给共享的 `RootView` / `HomeScene`）；
  iPhone App 恒为底部 tab `HomeView`（`CCPanesPhone/PhoneApp.swift`）。不再按宽度切换形态。
- **侧栏**（`IPadSidebar`）：一棵「工作空间 → 项目 → 会话」树（`SidebarTree` 纯函数：镜像卡 + 不在布局里的活 Agent 对话，
  按规范化项目路径挂到项目下，挂不上的进「其他会话」），会话行带运行状态点，点按在聚焦分屏打开、长按「在旁边的分屏打开」；
  项目行「+」= 新建会话（启动 sheet）。底部只出现一次当前电脑与连接状态（多台时点按切换）+「更多」菜单
  （Agent 对话 / 通讯录 / 本机会话面板、设置）。可收起：⌘\、头部按钮、侧栏左滑收起 / 左边缘右滑呼出。
  活动栏「工作空间 / 联系人 / 设备」与桌面同口径切换侧栏面板（`WorkbenchState.sidebarView`，点当前视图 = 收起面板）：
  「设备」= 电脑列表 / 配对 / 侧栏内 push 详情（复用 `ComputersSheet` 嵌入模式），iPad 上 `router.sheet = .computers` 一律落到这里，不弹 sheet。
- **主区**：顶部会话标签栏（关闭、＋新建、分屏 1 / 2 / 4 分段控件；在其他分屏显示的标签带格号）+ 分屏（`WorkbenchGrid`）。
  每格一个会话、各有紧凑导航栏：终端标签一律是终端视图、Agent 对话标签是原生对话页（与桌面同口径，不做终端转对话），终端菜单在栏右侧；聚焦格描边高亮。
  按键栏嵌在**聚焦的终端分屏**底部、与分屏同宽（`TerminalKeyBarPlacement.inline`；iPhone 仍挂在软键盘上方）。
  两格在宽区域左右排、竖屏上下排；四格田字。状态逻辑全在 `WorkbenchState`（纯值，`CCPanesPadTests/WorkbenchStateTests`）。
- **命令面板**（⌘K，`CommandPalette`）：已打开标签 + 统一搜索（会话 / 项目 / 对话 / Bot，空查询 = 需要你处理）+ 命令
  （新建、分屏、侧栏、面板、按桌面布局分屏）；⌘T 打开「新建」模式（选项目 / 新建 Agent 对话）。↑↓ 选择、回车执行、Esc 关闭。
- **键盘**（菜单栏「显示 / 标签」）：⌘T 新建、⌘W 关闭标签、⌘[ / ⌘] 切分屏、⌘1…⌘9 切标签、⌘\ 侧栏、⌘K 命令面板、⌘⌥N 新窗口。
  只注册 ⌘ 组合，Ctrl / Esc / 方向键不注册，终端获焦时直通 PTY。
- **多窗口 / 恢复**：每个窗口一份标签与分屏（SceneStorage `ipad.workbench`；键盘焦点请求等一次性字段不持久化），
  `ConnectionHub` 全局共享。标签菜单「在新窗口打开」→ `WindowGroup(id: "session", for: DeckItem.self)`。
- 调试：`-ipadTabs t:<sessionId>,c:<chatId>,b:<电脑id/botId>,l:latest`（依次开标签）、`-ipadSplit 1|2|4`、
  `-ipadMirror <layoutId>`（配 `-mockMirror`，按桌面布局分屏）、`-ipadFocus <n>`、`-ipadSidebar hidden`、
  `-ipadPalette all|new`（`-ipadPaletteQuery` 预填）；`-mockMirror` 同时提供样例工作空间（与样例布局同一批项目路径）。
  截图 / 快捷键验证：`CCPanesPadUIShots` 的 `IPadShotUITests`（地址只需应答 `/api/health`、`/api/auth/status`）。

## 终端按键栏「更多」面板

阅读排版（`ReflowInputBar`）与原始终端（`TerminalKeyBar`）的按键栏末尾都有「更多」（⊞），打开分组按键面板
（`TerminalMorePanel`，数据在 `TerminalExtraKeys.swift`，单测 `TerminalExtraKeysTests`）：
当前会话的 CLI 组（Claude Code：⇧Tab / Esc Esc / ⌃O / ⌃R / ⌃T / ⌃B / ⌃G / ⌃J / ⌥P / ⌥T / `/` `!` `@`；Codex：⌃T / Esc Esc / ⌃J / `/` `@` `!`）排最前，
其后修饰键（粘滞 ⌃ / ⌥：锁定后在键盘上敲一个字母就发组合键）、控制键（⌃A…⌃Z 常用 12 个）、导航（Home / End 随应用光标模式、
PgUp / PgDn、⌥← ⌥→ 跳词、⌃← ⌃→、⌦、⌥⌫）、F1–F12、符号。长按（或「编辑」）把键固定到主按键栏（UserDefaults，最多 12 个）。
UI 测试：`CCPanesUITests/MoreKeysUITests`（演示模式）。

## 会话列表的副标题

标题下面一行显示你最后发给这个会话的话（「你：…」，`LastPrompt`；首页、布局 / 对话 / 工作区列表、iPad 侧栏共用），搜索也查它。
数据是 `/api/sessions` 与 `/api/acp/chats` 的 `lastPrompt`；旧版电脑端没有、CLI 不支持、或和标题相同时，照旧显示原来的副标题。
已知是 worker 的会话不显示：它收到的话是 leader 派的。

## 标签定时任务（docs/127）

给某个终端标签 / Agent 对话挂定时：到点把一句话发进去，普通 shell 里就是执行这条命令。
入口：终端页 ⋯ 菜单、对话页「更多操作」、会话行长按（iPad 侧栏同一份菜单）；有会触发的定时的会话行带小钟。

- 数据：`TabSchedulesModel`（每台电脑一份，挂在 `ComputerLink.tabSchedules`），随连接轮询节流刷新（15 秒）。
  旧版电脑端回 404（没有约定的 `code`）→ `supported == false`，入口全部隐藏、不报错，5 分钟后再问一次。
- 目标：布局镜像认得就带 `tabId`（对话标签 = chatId；分屏标签另带 `paneId`），否则只给 `sessionId`。Bot / 本机对话没有标签，不提供。
- 结束会话 / 对话的确认框（首页、终端 tab、iPad 侧栏、对话页）逐条列出还会触发的定时，并说清会不会停：`TabScheduleText.endWarning`
  （关掉整个标签才停；只结束分屏里的一格不停）。
- 规则按电脑的本地时间填写（原样发送，不做时区换算）；下次运行 / 预览是绝对时刻，显示成手机的时区。

## 配对与电脑地址簿（docs/112 §4）

- **配对码**：电脑端「设置 → Web 访问 → 其他设备 → 允许其他设备连接」生成 6 位码；手机连接页选「配对码」，
  填地址 + 码 → `POST /api/device/pair {code, name: 设备名}` 换 `ccp_dev_…` 令牌。
  令牌存 Keychain（`kSecClassGenericPassword`，service `com.ccpanes.ios.device-token`，account = 电脑 id，
  `AfterFirstUnlockThisDeviceOnly`），之后 REST 带 `Authorization: Bearer`，WS（终端 `/ws/{id}`、对话 `/ws/acp/{chatId}`）带 `?token=`。
  任一请求 401 → 回连接页提示「令牌失效，请重新配对」并预填地址。
- **直连**：原账号密码 / Cookie 登录保留，地址同样记入地址簿（未配对）。
- **地址簿**：设置 →「电脑」列表（在线点、当前勾选、左滑切换 / 删除、详情里改名 / 增删地址 / 重新配对）。
  非机密元数据存 UserDefaults（`ccpanes.computers.v1`），首次启动把旧版 `ccpanes.serverURL` 迁成一条。
  一台电脑可存多条地址：连接时并发探测 `/api/health`，局域网地址领跑 500ms，Tailscale（100.64/10、`*.ts.net`）
  等在领跑结束或局域网全部失败后才开探，先通者胜（`AddressProbe`）。名称取自 `/api/device/info` 的 hostname。

## 推送通知（会话提醒）

设置 ▸ 通知 ▸「会话提醒」：终端会话和 Agent 对话**做完一轮**、**等你输入 / 审批 / 回答**、**退出 / 出错**时提醒，
三种可分别关；正在看的会话不提醒，同一会话 60 秒内只提醒一次（退出除外）。通知权限在打开这个开关时才申请。
点开通知（本地 / 远程同一套 `sessionId` + `computerId` / `computerInstanceId`）直接进该会话终端；
带 `type: "chat"`（另有 `chatId` / `engineId`）的进 Agent 对话页
（前台 / 后台 / 冷启动都走 `HomeScene.openPendingNotification`：等电脑连上、镜像拉到最多 4 秒，之后照样打开并显示「连接中…」；
回归测试 `CCPanesUITests/NotificationTapUITests`，远程推送版配合 `scripts/notification-tap-push.sh` 用 `simctl push` 投递）。

**防刷屏**（桌面同时几十个会话 / 大量编排 worker 时）：手机与电脑端同一套规则——
- 提醒范围（设置 ▸ 通知）：「关注的会话」（默认：最近 24 小时在手机上打开 / 启动过的、收藏的对话、编排 master）或「全部会话」；
  终端 ⋯「提醒我」可单独开关某个会话。手机把关注列表报给电脑（`POST /api/push/watch`），远程推送按它筛选；
  旧版 App 没报过 = 电脑端只推「需要你输入」与 worker 冒泡。
- Agent 对话停下来等审批 / 回答时不看关注范围，一律提醒（单独关掉「提醒我」的除外）：不处理它就一直卡着。
- 编排 worker 不单独提醒：等输入 / 出错冒泡到 master，合成「编排 · X：N 个 worker 等你处理」。
- 每台手机 2 分钟最多一条，多出来的合成「N 个会话有更新」（点开去最急的）；做完一轮至少 30 秒才算；空闲 ↔ 等输入抖动只报一次。
- 旧会话不报：跃迁时最后一次输出超过 30 分钟（daemon 回收、状态重置）只记账；轮询断档（睡眠 / 后台很久 / 重连）后整体重新记基线。
- 电脑端已配好 APNs 的电脑，手机不再发本地提醒（避免同一事件两条）。

- **本地提醒（现在就能用）**：`SessionNotifier` 在每轮镜像刷新后比对相位（开着时 10s 一轮），经 `LocalAlertPolicy`（`CCPanes/Core/SessionWatch.swift`）筛选合并，App 在前台或刚切到后台
  （申请 ~30s 后台时间）时由手机自己发通知。代码：`CCPanes/Core/SessionAlerts.swift`（纯逻辑，`SessionAlertTests`）、
  `CCPanes/App/SessionNotifier.swift`。
- **远程推送（需要付费开发者账号）**：App 拿到 APNs 令牌后登记到每台已配对电脑的 `POST /api/push/register`；
  电脑端 `cc-panes-web` 轮询会话状态，按同一口径经 APNs 推送（`cc-panes-web/src/push/`，筛选合并在 `policy.rs`）。本地与远程通知的 id 都是
  `会话:种类`（电脑端 `apns-collapse-id`），同一事件只留一条。

iPhone App 默认带推送权限（`CCPANES_PUSH_ENTITLEMENTS: Push/CCPanesPush.entitlements`，iPad App 仍默认关），
需要付费开发者账号签名：

1. Apple Developer 后台：`com.ccpanes.ios` 的显式 App ID 勾选 Push Notifications（自动签名会处理描述文件）；
   Keys 里建一把 APNs Auth Key（.p8），记下 Key ID 与 Team ID。
2. 构建时传团队（`project.yml` 里 `DEVELOPMENT_TEAM` 保持为空，开源仓库不写死团队）：
   `xcodebuild … -allowProvisioningUpdates DEVELOPMENT_TEAM=<你的 Team ID>`，或在 Xcode 的 Signing 里选团队。
   用免费账号 / 通配描述文件装机时去掉推送权限：追加 `CCPANES_PUSH_ENTITLEMENTS=`。
3. **APNs 环境自动判断**（`Core/APNsEnvironment.swift`）：App 在运行时读安装包里的 `embedded.mobileprovision`，
   `aps-environment = development`（Xcode 直装 / 开发签名）→ 向电脑登记 `sandbox`；`production`（Ad Hoc）→ `production`；
   没有描述文件（TestFlight / App Store，Apple 重签后不带）→ `production`；模拟器 → `sandbox`。
   entitlements 文件里写 `development` 即可，导出 App Store 包时 Xcode 按分发描述文件改成 `production`。
4. 电脑端放密钥：`<data_dir>/push/apns.json`（`data_dir` 默认 `~/.cc-panes`）

   ```json
   {"keyPath": "AuthKey_ABC123DEFG.p8", "keyId": "ABC123DEFG", "teamId": "TEAM123456", "bundleId": "com.ccpanes.ios"}
   ```

   `keyPath` 可写相对 `push/` 的路径；`bundleId` 可省（省略时按手机登记时报的 bundle id 推）。也可用环境变量
   `CCPANES_APNS_KEY_PATH` / `CCPANES_APNS_KEY_ID` / `CCPANES_APNS_TEAM_ID` / `CCPANES_APNS_BUNDLE_ID` 覆盖。
   重启 CC-Panes 后日志出现 `APNs push enabled`；没配时是 `APNs push disabled: no APNs key configured`（登记照收）。

## 演示模式（App Review / 没有电脑时）

连接页最上方「先看看演示 / Try the demo」：地址簿里加一台「演示电脑」（地址 `https://demo.cc-panes.invalid`，保留域名），
首页顶部橙色横幅「演示模式」，「退出演示」删掉它回到连接页。完全离线，接缝只在传输层（`CCPanes/Demo/`）：

- REST：按电脑地址建的 URLSession 都经过 `DirectRoute.configure`，演示地址挂上 `DemoURLProtocol` → `DemoServer`
  （工作空间、布局镜像、会话、继续 / 全部历史、编排 TaskBinding、启动历史、新建 / 关闭会话、标签定时任务；附件上传只回假路径）；
- 终端 WS：`TerminalChannels.open` 对演示地址返回 `DemoTerminalChannel`，回放 `Demo/Recordings/*.ansi`
  （`\e` 写法的 ANSI 录屏，通用示例内容），输入由 `DemoTerminalEcho` 在本机回显，不执行；
- Agent 对话：`AcpEnvironment.live(api:)` 对演示地址返回 `MockAcpService.demo`（进程内剧本，含一次权限审批）。

样例数据在 `DemoCatalog`，测试 `CCPanesTests/DemoModeTests.swift`。调试：`-demoMode YES` 启动即进入演示，
`-openSessionTitle <标题>` 配合 `-openSession` 给导航栏标题。

## 上架 App Store（iPhone App）

- 版本：`MARKETING_VERSION`（project.yml，当前 1.1.0）；构建号 `CURRENT_PROJECT_VERSION` 由归档脚本按时间戳 `yyyyMMddHHmm` 覆盖。
- 归档 + 导出：`TEAM=<Team ID> scripts/archive-appstore.sh`（`DESTINATION=export` 默认只导出 .ipa 到 `build/appstore/export/`，
  `DESTINATION=upload` 直接上传）。可选 App Store Connect API 密钥：`ASC_KEY_PATH` / `ASC_KEY_ID` / `ASC_ISSUER_ID`
  （→ `-authenticationKeyPath/-authenticationKeyID/-authenticationKeyIssuerID`）。云签名创建 Apple Distribution 证书需要
  Admin 角色的密钥，或在 Xcode → Settings → Accounts 登录该团队的账号。
- 隐私清单 `CCPanesPhone/PrivacyInfo.xcprivacy`：不跟踪、不收集数据；required-reason API 只有 UserDefaults（CA92.1）
  与文件时间戳（C617.1，对话记录缓存淘汰 + SwiftTerm 的 fstat）。
- Info.plist：`ITSAppUsesNonExemptEncryption = NO`（只用系统 HTTPS / TLS）；开发语言 zh-Hans（界面只有简体中文）。
- 商店文案 / 审核备注 / 隐私问卷：`AppStore/metadata.zh-Hans.md`、`AppStore/metadata.en.md`；
  隐私政策 `docs/legal/ios-privacy.{zh-CN,en}.md`。
- 截图（6.9"，1320×2868）：`APP=<Debug 模拟器 CCPanes.app> scripts/capture-appstore-screenshots.sh <UDID>` → `AppStore/screenshots/6.9/`。

## 结构

```
CCPanes/
├── App/        入口、AppModel（电脑地址簿 + 当前连接 + 鉴权 / 配对）
├── Core/       APIClient（REST + 令牌注入）、Models、DirectRoute（本机/局域网绕过代理）、
│               ComputerBook（地址簿持久化 / 地址分类）、AddressProbe（多地址择优）、
│               DevicePairing（配对请求 / 响应映射）、SecretStore（Keychain / 内存 + TokenVault）
├── Chat/       ACP 对话：AcpClient / AcpSocket、AcpChatState（reducer）、AcpChatSession、Mock
├── Terminal/   TerminalSession（状态机）、OutputSequencer（快照/实时流按 endSeq 拼接）、
│               TerminalSocket（URLSessionWebSocketTask）、TerminalHost（SwiftTerm 封装）
├── Contacts/   通讯录（docs/112 §5）：ContactsService（协议 + live + mock，契约路径/字段只在这里与 BotContact.parse）、
│               ContactsModel（按电脑并发拉 /api/bots）、BotChatService（Bot 对话 = 那台电脑的 bot-{id} ACP chat）
└── Features/   连接页、会话列表、工作空间（新建会话）、设置
```

## 关键设计

- **不丢不重**：先连 `/ws/{id}` 并缓冲，再取 `/recovery-snapshot`（照片 + delta + `endSeq`），
  按帧 `endSeq` 裁掉被快照覆盖的部分后冲刷（`OutputSequencer`，含 UTF-8 边界处理）。
  旧服务端无 `/recovery-snapshot` 时回落 `/snapshot`。
- **离线同步**（`Terminal/OfflineSync/`，设置「离线同步」默认开）：前台每 15s 按会话逐个同步最近 24h 有输出的终端会话
  （卡片长按 / 终端页 ⋯ 可「保持同步」/「不同步」）；卡片 `lastOutputAt` 没变的跳过，有变化的带 `sinceSeq+epoch` 只要增量，
  旧版电脑端回整份则替换基准（同一会话 5 分钟一次）。存于 `Application Support/offline/`（排除备份）：
  `sessions/<电脑>/<会话>/{meta.json, base.json, chunks.jsonl}` + `mirror/<电脑>.json`（离线时「终端」tab 照样列出卡片）。
  增量超 2MB / epoch 变化换整份；默认上限 1GB，LRU 淘汰。电脑离线时打开有副本的会话 = 只读画面 +「离线 · 同步于 X 前」。
  后台 `BGAppRefreshTask`（`com.ccpanes.offline-sync`）尽力同步最新 3 个；以后静默推送唤醒也调 `OfflineSyncBackground.run`。
- **共享 PTY 不擅改尺寸**：按 PTY 列数缩字号，使本端网格列数等于 PTY 列数；用户点
  「适配手机尺寸」才 resize 共享 PTY（会影响电脑端排版）。
- **世代号**：每次 attach 新世代，迟到的旧连接 / 快照直接丢弃；切后台断开、回前台重连。
- **发送队列 / 断网暂存**（阅读排版，`Terminal/SendQueue.swift`）：CLI 忙（屏幕底部括号里的 `esc to interrupt` / `esc to cancel`，
  看不出时用 `/api/sessions` 状态）或断网时，发送进按会话的队列（UserDefaults 持久化，终端卡显示条数）；空闲稳定 1.2s 后逐条补发，
  发完等它忙完再发下一条，屏幕上有选项菜单时暂停。每条可编辑 / 删除 / 立即发送 / 打断后发送（先 esc）。
  `Core/NetworkMonitor.swift`（`NWPathMonitor`）：恢复 / 换网立即重连终端并让 ConnectionHub 重新择优地址，断网时暂停重试。
- **本机 / 局域网直连**：模拟器继承 Mac 的 HTTP 代理时，REST 能通而 WS 升级被代理断开
  （POSIX 57 *Socket is not connected*），故私网/回环地址禁用代理（`DirectRoute`）。

## 路线图

- [x] P1 终端镜像：会话列表、工作空间新建会话、终端（快照 + WS 续传 + 快捷键条）、前后台恢复
- [x] P2 Agent Chat（iOS 侧）：ACP 事件环续传、`user_prompt` 按 promptId 去重、`*_resolved` 收卡、configOptions、Bot 徽标
- [x] P3 配对码换令牌（Keychain）+ 电脑地址簿（多台、多地址择优、在线状态）
- [x] 桌面端配对二维码扫码配对（`http(s)://<地址>/?pair=<码>`，也认 `ccpanes://pair?host=…&code=…`；旧版只含地址时只填地址）
- [x] P4 Bot 通讯录（iOS 侧）：tab，按电脑分组（当前电脑在前）、在线态、搜索、Bot 对话（`/api/bots/{id}/messages` + `/ws/acp/bot-{id}`）、
  远程权限四档 + allowlist 类型（`PATCH /api/bots/{id}`，full 红色确认带 `confirmFull`）；未用 `/api/contacts` 转发（见 docs/112 §5.5）
- [x] P6 手机本地会话：直连 Anthropic / OpenAI 兼容 API（SSE），Keychain 存 key，从桌面导出码导入供应商（docs/112 §6）
- [x] 文件传输（iOS 侧，接口约定见 docs/119）：电脑 → 手机收件箱（15s 轮询 + `type=transfer` 推送即拉，后台 URLSession 下载到
  `Documents/CC-Panes 收件箱/<电脑>/`，「文件」App 可见，下载完 `POST …/ack`；QuickLook 预览 / 分享 / 删除）；手机 → 电脑
  （「传输文件」页选文件 / 照片，`PUT /api/transfers/upload` 流式后台上传）；分享扩展 `CCPanesShare`（其他 App「分享 → CC-Panes」，
  前台流式上传）。App 与扩展靠钥匙串共享组 `<Team>.com.ccpanes.shared` 交换电脑列表 / 令牌镜像（不用 App Group，免后台注册）。
  电脑端旧版（404）提示升级。
- [ ] P5 灵动岛 / 推送、在线状态续租；协议版本协商（426）
- [x] iPad 桌面式工作台：侧栏树 + 会话标签 + 1/2/4 分屏 + ⌘K 命令面板 + ⌘ 快捷键 + 多窗口（模拟器验证）
- [ ] 真机验收：中文输入法、硬件键盘（含终端 Ctrl/Esc 直通）、Stage Manager 多窗口、Wi-Fi/蜂窝切换
