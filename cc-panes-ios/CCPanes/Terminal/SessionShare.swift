import Foundation

/// 终端会话的可复制信息（对应桌面终端右键「复制 ▸」与标签右键「复制 CCP ID」）。
/// 格式与桌面 `web/components/panes/terminal/terminalSessionShare.ts` 一致。
struct SessionShareMeta: Hashable, Sendable {
    /// 桌面标签 id（`tab-<uuid>`）= 「CCP ID」，MCP `message_tab` / `list_panes` 用的就是它。
    var tabId: String?
    /// CLI 的会话 id（claude --resume / codex resume 用）。
    var resumeId: String?
    var cliTool: String?
    var cwd: String?
    var projectPath: String?
    var workspaceName: String?

    /// 还缺「更早的对话 / 收藏」要用的信息：CLI、续接 id、目录。
    var needsLaunchRecord: Bool {
        cliTool == nil || SessionShare.shareableResumeId(resumeId) == nil || cwd == nil
    }

    /// 自己没有的字段用 `other` 的补上（自己有的为准）。
    func filling(_ other: SessionShareMeta) -> SessionShareMeta {
        SessionShareMeta(tabId: tabId ?? other.tabId, resumeId: resumeId ?? other.resumeId,
                         cliTool: cliTool ?? other.cliTool, cwd: cwd ?? other.cwd,
                         projectPath: projectPath ?? other.projectPath,
                         workspaceName: workspaceName ?? other.workspaceName)
    }

    /// 用启动记录补上缺的字段（镜像卡片没带续接 id / 目录时）。
    func filled(from record: LaunchRecord?) -> SessionShareMeta {
        guard let record else { return self }
        var out = self
        if out.resumeId == nil { out.resumeId = nonEmpty(record.resumeSessionId) }
        if out.cliTool == nil { out.cliTool = nonEmpty(record.cliTool) }
        if out.cwd == nil { out.cwd = nonEmpty(record.launchCwd) ?? nonEmpty(record.projectPath) }
        if out.projectPath == nil { out.projectPath = nonEmpty(record.projectPath) }
        if out.workspaceName == nil { out.workspaceName = nonEmpty(record.workspaceName) }
        return out
    }
}

enum SessionShare {
    /// 与桌面同规则：只认安全字符，"new" 不算。
    static func shareableResumeId(_ id: String?) -> String? {
        guard let id, id != "new", (1...128).contains(id.count),
              id.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "_" || $0 == "-") }) else { return nil }
        return id
    }

    static func shellQuote(_ value: String) -> String {
        "'" + value.replacingOccurrences(of: "'", with: "'\\''") + "'"
    }

    /// `cd '<cwd>' && claude --resume <id>` / `codex resume <id>`；其他 CLI 不猜命令。
    static func resumeCommand(_ meta: SessionShareMeta) -> String? {
        guard let id = shareableResumeId(meta.resumeId) else { return nil }
        let resume: String
        switch meta.cliTool {
        case "claude": resume = "claude --resume \(id)"
        case "codex": resume = "codex resume \(id)"
        default: return nil
        }
        guard let cwd = nonEmpty(meta.cwd) else { return resume }
        return "cd \(shellQuote(cwd)) && \(resume)"
    }

    /// 白名单字段的 JSON（与桌面键名一致，手机拿不到的字段为 null）。
    static func infoJSON(_ meta: SessionShareMeta, ptySessionId: String) -> String {
        let fields: [(String, String?)] = [
            ("cliTool", meta.cliTool),
            ("resumeId", shareableResumeId(meta.resumeId)),
            ("ptySessionId", ptySessionId),
            ("cwd", meta.cwd),
            ("projectPath", meta.projectPath),
            ("workspaceName", meta.workspaceName),
            ("tabId", meta.tabId),
        ]
        let body = fields.map { key, value in
            "  \"\(key)\": " + (value.map(jsonString) ?? "null")
        }.joined(separator: ",\n")
        return "{\n\(body),\n  \"runtime\": \"local\"\n}"
    }

    /// `ccpanes://v1/session?cli=&id=&project=`（只放 projectPath，接收方只认已注册项目）。
    static func deepLink(_ meta: SessionShareMeta) -> String? {
        guard let id = shareableResumeId(meta.resumeId), let project = nonEmpty(meta.projectPath),
              meta.cliTool == "claude" || meta.cliTool == "codex" else { return nil }
        var components = URLComponents()
        components.scheme = "ccpanes"
        components.host = "v1"
        components.path = "/session"
        components.queryItems = [
            URLQueryItem(name: "cli", value: meta.cliTool),
            URLQueryItem(name: "id", value: id),
            URLQueryItem(name: "project", value: project),
        ]
        return components.url?.absoluteString
    }

    private static func jsonString(_ value: String) -> String {
        let data = (try? JSONEncoder().encode(value)) ?? Data("\"\"".utf8)
        return String(decoding: data, as: UTF8.self)
    }
}
