import SwiftUI

/// 续接时客户端说没有这段对话：换一份运行配置再续接。
struct ResumeElsewhereSheet: View {
    let load: () async -> [LaunchProfileOption]
    let resume: (LaunchProfileOption) async throws -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var profiles: [LaunchProfileOption]?
    @State private var busy: String?
    @State private var problem: String?

    var body: some View {
        NavigationStack {
            List {
                Section {
                    ForEach(profiles ?? []) { profile in
                        Button { Task { await run(profile) } } label: {
                            HStack {
                                Text(profile.name)
                                Spacer()
                                if busy == profile.id { ProgressView() }
                            }
                            .contentShape(Rectangle())
                        }
                        .tint(.primary)
                        .disabled(busy != nil)
                        .accessibilityIdentifier("resume-with-\(profile.id)")
                    }
                } footer: {
                    if profiles?.isEmpty == false { Text("选当初开这个对话时用的那一份。") }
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
            .navigationTitle("用哪个配置续接")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("取消") { dismiss() }.disabled(busy != nil) }
            }
            .alert("没能续接", isPresented: Binding(get: { problem != nil }, set: { if !$0 { problem = nil } })) {
                Button("好") {}
            } message: {
                Text(problem ?? "")
            }
        }
        .interactiveDismissDisabled(busy != nil)
        .presentationDetents([.medium, .large])
        .task { profiles = await load() }
    }

    private func run(_ profile: LaunchProfileOption) async {
        busy = profile.id
        defer { busy = nil }
        do {
            try await resume(profile)
            dismiss()
        } catch is CancellationError {
        } catch {
            problem = error.localizedDescription
        }
    }
}
