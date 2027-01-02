import SwiftUI

struct TerminalScreen: View {
    let title: String
    /// iPad 多窗格用（默认值 = iPhone 原行为）：见 `TerminalHost.focusRequest` / `onTouch`。
    var focusRequest = 0
    /// 接住键盘后回报消费了哪个请求序号（iPad：清掉一次性请求）。
    var onFocusConsumed: ((Int) -> Void)?
    var onTouch: (() -> Void)?
    @State private var session: TerminalSession
    /// 阅读排版的数据端（只在该模式下接管 session 的输出）。
    @State private var reflow: ReflowBuffer
    /// 正在后台补更早的输出（顶部提示）。
    @State private var loadingHistory = false
    @State private var selecting: Int?
    /// 复制用的会话信息：镜像卡带来的 + 启动记录补齐的。
    @State private var share: SessionShareMeta
    @State private var toast: String?
    /// 先从离线副本建画面、再连电脑（离开页面时取消，免得离开后才连上）。
    @State private var attachTask: Task<Void, Never>?
    private let api: APIClient
    private let canWrite: Bool
    private let onReplaced: ((String) -> Void)?
    @State private var switchingProfile = false
    /// 「重启会话」：确认框 / 进行中 / 失败原因。
    @State private var confirmingRestart = false
    @State private var restarting = false
    @State private var restartProblem: String?
    /// 续接时客户端说没有这段对话：对话 id。
    @State private var missingConversation: String?
    @State private var resumingElsewhere = false
    /// 会话所在电脑（收藏用：收藏记住在哪台电脑上续接）。
    private let computerId: String
    @AppStorage(TerminalDisplayMode.key) private var modeRaw = TerminalDisplayMode.current.rawValue
    @Environment(\.scenePhase) private var scenePhase
    @Environment(HomeRouter.self) private var router: HomeRouter?
    /// 做完未读：页面在前台期间这个会话不会被标未读，进出都标已读。
    @Environment(SessionMarks.self) private var marks: SessionMarks?
    @Environment(ConnectionHub.self) private var hub: ConnectionHub?
    @State private var scheduling: TabScheduleTarget?

    init(sessionId: String, title: String, api: APIClient, canWrite: Bool, meta: SessionShareMeta? = nil,
         computerId: String = "",
         focusRequest: Int = 0, onFocusConsumed: ((Int) -> Void)? = nil, onTouch: (() -> Void)? = nil,
         onReplaced: ((String) -> Void)? = nil) {
        self.canWrite = canWrite
        self.onReplaced = onReplaced
        self.title = title
        self.api = api
        self.computerId = computerId
        _share = State(initialValue: meta ?? SessionShareMeta())
        // 同一会话复用缓存的画面：打开即显示，只补增量
        _reflow = State(initialValue: ReflowCache.shared.buffer(for: sessionId))
        self.focusRequest = focusRequest
        self.onFocusConsumed = onFocusConsumed
        #if DEBUG
        // 调试：`-terminalFocus YES` 进页即弹键盘（截图验证按键栏）
        if focusRequest == 0, UserDefaults.standard.bool(forKey: "terminalFocus") { self.focusRequest = 1 }
        #endif
        self.onTouch = onTouch
        _session = State(initialValue: TerminalSession(sessionId: sessionId, api: api, canWrite: canWrite))
    }

    /// 「CLI · 运行配置」。配置先看这个终端自己的启动记录，没有再按它续接的对话推断；普通 shell 没有这一行。
    private var runtimeLine: String? {
        guard let cli = nonEmpty(share.cliTool), cli != "none" else { return nil }
        var parts = [cliDisplayName(cli)]
        if let model = hub?.link(computerId)?.workspaces {
            let recorded = model.history.first { $0.ptySessionId == session.sessionId }
                .flatMap { nonEmpty($0.launchProfileId) }
                .flatMap { id in model.profiles.first { $0.id == id } }?.shortLabel(cli: cli)
            let inferred = nonEmpty(share.resumeId).flatMap {
                WorkspaceHome.environments(index: model.index, history: model.history, profiles: model.profiles)[$0]
            }
            if let environment = recorded ?? inferred { parts.append(environment) }
        }
        return parts.joined(separator: " · ")
    }

    var body: some View {
        VStack(spacing: 0) {
            statusBanner
            if let info = desktopInfo, SessionPhase(info) == .failed { errorNotice(info) }
            if missingConversation != nil { missingNotice }
            if mode == .reflow {
                ReflowTerminalView(session: session, buffer: reflow, api: api, cliTool: share.cliTool, selecting: $selecting, share: share)
            } else {
                TerminalHost(session: session, focusRequest: focusRequest,
                             onFocusConsumed: onFocusConsumed, onTouch: onTouch)
                    .ignoresSafeArea(.container, edges: .bottom)
            }
        }
        .background(Color.black)
        .navigationTitle(title)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar(.hidden, for: .tabBar)
        // 终端恒为黑底：导航栏也固定深色，浅色模式下不出现白条压黑屏
        .modifier(TerminalNavBarStyle())
        .toolbar {
            // 标题下面一行小字：用的 CLI 和运行配置（如 Claude · reclaude），一眼知道这个会话跑在哪个环境
            ToolbarItem(placement: .principal) {
                VStack(spacing: 1) {
                    Text(title).font(.headline).lineLimit(1)
                    if let runtime = runtimeLine {
                        Text(runtime).font(.caption2).foregroundStyle(.secondary).lineLimit(1)
                    }
                }
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("terminal-title")
            }
            ToolbarItem(placement: .topBarTrailing) {
                Menu {
                    Picker(selection: $modeRaw) {
                        ForEach(TerminalDisplayMode.allCases) { Text($0.label).tag($0.rawValue) }
                    } label: {
                        Label("显示方式", systemImage: "text.alignleft")
                    }
                    // 开：PTY 改成本机窗格网格（CLI 在本机原生排版，电脑端同会话随之变窄）；
                    // 电脑端重新聚焦该会话会按它的尺寸改回，此时自动关闭。关：不主动改回。
                    if mode == .terminal {
                        Toggle(isOn: Binding(get: { session.fitsLocal }, set: { session.setFitsLocal($0) })) {
                            Label("适配本机尺寸（电脑端会变窄）", systemImage: "arrow.up.left.and.arrow.down.right")
                        }
                        .disabled(!session.isInteractive)
                    }
                    if mode == .reflow {
                        Button("选择文本", systemImage: "selection.pin.in.out") {
                            selecting = max(0, reflow.lines.count - 40)
                        }
                    }
                    if canRestart {
                        Button("重启会话", systemImage: "arrow.clockwise.circle") { confirmingRestart = true }
                            .disabled(restarting)
                        Button("切换配置（账号 / 供应商）", systemImage: "arrow.left.arrow.right") { switchingProfile = true }
                    }
                    favoriteButton
                    reminderToggle
                    scheduleItem
                    copyMenu
                    if mode == .reflow {
                        Button("刷新画面", systemImage: "arrow.triangle.2.circlepath") {
                            reflow.scrollbackLimit = ReflowBuffer.scrollback
                            session.refreshScreen()
                        }
                        if session.history == .partial {
                            Button("加载更早的输出", systemImage: "arrow.up.to.line") {
                                reflow.scrollbackLimit = ReflowBuffer.expandedScrollback
                                session.loadAllHistory()
                            }
                        }
                    }
                    Button("重新连接", systemImage: "arrow.clockwise") { session.attach() }
                    OfflineSyncMenu(sessionId: session.sessionId)
                    if let g = session.ptyGeometry {
                        Text("PTY \(g.cols)×\(g.rows)\(session.fitsLocal ? " · 本机" : "")")
                    }
                } label: {
                    Image(systemName: "ellipsis.circle")
                }
            }
        }
        .sheet(isPresented: $switchingProfile) {
            SwitchProfileSheet(api: api, computerId: computerId, sessionId: session.sessionId) { next, _ in
                onReplaced?(next)
            }
        }
        .confirmationDialog("重启这个会话？", isPresented: $confirmingRestart, titleVisibility: .visible) {
            Button("重启并接着聊") { Task { await restart() } }
            Button("换一份配置…") { switchingProfile = true }
        } message: {
            Text(restartMessage)
        }
        .alert("没能重启", isPresented: Binding(get: { restartProblem != nil }, set: { if !$0 { restartProblem = nil } })) {
            Button("换一份配置") { switchingProfile = true }
            Button("好", role: .cancel) {}
        } message: {
            Text(restartProblem ?? "")
        }
        .task(id: session.phase) { await checkMissingConversation() }
        .sheet(isPresented: $resumingElsewhere) {
            ResumeElsewhereSheet {
                ((try? await api.launchProfiles()) ?? []).filter { $0.matches(share.cliTool ?? "claude") }
            } resume: { profile in
                try await resume(with: profile)
            }
        }
        .tabSchedulesSheet($scheduling, hub: hub)
        // 换显示方式 = 换输出接收端：新接收端已在创建时接上，重连一次让它从快照重建
        .onChange(of: modeRaw) { _, _ in session.attach() }
        // 镜像卡没带 CLI / 续接 id / 目录时按启动记录补（更早的对话、收藏、复制恢复命令用）。
        // 刚启动的 CLI 续接 id 由钩子稍后写进启动记录：还缺就隔几秒再查，最多查一分钟左右
        .task(id: session.sessionId) {
            for attempt in 0..<12 {
                guard share.needsLaunchRecord else { return }
                // 其他 CLI（shell 等）没有续接 id，不必反复查
                if attempt > 0, let cli = share.cliTool, cli != "claude", cli != "codex" { return }
                if attempt > 0 { try? await Task.sleep(for: .seconds(5)) }
                guard !Task.isCancelled else { return }
                if let record = try? await api.launchRecord(ptySessionId: session.sessionId) {
                    share = share.filled(from: record)
                }
            }
        }
        .overlay(alignment: .top) {
            if loadingHistory, mode == .reflow, toast == nil {
                Label("正在加载更早的输出…", systemImage: "clock.arrow.circlepath")
                    .font(.caption.weight(.medium))
                    .padding(.horizontal, 12)
                    .padding(.vertical, 6)
                    .background(.ultraThinMaterial, in: Capsule())
                    .padding(.top, 6)
                    .transition(.opacity)
            }
            if let toast {
                Text(toast)
                    .font(.footnote.weight(.medium))
                    .padding(.horizontal, 14)
                    .padding(.vertical, 8)
                    .background(.ultraThinMaterial, in: Capsule())
                    .padding(.top, 8)
                    .transition(.move(edge: .top).combined(with: .opacity))
            }
        }
        .onAppear {
            reflow.onRebasingChanged = { busy in withAnimation(.snappy) { loadingHistory = busy } }
            loadingHistory = reflow.isRebasing
            OfflineSync.shared.noteOpened(session.sessionId)
            // 离线同步：内存里没有画面而手机上有离线副本，先从副本建好，再只向电脑要增量
            let reflowMode = mode == .reflow
            attachTask?.cancel()
            attachTask = Task {
                if reflowMode { await OfflineSync.shared.prepare(session.sessionId, buffer: reflow) }
                guard !Task.isCancelled else { return }
                session.attach()
            }
            router?.immersive += 1
            marks?.beginViewing(session.sessionId)
            SessionNotifier.shared.setViewing(session.sessionId, true)
            // 在手机上打开过的会话 24 小时内自动关注（会话提醒「关注的会话」范围）
            SessionNotifier.shared.recordOpened(computerId: computerId, sessionId: session.sessionId)
        }
        .task {
            #if DEBUG
            // 调试：`-fitOnOpen YES` 连上后自动打开「适配本机尺寸」（无界面验证用）
            guard UserDefaults.standard.bool(forKey: "fitOnOpen") else { return }
            while !Task.isCancelled && !session.isInteractive { try? await Task.sleep(for: .milliseconds(200)) }
            guard !Task.isCancelled else { return }
            try? await Task.sleep(for: .milliseconds(500))
            guard !Task.isCancelled else { return }
            session.setFitsLocal(true)
            #endif
        }
        .onDisappear {
            attachTask?.cancel()
            attachTask = nil
            session.detach()
            OfflineSync.shared.noteClosed(session.sessionId)
            if let router { router.immersive = max(0, router.immersive - 1) }
            marks?.endViewing(session.sessionId)
            SessionNotifier.shared.setViewing(session.sessionId, false)
        }
        .onChange(of: scenePhase) { _, phase in
            switch phase {
            case .background: session.suspend()
            case .active: session.resume()
            default: break
            }
        }
    }

    /// 收藏这个对话（按 CLI 的对话 id 记，终端结束后也能从工作区首页「收藏」续接回来）。
    @ViewBuilder private var favoriteButton: some View {
        if let favorite = FavoriteConversation(meta: share, computerId: computerId, title: title) {
            let on = FavoriteStore.shared.contains(favorite.id)
            Button(on ? "取消收藏" : "收藏对话", systemImage: on ? "star.slash" : "star") {
                let added = FavoriteStore.shared.toggle(favorite)
                flash(added ? "已收藏，可在工作区首页「收藏」找到" : "已取消收藏")
            }
        } else {
            Button("收藏对话（还没拿到对话 id）", systemImage: "star") {}
                .disabled(true)
        }
    }

    /// 「提醒我」：这个会话做完 / 等输入 / 退出时是否提醒（覆盖「关注的会话」自动规则；电脑端推送同步）。
    @ViewBuilder private var reminderToggle: some View {
        if !computerId.isEmpty {
            let notifier = SessionNotifier.shared
            Toggle(isOn: Binding(get: {
                notifier.remindsMe(computerId: computerId, sessionId: session.sessionId, resumeId: share.resumeId)
            }, set: { on in
                notifier.setReminder(computerId: computerId, sessionId: session.sessionId, on)
                flash(on ? "这个会话有动静时会提醒你" : "这个会话不再提醒")
            })) {
                Label("提醒我", systemImage: "bell")
            }
            .disabled(!notifier.prefs.enabled)
        }
    }

    /// 「定时任务」：到点把一句话（shell 里是一条命令）发进这个终端。
    @ViewBuilder private var scheduleItem: some View {
        if let link = hub?.link(computerId), link.schedulesSupported {
            // 条数只按手上的 id 认（不读布局镜像，免得每轮刷新都重建打开着的菜单）；点开时再认准标签
            let known = TabScheduleTarget(computerId: computerId, tabId: nonEmpty(share.tabId),
                                          sessionId: session.sessionId, title: title, kind: .terminal)
            TabScheduleMenuItem(count: link.activeSchedules(known)) {
                scheduling = link.scheduleTarget(terminal: session.sessionId, title: title, meta: share)
            }
        }
    }

    /// 对应桌面终端右键「复制 ▸」+ 标签右键「复制 CCP ID」。拿不到的项不显示。
    @ViewBuilder private var copyMenu: some View {
        Menu {
            if mode == .reflow {
                Button("终端全部输出", systemImage: "text.alignleft") {
                    copy(reflow.lines.map(\.text.string).joined(separator: "\n"), "已复制全部输出")
                }
            }
            if let tab = share.tabId {
                Button("CCP ID", systemImage: "number") { copy(tab, "已复制 CCP ID：\(tab)") }
            }
            Button("会话 ID", systemImage: "number.square") {
                copy(session.sessionId, "已复制会话 ID：\(session.sessionId)")
            }
            if let command = SessionShare.resumeCommand(share) {
                Button("恢复命令", systemImage: "terminal") { copy(command, "已复制恢复命令") }
            }
            if let cwd = share.cwd {
                Button("工作目录", systemImage: "folder") { copy(cwd, "已复制工作目录") }
            }
            Button("会话信息（JSON）", systemImage: "curlybraces") {
                copy(SessionShare.infoJSON(share, ptySessionId: session.sessionId), "已复制会话信息")
            }
            if let link = SessionShare.deepLink(share) {
                Button("深度链接", systemImage: "link") { copy(link, "已复制深度链接") }
            }
        } label: {
            Label("复制", systemImage: "doc.on.doc")
        }
    }

    private func copy(_ text: String, _ message: String) {
        UIPasteboard.general.string = text
        flash(message)
    }

    private func flash(_ message: String) {
        withAnimation(.snappy) { toast = message }
        Task {
            try? await Task.sleep(for: .seconds(1.6))
            withAnimation(.snappy) { if toast == message { toast = nil } }
        }
    }

    /// 电脑端对这个会话的最新状态（镜像卡，几秒一刷）；不在镜像里为 nil。
    private var desktopInfo: SessionInfo? {
        hub?.link(computerId)?.mirror?.liveCards.first { $0.sessionId == session.sessionId }?.info
    }

    /// 能在手机上原位重开：可写、能换到新会话页、是 Claude 终端（与「切换配置」同一范围）。
    private var canRestart: Bool { canWrite && onReplaced != nil && share.cliTool == "claude" }

    /// 账号不可用时同一份配置多半还会失败：确认框里直接点明，引导去换配置。
    private var restartMessage: String {
        let base = "会用当前配置在电脑上原位重开，并续接原对话。"
        guard let reply = desktopInfo?.lastReply, ProfileSwitch.looksLikeAccountProblem(reply) else { return base }
        return base + "\n出错原因像是账号不可用，同一份配置多半还会失败，建议换一份配置。"
    }

    /// 这一轮以错误结束（电脑端 `error`：API 403 / 账号不可用、限流…）。CLI 停在输入框上，
    /// 需要人处理：把错误原文和恢复动作摆在最上面，不只藏在菜单里。
    private func errorNotice(_ info: SessionInfo) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Label("这一轮出错结束了，会话停在输入框上", systemImage: "exclamationmark.triangle.fill")
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(.red)
            if let reply = nonEmpty(info.lastReply) {
                Text(reply)
                    .font(.footnote.monospaced())
                    .foregroundStyle(.white.opacity(0.85))
                    .lineLimit(4)
                    .textSelection(.enabled)
                    .accessibilityIdentifier("session-error-detail")
            }
            if canRestart {
                HStack(spacing: 10) {
                    Button {
                        confirmingRestart = true
                    } label: {
                        if restarting {
                            ProgressView().controlSize(.small)
                        } else {
                            Label("重启会话", systemImage: "arrow.clockwise")
                        }
                    }
                    .buttonStyle(.borderedProminent)
                    .disabled(restarting)
                    .accessibilityIdentifier("session-error-restart")
                    Button("换配置重启") { switchingProfile = true }
                        .buttonStyle(.bordered)
                        .disabled(restarting)
                        .accessibilityIdentifier("session-error-switch-profile")
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(12)
        .background(Color.red.opacity(0.18))
    }

    private func restart() async {
        restarting = true
        defer { restarting = false }
        do {
            let next = try await ProfileSwitch.run(api, sessionId: session.sessionId, profileId: nil)
            onReplaced?(next)
        } catch {
            restartProblem = ProfileSwitch.message(error)
        }
    }

    private var missingNotice: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("这个客户端里没有这段对话，所以没续上。对话多半是用另一份配置（账号 / 客户端）开的，记录还在电脑上。")
                .font(.subheadline)
                .foregroundStyle(.white)
            if canWrite {
                Button("换个配置续接") { resumingElsewhere = true }
                    .buttonStyle(.borderedProminent)
                    .accessibilityIdentifier("resume-elsewhere")
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(12)
        .background(Color(white: 0.12))
    }

    /// 异常退出时看一眼最后的输出，是不是 CLI 找不到要续接的对话。
    private func checkMissingConversation() async {
        guard case .exited(let code) = session.phase, code != 0 else {
            missingConversation = nil
            return
        }
        var found = mode == .reflow ? ResumePlan.missingConversation(in: reflow.screenText()) : nil
        if found == nil, let lines = try? await api.sessionOutput(session.sessionId, lines: 24) {
            found = ResumePlan.missingConversation(in: lines)
        }
        guard !Task.isCancelled else { return }
        missingConversation = found
    }

    private func resume(with profile: LaunchProfileOption) async throws {
        guard let mirror = hub?.link(computerId)?.mirror else { throw SessionResumeError("这台电脑现在不在线。") }
        guard let id = nonEmpty(missingConversation) ?? nonEmpty(share.resumeId),
              let cwd = nonEmpty(share.cwd) ?? nonEmpty(share.projectPath) else {
            throw SessionResumeError("没拿到这个对话的目录或 id，请从「会话」里重新续接。")
        }
        var request = LaunchRequest(cwd: cwd, workspaceName: share.workspaceName, title: title)
        request.launchProfileId = profile.id
        let next = try await mirror.launch(request, tool: share.cliTool.flatMap(CliTool.init(rawValue:)) ?? .claude, resumeId: id)
        if let onReplaced {
            onReplaced(next)
        } else {
            router?.open(.terminal(TerminalRoute(sessionId: next, title: title, computerId: computerId)))
        }
    }

    private var mode: TerminalDisplayMode { TerminalDisplayMode(rawValue: modeRaw) ?? .current }

    @ViewBuilder private var statusBanner: some View {
        switch session.phase {
        case .connected where !session.canWrite:
            banner("只读模式：电脑端未允许远程写入", color: .orange)
        case .connected:
            EmptyView()
        case .connecting:
            banner("连接中…", color: .gray)
        case .reconnecting where session.waitingForNetwork:
            banner("网络不可用 · 恢复后自动重连", color: .orange)
        case .reconnecting:
            banner("连接中断，正在重试…", color: .orange)
        case .suspended:
            banner("已暂停（后台）", color: .gray)
        case .exited(let code):
            banner("会话已退出\(code.map { "（\($0)）" } ?? "")", color: .secondary)
        case .failed(let message):
            banner(message, color: .red)
        }
    }

    private func banner(_ text: String, color: Color) -> some View {
        Text(text)
            .font(.footnote)
            .frame(maxWidth: .infinity)
            .padding(.vertical, 4)
            .background(color.opacity(0.25))
            .foregroundStyle(.white)
    }
}

/// 终端页导航栏固定深色（iPad 工作台里每个分屏各有自己的导航栏，同样固定深色）。
private struct TerminalNavBarStyle: ViewModifier {
    func body(content: Content) -> some View {
        content
            .toolbarBackground(Color.black, for: .navigationBar)
            .toolbarBackground(.visible, for: .navigationBar)
            .toolbarColorScheme(.dark, for: .navigationBar)
    }
}
