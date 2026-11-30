import Foundation

/// GET /api/layout-snapshot/{profileId} —— 电脑前端 usePanesStore 的布局树镜像。
/// 结构对齐 web/types：payload.layouts[] → rootPane(Panel|Split) → tabs[] → terminalRootPane(leaf|split)。
/// 解析口径照搬 Flutter 版 `models/layout_snapshot.dart`：所有字段可缺失，未知/坏元素跳过不炸。
struct LayoutSnapshot: Decodable, Sendable {
    var currentLayoutId: String?
    var layouts: [LayoutEntry]
    /// ISO8601 字符串，桌面前端最后一次落库时间（用于陈旧判断与新旧 profileId 择新）。
    var savedAt: String?
    var workspaceName: String?
    var source: String?

    var savedAtDate: Date? { savedAt.flatMap(parseISO8601) }

    init(currentLayoutId: String? = nil, layouts: [LayoutEntry] = [], savedAt: String? = nil,
         workspaceName: String? = nil, source: String? = nil) {
        self.currentLayoutId = currentLayoutId
        self.layouts = layouts
        self.savedAt = savedAt
        self.workspaceName = workspaceName
        self.source = source
    }

    private enum CodingKeys: String, CodingKey { case payload, savedAt, workspaceName, source }
    private enum PayloadKeys: String, CodingKey { case currentLayoutId, layouts }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        savedAt = try? c.decodeIfPresent(String.self, forKey: .savedAt)
        workspaceName = try? c.decodeIfPresent(String.self, forKey: .workspaceName)
        source = try? c.decodeIfPresent(String.self, forKey: .source)
        let payload = try? c.nestedContainer(keyedBy: PayloadKeys.self, forKey: .payload)
        currentLayoutId = try? payload?.decodeIfPresent(String.self, forKey: .currentLayoutId)
        layouts = (try? payload?.decodeIfPresent(LossyArray<LayoutEntry>.self, forKey: .layouts))??.items ?? []
    }
}

struct LayoutEntry: Decodable, Sendable {
    var id: String
    var name: String
    var kind: String?
    var activePaneId: String?
    var rootPane: PaneNode?
    /// 布局手动绑定的工作空间名（web `LayoutEntry.workspaceName`，布局条按它成组）；缺省按首个终端标签推导。
    var workspaceName: String?

    init(id: String, name: String, kind: String? = nil, rootPane: PaneNode?, workspaceName: String? = nil) {
        self.id = id
        self.name = name
        self.kind = kind
        self.rootPane = rootPane
        self.workspaceName = workspaceName
    }

    private enum CodingKeys: String, CodingKey { case id, name, kind, activePaneId, rootPane, workspaceName }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = (try? c.decodeIfPresent(String.self, forKey: .id)) ?? ""
        name = (try? c.decodeIfPresent(String.self, forKey: .name)) ?? ""
        kind = try? c.decodeIfPresent(String.self, forKey: .kind)
        activePaneId = try? c.decodeIfPresent(String.self, forKey: .activePaneId)
        rootPane = try? c.decodeIfPresent(PaneNode.self, forKey: .rootPane)
        workspaceName = try? c.decodeIfPresent(String.self, forKey: .workspaceName)
    }
}

/// 分屏树节点：Panel（含标签页）| Split（递归子面板）。判别字段 type，缺省当 Panel。
/// Split 的 `horizontal` = 左右分割（web `direction: "horizontal"`），`sizes` 为各子面板占比（缺省等分）。
indirect enum PaneNode: Decodable, Sendable {
    case panel(id: String, activeTabId: String?, tabs: [LayoutTab])
    case split([PaneNode], horizontal: Bool = true, sizes: [Double] = [])

    private enum CodingKeys: String, CodingKey { case type, id, activeTabId, tabs, children, direction, sizes }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        if (try? c.decodeIfPresent(String.self, forKey: .type)) == "split" {
            self = .split((try? c.decodeIfPresent(LossyArray<PaneNode>.self, forKey: .children))??.items ?? [],
                          horizontal: (try? c.decodeIfPresent(String.self, forKey: .direction)) != "vertical",
                          sizes: ((try? c.decodeIfPresent([Double].self, forKey: .sizes)) ?? nil) ?? [])
            return
        }
        self = .panel(
            id: (try? c.decodeIfPresent(String.self, forKey: .id)) ?? "",
            activeTabId: try? c.decodeIfPresent(String.self, forKey: .activeTabId),
            tabs: (try? c.decodeIfPresent(LossyArray<LayoutTab>.self, forKey: .tabs))??.items ?? []
        )
    }
}

struct LayoutTab: Decodable, Sendable {
    var id: String
    var title: String
    var contentType: String
    var projectPath: String
    var sessionId: String?
    var savedSessionId: String?
    var cliTool: String?
    var terminalRootPane: TerminalNode?
    var activeTerminalPaneId: String?
    /// agent-chat 标签的引擎**预选**（web `Tab.agentEngineId`）：只在新建标签时有值，
    /// 真正在跑的引擎以 `/api/acp/chats` 的 engineId 为准。
    var agentEngineId: String?
    /// 固定（置顶）的标签：桌面侧栏排在最前。
    var pinned = false
    /// 用户手动重命名过：行名直接用 title。
    var titleRenamed = false
    /// 标签记录的工作空间名（侧栏归属的精确依据）。
    var workspaceName: String?
    /// CLI 会话 id（tab 级；"new" 表示尚未发号）。
    var resumeId: String?

    /// 终端标签。contentType 缺失（解码回落 ""）时按终端字段兜底：带 terminalRootPane / 会话 id 的才算，
    /// 免得字段演进期的旧快照把终端整页丢掉；空壳标签仍然不算。
    var isTerminal: Bool {
        if contentType == "terminal" { return true }
        guard contentType.isEmpty else { return false }
        return terminalRootPane != nil || nonEmpty(sessionId) != nil || nonEmpty(savedSessionId) != nil
    }

    /// ACP Agent Chat 标签：chatId = 标签 id（web `AgentChatTabContent` 以 `tab.id` 作 chatId）。
    /// 必须显式 `agent-chat`，contentType 缺失不猜。
    var isAgentChat: Bool { contentType == "agent-chat" }

    init(id: String, title: String, contentType: String = "terminal", projectPath: String,
         sessionId: String? = nil, savedSessionId: String? = nil, cliTool: String? = nil,
         terminalRootPane: TerminalNode? = nil, activeTerminalPaneId: String? = nil,
         agentEngineId: String? = nil) {
        self.id = id
        self.title = title
        self.contentType = contentType
        self.projectPath = projectPath
        self.sessionId = sessionId
        self.savedSessionId = savedSessionId
        self.cliTool = cliTool
        self.terminalRootPane = terminalRootPane
        self.activeTerminalPaneId = activeTerminalPaneId
        self.agentEngineId = agentEngineId
    }

    private enum CodingKeys: String, CodingKey {
        case id, title, contentType, projectPath, sessionId, savedSessionId, cliTool, terminalRootPane, activeTerminalPaneId
        case agentEngineId, pinned, titleRenamed, workspaceName, resumeId
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = (try? c.decodeIfPresent(String.self, forKey: .id)) ?? ""
        title = (try? c.decodeIfPresent(String.self, forKey: .title)) ?? ""
        contentType = (try? c.decodeIfPresent(String.self, forKey: .contentType)) ?? ""
        projectPath = (try? c.decodeIfPresent(String.self, forKey: .projectPath)) ?? ""
        sessionId = try? c.decodeIfPresent(String.self, forKey: .sessionId)
        savedSessionId = try? c.decodeIfPresent(String.self, forKey: .savedSessionId)
        cliTool = try? c.decodeIfPresent(String.self, forKey: .cliTool)
        terminalRootPane = try? c.decodeIfPresent(TerminalNode.self, forKey: .terminalRootPane)
        activeTerminalPaneId = try? c.decodeIfPresent(String.self, forKey: .activeTerminalPaneId)
        agentEngineId = try? c.decodeIfPresent(String.self, forKey: .agentEngineId)
        pinned = ((try? c.decodeIfPresent(Bool.self, forKey: .pinned)) ?? nil) ?? false
        titleRenamed = ((try? c.decodeIfPresent(Bool.self, forKey: .titleRenamed)) ?? nil) ?? false
        workspaceName = try? c.decodeIfPresent(String.self, forKey: .workspaceName)
        resumeId = try? c.decodeIfPresent(String.self, forKey: .resumeId)
    }
}

/// tab 内终端分屏：leaf（持有 sessionId）| split（递归）。缺省当 leaf。
indirect enum TerminalNode: Decodable, Sendable {
    case leaf(TerminalLeaf)
    case split([TerminalNode])

    private enum CodingKeys: String, CodingKey { case type, children }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        if (try? c.decodeIfPresent(String.self, forKey: .type)) == "split" {
            self = .split((try? c.decodeIfPresent(LossyArray<TerminalNode>.self, forKey: .children))??.items ?? [])
            return
        }
        self = .leaf(try TerminalLeaf(from: decoder))
    }
}

struct TerminalLeaf: Decodable, Sendable {
    var id: String
    var sessionId: String?
    /// 「恢复中但尚未 attach」的会话（桌面没切到该布局时常见），背后是真实存在的 PTY。
    var savedSessionId: String?
    var cliTool: String?
    /// leaf 级 CLI 会话 id（分屏各自的 resume id）。
    var resumeId: String?

    init(id: String, sessionId: String? = nil, savedSessionId: String? = nil, cliTool: String? = nil,
         resumeId: String? = nil) {
        self.id = id
        self.sessionId = sessionId
        self.savedSessionId = savedSessionId
        self.cliTool = cliTool
        self.resumeId = resumeId
    }

    private enum CodingKeys: String, CodingKey { case id, sessionId, savedSessionId, cliTool, resumeId }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = (try? c.decodeIfPresent(String.self, forKey: .id)) ?? ""
        sessionId = try? c.decodeIfPresent(String.self, forKey: .sessionId)
        savedSessionId = try? c.decodeIfPresent(String.self, forKey: .savedSessionId)
        cliTool = try? c.decodeIfPresent(String.self, forKey: .cliTool)
        resumeId = try? c.decodeIfPresent(String.self, forKey: .resumeId)
    }

    /// 实际会话 id：已 attach 的 sessionId 优先，其次 savedSessionId。
    var effectiveSessionId: String? { nonEmpty(sessionId) ?? nonEmpty(savedSessionId) }
}

/// 解码数组时跳过坏元素（服务端字段演进不应让整份快照解析失败）。
struct LossyArray<Element: Decodable & Sendable>: Decodable, Sendable {
    var items: [Element]

    init(from decoder: Decoder) throws {
        var c = try decoder.unkeyedContainer()
        var result: [Element] = []
        while !c.isAtEnd {
            if let item = try? c.decode(Element.self) {
                result.append(item)
            } else {
                _ = try? c.decode(Discard.self)
            }
        }
        items = result
    }

    /// 接受任意 JSON 值、只为推进游标（坏元素可能是字符串/null，不能要求是对象）。
    private struct Discard: Decodable {
        init(from decoder: Decoder) throws {}
    }
}

func nonEmpty(_ s: String?) -> String? {
    guard let s, !s.isEmpty else { return nil }
    return s
}

/// ISO8601（带/不带毫秒）。
func parseISO8601(_ text: String) -> Date? {
    if let d = try? Date.ISO8601FormatStyle(includingFractionalSeconds: true).parse(text) { return d }
    return try? Date.ISO8601FormatStyle().parse(text)
}
