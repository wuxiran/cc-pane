import Foundation

/// 给在跑的 Claude 终端换一份运行配置（账号 / 供应商），对话接着聊。
/// 电脑的窗口在原标签里重开会话，标签 id、布局、leader / worker 关系都不变；PTY 会话 id 会换新的。
enum ProfileSwitch {
    struct Accepted: Decodable, Sendable {
        var tabId: String?
        var resumeId: String?
        /// 新 PTY 的会话 id（新版电脑端回包时已经拉起新会话）。旧版不带，只能按 resumeId 找。
        var sessionId: String?
    }

    enum Failure: LocalizedError, Equatable {
        case notStarted
        /// 新会话一启动就退出了（账号不可用、启动器报错…），带上电脑上的最后几行输出。
        case exited([String])

        var errorDescription: String? {
            switch self {
            case .notStarted:
                "旧会话已关，新会话还没起来。到电脑上看一下这个标签，或稍后从「会话」里打开。"
            case .exited(let tail) where tail.isEmpty:
                "新配置没能启动，新会话一打开就退出了。换一份配置再试，或到电脑上看一下这个标签。"
            case .exited(let tail):
                "新配置没能启动，新会话一打开就退出了。电脑上的输出：\n" + tail.joined(separator: "\n")
            }
        }
    }

    /// 切换用到的几个接口；测试里换成假的。
    struct Probe: Sendable {
        var switchProfile: @Sendable () async throws -> Accepted
        /// 会话状态（`exited` / `idle` / …）；查不到（还没建好 / 已清掉）→ nil。
        var status: @Sendable (String) async -> String?
        var output: @Sendable (String) async -> [String]
        var liveForResume: @Sendable (String) async -> String?
    }

    /// 新会话活过这么多次轮询才算起来了：启动器报错一般一两秒内就退出。
    static let settlePolls = 3

    /// 换配置并等新会话起来，返回新的会话 id。整个等待有总时限，转圈不会一直挂着。
    /// `profileId == nil` = 「重启会话」：电脑端用当前配置原位重开并续接（同一条路径）。
    static func run(_ api: APIClient, sessionId: String, profileId: String?,
                    timeout: Duration = .seconds(45), interval: Duration = .milliseconds(1500)) async throws -> String {
        let probe = Probe(
            switchProfile: { try await api.switchProfile(sessionId: sessionId, profileId: profileId) },
            status: { try? await api.sessionStatus($0) },
            output: { (try? await api.sessionOutput($0, lines: 12)) ?? [] },
            liveForResume: { try? await api.liveSessionForResume(cliTool: .claude, resumeId: $0) }
        )
        return try await run(probe, sessionId: sessionId, timeout: timeout, interval: interval)
    }

    static func run(_ probe: Probe, sessionId: String, timeout: Duration, interval: Duration) async throws -> String {
        let accepted = try await probe.switchProfile()
        let deadline = ContinuousClock.now.advanced(by: timeout)
        if let next = nonEmpty(accepted.sessionId), next != sessionId {
            return try await watch(probe, next: next, resumeId: nonEmpty(accepted.resumeId),
                                   deadline: deadline, interval: interval)
        }
        // 旧版电脑端：不知道新 id，只能等 CLI 钩子把 resumeId 记到新会话上。
        guard let resumeId = nonEmpty(accepted.resumeId) else { throw Failure.notStarted }
        while ContinuousClock.now < deadline {
            try await Task.sleep(for: interval)
            if let live = await probe.liveForResume(resumeId), live != sessionId { return live }
        }
        throw Failure.notStarted
    }

    /// 盯住已知的新会话：一启动就退出 → 把输出带回去报错；活稳了 → 返回。
    private static func watch(_ probe: Probe, next: String, resumeId: String?,
                              deadline: ContinuousClock.Instant, interval: Duration) async throws -> String {
        var alive = 0
        while true {
            let state = await probe.status(next)
            if state == "exited" || (state == nil && alive > 0) {
                throw Failure.exited(tail(await probe.output(next)))
            }
            if state != nil {
                alive += 1
                if alive >= settlePolls { return next }
                // 钩子已把对话记到新会话上：CLI 真的跑起来了，不必再等。
                if let resumeId, await probe.liveForResume(resumeId) == next { return next }
            }
            if ContinuousClock.now >= deadline {
                // 还活着就交给终端页接着看；一次都没查到才算没起来。
                if alive > 0 { return next }
                throw Failure.notStarted
            }
            try await Task.sleep(for: interval)
        }
    }

    /// 错误原文像不像「这个账号用不了」（403 / 需要 /login / 账号不可用）：这时用同一份配置重启多半
    /// 还会失败，界面应把「换配置」摆在前面。只用于措辞引导，不参与状态判定。
    static func looksLikeAccountProblem(_ text: String) -> Bool {
        let lower = text.lowercased()
        return ["403", "/login", "unavailable", "authentication", "unauthorized", "401"]
            .contains { lower.contains($0) }
    }

    /// 最后几行非空输出。
    static func tail(_ lines: [String], limit: Int = 4) -> [String] {
        Array(lines.map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }.suffix(limit))
    }

    static func message(_ error: Error) -> String {
        switch error {
        case APIError.http(404, _): "电脑端版本太旧，更新后才能在手机上切换。"
        // 0.14.3 之前的电脑端要求必须带配置 id：不认「重启会话」。
        case APIError.http(400, let message) where message.contains("launchProfileId"):
            "电脑端版本太旧，不支持在手机上重启会话。可以先用「切换配置」换一份配置重开。"
        case APIError.http(503, _): "电脑上的 CC-Panes 窗口没有打开，会话没有改动。"
        case APIError.http(504, _): "电脑没有及时回应，可能还在切换。过一会儿到「会话」里看一眼。"
        case APIError.http(_, let message) where !message.isEmpty: message
        case APIError.forbidden: "远程只读模式已拦截。可在桌面端开启「允许已登录的远程会话写入」。"
        default: error.localizedDescription
        }
    }
}

extension APIClient {
    /// `profileId == nil` 时不带该字段：电脑端按「用当前配置重启」处理。
    func switchProfile(sessionId: String, profileId: String?) async throws -> ProfileSwitch.Accepted {
        struct Body: Encodable { var launchProfileId: String? }
        return try await send("POST", "/api/sessions/\(sessionId)/switch-profile", body: Body(launchProfileId: profileId))
    }

    /// 单个会话的状态字符串（`exited` / `idle` / `thinking` …）。
    func sessionStatus(_ id: String) async throws -> String {
        struct Status: Decodable { var status: String }
        let info: Status = try await get("/api/sessions/\(id)/status")
        return info.status
    }
}
