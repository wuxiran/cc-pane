import Foundation

/// 演示模式（App Review / 没有电脑时先看看）：地址簿里加一台「演示电脑」，它的地址落在保留域名
/// `demo.cc-panes.invalid` 上，整条传输链在进程内被接走——不发任何网络请求：
///
/// - REST：所有按电脑地址建的 URLSession 都经过 `DirectRoute.configure`，演示地址在那里挂上 `DemoURLProtocol`，
///   由 `DemoServer` 用内置样例应答（工作空间、布局镜像、会话、继续列表、编排、上传附件……）；
/// - 终端 WebSocket：`TerminalChannels.open` 对演示地址返回 `DemoTerminalChannel`（回放内置 ANSI 录屏，输入只在本机回显）；
/// - Agent 对话：`AcpEnvironment.live(api:)` 对演示地址返回 `MockAcpService.demo`（进程内剧本）。
///
/// 上层（AppModel / ConnectionHub / 各 tab）走的是和真电脑完全相同的代码路径。
enum DemoMode {
    /// 演示电脑在地址簿里的固定 id（收藏等本地数据按它挂）。
    static let computerId = "demo-computer"
    /// RFC 2606 保留的 `.invalid` 顶级域：就算漏网也解析不到任何真实主机。
    static let host = "demo.cc-panes.invalid"
    static let address = "https://\(host)"
    static let computerName = "演示电脑"

    static func isDemo(_ url: URL?) -> Bool {
        url?.host()?.lowercased() == host
    }

    static func isDemo(address: String) -> Bool {
        isDemo(URL(string: address))
    }

    static func isDemo(_ computer: Computer) -> Bool {
        computer.id == computerId || computer.addresses.contains(where: isDemo(address:))
    }

    /// 演示地址的 URLSession 全部交给进程内的 `DemoURLProtocol`（由 `DirectRoute.configure` 调用）。
    static func configure(_ config: URLSessionConfiguration, for url: URL) {
        guard isDemo(url) else { return }
        config.protocolClasses = [DemoURLProtocol.self]
        config.connectionProxyDictionary = [:]
    }

    /// 演示电脑的地址簿条目。
    static func makeComputer() -> Computer {
        var computer = Computer(id: computerId, name: computerName, addresses: [address])
        computer.keepConnected = true
        return computer
    }

    /// 演示里预先收藏的两条对话（工作区「收藏」有内容可看）。
    static func seededFavorites(now: Date = .now) -> [FavoriteConversation] {
        DemoCatalog.favoriteResumeIds.compactMap { resumeId in
            guard let entry = DemoCatalog.sessionIndex(now: now).first(where: { $0.sessionId == resumeId }) else { return nil }
            return FavoriteConversation(cliTool: entry.cliTool, resumeId: entry.sessionId, computerId: computerId,
                                        cwd: entry.cwd, title: entry.displayTitle, projectName: entry.projectName,
                                        workspaceName: entry.workspaceName, addedAt: now)
        }
    }
}

extension AppModel {
    /// 地址簿里有演示电脑。
    var isDemoActive: Bool { computers.contains(where: DemoMode.isDemo) }

    /// 连接页「先看看演示」：加一台演示电脑并进首页（不联网）。
    func enterDemo() {
        DemoServer.shared.reset()
        DemoTerminalStore.shared.reset()
        for favorite in DemoMode.seededFavorites() { FavoriteStore.shared.add(favorite) }
        addComputer(DemoMode.makeComputer())
    }

    /// 退出演示：删掉演示电脑与它的本地数据；地址簿空了就回到连接页。
    func exitDemo() {
        for favorite in FavoriteStore.shared.items where favorite.computerId == DemoMode.computerId {
            FavoriteStore.shared.remove(favorite.id)
        }
        for computer in computers where DemoMode.isDemo(computer) { remove(computer.id) }
        DemoServer.shared.reset()
        DemoTerminalStore.shared.reset()
    }
}
