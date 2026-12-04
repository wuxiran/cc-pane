import Foundation
import Observation
import os
import UIKit
import UserNotifications

private let log = Logger(subsystem: "com.ccpanes.ios", category: "session-alerts")

/// 会话提醒：本地通知（App 在前台 / 刚进后台时按状态轮询的跃迁发）+ 远程推送登记（电脑端 APNs）。
///
/// - 权限在设置页「通知」打开总开关时才申请，不在启动时弹；
/// - 远程推送需要 `aps-environment` 权限：当前通配描述文件签名的包没有，注册失败时设置页显示
///   「需要开发者账号签名后才能收推送」，本地提醒照常可用（见 README「推送通知」）；
/// - 点开通知（本地 / 远程同一套 userInfo）→ `pendingOpen` → 首页路由打开该会话终端。
@MainActor
@Observable
final class SessionNotifier: NSObject {
    static let shared = SessionNotifier()

    private(set) var prefs: SessionAlertPrefs
    private(set) var authorization: UNAuthorizationStatus = .notDetermined
    private(set) var remote: RemotePushState = .off
    /// 通知点开后待打开的会话（首页取走）。
    var pendingOpen: SessionAlertTarget?

    @ObservationIgnored private let defaults: UserDefaults
    @ObservationIgnored private var tracker = SessionAlertTracker()
    /// 正在看的终端（iPad 多窗格可能同时开多个；计数）。
    @ObservationIgnored private var viewing: [String: Int] = [:]
    @ObservationIgnored private var apnsToken: String?
    /// 电脑 id → 已登记的（地址 + 令牌）键，避免每轮重复登记。
    @ObservationIgnored private var registered: [String: String] = [:]
    @ObservationIgnored private var configured: Set<String> = []
    @ObservationIgnored private var backgroundTask: UIBackgroundTaskIdentifier = .invalid
    @ObservationIgnored private var installed = false

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        prefs = SessionAlertPrefs.load(defaults)
        super.init()
    }

    /// 启动时（AppDelegate）调用：接管通知代理；已开启且已授权时刷新 APNs 令牌。
    func install() {
        guard !installed else { return }
        installed = true
        UNUserNotificationCenter.current().delegate = self
        Task {
            await refreshAuthorization()
            if prefs.enabled && authorization == .authorized { requestRemoteToken() }
        }
    }

    // MARK: - 设置

    func setEnabled(_ on: Bool) async {
        defaults.set(on, forKey: SessionAlertPrefs.enabledKey)
        prefs.enabled = on
        guard on else {
            await unregisterEverywhere()
            remote = .off
            return
        }
        let center = UNUserNotificationCenter.current()
        _ = try? await center.requestAuthorization(options: [.alert, .sound, .badge])
        await refreshAuthorization()
        if authorization == .authorized { requestRemoteToken() }
    }

    func setKind(_ kind: SessionAlertKind, _ on: Bool) {
        defaults.set(on, forKey: SessionAlertPrefs.kindKey(kind))
        if on { prefs.kinds.insert(kind) } else { prefs.kinds.remove(kind) }
    }

    func refreshAuthorization() async {
        authorization = await UNUserNotificationCenter.current().notificationSettings().authorizationStatus
    }

    // MARK: - 远程推送

    private func requestRemoteToken() {
        remote = .registering
        UIApplication.shared.registerForRemoteNotifications()
    }

    func didRegister(deviceToken: Data) {
        apnsToken = deviceToken.map { String(format: "%02x", $0) }.joined()
        registered = [:]
        configured = []
        remote = .registered(computers: 0, configured: 0)
    }

    func didFailToRegister(_ error: any Error) {
        remote = RemotePushState.classify(error)
        log.notice("remote notification registration failed: \(error.localizedDescription, privacy: .private)")
    }

    /// 把 APNs 令牌登记到每台已配对的在线电脑（每轮调用，已登记的跳过）。
    func syncRegistrations(_ hub: ConnectionHub) {
        guard prefs.enabled, let token = apnsToken else { return }
        // 开发签名 = sandbox，TestFlight / App Store = production（按描述文件运行时判断，见 APNsEnvironment）
        let environment = APNsEnvironment.current
        let bundleId = Bundle.main.bundleIdentifier ?? ""
        for link in hub.links where link.status.isOnline {
            guard let api = link.api, let deviceToken = api.token else { continue }
            let key = api.baseURL.absoluteString + "|" + String(deviceToken.hashValue)
            guard registered[link.id] != key else { continue }
            registered[link.id] = key
            let id = link.id
            Task {
                do {
                    let status = try await api.registerPush(deviceToken: token, environment: environment,
                                                            bundleId: bundleId)
                    if status.apnsConfigured { configured.insert(id) } else { configured.remove(id) }
                } catch {
                    // 旧版电脑端没有 /api/push（404）：不再重试到下次启动
                    log.notice("push register failed: \(error.localizedDescription, privacy: .private)")
                    registered[id] = key + "|failed"
                }
                updateRemoteSummary()
            }
        }
    }

    private func updateRemoteSummary() {
        guard apnsToken != nil else { return }
        let ok = registered.values.filter { !$0.hasSuffix("|failed") }.count
        remote = .registered(computers: ok, configured: configured.count)
    }

    private func unregisterEverywhere() async {
        guard let token = apnsToken, let hub = SessionNotifier.hub else { return }
        for link in hub.links where link.status.isOnline {
            guard let api = link.api, api.token != nil else { continue }
            try? await api.unregisterPush(deviceToken: token)
        }
        registered = [:]
        configured = []
    }

    /// 首页注入（关总开关时去各电脑注销）。
    static weak var hub: ConnectionHub?

    // MARK: - 本地提醒

    func setViewing(_ sessionId: String, _ on: Bool) {
        let count = (viewing[sessionId] ?? 0) + (on ? 1 : -1)
        viewing[sessionId] = count > 0 ? count : nil
    }

    /// 每轮刷新后调用：比对各电脑镜像里的终端相位，发本地通知。
    func observe(_ hub: ConnectionHub, now: Date = .now) {
        SessionNotifier.hub = hub
        let viewingIds = Set(viewing.keys)
        var alerts: [SessionAlert] = []
        for link in hub.links where link.status.isOnline {
            guard let mirror = link.mirror, mirror.loaded, mirror.lastOutcome == .ok else { continue }
            alerts += tracker.observe(computerId: link.id, SessionObservation.from(mirror.state), now: now,
                                      viewing: viewingIds, prefs: prefs)
        }
        syncRegistrations(hub)
        guard authorization == .authorized || authorization == .provisional else { return }
        for alert in alerts { post(alert) }
    }

    private func post(_ alert: SessionAlert) {
        let content = UNMutableNotificationContent()
        content.title = alert.title
        content.body = alert.body
        content.sound = .default
        content.threadIdentifier = alert.sessionId
        content.userInfo = SessionAlertTarget(sessionId: alert.sessionId, computerId: alert.computerId).userInfo
            .merging(["kind": alert.kind.rawValue]) { a, _ in a }
        let request = UNNotificationRequest(identifier: alert.identifier, content: content, trigger: nil)
        UNUserNotificationCenter.current().add(request) { error in
            if let error { log.notice("post notification failed: \(error.localizedDescription, privacy: .private)") }
        }
    }

    // MARK: - 后台宽限

    /// 进后台：申请一小段后台时间，让轮询多跑几轮（系统通常给 ~30s）。
    func enteredBackground() {
        guard prefs.enabled, backgroundTask == .invalid else { return }
        backgroundTask = UIApplication.shared.beginBackgroundTask(withName: "session-alerts") { [weak self] in
            Task { @MainActor in self?.endBackgroundTask() }
        }
    }

    func becameActive() {
        endBackgroundTask()
        Task { await refreshAuthorization() }
    }

    private func endBackgroundTask() {
        guard backgroundTask != .invalid else { return }
        UIApplication.shared.endBackgroundTask(backgroundTask)
        backgroundTask = .invalid
    }

    // MARK: - 点开

    /// 把通知里的目标解析成终端路由（找不到电脑时交给终端页按会话 id 兜底）。
    func route(for target: SessionAlertTarget, hub: ConnectionHub) -> TerminalRoute {
        var sessions: [String: Set<String>] = [:]
        var titles: [String: String] = [:]
        for link in hub.links {
            let cards = link.mirror?.state.groups.flatMap(\.cards) ?? []
            sessions[link.id] = Set(cards.map(\.sessionId))
            for card in cards where card.sessionId == target.sessionId { titles[link.id] = card.displayTitle }
        }
        let computerId = target.resolveComputer(computers: hub.computers, sessionsByComputer: sessions) ?? ""
        let title = titles[computerId] ?? target.title ?? "会话"
        return TerminalRoute(sessionId: target.sessionId, title: title, computerId: computerId)
    }
}

extension SessionNotifier: UNUserNotificationCenterDelegate {
    /// 前台也弹横幅（远程推送按设置页的种类开关过滤；正在看的会话不弹）。
    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter,
                                            willPresent notification: UNNotification) async -> UNNotificationPresentationOptions {
        let info = notification.request.content.userInfo
        let session = info["sessionId"] as? String
        let kind = (info["kind"] as? String).flatMap(SessionAlertKind.init(rawValue:))
        return await MainActor.run {
            let notifier = SessionNotifier.shared
            let muted = session.map { notifier.viewing[$0] != nil } == true
                || kind.map { !notifier.prefs.allows($0) } == true
            return muted ? [] : [.banner, .list, .sound]
        }
    }

    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter,
                                            didReceive response: UNNotificationResponse) async {
        let content = response.notification.request.content
        let target = SessionAlertTarget(userInfo: content.userInfo, title: content.title)
        await MainActor.run {
            if let target { SessionNotifier.shared.pendingOpen = target }
        }
    }
}

/// 两个 App 共用的 AppDelegate：接 APNs 注册回调、启动时装好通知代理（点开通知冷启动也能路由）。
final class CCPanesAppDelegate: NSObject, UIApplicationDelegate {
    func application(_ application: UIApplication,
                     didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil) -> Bool {
        SessionNotifier.shared.install()
        return true
    }

    func application(_ application: UIApplication, didRegisterForRemoteNotificationsWithDeviceToken deviceToken: Data) {
        SessionNotifier.shared.didRegister(deviceToken: deviceToken)
        if let hub = SessionNotifier.hub { SessionNotifier.shared.syncRegistrations(hub) }
    }

    func application(_ application: UIApplication, didFailToRegisterForRemoteNotificationsWithError error: any Error) {
        SessionNotifier.shared.didFailToRegister(error)
    }
}
