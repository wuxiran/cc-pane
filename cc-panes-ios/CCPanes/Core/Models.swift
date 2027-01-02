import Foundation

/// GET /api/auth/status
struct AuthStatus: Decodable, Sendable {
    var authRequired: Bool
    var authenticated: Bool
    var username: String?
    var readOnly: Bool
    var remoteAuthenticatedWrite: Bool?

    /// 远程只读模式下，只有开了「允许已登录的远程会话写入」才可操作终端。
    var canWrite: Bool { !readOnly || (remoteAuthenticatedWrite ?? false) }
}

/// GET /api/sessions 元素（cc-panes-core SessionStatusInfo）。
struct SessionInfo: Decodable, Identifiable, Sendable, Hashable {
    var sessionId: String
    var status: String
    var lastOutputAt: Int64?
    var updatedAt: Int64?
    var pid: Int?
    var exitCode: Int?
    var currentToolName: String?
    var currentToolSummary: String?
    var runtimeKind: String?
    /// 用户最后发给它的一句话（旧版电脑端没有）。
    var lastPrompt: String?
    /// AI 最后的回复；`status == "error"` 时是错误原文（如「API Error: 403 …」）。旧版电脑端没有。
    var lastReply: String?

    var id: String { sessionId }
    var exited: Bool { exitCode != nil || status == "exited" }
}

/// POST /api/sessions 的回包。`reusedExisting` = 续接的对话已有终端在跑，电脑端没有新建，
/// `sessionId` 就是那个在跑的终端（旧版电脑端不回这个字段 → false）。
struct CreatedSession: Decodable, Sendable, Equatable {
    var sessionId: String
    var reusedExisting: Bool

    init(sessionId: String, reusedExisting: Bool = false) {
        self.sessionId = sessionId
        self.reusedExisting = reusedExisting
    }

    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        sessionId = try container.decode(String.self, forKey: .sessionId)
        reusedExisting = try container.decodeIfPresent(Bool.self, forKey: .reusedExisting) ?? false
    }

    private enum CodingKeys: String, CodingKey { case sessionId, reusedExisting }
}

/// GET /api/launch-history 元素：会话起名 + 启动 sheet 的「最近启动（可恢复）」。
struct LaunchRecord: Decodable, Sendable, Equatable {
    var id: Int?
    var projectName: String?
    var projectPath: String?
    var ptySessionId: String?
    var cliTool: String?
    var workspaceName: String?
    var launchedAt: String?
    var resumeSessionId: String?
    var lastPrompt: String?
    /// 实际启动目录（worktree / 子目录启动时与 projectPath 不同）。
    var launchCwd: String? = nil
    /// 启动时用的运行配置。
    var launchProfileId: String? = nil

    var canResume: Bool { resumeSessionId?.isEmpty == false }
}

/// GET /api/workspaces 元素。
struct Workspace: Decodable, Identifiable, Sendable, Hashable {
    var id: String
    var name: String
    var alias: String?
    var path: String?
    var hidden: Bool?
    var pinned: Bool?
    var archivedAt: String?
    var projects: [WorkspaceProject]
    // 以下字段供 iPad 侧栏按桌面端口径排序 / 分组 / 加徽章（后端 Workspace 原样下发，全部可缺失）
    var group: String?
    /// 颜色预设：red / amber / green / blue / purple / pink / cyan / gray。
    var color: String?
    var sortOrder: Int?
    var createdAt: String?
    var isDefault = false
    var isAgentChat = false
    var providerId: String?
    /// local / wsl / ssh（缺省 local）。
    var defaultEnvironment: String?

    var displayName: String { (alias?.isEmpty == false ? alias : nil) ?? name }
    var isPinned: Bool { pinned ?? false }
    var isHidden: Bool { hidden ?? false }

    enum CodingKeys: String, CodingKey {
        case id, name, alias, path, hidden, pinned, archivedAt, projects
        case group, color, sortOrder, createdAt, isDefault, isAgentChat, providerId, defaultEnvironment
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        name = try c.decode(String.self, forKey: .name)
        id = try c.decodeIfPresent(String.self, forKey: .id) ?? name
        alias = try c.decodeIfPresent(String.self, forKey: .alias)
        path = try c.decodeIfPresent(String.self, forKey: .path)
        hidden = try c.decodeIfPresent(Bool.self, forKey: .hidden)
        pinned = try c.decodeIfPresent(Bool.self, forKey: .pinned)
        archivedAt = try c.decodeIfPresent(String.self, forKey: .archivedAt)
        projects = try c.decodeIfPresent([WorkspaceProject].self, forKey: .projects) ?? []
        group = try? c.decodeIfPresent(String.self, forKey: .group)
        color = try? c.decodeIfPresent(String.self, forKey: .color)
        sortOrder = try? c.decodeIfPresent(Int.self, forKey: .sortOrder)
        createdAt = try? c.decodeIfPresent(String.self, forKey: .createdAt)
        isDefault = ((try? c.decodeIfPresent(Bool.self, forKey: .isDefault)) ?? nil) ?? false
        isAgentChat = ((try? c.decodeIfPresent(Bool.self, forKey: .isAgentChat)) ?? nil) ?? false
        providerId = try? c.decodeIfPresent(String.self, forKey: .providerId)
        defaultEnvironment = try? c.decodeIfPresent(String.self, forKey: .defaultEnvironment)
    }
}

struct WorkspaceProject: Decodable, Identifiable, Sendable, Hashable {
    var id: String
    var path: String
    var alias: String?
    /// WSL 项目的发行版内路径（桌面 WSL 徽章判据之一）。
    var wslRemotePath: String? = nil
    /// SSH 项目（只关心有无，内容不解析）。
    var ssh: Presence? = nil

    /// 「字段存在」标记：接受任意 JSON 值。
    struct Presence: Decodable, Sendable, Hashable {
        init() {}
        init(from decoder: Decoder) throws {}
    }

    var displayName: String {
        if let alias, !alias.isEmpty { return alias }
        return pathBasename(path)
    }
}

/// 项目显示名：路径最后一段（兼容 Windows 反斜杠）。
func pathBasename(_ path: String) -> String {
    let parts = path.split(whereSeparator: { $0 == "/" || $0 == "\\" })
    return parts.last.map(String.init) ?? path
}

struct TerminalGeometry: Codable, Sendable, Equatable {
    var cols: Int
    var rows: Int
}

/// delta 窗口内的 PTY resize：`offset` 为 delta 字符串的 UTF-16 下标，重放到此处前换网格。
struct TerminalDeltaResize: Codable, Sendable, Equatable {
    var offset: Int
    var cols: Int
    var rows: Int
}

struct TerminalCheckpoint: Decodable, Sendable {
    var snapshotAnsi: String
    var cols: Int
    var rows: Int
}

/// GET /api/sessions/{id}/recovery-snapshot：照片（直写）+ delta（raw 字节）+ 末尾序号。
struct RecoverySnapshot: Decodable, Sendable {
    var checkpoint: TerminalCheckpoint?
    var delta: String
    var endSeq: UInt64
    var deltaGeometry: TerminalGeometry?
    var deltaResizes: [TerminalDeltaResize]?
    /// 输出流的 epoch（十进制字符串）：会话 / daemon 重启后变化，旧序号随之作废。
    var checkpointEpoch: String?
    /// 服务端按 `sinceSeq` 只回了增量时回显该序号；nil = 完整快照（旧版电脑端恒为 nil）。
    var sinceSeq: UInt64?

    /// 照片拍摄时的网格（照片必须按它写入）。
    var photoGeometry: TerminalGeometry? {
        checkpoint.map { TerminalGeometry(cols: $0.cols, rows: $0.rows) }
    }

    /// delta 起点网格：优先 delta 起点尺寸，其次照片尺寸。
    var geometry: TerminalGeometry? {
        deltaGeometry ?? photoGeometry
    }
}

/// 旧版 GET /api/sessions/{id}/snapshot（无序号），recovery 不可用时兜底。
struct ReplaySnapshot: Decodable, Sendable {
    var data: String
}

enum CliTool: String, CaseIterable, Identifiable, Sendable {
    case claude, codex, none
    var id: String { rawValue }
    var label: String {
        switch self {
        case .claude: "Claude Code"
        case .codex: "Codex"
        case .none: "终端"
        }
    }
    var systemImage: String {
        switch self {
        case .claude: "sparkles"
        case .codex: "chevron.left.forwardslash.chevron.right"
        case .none: "terminal"
        }
    }
}
