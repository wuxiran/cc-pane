import SwiftUI

/// 两个 App（iPhone `CCPanes` / iPad `CCPanesPad`）共用的启动逻辑：调试参数配对 / 直连。
/// 各自的 `@main` 只决定首页外壳（iPhone = 底部 tab，iPad = 桌面式工作台）。
enum AppBootstrap {
    @MainActor
    static func run(_ model: AppModel) async {
        let defaults = UserDefaults.standard
        // 调试：`-pairAddress <url> -pairCode <6位>` 启动即配对（配合本地假服务验证）；
        // `-autoConnect YES` 保留兼容：地址簿里「保持连接」的电脑本来就会自动连上。
        if let address = defaults.string(forKey: "pairAddress"), let code = defaults.string(forKey: "pairCode") {
            await model.pair(address: address, code: code)
        } else if defaults.bool(forKey: "demoMode") {
            // `-demoMode YES`：启动即进入演示（截图 / UI 测试用；等同连接页点「先看看演示」）
            if !model.isDemoActive { model.enterDemo() }
        } else if let raw = defaults.string(forKey: "directAddress") {
            // 调试：`-directAddress <url>[,<url>…]` 启动即把这些地址记为电脑并同时连接（免登录服务端 / 截图用）
            model.addDirect(raw.split(separator: ",").map { String($0) })
        }
    }
}

/// 外观：跟随系统 / 浅色 / 深色（设置页可改；调试 `-appearance light|dark`）。
enum AppAppearance: String, CaseIterable, Identifiable {
    case system, light, dark
    static let key = "appearance"
    var id: String { rawValue }
    var label: String {
        switch self {
        case .system: "跟随系统"
        case .light: "浅色"
        case .dark: "深色"
        }
    }
    var colorScheme: ColorScheme? {
        switch self {
        case .system: nil
        case .light: .light
        case .dark: .dark
        }
    }
}

/// 未连接 → 连接页；已连接 → 首页外壳（由各 App 传入）。
struct RootView<Home: View>: View {
    @Environment(AppModel.self) private var model
    let home: (ConnectionHub, HomeRouter, HomeStatusContext) -> Home

    var body: some View {
        if model.showsHome {
            HomeScene(hub: model.hub, home: home)
        } else {
            ConnectView()
        }
    }
}

/// 一个窗口的首页：路由（HomeRouter）每个窗口一份，连接（ConnectionHub）全局共享。
/// 外壳由 App 决定：iPhone = 底部 tab（`HomeView`），iPad = 桌面式工作台（`IPadHomeView`）。
struct HomeScene<Home: View>: View {
    @Environment(AppModel.self) private var model
    let hub: ConnectionHub
    let home: (ConnectionHub, HomeRouter, HomeStatusContext) -> Home
    @Environment(\.scenePhase) private var scenePhase
    @State private var router = BuildTarget.isPad
        ? HomeRouter(tab: HomeTab.initial(), sheet: HomeTab.initialSheet()) : HomeRouter.phone()
    @State private var sceneId = UUID()
    /// 点开通知后正在等连接就绪、准备跳转的任务（新通知会取代旧的）。
    @State private var notificationOpen: Task<Void, Never>?

    var body: some View {
        @Bindable var router = router
        let statusModel = HomeStatusModel(hub: hub, router: router)
        home(hub, router, statusModel.context)
            .demoBanner(model.isDemoActive)
            .environment(router)
            .environment(hub.marks)
            .environment(hub)
            .environment(\.homeStatus, statusModel.context)
            .sheet(item: Binding(get: { Self.sheetPage(router.sheet) }, set: { router.sheet = $0 })) { page in
                ComputersSheet(hub: hub, initialPage: page, openLayouts: router.unified ? {
                    router.sheet = nil
                    router.page = .terminal
                } : nil)
            }
            .task { await hub.run(scene: sceneId) }
            // 离线同步：把最近活跃的终端会话下载到手机并持续跟上（关掉时退回内存预加载），点进去直接显示
            .task {
                OfflineSyncBackground.hub = hub
                await OfflineSync.shared.run(hub: hub)
            }
            .task {
                TransferCenter.shared.hub = hub
                await TransferCenter.shared.activate()
            }
            .onChange(of: router.visible, initial: true) { _, tab in hub.setVisible(tab, scene: sceneId) }
            // 点「电脑发来文件」通知 → 打开「传输文件」
            .onChange(of: TransferCenter.shared.openRequested, initial: true) { _, open in
                guard open else { return }
                TransferCenter.shared.openRequested = false
                router.sheet = .transfers
            }
            .onChange(of: scenePhase) { _, phase in
                switch phase {
                case .active:
                    SessionNotifier.shared.becameActive()
                    Task {
                        await hub.refreshAll()
                        await TransferCenter.shared.poll(hub)
                    }
                    // 后台 / 冷启动时点的通知：等回到前台再跳（此前 UI 不在屏上，跳转可能被系统快照 / 恢复吃掉）
                    openPendingNotification()
                case .background:
                    SessionNotifier.shared.enteredBackground()
                    OfflineSyncBackground.schedule()
                default: break
                }
            }
            // 点开会话提醒（本地 / 远程推送）→ 打开该会话终端
            .onChange(of: SessionNotifier.shared.pendingOpen, initial: true) { _, _ in
                openPendingNotification()
            }
    }
}

extension HomeScene {
    /// 取走待打开的通知目标：App 回到前台后，先关掉盖在上面的 sheet / 全屏页，等这台电脑连上、镜像拉到
    /// （最多 `NotificationOpenGate.timeout`），再切到对应 tab 打开该会话（终端 / Agent 对话）；等不到也照样打开（终端页显示「连接中…」）。
    func openPendingNotification() {
        let notifier = SessionNotifier.shared
        guard let target = notifier.pendingOpen, scenePhase == .active else { return }
        notifier.pendingOpen = nil
        notificationOpen?.cancel()
        router.sheet = nil
        Self.dismissPresented()
        let hub = hub
        let router = router
        notificationOpen = Task {
            let start = Date.now
            while notifier.openStep(for: target, hub: hub, elapsed: Date.now.timeIntervalSince(start)) == .wait {
                try? await Task.sleep(for: NotificationOpenGate.pollInterval)
                if Task.isCancelled { return }
            }
            guard !Task.isCancelled else { return }
            router.sheet = nil
            router.open(notifier.route(for: target, hub: hub))
        }
    }

    /// 关掉前台窗口上弹出的一切（各 tab 自己的 sheet、相机全屏页、电脑面板…），让终端 tab 露出来。
    static func dismissPresented() {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        for scene in scenes where scene.activationState == .foregroundActive {
            for window in scene.windows where window.isKeyWindow {
                window.rootViewController?.presentedViewController.map { _ in
                    window.rootViewController?.dismiss(animated: false)
                }
            }
        }
    }

    /// 弹 sheet 的电脑面板页。iPad 的「电脑」是侧栏「设备」视图（`IPadHomeView` 接走），不弹 sheet。
    static func sheetPage(_ page: ComputerSheetPage?) -> ComputerSheetPage? {
        #if CCPANES_PAD
        page == .computers ? nil : page
        #else
        page
        #endif
    }
}

/// 底部状态条 / iPad 侧栏状态的数据与点按动作（两种形态共用）。
@MainActor
struct HomeStatusModel {
    let hub: ConnectionHub
    let router: HomeRouter

    var context: HomeStatusContext {
        let router = router
        let hub = hub
        return HomeStatusContext(status: status) { HomeStatusModel(hub: hub, router: router).tapped() }
    }

    var status: HomeStatus {
        var entries = hub.links.map { link in
            HomeStatus.Entry(name: hub.name(link.id), status: link.status, via: link.via,
                             hostDown: link.hostDown, linkFailing: link.linkFailing)
        }
        #if DEBUG
        // 调试：`-simulateOffline YES` 把第一台电脑显示为离线（截图验证状态条离线态）
        if UserDefaults.standard.bool(forKey: "simulateOffline"), !entries.isEmpty { entries[0].status = .offline }
        #endif
        return HomeStatus.make(entries, pending: pendingItems.count)
    }

    /// 全部等你处理的：就是搜索 tab 空查询的「需要你处理」（对话审批 / 提问、Bot、等待输入的终端），两处数字一致。
    var pendingItems: [HomeDestination] { Self.pendingItems(SearchCorpus.build(hub)) }

    static func pendingItems(_ corpus: UnifiedSearch.Corpus) -> [HomeDestination] {
        UnifiedSearch.suggestions(corpus).flatMap(\.hits).map(\.destination)
    }

    /// 状态条点按：异常 → 重连（令牌失效 / 需登录 → 打开电脑面板）；有待处理 → 跳到第一条；否则打开电脑面板。
    func tapped() {
        if status.level == .warning, let bad = hub.troubled.first {
            if bad.status == .unauthorized || bad.status == .needsLogin {
                router.sheet = .computers
            } else {
                let hub = hub
                Task { await hub.reconnect(bad.id) }
            }
            return
        }
        if let first = pendingItems.first {
            router.open(first)
        } else {
            router.sheet = .computers
        }
    }
}

/// 打开终端的导航目标。
struct TerminalRoute: Hashable {
    let sessionId: String
    let title: String
    /// 会话所在电脑（ConnectionHub 的 link id）。
    var computerId: String = ""
    /// 复制用的会话信息（CCP ID / 续接 id 等）；从镜像卡打开时带上，其他入口为 nil（进页后按启动记录补）。
    var meta: SessionShareMeta? = nil
}
