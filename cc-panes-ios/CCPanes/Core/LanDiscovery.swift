import Foundation
import Network
import Observation

/// 局域网里广播 `_ccpanes._tcp` 的一台电脑（桌面端 `bot_mesh/discovery.rs`：
/// 只在「Web 访问 + 允许其他设备连接」开启时广播，端口 = Web 访问端口，TXT 带 instanceId / name / version / port）。
/// 发现只是「看见」：连上仍必须走一次配对。
struct NearbyComputer: Identifiable, Equatable, Sendable {
    /// 去重键：instanceId（同一台机器多网卡 / 多次回报合一），缺失时退回 Bonjour 服务名。
    let id: String
    var name: String
    var version: String?
    var port: Int
    /// 解析出的 IPv4（未解析完为 nil，列表里显示「解析中」）。
    var host: String?
    /// 解析结束但没有可用的 IPv4（例如对端只在回环口广播）。
    var resolveFailed = false

    /// `http://IP:port`；未解析时 nil。
    var address: String? { host.map { "http://\($0):\(port)" } }
}

/// 纯函数部分（可测）：TXT 解析、地址挑选、去重合并。
enum LanDiscovery {
    static let serviceType = "_ccpanes._tcp"

    /// 由 Bonjour 服务名 + TXT 构造条目；TXT 的 port 优先于 SRV 端口（与桌面端浏览逻辑同口径）。
    static func computer(serviceName: String, txt: [String: String], servicePort: Int?) -> NearbyComputer {
        let port = txt["port"].flatMap(Int.init) ?? servicePort ?? 0
        let instance = txt["instanceId"].flatMap { $0.isEmpty ? nil : $0 }
        let name = txt["name"].flatMap { $0.isEmpty ? nil : $0 } ?? serviceName
        return NearbyComputer(id: instance ?? serviceName, name: name, version: txt["version"], port: port, host: nil)
    }

    /// 从候选 IP 里挑一个：私网 IPv4 优先（10/8、172.16/12、192.168/16），其次 Tailscale CGNAT，
    /// 再次其他 IPv4；排除 169.254 链路本地，回环只在 `allowLoopback`（模拟器与宿主同网络栈）时作最后选择。
    /// 去掉 `%en0` 这类作用域后缀。
    static func pickIPv4(_ candidates: [String], allowLoopback: Bool = false) -> String? {
        let ips = candidates.map { String($0.split(separator: "%").first ?? "") }
        func rank(_ ip: String) -> Int? {
            let parts = ip.split(separator: ".").compactMap { Int($0) }
            guard parts.count == 4, parts.allSatisfy({ (0...255).contains($0) }) else { return nil }
            switch (parts[0], parts[1]) {
            case (127, _): return allowLoopback ? 3 : nil
            case (169, 254), (0, _): return nil
            case (10, _), (192, 168), (172, 16...31): return 0
            case (100, 64...127): return 1
            default: return 2
            }
        }
        return ips.compactMap { ip in rank(ip).map { (ip, $0) } }
            .enumerated()
            .min { ($0.element.1, $0.offset) < ($1.element.1, $1.offset) }?
            .element.0
    }

    /// 合并一条新发现：同 id 更新（已解析的 host 不被 nil 覆盖），新 id 追加；结果按名字排序。
    static func merge(_ list: [NearbyComputer], _ item: NearbyComputer) -> [NearbyComputer] {
        var out = list
        if let index = out.firstIndex(where: { $0.id == item.id }) {
            var merged = item
            if merged.host == nil { merged.host = out[index].host }
            if merged.port == 0 { merged.port = out[index].port }
            merged.resolveFailed = merged.host == nil && out[index].resolveFailed
            out[index] = merged
        } else {
            out.append(item)
        }
        return out.sorted {
            let order = $0.name.localizedStandardCompare($1.name)
            return order == .orderedSame ? $0.id < $1.id : order == .orderedAscending
        }
    }
}

/// 浏览 `_ccpanes._tcp`（NWBrowser），再用 NetService 解析出 IPv4。
/// 解析不建 TCP 连接：对端端口暂时不通（未开局域网访问）也能拿到地址。
/// 只在配对 / 直连页可见时运行：`start()` / `stop()` 由视图的 onAppear / onDisappear 驱动。
@MainActor
@Observable
final class LanBrowser {
    enum Status: Equatable {
        case idle, searching
        /// 本地网络权限被拒（设置 → 隐私与安全性 → 本地网络）。
        case denied
        case failed(String)
    }

    private(set) var computers: [NearbyComputer] = []
    private(set) var status: Status = .idle

    @ObservationIgnored private var browser: NWBrowser?
    @ObservationIgnored private var resolving: [String: ServiceResolver] = [:]

    func start() {
        guard browser == nil else { return }
        let params = NWParameters()
        params.includePeerToPeer = false
        let browser = NWBrowser(for: .bonjourWithTXTRecord(type: LanDiscovery.serviceType, domain: nil), using: params)
        browser.stateUpdateHandler = { [weak self] state in
            MainActor.assumeIsolated { self?.handle(state) }
        }
        browser.browseResultsChangedHandler = { [weak self] results, _ in
            MainActor.assumeIsolated { self?.handle(results) }
        }
        self.browser = browser
        status = .searching
        browser.start(queue: .main)
    }

    func stop() {
        browser?.cancel()
        browser = nil
        resolving.values.forEach { $0.cancel() }
        resolving = [:]
        computers = []
        status = .idle
    }

    private func handle(_ state: NWBrowser.State) {
        switch state {
        case .ready: status = .searching
        case .failed(let error), .waiting(let error):
            status = Self.isPolicyDenied(error) ? .denied : .failed(error.localizedDescription)
        default: break
        }
    }

    private static func isPolicyDenied(_ error: NWError) -> Bool {
        if case .dns(let code) = error { return code == -65570 } // kDNSServiceErr_PolicyDenied
        return false
    }

    private func handle(_ results: Set<NWBrowser.Result>) {
        var seen = Set<String>()
        for result in results {
            guard case let .service(name, type, domain, _) = result.endpoint else { continue }
            var txt: [String: String] = [:]
            if case let .bonjour(record) = result.metadata { txt = record.dictionary }
            let item = LanDiscovery.computer(serviceName: name, txt: txt, servicePort: nil)
            seen.insert(item.id)
            computers = LanDiscovery.merge(computers, item)
            if let current = computers.first(where: { $0.id == item.id }), current.host == nil,
               !current.resolveFailed, resolving[item.id] == nil {
                resolve(id: item.id, name: name, type: type, domain: domain)
            }
        }
        // 服务下线（电脑关了广播）：从列表移除
        computers.removeAll { !seen.contains($0.id) }
    }

    private func resolve(id: String, name: String, type: String, domain: String) {
        let resolver = ServiceResolver(name: name, type: type, domain: domain) { [weak self] ips, port in
            self?.finishResolve(id: id, ips: ips, port: port)
        }
        resolving[id] = resolver
        resolver.start()
    }

    private func finishResolve(id: String, ips: [String], port: Int?) {
        resolving.removeValue(forKey: id)?.cancel()
        guard let index = computers.firstIndex(where: { $0.id == id }) else { return }
        #if targetEnvironment(simulator)
        let allowLoopback = true // 模拟器与宿主 Mac 共用网络栈，127.0.0.1 就是那台电脑
        #else
        let allowLoopback = false
        #endif
        guard let ip = LanDiscovery.pickIPv4(ips, allowLoopback: allowLoopback) else {
            computers[index].resolveFailed = true
            return
        }
        computers[index].host = ip
        if computers[index].port == 0, let port { computers[index].port = port }
    }
}

/// 单个 Bonjour 服务的地址解析（NetService，跑在主线程 run loop 上）。
@MainActor
private final class ServiceResolver: NSObject, NetServiceDelegate {
    private let service: NetService
    private var onDone: ((_ ips: [String], _ port: Int?) -> Void)?

    init(name: String, type: String, domain: String, onDone: @escaping (_ ips: [String], _ port: Int?) -> Void) {
        service = NetService(domain: domain.isEmpty ? "local." : domain, type: type, name: name)
        self.onDone = onDone
        super.init()
        service.delegate = self
    }

    func start() { service.resolve(withTimeout: 5) }

    func cancel() {
        onDone = nil
        service.stop()
        service.delegate = nil
    }

    nonisolated func netServiceDidResolveAddress(_ sender: NetService) {
        let ips = (sender.addresses ?? []).compactMap(Self.ipv4)
        let port = sender.port > 0 ? sender.port : nil
        MainActor.assumeIsolated { finish(ips, port) }
    }

    nonisolated func netService(_ sender: NetService, didNotResolve errorDict: [String: NSNumber]) {
        MainActor.assumeIsolated { finish([], nil) }
    }

    private func finish(_ ips: [String], _ port: Int?) {
        let done = onDone
        onDone = nil
        done?(ips, port)
    }

    /// sockaddr → 点分 IPv4（非 IPv4 返回 nil）。
    nonisolated private static func ipv4(_ data: Data) -> String? {
        data.withUnsafeBytes { raw -> String? in
            guard raw.count >= MemoryLayout<sockaddr_in>.size,
                  raw.load(as: sockaddr.self).sa_family == sa_family_t(AF_INET) else { return nil }
            var addr = raw.load(as: sockaddr_in.self).sin_addr
            var buffer = [CChar](repeating: 0, count: Int(INET_ADDRSTRLEN))
            guard inet_ntop(AF_INET, &addr, &buffer, socklen_t(INET_ADDRSTRLEN)) != nil else { return nil }
            return String(cString: buffer)
        }
    }
}
