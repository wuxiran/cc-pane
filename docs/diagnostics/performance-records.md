# 性能记录：卡顿与内存增长排障

正式版和开发版各自在自己的日志目录保存记录。桌面启动后自动运行，无需开启
DevTools。在 **设置 → 关于 → 性能记录** 可打开目录或“标记当前卡顿”。

Windows 正式版默认路径：
`%LOCALAPPDATA%\com.ccpanes.app\logs\performance\`

## 保存规则

- 后端独立线程每 15 秒采样；页面不响应时，进程资源和旧页面采样的年龄仍会写入。
- `performance.jsonl` 为当前文件；`.1` 至 `.7` 为旧文件。单文件最多 8 MiB，
  合计最多 64 MiB，自动覆盖最旧文件。实际覆盖多少天取决于终端数量和事件量。
- 每次启动生成 bootId；记录包含版本、平台、PID、Unix 毫秒时间戳。
  比较内存趋势时必须按 bootId + PID 分组，不能把重启后的下降当成自动回收。
- 每行一个 JSON 对象。进程命令行、终端正文、键盘输入、提示词、凭据不进入记录。
- 事件队列最多 128 条；写入失败显示在设置中，队列溢出会累计 droppedEvents。
  正常退出写入 stop；强制结束或崩溃可能没有 stop，末行也可能不完整。

## 字段与判读

| 字段 | 含义 |
| --- | --- |
| processes | 主程序、当前窗口族的 WebView、daemon 的数值资源。最多 32 个进程 |
| privateBytes / residentBytes | Windows 私有内存 / 驻留工作集；其他平台 privateBytes 可能为 null |
| cpuPercent | 单核为 100%，多核进程可以超过 100%；首次采样可能为 null |
| frontendAgeMs | 上一次页面报告距今多久。显著增长表示页面没有按时上报，需要结合可见性判断 |
| failedTerminalSources | 当前采样失败的终端视图数；一个视图失败不会阻止其他视图上报 |
| heapUsedBytes | 主窗口 JS 堆近似占用；浏览器不支持时为 null，不等同整个 renderer 内存 |
| timerLagMs / longTaskMaxMs | 定时器延迟 / 主线程长任务；支持情况见 longTaskSupported |
| queuedChars / inFlightChars / hiddenChars | 等待 xterm、已交给 xterm 未完成、隐藏缓冲的 UTF-16 字符数，不能当 UTF-8 字节数 |
| receivedChars / writeCalls | 本终端视图生命周期累计写入字符数和调用数 |
| resyncCount / resyncChars | 累计全量重放次数和字符量。前端最多保留 128 个会话的计数，淘汰后归零 |
| oldestWaitMs / callbackMaxMs | 当前队列最老等待时间 / 视图生命周期内最长写入完成等待时间 |
| renderer / contextLosses | 实际 DOM/WebGL 渲染器与上下文丢失次数 |
| bridge / event | 连接模式、重试计数，以及 polling、websocket、resync、manualMarker 时间点 |
| sampleDurationMs | 后端采样自身耗时，便于判断记录器开销 |

页面明细最多 32 个视图，优先保留积压最大的视图；terminalCount 是当前有 xterm
实例、能采样的视图总数，不包括已经休眠销毁的实例。
同一 PTY 的镜像视图会有重复 sessionId。页面指标只覆盖主窗口，原生进程指标
同时覆盖它的 WebView 子进程。日志不包含堆对象，因此只能定位增长发生在哪个
进程、是否伴随积压/重放；具体对象泄漏仍需后续堆快照。

隐藏视图的 resyncActive=true 也可能表示等待可见后再恢复；应结合 visible 和
resyncCount 的增量判断，不应单凭这个标志认定后台一直在重放。

## 0.12.13 补充指标

- `focused`：本次前端采样是否持有焦点。与 `visibility`、`frontendAgeMs` 一起判断后台节流，不能将过期采样直接当作整段卡死。
- `requestedRenderer` / `rendererReason`：请求的渲染模式与控制器决策；同时核对实际 `renderer`、`contextLosses`。
- `intervalCallbackMaxMs`：本次采样周期内最长写入等待；`callbackMaxMs` 仍是视图生命周期峰值。
- `checkpointResult` 与 accepted/rejected/skipped 计数：区分无锚点、在途、去抖、身份拒收与成功，结果不包含画面正文。
- `recoveryReason` / `recoveryDurationMs`：最近一次 resync 处理入口及总耗时。共享恢复入口的 `daemon-desync` 也可能由隐藏积压溢出调用，不能只凭该字符串判定网络故障。

桌面 IPC 的 `checkpointEpoch` 现为十进制字符串（含嵌套 checkpoint）。前端只保存和回传身份，Rust 转回精确 `u64` 后继续使用原 daemon 数值协议；不要求现有 daemon 为此重启。

调试器连接本身可能影响私有内存。对长期增长下结论前，除 JS 堆外还要比较无调试客户端时的进程曲线。`smoke-v13-desktop.mjs` 支持 `CCPANES_SOAK_DETACH=1`：准备场景后断开 CDP，直接读取后台性能文件，观察结束再连接清理测试视图。

## 界面卡死现场（hangs 文件夹）

页面可见时每 2 秒报一次心跳。连续 8 秒没有心跳就判定为卡死，由独立线程立刻写入
`performance/hangs/`，不依赖页面或主线程：

- `hang-<毫秒>.json`：版本、平台、进程资源、页面最后一次上报的状态。`stalledMs` 是写入时
  已经停了多久；恢复后补上 `recoveredAfterMs`（总时长）。一直是 null 表示没恢复就退出了。
- `hang-<毫秒>-app-<pid>.txt` / `-renderer-<pid>.txt`：仅 macOS，用系统自带的 `sample` 采 2 秒
  调用栈，包括主程序和最忙的 2 个页面进程。调用栈稍晚几秒写完，过早强制退出时可能缺失。

判读：renderer 约 100% CPU 是页面死循环或长任务；renderer 空闲而主程序的 main-thread 停在
锁或系统调用上，是主程序卡住。页面里 JIT 编译的 JS 只显示为 `???`，看不到函数名，
要结合它上下的 WebCore / JSC 帧判断。

页面隐藏时不判定；电脑睡眠不算卡死。只保留最近 10 次，60 秒内反复卡死只采一次。
性能日志里同时有 `uiHang` / `uiHangRecovered` 事件。同样不含终端正文和输入。

## 下次出现问题

1. 点击“标记当前卡顿”，或记下本地时间；卡死时不要为了打开设置反复操作。
2. 保留 performance 目录所有 JSONL 文件，并一起保留同级应用日志。
   如果整个程序闪退，同时保留 `%USERPROFILE%\.cc-panes\crash.log`（开发版为
   `.cc-panes-dev`），按发生时间核对 Windows 应用程序事件；panic 与资源耗尽
   需要分别取证。已知案例见 [Grok 全屏恢复与对话闪退](https://github.com/wuxiran/cc-pane/blob/main/docs/bugs/grok-fullscreen-recovery-and-transcript-crash.md)。
3. 运行摘要工具，快速查看各进程内存首值/末值/峰值、CPU、积压和事件计数：

```powershell
node scripts/summarize-performance.mjs --dir "$env:LOCALAPPDATA\com.ccpanes.app\logs\performance"
```

工具逐行读取，容忍崩溃留下的不完整行，不把整个日志载入内存。分析时先核对
bootId、版本和时间，再区分：进程私有内存增长、JS 堆增长、终端写队列增长，
或连接退化后重放量增长。短时峰值和重启后的下降都不足以单独证明内存泄漏。

## 本机交付验证（2026-09-07）

- Windows TypeScript 检查、46 项相关 Vitest、4 项记录器 Rust 测试通过。
  资源服务测试 10 项通过，原有 1 项现场枚举预算测试保持 ignored。
- Clippy `-p cc-panes --lib -- -D warnings`、前端构建与 Tauri release 构建通过。
  前端构建仍有 CSS 和分块警告；本机新页面已正常启动并持续上报。
- 摘要工具 Node 测试通过；已对实际日志运行摘要，无损坏行。
- 已更新 Windows 正式主程序，PID 176624；daemon PID 158588 保持运行，
  更新前 14 个会话全部保留。程序文件 SHA-256：
  `00F20913BD7179BE3BB4D064247900344C2BC649D880EBDB36B9E28C7D3C8DB1`。
- 实际记录包含原生进程资源、页面 JS 堆、10 个终端视图和连接事件；
  采样失败数为 0，最近后端采样耗时 51/56/55 ms。未开启远程调试端口。
- 备份程序：
  `C:\Users\wuxiran\AppData\Local\cc-panes\backups\cc-panes-before-diagnostics-20260907-040237.exe`。

## WSL 终端停更的后端诊断

Codex 的 OSC 0/2 标题可能以中文或 Unicode 省略号结束。标题扫描器必须从
标题正文的起点计算后续偏移；少算 `0;`/`2;` 两字节会落入 UTF-8 字符内部，
触发读线程 panic，表现为 CLI 仍活着、输入仍可写入，但终端画面不再更新。
`readerAlive`、`readerPanicked`、`readerPhase` 和 `readerPhaseAgeMs` 可区分
线程退出和处理阻塞。daemon 日志会记录 panic 的代码位置，不记录 panic 载荷。

Codex 上下文统计会读取 WSL 的 UNC 路径。该查询、历史用量查询和输入计数写入
现在均在阻塞工作线程执行，避免一次慢文件查询或数据库等待堵住窗口的 IPC
命令处理。若 daemon HTTP 很快，而桌面 IPC 与 `frontendAgeMs` 同时显著变慢，
需要沿这类同步命令检查，不能只调整 xterm 渲染器。

页面仍能操作而终端不更新时，可在开发版控制台调用
`await window.__ccPanes.terminalDiagnostics(sessionId)`。其中 `backendFlow`
现在经 daemon 的鉴权只读接口 `/api/sessions/{id}/output-flow` 返回真实会话水位，
不再因桌面进程没有本地 PTY 而始终为 null。旧 daemon 不支持时仍返回 null。

- `readerBlockedMs` 只表示正在等待读取，长时间空闲也会很大，不能单凭它判定死锁。
- `parked` 与 `inFlightBytes` 用于区分输出流控暂停；读调用返回后会清除读取等待标记。
- Windows 恢复探测仅在用户输入超过 5 秒仍无输出时触发，同一次停滞最多尝试一次。
  终端协议回复及焦点报告不触发探测；失败也不会形成重复 resize 循环。
- `conptyKickCount` 表示成功完成尺寸恢复操作的次数，并不证明 CLI 任务已经恢复。
  仍需确认后续输出序号增长，或用户输入得到响应。
- daemon `/api/daemon/status` 的 `binarySha256` 在进程启动时记录。桌面用它与
  配套二进制内容比较；有存活会话或其他桌面客户端时继续推迟换代。
  daemon 的 crate `version` 不等于桌面应用版本，文件 mtime 也不能与进程启动时间比较新旧。
