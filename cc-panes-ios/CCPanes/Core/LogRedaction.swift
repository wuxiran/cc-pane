import Foundation

/// 日志脱敏：错误只记 domain/code。`NSError` 的描述里带 `NSErrorFailingURLStringKey`，
/// WS 地址含 `?token=ccp_dev_…`，整段打进系统日志（`.public`）等于把设备令牌写进 sysdiagnose。
enum LogRedaction {
    /// `NSURLErrorDomain#-1005`；nil = `none`。不含 userInfo / localizedDescription。
    static func describe(_ error: (any Error)?) -> String {
        guard let error else { return "none" }
        if let api = error as? APIError { return "APIError.\(api.kind)" }
        let ns = error as NSError
        return "\(ns.domain)#\(ns.code)"
    }
}

private extension APIError {
    /// 只取 case 名（关联值可能带服务端回显的地址 / 文本）。
    var kind: String {
        switch self {
        case .network: "network"
        case .unauthorized: "unauthorized"
        case .tokenRejected: "tokenRejected"
        case .forbidden: "forbidden"
        case .http(let code, _): "http(\(code))"
        case .decoding: "decoding"
        case .invalidCredentials: "invalidCredentials"
        }
    }
}
