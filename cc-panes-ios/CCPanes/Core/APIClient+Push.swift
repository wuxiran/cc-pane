import Foundation

/// 电脑端推送登记（`/api/push/*`，仅设备令牌）。旧版电脑端没有这些接口 → `APIError.http(404, …)`。
struct PushRegistrationStatus: Decodable, Equatable, Sendable {
    var registered: Bool
    /// 电脑端是否配好了 APNs 密钥（没配时登记照收，但不会真推）。
    var apnsConfigured: Bool
}

extension APIClient {
    func registerPush(deviceToken: String, environment: String, bundleId: String) async throws -> PushRegistrationStatus {
        struct Body: Encodable {
            var deviceToken: String
            var platform = "ios"
            var environment: String
            var bundleId: String
            /// 这个版本认得的推送类型。电脑端只把对话提醒发给带 `chat` 的（1.0.0 会当成终端打开）；旧版电脑端忽略这一项。
            var capabilities = ["chat"]
        }
        return try await send("POST", "/api/push/register",
                              body: Body(deviceToken: deviceToken, environment: environment, bundleId: bundleId))
    }

    /// 上报关注列表（推送只推这些会话；旧版电脑端 404）。
    func pushWatch(_ payload: PushWatchPayload) async throws {
        let _: PushRegistrationStatus = try await send("POST", "/api/push/watch", body: payload)
    }

    func unregisterPush(deviceToken: String?) async throws {
        struct Body: Encodable { var deviceToken: String? }
        struct Removed: Decodable { var removed: Int }
        let _: Removed = try await send("DELETE", "/api/push/register", body: Body(deviceToken: deviceToken))
    }
}
