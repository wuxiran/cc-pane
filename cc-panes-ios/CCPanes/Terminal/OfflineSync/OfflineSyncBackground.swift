import BackgroundTasks
import Foundation
import os

private let log = Logger(subsystem: "com.ccpanes.ios", category: "offline-sync-bg")

/// 离线同步的后台刷新（尽力而为）：`BGAppRefreshTask`，系统按使用习惯挑时机唤醒（通常几十分钟到几小时一次，
/// 每次约 30 秒）。唤醒后重连电脑、刷新镜像卡片，在时限内同步最新的几个会话。
///
/// Info.plist（`project.yml` 模板，两个 App 共用）：`UIBackgroundModes: [fetch]` +
/// `BGTaskSchedulerPermittedIdentifiers: [com.ccpanes.offline-sync]`。
///
/// 以后电脑端有新输出时会发静默推送（`content-available: 1`）唤醒 App，届时在推送回调里调用同一个
/// `OfflineSyncBackground.run(limit:budget:)` 即可（需另加 `remote-notification` 后台模式与 APNs 注册）。
enum OfflineSyncBackground {
    static let identifier = "com.ccpanes.offline-sync"
    /// 每次后台唤醒最多同步几个会话。
    static let sessionLimit = 3
    /// 后台时间预算（系统一般给 ~30 秒，留余量）。
    static let budget: TimeInterval = 20
    /// 两次后台刷新的最早间隔。
    static let earliestInterval: TimeInterval = 15 * 60

    /// 前台运行中的连接（HomeScene 设置）；从后台冷启动时没有，就临时建一个。
    @MainActor static weak var hub: ConnectionHub?

    /// App 启动时（`App.init`）注册，必须早于启动完成。
    static func register() {
        BGTaskScheduler.shared.register(forTaskWithIdentifier: identifier, using: nil) { task in
            handle(UncheckedTask(task: task))
        }
    }

    /// 进后台时预约下一次刷新。
    static func schedule() {
        guard UserDefaults.standard.object(forKey: OfflineSync.enabledKey) as? Bool ?? true else {
            BGTaskScheduler.shared.cancel(taskRequestWithIdentifier: identifier)
            return
        }
        let request = BGAppRefreshTaskRequest(identifier: identifier)
        request.earliestBeginDate = Date(timeIntervalSinceNow: earliestInterval)
        do {
            try BGTaskScheduler.shared.submit(request)
        } catch {
            // 模拟器 / 用户关了「后台 App 刷新」时会失败，忽略
            log.info("offline sync schedule failed")
        }
    }

    /// 后台同步：重连电脑、刷新镜像卡片，再同步最新的 `limit` 个会话。
    @MainActor
    static func run(limit: Int = sessionLimit, budget: TimeInterval = budget) async {
        let sync = OfflineSync.shared
        guard sync.enabled else { return }
        let deadline = Date(timeIntervalSinceNow: budget)
        let hub = self.hub ?? makeHub()
        await hub.refreshAll()
        guard !Task.isCancelled else { return }
        await sync.syncRound(hub: hub, limit: limit, deadline: deadline)
    }

    @MainActor
    private static var standalone: ConnectionHub?

    /// 后台冷启动没有界面：按地址簿建一个只做 REST 的连接。
    @MainActor
    private static func makeHub() -> ConnectionHub {
        if let standalone { return standalone }
        let hub = ConnectionHub(vault: .live, probe: AddressProbe.healthProbe)
        hub.sync(ComputerBookStore().load().computers)
        standalone = hub
        return hub
    }

    private static func handle(_ box: UncheckedTask) {
        schedule()
        let work = Task { @MainActor in
            await run()
            // 过期时 expirationHandler 已经报过完成
            if !Task.isCancelled { box.task.setTaskCompleted(success: true) }
        }
        box.task.expirationHandler = {
            work.cancel()
            box.task.setTaskCompleted(success: false)
        }
    }

    /// BGTask 不是 Sendable；只在完成 / 过期时调用它线程安全的方法。
    private struct UncheckedTask: @unchecked Sendable {
        let task: BGTask
    }
}
