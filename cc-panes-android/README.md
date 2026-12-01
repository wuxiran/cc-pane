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
