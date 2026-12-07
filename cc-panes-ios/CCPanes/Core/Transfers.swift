import Foundation

// 手机 ⇄ 电脑文件传输：REST 封装 + 纯逻辑（收件箱计划、共享钥匙串镜像）。
// 状态机与后台 URLSession 在 App/TransferCenter.swift。

extension APIClient {
    /// 发给本设备的传输（toPhone、未过期）。旧版电脑端 → `APIError.http(404, …)`。
    func transfers(since: Int64? = nil) async throws -> [TransferRecord] {
        let query = since.map { [URLQueryItem(name: "since", value: String($0))] } ?? []
        let list: TransferListResponse = try await get("/api/transfers", query: query)
        return list.transfers
    }

    /// 下载完成后确认（服务端按设备记 delivered）。
    func ackTransfer(_ id: String) async throws {
        struct Ack: Decodable {}
        struct Empty: Encodable {}
        let _: Ack? = try await send("POST", "/api/transfers/\(id)/ack", body: Empty())
    }

    /// 下载请求（交给后台 URLSession；Cookie 模式靠会话配置的共享 Cookie 存储）。
    func transferContentRequest(_ id: String) -> URLRequest {
        var request = URLRequest(url: baseURL.appending(path: "/api/transfers/\(id)/content"))
        authorize(&request)
        request.timeoutInterval = 120
        return request
    }

    func transferUploadRequest(fileName: String, sessionId: String? = nil) -> URLRequest {
        var request = TransferUpload.request(baseURL: baseURL, token: nil, fileName: fileName, sessionId: sessionId)
        authorize(&request)
        return request
    }
}

/// 收件箱：这一轮该下载哪些。
enum InboxPlanner {
    /// - `known`：本地已有记录的 id（下载中 / 已完成 / 失败 / 过期 / 用户删掉的都算，免得反复下载）。
    static func toDownload(_ remote: [TransferRecord], known: Set<String>, nowMs: Int64) -> [TransferRecord] {
        remote
            .filter { $0.direction == .toPhone && $0.delivered != true && !$0.isExpired(nowMs: nowMs) && !known.contains($0.id) }
            .sorted { $0.createdAt < $1.createdAt }
    }

    /// 是否「电脑端版本太旧」（列表接口 404）。
    static func isUnsupported(_ error: any Error) -> Bool {
        if case APIError.http(404, _) = error { return true }
        return false
    }

    /// 收件箱子目录名（电脑显示名去掉路径符号）。
    static func folderName(_ computerName: String) -> String {
        TransferNaming.sanitize(computerName)
    }
}

/// 把电脑列表与设备令牌镜像进共享钥匙串（分享扩展读）。App 自己的地址簿 / 钥匙串条目原样保留，
/// 镜像是额外的一份：老用户升级后无需迁移，下次同步自动补齐；删电脑 / 解除配对时一并清掉镜像。
struct SharedMirror {
    let vault: TokenVault
    let mirror: any SecretStore
    let blobs: any SharedBlobStore

    static var live: SharedMirror {
        SharedMirror(vault: .live, mirror: SharedTokenSecretStore(), blobs: KeychainBlobStore())
    }

    /// `online` / `unsupported`：按 computer id。
    func sync(computers: [Computer], names: [String: String], online: Set<String>, unsupported: Set<String>) {
        let previous = SharedComputerStore.load(blobs)
        var shared: [SharedComputer] = []
        for computer in computers where !DemoMode.isDemo(computer) {
            var addresses = AddressBook.ordered(computer.addresses)
            if let last = computer.lastAddress, let i = addresses.firstIndex(of: last) {
                addresses.remove(at: i)
                addresses.insert(last, at: 0)
            }
            if let account = computer.tokenAccount {
                if let token = vault.token(for: account) {
                    if (try? mirror.read(account: account)) != token { try? mirror.write(token, account: account) }
                } else {
                    try? mirror.delete(account: account)
                }
            }
            shared.append(SharedComputer(id: computer.id, name: names[computer.id] ?? computer.name, addresses: addresses,
                                         tokenAccount: computer.tokenAccount, online: online.contains(computer.id),
                                         supportsTransfer: !unsupported.contains(computer.id)))
        }
        // 删掉的电脑：清它的令牌镜像
        let kept = Set(shared.compactMap(\.tokenAccount))
        for old in previous {
            if let account = old.tokenAccount, !kept.contains(account) { try? mirror.delete(account: account) }
        }
        if shared != previous { SharedComputerStore.save(shared, store: blobs) }
    }
}

/// `SharedTokenKeychain` 的 SecretStore 适配（单测换成内存实现）。
struct SharedTokenSecretStore: SecretStore {
    var keychain = SharedTokenKeychain()
    func read(account: String) throws -> String? { keychain.read(account: account) }
    func write(_ value: String, account: String) throws { keychain.write(value, account: account) }
    func delete(account: String) throws { keychain.delete(account: account) }
}
