import Foundation
import Observation
import UIKit

/// 一台电脑的常驻连接：择优地址 + 鉴权 + 该电脑的列表模型（对话 / 工作区 / 镜像）。
/// 只做 REST；WebSocket 仍只在打开的对话 / 终端页上建立。
@MainActor
@Observable
final class ComputerLink: Identifiable {
    enum Status: Equatable {
        case connecting
        case online
        case offline
        /// 设备令牌被拒：需重新配对。
        case unauthorized
        /// 服务端要求账号密码（Cookie 登录未完成）。
        case needsLogin
        case failed(String)

        var isOnline: Bool { self == .online }

        var label: String {
            switch self {
            case .connecting: "连接中"
            case .online: "在线"
            case .offline: "离线"
            case .unauthorized: "令牌失效"
            case .needsLogin: "需要登录"
            case .failed: "连接失败"
            }
        }
    }

    let id: String
    private(set) var status: Status = .connecting
    private(set) var api: APIClient?
    private(set) var auth: AuthStatus?
    private(set) var via: AddressBook.Kind?
    /// `/api/device/info`（机器名、版本）。
    private(set) var info: DeviceInfo?
    private(set) var chats: ChatListModel?
    private(set) var workspaces: WorkspacesModel?
    private(set) var mirror: MirrorModel?
    /// 标签定时任务（docs/127）；旧版电脑端没有接口时 `supported` 为 false，入口全部隐藏。
    private(set) var tabSchedules: TabSchedulesModel?
    /// 连续失败次数（退避用）与下次重试时间。
    private(set) var failures = 0
    private(set) var nextAttempt = Date.distantPast
    /// 在线期间连续刷新失败（非网络错）的次数；到 `maxRefreshFailures` 即降级重连。
    private(set) var refreshFailures = 0
    /// 在线期间连续网络失败（请求超时 / 探测不通）的次数；到 `maxNetworkFailures` 才判离线。
    private(set) var networkFailures = 0
    /// 在线连接被要求重新择优（refreshAll 遇到 linkFailing）。
    private(set) var reconnectRequested = false
    @ObservationIgnored private var connecting = false

    /// 在线时连续几轮刷新失败就判离线、重新择优地址。
    nonisolated static let maxRefreshFailures = 3
    /// 一次超时说明不了什么（电脑忙、刚回前台、换网那一下）：连续这么多次才显示离线，之前只悄悄重新择优。
    nonisolated static let maxNetworkFailures = 3

    init(id: String) { self.id = id }

    var canWrite: Bool { auth?.canWrite ?? false }
    /// 这台电脑的 CC-Panes 还没有对话（ACP）接口。
    var chatsUnsupported: Bool { chats?.unsupported == true }
    /// 电脑可达，但桌面端 CC-Panes 没在运行（对话 503）。
    var hostDown: Bool { chats?.hostUnavailable == true }
    /// 电脑端布局里有这个 chatId 的 Agent 对话标签（镜像卡）——用来区分「还没开始」与「真的不在了」。
    func hasDesktopChatTab(_ chatId: String) -> Bool {
        mirror?.state.groups.contains { $0.cards.contains { $0.chat?.chatId == chatId } } == true
    }

    /// 已连上但镜像连着几轮没拉到（网络抖动 / 电脑休眠）；只失败一次不算。
    var linkFailing: Bool {
        status == .online && mirror?.lastRefreshFailed == true && refreshFailures + networkFailures >= 2
    }

    /// 退避：2s、4s、8s… 封顶 60s。
    nonisolated static func backoff(failures: Int) -> TimeInterval {
        min(60, 2 * pow(2, Double(max(0, failures - 1))))
    }

    func connect(_ computer: Computer, vault: TokenVault, probe: @escaping AddressProbe.Probe,
                 mocks: ConnectionHub.Mocks, onInfo: @escaping @MainActor (String, URL, DeviceInfo?) -> Void) async {
        guard !connecting else { return }
        connecting = true
        defer { connecting = false }
        reconnectRequested = false
        if status != .online { status = .connecting }
        guard let url = await AddressProbe.pickBest(computer.addresses, probe: probe) else {
            networkFailed()
            return
        }
        let token = computer.tokenAccount.flatMap(vault.token(for:))
        if computer.isPaired && token == nil { return fail(.unauthorized) }
        let id = self.id
        // 地址没变就沿用原来的客户端：已经建好的连接可以接着用
        let current = api.flatMap { $0.baseURL == url && $0.token == token ? $0 : nil }
        let client = current ?? APIClient(baseURL: url, token: token) { [weak self] in
            Task { @MainActor in self?.fail(.unauthorized) }
        }
        do {
            let auth = try await client.authStatus()
            if token != nil && !auth.authenticated { return fail(.unauthorized) }
            if !auth.authenticated { return fail(.needsLogin) }
            self.auth = auth
            via = AddressBook.kind(of: url)
            // 同一地址已在用就沿用模型（保留滚动 / 预览）；地址变了（局域网 ↔ Tailscale）才重建。
            if current == nil {
                api = client
                let chats = ChatListModel(service: mocks.acp && mocks.ownerId == id
                                          ? MockAcpService.shared : AcpEnvironment.live(api: client))
                chats.computerId = id
                self.chats = chats
                workspaces = WorkspacesModel(api: client, mock: mocks.mirror && mocks.ownerId == id)
                mirror = MirrorModel(api: client, chatService: chats.service, mock: mocks.mirror && mocks.ownerId == id)
                tabSchedules = TabSchedulesModel(api: client)
            }
            status = .online
            failures = 0
            refreshFailures = 0
            networkFailures = 0
            nextAttempt = .distantFuture
        } catch {
            if RefreshOutcome.of(error) == .network { networkFailed() } else { fail(.offline) }
            return
        }
        // 机器名、版本不影响使用：不让列表等它
        Task {
            let found = try? await client.deviceInfo()
            guard self.api === client else { return }
            if let found { info = found }
            onInfo(id, url, found)
        }
    }

    /// 按 tab 刷新该电脑的数据。
    /// 刷新后按结果判健康度：网络错连续 `maxNetworkFailures` 次、其他失败连续 `maxRefreshFailures` 轮才降级。
    func refresh(_ parts: Set<ConnectionHub.Part>) async {
        guard status == .online else { return }
        // 自己节流、不等它跑完，结果也不计入连接健康度
        if !parts.isDisjoint(with: [.mirror, .chats]) { tabSchedules?.refreshIfDue() }
        let chats = parts.contains(.chats) ? self.chats : nil
        let workspaces = parts.contains(.workspaces) ? self.workspaces : nil
        let mirror = parts.contains(.mirror) ? self.mirror : nil
        await withTaskGroup(of: Void.self) { group in
            if let chats { group.addTask { await chats.reload() } }
            if let workspaces { group.addTask { await workspaces.reload() } }
            if let mirror { group.addTask { await mirror.refresh() } }
        }
        let outcomes = [chats?.lastOutcome, workspaces?.lastOutcome, mirror?.lastOutcome].compactMap { $0 }
        recordRefresh(RefreshOutcome.combine(outcomes))
    }

    /// 在线连接的健康度记账。降级 = 置 offline 并立即到期，下一轮 reconnectDue 重新择优地址
    /// （局域网 ↔ Tailscale 切换、电脑休眠后都靠这一步回到正确线路）。
    func recordRefresh(_ outcome: RefreshOutcome) {
        guard status == .online else { return } // 令牌失效等已在别处改了状态
        switch outcome {
        case .skipped: return
        case .ok:
            refreshFailures = 0
            networkFailures = 0
        case .network: networkFailed()
        case .failed:
            refreshFailures += 1
            if refreshFailures >= Self.maxRefreshFailures { demote() }
        }
    }

    /// 是否该在这一轮（重新）连接：离线到期，或在线但被要求重新择优。
    func isDue(at now: Date) -> Bool {
        (!status.isOnline || reconnectRequested) && nextAttempt <= now
    }

    func markDue() { nextAttempt = .distantPast }

    /// 在线但链路可疑：保留当前模型（画面不清空），下一轮强制重新择优。
    func requestReconnect() {
        reconnectRequested = true
        markDue()
    }

    #if DEBUG
    /// 单测：不经网络直接置状态。
    func setStatusForTesting(_ next: Status) { status = next }
    #endif

    /// 一次网络失败。在线时先保留画面、下一轮重新择优，连着失败才判离线；本来就没连上的照常退避。
    private func networkFailed() {
        guard status == .online else { return fail(.offline) }
        networkFailures += 1
        if networkFailures >= Self.maxNetworkFailures { demote() } else { requestReconnect() }
    }

    private func demote() {
        refreshFailures = 0
        networkFailures = 0
        status = .offline
        markDue()
    }

    private func fail(_ next: Status) {
        status = next
        failures += 1
        // 令牌失效 / 需要登录不自动重试（重试也是同样结果），等用户处理
        nextAttempt = (next == .unauthorized || next == .needsLogin)
            ? .distantFuture
            : Date().addingTimeInterval(Self.backoff(failures: failures))
    }
}

/// 所有「保持连接」电脑的常驻连接。按可见 tab 刷新：可见 tab 的数据 5s 一轮，
/// 角标所需数据（对话待审批、终端等待输入）30s 一轮，工作区只在可见时 30s 一轮；离线电脑指数退避重连。
@MainActor
@Observable
final class ConnectionHub {
    enum Part: Hashable, Sendable { case chats, workspaces, mirror }

    struct Mocks: Sendable {
        var acp = false
        var mirror = false
        /// mock 数据只挂在第一台电脑上，免得多台电脑各显示一份同样的样例。
        var ownerId: String?
    }

    private(set) var links: [ComputerLink] = []
    /// 电脑 id → 显示名（已去重）。
    private(set) var names: [String: String] = [:]
    private(set) var computers: [Computer] = []
    var visibleTab: HomeTab = .chat
    let contacts: ContactsModel
    /// 手机本地的会话标记（做完未读 / 置顶 / 归档 / 稍后提醒）。
    let marks: SessionMarks

    @ObservationIgnored private let vault: TokenVault
    @ObservationIgnored private let probe: AddressProbe.Probe
    @ObservationIgnored private var mocks: Mocks
    @ObservationIgnored var onInfo: @MainActor (String, URL, DeviceInfo?) -> Void = { _, _, _ in }
    @ObservationIgnored private var tick = 0
    @ObservationIgnored private let mockAddress: String?
    /// 多窗口（iPad Stage Manager / 分屏）：每个窗口各自 `run`，但只有一个窗口驱动轮询，别的窗口待命。
    @ObservationIgnored private var loopOwner: UUID?
    /// 各窗口当前可见的 tab（刷新哪些数据按并集算）。
    @ObservationIgnored private var sceneTabs: [UUID: HomeTab] = [:]
    /// 每台电脑各跑各的：一台慢 / 没响应（请求最长等 15s）不耽误别的。同一台同时只有一轮在跑。
    @ObservationIgnored private var updates: [String: Task<Void, Never>] = [:]
    /// 上一轮还没跑完时又轮到要刷新的部分，留给下一轮。
    @ObservationIgnored private var wanted: [String: Set<Part>] = [:]
    @ObservationIgnored private var contactsUpdate: Task<Void, Never>?
    @ObservationIgnored private var transfersUpdate: Task<Void, Never>?

    init(vault: TokenVault, probe: @escaping AddressProbe.Probe, defaults: UserDefaults = .standard,
         contactsService: (any ContactsService)? = nil, network: NetworkMonitor? = nil) {
        self.vault = vault
        self.probe = probe
        mocks = Mocks(acp: defaults.bool(forKey: "acpMock"), mirror: defaults.bool(forKey: "mockMirror"))
        // mock 优先挂在 `-directAddress` 的第一个地址那台电脑上
        mockAddress = defaults.string(forKey: "directAddress")?.split(separator: ",").first
            .flatMap { AddressBook.normalize(String($0))?.absoluteString }
        let box = HubBox()
        let service = contactsService ?? (defaults.bool(forKey: "mockContacts")
            ? MockContactsService.shared
            : LiveContactsService(resolver: { id in await MainActor.run { box.hub?.client(for: id) } },
                                  deviceName: UIDevice.current.name))
        contacts = ContactsModel(service: service)
        marks = SessionMarks(defaults: defaults)
        box.hub = self
        network?.addListener { [weak self] event in
            guard let self else { return false }
            if event == .recovered {
                self.markLinksForNetworkChange()
                for link in self.links { _ = self.update(link) }
            }
            return true
        }
    }

    /// 网络恢复 / 换路（Wi-Fi ↔ 蜂窝、Tailscale 起落）：离线电脑立即重连，在线电脑下一轮重新择优地址
    /// （换网后原来的局域网地址可能已不通、该走 Tailscale，反之亦然）。
    func markLinksForNetworkChange() {
        for link in links {
            // 令牌失效 / 需要登录：换网也是同样结果，等用户处理
            if link.status == .unauthorized || link.status == .needsLogin { continue }
            if link.status.isOnline { link.requestReconnect() } else { link.markDue() }
        }
    }

    var enabled: [Computer] { computers.filter(\.isEnabled) }

    func link(_ id: String) -> ComputerLink? { links.first { $0.id == id } }
    func name(_ id: String) -> String { names[id] ?? "电脑" }
    func computer(_ id: String) -> Computer? { computers.first { $0.id == id } }

    /// 地址簿变化：为「保持连接」的电脑建连接，关掉的 / 删掉的断开。
    func sync(_ computers: [Computer]) {
        self.computers = computers
        names = ComputerNaming.displayNames(computers)
        let wanted = computers.filter(\.isEnabled).map(\.id)
        if mocks.ownerId == nil || !wanted.contains(mocks.ownerId ?? "") {
            let preferred = computers.first { $0.isEnabled && mockAddress.map($0.addresses.contains) == true }
            mocks.ownerId = preferred?.id ?? wanted.first
        }
        let existing = Dictionary(uniqueKeysWithValues: links.map { ($0.id, $0) })
        links = wanted.map { existing[$0] ?? ComputerLink(id: $0) }
    }

    /// 常驻循环（首页 / 会话窗口存活期间）。多个窗口同时调用时只有一个真正轮询（连接全局共享、不重复建连），
    /// 它关掉后下一轮由别的窗口接手。
    func run(scene: UUID = UUID()) async {
        defer {
            if loopOwner == scene { loopOwner = nil }
            sceneTabs[scene] = nil
        }
        while !Task.isCancelled {
            if loopOwner == nil { loopOwner = scene }
            // 后台会被系统挂起，发到一半的请求回来全是失败；回前台时 `refreshAll` 立即补一轮
            if loopOwner == scene, UIApplication.shared.applicationState != .background { beginCycle() }
            try? await Task.sleep(for: .seconds(5))
        }
    }

    /// 某个窗口切到了哪个 tab（iPhone 只有一个窗口，等价于直接设 visibleTab）。
    func setVisible(_ tab: HomeTab, scene: UUID) {
        sceneTabs[scene] = tab
        visibleTab = tab
    }

    /// 当前驱动轮询的窗口（测试用）。
    var pollingScene: UUID? { loopOwner }

    /// 全部窗口可见 tab 的并集；还没有窗口登记时用 visibleTab。
    var visibleTabs: Set<HomeTab> { sceneTabs.isEmpty ? [visibleTab] : Set(sceneTabs.values) }

    /// 一轮并等它跑完（测试用；常驻循环用 `beginCycle`，不等慢的那台）。
    func cycle() async {
        for task in beginCycle() { await task.value }
    }

    /// 开始一轮：每台电脑各自到期重连、刷新可见 tab 的数据。上一轮还没跑完的电脑这轮跳过。
    @discardableResult
    func beginCycle() -> [Task<Void, Never>] {
        tick += 1
        let visible = visibleTabs
        var parts = Self.parts(for: visible)
        if tick % 6 == 1 { parts.formUnion([.chats, .mirror]) } // 角标数据 30s 兜底
        // 会话提醒开着时终端 / 对话状态 10s 一轮（不在对应 tab 也要看到跃迁）
        if SessionNotifier.shared.prefs.enabled, tick % 2 == 0 { parts.formUnion([.chats, .mirror]) }
        if visible.contains(.workspace) || visible.contains(.sessions), tick % 6 != 1 { parts.remove(.workspaces) }
        if tick == 1 { parts.insert(.workspaces) }
        let contactsEvery = !visible.isDisjoint(with: [.contacts, .search, .me]) ? 2 : 6
        var tasks = links.map { update($0, parts) }
        if tick == 1 || tick % contactsEvery == 0 { tasks.append(updateContacts()) }
        // 文件传输收件箱：15s 一轮（推送到达时另行立即拉）
        if tick % 3 == 1, transfersUpdate == nil {
            let task = Task {
                await TransferCenter.shared.poll(self)
                transfersUpdate = nil
            }
            transfersUpdate = task
            tasks.append(task)
        }
        return tasks
    }

    /// 更新一台电脑：到期就（重新）连接，在线就刷新 `parts`，然后立即用新数据记标记 / 发提醒。
    /// 这台还在跑上一轮时不叠加，要刷新的部分记下来下一轮补。
    private func update(_ link: ComputerLink, _ parts: Set<Part> = []) -> Task<Void, Never> {
        let id = link.id
        wanted[id, default: []].formUnion(parts)
        if let running = updates[id] { return running }
        let task = Task {
            if link.isDue(at: Date()), let computer = computer(id) {
                await link.connect(computer, vault: vault, probe: probe, mocks: mocks, onInfo: onInfo)
            }
            if link.status.isOnline, let parts = wanted.removeValue(forKey: id), !parts.isEmpty {
                await link.refresh(parts)
                if parts.contains(.mirror) {
                    observeMarks(link)
                    SessionNotifier.shared.observe(self, only: link)
                }
            }
            updates[id] = nil
        }
        updates[id] = task
        return task
    }

    /// 等正在跑的那轮结束，再完整刷新一次（用户主动刷新 / 重连）。
    private func updateNow(_ link: ComputerLink) async {
        await updates[link.id]?.value
        await update(link, [.chats, .workspaces, .mirror]).value
    }

    private func updateContacts() -> Task<Void, Never> {
        if let contactsUpdate { return contactsUpdate }
        // 通讯录分组头用去重后的显示名
        let computers = enabled.map { computer in
            var named = computer
            named.name = name(computer.id)
            return named
        }
        let task = Task {
            await contacts.reload(computers: computers, currentId: nil)
            contactsUpdate = nil
        }
        contactsUpdate = task
        return task
    }

    /// 下拉刷新 / 回前台：立即重连所有离线电脑并刷新全部数据。
    func refreshAll() async {
        for link in links {
            if !link.status.isOnline { link.markDue() } else if link.linkFailing { link.requestReconnect() }
        }
        var tasks = links.map { link in Task { await updateNow(link) } }
        tasks.append(updateContacts())
        for task in tasks { await task.value }
    }

    func reconnect(_ id: String) async {
        guard let link = link(id) else { return }
        await updates[id]?.value
        link.requestReconnect()
        await updateNow(link)
    }

    /// 镜像拉取成功：把这一轮的相位喂给会话标记（跑完 → 做完未读、稍后提醒到点、剪枝）。
    private func observeMarks(_ link: ComputerLink) {
        guard link.status.isOnline, let mirror = link.mirror, mirror.loaded, mirror.lastOutcome == .ok else { return }
        let cards = mirror.liveCards // 藏起来的也在首页上，标记要跟着留
        marks.observe(computerId: link.id, cards: cards, chats: link.chats.flatMap { $0.loaded ? $0.chats : nil } ?? [])
        #if DEBUG
        if link.id == mocks.ownerId, mocks.mirror { marks.seedForDebug(computerId: link.id, cards: cards) }
        #endif
    }

    nonisolated static func parts(for tabs: Set<HomeTab>) -> Set<Part> {
        tabs.reduce(into: Set<Part>()) { $0.formUnion(parts(for: $1)) }
    }

    nonisolated static func parts(for tab: HomeTab) -> Set<Part> {
        switch tab {
        case .chat: [.chats]
        case .contacts: []
        case .terminal: [.mirror]
        case .workspace: [.workspaces, .mirror]
        case .search: [.chats, .mirror]
        case .sessions: [.chats, .mirror, .workspaces]
        case .me: [.chats, .mirror]
        }
    }

    /// 通讯录取某台电脑的已连客户端（离线 = nil）。
    func client(for id: String) -> (APIClient, AddressBook.Kind)? {
        guard let link = link(id), link.status.isOnline, let api = link.api else { return nil }
        return (api, link.via ?? AddressBook.kind(of: api.baseURL))
    }

    // MARK: - 聚合

    var onlineCount: Int { links.filter(\.status.isOnline).count }
    /// 「保持连接」却连不上 / 被拒的电脑。
    var troubled: [ComputerLink] { links.filter { !$0.status.isOnline && $0.status != .connecting } }
    var chatPending: Int { links.reduce(0) { $0 + ($1.chats?.pendingNonBot ?? 0) } }
    var terminalWaiting: Int { links.reduce(0) { $0 + ($1.mirror?.state.waitingCount ?? 0) } }
    /// 「终端」tab 角标：等待输入 + 做完未读的终端会话（同一会话只算一次，归档 / 稍后提醒中的不算）。
    var terminalBadge: Int {
        let book = marks.book, now = Date.now
        return links.reduce(0) { sum, link in
            sum + book.badgeCount(computerId: link.id, cards: link.mirror?.liveCards ?? [], now: now)
        }
    }
    /// 做完未看的 Agent 对话。
    var chatUnread: Int {
        let book = marks.book, now = Date.now
        return links.reduce(0) { $0 + book.unreadChats(computerId: $1.id, chats: $1.chats?.chats ?? [], now: now) }
    }
}

/// 打破 hub ↔ 通讯录服务的初始化环。
private final class HubBox: @unchecked Sendable {
    @MainActor weak var hub: ConnectionHub?
}

/// 一轮刷新的结果（连接健康度）。`.network` = 传输层失败（超时 / 断网 / 拒连），
/// `.failed` = 服务端可达但请求失败（5xx、解码错…），`.skipped` = 本轮没拉任何东西。
enum RefreshOutcome: Equatable, Sendable {
    case ok, failed, network, skipped

    static func of(_ error: any Error) -> RefreshOutcome {
        if let api = error as? APIError, api.isNetwork { return .network }
        if error is URLError { return .network }
        return .failed
    }

    /// 多个部分合并：任一网络错 → network；否则任一成功 → ok（链路是通的）；否则有失败 → failed。
    static func combine(_ outcomes: [RefreshOutcome]) -> RefreshOutcome {
        if outcomes.contains(.network) { return .network }
        if outcomes.contains(.ok) { return .ok }
        if outcomes.contains(.failed) { return .failed }
        return .skipped
    }
}
