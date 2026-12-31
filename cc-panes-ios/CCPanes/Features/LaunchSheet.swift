import SwiftUI

/// 新建会话 sheet：落点（名称 + 路径）、三种开法各一行（Claude / Codex / 终端，右边选运行配置）、
/// 启动位置、落点上正在运行的会话、最近可恢复的启动。平铺列表，和首页一个样子。
/// 与桌面一致：工作空间上启动 = 工作空间路径作 cwd；选了项目才落到项目目录。
struct LaunchSheet: View {
    let target: LaunchTarget
    /// 落点 → 可恢复的启动记录。
    let records: (LaunchTarget) -> [LaunchRecord]
    /// 落点 → 正在运行的会话。
    var running: (LaunchTarget) -> [MirrorCard] = { _ in [] }
    var previews: [String: String] = [:]
    let canWrite: Bool
    var onOpen: (MirrorCard) -> Void = { _ in }
    /// 电脑端的运行配置（拉不到就空，不影响启动）。
    var loadProfiles: () async -> [LaunchProfileOption] = { [] }
    /// 启动并跳转（参数是用户最终选的落点）；抛错时 sheet 内显示错误。
    let onLaunch: (LaunchTarget, CliTool, String?) async throws -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var busy: String?
    @State private var error: String?
    /// 选中的项目 id（nil = 工作空间）；初值取入口传进来的 target。
    @State private var projectId: String?
    @State private var seeded = false
    @State private var profiles: [LaunchProfileOption] = []

    private var current: LaunchTarget {
        target.with(project: projectId.flatMap { id in target.workspace.projects.first { $0.id == id } })
    }
    private var launchable: Bool { canWrite && current.request != nil }

    var body: some View {
        let target = current
        let live = running(target)
        let recent = records(target)
        NavigationStack {
            List {
                header(target).launchRow()
                if let notice = notice(target) {
                    Text(notice).font(.footnote).foregroundStyle(error == nil ? Color.secondary : Color.red).launchRow()
                }
                Section {
                    ForEach(CliTool.allCases) { tool in toolRow(tool, computerId: target.computerId) }
                } header: {
                    FlatSectionHeader(title: "用什么开")
                }
                if !target.localProjects.isEmpty {
                    Section {
                        LaunchProjectPicker(target: target, projectId: $projectId).tint(.secondary).launchRow()
                    } header: {
                        FlatSectionHeader(title: "在哪里开")
                    }
                }
                if !live.isEmpty {
                    Section {
                        ForEach(live) { card in runningRow(card).launchRow() }
                    } header: {
                        FlatSectionHeader(title: "正在运行", count: live.count)
                    }
                }
                if !recent.isEmpty {
                    Section {
                        ForEach(Array(recent.enumerated()), id: \.offset) { _, record in recordRow(record).launchRow() }
                    } header: {
                        FlatSectionHeader(title: "最近启动 · 点一下接着聊")
                    }
                }
            }
            .listStyle(.plain)
            .listSectionSpacing(0)
            .environment(\.defaultMinListHeaderHeight, 0)
            .navigationTitle("新建会话")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("取消") { dismiss() } }
                if busy != nil { ToolbarItem(placement: .confirmationAction) { ProgressView() } }
            }
            .disabled(busy != nil)
            .task { profiles = await loadProfiles() }
            .onAppear {
                guard !seeded else { return }
                seeded = true
                projectId = self.target.project?.id
            }
        }
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
    }

    /// 落点：名称一行，下面是它的路径。
    private func header(_ target: LaunchTarget) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(target.title).font(.title2.weight(.bold)).lineLimit(1)
            Text(launchSubtitle(target))
                .font(.footnote).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
        }
        .padding(.top, 4)
    }

    /// 出错 / 不能启动的原因；一切正常为 nil。
    private func notice(_ target: LaunchTarget) -> String? {
        if let error { return error }
        if !canWrite { return "只读模式：电脑端未允许远程写入" }
        return target.request == nil ? LaunchUnavailableError().errorDescription : nil
    }

    /// 一种开法占一行：点左边直接启动，右边选这个 CLI 用哪份运行配置（没有可选的就不显示）。
    private func toolRow(_ tool: CliTool, computerId: String) -> some View {
        HStack(spacing: 8) {
            Button { run(tool, resumeId: nil) } label: {
                HStack(spacing: 12) {
                    if busy == tool.rawValue {
                        ProgressView().frame(width: 32, height: 32)
                    } else {
                        CLIGlyph(tool: tool == .none ? nil : tool.rawValue, size: 32)
                    }
                    Text(tool == .claude ? "Claude" : tool.label).font(.body.weight(.medium))
                    Spacer(minLength: 0)
                }
                .frame(minHeight: 48)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(!launchable)
            .opacity(launchable ? 1 : 0.5)
            .accessibilityIdentifier("launch-\(tool.rawValue)")
            if tool != .none, !profiles.isEmpty {
                LaunchProfilePicker(title: "\(tool == .claude ? "Claude" : tool.label) 配置", cli: tool.rawValue,
                                    computerId: computerId, surface: .terminal, profiles: profiles)
                    .labelsHidden()
                    .tint(.secondary)
                    .fixedSize()
            }
        }
        .launchRow()
    }

    private func runningRow(_ card: MirrorCard) -> some View {
        Button { onOpen(card) } label: {
            HStack(spacing: 12) {
                CLIGlyph(tool: card.cliTool, size: 30)
                VStack(alignment: .leading, spacing: 2) {
                    Text(card.displayTitle).font(.body.weight(.medium)).lineLimit(1)
                    if let preview = previews[card.sessionId] {
                        Text(preview).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                    }
                }
                Spacer(minLength: 6)
                PhaseCapsule(phase: card.phase, text: card.chat?.capsuleText)
            }
        }
        .tint(.primary)
    }

    private func recordRow(_ record: LaunchRecord) -> some View {
        let tool = CliTool(rawValue: record.cliTool ?? "") ?? .claude
        return Button {
            run(tool, resumeId: record.resumeSessionId)
        } label: {
            HStack(spacing: 12) {
                CLIGlyph(tool: tool.rawValue, size: 30)
                VStack(alignment: .leading, spacing: 2) {
                    Text(recordTitle(record)).font(.body).lineLimit(1).foregroundStyle(.primary)
                    Text(recordMeta(record)).font(.caption).foregroundStyle(.secondary)
                }
                Spacer(minLength: 4)
                Image(systemName: "arrow.uturn.forward").font(.footnote.weight(.semibold)).foregroundStyle(.secondary)
            }
        }
        .disabled(!launchable)
    }

    private func recordTitle(_ record: LaunchRecord) -> String {
        if let prompt = nonEmpty(record.lastPrompt) { return prompt }
        return "会话 \(record.resumeSessionId?.prefix(8) ?? "")…"
    }

    private func recordMeta(_ record: LaunchRecord) -> String {
        let tool = cliDisplayName(record.cliTool ?? "claude")
        let ago = record.launchedAt.flatMap(parseLooseISO8601).flatMap { shortRelative($0) }
        return [tool, ago].compactMap { $0 }.joined(separator: " · ")
    }

    private func run(_ tool: CliTool, resumeId: String?) {
        busy = resumeId ?? tool.rawValue
        error = nil
        let target = current
        Task {
            do {
                try await onLaunch(target, tool, resumeId)
            } catch APIError.forbidden {
                self.error = "远程只读模式已拦截。可在桌面端开启「允许已登录的远程会话写入」。"
            } catch is CancellationError {
            } catch {
                self.error = error.localizedDescription
            }
            busy = nil
        }
    }
}

private extension View {
    func launchRow() -> some View {
        listRowSeparator(.hidden)
            .listRowInsets(EdgeInsets(top: 3, leading: 20, bottom: 3, trailing: 20))
    }
}
