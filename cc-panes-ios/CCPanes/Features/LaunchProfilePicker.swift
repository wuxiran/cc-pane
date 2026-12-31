import SwiftUI

/// 选运行配置的一行菜单。这个 CLI 没有可选的配置时什么都不显示。
struct LaunchProfilePicker: View {
    let title: String
    let cli: String
    let computerId: String
    let surface: LaunchProfileChoice.Surface
    let profiles: [LaunchProfileOption]
    @State private var selection: String?

    private var options: [LaunchProfileOption] { profiles.filter { $0.matches(cli) } }

    var body: some View {
        if options.contains(where: { $0.isDefault != true }) {
            Picker(title, selection: Binding(get: { valid(selection) }, set: { id in
                selection = id
                LaunchProfileChoice.set(id, computerId, cli, surface, name: options.first { $0.id == id }?.name)
            })) {
                Text(fallbackLabel).tag(String?.none)
                ForEach(options) { Text($0.name).tag(Optional($0.id)) }
            }
            .pickerStyle(.menu)
            .accessibilityIdentifier("launch-profile-\(cli)")
            .onAppear { load() }
            .onChange(of: computerId + cli) { _, _ in load() }
        }
    }

    private func load() { selection = LaunchProfileChoice.get(computerId, cli, surface) }

    /// 电脑上已经删掉的配置当作没选。
    private func valid(_ id: String?) -> String? { options.contains { $0.id == id } ? id : nil }

    private var fallbackLabel: String {
        surface == .terminal ? "跟随电脑设置" : "不指定"
    }
}
