import Foundation

/// `POST /api/device/pair` 成功响应（cc-panes-web routes/device.rs）。
struct PairResult: Decodable, Sendable, Equatable {
    var token: String
    var hostname: String?
    var appVersion: String?
}

/// `GET /api/device/info`（需鉴权）。
struct DeviceInfo: Decodable, Sendable, Equatable {
    var hostname: String?
    var os: String?
    var osVersion: String?
    var arch: String?
    var appVersion: String?
    var uptimeSecs: Int?
    var defaultCwd: String?
    var headless: Bool?
    var instanceId: String?
    /// macOS 完全磁盘访问权限（MacPrivacyHint.swift）；非 macOS / 旧服务端缺失。
    var macPrivacy: MacPrivacyInfo?
}

enum PairingError: LocalizedError, Equatable {
    case invalidAddress
    case invalidCode
    /// 公网明文地址（见 AddressBook.isInsecurePublic）。
    case insecureAddress
    case rejected
    case notAccepting
    case remoteForbidden(String)
    case unavailable
    case network(String)
    case server(Int, String)

    var errorDescription: String? {
        switch self {
        case .invalidAddress: "电脑地址无效"
        case .invalidCode: "配对码应为 6 位数字"
        case .insecureAddress: "该地址是公网明文 HTTP，配对码和令牌会被窃听。请改用局域网 IP、Tailscale 地址或 https"
        case .rejected: "配对码错误或已过期，请在电脑端重新生成"
        case .notAccepting: "该电脑未开启「允许其他设备连接」（设置 → Web 访问 → 其他设备）"
        case .remoteForbidden: "电脑端 Web 访问设置不允许此设备（检查局域网开关 / IP 白名单）"
        case .unavailable: "电脑端设备令牌服务不可用"
        case .network(let m): "无法连接电脑：\(m)"
        case .server(let code, let m): m.isEmpty ? "配对失败（HTTP \(code)）" : "配对失败：\(m)"
        }
    }
}

/// 配对码换设备令牌。请求构建与响应映射是纯函数，便于单测。
enum DevicePairing {
    /// 去掉空格 / 连字符；必须恰好 6 位数字（服务端 `{:06}` 生成）。
    static func normalizeCode(_ raw: String) -> String? {
        let digits = raw.filter { !$0.isWhitespace && $0 != "-" }
        guard digits.count == 6, digits.allSatisfy(\.isASCII), digits.allSatisfy(\.isNumber) else { return nil }
        return digits
    }

    static func pairRequest(baseURL: URL, code: String, deviceName: String) throws -> URLRequest {
        guard !AddressBook.isInsecurePublic(baseURL) else { throw PairingError.insecureAddress }
        guard let code = normalizeCode(code) else { throw PairingError.invalidCode }
        var request = URLRequest(url: baseURL.appending(path: "/api/device/pair"))
        request.httpMethod = "POST"
        request.timeoutInterval = 15
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        let name = deviceName.trimmingCharacters(in: .whitespacesAndNewlines)
        request.httpBody = try JSONEncoder().encode(["code": code, "name": name.isEmpty ? BuildTarget.deviceName : name])
        return request
    }

    /// HTTP 状态 + 响应体 → 结果。服务端错误体是纯文本（非 JSON）。
    static func parse(status: Int, data: Data) throws -> PairResult {
        let text = String(data: data, encoding: .utf8) ?? ""
        switch status {
        case 200..<300:
            guard let result = try? JSONDecoder().decode(PairResult.self, from: data),
                  !result.token.isEmpty else { throw PairingError.server(status, "响应缺少令牌") }
            return result
        case 401: throw PairingError.rejected
        case 403:
            throw text.contains("does not accept") ? PairingError.notAccepting : PairingError.remoteForbidden(text)
        case 503: throw PairingError.unavailable
        default: throw PairingError.server(status, text)
        }
    }

    static func pair(baseURL: URL, code: String, deviceName: String) async throws -> PairResult {
        let request = try pairRequest(baseURL: baseURL, code: code, deviceName: deviceName)
        let config = URLSessionConfiguration.ephemeral
        config.timeoutIntervalForRequest = 15
        DirectRoute.configure(config, for: baseURL)
        let session = URLSession(configuration: config)
        defer { session.finishTasksAndInvalidate() }
        let (data, response): (Data, URLResponse)
        do {
            (data, response) = try await session.data(for: request)
        } catch {
            throw PairingError.network(error.localizedDescription)
        }
        return try parse(status: (response as? HTTPURLResponse)?.statusCode ?? 0, data: data)
    }
}

/// 桌面端「其他设备」面板二维码的内容 → 电脑地址 + 可选配对码。
/// 认两种：`http(s)://<ip>:<port>/?pair=<6位>`（桌面端现行；系统相机扫到会打开 Web 客户端）
/// 与 `ccpanes://pair?host=<url>&code=<6位>`。旧版桌面端只编码地址，此时 code 为 nil。
struct PairingQRPayload: Equatable, Sendable, Identifiable {
    var address: String
    var code: String?
    var id: String { address + "#" + (code ?? "") }

    static func parse(_ raw: String) -> PairingQRPayload? {
        let text = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let components = URLComponents(string: text), let scheme = components.scheme?.lowercased() else { return nil }
        let items = components.queryItems ?? []
        func value(_ name: String) -> String? { items.first { $0.name == name }?.value }
        let hostURL: String?
        let rawCode: String?
        switch scheme {
        case "http", "https":
            hostURL = text
            rawCode = value("pair") ?? value("code")
        case "ccpanes":
            hostURL = value("host")
            rawCode = value("code")
        default:
            return nil
        }
        guard let hostURL, let address = origin(of: hostURL) else { return nil }
        return PairingQRPayload(address: address, code: rawCode.flatMap(DevicePairing.normalizeCode))
    }

    /// 只留 scheme://host[:port]：路径、查询、片段都丢掉（配对 / 连接都以根地址为 base）。
    private static func origin(of raw: String) -> String? {
        guard let components = URLComponents(string: raw),
              let scheme = components.scheme?.lowercased(), scheme == "http" || scheme == "https",
              let host = components.host, !host.isEmpty else { return nil }
        var origin = URLComponents()
        origin.scheme = scheme
        origin.host = host
        origin.port = components.port
        return origin.string
    }
}
