import XCTest
@testable import CCPanes

/// 网络监视：路径变化 → 恢复 / 断开事件；终端会话与 ConnectionHub 收到恢复后立即重连。
@MainActor
final class NetworkMonitorTests: XCTestCase {
    /// 假路径来源：测试里手动推路径。
    private final class FakePathSource: NetworkPathSource, @unchecked Sendable {
        var onChange: (@Sendable (NetworkPath) -> Void)?
        func start(_ onChange: @escaping @Sendable (NetworkPath) -> Void) { self.onChange = onChange }
    }

    func testEventMapping() {
        let wifi = NetworkPath.satisfied(interfaces: "wifi/en0")
        let cell = NetworkPath.satisfied(interfaces: "cellular/pdp_ip0")
        let vpn = NetworkPath.satisfied(interfaces: "other/utun4,wifi/en0")
        XCTAssertNil(NetworkMonitor.event(from: nil, to: wifi), "启动时第一次拿到路径不算恢复")
        XCTAssertEqual(NetworkMonitor.event(from: nil, to: .unsatisfied), .lost)
        XCTAssertEqual(NetworkMonitor.event(from: wifi, to: .unsatisfied), .lost)
        XCTAssertNil(NetworkMonitor.event(from: .unsatisfied, to: .unsatisfied))
        XCTAssertEqual(NetworkMonitor.event(from: .unsatisfied, to: wifi), .recovered)
        XCTAssertEqual(NetworkMonitor.event(from: wifi, to: cell), .recovered, "Wi-Fi → 蜂窝")
        XCTAssertEqual(NetworkMonitor.event(from: wifi, to: vpn), .recovered, "Tailscale / VPN 起来")
        XCTAssertNil(NetworkMonitor.event(from: wifi, to: wifi))
    }

    func testListenersReceiveEventsAndDeadOnesArePruned() async {
        let source = FakePathSource()
        let monitor = NetworkMonitor(source: source)
        var events: [NetworkEvent] = []
        var deadCalls = 0
        monitor.addListener { events.append($0); return true }
        monitor.addListener { _ in deadCalls += 1; return false }
        monitor.receive(.satisfied(interfaces: "wifi/en0"))
        XCTAssertTrue(monitor.isAvailable)
        monitor.receive(.unsatisfied)
        XCTAssertFalse(monitor.isAvailable)
        monitor.receive(.satisfied(interfaces: "cellular/pdp_ip0"))
        XCTAssertEqual(events, [.lost, .recovered])
        XCTAssertEqual(deadCalls, 1, "返回 false 的监听者第一次通知后即移除")

        // 真实来源的回调在后台线程：经主线程转交
        source.onChange?(.unsatisfied)
        for _ in 0..<50 where monitor.isAvailable { try? await Task.sleep(for: .milliseconds(10)) }
        XCTAssertFalse(monitor.isAvailable)
    }

    func testRecoveryReattachesReconnectingTerminal() {
        XCTAssertTrue(TerminalSession.reattachesOnRecovery(.reconnecting))
        XCTAssertTrue(TerminalSession.reattachesOnRecovery(.connecting))
        XCTAssertFalse(TerminalSession.reattachesOnRecovery(.connected))
        XCTAssertFalse(TerminalSession.reattachesOnRecovery(.suspended), "后台不连")
        XCTAssertFalse(TerminalSession.reattachesOnRecovery(.exited(0)))
        XCTAssertFalse(TerminalSession.reattachesOnRecovery(.failed("令牌失效")))

        let monitor = NetworkMonitor(source: nil)
        monitor.receive(.satisfied(interfaces: "wifi/en0"))
        let api = APIClient(baseURL: URL(string: "http://127.0.0.1:1")!)
        let session = TerminalSession(sessionId: "net-1", api: api, canWrite: true, network: monitor)
        defer { session.detach() }
        XCTAssertFalse(session.waitingForNetwork)

        monitor.receive(.unsatisfied)
        XCTAssertTrue(session.waitingForNetwork, "断网：暂停重试，显示「网络不可用」")
        let before = session.generationForTesting
        monitor.receive(.satisfied(interfaces: "cellular/pdp_ip0"))
        XCTAssertFalse(session.waitingForNetwork)
        XCTAssertGreaterThan(session.generationForTesting, before, "恢复即重连，不等退避计时器")
        XCTAssertEqual(session.phase, .connecting, "退避已清零")

        // 已连上 / 后台的会话不受影响
        session.suspend()
        let suspended = session.generationForTesting
        monitor.receive(.satisfied(interfaces: "wifi/en0"))
        XCTAssertEqual(session.generationForTesting, suspended)
        XCTAssertEqual(session.phase, .suspended)
    }

    func testRecoveryMakesHubReprobeComputers() {
        let monitor = NetworkMonitor(source: nil)
        monitor.receive(.satisfied(interfaces: "wifi/en0"))
        let hub = ConnectionHub(vault: TokenVault(store: MemorySecretStore()), probe: { _ in false },
                                defaults: UserDefaults(suiteName: "hub-\(UUID().uuidString)")!,
                                contactsService: MockContactsService.shared, network: monitor)
        hub.sync([Computer(id: "a", name: "a", addresses: ["http://10.0.0.1:1"])])
        let link = hub.links[0]
        link.setStatusForTesting(.online)
        XCTAssertFalse(link.isDue(at: .now))
        monitor.receive(.satisfied(interfaces: "cellular/pdp_ip0"))
        XCTAssertTrue(link.isDue(at: .now), "换网：在线电脑也重新择优地址（局域网 ↔ Tailscale）")
        XCTAssertEqual(link.status, .online, "画面不清空")
    }
}
