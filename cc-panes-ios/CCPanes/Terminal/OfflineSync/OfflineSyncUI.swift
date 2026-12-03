import SwiftUI

/// 终端页 ⋯ 菜单 / 终端卡长按菜单里的「离线同步」项：「保持同步」/「不同步」（再点一次已选的 = 回到自动），
/// 已同步过的显示「已同步 · N 分钟前」。
struct OfflineSyncMenu: View {
    let sessionId: String

    var body: some View {
        let sync = OfflineSync.shared
        if sync.enabled {
            Section {
                let current = sync.override(sessionId)
                Button {
                    sync.setOverride(sessionId, .keep)
                } label: {
                    Label("保持同步", systemImage: current == .keep ? "checkmark" : "arrow.down.circle")
                }
                Button {
                    sync.setOverride(sessionId, .never)
                } label: {
                    Label("不同步", systemImage: current == .never ? "checkmark" : "icloud.slash")
                }
                if let synced = sync.syncedAt(sessionId) {
                    Text(offlineSyncedText(synced))
                }
            }
        }
    }
}

/// 设置 →「离线同步」。
struct OfflineSyncSettingsSection: View {
    @State private var confirmClear = false
    private static let caps = [500, 1024, 2048, OfflineSync.unlimitedCap]

    var body: some View {
        @Bindable var sync = OfflineSync.shared
        Section {
            Toggle("离线同步", isOn: $sync.enabled)
            if sync.enabled {
                Picker("存储上限", selection: $sync.capMB) {
                    ForEach(Self.caps, id: \.self) { Text(Self.format(mb: $0)).tag($0) }
                }
            }
            LabeledContent("已用空间", value: ByteCountFormatter.string(fromByteCount: Int64(sync.usedBytes),
                                                                     countStyle: .file))
            Button("清除离线数据", role: .destructive) { confirmClear = true }
                .disabled(sync.usedBytes == 0)
        } header: {
            Text("离线同步")
        } footer: {
            Text("把最近 24 小时有输出的终端会话预先下载到手机并持续跟上：点开即显示，电脑离线或没网时也能看（只读）。单个会话可在终端卡长按或终端页 ⋯ 菜单里选「保持同步」/「不同步」。超出上限时先清最久没看的。")
        }
        .confirmationDialog("清除离线数据？", isPresented: $confirmClear, titleVisibility: .visible) {
            Button("清除", role: .destructive) { Task { await OfflineSync.shared.clearAll() } }
        } message: {
            Text("手机上的终端离线副本与离线卡片会被删除，下次同步时重新下载。")
        }
    }

    private static func format(mb: Int) -> String {
        if mb == OfflineSync.unlimitedCap { return "不限" }
        return mb >= 1024 ? "\(mb / 1024) GB" : "\(mb) MB"
    }
}
