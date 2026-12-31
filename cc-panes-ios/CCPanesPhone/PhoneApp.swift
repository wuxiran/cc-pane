import SwiftUI

/// iPhone App（target `CCPanes`，bundle `com.ccpanes.ios`）：首页是一个列表加侧边栏。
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

/// 首页：一个「会话」列表 + 侧边栏。没有底部 tab：去别处（工作空间、通讯录、搜索、设置…）都从侧边栏走。
/// 「会话」和「工作空间」两页同时只挂一个，搜索、通讯录和旧页面是盖上来的整页。
/// （iPad 是单独的 App：`CCPanesPad` 的桌面式工作台。）
struct HomeView: View {
    let hub: ConnectionHub
    let router: HomeRouter
    let status: HomeStatusContext

    var body: some View {
        @Bindable var router = router
        HomeDrawerHost(open: $router.drawerOpen) {
            // 只挂正在看的那一页：藏着的页留在界面树里会被旁白和界面测试读到
            if router.tab == .workspace {
                WorkspaceTabView(hub: hub)
            } else {
                SessionsTabView(hub: hub)
            }
        } drawer: {
            HomeDrawer(hub: hub, status: status.status)
        }
        .fullScreenCover(isPresented: Binding(get: { router.page != nil }, set: { if !$0 { router.page = nil } })) {
            cover.environment(\.closePage) { router.page = nil }
        }
    }

    @ViewBuilder private var cover: some View {
        switch router.page {
        case .search: SearchTabView(hub: hub)
        case .contacts: ContactsTabView(hub: hub)
        case .chat: ChatTabView(hub: hub)
        case .terminal: MirrorTabView(hub: hub)
        default: EmptyView()
        }
    }
}
