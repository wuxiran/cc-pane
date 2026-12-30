import SwiftUI

/// 新建对话：选电脑（含伪电脑「本机 iPhone」；默认上次用的）+ 选引擎（/api/acp/engines）+ 选位置。
/// 位置与桌面同口径：默认在工作空间上开（Agent Chat 常驻工作空间 → 默认工作空间），项目可选（`LaunchTarget`）。
/// 选「本机 iPhone」时改为选本机供应商 + 模型，对话在手机上直连 LLM API（docs/112 §6）。
struct NewChatSheet: View {
    let hub: ConnectionHub
    /// 入口带进来的落点（侧栏工作空间行等）；nil = 桌面默认落点。
    var preset: LaunchTarget? = nil
    let onCreated: (ChatRoute) -> Void
    @Environment(\.dismiss) private var dismiss
    @AppStorage("ccpanes.lastChatComputer") private var lastComputer = ""
    @State private var computerId = ""
    @State private var engineId: String?
    /// 选中的工作空间 id（nil = 默认落点）与项目 id（nil = 工作空间本身）。
    @State private var workspaceId: String?
    @State private var projectId: String?
    @State private var creating = false
    @State private var error: String?
    @AppStorage("ccpanes.lastLocalProvider") private var lastLocalProvider = ""
    @State private var localProviderId = ""
    @State private var localModelId = ""
    @State private var managingLocal = false
    @State private var profiles: [LaunchProfileOption] = []
    private let local = LocalEnvironment.shared
    private var isLocal: Bool { computerId == LocalChatListItem.computerId }

    var body: some View {
        NavigationStack {
            Form {
                Section("在哪里运行") {
                    Picker("在哪台电脑上", selection: $computerId) {
                        ForEach(candidates) { link in Text(hub.name(link.id)).tag(link.id) }
                        Label(LocalChatListItem.computerName, systemImage: BuildTarget.deviceSymbol).tag(LocalChatListItem.computerId)
                    }
                }
                if isLocal {
                    LocalNewChatSection(env: local, providerId: $localProviderId, modelId: $localModelId) {
                        managingLocal = true
                    }
                } else {
                    remoteSections
                }
                if let error { Text(error).font(.footnote).foregroundStyle(.red) }
            }
            .navigationTitle("新建对话")
            .navigationBarTitleDisplayMode(.inline)
            .navigationDestination(isPresented: $managingLocal) {
                LocalProvidersView(targets: hub.importTargets, env: local)
            }
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("取消") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    if creating { ProgressView() } else {
                        Button("开始") { Task { await create() } }.disabled(!canStart)
                    }
                }
            }
            .task(id: computerId) {
                if computerId.isEmpty {
                    if let preset, candidates.contains(where: { $0.id == preset.computerId }) {
                        workspaceId = preset.workspace.id
                        projectId = preset.project?.id
                        computerId = preset.computerId
                        return
                    }
                    computerId = candidates.first { $0.id == lastComputer }?.id
                        ?? (lastComputer == LocalChatListItem.computerId || candidates.isEmpty
                            ? LocalChatListItem.computerId : candidates.first?.id) ?? LocalChatListItem.computerId
                    return
                }
                if isLocal {
                    selectDefaultLocal()
                    return
                }
                engineId = nil
                profiles = []
                if preset?.computerId != computerId || workspaceId != preset?.workspace.id {
                    workspaceId = nil
                    projectId = nil
                }
                if let model, model.engines.isEmpty { await model.reload() }
                if engineId == nil { engineId = sortedEngines.first(where: \.available)?.id }
                if let workspaces, workspaces.workspaces.isEmpty { await workspaces.reload() }
                profiles = (try? await link?.api?.launchProfiles()) ?? []
            }
            .onChange(of: managingLocal) { _, open in if !open { selectDefaultLocal() } }
        }
    }

    private var canStart: Bool {
        isLocal ? (!localProviderId.isEmpty && !localModelId.trimmingCharacters(in: .whitespaces).isEmpty)
                : (engineId != nil && target?.chatCwd != nil)
    }

    private func selectDefaultLocal() {
        guard local.providers.provider(localProviderId) == nil || !local.providers.hasKey(localProviderId) else { return }
        if let pick = local.defaultSelection(last: lastLocalProvider) {
            localProviderId = pick.provider.id
            localModelId = pick.model
        }
    }

    @ViewBuilder private var remoteSections: some View {
                Section("引擎") {
                    if model?.engines.isEmpty ?? true { Text("加载中…").foregroundStyle(.secondary) }
                    ForEach(sortedEngines) { engine in engineRow(engine) }
                    if let cli = engineId.flatMap(LaunchProfileChoice.cli(forEngine:)) {
                        LaunchProfilePicker(title: "运行配置", cli: cli, computerId: computerId, surface: .chat, profiles: profiles)
                    }
                }
                locationSection
    }

    /// 位置：工作空间（默认落点）+ 可选项目，与终端启动器同一套。
    @ViewBuilder private var locationSection: some View {
        let options = LaunchTarget.chatWorkspaces(workspaces?.workspaces ?? [])
        Section {
            if let target {
                Picker(selection: Binding(get: { target.workspace.id }, set: { id in
                    workspaceId = id
                    projectId = nil
                })) {
                    ForEach(options.contains { $0.id == target.workspace.id } ? options : [target.workspace] + options) { ws in
                        Label(ws.launchLabel, systemImage: ws.isAgentChat ? "cpu" : "square.stack.3d.up").tag(ws.id)
                    }
                } label: {
                    Label("工作空间", systemImage: "square.stack.3d.up")
                }
                .pickerStyle(.menu)
                if !target.localProjects.isEmpty {
                    LaunchProjectPicker(target: target, projectId: $projectId)
                }
            } else {
                Text(workspaces?.loaded == true ? "没有可用的工作空间" : "加载中…").foregroundStyle(.secondary)
            }
        } header: {
            Text("位置")
        } footer: {
            if let target {
                Text(target.chatCwd.map { "在 \(abbreviatePath($0)) 中开始。默认在工作空间上开（与电脑端一致），需要时可改到某个项目。" }
                     ?? (LaunchUnavailableError().errorDescription ?? ""))
            }
        }
    }

    /// 当前落点：所选工作空间（找不到时用入口带进来的）→ 桌面默认落点；项目可选。
    private var target: LaunchTarget? {
        let list = workspaces?.workspaces ?? []
        let chosen = workspaceId.flatMap { id in
            list.first { $0.id == id } ?? (preset?.workspace.id == id ? preset?.workspace : nil)
        }
        guard let ws = chosen ?? LaunchTarget.defaultChatWorkspace(list) else { return nil }
        return LaunchTarget(computerId: computerId, workspace: ws,
                            project: projectId.flatMap { id in ws.projects.first { $0.id == id } })
    }

    /// 能新建对话的电脑：在线、支持对话、可写。
    private var candidates: [ComputerLink] {
        hub.links.filter { $0.status.isOnline && !$0.chatsUnsupported && !$0.hostDown && $0.canWrite }
    }

    private var link: ComputerLink? { hub.link(computerId) }
    private var model: ChatListModel? { link?.chats }
    private var workspaces: WorkspacesModel? { link?.workspaces }

    /// 已安装优先（与桌面 EnginePicker 同口径）。
    private var sortedEngines: [AcpEngineInfo] {
        let engines = model?.engines ?? []
        return engines.filter(\.available) + engines.filter { !$0.available }
    }

    private func engineRow(_ engine: AcpEngineInfo) -> some View {
        Button {
            engineId = engine.id
        } label: {
            HStack(spacing: 10) {
                EngineIcon(engineId: engine.id, size: 34)
                VStack(alignment: .leading, spacing: 2) {
                    Text(engine.label).foregroundStyle(.primary)
                    if !engine.available {
                        Text(engine.requirement).font(.caption).foregroundStyle(.secondary).lineLimit(2)
                    }
                }
                Spacer()
                if engineId == engine.id { Image(systemName: "checkmark").foregroundStyle(Color.accentColor) }
            }
        }
        .disabled(!engine.available)
    }

    /// 上次选的配置；电脑上已经没有的不带。
    private func chosenProfile(_ engineId: String) -> String? {
        guard let cli = LaunchProfileChoice.cli(forEngine: engineId),
              let id = LaunchProfileChoice.get(computerId, cli, .chat) else { return nil }
        return profiles.contains { $0.id == id && $0.matches(cli) } ? id : nil
    }

    private func create() async {
        if isLocal {
            let chat = local.chats.create(providerId: localProviderId,
                                          modelId: localModelId.trimmingCharacters(in: .whitespaces))
            lastComputer = LocalChatListItem.computerId
            lastLocalProvider = localProviderId
            onCreated(LocalEnvironment.route(chat))
            return
        }
        guard let engineId, let cwd = target?.chatCwd, let model else { return }
        creating = true
        defer { creating = false }
        do {
            let route = try await model.create(engineId: engineId, cwd: cwd, launchProfileId: chosenProfile(engineId))
            lastComputer = computerId
            onCreated(route)
        } catch {
            self.error = error.localizedDescription
        }
    }
}
