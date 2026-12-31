import Foundation

/// 电脑端的一份运行配置（GET /api/launch-profiles 元素）。只取挑选要用的字段。
struct LaunchProfileOption: Decodable, Identifiable, Equatable, Sendable {
    var id: String
    var name: String
    /// 用户起的短名；没起为 nil。
    var alias: String? = nil
    var targetTools: [String]?
    var isDefault: Bool?

    /// 没写适用 CLI = 都能用（与电脑端同口径）。
    func matches(_ cli: String) -> Bool { targetTools?.isEmpty != false || targetTools?.contains(cli) == true }

    /// 列表里挤在一行用的短名：别名优先；名称以 CLI 名开头时去掉这段（旁边已经写了 CLI）。
    func shortLabel(cli: String) -> String {
        if let alias = alias.flatMap(nonEmpty) { return alias }
        let display = cliDisplayName(cli)
        for prefix in [display + " · ", display + " "] where name.hasPrefix(prefix) {
            if let rest = nonEmpty(String(name.dropFirst(prefix.count))) { return rest }
        }
        return name
    }
}

extension APIClient {
    func launchProfiles() async throws -> [LaunchProfileOption] { try await get("/api/launch-profiles") }
}

/// 每台电脑、每个 CLI 上次选的运行配置（存在手机上）。nil = 跟随电脑端的设置。
enum LaunchProfileChoice {
    /// 终端和 Agent 对话分开记：不选时两者的默认行为不同。
    enum Surface: String { case terminal, chat }

    static func key(_ computerId: String, _ cli: String, _ surface: Surface) -> String {
        "ccpanes.launchProfile.\(surface.rawValue).\(computerId).\(cli)"
    }

    static func get(_ computerId: String, _ cli: String, _ surface: Surface,
                    defaults: UserDefaults = .standard) -> String? {
        defaults.string(forKey: key(computerId, cli, surface)).flatMap(nonEmpty)
    }

    static func set(_ id: String?, _ computerId: String, _ cli: String, _ surface: Surface, name: String? = nil,
                    defaults: UserDefaults = .standard) {
        defaults.set(id, forKey: key(computerId, cli, surface))
        defaults.set(id == nil ? nil : name, forKey: key(computerId, cli, surface) + ".name")
    }

    /// 启动前核对记住的配置还在不在：电脑上删掉了（或改成不适用这个 CLI）就忘掉它。
    /// 带着失效的 id 去启动，电脑端会悄悄换成全局默认配置，可能是另一个账号。
    /// `load` 返回 nil = 没拉到列表，无从判断，照旧带上。
    static func validated(_ computerId: String, _ cli: String, _ surface: Surface, defaults: UserDefaults = .standard,
                          isolation: isolated (any Actor)? = #isolation, load: () async -> [LaunchProfileOption]?) async -> String? {
        guard let id = get(computerId, cli, surface, defaults: defaults), let options = await load() else {
            return get(computerId, cli, surface, defaults: defaults)
        }
        let option = options.first { $0.id == id && $0.matches(cli) }
        set(option?.id, computerId, cli, surface, name: option?.name, defaults: defaults)
        return option?.id
    }

    /// 快速启动按钮上标出会用哪份配置；没选过就只写 CLI 名。
    static func quickLabel(_ tool: CliTool, computerId: String, defaults: UserDefaults = .standard) -> String {
        guard tool != .none, get(computerId, tool.rawValue, .terminal, defaults: defaults) != nil else { return tool.label }
        let name = defaults.string(forKey: key(computerId, tool.rawValue, .terminal) + ".name").flatMap(nonEmpty)
        return tool.label + " · " + (name ?? "已选配置")
    }

    /// 对话引擎能用哪个 CLI 的运行配置；nil = 不支持。
    static func cli(forEngine engineId: String) -> String? {
        switch engineId {
        case "claude": "claude"
        case "codex", "codex-app-server": "codex"
        default: nil
        }
    }
}
