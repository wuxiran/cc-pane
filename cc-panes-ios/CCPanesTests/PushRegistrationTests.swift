import XCTest
@testable import CCPanes

/// 推送登记：声明这个版本认得对话推送（电脑端只把对话提醒发给声明过的 App）。
final class PushRegistrationTests: XCTestCase {
    func testRegistrationDeclaresChatCapability() async throws {
        TranscriptStubProtocol.handler = { _ in (200, Data(#"{"registered":true,"apnsConfigured":true}"#.utf8)) }
        defer { TranscriptStubProtocol.handler = nil }
        let api = APIClient(baseURL: URL(string: "http://127.0.0.1:1")!, protocolClasses: [TranscriptStubProtocol.self])
        _ = try await api.registerPush(deviceToken: "ab", environment: "sandbox", bundleId: "com.example.app")
        let body = try XCTUnwrap(TranscriptStubProtocol.lastBody)
        let json = try XCTUnwrap(JSONSerialization.jsonObject(with: body) as? [String: Any])
        XCTAssertEqual(json["capabilities"] as? [String], ["chat"])
        XCTAssertEqual(json["deviceToken"] as? String, "ab")
    }
}
