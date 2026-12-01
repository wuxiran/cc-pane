package com.ccpanes.core

import java.time.Instant
import java.time.temporal.ChronoUnit
import kotlinx.serialization.builtins.ListSerializer

/**
 * mock 模式的内置样例：十个布局（含左右 / 上下嵌套分屏、按工作空间成组、一个空布局）、四种相位、真实形态的 TUI 输出。
 * 只用于离线截图 / UI 调试，不参与正常数据流。
 */
object MirrorFixture {
    private const val root = "/Users/dev/workspace"

    private fun iso(instant: Instant): String = instant.truncatedTo(ChronoUnit.SECONDS).toString()

    fun snapshot(now: Instant = Instant.now()): LayoutSnapshot = LayoutSnapshot(
        currentLayoutId = "L-main",
        layouts = listOf(
            LayoutEntry(
                id = "L-main", name = "cc-pane",
                rootPane = PaneNode.Split(
                    listOf(
                        panel("p1", tab("t1", "cc-pane (Claude)", "cc-pane", "s-wait", "claude")),
                        panel("p2", tab("t2", "cc-pane (Claude)", "cc-pane", "s-run", "claude")),
                        panel(
                            "p3",
                            tab("t3", "cc-pane-ios (Codex)", "cc-pane", "s-idle", "codex"),
                            LayoutTab(id = "b1", title = "飞书 - 登录", contentType = "browser", projectPath = ""),
                        ),
                    ),
                    horizontal = true, sizes = listOf(40.0, 30.0, 30.0),
                ),
                workspaceName = "cc-pane",
            ),
            // 桌面 ACP Agent Chat 标签：chatId = 标签 id。mock-live / mock-done 与对话 mock 服务同 id（可点开），
            // ac-new 停在选引擎页（不在活列表 → 「未运行」）。
            LayoutEntry(
                id = "L-agent", name = "agent 协作",
                rootPane = PaneNode.Split(
                    listOf(
                        panel("p19", chatTab("mock-live", "Agent Chat", "cc-pane", engine = "claude")),
                        PaneNode.Split(
                            listOf(
                                panel("p20", chatTab("mock-done", "检查 iOS 重连退避", "cc-panes-ios", engine = null)),
                                panel(
                                    "p21",
                                    chatTab("ac-new", "Agent Chat", "docs-site", engine = "gemini"),
                                    tab("t22", "docs-site (Claude)", "docs-site", "s-docs2", "claude"),
                                ),
                            ),
                            horizontal = false, sizes = listOf(50.0, 50.0),
                        ),
                    ),
                    horizontal = true, sizes = listOf(55.0, 45.0),
                ),
                workspaceName = "cc-pane",
            ),
            LayoutEntry(
                id = "L-api", name = "api-server",
                rootPane = PaneNode.Split(
                    listOf(
                        panel("p4", tab("t4", "api-server (Claude)", "api-server", "s-api", "claude")),
                        PaneNode.Split(
                            listOf(
                                panel("p5", tab("t5", "Terminal", "api-server", "s-shell", null)),
                                panel("p6", tab("t6", "web-console (Codex)", "web-console", "s-web", "codex")),
                            ),
                            horizontal = false, sizes = listOf(55.0, 45.0),
                        ),
                    ),
                    horizontal = true, sizes = listOf(50.0, 50.0),
                ),
                workspaceName = "infra",
            ),
            LayoutEntry(
                id = "L-docs", name = "发版 · release 0.13",
                rootPane = PaneNode.Split(
                    listOf(
                        panel("p7", tab("t7", "docs-site 发 release", "docs-site", "s-docs", "claude")),
                        panel("p8", tab("t8", "mobile-app (Claude)", "mobile-app", "s-exit", "claude")),
                    ),
                    horizontal = true, sizes = listOf(50.0, 50.0),
                ),
            ),
            LayoutEntry(
                id = "L-notes", name = "notes",
                rootPane = panel("p9", tab("t9", "notes (Claude)", "notes", "s-notes", "claude")),
            ),
            LayoutEntry(
                id = "L-ios", name = "ios 客户端",
                rootPane = PaneNode.Split(
                    listOf(
                        panel("p10", tab("t10", "cc-panes-ios (Claude)", "cc-panes-ios", "s-ios", "claude")),
                        panel("p11", tab("t11", "simctl", "cc-panes-ios", "s-sim", null)),
                    ),
                    horizontal = false, sizes = listOf(65.0, 35.0),
                ),
            ),
            LayoutEntry(
                id = "L-infra", name = "infra · k8s",
                rootPane = PaneNode.Split(
                    listOf(
                        panel("p12", tab("t12", "infra (Codex)", "infra", "s-k8s", "codex")),
                        panel("p13", tab("t13", "kubectl logs", "infra", "s-logs", null)),
                        panel("p14", tab("t14", "terraform (Claude)", "infra", "s-tf", "claude")),
                        panel("p15", tab("t15", "helm", "infra", "s-helm", null)),
                    ),
                    horizontal = true, sizes = listOf(25.0, 25.0, 25.0, 25.0),
                ),
                workspaceName = "infra",
            ),
            LayoutEntry(
                id = "L-review", name = "review #87 session-cost",
                rootPane = PaneNode.Split(
                    listOf(
                        panel("p16", tab("t16", "review (Codex)", "cc-pane", "s-review", "codex")),
                        panel("p17", tab("t17", "cc-pane (Claude)", "cc-pane", "s-fix", "claude")),
                    ),
                    horizontal = true, sizes = listOf(50.0, 50.0),
                ),
                workspaceName = "cc-pane",
            ),
            LayoutEntry(
                id = "L-scratch", name = "scratch",
                rootPane = panel("p18", tab("t18", "Terminal", "scratch", "s-scratch", null)),
            ),
            // 没有会话的布局：布局条上照样列出（标「无会话」），镜像组里没有它
            LayoutEntry(id = "L-empty", name = "草稿", rootPane = panel("p23")),
        ),
        savedAt = iso(now.minusSeconds(8)),
        workspaceName = "cc-pane",
        source = "mock",
    )

    fun sessions(now: Instant = Instant.now()): List<SessionInfo> {
        val stamp = now.toEpochMilli()
        fun info(id: String, status: String, ago: Long, tool: String? = null, exit: Long? = null) = SessionInfo(
            sessionId = id, status = status, lastOutputAt = stamp - ago * 1000, updatedAt = stamp - ago * 1000,
            exitCode = exit, currentToolName = tool,
        )
        return listOf(
            info("s-wait", "waitingInput", ago = 40),
            info("s-run", "toolRunning", ago = 2, tool = "Bash"),
            info("s-idle", "idle", ago = 600),
            info("s-api", "thinking", ago = 5),
            info("s-shell", "idle", ago = 3600),
            info("s-web", "waitingInput", ago = 90),
            info("s-docs", "active", ago = 12),
            info("s-exit", "exited", ago = 7200, exit = 0),
            info("s-notes", "idle", ago = 86_400),
            info("s-ios", "toolRunning", ago = 3, tool = "Edit"),
            info("s-sim", "idle", ago = 300),
            info("s-k8s", "waitingInput", ago = 20),
            info("s-logs", "active", ago = 1),
            info("s-tf", "thinking", ago = 8),
            info("s-helm", "idle", ago = 1800),
            info("s-review", "idle", ago = 240),
            info("s-fix", "waitingInput", ago = 15),
            info("s-scratch", "exited", ago = 5400, exit = 1),
            info("s-docs2", "idle", ago = 420),
        )
    }

    /** 样例对话活列表（`/api/acp/chats`）：与对话 mock 服务的同名对话一致；ac-new 故意不在列表里。 */
    fun chats(now: Instant = Instant.now()): List<AcpChatSummary> {
        val stamp = now.toEpochMilli()
        return listOf(
            AcpChatSummary(
                chatId = "mock-live", engineId = "claude", cwd = "$root/cc-pane",
                title = "给 OutputSequencer 补 reset 测试", acpSessionId = "acp-mock-live",
                status = "generating", lastSeq = 0, origin = "desktop", updatedAt = stamp - 20_000,
                pendingPermissions = 1,
            ),
            AcpChatSummary(
                chatId = "mock-done", engineId = "codex", cwd = "$root/cc-panes-ios",
                title = "检查 iOS 重连退避", acpSessionId = "acp-mock-done", status = "ready", lastSeq = 0,
                origin = "desktop", updatedAt = stamp - 600_000,
            ),
        )
    }

    fun output(sessionId: String): List<String> {
        val footer = listOf(
            "", "─".repeat(60), "❯", "─".repeat(60),
            "  ⏵⏵ bypass permissions on (shift+tab to cycle) · esc to interrupt",
        )
        return when (sessionId) {
            "s-wait" -> listOf(
                " Do you want to proceed?", " ❯ 1. Yes", "   2. No, and tell Claude what to do differently",
                " Enter to confirm · Esc to cancel",
            )
            "s-run" -> listOf(
                "⏺ Bash(xcodebuild -scheme CCPanes build)", "  ⎿  Running… (42s · timeout 10m)",
                "     (ctrl+b to run in background)", "", "✻ Compiling… (1m 12s · ↓ 2.1k tokens)",
            ) + footer
            "s-idle" -> listOf(
                "※ recap: 终端 tab 的布局切换已经完成，测试全绿。下一步等你确认截图后再合并。",
                "  (turn off recaps in /config)",
            ) + footer
            "s-api" -> listOf("⏺ Read(src/routes/sessions.rs)", "", "✻ Pondering… (18s · ↓ 640 tokens)") + footer
            "s-shell" -> listOf("$ cargo test -p api-server", "test result: ok. 128 passed; 0 failed; 0 ignored", "$")
            "s-web" -> listOf("Allow command `npm run build`?", "  [y] Yes  [n] No  [a] Always")
            "s-docs" -> listOf("⏺ 正在生成 CHANGELOG，汇总 0.13 的 42 个提交…", "", "✻ Writing… (2m 3s)") + footer
            "s-exit" -> listOf("Process exited with code 0")
            "s-ios" -> listOf("⏺ Update(CCPanes/Features/LayoutPickerSheet.swift)", "", "✻ Editing… (34s)") + footer
            "s-k8s", "w-engine" -> listOf(" Run `kubectl rollout restart deploy/api`?", " ❯ 1. Yes", "   2. No")
            "s-fix" -> listOf(" Do you want to make this edit to MirrorScope.swift?", " ❯ 1. Yes", "   2. No")
            "s-logs" -> listOf("api-7d9f 200 GET /api/sessions 3ms", "api-7d9f 200 GET /api/layout-snapshot 5ms")
            else -> footer
        }
    }

    /** 样例会话的整屏终端内容（mock 下终端页不连 WS，直接显示这一屏）；非样例会话返回 null。 */
    fun terminalScreen(sessionId: String): List<String>? {
        val known = sessions().map { it.sessionId } + listOf("w-engine", "w-shader", "w-ps", "w-wsl", "w-bash", "w-docs")
        if (sessionId !in known) return null
        val esc = "\u001B"
        val header = listOf(
            "$esc[38;5;208m╭───────────────────────────────────────────────╮$esc[0m",
            "$esc[38;5;208m│$esc[0m ✻ Welcome to Claude Code  ·  样例会话 $sessionId",
            "$esc[38;5;208m│$esc[0m   cwd: $root",
            "$esc[38;5;208m╰───────────────────────────────────────────────╯$esc[0m",
            "",
            "$esc[1m> 帮我检查一下 iPad 分栏布局$esc[0m",
            "",
            "⏺ Read(CCPanes/Features/iPad/IPadHomeView.swift)",
            "  ⎿  Read 212 lines",
            "",
        )
        return header + output(sessionId)
    }

    /** 额外的虚拟电脑（见 [extraComputers]）。 */
    data class ExtraComputer(val id: String, val name: String, val online: Boolean, val state: MirrorState)

    /** 额外的虚拟电脑（只在「终端」tab 的 mock 下追加，测多电脑密度）：一台在线 Windows、一台离线 NAS。 */
    fun extraComputers(now: Instant = Instant.now()): List<ExtraComputer> {
        val win = LayoutSnapshot(
            currentLayoutId = "W-game",
            layouts = listOf(
                LayoutEntry(
                    id = "W-game", name = "game-engine",
                    rootPane = PaneNode.Split(
                        listOf(
                            panel("w1", tab("wt1", "engine (Claude)", "game-engine", "w-engine", "claude")),
                            PaneNode.Split(
                                listOf(
                                    panel("w2", tab("wt2", "shaders (Codex)", "game-engine", "w-shader", "codex")),
                                    panel("w3", tab("wt3", "PowerShell", "game-engine", "w-ps", null)),
                                ),
                                horizontal = false, sizes = listOf(50.0, 50.0),
                            ),
                        ),
                        horizontal = true, sizes = listOf(60.0, 40.0),
                    ),
                ),
                LayoutEntry(
                    id = "W-wsl", name = "WSL · ubuntu",
                    rootPane = PaneNode.Split(
                        listOf(
                            panel("w4", tab("wt4", "wsl-codex (Codex)", "wsl", "w-wsl", "codex")),
                            panel("w5", tab("wt5", "bash", "wsl", "w-bash", null)),
                        ),
                        horizontal = true, sizes = listOf(50.0, 50.0),
                    ),
                ),
                LayoutEntry(
                    id = "W-docs", name = "docs",
                    rootPane = panel("w6", tab("wt6", "docs (Gemini)", "docs", "w-docs", "gemini")),
                ),
            ),
            savedAt = iso(now.minusSeconds(25)),
            workspaceName = "game",
            source = "mock",
        )
        val stamp = now.toEpochMilli()
        fun info(id: String, status: String, ago: Long) =
            SessionInfo(sessionId = id, status = status, lastOutputAt = stamp - ago * 1000, updatedAt = stamp - ago * 1000)
        val winSessions = listOf(
            info("w-engine", "waitingInput", ago = 30), info("w-shader", "toolRunning", ago = 2),
            info("w-ps", "idle", ago = 900), info("w-wsl", "thinking", ago = 6),
            info("w-bash", "idle", ago = 1200), info("w-docs", "idle", ago = 3600),
        )
        return listOf(
            ExtraComputer("mock-win", "Windows 工作站", true, buildMirrorState(win, winSessions, emptyMap(), now = now)),
            ExtraComputer("mock-nas", "build-nas", false, MirrorState()),
        )
    }

    /** 样例工作空间：项目路径与上面的布局一致，侧栏树能把会话挂到项目下。 */
    fun workspaces(): List<Workspace> {
        fun project(name: String) = """{"id":"p-$name","path":"$root/$name"}"""
        // extra：桌面字段（颜色 / 分组 / 排序），让分组头、颜色点、未分组节在样例里都出现
        fun workspace(id: String, name: String, pinned: Boolean, projects: List<String>, extra: String = "") =
            """{"id":"$id","name":"$name","pinned":$pinned$extra,"projects":[${projects.joinToString(",") { project(it) }}]}"""
        val json = listOf(
            workspace(
                "w-main", "cc-pane", true, listOf("cc-pane", "cc-panes-ios", "docs-site", "mobile-app"),
                extra = ""","color":"blue","providerId":"prov-1","sortOrder":0""",
            ),
            workspace(
                "w-infra", "infra", false, listOf("infra", "api-server", "web-console"),
                extra = ""","color":"amber","group":"后端","sortOrder":1""",
            ),
            workspace("w-personal", "personal", false, listOf("notes", "scratch"), extra = ""","sortOrder":2"""),
            workspace("w-empty", "sandbox", false, listOf("sandbox"), extra = ""","sortOrder":3"""),
        ).joinToString(",", prefix = "[", postfix = "]")
        return runCatching { CoreJson.decodeFromString(ListSerializer(Workspace.serializer()), json) }.getOrDefault(emptyList())
    }

    /** 工作区首页「继续 / 全部历史」的样例：今天两条、昨天一条、更早一条，分布在两个工作空间。 */
    fun sessionIndex(now: Instant = Instant.now()): List<SessionIndexEntry> {
        fun ms(agoSeconds: Long) = now.minusSeconds(agoSeconds).toEpochMilli()
        return listOf(
            SessionIndexEntry(
                "r-1", "claude", "$root/cc-pane", projectName = "cc-pane", workspaceName = "cc-pane",
                title = "检查 iPad 分栏布局", lastSummary = "三栏宽度已对齐，正在补窄屏下的折叠规则", mtimeMs = ms(120),
            ),
            SessionIndexEntry(
                "r-2", "codex", "$root/api-server", projectName = "api-server", workspaceName = "infra",
                title = "接口限流改造", lastSummary = "令牌桶实现完成，等确认默认配额", mtimeMs = ms(3600),
            ),
            SessionIndexEntry(
                "r-3", "claude", "$root/cc-panes-ios", projectName = "cc-panes-ios", workspaceName = "cc-pane",
                title = "终端字号下限", lastSummary = "到可读下限后改为横向滚动", mtimeMs = ms(86_400 + 600),
            ),
            SessionIndexEntry(
                "r-4", "claude", "$root/notes", projectName = "notes", workspaceName = "personal",
                firstPrompt = "整理一下上周的会议记录", mtimeMs = ms(86_400L * 4),
            ),
        )
    }

    private fun panel(id: String, vararg tabs: LayoutTab): PaneNode =
        PaneNode.Panel(id = id, activeTabId = tabs.firstOrNull()?.id, tabs = tabs.toList())

    private fun chatTab(id: String, title: String, project: String, engine: String?) = LayoutTab(
        id = id, title = title, contentType = "agent-chat", projectPath = "$root/$project", agentEngineId = engine,
    )

    private fun tab(id: String, title: String, project: String, sid: String, cli: String?) =
        LayoutTab(id = id, title = title, projectPath = "$root/$project", sessionId = sid, cliTool = cli)
}
