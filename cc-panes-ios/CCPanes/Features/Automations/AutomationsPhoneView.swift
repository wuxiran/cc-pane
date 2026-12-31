import SwiftUI

/// iPhone 的定时任务（电脑面板 →「定时任务」）：列表 → 详情；新建 / 编辑走 sheet 表单，新建可从模板开始。
/// 多台电脑在线时导航栏菜单切换电脑。
struct AutomationsPhoneView: View {
    let hub: ConnectionHub
    @State private var computerId: String?

    private var onlineLinks: [ComputerLink] { hub.links.filter { $0.status.isOnline } }
    private var link: ComputerLink? {
        onlineLinks.first { $0.id == computerId } ?? onlineLinks.first
    }

    var body: some View {
        Group {
            if let link {
                AutomationsPhoneList(link: link).id(link.id)
            } else {
                ContentUnavailableView("没有在线的电脑", systemImage: "desktopcomputer.trianglebadge.exclamationmark",
                                       description: Text("定时任务保存在电脑端的 CC-Panes 里，连上电脑后再来。"))
            }
        }
        .navigationTitle("定时任务")
        // 面板直接落在这一页时，系统会把大标题和小标题同时画出来、压住内容：固定用小标题
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            if onlineLinks.count > 1 {
                ToolbarItem(placement: .topBarLeading) {
                    Menu {
                        ForEach(onlineLinks) { other in
                            Button { computerId = other.id } label: {
                                Label(hub.name(other.id), systemImage: other.id == link?.id ? "checkmark" : "desktopcomputer")
                            }
                        }
                    } label: { Image(systemName: "desktopcomputer") }
                    .accessibilityLabel("切换电脑")
                }
            }
        }
    }
}

private struct AutomationsPhoneList: View {
    let link: ComputerLink
    @State private var model: AutomationsModel
    @State private var draft: AutomationDraft?
    @State private var pickingTemplate = false
    /// 调试直达的详情（父栈是 `[ComputersRoute]` 类型路径，不能 append 别的值类型）。
    @State private var debugPushed: String?
    @State private var query = ""
    @State private var debugApplied = false

    init(link: ComputerLink) {
        self.link = link
        _model = State(initialValue: AutomationsModel(api: link.api))
    }

    private var workspaces: [Workspace] { link.workspaces?.workspaces ?? [] }

    var body: some View {
        List {
            if let error = model.loadError, model.defs.isEmpty {
                Label(error, systemImage: "exclamationmark.triangle").foregroundStyle(.secondary)
            } else if model.loaded, model.defs.isEmpty {
                Section {
                    Text("还没有任务。点右上角「＋」从模板开始。").foregroundStyle(.secondary)
                }
            }
            ForEach(groups, id: \.title) { group in
                Section(group.title) {
                    ForEach(group.items) { def in
                        NavigationLink {
                            detail(def.id)
                        } label: {
                            AutomationRow(def: def, lastRun: model.lastRuns[def.id],
                                          onToggle: { enabled in Task { await model.setEnabled(def, enabled) } })
                        }
                        .listRowInsets(EdgeInsets(top: 0, leading: 8, bottom: 0, trailing: 12))
                    }
                }
            }
        }
        .searchable(text: $query, prompt: "按名称或 Prompt 搜索")
        .refreshable { await model.reload() }
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Menu {
                    Button("空白任务", systemImage: "square.and.pencil") { startNew(nil) }
                    Button("从模板新建…", systemImage: "square.grid.2x2") { pickingTemplate = true }
                } label: { Image(systemName: "plus") }
                .accessibilityLabel("新建任务")
                .accessibilityIdentifier("automation.new")
            }
        }
        .navigationDestination(item: $debugPushed) { id in detail(id) }
        .sheet(isPresented: Binding { draft != nil } set: { if !$0 { draft = nil } }) {
            if let binding = Binding($draft) {
                NavigationStack {
                    AutomationEditorView(draft: binding, engines: model.engines, workspaces: workspaces,
                                         saving: model.saving, onCancel: { draft = nil }, onSave: save)
                }
            }
        }
        .sheet(isPresented: $pickingTemplate) {
            NavigationStack {
                AutomationTemplateGallery { template in
                    pickingTemplate = false
                    startNew(template)
                }
                .navigationTitle("从模板新建")
                .navigationBarTitleDisplayMode(.inline)
                .toolbar { ToolbarItem(placement: .cancellationAction) { Button("取消") { pickingTemplate = false } } }
            }
        }
        .task(id: link.api.map(ObjectIdentifier.init)) {
            model.attach(link.api)
            await model.reload()
            applyDebugArguments()
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(15))
                await model.reload()
            }
        }
        .automationAlerts(model)
    }

    @ViewBuilder private func detail(_ id: String) -> some View {
        if let def = model.defs.first(where: { $0.id == id }) {
            AutomationDetailView(def: def, engineLabel: model.engineLabel(def.engineId),
                                 workspaceName: def.workspaceName ?? inferAutomationWorkspace(workspaces, cwd: def.cwd),
                                 runs: model.runs,
                                 onToggleEnabled: { enabled in Task { await model.setEnabled(def, enabled) } },
                                 onRunNow: { Task { await model.runNow(def.id) } },
                                 onEdit: { edit(def) }, compact: true)
                .navigationTitle(def.name)
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItemGroup(placement: .primaryAction) {
                        Button("立即运行", systemImage: "play.fill") { Task { await model.runNow(def.id) } }
                            .accessibilityIdentifier("automation.runNow")
                        Button("编辑", systemImage: "pencil") { edit(def) }
                            .accessibilityIdentifier("automation.edit")
                    }
                }
                .task(id: id) { await model.loadRuns(id) }
                .automationAlerts(model)
        } else {
            ContentUnavailableView("任务不存在", systemImage: "clock.badge.questionmark")
        }
    }

    private var groups: [(title: String, items: [AutomationDef])] {
        let needle = query.trimmingCharacters(in: .whitespaces).lowercased()
        let filtered = needle.isEmpty ? model.defs
            : model.defs.filter { "\($0.name)\n\($0.prompt)".lowercased().contains(needle) }
        return [("已开启", filtered.filter(\.enabled)), ("已暂停", filtered.filter { !$0.enabled })]
            .filter { !$0.1.isEmpty }
    }

    private func edit(_ def: AutomationDef) {
        draft = AutomationDraft(def, inferredWorkspace: inferAutomationWorkspace(workspaces, cwd: def.cwd))
    }

    private func startNew(_ template: AutomationTemplate?) {
        let workspace = workspaces.first
        var next = AutomationDraft(engineId: model.defaultEngineId, workspaceName: workspace?.name ?? "",
                                   cwd: workspace?.projects.first?.path ?? "")
        if let template { next.apply(template) }
        draft = next
    }

    private func save() {
        guard let current = draft else { return }
        Task {
            if await model.save(current) != nil { draft = nil }
        }
    }

    /// 调试：`-automationSelect <名称>` 进该任务详情，`-automationEdit YES` 再打开编辑表单。
    private func applyDebugArguments() {
        #if DEBUG
        // 等真正拉到列表（sheet 可能先于连接打开）再应用
        guard !debugApplied, !model.defs.isEmpty else { return }
        debugApplied = true
        let defaults = UserDefaults.standard
        guard let name = defaults.string(forKey: "automationSelect"),
              let def = model.defs.first(where: { $0.name == name }) ?? model.defs.first else { return }
        debugPushed = def.id
        if defaults.bool(forKey: "automationEdit") { edit(def) }
        #endif
    }
}
