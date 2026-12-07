import Foundation
import Security

// App 与分享扩展（CCPanesShare）共用的部分：传输记录模型、上传请求、共享钥匙串里的电脑镜像。
// 本文件不能依赖共享层其他代码（扩展只编译 `CCPanes/Shared/`）。
// 接口约定：docs/119（GET/POST /api/transfers、PUT /api/transfers/upload、…/content、…/ack）。

/// App 与分享扩展共享数据走「钥匙串共享」访问组（`<Team>.com.ccpanes.shared`，见两边的 entitlements）：
/// 开发者账号的描述文件自带 `<Team>.*` 通配，不需要在开发者后台额外注册 App Group。
/// 组名由构建时写进 Info.plist 的 `CCPanesSharedKeychainGroup`（`$(AppIdentifierPrefix)com.ccpanes.shared`）给出。
enum SharedKeychain {
    static var accessGroup: String? {
        guard let group = Bundle.main.object(forInfoDictionaryKey: "CCPanesSharedKeychainGroup") as? String,
              !group.isEmpty, !group.hasPrefix("$(") else { return nil }
        return hasTeamPrefix(group) ? group : nil
    }

    /// 未签名构建（模拟器单测）AppIdentifierPrefix 为空 → 组名没有 10 位 Team 前缀，钥匙串会拒绝；此时不共享。
    static func hasTeamPrefix(_ group: String) -> Bool {
        guard let prefix = group.split(separator: ".", omittingEmptySubsequences: false).first else { return false }
        return prefix.count == 10 && prefix.allSatisfy { $0.isASCII && ($0.isUppercase || $0.isNumber) }
    }
}

/// 小块共享数据（电脑列表 / 扩展发送记录）的存取：真机 = 共享钥匙串，单测 = 内存。
protocol SharedBlobStore: Sendable {
    func read(_ key: String) -> Data?
    func write(_ data: Data, _ key: String)
    func delete(_ key: String)
}

struct KeychainBlobStore: SharedBlobStore {
    static let service = "com.ccpanes.shared.blob"
    var accessGroup: String? = SharedKeychain.accessGroup

    private func baseQuery(_ key: String) -> [String: Any]? {
        guard let accessGroup else { return nil }
        return [kSecClass as String: kSecClassGenericPassword,
                kSecAttrService as String: Self.service,
                kSecAttrAccount as String: key,
                kSecAttrAccessGroup as String: accessGroup]
    }

    func read(_ key: String) -> Data? {
        guard var query = baseQuery(key) else { return nil }
        query[kSecReturnData as String] = true
        query[kSecMatchLimit as String] = kSecMatchLimitOne
        var result: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &result) == errSecSuccess else { return nil }
        return result as? Data
    }

    func write(_ data: Data, _ key: String) {
        guard let query = baseQuery(key) else { return }
        let update: [String: Any] = [kSecValueData as String: data]
        if SecItemUpdate(query as CFDictionary, update as CFDictionary) == errSecSuccess { return }
        var add = query
        add[kSecValueData as String] = data
        add[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        SecItemAdd(add as CFDictionary, nil)
    }

    func delete(_ key: String) {
        guard let query = baseQuery(key) else { return }
        SecItemDelete(query as CFDictionary)
    }
}

final class MemoryBlobStore: SharedBlobStore, @unchecked Sendable {
    private let lock = NSLock()
    private var values: [String: Data] = [:]
    func read(_ key: String) -> Data? { lock.withLock { values[key] } }
    func write(_ data: Data, _ key: String) { lock.withLock { values[key] = data } }
    func delete(_ key: String) { lock.withLock { values[key] = nil } }
}

/// 一条传输记录（服务端 JSON，camelCase）。
struct TransferRecord: Codable, Sendable, Equatable, Identifiable, Hashable {
    enum Direction: String, Codable, Sendable { case toPhone, toComputer }

    var id: String
    var direction: Direction
    var fileName: String
    var size: Int64
    var mimeType: String?
    /// toPhone = 电脑上的源文件；toComputer = 电脑上的保存位置。
    var path: String?
    var note: String?
    var sender: String?
    var senderLabel: String?
    var targetDeviceId: String?
    var sourceDeviceId: String?
    /// 毫秒时间戳。
    var createdAt: Int64
    var expiresAt: Int64?
    /// 调用方设备是否已 ack（设备令牌调用时服务端按设备计算）。
    var delivered: Bool?
    /// PUT upload 带了 sessionId 时回带。
    var sessionId: String?

    func isExpired(nowMs: Int64) -> Bool { expiresAt.map { $0 <= nowMs } ?? false }
}

struct TransferListResponse: Decodable, Sendable {
    var transfers: [TransferRecord]
}

/// 上传（手机 → 电脑）：`PUT /api/transfers/upload?fileName=…`，请求体是文件原始字节（流式，`uploadTask(fromFile:)`）。
enum TransferUpload {
    /// 单文件上限（服务端超出回 413）。
    static let maxBytes: Int64 = 4 * 1024 * 1024 * 1024

    static func request(baseURL: URL, token: String?, fileName: String, sessionId: String? = nil) -> URLRequest {
        var components = URLComponents(url: baseURL.appending(path: "/api/transfers/upload"), resolvingAgainstBaseURL: false)!
        var items = [URLQueryItem(name: "fileName", value: fileName)]
        if let sessionId { items.append(URLQueryItem(name: "sessionId", value: sessionId)) }
        components.queryItems = items
        var request = URLRequest(url: components.url!)
        request.httpMethod = "PUT"
        request.setValue("application/octet-stream", forHTTPHeaderField: "Content-Type")
        if let token { request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization") }
        request.timeoutInterval = 120
        return request
    }

    /// 上传响应 → 记录；非 2xx 给出人话。
    static func parse(status: Int, data: Data) -> Result<TransferRecord, UploadError> {
        switch status {
        case 200..<300:
            guard let record = try? JSONDecoder().decode(TransferRecord.self, from: data) else {
                return .failure(.server(status, "响应解析失败"))
            }
            return .success(record)
        case 401: return .failure(.unauthorized)
        case 404: return .failure(.unsupported)
        case 413: return .failure(.tooLarge)
        default:
            let text = String(data: data, encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            return .failure(.server(status, text))
        }
    }

    enum UploadError: Error, Equatable, LocalizedError {
        case unauthorized, unsupported, tooLarge
        case server(Int, String)
        case network(String)

        var errorDescription: String? {
            switch self {
            case .unauthorized: "令牌失效，请在 CC-Panes 里重新配对这台电脑"
            case .unsupported: "电脑端版本太旧，不支持传文件，请升级 CC-Panes"
            case .tooLarge: "文件太大（单个文件最多 4 GB）"
            case .server(let code, let m): m.isEmpty ? "发送失败（HTTP \(code)）" : "发送失败：\(m)"
            case .network(let m): "无法连接电脑：\(m)"
            }
        }
    }
}

/// 文件名：去掉路径分隔符 / 控制字符 / 开头的点，重名追加「 (2)」「 (3)」…
enum TransferNaming {
    static func sanitize(_ raw: String) -> String {
        var name = raw.components(separatedBy: CharacterSet(charactersIn: "/\\:").union(.controlCharacters)).joined(separator: "_")
        name = name.trimmingCharacters(in: .whitespacesAndNewlines)
        while name.hasPrefix(".") { name.removeFirst() }
        return name.isEmpty ? "文件" : String(name.prefix(200))
    }

    /// `exists` 判断某个名字是否已被占用（单测注入集合，App 里查磁盘）。
    static func unique(_ raw: String, exists: (String) -> Bool) -> String {
        let name = sanitize(raw)
        guard exists(name) else { return name }
        let ext = (name as NSString).pathExtension
        let stem = ext.isEmpty ? name : (name as NSString).deletingPathExtension
        var n = 2
        while true {
            let candidate = ext.isEmpty ? "\(stem) (\(n))" : "\(stem) (\(n)).\(ext)"
            if !exists(candidate) { return candidate }
            n += 1
        }
    }

    static func uniqueURL(in folder: URL, for raw: String) -> URL {
        let name = unique(raw) { FileManager.default.fileExists(atPath: folder.appending(path: $0).path) }
        return folder.appending(path: name)
    }
}

/// 共享钥匙串里镜像的一台电脑（扩展用）：只含上传需要的字段，名字已去重。
struct SharedComputer: Codable, Sendable, Equatable, Identifiable {
    var id: String
    var name: String
    /// 先试的地址在前（最近连通的、局域网、Tailscale…）。
    var addresses: [String]
    /// 设备令牌在共享钥匙串里的 account；nil = 免登录电脑。
    var tokenAccount: String?
    /// 当前是否在线（App 最后一次同步时）。
    var online: Bool
    /// 电脑端是否支持传输（旧版 404 后为 false）。
    var supportsTransfer: Bool
}

enum SharedComputerStore {
    static let key = "computers.v1"

    static func load(_ store: any SharedBlobStore = KeychainBlobStore()) -> [SharedComputer] {
        guard let data = store.read(key) else { return [] }
        return (try? JSONDecoder().decode([SharedComputer].self, from: data)) ?? []
    }

    static func save(_ computers: [SharedComputer], store: any SharedBlobStore = KeychainBlobStore()) {
        if let data = try? JSONEncoder().encode(computers) { store.write(data, key) }
    }
}

/// 扩展发出的文件（App 回到前台时并入「发出的」列表）。扩展等上传结束才关，所以写进来的都是最终结果。
struct SharedSentItem: Codable, Sendable, Equatable {
    var id: String
    var computerId: String
    var computerName: String
    var fileName: String
    var size: Int64
    var date: Date
    var remotePath: String?
    /// nil = 成功。
    var error: String?
}

enum SharedSentStore {
    static let key = "sent.v1"
    /// 只留最近这么多条（钥匙串条目不宜过大）。
    static let limit = 50

    static func load(_ store: any SharedBlobStore = KeychainBlobStore()) -> [SharedSentItem] {
        guard let data = store.read(key) else { return [] }
        return (try? JSONDecoder().decode([SharedSentItem].self, from: data)) ?? []
    }

    static func append(_ items: [SharedSentItem], store: any SharedBlobStore = KeychainBlobStore()) {
        let all = Array((load(store) + items).suffix(limit))
        if let data = try? JSONEncoder().encode(all) { store.write(data, key) }
    }

    /// App 取走全部并清空。
    static func drain(_ store: any SharedBlobStore = KeychainBlobStore()) -> [SharedSentItem] {
        let items = load(store)
        if !items.isEmpty { store.delete(key) }
        return items
    }
}

/// 共享钥匙串里的设备令牌镜像（service 与 App 自己的 `com.ccpanes.ios.device-token` 分开，原条目不动）。
/// 没有共享访问组（未签名构建）时读写静默跳过。
struct SharedTokenKeychain: Sendable {
    static let service = "com.ccpanes.shared.device-token"
    var accessGroup: String? = SharedKeychain.accessGroup

    private func baseQuery(account: String) -> [String: Any]? {
        guard let accessGroup else { return nil }
        return [kSecClass as String: kSecClassGenericPassword,
                kSecAttrService as String: Self.service,
                kSecAttrAccount as String: account,
                kSecAttrAccessGroup as String: accessGroup]
    }

    func read(account: String) -> String? {
        guard var query = baseQuery(account: account) else { return nil }
        query[kSecReturnData as String] = true
        query[kSecMatchLimit as String] = kSecMatchLimitOne
        var result: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &result) == errSecSuccess else { return nil }
        return (result as? Data).flatMap { String(data: $0, encoding: .utf8) }
    }

    @discardableResult
    func write(_ value: String, account: String) -> Bool {
        guard var query = baseQuery(account: account) else { return false }
        SecItemDelete(query as CFDictionary)
        query[kSecValueData as String] = Data(value.utf8)
        query[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        return SecItemAdd(query as CFDictionary, nil) == errSecSuccess
    }

    func delete(account: String) {
        guard let query = baseQuery(account: account) else { return }
        SecItemDelete(query as CFDictionary)
    }
}

enum TransferFormat {
    static func size(_ bytes: Int64) -> String {
        ByteCountFormatter.string(fromByteCount: bytes, countStyle: .file)
    }
}
