<h1 align="center">
  <a href="https://github.com/wuxiran/cc-pane"><img src="../../src-tauri/icons/icon.png" alt="CC-Panes" width="64" valign="middle" /></a> CC-Panes
</h1>

<p align="center">
  <strong>面向并行 AI 编程的桌面控制中心。</strong><br />
  把 Claude Code、Codex、Gemini 等 CLI Agent 并排跑起来，按 master / worker 编排，<br />
  离开电脑也能在浏览器或手机上看着每个会话。
</p>

<p align="center">
  <a href="https://github.com/wuxiran/cc-pane/releases/latest"><img src="https://img.shields.io/github/v/release/wuxiran/cc-pane?display_name=tag&amp;sort=semver" alt="最新版本" /></a>
  <a href="https://github.com/wuxiran/cc-pane/releases"><img src="https://img.shields.io/github/downloads/wuxiran/cc-pane/total?label=downloads&amp;color=success" alt="下载量" /></a>
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/license-MIT-08C?style=flat" alt="MIT 协议" /></a>
  <img src="https://img.shields.io/badge/Windows%20%7C%20macOS%20%7C%20Linux-4493F8?style=flat" alt="支持 Windows、macOS 和 Linux" />
  <a href="https://github.com/wuxiran/cc-pane/stargazers"><img src="https://img.shields.io/github/stars/wuxiran/cc-pane?style=flat" alt="GitHub Star" /></a>
</p>

<p align="center">
  <sub><a href="../../README.md">English</a> | 简体中文 | <a href="README.ja.md">日本語</a> | <a href="README.ko.md">한국어</a> | <a href="README.es.md">Español</a> | <a href="README.fr.md">Français</a> | <a href="README.pt.md">Português</a></sub>
</p>

<h3 align="center">
  <a href="https://github.com/wuxiran/cc-pane/releases/latest"><ins>下载 CC-Panes</ins></a>
  &nbsp;·&nbsp;
  <a href="../assets/video/cc-panes-tour.mp4"><ins>观看 90 秒产品导览</ins></a>
</h3>

<p align="center">
  <img src="../assets/readme-recordings/readme-hero.gif" alt="Claude Code、Codex、Gemini CLI 在 CC-Panes 分屏中并排运行" width="960" />
</p>

<p align="center"><sub>画面录制自连接演示工作空间的 CC-Panes，Agent 输出为模拟内容。</sub></p>

## 为什么用 CC-Panes

- **一个窗口装下所有 Agent。** Claude Code、Codex、Gemini、Antigravity、Grok、Kimi、Cursor、OpenCode 等都是真终端，可开标签、可分屏。
- **并行但不乱。** 工作空间、项目和会话卡片一眼看清哪个在跑、哪个完成、哪个在等你。
- **内置编排。** master 会话通过自带的 `ccpanes` MCP 派发 worker；分阶段工作流可以在阶段之间等你审批。
- **配置共享。** 启动档把 CLI、凭证、模型、MCP、Skill、YOLO 打包在一起；一个资源库供所有 Agent 使用。
- **离开工位也能管。** 内置 Web 访问，另有原生 iPhone、iPad、Android 客户端，连的是同一批会话。
- **本地优先、开源。** 数据保存在 `~/.cc-panes`，MIT 协议。

## 核心功能

<table>
<tr>
<td width="50%" valign="middle">

### Agent 并排运行

在新标签页直接启动检测到的 CLI，横向或纵向分屏。会话是常驻守护进程里的真实 PTY，窗口刷新不会丢，之后还能恢复。

[终端与分屏 →](../guide/05-terminal-and-panes.md)

</td>
<td width="50%">
  <a href="../guide/05-terminal-and-panes.md"><img src="../assets/readme-recordings/terminal-splits.gif" alt="在三个分屏里分别启动 Claude Code、Codex、Gemini" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### master / worker 编排

master 会话通过 `ccpanes` MCP 把有边界的任务派给 worker。侧栏「任务」视图把 worker 折叠在派发它的 master 下，等你处理的会被提到前面；右侧编排面板跟踪每个任务的状态。分阶段工作流按顺序执行、并行子任务汇合后再进入下一阶段，也可以停下来等审批。

[编排指南 →](../guide/mcp-orchestration.md) · [分阶段工作流 →](../114-staged-workflow.md)

</td>
<td width="50%">
  <a href="../guide/mcp-orchestration.md"><img src="../assets/readme-recordings/agent-orchestration.gif" alt="任务视图：两个 worker 嵌套在 master 会话下" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### 启动档与供应商

启动档选择凭证（CLI 自己的登录 / OAuth 账号 / 中转），以及模型、推理强度、YOLO、MCP 和 Skill。密钥存进系统钥匙串；供应商可从 cc-switch 或 Magpie 导入。

[设置指南 →](../guide/10-settings.md)

</td>
<td width="50%">
  <a href="../guide/10-settings.md"><img src="../assets/readme-recordings/provider-profiles.gif" alt="编辑 Claude 启动档：MCP 投递方式、自定义 MCP 并保存" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### MCP Hub、Skill 与插件

共享 MCP 只注册一次，按启动档分配，可直连，也可经 **MCP Hub**：会话只挂一个 `ccpanes-hub` 入口，按需加载工具。Skill 可从本地文件夹或 Git 仓库安装，并以各 CLI 的原生方式挂载。UI 插件可以扩展桌面端。

[Skill →](../guide/18-skills.md) · [MCP Hub →](../113-mcp-hub.md) · [插件 →](../plugins.md)

</td>
<td width="50%">
  <a href="../guide/18-skills.md"><img src="../assets/readme-recordings/skills-and-mcp.gif" alt="共享 MCP 列表，以及从文件夹导入一组 Skill" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### 首页与恢复

首页列出检测到的 Agent 与版本、各工作空间的活跃会话和最近项目。点一下会话就能回去；新标签页还能恢复之前的 Claude / Codex 对话。

[恢复会话 →](../guide/14-resume.md)

</td>
<td width="50%">
  <a href="../guide/14-resume.md"><img src="../assets/readme-recordings/resume-remote.gif" alt="首页：检测到的 Agent 与活跃会话" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### 文件与编辑器

浏览项目、用 Monaco 编辑、Markdown 分栏预览，就在正在改这些文件的 Agent 旁边。

[文件与编辑器 →](../guide/06-files-and-editor.md)

</td>
<td width="50%">
  <a href="../guide/06-files-and-editor.md"><img src="../assets/readme-recordings/files-editor.gif" alt="资源管理器、Monaco 编辑器与 Markdown 预览" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Git 与审阅

按工作区或分支查看工作空间内所有仓库的 diff，在右侧栏看分支，管理 worktree。带标签的本地历史快照可以把 Agent 改过的文件恢复回去。

[Git 与 worktree →](../guide/07-git-worktree.md) · [本地历史 →](../guide/08-local-history.md)

</td>
<td width="50%">
  <a href="../guide/07-git-worktree.md"><img src="../assets/readme-recordings/git-history.gif" alt="审阅改动视图与 Git 面板" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Todo、记忆与搜索

项目 Todo（可从 GitHub Issue 导入）、计划、Spec 和共享记忆都放在会话旁边。`Ctrl+K` 搜索会话、工作空间、命令和设置。

[Todo、日志与记忆 →](../guide/09-todo-journal-memory.md)

</td>
<td width="50%">
  <a href="../guide/09-todo-journal-memory.md"><img src="../assets/readme-recordings/planning-surfaces.gif" alt="TodoList 焦点任务与 Ctrl+K 搜索面板" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### 主题与外观

十套深色 / 浅色配色主题，另有壁纸、系统材质和终端字体。

[设置指南 →](../guide/10-settings.md)

</td>
<td width="50%">
  <a href="../guide/10-settings.md"><img src="../assets/readme-recordings/background-settings.gif" alt="在设置中切换配色主题" width="100%" /></a>
</td>
</tr>
</table>

**还包括：** 显示哪个会话在等你的任务球与桌宠、基于 ACP 和 Codex App Server 的 Agent 对话、可从 Telegram 联系的 Bot、内置浏览器标签、WSL 与 SSH 运行时、给 Agent 用的 GitHub PR / CI 工具、worktree 初始化脚本、Agent 工作时防休眠，以及用量统计。

## 手机与远程访问

<p align="center">
  <img src="../assets/readme-recordings/mobile-companion.gif" alt="iPhone 演示模式：工作区列表、编排视图与 Agent 对话" width="900" />
</p>

手机和电脑共享同一批会话。原生 iPhone 客户端：

- **终端按手机宽度重排**，不改变桌面终端尺寸，并优先显示最新输出。
- **离线同步**，没网时也能阅读活跃会话（默认上限 1 GB）。
- **发送队列**：CLI 忙或手机离线时消息先排队，重新连上后再发。
- **通知**：会话完成或需要你时提醒；支持**语音输入**、**收藏对话**、图片与文件上传，以及编排视图。

连接方式：内置 Web 服务（任何浏览器里都是同一套界面）、局域网 Bonjour 发现与扫码配对、Tailscale（可选一键 Tailscale Serve，凭证只存系统钥匙串）。

| 客户端 | 状态 |
| --- | --- |
| 浏览器 | 内置。在 **设置 → 设备与访问** 开启；未允许局域网设备时只监听 `127.0.0.1`。 |
| iPhone / iPad | 原生 SwiftUI 客户端，源码在 [`cc-panes-ios/`](../../cc-panes-ios/README.md)，用 Xcode 构建；App Store 版本准备中。内置演示模式，不连电脑也能体验。 |
| Android | APK 在 [Releases 页面](https://github.com/wuxiran/cc-pane/releases/latest)；原生 Kotlin 客户端在 [`cc-panes-android/`](../../cc-panes-android/)。 |

[Web 与手机端指南 →](../guide/16-web-and-mobile.md) · [多设备设计 →](../111-multi-device.md)

<sub>手机画面为 App 内置演示模式的示例数据。</sub>

## 支持的 CLI

CC-Panes 能运行任何终端 CLI。一等适配器会在 CLI 支持的前提下提供以下集成。

| CLI | 命令 | MCP 注入 | 恢复会话 | YOLO | 编排 worker |
| --- | --- | :-: | :-: | :-: | :-: |
| Claude Code | `claude` | ✓ | ✓ | ✓ | ✓ |
| Codex CLI | `codex` | ✓ | ✓ | ✓ | ✓ |
| Gemini CLI | `gemini` | ✓ | | ✓ | |
| Antigravity | `agy` | ✓ | ✓ | ✓ | ✓ |
| Grok CLI | `grok` | ✓ | ✓ | ✓ | ✓ |
| Kimi CLI | `kimi` | ✓ | | ✓ | |
| Cursor CLI | `cursor-agent` | ✓ | ✓ | ✓ | ✓ |
| OpenCode | `opencode` | ✓ | ✓ | ✓ | ✓ |
| Pi / Oh My Pi | `pi` / `omp` | ✓ | ✓ | `omp` | `pi` |
| Jcode | `jcode` | ✓ | | | |
| Freehand | `freehand` | | ✓ | | |
| Kiro CLI、Muse Code、fx | `kiro-cli`、`muse`、`fx` | | | | |

Kiro CLI、Muse Code 和 fx 目前只有基础启动适配，尚未在真实安装上验证。其他 CLI 可以当普通终端使用。

## 快速开始

1. **[下载最新版本](https://github.com/wuxiran/cc-pane/releases/latest)**：macOS 用 `.dmg`，Windows 用 `-setup.exe` 或便携版 `.zip`，Linux 用 `.AppImage` 或 `.deb`。稳定版支持应用内更新。
2. 至少安装一个 CLI Agent 并照常登录；CC-Panes 直接用你现有的登录。
3. 打开 CC-Panes，创建工作空间、添加项目，在新标签页启动会话。
4. 分屏开第二个 Agent，或让 master 会话派发 worker。

第一次用？看[使用手册](../guide/README.md)，从[五步上手](../guide/04-getting-started-5-steps.md)开始。

## 架构

```mermaid
flowchart LR
  UI["React 界面<br/>(web/)"] --> Desktop["桌面端<br/>Tauri 2 (src-tauri)"]
  UI --> Web["cc-panes-web<br/>Web 服务与手机桥接"]
  Phone["iPhone / iPad / Android"] --> Web
  Desktop --> Core["cc-panes-core<br/>工作空间、启动档、MCP、任务"]
  Web --> Core
  Core --> Daemon["cc-panes-daemon<br/>常驻 PTY"]
  Core --> Adapters["cc-cli-adapters<br/>Claude、Codex、Gemini……"]
  Daemon --> CLIs["CLI Agent"]
  Adapters --> CLIs
  CLIs -. "ccpanes MCP" .-> Core
```

同一套 React 界面既跑在 Tauri 桌面端里，也跑在浏览器里。终端会话在独立的守护进程中，比窗口活得久。Agent 通过自带的 `ccpanes` MCP 和 `cc-panes-ctl` 回调 CC-Panes。

## 常见问题

<details>
<summary><strong>CC-Panes 会取代 Claude Code 或 Codex 吗？</strong></summary>

不会。它运行你已安装的 CLI，沿用它们自己的登录、配置和会话历史。CC-Panes 在外面加上布局、编排、共享 MCP / Skill 和远程访问。
</details>

<details>
<summary><strong>数据存在哪？会发到服务器吗？</strong></summary>

全部存在本地 `~/.cc-panes`（开发版是 `~/.cc-panes-dev`）。供应商密钥存在系统钥匙串。Web 服务默认只监听 `127.0.0.1`。**设置 → 隐私** 可以关闭 Agent 遥测、截图时隐藏账号信息，并在请求离开本机前脱敏密钥。
</details>

<details>
<summary><strong>能配合 WSL 或远程机器用吗？</strong></summary>

能。启动档可以指定本地、WSL 或 SSH 运行时；「设备」视图可以连接另一台电脑上的 CC-Panes；SSH 终端里的 `localhost` 端口可以转发到内置浏览器。见 [WSL 与 SSH](../guide/15-wsl-ssh.md)。
</details>

<details>
<summary><strong>iPhone App 怎么装？</strong></summary>

目前请用 Xcode 从 [`cc-panes-ios/`](../../cc-panes-ios/README.md) 构建；App Store 版本正在准备。通过局域网或 Tailscale 与电脑配对。
</details>

<details>
<summary><strong>更多问题</strong></summary>

见 [FAQ 附录](../guide/appendix-c-faq.md) 和 [数据与排障](../guide/appendix-a-data-and-troubleshooting.md)。
</details>

## 社区与支持

- **Issues：** [github.com/wuxiran/cc-pane/issues](https://github.com/wuxiran/cc-pane/issues)
- **Discussions：** [github.com/wuxiran/cc-pane/discussions](https://github.com/wuxiran/cc-pane/discussions)
- **微信：** 添加 `yemaofeng66`，备注 `CC-Panes 交流群` 或 `CC-Panes Bug 反馈`

<p>
  <img src="../assets/images/wechat-group-cc-pane.jpg" alt="CC-Panes 交流群" width="160" />
  <img src="../assets/images/wechat-bug-feedback.png" alt="CC-Panes Bug 反馈微信群" width="160" />
</p>

<sub>左：交流群 · 右：Bug 反馈群。群二维码会定期更新，若已失效请添加 `yemaofeng66`。</sub>

## 参与贡献

欢迎贡献。请先看 [CONTRIBUTING.md](../../CONTRIBUTING.md) 和[行为准则](../../CODE_OF_CONDUCT.md)。

```bash
git clone https://github.com/wuxiran/cc-pane.git
cd cc-pane
npm install
npm run tauri:dev
```

常用检查：

```bash
npx tsc --noEmit
npm run build
npm run test:run
cargo fmt --all -- --check
cargo check --workspace
cargo test --workspace
```

`npm run tauri:dev` 使用 `com.ccpanes.dev` 与 `~/.cc-panes-dev/`；发行版使用 `com.ccpanes.app` 与 `~/.cc-panes/`。

## 许可证

CC-Panes 使用 [MIT](../../LICENSE) 协议开源。

## 致谢

社区与支持: [Linux.do](https://linux.do) | [Sponsor relay hub](https://hub.nocannobb.com)

技术栈: [Claude Code](https://docs.anthropic.com/en/docs/claude-code) | [Tauri](https://tauri.app/) | [xterm.js](https://xtermjs.org/) | [portable-pty](https://github.com/wez/wezterm/tree/main/pty) | [Allotment](https://github.com/johnwalley/allotment) | [shadcn/ui](https://ui.shadcn.com/)
