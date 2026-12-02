import Foundation
import Network
import Observation

/// 系统网络路径的简化值：能不能上网 + 走的是哪些接口（Wi-Fi / 蜂窝 / VPN…）。
enum NetworkPath: Equatable, Sendable {
    /// `interfaces`：接口签名（类型 + 名字，排序后拼接），用来认出 Wi-Fi ↔ 蜂窝、Tailscale / VPN 起落。
    case satisfied(interfaces: String)
    case unsatisfied
}

/// 网络变化事件。
enum NetworkEvent: Equatable, Sendable {
    /// 恢复可用，或换了一条路（换网 / VPN 起落）：该立刻重连，不再等退避计时器。
    case recovered
    /// 不可用：别再空转重试，等恢复。
    case lost
}

/// 路径来源（真机用 `NWPathMonitor`，测试注入假的）。
protocol NetworkPathSource: AnyObject, Sendable {
    func start(_ onChange: @escaping @Sendable (NetworkPath) -> Void)
}

/// `NWPathMonitor` 封装：回调在后台队列，交给 `NetworkMonitor` 回主线程处理。
final class SystemNetworkPathSource: NetworkPathSource, @unchecked Sendable {
    private let monitor = NWPathMonitor()
    private let queue = DispatchQueue(label: "com.ccpanes.ios.network-path")

    func start(_ onChange: @escaping @Sendable (NetworkPath) -> Void) {
        monitor.pathUpdateHandler = { path in
            guard path.status == .satisfied else {
                onChange(.unsatisfied)
                return
            }
            let names = path.availableInterfaces.map { "\($0.type)/\($0.name)" }.sorted().joined(separator: ",")
            onChange(.satisfied(interfaces: names))
        }
        monitor.start(queue: queue)
    }
}

/// 全局一份的网络监视：路径恢复 / 换路时通知终端会话与 ConnectionHub 立即重连，断网时让它们暂停重试。
@MainActor
@Observable
final class NetworkMonitor {
    static let shared = NetworkMonitor(source: SystemNetworkPathSource())

    /// nil = 还没收到第一次路径（当作可用）。
    private(set) var path: NetworkPath?
    var isAvailable: Bool { path != .unsatisfied }

    /// 监听者返回 false = 已失效（持有者释放了），下次通知时清掉。
    typealias Listener = @MainActor (NetworkEvent) -> Bool
    @ObservationIgnored private var listeners: [UUID: Listener] = [:]
    @ObservationIgnored private let source: NetworkPathSource?

    init(source: NetworkPathSource?) {
        self.source = source
        source?.start { [weak self] next in
            Task { @MainActor in self?.receive(next) }
        }
    }

    @discardableResult
    func addListener(_ listener: @escaping Listener) -> UUID {
        let id = UUID()
        listeners[id] = listener
        return id
    }

    func removeListener(_ id: UUID) { listeners[id] = nil }

    /// 新路径到达（测试可直接调用）。
    func receive(_ next: NetworkPath) {
        let previous = path
        path = next
        guard let event = Self.event(from: previous, to: next) else { return }
        for (id, listener) in listeners where !listener(event) { listeners[id] = nil }
    }

    /// 纯函数：路径变化 → 事件。首次拿到可用路径不算恢复（启动时本来就会连）。
    nonisolated static func event(from previous: NetworkPath?, to next: NetworkPath) -> NetworkEvent? {
        switch (previous, next) {
        case (_, .unsatisfied):
            return previous == .unsatisfied ? nil : .lost
        case (nil, .satisfied):
            return nil
        case (.unsatisfied?, .satisfied):
            return .recovered
        case (.satisfied(let old)?, .satisfied(let new)):
            return old == new ? nil : .recovered
        }
    }
}
