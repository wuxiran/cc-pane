import SwiftUI

/// 对话页（对齐桌面 Agent Chat 标签）：顶部紧凑会话栏（导航栏内：引擎 · 工作目录 · 状态；右侧工具卡折叠 / 更多）、
/// 阅读列（用户气泡 / 助手正文 / 思考 / 工具卡）、底部停靠卡 + 输入区。切后台断开、回前台按最后 seq 续传。
struct ChatScreen: View {
    let route: ChatRoute
    /// 电脑端布局里有这个 chatId 的 Agent 标签（镜像卡）。404 时据此判断是「还没开始」还是「真的不在了」。
    var desktopTabExists = false
    @State private var session: AcpChatSession
    @State private var composer: ComposerText
    @State private var follow = ScrollFollow()
    @State private var confirmStop = false
    @State private var width: CGFloat = 0
    @State private var toolFold = ChatToolFold()
    @State private var moreOpen = false
    @Environment(\.scenePhase) private var scenePhase
    @Environment(HomeRouter.self) private var router: HomeRouter?
    @Environment(\.deckOpener) private var opener
    @Environment(ConnectionHub.self) private var hub: ConnectionHub?
    @State private var scheduling: TabScheduleTarget?
    @Environment(SessionMarks.self) private var marks: SessionMarks?

    init(route: ChatRoute, service: any AcpService, canWrite: Bool, desktopTabExists: Bool = false) {
        self.route = route
        self.desktopTabExists = desktopTabExists
        let key = ComposerDraftStore.chatKey(computerId: route.computerId, chatId: route.chatId)
        draftKey = key
        _composer = State(initialValue: ComposerText(ComposerDraftStore.shared.draft(key).text))
        _session = State(initialValue: AcpChatSession(chatId: route.chatId, service: service, canWrite: canWrite,
                                                      cache: .shared, cacheKey: key))
    }

    private let draftKey: String
    private var metrics: ChatMetrics { ChatMetrics.forWidth(width) }

    var body: some View {
        transcript
            .safeAreaInset(edge: .bottom, spacing: 0) { bottomBar }
            .background(CT.content.ignoresSafeArea())
            .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
            .environment(\.chatMetrics, metrics)
            .environment(\.chatToolFold, toolFold)
            .navigationTitle(title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbarBackground(CT.content, for: .navigationBar)
            .toolbar { toolbar }
            .toolbar(.hidden, for: .tabBar)
            .immersiveScreen()
            .onAppear {
                session.attach()
                marks?.beginViewing(route.chatId)
                SessionNotifier.shared.setViewing(route.chatId, true)
                SessionNotifier.shared.recordOpened(computerId: route.computerId, sessionId: route.chatId)
            }
            .onDisappear {
                session.detach()
                marks?.endViewing(route.chatId)
                SessionNotifier.shared.setViewing(route.chatId, false)
            }
            .onChange(of: scenePhase) { _, phase in
                switch phase {
                case .active: session.resume()
                case .background: session.suspend()
                default: break
                }
            }
            .alert("操作失败", isPresented: errorBinding) {
                Button("好") { session.clearActionError() }
            } message: {
                Text(session.actionError ?? "")
            }
            .confirmationDialog("结束此对话？", isPresented: $confirmStop, titleVisibility: .visible) {
                Button("结束对话", role: .destructive) {
                    Task {
                        await session.stop()
                        await link?.tabSchedules?.reload()
                    }
                }
            } message: {
                let base = "将停止 agent 进程；电脑端同一对话也会结束。"
                Text(link?.endWarning(base, for: scheduleTarget) ?? base)
            }
            .tabSchedulesSheet($scheduling, hub: hub)
    }

    // MARK: - 定时任务

    private var link: ComputerLink? { hub?.link(route.computerId) }

    /// 对话标签 id = chatId。Bot 对话没有标签，挂不了定时。
    private var scheduleTarget: TabScheduleTarget? {
        guard !route.chatId.hasPrefix("bot-") else { return nil }
        return TabScheduleTarget(computerId: route.computerId, tabId: route.chatId, sessionId: nil, title: title,
                                 kind: .agentChat, projectPath: nonEmpty(session.state.snapshot?.cwd),
                                 cliTool: nonEmpty(engineId))
    }

    // MARK: - 正文

    /// 占位页不放进滚动区：历史一次性换进来时，滚动区还按占位页的位置停着，会停在没有内容的地方（整页空白）。
    /// 有内容才建滚动区，它一出现就定位在底部。
    @ViewBuilder private var transcript: some View {
        if session.state.items.isEmpty {
            VStack(spacing: metrics.blockGap) {
                emptyState
                if session.isGenerating { GeneratingIndicator() }
            }
            .chatColumn(gutter: metrics.gutter)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .contentShape(Rectangle())
        } else {
            messages
        }
    }

    private var messages: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0) {
                    let groups = ChatRowGroup.build(session.state.items)
                    let layout = ChatTurnLayout(groups: groups, generating: session.isGenerating)
                    ForEach(Array(groups.enumerated()), id: \.element.id) { index, group in
                        VStack(alignment: .leading, spacing: 0) {
                            ChatGroupView(group: group, terminals: session.state.terminals,
                                          streaming: session.isGenerating && index == groups.count - 1)
                            if let reply = layout.replyEnding(at: index) {
                                ChatTurnMeta(text: reply).padding(.top, 10)
                            }
                        }
                        .padding(.top, index == 0 ? 0 : layout.spacing(before: index, metrics: metrics))
                        .id(group.id)
                    }
                    if session.isGenerating, layout.showsGenerating {
                        GeneratingIndicator().padding(.top, groups.isEmpty ? 0 : metrics.blockGap)
                    }
                    Color.clear.frame(height: 1).id(Self.bottomId)
                }
                .chatColumn(gutter: metrics.gutter)
                .padding(.top, metrics.scrollTop)
                .padding(.bottom, metrics.scrollBottom)
            }
            .defaultScrollAnchor(.bottom)
            .scrollDismissesKeyboard(.interactively)
            .followsBottom($follow) { withAnimation(.snappy) { proxy.scrollTo(Self.bottomId, anchor: .bottom) } }
            .onChange(of: session.state.items.last) { old, new in
                // 自己刚发的消息一定要看得到；其余新内容只在停在底部时跟
                let sentNow = new?.promptPending == true && new?.id != old?.id
                if follow.contentArrived(force: sentNow) { proxy.scrollTo(Self.bottomId, anchor: .bottom) }
            }
            .onChange(of: session.state.dockedCard) { _, card in
                if card != nil, follow.following { withAnimation { proxy.scrollTo(Self.bottomId, anchor: .bottom) } }
            }
        }
    }

    private static let bottomId = "chat-bottom"

    @ViewBuilder private var emptyState: some View {
        switch session.link {
        case .hostUnavailable:
            ContentUnavailableView("电脑端未运行", systemImage: "desktopcomputer.trianglebadge.exclamationmark",
                                   description: Text("打开电脑上的 CC-Panes 后会自动重连"))
        case .failed(let message):
            let copy = ChatUnavailableCopy.resolve(message: message, notFound: session.chatNotFound,
                                                   desktopTabExists: desktopTabExists)
            ContentUnavailableView {
                Label(copy.title, systemImage: copy.symbol)
            } description: {
                Text(copy.message)
            } actions: {
                if copy.offersReconnect {
                    Button("重新连接", systemImage: "arrow.clockwise") { session.reconnect() }
                }
            }
        case .connecting, .reconnecting:
            HStack(spacing: 6) {
                ProgressView().controlSize(.small)
                Text("正在连接对话…").font(CT.font(CT.small)).foregroundStyle(CT.textTertiary)
            }
            .frame(maxWidth: .infinity)
        default:
            ChatStartHero(engineId: engineId, cwd: session.state.snapshot?.cwd)
        }
    }

    // MARK: - 底部

    private var bottomBar: some View {
        VStack(spacing: 8) {
            if let handoff = session.pendingHandoff, !session.state.phase.isTerminal {
                ChatHandoffBanner(handoff: handoff, onBack: { backToSource(handoff) },
                                  onDismiss: { session.dismissHandoff() })
            }
            dockedCard
            if session.state.phase.isTerminal && !session.state.items.isEmpty {
                ChatEndedBar()
            } else {
                ChatComposer(session: session, composer: composer, draftKey: draftKey)
            }
        }
        .padding(.horizontal, metrics.gutter)
        .frame(maxWidth: ChatColumn.maxWidth + metrics.gutter * 2)
        .frame(maxWidth: .infinity)
        .padding(.top, metrics.narrow ? 8 : 12)
        .padding(.bottom, metrics.narrow ? 10 : 16)
        .background(CT.content.ignoresSafeArea(edges: .bottom))
        .environment(\.chatMetrics, metrics)
        .animation(.snappy, value: session.state.dockedCard)
    }

    /// 同一时刻只显示一张卡（t3code 做法）：审批优先，其次提问。
    @ViewBuilder private var dockedCard: some View {
        switch session.state.dockedCard {
        case .permission(let request):
            PermissionCard(request: request, queued: session.state.pendingPermissions.count - 1 + session.state.pendingQuestions.count,
                           readOnly: session.readOnly) { optionId in
                Task { await session.respondPermission(request.requestKey, optionId: optionId) }
            }
            .transition(.move(edge: .bottom).combined(with: .opacity))
        case .question(let request):
            QuestionCardView(request: request, readOnly: session.readOnly) { response in
                Task { await session.respondQuestion(request.requestKey, response: response) }
            }
            .id(request.requestKey)
            .transition(.move(edge: .bottom).combined(with: .opacity))
        case nil:
            EmptyView()
        }
    }

    // MARK: - 会话栏

    private var engineId: String { session.state.snapshot?.engineId ?? route.engineId }
    /// 电脑端起好的标题优先（刚新建时路由里还只是目录名）。
    private var title: String { session.state.snapshot?.title.flatMap { $0.isEmpty ? nil : $0 } ?? route.title }

    @ToolbarContentBuilder private var toolbar: some ToolbarContent {
        // 标题在左侧会话栏里（标题 + 引擎 · 目录两行），系统的居中标题不再重复显示
        ToolbarItem(placement: .principal) { Color.clear.frame(width: 1, height: 1).accessibilityHidden(true) }
        ToolbarItem(placement: .topBarLeading) {
            // 引擎身份兼切换入口：选另一个引擎即自动做上下文交接（桌面 ChatEngineSwitch）
            ChatEngineSwitcher(session: session, title: title, engineId: engineId,
                               cwd: session.state.snapshot?.cwd, status: headerStatus, narrow: metrics.narrow) { _, result in
                openSwitched(result)
            }
            // 导航栏会把可压缩的文字压到最窄：明确给它返回键与右侧两个图标之外的宽度
            .frame(width: min(420, max(120, width - 190)), alignment: .leading)
        }
        .chatPlainToolbarItem()
        ToolbarItem(placement: .topBarTrailing) {
            HStack(spacing: 2) {
                Button {
                    toolFold = ChatToolFold(seq: toolFold.seq + 1, expanded: !toolFold.expanded)
                } label: {
                    ChatHeaderIcon(symbol: toolFold.expanded ? "arrow.down.right.and.arrow.up.left"
                                   : "arrow.up.left.and.arrow.down.right")
                }
                .buttonStyle(.plain)
                .accessibilityLabel(toolFold.expanded ? "折叠全部工具卡" : "展开全部工具卡")
                Button { moreOpen = true } label: { ChatHeaderIcon(symbol: "ellipsis") }
                    .buttonStyle(.plain)
                    .accessibilityLabel("更多操作")
                    .chatPopover(isPresented: $moreOpen) { moreMenu }
            }
        }
        .chatPlainToolbarItem()
    }

    private var moreMenu: some View {
        VStack(alignment: .leading, spacing: 0) {
            ChatPopoverRow(symbol: "doc.on.doc", title: "复制会话 ID",
                           disabled: session.state.snapshot?.acpSessionId == nil) {
                moreOpen = false
                UIPasteboard.general.string = session.state.snapshot?.acpSessionId
            }
            if let link, link.schedulesSupported, let target = scheduleTarget {
                let count = link.activeSchedules(target)
                ChatPopoverRow(symbol: "clock.arrow.2.circlepath", title: count > 0 ? "定时任务（\(count)）" : "定时任务…") {
                    moreOpen = false
                    scheduling = target
                }
            }
            ChatPopoverRow(symbol: "stop.circle", title: "结束对话", tint: CT.danger,
                           disabled: session.readOnly || session.state.phase.isTerminal) {
                moreOpen = false
                link?.tabSchedules?.refreshIfDue()
                confirmStop = true
            }
        }
        .padding(6)
        .frame(width: 208)
    }

    /// 换引擎后打开新对话：iPhone 进「对话」栈（替换当前页），iPad 工作台开标签（都经 HomeRouter）。
    private func openSwitched(_ result: ChatHandoffResult) {
        guard let chatId = result.chatId else { return }
        open(ChatRoute(chatId: chatId, title: route.title, engineId: result.targetEngineId, computerId: route.computerId))
    }

    /// 横幅「回到原对话」：原对话没动过，直接打开（交接摘要仍留着，回来后照样带上）。
    private func backToSource(_ handoff: PendingHandoff) {
        open(ChatRoute(chatId: handoff.sourceChatId, title: handoff.sourceTitle.isEmpty ? route.title : handoff.sourceTitle,
                       engineId: handoff.sourceEngineId, computerId: route.computerId))
    }

    private func open(_ next: ChatRoute) {
        if let router {
            router.open(.chat(next))
        } else {
            opener?.open(DeckItem(chat: next))
        }
    }

    private var headerStatus: ChatHeaderStatus {
        switch session.link {
        case .live:
            switch session.state.phase {
            case .generating: return ChatHeaderStatus(tone: .busy, text: "正在思考…")
            case .ready: return ChatHeaderStatus(tone: .ok, text: nil)
            case .starting: return ChatHeaderStatus(tone: .warn, text: "启动中")
            case .exited: return ChatHeaderStatus(tone: .idle, text: "已结束")
            case .failed: return ChatHeaderStatus(tone: .error, text: "失败")
            case .other(let raw): return ChatHeaderStatus(tone: .idle, text: raw.isEmpty ? nil : raw)
            }
        case .connecting: return ChatHeaderStatus(tone: .warn, text: "连接中")
        case .reconnecting: return ChatHeaderStatus(tone: .warn, text: "重连中")
        case .suspended: return ChatHeaderStatus(tone: .idle, text: "已暂停")
        case .hostUnavailable: return ChatHeaderStatus(tone: .error, text: "电脑端未运行")
        case .failed: return ChatHeaderStatus(tone: .error, text: "连接失败")
        }
    }

    private var errorBinding: Binding<Bool> {
        Binding(get: { session.actionError != nil }, set: { if !$0 { session.clearActionError() } })
    }
}

/// 生成中状态行（桌面 ChatTurnView：spinner +「正在生成…」12px tertiary）。
struct GeneratingIndicator: View {
    var body: some View {
        HStack(spacing: 6) {
            ProgressView().controlSize(.mini).tint(CT.textTertiary)
            Text("正在生成…").font(CT.font(CT.small)).foregroundStyle(CT.textTertiary)
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel("生成中")
    }
}

/// 打开对话的导航目标。
struct ChatRoute: Hashable {
    let chatId: String
    let title: String
    let engineId: String
    /// 对话所在电脑（ConnectionHub 的 link id）；Bot 详情页内嵌时可为空。
    var computerId: String = ""
}

/// 对话打不开时的文案。404 只说明「电脑端此刻没有这个 chatId 的活会话」，分两种：
/// - 电脑端布局里还有这个 Agent 标签：多半是标签还停在选引擎页（从没开始），或电脑端重启后还没重新打开——
///   这是「还没开始」，不是「不存在」。后端 `POST /api/acp/chats` 只能新建自带 id 的会话，
///   不能替桌面标签启动它，所以不给「开始对话」，只说明去电脑上开始、再「重新连接」。
/// - 没有对应标签：才是真的不在了，沿用原文案。
struct ChatUnavailableCopy: Equatable {
    var title: String
    var message: String
    var symbol: String
    var offersReconnect: Bool

    static func resolve(message: String, notFound: Bool, desktopTabExists: Bool) -> ChatUnavailableCopy {
        if notFound && desktopTabExists {
            return ChatUnavailableCopy(
                title: "这个对话还没开始",
                message: "电脑端的这个 Agent 标签还没有启动对话（可能还停在选择引擎的页面，或电脑端重启后还没重新打开它）。"
                    + "在电脑上开始对话后，点「重新连接」即可在这里继续。",
                symbol: "bubble.left.and.text.bubble.right",
                offersReconnect: true)
        }
        return ChatUnavailableCopy(title: "无法打开对话", message: message, symbol: "exclamationmark.bubble",
                                   offersReconnect: false)
    }
}
