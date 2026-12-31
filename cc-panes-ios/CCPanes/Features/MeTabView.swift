import SwiftUI

/// iPhone「我的」：通讯录、电脑与设置；旧的「对话」「终端」页暂时也从这里进。
struct MeTabView: View {
    let hub: ConnectionHub
    @Environment(HomeRouter.self) private var router

    var body: some View {
        @Bindable var router = router
        NavigationStack {
            List {
                Section {
                    row("通讯录", "person.2", badge: hub.contacts.remotePending) { router.page = .contacts }
                }
                Section {
                    NavigationLink { QuotaView(hub: hub) } label: {
                        Label("额度", systemImage: "gauge.with.dots.needle.50percent")
                    }
                    row("电脑", "desktopcomputer") { router.sheet = .computers }
                    row("传输文件", "arrow.up.arrow.down.circle", badge: TransferCenter.shared.unseenCount) { router.sheet = .transfers }
                    row("定时任务", "calendar.badge.clock") { router.sheet = .automations }
                    row("本机模型", BuildTarget.deviceSymbolLarge) { router.sheet = .localModels }
                    row("设置", "gearshape") { router.sheet = .settings }
                }
                Section {
                    row("对话列表", "bubble.left.and.bubble.right") { router.page = .chat }
                    row("桌面布局", "rectangle.split.2x2") { router.page = .terminal }
                } header: {
                    Text("旧页面")
                } footer: {
                    Text("内容都已合到「会话」，这两页先留着备用。")
                }
            }
            .navigationTitle("我的")
            .homeTabChrome()
        }
        .fullScreenCover(isPresented: Binding(get: { router.page != nil }, set: { if !$0 { router.page = nil } })) {
            page.environment(\.closePage) { router.page = nil }
        }
    }

    @ViewBuilder private var page: some View {
        switch router.page {
        case .contacts: ContactsTabView(hub: hub)
        case .chat: ChatTabView(hub: hub)
        case .terminal: MirrorTabView(hub: hub)
        default: EmptyView()
        }
    }

    private func row(_ title: String, _ symbol: String, badge: Int = 0, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack {
                Label(title, systemImage: symbol)
                Spacer()
                Image(systemName: "chevron.right").font(.caption.weight(.semibold)).foregroundStyle(.tertiary)
            }
            .contentShape(Rectangle())
        }
        .tint(.primary)
        .badge(badge)
    }
}
