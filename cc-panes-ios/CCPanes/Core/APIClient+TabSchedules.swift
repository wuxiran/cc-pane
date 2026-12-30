import Foundation

/// `/api/tab-schedules` 的错误（错误体 `{code, message}`，docs/127 §3）。
enum TabScheduleError: LocalizedError, Equatable, Sendable {
    /// 旧版电脑端没有这些路由（404 且不是约定的 code）：隐藏入口，不当错误报。
    case unsupported
    /// 403 `READ_ONLY`。
    case readOnly
    /// 这条定时已经被删了。
    case scheduleGone
    /// 找不到会话对应的标签。
    case tabNotFound
    case rejected(code: String, message: String)

    var errorDescription: String? {
        switch self {
        case .unsupported: "电脑端 CC-Panes 版本较旧，不支持定时任务"
        case .readOnly: "电脑开启了远程只读，不能修改定时任务。可在桌面端开启「允许已登录的远程会话写入」。"
        case .scheduleGone: "这条定时任务已经被删除"
        case .tabNotFound: "电脑上没有找到这个会话的标签，没法挂定时。先在电脑上打开它再试。"
        case .rejected(let code, let message):
            if !message.isEmpty { message } else {
                switch code {
                case "TAB_SCHEDULE_NEVER_FIRES": "按这个规则不会再触发，请检查时间"
                case "TAB_SCHEDULE_LIMIT": "一个标签最多 20 条定时任务"
                default: "定时任务没有保存成功"
                }
            }
        }
    }

    static func from(status: Int, data: Data) -> any Error {
        let body = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any]
        let code = body?["code"] as? String ?? ""
        let message = body?["message"] as? String ?? ""
        switch (status, code) {
        case (404, "TAB_SCHEDULE_NOT_FOUND"): return TabScheduleError.scheduleGone
        case (404, "TAB_NOT_FOUND"): return TabScheduleError.tabNotFound
        case (404, _): return TabScheduleError.unsupported
        case (403, "READ_ONLY"): return TabScheduleError.readOnly
        case (403, _): return APIError.forbidden(message)
        case (400, _): return TabScheduleError.rejected(code: code, message: message)
        default: return APIError.http(status, message)
        }
    }
}

struct TabSchedulePreview: Codable, Equatable, Sendable {
    var summary: String?
    /// 接下来几次（RFC 3339）。
    var next: [String]
    var dates: [Date] { next.compactMap(parseISO8601) }
}

/// 标签定时任务的接口。
extension APIClient {
    private static let tabSchedulesPath = "/api/tab-schedules"

    func tabSchedules() async throws -> [TabSchedule] {
        let list: LossyArray<TabSchedule> = try await tabScheduleCall("GET", "", body: Optional<Bool>.none)
        return list.items
    }

    func createTabSchedule(_ request: SetTabScheduleRequest) async throws -> TabSchedule {
        try await tabScheduleCall("POST", "", body: request)
    }

    func updateTabSchedule(_ id: String, _ request: SetTabScheduleRequest) async throws -> TabSchedule {
        try await tabScheduleCall("PUT", "/\(id)", body: request)
    }

    func setTabScheduleEnabled(_ id: String, _ enabled: Bool) async throws -> TabSchedule {
        try await tabScheduleCall("POST", "/\(id)/enabled", body: ["enabled": enabled])
    }

    /// 只是登记，电脑端下一跳（约 10 秒内）执行。
    func runTabSchedule(_ id: String) async throws -> TabSchedule {
        try await tabScheduleCall("POST", "/\(id)/run", body: Optional<Bool>.none)
    }

    func tabScheduleRuns(_ id: String) async throws -> [TabScheduleRun] {
        let list: LossyArray<TabScheduleRun> = try await tabScheduleCall("GET", "/\(id)/runs", body: Optional<Bool>.none)
        return list.items
    }

    func deleteTabSchedule(_ id: String) async throws {
        struct Deleted: Decodable { var ok: Bool? }
        let _: Deleted = try await tabScheduleCall("DELETE", "/\(id)", body: Optional<Bool>.none)
    }

    func previewTabSchedule(_ rule: TabScheduleRule, _ options: TabScheduleOptions, count: Int = 3) async throws -> TabSchedulePreview {
        struct Body: Encodable { var rule: TabScheduleRule; var options: TabScheduleOptions; var count: Int }
        return try await tabScheduleCall("POST", "/preview", body: Body(rule: rule, options: options, count: count))
    }

    private func tabScheduleCall<T: Decodable, B: Encodable>(_ method: String, _ suffix: String, body: B?) async throws -> T {
        let (status, data) = try await exchange(method, Self.tabSchedulesPath + suffix, body: body)
        guard (200..<300).contains(status) else { throw TabScheduleError.from(status: status, data: data) }
        do {
            return try JSONDecoder().decode(T.self, from: data)
        } catch {
            throw APIError.decoding(String(describing: error))
        }
    }
}
