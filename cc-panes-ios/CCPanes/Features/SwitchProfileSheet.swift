import SwiftUI

/// 给在跑的 Claude 终端换一份运行配置（账号 / 供应商），对话接着聊。
struct SwitchProfileSheet: View {
    let api: APIClient
    let computerId: String
    let sessionId: String
    /// 新会话起来了：参数是新的会话 id、配置名。
    let onSwitched: (String, String) -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var profiles: [LaunchProfileOption]?
    @State private var currentId: String?
    @State private var chosen: LaunchProfileOption?
    @State private var switching: LaunchProfileOption?
    @State private var problem: String?

    var body: some View {
        NavigationStack {
            List {
                Section {
                    ForEach(profiles ?? []) { row($0) }
                } footer: {
                    if let switching {
                        Text("正在切到「\(switching.name)」，电脑上会重开这个会话…")
                    } else if profiles?.isEmpty == false {
                        Text("配置在电脑端「运行配置」里管理，账号和供应商都在那里设置。")
                    }
                }
            }
            .overlay {
                if profiles == nil {
                    ProgressView()
                } else if profiles?.isEmpty == true {
                    ContentUnavailableView("没有可用的配置", systemImage: "person.badge.key",
                                           description: Text("先在电脑端「运行配置」里添加"))
                }
            }
            .navigationTitle("切换配置")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("取消") { dismiss() }.disabled(switching != nil) }
            }
            .confirmationDialog("切换到「\(chosen?.name ?? "")」？",
                                isPresented: Binding(get: { chosen != nil }, set: { if !$0 { chosen = nil } }),
                                titleVisibility: .visible, presenting: chosen) { profile in
                Button("切换并接着聊") { Task { await run(profile) } }
            } message: { _ in
                Text("会话会重开并续接原对话。正在跑的这一轮会中断。")
            }
            .alert("没能切换", isPresented: Binding(get: { problem != nil }, set: { if !$0 { problem = nil } })) {
                Button("好") {}
            } message: {
                Text(problem ?? "")
            }
        }
        .interactiveDismissDisabled(switching != nil)
        .presentationDetents([.medium, .large])
        .task { await load() }
    }

    private func row(_ profile: LaunchProfileOption) -> some View {
        let current = profile.id == currentId
        return Button { chosen = profile } label: {
            HStack {
                VStack(alignment: .leading, spacing: 3) {
                    Text(profile.name).foregroundStyle(.primary)
                    if let quota = QuotaStore.shared.quota(computerId: computerId, profileId: profile.id) {
                        QuotaInline(snapshot: quota.snapshot)
                    }
                }
                Spacer()
                if switching?.id == profile.id {
                    ProgressView()
                } else if current {
                    Label("当前", systemImage: "checkmark").font(.footnote).foregroundStyle(.secondary)
                }
            }
            .contentShape(Rectangle())
        }
        .tint(.primary)
        .disabled(current || switching != nil)
        .accessibilityIdentifier("switch-profile-\(profile.id)")
    }

    private func load() async {
        async let record = try? api.launchRecord(ptySessionId: sessionId)
        do {
            let all = try await api.launchProfiles()
            currentId = await record?.launchProfileId
            profiles = all.filter { $0.matches("claude") }
        } catch {
            profiles = []
            problem = ProfileSwitch.message(error)
        }
    }

    private func run(_ profile: LaunchProfileOption) async {
        switching = profile
        defer { switching = nil }
        do {
            let next = try await ProfileSwitch.run(api, sessionId: sessionId, profileId: profile.id)
            onSwitched(next, profile.name)
            dismiss()
        } catch {
            problem = ProfileSwitch.message(error)
        }
    }
}
