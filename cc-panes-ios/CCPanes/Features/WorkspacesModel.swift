import Foundation
import Observation

/// 「工作区」tab：工作空间树 + 启动历史（启动 sheet 的「最近启动」）。进入加载一次，下拉刷新。
@MainActor
@Observable
final class WorkspacesModel {
    private(set) var workspaces: [Workspace] = []
    private(set) var history: [LaunchRecord] = []
    /// 会话索引（标题 / 最近进展 / 最后活动时间）：工作区首页「继续」与「全部历史」的数据。
    /// 旧版电脑端没有这个接口时保持为空，页面只是不显示这两块。
    private(set) var index: [SessionIndexEntry] = []
    /// 电脑上的运行配置：会话行标出它是用哪份配置（哪个环境）跑的。
    private(set) var profiles: [LaunchProfileOption] = []
    private(set) var loaded = false
    private(set) var error: String?
    /// 最近一轮拉取的结果（连接健康度信号）。
    private(set) var lastOutcome: RefreshOutcome = .skipped

    private let api: APIClient
    /// 调试：`-mockMirror YES` 用内置样例工作空间（与镜像样例同一批项目路径），不访问接口。
    private let mock: Bool

    init(api: APIClient, mock: Bool = false) {
        self.api = api
        self.mock = mock
    }

    var metrics: WorkspaceMetrics { WorkspaceMetrics(workspaces) }

    func reload() async {
        if mock {
            workspaces = Self.sorted(MirrorFixture.workspaces())
            index = MirrorFixture.sessionIndex()
            loaded = true
            lastOutcome = .ok
            return
        }
        let api = self.api
        async let list = api.workspaces()
        async let records = api.launchHistory(limit: 100)
        async let entries = api.sessionIndex(limit: 200)
        async let options = api.launchProfiles()
        do {
            workspaces = Self.sorted(try await list)
            error = nil
            lastOutcome = .ok
        } catch {
            lastOutcome = .of(error)
            if workspaces.isEmpty { self.error = error.localizedDescription }
        }
        history = (try? await records) ?? history
        index = (try? await entries) ?? index
        profiles = (try? await options) ?? profiles
        loaded = true
    }

    /// 某项目最近可恢复的启动记录（最多 5 条）。
    func resumable(for target: LaunchTarget) -> [LaunchRecord] {
        guard let cwd = target.request?.cwd else { return [] }
        return resumable(path: cwd)
    }

    func resumable(path: String) -> [LaunchRecord] {
        let key = normalizeProjectPath(path)
        return Array(history.filter { $0.canResume && normalizeProjectPath($0.projectPath ?? "") == key }.prefix(5))
    }

    /// 最近启动过的项目（按启动时间倒序、同项目去重），仅限仍在工作空间里的项目。
    func recentProjects(limit: Int = 8) -> [RecentProject] {
        var index: [String: (Workspace, WorkspaceProject)] = [:]
        for ws in workspaces {
            for project in ws.projects { index[normalizeProjectPath(project.path)] = index[normalizeProjectPath(project.path)] ?? (ws, project) }
        }
        var seen = Set<String>()
        var result: [RecentProject] = []
        for record in history {
            let key = normalizeProjectPath(record.projectPath ?? "")
            guard let (ws, project) = index[key], seen.insert(key).inserted else { continue }
            result.append(RecentProject(workspace: ws, project: project, record: record))
            if result.count >= limit { break }
        }
        return result
    }

    /// 置顶在前，其余按显示名；已归档的不展示（Flutter 版未过滤归档）。
    nonisolated static func sorted(_ list: [Workspace]) -> [Workspace] {
        list.filter { $0.archivedAt == nil }.sorted { a, b in
            if a.isPinned != b.isPinned { return a.isPinned }
            return a.displayName.localizedStandardCompare(b.displayName) == .orderedAscending
        }
    }
}

struct WorkspaceMetrics: Equatable, Sendable {
    var workspaces: Int
    var projects: Int
    var pinned: Int
    var hidden: Int

    init(workspaces: Int, projects: Int, pinned: Int, hidden: Int) {
        self.workspaces = workspaces
        self.projects = projects
        self.pinned = pinned
        self.hidden = hidden
    }

    init(_ list: [Workspace]) {
        workspaces = list.count
        projects = list.reduce(0) { $0 + $1.projects.count }
        pinned = list.filter(\.isPinned).count
        hidden = list.filter(\.isHidden).count
    }
}

struct RecentProject: Identifiable {
    let workspace: Workspace
    let project: WorkspaceProject
    let record: LaunchRecord
    var id: String { workspace.id + "/" + project.id }
    var launchedAt: Date? { record.launchedAt.flatMap(parseLooseISO8601) }
}

/// 兼容微秒精度 / 带时区偏移的 ISO8601（launch-history 的 `2026-11-27T09:59:00.649625+00:00`）。
func parseLooseISO8601(_ text: String) -> Date? {
    if let date = parseISO8601(text) { return date }
    // 小数秒截到 3 位再试
    guard let dot = text.firstIndex(of: ".") else { return nil }
    let tail = text[text.index(after: dot)...]
    let digits = tail.prefix(while: \.isNumber)
    let rest = tail.dropFirst(digits.count)
    return parseISO8601(String(text[..<dot]) + "." + String(digits.prefix(3)) + rest)
}
