import SwiftUI

/// 对话页：流式条目列表 + 底部（停靠卡 + 输入框）。切后台断开、回前台按最后 seq 续传。
struct ChatScreen: View {
    let route: ChatRoute
    /// 电脑端布局里有这个 chatId 的 Agent 标签（镜像卡）。404 时据此判断是「还没开始」还是「真的不在了」。
    var desktopTabExists = false
    @State private var session: AcpChatSession
    @State private var draft = ""
    @State private var confirmStop = false
    /// iPad 多窗格里非获焦的格：标题 / 工具栏让给获焦窗格（它们共用详情列那一条导航栏）。iPhone 恒为 false。
    @Environment(\.paneChromeSuppressed) private var chromeSuppressed
    @Environment(\.scenePhase) private var scenePhase

    init(route: ChatRoute, service: any AcpService, canWrite: Bool, desktopTabExists: Bool = false) {
        self.route = route
        self.desktopTabExists = desktopTabExists
        _session = State(initialValue: AcpChatSession(chatId: route.chatId, service: service, canWrite: canWrite))
    }

    var body: some View {
        transcript
            .safeAreaInset(edge: .bottom, spacing: 0) { bottomBar }
            .paneNavigationTitle(route.title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { if !chromeSuppressed { toolbar } }
            .toolbar(.hidden, for: .tabBar)
            .onAppear { session.attach() }
            .onDisappear { session.detach() }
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
                Button("结束对话", role: .destructive) { Task { await session.stop() } }
            } message: {
                Text("将停止 agent 进程；电脑端同一对话也会结束。")
            }
    }

    private var transcript: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 14) {
                    if session.state.items.isEmpty { emptyState }
                    ForEach(ChatRowGroup.build(session.state.items)) { group in
                        ChatGroupView(group: group, terminals: session.state.terminals).id(group.id)
                    }
                    if session.isGenerating { GeneratingIndicator() }
                    Color.clear.frame(height: 1).id(Self.bottomId)
                }
                .padding(.horizontal, DK.gutter)
                .padding(.vertical, 12)
            }
            .background(DK.canvas)
            .defaultScrollAnchor(.bottom)
            .scrollDismissesKeyboard(.interactively)
            .onChange(of: session.state.items.last) { _, _ in
                proxy.scrollTo(Self.bottomId, anchor: .bottom)
            }
            .onChange(of: session.state.dockedCard) { _, card in
                if card != nil { withAnimation { proxy.scrollTo(Self.bottomId, anchor: .bottom) } }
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
            ProgressView("正在连接对话…").frame(maxWidth: .infinity).padding(.top, 80)
        default:
            ContentUnavailableView("开始对话", systemImage: AcpEngineStyle.symbol(route.engineId),
                                   description: Text("向 \(AcpEngineStyle.label(route.engineId)) 描述你要做的事"))
        }
    }

    private var bottomBar: some View {
        VStack(spacing: 8) {
            dockedCard
            ChatComposer(session: session, draft: $draft)
        }
        .padding(.top, 6)
        .background(DK.canvas)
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
            .padding(.horizontal, 12)
            .transition(.move(edge: .bottom).combined(with: .opacity))
        case .question(let request):
            QuestionCardView(request: request, readOnly: session.readOnly) { response in
                Task { await session.respondQuestion(request.requestKey, response: response) }
            }
            .id(request.requestKey)
            .padding(.horizontal, 12)
            .transition(.move(edge: .bottom).combined(with: .opacity))
        case nil:
            EmptyView()
        }
    }

    @ToolbarContentBuilder private var toolbar: some ToolbarContent {
        ToolbarItem(placement: .principal) {
            VStack(spacing: 0) {
                Text(route.title).font(.headline).lineLimit(1)
                HStack(spacing: 5) {
                    Circle().fill(linkColor).frame(width: 6, height: 6)
                    Text(subtitle)
                }
                .font(.caption2)
                .foregroundStyle(.secondary)
            }
        }
        ToolbarItemGroup(placement: .topBarTrailing) {
            if let usage = session.state.usage {
                ZStack {
                    Circle().stroke(.secondary.opacity(0.3), lineWidth: 3)
                    Circle().trim(from: 0, to: usage.fraction)
                        .stroke(usage.fraction > 0.8 ? Color.orange : Color.accentColor,
                                style: StrokeStyle(lineWidth: 3, lineCap: .round))
                        .rotationEffect(.degrees(-90))
                }
                .frame(width: 18, height: 18)
                .accessibilityLabel("上下文已用 \(Int(usage.fraction * 100))%")
            }
            Menu {
                Button("结束对话", systemImage: "stop.circle", role: .destructive) { confirmStop = true }
                    .disabled(session.readOnly || session.state.phase.isTerminal)
            } label: {
                Image(systemName: "ellipsis.circle")
            }
        }
    }

    private var subtitle: String {
        let engine = AcpEngineStyle.label(route.engineId)
        switch session.link {
        case .live: return "\(engine) · \(session.state.phase.label)"
        case .connecting: return "\(engine) · 连接中"
        case .reconnecting: return "\(engine) · 重连中"
        case .suspended: return "\(engine) · 已暂停"
        case .hostUnavailable: return "电脑端未运行"
        case .failed(let message): return message
        }
    }

    private var linkColor: Color {
        switch session.link {
        case .live:
            switch session.state.phase {
            case .generating: .blue
            case .ready: .green
            case .starting: .orange
            default: .gray
            }
        case .connecting, .reconnecting: .orange
        case .failed: .red
        default: .gray
        }
    }

    private var errorBinding: Binding<Bool> {
        Binding(get: { session.actionError != nil }, set: { if !$0 { session.clearActionError() } })
    }
}

/// 生成中占位：三点跳动。
struct GeneratingIndicator: View {
    var body: some View {
        TimelineView(.periodic(from: .now, by: 0.35)) { context in
            let step = Int(context.date.timeIntervalSinceReferenceDate / 0.35) % 3
            HStack(spacing: 8) {
                HStack(spacing: 4) {
                    ForEach(0..<3) { i in
                        Circle().fill(Color.accentColor).frame(width: 6, height: 6).opacity(i == step ? 1 : 0.3)
                    }
                }
                Text("生成中").font(.caption).foregroundStyle(.secondary)
            }
            .padding(.vertical, 4)
        }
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
