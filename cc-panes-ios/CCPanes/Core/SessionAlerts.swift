import Foundation

/// 会话提醒的种类（与电脑端推送 `kind` 字段同名：finished / waiting / exited）。
enum SessionAlertKind: String, CaseIterable, Sendable, Identifiable {
    case finished, waiting, exited

    var id: String { rawValue }

    /// 设置页开关文案。
    var settingLabel: String {
        switch self {
        case .finished: "做完一轮"
        case .waiting: "等你输入 / 审批"
        case .exited: "退出 / 出错"
        }
    }
}

/// 一条应发出的提醒（纯数据，`SessionNotifier` 负责真正投递）。
struct SessionAlert: Equatable, Sendable {
    var computerId: String
    var sessionId: String
    /// 在哪：「工作空间 · 项目」。
    var title: String
    /// 哪件事：会话标题（nil = 不知道，正文只写状态）。
    var task: String? = nil
    var kind: SessionAlertKind
    var exitCode: Int?
    /// 编排 worker 冒泡到 master：涉及的 worker 数（nil = 会话自己的事件）。
    var workerCount: Int? = nil
    /// 冒泡的 worker 是出错（否则 = 等你处理）。
    var workersFailed = false
    /// 冷却期内攒了多个会话、合成一条时的会话数。
    var summaryCount: Int? = nil
    /// 非 nil = Agent 对话（sessionId 是 chatId，点开进对话页）。
    var chat: SessionAlertChat? = nil
    /// 这一轮以 API 错误结束（电脑端 `error`），需要重启会话或换运行配置。
    var errored = false

    /// 通知标题（worker 冒泡：「编排 · master」；合并：「N 个会话有更新」）。
    var displayTitle: String {
        if let summaryCount { return "\(summaryCount) 个会话有更新" }
        return workerCount == nil ? title : "编排 · \(title)"
    }

    /// 通知正文（合并时带上最急那条的会话名）。
    var displayBody: String {
        let state = workerCount.map { "\(task == nil ? "" : "有 ")\($0) 个 worker \(workersFailed ? "出错了" : "等你处理")" } ?? body
        let own = task.map { "「\($0)」\(state)" } ?? state
        if summaryCount != nil { return "\(workerCount == nil ? title : "编排 · " + title)：\(own)" }
        return own
    }

    /// 状态短句：与电脑端 APNs 推送同一套措辞。
    var body: String {
        switch kind {
        case .finished: "做完了"
        case .waiting where errored: "出错了，需要重启或换运行配置"
        case .waiting: chat.map { $0.questionsOnly ? "有问题等你回答" : "需要你审批" } ?? "需要你输入"
        case .exited: exitCode.map { "已退出（\($0)）" } ?? "已退出"
        }
    }

    /// 通知请求 id = 电脑端 `apns-collapse-id`（`会话:种类`）：同一事件的本地 / 远程通知互相覆盖，不重复。
    var identifier: String { "\(sessionId):\(kind.rawValue)" }
}

/// 提醒所属的 Agent 对话。
struct SessionAlertChat: Equatable, Sendable {
    var engineId: String
    /// 等的全是提问（没有审批）。
    var questionsOnly = false
}

/// 设置：总开关 + 每种提醒的开关（UserDefaults）。
struct SessionAlertPrefs: Equatable, Sendable {
    static let enabledKey = "ccpanes.alerts.enabled"
    static func kindKey(_ kind: SessionAlertKind) -> String { "ccpanes.alerts." + kind.rawValue }

    var enabled = false
    var kinds: Set<SessionAlertKind> = Set(SessionAlertKind.allCases)

    func allows(_ kind: SessionAlertKind) -> Bool { enabled && kinds.contains(kind) }

    static func load(_ defaults: UserDefaults = .standard) -> SessionAlertPrefs {
        var prefs = SessionAlertPrefs(enabled: defaults.bool(forKey: enabledKey))
        for kind in SessionAlertKind.allCases where defaults.object(forKey: kindKey(kind)) as? Bool == false {
            prefs.kinds.remove(kind)
        }
        return prefs
    }
}

/// 喂给跟踪器的一条会话观测（来自镜像卡）。
struct SessionObservation: Equatable, Sendable {
    var sessionId: String
    var title: String
    var task: String? = nil
    var phase: SessionPhase
    var exitCode: Int?
    /// 最后一次输出（电脑端 `lastOutputAt`）；nil = 不知道（当旧会话）。
    var lastOutputAt: Date? = nil
    /// 等你处理的条数（Agent 对话；终端恒为 0）：已经在等、又多来一条也要提醒。
    var pending = 0
    var chat: SessionAlertChat? = nil
}

/// 手机端状态轮询的跃迁检测（纯逻辑）：口径与电脑端 `push/watcher.rs` 一致——
/// - running → idle 且这一轮至少 `minTurn`：做完了（太短的多半是斜杠命令）；waiting → idle 不算；
/// - 任意 → waiting：需要输入；任意 → exited：退出；
/// - 第一次看到的会话只记基线；同一会话 `repeatWindow` 内只提醒一次（退出不受限）；
/// - 正在看的会话、关掉的种类不提醒（但相位照样记账）；
/// - 旧会话不提醒：跃迁时最后一次输出已超过 `staleOutput`（或没有输出时间）只记账；
///   一台电脑两次观测间隔超过 `maxGap`（App 在后台待了很久、断线重连、镜像重同步）→ 这台电脑全部重新记基线，
///   不把「离开期间发生的变化」当成刚发生的事补发。
struct SessionAlertTracker: Sendable {
    static let staleOutput: TimeInterval = 30 * 60
    static let maxGap: TimeInterval = 60
    static let minTurn: TimeInterval = 30
    static let repeatWindow: TimeInterval = 60
    /// 空闲 → 等输入（没经过「忙」）的抖动：上次提醒后这段时间内不再报。
    static let flapWindow: TimeInterval = 600

    private struct Tracked: Sendable {
        var phase: SessionPhase
        var runningSince: Date?
        var lastAlert: Date?
        var pending = 0
    }

    private var sessions: [String: Tracked] = [:]
    private var lastObserved: [String: Date] = [:]

    /// 一台电脑的一次全量观测。返回应提醒的事件；该电脑上不再出现的会话被遗忘。
    mutating func observe(computerId: String, _ observations: [SessionObservation], now: Date,
                          viewing: Set<String>, prefs: SessionAlertPrefs) -> [SessionAlert] {
        var alerts: [SessionAlert] = []
        var seen = Set<String>()
        let prefix = computerId + "|"
        if let last = lastObserved[computerId], now.timeIntervalSince(last) > Self.maxGap {
            sessions = sessions.filter { !$0.key.hasPrefix(prefix) }
        }
        lastObserved[computerId] = now
        for obs in observations {
            let key = computerId + "|" + obs.sessionId
            seen.insert(key)
            guard var tracked = sessions[key] else {
                sessions[key] = Tracked(phase: obs.phase, runningSince: obs.phase == .running ? now : nil,
                                        pending: obs.pending)
                continue
            }
            defer { sessions[key] = tracked }
            let morePending = obs.phase == .waiting && obs.pending > tracked.pending
            tracked.pending = obs.pending
            guard tracked.phase != obs.phase || morePending else { continue }
            let previous = tracked.phase
            let runningSince = tracked.runningSince
            tracked.phase = obs.phase
            tracked.runningSince = nil
            let kind: SessionAlertKind
            var errored = false
            switch obs.phase {
            case .running:
                tracked.runningSince = now
                continue
            case _ where obs.lastOutputAt.map({ now.timeIntervalSince($0) > Self.staleOutput }) ?? true:
                continue
            case .idle:
                guard previous == .running, let since = runningSince,
                      now.timeIntervalSince(since) >= Self.minTurn else { continue }
                kind = .finished
            case .failed:
                // 这一轮以 API 错误收尾（账号不可用 / 限流…）：CLI 停在输入框上等人处理
                kind = .waiting
                errored = true
            case .waiting:
                if obs.chat == nil, previous == .idle, let last = tracked.lastAlert, now.timeIntervalSince(last) < Self.flapWindow { continue }
                kind = .waiting
            case .exited:
                kind = .exited
            }
            // 对话的每个审批 / 提问都要人处理，不套「一分钟一次」（刷屏由 `LocalAlertPolicy` 的冷却合并兜住）
            let blockedChat = obs.chat != nil && kind == .waiting
            if kind != .exited, !blockedChat, let last = tracked.lastAlert, now.timeIntervalSince(last) < Self.repeatWindow { continue }
            guard prefs.allows(kind), !viewing.contains(obs.sessionId) else { continue }
            tracked.lastAlert = now
            alerts.append(SessionAlert(computerId: computerId, sessionId: obs.sessionId, title: obs.title,
                                       task: obs.task, kind: kind, exitCode: kind == .exited ? obs.exitCode : nil,
                                       chat: obs.chat, errored: errored))
        }
        sessions = sessions.filter { !$0.key.hasPrefix(prefix) || seen.contains($0.key) }
        return alerts
    }
}

extension SessionObservation {
    /// 活的 Agent 对话（来自 `/api/acp/chats`，含不在桌面布局里的手机 / Bot 对话）。
    static func from(_ chats: [AcpChatSummary], workspaces: [Workspace] = [], now: Date) -> [SessionObservation] {
        chats.map { chat in
            let phase: SessionPhase
            switch AcpChatPhase(chat.status) {
            case .exited, .failed: phase = .exited
            case _ where chat.pendingTotal > 0: phase = .waiting
            case .starting, .generating: phase = .running
            case .ready, .other: phase = .idle
            }
            let updated = chat.updatedAt.flatMap { $0 > 0 ? Date(timeIntervalSince1970: Double($0) / 1000) : nil }
            let folder = chat.cwd.map(pathBasename)
            let workspace = chat.cwd.flatMap { cwd in workspaces.first { WorkspaceHome.contains($0, cwd: cwd) } }
            return SessionObservation(sessionId: chat.chatId, title: place(workspace: workspace?.displayName, project: folder),
                                      task: alertTask(chat.title, folder: folder),
                                      phase: phase, lastOutputAt: updated ?? now, pending: chat.pendingTotal,
                                      chat: SessionAlertChat(engineId: chat.engineId,
                                                             questionsOnly: (chat.pendingPermissions ?? 0) == 0))
        }
    }

    /// 镜像状态里的终端卡（Agent 对话卡不在这里取：另从活对话列表来，免得同一个对话算两次）。
    static func from(_ state: MirrorState, workspaces: [Workspace] = []) -> [SessionObservation] {
        var seen = Set<String>()
        var out: [SessionObservation] = []
        for card in state.groups.flatMap(\.cards) where !card.isAgentChat && seen.insert(card.sessionId).inserted {
            out.append(SessionObservation(sessionId: card.sessionId,
                                          title: place(card, workspaces: workspaces),
                                          task: alertTask(card.displayTitle, folder: card.projectName),
                                          phase: card.phase, exitCode: card.info.exitCode,
                                          lastOutputAt: card.info.lastOutputAt.map {
                                              Date(timeIntervalSince1970: TimeInterval($0) / 1000)
                                          }))
        }
        return out
    }

    /// 通知标题：「工作空间 · 项目」，相同或缺一时只写一个（与电脑端 `push/wording.rs` 一致）。
    static func place(workspace: String?, project: String?) -> String {
        var parts: [String] = []
        for part in [workspace, project].compactMap({ $0?.trimmingCharacters(in: .whitespaces) })
        where !part.isEmpty && !parts.contains(part) {
            parts.append(part)
        }
        return parts.isEmpty ? "CC-Panes 会话" : parts.joined(separator: " · ")
    }

    static func place(_ card: MirrorCard, workspaces: [Workspace]) -> String {
        let name = card.workspaceName ?? card.tab?.workspaceName
        return place(workspace: workspaces.first { $0.name == name }?.displayName ?? name, project: card.projectName)
    }

    /// 任务名：只有目录名时等于没说，不写；过长截断。
    static func alertTask(_ title: String?, folder: String?) -> String? {
        let title = title?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        guard !title.isEmpty, title != folder else { return nil }
        return title.count > 40 ? title.prefix(39) + "…" : title
    }
}

/// 通知点开后的跳转目标（本地通知带 computerId；电脑端推送带 computerInstanceId）。
struct SessionAlertTarget: Equatable, Sendable {
    var sessionId: String
    var computerId: String?
    var computerInstanceId: String?
    var title: String?
    /// 非 nil = Agent 对话的引擎 id（sessionId 是 chatId）。
    var chatEngineId: String?

    init(sessionId: String, computerId: String? = nil, computerInstanceId: String? = nil, title: String? = nil,
         chatEngineId: String? = nil) {
        self.sessionId = sessionId
        self.computerId = computerId
        self.computerInstanceId = computerInstanceId
        self.title = title
        self.chatEngineId = chatEngineId
    }

    init?(userInfo: [AnyHashable: Any], title: String? = nil) {
        guard let session = userInfo["sessionId"] as? String, !session.isEmpty else { return nil }
        self.init(sessionId: session, computerId: userInfo["computerId"] as? String,
                  computerInstanceId: userInfo["computerInstanceId"] as? String, title: title,
                  chatEngineId: userInfo["type"] as? String == "chat" ? userInfo["engineId"] as? String ?? "" : nil)
    }

    var userInfo: [String: String] {
        var info = ["sessionId": sessionId]
        if let computerId { info["computerId"] = computerId }
        if let computerInstanceId { info["computerInstanceId"] = computerInstanceId }
        if let chatEngineId {
            info["type"] = "chat"
            info["chatId"] = sessionId
            info["engineId"] = chatEngineId
        }
        return info
    }

    /// 定位会话所在电脑：本地 id → 实例 id → 哪台电脑的镜像里有这个会话。
    func resolveComputer(computers: [Computer], sessionsByComputer: [String: Set<String>]) -> String? {
        if let computerId, computers.contains(where: { $0.id == computerId }) { return computerId }
        if let instance = computerInstanceId,
           let match = computers.first(where: { $0.instanceId == instance }) { return match.id }
        return sessionsByComputer.first { $0.value.contains(sessionId) }?.key
    }
}

/// 点开通知后「什么时候真正跳转」：App 刚从后台 / 冷启动回来时连接多半还没恢复、镜像还没拉到，
/// 这时就跳会解析不出会话在哪台电脑。先等一小会儿（最多 `timeout`），能确定位置就立刻打开；
/// 等满了也照样打开（终端页显示「连接中…」，连上后自动接上）。纯数据，单测锁住。
enum NotificationOpenGate {
    /// 一台电脑此刻的状况。`sessions == nil` = 镜像还没拉到。
    struct Link: Equatable, Sendable {
        var id: String
        var online: Bool
        var sessions: Set<String>?
    }

    enum Step: Equatable, Sendable { case wait, open }

    static let timeout: TimeInterval = 4
    static let pollInterval: Duration = .milliseconds(200)

    /// - `resolvedComputer`：按通知里的电脑 id / 实例 id 已认出的电脑（nil = 认不出，只能靠镜像找）。
    static func step(target: SessionAlertTarget, resolvedComputer: String?, links: [Link],
                     elapsed: TimeInterval, timeout: TimeInterval = timeout) -> Step {
        if elapsed >= timeout || links.isEmpty { return .open }
        // 哪台在线电脑的镜像里有这个会话 → 位置确定
        if links.contains(where: { $0.online && $0.sessions?.contains(target.sessionId) == true }) { return .open }
        // 认出了电脑，且它已在线、镜像已拉到（会话可能已经关了：照样打开，终端页会说明）
        if let resolvedComputer, let link = links.first(where: { $0.id == resolvedComputer }),
           link.online, link.sessions != nil {
            return .open
        }
        // 认不出电脑：全部在线电脑的镜像都拉到了还没有 → 不用再等
        if resolvedComputer == nil, links.allSatisfy({ $0.online && $0.sessions != nil }) { return .open }
        return .wait
    }
}

/// 设置页「远程推送」一行的状态（纯数据）。
enum RemotePushState: Equatable, Sendable {
    /// 还没申请（总开关关着）。
    case off
    case registering
    /// 没有 aps-environment 权限（当前通配描述文件签名）：只能用本地提醒。
    case needsDeveloperSigning
    case failed(String)
    /// 已拿到 APNs 令牌：登记到了几台电脑、其中几台配了 APNs 密钥。
    case registered(computers: Int, configured: Int)

    var label: String {
        switch self {
        case .off: "未开启"
        case .registering: "登记中…"
        case .needsDeveloperSigning: "需要开发者账号签名后才能收推送"
        case .failed(let message): message
        case .registered(let computers, let configured):
            if computers == 0 { "没有已配对的在线电脑" }
            else if configured == 0 { "已登记 \(computers) 台电脑，电脑端未配置 APNs 密钥" }
            else { "已登记 \(computers) 台电脑" }
        }
    }

    /// 注册失败的错误是否是「缺 aps-environment 权限」（未用带推送能力的描述文件签名）。
    static func classify(_ error: any Error) -> RemotePushState {
        let text = (error as NSError).localizedDescription
        if text.contains("aps-environment") || (error as NSError).code == 3000 { return .needsDeveloperSigning }
        return .failed("推送注册失败")
    }
}
