import Foundation

/// 演示电脑的样例数据：一台虚构的开发机，四个工作空间、三个布局、五个终端会话（Claude Code / Codex / shell）、
/// 一个 master + 两个 worker 的编排、「继续」列表与两条收藏。全部是编出来的通用内容，不含真实用户 / 主机 / 令牌。
///
/// 终端画面是打包进 App 的 ANSI 录屏（`Demo/Recordings/*.ansi`，`\e` 写法，见 `DemoRecording`）。
enum DemoCatalog {
    static let root = "/Users/demo/projects"
    static let geometry = TerminalGeometry(cols: 80, rows: 32)
    /// 输出流 epoch：每次启动换一个——录屏随 App 版本变，离线同步 / 画面缓存里的旧副本不能按序号续接。
    static let epoch = "demo-" + String(UInt32.random(in: 1...UInt32.max))

    static func path(_ project: String) -> String { "\(root)/\(project)" }

    // MARK: - 终端会话

    struct Session: Sendable {
        var id: String
        var tabId: String
        var title: String
        var project: String
        var workspace: String
        /// nil = 纯终端。
        var cliTool: String?
        var status: String
        var agoSeconds: Int
        var toolName: String? = nil
        /// 录屏资源名（`Demo/Recordings/<name>.ansi`）。
        var recording: String
        /// CLI 对话 id（「继续」列表 / 收藏用同一个）。
        var resumeId: String?
        var lastPrompt: String? = nil
    }

    static let sessions: [Session] = [
        Session(id: "d-api", tabId: "t-api", title: "api-server (Claude)", project: "api-server", workspace: "产品主线",
                cliTool: "claude", status: "idle", agoSeconds: 95, recording: "claude-api",
                resumeId: "3f9c1e2a-5b7d-4c8e-9a01-2d3e4f5a6b7c", lastPrompt: "超限返回 429，\n顺便补上测试"),
        Session(id: "d-web", tabId: "t-web", title: "web-dashboard (Codex)", project: "web-dashboard", workspace: "产品主线",
                cliTool: "codex", status: "toolRunning", agoSeconds: 2, toolName: "Bash", recording: "codex-web",
                resumeId: "0c1d2e3f-4a5b-4c6d-8e7f-90a1b2c3d4e5", lastPrompt: "图表改成按周汇总"),
        Session(id: "d-ios", tabId: "t-ios", title: "ios-app (Claude)", project: "ios-app", workspace: "产品主线",
                cliTool: "claude", status: "waitingInput", agoSeconds: 40, recording: "claude-permission",
                resumeId: "8a7b6c5d-4e3f-4a1b-9c8d-7e6f5a4b3c2d", lastPrompt: "倒计时结束后自动重试"),
        Session(id: "d-shell", tabId: "t-shell", title: "Terminal", project: "api-server", workspace: "基础设施",
                cliTool: nil, status: "idle", agoSeconds: 600, recording: "shell"),
        Session(id: "d-docs", tabId: "t-docs", title: "docs-site (Claude)", project: "docs-site", workspace: "基础设施",
                cliTool: "claude", status: "thinking", agoSeconds: 4, recording: "claude-docs",
                resumeId: "5e6f7a8b-9c0d-4e1f-a2b3-c4d5e6f7a8b9", lastPrompt: "迁移表格按端点分组"),
    ]

    static func session(_ id: String) -> Session? { sessions.first { $0.id == id } }

    // MARK: - Agent 对话（与 MockAcpService.demo 同 id）

    static let liveChatId = "demo-chat"
    static let doneChatId = "demo-chat-review"

    // MARK: - 工作空间

    static func workspaces() -> [[String: Any]] {
        func project(_ name: String) -> [String: Any] { ["id": "p-\(name)", "path": path(name)] }
        return [
            ["id": "w-main", "name": "产品主线", "pinned": true, "color": "blue", "sortOrder": 0,
             "projects": ["api-server", "web-dashboard", "ios-app"].map(project)],
            ["id": "w-infra", "name": "基础设施", "pinned": false, "color": "amber", "sortOrder": 1,
             "projects": ["docs-site", "deploy-scripts"].map(project)],
            ["id": "w-personal", "name": "个人", "pinned": false, "sortOrder": 2,
             "projects": ["notes", "playground"].map(project)],
        ]
    }

    // MARK: - 布局镜像（桌面 usePanesStore 同形）

    static func layoutSnapshot(now: Date) -> [String: Any] {
        func tab(_ id: String) -> [String: Any] {
            let s = session(id)!
            var tab: [String: Any] = ["id": s.tabId, "title": s.title, "contentType": "terminal",
                                      "projectPath": path(s.project), "sessionId": s.id, "workspaceName": s.workspace]
            if let cli = s.cliTool { tab["cliTool"] = cli }
            if let resume = s.resumeId { tab["resumeId"] = resume }
            return tab
        }
        func chatTab(_ chatId: String, _ title: String, _ project: String, engine: String) -> [String: Any] {
            ["id": chatId, "title": title, "contentType": "agent-chat", "projectPath": path(project),
             "agentEngineId": engine]
        }
        func panel(_ id: String, _ tabs: [[String: Any]]) -> [String: Any] {
            ["type": "panel", "id": id, "activeTabId": tabs.first?["id"] ?? "", "tabs": tabs]
        }
        func split(_ children: [[String: Any]], vertical: Bool = false, sizes: [Double]) -> [String: Any] {
            ["type": "split", "direction": vertical ? "vertical" : "horizontal", "sizes": sizes, "children": children]
        }
        let layouts: [[String: Any]] = [
            ["id": "L-dev", "name": "日常开发", "workspaceName": "产品主线",
             "rootPane": split([panel("p1", [tab("d-api")]),
                                split([panel("p2", [tab("d-web")]), panel("p3", [tab("d-ios")])],
                                      vertical: true, sizes: [50, 50])], sizes: [55, 45])],
            ["id": "L-agent", "name": "Agent 对话", "workspaceName": "产品主线",
             "rootPane": split([panel("p4", [chatTab(liveChatId, "Agent Chat", "ios-app", engine: "claude")]),
                                panel("p5", [chatTab(doneChatId, "测试复查", "ios-app", engine: "codex")])],
                               sizes: [50, 50])],
            ["id": "L-ops", "name": "运维与文档", "workspaceName": "基础设施",
             "rootPane": split([panel("p6", [tab("d-shell")]), panel("p7", [tab("d-docs")])], sizes: [50, 50])],
        ]
        return ["savedAt": iso(now.addingTimeInterval(-8)), "workspaceName": "产品主线", "source": "demo",
                "payload": ["currentLayoutId": "L-dev", "layouts": layouts]]
    }

    // MARK: - 「继续」/ 全部历史

    static func sessionIndex(now: Date) -> [SessionIndexEntry] {
        func ms(_ ago: TimeInterval) -> Int64 { Int64(now.addingTimeInterval(-ago).timeIntervalSince1970 * 1000) }
        return [
            SessionIndexEntry(sessionId: "8a7b6c5d-4e3f-4a1b-9c8d-7e6f5a4b3c2d", cliTool: "claude", cwd: path("ios-app"),
                              projectName: "ios-app", workspaceName: "产品主线", title: "429 时显示重试倒计时",
                              lastSummary: "倒计时组件写好了，等你确认要不要改 RetryBanner.swift", mtimeMs: ms(40)),
            SessionIndexEntry(sessionId: "3f9c1e2a-5b7d-4c8e-9a01-2d3e4f5a6b7c", cliTool: "claude", cwd: path("api-server"),
                              projectName: "api-server", workspaceName: "产品主线", title: "给订单接口加按用户限流",
                              lastSummary: "4 个测试全部通过，默认每分钟 60 次", mtimeMs: ms(95)),
            SessionIndexEntry(sessionId: "0c1d2e3f-4a5b-4c6d-8e7f-90a1b2c3d4e5", cliTool: "codex", cwd: path("web-dashboard"),
                              projectName: "web-dashboard", workspaceName: "产品主线", title: "订单页接入限流提示",
                              lastSummary: "正在跑 npm test", mtimeMs: ms(120)),
            SessionIndexEntry(sessionId: "5e6f7a8b-9c0d-4e1f-a2b3-c4d5e6f7a8b9", cliTool: "claude", cwd: path("docs-site"),
                              projectName: "docs-site", workspaceName: "基础设施", title: "整理 v2 API 迁移指南",
                              lastSummary: "迁移表格已按端点分组", mtimeMs: ms(3_600)),
            SessionIndexEntry(sessionId: "b1c2d3e4-f5a6-4b7c-8d9e-0f1a2b3c4d5e", cliTool: "claude", cwd: path("notes"),
                              projectName: "notes", workspaceName: "个人", firstPrompt: "把这周的待办按优先级整理一下",
                              lastSummary: "整理成三组：本周必须 / 有空再做 / 等别人", mtimeMs: ms(86_400 + 7_200)),
            SessionIndexEntry(sessionId: "c9d8e7f6-a5b4-4c3d-9e2f-1a0b9c8d7e6f", cliTool: "codex", cwd: path("api-server"),
                              projectName: "api-server", workspaceName: "产品主线", title: "数据库连接池调优",
                              lastSummary: "最大连接数从 10 调到 32，压测 P99 降到 48ms", mtimeMs: ms(3 * 86_400)),
        ]
    }

    /// 收藏（进入演示时写进本机收藏）。
    static let favoriteResumeIds = ["3f9c1e2a-5b7d-4c8e-9a01-2d3e4f5a6b7c", "b1c2d3e4-f5a6-4b7c-8d9e-0f1a2b3c4d5e"]

    // MARK: - 编排（master = api-server 那个 Claude，派了两个 worker）

    static func taskBindings(now: Date) -> [[String: Any]] {
        let envelope: [String: Any] = ["parentTabId": "t-api", "parentSessionId": "d-api",
                                       "parentTitle": "api-server (Claude)", "origin": "terminal"]
        func binding(_ id: String, _ title: String, session: String, tab: String?, status: String,
                     ago: TimeInterval) -> [String: Any] {
            var item: [String: Any] = ["id": id, "title": title, "role": "task", "sessionId": session, "status": status,
                                       "createdAt": iso(now.addingTimeInterval(-ago - 900)),
                                       "updatedAt": iso(now.addingTimeInterval(-ago)),
                                       "metadata": ["dispatchEnvelope": envelope]]
            if let tab { item["tabId"] = tab }
            return item
        }
        return [
            binding("b-ios", "ios-app：429 时显示重试倒计时", session: "d-ios", tab: "t-ios", status: "waiting", ago: 40),
            binding("b-web", "web-dashboard：订单页接入限流提示", session: "d-web", tab: "t-web", status: "running", ago: 2),
            binding("b-docs", "docs-site：补充限流说明", session: "d-finished", tab: nil, status: "completed", ago: 2_400),
        ]
    }

    // MARK: - 启动历史（活会话 ↔ 续接 id，「继续」据此直接打开在跑的终端）

    static func launchHistory(now: Date) -> [[String: Any]] {
        sessions.enumerated().map { index, s in
            var record: [String: Any] = ["id": index + 1, "projectName": s.project, "projectPath": path(s.project),
                                         "ptySessionId": s.id, "cliTool": s.cliTool ?? "none",
                                         "workspaceName": s.workspace,
                                         "launchedAt": iso(now.addingTimeInterval(-Double(s.agoSeconds) - 1_800))]
            if let resume = s.resumeId { record["resumeSessionId"] = resume }
            if s.cliTool == "claude" { record["launchProfileId"] = "p-default" }
            if s.cliTool == "codex" { record["launchProfileId"] = "p-codex" }
            return record
        }
    }

    /// 订阅额度（GET /api/session-cost/{id} 的 rateLimits）。
    static func quota(_ sessionId: String, now: Date) -> [String: Any]? {
        guard let tool = session(sessionId)?.cliTool, tool == "claude" || tool == "codex" else { return nil }
        let stamp = { (after: Double) in Int64(now.addingTimeInterval(after).timeIntervalSince1970 * 1000) }
        let (short, long) = tool == "claude" ? (78.0, 33.0) : (12.0, 41.0)
        return ["source": "demo", "planType": NSNull(), "limitReachedType": NSNull(), "observedAt": stamp(-120),
                "windows": [["slot": "primary", "usedPercent": short, "windowMinutes": 300, "resetsAt": stamp(7_800)],
                            ["slot": "secondary", "usedPercent": long, "windowMinutes": 10_080, "resetsAt": stamp(260_000)]]]
    }

    static func iso(_ date: Date) -> String { date.formatted(.iso8601) }
}

/// 内置 ANSI 录屏：文本里的 `\e` 写成两个字符（便于编辑），换行按 `\n` 写；加载时换成 ESC 与 CRLF。
enum DemoRecording {
    static func load(_ name: String, bundle: Bundle = .main) -> String {
        guard let url = bundle.url(forResource: name, withExtension: "ansi"),
              let raw = try? String(contentsOf: url, encoding: .utf8) else {
            return "\u{1B}[2m（演示录屏 \(name) 缺失）\u{1B}[0m\r\n$ "
        }
        return decode(raw)
    }

    /// `\e` → ESC，`\n` → CRLF；末尾一个换行去掉（文件按惯例以换行结尾，光标位置由录屏自己决定）。
    static func decode(_ raw: String) -> String {
        var text = raw.replacingOccurrences(of: "\r\n", with: "\n")
        if text.hasSuffix("\n") { text.removeLast() }
        return text.replacingOccurrences(of: "\\e", with: "\u{1B}").replacingOccurrences(of: "\n", with: "\r\n")
    }

    /// 去掉 ANSI 控制序列（卡片预览 `/output` 用）。
    static func plainLines(_ text: String) -> [String] {
        let stripped = text
            .replacingOccurrences(of: "\u{1B}\\[[0-9;?]*[ -/]*[@-~]", with: "", options: .regularExpression)
            .replacingOccurrences(of: "\u{1B}\\][^\u{07}]*\u{07}", with: "", options: .regularExpression)
            .replacingOccurrences(of: "\u{1B}", with: "")
        return stripped.replacingOccurrences(of: "\r\n", with: "\n").components(separatedBy: "\n")
            .map { line in
                // 退格 / 回车覆盖：只取最后一次回车之后的内容
                let tail = line.split(separator: "\r", omittingEmptySubsequences: false).last.map(String.init) ?? line
                return tail.replacingOccurrences(of: "\u{08}", with: "")
            }
    }
}
