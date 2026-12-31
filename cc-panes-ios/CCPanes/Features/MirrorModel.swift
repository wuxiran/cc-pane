import Foundation
import Observation

/// 「终端」tab：5s 轮询 layout-snapshot（新旧 profileId 择新）+ /api/sessions + /api/acp/chats，合成电脑布局镜像
/// （桌面布局里的 agent-chat 标签按 chatId join 活对话列表）。
/// 同时承担手机端启动/关闭会话（启动记录进「手机远程会话」组）。
@MainActor
@Observable
final class MirrorModel {
    private(set) var state = MirrorState()
    private(set) var loaded = false
    private(set) var error: String?
    /// sessionId → 最近一段有意义的输出（降噪后，见 `meaningfulPreview`）。卡片可见时按需刷新（节流）。
    private(set) var previews: [String: String] = [:]
    /// 每轮轮询 +1：可见卡片据此触发预览刷新。
    private(set) var tick = 0

    private let api: APIClient
    /// 对话活列表来源（与「对话」tab 同一个服务）；nil = 不 join 对话状态（卡片标「状态未知」）。
    private let chatService: (any AcpService)?
    private var localLaunches: [String: LocalLaunch] = [:]
    private var names: [String: LaunchRecord] = [:]
    private var previewFetchedAt: [String: Date] = [:]
    /// 调试：`-mockMirror YES` 用内置样例布局（无电脑 / 截图用），不访问镜像接口。
    private let mock: Bool
    /// 最近一轮拉取是否失败（连接健康度信号；已有画面时 `error` 不会被置上）。
    private(set) var lastRefreshFailed = false
    /// 最近一轮拉取的结果（区分网络错与其他失败，ConnectionHub 据此降级）。
    private(set) var lastOutcome: RefreshOutcome = .skipped
    /// 已查过 launch-history 的孤儿 id（查不到名字也不再反复拉）。
    private var namesLookedUp = Set<String>()
    /// 最近一轮 /api/sessions 的全部活会话（含镜像里不展示的无标签会话）。
    private(set) var running: [SessionInfo] = []
    /// 上一次 `launch` 是否没有新建、而是打开了这个对话已在跑的终端。
    private(set) var lastLaunchReusedExisting = false

    /// 这台电脑上全部活会话卡（镜像卡 + 藏起来的无标签会话）。判断对话是否还在跑用这份。
    var liveCards: [MirrorCard] { allLiveCards(state: state, running: running, names: names) }

    /// 这个对话可能还在跑时问用户：返回要打开的终端，nil = 仍然续接。
    @ObservationIgnored var askRunning: ([ResumePlan.Candidate]) async throws -> String? = { try await ResumeQuestion.ask($0) }

    /// 首页用的分组：连藏起来的活会话也在（见 `mirrorHomeGroups`）。
    var homeGroups: [MirrorGroup] { mirrorHomeGroups(state: state, liveCards: liveCards) }

    init(api: APIClient, chatService: (any AcpService)? = nil,
         mock: Bool = UserDefaults.standard.bool(forKey: "mockMirror")) {
        self.api = api
        self.chatService = chatService
        self.mock = mock
    }

    /// 页面存活期间轮询；任务取消即停。
    func poll() async {
        while !Task.isCancelled {
            await refresh()
            try? await Task.sleep(for: MirrorConfig.pollInterval)
        }
    }

    func refresh() async {
        defer { tick += 1 }
        if mock {
            running = MirrorFixture.sessions()
            state = buildMirrorState(snapshot: MirrorFixture.snapshot(), running: running,
                                     localLaunches: localLaunches, names: names, chats: MirrorFixture.chats(),
                                     now: .now)
            loaded = true
            lastOutcome = .ok
            return
        }
        let api = self.api
        async let snapshotResult = Self.fetchCurrentSnapshot(api)
        async let sessionsResult = Self.capture { try await api.sessions() }
        let chatService = self.chatService
        // 对话列表失败（旧版无 /api/acp、电脑端未运行）不影响终端镜像：对话卡标「状态未知」
        async let chatsResult = Self.capture { try await chatService?.chats() }
        let (snapshot, sessions, chats) = await (snapshotResult, sessionsResult, chatsResult)
        switch snapshot {
        case .success(let value):
            if let list = try? sessions.get() { running = list }
            state = buildMirrorState(snapshot: value, running: (try? sessions.get()) ?? [],
                                     localLaunches: localLaunches, names: names,
                                     chats: try? chats.get(), now: .now)
            error = nil
            lastRefreshFailed = false
            lastOutcome = .ok
        case .failure(let failure):
            lastRefreshFailed = true
            lastOutcome = .of(failure)
            // 已有数据时保留旧画面，只在首次加载失败时显示错误（同 Flutter）
            if !loaded || state.isEmpty { error = failure.localizedDescription }
        }
        loaded = true
        await refreshNamesIfNeeded()
    }

    /// 卡片可见时调用：取最近输出、降噪后作预览；同一会话 15s 内不重复拉。
    func loadPreview(for sessionId: String) async {
        if let last = previewFetchedAt[sessionId], Date.now.timeIntervalSince(last) < 15 { return }
        previewFetchedAt[sessionId] = .now
        let lines: [String]
        if mock {
            lines = MirrorFixture.output(sessionId)
        } else {
            guard let fetched = try? await api.sessionOutput(sessionId, lines: 24) else { return }
            lines = fetched
        }
        previews[sessionId] = meaningfulPreview(lines)
    }

    /// 手机在工作空间 / 项目里启动会话；成功返回 sessionId。
    /// 默认按手机竖屏的大致网格创建（终端页可「适配本机尺寸」）；iPad 传窗格网格。
    ///
    /// 续接（resumeId 非空）是**所有**入口（继续 / 工作空间会话 / 全部历史 / 收藏 / 启动 sheet 的最近启动 /
    /// iPad 侧栏）的唯一出口：先问电脑这个对话是不是已经有终端在跑（含没有桌面标签的），在跑就直接返回它，
    /// 不再续接一份；电脑端建会话时也会再兜一次底（`reusedExisting`）。
    func launch(_ request: LaunchRequest, tool: CliTool, resumeId: String? = nil,
                grid: TerminalGeometry = TerminalGeometry(cols: 60, rows: 40)) async throws -> String {
        lastLaunchReusedExisting = false
        let resume = resumeId.flatMap(nonEmpty)
        if let resume, tool != .none, let existing = await liveSession(forResume: resume, tool: tool) {
            lastLaunchReusedExisting = true
            await refresh()
            return existing
        }
        var profileId = request.launchProfileId
        if let resume, tool != .none {
            // 续接沿用原来那份配置：换了启动程序 / 账号可能找不到这段对话
            let plan = await resumePlan(resume, tool: tool, cwd: request.cwd, profileId: profileId)
            if !plan.maybeRunning.isEmpty, let open = try await askRunning(plan.maybeRunning) {
                lastLaunchReusedExisting = true
                await refresh()
                return open
            }
            profileId = plan.profileId
        }
        let created = try await api.createSession(projectPath: request.cwd, workspaceName: request.workspaceName,
                                                  workspacePath: request.workspacePath, cliTool: tool,
                                                  resumeId: resume, launchProfileId: profileId, cols: grid.cols, rows: grid.rows)
        let id = created.sessionId
        lastLaunchReusedExisting = created.reusedExisting
        if !created.reusedExisting {
            localLaunches[id] = LocalLaunch(sessionId: id, projectPath: request.cwd, workspaceName: request.workspaceName,
                                            cliTool: tool == .none ? nil : tool.rawValue, title: request.title)
        }
        await refresh()
        return id
    }

    /// 续接用的配置 + 可能就是这个对话的活终端。对话索引较大，两件事都不需要时不取。
    private func resumePlan(_ resumeId: String, tool: CliTool, cwd: String,
                            profileId: String?) async -> (profileId: String?, maybeRunning: [ResumePlan.Candidate]) {
        let cli = tool.rawValue
        async let liveNow = try? api.sessions()
        let history = (try? await api.launchHistory(limit: 500)) ?? []
        let alive = Set((await liveNow ?? running).filter { !$0.exited }.map(\.sessionId))
        var profile = profileId ?? ResumePlan.recordedProfile(of: resumeId, in: history)
        let unknown = !ResumePlan.unidentified(cli: cli, history: history, alive: alive).isEmpty
        guard profile == nil || unknown else { return (profile, []) }
        let index = (try? await api.sessionIndex()) ?? []
        if profile == nil {
            let existing = Set(((try? await api.launchProfiles()) ?? []).map(\.id))
            profile = ResumePlan.inferredProfile(of: resumeId, cli: cli, history: history, index: index, profiles: existing)
        }
        return (profile, ResumePlan.possiblyRunning(resumeId, cli: cli, cwd: cwd, history: history, index: index, alive: alive))
    }

    /// 这个对话此刻在电脑上跑着的终端。新版电脑端直接问（按启动记录 + 活会话判，含无标签的）；
    /// 旧版没有接口时退回本地：最新启动记录 + 全部活会话（不止镜像里展示的）。
    func liveSession(forResume resumeId: String, tool: CliTool) async -> String? {
        if mock { return nil }
        do {
            return try await api.liveSessionForResume(cliTool: tool, resumeId: resumeId)
        } catch {
            await refresh()
            let history = (try? await api.launchHistory(limit: 500)) ?? []
            return WorkspaceHome.liveCardsByResume(history: history, cards: liveCards)[resumeId]?.sessionId
        }
    }

    func kill(_ sessionId: String) async throws {
        defer { localLaunches[sessionId] = nil }
        try await api.killSession(sessionId)
        await refresh()
    }

    nonisolated private static func fetchCurrentSnapshot(_ api: APIClient) async -> Result<LayoutSnapshot?, any Error> {
        async let scoped = capture { try await api.layoutSnapshot(profileId: scopedLayoutProfileId) }
        async let legacy = capture { try await api.layoutSnapshot(profileId: legacyLayoutProfileId) }
        return await pickCurrentSnapshot(scoped: scoped, legacy: legacy)
    }

    /// 孤儿 / 无标签会话用 launch-history 起名（也带上它续接的对话 id）；只有出现未知的才拉。
    private func refreshNamesIfNeeded() async {
        let orphanIds = liveCards.filter { $0.orphanReason != nil }.map(\.sessionId)
        let unknown = orphanIds.filter { !namesLookedUp.contains($0) }
        guard !unknown.isEmpty, let records = try? await api.launchHistory(limit: 300) else { return }
        namesLookedUp.formUnion(unknown)
        for record in records {
            if let pty = record.ptySessionId, names[pty] == nil { names[pty] = record }
        }
        // 立即用新名字重算一次，避免等下一轮轮询
        if unknown.contains(where: { names[$0] != nil }) { await refresh() }
    }

    nonisolated private static func capture<T: Sendable>(_ body: @Sendable () async throws -> T) async -> Result<T, any Error> {
        do { return .success(try await body()) } catch { return .failure(error) }
    }
}
