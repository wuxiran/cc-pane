import SwiftUI

struct TerminalScreen: View {
    let title: String
    /// iPad 多窗格用（默认值 = iPhone 原行为）：见 `TerminalHost.focusRequest` / `onTouch`。
    var focusRequest = 0
    /// 接住键盘后回报消费了哪个请求序号（iPad：清掉一次性请求）。
    var onFocusConsumed: ((Int) -> Void)?
    var onTouch: (() -> Void)?
    @State private var session: TerminalSession
    /// iPad 多窗格里非获焦的格：标题 / 工具栏让给获焦窗格（它们共用详情列那一条导航栏）。iPhone 恒为 false。
    @Environment(\.paneChromeSuppressed) private var chromeSuppressed
    @Environment(\.scenePhase) private var scenePhase
    @Environment(HomeRouter.self) private var router: HomeRouter?

    init(sessionId: String, title: String, api: APIClient, canWrite: Bool,
         focusRequest: Int = 0, onFocusConsumed: ((Int) -> Void)? = nil, onTouch: (() -> Void)? = nil) {
        self.title = title
        self.focusRequest = focusRequest
        self.onFocusConsumed = onFocusConsumed
        #if DEBUG
        // 调试：`-terminalFocus YES` 进页即弹键盘（截图验证按键栏）
        if focusRequest == 0, UserDefaults.standard.bool(forKey: "terminalFocus") { self.focusRequest = 1 }
        #endif
        self.onTouch = onTouch
        _session = State(initialValue: TerminalSession(sessionId: sessionId, api: api, canWrite: canWrite))
    }

    var body: some View {
        VStack(spacing: 0) {
            statusBanner
            TerminalHost(session: session, focusRequest: focusRequest,
                         onFocusConsumed: onFocusConsumed, onTouch: onTouch)
                .ignoresSafeArea(.container, edges: .bottom)
        }
        .background(Color.black)
        .paneNavigationTitle(title)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar(.hidden, for: .tabBar)
        // 终端恒为黑底：导航栏也固定深色，浅色模式下不出现白条压黑屏
        .modifier(TerminalNavBarStyle(enabled: !chromeSuppressed))
        .toolbar {
            if !chromeSuppressed {
            ToolbarItem(placement: .topBarTrailing) {
                Menu {
                    // 开：PTY 改成本机窗格网格（CLI 在本机原生排版，电脑端同会话随之变窄）；
                    // 电脑端重新聚焦该会话会按它的尺寸改回，此时自动关闭。关：不主动改回。
                    Toggle(isOn: Binding(get: { session.fitsLocal }, set: { session.setFitsLocal($0) })) {
                        Label("适配本机尺寸", systemImage: "arrow.up.left.and.arrow.down.right")
                    }
                    .disabled(!session.isInteractive)
                    Button("重新连接", systemImage: "arrow.clockwise") { session.attach() }
                    if let g = session.ptyGeometry {
                        Text("PTY \(g.cols)×\(g.rows)\(session.fitsLocal ? " · 本机" : "")")
                    }
                } label: {
                    Image(systemName: "ellipsis.circle")
                }
            }
            }
        }
        .onAppear {
            session.attach()
            router?.immersive += 1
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
            session.detach()
            if let router { router.immersive = max(0, router.immersive - 1) }
        }
        .onChange(of: scenePhase) { _, phase in
            switch phase {
            case .background: session.suspend()
            case .active: session.resume()
            default: break
            }
        }
    }

    @ViewBuilder private var statusBanner: some View {
        switch session.phase {
        case .connected where !session.canWrite:
            banner("只读模式：电脑端未允许远程写入", color: .orange)
        case .connected:
            EmptyView()
        case .connecting:
            banner("连接中…", color: .gray)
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

/// 终端页导航栏固定深色（iPad 多窗格中非获焦格不设，免得覆盖获焦格的栏样式）。
private struct TerminalNavBarStyle: ViewModifier {
    let enabled: Bool

    // 只改值不改结构：分支切换会让终端视图换身份、重建后黑屏。
    func body(content: Content) -> some View {
        content
            .toolbarBackground(Color.black, for: .navigationBar)
            .toolbarBackground(enabled ? .visible : .automatic, for: .navigationBar)
            .toolbarColorScheme(enabled ? .dark : nil, for: .navigationBar)
    }
}
