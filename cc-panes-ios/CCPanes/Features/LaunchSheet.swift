import SwiftUI

/// 新建会话 sheet：落点头（默认工作空间，项目可选）+ 三个启动磁贴（Claude / Codex / 终端）
/// + 落点上正在运行的会话 + 最近可恢复的启动。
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
    /// 启动并跳转（参数是用户最终选的落点）；抛错时 sheet 内显示错误。
    let onLaunch: (LaunchTarget, CliTool, String?) async throws -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var busy: String?
    @State private var error: String?
    /// 选中的项目 id（nil = 工作空间）；初值取入口传进来的 target。
    @State private var projectId: String?
    @State private var seeded = false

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
                Section {
                    header(target).listRowBackground(Color.clear).listRowSeparator(.hidden)
                        .listRowInsets(EdgeInsets(top: 4, leading: 4, bottom: 8, trailing: 4))
                    tiles.listRowBackground(Color.clear).listRowSeparator(.hidden).listRowInsets(EdgeInsets())
                } footer: {
                    if let error { Text(error).foregroundStyle(.red) }
                    else if !canWrite { Text("只读模式：电脑端未允许远程写入") }
                    else if target.request == nil { Text(LaunchUnavailableError().errorDescription ?? "") }
                }
                if !target.localProjects.isEmpty {
                    Section {
                        locationPicker(target)
                    } footer: {
                        Text("默认在工作空间上启动（与电脑端一致）；需要时可改到某个项目目录。")
                    }
                }
                if !live.isEmpty {
                    Section {
                        ForEach(live) { card in runningRow(card) }
                    } header: {
                        SectionLabel(title: "正在运行", systemImage: "bolt.horizontal", trailing: "\(live.count)")
                    }
                }
                if !recent.isEmpty {
                    Section {
                        ForEach(Array(recent.enumerated()), id: \.offset) { _, record in recordRow(record) }
                    } header: {
                        SectionLabel(title: "最近启动 · 点按恢复", systemImage: "clock.arrow.circlepath")
                    }
                }
            }
            .listSectionSpacing(16)
            .navigationTitle("新建会话")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("取消") { dismiss() } }
                if busy != nil { ToolbarItem(placement: .confirmationAction) { ProgressView() } }
            }
            .disabled(busy != nil)
            .onAppear {
                guard !seeded else { return }
                seeded = true
                projectId = self.target.project?.id
            }
        }
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
    }

    private func header(_ target: LaunchTarget) -> some View {
        HStack(spacing: 12) {
            if target.project != nil {
                ProjectMonogram(name: target.title, size: 44)
            } else {
                Image(systemName: "square.stack.3d.up")
                    .font(.system(size: 20, weight: .semibold))
                    .foregroundStyle(Color.accentColor)
                    .frame(width: 44, height: 44)
                    .background(Color.accentColor.opacity(0.15), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            }
            VStack(alignment: .leading, spacing: 2) {
                Text(target.title).font(.title3.weight(.bold)).lineLimit(1)
                Text(subtitle(target))
                    .font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
            }
        }
    }

    private func subtitle(_ target: LaunchTarget) -> String {
        let path = target.request.map { abbreviatePath($0.cwd) } ?? "未设置路径"
        return target.project == nil ? "工作空间 · \(path)" : "\(target.workspace.displayName) · \(path)"
    }

    /// 落点：工作空间（默认）/ 某个项目。
    private func locationPicker(_ target: LaunchTarget) -> some View {
        Picker(selection: $projectId) {
            Label("工作空间（\(target.workspace.displayName)）", systemImage: "square.stack.3d.up").tag(String?.none)
            ForEach(target.localProjects) { project in
                Label(project.displayName, systemImage: "folder").tag(String?.some(project.id))
            }
        } label: {
            Label("启动位置", systemImage: "scope")
        }
        .pickerStyle(.menu)
    }

    private var tiles: some View {
        HStack(spacing: 10) {
            ForEach(CliTool.allCases) { tool in
                Button {
                    run(tool, resumeId: nil)
                } label: {
                    VStack(spacing: 8) {
                        if busy == tool.rawValue {
                            ProgressView().frame(width: 40, height: 40)
                        } else {
                            CLIGlyph(tool: tool == .none ? nil : tool.rawValue, size: 40)
                        }
                        Text(tool == .claude ? "Claude" : tool.label)
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(.primary)
                    }
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 14)
                    .background(DK.card, in: RoundedRectangle(cornerRadius: DK.cardRadius, style: .continuous))
                }
                .buttonStyle(PressableCardStyle())
                .disabled(!launchable)
                .opacity(launchable ? 1 : 0.5)
            }
        }
    }

    private func runningRow(_ card: MirrorCard) -> some View {
        Button { onOpen(card) } label: {
            HStack(spacing: 12) {
                CLIGlyph(tool: card.cliTool, size: 30)
                VStack(alignment: .leading, spacing: 2) {
                    Text(card.displayTitle).font(.subheadline.weight(.semibold)).lineLimit(1)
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
                    Text(recordTitle(record)).font(.subheadline).lineLimit(2).foregroundStyle(.primary)
                    Text(recordMeta(record)).font(.caption).foregroundStyle(.secondary)
                }
                Spacer(minLength: 4)
                Image(systemName: "arrow.uturn.forward.circle").foregroundStyle(Color.accentColor)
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
            } catch {
                self.error = error.localizedDescription
            }
            busy = nil
        }
    }
}
