# CC-Panes 项目概述

> Claude Code 多实例分屏管理工具

## 项目简介

CC-Panes 是一个跨平台的 Claude Code 多实例分屏管理桌面应用，基于 Tauri 2 + React 19 构建，提供工作空间/项目/任务三层管理、内置终端（PTY）、本地文件历史、会话日志、Git 集成等功能。

## 技术栈

| 层次 | 技术 | 说明 |
|------|------|------|
| 桌面框架 | Tauri 2 | Rust 后端 + 系统 WebView |
| 前端框架 | React 19 + TypeScript | 函数组件 + Hooks |
| 状态管理 | Zustand 5 + Immer | 不可变更新 |
| UI 库 | shadcn/ui + Radix UI | 组件库 |
| 样式 | Tailwind CSS 4 | 原子化 CSS |
| 终端模拟 | xterm.js + portable-pty | 前端渲染 + 后端伪终端 |
| 数据存储 | SQLite (rusqlite) | 本地持久化 |
| 图标 | Lucide React | SVG 图标库 |
| 分屏 | Allotment | 可拖拽分屏布局 |
| 通知 | 自研 `web/components/ui/toast.tsx` | Toast 通知 |

## 项目结构

```
cc-panes/
├── src-tauri/                  # Tauri Rust 后端
│   ├── src/
│   │   ├── main.rs             # 应用入口
│   │   ├── lib.rs              # 库入口 (命令注册)
│   │   ├── commands/           # Tauri 命令层
│   │   ├── models/             # 数据模型
│   │   ├── repository/         # 数据访问层
│   │   └── services/           # 业务逻辑层
│   ├── Cargo.toml
│   └── tauri.conf.json
│
├── src/                        # React 前端
│   ├── App.tsx                 # 根组件
│   ├── main.tsx                # 入口
│   ├── components/             # 组件
│   │   ├── Sidebar.tsx         # 左侧工作空间/项目树
│   │   ├── panes/              # 分屏终端组件
│   │   ├── sidebar/            # 侧边栏子组件
│   │   ├── settings/           # 设置子组件
│   │   └── ui/                 # shadcn/ui 基础组件
│   ├── stores/                 # Zustand 状态管理
│   ├── services/               # 前端服务层
│   ├── hooks/                  # 自定义 Hooks
│   └── types/                  # TypeScript 类型定义
│
├── docs/                       # 正式设计文档与样例
├── .claude/                    # 项目内命令、agents 与 hooks
├── .cargo/config.toml          # Rust 构建输出配置
├── Cargo.toml                  # Workspace 配置
├── package.json
└── vite.config.ts
```

## 架构图

```
┌─────────────────────────────────────────────────────────────┐
│  React Frontend                                             │
│  ┌──────────┐ ┌──────────┐ ┌──────────┐ ┌───────────────┐  │
│  │ Sidebar  │ │ Panes    │ │ Panels   │ │ UI Components │  │
│  └────┬─────┘ └────┬─────┘ └────┬─────┘ └───────────────┘  │
│       │             │            │                           │
│  ┌────┴─────────────┴────────────┴────┐                     │
│  │  Services (invoke) + Stores        │                     │
│  └────────────────┬───────────────────┘                     │
├───────────────────┼─────────────────────────────────────────┤
│  Tauri IPC        │                                         │
├───────────────────┼─────────────────────────────────────────┤
│  Rust Backend     │                                         │
│  ┌────────────────┴───────────────────┐                     │
│  │  Commands → Services → Repository  │                     │
│  └────────────────┬───────────────────┘                     │
│  ┌────────────────┴───────────────────┐                     │
│  │  SQLite / 文件系统 / PTY           │                     │
│  └────────────────────────────────────┘                     │
└─────────────────────────────────────────────────────────────┘
```

## 概念模型（三层结构）

```
工作空间 (Workspace)                  # 多项目集合
├── 工作空间配置 / 别名               # 默认 provider、布局偏好等
├── 会话日志 (Journal)                # 工作空间级会话记录
└── 项目列表
    ├── 项目: frontend                # 前端 Git 仓库
    │   ├── 项目配置 / 别名
    │   ├── Local History             # 文件版本历史
    │   └── 任务列表
    │       ├── 任务: "组件开发"
    │       └── 任务: "样式调整"
    ├── 项目: backend
    │   └── ...
    └── 项目: shared-libs
        └── ...

层级关系：Workspace → Project → Task
共享规则：
- 同一项目下的任务共享 Local History、项目配置、Git 信息
- 工作空间级别设置默认配置，项目级可覆盖
- 会话日志按工作空间存储
```

## 实施阶段

| 阶段 | 名称 | 说明 | 状态 |
|------|------|------|------|
| 01 | [项目基础](./01-project-foundation.md) | 项目搭建、数据模型、工作空间/项目管理 | ✅ 已完成 |
| 02 | [跨平台兼容](./02-platform-adapter.md) | macOS 兼容性适配 | ✅ 已完成（三 crate 数十处 `target_os = "macos"` 分支；`release.yml` 出 macOS 包 + `backfill-macos-updater.yml`） |
| 03 | [TUI 界面](./03-tui-interface.md) | TUI 命令行版本 | 🗄️ 已归档 |
| 04 | [Provider 管理](./04-feature-enhancement.md) | 工作空间级 Provider 切换 | ✅ 已完成 |
| 05 | [Local History](./05-local-history.md) | 文件版本历史管理 | ✅ 已完成（0.13.13 起落 `<data_dir>/project-cache/<key>/history`，旧的 `.ccpanes/.cache/history` 只读兜底，见 docs/98） |
| 06 | [Skill 系统](./06-skill-system.md) | 应用内执行 Claude 任务 | ✅ 已完成（0.12.10 市场 + 项目/工作空间技能见 docs/97；工作空间有效集页见 docs/102） |
| 07 | [通知中心](./07-alert-system.md) | 集中通知转发（微信/邮件） | ✅ 已完成（形态改为 IM 外推桥：钉钉/企微/飞书/Slack/Telegram/webhook 出站，见 docs/88；邮件与微信个人号未做） |
| 08 | [文件浏览](./08-document-management.md) | 工作空间文件浏览 + Markdown 预览 | ✅ 已完成（`FileBrowserView` + 文件浏览标签 + `MarkdownPreview`） |
| 09 | [远程访问](./09-remote-access.md) | 移动端远程连接 | ✅ 已完成（`cc-panes-web` REST/WS + `cc-panes-mobile` Flutter Android/iOS + OpenHarmony 客户端） |
| 10 | [测试](./10-testing-release.md) | 单元测试、集成测试、CI/CD | ✅ 已完成（前端 4600+ 项、core 1400+ 项、`ci.yml` 全套；lineRatchet / noRawText / i18nParity / designTokens 纪律测试） |
| 11 | [GUI 基础](./11-tauri-gui-basic.md) | Tauri GUI 框架搭建 | ✅ 已完成 |
| 12 | [GUI 高级](./12-gui-advanced.md) | 高级 GUI 功能 | ✅ 已完成 |
| 13 | [打包发布](./13-packaging.md) | 跨平台打包、自动更新 | ✅ 大部分完成 |
| 103 | [ccpanes MCP 精简](./103-ccpanes-mcp-slimming.md) | 会话 `/mcp` core 48 工具 ~6.8k；全量挂 `/mcp-full`，管理台走 ctl + skill | ✅ 第一阶段已落地 |

## 已实现的核心功能

- [x] 工作空间/项目管理（创建、删除、别名、Provider 绑定）
- [x] 内置终端（PTY + xterm.js 多标签分屏）
- [x] Git 集成（分支、状态、pull/push/fetch/stash）
- [x] Git Worktree 管理
- [x] Claude 会话管理与清理
- [x] 启动历史记录
- [x] Skill/Hooks 工作流系统
- [x] 会话日志（工作空间级）
- [x] Local History（文件版本管理 + Diff + 标签 + 分支感知）
- [x] Provider 管理（多 API Provider 支持）
- [x] 设置面板（通用、终端、快捷键、截图、代理、Provider、MCP、通知、关于）
- [x] 系统托盘（后台运行）
- [x] 迷你模式（状态网格悬浮窗）
- [x] 全局快捷键系统
- [x] 截图功能
- [x] 标签页跨面板拖拽
- [x] 目录扫描导入
- [x] 主题切换（亮色/暗色）
- [x] 无边框模式
- [x] 侧边栏右键菜单
- [x] SQLite 数据持久化
- [x] Dev/Release 隔离（并行运行互不冲突）
- [x] 自动更新（tauri-plugin-updater）
- [x] GitHub Actions CI/Release

## 存储结构

```
~/.cc-panes/                         # Release 全局配置目录
~/.cc-panes-dev/                     # Dev 全局配置目录（结构相同）
├── config.toml                      # 全局配置
├── workspaces/                      # 工作空间目录
│   └── <workspace-name>/
│       ├── workspace.json           # 工作空间配置
│       └── .ccpanes/
│           └── journal/             # 会话日志
├── providers/                       # Provider 配置
│   └── providers.json
├── screenshots/                     # 截图存储
└── data.db                          # SQLite 数据库

<workspace.path>/.ccpanes/           # 工作空间级（注意：与上面 workspaces/<name>/ 是不同的一级）
├── projects.yaml                    # 项目清单（给 LLM 的上下文文件，按机器分段）
├── plans/                           # plan 归档
└── prompts/                         # 外置长 prompt / Codex 派工文件

<project-path>/.ccpanes/             # 项目级配置
├── config.toml                      # Local History 配置
├── history/                         # 本地文件历史（history.db + blobs/）
├── specs/                           # 内置 Spec
├── quick-commands.json              # 项目级快捷命令
├── cli-hooks.json                   # 项目级 CLI hooks
└── workflow.md                      # 工作流说明
```

## 开发命令

```bash
# 安装依赖
npm install

# 开发模式（使用 dev identifier，与 release 版隔离）
npm run tauri:dev

# 前端类型检查
npx tsc --noEmit

# Rust 检查
cargo check

# 构建 release 安装包
npm run tauri build
```
