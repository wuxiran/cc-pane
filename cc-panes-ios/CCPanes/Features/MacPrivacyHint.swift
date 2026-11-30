import SwiftUI

/// `/api/device/info` 的 `macPrivacy` 字段（cc-panes-web routes/device.rs）：这台电脑上的
/// CC-Panes 是否有 macOS「完全磁盘访问权限」。非 macOS 与旧服务端缺失。
struct MacPrivacyInfo: Decodable, Sendable, Equatable {
    /// `granted` / `denied` / `unknown`；未知值按 unknown 处理。
    var fullDiskAccess: String?
}

/// 远程端看不到 Mac 屏幕上的系统隐私弹窗：电脑端没授权时给一次性轻提示（不阻断）。
enum MacPrivacyHint {
    static let title = "电脑端可能弹出隐私确认框"
    static let message = "这台 Mac 上的 CC-Panes 没有「完全磁盘访问权限」。会话里的 CLI 访问桌面、文稿、下载、iCloud Drive 或外接盘时，Mac 会在电脑屏幕上弹系统确认框，在这里看不到——会话可能一直卡住或报「无权限」。需要时在电脑上：系统设置 → 隐私与安全性 → 完全磁盘访问权限，打开 CC-Panes。"

    static func needsHint(_ info: DeviceInfo?) -> Bool {
        info?.macPrivacy?.fullDiskAccess == "denied"
    }

    static func dismissKey(computerId: String) -> String { "macPrivacyHint.dismissed.\(computerId)" }
}

/// 列表顶部的一次性提示行（每台电脑点「知道了」后不再出现）。不需要时渲染为空。
struct MacPrivacyHintRow: View {
    let computerId: String
    let name: String
    let info: DeviceInfo?
    @AppStorage private var dismissed: Bool

    init(computerId: String, name: String, info: DeviceInfo?) {
        self.computerId = computerId
        self.name = name
        self.info = info
        _dismissed = AppStorage(wrappedValue: false, MacPrivacyHint.dismissKey(computerId: computerId))
    }

    var body: some View {
        if MacPrivacyHint.needsHint(info), !dismissed {
            VStack(alignment: .leading, spacing: 6) {
                Label("\(name)：\(MacPrivacyHint.title)", systemImage: "lock.shield")
                    .font(.footnote.weight(.semibold))
                Text(MacPrivacyHint.message)
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                Button("知道了") { dismissed = true }
                    .font(.footnote)
                    .buttonStyle(.borderless)
            }
            .padding(12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Color.orange.opacity(0.12), in: RoundedRectangle(cornerRadius: 12))
        }
    }
}

/// 电脑详情「连接」分节里的常驻状态行（找回入口，不受「知道了」影响）。
struct MacPrivacyStatusRow: View {
    let info: DeviceInfo?

    var body: some View {
        if MacPrivacyHint.needsHint(info) {
            VStack(alignment: .leading, spacing: 4) {
                Label("完全磁盘访问权限：未授权", systemImage: "lock.shield").foregroundStyle(.orange)
                Text(MacPrivacyHint.message).font(.footnote).foregroundStyle(.secondary)
            }
        } else if info?.macPrivacy?.fullDiskAccess == "granted" {
            LabeledContent("完全磁盘访问权限", value: "已授权")
        }
    }
}
