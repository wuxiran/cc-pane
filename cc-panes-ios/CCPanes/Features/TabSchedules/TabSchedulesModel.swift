import Foundation
import Observation

/// 一台电脑上的全部标签定时任务（docs/127）。随连接轮询自己节流刷新；会话行的小钟、结束会话前的提醒、
/// 定时任务 sheet 都读这一份。
@MainActor
@Observable
final class TabSchedulesModel {
    enum Support: Equatable {
        /// 还没问到（没连上过）：不显示入口。
        case unknown
        case supported
        /// 旧版电脑端没有这些接口：不显示入口，也不报错。
        case unsupported
    }

    private(set) var support = Support.unknown
    private(set) var schedules: [TabSchedule] = []
    /// 最近一轮拉取失败的原因（旧版电脑端不算失败）。
    private(set) var loadError: String?

    @ObservationIgnored private let api: APIClient
    @ObservationIgnored private var lastFetch = Date.distantPast
    @ObservationIgnored private var refreshing = false
    /// 每次本机改动 +1：改动之前发出的拉取回来时已经过期，丢掉重拉。
    @ObservationIgnored private var revision = 0

    /// 平时 15 秒一轮；旧版电脑端 5 分钟再问一次（可能升级了）。
    nonisolated static let interval: TimeInterval = 15
    nonisolated static let unsupportedInterval: TimeInterval = 300

    init(api: APIClient) { self.api = api }

    var supported: Bool { support == .supported }

    func schedules(for target: TabScheduleTarget) -> [TabSchedule] {
        schedules.filter { $0.belongs(to: target) }.sorted(by: Self.order)
    }

    /// 还会触发的条数（会话行的小钟）。
    func activeCount(for target: TabScheduleTarget) -> Int {
        schedules.reduce(0) { $0 + ($1.active && $1.belongs(to: target) ? 1 : 0) }
    }

    /// 会触发的在前、按下次时间排；停着的在后。
    nonisolated static func order(_ a: TabSchedule, _ b: TabSchedule) -> Bool {
        if a.active != b.active { return a.active }
        let x = a.nextRunAt.flatMap(parseISO8601) ?? .distantFuture, y = b.nextRunAt.flatMap(parseISO8601) ?? .distantFuture
        return x != y ? x < y : a.id < b.id
    }

    // MARK: - 拉取

    /// 到期才拉，不等结果（跟着 ConnectionHub 的轮询走）。
    func refreshIfDue(now: Date = .now) {
        let wait = support == .unsupported ? Self.unsupportedInterval : Self.interval
        guard !refreshing, now.timeIntervalSince(lastFetch) >= wait else { return }
        Task { await reload() }
    }

    func reload() async {
        refreshing = true
        defer { refreshing = false }
        while true {
            let started = revision
            lastFetch = .now
            do {
                let list = try await api.tabSchedules()
                if started != revision { continue }
                if list != schedules { schedules = list }
                if support != .supported { support = .supported }
                if loadError != nil { loadError = nil }
            } catch {
                note(error)
                if support != .unsupported { loadError = error.localizedDescription }
            }
            return
        }
    }

    // MARK: - 改动（失败抛出可直接显示的错误）

    /// `id` 非空 = 修改；否则在 `target` 上新建。
    func save(_ draft: TabScheduleDraft, id: String?, target: TabScheduleTarget) async throws {
        upsert(try await call {
            if let id { return try await $0.updateTabSchedule(id, draft.request(for: nil)) }
            return try await $0.createTabSchedule(draft.request(for: target))
        })
    }

    func setEnabled(_ id: String, _ enabled: Bool) async throws {
        upsert(try await call { try await $0.setTabScheduleEnabled(id, enabled) })
    }

    func runNow(_ id: String) async throws {
        upsert(try await call { try await $0.runTabSchedule(id) })
    }

    func delete(_ id: String) async throws {
        do {
            try await call { try await $0.deleteTabSchedule(id) }
        } catch TabScheduleError.scheduleGone {
            // 别处已经删了：结果一样
        }
        remove(id)
    }

    func runs(_ id: String) async throws -> [TabScheduleRun] { try await api.tabScheduleRuns(id) }

    func preview(_ draft: TabScheduleDraft) async throws -> TabSchedulePreview {
        try await api.previewTabSchedule(draft.rule, draft.options)
    }

    private func call<T: Sendable>(_ body: @Sendable (APIClient) async throws -> T) async throws -> T {
        do {
            return try await body(api)
        } catch {
            note(error)
            throw error
        }
    }

    private func note(_ error: any Error) {
        guard error as? TabScheduleError == .unsupported else { return }
        support = .unsupported
        schedules = []
        loadError = nil
    }

    private func upsert(_ schedule: TabSchedule) {
        revision += 1
        if let index = schedules.firstIndex(where: { $0.id == schedule.id }) {
            schedules[index] = schedule
        } else {
            schedules.append(schedule)
        }
    }

    private func remove(_ id: String) {
        revision += 1
        schedules.removeAll { $0.id == id }
    }
}

// MARK: - 按会话取（各列表 / 页面共用）

extension ComputerLink {
    /// 布局镜像里这个会话 / 对话的卡。
    private func mirrorCard(_ id: String) -> MirrorCard? {
        mirror?.state.groups.lazy.flatMap(\.cards).first { $0.sessionId == id }
    }

    /// 终端会话的目标：镜像里认得就带标签 id，否则用打开时带来的信息，再不行只给会话 id。
    func scheduleTarget(terminal sessionId: String, title: String, meta: SessionShareMeta) -> TabScheduleTarget {
        let card = mirrorCard(sessionId)
        return TabScheduleTarget(computerId: id, tabId: nonEmpty(card?.tab?.tabId) ?? nonEmpty(meta.tabId), sessionId: sessionId,
                                 paneId: card?.tab?.paneId, title: card?.displayTitle ?? title, kind: .terminal,
                                 projectPath: nonEmpty(card?.projectPath) ?? nonEmpty(meta.projectPath) ?? nonEmpty(meta.cwd),
                                 cliTool: nonEmpty(card?.cliTool) ?? nonEmpty(meta.cliTool))
    }

    /// 支持定时时，`target` 上还会触发的条数；不支持为 0。
    func activeSchedules(_ target: TabScheduleTarget?) -> Int {
        target.flatMap { tabSchedules?.activeCount(for: $0) } ?? 0
    }

    var schedulesSupported: Bool { tabSchedules?.supported == true }

    /// 结束会话 / 对话前的说明，列出还会触发的定时。
    func endWarning(_ base: String, for target: TabScheduleTarget?) -> String {
        guard let target else { return base }
        return TabScheduleText.endWarning(base, schedules: tabSchedules?.schedules(for: target) ?? [], effect: target.endEffect)
    }
}

extension HomeSession {
    /// 能挂定时的目标；本机对话与 Bot 对话（没有桌面标签）为 nil。
    var scheduleTarget: TabScheduleTarget? {
        switch kind {
        case .card(let card):
            var target = card.scheduleTarget(computerId: computerId)
            target.title = title
            return target
        case .chat(let chat): return chat.scheduleTarget(computerId: computerId)
        case .local: return nil
        }
    }
}

extension AcpChatSummary {
    func scheduleTarget(computerId: String) -> TabScheduleTarget? {
        guard !isBot else { return nil }
        return TabScheduleTarget(computerId: computerId, tabId: chatId, sessionId: nil, title: displayTitle,
                                 kind: .agentChat, projectPath: nonEmpty(cwd), cliTool: nonEmpty(engineId))
    }
}
