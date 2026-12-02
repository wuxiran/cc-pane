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
    var title: String
    var kind: SessionAlertKind
    var exitCode: Int?

    /// 通知正文：与电脑端 APNs 推送同一套措辞。
    var body: String {
        switch kind {
        case .finished: "做完了"
        case .waiting: "需要你输入"
        case .exited: exitCode.map { "已退出（\($0)）" } ?? "已退出"
        }
    }

    /// 通知请求 id = 电脑端 `apns-collapse-id`（`会话:种类`）：同一事件的本地 / 远程通知互相覆盖，不重复。
    var identifier: String { "\(sessionId):\(kind.rawValue)" }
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
    var phase: SessionPhase
    var exitCode: Int?
}

/// 手机端状态轮询的跃迁检测（纯逻辑）：口径与电脑端 `push/watcher.rs` 一致——
/// - running → idle 且这一轮至少 `minTurn`：做完了（太短的多半是斜杠命令）；waiting → idle 不算；
/// - 任意 → waiting：需要输入；任意 → exited：退出；
/// - 第一次看到的会话只记基线；同一会话 `repeatWindow` 内只提醒一次（退出不受限）；
/// - 正在看的会话、关掉的种类不提醒（但相位照样记账）。
struct SessionAlertTracker: Sendable {
    static let minTurn: TimeInterval = 10
    static let repeatWindow: TimeInterval = 60

    private struct Tracked: Sendable {
        var phase: SessionPhase
        var runningSince: Date?
        var lastAlert: Date?
    }

    private var sessions: [String: Tracked] = [:]

    /// 一台电脑的一次全量观测。返回应提醒的事件；该电脑上不再出现的会话被遗忘。
    mutating func observe(computerId: String, _ observations: [SessionObservation], now: Date,
                          viewing: Set<String>, prefs: SessionAlertPrefs) -> [SessionAlert] {
        var alerts: [SessionAlert] = []
        var seen = Set<String>()
        for obs in observations {
            let key = computerId + "|" + obs.sessionId
            seen.insert(key)
            guard var tracked = sessions[key] else {
                sessions[key] = Tracked(phase: obs.phase, runningSince: obs.phase == .running ? now : nil)
                continue
            }
            defer { sessions[key] = tracked }
            guard tracked.phase != obs.phase else { continue }
            let previous = tracked.phase
            let runningSince = tracked.runningSince
            tracked.phase = obs.phase
            tracked.runningSince = nil
            let kind: SessionAlertKind
            switch obs.phase {
            case .running:
                tracked.runningSince = now
                continue
            case .idle:
                guard previous == .running, let since = runningSince,
                      now.timeIntervalSince(since) >= Self.minTurn else { continue }
                kind = .finished
            case .waiting:
                kind = .waiting
            case .exited:
                kind = .exited
            }
            if kind != .exited, let last = tracked.lastAlert, now.timeIntervalSince(last) < Self.repeatWindow { continue }
            guard prefs.allows(kind), !viewing.contains(obs.sessionId) else { continue }
            tracked.lastAlert = now
            alerts.append(SessionAlert(computerId: computerId, sessionId: obs.sessionId, title: obs.title,
                                       kind: kind, exitCode: kind == .exited ? obs.exitCode : nil))
        }
        let prefix = computerId + "|"
        sessions = sessions.filter { !$0.key.hasPrefix(prefix) || seen.contains($0.key) }
        return alerts
    }
}

extension SessionObservation {
    /// 镜像状态里的终端卡（不含 Agent 对话卡：对话有自己的待审批角标）。
    static func from(_ state: MirrorState) -> [SessionObservation] {
        var seen = Set<String>()
        var out: [SessionObservation] = []
        for card in state.groups.flatMap(\.cards) where !card.isAgentChat && seen.insert(card.sessionId).inserted {
            out.append(SessionObservation(sessionId: card.sessionId,
                                          title: alertTitle(project: card.projectName, title: card.displayTitle),
                                          phase: card.phase, exitCode: card.info.exitCode))
        }
        return out
    }

    /// 通知标题：「项目 · 会话标题」，两者相同或缺一时只显示一个。
    static func alertTitle(project: String?, title: String) -> String {
        let project = project?.trimmingCharacters(in: .whitespaces) ?? ""
        let title = title.trimmingCharacters(in: .whitespaces)
        switch (project.isEmpty, title.isEmpty) {
        case (true, true): return "CC-Panes 会话"
        case (true, false): return title
        case (false, true): return project
        case (false, false): return project == title ? title : "\(project) · \(title)"
        }
    }
}

/// 通知点开后的跳转目标（本地通知带 computerId；电脑端推送带 computerInstanceId）。
struct SessionAlertTarget: Equatable, Sendable {
    var sessionId: String
    var computerId: String?
    var computerInstanceId: String?
    var title: String?

    init(sessionId: String, computerId: String? = nil, computerInstanceId: String? = nil, title: String? = nil) {
        self.sessionId = sessionId
        self.computerId = computerId
        self.computerInstanceId = computerInstanceId
        self.title = title
    }

    init?(userInfo: [AnyHashable: Any], title: String? = nil) {
        guard let session = userInfo["sessionId"] as? String, !session.isEmpty else { return nil }
        self.init(sessionId: session, computerId: userInfo["computerId"] as? String,
                  computerInstanceId: userInfo["computerInstanceId"] as? String, title: title)
    }

    var userInfo: [String: String] {
        var info = ["sessionId": sessionId]
        if let computerId { info["computerId"] = computerId }
        if let computerInstanceId { info["computerInstanceId"] = computerInstanceId }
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
