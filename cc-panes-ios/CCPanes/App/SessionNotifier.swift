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
    /// 关注列表与提醒范围（设置 ▸ 通知、终端 ⋯「提醒我」）。
    private(set) var watch: SessionWatchBook

    @ObservationIgnored private let defaults: UserDefaults
    @ObservationIgnored private var tracker = SessionAlertTracker()
    @ObservationIgnored private var policy = LocalAlertPolicy()
    /// 电脑 id → 最近的任务绑定（认编排 worker / master；60s 一拉）。
    @ObservationIgnored private var bindings: [String: [TaskBindingSummary]] = [:]
    @ObservationIgnored private var bindingsFetchedAt: [String: Date] = [:]
    /// 电脑 id → 已上报的关注列表（变了才再报）。
    @ObservationIgnored private var watchSent: [String: PushWatchPayload] = [:]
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
        watch = defaults.data(forKey: Self.watchKey)
            .flatMap { try? JSONDecoder().decode(SessionWatchBook.self, from: $0) } ?? SessionWatchBook()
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

    // MARK: - 关注范围

    static let watchKey = "ccpanes.alerts.watch.v1"

    func setScope(_ scope: SessionAlertScope) {
        updateWatch { $0.scope = scope }
    }

    /// 在手机上打开（或启动）了这个会话：24 小时内自动关注。
    func recordOpened(computerId: String, sessionId: String) {
        guard !computerId.isEmpty else { return }
        updateWatch { $0.recordOpened(computerId: computerId, sessionId: sessionId) }
    }

    /// 终端 ⋯「提醒我」：开 / 关（覆盖自动规则）。
    func setReminder(computerId: String, sessionId: String, _ on: Bool) {
        updateWatch { $0.setReminder(computerId: computerId, sessionId: sessionId, on) }
    }

    /// 「提醒我」当前是否生效（自动关注也算）。
    func remindsMe(computerId: String, sessionId: String, resumeId: String?) -> Bool {
        let isMaster = SessionNotifier.hub.map { context(for: computerId, hub: $0).masters.contains(sessionId) } ?? false
        return watch.isWatched(computerId: computerId, sessionId: sessionId, resumeId: resumeId, isMaster: isMaster,
                               favorites: favorites(for: computerId))
    }

    private func updateWatch(_ body: (inout SessionWatchBook) -> Void) {
        var next = watch
        body(&next)
        guard next != watch else { return }
        watch = next
        if let data = try? JSONEncoder().encode(next) { defaults.set(data, forKey: Self.watchKey) }
        if let hub = SessionNotifier.hub { syncWatch(hub) }
    }

    private func favorites(for computerId: String) -> Set<String> {
        Set(FavoriteStore.shared.items.filter { $0.computerId == computerId }.map(\.resumeId))
    }

    /// 把关注列表报给每台在线电脑（远程推送按它筛选）；旧版电脑端 404 时安静跳过。
    private func syncWatch(_ hub: ConnectionHub) {
        guard prefs.enabled, apnsToken != nil else { return }
        for link in hub.links where link.status.isOnline && registered[link.id].map({ !$0.hasSuffix("|failed") }) == true {
            guard let api = link.api, api.token != nil else { continue }
            let payload = watch.payload(for: link.id, favorites: favorites(for: link.id))
            guard watchSent[link.id] != payload else { continue }
            watchSent[link.id] = payload
            Task {
                do { try await api.pushWatch(payload) } catch {
                    log.notice("push watch failed: \(error.localizedDescription, privacy: .private)")
                }
            }
        }
    }

    // MARK: - 远程推送

    private func requestRemoteToken() {
        remote = .registering
        UIApplication.shared.registerForRemoteNotifications()
    }

    func didRegister(deviceToken: Data) {
        apnsToken = deviceToken.map { String(format: "%02x", $0) }.joined()
        registered = [:]
        watchSent = [:]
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
                    syncWatch(hub)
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

    /// 某台电脑（`only`）或全部电脑刷新后调用：比对终端与 Agent 对话的相位，按关注范围筛选、限流合并后发本地通知。
    /// 只传刚刷新过的电脑：拿没更新的旧数据再观测一次，会让「离开太久重新记基线」的判断失效。
    /// 电脑端已配好远程推送（APNs）的电脑不发本地提醒：同一事件电脑端会推，避免一条事件两条通知。
    func observe(_ hub: ConnectionHub, only: ComputerLink? = nil, now: Date = .now) {
        SessionNotifier.hub = hub
        let viewingIds = Set(viewing.keys)
        var alerts: [SessionAlert] = []
        var contexts: [String: SessionAlertContext] = [:]
        for link in hub.links where link.status.isOnline && (only == nil || only === link) {
            guard let mirror = link.mirror, mirror.loaded, mirror.lastOutcome == .ok else { continue }
            let workspaces = link.workspaces?.workspaces ?? []
            var current = SessionObservation.from(mirror.state, workspaces: workspaces)
            if let chats = link.chats, chats.loaded { current += SessionObservation.from(chats.chats, workspaces: workspaces, now: now) }
            let found = tracker.observe(computerId: link.id, current, now: now,
                                        viewing: viewingIds, prefs: prefs)
            refreshBindings(link, now: now)
            let covered = remoteCovers(link.id)
            // 旧版电脑端只推终端、不推对话（列表里没有 `pendingQuestions`）：对话仍由手机自己提醒
            let chatsCovered = covered && link.chats?.chats.contains { $0.pendingQuestions != nil } == true
            let own = found.filter { $0.chat == nil ? !covered : !chatsCovered }
            guard !own.isEmpty else { continue }
            let context = context(for: link.id, hub: hub)
            // 会话标题要翻会话索引，只在真有提醒时查
            alerts += own.map { alert in
                var alert = alert
                alert.task = context.tasks[alert.sessionId] ?? alert.task
                return alert
            }
            contexts[link.id] = context
        }
        syncRegistrations(hub)
        guard prefs.enabled else { return }
        let favorites = Set(FavoriteStore.shared.items.map(\.resumeId))
        let outgoing = policy.process(alerts, context: contexts, book: watch, favorites: favorites,
                                      viewing: viewingIds, waitingChats: waitingChats(hub), now: now)
        guard authorization == .authorized || authorization == .provisional else { return }
        for alert in outgoing { post(alert) }
    }

    /// 各电脑上此刻在等你的对话（攒着的提醒发之前核对用）。离线 / 对话列表没拉到的电脑不在里面。
    private func waitingChats(_ hub: ConnectionHub) -> [String: Set<String>] {
        var out: [String: Set<String>] = [:]
        for link in hub.links where link.status.isOnline {
            guard let chats = link.chats, chats.loaded else { continue }
            out[link.id] = Set(chats.chats.filter { $0.pendingTotal > 0 }.map(\.chatId))
        }
        return out
    }

    /// 这台电脑的远程推送已就绪（登记成功 + 电脑端配了 APNs）。
    private func remoteCovers(_ computerId: String) -> Bool {
        apnsToken != nil && configured.contains(computerId)
            && registered[computerId].map { !$0.hasSuffix("|failed") } == true
    }

    /// 在跑的终端会话在做什么（会话 id → 与「会话」首页相同的标题）。
    private func tasks(_ link: ComputerLink, hub: ConnectionHub) -> [String: String] {
        Dictionary(hub.sessionRows(link).compactMap { row in
            row.live.map { ($0.sessionId, SessionHome.title($0, row: row)) }
        }, uniquingKeysWith: { a, _ in a })
    }

    /// 镜像卡 + 最近任务绑定 → 编排关系 / resume id / 标题。
    func context(for computerId: String, hub: ConnectionHub) -> SessionAlertContext {
        guard let link = hub.link(computerId), let cards = link.mirror?.state.groups.flatMap(\.cards) else {
            return SessionAlertContext()
        }
        let tasks = tasks(link, hub: hub)
        var context = SessionAlertContext()
        for card in cards where !card.isAgentChat {
            if let resume = card.tab?.resumeId { context.resumeOf[card.sessionId] = resume }
            context.titles[card.sessionId] = SessionObservation.place(card, workspaces: link.workspaces?.workspaces ?? [])
            context.tasks[card.sessionId] = SessionObservation.alertTask(tasks[card.sessionId] ?? card.displayTitle,
                                                                        folder: card.projectName)
        }
        for chat in hub.link(computerId)?.chats?.chats ?? [] {
            if let resume = chat.acpSessionId { context.resumeOf[chat.chatId] = resume }
        }
        let items = bindings[computerId] ?? []
        guard !items.isEmpty else { return context }
        context.workers = Set(items.filter { $0.isDispatched && $0.parentKey != nil }.compactMap(\.sessionId))
        let index = OrchestrationResolver.resolve(bindings: items, cards: cards, computerId: computerId, now: .now)
        context.masterOfWorker = index.masterOfWorker.mapValues(\.sessionId)
        return context
    }

    /// 提醒开着时每台电脑 60s 拉一次最近任务绑定（认 worker）。
    private func refreshBindings(_ link: ComputerLink, now: Date) {
        guard prefs.enabled, let api = link.api else { return }
        if let last = bindingsFetchedAt[link.id], now.timeIntervalSince(last) < 60 { return }
        bindingsFetchedAt[link.id] = now
        let id = link.id
        Task {
            if let items = try? await api.recentTaskBindings(limit: 200) { bindings[id] = items }
        }
    }

    private func post(_ alert: SessionAlert) {
        let content = UNMutableNotificationContent()
        content.title = alert.displayTitle
        content.body = alert.displayBody
        content.sound = .default
        content.threadIdentifier = alert.sessionId
        content.userInfo = SessionAlertTarget(sessionId: alert.sessionId, computerId: alert.computerId,
                                              chatEngineId: alert.chat?.engineId).userInfo
            .merging(["kind": alert.kind.rawValue]) { a, _ in a }
        let identifier = alert.summaryCount == nil ? alert.identifier : "summary:\(alert.computerId)"
        let request = UNNotificationRequest(identifier: identifier, content: content, trigger: nil)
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

    /// 点开通知后是否已可以跳转（见 `NotificationOpenGate`）。
    func openStep(for target: SessionAlertTarget, hub: ConnectionHub, elapsed: TimeInterval) -> NotificationOpenGate.Step {
        let resolved = target.resolveComputer(computers: hub.computers, sessionsByComputer: [:])
        let links = hub.links.map { link in
            let sessions: Set<String>? = if target.chatEngineId != nil {
                link.chats.flatMap { $0.loaded ? Set($0.chats.map(\.chatId)) : nil }
            } else {
                link.mirror.flatMap { mirror in
                    mirror.loaded ? Set(mirror.state.groups.flatMap(\.cards).map(\.sessionId)) : nil
                }
            }
            return NotificationOpenGate.Link(id: link.id, online: link.status.isOnline, sessions: sessions)
        }
        return NotificationOpenGate.step(target: target, resolvedComputer: resolved, links: links, elapsed: elapsed)
    }

    /// 把通知里的目标解析成要打开的页面：Agent 对话 → 对话页，其余 → 终端页。
    func route(for target: SessionAlertTarget, hub: ConnectionHub) -> HomeDestination {
        if let engineId = target.chatEngineId { return .chat(chatRoute(for: target, engineId: engineId, hub: hub)) }
        return .terminal(terminalRoute(for: target, hub: hub))
    }

    private func chatRoute(for target: SessionAlertTarget, engineId: String, hub: ConnectionHub) -> ChatRoute {
        let chats = Dictionary(hub.links.map { ($0.id, $0.chats?.chats ?? []) }, uniquingKeysWith: { a, _ in a })
        let computerId = target.resolveComputer(computers: hub.computers,
                                                sessionsByComputer: chats.mapValues { Set($0.map(\.chatId)) }) ?? ""
        let live = chats[computerId]?.first { $0.chatId == target.sessionId }
        return ChatRoute(chatId: target.sessionId, title: live?.displayTitle ?? target.title ?? "对话",
                         engineId: live?.engineId ?? engineId, computerId: computerId)
    }

    /// 找不到电脑时交给终端页按会话 id 兜底。
    private func terminalRoute(for target: SessionAlertTarget, hub: ConnectionHub) -> TerminalRoute {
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

// 必须用完成回调版本、并在主线程调完成回调：`async` 版本的 nonisolated 方法在协作线程池上结束，
// 系统随后在那个线程上调 ObjC 完成回调；App 从后台 / 冷启动被通知拉起时，UIKit 在完成回调里更新状态恢复快照
// （`_updateStateRestorationArchiveForBackgroundEvent` → `_performBlockAfterCATransactionCommitSynchronizes`），
// 非主线程直接断言 abort——点通知 App 一闪就崩，自然到不了会话（前台点不走这条路，所以只有前台正常）。
extension SessionNotifier: UNUserNotificationCenterDelegate {
    /// 前台也弹横幅（远程推送按设置页的种类开关过滤；正在看的会话不弹）。
    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter,
                                            willPresent notification: UNNotification,
                                            withCompletionHandler completionHandler: @escaping @Sendable (UNNotificationPresentationOptions) -> Void) {
        let info = notification.request.content.userInfo
        let session = info["sessionId"] as? String
        let kind = (info["kind"] as? String).flatMap(SessionAlertKind.init(rawValue:))
        let isTransfer = (info["type"] as? String) == "transfer"
        DispatchQueue.main.async {
            MainActor.assumeIsolated {
                if isTransfer {
                    // 电脑发来文件：前台照常横幅，并立刻拉收件箱开始下载
                    TransferCenter.shared.pushReceived()
                    completionHandler([.banner, .list, .sound])
                    return
                }
                let notifier = SessionNotifier.shared
                let muted = session.map { notifier.viewing[$0] != nil } == true
                    || kind.map { !notifier.prefs.allows($0) } == true
                completionHandler(muted ? [] : [.banner, .list, .sound])
            }
        }
    }

    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter,
                                            didReceive response: UNNotificationResponse,
                                            withCompletionHandler completionHandler: @escaping @Sendable () -> Void) {
        let content = response.notification.request.content
        let target = SessionAlertTarget(userInfo: content.userInfo, title: content.title)
        let isTransfer = (content.userInfo["type"] as? String) == "transfer"
        DispatchQueue.main.async {
            MainActor.assumeIsolated {
                if isTransfer {
                    TransferCenter.shared.openRequested = true
                    TransferCenter.shared.pushReceived()
                } else if let target { SessionNotifier.shared.pendingOpen = target }
                completionHandler()
            }
        }
    }
}

#if DEBUG
extension SessionNotifier {
    /// 调试（UI 测试用）：
    /// - `-enableSessionAlerts YES`：启动即打开提醒总开关（弹系统授权框）；
    /// - `-debugAlertSession <会话 id> -debugAlertDelay <秒>`：授权后排一条本地会话提醒，N 秒后弹出
    ///   （带 `-debugAlertChatEngine <引擎 id>` 则按 Agent 对话发；userInfo 与真实提醒相同，供「点通知打开会话」的前台 / 后台 / 冷启动测试）。
    func debugLaunchHooks(_ defaults: UserDefaults = .standard) {
        guard defaults.bool(forKey: "enableSessionAlerts") else { return }
        let session = defaults.string(forKey: "debugAlertSession")
        let delay = max(1, defaults.double(forKey: "debugAlertDelay"))
        Task {
            await setEnabled(true)
            guard let session else { return }
            let content = UNMutableNotificationContent()
            content.title = "调试提醒"
            content.body = "需要你输入"
            content.sound = .default
            content.threadIdentifier = session
            content.userInfo = SessionAlertTarget(sessionId: session, chatEngineId: defaults.string(forKey: "debugAlertChatEngine"))
                .userInfo.merging(["kind": SessionAlertKind.waiting.rawValue]) { a, _ in a }
            let trigger = UNTimeIntervalNotificationTrigger(timeInterval: delay, repeats: false)
            let center = UNUserNotificationCenter.current()
            center.removeAllDeliveredNotifications()
            let request = UNNotificationRequest(identifier: "debug:\(session):\(UUID().uuidString)", content: content,
                                                trigger: trigger)
            do { try await center.add(request) } catch { log.notice("debug alert failed: \(error.localizedDescription)") }
            log.notice("debug alert scheduled in \(delay)s, auth=\(self.authorization.rawValue)")
        }
    }
}
#endif

/// 两个 App 共用的 AppDelegate：接 APNs 注册回调、启动时装好通知代理（点开通知冷启动也能路由）。
final class CCPanesAppDelegate: NSObject, UIApplicationDelegate {
    func application(_ application: UIApplication,
                     didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil) -> Bool {
        SessionNotifier.shared.install()
        #if DEBUG
        SessionNotifier.shared.debugLaunchHooks()
        #endif
        return true
    }

    func application(_ application: UIApplication, didRegisterForRemoteNotificationsWithDeviceToken deviceToken: Data) {
        SessionNotifier.shared.didRegister(deviceToken: deviceToken)
        if let hub = SessionNotifier.hub { SessionNotifier.shared.syncRegistrations(hub) }
    }

    func application(_ application: UIApplication, didFailToRegisterForRemoteNotificationsWithError error: any Error) {
        SessionNotifier.shared.didFailToRegister(error)
    }

    /// 文件传输的后台 URLSession（下载 / 分享扩展的上传）在 App 不在前台时完成：重建会话接住结果。
    func application(_ application: UIApplication, handleEventsForBackgroundURLSession identifier: String,
                     completionHandler: @escaping () -> Void) {
        nonisolated(unsafe) let completion = completionHandler
        BackgroundTransferTransport.shared.handleEvents(identifier: identifier) { completion() }
    }

    /// `content-available` 推送（电脑发来文件）：后台被唤醒时拉收件箱、把下载交给后台会话。
    func application(_ application: UIApplication, didReceiveRemoteNotification userInfo: [AnyHashable: Any],
                     fetchCompletionHandler completionHandler: @escaping (UIBackgroundFetchResult) -> Void) {
        guard (userInfo["type"] as? String) == "transfer", let hub = TransferCenter.shared.hub ?? SessionNotifier.hub else {
            completionHandler(.noData)
            return
        }
        nonisolated(unsafe) let completion = completionHandler
        Task { @MainActor in
            await TransferCenter.shared.poll(hub)
            completion(.newData)
        }
    }
}
