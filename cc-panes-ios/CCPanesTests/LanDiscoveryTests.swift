import XCTest
@testable import CCPanes

final class LanDiscoveryTests: XCTestCase {
    func testPickIPv4PrefersPrivateAndSkipsLoopbackLinkLocal() {
        XCTAssertEqual(LanDiscovery.pickIPv4(["127.0.0.1", "169.254.3.4", "8.8.8.8", "100.101.1.2", "192.168.1.20%en0"]),
                       "192.168.1.20")
        XCTAssertEqual(LanDiscovery.pickIPv4(["8.8.8.8", "100.101.1.2"]), "100.101.1.2")
        XCTAssertNil(LanDiscovery.pickIPv4(["127.0.0.1", "fe80::1", "garbage"]))
        // 模拟器与宿主共用网络栈：回环只作最后选择
        XCTAssertEqual(LanDiscovery.pickIPv4(["127.0.0.1"], allowLoopback: true), "127.0.0.1")
        XCTAssertEqual(LanDiscovery.pickIPv4(["127.0.0.1", "10.0.0.8"], allowLoopback: true), "10.0.0.8")
    }

    func testTxtAndMergeDedupByInstance() {
        let txt = ["instanceId": "abc", "name": "wuxiran-MBP", "port": "18081", "version": "0.13.6"]
        let first = LanDiscovery.computer(serviceName: "wuxiran-MBP-abc123", txt: txt, servicePort: 9)
        XCTAssertEqual(first.id, "abc")
        XCTAssertEqual(first.port, 18081) // TXT 端口优先

        var resolved = first
        resolved.host = "192.168.1.20"
        var list = LanDiscovery.merge([], resolved)
        // 同一实例再次回报（另一网卡 / 结果刷新，未解析）：不重复、不丢已解析地址
        list = LanDiscovery.merge(list, first)
        XCTAssertEqual(list.count, 1)
        XCTAssertEqual(list[0].address, "http://192.168.1.20:18081")

        // 缺 instanceId 退回服务名作键
        let other = LanDiscovery.computer(serviceName: "box", txt: [:], servicePort: 18080)
        list = LanDiscovery.merge(list, other)
        XCTAssertEqual(list.map(\.id), ["box", "abc"])
        XCTAssertEqual(list[0].name, "box")
    }
}
