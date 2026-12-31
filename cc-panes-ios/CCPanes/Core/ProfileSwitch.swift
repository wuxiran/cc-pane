import Foundation

/// 给在跑的 Claude 终端换一份运行配置（账号 / 供应商），对话接着聊。
/// 电脑的窗口在原标签里重开会话，标签 id、布局、leader / worker 关系都不变；PTY 会话 id 会换新的。
enum ProfileSwitch {
    struct Accepted: Decodable, Sendable {
        var tabId: String?
        var resumeId: String?
    }

    enum Failure: LocalizedError, Equatable {
        case notStarted

        var errorDescription: String? { "旧会话已关，新会话还没起来。到电脑上看一下这个标签，或稍后从「会话」里打开。" }
    }

    /// 换配置并等新会话起来，返回新的会话 id。
    static func run(_ api: APIClient, sessionId: String, profileId: String,
                    attempts: Int = 40, interval: Duration = .milliseconds(1500)) async throws -> String {
        let accepted = try await api.switchProfile(sessionId: sessionId, profileId: profileId)
        guard let resumeId = nonEmpty(accepted.resumeId) else { throw Failure.notStarted }
        for _ in 0..<attempts {
            try await Task.sleep(for: interval)
            if let live = try? await api.liveSessionForResume(cliTool: .claude, resumeId: resumeId), live != sessionId {
                return live
            }
        }
        throw Failure.notStarted
    }

    static func message(_ error: Error) -> String {
        switch error {
        case APIError.http(404, _): "电脑端版本太旧，更新后才能在手机上切换。"
        case APIError.http(503, _): "电脑上的 CC-Panes 窗口没有打开，会话没有改动。"
        case APIError.http(504, _): "电脑没有及时回应，可能还在切换。过一会儿到「会话」里看一眼。"
        case APIError.http(_, let message) where !message.isEmpty: message
        case APIError.forbidden: "远程只读模式已拦截。可在桌面端开启「允许已登录的远程会话写入」。"
        default: error.localizedDescription
        }
    }
}

extension APIClient {
    func switchProfile(sessionId: String, profileId: String) async throws -> ProfileSwitch.Accepted {
        struct Body: Encodable { var launchProfileId: String }
        return try await send("POST", "/api/sessions/\(sessionId)/switch-profile", body: Body(launchProfileId: profileId))
    }
}
