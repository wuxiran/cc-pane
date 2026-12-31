import Foundation

enum MirrorGroupKind: Sendable, Equatable {
    case layout
    case mobileRemote
    case orphan
}

/// 镜像卡里的 Agent 对话（桌面布局的 agent-chat 标签）。
struct MirrorChat: Equatable, Sendable {
    /// 运行状态来源。
    enum Liveness: Equatable, Sendable {
        /// 在 `/api/acp/chats` 活列表里。
        case live
        /// 活列表拉到了但没有它：桌面标签还停在选引擎页，或对话进程已回收。
        case notRunning
        /// 活列表没拉到（版本较旧 / 电脑端未运行 / 网络）：状态未知。
        case unknown
    }

    var chatId: String
    var engineId: String?
    var liveness: Liveness
    /// AcpChatPhase 原文（starting / ready / generating / exited / failed）。
    var status: String?
    var pendingPermissions = 0

    var phase: AcpChatPhase { AcpChatPhase(status) }

    /// 卡片胶囊文案：待审批 > 未运行 / 未知 > 相位。
    var capsuleText: String {
        if pendingPermissions > 0 { return "\(pendingPermissions) 待处理" }
        switch liveness {
        case .notRunning: return "未运行"
        case .unknown: return "对话"
        case .live: return phase.label
        }
    }
}

/// 一张镜像卡：布局里的一个终端 leaf / agent-chat 标签 / 手机远程会话 / 孤儿会话。
struct MirrorCard: Identifiable, Equatable, Sendable {
    var sessionId: String
    var title: String
    var info: SessionInfo
    var projectName: String?
    var cliTool: String?
    var paneOrdinal: Int?
    var isActiveLeaf = false
    var orphanReason: String?
    var projectPath: String?
    /// 非 nil = Agent 对话卡（sessionId 是 chatId，打开走 ChatScreen，不连终端 WS）。
    var chat: MirrorChat?
    /// 所属桌面标签（仅布局组的卡有）。
    var tab: LayoutTabMeta? = nil
    /// 手机启动的会话记下的工作空间名（「手机远程会话」组）。
    var workspaceName: String? = nil

    var isAgentChat: Bool { chat != nil }
    var id: String { sessionId }
    var phase: SessionPhase { SessionPhase(info) }
    /// 去掉 CLI 后缀的标题。
    var displayTitle: String { cleanSessionTitle(title) }
    /// 副标题「你：…」（终端和 Agent 对话都放在 `info.lastPrompt`）。
    var lastPromptLine: String? { LastPrompt.line(info.lastPrompt, title: displayTitle) }
}

struct MirrorGroup: Identifiable, Equatable, Sendable {
    var kind: MirrorGroupKind
    var title: String
    var cards: [MirrorCard]
    var layoutId: String?
    var isCurrentLayout = false
    /// 布局分屏几何（仅布局组）。
    var shape: LayoutShape?
    /// 多电脑聚合时所属电脑（空 = 单电脑；参与 id 以免不同电脑的「手机远程会话」组撞 id）。
    var computerId = ""
    var computerName: String?

    var counts: PhaseCounts { PhaseCounts(cards.map(\.phase)) }
    /// 某 pane 内最紧急的相位（缩略图着色）；pane 内无活会话为 nil。
    func phase(ofPane ordinal: Int) -> SessionPhase? {
        cards.filter { $0.paneOrdinal == ordinal }.map(\.phase).max()
    }

    var id: String {
        let base = switch kind {
        case .layout: "layout:" + (layoutId ?? title)
        case .mobileRemote: "mobile"
        case .orphan: "orphan"
        }
        return computerId.isEmpty ? base : computerId + "|" + base
    }
}

/// 手机自己 launch 的会话元数据（进「手机远程会话」组）。
struct LocalLaunch: Sendable, Equatable {
    var sessionId: String
    var projectPath: String
    var workspaceName: String?
    var cliTool: String?
    var title: String?

    var displayTitle: String { nonEmpty(title) ?? pathBasename(projectPath) }
}

struct MirrorState: Equatable, Sendable {
    var groups: [MirrorGroup] = []
    /// 桌面前端是否落过快照（false = 电脑未运行/未开前端）。
    var snapshotAvailable = false
    /// 快照过旧：数据可能不反映电脑当前状态。
    var stale = false
    var savedAt: Date?
    var workspaceName: String?
    /// 规范化项目路径 → 电脑布局里该项目的活会话数（工作区 tab 标「电脑在跑 N」）。
    var desktopProjectCounts: [String: Int] = [:]
    /// 规范化项目路径 → 手机启动的活会话数（工作区 tab 标「手机打开」）。
    var mobileProjectCounts: [String: Int] = [:]
    /// 桌面布局条的全部布局（桌面顺序、含没有活会话的布局、不含星标），见 `desktopLayoutInfos`。
    var desktopLayouts: [DesktopLayoutInfo] = []

    var isEmpty: Bool { groups.isEmpty }
    var sessionCount: Int { groups.reduce(0) { $0 + $1.cards.count } }
    /// 等待输入的终端会话数（「终端」tab 角标）。Agent 对话的待审批已算在「对话」tab 角标里，这里不重复计。
    var waitingCount: Int {
        groups.reduce(0) { $0 + $1.cards.filter { !$0.isAgentChat && $0.phase == .waiting }.count }
    }
}

/// 合成镜像状态（纯函数）。
/// - 布局组：collectSessionCards join /api/sessions 活会话；当前布局提前，其余保持桌面顺序。
///   agent-chat 卡 join `/api/acp/chats`（按 chatId = 标签 id），**不要求活着**：桌面标签在就出卡，
///   状态按 `MirrorChat.Liveness` 标注。`chats == nil` 表示活列表没拉到（状态未知）。
/// - 手机远程会话组：本机 launch 记录的会话（在 /api/sessions、不在布局）。
/// - 未归入布局（孤儿）：/api/sessions 有、不在布局也不是手机启动；过滤已退出与过旧残留。
///   `names` 用 launch-history 给孤儿起名（Flutter 版直接显示 sessionId）。
func buildMirrorState(
    snapshot: LayoutSnapshot?,
    running: [SessionInfo],
    localLaunches: [String: LocalLaunch],
    names: [String: LaunchRecord] = [:],
    chats: [AcpChatSummary]? = nil,
    now: Date
) -> MirrorState {
    let runningById = Dictionary(running.map { ($0.sessionId, $0) }, uniquingKeysWith: { a, _ in a })
    var state = MirrorState(snapshotAvailable: snapshot != nil, workspaceName: snapshot?.workspaceName)
    var inLayout = Set<String>()
    var desktopCounts: [String: Int] = [:]
    let groups = layoutGroups(snapshot: snapshot, runningById: runningById, chats: chats) { card in
        inLayout.insert(card.sessionId)
        // 「电脑在跑 N」只数终端（对话在「对话」tab 里另有入口）
        if card.kind == .terminal, !card.projectPath.isEmpty {
            desktopCounts[normalizeProjectPath(card.projectPath), default: 0] += 1
        }
    }
    state.groups = groups
    state.desktopProjectCounts = desktopCounts
    state.desktopLayouts = desktopLayoutInfos(snapshot)

    var mobile: [MirrorCard] = []
    var orphans: [MirrorCard] = []
    for info in running where !inLayout.contains(info.sessionId) {
        if let meta = localLaunches[info.sessionId] {
            if !meta.projectPath.isEmpty {
                state.mobileProjectCounts[normalizeProjectPath(meta.projectPath), default: 0] += 1
            }
            mobile.append(MirrorCard(sessionId: info.sessionId, title: meta.displayTitle, info: info,
                                     projectName: pathBasename(meta.projectPath), cliTool: meta.cliTool,
                                     projectPath: meta.projectPath, workspaceName: meta.workspaceName))
        } else if isLiveOrphan(info, now: now) {
            orphans.append(orphanCard(info, record: names[info.sessionId]))
        }
    }
    if !mobile.isEmpty { state.groups.append(MirrorGroup(kind: .mobileRemote, title: "手机远程会话", cards: mobile)) }
    if !orphans.isEmpty { state.groups.append(MirrorGroup(kind: .orphan, title: "未归入布局", cards: orphans)) }

    if let saved = snapshot?.savedAtDate {
        state.savedAt = saved
        state.stale = now.timeIntervalSince(saved) > MirrorConfig.snapshotStale
    }
    return state
}

/// 按布局分组（保持 collectSessionCards 顺序，当前布局提前）；快照有但已不在活会话的卡跳过。
private func layoutGroups(
    snapshot: LayoutSnapshot?,
    runningById: [String: SessionInfo],
    chats: [AcpChatSummary]?,
    onCard: (SessionCard) -> Void
) -> [MirrorGroup] {
    guard let snapshot else { return [] }
    let shapes = Dictionary(snapshot.layouts.map { ($0.id, $0.rootPane) }, uniquingKeysWith: { a, _ in a })
    let chatById = Dictionary((chats ?? []).map { ($0.chatId, $0) }, uniquingKeysWith: { a, _ in a })
    var groups: [MirrorGroup] = []
    var indexById: [String: Int] = [:]
    for card in collectSessionCards(snapshot) {
        let mirror: MirrorCard
        switch card.kind {
        case .terminal:
            guard let info = runningById[card.sessionId] else { continue }
            mirror = MirrorCard(sessionId: card.sessionId, title: card.title, info: info,
                                projectName: card.projectName, cliTool: card.cliTool,
                                paneOrdinal: card.paneOrdinal, isActiveLeaf: card.isActiveLeaf,
                                projectPath: card.projectPath, tab: card.tab)
        case .agentChat:
            mirror = agentChatCard(card, summary: chatById[card.sessionId], listed: chats != nil)
        }
        onCard(card)
        if let i = indexById[card.layoutId] {
            groups[i].cards.append(mirror)
        } else {
            indexById[card.layoutId] = groups.count
            groups.append(MirrorGroup(kind: .layout, title: card.layoutName, cards: [mirror],
                                      layoutId: card.layoutId, isCurrentLayout: card.isCurrentLayout,
                                      shape: layoutShape(shapes[card.layoutId] ?? nil)))
        }
    }
    // 稳定排序：当前布局在前，其余保持插入顺序
    let current = groups.filter(\.isCurrentLayout)
    return current + groups.filter { !$0.isCurrentLayout }
}

/// agent-chat 标签 → 镜像卡：活对话取服务端的引擎 / 标题 / 状态；不在活列表的保留桌面标签信息。
private func agentChatCard(_ card: SessionCard, summary: AcpChatSummary?, listed: Bool) -> MirrorCard {
    let chat = MirrorChat(chatId: card.sessionId,
                          engineId: summary.map(\.engineId).flatMap(nonEmpty) ?? card.cliTool,
                          liveness: summary != nil ? .live : (listed ? .notRunning : .unknown),
                          status: summary?.status,
                          pendingPermissions: summary?.pendingTotal ?? 0)
    // 桌面标签标题是用户可见名；仍是默认「Agent Chat」时用服务端的会话标题
    let title = card.title == "Agent Chat" ? (nonEmpty(summary?.title) ?? card.title) : card.title
    let cwd = nonEmpty(card.projectPath) ?? summary?.cwd
    var info = chatSessionInfo(chat, updatedAt: summary?.updatedAt)
    info.lastPrompt = summary?.lastPrompt
    return MirrorCard(sessionId: card.sessionId, title: title, info: info,
                      projectName: cwd.map(pathBasename), cliTool: chat.engineId,
                      paneOrdinal: card.paneOrdinal, isActiveLeaf: card.isActiveLeaf,
                      projectPath: cwd, chat: chat, tab: card.tab)
}

/// 把对话状态折算成终端口径的 SessionInfo（卡片相位 / 排序 / 计数共用一套）：
/// 待审批 → 等待输入；生成中 / 启动中 → 运行；就绪 → 空闲；结束 / 失败 / 未运行 → 已退出；未知 → 空闲。
func chatSessionInfo(_ chat: MirrorChat, updatedAt: Int64?) -> SessionInfo {
    let status: String
    switch chat.liveness {
    case .notRunning: status = "exited"
    case .unknown: status = "idle"
    case .live:
        if chat.pendingPermissions > 0 {
            status = "waitingInput"
        } else {
            switch chat.phase {
            case .generating, .starting: status = "active"
            case .exited, .failed: status = "exited"
            case .ready, .other: status = "idle"
            }
        }
    }
    return SessionInfo(sessionId: chat.chatId, status: status, lastOutputAt: updatedAt, updatedAt: updatedAt,
                       runtimeKind: "acp")
}

private func isLiveOrphan(_ info: SessionInfo, now: Date) -> Bool {
    if info.exited { return false }
    let updatedMs = Double(info.updatedAt ?? 0)
    let ageSeconds = now.timeIntervalSince1970 - updatedMs / 1000
    return ageSeconds <= MirrorConfig.orphanStale
}

func orphanCard(_ info: SessionInfo, record: LaunchRecord?) -> MirrorCard {
    let project = record?.projectPath.map(pathBasename) ?? record?.projectName
    return MirrorCard(sessionId: info.sessionId,
                      title: nonEmpty(project) ?? String(info.sessionId.prefix(8)),
                      info: info,
                      cliTool: record?.cliTool,
                      orphanReason: "未在电脑布局中",
                      projectPath: record?.projectPath)
}

/// 首页「会话」用的分组：镜像分组 + 镜像藏起来的活会话。
/// 首页是手机上唯一的总列表，在跑的会话少一个都不行（「最近」只收已经结束的，藏起来的会两头落空）。
func mirrorHomeGroups(state: MirrorState, liveCards: [MirrorCard]) -> [MirrorGroup] {
    let shown = Set(state.groups.flatMap(\.cards).map(\.sessionId))
    let hidden = liveCards.filter { !shown.contains($0.sessionId) }
    guard !hidden.isEmpty else { return state.groups }
    var groups = state.groups
    if let i = groups.firstIndex(where: { $0.kind == .orphan }) {
        groups[i].cards += hidden
    } else {
        groups.append(MirrorGroup(kind: .orphan, title: "未归入布局", cards: hidden))
    }
    return groups
}

/// 没有桌面标签的 Agent 对话（手机新建的、Bot）补成卡，编排解析才认得它是谁的 leader。
func orchestrationCards(_ cards: [MirrorCard], chats: [AcpChatSummary]) -> [MirrorCard] {
    let known = Set(cards.map(\.sessionId))
    return cards + chats.filter { !known.contains($0.chatId) && AcpChatPhase($0.status) != .exited }.map { chat in
        let mirror = MirrorChat(chatId: chat.chatId, engineId: chat.engineId, liveness: .live, status: chat.status,
                                pendingPermissions: chat.pendingTotal)
        return MirrorCard(sessionId: chat.chatId, title: chat.displayTitle,
                          info: chatSessionInfo(mirror, updatedAt: chat.updatedAt),
                          projectName: chat.cwd.map(pathBasename), cliTool: chat.engineId,
                          projectPath: chat.cwd, chat: mirror)
    }
}

/// 这台电脑上**全部**活会话卡：镜像里的（布局 / 手机远程 / 最近活跃的孤儿）+ 镜像为了简洁藏起来的
/// 无标签会话（别处开的、安静超过 `orphanStale` 的 PTY）。判断「这个对话还在不在跑」必须用这一份——
/// 只看镜像会把一个空闲了一阵的手机端会话认成已结束，再续接一份，同一个对话分叉。
func allLiveCards(state: MirrorState, running: [SessionInfo], names: [String: LaunchRecord]) -> [MirrorCard] {
    var cards = state.groups.flatMap(\.cards)
    let shown = Set(cards.map(\.sessionId))
    for info in running where !info.exited && !shown.contains(info.sessionId) {
        cards.append(orphanCard(info, record: names[info.sessionId]))
    }
    return cards
}
