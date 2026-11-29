import SwiftUI

/// 打开一个终端会话：Claude / Codex（有对话记录）默认显示「对话」，各端按自己屏幕排版；
/// 顶部可切到「终端」镜像兜底。shell 等无对话记录的会话直接用终端视图。
/// 参数与 `TerminalScreen` 一致，调用点只换类型名。
struct SessionScreen: View {
    enum Mode: String, CaseIterable, Identifiable {
        case conversation, terminal
        var id: String { rawValue }
        var label: String { self == .conversation ? "对话" : "终端" }
    }

    let sessionId: String
    let title: String
    let api: APIClient
    let canWrite: Bool
    var focusRequest = 0
    var onFocusConsumed: ((Int) -> Void)?
    var onTouch: (() -> Void)?
    @State private var model: SessionConversationModel
    /// 用户手动选的视图；nil = 按是否有对话记录自动决定。
    @State private var chosen: Mode?
    @Environment(\.scenePhase) private var scenePhase
    /// iPad 工作台：「对话 / 终端」切换放进分屏导航栏（iPhone 恒为 false，保持顶部独立一行）。
    @Environment(\.sessionModeInToolbar) private var modeInToolbar

    init(sessionId: String, title: String, api: APIClient, canWrite: Bool,
         focusRequest: Int = 0, onFocusConsumed: ((Int) -> Void)? = nil, onTouch: (() -> Void)? = nil) {
        self.sessionId = sessionId
        self.title = title
        self.api = api
        self.canWrite = canWrite
        self.focusRequest = focusRequest
        self.onFocusConsumed = onFocusConsumed
        self.onTouch = onTouch
        _model = State(initialValue: SessionConversationModel(
            sessionId: sessionId, source: Self.source(api: api), canWrite: canWrite))
    }

    private static func source(api: APIClient) -> ConversationSource {
        #if DEBUG
        if UserDefaults.standard.bool(forKey: "mockMirror") { return MockConversationSource() }
        #endif
        return APIConversationSource(api: api)
    }

    /// 当前显示哪一个。探测中先占位，不闪终端。
    private var mode: Mode? {
        if let chosen { return chosen }
        switch model.availability {
        case .probing: return nil
        case .available: return Self.defaultMode
        case .unavailable: return .terminal
        }
    }

    /// 默认视图（调试：`-sessionView terminal` 强制终端）。
    private static var defaultMode: Mode {
        UserDefaults.standard.string(forKey: "sessionView") == Mode.terminal.rawValue ? .terminal : .conversation
    }

    var body: some View {
        VStack(spacing: 0) {
            if model.availability == .available, !modeInToolbar { modeBar }
            switch mode {
            case .terminal:
                TerminalScreen(sessionId: sessionId, title: title, api: api, canWrite: canWrite,
                               focusRequest: focusRequest, onFocusConsumed: onFocusConsumed, onTouch: onTouch)
            case .conversation:
                ConversationPage(model: model, title: title, onTouch: onTouch)
            case nil:
                ProgressView()
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .navigationTitle(title)
                    .navigationBarTitleDisplayMode(.inline)
                    .toolbar(.hidden, for: .tabBar)
            }
        }
        .background(mode == .terminal ? Color.black : DK.canvas)
        .toolbar {
            // iPad 工作台：每个分屏有自己的紧凑导航栏，「对话 / 终端」切换放进栏里，不再单占一行
            if model.availability == .available, modeInToolbar {
                ToolbarItem(placement: .topBarLeading) {
                    HStack(spacing: 8) {
                        modePicker.frame(width: 120)
                        SessionStatusChip(status: model.status)
                    }
                }
            }
        }
        // 对话视图在前台时轮询；切到终端或进后台即停（终端走自己的 WS）。
        .task(id: polling) {
            guard polling else { return }
            await model.run()
        }
    }

    private var polling: Bool { scenePhase == .active && mode != .terminal }

    private var modePicker: some View {
        Picker("视图", selection: Binding(get: { mode ?? .conversation }, set: { chosen = $0 })) {
            ForEach(Mode.allCases) { Text($0.label).tag($0) }
        }
        .pickerStyle(.segmented)
    }

    private var modeBar: some View {
        HStack(spacing: 10) {
            modePicker
                .frame(maxWidth: 220)
            Spacer(minLength: 0)
            SessionStatusChip(status: model.status)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 6)
        .background(mode == .terminal ? Color.black : DK.canvas)
        .environment(\.colorScheme, mode == .terminal ? .dark : colorScheme)
    }

    @Environment(\.colorScheme) private var colorScheme
}

/// 对话页外壳：导航标题、沉浸（收起底部状态条），与 TerminalScreen 行为一致。
private struct ConversationPage: View {
    let model: SessionConversationModel
    let title: String
    var onTouch: (() -> Void)?
    @Environment(HomeRouter.self) private var router: HomeRouter?

    var body: some View {
        SessionConversationView(model: model)
            .simultaneousGesture(TapGesture().onEnded { onTouch?() })
            .navigationTitle(title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar(.hidden, for: .tabBar)
            .onAppear { router?.immersive += 1 }
            .onDisappear { if let router { router.immersive = max(0, router.immersive - 1) } }
    }
}

/// 会话状态小胶囊（hook / OSC 状态机给出的状态）。
struct SessionStatusChip: View {
    let status: String?

    var body: some View {
        if let (text, color) = Self.style(status) {
            HStack(spacing: 5) {
                Circle().fill(color).frame(width: 6, height: 6)
                Text(text)
            }
            .font(.caption2)
            .foregroundStyle(.secondary)
            .accessibilityLabel("状态：\(text)")
        }
    }

    static func style(_ status: String?) -> (String, Color)? {
        switch status {
        case "thinking", "active": ("思考中", .blue)
        case "toolRunning": ("执行工具", .blue)
        case "compacting": ("压缩上下文", .blue)
        case "waitingInput": ("等待确认", .orange)
        case "idle": ("空闲", .green)
        case "initializing": ("启动中", .gray)
        case "error": ("出错", .red)
        case "exited": ("已退出", .gray)
        default: nil
        }
    }
}

extension EnvironmentValues {
    /// iPad 工作台的分屏里为 true：SessionScreen 把视图切换放进导航栏。
    @Entry var sessionModeInToolbar = false
}
