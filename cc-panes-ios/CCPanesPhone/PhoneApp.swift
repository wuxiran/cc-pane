import SwiftUI

/// iPhone App（target `CCPanes`，bundle `com.ccpanes.ios`）：首页恒为底部 tab 外壳。
/// 共享层（连接 / 终端 / 对话 / 本机会话等）在 `CCPanes/` 源码组，与 iPad App 共用。
@main
struct CCPanesApp: App {
    /// 通知代理 + APNs 注册回调（会话提醒，见 `SessionNotifier`）。
    @UIApplicationDelegateAdaptor(CCPanesAppDelegate.self) private var appDelegate
    @State private var model = AppModel()
    @AppStorage(AppAppearance.key) private var appearance = AppAppearance.dark.rawValue

    init() {
        // 离线同步的后台刷新：必须在启动完成前注册
        OfflineSyncBackground.register()
    }

    var body: some Scene {
        WindowGroup {
            RootView { hub, router, status in HomeView(hub: hub, router: router, status: status) }
                .environment(model)
                .preferredColorScheme(AppAppearance(rawValue: appearance)?.colorScheme)
                .task { await AppBootstrap.run(model) }
        }
    }
}

/// 首页：对话 · 通讯录 · 终端 · 工作区 四个主 tab + 独立搜索 tab，数据来自同时在线的全部电脑（ConnectionHub）。
/// 角标 = 各电脑之和：对话 = 非 Bot 对话待审批、通讯录 = Bot 待审批、终端 = 等待输入 + 做完未读。
/// iOS 26：Liquid Glass tab 栏下滑收起 + 底部状态条（tabViewBottomAccessory）；iOS 18：状态条落在各 tab 底部。
/// 设置 / 电脑管理从各 tab 右上角的电脑按钮进入。（iPad 是单独的 App：`CCPanesPad` 的桌面式工作台。）
struct HomeView: View {
    let hub: ConnectionHub
    let router: HomeRouter
    let status: HomeStatusContext

    var body: some View {
        @Bindable var router = router
        TabView(selection: $router.tab) {
            Tab("对话", systemImage: "bubble.left.and.bubble.right", value: HomeTab.chat) {
                ChatTabView(hub: hub)
            }
            .badge(hub.chatPending)
            Tab("通讯录", systemImage: "person.2", value: HomeTab.contacts) {
                ContactsTabView(hub: hub)
            }
            .badge(hub.contacts.remotePending)
            Tab("终端", systemImage: "apple.terminal", value: HomeTab.terminal) {
                MirrorTabView(hub: hub)
            }
            .badge(hub.terminalBadge)
            Tab("工作区", systemImage: "folder", value: HomeTab.workspace) {
                WorkspaceTabView(hub: hub)
            }
            Tab(value: HomeTab.search, role: .search) {
                SearchTabView(hub: hub)
            }
        }
        .tabViewStyle(.sidebarAdaptable)
        .modifier(HomeGlassChrome(context: status, hidden: router.immersive > 0))
    }
}
