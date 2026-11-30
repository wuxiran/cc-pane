import XCTest
@testable import CCPanes

final class MacPrivacyHintTests: XCTestCase {
    private func decode(_ json: String) throws -> DeviceInfo {
        try JSONDecoder().decode(DeviceInfo.self, from: Data(json.utf8))
    }

    func testDeniedShowsHint() throws {
        let info = try decode(#"{"hostname":"mac","macPrivacy":{"fullDiskAccess":"denied"}}"#)
        XCTAssertTrue(MacPrivacyHint.needsHint(info))
    }

    func testGrantedUnknownOrMissingStaysQuiet() throws {
        XCTAssertFalse(MacPrivacyHint.needsHint(try decode(#"{"macPrivacy":{"fullDiskAccess":"granted"}}"#)))
        XCTAssertFalse(MacPrivacyHint.needsHint(try decode(#"{"macPrivacy":{"fullDiskAccess":"unknown"}}"#)))
        // 旧服务端 / Windows / Linux 没有该字段
        XCTAssertFalse(MacPrivacyHint.needsHint(try decode(#"{"hostname":"win"}"#)))
        XCTAssertFalse(MacPrivacyHint.needsHint(nil))
    }
}
