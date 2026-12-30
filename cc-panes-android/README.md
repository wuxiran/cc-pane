# CC-Panes Android（原生 Kotlin + Jetpack Compose）

Android 原生客户端：远程查看、操作电脑上 CC-Panes 的终端会话与 Agent 对话。
按 `cc-panes-ios/`（SwiftUI）逐模块重写，协议、状态机、交互与 iOS 同口径；不再使用 Flutter。

## 技术栈

| 项 | 选型 |
|----|------|
| 语言 / 构建 | Kotlin 2.4、AGP 9.5（内置 Kotlin）、Gradle 9.9、版本目录 `gradle/libs.versions.toml` |
| SDK | compileSdk 37.2、targetSdk 37，minSdk 29 |
| UI | Jetpack Compose（BOM 2026.11）、Material 3、Navigation 3 |
| 并发 | 协程 + Flow |
| 网络 | OkHttp 5（REST / WebSocket / SSE） |
| JSON | kotlinx.serialization |
| 持久化 | DataStore（Preferences）；密钥用 Android Keystore 加密后落盘 |
| 终端 | ConnectBot `termlib`（Compose 原生终端） |
| 后台任务 | WorkManager（每 15 分钟联网时检查电脑发来的文件） |
| 扫码 | `zxing-android-embedded`（ZXing 解码 + 自带取景页，不依赖 Google Play 服务）：配对页「扫描电脑上的二维码」、电脑面板「扫码添加电脑」 |

## 模块（对应 iOS 共享层目录）

| 模块 | 包名 | 对应 iOS | 内容 |
|------|------|----------|------|
| `:core` | `com.ccpanes.core` | `Core/` + `Features/DesignKit` + 镜像 / 工作空间数据模型 | REST 客户端、模型、地址簿、多地址择优、配对、密钥库、局域网发现、镜像状态（`MirrorModel`）、`WorkspacesModel`、设计组件 |
| `:terminal` | `com.ccpanes.terminal` | `Terminal/` | 终端会话状态机、序号续传、WebSocket、终端视图、按键栏 |
| `:chat` | `com.ccpanes.chat` | `Chat/`（不含依赖 hub 的 tab 视图） | ACP 对话：客户端 / Socket、reducer、`ChatListModel`、对话页 |
| `:contacts` | `com.ccpanes.contacts` | `Contacts/`（同上） | Bot 通讯录：模型、服务、`ContactsModel`、Bot 详情 |
| `:local` | `com.ccpanes.local` | `Local/` | 手机本机会话（直连模型 API） |
| `:app` | `com.ccpanes.android` | `App/` + `CCPanesPhone/` + `Features/` + 各 tab 视图 | `AppModel`、`ConnectionHub`、`HomeRouter`、底部 tab 外壳、连接页、对话 / 通讯录 / 终端 / 工作区 / 搜索 / 设置 tab、定时任务 |

依赖方向：`app → {terminal, chat, contacts, local} → core`；`contacts`、`local` 另依赖 `chat`。
iOS 的 `ConnectionHub` 同时持有对话、通讯录、镜像的列表模型，所以它和所有需要 hub / `AppModel` / `HomeRouter` 的视图都放在 `:app`；
功能模块里的页面只接收自己需要的服务与模型作参数。

## 文件传输（docs/119，`/api/transfers*`）

- **电脑 → 手机**：前台每 15s（回前台立即）拉每台在线电脑的 `GET /api/transfers`，后台由 WorkManager 每 15 分钟兜底；
  未收过的文件流式下载（`.part` 缓存，断了按 `Range` 续传）→ 存到「下载/CC-Panes/<电脑名>/」（MediaStore，重名加 ` (1)`）
  → `POST …/ack` → 系统通知（Android 13+ 进传输页时申请通知权限，点按打开传输页）。410 记为「已过期」不再重试。
- **手机 → 电脑**：传输页右上角选文件（`OpenMultipleDocuments`），或其他应用「分享 → CC-Panes」（`ShareActivity`，
  文件或纯文字，纯文字存成 .txt）；`PUT /api/transfers/upload` 原始请求体流式上传，不整读进内存。
- **入口**：电脑面板 ▸ 传输（有新文件时显示「N 个新文件」）。电脑端版本太旧（404）时在传输页提示升级。
- 代码：`:core` 的 `Transfer.kt`（模型、规则、HTTP），`:app` 的 `transfer/`（`TransferEngine` 纯流程可单测、
  `TransferCenter` Android 外壳、`TransfersView`、`ShareActivity`）。

## 标签定时任务（docs/127，`/api/tab-schedules*`）

- 给某个终端 / 对话挂定时，和「电脑面板 ▸ 定时任务」（Automations，docs/95）是两回事。
- **入口**：终端页菜单、对话页「更多」、会话行长按菜单；有还会触发的定时时行上带小时钟，关闭会话 / 结束对话的确认框逐条列出
  （分屏只关一格时说明定时会继续，整个标签关掉才停）。
- 旧版电脑没有接口（404 且无契约 code）时入口全部隐藏；远程只读时可看不可改。
- 规则里的时间是电脑的本地时间；接口给的时刻是 UTC，按手机时区显示。
- 代码：`:app` 的 `tabschedules/`（`TabSchedulesModel` 挂在 `ComputerLink` 上，15 秒一刷）。文案集中在 `TabScheduleText`。

## 约定

- **状态模型**：iOS 的 `@Observable` 类对应 Kotlin 普通类 + Compose 快照状态（`var x by mutableStateOf(...)`），
  构造时传入 `CoroutineScope`；纯逻辑（reducer、排序、范围计算）写成不依赖 Android 的纯函数 / 数据类，便于 JVM 单测。
- **不依赖 Android 的代码不要 import `android.*`**：需要平台能力时在 `:core` 定义接口，由 Android 实现注入
  （如 `SecretStore`、`KeyValueStore`、`LanBrowser`），测试用内存实现。
- **命名与 iOS 对齐**：类型名、方法名尽量沿用 Swift 版（`AppModel`、`ConnectionHub`、`OutputSequencer`…），方便对照。
- **文案**：与 iOS 相同的中文文案，暂时写在代码里。
- **测试**：iOS `CCPanesTests/` 里对应的用例一并移植到各模块 `src/test/kotlin`（JUnit4 + kotlin-test）。

## 构建

```bash
export JAVA_HOME=$(/usr/libexec/java_home -v 21)
./gradlew :app:assembleDebug          # 调试包
./gradlew testDebugUnitTest           # 全部单测
./gradlew :core:testDebugUnitTest     # 单个模块
```

## 调试启动参数

与 iOS 的调试参数同名，作为 `MainActivity` 的 intent extras 传入（`--es 名 值`，布尔值写 `YES`）：

```bash
adb shell am start -n com.ccpanes.android/.MainActivity \
  --es directAddress http://127.0.0.1:18081 --es directOnly YES --es initialTab terminal
```

- 连接：`pairAddress` + `pairCode`、`directAddress`（逗号分隔多台）、`directOnly`、`connectMode`
- 落点：`initialTab`（`chat|contacts|terminal|workspace|search|settings|computers|localModels|automations`）、`searchQuery`、
  `openSession`、`openChat`、`openNewChat`、`openContact`、`contactDetail`、`launchSheet`、
  `workspaceOpen`（`history` 或工作空间名）
- 样例数据：`acpMock`、`mockMirror`、`mockContacts`、`localMock`（`openLocalChat`、`localAutoSend`、`localImportCode`）
- 终端：`mockTermCols`（配 `mockMirror`，模拟 N 列宽 PTY）、`mockTermResizeAfter`、`fitOnOpen`、`terminalFocus`
- 其他：`appearance`、`simulateOffline`、`layoutPicker`、`layoutPickerQuery`、`layoutPickerDetent`、`mirrorLayout`、
  `openTransfers`（`--ez openTransfers true`，打开传输页）

模拟器连本机电脑端：电脑端会拒绝 `10.0.2.2` 这个 Host，用 `adb reverse tcp:18081 tcp:18081` 后连 `http://127.0.0.1:18081`。
模拟器默认带实体键盘（`hw.keyboard=yes`），终端按键栏按设计不显示；要看按键栏把 AVD 的 `hw.keyboard` 设为 `no`。

## 与 iOS 的已知差异

- 只有手机形态；iPad 的桌面式工作台未移植。
- 终端用 `termlib`：没有鼠标上报（无「手势」键）；选区的复制按钮 / 放大镜位置会偏；重连时软键盘会收起再弹出。
- 行左滑操作改为长按菜单（关闭会话、删除电脑、删除本机对话、Bot 详情）。
- 底部 tab 栏不随滚动收起；状态条固定在 tab 栏上方。
- Bot 对话页内暂无「Bot 详情」入口（从通讯录列表长按进入）。
- WebSocket 心跳超时为 25 秒（iOS 10 秒）。
