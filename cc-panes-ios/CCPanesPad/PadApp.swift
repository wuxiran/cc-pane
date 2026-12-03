import SwiftUI

/// iPad App（target `CCPanesPad`，bundle `com.ccpanes.ipad`）：首页恒为桌面式工作台（侧栏 + 标签 + 分屏），
/// 不再按宽度回落 iPhone 的底部 tab。共享层在 `CCPanes/` 源码组，与 iPhone App 共用。
@main
struct CCPanesPadApp: App {
    /// 通知代理 + APNs 注册回调（会话提醒，见 `SessionNotifier`）。
    @UIApplicationDelegateAdaptor(CCPanesAppDelegate.self) private var appDelegate
    @State private var model = AppModel()
    @AppStorage(AppAppearance.key) private var appearance = AppAppearance.dark.rawValue

    init() {
        // 离线同步的后台刷新：必须在启动完成前注册
        OfflineSyncBackground.register()
    }

    var body: some Scene {
        WindowGroup(id: CCPanesWindow.main) {
            RootView { hub, router, status in IPadHomeView(hub: hub, router: router, status: status) }
                .environment(model)
                .preferredColorScheme(AppAppearance(rawValue: appearance)?.colorScheme)
                .task { await AppBootstrap.run(model) }
        }
        .commands {
            IPadCommands()
            LayoutBarCommands()
        }
        // 把某个终端 / 对话单独开成一个窗口（Stage Manager / 分屏里与主窗口并排）。连接与主窗口共用。
        WindowGroup("会话", id: CCPanesWindow.session, for: DeckItem.self) { $item in
            SessionWindowRoot(item: item)
                .environment(model)
                .preferredColorScheme(AppAppearance(rawValue: appearance)?.colorScheme)
        }
    }
}
