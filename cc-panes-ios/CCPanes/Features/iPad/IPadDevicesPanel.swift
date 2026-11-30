import SwiftUI

/// 侧栏面板的「设备」视图（桌面 sidebar/SshMachinesView.tsx 的位置）：电脑列表（在线状态 / 地址 / 保持连接）、
/// 配对新电脑、点电脑在侧栏内 push 详情（改名 / 地址 / 重新配对 / 移除），本机模型入口。
/// 复用电脑面板（`ComputersSheet` 嵌入模式），顶部附加原活动栏设备菜单的「侧栏显示哪台电脑」与「重新连接」。
struct IPadDevicesPanel: View {
    let hub: ConnectionHub
    @Binding var bench: WorkbenchState
    let link: ComputerLink?

    var body: some View {
        ComputersSheet(hub: hub, initialPage: .computers, embedded: true, header: header)
    }

    private var header: AnyView? {
        let showsSwitch = hub.links.count > 1
        let failing = link.map { $0.issue != nil || $0.linkFailing } ?? false
        guard showsSwitch || failing else { return nil }
        return AnyView(Section {
            if showsSwitch {
                Picker("侧栏显示", selection: Binding(get: { link?.id ?? "" }, set: { bench.computerId = $0 })) {
                    ForEach(hub.links) { other in Text(hub.name(other.id)).tag(other.id) }
                }
            }
            if let link, failing {
                Button("重新连接 \(hub.name(link.id))", systemImage: "arrow.clockwise") {
                    Task { await hub.reconnect(link.id) }
                }
            }
        } footer: {
            if showsSwitch { Text("工作空间面板显示所选电脑的工作空间与会话。") }
        })
    }
}
