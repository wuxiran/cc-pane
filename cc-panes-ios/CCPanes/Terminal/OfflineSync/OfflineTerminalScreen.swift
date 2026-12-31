import SwiftUI

/// 打开终端会话的统一入口（iPhone「终端」tab、iPad 分屏）：
/// - 电脑在线 → 正常终端页（attach + 增量）；
/// - 电脑离线 / 还没连上、而这个会话有离线副本 → 只读的离线画面，顶部「离线 · 同步于 X 前」；
///   连接恢复后自动换成正常终端页（从离线副本的位置只要增量）。
/// 一旦进过正常终端页就不再因为状态抖动切回离线画面（终端页自己会显示「连接中断，正在重试…」）。
struct TerminalDestination: View {
    let link: ComputerLink?
    let sessionId: String
    let title: String
    var meta: SessionShareMeta? = nil
    var focusRequest = 0
    var onFocusConsumed: ((Int) -> Void)?
    var onTouch: (() -> Void)?
    /// 等待电脑连上时的占位（默认 = 黑底「连接中…」+ 会话标题，iPad 分屏可传自己的占位）。
    var waiting: AnyView?
    /// 切换配置后会话 id 变了：由调用方换掉路由；没给就在本页里直接换。
    var onReplaced: ((String) -> Void)?
    @State private var wentLive = false
    @State private var replacement: (from: String, to: String)?

    private var liveId: String { replacement?.from == sessionId ? replacement?.to ?? sessionId : sessionId }

    var body: some View {
        let sessionId = liveId
        let offline = OfflineSync.shared.hasRecord(sessionId)
        if let link, let api = link.api, link.status.isOnline || wentLive || !offline {
            TerminalScreen(sessionId: sessionId, title: title, api: api, canWrite: link.canWrite, meta: meta,
                           computerId: link.id, focusRequest: focusRequest, onFocusConsumed: onFocusConsumed, onTouch: onTouch,
                           onReplaced: { next in
                               if let onReplaced { onReplaced(next) } else { replacement = (self.sessionId, next) }
                           })
                .id(sessionId)
                .onAppear { wentLive = true }
        } else if offline {
            OfflineTerminalScreen(sessionId: sessionId, title: title)
        } else if let waiting {
            waiting
        } else {
            TerminalConnectingView(title: title)
        }
    }
}

/// 电脑还没连上（例如点通知从后台回来）时终端页的占位：明确告诉用户在连，连上后自动换成终端。
struct TerminalConnectingView: View {
    let title: String

    var body: some View {
        VStack(spacing: 12) {
            ProgressView().tint(.white)
            Text("连接中…").font(.callout).foregroundStyle(.white.opacity(0.8))
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Color.black)
        .navigationTitle(title)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar(.hidden, for: .tabBar)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("terminal-connecting")
    }
}

/// 离线画面：从手机上的离线副本建好的阅读排版，只读。
struct OfflineTerminalScreen: View {
    let sessionId: String
    let title: String
    @State private var lines: [ReflowLine] = []
    @State private var loaded = false

    var body: some View {
        VStack(spacing: 0) {
            TimelineView(.periodic(from: .now, by: 30)) { context in
                Text(bannerText(now: context.date))
                    .font(.footnote)
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 4)
                    .background(Color.orange.opacity(0.25))
                    .foregroundStyle(.white)
            }
            if !loaded {
                ProgressView().tint(.white).frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if lines.isEmpty {
                ContentUnavailableView("没有离线画面", systemImage: "icloud.slash",
                                       description: Text("这个会话还没有同步到手机"))
                    .foregroundStyle(.white)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 1) {
                        ForEach(lines, id: \.id) { line in
                            Text(Self.attributed(line.text))
                                .lineLimit(line.isRule ? 1 : nil)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .textSelection(.enabled)
                        }
                    }
                    .padding(.horizontal, 8)
                    .padding(.vertical, 6)
                }
                .defaultScrollAnchor(.bottom)
            }
        }
        .background(Color.black)
        .navigationTitle(title)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar(.hidden, for: .tabBar)
        .toolbarBackground(Color.black, for: .navigationBar)
        .toolbarBackground(.visible, for: .navigationBar)
        .toolbarColorScheme(.dark, for: .navigationBar)
        .task(id: sessionId) {
            OfflineSync.shared.noteOpened(sessionId)
            let buffer = await OfflineSync.shared.offlineBuffer(sessionId)
            lines = buffer?.lines ?? []
            loaded = true
        }
        .onDisappear { OfflineSync.shared.noteClosed(sessionId) }
    }

    private func bannerText(now: Date) -> String {
        let synced = OfflineSync.shared.syncedAt(sessionId)
        return "离线 · " + (synced.map { syncAgoText($0, now: now) } ?? "只读")
    }

    static func attributed(_ text: NSAttributedString) -> AttributedString {
        (try? AttributedString(text, including: \.uiKit)) ?? AttributedString(text.string)
    }
}
