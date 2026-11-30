import Foundation

/// 定时任务定义（Rust `AutomationDef`，`/api/automations*`，docs/95）。字段与桌面 `web/types/automation.ts` 一致。
struct AutomationDef: Codable, Identifiable, Sendable, Hashable {
    var id: String
    var name: String
    var prompt: String
    var cwd: String
    var workspaceName: String?
    var engineId: String
    /// 5 字段 cron（分 时 日 月 周）。
    var schedule: String
    var enabled: Bool
    var graceMinutes: Int
    var timeoutMinutes: Int
    var autoApprove: Bool
    var createdAt: Int64
    var updatedAt: Int64
    /// 下一次到期（unix 毫秒）。
    var nextRunAt: Int64?

    init(id: String = "", name: String, prompt: String, cwd: String, workspaceName: String?, engineId: String,
         schedule: String, enabled: Bool = true, graceMinutes: Int = 10, timeoutMinutes: Int = 30,
         autoApprove: Bool = true, createdAt: Int64 = 0, updatedAt: Int64 = 0, nextRunAt: Int64? = nil) {
        self.id = id
        self.name = name
        self.prompt = prompt
        self.cwd = cwd
        self.workspaceName = workspaceName
        self.engineId = engineId
        self.schedule = schedule
        self.enabled = enabled
        self.graceMinutes = graceMinutes
        self.timeoutMinutes = timeoutMinutes
        self.autoApprove = autoApprove
        self.createdAt = createdAt
        self.updatedAt = updatedAt
        self.nextRunAt = nextRunAt
    }

    /// 后端带 serde default 的字段在旧定义里可能缺失：这里同口径给默认值。
    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decodeIfPresent(String.self, forKey: .id) ?? ""
        name = try c.decode(String.self, forKey: .name)
        prompt = try c.decode(String.self, forKey: .prompt)
        cwd = try c.decode(String.self, forKey: .cwd)
        workspaceName = try c.decodeIfPresent(String.self, forKey: .workspaceName)
        engineId = try c.decode(String.self, forKey: .engineId)
        schedule = try c.decode(String.self, forKey: .schedule)
        enabled = try c.decodeIfPresent(Bool.self, forKey: .enabled) ?? true
        graceMinutes = try c.decodeIfPresent(Int.self, forKey: .graceMinutes) ?? 10
        timeoutMinutes = try c.decodeIfPresent(Int.self, forKey: .timeoutMinutes) ?? 30
        autoApprove = try c.decodeIfPresent(Bool.self, forKey: .autoApprove) ?? true
        createdAt = try c.decodeIfPresent(Int64.self, forKey: .createdAt) ?? 0
        updatedAt = try c.decodeIfPresent(Int64.self, forKey: .updatedAt) ?? 0
        nextRunAt = try c.decodeIfPresent(Int64.self, forKey: .nextRunAt)
    }
}

/// 一次运行记录（Rust `AutomationRun`）。
struct AutomationRun: Decodable, Identifiable, Sendable, Hashable {
    var id: String
    var automationId: String
    var scheduledFor: Int64
    var startedAt: Int64
    var finishedAt: Int64?
    /// completed | failed | skipped_missed | skipped_overlap
    var status: String
    var stopReason: String?
    var detail: String?

    enum Tone { case success, danger, muted }

    var label: String { Self.label(status) }

    var tone: Tone {
        switch status {
        case "completed": .success
        case "failed": .danger
        default: .muted
        }
    }

    var durationSeconds: Int? {
        finishedAt.map { max(0, Int((Double($0 - startedAt) / 1000).rounded())) }
    }

    static func label(_ status: String) -> String {
        switch status {
        case "completed": "已完成"
        case "failed": "失败"
        case "skipped_missed": "已错过"
        case "skipped_overlap": "已跳过（上次未结束）"
        default: status
        }
    }
}

extension APIClient {
    func automations() async throws -> [AutomationDef] { try await get("/api/automations") }

    func automation(_ id: String) async throws -> AutomationDef { try await get("/api/automations/\(id)") }

    func automationRuns(_ id: String) async throws -> [AutomationRun] { try await get("/api/automations/\(id)/runs") }

    /// 新建（id 为空）走 POST，已有走 PUT——与桌面 `save_automation` 一条命令两种语义对应。
    func saveAutomation(_ def: AutomationDef) async throws -> AutomationDef {
        if def.id.isEmpty {
            return try await send("POST", "/api/automations", body: def)
        }
        return try await send("PUT", "/api/automations/\(def.id)", body: def)
    }

    func setAutomationEnabled(_ id: String, enabled: Bool) async throws -> AutomationDef {
        struct Body: Encodable { let enabled: Bool }
        return try await send("POST", "/api/automations/\(id)/enabled", body: Body(enabled: enabled))
    }

    func runAutomationNow(_ id: String) async throws {
        struct Accepted: Decodable {}
        let _: Accepted? = try await send("POST", "/api/automations/\(id)/run", body: [String: String]())
    }

    func acpEngines() async throws -> [AcpEngineInfo] { try await get("/api/acp/engines") }
}
