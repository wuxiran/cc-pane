import Foundation

/// 登记给电脑端的 APNs 环境，运行时按这份安装包的签名判断，不靠构建设置：
/// - 开发描述文件（Xcode 直装 / 开发签名）里 `aps-environment = development` → `sandbox`；
/// - Ad Hoc / Enterprise 描述文件 `aps-environment = production` → `production`；
/// - 没有 `embedded.mobileprovision`：App Store / TestFlight 安装（Apple 重签后不带描述文件）→ `production`；
/// - 模拟器 → `sandbox`。
enum APNsEnvironment {
    static let sandbox = "sandbox"
    static let production = "production"

    /// 当前安装包的环境（进程内只算一次）。
    static let current: String = {
        #if targetEnvironment(simulator)
        return sandbox
        #else
        let url = Bundle.main.url(forResource: "embedded", withExtension: "mobileprovision")
        return resolve(provision: url.flatMap { try? Data(contentsOf: $0) })
        #endif
    }()

    /// `provision` = embedded.mobileprovision 原始字节；nil = 没有描述文件（App Store / TestFlight）。
    static func resolve(provision: Data?) -> String {
        guard let provision else { return production }
        switch apsEntitlement(inProvision: provision) {
        case "development": return sandbox
        case "production": return production
        // 有描述文件却没开推送能力：只可能是开发 / 测试安装，推送本来也收不到，按开发环境报
        default: return sandbox
        }
    }

    /// 从描述文件（CMS 签名包着的 XML plist）里取 `Entitlements.aps-environment`。
    static func apsEntitlement(inProvision data: Data) -> String? {
        guard let plist = embeddedPlist(data),
              let object = try? PropertyListSerialization.propertyList(from: plist, format: nil) as? [String: Any],
              let entitlements = object["Entitlements"] as? [String: Any] else { return nil }
        return entitlements["aps-environment"] as? String
    }

    /// CMS 外壳是二进制，里面的 plist 是明文：截 `<?xml` … `</plist>`。
    static func embeddedPlist(_ data: Data) -> Data? {
        guard let start = data.range(of: Data("<?xml".utf8)),
              let end = data.range(of: Data("</plist>".utf8), in: start.lowerBound..<data.endIndex) else { return nil }
        return data.subdata(in: start.lowerBound..<end.upperBound)
    }
}
